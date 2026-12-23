//! What a second display shows: the choices of Win+P on a pane of glass.
//!
//! The popover only shows and asks. Windows changes the displays on a thread, see
//! `platform::display_project`.

use std::borrow::Cow;
use std::rc::Rc;

use windows::core::Result;

use crate::core::events::{Key, Surface};
use crate::core::geometry::RectF;
use crate::platform::display_project::{DisplayTopology, Failure, Report};
use crate::platform::window::{cursor_position, EventQueue};
use crate::ui::compositor::{Glass, Renderer, Rim, TextAlign};
use crate::ui::icons_vec::Symbol;
use crate::ui::painter::Painter;
use crate::ui::popover::{Placement, PopoverWindow, Selection};
use crate::ui::theme;

/// What the user has asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Choice {
    Switch(DisplayTopology),
    /// The page of the Windows settings.
    Settings,
    /// The displays are like this already.
    Close,
}

const TOPOLOGIES: [(DisplayTopology, Symbol, &str); 4] = [
    (
        DisplayTopology::Internal,
        Symbol::PcScreen,
        "PC screen only",
    ),
    (DisplayTopology::Clone, Symbol::Duplicate, "Duplicate"),
    (DisplayTopology::Extend, Symbol::Extend, "Extend"),
    (
        DisplayTopology::External,
        Symbol::SecondScreen,
        "Second screen only",
    ),
];
/// The last row leads to the Windows settings.
const ROWS: usize = TOPOLOGIES.len() + 1;
const MORE: &str = "More Display settings";

// ----- layout -------------------------------------------------------------

const WIDTH: f32 = theme::PROJECT_POPOVER_WIDTH;
/// Between the edge of the pane and its rows, whose corners have the same center.
const INSET: f32 = 6.0;
const ROW_RADIUS: f32 = theme::PANE_RADIUS - INSET;
const TEXT_INSET: f32 = 14.0;
const HEADER_HEIGHT: f32 = 46.0;
const ROW_HEIGHT: f32 = 44.0;
const SEPARATOR_HEIGHT: f32 = 9.0;
const MORE_HEIGHT: f32 = 36.0;
const HEIGHT: f32 = 2.0 * INSET
    + HEADER_HEIGHT
    + TOPOLOGIES.len() as f32 * ROW_HEIGHT
    + SEPARATOR_HEIGHT
    + MORE_HEIGHT;
const ICON: f32 = 36.0;
const ICON_CENTER: f32 = 32.0;
/// Between the left edge of a row and its label.
const LABEL_LEFT: f32 = 60.0;

/// Where everything is, in window DIPs.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Layout {
    /// The scale of the popover, or less where the monitor is too low for that.
    scale: f32,
    pane: RectF,
    title: RectF,
    status: RectF,
    rows: [RectF; ROWS],
    rule: RectF,
}

impl Layout {
    fn new(place: &Placement) -> Self {
        let s = place.fit(WIDTH, HEIGHT);
        let rect = |x: f32, y: f32, w: f32, h: f32| RectF::new(x * s, y * s, w * s, h * s);
        let (width, text) = (WIDTH - 2.0 * INSET, INSET + TEXT_INSET);
        let top = INSET + HEADER_HEIGHT;
        let more = top + TOPOLOGIES.len() as f32 * ROW_HEIGHT + SEPARATOR_HEIGHT;
        Self {
            scale: s,
            pane: rect(0.0, 0.0, WIDTH, HEIGHT),
            title: rect(text, INSET + 5.0, WIDTH - 2.0 * text, 18.0),
            status: rect(text, INSET + 23.0, WIDTH - 2.0 * text, 16.0),
            rows: std::array::from_fn(|index| match index {
                index if index < TOPOLOGIES.len() => {
                    let y = top + index as f32 * ROW_HEIGHT;
                    rect(INSET, y, width, ROW_HEIGHT)
                }
                _ => rect(INSET, more, width, MORE_HEIGHT),
            }),
            rule: rect(text, more - SEPARATOR_HEIGHT / 2.0, WIDTH - 2.0 * text, 1.0),
        }
    }

    fn hit_test(&self, x: f32, y: f32) -> Option<usize> {
        self.rows.iter().position(|row| row.contains(x, y))
    }
}

/// Where an arrow key leads, in a circle.
fn step(from: Option<usize>, key: Key) -> Option<usize> {
    match (key, from) {
        (Key::Down, from) => Some(from.map_or(0, |index| (index + 1) % ROWS)),
        (Key::Up, from) => Some((from.unwrap_or(0) + ROWS - 1) % ROWS),
        _ => from,
    }
}

// ----- page ---------------------------------------------------------------

/// The open popover.
#[derive(Debug)]
struct Page {
    layout: Layout,
    selection: Selection,
    report: Report,
    /// How many requests were made. The report says how many of them are done.
    requested: u32,
}

impl Page {
    fn new(layout: Layout, report: Report) -> Self {
        Self {
            layout,
            selection: Selection::default(),
            report,
            requested: report.finished,
        }
    }

    fn is_switching(&self) -> bool {
        self.requested > self.report.finished
    }

    fn topology(&self) -> Option<DisplayTopology> {
        self.report.displays?.topology
    }

    fn choose(&mut self, index: usize) -> Option<Choice> {
        let Some((topology, ..)) = TOPOLOGIES.get(index) else {
            return Some(Choice::Settings);
        };
        if self.is_switching() {
            return None; // One after the other.
        }
        if self.topology() == Some(*topology) {
            return Some(Choice::Close);
        }
        self.requested += 1;
        Some(Choice::Switch(*topology))
    }

    /// Returns what Enter has confirmed.
    fn key(&mut self, key: Key) -> Option<Choice> {
        if key == Key::Enter {
            let chosen = self.selection.chosen()?;
            return self.choose(chosen);
        }
        self.selection.choose(step(self.selection.chosen(), key));
        None
    }

    /// Returns whether a switch has succeeded.
    fn update(&mut self, report: Report) -> bool {
        let was_switching = self.is_switching();
        self.report = report;
        was_switching && !self.is_switching() && report.failure.is_none()
    }

    /// The line below the title, and whether it says that something went wrong.
    fn status(&self) -> (Cow<'static, str>, bool) {
        let displays = self.report.displays;
        let has_second = displays.is_some_and(|displays| displays.has_second());
        if self.is_switching() && has_second {
            return ("Switching…".into(), false);
        }
        match (self.report.failure, displays) {
            (Some(Failure::NoSecondDisplay), _) => ("Connect a second display first.".into(), true),
            (Some(Failure::Refused(_)), _) => ("Windows cannot switch to this.".into(), true),
            (None, None) => ("".into(), false),
            (None, Some(displays)) if has_second => {
                let count = displays.connected;
                (format!("{count} displays are connected.").into(), false)
            }
            (None, Some(_)) => ("No second display is connected.".into(), false),
        }
    }

    /// Whether a row can do nothing, because there is only one display.
    fn is_dimmed(&self, index: usize) -> bool {
        let topology = TOPOLOGIES.get(index).map(|(topology, ..)| *topology);
        let is_single = self.report.displays.is_some_and(|now| !now.has_second());
        topology.is_some() && topology != self.topology() && is_single
    }

    fn draw(&self, painter: &mut Painter, glass: &Glass) {
        let (layout, ink, s) = (&self.layout, painter.ink, painter.s);
        let active = self.selection.active();
        let is_current = |index: usize| {
            let topology = TOPOLOGIES.get(index).map(|(topology, ..)| *topology);
            topology.is_some() && topology == self.topology()
        };
        for (index, row) in layout.rows.iter().enumerate() {
            let is_pressed = active.filter(|(on, _)| *on == index);
            let line = painter.canvas.on_pixels(row);
            let radius = (ROW_RADIUS * s).min(line.h / 2.0);
            if is_current(index) || is_pressed.is_some() {
                painter.canvas.recess(&line, radius);
            }
            if let Some((_, is_pressed)) = is_pressed {
                painter.highlight(&line, radius, is_pressed);
            }
        }
        painter.canvas.glass(glass);

        painter.label("Project", &layout.title, TextAlign::Leading, ink.primary);
        let (status, is_warning) = self.status();
        let mut line = layout.status;
        if is_warning {
            let (x, y) = (line.x + 3.0 * s, line.center_y() + 0.5 * s);
            painter.canvas.dot(x, y, 6.0 * s, theme::ACCENT_AMBER);
            line.x += 12.0 * s;
            line.w -= 12.0 * s;
        }
        painter.caption(&status, &line, TextAlign::Leading);

        for (index, row) in layout.rows.iter().enumerate() {
            let share = if self.is_dimmed(index) { 0.5 } else { 1.0 };
            let color = ink.primary.with_alpha(ink.primary.a * share);
            let (symbol, side, label) = match TOPOLOGIES.get(index) {
                Some((_, symbol, label)) => (*symbol, ICON, *label),
                None => (Symbol::Settings, 18.0, MORE),
            };
            let center_x = row.x + ICON_CENTER * s;
            let square = painter.square(center_x, row.center_y(), side);
            painter.canvas.symbol(symbol, &square, color);
            let left = row.x + LABEL_LEFT * s;
            let text = RectF::new(left, row.y, row.right() - TEXT_INSET * s - left, row.h);
            painter.label(label, &text, TextAlign::Leading, color);
            if is_current(index) {
                let (width, height) = (3.0 * s, 18.0 * s);
                let y = row.center_y() - height / 2.0;
                let mark = RectF::new(row.x + 4.0 * s, y, width, height);
                painter.canvas.fill(&mark, width / 2.0, theme::ACCENT_BLUE);
            }
        }
        painter.canvas.rule(&layout.rule);
    }
}

// ----- window -------------------------------------------------------------

pub struct ProjectPopover {
    /// `None` while it is closed.
    page: Option<Page>,
    window: PopoverWindow,
}

impl ProjectPopover {
    pub fn new(queue: Rc<EventQueue>) -> Result<Self> {
        Ok(Self {
            page: None,
            window: PopoverWindow::new(Surface::Project, queue)?,
        })
    }

    pub fn window(&self) -> &PopoverWindow {
        &self.window
    }

    /// Opens the popover, or moves it. The caller renders it next.
    pub fn show(&mut self, renderer: &Renderer, place: &Placement, report: Report) -> Result<()> {
        let layout = Layout::new(place);
        let scaled = Placement {
            scale: layout.scale,
            ..*place
        };
        let rect = place.rect(layout.pane.w, layout.pane.h);
        self.window.open(renderer, &scaled, &rect)?;
        match &mut self.page {
            Some(page) => page.layout = layout,
            None => {
                let mut page = Page::new(layout, report);
                let bounds = self.window.bounds();
                let cursor = cursor_position();
                let cursor = cursor.map(|(x, y)| (x - bounds.left, y - bounds.top));
                page.selection = Selection::around(cursor);
                self.page = Some(page);
            }
        }
        Ok(())
    }

    pub fn hide(&mut self) {
        self.page = None;
        self.window.hide();
    }

    /// Takes what is known now. Returns whether the displays have changed as the
    /// user wanted.
    pub fn update(&mut self, report: Report) -> bool {
        self.page.as_mut().is_some_and(|page| page.update(report))
    }

    fn hit_test(&self, x: i32, y: i32) -> Option<usize> {
        let (x, y) = self.window.to_dips(x, y);
        self.page.as_ref()?.layout.hit_test(x, y)
    }

    pub fn press(&mut self, x: i32, y: i32) {
        let on = self.hit_test(x, y);
        if let Some(page) = &mut self.page {
            page.selection.press(on);
        }
    }

    /// Returns whether something looks different.
    pub fn moved(&mut self, x: i32, y: i32) -> bool {
        let on = self.hit_test(x, y);
        let page = self.page.as_mut();
        page.is_some_and(|page| page.selection.moved((x, y), on))
    }

    /// Returns what was clicked.
    pub fn release(&mut self, x: i32, y: i32) -> Option<Choice> {
        let on = self.hit_test(x, y);
        let page = self.page.as_mut()?;
        let index = page.selection.release(on)?;
        page.choose(index)
    }

    /// Returns whether something looks different.
    pub fn left(&mut self) -> bool {
        let page = self.page.as_mut();
        page.is_some_and(|page| page.selection.left())
    }

    /// The pointer was taken away in the middle of a press.
    pub fn cancel(&mut self) {
        if let Some(page) = &mut self.page {
            page.selection.cancel();
        }
    }

    /// Follows the arrow keys, and returns what Enter has confirmed.
    pub fn key(&mut self, key: Key) -> Option<Choice> {
        self.page.as_mut()?.key(key)
    }

    pub fn tick(&mut self, dt: f32) {
        self.window.tick(dt);
    }

    /// Draws a frame. Does nothing while the popover is closed.
    pub fn render(&mut self, renderer: &mut Renderer) -> Result<()> {
        let Some(page) = &self.page else {
            return Ok(());
        };
        let glass = Glass {
            rect: page.layout.pane,
            radius: theme::PANE_RADIUS * page.layout.scale,
            tint: renderer.style().popover(),
            rim: Rim::Control,
        };
        self.window.render(renderer, &[glass], |canvas| {
            page.draw(&mut Painter::new(canvas), &glass);
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::platform::display_project::Displays;
    use crate::platform::{live_test_lock, OleGuard};
    use crate::ui::compositor::TextStyle;
    use crate::ui::popover::tests::place;

    fn report(connected: usize, topology: DisplayTopology) -> Report {
        Report {
            displays: Some(Displays {
                connected,
                topology: Some(topology),
            }),
            ..Report::default()
        }
    }

    fn page(report: Report) -> Page {
        Page::new(Layout::new(&place(96, 1200, 1.0)), report)
    }

    #[test]
    fn the_rows_are_those_of_windows() {
        let names = TOPOLOGIES.map(|(_, _, name)| name);
        let expected = [
            "PC screen only",
            "Duplicate",
            "Extend",
            "Second screen only",
        ];
        assert_eq!(names, expected);
        let order = TOPOLOGIES.map(|(topology, ..)| topology);
        assert_eq!(order, DisplayTopology::ALL);
    }

    #[test]
    fn everything_has_a_place_of_its_own() {
        for scale in [1.0, 1.4] {
            let layout = Layout::new(&place(96, 1600, scale));
            assert_eq!(layout.scale, scale);
            assert!((layout.pane.w - 276.0 * scale).abs() < 0.01);
            let mut parts = vec![layout.title, layout.status];
            parts.extend(&layout.rows[..TOPOLOGIES.len()]);
            parts.extend([layout.rule, layout.rows[ROWS - 1]]);
            for (index, part) in parts.iter().enumerate() {
                assert_eq!(layout.pane.union(*part), layout.pane, "{part:?}");
                if let Some(next) = parts.get(index + 1) {
                    assert!(part.bottom() <= next.y + 0.01, "{part:?}, {next:?}");
                }
            }
            for (index, row) in layout.rows.iter().enumerate() {
                let hit = layout.hit_test(row.center_x(), row.center_y());
                assert_eq!(hit, Some(index));
            }
            let title = layout.title;
            assert_eq!(layout.hit_test(title.center_x(), title.center_y()), None);
            assert_eq!(layout.hit_test(-1.0, layout.rows[0].center_y()), None);
        }
    }

    #[test]
    fn the_popover_stays_out_of_nusas_zone() {
        for dpi in [96, 120, 144] {
            for height in [1600, 1200, 1080, 900] {
                for scale in [1.0, 1.4] {
                    let place = place(dpi, height, scale);
                    let layout = Layout::new(&place);
                    let rect = place.rect(layout.pane.w, layout.pane.h);
                    assert!(rect.y >= 240.0, "{height} px, {dpi} dpi: {rect:?}");
                    assert_eq!(rect.bottom(), place.bottom);
                    assert!((rect.center_x() - place.anchor_x).abs() < 0.01);
                    assert!(layout.scale <= scale);
                }
            }
        }
        for dpi in [96, 120, 144] {
            let layout = Layout::new(&place(dpi, 1200, 1.0));
            assert_eq!(layout.scale, 1.0, "nothing has to shrink at {dpi} dpi");
        }
    }

    #[test]
    fn arrow_keys_go_around_and_enter_confirms() {
        let mut page = page(report(2, DisplayTopology::Extend));
        assert_eq!(page.key(Key::Enter), None, "nothing is chosen in advance");
        for index in (0..ROWS).chain([0]) {
            assert_eq!(page.key(Key::Down), None);
            assert_eq!(page.selection.chosen(), Some(index));
        }
        page.key(Key::Left);
        page.key(Key::Right);
        page.key(Key::Escape);
        assert_eq!(page.selection.chosen(), Some(0));
        page.key(Key::Up);
        assert_eq!(page.key(Key::Enter), Some(Choice::Settings));
        page.key(Key::Up);
        let external = Choice::Switch(DisplayTopology::External);
        assert_eq!(page.key(Key::Enter), Some(external));

        let mut page = super::tests::page(Report::default());
        page.key(Key::Up);
        assert_eq!(page.selection.chosen(), Some(ROWS - 1), "from the end");
    }

    #[test]
    fn what_is_there_already_only_closes_the_popover() {
        for (index, topology) in DisplayTopology::ALL.into_iter().enumerate() {
            for connected in [1, 2] {
                let mut page = page(report(connected, topology));
                assert_eq!(page.choose(index), Some(Choice::Close));
                assert!(!page.is_switching());
            }
        }
    }

    #[test]
    fn one_switch_ends_before_the_next_one_begins() {
        let before = report(2, DisplayTopology::Internal);
        let mut page = page(before);
        assert_eq!(page.status(), ("2 displays are connected.".into(), false));
        let extend = Choice::Switch(DisplayTopology::Extend);
        assert_eq!(page.choose(2), Some(extend));
        assert_eq!(page.status(), ("Switching…".into(), false));
        assert_eq!(page.choose(1), None, "Windows is busy");
        assert_eq!(page.choose(ROWS - 1), Some(Choice::Settings));
        assert!(!page.update(before), "an old report");
        assert!(page.is_switching());
        let after = Report {
            finished: 1,
            ..report(2, DisplayTopology::Extend)
        };
        assert!(page.update(after));
        assert!(!page.is_switching() && page.topology() == Some(DisplayTopology::Extend));
        assert!(!page.update(after), "that is not news");
    }

    /// The reason is on the pane, and everything stays as it is.
    #[test]
    fn a_failure_is_explained() {
        let single = report(1, DisplayTopology::Internal);
        let mut page = page(single);
        let hint = ("No second display is connected.".into(), false);
        assert_eq!(page.status(), hint);
        let dimmed: Vec<_> = (0..ROWS).map(|index| page.is_dimmed(index)).collect();
        assert_eq!(dimmed, [false, true, true, true, false]);

        let external = Choice::Switch(DisplayTopology::External);
        assert_eq!(page.choose(3), Some(external), "it may just have come");
        assert_eq!(page.status(), hint, "no text for a few milliseconds");
        let failed = |finished, failure, report| Report {
            finished,
            failure: Some(failure),
            ..report
        };
        assert!(!page.update(failed(1, Failure::NoSecondDisplay, single)));
        let expected = ("Connect a second display first.".into(), true);
        assert_eq!(page.status(), expected);
        assert_eq!(page.topology(), Some(DisplayTopology::Internal));

        assert_eq!(page.choose(3), Some(external), "again");
        let two = report(2, DisplayTopology::Internal);
        assert!(!page.update(failed(2, Failure::Refused(31), two)));
        let expected = ("Windows cannot switch to this.".into(), true);
        assert_eq!(page.status(), expected);
        assert!((0..ROWS).all(|index| !page.is_dimmed(index)));
    }

    #[test]
    fn nothing_is_claimed_before_windows_has_answered() {
        let page = page(Report::default());
        assert_eq!(page.status(), ("".into(), false));
        assert_eq!(page.topology(), None);
        assert!((0..ROWS).all(|index| !page.is_dimmed(index)));
    }

    #[test]
    fn a_closed_popover_keeps_nothing_on_the_gpu() {
        let _live = live_test_lock();
        let _ole = OleGuard::new().unwrap();
        let mut renderer = Renderer::new().unwrap();
        let mut popover = ProjectPopover::new(Rc::default()).unwrap();
        for dpi in [96, 120, 144] {
            let place = place(dpi, 1200, 1.0);
            let now = report(2, DisplayTopology::Extend);
            popover.show(&renderer, &place, now).unwrap();
            popover.render(&mut renderer).unwrap();
            assert!(popover.window().is_open() && popover.window().has_gpu_resources());
            let k = dpi as f32 / 96.0;
            assert!(popover.window().bounds().top as f32 >= 240.0 * k);

            let row = Layout::new(&place).rows[1];
            let (x, y) = ((row.center_x() * k) as i32, (row.center_y() * k) as i32);
            assert!(popover.moved(x, y));
            popover.press(x, y);
            let duplicate = Choice::Switch(DisplayTopology::Clone);
            assert_eq!(popover.release(x, y), Some(duplicate));
            assert_eq!(popover.release(x, y), None, "without a press");
            popover.render(&mut renderer).unwrap();
            // What was chosen stays while the popover is only moved.
            popover.show(&renderer, &place, now).unwrap();
            let done = Report {
                finished: 1,
                ..report(2, DisplayTopology::Clone)
            };
            assert!(popover.update(done));
            popover.render(&mut renderer).unwrap();
            assert!(popover.left() && !popover.left());

            popover.hide();
            assert!(!popover.window().is_open() && !popover.window().has_gpu_resources());
            assert!(!popover.moved(x, y + 1) && !popover.update(now));
            assert_eq!(popover.key(Key::Down), None);
            popover.render(&mut renderer).unwrap();
            assert!(!popover.window().has_gpu_resources(), "stays closed");
        }
    }

    #[test]
    fn all_text_has_enough_room() {
        let _live = live_test_lock();
        let _ole = OleGuard::new().unwrap();
        let mut renderer = Renderer::new().unwrap();
        let layout = Layout::new(&place(96, 1200, 1.0));
        let room = layout.rows[0].w - LABEL_LEFT - TEXT_INSET;
        let names = TOPOLOGIES.map(|(_, _, name)| name);
        for label in names.into_iter().chain([MORE]) {
            let width = renderer.measure(label, TextStyle::Label);
            assert!(width <= room, "{label}: {width} of {room}");
        }
        let mut page = page(report(12, DisplayTopology::Extend));
        for failure in [
            None,
            Some(Failure::NoSecondDisplay),
            Some(Failure::Refused(5)),
        ] {
            page.report.failure = failure;
            let (text, _) = page.status();
            let width = renderer.measure(&text, TextStyle::Caption);
            assert!(width <= layout.status.w - 12.0, "{text}: {width}");
        }
    }
}
