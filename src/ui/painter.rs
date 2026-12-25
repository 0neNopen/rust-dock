//! What the cards of all popovers have in common: symbols, text and buttons.

use crate::core::geometry::RectF;
use crate::core::power_state::{Battery, Health, Power};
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

    /// A label on a field in the color of an accent. The field is opaque, so there is no
    /// shadow: the one of dark ink is light, and would make white letters thick.
    pub fn label_on_accent(&mut self, text: &str, rect: &RectF) {
        let (style, align) = (TextStyle::Label, TextAlign::Center);
        self.canvas.plain_text(text, rect, style, align, WHITE);
    }

    /// The same for the line of a menu.
    pub fn leading_on_accent(&mut self, text: &str, rect: &RectF) {
        let (style, align) = (TextStyle::Label, TextAlign::Leading);
        self.canvas.plain_text(text, rect, style, align, WHITE);
    }

    pub fn caption(&mut self, text: &str, rect: &RectF, align: TextAlign) {
        let color = self.ink.quiet;
        self.canvas
            .text(text, rect, TextStyle::Caption, align, color);
    }

    /// Text that is typed, with the caret behind it, unless something else has the focus.
    /// If there is not enough room, its end is what can be seen.
    pub fn input(
        &mut self,
        text: &str,
        hint: &str,
        room: &RectF,
        style: TextStyle,
        caret: Option<f32>,
    ) {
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
        if let Some(height) = caret {
            let end = if text.is_empty() { 0.0 } else { width - shift };
            self.caret(room.x + end, room.center_y(), height);
        }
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

    /// The battery and, if there is room for it, its percentage: together in the middle.
    pub fn battery_with_text(&mut self, room: &RectF, power: &Power, shows_percent: bool) {
        let Some(battery) = &power.battery else {
            return;
        };
        let (icon, gap) = (theme::BATTERY_WIDTH * self.s, theme::BATTERY_GAP * self.s);
        let text = format!("{}%", battery.percent);
        let width = if shows_percent {
            gap + self.canvas.label_width(&text)
        } else {
            0.0
        };
        let x = room.center_x() - (icon + width) / 2.0;
        self.battery(x + icon / 2.0, room.center_y(), battery, power.is_saving);
        if shows_percent {
            let rect = RectF::new(x + icon + gap, room.y, width - gap, room.h);
            self.label(&text, &rect, TextAlign::Leading, self.ink.primary);
        }
    }

    /// A battery that shows how full it is, with a bolt while it is plugged in and a leaf
    /// while Windows saves energy.
    pub fn battery(&mut self, x: f32, y: f32, battery: &Battery, is_saving: bool) {
        const CONTACT: (f32, f32) = (1.9, 5.0);
        const GAP: f32 = 1.2;
        const RADIUS: f32 = 4.0;
        let (s, ink) = (self.s, self.ink);
        // A little of a color is easy to miss, so the case warns as well.
        let (color, outline) = match battery.health() {
            Health::Charging => (theme::ACCENT_GREEN, ink.primary),
            Health::Good => (ink.primary, ink.primary),
            Health::Low => (theme::ACCENT_AMBER, theme::ACCENT_AMBER),
            Health::Critical => (theme::ACCENT_RED, theme::ACCENT_RED),
        };
        let (width, height) = (theme::BATTERY_WIDTH * s, theme::BATTERY_HEIGHT * s);
        let (left, top) = (x - width / 2.0, y - height / 2.0);
        let case = width - (GAP + CONTACT.0) * s;
        let case = self.canvas.on_pixels(&RectF::new(left, top, case, height));
        let contact = self.canvas.on_pixels(&RectF::new(
            case.right() + GAP * s,
            case.center_y() - CONTACT.1 / 2.0 * s,
            CONTACT.0 * s,
            CONTACT.1 * s,
        ));
        let pen = theme::SYMBOL_STROKE * s;
        self.canvas.case(&case, RADIUS * s, pen, outline);
        self.canvas.mark(&contact, CONTACT.0 / 2.0 * s, outline);

        let inset = pen + GAP * s;
        let full = self.canvas.on_pixels(&case.inset(inset, inset));
        // Wide enough to show the color of a warning, also when nearly empty.
        let charge = (full.w * f32::from(battery.percent) / 100.0).max(2.4 * s);
        let cell = RectF::new(full.x, full.y, charge, full.h);
        let cell = self.canvas.on_pixels(&cell);
        let radius = (RADIUS * s - inset).max(1.0 * s);
        self.canvas.fill(&cell, radius.min(charge / 2.0), color);
        if battery.plugged_in {
            let bolt = self.square(case.center_x(), case.center_y(), 15.0);
            self.canvas.cut_out(Symbol::Bolt, &bolt, 1.0 * s);
            self.canvas.symbol(Symbol::Bolt, &bolt, ink.primary);
        }
        if is_saving {
            let leaf = self.square(case.right() - 4.0 * s, case.bottom() - 0.5 * s, 12.0);
            self.canvas.cut_out(Symbol::LeafBadge, &leaf, 1.0 * s);
            self.canvas
                .symbol(Symbol::LeafBadge, &leaf, theme::ACCENT_GREEN);
        }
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::events::Surface;
    use crate::platform::window::OverlayWindow;
    use crate::platform::{live_test_lock, OleGuard};
    use crate::ui::compositor::Renderer;
    use std::rc::Rc;

    /// How many pixels have the color of an accent, premultiplied from blue to alpha.
    fn count(frame: &crate::ui::compositor::tests::Frame, color: ColorRgba) -> usize {
        let is_it = |pixel: &[u8; 4]| {
            let [b, g, r, a] = pixel.map(f32::from);
            let same = |channel: f32, wanted: f32| (channel / a - wanted).abs() < 0.02;
            a > 230.0 && same(r, color.r) && same(g, color.g) && same(b, color.b)
        };
        frame.places(is_it).len()
    }

    #[test]
    fn the_battery_has_the_color_of_its_state() {
        let _live = live_test_lock();
        let _ole = OleGuard::new().unwrap();
        let mut renderer = Renderer::new().unwrap();
        let window = OverlayWindow::new(Surface::Dock, Rc::default()).unwrap();
        let mut surface = renderer.create_surface(window.hwnd()).unwrap();
        let (green, amber, red) = (theme::ACCENT_GREEN, theme::ACCENT_AMBER, theme::ACCENT_RED);
        for dpi in [96, 120, 144] {
            let side = 64 * dpi / 96;
            renderer
                .resize_surface(&mut surface, side, side, dpi)
                .unwrap();
            for ink in [Ink::LIGHT, Ink::DARK] {
                let mut look = |percent, plugged_in, is_saving| {
                    let battery = Battery {
                        percent,
                        plugged_in,
                        is_charging: plugged_in,
                        seconds_left: None,
                    };
                    let frame = renderer.pixels(&surface, ink, |canvas| {
                        Painter::new(canvas).battery(32.0, 32.0, &battery, is_saving);
                    });
                    [green, amber, red, ink.primary].map(|color| count(&frame, color))
                };
                let [full, half] = [100, 50].map(|percent| look(percent, false, false));
                assert_eq!(full[..3], [0, 0, 0], "neutral as long as all is well");
                assert_eq!(half[..3], [0, 0, 0]);
                assert!(full[3] > half[3] + 20, "{full:?} {half:?}");
                for (percent, only) in [(20, 1), (11, 1), (10, 2), (0, 2)] {
                    let colors = look(percent, false, false);
                    for (index, count) in colors[..3].iter().enumerate() {
                        assert_eq!(*count > 10, index == only, "{percent}: {colors:?}");
                    }
                }
                let charging = look(100, true, false);
                assert!(charging[0] > 40 && charging[3] > 20, "with a bolt");
                assert_eq!(charging[1..3], [0, 0]);
                assert!(look(5, true, false)[2] == 0, "help is on its way");
                // The leaf.
                assert!(look(100, false, true)[0] > 10);
            }
        }
    }
}
