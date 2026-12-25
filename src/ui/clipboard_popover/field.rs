//! The fields that are typed into: one to search on every tab, and one for a new note.

use super::Item;
use crate::core::clipboard_state::LONGEST_CLIP;
use crate::core::geometry::RectF;
use crate::core::text_field;
use crate::ui::compositor::{Rim, TextStyle};
use crate::ui::icons_vec::Symbol;
use crate::ui::list::Pointer;
use crate::ui::painter::Painter;
use crate::ui::theme;

/// More characters than any word has that finds something.
const LONGEST_QUERY: usize = 48;
/// None of them needs more than four bytes, so the note is never too long to be kept.
const LONGEST_NOTE: usize = LONGEST_CLIP / 4;
/// The button that empties the field.
const ERASE: f32 = 22.0;

/// The glass of a field. `is_marked` tells that the pointer is on it.
fn draw_glass(painter: &mut Painter, field: &RectF, is_marked: bool) {
    let field = painter.canvas.on_pixels(field);
    let (radius, film) = (field.h / 2.0, painter.ink.film);
    painter.canvas.fill(&field, radius, film);
    painter.canvas.rim(&field, radius, Rim::Control);
    if is_marked {
        painter.canvas.fill(&field, radius, theme::CARD_HIGHLIGHT);
    }
}

pub struct SearchField {
    area: RectF,
    scale: f32,
    /// Says what there is to find.
    hint: &'static str,
    text: String,
}

impl SearchField {
    pub fn new(area: RectF, scale: f32, hint: &'static str) -> Self {
        Self {
            area,
            scale,
            hint,
            text: String::new(),
        }
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn is_empty(&self) -> bool {
        self.text.is_empty()
    }

    pub fn clear(&mut self) {
        self.text.clear();
    }

    /// Returns whether another text is there now, as `delete` does.
    pub fn insert(&mut self, text: &str) -> bool {
        text_field::insert(&mut self.text, text, LONGEST_QUERY)
    }

    pub fn delete(&mut self, whole_word: bool) -> bool {
        text_field::delete(&mut self.text, whole_word)
    }

    pub fn erase(&self) -> RectF {
        let (field, side) = (self.area, ERASE * self.scale);
        let gap = (field.h - side) / 2.0;
        RectF::new(field.right() - gap - side, field.y + gap, side, side)
    }

    pub fn hit_test(&self, x: f32, y: f32) -> Option<Item> {
        if !self.is_empty() && self.erase().contains(x, y) {
            return Some(Item::Erase);
        }
        self.area.contains(x, y).then_some(Item::Search)
    }

    /// The room for the text. The hint can go on where the button would be.
    fn room(&self) -> RectF {
        let (field, s) = (&self.area, self.scale);
        let left = field.x + 32.0 * s;
        let right = if self.is_empty() {
            field.right() - 10.0 * s
        } else {
            self.erase().x - 4.0 * s
        };
        RectF::new(left, field.y, right - left, field.h)
    }

    pub fn draw(&self, painter: &mut Painter, pointer: &Pointer<Item>, has_focus: bool) {
        const CROSS: f32 = 8.0;
        let (s, ink) = (painter.s, painter.ink);
        let is_marked = !has_focus && pointer.on(Item::Search).is_some();
        draw_glass(painter, &self.area, is_marked);
        let symbol = painter.square(self.area.x + 17.0 * s, self.area.center_y(), 15.0);
        painter.canvas.symbol(Symbol::Search, &symbol, ink.primary);
        let caret = has_focus.then_some(16.0);
        let style = TextStyle::Label;
        painter.input(&self.text, self.hint, &self.room(), style, caret);
        if self.is_empty() {
            return;
        }
        let erase = self.erase();
        let (x, y) = (erase.center_x(), erase.center_y());
        if let Some(is_pressed) = pointer.on(Item::Erase) {
            painter.highlight_circle(x, y, erase.w / s, is_pressed);
        }
        let inset = (erase.w - CROSS * s) / 2.0;
        painter
            .canvas
            .cross(&erase.inset(inset, inset), 1.4 * s, ink.primary);
    }
}

/// A note while it is typed.
#[derive(Default)]
pub struct Note {
    text: String,
}

impl Note {
    pub const HINT: &'static str = "Type a note to save...";

    pub fn text(&self) -> &str {
        &self.text
    }

    /// Whether there is nothing in it that could be kept.
    pub fn is_empty(&self) -> bool {
        self.text.trim().is_empty()
    }

    /// Takes all lines of a text. Returns whether anything has changed.
    pub fn insert(&mut self, text: &str) -> bool {
        text_field::insert_lines(&mut self.text, text, LONGEST_NOTE)
    }

    pub fn delete(&mut self, whole_word: bool) -> bool {
        text_field::delete(&mut self.text, whole_word)
    }

    /// Its end, in a single line. Nothing before that could be seen.
    fn shown(&self) -> String {
        const SHOWN: usize = 90;
        let start = self.text.char_indices().rev().nth(SHOWN - 1);
        let end = &self.text[start.map_or(0, |(at, _)| at)..];
        let letters = end.chars();
        letters
            .map(|letter| if letter.is_control() { ' ' } else { letter })
            .collect()
    }

    /// `room` is the part of `field` that the text can take.
    pub fn draw(&self, painter: &mut Painter, field: &RectF, room: &RectF, state: (bool, bool)) {
        let (has_focus, is_marked) = state;
        draw_glass(painter, field, is_marked && !has_focus);
        let caret = has_focus.then_some(16.0);
        painter.input(&self.shown(), Self::HINT, room, TextStyle::Label, caret);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_field_with_text_can_be_emptied() {
        let area = RectF::new(10.0, 50.0, 360.0, 32.0);
        let mut field = SearchField::new(area, 1.0, "Search");
        let erase = field.erase();
        let on_it = |field: &SearchField| field.hit_test(erase.center_x(), erase.center_y());
        assert_eq!(on_it(&field), Some(Item::Search));
        let hint = field.room();
        assert!(field.insert("a"));
        assert_eq!(on_it(&field), Some(Item::Erase));
        assert_eq!(field.hit_test(60.0, 60.0), Some(Item::Search));
        assert_eq!(field.hit_test(60.0, 90.0), None);
        assert_eq!(area.union(erase), area);
        assert!(field.room().right() < erase.x && hint.right() > erase.x);
        field.clear();
        assert!(field.is_empty() && !field.delete(false));
    }

    #[test]
    fn a_note_keeps_its_lines_but_shows_only_its_end() {
        let mut note = Note::default();
        assert!(note.is_empty());
        assert!(note.insert("\r\n  milk\r\n\tbread \u{1b}and\nbutter"));
        assert_eq!(note.text(), "milk\n\tbread and\nbutter");
        assert_eq!(note.shown(), "milk  bread and butter");
        assert!(note.delete(true) && note.insert("more"));
        assert!(note.insert(&"x".repeat(200)));
        assert_eq!(note.shown(), "x".repeat(90));
        assert!(note.delete(true) && !note.is_empty());
        let mut note = Note::default();
        note.insert("a ");
        note.delete(true);
        assert!(note.is_empty());
        assert!(note.insert(&"\u{1F600}".repeat(LONGEST_NOTE + 5)));
        assert_eq!(note.text().len(), LONGEST_CLIP);
        assert!(!note.insert("one more"), "it is full");
    }
}
