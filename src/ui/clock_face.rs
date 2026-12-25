//! The clock as an object: a matrix of dots, or two cards that flip. The dock shows the
//! same one as the calendar, only smaller. All of it is drawn with the ink and the glass
//! that are there, without any other font or color.

use crate::config::{ClockStyle, Config};
use crate::core::calendar::{Date, Reading};
use crate::core::geometry::RectF;
use crate::platform::clock;
use crate::ui::compositor::{Renderer, TextAlign, TextStyle};
use crate::ui::painter::{faded, Painter};
use crate::ui::theme::{ColorRgba, Layers};

/// In the calendar. Both take the same room there, so that nothing beside them moves when
/// one becomes the other.
pub const FACE: (f32, f32) = (146.0, 56.0);

/// The clock on the dock: what it says, and how it looks.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct DockClock {
    pub style: ClockStyle,
    pub reading: Reading,
    /// The same as text, for the clean style.
    pub time: String,
    /// Below the time, if the settings want it there.
    pub date: Option<String>,
}

/// What the room for the clock on the dock depends on, and nothing else.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DockLook {
    pub style: ClockStyle,
    pub is_24h: bool,
    pub has_date: bool,
}

/// Between a face and "PM" beside it, in DIPs.
const HALF_GAP: f32 = 5.0;
/// The date below a face: where its line begins, how high that is, and how far the feet of
/// the digits are below the face. A line has some room above its letters.
const DATE: (f32, f32, f32) = (-1.5, 16.0, 11.4);

impl DockLook {
    pub fn of(config: &Config) -> Self {
        Self {
            style: config.calendar_clock_style,
            is_24h: config.clock_24h,
            has_date: config.show_dock_date,
        }
    }

    /// `room` for the fonts of the dock, and the months in the language of Windows.
    pub fn measure(self, renderer: &mut Renderer, s: f32) -> f32 {
        // All digits have the same width.
        let date = |month| clock::format_date(Date::new(2026, month, 28), clock::SHORT_DATE);
        let dates: Vec<_> = (1..=12).map(date).collect();
        self.room(s, &dates, |text, style| renderer.measure(text, style))
    }

    /// How wide the clock gets at the scale 1, in DIPs. It is the same for every minute of
    /// the year, so that the dock never moves because of the time. `dates` are all months
    /// as the clock writes them, and `measure` knows the width of a text.
    pub fn room(
        self,
        s: f32,
        dates: &[String],
        mut measure: impl FnMut(&str, TextStyle) -> f32,
    ) -> f32 {
        let halves: &[&str] = if self.is_24h { &[] } else { &["AM", "PM"] };
        let mut widest = |texts: &mut dyn Iterator<Item = String>, style: TextStyle| {
            texts.map(|text| measure(&text, style)).fold(0.0, f32::max)
        };
        let time = match Face::on_dock(self.style, self.has_date, s, f32::INFINITY) {
            Some(face) => {
                let mut halves = halves.iter().map(|half| (*half).to_owned());
                let half = widest(&mut halves, TextStyle::Caption);
                let gap = if self.is_24h { 0.0 } else { HALF_GAP };
                face.size().0 / s + gap + half
            }
            None if self.is_24h => widest(&mut std::iter::once("00:00".into()), TextStyle::Time),
            None => {
                let mut times = halves.iter().map(|half| format!("00:00 {half}"));
                widest(&mut times, TextStyle::Time)
            }
        };
        let dates = if self.has_date { dates } else { &[] };
        time.max(widest(&mut dates.iter().cloned(), TextStyle::Date))
    }
}

// ----- dots ---------------------------------------------------------------

const ROWS: usize = 7;
/// Of one digit.
const COLUMNS: usize = 5;
/// Two digits, a colon and two digits, each one column apart.
const MATRIX: usize = 4 * COLUMNS + 5;
const COLON: usize = 2 * COLUMNS + 2;

/// The digits from 0 to 9. Each row has five dots, and the leftmost is the highest bit.
const DIGITS: [[u8; ROWS]; 10] = [
    [
        0b01110, 0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b01110,
    ],
    [
        0b00100, 0b01100, 0b00100, 0b00100, 0b00100, 0b00100, 0b01110,
    ],
    [
        0b01110, 0b10001, 0b00001, 0b00010, 0b00100, 0b01000, 0b11111,
    ],
    [
        0b01110, 0b10001, 0b00001, 0b00110, 0b00001, 0b10001, 0b01110,
    ],
    [
        0b00010, 0b00110, 0b01010, 0b10010, 0b11111, 0b00010, 0b00010,
    ],
    [
        0b11111, 0b10000, 0b11110, 0b00001, 0b00001, 0b10001, 0b01110,
    ],
    [
        0b00110, 0b01000, 0b10000, 0b11110, 0b10001, 0b10001, 0b01110,
    ],
    [
        0b11111, 0b00001, 0b00010, 0b00100, 0b01000, 0b01000, 0b01000,
    ],
    [
        0b01110, 0b10001, 0b10001, 0b01110, 0b10001, 0b10001, 0b01110,
    ],
    [
        0b01110, 0b10001, 0b10001, 0b01111, 0b00001, 0b00010, 0b01100,
    ],
];

/// Whether the dot belongs to the time.
fn is_lit(reading: &Reading, column: usize, row: usize) -> bool {
    if column == COLON {
        return row == 2 || row == 4;
    }
    // The minutes begin behind the colon and one empty column.
    let (digits, column) = match column.checked_sub(COLON + 2) {
        Some(column) => (reading.minute.map(Some), column),
        None => (reading.hour, column),
    };
    let (place, column) = (column / (COLUMNS + 1), column % (COLUMNS + 1));
    let digit = digits.get(place).copied().flatten();
    let digit = digit.and_then(|digit| DIGITS.get(usize::from(digit)));
    let is_there = column < COLUMNS;
    is_there && digit.is_some_and(|rows| rows[row] >> (COLUMNS - 1 - column) & 1 == 1)
}

/// The dots of a matrix and the glass around them, in whole pixels. So all dots are
/// equally large and sharp, at every scale.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Dots {
    /// From one dot to the next.
    pitch: f32,
    gap: f32,
    /// Beside the dots, and above and below them.
    pad: (f32, f32),
}

impl Dots {
    /// The matrix has about this height. `s` is how many pixels a DIP has.
    fn new(pitch: f32, height: f32, s: f32) -> Self {
        let pitch = pitch.round().max(2.0);
        let gap = (0.2 * pitch).round().max(1.0);
        let dots = ROWS as f32 * pitch - gap;
        // The dots never touch the edge of the glass.
        let above = ((height * s - dots) / 2.0).max(2.6 * s).round().max(3.0);
        let beside = above + (2.0 * s).round();
        Self {
            pitch,
            gap,
            pad: (beside, above),
        }
    }

    /// As large as they fit into `width` pixels. A dock that is too wide for its screen is
    /// smaller than the settings want it.
    fn on_dock(has_date: bool, s: f32, width: f32) -> Self {
        let (pitch, height) = if has_date { (3.4, 25.0) } else { (4.3, 35.0) };
        let mut dots = Self::new(pitch * s, height, s);
        while dots.size().0 > width + 0.5 && dots.pitch > 2.0 {
            dots = Self::new(dots.pitch - 1.0, height, s);
        }
        dots
    }

    fn size(&self) -> (f32, f32) {
        let length = |count: usize, pad: f32| count as f32 * self.pitch - self.gap + 2.0 * pad;
        (length(MATRIX, self.pad.0), length(ROWS, self.pad.1))
    }
}

/// The two cards of the hour and the minute.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Cards {
    /// Of each card, in whole pixels.
    size: (f32, f32),
    gap: f32,
    text: TextStyle,
}

impl Cards {
    fn on_dock(has_date: bool, s: f32) -> Self {
        let (width, height, gap, text) = if has_date {
            (30.0, 27.0, 4.0, TextStyle::DockFlipSmall)
        } else {
            (40.0, 37.0, 5.0, TextStyle::DockFlipLarge)
        };
        let [width, height, gap] = [width, height, gap].map(|length: f32| (length * s).round());
        Self {
            size: (width, height),
            gap,
            text,
        }
    }

    fn size(&self) -> (f32, f32) {
        (2.0 * self.size.0 + self.gap, self.size.1)
    }
}

/// What shows the time on the dock, unless that is only text.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Face {
    Dots(Dots),
    Cards(Cards),
}

impl Face {
    /// `s` is how many pixels a DIP has, and `width` how many there are for the face.
    fn on_dock(style: ClockStyle, has_date: bool, s: f32, width: f32) -> Option<Self> {
        match style {
            ClockStyle::Clean => None,
            ClockStyle::Pixel => Some(Self::Dots(Dots::on_dock(has_date, s, width))),
            ClockStyle::Flip => Some(Self::Cards(Cards::on_dock(has_date, s))),
        }
    }

    /// In whole pixels.
    fn size(&self) -> (f32, f32) {
        match self {
            Self::Dots(dots) => dots.size(),
            Self::Cards(cards) => cards.size(),
        }
    }
}

impl Painter<'_, '_> {
    /// Draws the time in this style. The clean one is only text, for which the page has
    /// a place of its own.
    pub fn clock_face(&mut self, area: &RectF, style: ClockStyle, reading: &Reading) {
        match style {
            ClockStyle::Clean => {}
            ClockStyle::Pixel => {
                let dots = Dots::new(5.0 * self.pixels(), FACE.1, self.pixels());
                self.dot_matrix(area, 14.0 * self.s, &dots, reading);
            }
            ClockStyle::Flip => {
                let width = (area.w - 8.0 * self.s) / 2.0;
                self.flip_cards(area, width, TextStyle::Flip, reading);
            }
        }
    }

    /// Draws the clock of the dock into its room, which is as high as an icon.
    pub fn dock_clock(&mut self, room: &RectF, clock: &DockClock) {
        let (s, ink, center) = (self.s, self.ink, TextAlign::Center);
        let line = |painter: &Self, y: f32, height: f32| {
            let line = RectF::new(room.x, y, room.w, height * s);
            painter.canvas.on_pixels(&line)
        };
        let (has_date, dpi_scale) = (clock.date.is_some(), self.canvas.dpi_scale());
        // "PM" stands beside a face, which leaves the rest of the room to that.
        let half = clock.reading.half.map(|half| {
            let width = self.canvas.text_width(half, TextStyle::Caption);
            (half, width)
        });
        let beside = half.map_or(0.0, |(_, width)| HALF_GAP * s + width);
        let widest = (room.w - beside) * dpi_scale;
        let Some(face) = Face::on_dock(clock.style, has_date, self.pixels(), widest) else {
            let above = if clock.date.is_some() { 18.0 } else { 10.0 };
            let time = line(self, room.center_y() - above * s, 20.0);
            let style = TextStyle::Time;
            self.canvas
                .text(&clock.time, &time, style, center, ink.primary);
            if let Some(date) = &clock.date {
                let area = line(self, room.center_y() + s, 16.0);
                let style = TextStyle::Date;
                self.canvas.text(date, &area, style, center, ink.quiet);
            }
            return;
        };
        // All of it is in the middle, as well as the date.
        let (width, height) = (face.size().0 / dpi_scale, face.size().1 / dpi_scale);
        let below = if has_date { DATE.2 * s } else { 0.0 };
        let area = self.canvas.on_pixels(&RectF::new(
            room.center_x() - (width + beside) / 2.0,
            room.center_y() - (height + below) / 2.0,
            width,
            height,
        ));
        match face {
            Face::Dots(dots) => self.dot_matrix(&area, 8.0 * s, &dots, &clock.reading),
            Face::Cards(cards) => {
                let width = cards.size.0 / dpi_scale;
                self.flip_cards(&area, width, cards.text, &clock.reading);
            }
        }
        if let Some((half, width)) = half {
            let area = RectF::new(area.right() + HALF_GAP * s, area.y, width + 1.0, area.h);
            self.caption(half, &area, TextAlign::Leading);
        }
        if let Some(date) = &clock.date {
            let style = TextStyle::Date;
            let mut below = line(self, area.bottom() + DATE.0 * s, DATE.1);
            // Centered on the digits, if it is not wider than them.
            if self.canvas.text_width(date, style) <= area.w {
                (below.x, below.w) = (area.x, area.w);
            }
            self.canvas.text(date, &below, style, center, ink.quiet);
        }
    }

    /// How many pixels a DIP has at the scale 1.
    fn pixels(&self) -> f32 {
        self.s * self.canvas.dpi_scale()
    }

    fn dot_matrix(&mut self, area: &RectF, corner: f32, dots: &Dots, reading: &Reading) {
        /// Of the dots that are off.
        const OFF: f32 = 0.08;
        let ink = self.ink;
        let area = self.canvas.on_pixels(area);
        self.canvas.recess(&area, corner.min(area.h / 2.0));
        let [pitch, gap] = [dots.pitch, dots.gap].map(|length| length / self.canvas.dpi_scale());
        let side = pitch - gap;
        let (width, height) = (MATRIX as f32 * pitch - gap, ROWS as f32 * pitch - gap);
        let first = self.canvas.on_pixels(&RectF::new(
            area.center_x() - width / 2.0,
            area.center_y() - height / 2.0,
            side,
            side,
        ));
        let radius = 0.32 * side;
        let dot = |column: usize, row: usize| {
            let (x, y) = (column as f32 * pitch, row as f32 * pitch);
            RectF::new(first.x + x, first.y + y, side, side)
        };
        let off = faded(ink.primary, OFF);
        let all = (0..ROWS).flat_map(|row| (0..MATRIX).map(move |column| (column, row)));
        let (lit, unlit): (Vec<_>, Vec<_>) =
            all.partition(|(column, row)| is_lit(reading, *column, *row));
        for (column, row) in unlit {
            self.canvas.fill(&dot(column, row), radius, off);
        }
        // First all shadows, which would darken the dots beside them.
        let shadow = ink.shadow(0.30);
        for (column, row) in &lit {
            let below = dot(*column, *row).inset(-gap / 2.0, -gap / 2.0);
            self.canvas.fill(&below, radius + gap / 2.0, shadow);
        }
        for (column, row) in &lit {
            self.canvas.fill(&dot(*column, *row), radius, ink.primary);
        }
    }

    /// Two cards of this width at both ends of the area.
    fn flip_cards(&mut self, area: &RectF, width: f32, style: TextStyle, reading: &Reading) {
        let hour = RectF::new(area.x, area.y, width, area.h);
        let minute = RectF::new(area.right() - width, area.y, width, area.h);
        self.flip_card(&hour, style, &reading.hour_text());
        self.flip_card(&minute, style, &reading.minute_text());
    }

    /// Two leaves with one number across both. The upper one catches the light.
    fn flip_card(&mut self, card: &RectF, style: TextStyle, text: &str) {
        /// The following are shares of the height.
        const RADIUS: f32 = 0.23;
        /// Where the axle of the leaves is.
        const NOTCH: (f32, f32) = (0.036, 0.125);
        /// Digits are higher than they are deep, so their middle is below that of a line.
        const RAISE: f32 = 0.036;
        let ink = self.ink;
        let card = self.canvas.on_pixels(card);
        let radius = RADIUS * card.h;
        let plate = Layers::of(&ink).plate;
        self.canvas.layer(&card, radius, &plate);
        let upper = RectF::new(card.x, card.y, card.w, card.h / 2.0);
        let upper = self.canvas.on_pixels(&upper);
        self.canvas.clipped(&upper, |canvas| {
            canvas.fill(&card, radius, ColorRgba::hex(0xFFFFFF, 0.07));
            canvas.sheen(&upper, radius);
        });
        let line = RectF::new(card.x, card.y - RAISE * card.h, card.w, card.h);
        let center = TextAlign::Center;
        self.canvas.text(text, &line, style, center, ink.primary);

        // The fold is where the glass below shows through, and not a line on top.
        let y = upper.bottom();
        let fold = RectF::new(card.x, y, card.w, 1.0);
        let fold = self.canvas.on_pixels(&fold);
        self.canvas.erase(&fold, 0.0);
        let (notch, height) = (NOTCH.0 * card.h, NOTCH.1 * card.h);
        for x in [card.x - notch, card.right() - notch] {
            let pin = RectF::new(x, fold.center_y() - height / 2.0, 2.0 * notch, height);
            self.canvas.erase(&pin, notch);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::calendar::LocalTime;
    use crate::core::events::Surface;
    use crate::platform::window::{EventQueue, OverlayWindow};
    use crate::platform::{live_test_lock, OleGuard};
    use crate::ui::theme::Ink;
    use std::rc::Rc;

    fn reading(hour: u32, minute: u32, is_24h: bool) -> Reading {
        let now = LocalTime {
            date: Date::new(2026, 12, 24),
            hour,
            minute,
            second: 0,
            millis: 0,
        };
        now.reading(is_24h)
    }

    /// The matrix as text, to be read by people.
    fn picture(reading: &Reading) -> Vec<String> {
        let dot = |row| {
            move |column| {
                if is_lit(reading, column, row) {
                    '#'
                } else {
                    '.'
                }
            }
        };
        let rows = (0..ROWS).map(|row| (0..MATRIX).map(dot(row)).collect());
        rows.collect()
    }

    #[test]
    fn the_matrix_shows_the_time() {
        let expected = [
            ".###...###.......#...###.",
            "#...#.#...#.....##..#...#",
            "....#.#...#.#..#.#......#",
            "...#..#...#...#..#.....#.",
            "..#...#...#.#.#####...#..",
            ".#....#...#......#...#...",
            "#####..###.......#..#####",
        ];
        assert_eq!(picture(&reading(20, 42, true)), expected);
    }

    /// The dock at every size that the settings allow, on the usual displays.
    const PIXELS: [f32; 10] = [0.7, 0.88, 1.0, 1.1, 1.25, 1.32, 1.4, 1.5, 1.75, 2.1];

    fn looks() -> impl Iterator<Item = DockLook> {
        let styles = [ClockStyle::Clean, ClockStyle::Pixel, ClockStyle::Flip];
        let looks = styles.into_iter().flat_map(|style| {
            [(true, true), (true, false), (false, true), (false, false)].map(
                |(is_24h, has_date)| DockLook {
                    style,
                    is_24h,
                    has_date,
                },
            )
        });
        looks.collect::<Vec<_>>().into_iter()
    }

    /// Every letter is half as wide as it is high.
    fn plain(text: &str, _: TextStyle) -> f32 {
        6.0 * text.len() as f32
    }

    #[test]
    fn the_face_and_the_date_are_not_higher_than_an_icon() {
        for s in PIXELS {
            for style in [ClockStyle::Pixel, ClockStyle::Flip] {
                let height = |has_date: bool| {
                    let face = Face::on_dock(style, has_date, s, f32::INFINITY).unwrap();
                    let (width, height) = face.size();
                    assert_eq!((width.fract(), height.fract()), (0.0, 0.0), "whole pixels");
                    height / s
                };
                let (small, large) = (height(true), height(false));
                let context = format!("{style:?} at {s}: {small} and {large}");
                assert!(small + DATE.2 <= 44.0, "{context}");
                assert!((24.0..30.5).contains(&small), "{context}");
                assert!((33.0..39.0).contains(&large), "{context}");
                assert!(large > small + 4.5, "{context}");
            }
        }
    }

    /// Blurred dots would look like dirt. They are squares of whole pixels.
    #[test]
    fn all_dots_have_the_same_whole_number_of_pixels() {
        for (has_date, s) in PIXELS.into_iter().flat_map(|s| [(true, s), (false, s)]) {
            let dots = Dots::on_dock(has_date, s, f32::INFINITY);
            let side = dots.pitch - dots.gap;
            for length in [side, dots.gap, dots.pad.0, dots.pad.1] {
                assert_eq!(length.fract(), 0.0);
                assert!(length >= 1.0, "{dots:?}");
            }
            assert!(side >= dots.gap, "{dots:?}");
            assert!(dots.pad.1 >= 3.0 && dots.pad.0 >= dots.pad.1, "{dots:?}");
            let (width, height) = dots.size();
            assert_eq!(width, 25.0 * dots.pitch - dots.gap + 2.0 * dots.pad.0);
            assert_eq!(height, 7.0 * dots.pitch - dots.gap + 2.0 * dots.pad.1);
        }
    }

    /// Only the look decides, and not the time. A shorter month does not move the dock.
    #[test]
    fn every_look_has_one_width() {
        let dates = ["28 Dec", "28 Sept", "28 May"].map(str::to_owned);
        let room = |look: DockLook, s: f32| look.room(s, &dates, plain);
        for s in PIXELS {
            for look in looks() {
                let width = room(look, s);
                let shown = |hour: u32, minute: u32| {
                    let now = LocalTime {
                        date: Date::new(2026, 12, 24),
                        hour,
                        minute,
                        second: 0,
                        millis: 0,
                    };
                    now.clock(look.is_24h)
                };
                match Face::on_dock(look.style, look.has_date, s, f32::INFINITY) {
                    None => {
                        let minutes = (0..1440).map(|minute| shown(minute / 60, minute % 60));
                        let widest = minutes.map(|time| plain(&time, TextStyle::Time));
                        assert!(widest.fold(0.0, f32::max) <= width, "{look:?}");
                        assert!(!look.has_date || width >= 42.0, "the longest month");
                    }
                    Some(face) => {
                        let half = if look.is_24h { 0.0 } else { HALF_GAP + 12.0 };
                        let expected = face.size().0 / s + half;
                        assert!((width - expected).abs() < 0.01, "{look:?}");
                        // The dock knows only the width, and finds the same face again.
                        let left = (width - half) * s;
                        assert_eq!(
                            Face::on_dock(look.style, look.has_date, s, left),
                            Some(face)
                        );
                    }
                }
            }
        }
    }

    /// Every dot is where it belongs, and covers whole pixels: none of them is half on.
    #[test]
    fn the_dots_are_sharp_at_every_dpi() {
        const SCALE: f32 = 0.88;
        let _live = live_test_lock();
        let _ole = OleGuard::new().unwrap();
        let queue = Rc::new(EventQueue::default());
        let window = OverlayWindow::new(Surface::Dock, queue).unwrap();
        let mut renderer = Renderer::new().unwrap();
        let mut surface = renderer.create_surface(window.hwnd()).unwrap();
        let shown = reading(8, 8, true);
        for (dpi, has_date) in [96, 120, 144, 192].into_iter().zip([true, false].repeat(2)) {
            let dpi_scale = dpi as f32 / 96.0;
            let look = DockLook {
                style: ClockStyle::Pixel,
                is_24h: true,
                has_date,
            };
            let width = look.measure(&mut renderer, SCALE * dpi_scale) * SCALE;
            let clock = DockClock {
                style: look.style,
                reading: shown,
                time: String::new(),
                date: has_date.then(|| "28 Dec".to_owned()),
            };
            renderer
                .resize_surface(&mut surface, 400, 120, dpi)
                .unwrap();
            // Not on a pixel, like the dock while it moves.
            let room = RectF::new(10.3, 6.7, width, 44.0 * SCALE);
            let frame = renderer.pixels(&surface, Ink::LIGHT, |canvas| {
                canvas.with(Ink::LIGHT, SCALE, |canvas| {
                    Painter::new(canvas).dock_clock(&room, &clock);
                });
            });
            let light = |x: usize, y: usize| frame.at(x as f32, y as f32)[0];
            let bright = frame.places(|pixel| pixel[0] > 190);
            let left = bright.iter().map(|(x, _)| *x).min().unwrap() as usize;
            let top = bright.iter().map(|(_, y)| *y).min().unwrap() as usize;

            let dots = Dots::on_dock(has_date, SCALE * dpi_scale, f32::INFINITY);
            let (pitch, middle) = (dots.pitch as usize, (dots.pitch - dots.gap) as usize / 2);
            for row in 0..ROWS {
                let y = top + row * pitch + middle;
                for column in 0..MATRIX {
                    let is_on = light(left + column * pitch + middle, y) > 190;
                    assert_eq!(is_on, is_lit(&shown, column, row), "{column} {row}");
                }
                let half_on =
                    (left..left + MATRIX * pitch).find(|x| (70..190).contains(&light(*x, y)));
                assert_eq!(half_on, None, "in row {row} at {dpi} dpi");
            }
        }
    }

    /// A row that is too long for its screen gets smaller as a whole.
    #[test]
    fn the_dots_shrink_with_a_dock_that_has_no_room() {
        let wanted = Dots::on_dock(false, 1.5, f32::INFINITY);
        let width = wanted.size().0 * 0.8;
        let dots = Dots::on_dock(false, 1.2, width);
        assert!(dots.size().0 <= width + 0.5 && dots.pitch < wanted.pitch);
        assert_eq!(
            Dots::on_dock(true, 0.4, 1.0).pitch,
            2.0,
            "it stays a matrix"
        );
    }

    #[test]
    fn a_missing_digit_leaves_its_place_dark() {
        let nine = picture(&reading(21, 5, false));
        for row in &nine {
            assert_eq!(&row[..6], "......", "{nine:#?}");
        }
        assert!(nine.iter().any(|row| row[6..11].contains('#')));
        let padded = picture(&reading(9, 5, true));
        assert_eq!(&padded[0][..5], ".###.", "a day with 24 hours has 09:05");
    }

    /// Each digit can be told from all others, also from far away.
    #[test]
    fn no_digit_looks_like_another_one() {
        for (index, digit) in DIGITS.iter().enumerate() {
            assert!(digit.iter().all(|row| *row < 1 << COLUMNS));
            assert!(digit.iter().all(|row| *row != 0), "{index} has a hole");
            for other in &DIGITS[index + 1..] {
                let pairs = digit.iter().zip(other);
                let dots: u32 = pairs.map(|(a, b)| (a ^ b).count_ones()).sum();
                assert!(dots >= 2, "{index}: {dots}");
            }
        }
    }

    #[test]
    fn every_minute_of_the_day_fits_the_matrix() {
        for hour in 0..24 {
            for minute in 0..60 {
                for is_24h in [true, false] {
                    let reading = reading(hour, minute, is_24h);
                    let lit = |columns: std::ops::Range<usize>| {
                        let dots = columns.flat_map(|x| (0..ROWS).map(move |y| (x, y)));
                        dots.filter(|(x, y)| is_lit(&reading, *x, *y)).count()
                    };
                    assert!(lit(0..COLON - 1) >= 7, "{hour}");
                    assert!(lit(COLON + 2..MATRIX) >= 14, "{minute}");
                    // The colon stands alone.
                    assert_eq!(lit(COLON..COLON + 1), 2);
                    assert_eq!(lit(COLON - 1..COLON) + lit(COLON + 1..COLON + 2), 0);
                }
            }
        }
    }
}
