//! What the pages of the Control Center have in common: a head with the way back, a
//! list that scrolls, and a foot that leads on to the settings of Windows.
//!
//! A page takes exactly the place of the cards, so nothing moves and nothing is stacked.

use crate::core::geometry::RectF;
use crate::ui::compositor::TextAlign;
use crate::ui::icons_vec::Symbol;
use crate::ui::list;
use crate::ui::painter::Painter;
use crate::ui::theme;

use super::Control;

pub(super) use crate::ui::list::{Row, BUTTON};
pub(super) type Pointer = list::Pointer<Control>;
pub(super) type Rows<'a> = list::Rows<'a, Control>;
pub(super) type List = list::List<Control>;
pub(super) type Note = list::Note<Control>;

pub(super) const HEAD: f32 = 44.0;
pub(super) const FOOT: f32 = 36.0;
/// Between the edge of the card and its list. The corners of the rows have the same center.
pub(super) const INSET: f32 = 6.0;
const ROW_RADIUS: f32 = theme::CONTROL_PILL_RADIUS - INSET;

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
}

#[cfg(test)]
mod tests {
    use super::*;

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
