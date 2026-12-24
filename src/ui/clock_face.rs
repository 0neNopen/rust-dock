//! The large clock of the calendar as an object: a matrix of dots, or two cards that
//! flip. Both are drawn with the ink and the glass of their popover, without any other
//! font or color.

use crate::config::ClockStyle;
use crate::core::calendar::Reading;
use crate::core::geometry::RectF;
use crate::ui::compositor::{TextAlign, TextStyle};
use crate::ui::painter::{faded, Painter};
use crate::ui::theme::{ColorRgba, Layers};

/// Both take the same room, so that nothing beside them moves when one becomes the other.
pub const FACE: (f32, f32) = (146.0, 56.0);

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

impl Painter<'_, '_> {
    /// Draws the time in this style. The clean one is only text, for which the page has
    /// a place of its own.
    pub fn clock_face(&mut self, area: &RectF, style: ClockStyle, reading: &Reading) {
        match style {
            ClockStyle::Clean => {}
            ClockStyle::Pixel => self.dot_matrix(area, reading),
            ClockStyle::Flip => self.flip_cards(area, reading),
        }
    }

    fn dot_matrix(&mut self, area: &RectF, reading: &Reading) {
        const PITCH: f32 = 5.0;
        /// Of the dots that are off.
        const OFF: f32 = 0.08;
        let (s, ink) = (self.s, self.ink);
        let area = self.canvas.on_pixels(area);
        self.canvas.recess(&area, 14.0 * s);
        // All dots have the same number of pixels, and so have the gaps between them.
        let pixels = |length: f32| {
            let square = RectF::new(0.0, 0.0, length * s, length * s);
            self.canvas.on_pixels(&square).w
        };
        let (pitch, gap) = (pixels(PITCH), pixels(1.0));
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

    fn flip_cards(&mut self, area: &RectF, reading: &Reading) {
        const GAP: f32 = 8.0;
        let s = self.s;
        let width = (area.w - GAP * s) / 2.0;
        let hour = RectF::new(area.x, area.y, width, area.h);
        let minute = RectF::new(area.right() - width, area.y, width, area.h);
        self.flip_card(&hour, &reading.hour_text());
        self.flip_card(&minute, &reading.minute_text());
    }

    /// Two leaves with one number across both. The upper one catches the light.
    fn flip_card(&mut self, card: &RectF, text: &str) {
        const RADIUS: f32 = 13.0;
        /// Where the axle of the leaves is.
        const NOTCH: (f32, f32) = (2.0, 7.0);
        /// Digits are higher than they are deep, so their middle is below that of a line.
        const RAISE: f32 = 2.0;
        let (s, ink) = (self.s, self.ink);
        let card = self.canvas.on_pixels(card);
        let plate = Layers::of(&ink).plate;
        self.canvas.layer(&card, RADIUS * s, &plate);
        let upper = RectF::new(card.x, card.y, card.w, card.h / 2.0);
        let upper = self.canvas.on_pixels(&upper);
        self.canvas.clipped(&upper, |canvas| {
            canvas.fill(&card, RADIUS * s, ColorRgba::hex(0xFFFFFF, 0.07));
            canvas.sheen(&upper, RADIUS * s);
        });
        let (style, center) = (TextStyle::Flip, TextAlign::Center);
        let line = RectF::new(card.x, card.y - RAISE * s, card.w, card.h);
        self.canvas.text(text, &line, style, center, ink.primary);

        // The fold is where the glass below shows through, and not a line on top.
        let y = upper.bottom();
        let fold = RectF::new(card.x, y, card.w, 1.0);
        let fold = self.canvas.on_pixels(&fold);
        self.canvas.erase(&fold, 0.0);
        let (notch, height) = (NOTCH.0 * s, NOTCH.1 * s);
        for x in [card.x - notch, card.right() - notch] {
            let pin = RectF::new(x, fold.center_y() - height / 2.0, 2.0 * notch, height);
            self.canvas.erase(&pin, notch);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::calendar::{Date, LocalTime};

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
