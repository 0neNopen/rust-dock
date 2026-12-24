//! The calendar: the clock, a month on one page, and the way to the notifications.

use std::rc::Rc;

use windows::core::Result;

use crate::config::ClockStyle;
use crate::core::calendar::{Date, LocalTime, Month, Reading};
use crate::core::events::Surface;
use crate::core::geometry::RectF;
use crate::platform::clock;
use crate::platform::window::EventQueue;
use crate::ui::clock_face::FACE;
use crate::ui::compositor::{Glass, Renderer, Rim, TextAlign, TextStyle};
use crate::ui::icons_vec::Symbol;
use crate::ui::painter::Painter;
use crate::ui::popover::{Buttons, Placement, PopoverWindow};
use crate::ui::theme;

/// How the time is shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ClockLook {
    pub is_24h: bool,
    pub style: ClockStyle,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Button {
    /// The clock in its next style.
    Style,
    Previous,
    Next,
    /// Back to this month. Only there while another one is shown.
    Today,
    Notifications,
}

const BUTTONS: [Button; 5] = [
    Button::Style,
    Button::Previous,
    Button::Next,
    Button::Today,
    Button::Notifications,
];

// ----- layout -------------------------------------------------------------

const WIDTH: f32 = theme::CALENDAR_WIDTH;
/// The clock, which has the same room in each style. Everything else is below it.
const HEADER: f32 = 80.0;
const HEADER_TOP: f32 = 12.0;
const HEIGHT: f32 = HEADER + 310.0;
/// A day on the page.
const CELL: (f32, f32) = (40.0, 32.0);
const LEFT: f32 = (WIDTH - 7.0 * CELL.0) / 2.0;
const WEEKDAYS_TOP: f32 = HEADER + 40.0;
const DAYS_TOP: f32 = HEADER + 60.0;
/// The button in the corner.
const STYLE: f32 = 26.0;

/// Where the time and the date are.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Header {
    clock: RectF,
    /// For "AM" and "PM" beside a clock that has only digits.
    half: Option<RectF>,
    /// The date in one line, or in two.
    date: [Option<RectF>; 2],
}

/// Where everything is, in window DIPs.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Layout {
    /// The scale of the popover, or less where the monitor is too low for that.
    scale: f32,
}

impl Layout {
    fn new(place: &Placement) -> Self {
        Self {
            scale: place.fit(WIDTH, HEIGHT),
        }
    }

    fn rect(&self, x: f32, y: f32, w: f32, h: f32) -> RectF {
        let s = self.scale;
        RectF::new(x * s, y * s, w * s, h * s)
    }

    fn pane(&self) -> RectF {
        self.rect(0.0, 0.0, WIDTH, HEIGHT)
    }

    fn header(&self, style: ClockStyle) -> Header {
        let top = HEADER_TOP;
        if style == ClockStyle::Clean {
            let (x, width) = (LEFT + 4.0, WIDTH - 2.0 * LEFT - 8.0);
            return Header {
                clock: self.rect(x, top, width - STYLE - 4.0, 36.0),
                half: None,
                date: [Some(self.rect(x, top + 38.0, width, 18.0)), None],
            };
        }
        let x = LEFT + FACE.0 + 14.0;
        let width = WIDTH - LEFT - x;
        Header {
            clock: self.rect(LEFT, top, FACE.0, FACE.1),
            half: Some(self.rect(x, top + 3.0, width - STYLE - 4.0, 16.0)),
            date: [24.0, 40.0].map(|y| Some(self.rect(x, top + y, width, 16.0))),
        }
    }

    /// Below the clock, and above the notifications.
    fn rules(&self) -> [RectF; 2] {
        [HEADER, HEADER + 260.0].map(|y| self.rect(LEFT, y, WIDTH - 2.0 * LEFT, 1.0))
    }

    fn month(&self) -> RectF {
        self.rect(LEFT + 4.0, HEADER + 8.0, 150.0, 28.0)
    }

    fn weekday(&self, column: usize) -> RectF {
        let x = LEFT + column as f32 * CELL.0;
        self.rect(x, WEEKDAYS_TOP, CELL.0, 18.0)
    }

    fn day(&self, index: usize) -> RectF {
        let (column, row) = ((index % 7) as f32, (index / 7) as f32);
        self.rect(
            LEFT + column * CELL.0,
            DAYS_TOP + row * CELL.1,
            CELL.0,
            CELL.1,
        )
    }

    fn button(&self, button: Button) -> RectF {
        let right = WIDTH - LEFT;
        match button {
            Button::Style => self.rect(right - STYLE, HEADER_TOP - 2.0, STYLE, STYLE),
            Button::Next => self.rect(right - 28.0, HEADER + 8.0, 28.0, 28.0),
            Button::Previous => self.rect(right - 58.0, HEADER + 8.0, 28.0, 28.0),
            Button::Today => self.rect(right - 118.0, HEADER + 10.0, 54.0, 24.0),
            Button::Notifications => self.rect(10.0, HEADER + 267.0, WIDTH - 20.0, 34.0),
        }
    }
}

// ----- page ---------------------------------------------------------------

/// Everything that is written on the page. Windows knows the names.
#[derive(Debug, Default)]
struct Texts {
    time: String,
    /// All of it, and in two parts for less room.
    date: String,
    date_parts: [String; 2],
    month: String,
    weekdays: [String; 7],
}

/// An open calendar.
#[derive(Debug)]
struct Page {
    layout: Layout,
    style: ClockStyle,
    reading: Reading,
    today: Date,
    month: Month,
    texts: Texts,
    buttons: Buttons<Button>,
}

impl Page {
    fn new(layout: Layout, now: &LocalTime, look: ClockLook) -> Self {
        let mut page = Self {
            layout,
            style: look.style,
            reading: Reading::default(),
            today: now.date,
            month: now.date.month(),
            texts: Texts {
                weekdays: clock::weekday_names(),
                ..Texts::default()
            },
            buttons: Buttons::default(),
        };
        page.set_now(now, look);
        page
    }

    fn set_now(&mut self, now: &LocalTime, look: ClockLook) {
        // Whoever looks at another month is not interrupted at midnight.
        let follows = self.is_current();
        self.today = now.date;
        self.style = look.style;
        self.reading = now.reading(look.is_24h);
        self.texts.time = now.clock(look.is_24h);
        self.texts.date = clock::format_date(now.date, clock::FULL_DATE);
        self.texts.date_parts =
            clock::FULL_DATE_PARTS.map(|part| clock::format_date(now.date, part));
        if follows {
            self.turn_to(now.date.month());
        }
    }

    fn turn_to(&mut self, month: Month) {
        self.month = month;
        self.texts.month = clock::format_date(month.first_day(), clock::MONTH);
    }

    /// Whether the page shows this month.
    fn is_current(&self) -> bool {
        self.month == self.today.month()
    }

    fn hit_test(&self, x: f32, y: f32) -> Option<Button> {
        let is_there = |button: &Button| *button != Button::Today || !self.is_current();
        let mut buttons = BUTTONS.into_iter().filter(is_there);
        buttons.find(|button| self.layout.button(*button).contains(x, y))
    }

    /// Turns the page, if the button is one for that.
    fn click(&mut self, button: Button) {
        match button {
            Button::Previous => self.turn_to(self.month.previous()),
            Button::Next => self.turn_to(self.month.next()),
            Button::Today => self.turn_to(self.today.month()),
            Button::Style | Button::Notifications => {}
        }
    }

    fn draw_header(&self, painter: &mut Painter) {
        let (texts, ink) = (&self.texts, painter.ink);
        let header = self.layout.header(self.style);
        let leading = TextAlign::Leading;
        if self.style == ClockStyle::Clean {
            let (style, time) = (TextStyle::Headline, &header.clock);
            painter
                .canvas
                .text(&texts.time, time, style, leading, ink.primary);
        } else {
            painter.clock_face(&header.clock, self.style, &self.reading);
        }
        if let (Some(area), Some(half)) = (header.half, self.reading.half) {
            painter.caption(half, &area, leading);
        }
        match header.date {
            [Some(first), Some(second)] => {
                let [weekday, day] = &texts.date_parts;
                painter.label(weekday, &first, leading, ink.primary);
                painter.label(day, &second, leading, ink.quiet);
            }
            [only, _] => {
                if let Some(area) = only {
                    painter.label(&texts.date, &area, leading, ink.quiet);
                }
            }
        }
    }

    fn draw(&self, painter: &mut Painter, glass: &Glass) {
        let (layout, texts, ink, s) = (&self.layout, &self.texts, painter.ink, painter.s);
        let active = self.buttons.active();
        let state = |button| active.filter(|(on, _)| *on == button);

        let notifications = layout.button(Button::Notifications);
        if let Some((_, is_pressed)) = state(Button::Notifications) {
            painter.highlight(&notifications, 12.0 * s, is_pressed);
        }
        painter.canvas.glass(glass);
        for rule in layout.rules() {
            painter.canvas.rule(&rule);
        }

        self.draw_header(painter);
        let style = layout.button(Button::Style);
        let (x, y) = (style.center_x(), style.center_y());
        let color = match state(Button::Style) {
            Some((_, is_pressed)) => {
                painter.highlight_circle(x, y, STYLE, is_pressed);
                ink.primary
            }
            None => ink.quiet,
        };
        let square = painter.square(x, y, 16.0);
        painter.canvas.symbol(Symbol::Brush, &square, color);
        let leading = TextAlign::Leading;
        painter.label(&texts.month, &layout.month(), leading, ink.primary);

        for (button, symbol) in [
            (Button::Previous, Symbol::ChevronLeft),
            (Button::Next, Symbol::Chevron),
        ] {
            let area = layout.button(button);
            let (x, y) = (area.center_x(), area.center_y());
            if let Some((_, is_pressed)) = state(button) {
                painter.highlight_circle(x, y, 28.0, is_pressed);
            }
            let square = painter.square(x, y, 18.0);
            painter.canvas.symbol(symbol, &square, ink.primary);
        }
        if !self.is_current() {
            let area = painter.canvas.on_pixels(&layout.button(Button::Today));
            painter.canvas.recess(&area, area.h / 2.0);
            if let Some((_, is_pressed)) = state(Button::Today) {
                painter.highlight(&area, area.h / 2.0, is_pressed);
            }
            painter.label("Today", &area, TextAlign::Center, ink.primary);
        }

        for (column, name) in texts.weekdays.iter().enumerate() {
            painter.caption(name, &layout.weekday(column), TextAlign::Center);
        }
        for (index, date) in self.month.page().iter().enumerate() {
            let cell = layout.day(index);
            let number = date.day.to_string();
            if *date == self.today {
                let disc = painter.square(cell.center_x(), cell.center_y(), 28.0);
                let radius = disc.w / 2.0;
                painter.canvas.fill(&disc, radius, theme::ACCENT_BLUE);
                painter.label_on_accent(&number, &cell);
            } else {
                let is_own = date.month() == self.month;
                let alpha = if is_own { 1.0 } else { OTHER_MONTH };
                let color = ink.primary.with_alpha(ink.primary.a * alpha);
                painter.label(&number, &cell, TextAlign::Center, color);
            }
        }
        painter.button(&notifications, Symbol::Bell, None, "Notifications");
    }
}

/// The opacity of days that belong to the month before or after.
const OTHER_MONTH: f32 = 0.42;

// ----- window -------------------------------------------------------------

pub struct CalendarPopover {
    /// `None` while it is closed.
    page: Option<Page>,
    window: PopoverWindow,
}

impl CalendarPopover {
    pub fn new(queue: Rc<EventQueue>) -> Result<Self> {
        Ok(Self {
            page: None,
            window: PopoverWindow::new(Surface::Calendar, queue)?,
        })
    }

    pub fn window(&self) -> &PopoverWindow {
        &self.window
    }

    /// Opens the calendar on the page of this month, or moves it. The caller
    /// renders it next.
    pub fn show(
        &mut self,
        renderer: &Renderer,
        place: &Placement,
        now: &LocalTime,
        look: ClockLook,
    ) -> Result<()> {
        let layout = Layout::new(place);
        match &mut self.page {
            Some(page) => page.layout = layout,
            None => self.page = Some(Page::new(layout, now, look)),
        }
        let pane = layout.pane();
        let scaled = Placement {
            scale: layout.scale,
            ..*place
        };
        self.window
            .open(renderer, &scaled, &place.rect(pane.w, pane.h))
    }

    /// Another minute has begun, or the clock has another look.
    pub fn set_now(&mut self, now: &LocalTime, look: ClockLook) {
        if let Some(page) = &mut self.page {
            page.set_now(now, look);
        }
    }

    pub fn hide(&mut self) {
        self.page = None;
        self.window.hide();
    }

    fn hit_test(&self, x: i32, y: i32) -> Option<Button> {
        let (x, y) = self.window.to_dips(x, y);
        self.page.as_ref()?.hit_test(x, y)
    }

    pub fn press(&mut self, x: i32, y: i32) {
        let on = self.hit_test(x, y);
        if let Some(page) = &mut self.page {
            page.buttons.press(on);
        }
    }

    /// Returns whether something looks different.
    pub fn moved(&mut self, x: i32, y: i32) -> bool {
        let on = self.hit_test(x, y);
        let page = self.page.as_mut();
        page.is_some_and(|page| page.buttons.moved(on))
    }

    /// Turns the page, and returns the button that was clicked.
    pub fn release(&mut self, x: i32, y: i32) -> Option<Button> {
        let on = self.hit_test(x, y);
        let page = self.page.as_mut()?;
        let clicked = page.buttons.release(on)?;
        page.click(clicked);
        Some(clicked)
    }

    /// Returns whether something looks different.
    pub fn left(&mut self) -> bool {
        self.page.as_mut().is_some_and(|page| page.buttons.left())
    }

    /// The pointer was taken away in the middle of a press.
    pub fn cancel(&mut self) {
        if let Some(page) = &mut self.page {
            page.buttons.cancel();
        }
    }

    pub fn tick(&mut self, dt: f32) {
        self.window.tick(dt);
    }

    /// Draws a frame. Does nothing while the calendar is closed.
    pub fn render(&mut self, renderer: &mut Renderer) -> Result<()> {
        let Some(page) = &self.page else {
            return Ok(());
        };
        let glass = Glass {
            rect: page.layout.pane(),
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
    use crate::core::calendar::WEEKS;
    use crate::platform::{live_test_lock, OleGuard};
    use crate::ui::popover::tests::place;

    fn at(date: Date, hour: u32) -> LocalTime {
        LocalTime {
            date,
            hour,
            minute: 42,
            second: 0,
            millis: 0,
        }
    }

    const TODAY: Date = Date::new(2026, 12, 23);

    const LOOK: ClockLook = ClockLook {
        is_24h: true,
        style: ClockStyle::Clean,
    };
    const STYLES: [ClockStyle; 3] = [ClockStyle::Clean, ClockStyle::Pixel, ClockStyle::Flip];

    fn page() -> Page {
        Page::new(Layout::new(&place(96, 1200, 1.0)), &at(TODAY, 20), LOOK)
    }

    fn center(page: &Page, button: Button) -> Option<Button> {
        let area = page.layout.button(button);
        page.hit_test(area.center_x(), area.center_y())
    }

    #[test]
    fn everything_has_a_place_of_its_own() {
        for (scale, style) in [0.7, 1.0, 1.4]
            .into_iter()
            .flat_map(|scale| STYLES.map(|style| (scale, style)))
        {
            let layout = Layout { scale };
            let header = layout.header(style);
            let mut parts = vec![header.clock, layout.month()];
            parts.extend(header.half);
            parts.extend(header.date.into_iter().flatten());
            parts.extend(layout.rules());
            parts.extend((0..7).map(|column| layout.weekday(column)));
            parts.extend((0..7 * WEEKS).map(|index| layout.day(index)));
            parts.extend(BUTTONS.map(|button| layout.button(button)));
            let pane = layout.pane();
            assert_eq!((pane.w, pane.h), (312.0 * scale, 390.0 * scale));
            for (index, part) in parts.iter().enumerate() {
                assert_eq!(pane.union(*part), pane, "{part:?} is outside");
                for other in &parts[index + 1..] {
                    let apart = part.right() <= other.x + 0.01
                        || other.right() <= part.x + 0.01
                        || part.bottom() <= other.y + 0.01
                        || other.bottom() <= part.y + 0.01;
                    assert!(apart, "{part:?} and {other:?} overlap");
                }
            }
        }
    }

    /// Seven equal columns, with the names of the days right above their days.
    #[test]
    fn days_are_below_the_name_of_their_weekday() {
        let layout = Layout { scale: 1.0 };
        for index in 0..7 * WEEKS {
            let (day, name) = (layout.day(index), layout.weekday(index % 7));
            assert_eq!((day.x, day.w), (name.x, name.w));
            assert!(day.y > name.y);
        }
        let last = layout.day(7 * WEEKS - 1);
        let first = layout.day(0);
        assert_eq!(first.x, layout.pane().right() - last.right(), "centered");
    }

    /// The button that changes the clock stays below the pointer, for another click.
    #[test]
    fn nothing_moves_with_another_clock() {
        let mut page = page();
        let button = page.layout.button(Button::Style);
        for style in STYLES {
            let height = page.layout.pane().h;
            page.set_now(&at(TODAY, 20), ClockLook { style, ..LOOK });
            assert_eq!(page.style, style);
            assert_eq!(page.layout.button(Button::Style), button);
            assert_eq!(page.layout.pane().h, height);
            assert_eq!(center(&page, Button::Style), Some(Button::Style));
            page.click(Button::Style);
            assert_eq!(page.style, style, "the settings decide about it");
        }
    }

    /// Also the longest weekday, and the half of the day.
    #[test]
    fn the_texts_beside_the_clock_fit() {
        let _live = live_test_lock();
        let _ole = OleGuard::new().unwrap();
        let mut renderer = Renderer::new().unwrap();
        let layout = Layout { scale: 1.0 };
        let clean = layout.header(ClockStyle::Clean);
        let time = renderer.measure("12:42 PM", TextStyle::Headline);
        assert!(time <= clean.clock.w);
        let header = layout.header(ClockStyle::Flip);
        let [Some(first), Some(second)] = header.date else {
            panic!("two lines");
        };
        for day in 21..28 {
            let date = Date::new(2026, 9, day);
            let full = clock::format_date(date, clock::FULL_DATE);
            let width = renderer.measure(&full, TextStyle::Label);
            assert!(width <= clean.date[0].unwrap().w, "{full}: {width}");
            for (part, room) in clock::FULL_DATE_PARTS.iter().zip([first, second]) {
                let text = clock::format_date(date, part);
                let width = renderer.measure(&text, TextStyle::Label);
                assert!(width <= room.w, "{text}: {width} of {}", room.w);
            }
        }
        let card = (FACE.0 - 8.0) / 2.0;
        assert!(renderer.measure("00", TextStyle::Flip) <= card - 12.0);
    }

    #[test]
    fn the_buttons_turn_the_page() {
        let mut page = page();
        assert_eq!(page.month, Month::new(2026, 12));
        page.click(Button::Next);
        assert_eq!(page.month, Month::new(2027, 1), "around the year");
        page.click(Button::Next);
        assert_eq!(page.month, Month::new(2027, 2));
        page.click(Button::Today);
        assert_eq!(page.month, Month::new(2026, 12));
        page.click(Button::Previous);
        assert_eq!(page.month, Month::new(2026, 11));
        let november = page.texts.month.clone();
        page.click(Button::Notifications);
        assert_eq!(
            (page.month, &page.texts.month),
            (Month::new(2026, 11), &november)
        );
    }

    #[test]
    fn the_today_button_exists_only_on_other_pages() {
        let mut page = page();
        for button in [Button::Previous, Button::Next, Button::Notifications] {
            assert_eq!(center(&page, button), Some(button));
        }
        assert_eq!(center(&page, Button::Today), None);
        page.click(Button::Previous);
        assert_eq!(center(&page, Button::Today), Some(Button::Today));
        page.click(Button::Today);
        assert_eq!(center(&page, Button::Today), None);
        assert_eq!(page.hit_test(-1.0, 90.0), None);
    }

    #[test]
    fn the_clock_goes_on_while_the_calendar_is_open() {
        let mut page = page();
        assert_eq!(page.texts.time, "20:42");
        let half = ClockLook {
            is_24h: false,
            ..LOOK
        };
        page.set_now(&at(TODAY, 21), half);
        assert_eq!(page.texts.time, "9:42 PM");
        // New Year's Eve, a few minutes later.
        let december = page.texts.month.clone();
        page.set_now(&at(Date::new(2027, 1, 1), 0), LOOK);
        assert_eq!(page.today, Date::new(2027, 1, 1));
        assert_eq!(page.month, Month::new(2027, 1), "it follows the clock");
        assert_ne!(page.texts.month, december);
        // But not away from the page that the user is reading.
        page.click(Button::Next);
        page.set_now(&at(Date::new(2027, 1, 2), 0), LOOK);
        assert_eq!(page.month, Month::new(2027, 2));
    }

    #[test]
    fn the_calendar_stays_out_of_nusas_zone() {
        for dpi in [96, 120, 144] {
            for height in [1600, 1200, 1080, 900] {
                for scale in [1.0, 1.4] {
                    let place = place(dpi, height, scale);
                    let layout = Layout::new(&place);
                    let pane = layout.pane();
                    let rect = place.rect(pane.w, pane.h);
                    assert!(rect.y >= 240.0, "{height} px, {dpi} dpi: {rect:?}");
                    assert_eq!(rect.bottom(), place.bottom);
                    assert!((rect.center_x() - place.anchor_x).abs() < 0.01);
                    assert!(layout.scale <= scale);
                }
            }
        }
        // The laptop of this project.
        for dpi in [96, 120, 144] {
            assert_eq!(Layout::new(&place(dpi, 1200, 1.0)).scale, 1.0);
        }
    }

    #[test]
    fn a_closed_calendar_keeps_nothing_on_the_gpu() {
        let _live = live_test_lock();
        let _ole = OleGuard::new().unwrap();
        let mut renderer = Renderer::new().unwrap();
        let mut calendar = CalendarPopover::new(Rc::default()).unwrap();
        for dpi in [96, 120, 144] {
            let place = place(dpi, 1200, 1.0);
            let now = at(TODAY, 20);
            calendar.show(&renderer, &place, &now, LOOK).unwrap();
            calendar.render(&mut renderer).unwrap();
            let window = calendar.window();
            assert!(window.is_open() && window.has_gpu_resources());
            let (bounds, k) = (window.bounds(), dpi as f32 / 96.0);
            assert!(bounds.top as f32 >= 240.0 * k);
            assert_eq!(bounds.width(), (312.0 * k) as i32);

            // A click on ">", in pixels of the window.
            let next = Layout { scale: 1.0 }.button(Button::Next);
            let (x, y) = ((next.center_x() * k) as i32, (next.center_y() * k) as i32);
            assert!(calendar.moved(x, y) && !calendar.moved(x, y));
            calendar.press(x, y);
            assert_eq!(calendar.release(x, y), Some(Button::Next));
            assert_eq!(calendar.release(x, y), None, "without a press");
            assert!(calendar.left() && !calendar.left());
            // It stays on that page while the window is only moved.
            calendar.show(&renderer, &place, &now, LOOK).unwrap();
            assert_eq!(calendar.page.as_ref().unwrap().month, Month::new(2027, 1));
            calendar.render(&mut renderer).unwrap();

            calendar.hide();
            let window = calendar.window();
            assert!(!window.is_open() && !window.has_gpu_resources());
            assert!(!calendar.moved(x, y));
            calendar.set_now(&now, LOOK);
            calendar.render(&mut renderer).unwrap();
            assert!(!calendar.window().has_gpu_resources(), "stays closed");
        }
    }
}
