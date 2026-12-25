//! What was copied last, from the newest on, and what the user has pinned: texts, notes and
//! pictures.
//!
//! All of it belongs to `core::clipboard_state`. This only shows it.

use std::cell::OnceCell;
use std::time::SystemTime;

use super::field::SearchField;
use super::{clip_of, thumbnail_room, Choice, Item, Reply, INSET, TEXT_INSET};
use crate::core::clipboard_state::{
    age, Clip, ClipId, ClipImage, ClipKind, ClipboardState, PrivateText,
};
use crate::core::dib::thumbnail_size;
use crate::core::events::Key;
use crate::core::geometry::RectF;
use crate::ui::compositor::{Photo, Rim, TextAlign, TextStyle};
use crate::ui::icons_vec::Symbol;
use crate::ui::list::{List, Note, Pointer, Row, Rows};
use crate::ui::painter::{faded, Painter};
use crate::ui::theme;

const ROW_RADIUS: f32 = theme::PANE_RADIUS - INSET;
const TEXT_ROW: f32 = 50.0;
const LINE_HEIGHT: f32 = 17.0;
/// The largest size of a picture in the list, and the space around it.
pub const THUMBNAIL: (f32, f32) = (150.0, 54.0);
const PICTURE_PAD: f32 = 8.0;
const PICTURE_RADIUS: f32 = 8.0;
/// The age of a text, or the three buttons that take its place.
const ROW_END: f32 = 98.0;
const TOOL: f32 = 26.0;
/// How high the list is if it has nothing but a few words to say.
const EMPTY: f32 = 128.0;
/// A row below the pointer that is not chosen has only this much of a mark.
const POINTED: f32 = 0.5;

/// The buttons at the end of a row: one to copy it, one to pin it, and one to delete it.
fn tools(row: &RectF, s: f32) -> [RectF; 3] {
    const STEP: f32 = TOOL + 2.0;
    [2.0, 1.0, 0.0].map(|place| {
        let (side, y) = (TOOL * s, row.center_y() - TOOL * s / 2.0);
        let right = row.right() - (9.0 + place * STEP) * s;
        RectF::new(right - side, y, side, side)
    })
}

/// What is shown of a text: two of its lines, or a single long one in two parts.
fn wrapped(
    lines: Vec<PrivateText>,
    room: f32,
    mut measure: impl FnMut(&str) -> f32,
) -> Vec<PrivateText> {
    let [line] = &lines[..] else {
        return lines;
    };
    let line = line.as_str();
    if measure(line) <= room {
        return lines;
    }
    // Where the first part can end: behind every letter, but not without one.
    let ends: Vec<usize> = line.char_indices().map(|(at, _)| at).skip(1).collect();
    let fitting = ends.partition_point(|end| measure(&line[..*end]) <= room);
    let Some(end) = ends.get(fitting.saturating_sub(1)).copied() else {
        return lines;
    };
    // A long word goes on in the next line, instead of leaving most of this one empty. An
    // address or a path ends behind one of its parts, if there is one near the end.
    let space = line[..end].rfind(' ').filter(|space| *space > end / 3);
    let part = line[..end].rfind(['/', '\\', '-', '_', '?', '&', '=']);
    let part = part.map(|at| at + 1).filter(|part| *part > end * 2 / 3);
    let end = match space.or(part) {
        Some(earlier) if !line[end..].starts_with(' ') => earlier,
        _ => end,
    };
    let (first, second) = line.split_at(end);
    [first, second.trim_start()]
        .map(|part| PrivateText::new(part.to_owned()))
        .into()
}

/// What the list knows of a clip, until the popover closes.
struct Line {
    id: ClipId,
    /// The lines of a text, as soon as they were seen.
    preview: OnceCell<Vec<PrivateText>>,
    /// The picture on the GPU, as soon as it was seen. `None` in it if that failed.
    photo: OnceCell<Option<Photo>>,
}

impl Line {
    fn new(id: ClipId) -> Self {
        Self {
            id,
            preview: OnceCell::new(),
            photo: OnceCell::new(),
        }
    }
}

struct ClipRow<'a> {
    clip: &'a Clip,
    line: &'a Line,
    now: SystemTime,
    is_chosen: bool,
}

impl Row<Item> for ClipRow<'_> {
    fn height(&self, _: f32) -> f32 {
        match self.clip.content {
            ClipKind::Text(_) => TEXT_ROW,
            ClipKind::Image(_) => THUMBNAIL.1 + 2.0 * PICTURE_PAD,
        }
    }

    fn parts(&self, row: &RectF, s: f32) -> Vec<(Item, RectF)> {
        let ([copy, pin, delete], id) = (tools(row, s), self.clip.id);
        vec![
            (Item::Do(Choice::Copy(id)), copy),
            (Item::Do(Choice::TogglePin(id)), pin),
            (Item::Do(Choice::Delete(id)), delete),
            (Item::Row(id), *row),
        ]
    }

    fn draw(&self, painter: &mut Painter, row: &RectF, pointer: &Pointer<Item>) {
        let (s, id) = (painter.s, self.clip.id);
        let is_pointed = pointer.active.and_then(|(item, _)| clip_of(item)) == Some(id);
        let (area, radius) = (painter.canvas.on_pixels(row), ROW_RADIUS * s);
        if self.is_chosen {
            let is_pressed = pointer.on(Item::Row(id)) == Some(true);
            painter.highlight(&area, radius, is_pressed);
        } else if is_pointed {
            let mark = faded(theme::CARD_HIGHLIGHT, POINTED);
            painter.canvas.fill(&area, radius, mark);
        }
        match &self.clip.content {
            ClipKind::Text(_) => self.draw_text(painter, row),
            ClipKind::Image(image) => self.draw_picture(painter, row, image),
        }
        if self.is_chosen || is_pointed {
            self.draw_tools(painter, row, pointer);
        } else {
            self.draw_age(painter, row);
        }
    }
}

impl ClipRow<'_> {
    fn draw_text(&self, painter: &mut Painter, row: &RectF) {
        let (s, ink) = (painter.s, painter.ink);
        let height = LINE_HEIGHT * s;
        let left = row.x + TEXT_INSET * s;
        let width = row.w - (TEXT_INSET + ROW_END) * s;
        let preview = self.line.preview.get_or_init(|| {
            let measure = |text: &str| painter.canvas.text_width(text, TextStyle::Label);
            wrapped(self.clip.lines(), width, measure)
        });
        let mut y = row.center_y() - preview.len() as f32 * height / 2.0;
        for line in preview {
            let rect = RectF::new(left, y, width, height);
            painter.label(line.as_str(), &rect, TextAlign::Leading, ink.primary);
            y += height;
        }
    }

    /// The picture itself, with its size beside it.
    fn draw_picture(&self, painter: &mut Painter, row: &RectF, image: &ClipImage) {
        const GAP: f32 = 12.0;
        let (s, ink) = (painter.s, painter.ink);
        // One of the last time may still be on its way from its file.
        let photo = image.thumbnail().and_then(|(size, pixels)| {
            let photo = &self.line.photo;
            photo
                .get_or_init(|| painter.canvas.upload(size, pixels))
                .as_ref()
        });
        let dpi_scale = painter.canvas.dpi_scale();
        let size = match image.thumbnail() {
            Some((size, _)) => size,
            None => thumbnail_size(image.size, thumbnail_room(s * dpi_scale)),
        };
        let area = picture(row, size, s, dpi_scale);
        let area = painter.canvas.on_pixels(&area);
        let radius = (PICTURE_RADIUS * s).min(area.w.min(area.h) / 2.0);
        match photo {
            Some(photo) => painter.canvas.photo(photo, &area, radius),
            None => painter.canvas.recess(&area, radius),
        }
        // Many pictures are as bright or as dark as what is behind the glass.
        painter.canvas.rim(&area, radius, Rim::Control);

        let left = area.right() + GAP * s;
        let width = row.right() - ROW_END * s - left;
        let line = LINE_HEIGHT * s;
        let title = RectF::new(left, row.center_y() - line, width, line);
        painter.label("Picture", &title, TextAlign::Leading, ink.primary);
        let below = RectF::new(left, title.bottom(), width, line);
        let text = format!("{} \u{d7} {}", image.size.0, image.size.1);
        painter.caption(&text, &below, TextAlign::Leading);
    }

    fn draw_tools(&self, painter: &mut Painter, row: &RectF, pointer: &Pointer<Item>) {
        const CROSS: f32 = 8.5;
        let (id, s, ink) = (self.clip.id, painter.s, painter.ink);
        let [copy, pin, delete] = tools(row, s);
        for (tool, area) in [
            (Choice::Copy(id), &copy),
            (Choice::TogglePin(id), &pin),
            (Choice::Delete(id), &delete),
        ] {
            if let Some(is_pressed) = pointer.on(Item::Do(tool)) {
                painter.highlight_circle(area.center_x(), area.center_y(), TOOL, is_pressed);
            }
        }
        for (symbol, area) in [
            (Symbol::Copy, &copy),
            (Symbol::Pushpin(self.clip.is_pinned), &pin),
        ] {
            let square = painter.square(area.center_x(), area.center_y(), 17.0);
            painter.canvas.symbol(symbol, &square, ink.primary);
        }
        let inset = (delete.w - CROSS * s) / 2.0;
        let cross = delete.inset(inset, inset);
        painter.canvas.cross(&cross, 1.5 * s, ink.primary);
    }

    fn draw_age(&self, painter: &mut Painter, row: &RectF) {
        const PUSHPIN: f32 = 14.0;
        let (s, ink) = (painter.s, painter.ink);
        // The clock can also be set back.
        let since = self.now.duration_since(self.clip.copied);
        let text = age(since.unwrap_or_default());
        let width = painter.canvas.text_width(&text, TextStyle::Caption);
        let right = row.right() - TEXT_INSET * s;
        let area = RectF::new(right - width, row.y, width, row.h);
        painter.caption(&text, &area, TextAlign::Trailing);
        if self.clip.is_pinned {
            let x = area.x - (4.0 + PUSHPIN / 2.0) * s;
            let square = painter.square(x, row.center_y(), PUSHPIN);
            painter
                .canvas
                .symbol(Symbol::Pushpin(true), &square, ink.quiet);
        }
    }
}

/// Where a thumbnail of this size is in its row. One that was made for less than this
/// monitor stays small, instead of getting blurred.
fn picture(row: &RectF, size: (u32, u32), s: f32, dpi_scale: f32) -> RectF {
    let (w, h) = (size.0.max(1) as f32, size.1.max(1) as f32);
    let unit = (THUMBNAIL.0 * s / w)
        .min(THUMBNAIL.1 * s / h)
        .min(1.0 / dpi_scale);
    let (w, h) = (w * unit, h * unit);
    RectF::new(row.x + TEXT_INSET * s, row.center_y() - h / 2.0, w, h)
}

pub struct History {
    s: f32,
    view: RectF,
    list: List<Item>,
    field: SearchField,
    /// All clips, and the places of those that the search has found.
    lines: Vec<Line>,
    found: Vec<usize>,
    pins: usize,
    /// What Enter copies.
    chosen: Option<ClipId>,
    /// The user has chosen it with a click or a key. Until then, the pointer chooses
    /// whatever it is on.
    is_fixed: bool,
}

impl History {
    /// `field` is what is searched with.
    pub fn new(view: RectF, field: RectF, s: f32) -> Self {
        const HINT: &str = "Search clipboard & notes...";
        Self {
            s,
            view,
            list: List::new(view, s),
            field: SearchField::new(field, s, HINT),
            lines: Vec::new(),
            found: Vec::new(),
            pins: 0,
            chosen: None,
            is_fixed: false,
        }
    }

    /// Takes what is in the history now.
    pub fn fill(&mut self, clips: &ClipboardState) {
        // A clip that was deleted leaves its place to the next one.
        let place = self.place();
        let mut known = std::mem::take(&mut self.lines);
        let ids = clips.clips().iter().map(|clip| clip.id);
        let line = |id| match known.iter().position(|line| line.id == id) {
            Some(index) => known.swap_remove(index),
            None => Line::new(id),
        };
        self.lines = ids.map(line).collect();
        self.pins = clips.pins().count();
        self.look_up(clips);
        if self.place().is_none() {
            let next = place.and_then(|place| self.id_at(place));
            self.chosen = next.or(self.id_at(0));
            self.is_fixed = false;
        }
        self.lay_out(clips);
    }

    /// Finds the clips with the typed words in them.
    fn look_up(&mut self, clips: &ClipboardState) {
        let found = clips.find(self.field.text());
        let places = self.lines.iter().enumerate();
        // Both are in the same order.
        let mut found = found.into_iter().peekable();
        self.found = places
            .filter(|(_, line)| found.next_if(|clip| clip.id == line.id).is_some())
            .map(|(place, _)| place)
            .collect();
    }

    fn rows<'a>(&'a self, clips: &'a ClipboardState) -> Rows<'a, Item> {
        let now = SystemTime::now();
        let row = |place: &usize| -> Option<Box<dyn Row<Item> + 'a>> {
            let line = self.lines.get(*place)?;
            Some(Box::new(ClipRow {
                clip: clips.get(line.id)?,
                line,
                now,
                is_chosen: self.chosen == Some(line.id),
            }))
        };
        self.found.iter().filter_map(row).collect()
    }

    fn lay_out(&mut self, clips: &ClipboardState) {
        let mut list = std::mem::replace(&mut self.list, List::new(self.view, self.s));
        list.fill(&self.rows(clips));
        self.list = list;
    }

    /// The typed words are other ones now.
    fn search(&mut self, clips: &ClipboardState) {
        self.look_up(clips);
        self.chosen = self.id_at(0);
        self.is_fixed = false;
        self.list = List::new(self.view, self.s);
        self.lay_out(clips);
    }

    /// Returns whether something looks different, as `delete` does.
    pub fn insert(&mut self, text: &str, clips: &ClipboardState) -> bool {
        let is_new = self.field.insert(text);
        if is_new {
            self.search(clips);
        }
        is_new
    }

    pub fn delete(&mut self, whole_word: bool, clips: &ClipboardState) -> bool {
        let is_new = self.field.delete(whole_word);
        if is_new {
            self.search(clips);
        }
        is_new
    }

    /// Shows everything again.
    pub fn end_search(&mut self, clips: &ClipboardState) {
        if self.is_searching() {
            self.field.clear();
            self.search(clips);
        }
    }

    pub fn is_searching(&self) -> bool {
        !self.field.is_empty()
    }

    /// Whether there is nothing at all, also without a search.
    pub fn is_empty(&self) -> bool {
        self.lines.is_empty()
    }

    pub fn has_pins(&self) -> bool {
        self.pins > 0
    }

    pub fn has_only_pins(&self) -> bool {
        self.pins == self.lines.len()
    }

    /// How high the list has to be to show all of it at once.
    pub fn length(&self) -> f32 {
        if self.found.is_empty() {
            EMPTY * self.s
        } else {
            self.list.length()
        }
    }

    pub fn move_to(&mut self, view: RectF) {
        self.view = view;
        self.list.move_to(view);
    }

    pub fn list(&mut self) -> &mut List<Item> {
        &mut self.list
    }

    pub fn hit_test(&self, x: f32, y: f32) -> Option<Item> {
        let on_field = self.field.hit_test(x, y);
        on_field.or_else(|| self.list.hit_test(x, y))
    }

    pub fn is_moving(&self) -> bool {
        self.list.is_moving()
    }

    fn id_at(&self, place: usize) -> Option<ClipId> {
        let line = self.found.get(place)?;
        Some(self.lines[*line].id)
    }

    /// Where the chosen clip is in the list.
    fn place(&self) -> Option<usize> {
        let chosen = self.chosen?;
        let mut found = self.found.iter();
        found.position(|line| self.lines.get(*line).is_some_and(|line| line.id == chosen))
    }

    /// The pointer has come to a clip. Returns whether another one is chosen now.
    pub fn point_at(&mut self, id: ClipId) -> bool {
        !self.is_fixed && self.chosen.replace(id) != Some(id)
    }

    /// The user has clicked a clip.
    pub fn choose(&mut self, id: ClipId) {
        self.chosen = Some(id);
        self.is_fixed = true;
    }

    /// Chooses the clip that is on top now, and shows it.
    pub fn choose_first(&mut self) {
        if let Some(id) = self.id_at(0) {
            self.choose(id);
            self.list.show_first(0);
        }
    }

    /// Follows the arrow keys, or returns what the user has asked for.
    pub fn key(&mut self, key: Key) -> Reply {
        let place = self.place();
        let chosen = self.chosen.filter(|_| place.is_some());
        // Whoever searches may only want to correct a word.
        let can_delete = !self.is_searching() || self.is_fixed;
        let choice = chosen.and_then(|id| match key {
            Key::Enter | Key::Copy => Some(Choice::Copy(id)),
            Key::Delete if can_delete => Some(Choice::Delete(id)),
            _ => None,
        });
        if let Some(choice) = choice {
            return Reply::Choose(choice);
        }
        let next = match (key, place) {
            (Key::Up, None | Some(0)) => return Reply::Search,
            (Key::Up, Some(place)) => place - 1,
            (Key::Down, Some(place)) => (place + 1).min(self.found.len() - 1),
            _ => return Reply::Nothing,
        };
        if let Some(id) = self.id_at(next) {
            self.choose(id);
            self.list.reveal_row(next);
        }
        Reply::Nothing
    }

    pub fn draw(&self, painter: &mut Painter, pointer: &Pointer<Item>, clips: &ClipboardState) {
        if self.found.is_empty() {
            return self.message().draw(painter, &self.view, pointer);
        }
        self.list.draw(painter, &self.rows(clips), pointer);
    }

    pub fn draw_field(&self, painter: &mut Painter, pointer: &Pointer<Item>, has_focus: bool) {
        self.field.draw(painter, pointer, has_focus);
    }

    /// Why there is nothing to see.
    fn message(&self) -> Note<Item> {
        let (symbol, title, detail) = if self.is_searching() {
            let detail = "Try another word, or a part of it.";
            (Symbol::Search, "Nothing found", detail)
        } else {
            let detail = "What you copy is listed here. Save a note with +.";
            (Symbol::Clipboard, "Nothing copied yet", detail)
        };
        Note {
            detail: Some(detail),
            ..Note::new(symbol, title)
        }
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::core::dib::tests::picture as dib;
    use crate::platform::{live_test_lock, OleGuard};
    use crate::ui::compositor::Renderer;

    pub(in crate::ui::clipboard_popover) fn clips(count: usize) -> ClipboardState {
        let mut state = ClipboardState::default();
        for number in 0..count {
            state.copy(text(&format!("text {number}")), SystemTime::now());
        }
        state
    }

    fn text(text: &str) -> ClipKind {
        ClipKind::Text(PrivateText::new(text.to_owned()))
    }

    pub(in crate::ui::clipboard_popover) fn image(width: u32, height: u32) -> ClipKind {
        let bytes = dib(width, height, |x, y| x << 16 | y);
        ClipKind::Image(ClipImage::read(bytes, (180, 54)).unwrap())
    }

    /// Every letter is 7 DIPs wide.
    pub(in crate::ui::clipboard_popover) fn wide(text: &str) -> f32 {
        7.0 * text.chars().count() as f32
    }

    fn history(state: &ClipboardState) -> History {
        let field = RectF::new(10.0, 52.0, 322.0, 32.0);
        let mut history = History::new(RectF::new(6.0, 118.0, 368.0, 320.0), field, 1.0);
        history.fill(state);
        history
    }

    fn copy(id: ClipId) -> Reply {
        Reply::Choose(Choice::Copy(id))
    }

    fn delete(id: ClipId) -> Reply {
        Reply::Choose(Choice::Delete(id))
    }

    /// The clips that are shown, from top to bottom.
    fn shown(history: &History) -> Vec<ClipId> {
        let places = 0..history.found.len();
        places.filter_map(|place| history.id_at(place)).collect()
    }

    fn ids(state: &ClipboardState) -> Vec<ClipId> {
        state.clips().iter().map(|clip| clip.id).collect()
    }

    #[test]
    fn a_long_line_is_divided_between_two_words() {
        // 20 letters fit.
        let text = |line: &str| PrivateText::new(line.to_owned());
        let wrap = |line: &str| wrapped(vec![text(line)], 140.0, wide);
        assert_eq!(wrap("exactly twenty words"), ["exactly twenty words"]);
        assert_eq!(
            wrap("the first line and the second one"),
            ["the first line and", "the second one"]
        );
        assert_eq!(
            wrap("exactly twenty words and"),
            ["exactly twenty words", "and"]
        );
        // The rest is cut off when it is drawn.
        let long = "word ".repeat(30);
        let lines = wrap(long.trim());
        let [first, second] = &lines[..] else {
            panic!("two lines");
        };
        assert_eq!(first.as_str(), "word word word word");
        let second = second.as_str();
        assert!(second.starts_with("word word") && wide(second) > 140.0);
        // An address has no spaces, and a word before it is not alone on its line.
        assert_eq!(
            wrap("https://example.com/a/b/c"),
            ["https://example.com/", "a/b/c"]
        );
        assert_eq!(
            wrap("C:\\Folder\\Another one\\file.txt"),
            ["C:\\Folder\\Another", "one\\file.txt"]
        );
        assert_eq!(
            wrap("https://a.example/first/second"),
            ["https://a.example/", "first/second"]
        );
        assert_eq!(
            wrap("at https://example.com/a/b/c"),
            ["at https://example.c", "om/a/b/c"]
        );
        assert_eq!(wide(wrap(&"\u{65e5}".repeat(25))[0].as_str()), 140.0);
        // Two lines stay as they are.
        let two = ["one", "a second line that is too long"];
        assert_eq!(wrapped(two.map(text).into(), 140.0, wide), two);
        // Not even one letter fits: that does not take forever.
        assert_eq!(wrapped(vec![text("abc")], 1.0, wide), ["a", "bc"]);
    }

    #[test]
    fn a_row_ends_with_three_buttons_and_the_rest_of_it_only_chooses() {
        let mut state = clips(2);
        state.copy(image(800, 500), SystemTime::now());
        let history = history(&state);
        for (id, height) in ids(&state).into_iter().zip([70.0, 50.0, 50.0]) {
            let row = history.list.area(Item::Row(id)).unwrap();
            assert_eq!(row.h, height);
            let areas = tools(&row, 1.0);
            let [copy, pin, delete] = areas;
            for (part, area) in [
                (Choice::Copy(id), copy),
                (Choice::TogglePin(id), pin),
                (Choice::Delete(id), delete),
            ] {
                assert_eq!(row.union(area), row);
                let part = Some(Item::Do(part));
                assert_eq!(history.hit_test(area.center_x(), area.center_y()), part);
            }
            assert!(areas.windows(2).all(|pair| pair[0].right() < pair[1].x));
            assert!(copy.x >= row.right() - ROW_END, "beside the text");
            for x in [row.x + 20.0, row.center_x(), copy.x - 2.0] {
                assert_eq!(history.hit_test(x, row.center_y()), Some(Item::Row(id)));
            }
        }
    }

    #[test]
    fn a_picture_is_never_blurred_and_never_in_the_way_of_the_buttons() {
        let row = RectF::new(6.0, 100.0, 368.0, 70.0);
        for (size, s, dpi, (w, h)) in [
            ((150, 28), 1.0, 1.0, (150.0, 28.0)),
            ((86, 54), 1.0, 1.0, (86.0, 54.0)),
            ((16, 16), 1.0, 1.0, (16.0, 16.0)),
            // It has the pixels of this monitor.
            ((129, 81), 1.0, 1.5, (86.0, 54.0)),
            // The monitor was another one when it was copied.
            ((86, 54), 1.0, 2.0, (43.0, 27.0)),
            ((172, 108), 1.0, 1.0, (86.0, 54.0)),
        ] {
            let area = picture(&row, size, s, dpi);
            assert!(
                (area.w - w).abs() < 0.01 && (area.h - h).abs() < 0.01,
                "{area:?}"
            );
            assert_eq!(area.center_y(), row.center_y());
            assert_eq!(row.union(area), row);
            assert!(area.right() + 80.0 < row.right() - ROW_END, "its size fits");
        }
        // One that is still in its file has the same place already.
        for size in [(1920, 1200), (800, 100), (100, 800), (20, 20)] {
            let bytes = dib(size.0, size.1, |_, _| 0);
            let there = ClipImage::read(bytes, (150, 54)).unwrap();
            let coming = thumbnail_size(size, thumbnail_room(1.0));
            assert_eq!(there.thumbnail().unwrap().0, coming);
        }
    }

    #[test]
    fn the_keys_go_through_the_list_from_the_newest_text_on() {
        let state = clips(12);
        let ids = ids(&state);
        let mut history = history(&state);
        assert_eq!(history.key(Key::Enter), copy(ids[0]));
        assert_eq!(history.key(Key::Copy), copy(ids[0]), "the same with Ctrl+C");
        assert_eq!(history.key(Key::Up), Reply::Search, "above it is the field");
        assert_eq!(history.key(Key::Enter), copy(ids[0]), "it is the first");
        assert_eq!(history.key(Key::Down), Reply::Nothing);
        assert_eq!(history.key(Key::Enter), copy(ids[1]));
        assert_eq!(history.key(Key::Delete), delete(ids[1]));
        assert_eq!(history.key(Key::Up), Reply::Nothing);
        assert_eq!(history.key(Key::Enter), copy(ids[0]));
        for _ in 0..20 {
            history.key(Key::Down);
        }
        assert_eq!(history.key(Key::Enter), copy(ids[11]), "it is the last");
        for _ in 0..200 {
            history.list.tick(1.0 / 60.0);
        }
        let last = history.list.area(Item::Row(ids[11])).unwrap();
        assert!(
            last.bottom() <= history.view.bottom() + 0.5,
            "it can be seen"
        );
    }

    /// Until the first click, whoever only points at something gets it with Enter. After
    /// that, a pointer on its way to somewhere else changes nothing any more.
    #[test]
    fn a_click_chooses_a_clip_for_good() {
        let state = clips(6);
        let ids = ids(&state);
        let mut history = history(&state);
        assert!(history.point_at(ids[3]) && !history.point_at(ids[3]));
        assert_eq!(history.key(Key::Enter), copy(ids[3]));
        history.choose(ids[2]);
        assert!(!history.point_at(ids[5]));
        assert_eq!(history.key(Key::Enter), copy(ids[2]));
        history.key(Key::Down);
        assert!(!history.point_at(ids[0]), "neither after a key");
        assert_eq!(history.key(Key::Enter), copy(ids[3]));
    }

    #[test]
    fn whatever_is_deleted_the_next_text_is_chosen() {
        let mut state = clips(4);
        let ids = ids(&state);
        let mut history = history(&state);
        history.key(Key::Down);
        for (deleted, next) in [(1, Some(2)), (2, Some(3)), (3, Some(0)), (0, None)] {
            assert_eq!(history.key(Key::Delete), delete(ids[deleted]));
            state.delete(ids[deleted]);
            history.fill(&state);
            assert_eq!(history.chosen, next.map(|index: usize| ids[index]));
        }
        assert!(history.is_empty() && shown(&history).is_empty());
        assert_eq!(history.message().title, "Nothing copied yet");
        for key in [Key::Down, Key::Enter, Key::Copy, Key::Delete] {
            assert_eq!(history.key(key), Reply::Nothing);
        }
        assert_eq!(history.key(Key::Up), Reply::Search);
    }

    #[test]
    fn a_new_text_does_not_move_the_choice_away() {
        let mut state = clips(3);
        let mut history = history(&state);
        history.key(Key::Down);
        let chosen = history.chosen;
        state.copy(text("from another app"), SystemTime::now());
        history.fill(&state);
        assert_eq!(history.chosen, chosen);
        assert_eq!(shown(&history), ids(&state));
        // A note is another matter, because the user has just typed it.
        let note = state.add_note("milk", SystemTime::now());
        history.fill(&state);
        history.choose_first();
        assert_eq!(history.chosen, note);
    }

    #[test]
    fn typed_words_leave_only_the_clips_with_them() {
        let mut state = clips(12);
        state.copy(image(800, 500), SystemTime::now());
        let all = ids(&state);
        let mut history = history(&state);
        assert_eq!(shown(&history), all);
        history.wheel_to_the_end();
        for letter in ["T", "e", "x", "t", " ", "1"] {
            assert!(history.insert(letter, &state));
        }
        // 11, 10 and 1.
        assert_eq!(shown(&history), [all[1], all[2], all[11]]);
        assert_eq!(history.chosen, Some(all[1]), "Enter takes the first one");
        assert_eq!(history.list.scrolled(), 0.0);
        assert_eq!(history.length(), 150.0);
        assert!(history.hit_test(100.0, 120.0) == Some(Item::Row(all[1])));
        // Another copy that fits comes in, and one that does not fit stays out.
        state.copy(text("text 100"), SystemTime::now());
        state.copy(text("something else"), SystemTime::now());
        history.fill(&state);
        assert_eq!(shown(&history)[1..], [all[1], all[2], all[11]]);
        assert_eq!(history.chosen, Some(all[1]));

        assert!(history.insert("x", &state));
        assert!(shown(&history).is_empty() && !history.is_empty());
        assert_eq!(history.message().title, "Nothing found");
        assert_eq!(history.length(), EMPTY);
        assert_eq!(history.key(Key::Enter), Reply::Nothing);
        assert!(history.delete(true, &state) && history.delete(true, &state));
        assert!(!history.delete(true, &state), "nothing is left to delete");
        assert_eq!(shown(&history), ids(&state));
        history.insert("PICTURE", &state);
        assert_eq!(shown(&history), [all[0]]);
        history.end_search(&state);
        assert_eq!(shown(&history), ids(&state));
    }

    /// Whoever only wants to correct a word may press Delete.
    #[test]
    fn a_search_deletes_only_what_was_chosen_in_the_list() {
        let state = clips(3);
        let ids = ids(&state);
        let mut history = history(&state);
        history.insert("text", &state);
        assert_eq!(history.key(Key::Delete), Reply::Nothing);
        assert_eq!(history.key(Key::Enter), copy(ids[0]));
        history.key(Key::Down);
        assert_eq!(history.key(Key::Delete), delete(ids[1]));
        history.insert(" 2", &state);
        assert_eq!(history.key(Key::Delete), Reply::Nothing);
    }

    #[test]
    fn it_knows_what_a_second_click_would_take() {
        let mut state = clips(2);
        let mut history = history(&state);
        assert!(!history.has_pins() && !history.has_only_pins());
        let first = ids(&state)[0];
        state.toggle_pin(first);
        history.fill(&state);
        assert!(history.has_pins() && !history.has_only_pins());
        state.clear();
        history.fill(&state);
        assert!(history.has_pins() && history.has_only_pins());
    }

    impl History {
        fn wheel_to_the_end(&mut self) {
            assert!(self.list.wheel(-50.0));
            (0..200).for_each(|_| self.list.tick(1.0 / 60.0));
            assert!(self.list.scrolled() > 100.0);
        }
    }

    #[test]
    fn every_label_has_enough_room() {
        let _live = live_test_lock();
        let _ole = OleGuard::new().unwrap();
        let mut renderer = Renderer::new().unwrap();
        // Beside the widest picture, and the longest age beside a pushpin.
        let beside = 368.0 - TEXT_INSET - THUMBNAIL.0 - 12.0 - ROW_END;
        for (text, style, room) in [
            ("Picture", TextStyle::Label, beside),
            ("3840 \u{d7} 2160", TextStyle::Caption, beside),
            ("59m", TextStyle::Caption, ROW_END - TEXT_INSET - 18.0),
            ("Nothing copied yet", TextStyle::Label, 340.0),
        ] {
            let width = renderer.measure(text, style);
            assert!(width <= room, "{text}: {width} of {room}");
        }
    }
}
