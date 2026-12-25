//! What was copied last, from the newest on: texts and pictures.
//!
//! All of it belongs to `core::clipboard_state`. This only shows it.

use std::cell::OnceCell;
use std::time::Instant;

use super::{Choice, Item, INSET, TEXT_INSET};
use crate::core::clipboard_state::PrivateText;
use crate::core::clipboard_state::{age, Clip, ClipId, ClipImage, ClipKind, ClipboardState};
use crate::core::events::Key;
use crate::core::geometry::RectF;
use crate::ui::compositor::{Photo, TextAlign, TextStyle};
use crate::ui::icons_vec::Symbol;
use crate::ui::list::{List, Note, Pointer, Row, Rows};
use crate::ui::painter::Painter;
use crate::ui::theme;

const ROW_RADIUS: f32 = theme::PANE_RADIUS - INSET;
const TEXT_ROW: f32 = 50.0;
const LINE_HEIGHT: f32 = 17.0;
/// The largest size of a picture in the list, and the space around it.
pub const THUMBNAIL: (f32, f32) = (180.0, 54.0);
const PICTURE_PAD: f32 = 8.0;
const PICTURE_RADIUS: f32 = 8.0;
/// The age of a text, or the two buttons that take its place.
const ROW_END: f32 = 70.0;
const TOOL: f32 = 26.0;

/// The buttons at the end of a row: one to pin it, and one to delete it.
fn tools(row: &RectF, s: f32) -> [RectF; 2] {
    let tool = |right: f32| {
        let (side, y) = (TOOL * s, row.center_y() - TOOL * s / 2.0);
        RectF::new(row.right() - (right + TOOL) * s, y, side, side)
    };
    [tool(TOOL + 11.0), tool(9.0)]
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
    /// The lines of a text.
    preview: Vec<PrivateText>,
    /// The picture on the GPU, as soon as it was seen. `None` in it if that failed.
    photo: OnceCell<Option<Photo>>,
}

struct ClipRow<'a> {
    clip: &'a Clip,
    line: &'a Line,
    now: Instant,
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
        let ([pin, delete], id) = (tools(row, s), self.clip.id);
        vec![
            (Item::Do(Choice::TogglePin(id)), pin),
            (Item::Do(Choice::Delete(id)), delete),
            (Item::Do(Choice::Copy(id)), *row),
        ]
    }

    fn draw(&self, painter: &mut Painter, row: &RectF, pointer: &Pointer<Item>) {
        let s = painter.s;
        if self.is_chosen {
            let is_pressed = pointer.on(Item::Do(Choice::Copy(self.clip.id))) == Some(true);
            let line = painter.canvas.on_pixels(row);
            painter.highlight(&line, ROW_RADIUS * s, is_pressed);
        }
        match &self.clip.content {
            ClipKind::Text(_) => self.draw_text(painter, row),
            ClipKind::Image(image) => self.draw_picture(painter, row, image),
        }
        if self.is_chosen {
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
        let mut y = row.center_y() - self.line.preview.len() as f32 * height / 2.0;
        for line in &self.line.preview {
            let rect = RectF::new(left, y, width, height);
            painter.label(line.as_str(), &rect, TextAlign::Leading, ink.primary);
            y += height;
        }
    }

    /// The picture itself, with its size beside it.
    fn draw_picture(&self, painter: &mut Painter, row: &RectF, image: &ClipImage) {
        const GAP: f32 = 12.0;
        let (s, ink) = (painter.s, painter.ink);
        let (size, pixels) = image.thumbnail();
        let photo = self
            .line
            .photo
            .get_or_init(|| painter.canvas.upload(size, pixels));
        let area = picture(row, size, s, painter.canvas.dpi_scale());
        let area = painter.canvas.on_pixels(&area);
        let radius = (PICTURE_RADIUS * s).min(area.w.min(area.h) / 2.0);
        match photo {
            Some(photo) => painter.canvas.photo(photo, &area, radius),
            None => painter.canvas.recess(&area, radius),
        }
        // Many pictures are as bright or as dark as what is behind the glass.
        painter
            .canvas
            .rim(&area, radius, crate::ui::compositor::Rim::Control);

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
        let [pin, delete] = tools(row, s);
        for (tool, area) in [(Choice::TogglePin(id), &pin), (Choice::Delete(id), &delete)] {
            if let Some(is_pressed) = pointer.on(Item::Do(tool)) {
                painter.highlight_circle(area.center_x(), area.center_y(), TOOL, is_pressed);
            }
        }
        let square = painter.square(pin.center_x(), pin.center_y(), 17.0);
        let pushpin = Symbol::Pushpin(self.clip.is_pinned);
        painter.canvas.symbol(pushpin, &square, ink.primary);
        let inset = (delete.w - CROSS * s) / 2.0;
        let cross = delete.inset(inset, inset);
        painter.canvas.cross(&cross, 1.5 * s, ink.primary);
    }

    fn draw_age(&self, painter: &mut Painter, row: &RectF) {
        const PUSHPIN: f32 = 14.0;
        let (s, ink) = (painter.s, painter.ink);
        let text = age(self.now.saturating_duration_since(self.clip.copied));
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

/// What the list shows: the clips, or a note without any.
fn rows<'a>(
    lines: &'a [Line],
    clips: &'a ClipboardState,
    chosen: Option<ClipId>,
) -> Rows<'a, Item> {
    if lines.is_empty() {
        return vec![Box::new(Note {
            detail: Some("Texts and pictures that you copy from now on are listed here."),
            ..Note::new(Symbol::Clipboard, "Nothing copied yet")
        })];
    }
    let now = Instant::now();
    let row = |line: &'a Line| -> Option<Box<dyn Row<Item> + 'a>> {
        Some(Box::new(ClipRow {
            clip: clips.get(line.id)?,
            line,
            now,
            is_chosen: chosen == Some(line.id),
        }))
    };
    lines.iter().filter_map(row).collect()
}

pub struct History {
    /// Its place, and the scale.
    view: RectF,
    s: f32,
    list: List<Item>,
    lines: Vec<Line>,
    /// What Enter chooses. The pointer and the arrow keys share it.
    chosen: Option<ClipId>,
}

impl History {
    pub fn new(view: RectF, s: f32) -> Self {
        Self {
            view,
            s,
            list: List::new(view, s),
            lines: Vec::new(),
            chosen: None,
        }
    }

    /// Takes what is in the history now. `measure` tells how wide a text is.
    pub fn fill(&mut self, clips: &ClipboardState, mut measure: impl FnMut(&str) -> f32) {
        let room = self.view.w - (TEXT_INSET + ROW_END) * self.s;
        let mut known = std::mem::take(&mut self.lines);
        // A clip that was deleted leaves its place to the next one.
        let place = known.iter().position(|line| self.chosen == Some(line.id));
        for clip in clips.clips() {
            let index = known.iter().position(|line| line.id == clip.id);
            self.lines.push(match index {
                Some(index) => known.swap_remove(index),
                None => Line {
                    id: clip.id,
                    preview: wrapped(clip.lines(), room, &mut measure),
                    photo: OnceCell::new(),
                },
            });
        }
        let is_there = |id: ClipId| self.lines.iter().any(|line| line.id == id);
        if !self.chosen.is_some_and(is_there) {
            let next = place.and_then(|place| self.lines.get(place));
            self.chosen = next.or(self.lines.first()).map(|line| line.id);
        }
        self.list.fill(&rows(&self.lines, clips, self.chosen));
    }

    pub fn is_empty(&self) -> bool {
        self.lines.is_empty()
    }

    pub fn list(&mut self) -> &mut List<Item> {
        &mut self.list
    }

    pub fn hit_test(&self, x: f32, y: f32) -> Option<Item> {
        self.list.hit_test(x, y)
    }

    pub fn is_moving(&self) -> bool {
        self.list.is_moving()
    }

    /// The pointer is on a clip. Returns whether something looks different.
    pub fn choose(&mut self, id: ClipId) -> bool {
        self.chosen.replace(id) != Some(id)
    }

    /// Follows the arrow keys. Returns what the user has asked for.
    pub fn key(&mut self, key: Key) -> Option<Choice> {
        let chosen = self.chosen?;
        let index = self.lines.iter().position(|line| line.id == chosen)?;
        let next = match key {
            Key::Enter => return Some(Choice::Copy(chosen)),
            Key::Delete => return Some(Choice::Delete(chosen)),
            Key::Up => index.saturating_sub(1),
            Key::Down => (index + 1).min(self.lines.len() - 1),
            _ => return None,
        };
        let next = self.lines[next].id;
        self.chosen = Some(next);
        self.list.reveal(Item::Do(Choice::Copy(next)));
        None
    }

    pub fn draw(&self, painter: &mut Painter, pointer: &Pointer<Item>, clips: &ClipboardState) {
        let rows = rows(&self.lines, clips, self.chosen);
        self.list.draw(painter, &rows, pointer);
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
            state.copy(text(&format!("text {number}")), Instant::now());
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
        let mut history = History::new(RectF::new(6.0, 86.0, 368.0, 352.0), 1.0);
        history.fill(state, wide);
        history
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
    fn a_row_ends_with_two_buttons() {
        let mut state = clips(2);
        state.copy(image(800, 500), Instant::now());
        let history = history(&state);
        for (id, height) in ids(&state).into_iter().zip([70.0, 50.0, 50.0]) {
            let row = history.list.area(Item::Do(Choice::Copy(id))).unwrap();
            assert_eq!(row.h, height);
            let [pin, delete] = tools(&row, 1.0);
            for (part, area) in [(Choice::TogglePin(id), &pin), (Choice::Delete(id), &delete)] {
                assert_eq!(row.union(*area), row);
                let part = Some(Item::Do(part));
                assert_eq!(history.hit_test(area.center_x(), area.center_y()), part);
            }
            assert!(pin.right() <= delete.x);
            assert!(pin.x >= row.right() - ROW_END, "beside the text");
            let on_text = history.hit_test(row.x + 20.0, row.center_y());
            assert_eq!(on_text, Some(Item::Do(Choice::Copy(id))));
        }
    }

    #[test]
    fn a_picture_is_never_blurred_and_never_in_the_way_of_the_buttons() {
        let row = RectF::new(6.0, 100.0, 368.0, 70.0);
        for (size, s, dpi, (w, h)) in [
            ((180, 28), 1.0, 1.0, (180.0, 28.0)),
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
    }

    #[test]
    fn the_keys_go_through_the_list_from_the_newest_text_on() {
        let state = clips(12);
        let ids = ids(&state);
        let mut history = history(&state);
        assert_eq!(history.key(Key::Enter), Some(Choice::Copy(ids[0])));
        assert_eq!(history.key(Key::Up), None);
        let first = history.key(Key::Enter);
        assert_eq!(first, Some(Choice::Copy(ids[0])), "it is the first");
        assert_eq!(history.key(Key::Down), None);
        assert_eq!(history.key(Key::Enter), Some(Choice::Copy(ids[1])));
        assert_eq!(history.key(Key::Delete), Some(Choice::Delete(ids[1])));
        for _ in 0..20 {
            history.key(Key::Down);
        }
        let last = history.key(Key::Enter);
        assert_eq!(last, Some(Choice::Copy(ids[11])), "it is the last");
        for _ in 0..200 {
            history.list.tick(1.0 / 60.0);
        }
        let last = history.list.area(Item::Do(Choice::Copy(ids[11]))).unwrap();
        assert!(
            last.bottom() <= history.view.bottom() + 0.5,
            "it can be seen"
        );
    }

    #[test]
    fn whatever_is_deleted_the_next_text_is_chosen() {
        let mut state = clips(4);
        let ids = ids(&state);
        let mut history = history(&state);
        history.key(Key::Down);
        for (deleted, next) in [(1, Some(2)), (2, Some(3)), (3, Some(0)), (0, None)] {
            assert_eq!(history.key(Key::Delete), Some(Choice::Delete(ids[deleted])));
            state.delete(ids[deleted]);
            history.fill(&state, wide);
            assert_eq!(history.chosen, next.map(|index: usize| ids[index]));
        }
        assert!(history.is_empty());
        assert_eq!(rows(&history.lines, &state, None).len(), 1, "a note");
        for key in [Key::Down, Key::Up, Key::Enter, Key::Delete] {
            assert_eq!(history.key(key), None);
        }
    }

    #[test]
    fn a_new_text_does_not_move_the_choice_away() {
        let mut state = clips(3);
        let mut history = history(&state);
        history.key(Key::Down);
        let chosen = history.chosen;
        state.copy(text("from another app"), Instant::now());
        history.fill(&state, wide);
        assert_eq!(history.chosen, chosen);
        assert_eq!(history.lines.len(), 4);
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
        ] {
            let width = renderer.measure(text, style);
            assert!(width <= room, "{text}: {width} of {room}");
        }
    }
}
