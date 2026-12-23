//! What the cards of all popovers have in common: symbols, text and buttons.

use crate::core::geometry::RectF;
use crate::ui::compositor::{Canvas, TextAlign, TextStyle};
use crate::ui::icons_vec::Symbol;
use crate::ui::theme::{self, ColorRgba, Ink};

pub const WHITE: ColorRgba = ColorRgba::hex(0xFFFFFF, 1.0);

/// Draws in the scale of its popover.
pub struct Painter<'a, 'b> {
    pub canvas: &'a mut Canvas<'b>,
    pub ink: Ink,
    pub s: f32,
}

impl<'a, 'b> Painter<'a, 'b> {
    pub fn new(canvas: &'a mut Canvas<'b>) -> Self {
        Self {
            ink: canvas.ink(),
            s: canvas.scale(),
            canvas,
        }
    }

    /// The square of a symbol with the given center, on whole pixels.
    pub fn square(&self, x: f32, y: f32, side: f32) -> RectF {
        let half = side * self.s / 2.0;
        self.canvas
            .on_pixels(&RectF::new(x - half, y - half, 2.0 * half, 2.0 * half))
    }

    pub fn label(&mut self, text: &str, rect: &RectF, align: TextAlign, color: ColorRgba) {
        self.canvas.text(text, rect, TextStyle::Label, align, color);
    }

    pub fn caption(&mut self, text: &str, rect: &RectF, align: TextAlign) {
        let color = self.ink.quiet;
        self.canvas
            .text(text, rect, TextStyle::Caption, align, color);
    }

    /// Marks what is under the pointer, below the rim of its card.
    pub fn highlight(&mut self, rect: &RectF, radius: f32, is_pressed: bool) {
        self.canvas.highlight(rect, radius);
        if is_pressed {
            self.canvas.fill(rect, radius, theme::CARD_HIGHLIGHT);
        }
    }

    /// Marks a round button.
    pub fn highlight_circle(&mut self, x: f32, y: f32, diameter: f32, is_pressed: bool) {
        let circle = self.square(x, y, diameter);
        self.highlight(&circle, circle.w / 2.0, is_pressed);
    }

    /// A white symbol on a disc in the color of an accent.
    pub fn badge(&mut self, symbol: Symbol, disc: &RectF, side: f32, color: ColorRgba) {
        self.canvas.fill(disc, disc.w / 2.0, color);
        let square = self.square(disc.center_x(), disc.center_y(), side);
        self.canvas.plain_symbol(symbol, &square, WHITE);
    }

    /// A symbol and a label, together in the middle of the card.
    pub fn button(&mut self, card: &RectF, symbol: Symbol, badge: Option<ColorRgba>, label: &str) {
        const ICON: f32 = 20.0;
        let (icon, gap) = (ICON * self.s, 7.0 * self.s);
        let room = card.w - 20.0 * self.s - icon - gap;
        let width = self.canvas.label_width(label).min(room);
        let x = card.center_x() - (icon + gap + width) / 2.0;
        let (center_x, center_y) = (x + icon / 2.0, card.center_y());
        if let Some(color) = badge {
            let disc = self.square(center_x, center_y, ICON);
            self.badge(symbol, &disc, 13.0, color);
        } else {
            let square = self.square(center_x, center_y, 18.0);
            self.canvas.symbol(symbol, &square, self.ink.primary);
        }
        let text = RectF::new(x + icon + gap, card.y, width, card.h);
        self.label(label, &text, TextAlign::Leading, self.ink.primary);
    }
}
