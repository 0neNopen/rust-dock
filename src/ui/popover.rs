//! The window of everything that opens above the dock.

use std::rc::Rc;
use std::time::{Duration, Instant};

use windows::core::Result;
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, SetForegroundWindow};

use crate::core::animation::Spring1D;
use crate::core::contrast::LightMap;
use crate::core::events::Surface;
use crate::core::geometry::{RectF, RectPx};
use crate::platform::window::{cursor_position, EventQueue, MonitorInfo, OverlayWindow};
use crate::ui::compositor::{Canvas, Glass, GlassSurface, Renderer};
use crate::ui::shadow::{Depth, PaneShadow, Shade};
use crate::ui::theme;
use crate::ui::tones::Tones;

const SCREEN_MARGIN: f32 = 8.0;
/// The top of the monitor belongs to Nusa and its file shelf.
pub const NUSA_ZONE_HEIGHT: f32 = 240.0;
const REVEAL_OMEGA: f32 = 28.0;

/// Where a popover goes, in monitor DIPs.
#[derive(Debug, Clone, Copy)]
pub struct Placement {
    pub monitor: MonitorInfo,
    pub anchor_x: f32,
    /// The popover's bottom edge, measured from the top of the monitor.
    pub bottom: f32,
    pub scale: f32,
    /// The shadow goes below this window, so that it never darkens the dock.
    pub dock: HWND,
}

impl Placement {
    fn viewport_w(&self) -> f32 {
        self.monitor.bounds.width() as f32 / self.monitor.dpi_scale()
    }

    /// The largest size that stays on the monitor and out of Nusa's zone.
    pub fn max_size(&self) -> (f32, f32) {
        let width = self.viewport_w() - 2.0 * SCREEN_MARGIN;
        (width, self.bottom - NUSA_ZONE_HEIGHT)
    }

    /// The scale for content of this size: the wanted one, or less where the monitor
    /// is too small for that.
    pub fn fit(&self, width: f32, height: f32) -> f32 {
        let (max_width, max_height) = self.max_size();
        // Rounding the edges can take up to a pixel more.
        let pixel = 1.0 / self.monitor.dpi_scale();
        let fitting = ((max_width - pixel) / width).min((max_height - pixel) / height);
        self.scale.min(fitting).max(0.0)
    }

    /// A rectangle of the given size, centered on the anchor if the monitor has
    /// room for that.
    pub fn rect(&self, width: f32, height: f32) -> RectF {
        let rightmost = self.viewport_w() - SCREEN_MARGIN - width;
        let x = (self.anchor_x - width / 2.0)
            .min(rightmost)
            .max(SCREEN_MARGIN);
        RectF::new(x, self.bottom - height, width, height)
    }

    /// The same in the middle of the monitor, or below that as far as Nusa's zone needs it.
    pub fn in_the_middle(&self, width: f32, height: f32) -> RectF {
        let screen = self.monitor.bounds.height() as f32 / self.monitor.dpi_scale();
        let y = ((screen - height) / 2.0)
            .min(self.bottom - height)
            .max(NUSA_ZONE_HEIGHT);
        let x = (self.viewport_w() - width) / 2.0;
        RectF::new(x.max(SCREEN_MARGIN), y, width, height)
    }

    /// The same beside a point: below it and on its right, or on the other side where the
    /// monitor has no room for that.
    pub fn rect_beside(&self, (x, y): (f32, f32), width: f32, height: f32) -> RectF {
        let rightmost = self.viewport_w() - SCREEN_MARGIN - width;
        let lowest = self.bottom - height;
        let left = if x > rightmost { x - width } else { x };
        let above = Some(y - height).filter(|top| *top >= NUSA_ZONE_HEIGHT);
        let top = match above {
            Some(above) if y > lowest => above,
            _ => y,
        };
        RectF::new(
            left.min(rightmost).max(SCREEN_MARGIN),
            top.min(lowest).max(NUSA_ZONE_HEIGHT),
            width,
            height,
        )
    }
}

/// What the pointer does with the buttons of a popover.
#[derive(Debug)]
pub struct Buttons<T> {
    hover: Option<T>,
    press: Option<T>,
}

impl<T> Default for Buttons<T> {
    fn default() -> Self {
        Self {
            hover: None,
            press: None,
        }
    }
}

impl<T: Copy + PartialEq> Buttons<T> {
    pub fn press(&mut self, on: Option<T>) {
        self.hover = on;
        self.press = on;
    }

    /// Returns whether something looks different.
    pub fn moved(&mut self, on: Option<T>) -> bool {
        std::mem::replace(&mut self.hover, on) != on
    }

    /// Returns the button that was clicked: pressed and released.
    pub fn release(&mut self, on: Option<T>) -> Option<T> {
        self.hover = on;
        self.press.take().filter(|press| on == Some(*press))
    }

    /// The pointer went away. Returns whether something looks different.
    pub fn left(&mut self) -> bool {
        self.hover.take().is_some()
    }

    pub fn cancel(&mut self) {
        self.press = None;
    }

    pub fn hovered(&self) -> Option<T> {
        self.hover
    }

    /// The button to highlight, and whether it is held down.
    pub fn active(&self) -> Option<(T, bool)> {
        let hover = self.hover?;
        match self.press {
            Some(press) if press != hover => None,
            press => Some((hover, press.is_some())),
        }
    }
}

/// Two clicks that are closer than this are one double click. The second one was not
/// made because of what the first one has changed.
pub const DOUBLE_CLICK: Duration = Duration::from_millis(300);

/// Something in a list that needs two clicks, or Enter twice. This knows the first one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Armed(Option<(usize, Instant)>);

impl Armed {
    /// Returns whether this is the second click, and not only a part of a double click.
    pub fn confirm(&mut self, index: usize, now: Instant) -> bool {
        let before = self.0.replace((index, now));
        before.is_some_and(|(armed, since)| {
            armed == index && now.duration_since(since) >= DOUBLE_CLICK
        })
    }

    /// What is not chosen any more needs two clicks again.
    pub fn keep(&mut self, chosen: Option<usize>) {
        self.0 = self.0.filter(|(index, _)| chosen == Some(*index));
    }

    pub fn is_on(&self, index: usize) -> bool {
        self.0.is_some_and(|(armed, _)| armed == index)
    }
}

/// What is chosen in a list, by index. The arrow keys move what the pointer has
/// marked, and the other way round.
#[derive(Debug, Default)]
pub struct Selection {
    buttons: Buttons<usize>,
    /// Where the pointer was seen last, in pixels.
    pointer: Option<(i32, i32)>,
}

impl Selection {
    /// For a list that opens around a pointer in this place.
    pub fn around(pointer: Option<(i32, i32)>) -> Self {
        Self {
            pointer,
            ..Self::default()
        }
    }

    pub fn chosen(&self) -> Option<usize> {
        self.buttons.hovered()
    }

    /// What to highlight, and whether it is held down.
    pub fn active(&self) -> Option<(usize, bool)> {
        self.buttons.active()
    }

    /// For the keys.
    pub fn choose(&mut self, index: Option<usize>) {
        self.buttons.moved(index);
    }

    pub fn press(&mut self, on: Option<usize>) {
        self.buttons.press(on);
    }

    /// Returns whether something looks different.
    pub fn moved(&mut self, pointer: (i32, i32), on: Option<usize>) -> bool {
        // Windows also reports a pointer that rests, as soon as the list opens
        // below it. That was not a choice, and Enter must not confirm it.
        if self.pointer.replace(pointer) == Some(pointer) {
            return false;
        }
        self.buttons.moved(on)
    }

    /// Returns what was clicked.
    pub fn release(&mut self, on: Option<usize>) -> Option<usize> {
        self.buttons.release(on)
    }

    /// The pointer went away. Returns whether something looks different.
    pub fn left(&mut self) -> bool {
        self.buttons.left()
    }

    pub fn cancel(&mut self) {
        self.buttons.cancel();
    }
}

/// The scale of a popover above a dock of the given scale. A small dock is sleek,
/// but small text is only hard to read.
pub fn readable_scale(dock: f32) -> f32 {
    dock.max(1.0)
}

/// Cards that stand close together have tight shadows. The wide shadow of a single
/// pane would fill the gaps between them.
fn depth_of(panes: usize) -> Depth {
    if panes > 1 {
        Depth::TILE
    } else {
        Depth::PANE
    }
}

/// A window with glass panes above the dock. Its GPU resources exist only while it
/// is open.
pub struct PopoverWindow {
    surface: Option<GlassSurface>,
    shadow: Option<PaneShadow>,
    /// `None` for the usual one, see `depth_of`.
    depth: Option<Depth>,
    /// See `wide`.
    is_wide: bool,
    light: Option<Rc<LightMap>>,
    reveal: Spring1D,
    frame: RectPx,
    /// The part of it that is there. See `limit_to`.
    bounds: RectPx,
    screen: RectPx,
    scale: f32,
    dpi_scale: f32,
    window: OverlayWindow,
    /// The window that had the focus before this one.
    before: HWND,
    queue: Rc<EventQueue>,
}

fn picture_opacity(glass: f32) -> f32 {
    ((glass - 0.4) / 0.6).clamp(0.0, 1.0)
}

impl PopoverWindow {
    pub fn new(surface: Surface, queue: Rc<EventQueue>) -> Result<Self> {
        Ok(Self::around(
            OverlayWindow::new(surface, queue.clone())?,
            queue,
        ))
    }

    /// One that is typed into. See `take_focus`.
    pub fn with_focus(surface: Surface, queue: Rc<EventQueue>) -> Result<Self> {
        let window = OverlayWindow::with_focus(surface, queue.clone())?;
        Ok(Self::around(window, queue))
    }

    /// One that only shows something. Every click goes to what is below it.
    pub fn click_through(queue: Rc<EventQueue>) -> Result<Self> {
        let window = OverlayWindow::click_through(queue.clone())?;
        Ok(Self {
            // It is small, and a wide shadow would shine through all of its glass.
            depth: Some(Depth::TILE),
            ..Self::around(window, queue)
        })
    }

    fn around(window: OverlayWindow, queue: Rc<EventQueue>) -> Self {
        Self {
            surface: None,
            shadow: None,
            depth: None,
            is_wide: false,
            light: None,
            reveal: Spring1D::new(0.0, REVEAL_OMEGA, 0.004),
            frame: RectPx::default(),
            bounds: RectPx::default(),
            screen: RectPx::default(),
            scale: 1.0,
            dpi_scale: 1.0,
            window,
            before: HWND::default(),
            queue,
        }
    }

    /// One with several windows behind it. Its glass blurs their text away, and what is
    /// drawn on it has the ink that fits its place. See `Tones`.
    pub fn wide(mut self) -> Self {
        self.is_wide = true;
        self
    }

    pub fn is_wide(&self) -> bool {
        self.is_wide
    }

    /// Takes how bright the screen was where a wide pane has opened.
    pub fn set_light(&mut self, light: LightMap) {
        self.light = Some(Rc::new(light));
    }

    pub fn tones(&self, renderer: &Renderer) -> Tones {
        Tones {
            light: self.light.clone(),
            inks: renderer.inks(),
            origin: (self.frame.left, self.frame.top),
            dpi_scale: self.dpi_scale,
        }
    }

    pub fn hwnd(&self) -> HWND {
        self.window.hwnd()
    }

    pub fn is_open(&self) -> bool {
        self.window.is_visible()
    }

    /// Whether anything of it is on the GPU.
    pub fn has_gpu_resources(&self) -> bool {
        self.surface.is_some() || self.shadow.is_some()
    }

    /// Screen rectangle, for telling inside clicks from outside clicks.
    pub fn bounds(&self) -> RectPx {
        self.bounds
    }

    /// Limits the open window to a part of it, in window DIPs. The rest belongs to the
    /// windows below, until the pane needs it.
    pub fn limit_to(&mut self, part: &RectF) {
        let part = part.to_px(self.dpi_scale);
        self.window.set_region(&[part]);
        self.bounds = part.offset(self.frame.left, self.frame.top);
    }

    /// Where the cursor is, in client pixels.
    pub fn cursor(&self) -> Option<(i32, i32)> {
        let (x, y) = cursor_position()?;
        Some((x - self.frame.left, y - self.frame.top))
    }

    /// Where a point in client pixels is on the screen.
    pub fn on_screen(&self, x: i32, y: i32) -> (i32, i32) {
        (x + self.frame.left, y + self.frame.top)
    }

    pub fn scale(&self) -> f32 {
        self.scale
    }

    pub fn dpi_scale(&self) -> f32 {
        self.dpi_scale
    }

    /// From 0 to 1, while the popover appears.
    pub fn opacity(&self) -> f32 {
        self.reveal.value()
    }

    /// How much can be seen of the pictures that DWM draws on it. DWM applies a change a
    /// frame before composition commits, so they come slightly after the glass.
    pub fn picture_opacity(&self) -> f32 {
        picture_opacity(self.opacity())
    }

    /// Its top left corner, in monitor DIPs.
    pub fn origin(&self) -> (f32, f32) {
        let (x, y) = (
            self.frame.left - self.screen.left,
            self.frame.top - self.screen.top,
        );
        (x as f32 / self.dpi_scale, y as f32 / self.dpi_scale)
    }

    /// A pointer position in window DIPs.
    pub fn to_dips(&self, x: i32, y: i32) -> (f32, f32) {
        // The middle of the pixel, so that the last one still counts as inside.
        let dip = |px: i32| (px as f32 + 0.5) / self.dpi_scale;
        (dip(x), dip(y))
    }

    /// Opens the window at `rect`, in monitor DIPs, or moves it there. The caller
    /// renders it next.
    pub fn open(&mut self, renderer: &Renderer, place: &Placement, rect: &RectF) -> Result<()> {
        let dpi_scale = place.monitor.dpi_scale();
        let screen = place.monitor.bounds;
        // Whole pixels, so that the glass fills the window exactly. Rounded down
        // the screen, out of Nusa's zone.
        let left = screen.left + (rect.x * dpi_scale).round() as i32;
        let top = screen.top + (rect.y * dpi_scale - 0.01).ceil() as i32;
        self.frame = RectPx::new(
            left,
            top,
            left + (rect.w * dpi_scale - 0.01).ceil() as i32,
            top + (rect.h * dpi_scale - 0.01).ceil() as i32,
        );
        self.bounds = self.frame;
        self.screen = screen;
        self.scale = place.scale;
        self.dpi_scale = dpi_scale;
        self.window.set_bounds(&self.frame);

        if self.surface.is_none() {
            let mut surface = renderer.create_surface(self.window.hwnd())?;
            if self.is_wide {
                surface.set_least_blur(theme::DIALOG_BLUR);
            }
            self.surface = Some(surface);
            // A popover without a shadow is still a popover.
            self.shadow = renderer
                .create_shadow(self.queue.clone())
                .map_err(|error| tracing::warn!(%error, "no popover shadow"))
                .ok();
            self.reveal.snap_to(0.0);
        }
        self.reveal.set_target(1.0);
        self.raise(place.dock);
        if let Some(surface) = &mut self.surface {
            let (width, height) = (self.frame.width() as u32, self.frame.height() as u32);
            renderer.resize_surface(surface, width, height, place.monitor.dpi)?;
        }
        Ok(())
    }

    /// Puts the popover above the dock and other topmost windows, and its shadow
    /// below the dock.
    pub fn raise(&self, dock: HWND) {
        self.window.raise();
        if let Some(shadow) = &self.shadow {
            shadow.place_below(dock);
        }
    }

    /// Whether the user types into it.
    pub fn has_focus(&self) -> bool {
        // SAFETY: no preconditions.
        let foreground = unsafe { GetForegroundWindow() };
        self.is_open() && foreground == self.hwnd()
    }

    /// Lets the user type. Windows allows it after a click or a hotkey. Returns whether
    /// it did.
    pub fn take_focus(&mut self) -> bool {
        if self.has_focus() {
            return true;
        }
        self.window.set_typed(true);
        // SAFETY: plain calls with our own window.
        let has_it = unsafe {
            self.before = GetForegroundWindow();
            SetForegroundWindow(self.hwnd()).as_bool()
        };
        if !has_it {
            tracing::warn!("a popover does not get the focus");
        }
        has_it
    }

    /// The window before this one goes on, unless the user is somewhere else already.
    pub fn give_back_focus(&mut self) {
        let before = std::mem::take(&mut self.before);
        if self.has_focus() {
            // SAFETY: plain call. A window that is gone does not get the focus.
            let _ = unsafe { SetForegroundWindow(before) };
        }
        self.window.set_typed(false);
    }

    pub fn hide(&mut self) {
        self.give_back_focus();
        self.window.set_visible(false);
        self.shadow = None;
        self.surface = None;
        self.light = None;
        self.frame = RectPx::default();
        self.bounds = self.frame;
        self.reveal.snap_to(0.0);
    }

    /// Lets it disappear within a few frames. The caller hides it when it
    /// `has_faded_out`.
    pub fn fade_out(&mut self) {
        self.reveal.set_target(0.0);
    }

    pub fn has_faded_out(&self) -> bool {
        self.reveal.target() == 0.0 && self.reveal.is_settled()
    }

    pub fn needs_animation_tick(&self) -> bool {
        self.is_open() && !self.reveal.is_settled()
    }

    pub fn tick(&mut self, dt: f32) {
        self.reveal.tick(dt);
    }

    /// Draws a frame with the given panes, in window DIPs. The first one makes the
    /// window visible.
    pub fn render(
        &mut self,
        renderer: &mut Renderer,
        glass: &[Glass],
        draw: impl FnOnce(&mut Canvas),
    ) -> Result<()> {
        let Some(surface) = &mut self.surface else {
            return Ok(());
        };
        renderer.render(surface, glass, self.scale, draw)?;
        surface.set_opacity(self.reveal.value());
        if let Some(shadow) = &mut self.shadow {
            let on_screen = |pane: &Glass| {
                let rect = pane.rect.to_px(self.dpi_scale);
                let rect = rect.offset(self.frame.left, self.frame.top);
                (rect, pane.radius * self.dpi_scale)
            };
            let shade = Shade {
                panes: glass.iter().map(on_screen).collect(),
                rise: 0,
                depth: self.depth.unwrap_or(depth_of(glass.len())),
                scale: self.scale * self.dpi_scale,
                opacity: self.reveal.value(),
                screen: self.screen,
            };
            shadow.show_or_hide(&shade, None);
        }
        // Shown last, so that the first visible frame is complete.
        self.window.set_visible(true);
        Ok(())
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::platform::{live_test_lock, OleGuard};
    use crate::ui::compositor::Rim;
    use crate::ui::theme;
    use windows::Win32::UI::WindowsAndMessaging::{GetWindow, GW_HWNDNEXT};

    /// A place above a magnified dock that stands on a visible taskbar.
    pub fn place(dpi: u32, height_px: i32, scale: f32) -> Placement {
        let bounds = RectPx::new(0, 0, 1920, height_px);
        let monitor = MonitorInfo {
            bounds,
            work: bounds,
            dpi,
        };
        Placement {
            monitor,
            anchor_x: 960.0 / monitor.dpi_scale(),
            bottom: height_px as f32 / monitor.dpi_scale() - 48.0 - 90.0 * scale,
            scale,
            dock: HWND::default(),
        }
    }

    #[test]
    fn a_picture_comes_after_its_glass() {
        assert_eq!((picture_opacity(0.0), picture_opacity(0.4)), (0.0, 0.0));
        assert!(picture_opacity(0.7) > 0.4 && picture_opacity(0.7) < 0.6);
        assert_eq!(picture_opacity(1.0), 1.0);
    }

    #[test]
    fn a_menu_opens_beside_the_pointer_and_stays_in_sight() {
        for dpi in [96, 120, 144] {
            let place = place(dpi, 1200, 1.0);
            let (w, h) = (236.0, 160.0);
            let monitor = 1920.0 * 96.0 / dpi as f32;
            // There is room below it and on its right.
            let (x, y) = (monitor / 2.0, 300.0);
            let rect = place.rect_beside((x, y), w, h);
            assert_eq!((rect.x, rect.y, rect.w, rect.h), (x, y, w, h));
            // At the lower end, it opens above, and never covers the dock.
            let low = place.rect_beside((x, place.bottom - 20.0), w, h);
            assert!((low.bottom() - (place.bottom - 20.0)).abs() < 0.01);
            // On the right edge, it opens to the left.
            let right = place.rect_beside((monitor - 30.0, 300.0), w, h);
            assert!((right.right() - (monitor - 30.0)).abs() < 0.01);
            for x in [0.0, 100.0, monitor - 1.0] {
                for y in [0.0, 200.0, 250.0, 700.0, 5000.0] {
                    let rect = place.rect_beside((x, y), w, h);
                    assert!(rect.y >= NUSA_ZONE_HEIGHT && rect.bottom() <= place.bottom);
                    assert!(rect.x >= SCREEN_MARGIN && rect.right() <= monitor);
                }
            }
        }
    }

    #[test]
    fn a_popover_stays_on_the_monitor() {
        let mut place = place(96, 1200, 1.0);
        for (anchor_x, x) in [(960.0, 860.0), (20.0, 8.0), (1910.0, 1712.0)] {
            place.anchor_x = anchor_x;
            let rect = place.rect(200.0, 100.0);
            assert_eq!((rect.x, rect.w, rect.h), (x, 200.0, 100.0));
            assert_eq!(rect.bottom(), place.bottom);
        }
    }

    #[test]
    fn cards_have_tight_shadows_and_a_single_pane_a_wide_one() {
        assert_eq!(depth_of(1), Depth::PANE);
        for cards in 2..=13 {
            assert_eq!(depth_of(cards), Depth::TILE);
        }
    }

    #[test]
    fn a_click_ends_where_it_began() {
        let mut buttons = Buttons::default();
        assert_eq!(buttons.release(Some('a')), None, "without a press");
        assert_eq!(buttons.active(), Some(('a', false)));
        buttons.press(Some('a'));
        assert_eq!(buttons.active(), Some(('a', true)));
        assert!(buttons.moved(Some('b')) && !buttons.moved(Some('b')));
        assert_eq!(buttons.active(), None, "still busy with the other one");
        assert_eq!(buttons.release(Some('b')), None);
        buttons.press(Some('b'));
        assert_eq!(buttons.release(Some('b')), Some('b'));
        assert_eq!(buttons.release(Some('b')), None);
        buttons.press(Some('b'));
        buttons.cancel();
        assert_eq!(buttons.release(Some('b')), None, "the capture was lost");
        buttons.press(None);
        assert_eq!(buttons.release(None), None);
        assert!(!buttons.left());
        buttons.moved(Some('a'));
        assert!(buttons.left() && !buttons.left());
        assert_eq!(buttons.active(), None);
    }

    /// The list may open below the pointer. Enter would then confirm anything.
    #[test]
    fn a_pointer_that_rests_chooses_nothing() {
        let mut list = Selection::around(Some((90, 500)));
        assert!(!list.moved((90, 500), Some(3)));
        assert_eq!(list.chosen(), None);
        assert!(list.moved((91, 500), Some(3)));
        assert_eq!(list.chosen(), Some(3));
        // The keys win until the pointer moves again.
        list.choose(Some(4));
        assert!(!list.moved((91, 500), Some(3)));
        assert_eq!(list.chosen(), Some(4));
        assert!(list.moved((91, 501), Some(3)));
        assert_eq!(list.active(), Some((3, false)));
        list.press(Some(3));
        assert_eq!(list.active(), Some((3, true)));
        assert_eq!(list.release(Some(3)), Some(3));
        assert!(list.left() && !list.left());
        assert_eq!(list.chosen(), None);
    }

    #[test]
    fn popovers_grow_with_the_dock_but_never_shrink() {
        for (dock, popover) in [(0.7, 1.0), (0.88, 1.0), (1.0, 1.0), (1.4, 1.4)] {
            assert_eq!(readable_scale(dock), popover);
        }
    }

    fn glass(x: f32) -> Glass {
        Glass {
            rect: RectF::new(x, 0.0, 90.0, 100.0),
            radius: 18.0,
            tint: theme::GLASS_TINT_DARK,
            rim: Rim::Control,
        }
    }

    #[test]
    fn the_gpu_holds_nothing_of_a_closed_popover() {
        let _live = live_test_lock();
        let _ole = OleGuard::new().unwrap();
        let mut renderer = Renderer::new().unwrap();
        let mut popover = PopoverWindow::new(Surface::Popover, Rc::default()).unwrap();
        assert!(!popover.has_gpu_resources());
        for dpi in [96, 120, 144] {
            let place = place(dpi, 1200, 1.0);
            // As high as Nusa allows.
            let rect = place.rect(200.0, place.max_size().1);
            popover.open(&renderer, &place, &rect).unwrap();
            assert!(popover.has_gpu_resources());
            let limit = 240.0 * place.monitor.dpi_scale();
            assert!(
                popover.bounds().top as f32 >= limit,
                "{:?}",
                popover.bounds()
            );
            assert!(!popover.is_open(), "nothing was drawn yet");
            popover
                .render(&mut renderer, &[glass(0.0), glass(110.0)], |_| ())
                .unwrap();
            assert!(popover.is_open() && popover.needs_animation_tick());
            assert_eq!(popover.opacity(), 0.0);
            popover.hide();
            assert!(!popover.is_open() && !popover.has_gpu_resources());
            assert!(!popover.needs_animation_tick());
            assert_eq!(popover.bounds(), RectPx::default());
        }
    }

    #[test]
    fn raising_the_dock_never_covers_the_popover() {
        let _live = live_test_lock();
        let _ole = OleGuard::new().unwrap();
        let queue = Rc::new(EventQueue::default());
        let dock = OverlayWindow::new(Surface::Dock, queue.clone()).unwrap();
        let mut renderer = Renderer::new().unwrap();
        let mut popover = PopoverWindow::new(Surface::Popover, queue).unwrap();
        let place = Placement {
            dock: dock.hwnd(),
            ..place(96, 1000, 1.0)
        };
        let rect = place.rect(200.0, 100.0);
        popover.open(&renderer, &place, &rect).unwrap();
        // The first frame is fully transparent.
        popover
            .render(&mut renderer, &[glass(0.0)], |_| ())
            .unwrap();

        let is_above = |upper: HWND, lower: HWND| {
            // SAFETY: a plain walk down the z-order.
            let below = |window: &HWND| unsafe { GetWindow(*window, GW_HWNDNEXT) }.ok();
            std::iter::successors(Some(upper), below).any(|window| window == lower)
        };
        let shadow = popover.shadow.as_ref().unwrap().hwnd();
        let in_order = |popover: &PopoverWindow| {
            is_above(popover.hwnd(), dock.hwnd()) && is_above(dock.hwnd(), shadow)
        };
        assert!(in_order(&popover));
        dock.raise();
        assert!(!in_order(&popover), "what a foreground change does first");
        popover.raise(dock.hwnd());
        assert!(in_order(&popover));
    }
}
