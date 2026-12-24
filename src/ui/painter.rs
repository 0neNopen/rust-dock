//! What the cards of all popovers have in common: symbols, text and buttons.

use crate::core::geometry::RectF;
use crate::ui::compositor::{Canvas, TextAlign, TextStyle};
use crate::ui::icons_vec::Symbol;
use crate::ui::theme::{self, ColorRgba, Ink};

pub const WHITE: ColorRgba = ColorRgba::hex(0xFFFFFF, 1.0);

pub fn faded(color: ColorRgba, share: f32) -> ColorRgba {
    color.with_alpha(color.a * share)
}

/// Around the symbol and the label of a button.
const BUTTON_PAD: f32 = 10.0;
const BUTTON_ICON: f32 = 20.0;
const BUTTON_GAP: f32 = 7.0;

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

    /// Text that is typed, with the caret behind it. If there is not enough room, its
    /// end is what can be seen.
    pub fn input(&mut self, text: &str, hint: &str, room: &RectF, style: TextStyle, caret: f32) {
        let (ink, s) = (self.ink, self.s);
        let width = self.canvas.text_width(text, style);
        let shift = (width - room.w).max(0.0);
        self.canvas.clipped(room, |canvas| {
            if text.is_empty() {
                // Beside the caret, not below it.
                let line = RectF::new(room.x + 5.0 * s, room.y, room.w - 5.0 * s, room.h);
                let color = faded(ink.primary, 0.6);
                canvas.text(hint, &line, style, TextAlign::Leading, color);
            } else {
                let line = RectF::new(room.x - shift, room.y, width + 2.0, room.h);
                canvas.text(text, &line, style, TextAlign::Leading, ink.primary);
            }
        });
        let end = if text.is_empty() { 0.0 } else { width - shift };
        self.caret(room.x + end, room.center_y(), caret);
    }

    /// Where the next letter goes. It has sharp edges, and is always equally wide.
    pub fn caret(&mut self, x: f32, y: f32, height: f32) {
        const WIDTH: f32 = 2.0;
        let (width, height) = (WIDTH * self.s, height * self.s);
        let line = RectF::new(x, y - height / 2.0, width, height);
        let line = self.canvas.on_pixels(&line);
        // Two edges that are rounded on their own can be a pixel further apart.
        let still = self.canvas.on_pixels(&RectF::new(0.0, 0.0, width, height));
        let line = RectF::new(line.x, line.y, still.w, still.h);
        self.canvas.mark(&line, 0.0, theme::ACCENT_BLUE);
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

    /// A switch, with its knob from 0 for off to 1 for on. One that has no effect has a
    /// smaller `share` of its colors.
    pub fn toggle(&mut self, area: &RectF, knob: f32, share: f32, is_hovered: bool) {
        const KNOB: f32 = 16.0;
        let radius = area.h / 2.0;
        self.canvas.recess(area, radius);
        let accent = faded(theme::ACCENT_BLUE, knob * share);
        self.canvas.fill(area, radius, accent);
        if is_hovered {
            self.canvas.fill(area, radius, theme::CARD_HIGHLIGHT);
        }
        let x = area.x + radius + (area.w - area.h) * knob;
        self.knob(x, area.center_y(), KNOB, share);
    }

    pub fn knob(&mut self, x: f32, y: f32, diameter: f32, share: f32) {
        if share == 1.0 {
            return self.canvas.knob(x, y, diameter * self.s);
        }
        let circle = self.square(x, y, diameter);
        self.canvas
            .fill(&circle, circle.w / 2.0, faded(WHITE, share));
    }

    /// How wide the label of a button can be on this card.
    pub fn button_room(card: &RectF, s: f32) -> f32 {
        card.w - (2.0 * BUTTON_PAD + BUTTON_ICON + BUTTON_GAP) * s
    }

    /// A symbol and a label, together in the middle of the card.
    pub fn button(&mut self, card: &RectF, symbol: Symbol, badge: Option<ColorRgba>, label: &str) {
        const ICON: f32 = BUTTON_ICON;
        let (icon, gap) = (ICON * self.s, BUTTON_GAP * self.s);
        let room = Self::button_room(card, self.s);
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
