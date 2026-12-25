//! The soft shadow around the glass panes of one window.
//!
//! It lives in a window of its own. Inside the window of the panes it would need
//! a larger window region, and that region would swallow clicks meant for the
//! windows around them. The shadow window lets every click through.
//!
//! The panes of a window share one mask, which has a shape for each of them. So
//! every card of a panel casts its own shadow, and nothing gets darker where two
//! shadows meet.
//!
//! While music bends the glass of the dock, the shadow has the same shape. The region of
//! the window is too coarse for that and changes too late, so the part of the shadow that
//! is behind the bent glass is cut out by the composition, together with the glass.

use std::rc::Rc;

use windows::core::Result;
use windows::Win32::Foundation::HWND;
use windows::UI::Color;
use windows::UI::Composition::Desktop::DesktopWindowTarget;
use windows::UI::Composition::{
    CompositionClip, CompositionGeometricClip, CompositionSpriteShape, CompositionStretch,
    CompositionVisualSurface, Compositor, ContainerVisual, DropShadow, ShapeVisual, SpriteVisual,
};
use windows_numerics::{Vector2, Vector3};

use crate::core::geometry::RectPx;
use crate::platform::window::{EventQueue, Hole, OverlayWindow};
use crate::ui::compositor::create_window_target;
use crate::ui::glass_shape::GlassShape;
use crate::ui::theme;

const BLACK: Color = Color {
    A: 255,
    R: 0,
    G: 0,
    B: 0,
};

/// How far a pane seems to float above the desktop, in DIPs at scale 1.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Depth {
    pub blur: f32,
    pub offset_y: f32,
    pub opacity: f32,
}

impl Depth {
    /// A large pane that stands alone.
    pub const PANE: Self = Self {
        blur: theme::SHADOW_BLUR,
        offset_y: theme::SHADOW_OFFSET_Y,
        opacity: theme::SHADOW_OPACITY,
    };
    /// One of several cards that stand close together.
    pub const TILE: Self = Self {
        blur: theme::SHADOW_BLUR_TILE,
        offset_y: theme::SHADOW_OFFSET_Y_TILE,
        opacity: theme::SHADOW_OPACITY_TILE,
    };

    /// How far a shadow reaches beyond its pane, in pixels.
    fn reach(&self, scale: f32) -> i32 {
        ((self.blur + self.offset_y) * scale).ceil() as i32
    }
}

/// Glass whose upper edge is bent, and where its canvas begins on the screen.
#[derive(Clone, Copy)]
pub struct Bent<'a> {
    pub shape: &'a GlassShape,
    pub canvas: (i32, i32),
}

/// Where a shadow goes, in screen pixels.
#[derive(Debug, Clone)]
pub struct Shade {
    /// Each pane with the radius of its corners.
    pub panes: Vec<(RectPx, f32)>,
    /// How far the glass may rise above its panes at times. The window always has the room
    /// for that, because it cannot grow in the same frame as the glass.
    pub rise: i32,
    pub depth: Depth,
    /// Pixels per unscaled design DIP.
    pub scale: f32,
    pub opacity: f32,
    /// The shadow never leaves this rectangle: the monitor, without a taskbar
    /// that is always visible.
    pub screen: RectPx,
}

impl Shade {
    /// The rectangle around all panes, with the room above them. Empty without any.
    fn extent(&self) -> RectPx {
        let panes = self.panes.iter().map(|(pane, _)| RectPx {
            top: pane.top - self.rise,
            ..*pane
        });
        panes.reduce(RectPx::union).unwrap_or_default()
    }

    /// The window that holds the whole shadow.
    fn window_bounds(&self) -> RectPx {
        let (extent, reach) = (self.extent(), self.depth.reach(self.scale));
        RectPx::new(
            (extent.left - reach).max(self.screen.left),
            (extent.top - reach).max(self.screen.top),
            (extent.right + reach).min(self.screen.right),
            (extent.bottom + reach).min(self.screen.bottom),
        )
    }

    /// The shape of the mask: every pane, relative to the extent.
    fn outline(&self) -> Vec<(RectPx, f32)> {
        let extent = self.extent();
        let relative = |(pane, radius): &(RectPx, f32)| {
            let pane = pane.offset(-extent.left, -extent.top);
            (pane, *radius)
        };
        self.panes.iter().map(relative).collect()
    }

    /// Where the shadow window lets the desktop through. The glass is translucent
    /// and must not darken in a shadow below it. Each hole ends one pixel inside
    /// its pane, below the edge.
    fn holes(&self) -> Vec<Hole> {
        let bounds = self.window_bounds();
        let hole = |(pane, radius): &(RectPx, f32)| {
            let pane = pane.offset(-bounds.left, -bounds.top);
            let inside = RectPx::new(pane.left + 1, pane.top + 1, pane.right - 1, pane.bottom - 1);
            (inside, (*radius as i32 - 1).max(0))
        };
        self.panes.iter().map(hole).collect()
    }
}

/// What makes the shadow bend together with the glass.
struct Bend {
    /// Belongs to the mask.
    shape: CompositionSpriteShape,
    /// Leaves out what is behind the glass.
    clip: CompositionGeometricClip,
}

pub struct PaneShadow {
    compositor: Compositor,
    bounds: RectPx,
    root: ContainerVisual,
    visual: SpriteVisual,
    shadow: DropShadow,
    /// Never shown, only used as a mask: one opaque shape for each pane.
    shapes: ShapeVisual,
    /// The panes that `shapes` stands for, relative to their extent.
    outline: Vec<(RectPx, f32)>,
    /// Only while the glass is bent.
    bend: Option<Bend>,
    mask: CompositionVisualSurface,
    _target: DesktopWindowTarget,
    window: OverlayWindow,
}

impl PaneShadow {
    pub fn new(compositor: &Compositor, queue: Rc<EventQueue>) -> Result<Self> {
        let window = OverlayWindow::click_through(queue)?;
        let target = create_window_target(compositor, window.hwnd())?;

        let shapes = compositor.CreateShapeVisual()?;
        let mask = compositor.CreateVisualSurface()?;
        mask.SetSourceVisual(&shapes)?;
        let mask_brush = compositor.CreateSurfaceBrushWithSurface(&mask)?;
        mask_brush.SetStretch(CompositionStretch::Fill)?;

        let shadow = compositor.CreateDropShadow()?;
        shadow.SetColor(BLACK)?;
        shadow.SetMask(&mask_brush)?;
        // The visual has no brush of its own, so only its shadow is drawn.
        let visual = compositor.CreateSpriteVisual()?;
        visual.SetShadow(&shadow)?;
        let root = compositor.CreateContainerVisual()?;
        root.Children()?.InsertAtTop(&visual)?;
        target.SetRoot(&root)?;
        Ok(Self {
            compositor: compositor.clone(),
            bounds: RectPx::default(),
            root,
            visual,
            shadow,
            shapes,
            outline: Vec::new(),
            bend: None,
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

    /// Makes the mask consist of the given panes.
    fn set_outline(&mut self, outline: Vec<(RectPx, f32)>, size: Vector2) -> Result<()> {
        if self.outline == outline {
            return Ok(());
        }
        // A failure below must not leave an outline that seems to be finished.
        self.outline.clear();
        self.straighten()?;
        let shapes = self.shapes.Shapes()?;
        shapes.Clear()?;
        let opaque = self.compositor.CreateColorBrushWithColor(BLACK)?;
        for (pane, radius) in &outline {
            let geometry = self.compositor.CreateRoundedRectangleGeometry()?;
            geometry.SetSize(Vector2 {
                X: pane.width() as f32,
                Y: pane.height() as f32,
            })?;
            geometry.SetCornerRadius(Vector2 {
                X: *radius,
                Y: *radius,
            })?;
            let shape = self.compositor.CreateSpriteShapeWithGeometry(&geometry)?;
            shape.SetFillBrush(&opaque)?;
            shape.SetOffset(Vector2 {
                X: pane.left as f32,
                Y: pane.top as f32,
            })?;
            shapes.Append(&shape)?;
        }
        self.shapes.SetSize(size)?;
        self.mask.SetSourceSize(size)?;
        self.visual.SetSize(size)?;
        self.outline = outline;
        Ok(())
    }

    /// Gives the shadow the shape of bent glass. It follows every change of it by itself.
    /// `extent` is where the mask is on the screen.
    fn bend(&mut self, glass: Bent, extent: &RectPx) -> Result<()> {
        let bend = match self.bend.take() {
            Some(bend) => bend,
            None => {
                let (new, shape) = (&self.compositor, glass.shape);
                let bend = Bend {
                    shape: new.CreateSpriteShapeWithGeometry(&shape.glass)?,
                    clip: new.CreateGeometricClipWithGeometry(&shape.outside)?,
                };
                let opaque = new.CreateColorBrushWithColor(BLACK)?;
                bend.shape.SetFillBrush(&opaque)?;
                self.shapes.Shapes()?.Append(&bend.shape)?;
                self.root.SetClip(&bend.clip)?;
                bend
            }
        };
        let from = |place: &RectPx| Vector2 {
            X: (glass.canvas.0 - place.left) as f32,
            Y: (glass.canvas.1 - place.top) as f32,
        };
        bend.shape.SetOffset(from(extent))?;
        bend.clip.SetOffset(from(&self.bounds))?;
        self.bend = Some(bend);
        Ok(())
    }

    /// The glass is not bent any more.
    fn straighten(&mut self) -> Result<()> {
        if self.bend.take().is_some() {
            self.root.SetClip(None::<&CompositionClip>)?;
            // It was added after the panes.
            self.shapes.Shapes()?.RemoveAtEnd()?;
        }
        Ok(())
    }

    /// Moves the shadow behind the panes and shows it.
    fn show(&mut self, shade: &Shade, glass: Option<Bent>) -> Result<()> {
        let (extent, bounds) = (shade.extent(), shade.window_bounds());
        let is_empty = |rect: &RectPx| rect.width() <= 0 || rect.height() <= 0;
        if is_empty(&extent) || is_empty(&bounds) {
            self.hide();
            return Ok(());
        }
        let size = Vector2 {
            X: extent.width() as f32,
            Y: extent.height() as f32,
        };
        self.set_outline(shade.outline(), size)?;
        self.visual.SetOffset(Vector3 {
            X: (extent.left - bounds.left) as f32,
            Y: (extent.top - bounds.top) as f32,
            Z: 0.0,
        })?;
        self.shadow.SetBlurRadius(shade.depth.blur * shade.scale)?;
        self.shadow.SetOffset(Vector3 {
            X: 0.0,
            Y: shade.depth.offset_y * shade.scale,
            Z: 0.0,
        })?;
        self.shadow
            .SetOpacity(shade.depth.opacity * shade.opacity.clamp(0.0, 1.0))?;

        if self.bounds != bounds {
            self.bounds = bounds;
            self.window.move_to(&bounds);
        }
        match glass {
            Some(glass) => self.bend(glass, &extent)?,
            None => self.straighten()?,
        }
        self.window
            .set_region_around((bounds.width(), bounds.height()), shade.holes());
        self.window.set_visible(true);
        Ok(())
    }

    /// Shows the shadow, or none at all when that fails: a pane without a shadow
    /// is still a pane, but an outdated shadow is a ghost. Returns whether its window has
    /// another shape or place now.
    pub fn show_or_hide(&mut self, shade: &Shade, glass: Option<Bent>) -> bool {
        let is_new = (self.bounds, &self.outline) != (shade.window_bounds(), &shade.outline());
        if let Err(error) = self.show(shade, glass) {
            tracing::warn!(%error, "cannot draw the shadow");
            self.hide();
        }
        is_new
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
            panes: vec![(pane, 20.0 * scale)],
            rise: 0,
            depth: Depth::PANE,
            scale,
            opacity: 1.0,
            screen: SCREEN,
        }
    }

    #[test]
    fn the_window_holds_the_whole_blur_and_stays_on_the_monitor() {
        let pane = RectPx::new(800, 1000, 1100, 1062);
        assert_eq!(
            shade(pane, 1.0).window_bounds(),
            RectPx::new(776, 976, 1124, 1086)
        );
        // 100 %, 125 % and 150 %: the reach grows with the DPI.
        for (scale, reach) in [(1.0, 24), (1.25, 30), (1.5, 36)] {
            let bounds = shade(pane, scale).window_bounds();
            assert_eq!(pane.left - bounds.left, reach);
            assert_eq!(bounds.bottom - pane.bottom, reach);
        }
        let corner = shade(RectPx::new(4, 4, 60, 60), 1.0).window_bounds();
        assert_eq!((corner.left, corner.top), (0, 0));
        // At every `bottom_margin_dip`, the shadow ends at the edge of the screen.
        for margin in 0..=24 {
            let dock = RectPx::new(800, 1138 - margin, 1100, 1200 - margin);
            let bounds = shade(dock, 1.0).window_bounds();
            assert_eq!(bounds, RectPx::new(776, 1114 - margin, 1124, 1200));
        }
    }

    #[test]
    fn neighbors_share_one_window() {
        let (dock, island) = (
            RectPx::new(600, 1132, 1100, 1194),
            RectPx::new(1110, 1132, 1240, 1194),
        );
        let mut both = shade(dock, 1.0);
        both.panes.push((island, 20.0));
        assert_eq!(both.extent(), RectPx::new(600, 1132, 1240, 1194));
        assert_eq!(both.window_bounds(), RectPx::new(576, 1108, 1264, 1200));
        both.panes.clear();
        assert_eq!(both.extent(), RectPx::default());
    }

    /// The cards of the Control Center: a capsule above two squircles.
    #[test]
    fn every_card_casts_its_own_tight_shadow() {
        let cards = [
            (RectPx::new(800, 600, 1148, 644), 22.0),
            (RectPx::new(800, 652, 970, 708), 18.0),
            (RectPx::new(978, 652, 1148, 708), 18.0),
        ];
        let panel = Shade {
            panes: cards.to_vec(),
            rise: 0,
            depth: Depth::TILE,
            scale: 1.0,
            opacity: 1.0,
            screen: SCREEN,
        };
        // The mask has the shape of the cards, not that of a box around them.
        assert_eq!(
            panel.outline(),
            [
                (RectPx::new(0, 0, 348, 44), 22.0),
                (RectPx::new(0, 52, 170, 108), 18.0),
                (RectPx::new(178, 52, 348, 108), 18.0),
            ]
        );
        // Each card has a hole of its own. The gaps belong to the shadow.
        let holes = panel.holes();
        assert_eq!(holes.len(), cards.len());
        let bounds = panel.window_bounds();
        let is_open = |x: i32, y: i32| {
            let (x, y) = (x - bounds.left, y - bounds.top);
            holes.iter().any(|(hole, _)| hole.contains(x, y))
        };
        for (card, radius) in cards {
            assert!(is_open(
                (card.left + card.right) / 2,
                (card.top + card.bottom) / 2
            ));
            assert!(is_open(card.left + 1, card.top + 1) && !is_open(card.left, card.top));
            assert!(holes.iter().any(|(_, hole)| *hole == radius as i32 - 1));
        }
        for (x, y) in [(900, 648), (974, 680), (974, 648), (799, 620)] {
            assert!(!is_open(x, y), "{x},{y}");
        }
        assert_eq!(bounds, RectPx::new(790, 590, 1158, 718), "tight");
    }

    #[test]
    fn the_shadows_match_the_design_tokens() {
        let look = |depth: Depth| (depth.blur, depth.offset_y, depth.opacity);
        assert_eq!(look(Depth::PANE), (18.0, 6.0, 0.30));
        assert_eq!(look(Depth::TILE), (8.0, 2.0, 0.20));
    }

    /// The dock rests 10 DIPs above the taskbar, closer than its shadow reaches.
    #[test]
    fn the_shadow_ends_at_a_visible_taskbar() {
        for (scale, taskbar_top) in [(1.0, 1152), (1.25, 1140), (1.5, 1128)] {
            let bottom = taskbar_top - (theme::TASKBAR_CLEARANCE * scale).round() as i32;
            let shade = Shade {
                screen: RectPx {
                    bottom: taskbar_top,
                    ..SCREEN
                },
                ..shade(RectPx::new(800, bottom - 62, 1100, bottom), scale)
            };
            assert_eq!(shade.window_bounds().bottom, taskbar_top);
            assert!(shade.window_bounds().top < bottom - 62, "not cut elsewhere");
        }
    }

    /// Otherwise the window would have to grow while the glass begins to move, and Windows
    /// does that a moment later.
    #[test]
    fn there_is_always_room_for_the_shadow_of_a_wave() {
        let dock = RectPx::new(600, 1087, 1208, 1142);
        let flat = shade(dock, 0.88);
        let wave = Shade {
            rise: 26,
            ..flat.clone()
        };
        let (before, after) = (flat.window_bounds(), wave.window_bounds());
        assert_eq!(after.top, before.top - 26);
        assert_eq!(RectPx { top: 0, ..after }, RectPx { top: 0, ..before });
        // The pane keeps its place on the screen, and so does the hole for its glass.
        assert_eq!(wave.outline(), [(RectPx::new(0, 26, 608, 81), 17.6)]);
        let hole = |shade: &Shade| {
            let bounds = shade.window_bounds();
            shade.holes()[0].0.offset(bounds.left, bounds.top)
        };
        assert_eq!(hole(&wave), hole(&flat));
    }

    #[test]
    fn the_shadow_bends_with_the_glass_and_becomes_straight_again() {
        let _live = live_test_lock();
        let _ole = OleGuard::new().unwrap();
        let renderer = Renderer::new().unwrap();
        let mut shadow = renderer.create_shadow(Rc::default()).unwrap();
        let factory = renderer.factory().unwrap();
        let shape = GlassShape::new(renderer.compositor(), factory).unwrap();
        let canvas = (0, 980);
        let bent = Some(Bent {
            shape: &shape,
            canvas,
        });
        let mut dock = shade(RectPx::new(600, 1087, 1208, 1142), 0.88);
        dock.rise = 26;
        let shapes = |shadow: &PaneShadow| shadow.shapes.Shapes().unwrap().Size().unwrap();
        for _ in 0..2 {
            shadow.show_or_hide(&dock, bent);
            assert_eq!(shapes(&shadow), 2, "the pane and the wave");
            // Both have the coordinates of the canvas, wherever the mask and the window are.
            let bend = shadow.bend.as_ref().unwrap();
            let (extent, bounds) = (dock.extent(), dock.window_bounds());
            for (offset, place) in [
                (bend.shape.Offset().unwrap(), extent),
                (bend.clip.Offset().unwrap(), bounds),
            ] {
                let origin = (place.left as f32 + offset.X, place.top as f32 + offset.Y);
                assert_eq!(origin, (canvas.0 as f32, canvas.1 as f32));
            }
            assert!(shadow.root.Clip().is_ok());
            // An app starts while the music plays.
            dock.panes[0].0.left -= 26;
            assert!(shadow.show_or_hide(&dock, bent), "it has another shape");
            assert_eq!(shapes(&shadow), 2);
            shadow.show_or_hide(&dock, None);
            assert_eq!(shapes(&shadow), 1);
            assert!(shadow.root.Clip().is_err() && shadow.bend.is_none());
        }
    }

    #[test]
    fn clicks_pass_through_the_shadow() {
        let _live = live_test_lock();
        let _ole = OleGuard::new().unwrap();
        let renderer = Renderer::new().unwrap();
        let mut shadow = renderer.create_shadow(Rc::default()).unwrap();
        let mut pair = shade(RectPx::new(300, 300, 500, 362), 1.0);
        pair.panes.push((RectPx::new(510, 300, 600, 362), 20.0));
        let hit = |x, y| unsafe { WindowFromPoint(POINT { x, y }) };
        shadow.show(&pair, None).unwrap();
        assert!(shadow.window.is_visible());
        assert_eq!(shadow.outline, pair.outline());
        for (x, y) in [(400, 370), (290, 330), (400, 330), (505, 330)] {
            assert_ne!(hit(x, y), shadow.hwnd(), "{x},{y}");
        }
        pair.panes.pop();
        shadow.show(&pair, None).unwrap();
        assert_eq!(shadow.outline, [(RectPx::new(0, 0, 200, 62), 20.0)]);
        shadow.hide();
        assert!(!shadow.window.is_visible());
        shadow.show(&shade(RectPx::default(), 1.0), None).unwrap();
        assert!(!shadow.window.is_visible(), "no pane, no shadow");
    }
}
