//! What the pages of the Control Center have in common: a head with the way back, a
//! list that scrolls, and a foot that leads on to the settings of Windows.
//!
//! A page takes exactly the place of the cards, so nothing moves and nothing is stacked.

use crate::core::animation::Spring1D;
use crate::core::geometry::RectF;
use crate::ui::compositor::{TextAlign, TextStyle};
use crate::ui::icons_vec::Symbol;
use crate::ui::painter::Painter;
use crate::ui::theme;

use super::{Control, INACTIVE};

pub(super) const HEAD: f32 = 44.0;
pub(super) const FOOT: f32 = 36.0;
/// Between the edge of the list and its rows. Their corners have the same center.
const INSET: f32 = 6.0;
const ROW_RADIUS: f32 = theme::CONTROL_PILL_RADIUS - INSET;
/// How far one notch of the mouse wheel goes: two rows.
const NOTCH: f32 = 88.0;
const SCROLL_OMEGA: f32 = 26.0;
const THUMB_WIDTH: f32 = 3.0;
const THUMB_MIN: f32 = 28.0;
/// The button at the end of a row, or below a note.
pub(super) const BUTTON: (f32, f32) = (84.0, 26.0);

/// What the pointer does with a page.
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct Pointer {
    /// The control under it, and whether it is held down.
    pub active: Option<(Control, bool)>,
    /// The slider that it drags, and where the knob is, from 0 to 1.
    pub dragged: Option<(Control, f32)>,
}

impl Pointer {
    /// `None` if it is elsewhere, or else whether it is held down.
    pub fn on(&self, control: Control) -> Option<bool> {
        let (_, is_pressed) = self.active.filter(|(active, _)| *active == control)?;
        Some(is_pressed)
    }

    pub fn knob(&self, control: Control) -> Option<f32> {
        let (_, knob) = self.dragged.filter(|(dragged, _)| *dragged == control)?;
        Some(knob)
    }
}

// ----- head ---------------------------------------------------------------

/// The areas of the head that react to the pointer, and its title.
pub(super) struct HeadParts {
    pub back: RectF,
    pub title: RectF,
    pub refresh: RectF,
    pub switch: RectF,
}

pub(super) fn head(card: &RectF, s: f32) -> HeadParts {
    const BACK: f32 = 44.0;
    const SWITCH: f32 = 62.0;
    const REFRESH: f32 = 36.0;
    let part = |x: f32, width: f32| RectF::new(x, card.y, width, card.h);
    let switch = part(card.right() - SWITCH * s, SWITCH * s);
    let refresh = part(switch.x - REFRESH * s, REFRESH * s);
    let x = card.x + BACK * s;
    HeadParts {
        back: part(card.x, BACK * s),
        title: part(x, refresh.x - x),
        refresh,
        switch,
    }
}

// ----- list ---------------------------------------------------------------

/// Something in the list of a page.
pub(super) trait Row {
    /// In DIPs at the scale 1. The list itself is `room` high.
    fn height(&self, room: f32) -> f32;
    /// What reacts to the pointer in it.
    fn parts(&self, row: &RectF, s: f32) -> Vec<(Control, RectF)>;
    fn draw(&self, painter: &mut Painter, row: &RectF, pointer: &Pointer);
}

pub(super) type Rows<'a> = Vec<Box<dyn Row + 'a>>;

/// The part of a page that scrolls. Its rows are where they were if nothing had been
/// scrolled.
#[derive(Debug)]
pub(super) struct List {
    view: RectF,
    scale: f32,
    rows: Vec<RectF>,
    parts: Vec<(Control, RectF)>,
    scroll: Spring1D,
}

impl List {
    pub fn new(card: &RectF, scale: f32) -> Self {
        Self {
            view: card.inset(INSET * scale, INSET * scale),
            scale,
            rows: Vec::new(),
            parts: Vec::new(),
            scroll: Spring1D::new(0.0, SCROLL_OMEGA, 0.25),
        }
    }

    /// Goes on where another one was, for the same rows in another place.
    pub fn with_scroll_of(mut self, before: &Self) -> Self {
        self.scroll = before.scroll;
        self
    }

    /// Lays out again, and stays as far down as before if that is possible.
    pub fn fill(&mut self, rows: &Rows) {
        let (view, s) = (self.view, self.scale);
        let mut y = view.y;
        self.rows.clear();
        self.parts.clear();
        for row in rows {
            let height = row.height(view.h / s) * s;
            let rect = RectF::new(view.x, y, view.w, height);
            self.parts.extend(row.parts(&rect, s));
            self.rows.push(rect);
            y = rect.bottom();
        }
        self.scroll_to(self.scroll.target());
    }

    fn max_scroll(&self) -> f32 {
        let bottom = self.rows.last().map_or(0.0, RectF::bottom);
        // Less than a pixel is nothing that could be scrolled.
        Some(bottom - self.view.bottom())
            .filter(|rest| *rest > 0.5)
            .unwrap_or(0.0)
    }

    /// Returns whether it scrolls.
    fn scroll_to(&mut self, target: f32) -> bool {
        let target = target.clamp(0.0, self.max_scroll());
        let is_new = target != self.scroll.target();
        self.scroll.set_target(target);
        is_new
    }

    pub fn wheel(&mut self, notches: f32) -> bool {
        self.scroll_to(self.scroll.target() - notches * NOTCH * self.scale)
    }

    /// Scrolls until the whole row with this control can be seen.
    pub fn reveal(&mut self, control: Control) {
        let part = self.parts.iter().find(|(known, _)| *known == control);
        let Some((_, area)) = part else {
            return;
        };
        let holds = |row: &&RectF| row.contains(area.x + area.w / 2.0, area.y);
        if let Some(row) = self.rows.iter().find(holds) {
            let (furthest, least) = (row.y - self.view.y, row.bottom() - self.view.bottom());
            self.scroll_to(self.scroll.target().max(least).min(furthest));
        }
    }

    pub fn scrolled(&self) -> f32 {
        self.scroll.value()
    }

    /// Follows a pointer that holds the list and was at `from` when it began.
    /// Returns whether there is anything to scroll.
    pub fn pull(&mut self, from: f32, distance: f32) -> bool {
        let furthest = self.max_scroll();
        self.scroll.snap_to((from - distance).clamp(0.0, furthest));
        furthest > 0.0
    }

    pub fn is_moving(&self) -> bool {
        !self.scroll.is_settled()
    }

    pub fn tick(&mut self, dt: f32) {
        self.scroll.tick(dt);
    }

    fn on_screen(&self, rect: &RectF) -> RectF {
        RectF::new(rect.x, rect.y - self.scroll.value(), rect.w, rect.h)
    }

    pub fn contains(&self, x: f32, y: f32) -> bool {
        self.view.contains(x, y)
    }

    pub fn hit_test(&self, x: f32, y: f32) -> Option<Control> {
        if !self.view.contains(x, y) {
            return None;
        }
        let mut parts = self.parts.iter();
        let part = parts.find(|(_, area)| self.on_screen(area).contains(x, y));
        part.map(|(control, _)| *control)
    }

    /// Where a control is now.
    pub fn area(&self, control: Control) -> Option<RectF> {
        let mut parts = self.parts.iter();
        let part = parts.find(|(known, _)| *known == control);
        part.map(|(_, area)| self.on_screen(area))
    }

    /// The thumb of the scroll bar, if there is more than what can be seen.
    fn thumb(&self) -> Option<RectF> {
        let furthest = self.max_scroll();
        if furthest == 0.0 {
            return None;
        }
        let (view, s) = (self.view, self.scale);
        let height = (view.h * view.h / (view.h + furthest)).max(THUMB_MIN * s);
        let y = view.y + (view.h - height) * (self.scroll.value() / furthest);
        let x = view.right() - (THUMB_WIDTH - 2.5) * s;
        Some(RectF::new(x, y, THUMB_WIDTH * s, height))
    }

    pub fn draw(&self, painter: &mut Painter, rows: &Rows, pointer: &Pointer) {
        let ink = painter.ink;
        // A clip is not smoothed, so it has to end between two pixels.
        let view = painter.canvas.on_pixels(&self.view);
        painter.canvas.clipped(&view, |canvas| {
            let painter = &mut Painter::new(canvas);
            for (row, rect) in rows.iter().zip(&self.rows) {
                let rect = self.on_screen(rect);
                if rect.bottom() > view.y && rect.y < view.bottom() {
                    row.draw(painter, &rect, pointer);
                }
            }
        });
        if let Some(thumb) = self.thumb() {
            painter.canvas.fill(&thumb, thumb.w / 2.0, ink.dot_running);
        }
    }
}

// ----- rows ---------------------------------------------------------------

/// The parts of a row that begins with a round symbol. The last `end` DIPs belong to
/// something else.
pub(super) struct RowParts {
    pub badge: RectF,
    pub title: RectF,
    pub detail: RectF,
}

pub(super) fn row_parts(row: &RectF, end: f32, s: f32) -> RowParts {
    const BADGE: f32 = 28.0;
    let (badge, middle) = (BADGE * s, row.center_y());
    let x = row.x + 46.0 * s;
    let width = row.right() - end * s - x;
    RowParts {
        badge: RectF::new(row.x + 8.0 * s, middle - badge / 2.0, badge, badge),
        title: RectF::new(x, middle - 17.0 * s, width, 17.0 * s),
        detail: RectF::new(x, middle + 1.0 * s, width, 15.0 * s),
    }
}

/// The button at the end of a row.
pub(super) fn row_button(row: &RectF, s: f32) -> RectF {
    let (width, height) = (BUTTON.0 * s, BUTTON.1 * s);
    let x = row.right() - width - 9.0 * s;
    RectF::new(x, row.center_y() - height / 2.0, width, height)
}

impl Painter<'_, '_> {
    /// Marks the row under the pointer.
    pub(super) fn highlight_row(&mut self, row: &RectF, is_pressed: bool) {
        self.highlight(row, ROW_RADIUS * self.s, is_pressed);
    }

    /// The round symbol of a row. It has the color of an accent while it is in use.
    pub(super) fn row_badge(&mut self, symbol: Symbol, rect: &RectF, is_on: bool) {
        const SYMBOL: f32 = 18.0;
        let disc = self.canvas.on_pixels(rect);
        if is_on {
            return self.badge(symbol, &disc, SYMBOL, theme::ACCENT_BLUE);
        }
        self.canvas.recess(&disc, disc.w / 2.0);
        let square = self.square(disc.center_x(), disc.center_y(), SYMBOL);
        self.canvas.symbol(symbol, &square, self.ink.primary);
    }

    /// The name of a row, and what is known about it.
    pub(super) fn row_text(&mut self, parts: &RowParts, title: &str, detail: Option<&str>) {
        let (start, ink) = (TextAlign::Leading, self.ink.primary);
        let Some(detail) = detail else {
            let line = parts.title.union(parts.detail);
            return self.label(title, &line, start, ink);
        };
        self.label(title, &parts.title, start, ink);
        self.caption(detail, &parts.detail, start);
    }

    /// A small button of glass. `pointer` is what `Pointer::on` says about it.
    pub(super) fn capsule(&mut self, rect: &RectF, label: &str, pointer: Option<bool>) {
        let rect = self.canvas.on_pixels(rect);
        let radius = rect.h / 2.0;
        self.canvas.recess(&rect, radius);
        if let Some(is_pressed) = pointer {
            self.highlight(&rect, radius, is_pressed);
        }
        let (style, align) = (TextStyle::Caption, TextAlign::Center);
        let ink = self.ink.primary;
        self.canvas.text(label, &rect, style, align, ink);
    }
}

/// Says in the middle of an empty list why it is empty, and what helps.
pub(super) struct Note {
    pub symbol: Symbol,
    pub title: &'static str,
    pub detail: Option<&'static str>,
    pub button: Option<(&'static str, Control)>,
}

impl Note {
    pub fn new(symbol: Symbol, title: &'static str) -> Self {
        Self {
            symbol,
            title,
            detail: None,
            button: None,
        }
    }

    /// The symbol, the title, the detail and the button, from top to bottom.
    fn lines(&self, row: &RectF, s: f32) -> [RectF; 4] {
        /// The height of each line, and how far it is below the one before.
        const LINES: [(f32, f32); 4] = [(26.0, 0.0), (17.0, 8.0), (15.0, 1.0), (BUTTON.1, 12.0)];
        let is_there = [true, true, self.detail.is_some(), self.button.is_some()];
        let used = |index: usize| {
            if is_there[index] {
                LINES[index]
            } else {
                (0.0, 0.0)
            }
        };
        let total: f32 = (0..4).map(|index| used(index).0 + used(index).1).sum();
        let mut y = row.center_y() - total * s / 2.0;
        [0, 1, 2, 3].map(|index| {
            let (height, gap) = used(index);
            let line = RectF::new(row.x, y + gap * s, row.w, height * s);
            y = line.bottom();
            line
        })
    }

    fn button(&self, row: &RectF, s: f32) -> RectF {
        let [.., line] = self.lines(row, s);
        let width = 1.5 * BUTTON.0 * s;
        RectF::new(line.center_x() - width / 2.0, line.y, width, line.h)
    }
}

impl Row for Note {
    fn height(&self, room: f32) -> f32 {
        room
    }

    fn parts(&self, row: &RectF, s: f32) -> Vec<(Control, RectF)> {
        let button = self.button.iter();
        button
            .map(|(_, control)| (*control, self.button(row, s)))
            .collect()
    }

    fn draw(&self, painter: &mut Painter, row: &RectF, pointer: &Pointer) {
        let ink = painter.ink;
        let [symbol, title, detail, _] = self.lines(row, painter.s);
        let square = painter.square(symbol.center_x(), symbol.center_y(), 24.0);
        let faint = ink.primary.with_alpha(ink.primary.a * INACTIVE);
        painter.canvas.symbol(self.symbol, &square, faint);
        let color = if self.detail.is_some() {
            ink.primary
        } else {
            ink.quiet
        };
        painter.label(self.title, &title, TextAlign::Center, color);
        if let Some(text) = self.detail {
            painter.caption(text, &detail, TextAlign::Center);
        }
        if let Some((label, control)) = self.button {
            let rect = self.button(row, painter.s);
            painter.capsule(&rect, label, pointer.on(control));
        }
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    /// A row that is only a button.
    struct Plain(Control, f32);

    impl Row for Plain {
        fn height(&self, _: f32) -> f32 {
            self.1
        }
        fn parts(&self, row: &RectF, _: f32) -> Vec<(Control, RectF)> {
            vec![(self.0, *row)]
        }
        fn draw(&self, _: &mut Painter, _: &RectF, _: &Pointer) {}
    }

    const CONTROLS: [Control; 6] = [
        Control::Lock,
        Control::Sleep,
        Control::Previous,
        Control::Next,
        Control::Mute,
        Control::Wifi,
    ];

    fn rows(count: usize) -> Rows<'static> {
        let controls = CONTROLS.iter().take(count);
        controls
            .map(|control| Box::new(Plain(*control, 40.0)) as Box<dyn Row>)
            .collect()
    }

    /// 100 DIPs of it can be seen.
    fn list(count: usize) -> List {
        let mut list = List::new(&RectF::new(0.0, 50.0, 200.0, 112.0), 1.0);
        list.fill(&rows(count));
        list
    }

    fn settle(list: &mut List) {
        for _ in 0..300 {
            list.tick(1.0 / 60.0);
        }
        assert!(!list.is_moving());
    }

    #[test]
    fn a_list_scrolls_to_its_last_row_and_no_further() {
        let mut list = list(5);
        assert_eq!(list.max_scroll(), 100.0);
        assert!(!list.wheel(1.0), "it is at the top");
        assert!(list.wheel(-1.0) && list.is_moving());
        settle(&mut list);
        assert_eq!(list.scrolled(), 88.0);
        assert!(list.wheel(-9.0));
        assert!(!list.wheel(-1.0), "it is at the end");
        settle(&mut list);
        assert_eq!(list.scrolled(), 100.0);
        let last = list.area(CONTROLS[4]).unwrap();
        assert_eq!(last.bottom(), list.view.bottom());
        // Small steps of a touchpad add up.
        (0..10).for_each(|_| {
            list.wheel(0.05);
        });
        settle(&mut list);
        assert!((list.scrolled() - 56.0).abs() < 0.3, "{}", list.scrolled());
    }

    #[test]
    fn a_list_that_fits_stays_where_it_is() {
        for count in [0, 1, 2] {
            let mut list = list(count);
            assert!(!list.wheel(-3.0) && !list.pull(0.0, -30.0));
            assert_eq!((list.scrolled(), list.thumb()), (0.0, None));
        }
    }

    /// 100 of 200 DIPs can be seen, in rows of 40.
    #[test]
    fn a_row_is_brought_into_view_as_a_whole() {
        let mut list = list(5);
        for (row, scrolled) in [
            (1, 0.0),  // it is there already
            (2, 20.0), // up to its lower edge
            (4, 100.0),
            (3, 100.0),
            (1, 40.0), // down to its upper edge
            (0, 0.0),
        ] {
            list.reveal(CONTROLS[row]);
            settle(&mut list);
            assert!((list.scrolled() - scrolled).abs() < 0.3, "{row}");
        }
        list.reveal(CONTROLS[5]);
        assert!(!list.is_moving(), "there is no such row");
    }

    #[test]
    fn only_what_can_be_seen_can_be_clicked() {
        let mut list = list(5);
        assert_eq!(list.hit_test(100.0, 57.0), Some(CONTROLS[0]));
        assert_eq!(list.hit_test(100.0, 155.0), Some(CONTROLS[2]));
        assert_eq!(list.hit_test(100.0, 157.0), None, "in the edge of the card");
        assert_eq!(list.hit_test(100.0, 170.0), None);
        list.pull(0.0, -100.0);
        assert_eq!(list.hit_test(100.0, 57.0), Some(CONTROLS[2]));
        assert_eq!(list.hit_test(100.0, 155.0), Some(CONTROLS[4]));
        assert_eq!(list.hit_test(100.0, 55.0), None, "above the list");
        assert_eq!(list.hit_test(2.0, 100.0), None, "beside the list");
    }

    #[test]
    fn a_list_can_be_pulled_like_paper() {
        let mut list = list(5);
        assert!(list.pull(0.0, -30.0), "up");
        assert_eq!(list.scrolled(), 30.0);
        list.pull(30.0, 10.0);
        assert_eq!(list.scrolled(), 20.0);
        list.pull(20.0, 500.0);
        assert_eq!(list.scrolled(), 0.0);
        list.pull(0.0, -500.0);
        assert_eq!(list.scrolled(), 100.0);
    }

    #[test]
    fn new_rows_leave_the_list_where_it_is_if_they_can() {
        let mut list = list(5);
        list.pull(0.0, -60.0);
        list.fill(&rows(6));
        assert_eq!(list.scrolled(), 60.0);
        list.fill(&rows(3));
        settle(&mut list);
        assert_eq!(list.scrolled(), 20.0, "as far as it goes");
        list.fill(&rows(0));
        settle(&mut list);
        assert_eq!(list.scrolled(), 0.0);
        let elsewhere = List::new(&RectF::new(0.0, 90.0, 200.0, 112.0), 1.0);
        list.fill(&rows(5));
        list.pull(0.0, -44.0);
        assert_eq!(elsewhere.with_scroll_of(&list).scrolled(), 44.0);
    }

    #[test]
    fn the_thumb_shows_how_much_there_is() {
        let mut list = list(5);
        let top = list.thumb().unwrap();
        assert_eq!((top.y, top.h), (list.view.y, 50.0));
        list.pull(0.0, -100.0);
        assert_eq!(list.thumb().unwrap().bottom(), list.view.bottom());
        assert!(top.right() < 200.0, "on the card");
    }

    #[test]
    fn a_note_has_its_lines_in_order_and_inside() {
        let row = RectF::new(6.0, 58.0, 336.0, 148.0);
        for (detail, button) in [
            (None, None),
            (Some("detail"), None),
            (Some("detail"), Some(("button", Control::Lock))),
        ] {
            let note = Note {
                detail,
                button,
                ..Note::new(Symbol::Wifi(0), "title")
            };
            let lines = note.lines(&row, 1.0);
            assert!(lines.windows(2).all(|pair| pair[0].bottom() <= pair[1].y));
            assert!(lines[0].y > row.y && lines[3].bottom() < row.bottom());
            let middle = (lines[0].y + lines[3].bottom()) / 2.0;
            assert!((middle - row.center_y()).abs() < 0.01);
            let parts = note.parts(&row, 1.0);
            assert_eq!(parts.len(), usize::from(button.is_some()));
            for (_, area) in parts {
                assert!(row.contains(area.x, area.y) && area.h == BUTTON.1);
            }
        }
    }

    #[test]
    fn the_parts_of_the_head_lie_side_by_side() {
        for s in [0.85, 1.0, 1.5] {
            let card = RectF::new(3.0, 5.0, 348.0 * s, HEAD * s);
            let parts = head(&card, s);
            let order = [parts.back, parts.title, parts.refresh, parts.switch];
            assert_eq!(order[0].x, card.x);
            assert!((order[3].right() - card.right()).abs() < 0.01);
            for pair in order.windows(2) {
                assert!((pair[0].right() - pair[1].x).abs() < 0.01);
            }
            assert!(order.iter().all(|part| part.w >= 28.0 * s));
        }
    }
}
