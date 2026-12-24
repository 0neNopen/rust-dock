//! The page about the battery, the memory and what Windows prefers.

use crate::core::energy_saver::Refusal;
use crate::core::geometry::RectF;
use crate::core::power_state::{Modes, PowerMode, PowerState};
use crate::ui::compositor::{TextAlign, TextStyle};
use crate::ui::icons_vec::Symbol;
use crate::ui::painter::{faded, Painter};
use crate::ui::theme;

use super::page::{row_parts, Note, Pointer, Row, Rows};
use super::{Control, INACTIVE};

const SUMMARY: f32 = 54.0;
const SAVER: f32 = 44.0;
const MEMORY: f32 = 46.0;
const MODES: f32 = 56.0;
/// Between the ends of a row and its text.
const PAD: f32 = 9.0;
const TOGGLE: (f32, f32) = (40.0, 22.0);

/// How full it is, and for how long.
struct Summary<'a>(&'a PowerState);

impl Row<Control> for Summary<'_> {
    fn height(&self, _: f32) -> f32 {
        SUMMARY
    }

    fn parts(&self, _: &RectF, _: f32) -> Vec<(Control, RectF)> {
        Vec::new()
    }

    fn draw(&self, painter: &mut Painter, row: &RectF, _: &Pointer) {
        let Some(battery) = self.0.battery() else {
            return;
        };
        let (s, ink) = (painter.s, painter.ink);
        let line = row.inset(PAD * s, 0.0);
        let percent = format!("{}%", battery.percent);
        let (start, end) = (TextAlign::Leading, TextAlign::Trailing);
        painter
            .canvas
            .text(&percent, &line, TextStyle::Headline, start, ink.primary);
        let detail = battery.time_left();
        let activity = RectF::new(line.x, row.center_y() - 17.0 * s, line.w, 17.0 * s);
        let time = RectF::new(line.x, row.center_y() + 1.0 * s, line.w, 15.0 * s);
        let activity = if detail.is_some() {
            activity
        } else {
            line // The only one stands in the middle.
        };
        painter.label(battery.activity(), &activity, end, ink.primary);
        if let Some(detail) = detail {
            painter.caption(&detail, &time, end);
        }
    }
}

struct Saver<'a> {
    power: &'a PowerState,
    /// Where the knob of its switch is.
    knob: f32,
}

impl Saver<'_> {
    /// What it does, or why it is not on.
    fn detail(&self) -> &'static str {
        match self.power.refusal() {
            Some(Refusal::PluggedIn) => "Starts only on battery on this PC",
            Some(Refusal::Windows) => "Windows does not allow this change",
            None => "Dims the display to save battery",
        }
    }
}

fn toggle(row: &RectF, s: f32) -> RectF {
    let (width, height) = (TOGGLE.0 * s, TOGGLE.1 * s);
    let x = row.right() - PAD * s - width;
    RectF::new(x, row.center_y() - height / 2.0, width, height)
}

impl Row<Control> for Saver<'_> {
    fn height(&self, _: f32) -> f32 {
        SAVER
    }

    fn parts(&self, row: &RectF, _: f32) -> Vec<(Control, RectF)> {
        vec![(Control::EnergySaver, *row)]
    }

    fn draw(&self, painter: &mut Painter, row: &RectF, pointer: &Pointer) {
        let s = painter.s;
        let active = pointer.on(Control::EnergySaver);
        if let Some(is_pressed) = active {
            painter.highlight_row(row, is_pressed);
        }
        let parts = row_parts(row, TOGGLE.0 + 2.0 * PAD, s);
        painter.row_badge(Symbol::Leaf, &parts.badge, self.power.is_saving());
        painter.row_text(&parts, "Energy Saver", Some(self.detail()));
        let area = painter.canvas.on_pixels(&toggle(row, s));
        painter.toggle(&area, self.knob, 1.0, active.is_some());
    }
}

/// How much of the memory is in use.
struct MemoryRow<'a>(&'a PowerState);

impl Row<Control> for MemoryRow<'_> {
    fn height(&self, _: f32) -> f32 {
        MEMORY
    }

    fn parts(&self, _: &RectF, _: f32) -> Vec<(Control, RectF)> {
        Vec::new()
    }

    fn draw(&self, painter: &mut Painter, row: &RectF, _: &Pointer) {
        const BAR: f32 = 6.0;
        let (s, ink) = (painter.s, painter.ink);
        let line = row.inset(PAD * s, 0.0);
        let text = RectF::new(line.x, row.y + 7.0 * s, line.w, 17.0 * s);
        painter.label("Memory", &text, TextAlign::Leading, ink.primary);
        let bar = RectF::new(line.x, row.y + 30.0 * s, line.w, BAR * s);
        let bar = painter.canvas.on_pixels(&bar);
        let radius = bar.h / 2.0;
        painter.canvas.recess(&bar, radius);
        let Some(memory) = self.0.memory() else {
            return; // The thread answers right after the page has opened.
        };
        painter.caption(&memory.summary(), &text, TextAlign::Trailing);
        let color = if memory.is_tight() {
            theme::ACCENT_RED
        } else {
            faded(ink.primary, 0.8)
        };
        let used = bar.w * f32::from(memory.percent) / 100.0;
        let used = RectF::new(bar.x, bar.y, used.max(bar.h), bar.h);
        painter.canvas.fill(&used, radius, color);
    }
}

/// What Windows prefers.
struct ModeRow<'a>(&'a PowerState);

fn segments(row: &RectF, s: f32) -> [(PowerMode, RectF); 3] {
    const HEIGHT: f32 = 28.0;
    let line = row.inset(PAD * s, 0.0);
    let (y, width) = (row.bottom() - (HEIGHT + 3.0) * s, line.w / 3.0);
    let mut index = 0.0;
    PowerMode::ALL.map(|mode| {
        let segment = RectF::new(line.x + index * width, y, width, HEIGHT * s);
        index += 1.0;
        (mode, segment)
    })
}

impl ModeRow<'_> {
    /// Windows decides about the mode while it saves energy.
    fn can_choose(&self) -> bool {
        matches!(self.0.modes(), Modes::Chosen(_)) && !self.0.is_saving()
    }

    fn hint(&self) -> &'static str {
        match self.0.modes() {
            Modes::Missing => "Not available on this PC",
            _ if self.0.is_saving() => "Set by Energy Saver",
            _ if self.0.is_mode_refused() => "Windows does not allow this change",
            _ => "",
        }
    }
}

impl Row<Control> for ModeRow<'_> {
    fn height(&self, _: f32) -> f32 {
        MODES
    }

    fn parts(&self, row: &RectF, s: f32) -> Vec<(Control, RectF)> {
        let segments = segments(row, s).into_iter();
        segments
            .filter(|_| self.can_choose())
            .map(|(mode, area)| (Control::Mode(mode), area))
            .collect()
    }

    fn draw(&self, painter: &mut Painter, row: &RectF, pointer: &Pointer) {
        let (s, ink) = (painter.s, painter.ink);
        let line = row.inset(PAD * s, 0.0);
        let text = RectF::new(line.x, row.y + 5.0 * s, line.w, 17.0 * s);
        painter.label("Power mode", &text, TextAlign::Leading, ink.primary);
        painter.caption(self.hint(), &text, TextAlign::Trailing);
        let segments = segments(row, s);
        let all = segments[0].1.union(segments[2].1);
        let all = painter.canvas.on_pixels(&all);
        let radius = 9.0 * s;
        painter.canvas.recess(&all, radius);
        let can_choose = self.can_choose();
        for (mode, area) in segments {
            let area = painter.canvas.on_pixels(&area.inset(2.0 * s, 2.0 * s));
            let (radius, is_chosen) = (7.0 * s, self.0.modes() == Modes::Chosen(mode));
            // Only where it can be switched.
            let is_blue = is_chosen && can_choose;
            if is_blue {
                painter.canvas.fill(&area, radius, theme::ACCENT_BLUE);
            } else if is_chosen {
                painter.canvas.fill(&area, radius, faded(ink.primary, 0.14));
            }
            if let Some(is_pressed) = pointer.on(Control::Mode(mode)) {
                painter.highlight(&area, radius, is_pressed);
            }
            if is_blue {
                painter.label_on_accent(mode.name(), &area);
                continue;
            }
            let share = match (can_choose, is_chosen) {
                (true, _) => 1.0,
                (false, true) => 0.8,
                (false, false) => INACTIVE,
            };
            let color = faded(ink.primary, share);
            painter.label(mode.name(), &area, TextAlign::Center, color);
        }
    }
}

/// `knob` is where the switch of Energy Saver is right now.
pub(super) fn rows(power: &PowerState, knob: f32) -> Rows<'_> {
    if power.battery().is_none() {
        // It was taken out while the page was open.
        return vec![Box::new(Note::new(Symbol::Battery, "No battery"))];
    }
    vec![
        Box::new(Summary(power)),
        Box::new(Saver { power, knob }),
        Box::new(MemoryRow(power)),
        Box::new(ModeRow(power)),
    ]
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::core::events::Surface;
    use crate::core::power_state::{Battery, Memory, Power, Vitals};
    use crate::platform::window::OverlayWindow;
    use crate::platform::{live_test_lock, OleGuard};
    use crate::ui::compositor::{tests::Frame, Renderer};
    use crate::ui::theme::Ink;
    use std::rc::Rc;

    /// Everything that the page can say in one line, and the room for it.
    pub(crate) const TEXTS: [(&str, f32); 5] = [
        ("Dims the display to save battery", 232.0),
        ("Starts only on battery on this PC", 232.0),
        ("Windows does not allow this change", 232.0),
        ("Not available on this PC", 200.0),
        ("Set by Energy Saver", 200.0),
    ];

    pub(crate) fn state(percent: u8, plugged_in: bool, vitals: Vitals) -> PowerState {
        let mut state = PowerState::default();
        let battery = Battery {
            percent,
            plugged_in,
            is_charging: plugged_in,
            seconds_left: (!plugged_in).then_some(11_520),
        };
        let power = Power {
            battery: Some(battery),
            is_saving: false,
        };
        state.update(vitals, power);
        state
    }

    pub(crate) fn vitals(modes: Modes) -> Vitals {
        Vitals {
            modes,
            memory: Some(Memory {
                used: 5_800_000_000,
                total: 8_300_000_000,
                percent: 70,
            }),
            ..Vitals::default()
        }
    }

    fn controls(state: &PowerState) -> Vec<Control> {
        let row = RectF::new(6.0, 58.0, 336.0, 56.0);
        let rows = rows(state, 0.0);
        let parts = rows.iter().flat_map(|row_| row_.parts(&row, 1.0));
        parts.map(|(control, _)| control).collect()
    }

    /// The smallest list of a laptop shows everything without scrolling.
    #[test]
    fn the_page_fits_without_scrolling() {
        let state = state(62, false, vitals(Modes::Chosen(PowerMode::Balanced)));
        let rows = rows(&state, 0.0);
        let height: f32 = rows.iter().map(|row| row.height(200.0)).sum();
        assert_eq!(height, 200.0);
    }

    #[test]
    fn the_modes_can_be_chosen_only_where_windows_lets_them() {
        let chosen = vitals(Modes::Chosen(PowerMode::Balanced));
        let mut laptop = state(62, false, chosen);
        let all = PowerMode::ALL.map(Control::Mode);
        assert_eq!(controls(&laptop)[..1], [Control::EnergySaver]);
        assert_eq!(controls(&laptop)[1..], all);
        laptop.request_saver(1, true);
        assert_eq!(controls(&laptop), [Control::EnergySaver]);
        assert_eq!(ModeRow(&laptop).hint(), "Set by Energy Saver");
        for modes in [Modes::Unknown, Modes::Missing] {
            let state = state(62, false, vitals(modes));
            assert_eq!(controls(&state), [Control::EnergySaver], "{modes:?}");
        }
    }

    #[test]
    fn a_refusal_is_told_where_it_happened() {
        let refused = |refusal, mode_refused| Vitals {
            refusal,
            mode_refused,
            ..vitals(Modes::Chosen(PowerMode::Balanced))
        };
        let detail = |vitals| {
            let state = state(62, true, vitals);
            let saver = Saver {
                power: &state,
                knob: 0.0,
            };
            (saver.detail(), ModeRow(&state).hint())
        };
        let usual = "Dims the display to save battery";
        assert_eq!(detail(refused(None, false)), (usual, ""));
        let plugged_in = refused(Some(Refusal::PluggedIn), false);
        assert_eq!(detail(plugged_in).0, "Starts only on battery on this PC");
        let refusal = "Windows does not allow this change";
        assert_eq!(detail(refused(Some(Refusal::Windows), false)).0, refusal);
        assert_eq!(detail(refused(None, true)), (usual, refusal));
    }

    #[test]
    fn the_modes_share_the_width_of_the_row() {
        for s in [0.85, 1.0, 1.5] {
            let row = RectF::new(6.0, 58.0, 336.0 * s, MODES * s);
            let segments = segments(&row, s);
            for pair in segments.windows(2) {
                assert!((pair[1].1.x - pair[0].1.right()).abs() < 0.01);
            }
            assert!((segments[0].1.x - (row.x + PAD * s)).abs() < 0.01);
            assert!((segments[2].1.right() - (row.right() - PAD * s)).abs() < 0.01);
            assert!(segments[0].1.y >= row.y + 22.0 * s, "below the title");
            assert!(segments[0].1.bottom() <= row.bottom());
            let toggle = toggle(&row, s);
            assert!(toggle.right() < row.right() && toggle.y > row.y);
        }
    }

    /// The row on nothing, and where its segments are.
    fn drawn(state: &PowerState, ink: Ink) -> (Frame, [RectF; 3]) {
        let _ole = OleGuard::new().unwrap();
        let mut renderer = Renderer::new().unwrap();
        let window = OverlayWindow::new(Surface::ControlCenter, Rc::default()).unwrap();
        let mut surface = renderer.create_surface(window.hwnd()).unwrap();
        renderer.resize_surface(&mut surface, 348, 64, 96).unwrap();
        let area = RectF::new(6.0, 4.0, 336.0, MODES);
        let frame = renderer.pixels(&surface, ink, |canvas| {
            ModeRow(state).draw(&mut Painter::new(canvas), &area, &Pointer::default());
        });
        (frame, segments(&area, 1.0).map(|(_, segment)| segment))
    }

    /// The outline of dark ink is light, and would make white letters thick.
    #[test]
    fn the_chosen_mode_looks_the_same_with_every_ink() {
        let _live = live_test_lock();
        let state = state(62, false, vitals(Modes::Chosen(PowerMode::Balanced)));
        let [light, dark] = [Ink::LIGHT, Ink::DARK].map(|ink| drawn(&state, ink));
        let inside = light.1[1].inset(4.0, 4.0);
        for y in inside.y as i32..inside.bottom() as i32 {
            for x in inside.x as i32..inside.right() as i32 {
                let (x, y) = (x as f32, y as f32);
                assert_eq!(light.0.at(x, y), dark.0.at(x, y), "at {x}, {y}");
            }
        }
    }

    #[test]
    fn what_cannot_be_chosen_is_not_blue() {
        let _live = live_test_lock();
        let mut state = state(62, false, vitals(Modes::Chosen(PowerMode::Balanced)));
        let is_blue = |state: &PowerState, ink| {
            let (frame, segments) = drawn(state, ink);
            // Beside the text.
            let [blue, _, red, alpha] = frame.at(segments[1].x + 6.0, segments[1].center_y());
            assert!(alpha > 0, "it can be told from the others");
            blue > red + 40
        };
        for ink in [Ink::LIGHT, Ink::DARK] {
            assert!(is_blue(&state, ink));
        }
        state.request_saver(1, true);
        for ink in [Ink::LIGHT, Ink::DARK] {
            assert!(!is_blue(&state, ink));
        }
    }

    #[test]
    fn a_battery_that_is_taken_out_leaves_a_note() {
        assert!(controls(&PowerState::default()).is_empty());
        assert_eq!(rows(&PowerState::default(), 0.0).len(), 1);
    }
}
