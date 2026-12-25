//! The glass of the dock while music bends its upper edge.
//!
//! Windows shows nothing of a window outside of its region, and the region of the dock
//! ends at its pills: what is above them belongs to the app there, with every click. So
//! the bent glass has a window of its own, which lets all clicks through. It is directly
//! below that of the dock, whose icons and names are therefore always in front.
//!
//! It holds all of the glass and not only the wave, and the dock shows none of its own
//! meanwhile. Two panes that meet at the upper edge of a pill never look like one: each
//! blurs what is behind it up to its own border, and above text there is a fold where they
//! touch. This way, there is one blur, one tint and one outline.

use std::rc::Rc;

use windows::core::{Interface, Result};
use windows::Win32::Foundation::HWND;
use windows::UI::Composition::Desktop::DesktopWindowTarget;
use windows::UI::Composition::{
    CompositionBrush, CompositionMappingMode, CompositionSpriteShape, Compositor, ContainerVisual,
    ShapeVisual, SpriteVisual,
};
use windows_numerics::{Vector2, Vector3};

use crate::core::geometry::{RectF, RectPx};
use crate::platform::window::{EventQueue, OverlayWindow};
use crate::ui::compositor::{color, create_window_target, Renderer};
use crate::ui::glass_effect::FrostBrush;
use crate::ui::glass_shape::GlassShape;
use crate::ui::shadow::Bent;
use crate::ui::theme::{self, ColorRgba};
use crate::ui::wave::{self, Body, Scene};

/// What the glass of the dock looks like, and where it is. The wave changes nothing of it.
#[derive(Debug, Clone, PartialEq)]
struct Look {
    /// In pixels of the canvas.
    pills: Vec<RectF>,
    /// The room that the wave needs above them, and the width of a line.
    rise: f32,
    line: f32,
    tint: ColorRgba,
    /// In pixels. `None` where glass is opaque.
    blur: Option<f32>,
}

/// It exists only while music plays. Fields drop in order: the window goes last.
pub struct WaveWindow {
    compositor: Compositor,
    shape: GlassShape,
    /// Everything that can be seen.
    root: ContainerVisual,
    /// Cut along the shape: the blurred desktop, its tint, and the light in it.
    glass: ContainerVisual,
    /// The two lines on the upper edge of each pill.
    rim: ShapeVisual,
    lines: [CompositionSpriteShape; 2],
    /// `None` where the effect does not exist.
    frost: Option<FrostBrush>,
    look: Option<Look>,
    is_up: bool,
    /// The canvas of the dock on the screen.
    bounds: RectPx,
    _target: DesktopWindowTarget,
    window: OverlayWindow,
}

impl WaveWindow {
    /// Opens the window below that of the dock. It shows nothing before the first `show`,
    /// because a new window needs a moment to appear. The glass of the dock must not go
    /// before this one is there.
    pub fn new(
        renderer: &Renderer,
        canvas: RectPx,
        dock: HWND,
        queue: Rc<EventQueue>,
    ) -> Result<Self> {
        let mut window = OverlayWindow::click_through(queue)?;
        let compositor = renderer.compositor();
        let target = create_window_target(compositor, window.hwnd())?;
        let root = compositor.CreateContainerVisual()?;
        root.SetIsVisible(false)?;
        target.SetRoot(&root)?;

        let shape = GlassShape::new(compositor, renderer.factory()?)?;
        let glass = compositor.CreateContainerVisual()?;
        glass.SetClip(&compositor.CreateGeometricClipWithGeometry(&shape.glass)?)?;
        let rim = compositor.CreateShapeVisual()?;
        let line = |index: usize| compositor.CreateSpriteShapeWithGeometry(&shape.rim[index]);
        let lines = [line(0)?, line(1)?];
        for line in &lines {
            rim.Shapes()?.Append(line)?;
        }
        root.Children()?.InsertAtTop(&glass)?;
        root.Children()?.InsertAtTop(&rim)?;

        window.move_to(&canvas);
        window.place_below(dock);
        window.set_visible(true);
        Ok(Self {
            compositor: compositor.clone(),
            shape,
            root,
            glass,
            rim,
            lines,
            frost: renderer.frost_brush(),
            look: None,
            is_up: false,
            bounds: canvas,
            _target: target,
            window,
        })
    }

    /// Shows the glass of the dock with this shape. The dock must not show its own in the
    /// same frame.
    pub fn show(
        &mut self,
        renderer: &Renderer,
        canvas: RectPx,
        scene: &Scene,
        bodies: &[Body],
    ) -> Result<()> {
        let line = scene.dpi_scale.round().max(1.0);
        let (tint, blur) = renderer.dock_glass(scene.dpi_scale);
        self.shape.bend(bodies, line)?;
        self.arrange(Look {
            pills: scene.pills_px(),
            rise: wave::rise(scene.pixels()),
            line,
            tint,
            blur,
        })?;
        if self.bounds != canvas {
            self.bounds = canvas;
            self.window.move_to(&canvas);
        }
        if !self.is_up {
            self.root.SetIsVisible(true)?;
            self.is_up = true;
        }
        Ok(())
    }

    /// Shows nothing any more, because the glass of the dock is flat again. Returns whether
    /// it has shown something.
    pub fn rest(&mut self) -> bool {
        let _ = self.root.SetIsVisible(false);
        std::mem::take(&mut self.is_up)
    }

    /// Whether it shows the glass of the dock right now.
    pub fn is_up(&self) -> bool {
        self.is_up
    }

    /// Whether the glass is where the dock is.
    pub fn is_at(&self, canvas: RectPx, scene: &Scene) -> bool {
        let look = self.look.as_ref();
        self.bounds == canvas && look.is_some_and(|look| look.pills == scene.pills_px())
    }

    /// The shape for the shadow of the glass, while it is bent.
    pub fn bent(&self) -> Option<Bent<'_>> {
        self.is_up.then_some(Bent {
            shape: &self.shape,
            canvas: (self.bounds.left, self.bounds.top),
        })
    }

    pub fn hwnd(&self) -> HWND {
        self.window.hwnd()
    }

    pub fn place_below(&self, above: HWND) {
        self.window.place_below(above);
    }

    /// Makes the glass and its rim look like those of the dock at rest.
    fn arrange(&mut self, look: Look) -> Result<()> {
        if self.look.as_ref() == Some(&look) {
            return Ok(());
        }
        // A failure below must not leave a look that seems to be finished.
        self.look = None;
        let Some(row) = look.pills.iter().copied().reduce(RectF::union) else {
            return Ok(());
        };
        let top = row.y - look.rise;
        let layers = self.glass.Children()?;
        layers.RemoveAll()?;
        if let (Some(frost), Some(blur)) = (&self.frost, look.blur) {
            frost.set_blur(blur)?;
            for pill in &look.pills {
                // It ends where the pane of the dock ends as well, and blurs the same there.
                let area = RectF::new(pill.x, top, pill.w, pill.bottom() - top);
                layers.InsertAtTop(&self.sprite(&area, &frost.as_brush()?)?)?;
            }
        }
        let tint = self
            .compositor
            .CreateColorBrushWithColor(color(look.tint))?;
        let all = RectF::new(row.x, top, row.w, row.bottom() - top);
        layers.InsertAtTop(&self.sprite(&all, &tint.cast()?)?)?;
        let above = RectF::new(row.x, top, row.w, look.rise);
        let sheen = self.light(theme::GLASS_SHEEN, &row, look.rise, 0.0)?;
        layers.InsertAtTop(&self.sprite(&above, &sheen)?)?;

        let dark = color(theme::GLASS_EDGE_DARK);
        let dark = self.compositor.CreateColorBrushWithColor(dark)?;
        let bright = self.light(theme::GLASS_RIM, &row, look.rise, top)?;
        for (line, brush) in self.lines.iter().zip([dark.cast()?, bright]) {
            line.SetStrokeBrush(&brush)?;
            line.SetStrokeThickness(look.line)?;
            line.SetOffset(Vector2 { X: -row.x, Y: -top })?;
        }
        // Where the wave is low, a part of the rim is below the upper edge of the pill.
        let depth = 3.0 * look.line;
        place(&self.rim, &RectF::new(row.x, top, row.w, look.rise + depth))?;
        self.look = Some(look);
        Ok(())
    }

    fn sprite(&self, area: &RectF, brush: &CompositionBrush) -> Result<SpriteVisual> {
        let sprite = self.compositor.CreateSpriteVisual()?;
        sprite.SetBrush(brush)?;
        place(&sprite, area)?;
        Ok(sprite)
    }

    /// Light that goes on above a pill just as it gets brighter from the middle of the pill
    /// to its upper edge. The gradient has no beginning there that could be seen. It starts
    /// at `top` in the coordinates of what it is for.
    fn light(
        &self,
        colors: [ColorRgba; 3],
        pill: &RectF,
        rise: f32,
        top: f32,
    ) -> Result<CompositionBrush> {
        let [edge, middle, _] = colors;
        let half = pill.h / 2.0;
        let highest = edge.a + (edge.a - middle.a) * rise / half;
        let brush = self.compositor.CreateLinearGradientBrush()?;
        brush.SetMappingMode(CompositionMappingMode::Absolute)?;
        brush.SetStartPoint(Vector2 { X: 0.0, Y: top })?;
        brush.SetEndPoint(Vector2 {
            X: 0.0,
            Y: top + rise + half,
        })?;
        for (offset, value) in [(0.0, edge.with_alpha(highest)), (1.0, middle)] {
            let compositor = &self.compositor;
            let stop =
                compositor.CreateColorGradientStopWithOffsetAndColor(offset, color(value))?;
            brush.ColorStops()?.Append(&stop)?;
        }
        brush.cast()
    }
}

fn place(visual: &impl Interface, area: &RectF) -> Result<()> {
    let visual: windows::UI::Composition::Visual = visual.cast()?;
    visual.SetOffset(Vector3 {
        X: area.x,
        Y: area.y,
        Z: 0.0,
    })?;
    visual.SetSize(Vector2 {
        X: area.w,
        Y: area.h,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::events::Surface;
    use crate::core::spectrum::{Ripple, BANDS};
    use crate::platform::{live_test_lock, OleGuard};
    use windows::Win32::Foundation::POINT;
    use windows::Win32::UI::WindowsAndMessaging::{
        GetWindow, IsWindow, WindowFromPoint, GW_HWNDNEXT,
    };

    /// The canvas of a dock on the screen, and its two pills.
    const CANVAS: RectPx = RectPx::new(200, 500, 1000, 640);
    const PILLS: [RectF; 2] = [
        RectF::new(40.0, 70.0, 420.0, 62.0),
        RectF::new(470.0, 70.0, 180.0, 62.0),
    ];

    fn scene(dpi_scale: f32) -> Scene {
        Scene {
            pills: PILLS.to_vec(),
            scale: 1.0,
            dpi_scale,
            room: 1.0,
        }
    }

    fn loud(scene: &Scene) -> Vec<Body> {
        let ripple = Ripple {
            bands: [1.0; BANDS],
            time: 1.0,
        };
        wave::bodies(&ripple, scene).unwrap()
    }

    /// The region of the dock does not know the wave, and the window of the glass takes no
    /// click: not above a pill, not between two of them, and not on them either.
    #[test]
    fn clicks_pass_through_the_wave_to_the_app_below() {
        let _live = live_test_lock();
        let _ole = OleGuard::new().unwrap();
        let renderer = Renderer::new().unwrap();
        let queue = Rc::new(EventQueue::default());
        let mut dock = OverlayWindow::new(Surface::Dock, queue.clone()).unwrap();
        dock.set_bounds(&CANVAS);
        dock.set_region(&PILLS.map(|pill| pill.to_px(1.0)));
        dock.set_visible(true);
        let hit = |x, y| unsafe { WindowFromPoint(POINT { x, y }) };
        let around = [(400, 555), (662, 560), (750, 565), (240, 550), (900, 600)];
        let before = around.map(|(x, y)| hit(x, y));

        let mut wave = WaveWindow::new(&renderer, CANVAS, dock.hwnd(), queue).unwrap();
        wave.show(&renderer, CANVAS, &scene(1.0), &loud(&scene(1.0)))
            .unwrap();
        assert!(wave.window.is_visible() && wave.is_up());
        for ((x, y), before) in around.into_iter().zip(before) {
            assert!(CANVAS.contains(x, y), "the window is there");
            assert_eq!(hit(x, y), before, "{x},{y}");
            assert_ne!(hit(x, y), wave.hwnd());
        }
        assert_eq!(hit(400, 600), dock.hwnd(), "the pill still takes clicks");
        // Icons and names are in front of the glass.
        assert_eq!(
            unsafe { GetWindow(dock.hwnd(), GW_HWNDNEXT) }.unwrap(),
            wave.hwnd()
        );
        let handle = wave.hwnd();
        drop(wave);
        assert!(
            !unsafe { IsWindow(Some(handle)) }.as_bool(),
            "all of it is gone"
        );
    }

    /// There is one pane of glass at any time: that of the dock, or this one.
    #[test]
    fn the_window_opens_empty_and_is_empty_again_afterwards() {
        let _live = live_test_lock();
        let _ole = OleGuard::new().unwrap();
        let renderer = Renderer::new().unwrap();
        let (dock, queue) = (HWND::default(), Rc::default());
        let mut wave = WaveWindow::new(&renderer, CANVAS, dock, queue).unwrap();
        let is_seen = |wave: &WaveWindow| wave.root.IsVisible().unwrap();
        assert!(wave.window.is_visible() && !is_seen(&wave));
        assert!(!wave.is_up() && wave.bent().is_none());
        for _ in 0..2 {
            wave.show(&renderer, CANVAS, &scene(1.0), &loud(&scene(1.0)))
                .unwrap();
            assert!(is_seen(&wave) && wave.is_up() && wave.bent().is_some());
            wave.rest();
            assert!(!is_seen(&wave) && !wave.is_up() && wave.bent().is_none());
        }
    }

    /// Glass, tint and rim are those of the dock. The blur of a pill ends where the pane of
    /// the dock ends, so that nothing changes there when the music begins.
    #[test]
    fn the_glass_looks_like_that_of_the_dock() {
        let _live = live_test_lock();
        let _ole = OleGuard::new().unwrap();
        let mut renderer = Renderer::new().unwrap();
        let mut wave = WaveWindow::new(&renderer, CANVAS, HWND::default(), Rc::default()).unwrap();
        for dpi_scale in [1.0, 1.5] {
            let (scene, tint) = (scene(dpi_scale), ColorRgba::hex(0x64748B, 0.6));
            let style = theme::GlassStyle {
                tint,
                blur: 9.0,
                ..*renderer.style()
            };
            renderer.set_style(style);
            wave.show(&renderer, CANVAS, &scene, &loud(&scene)).unwrap();
            let look = wave.look.clone().unwrap();
            assert_eq!(look.pills, scene.pills_px());
            assert_eq!(look.line, dpi_scale.round().max(1.0));
            let is_clear = look.blur.is_some();
            assert_eq!(look.tint.a, theme::tint_opacity(0.6, is_clear));
            assert!(look.blur.is_none_or(|blur| blur == 9.0 * dpi_scale));
            // One blur for each pill, the tint, and the light above the pills.
            let layers: Vec<_> = wave.glass.Children().unwrap().into_iter().collect();
            let blurs = if is_clear { scene.pills.len() } else { 0 };
            assert_eq!(layers.len(), blurs + 2);
            for (layer, pill) in layers.iter().take(blurs).zip(scene.pills_px()) {
                let (offset, size) = (layer.Offset().unwrap(), layer.Size().unwrap());
                assert_eq!((offset.X, size.X), (pill.x, pill.w));
                assert_eq!(offset.Y, pill.y - wave::rise(dpi_scale));
                assert_eq!(offset.Y + size.Y, pill.bottom());
            }
        }
    }

    /// An app starts, the dock slides, or a display has another scale.
    #[test]
    fn the_glass_follows_the_dock() {
        let _live = live_test_lock();
        let _ole = OleGuard::new().unwrap();
        let renderer = Renderer::new().unwrap();
        let mut wave = WaveWindow::new(&renderer, CANVAS, HWND::default(), Rc::default()).unwrap();
        assert!(!wave.is_at(CANVAS, &scene(1.0)), "nothing is shown yet");
        let mut wider = scene(1.0);
        wider.pills[0].x -= 26.0;
        wider.pills[0].w += 26.0;
        let other = CANVAS.offset(0, 48);
        for (canvas, scene) in [
            (CANVAS, scene(1.0)),
            (CANVAS, wider),
            (other, scene(1.0)),
            (other, scene(1.5)),
        ] {
            assert!(!wave.is_at(canvas, &scene));
            wave.show(&renderer, canvas, &scene, &loud(&scene)).unwrap();
            assert!(wave.is_at(canvas, &scene));
            let origin = wave.bent().unwrap().canvas;
            assert_eq!(origin, (canvas.left, canvas.top));
        }
    }
}
