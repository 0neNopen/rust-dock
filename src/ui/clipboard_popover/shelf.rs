//! Emoji, kaomoji or symbols in rows, with a field that searches them and the names of
//! their sections.

use std::ops::Range;

use super::{Choice, Item};
use crate::core::events::Key;
use crate::core::geometry::RectF;
use crate::core::input_catalog::{self as catalog, Catalog};
use crate::core::text_field;
use crate::ui::compositor::{Rim, TextAlign, TextStyle};
use crate::ui::emoji::Stamps;
use crate::ui::icons_vec::Symbol;
use crate::ui::list::{List, Note, Pointer, Row, Rows};
use crate::ui::painter::{faded, Painter};
use crate::ui::theme;

/// More characters than any word has that finds something.
const MAX_QUERY: usize = 48;
const TITLE_ROW: f32 = 26.0;
/// How much is left of a name that is no section now, because all of them are searched.
const UNUSED: f32 = 0.45;

/// How the items of a catalog are shown.
struct Look {
    columns: usize,
    row: f32,
    style: TextStyle,
}

const fn look(catalog: Catalog) -> Look {
    let (columns, row, style) = match catalog {
        Catalog::Emoji => (8, 44.0, TextStyle::Emoji),
        Catalog::Kaomoji => (2, 40.0, TextStyle::Kaomoji),
        Catalog::Symbols => (8, 42.0, TextStyle::Sign),
    };
    Look {
        columns,
        row,
        style,
    }
}

/// What a row of the list has.
#[derive(Debug, Clone, PartialEq)]
enum Line {
    Title(&'static str),
    /// Which of the cells.
    Cells(Range<usize>),
}

struct TitleRow(&'static str);

impl Row<Item> for TitleRow {
    fn height(&self, _: f32) -> f32 {
        TITLE_ROW
    }

    fn parts(&self, _: &RectF, _: f32) -> Vec<(Item, RectF)> {
        Vec::new()
    }

    fn draw(&self, painter: &mut Painter, row: &RectF, _: &Pointer<Item>) {
        let inset = 10.0 * painter.s;
        let text = RectF::new(row.x + inset, row.y, row.w - 2.0 * inset, row.h);
        painter.caption(self.0, &text, TextAlign::Leading);
    }
}

struct CellRow<'a> {
    cells: &'a [catalog::Item],
    first: usize,
    look: Look,
    chosen: Option<usize>,
    /// Where the pictures of the emoji come from.
    stamps: &'a Stamps,
}

impl CellRow<'_> {
    fn cell(&self, row: &RectF, index: usize) -> RectF {
        let width = row.w / self.look.columns as f32;
        RectF::new(row.x + index as f32 * width, row.y, width, row.h)
    }
}

impl Row<Item> for CellRow<'_> {
    fn height(&self, _: f32) -> f32 {
        self.look.row
    }

    fn parts(&self, row: &RectF, _: f32) -> Vec<(Item, RectF)> {
        let cells = 0..self.cells.len();
        cells
            .map(|index| (Item::Cell(self.first + index), self.cell(row, index)))
            .collect()
    }

    fn draw(&self, painter: &mut Painter, row: &RectF, pointer: &Pointer<Item>) {
        const RADIUS: f32 = 12.0;
        let (s, ink) = (painter.s, painter.ink);
        for (index, text) in self.cells.iter().enumerate() {
            let cell = self.cell(row, index);
            let number = self.first + index;
            if self.chosen == Some(number) {
                let is_pressed = pointer.on(Item::Cell(number)) == Some(true);
                let field = painter.canvas.on_pixels(&cell.inset(1.0 * s, 1.0 * s));
                painter.highlight(&field, RADIUS * s, is_pressed);
            }
            let (style, align) = (self.look.style, TextAlign::Center);
            if style == TextStyle::Emoji {
                self.stamps.draw(painter.canvas, text, &cell);
            } else {
                painter.canvas.text(text, &cell, style, align, ink.primary);
            }
        }
    }
}

fn rows<'a>(
    catalog: Catalog,
    lines: &[Line],
    cells: &'a [catalog::Item],
    chosen: Option<usize>,
    stamps: &'a Stamps,
) -> Rows<'a, Item> {
    if lines.is_empty() {
        let title = match catalog {
            Catalog::Emoji => "No emoji found",
            Catalog::Kaomoji => "No kaomoji found",
            Catalog::Symbols => "No symbol found",
        };
        return vec![Box::new(Note {
            detail: Some("Try another word, in English or in Indonesian."),
            ..Note::new(Symbol::Search, title)
        })];
    }
    let row = |line: &Line| -> Box<dyn Row<Item> + 'a> {
        match line {
            Line::Title(name) => Box::new(TitleRow(name)),
            Line::Cells(range) => Box::new(CellRow {
                cells: &cells[range.clone()],
                first: range.start,
                look: look(catalog),
                chosen,
                stamps,
            }),
        }
    };
    lines.iter().map(row).collect()
}

/// The places of a shelf, in window DIPs.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Places {
    pub scale: f32,
    /// What is typed into.
    pub field: RectF,
    /// The names of the sections, in one line.
    pub names: RectF,
    pub list: RectF,
}

/// What a key has done.
#[derive(Debug, PartialEq)]
pub enum Reply {
    Nothing,
    Choose(Choice),
    /// The user wants to type.
    Search,
}

pub struct Shelf {
    catalog: Catalog,
    places: Places,
    list: List<Item>,
    /// All that is in the list, in this order.
    cells: Vec<catalog::Item>,
    lines: Vec<Line>,
    /// The sections: their names, where these are, and the row where each one begins.
    names: Vec<(&'static str, RectF, usize)>,
    /// The section that is in sight, or that the user has asked for.
    section: usize,
    query: String,
    /// What Enter chooses. The pointer and the arrow keys share it. Without one, the
    /// arrow keys go through the sections.
    chosen: Option<usize>,
}

impl Shelf {
    /// `recent` was chosen before. `measure` tells how wide a caption is.
    pub fn new(
        catalog: Catalog,
        places: Places,
        recent: &[catalog::Item],
        measure: impl FnMut(&str) -> f32,
    ) -> Self {
        let mut shelf = Self {
            catalog,
            places,
            list: List::new(places.list, places.scale),
            cells: Vec::new(),
            lines: Vec::new(),
            names: Vec::new(),
            section: 0,
            query: String::new(),
            chosen: None,
        };
        shelf.sort(recent, measure);
        shelf
    }

    /// Lists all sections, one below the other. The name of the first one already stands
    /// above the list.
    fn sort(&mut self, recent: &[catalog::Item], mut measure: impl FnMut(&str) -> f32) {
        let recent = (!recent.is_empty()).then(|| ("Recent", recent.to_vec()));
        let sections = recent.into_iter().chain(self.catalog.sections());
        for (name, items) in sections {
            self.names.push((name, RectF::default(), self.lines.len()));
            if !self.lines.is_empty() {
                self.lines.push(Line::Title(name));
            }
            self.add(&items);
        }
        // Each name gets the same share of what is left of the line.
        let line = self.places.names;
        let widths: Vec<f32> = self
            .names
            .iter()
            .map(|(name, ..)| measure(name) * self.places.scale)
            .collect();
        let used: f32 = widths.iter().sum();
        let share = (line.w - used) / self.names.len().max(1) as f32;
        let mut x = line.x;
        for ((_, area, _), width) in self.names.iter_mut().zip(widths) {
            *area = RectF::new(x, line.y, width + share, line.h);
            x = area.right();
        }
        self.refill();
    }

    /// Puts more items below the others, in rows.
    fn add(&mut self, items: &[catalog::Item]) {
        let columns = look(self.catalog).columns;
        let (first, last) = (self.cells.len(), self.cells.len() + items.len());
        self.cells.extend(items);
        let starts = (first..last).step_by(columns);
        self.lines
            .extend(starts.map(|start| Line::Cells(start..(start + columns).min(last))));
    }

    fn refill(&mut self) {
        self.chosen = (!self.cells.is_empty()).then_some(0);
        // Their places have nothing to do with the pictures.
        let (chosen, stamps) = (self.chosen, Stamps::default());
        let rows = rows(self.catalog, &self.lines, &self.cells, chosen, &stamps);
        self.list.restart(&rows);
    }

    /// The emoji that can be seen, and those that will be seen next. Nothing on the other
    /// shelves, which are only text.
    pub fn pictures(&self) -> (Vec<catalog::Item>, Vec<catalog::Item>) {
        if self.catalog != Catalog::Emoji {
            return Default::default();
        }
        let [then, now, soon] = self.list.rows_in_sight();
        let cells = |rows: Range<usize>| {
            let lines = self.lines.get(rows).unwrap_or_default();
            lines.iter().flat_map(|line| match line {
                Line::Cells(range) => &self.cells[range.clone()],
                Line::Title(_) => &[],
            })
        };
        let in_sight = cells(then).chain(cells(now)).copied().collect();
        (in_sight, cells(soon).copied().collect())
    }

    pub fn is_searching(&self) -> bool {
        !self.query.is_empty()
    }

    /// Shows what fits to the typed text.
    fn search(&mut self) {
        self.cells.clear();
        self.lines.clear();
        let found = self.catalog.search(&self.query);
        self.add(&found);
        self.refill();
    }

    /// Returns whether something looks different.
    pub fn insert(&mut self, text: &str) -> bool {
        let is_new = text_field::insert(&mut self.query, text, MAX_QUERY);
        if is_new {
            self.search();
        }
        is_new
    }

    /// Returns whether something looks different, and whether nothing is searched any
    /// more. The caller makes a new shelf then.
    pub fn delete(&mut self, whole_word: bool) -> (bool, bool) {
        let is_new = text_field::delete(&mut self.query, whole_word);
        if is_new && self.is_searching() {
            self.search();
        }
        (is_new, is_new && !self.is_searching())
    }

    pub fn list(&mut self) -> &mut List<Item> {
        &mut self.list
    }

    pub fn is_moving(&self) -> bool {
        self.list.is_moving()
    }

    /// The button that empties the field.
    fn erase(&self) -> RectF {
        const SIDE: f32 = 22.0;
        let (field, side) = (self.places.field, SIDE * self.places.scale);
        let gap = (field.h - side) / 2.0;
        RectF::new(field.right() - gap - side, field.y + gap, side, side)
    }

    pub fn hit_test(&self, x: f32, y: f32) -> Option<Item> {
        if self.is_searching() && self.erase().contains(x, y) {
            return Some(Item::Erase);
        }
        if self.places.field.contains(x, y) {
            return Some(Item::Search);
        }
        let mut names = self.names.iter();
        let name = names.position(|(_, area, _)| area.contains(x, y));
        let name = name.map(Item::Section);
        name.or_else(|| self.list.hit_test(x, y))
    }

    /// The pointer is on a cell. Returns whether something looks different.
    pub fn choose(&mut self, cell: usize) -> bool {
        self.chosen.replace(cell) != Some(cell)
    }

    pub fn choice(&self, cell: usize) -> Option<Choice> {
        let item = self.cells.get(cell)?;
        Some(Choice::Insert(self.catalog, item))
    }

    pub fn show_section(&mut self, section: usize) {
        if let Some((.., line)) = self.names.get(section) {
            self.section = section;
            self.list.show_first(*line);
        }
    }

    pub fn wheel(&mut self, notches: f32) -> bool {
        let is_new = self.list.wheel(notches);
        if is_new && !self.is_searching() {
            self.section = self.section_of(self.list.first_row());
        }
        is_new
    }

    /// The section that a row of the list belongs to.
    fn section_of(&self, line: usize) -> usize {
        let after = self.names.partition_point(|(.., first)| *first <= line);
        after.saturating_sub(1)
    }

    /// The row with a cell.
    fn line_of(&self, cell: usize) -> Option<usize> {
        let has_it = |line: &Line| matches!(line, Line::Cells(range) if range.contains(&cell));
        self.lines.iter().position(has_it)
    }

    /// The cell above or below another one, also in the next section.
    fn beside(&self, cell: usize, goes_down: bool) -> Option<usize> {
        let line = self.line_of(cell)?;
        let range = |line: &Line| match line {
            Line::Cells(range) => Some(range.clone()),
            Line::Title(_) => None,
        };
        let here = range(&self.lines[line])?;
        let next = if goes_down {
            self.lines[line + 1..].iter().find_map(range)
        } else {
            self.lines[..line].iter().rev().find_map(range)
        }?;
        Some((next.start + cell - here.start).min(next.end - 1))
    }

    fn step_to(&mut self, cell: usize) {
        self.chosen = Some(cell);
        self.list.reveal(Item::Cell(cell));
        if let Some(line) = self.line_of(cell).filter(|_| !self.is_searching()) {
            self.section = self.section_of(line);
            // With its name, if it is the first row of a section.
            if self
                .lines
                .get(line.wrapping_sub(1))
                .is_some_and(|line| matches!(line, Line::Title(_)))
            {
                self.list.reveal_row(line - 1);
            }
        }
    }

    pub fn key(&mut self, key: Key) -> Reply {
        let Some(cell) = self.chosen else {
            return self.section_key(key);
        };
        let next = match key {
            Key::Enter => return self.choice(cell).map_or(Reply::Nothing, Reply::Choose),
            Key::Left => cell.checked_sub(1),
            Key::Right => Some(cell + 1).filter(|next| *next < self.cells.len()),
            Key::Down => self.beside(cell, true),
            Key::Up => {
                let above = self.beside(cell, false);
                if above.is_none() && !self.is_searching() {
                    self.chosen = None; // The names of the sections are next.
                }
                above
            }
            _ => None,
        };
        if let Some(next) = next {
            self.step_to(next);
        }
        Reply::Nothing
    }

    /// The same while the keys go through the sections.
    fn section_key(&mut self, key: Key) -> Reply {
        match key {
            Key::Up => return Reply::Search,
            Key::Left => self.show_section(self.section.saturating_sub(1)),
            Key::Right => self.show_section(self.section + 1),
            Key::Down | Key::Enter => {
                let line = self.names.get(self.section).map_or(0, |(.., line)| *line);
                self.chosen = self.lines[line..].iter().find_map(|line| match line {
                    Line::Cells(range) => Some(range.start),
                    Line::Title(_) => None,
                });
            }
            _ => {}
        }
        Reply::Nothing
    }

    pub fn draw(
        &self,
        painter: &mut Painter,
        pointer: &Pointer<Item>,
        has_focus: bool,
        stamps: &Stamps,
    ) {
        let rows = rows(self.catalog, &self.lines, &self.cells, self.chosen, stamps);
        self.list.draw(painter, &rows, pointer);
        self.draw_names(painter, pointer);
        self.draw_field(painter, pointer, has_focus);
    }

    fn draw_names(&self, painter: &mut Painter, pointer: &Pointer<Item>) {
        let ink = painter.ink;
        let share = if self.is_searching() { UNUSED } else { 1.0 };
        for (index, (name, area, _)) in self.names.iter().enumerate() {
            let pill = painter.canvas.on_pixels(area);
            let radius = pill.h / 2.0;
            let is_current = index == self.section && !self.is_searching();
            let on = pointer.on(Item::Section(index));
            if is_current {
                painter.canvas.recess(&pill, radius);
            }
            // The keys are here as well.
            if on.is_some() || is_current && self.chosen.is_none() {
                painter.highlight(&pill, radius, on == Some(true));
            }
            let color = if is_current { ink.primary } else { ink.quiet };
            let (style, align) = (TextStyle::Caption, TextAlign::Center);
            painter
                .canvas
                .text(name, area, style, align, faded(color, share));
        }
    }

    fn draw_field(&self, painter: &mut Painter, pointer: &Pointer<Item>, has_focus: bool) {
        const CROSS: f32 = 8.0;
        let (s, ink) = (painter.s, painter.ink);
        let field = painter.canvas.on_pixels(&self.places.field);
        let radius = field.h / 2.0;
        painter.canvas.fill(&field, radius, ink.film);
        painter.canvas.rim(&field, radius, Rim::Control);
        if !has_focus && pointer.on(Item::Search).is_some() {
            painter.canvas.fill(&field, radius, theme::CARD_HIGHLIGHT);
        }
        let symbol = painter.square(field.x + 17.0 * s, field.center_y(), 15.0);
        painter.canvas.symbol(Symbol::Search, &symbol, ink.primary);

        let erase = self.erase();
        let left = field.x + 32.0 * s;
        let room = RectF::new(left, field.y, erase.x - 4.0 * s - left, field.h);
        let hint = match self.catalog {
            Catalog::Emoji => "Search emoji",
            Catalog::Kaomoji => "Search kaomoji",
            Catalog::Symbols => "Search symbols",
        };
        let caret = has_focus.then_some(16.0);
        painter.input(&self.query, hint, &room, TextStyle::Label, caret);
        if self.is_searching() {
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
}

#[cfg(test)]
mod tests {
    use super::super::history::tests::wide;
    use super::super::INSET;
    use super::*;
    use crate::platform::{live_test_lock, OleGuard};
    use crate::ui::compositor::Renderer;

    fn places() -> Places {
        Places {
            scale: 1.0,
            field: RectF::new(10.0, 50.0, 360.0, 32.0),
            names: RectF::new(INSET, 88.0, 368.0, 24.0),
            list: RectF::new(INSET, 116.0, 368.0, 322.0),
        }
    }

    fn shelf(catalog: Catalog) -> Shelf {
        Shelf::new(catalog, places(), &[], wide)
    }

    fn settle(shelf: &mut Shelf) {
        for _ in 0..400 {
            shelf.list.tick(1.0 / 60.0);
        }
        assert!(!shelf.is_moving());
    }

    /// The name of the current section.
    fn current(shelf: &Shelf) -> &'static str {
        shelf.names[shelf.section].0
    }

    #[test]
    fn every_section_begins_with_its_name_and_a_new_row() {
        for catalog in Catalog::ALL {
            let shelf = shelf(catalog);
            let (sections, columns) = (catalog.sections(), look(catalog).columns);
            assert_eq!(shelf.names.len(), sections.len());
            let mut cells = 0;
            for ((name, items), (known, _, line)) in sections.iter().zip(&shelf.names) {
                assert_eq!(name, known);
                // The name of the first one is not there twice.
                let has_title = *line > 0;
                assert_eq!(shelf.lines[*line] == Line::Title(known), has_title);
                assert_eq!(shelf.line_of(cells), Some(line + usize::from(has_title)));
                cells += items.len();
            }
            assert_eq!(cells, shelf.cells.len());
            for line in &shelf.lines {
                if let Line::Cells(range) = line {
                    assert!((1..=columns).contains(&range.len()));
                }
            }
        }
    }

    #[test]
    fn what_was_chosen_before_comes_first() {
        let shelf = Shelf::new(Catalog::Emoji, places(), &["🔥", "👍"], wide);
        assert_eq!(current(&shelf), "Recent");
        assert_eq!(shelf.cells[..3], ["🔥", "👍", "😀"]);
        assert_eq!(shelf.choice(1), Some(Choice::Insert(Catalog::Emoji, "👍")));
        assert_eq!(shelf.line_of(1), Some(0));
        assert_eq!(shelf.line_of(2), Some(2), "below its own name");
    }

    #[test]
    fn the_names_share_one_line() {
        for catalog in Catalog::ALL {
            let shelf = Shelf::new(catalog, places(), &["x"], wide);
            let areas: Vec<_> = shelf.names.iter().map(|(_, area, _)| *area).collect();
            assert_eq!(areas[0].x, places().names.x);
            assert!((areas[areas.len() - 1].right() - places().names.right()).abs() < 0.1);
            for (index, area) in areas.iter().enumerate() {
                let on = shelf.hit_test(area.center_x(), area.center_y());
                assert_eq!(on, Some(Item::Section(index)));
            }
        }
    }

    #[test]
    fn the_keys_go_through_the_rows_and_across_the_sections() {
        let mut shelf = shelf(Catalog::Symbols);
        let arrows = Catalog::Symbols.sections()[0].1.len();
        assert_eq!((arrows, arrows % 8), (24, 0), "three full rows");
        let mut go = |key: Key, expected: usize| {
            assert_eq!(shelf.key(key), Reply::Nothing);
            assert_eq!(shelf.chosen, Some(expected), "{key:?}");
        };
        go(Key::Left, 0);
        go(Key::Right, 1);
        go(Key::Down, 9);
        go(Key::Down, 17);
        go(Key::Down, 25); // the first row of the next section
        go(Key::Up, 17);
        go(Key::Right, 18);
        assert_eq!(current(&shelf), "Arrows");
        shelf.key(Key::Down);
        assert_eq!(current(&shelf), "Math");
        let last = shelf.cells.len() - 1;
        for _ in 0..99 {
            shelf.key(Key::Down);
        }
        // The last row is not full, so it ends before that column.
        assert!(shelf.chosen.unwrap() > last - 8);
        for _ in 0..9 {
            shelf.key(Key::Right);
        }
        assert_eq!(shelf.chosen, Some(last));
        assert_eq!(current(&shelf), "Shapes");
        settle(&mut shelf);
        let area = shelf.list.area(Item::Cell(last)).unwrap();
        assert!(
            area.bottom() <= places().list.bottom() + 0.5,
            "it can be seen"
        );
        let expected = Choice::Insert(Catalog::Symbols, shelf.cells[last]);
        assert_eq!(shelf.key(Key::Enter), Reply::Choose(expected));
    }

    #[test]
    fn above_the_first_row_are_the_sections_and_then_the_field() {
        let mut shelf = shelf(Catalog::Emoji);
        shelf.key(Key::Up);
        assert_eq!(shelf.chosen, None);
        shelf.key(Key::Left);
        assert_eq!(current(&shelf), "Smileys");
        shelf.key(Key::Right);
        shelf.key(Key::Right);
        assert_eq!(current(&shelf), "Nature");
        settle(&mut shelf);
        let title = shelf.names[2].2;
        assert_eq!(shelf.list.first_row(), title);
        shelf.key(Key::Down);
        assert_eq!(shelf.cells[shelf.chosen.unwrap()], "🐶");
        shelf.chosen = None;
        assert_eq!(shelf.key(Key::Up), Reply::Search);
        for _ in 0..9 {
            shelf.key(Key::Right);
        }
        assert_eq!(current(&shelf), "Symbols", "it is the last one");
    }

    #[test]
    fn the_wheel_changes_the_section_as_well() {
        let mut shelf = shelf(Catalog::Kaomoji);
        assert_eq!(current(&shelf), "Happy");
        let happy = 9.0 * 40.0;
        while shelf.list.scrolled() < happy {
            assert!(shelf.wheel(-1.0));
            settle(&mut shelf);
        }
        assert_eq!(current(&shelf), "Love");
        // A short section at the end cannot be the first one in sight, but it was asked for.
        shelf.show_section(shelf.names.len() - 1);
        settle(&mut shelf);
        assert_eq!(current(&shelf), "Actions");
        assert!(shelf
            .list
            .area(Item::Cell(shelf.cells.len() - 22))
            .is_some());
    }

    #[test]
    fn the_emoji_in_sight_come_before_those_that_follow() {
        assert_eq!(shelf(Catalog::Symbols).pictures(), Default::default());
        let mut shelf = shelf(Catalog::Emoji);
        // The last row can only be seen in part.
        let count = (places().list.h / 44.0).ceil() as usize * 8;
        let (in_sight, soon) = shelf.pictures();
        assert_eq!(in_sight[..count], shelf.cells[..count]);
        assert_eq!(in_sight[count..], shelf.cells[..count], "it does not move");
        assert_eq!(soon[0], shelf.cells[count - 8], "it is there already");
        assert!(soon.len() >= count);
        // On its way to another section, that one is more important.
        shelf.show_section(3);
        let (in_sight, _) = shelf.pictures();
        let food = Catalog::Emoji.sections()[3].1.clone();
        assert_eq!(in_sight[..8], food[..8]);
        assert!(in_sight.contains(&"😀"));
        settle(&mut shelf);
        assert!(!shelf.pictures().0.contains(&"😀"));
    }

    #[test]
    fn typed_words_leave_only_what_fits() {
        let mut shelf = shelf(Catalog::Emoji);
        shelf.show_section(3);
        settle(&mut shelf);
        for letter in ["a", "p", "i"] {
            assert!(shelf.insert(letter));
        }
        assert_eq!(shelf.cells[0], "🔥");
        assert_eq!(shelf.chosen, Some(0), "Enter takes the best one");
        assert_eq!(shelf.list.scrolled(), 0.0);
        assert!(shelf
            .lines
            .iter()
            .all(|line| matches!(line, Line::Cells(_))));
        // The names are not in the way of the keys now.
        shelf.key(Key::Up);
        assert_eq!(shelf.chosen, Some(0));
        assert!(shelf.insert("xyz"));
        assert!(shelf.cells.is_empty() && shelf.chosen.is_none());
        let stamps = Stamps::default();
        let shown = rows(shelf.catalog, &shelf.lines, &shelf.cells, None, &stamps).len();
        assert_eq!(shown, 1, "a note");
        assert_eq!(shelf.pictures(), Default::default());
        assert_eq!(shelf.delete(true), (true, true), "all sections are back");
        assert_eq!(shelf.delete(true), (false, false));
    }

    #[test]
    fn only_a_field_with_text_can_be_emptied() {
        let mut shelf = shelf(Catalog::Symbols);
        let erase = shelf.erase();
        let on_it = |shelf: &Shelf| shelf.hit_test(erase.center_x(), erase.center_y());
        assert_eq!(on_it(&shelf), Some(Item::Search));
        shelf.insert("a");
        assert_eq!(on_it(&shelf), Some(Item::Erase));
        assert_eq!(shelf.hit_test(60.0, 66.0), Some(Item::Search));
        assert_eq!(places().field.union(erase), places().field);
    }

    /// Windows shows a sequence that it does not know as several pictures side by side, and
    /// a character without a picture as an empty box.
    #[test]
    fn windows_has_one_picture_for_every_emoji_and_every_face_fits() {
        let _live = live_test_lock();
        let _ole = OleGuard::new().unwrap();
        let mut renderer = Renderer::new().unwrap();
        let one = renderer.measure("😀", TextStyle::Emoji);
        let missing = renderer.measure("\u{10FFFD}", TextStyle::Emoji);
        assert_ne!(one, missing);
        for (_, items) in Catalog::Emoji.sections() {
            for item in items {
                let width = renderer.measure(item, TextStyle::Emoji);
                assert_eq!(width, one, "{item}");
            }
        }
        for catalog in [Catalog::Kaomoji, Catalog::Symbols] {
            let Look { columns, style, .. } = look(catalog);
            let room = 368.0 / columns as f32 - 8.0;
            for (_, items) in catalog.sections() {
                for item in items {
                    let width = renderer.measure(item, style);
                    assert!(width <= room, "{item}: {width} of {room}");
                }
            }
        }
    }

    #[test]
    fn the_names_of_all_sections_fit_into_their_line() {
        let _live = live_test_lock();
        let _ole = OleGuard::new().unwrap();
        let mut renderer = Renderer::new().unwrap();
        for catalog in Catalog::ALL {
            let mut measure = |text: &str| renderer.measure(text, TextStyle::Caption);
            let shelf = Shelf::new(catalog, places(), &["x"], &mut measure);
            for (name, area, _) in &shelf.names {
                let around = (area.w - measure(name)) / 2.0;
                assert!(around >= 6.0, "{name}: {around}");
            }
        }
    }
}
