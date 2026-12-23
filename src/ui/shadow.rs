//! The soft shadow around a glass pane.
//!
//! It lives in a window of its own. Inside the window of the pane it would need
//! a larger window region, and that region would swallow clicks meant for the
//! windows around the pane. The shadow window lets every click through.

use std::rc::Rc;

use windows::core::Result;
use windows::Win32::Foundation::HWND;
use windows::UI::Color;
use windows::UI::Composition::Desktop::DesktopWindowTarget;
use windows::UI::Composition::{
    CompositionRoundedRectangleGeometry, CompositionStretch, CompositionVisualSurface, Compositor,
    DropShadow, ShapeVisual, SpriteVisual,
};
use windows_numerics::{Vector2, Vector3};

use crate::core::geometry::RectPx;
use crate::platform::window::{EventQueue, OverlayWindow};
use crate::ui::compositor::create_window_target;
use crate::ui::theme;

/// Where a shadow goes, in screen pixels.
#[derive(Debug, Clone, Copy)]
pub struct Shade {
    pub pane: RectPx,
    pub radius: f32,
    /// Pixels per unscaled design DIP.
    pub scale: f32,
    pub opacity: f32,
    /// The shadow never leaves this rectangle: the monitor, without a taskbar
    /// that is always visible.
    pub screen: RectPx,
}

/// How far a shadow reaches beyond its pane, in pixels.
fn reach(scale: f32) -> i32 {
    ((theme::SHADOW_BLUR + theme::SHADOW_OFFSET_Y) * scale).ceil() as i32
}

/// The window that holds the whole shadow of a pane.
fn window_bounds(shade: &Shade) -> RectPx {
    let reach = reach(shade.scale);
    RectPx::new(
        (shade.pane.left - reach).max(shade.screen.left),
        (shade.pane.top - reach).max(shade.screen.top),
        (shade.pane.right + reach).min(shade.screen.right),
        (shade.pane.bottom + reach).min(shade.screen.bottom),
    )
}

pub struct PaneShadow {
    bounds: RectPx,
    visual: SpriteVisual,
    shadow: DropShadow,
    shape: ShapeVisual,
    geometry: CompositionRoundedRectangleGeometry,
    mask: CompositionVisualSurface,
    _target: DesktopWindowTarget,
    window: OverlayWindow,
}

impl PaneShadow {
    pub fn new(compositor: &Compositor, queue: Rc<EventQueue>) -> Result<Self> {
        let window = OverlayWindow::click_through(queue)?;
        let target = create_window_target(compositor, window.hwnd())?;

        // A rounded rectangle that is never shown, only used as a mask.
        let geometry = compositor.CreateRoundedRectangleGeometry()?;
        let sprite = compositor.CreateSpriteShapeWithGeometry(&geometry)?;
        let opaque = Color {
            A: 255,
            ..Default::default()
        };
        sprite.SetFillBrush(&compositor.CreateColorBrushWithColor(opaque)?)?;
        let shape = compositor.CreateShapeVisual()?;
        shape.Shapes()?.Append(&sprite)?;
        let mask = compositor.CreateVisualSurface()?;
        mask.SetSourceVisual(&shape)?;
        let mask_brush = compositor.CreateSurfaceBrushWithSurface(&mask)?;
        mask_brush.SetStretch(CompositionStretch::Fill)?;

        let shadow = compositor.CreateDropShadow()?;
        shadow.SetColor(Color {
            A: 255,
            ..Default::default()
        })?;
        shadow.SetMask(&mask_brush)?;
        // The visual has no brush of its own, so only its shadow is drawn.
        let visual = compositor.CreateSpriteVisual()?;
        visual.SetShadow(&shadow)?;
        target.SetRoot(&visual)?;
        Ok(Self {
            bounds: RectPx::default(),
            visual,
            shadow,
            shape,
            geometry,
            mask,
            _target: target,
            window,
        })
    }

    pub fn hwnd(&self) -> HWND {
        self.window.hwnd()
    }

    pub fn place_below(&self, above: HWND) {
        self.window.place_below(above);
    }

    /// Moves the shadow behind a pane and shows it.
    fn show(&mut self, shade: &Shade) -> Result<()> {
        let bounds = window_bounds(shade);
        let pane = shade.pane.offset(-bounds.left, -bounds.top);
        if pane.width() <= 0 || pane.height() <= 0 || bounds.width() <= 0 || bounds.height() <= 0 {
            self.hide();
            return Ok(());
        }
        let size = Vector2 {
            X: pane.width() as f32,
            Y: pane.height() as f32,
        };
        self.geometry.SetSize(size)?;
        self.geometry.SetCornerRadius(Vector2 {
            X: shade.radius,
            Y: shade.radius,
        })?;
        self.shape.SetSize(size)?;
        self.mask.SetSourceSize(size)?;
        self.visual.SetSize(size)?;
        self.visual.SetOffset(Vector3 {
            X: pane.left as f32,
            Y: pane.top as f32,
            Z: 0.0,
        })?;
        self.shadow
            .SetBlurRadius(theme::SHADOW_BLUR * shade.scale)?;
        self.shadow.SetOffset(Vector3 {
            X: 0.0,
            Y: theme::SHADOW_OFFSET_Y * shade.scale,
            Z: 0.0,
        })?;
        self.shadow
            .SetOpacity(theme::SHADOW.a * shade.opacity.clamp(0.0, 1.0))?;

        if self.bounds != bounds {
            self.bounds = bounds;
            self.window.move_to(&bounds);
        }
        // The glass is translucent and must not darken in its own shadow. The
        // hole ends one pixel inside the pane, below its opaque edge.
        let hole = RectPx::new(pane.left + 1, pane.top + 1, pane.right - 1, pane.bottom - 1);
        let radius = (shade.radius as i32 - 1).max(0);
        self.window
            .set_region_around((bounds.width(), bounds.height()), hole, radius);
        self.window.set_visible(true);
        Ok(())
    }

    /// Shows the shadow, or none at all when that fails: a pane without a shadow
    /// is still a pane, but an outdated shadow is a ghost.
    pub fn show_or_hide(&mut self, shade: &Shade) {
        if let Err(error) = self.show(shade) {
            tracing::warn!(%error, "cannot draw the shadow");
            self.hide();
        }
    }

    pub fn hide(&mut self) {
        self.window.set_visible(false);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::platform::{live_test_lock, OleGuard};
    use crate::ui::compositor::Renderer;
    use windows::Win32::Foundation::POINT;
    use windows::Win32::UI::WindowsAndMessaging::WindowFromPoint;

    const SCREEN: RectPx = RectPx::new(0, 0, 1920, 1200);

    fn shade(pane: RectPx, scale: f32) -> Shade {
        Shade {
            pane,
            radius: 20.0 * scale,
            scale,
            opacity: 1.0,
            screen: SCREEN,
        }
    }

    #[test]
    fn the_window_holds_the_whole_blur_and_stays_on_the_monitor() {
        let pane = RectPx::new(800, 1000, 1100, 1062);
        assert_eq!(
            window_bounds(&shade(pane, 1.0)),
            RectPx::new(776, 976, 1124, 1086)
        );
        // 100 %, 125 % and 150 %: the reach grows with the DPI.
        for (scale, reach) in [(1.0, 24), (1.25, 30), (1.5, 36)] {
            let bounds = window_bounds(&shade(pane, scale));
            assert_eq!(pane.left - bounds.left, reach);
            assert_eq!(bounds.bottom - pane.bottom, reach);
        }
        let low = window_bounds(&shade(RectPx::new(800, 1128, 1100, 1190), 1.0));
        assert_eq!(low.bottom, 1200);
        let corner = window_bounds(&shade(RectPx::new(4, 4, 60, 60), 1.0));
        assert_eq!((corner.left, corner.top), (0, 0));
    }

    /// The dock rests 10 DIPs above the taskbar, closer than its shadow reaches.
    #[test]
    fn the_shadow_ends_at_a_visible_taskbar() {
        for (scale, taskbar_top) in [(1.0, 1152), (1.25, 1140), (1.5, 1128)] {
            let bottom = taskbar_top - (theme::DOCK_BOTTOM_MARGIN * scale).round() as i32;
            let shade = Shade {
                screen: RectPx {
                    bottom: taskbar_top,
                    ..SCREEN
                },
                ..shade(RectPx::new(800, bottom - 62, 1100, bottom), scale)
            };
            assert_eq!(window_bounds(&shade).bottom, taskbar_top);
            assert!(
                window_bounds(&shade).top < shade.pane.top,
                "not cut elsewhere"
            );
        }
    }

    #[test]
    fn clicks_pass_through_the_shadow() {
        let _live = live_test_lock();
        let _ole = OleGuard::new().unwrap();
        let renderer = Renderer::new().unwrap();
        let mut shadow = renderer.create_shadow(Rc::default()).unwrap();
        let pane = RectPx::new(300, 300, 500, 362);
        let hit = |x, y| unsafe { WindowFromPoint(POINT { x, y }) };
        shadow.show(&shade(pane, 1.0)).unwrap();
        assert!(shadow.window.is_visible());
        for (x, y) in [(400, 370), (290, 330), (400, 330)] {
            assert_ne!(hit(x, y), shadow.hwnd(), "{x},{y}");
        }
        shadow.hide();
        assert!(!shadow.window.is_visible());
        shadow.show(&shade(RectPx::default(), 1.0)).unwrap();
        assert!(!shadow.window.is_visible(), "no pane, no shadow");
    }
}
