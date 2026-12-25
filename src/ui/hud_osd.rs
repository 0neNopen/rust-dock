//! What was changed with a key, or picked with the eyedropper, on a small pill of glass
//! above the dock.
//!
//! It goes away by itself, lets every click through and never takes the focus. While it
//! is closed, nothing of it exists on the GPU. See `core::osd` for what it shows.

use std::borrow::Cow;
use std::mem::discriminant;
use std::rc::Rc;

use windows::core::Result;

use crate::config::format_rgb;
use crate::core::animation::Spring1D;
use crate::core::geometry::RectF;
use crate::core::osd::{Notice, Outcome};
use crate::platform::window::EventQueue;
use crate::ui::compositor::{Glass, Renderer, Rim, TextAlign, TextStyle};
use crate::ui::control_center::loudness;
use crate::ui::icons_vec::Symbol;
use crate::ui::painter::{faded, Painter};
use crate::ui::popover::{Placement, PopoverWindow, NUSA_ZONE_HEIGHT};
use crate::ui::theme::{self, ColorRgba};

/// With a level, or with a name and a value.
const WIDTH: f32 = theme::OSD_WIDTH;
const HEIGHT: f32 = theme::OSD_HEIGHT;
/// Around the content.
const INSET: f32 = 17.0;
const ICON: f32 = 20.0;
const ICON_GAP: f32 = 12.0;
/// The widest value is "Muted".
const VALUE_WIDTH: f32 = 40.0;
const VALUE_GAP: f32 = 8.0;
const TRACK_HEIGHT: f32 = 5.0;
/// What has no effect now is still there.
const INACTIVE: f32 = 0.45;
/// The line around a color.
const SWATCH_EDGE: f32 = 0.5;
/// How fast the level follows a key that is held down.
const LEVEL_OMEGA: f32 = 36.0;

/// Where everything is, in window DIPs.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Layout {
    scale: f32,
    pane: RectF,
    icon: RectF,
    /// Between the icon and the value: a level or a name.
    middle: RectF,
    value: RectF,
}

impl Layout {
    /// `name` is how wide the only text is, for a pill that says nothing else.
    fn new(place: &Placement, name: Option<f32>) -> Self {
        let alone = name.map(|name| 2.0 * INSET + ICON + ICON_GAP + name.ceil() + 1.0);
        let total = alone.map_or(WIDTH, |width| width.min(WIDTH));
        let s = place.fit(WIDTH, HEIGHT);
        let rect = |x: f32, y: f32, w: f32, h: f32| RectF::new(x * s, y * s, w * s, h * s);
        let (middle, end) = (INSET + ICON + ICON_GAP, total - INSET);
        let (value, gap) = match name {
            Some(_) => (0.0, 0.0),
            None => (VALUE_WIDTH, VALUE_GAP),
        };
        Self {
            scale: s,
            pane: rect(0.0, 0.0, total, HEIGHT),
            icon: rect(INSET, (HEIGHT - ICON) / 2.0, ICON, ICON),
            middle: rect(middle, 0.0, end - value - gap - middle, HEIGHT),
            value: rect(end - value, 0.0, value, HEIGHT),
        }
    }

    fn track(&self) -> RectF {
        let height = TRACK_HEIGHT * self.scale;
        let y = self.middle.center_y() - height / 2.0;
        RectF::new(self.middle.x, y, self.middle.w, height)
    }
}

/// The place for the pill: directly above the dock. A popover that is open there, in
/// monitor DIPs, stays in sight if there is room above it.
fn place_above(dock: &Placement, popover: Option<RectF>) -> Placement {
    let height = HEIGHT * dock.scale;
    let usual = dock.rect(WIDTH * dock.scale, height);
    let is_in_the_way = |popover: &RectF| {
        let is_beside = popover.right() <= usual.x || usual.right() <= popover.x;
        !is_beside && popover.y < usual.bottom()
    };
    let above = popover.filter(is_in_the_way);
    let above = above.map(|popover| popover.y - theme::POPOVER_GAP);
    let has_room = |bottom: &f32| bottom - height >= NUSA_ZONE_HEIGHT;
    Placement {
        bottom: above.filter(has_room).unwrap_or(dock.bottom),
        ..*dock
    }
}

/// What stands on the left of the pill.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Mark {
    Symbol(Symbol),
    /// A drop of this color.
    Swatch(u32),
}

/// What the pill says.
#[derive(Debug, PartialEq)]
struct Face {
    mark: Mark,
    /// A name, unless there is a level.
    name: Cow<'static, str>,
    level: Option<f32>,
    value: Cow<'static, str>,
    /// Whether the level counts. It does not while the sound is muted.
    is_active: bool,
}

impl Face {
    /// The only text, if there is nothing else.
    fn alone(&self) -> Option<&str> {
        let is_alone = self.level.is_none() && self.value.is_empty();
        is_alone.then_some(&*self.name)
    }
}

const BUSY: &str = "The clipboard is busy";

fn face(notice: Notice) -> Face {
    let level = |symbol, level: f32| Face {
        mark: Mark::Symbol(symbol),
        name: "".into(),
        level: Some(level),
        value: format!("{:.0}%", level * 100.0).into(),
        is_active: true,
    };
    let switch = |symbols: [Symbol; 2], name: &'static str, is_on: bool| Face {
        mark: Mark::Symbol(symbols[usize::from(is_on)]),
        name: name.into(),
        level: None,
        value: if is_on { "On" } else { "Off" }.into(),
        is_active: is_on,
    };
    let wifi = [Symbol::WifiOff, Symbol::Wifi(3)];
    match notice {
        Notice::Volume(volume) if volume.muted => Face {
            value: "Muted".into(),
            is_active: false,
            ..level(Symbol::VolumeMuted, volume.level)
        },
        Notice::Volume(volume) => level(loudness(volume.level, false), volume.level),
        Notice::Brightness(brightness) => level(Symbol::Brightness, brightness),
        Notice::Microphone { is_muted: false } => {
            switch([Symbol::Microphone; 2], "Microphone", true)
        }
        Notice::Microphone { is_muted: true } => Face {
            value: "Muted".into(),
            ..switch([Symbol::MicrophoneMuted; 2], "Microphone", false)
        },
        Notice::Wifi(is_on) => switch(wifi, "Wi-Fi", is_on),
        Notice::Bluetooth(is_on) => switch(
            [Symbol::BluetoothOff, Symbol::Bluetooth],
            "Bluetooth",
            is_on,
        ),
        Notice::Radios(is_on) => switch(wifi, "Wi-Fi and Bluetooth", is_on),
        Notice::Color { rgb, is_copied } => Face {
            mark: Mark::Swatch(rgb),
            name: if is_copied {
                format!("Copied {}", format_rgb(rgb)).into()
            } else {
                BUSY.into()
            },
            level: None,
            value: "".into(),
            is_active: true,
        },
        Notice::Clip(outcome) => {
            let (symbol, name) = match outcome {
                Outcome::Copied => (Symbol::Check, "Copied"),
                Outcome::PictureCopied => (Symbol::Check, "Image copied"),
                Outcome::Busy => (Symbol::Clipboard, BUSY),
                Outcome::Missing => (Symbol::Clipboard, "This picture is gone"),
                Outcome::NoRoom => (Symbol::Pushpin(true), "No room for more pins"),
            };
            Face {
                mark: Mark::Symbol(symbol),
                name: name.into(),
                level: None,
                value: "".into(),
                is_active: true,
            }
        }
    }
}

/// `level` is where the bar is now, on its way to the one of the notice.
fn draw(painter: &mut Painter, layout: &Layout, glass: &Glass, face: &Face, level: f32) {
    let ink = painter.ink;
    let color = if face.is_active {
        ink.primary
    } else {
        ink.quiet
    };
    painter.canvas.glass(glass);
    let (x, y) = (layout.icon.center_x(), layout.icon.center_y());
    let square = painter.square(x, y, ICON);
    match face.mark {
        Mark::Symbol(symbol) => painter.canvas.symbol(symbol, &square, ink.primary),
        Mark::Swatch(rgb) => {
            let radius = square.h / 2.0;
            painter
                .canvas
                .mark(&square, radius, ColorRgba::hex(rgb, 1.0));
            // Otherwise, a color like that of the glass could not be told from it.
            let edge = faded(ink.primary, SWATCH_EDGE);
            painter.canvas.outline(&square, radius, 1.0, edge);
        }
    }
    if face.level.is_some() {
        let track = layout.track();
        let radius = track.h / 2.0;
        painter.canvas.recess(&track, radius);
        let filled = track.w * level.clamp(0.0, 1.0);
        if filled > 0.0 {
            let share = if face.is_active { 1.0 } else { INACTIVE };
            let fill = RectF::new(track.x, track.y, filled.max(track.h), track.h);
            let color = faded(ink.primary, share);
            painter.canvas.mark(&fill, radius, color);
        }
    } else {
        let color = ink.primary;
        painter.label(&face.name, &layout.middle, TextAlign::Leading, color);
    }
    painter.label(&face.value, &layout.value, TextAlign::Trailing, color);
}

pub struct HudOsd {
    /// `None` while it is closed.
    shown: Option<(Notice, Layout)>,
    level: Spring1D,
    window: PopoverWindow,
}

impl HudOsd {
    pub fn new(queue: Rc<EventQueue>) -> Result<Self> {
        Ok(Self {
            shown: None,
            level: Spring1D::new(0.0, LEVEL_OMEGA, 0.002),
            window: PopoverWindow::click_through(queue)?,
        })
    }

    pub fn window(&self) -> &PopoverWindow {
        &self.window
    }

    /// Shows something, for as long as the caller wants. `popover` is what is open above
    /// the dock, in monitor DIPs. The caller renders it next.
    pub fn show(
        &mut self,
        renderer: &mut Renderer,
        dock: &Placement,
        popover: Option<RectF>,
        notice: Notice,
    ) -> Result<()> {
        let before = self.shown.map(|(notice, _)| notice);
        let notice = before.map_or(notice, |before| before.then(notice));
        let place = place_above(dock, popover);
        let face = face(notice);
        let name = face.alone();
        let name = name.map(|name| renderer.measure(name, TextStyle::Label));
        let layout = Layout::new(&place, name);
        let scaled = Placement {
            scale: layout.scale,
            ..place
        };
        let rect = place.rect(layout.pane.w, layout.pane.h);
        self.window.open(renderer, &scaled, &rect)?;
        if let Some(level) = face.level {
            let is_same = |before| discriminant(&before) == discriminant(&notice);
            if before.is_some_and(is_same) {
                self.level.set_target(level);
            } else {
                self.level.snap_to(level);
            }
        }
        self.shown = Some((notice, layout));
        Ok(())
    }

    /// Its time is over.
    pub fn fade_out(&mut self) {
        self.window.fade_out();
    }

    pub fn hide(&mut self) {
        self.shown = None;
        self.window.hide();
    }

    pub fn needs_animation_tick(&self) -> bool {
        self.window.needs_animation_tick() || (self.shown.is_some() && !self.level.is_settled())
    }

    /// Returns whether the pill has faded away. Then nothing of it is left.
    pub fn tick(&mut self, dt: f32) -> bool {
        self.window.tick(dt);
        self.level.tick(dt);
        let is_gone = self.shown.is_some() && self.window.has_faded_out();
        if is_gone {
            self.hide();
        }
        is_gone
    }

    /// Draws a frame. Does nothing while the pill is closed.
    pub fn render(&mut self, renderer: &mut Renderer) -> Result<()> {
        let Some((notice, layout)) = self.shown else {
            return Ok(());
        };
        let glass = Glass {
            rect: layout.pane,
            radius: layout.pane.h / 2.0,
            tint: renderer.style().popover(),
            rim: Rim::Control,
        };
        let (face, level) = (face(notice), self.level.value());
        self.window.render(renderer, &[glass], |canvas| {
            draw(&mut Painter::new(canvas), &layout, &glass, &face, level);
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::control_state::Volume;
    use crate::platform::{live_test_lock, OleGuard};
    use crate::ui::popover::tests::place;
    use windows::Win32::UI::WindowsAndMessaging::{
        GetForegroundWindow, GetWindowLongPtrW, GWL_EXSTYLE, WS_EX_LAYERED, WS_EX_NOACTIVATE,
        WS_EX_TRANSPARENT,
    };

    fn volume(level: f32, muted: bool) -> Notice {
        Notice::Volume(Volume { level, muted })
    }

    fn all() -> Vec<Notice> {
        let switches = [false, true].map(|is_on| {
            [
                Notice::Microphone { is_muted: is_on },
                Notice::Wifi(is_on),
                Notice::Bluetooth(is_on),
                Notice::Radios(is_on),
            ]
        });
        let levels = [0.0, 0.01, 0.5, 1.0];
        let levels = levels.map(|level| [volume(level, false), Notice::Brightness(level)]);
        let others = [volume(0.4, true), picked(true), picked(false)];
        let others = others.into_iter().chain(clips());
        let switches = switches.into_iter().flatten();
        switches.chain(levels.concat()).chain(others).collect()
    }

    fn picked(is_copied: bool) -> Notice {
        let rgb = 0x0A84FF;
        Notice::Color { rgb, is_copied }
    }

    #[test]
    fn the_pill_says_what_was_changed() {
        let say = |notice| {
            let Face { mark, value, .. } = face(notice);
            let Mark::Symbol(symbol) = mark else {
                panic!("{notice:?} has no symbol");
            };
            (symbol, value.into_owned())
        };
        for (notice, symbol, value) in [
            (volume(0.24, false), Symbol::Volume(1), "24%"),
            (volume(1.0, false), Symbol::Volume(3), "100%"),
            (volume(0.24, true), Symbol::VolumeMuted, "Muted"),
            (Notice::Brightness(0.43), Symbol::Brightness, "43%"),
            (Notice::Wifi(false), Symbol::WifiOff, "Off"),
            (Notice::Bluetooth(true), Symbol::Bluetooth, "On"),
            (Notice::Radios(false), Symbol::WifiOff, "Off"),
        ] {
            assert_eq!(say(notice), (symbol, value.to_owned()));
        }
        let microphone = |is_muted| say(Notice::Microphone { is_muted });
        assert_eq!(microphone(true), (Symbol::MicrophoneMuted, "Muted".into()));
        assert_eq!(microphone(false), (Symbol::Microphone, "On".into()));
        for notice in all() {
            let Face { level, name, .. } = face(notice);
            assert_eq!(level.is_none(), !name.is_empty(), "either or: {notice:?}");
        }
    }

    fn clips() -> [Notice; 5] {
        [
            Outcome::Copied,
            Outcome::PictureCopied,
            Outcome::Busy,
            Outcome::Missing,
            Outcome::NoRoom,
        ]
        .map(Notice::Clip)
    }

    #[test]
    fn a_copy_is_confirmed_with_a_word() {
        let names = clips().map(|notice| {
            let face = face(notice);
            assert_eq!(face.alone(), Some(&*face.name));
            face.name.into_owned()
        });
        let [copied, picture, problems @ ..] = clips().map(Notice::shown_for);
        assert_eq!(names[..2], ["Copied", "Image copied"]);
        assert_eq!(names[2], "The clipboard is busy");
        assert_eq!((copied.as_millis(), picture), (1100, copied));
        for problem in problems {
            assert!(problem > copied, "bad news takes longer to read");
            assert_eq!(volume(0.5, false).shown_for(), problem);
        }
    }

    #[test]
    fn a_picked_color_is_named_and_shown() {
        for (is_copied, name) in [(true, "Copied #0A84FF"), (false, "The clipboard is busy")] {
            let face = face(picked(is_copied));
            assert_eq!(face.mark, Mark::Swatch(0x0A84FF));
            assert_eq!((&*face.name, &*face.value), (name, ""));
        }
    }

    #[test]
    fn it_stands_in_the_middle_directly_above_the_dock() {
        for (dpi, scale) in [(96, 1.0), (120, 1.0), (144, 1.3)] {
            let dock = place(dpi, 1200, scale);
            let above = place_above(&dock, None);
            assert_eq!(above.bottom, dock.bottom);
            let layout = Layout::new(&above, None);
            let rect = above.rect(layout.pane.w, layout.pane.h);
            assert!((rect.center_x() - dock.anchor_x).abs() < 0.01);
            assert!((rect.bottom() - dock.bottom).abs() < 0.01);
            assert!(rect.y >= NUSA_ZONE_HEIGHT);
        }
    }

    #[test]
    fn an_open_popover_stays_in_sight() {
        let dock = place(96, 1200, 1.0);
        let gap = theme::POPOVER_GAP;
        let popover = |w: f32, h: f32| dock.rect(w, h);
        let above = place_above(&dock, Some(popover(348.0, 308.0)));
        assert_eq!(above.bottom, dock.bottom - 308.0 - gap);
        // The launcher may reach up to Nusa's zone. The pill has to be somewhere.
        let tallest = popover(560.0, dock.bottom - NUSA_ZONE_HEIGHT);
        assert_eq!(place_above(&dock, Some(tallest)).bottom, dock.bottom);
        let last = popover(560.0, dock.bottom - NUSA_ZONE_HEIGHT - HEIGHT - gap);
        assert_eq!(place_above(&dock, Some(last)).bottom, last.y - gap);
        // A menu at the end of the dock is not in the way.
        let menu = RectF::new(1300.0, dock.bottom - 200.0, 220.0, 200.0);
        assert_eq!(place_above(&dock, Some(menu)).bottom, dock.bottom);
    }

    #[test]
    fn everything_has_a_place_of_its_own() {
        for scale in [1.0, 1.4] {
            let layout = Layout::new(&place(96, 1600, scale), None);
            let Layout {
                pane,
                icon,
                middle,
                value,
                ..
            } = layout;
            assert!(icon.x >= pane.h / 4.0, "clear of the round end");
            assert!(icon.right() < middle.x && middle.right() < value.x);
            assert!(value.right() <= pane.w - pane.h / 4.0);
            let track = layout.track();
            assert!((track.center_y() - icon.center_y()).abs() < 0.01);
            assert!(track.w >= 100.0 * scale);

            // A single word has a pill that is no wider than it needs.
            let word = Layout::new(&place(96, 1600, scale), Some(44.0));
            assert!(word.pane.w < 0.6 * pane.w && word.pane.h == pane.h);
            assert_eq!(word.icon, icon);
            assert!(word.middle.w >= 44.0 * scale);
            assert!((word.pane.w - word.middle.right() - icon.x).abs() < 0.01);
            let long = Layout::new(&place(96, 1600, scale), Some(900.0));
            assert_eq!(long.pane, pane, "never wider than the others");
        }
        // Only the pill gets smaller on a monitor that is too low for it.
        let mut low = place(96, 1200, 1.0);
        low.bottom = NUSA_ZONE_HEIGHT + 30.0;
        assert!(Layout::new(&low, None).pane.h <= 30.0);
    }

    /// On this PC. The pill stays for a few frames only.
    #[test]
    fn it_needs_nothing_from_anyone_and_leaves_nothing_behind() {
        let _live = live_test_lock();
        let _ole = OleGuard::new().unwrap();
        let mut renderer = Renderer::new().unwrap();
        let mut osd = HudOsd::new(Rc::new(EventQueue::default())).unwrap();
        // SAFETY: read-only queries.
        let (focus, style) = unsafe {
            let style = GetWindowLongPtrW(osd.window().hwnd(), GWL_EXSTYLE) as u32;
            (GetForegroundWindow(), style)
        };
        let expected = WS_EX_NOACTIVATE | WS_EX_TRANSPARENT | WS_EX_LAYERED;
        assert_eq!(style & expected.0, expected.0);

        for dpi in [96, 144] {
            let dock = place(dpi, 1200, 1.0);
            for notice in all() {
                osd.show(&mut renderer, &dock, None, notice).unwrap();
                osd.render(&mut renderer).unwrap();
            }
            assert!(osd.window().is_open() && osd.window().has_gpu_resources());
            osd.hide();
            assert!(!osd.window().is_open() && !osd.window().has_gpu_resources());
        }

        // All names and values fit.
        let dock = place(96, 1200, 1.0);
        for notice in all() {
            let face = face(notice);
            let mut width = |text: &str| renderer.measure(text, TextStyle::Label);
            let layout = Layout::new(&dock, face.alone().map(&mut width));
            assert!(width(&face.name) <= layout.middle.w, "{}", face.name);
            let has_room = face.value.is_empty() || width(&face.value) <= layout.value.w;
            assert!(has_room, "{}", face.value);
        }

        // A level glides to the next one of its kind, and to nothing else.
        osd.show(&mut renderer, &dock, None, volume(0.2, false))
            .unwrap();
        assert_eq!(osd.level.value(), 0.2);
        osd.show(&mut renderer, &dock, None, volume(0.3, false))
            .unwrap();
        assert_eq!((osd.level.value(), osd.level.target()), (0.2, 0.3));
        osd.show(&mut renderer, &dock, None, Notice::Brightness(0.9))
            .unwrap();
        assert_eq!(osd.level.value(), 0.9);
        osd.render(&mut renderer).unwrap();

        let settle = |osd: &mut HudOsd| (0..200).any(|_| osd.tick(1.0 / 60.0));
        assert!(!settle(&mut osd), "it stays until it is told to go");
        assert!(!osd.needs_animation_tick());
        osd.fade_out();
        assert!(osd.needs_animation_tick());
        assert!(!osd.tick(1.0 / 60.0), "not at once");
        // Another key brings it back.
        osd.show(&mut renderer, &dock, None, volume(0.3, false))
            .unwrap();
        assert!(!settle(&mut osd));
        osd.fade_out();
        assert!(settle(&mut osd));
        assert!(!osd.window().is_open() && !osd.window().has_gpu_resources());
        assert!(!osd.needs_animation_tick());
        // SAFETY: a read-only query.
        assert_eq!(unsafe { GetForegroundWindow() }, focus);
    }
}
