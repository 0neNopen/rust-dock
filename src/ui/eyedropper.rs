//! Picks the color of a pixel, anywhere on the screen.
//!
//! For that time, a window without any picture lies above everything and gets the pointer.
//! So nothing below it is clicked, and nobody needs a hook. A loupe beside the pointer
//! shows the pixels around it. When a color is picked, nothing of all that is left.
//!
//! The loupe follows the pointer wherever it goes. It is the only thing of the dock that
//! can be in Nusa's zone, and it lets every click through.

use std::rc::Rc;

use windows::core::Result;
use windows::Win32::Foundation::HWND;

use crate::config::format_rgb;
use crate::core::events::{Surface, WindowId};
use crate::core::geometry::{RectF, RectPx};
use crate::platform::pixel_probe::{around, Patch, PixelProbe, SIDE};
use crate::platform::window::{
    cursor_position, monitor_at, whole_screen, EventQueue, OverlayWindow,
};
use crate::ui::compositor::{Canvas, Glass, Renderer, Rim, TextAlign, TextStyle};
use crate::ui::popover::{Placement, PopoverWindow};
use crate::ui::theme::{self, ColorRgba};

// ----- layout -------------------------------------------------------------

const LABEL: (f32, f32) = (96.0, 32.0);
/// The glass around the color.
const LABEL_BEZEL: f32 = 3.0;
/// Between the lens and its label.
const GAP: f32 = 8.0;

/// Where everything is, in window DIPs.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Layout {
    size: (f32, f32),
    lens: RectF,
    /// The pixels in the lens.
    disc: RectF,
    /// The side of each of them. It is a whole number of pixels, so all look the same.
    cell: f32,
    label: RectF,
}

impl Layout {
    fn new(dpi_scale: f32) -> Self {
        let whole = |dips: f32| (dips * dpi_scale).round() / dpi_scale;
        let (cell, bezel) = (whole(theme::LOUPE_CELL), whole(theme::LOUPE_BEZEL));
        let disc = cell * SIDE as f32;
        let lens = disc + 2.0 * bezel;
        let label = RectF::new(
            whole((lens - LABEL.0) / 2.0),
            lens + whole(GAP),
            whole(LABEL.0),
            whole(LABEL.1),
        );
        Self {
            size: (lens, label.bottom()),
            lens: RectF::new(0.0, 0.0, lens, lens),
            disc: RectF::new(bezel, bezel, disc, disc),
            cell,
            label,
        }
    }

    /// The pixel in the middle.
    fn target(&self) -> RectF {
        let middle = (SIDE / 2) as f32 * self.cell;
        let (x, y) = (self.disc.x + middle, self.disc.y + middle);
        RectF::new(x, y, self.cell, self.cell)
    }
}

/// Where the loupe goes: to the lower right of the pointer, or to the side that has room
/// for it. All in screen pixels.
fn beside(pointer: (i32, i32), size: (i32, i32), away: i32, screen: &RectPx) -> (i32, i32) {
    let place = |pointer: i32, size: i32, first: i32, last: i32| {
        let after = pointer + away;
        if after + size <= last {
            after
        } else {
            (pointer - away - size).max(first)
        }
    };
    (
        place(pointer.0, size.0, screen.left, screen.right),
        place(pointer.1, size.1, screen.top, screen.bottom),
    )
}

// ----- drawing ------------------------------------------------------------

fn draw(canvas: &mut Canvas, layout: &Layout, glass: &[Glass; 2], patch: &Patch) {
    for pane in glass {
        canvas.glass(pane);
    }
    // Nothing lies on the colors, or they would be other ones.
    let disc = &layout.disc;
    canvas.magnified(&patch.pixels, SIDE as u32, disc);
    draw_grid(canvas, layout);
    canvas.outline(disc, disc.w / 2.0, 1.0, theme::GLASS_EDGE_DARK);
    let target = layout.target();
    let [light, dark] = theme::LOUPE_TARGET;
    canvas.outline(&target.inset(-2.5, -2.5), 3.5, 1.0, dark);
    canvas.outline(&target.inset(-1.5, -1.5), 2.5, 1.5, light);

    let color = ColorRgba::hex(patch.color(), 1.0);
    let swatch = layout.label.inset(LABEL_BEZEL, LABEL_BEZEL);
    canvas.fill(&swatch, swatch.h / 2.0, color);
    canvas.outline(&swatch, swatch.h / 2.0, 1.0, theme::GLASS_EDGE_DARK);
    let (name, style) = (format_rgb(patch.color()), TextStyle::Label);
    canvas.plain_text(
        &name,
        &layout.label,
        style,
        TextAlign::Center,
        color.best_ink(),
    );
}

/// Fine lines between the pixels, up to the edge of the disc.
fn draw_grid(canvas: &Canvas, layout: &Layout) {
    let Layout { disc, cell, .. } = *layout;
    let radius = disc.w / 2.0;
    for index in 1..SIDE {
        let at = index as f32 * cell;
        let half = (radius * radius - (at - radius).powi(2)).max(0.0).sqrt();
        let (start, length) = (radius - half, 2.0 * half);
        for line in [
            RectF::new(disc.x + at - 0.5, disc.y + start, 1.0, length),
            RectF::new(disc.x + start, disc.y + at - 0.5, length, 1.0),
        ] {
            canvas.fill(&line, 0.0, theme::LOUPE_GRID);
        }
    }
}

// ----- windows ------------------------------------------------------------

pub struct Eyedropper {
    probe: PixelProbe,
    loupe: PopoverWindow,
    /// It gets the pointer, wherever that is.
    net: OverlayWindow,
    /// Where the net is, in screen pixels.
    screen: RectPx,
    /// The same for the pointer.
    pointer: (i32, i32),
    /// Where the probe looks.
    looked_at: (i32, i32),
    patch: Option<Patch>,
    is_clicked: bool,
}

impl Eyedropper {
    /// `dock` is the window that is told with `WM_PIXELS_SEEN`.
    pub fn start(queue: Rc<EventQueue>, dock: WindowId) -> Result<Self> {
        let screen = whole_screen();
        let mut net = OverlayWindow::new(Surface::Eyedropper, queue.clone())?;
        net.is_no_full_screen_app();
        net.set_bounds(&screen);
        net.set_visible(true);
        let pointer = cursor_position().unwrap_or_default();
        let probe = PixelProbe::start(Some(dock));
        probe.look(pointer);
        Ok(Self {
            probe,
            loupe: PopoverWindow::click_through(queue)?,
            net,
            screen,
            pointer,
            looked_at: pointer,
            patch: None,
            is_clicked: false,
        })
    }

    pub fn loupe(&self) -> &PopoverWindow {
        &self.loupe
    }

    /// Puts it above other topmost windows again.
    pub fn raise(&self) {
        self.net.raise();
        if self.loupe.is_open() {
            self.loupe.raise(self.loupe.hwnd());
        }
    }

    /// The pointer is on this pixel of the net. Returns whether the loupe has to follow.
    pub fn moved(&mut self, x: i32, y: i32) -> bool {
        let pointer = (x + self.screen.left, y + self.screen.top);
        !self.is_clicked && std::mem::replace(&mut self.pointer, pointer) != pointer
    }

    /// The user has decided. `update` returns the color as soon as the pixel was seen
    /// without the loupe. A fast pointer reaches a place before the loupe has left it.
    pub fn click(&mut self, x: i32, y: i32) {
        self.moved(x, y);
        if !std::mem::replace(&mut self.is_clicked, true) {
            self.loupe.hide();
            self.probe.pick(self.pointer);
        }
    }

    /// Takes what the probe has seen. Returns the color that was clicked.
    pub fn update(&mut self) -> Option<u32> {
        let patch = self.probe.read()?;
        if patch.is_picked {
            return Some(patch.color());
        }
        // The same fast pointer: this could be the loupe itself.
        if !around(patch.at).intersects(&self.loupe.bounds()) {
            self.patch = Some(patch);
        }
        None
    }

    pub fn needs_animation_tick(&self) -> bool {
        self.loupe.needs_animation_tick()
    }

    pub fn tick(&mut self, dt: f32) {
        self.loupe.tick(dt);
    }

    /// Draws the loupe beside the pointer. It does not exist before the first pixels are
    /// there, and not after the click.
    pub fn render(&mut self, renderer: &mut Renderer) -> Result<()> {
        if self.is_clicked {
            return Ok(());
        }
        if self.patch.is_some() {
            self.render_loupe(renderer)?;
        }
        // Only now that the loupe is out of the way.
        if std::mem::replace(&mut self.looked_at, self.pointer) != self.pointer {
            self.probe.look(self.pointer);
        }
        Ok(())
    }

    fn render_loupe(&mut self, renderer: &mut Renderer) -> Result<()> {
        let Some(patch) = &self.patch else {
            return Ok(());
        };
        let monitor = monitor_at(self.pointer);
        let (dpi, screen) = (monitor.dpi_scale(), monitor.bounds);
        let layout = Layout::new(dpi);
        let px = |dips: f32| (dips * dpi).round() as i32;
        let (width, height) = layout.size;
        let size = (px(width), px(height));
        let (left, top) = beside(self.pointer, size, px(theme::LOUPE_DISTANCE), &screen);
        let place = Placement {
            monitor,
            anchor_x: 0.0,
            bottom: 0.0,
            scale: 1.0,
            // Its shadow lies directly below it, and above the net.
            dock: self.loupe.hwnd(),
        };
        let dips = |px: i32| px as f32 / dpi;
        let rect = RectF::new(
            dips(left - screen.left),
            dips(top - screen.top),
            width,
            height,
        );
        self.loupe.open(renderer, &place, &rect)?;
        let tint = renderer.style().popover();
        let glass = [layout.lens, layout.label].map(|rect| Glass {
            rect,
            radius: rect.h / 2.0,
            tint,
            rim: Rim::Control,
        });
        self.loupe.render(renderer, &glass, |canvas| {
            draw(canvas, &layout, &glass, patch);
        })
    }

    /// Its windows, the one that gets the pointer first.
    pub fn windows(&self) -> [HWND; 2] {
        [self.net.hwnd(), self.loupe.hwnd()]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::platform::{live_test_lock, OleGuard};
    use crate::ui::shadow::Depth;
    use std::time::{Duration, Instant};
    use windows::Win32::Foundation::POINT;
    use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, IsWindow, WindowFromPoint};

    const SCREEN: RectPx = RectPx::new(0, 0, 1920, 1200);

    #[test]
    fn each_pixel_of_the_loupe_has_whole_pixels() {
        for dpi in [1.0, 1.25, 1.5, 1.75, 2.0] {
            let layout = Layout::new(dpi);
            let Layout {
                lens, disc, label, ..
            } = layout;
            let cell = layout.cell * dpi;
            assert!((cell - cell.round()).abs() < 1e-3, "{cell} at {dpi}");
            assert!((disc.w - 11.0 * layout.cell).abs() < 1e-3);
            for part in [disc, layout.target()] {
                assert!((part.center_x() - lens.center_x()).abs() < 1e-3);
                assert!((part.center_y() - lens.center_y()).abs() < 1e-3);
            }
            assert!((label.center_x() - lens.center_x()).abs() <= 0.5);
            assert!(lens.bottom() < label.y);
            assert_eq!(layout.size, (lens.right(), label.bottom()));
        }
    }

    /// Whatever the loupe covers cannot be seen, and its shadow makes it darker.
    #[test]
    fn the_loupe_never_covers_the_pixels_that_it_shows() {
        for dpi in [1.0_f32, 1.5, 2.0] {
            let layout = Layout::new(dpi);
            let px = |dips: f32| (dips * dpi).round() as i32;
            let size = (px(layout.size.0), px(layout.size.1));
            let away = px(theme::LOUPE_DISTANCE);
            let reach = (Depth::TILE.blur + Depth::TILE.offset_y) * dpi;
            for x in (0..1920).step_by(37).chain([1919]) {
                for y in (0..1200).step_by(41).chain([1199]) {
                    let (left, top) = beside((x, y), size, away, &SCREEN);
                    let window = RectPx::new(left, top, left + size.0, top + size.1);
                    assert!(SCREEN.covers(&window), "{x}, {y}: {window:?}");
                    let patch = around((x, y));
                    assert!(!window.intersects(&patch), "{x}, {y}: {window:?}");
                    for pane in [layout.lens, layout.label] {
                        let radius = pane.h / 2.0 * dpi;
                        let middle = top as f32 + pane.center_y() * dpi;
                        // The centers of the round ends.
                        let first = left as f32 + pane.x * dpi + radius;
                        let last = left as f32 + pane.right() * dpi - radius;
                        for corner in [patch.left, patch.right] {
                            for edge in [patch.top, patch.bottom] {
                                let (corner, edge) = (corner as f32, edge as f32);
                                let nearest = corner.min(last).max(first);
                                let distance = (corner - nearest).hypot(edge - middle);
                                let distance = distance - radius;
                                assert!(distance > reach, "{x}, {y}: {distance}");
                            }
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn the_loupe_changes_sides_only_where_it_has_to() {
        let (size, away) = ((124, 164), 8);
        for (pointer, expected) in [
            ((500, 500), (508, 508)),
            ((1788, 1028), (1796, 1036)), // The last place with room.
            ((1789, 500), (1789 - 132, 508)), // Too far to the right.
            ((500, 1029), (508, 1029 - 172)), // Too far down.
            ((1919, 1199), (1787, 1027)),
            ((0, 0), (8, 8)),
        ] {
            let place = beside(pointer, size, away, &SCREEN);
            assert_eq!(place, expected, "{pointer:?}");
        }
        // The same on a monitor to the left of the first one.
        let left = SCREEN.offset(-1920, 100);
        assert_eq!(beside((-1, 400), size, away, &left), (-133, 408));
        assert_eq!(beside((-1900, 1299), size, away, &left), (-1892, 1127));
    }

    /// Waits for the probe. `None` while the PC is locked, when there is nothing to see.
    fn wait_for<T>(mut look: impl FnMut() -> Option<T>) -> Option<T> {
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(1) {
            if let Some(found) = look() {
                return Some(found);
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        None
    }

    /// On this PC. The eyedropper takes the pointer for a few frames only.
    #[test]
    fn it_gets_every_click_and_leaves_nothing_behind() {
        let _live = live_test_lock();
        let _ole = OleGuard::new().unwrap();
        let mut renderer = Renderer::new().unwrap();
        // SAFETY: no preconditions.
        let foreground = || unsafe { GetForegroundWindow() };
        let before = foreground();
        let mut eyedropper = Eyedropper::start(Rc::default(), 0).unwrap();
        let [net, loupe] = eyedropper.windows();
        eyedropper.render(&mut renderer).unwrap();
        assert!(!eyedropper.loupe().has_gpu_resources(), "nothing is known");
        let is_seen = wait_for(|| {
            eyedropper.update();
            eyedropper.patch.as_ref().map(drop)
        });
        if is_seen.is_some() {
            eyedropper.render(&mut renderer).unwrap();
            assert!(eyedropper.loupe().is_open());
            eyedropper.raise();
            assert_eq!(foreground(), before, "it never takes the focus");
            let bounds = eyedropper.loupe().bounds();
            let middle = (
                (bounds.left + bounds.right) / 2,
                (bounds.top + bounds.bottom) / 2,
            );
            // The loupe itself lets the pointer through.
            for (x, y) in [(300, 300), middle] {
                // SAFETY: plain call.
                let below = unsafe { WindowFromPoint(POINT { x, y }) };
                assert_eq!(below, net, "{x}, {y}");
            }
            let (x, y) = eyedropper.pointer;
            let (x, y) = (x - eyedropper.screen.left, y - eyedropper.screen.top);
            eyedropper.click(x, y);
            assert!(!eyedropper.loupe().has_gpu_resources());
            assert!(!eyedropper.moved(x + 9, y), "the click counts");
            eyedropper.render(&mut renderer).unwrap();
            assert!(!eyedropper.loupe().is_open(), "it does not come back");
            assert!(wait_for(|| eyedropper.update()).is_some());
        }
        drop(eyedropper);
        for window in [net, loupe] {
            // SAFETY: plain call.
            assert!(!unsafe { IsWindow(Some(window)) }.as_bool());
        }
    }
}
