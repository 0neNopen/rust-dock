//! The texts that were copied last, on a pane of glass above the dock.
//!
//! It never takes the focus, so what is chosen can be pasted into the same app right after
//! that. The texts belong to `core::clipboard_state`. This only shows them, and tells what
//! the user wants to do with them.

use std::rc::Rc;
use std::time::Instant;

use windows::core::Result;

use crate::core::clipboard_state::{age, Clip, ClipId, ClipboardState, PrivateText};
use crate::core::events::{Key, Surface};
use crate::core::geometry::RectF;
use crate::platform::window::{cursor_position, EventQueue};
use crate::ui::compositor::{Glass, Renderer, Rim, TextAlign, TextStyle};
use crate::ui::icons_vec::Symbol;
use crate::ui::list::{List, Note, Pointer, Row, Rows};
use crate::ui::painter::Painter;
use crate::ui::popover::{Buttons, Placement, PopoverWindow};
use crate::ui::theme;

/// What the user has asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Choice {
    /// Copies it once more.
    Copy(ClipId),
    TogglePin(ClipId),
    Delete(ClipId),
    Clear,
    /// Copies the color of a pixel instead.
    PickColor,
}

/// The same for everything that reacts to the pointer.
type Item = Choice;

/// The text that something belongs to.
fn clip_of(item: Item) -> Option<ClipId> {
    match item {
        Choice::Copy(id) | Choice::TogglePin(id) | Choice::Delete(id) => Some(id),
        Choice::Clear | Choice::PickColor => None,
    }
}

/// How much is left of a button that can do nothing.
const DISABLED: f32 = 0.45;

const PICK_COLOR: &str = "Pick color";
const CLEAR: &str = "Clear";

// ----- layout -------------------------------------------------------------

const WIDTH: f32 = theme::CLIPBOARD_POPOVER_WIDTH;
/// Between the edge of the pane and its rows, whose corners have the same center.
const INSET: f32 = 6.0;
const ROW_RADIUS: f32 = theme::PANE_RADIUS - INSET;
/// Between a row and its text.
const TEXT_INSET: f32 = 14.0;
const HEADER_HEIGHT: f32 = 46.0;
/// The buttons in the header.
const BUTTON_HEIGHT: f32 = 26.0;
const PICK_WIDTH: f32 = 98.0;
const CLEAR_WIDTH: f32 = 56.0;
const BUTTON_GAP: f32 = 6.0;
const ROW_HEIGHT: f32 = 50.0;
const LINE_HEIGHT: f32 = 17.0;
/// So many can be seen at once.
const MOST_ROWS: usize = 7;
/// Without any, there is a note in their place.
const LEAST_ROWS: usize = 3;
/// The age of a text, or the two buttons that take its place.
const ROW_END: f32 = 70.0;
const TOOL: f32 = 26.0;

/// Where everything is, in window DIPs.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Layout {
    /// The scale of the popover, or less where the monitor is too low for that.
    scale: f32,
    pane: RectF,
    title: RectF,
    pick: RectF,
    clear: RectF,
    list: RectF,
}

impl Layout {
    fn new(place: &Placement, clips: usize) -> Self {
        let around = HEADER_HEIGHT + INSET;
        let height = |rows: usize| around + rows as f32 * ROW_HEIGHT;
        let is_possible = |rows: &usize| height(*rows) * place.scale <= place.max_size().1;
        let wanted = clips.clamp(LEAST_ROWS, MOST_ROWS);
        let mut fewer = (LEAST_ROWS..=wanted).rev();
        let rows = fewer.find(is_possible).unwrap_or(LEAST_ROWS);
        let s = place.fit(WIDTH, height(rows));
        let rect = |x: f32, y: f32, w: f32, h: f32| RectF::new(x * s, y * s, w * s, h * s);
        let button = |right: f32, width: f32| {
            let y = (HEADER_HEIGHT - BUTTON_HEIGHT) / 2.0 + 1.0;
            rect(right - width, y, width, BUTTON_HEIGHT)
        };
        let end = WIDTH - INSET - 4.0;
        let left = INSET + TEXT_INSET;
        let pick_end = end - CLEAR_WIDTH - BUTTON_GAP;
        let title = pick_end - PICK_WIDTH - left;
        let list = rows as f32 * ROW_HEIGHT;
        Self {
            scale: s,
            pane: rect(0.0, 0.0, WIDTH, height(rows)),
            title: rect(left, 1.0, title, HEADER_HEIGHT),
            pick: button(pick_end, PICK_WIDTH),
            clear: button(end, CLEAR_WIDTH),
            list: rect(INSET, HEADER_HEIGHT, WIDTH - 2.0 * INSET, list),
        }
    }
}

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

// ----- page ---------------------------------------------------------------

/// What the list knows of a text, until the popover closes.
#[derive(Debug)]
struct Line {
    id: ClipId,
    preview: Vec<PrivateText>,
}

#[derive(Debug)]
struct Page {
    layout: Layout,
    list: List<Item>,
    lines: Vec<Line>,
    buttons: Buttons<Item>,
    /// The text that Enter copies. The pointer and the arrow keys share it.
    chosen: Option<ClipId>,
    /// Where the pointer was seen last, in pixels.
    pointer: Option<(i32, i32)>,
    /// The wheel moves the list below the pointer, and not a key.
    is_wheeled: bool,
}

struct ClipRow<'a> {
    clip: &'a Clip,
    preview: &'a [PrivateText],
    now: Instant,
    is_chosen: bool,
}

impl Row<Item> for ClipRow<'_> {
    fn height(&self, _: f32) -> f32 {
        ROW_HEIGHT
    }

    fn parts(&self, row: &RectF, s: f32) -> Vec<(Item, RectF)> {
        let ([pin, delete], id) = (tools(row, s), self.clip.id);
        vec![
            (Choice::TogglePin(id), pin),
            (Choice::Delete(id), delete),
            (Choice::Copy(id), *row),
        ]
    }

    fn draw(&self, painter: &mut Painter, row: &RectF, pointer: &Pointer<Item>) {
        let (id, s, ink) = (self.clip.id, painter.s, painter.ink);
        if self.is_chosen {
            let is_pressed = pointer.on(Choice::Copy(id)) == Some(true);
            let line = painter.canvas.on_pixels(row);
            painter.highlight(&line, ROW_RADIUS * s, is_pressed);
        }
        let height = LINE_HEIGHT * s;
        let left = row.x + TEXT_INSET * s;
        let width = row.w - (TEXT_INSET + ROW_END) * s;
        let mut y = row.center_y() - self.preview.len() as f32 * height / 2.0;
        for line in self.preview {
            let rect = RectF::new(left, y, width, height);
            painter.label(line.as_str(), &rect, TextAlign::Leading, ink.primary);
            y += height;
        }
        if self.is_chosen {
            self.draw_tools(painter, row, pointer);
        } else {
            self.draw_age(painter, row);
        }
    }
}

impl ClipRow<'_> {
    fn draw_tools(&self, painter: &mut Painter, row: &RectF, pointer: &Pointer<Item>) {
        const CROSS: f32 = 8.5;
        let (id, s, ink) = (self.clip.id, painter.s, painter.ink);
        let [pin, delete] = tools(row, s);
        for (tool, area) in [(Choice::TogglePin(id), &pin), (Choice::Delete(id), &delete)] {
            if let Some(is_pressed) = pointer.on(tool) {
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

/// What the list shows: the texts, or a note without any.
fn rows<'a>(
    lines: &'a [Line],
    clips: &'a ClipboardState,
    chosen: Option<ClipId>,
) -> Rows<'a, Item> {
    if lines.is_empty() {
        return vec![Box::new(Note {
            detail: Some("Text that you copy from now on is listed here."),
            ..Note::new(Symbol::Clipboard, "Nothing copied yet")
        })];
    }
    let now = Instant::now();
    let row = |line: &'a Line| -> Option<Box<dyn Row<Item> + 'a>> {
        Some(Box::new(ClipRow {
            clip: clips.get(line.id)?,
            preview: &line.preview,
            now,
            is_chosen: chosen == Some(line.id),
        }))
    };
    lines.iter().filter_map(row).collect()
}

impl Page {
    fn new(layout: Layout) -> Self {
        Self {
            layout,
            list: List::new(layout.list, layout.scale),
            lines: Vec::new(),
            buttons: Buttons::default(),
            chosen: None,
            pointer: None,
            is_wheeled: false,
        }
    }

    /// Takes what is in the history now. `measure` tells how wide a text is.
    fn fill(&mut self, clips: &ClipboardState, mut measure: impl FnMut(&str) -> f32) {
        let room = self.layout.list.w - (TEXT_INSET + ROW_END) * self.layout.scale;
        let mut known = std::mem::take(&mut self.lines);
        // A text that was deleted leaves its place to the next one.
        let place = known.iter().position(|line| self.chosen == Some(line.id));
        for clip in clips.clips() {
            let index = known.iter().position(|line| line.id == clip.id);
            self.lines.push(match index {
                Some(index) => known.swap_remove(index),
                None => Line {
                    id: clip.id,
                    preview: wrapped(clip.lines(), room, &mut measure),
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

    fn hit_test(&self, x: f32, y: f32) -> Option<Item> {
        let has_clips = !self.lines.is_empty();
        if self.layout.pick.contains(x, y) {
            return Some(Choice::PickColor);
        }
        if has_clips && self.layout.clear.contains(x, y) {
            return Some(Choice::Clear);
        }
        self.list.hit_test(x, y)
    }

    /// Returns whether something looks different.
    fn mark(&mut self, on: Option<Item>) -> bool {
        let before = self.chosen;
        self.chosen = on.and_then(clip_of).or(before);
        self.buttons.moved(on) || self.chosen != before
    }

    /// Returns whether something looks different.
    fn moved(&mut self, pointer: (i32, i32), on: Option<Item>) -> bool {
        // Windows also reports a pointer that rests, as soon as the list opens below it.
        if self.pointer.replace(pointer) == Some(pointer) {
            return false;
        }
        self.is_wheeled = false;
        self.mark(on)
    }

    /// Follows the arrow keys. Returns what the user has asked for.
    fn key(&mut self, key: Key) -> Option<Choice> {
        let chosen = self.chosen?;
        let index = self.lines.iter().position(|line| line.id == chosen)?;
        let next = match key {
            Key::Enter => return Some(Choice::Copy(chosen)),
            Key::Delete => return Some(Choice::Delete(chosen)),
            Key::Up => index.saturating_sub(1),
            Key::Down => (index + 1).min(self.lines.len() - 1),
            Key::Escape | Key::Left | Key::Right | Key::Backspace => return None,
        };
        let next = self.lines[next].id;
        self.chosen = Some(next);
        self.is_wheeled = false;
        self.list.reveal(Choice::Copy(next));
        None
    }

    fn draw(&self, painter: &mut Painter, glass: &Glass, clips: &ClipboardState) {
        let (layout, ink, s) = (&self.layout, painter.ink, painter.s);
        let pointer = Pointer {
            active: self.buttons.active(),
            dragged: None,
        };
        painter.canvas.glass(glass);
        let rows = rows(&self.lines, clips, self.chosen);
        self.list.draw(painter, &rows, &pointer);

        let start = TextAlign::Leading;
        painter.label("Clipboard", &layout.title, start, ink.primary);
        painter.capsule(&layout.pick, "", pointer.on(Choice::PickColor));
        let icon = painter.square(layout.pick.x + 18.0 * s, layout.pick.center_y(), 16.0);
        painter
            .canvas
            .symbol(Symbol::Eyedropper, &icon, ink.primary);
        let left = layout.pick.x + 30.0 * s;
        let text = RectF::new(
            left,
            layout.pick.y,
            layout.pick.right() - left,
            layout.pick.h,
        );
        let style = TextStyle::Caption;
        painter
            .canvas
            .text(PICK_COLOR, &text, style, start, ink.primary);
        // It stays where it is, so that a second click on it hits nothing else.
        let share = if self.lines.is_empty() { DISABLED } else { 1.0 };
        painter.canvas.faded(share, |canvas| {
            let painter = &mut Painter::new(canvas);
            painter.capsule(&layout.clear, CLEAR, pointer.on(Choice::Clear));
        });
    }
}

// ----- window -------------------------------------------------------------

pub struct ClipboardPopover {
    /// `None` while it is closed.
    page: Option<Page>,
    window: PopoverWindow,
}

/// How wide a text of the list is.
fn measure(renderer: &mut Renderer) -> impl FnMut(&str) -> f32 + '_ {
    |text| renderer.measure(text, TextStyle::Label)
}

impl ClipboardPopover {
    pub fn new(queue: Rc<EventQueue>) -> Result<Self> {
        Ok(Self {
            page: None,
            window: PopoverWindow::new(Surface::Clipboard, queue)?,
        })
    }

    pub fn window(&self) -> &PopoverWindow {
        &self.window
    }

    /// Opens the popover, or moves it. The caller renders it next.
    pub fn show(
        &mut self,
        renderer: &mut Renderer,
        place: &Placement,
        clips: &ClipboardState,
    ) -> Result<()> {
        // It keeps its size while it is open, whatever is deleted.
        let count = self.page.as_ref().map_or(clips.clips().len(), |page| {
            (page.layout.list.h / (ROW_HEIGHT * page.layout.scale)).round() as usize
        });
        let layout = Layout::new(place, count);
        let scaled = Placement {
            scale: layout.scale,
            ..*place
        };
        let rect = place.rect(layout.pane.w, layout.pane.h);
        self.window.open(renderer, &scaled, &rect)?;
        let mut page = Page::new(layout);
        if let Some(before) = self.page.take() {
            page.list = page.list.with_scroll_of(&before.list);
            page.chosen = before.chosen;
        }
        let bounds = self.window.bounds();
        page.pointer = cursor_position().map(|(x, y)| (x - bounds.left, y - bounds.top));
        page.fill(clips, measure(renderer));
        self.page = Some(page);
        Ok(())
    }

    pub fn hide(&mut self) {
        self.page = None;
        self.window.hide();
    }

    /// Something was copied, pinned or deleted.
    pub fn update(&mut self, renderer: &mut Renderer, clips: &ClipboardState) {
        let Some(page) = &mut self.page else {
            return;
        };
        page.fill(clips, measure(renderer));
        // Another row may be below the pointer now.
        if page.buttons.hovered().is_some() {
            self.follow_pointer();
        }
    }

    fn follow_pointer(&mut self) -> bool {
        let pointer = self.page.as_ref().and_then(|page| page.pointer);
        let on = pointer.and_then(|(x, y)| self.hit_test(x, y));
        self.page.as_mut().is_some_and(|page| page.mark(on))
    }

    fn hit_test(&self, x: i32, y: i32) -> Option<Item> {
        let (x, y) = self.window.to_dips(x, y);
        self.page.as_ref()?.hit_test(x, y)
    }

    pub fn press(&mut self, x: i32, y: i32) {
        let on = self.hit_test(x, y);
        if let Some(page) = &mut self.page {
            page.moved((x, y), on);
            page.buttons.press(on);
        }
    }

    /// Returns whether something looks different.
    pub fn moved(&mut self, x: i32, y: i32) -> bool {
        let on = self.hit_test(x, y);
        let page = self.page.as_mut();
        page.is_some_and(|page| page.moved((x, y), on))
    }

    /// Returns what was clicked.
    pub fn release(&mut self, x: i32, y: i32) -> Option<Choice> {
        let on = self.hit_test(x, y);
        self.page.as_mut()?.buttons.release(on)
    }

    /// Returns whether something looks different.
    pub fn left(&mut self) -> bool {
        let page = self.page.as_mut();
        page.is_some_and(|page| page.buttons.left())
    }

    /// The pointer was taken away in the middle of a press.
    pub fn cancel(&mut self) {
        if let Some(page) = &mut self.page {
            page.buttons.cancel();
        }
    }

    /// Returns whether it scrolls.
    pub fn wheel(&mut self, notches: f32) -> bool {
        let page = self.page.as_mut();
        page.is_some_and(|page| {
            page.is_wheeled = true;
            page.list.wheel(notches)
        })
    }

    /// Follows the arrow keys, and returns what the others ask for.
    pub fn key(&mut self, key: Key) -> Option<Choice> {
        self.page.as_mut()?.key(key)
    }

    pub fn needs_animation_tick(&self) -> bool {
        let page = self.page.as_ref();
        self.window.needs_animation_tick() || page.is_some_and(|page| page.list.is_moving())
    }

    pub fn tick(&mut self, dt: f32) {
        self.window.tick(dt);
        let Some(page) = &mut self.page else {
            return;
        };
        let is_moving = page.list.is_moving();
        page.list.tick(dt);
        if is_moving && page.is_wheeled {
            self.follow_pointer();
        }
    }

    /// Draws a frame. Does nothing while the popover is closed.
    pub fn render(&mut self, renderer: &mut Renderer, clips: &ClipboardState) -> Result<()> {
        let Some(page) = &self.page else {
            return Ok(());
        };
        let glass = Glass {
            rect: page.layout.pane,
            radius: theme::PANE_RADIUS * page.layout.scale,
            tint: renderer.style().popover(),
            rim: Rim::Control,
        };
        self.window.render(renderer, &[glass], |canvas| {
            page.draw(&mut Painter::new(canvas), &glass, clips);
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::platform::{live_test_lock, OleGuard};
    use crate::ui::popover::tests::place;
    use windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow;

    fn clips(count: usize) -> ClipboardState {
        let mut state = ClipboardState::default();
        for number in 0..count {
            let text = PrivateText::new(format!("text {number}"));
            state.copy(text, Instant::now());
        }
        state
    }

    /// Every letter is 7 DIPs wide.
    fn wide(text: &str) -> f32 {
        7.0 * text.chars().count() as f32
    }

    fn page(state: &ClipboardState) -> Page {
        let mut page = Page::new(Layout::new(&place(96, 1200, 1.0), state.clips().len()));
        page.fill(state, wide);
        page
    }

    fn center(rect: &RectF) -> (f32, f32) {
        (rect.center_x(), rect.center_y())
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
    fn everything_has_a_place_of_its_own() {
        for scale in [1.0, 1.4] {
            for count in [0, 1, 3, 7, 25] {
                let layout = Layout::new(&place(96, 1600, scale), count);
                assert_eq!(layout.scale, scale);
                assert!((layout.pane.w - 360.0 * scale).abs() < 0.01);
                let Layout {
                    title,
                    pick,
                    clear,
                    list,
                    pane,
                    ..
                } = layout;
                for part in [title, pick, clear, list] {
                    assert_eq!(pane.union(part), pane, "{part:?}");
                }
                assert!(title.right() <= pick.x + 0.01 && pick.right() < clear.x);
                assert!(pick.bottom() < list.y && clear.bottom() < list.y);
                let rows = list.h / (ROW_HEIGHT * scale);
                assert!((rows - count.clamp(3, 7) as f32).abs() < 0.01, "{rows}");
            }
        }
    }

    #[test]
    fn the_popover_stays_out_of_nusas_zone() {
        for dpi in [96, 120, 144] {
            for height in [1600, 1200, 1080, 900] {
                for scale in [1.0, 1.4] {
                    let place = place(dpi, height, scale);
                    let layout = Layout::new(&place, 25);
                    let rect = place.rect(layout.pane.w, layout.pane.h);
                    assert!(rect.y >= 240.0, "{height} px, {dpi} dpi: {rect:?}");
                    assert_eq!(rect.bottom(), place.bottom);
                    assert!((rect.center_x() - place.anchor_x).abs() < 0.01);
                }
            }
            let layout = Layout::new(&place(dpi, 1200, 1.0), 25);
            assert_eq!(layout.scale, 1.0, "it has fewer rows, but no smaller ones");
        }
    }

    #[test]
    fn a_row_ends_with_two_buttons() {
        let state = clips(3);
        let page = page(&state);
        let newest = state.clips()[0].id;
        let row = page.list.area(Choice::Copy(newest)).unwrap();
        let [pin, delete] = tools(&row, 1.0);
        for (part, area) in [
            (Choice::TogglePin(newest), &pin),
            (Choice::Delete(newest), &delete),
        ] {
            assert_eq!(row.union(*area), row);
            let (x, y) = center(area);
            assert_eq!(page.hit_test(x, y), Some(part));
        }
        assert!(pin.right() <= delete.x);
        assert!(pin.x >= row.right() - ROW_END, "beside the text");
        assert_eq!(
            page.hit_test(row.x + 20.0, row.center_y()),
            Some(Choice::Copy(newest))
        );
        for (part, area) in [
            (Choice::PickColor, &page.layout.pick),
            (Choice::Clear, &page.layout.clear),
        ] {
            let (x, y) = center(area);
            assert_eq!(page.hit_test(x, y), Some(part));
        }
        let (x, y) = center(&page.layout.title);
        assert_eq!(page.hit_test(x, y), None);
    }

    #[test]
    fn without_any_text_there_is_nothing_to_clear() {
        let state = ClipboardState::default();
        let mut page = page(&state);
        assert_eq!(rows(&page.lines, &state, None).len(), 1, "a note");
        let (x, y) = center(&page.layout.clear);
        assert_eq!(page.hit_test(x, y), None);
        let (x, y) = center(&page.layout.pick);
        assert_eq!(page.hit_test(x, y), Some(Choice::PickColor));
        for key in [Key::Down, Key::Up, Key::Enter, Key::Delete] {
            assert_eq!(page.key(key), None);
        }
    }

    #[test]
    fn the_keys_go_through_the_list_from_the_newest_text_on() {
        let state = clips(12);
        let ids: Vec<_> = state.clips().iter().map(|clip| clip.id).collect();
        let mut page = page(&state);
        assert_eq!(page.key(Key::Enter), Some(Choice::Copy(ids[0])));
        assert_eq!(page.key(Key::Up), None);
        assert_eq!(
            page.key(Key::Enter),
            Some(Choice::Copy(ids[0])),
            "it is the first"
        );
        assert_eq!(page.key(Key::Down), None);
        assert_eq!(page.key(Key::Enter), Some(Choice::Copy(ids[1])));
        assert_eq!(page.key(Key::Delete), Some(Choice::Delete(ids[1])));
        for _ in 0..20 {
            page.key(Key::Down);
        }
        assert_eq!(
            page.key(Key::Enter),
            Some(Choice::Copy(ids[11])),
            "it is the last"
        );
        for _ in 0..200 {
            page.list.tick(1.0 / 60.0);
        }
        let last = page.list.area(Choice::Copy(ids[11])).unwrap();
        assert!(
            last.bottom() <= page.layout.list.bottom() + 0.5,
            "it can be seen"
        );
    }

    #[test]
    fn whatever_is_deleted_the_next_text_is_chosen() {
        let mut state = clips(4);
        let ids: Vec<_> = state.clips().iter().map(|clip| clip.id).collect();
        let mut page = page(&state);
        page.key(Key::Down);
        for (deleted, next) in [(1, Some(2)), (2, Some(3)), (3, Some(0)), (0, None)] {
            assert_eq!(page.key(Key::Delete), Some(Choice::Delete(ids[deleted])));
            state.delete(ids[deleted]);
            page.fill(&state, wide);
            assert_eq!(page.chosen, next.map(|index: usize| ids[index]));
        }
        assert!(page.lines.is_empty());
    }

    #[test]
    fn a_new_text_does_not_move_the_choice_away() {
        let mut state = clips(3);
        let mut page = page(&state);
        page.key(Key::Down);
        let chosen = page.chosen;
        state.copy(
            PrivateText::new("from another app".to_owned()),
            Instant::now(),
        );
        page.fill(&state, wide);
        assert_eq!(page.chosen, chosen);
        assert_eq!(page.lines.len(), 4);
    }

    #[test]
    fn a_pointer_that_rests_chooses_nothing() {
        let state = clips(5);
        let ids: Vec<_> = state.clips().iter().map(|clip| clip.id).collect();
        let mut page = page(&state);
        page.pointer = Some((50, 200));
        assert!(!page.moved((50, 200), Some(Choice::Copy(ids[3]))));
        assert_eq!(page.chosen, Some(ids[0]));
        assert!(page.moved((50, 201), Some(Choice::Copy(ids[3]))));
        assert_eq!(page.chosen, Some(ids[3]));
        // On its way to a button in the header, it does not change the choice.
        page.moved((50, 20), Some(Choice::Clear));
        assert_eq!(page.chosen, Some(ids[3]));
        page.key(Key::Up);
        assert_eq!(page.chosen, Some(ids[2]), "the keys go on from there");
    }

    #[test]
    fn every_label_has_enough_room() {
        let _live = live_test_lock();
        let _ole = OleGuard::new().unwrap();
        let mut renderer = Renderer::new().unwrap();
        let layout = Layout::new(&place(96, 1200, 1.0), 5);
        for (text, style, room) in [
            ("Clipboard", TextStyle::Label, layout.title.w),
            (PICK_COLOR, TextStyle::Caption, layout.pick.w - 30.0 - 10.0),
            (CLEAR, TextStyle::Caption, layout.clear.w - 20.0),
            // The longest age, beside a pushpin.
            ("59m", TextStyle::Caption, ROW_END - TEXT_INSET - 18.0),
        ] {
            let width = renderer.measure(text, style);
            assert!(width <= room, "{text}: {width} of {room}");
        }
    }

    #[test]
    fn a_closed_popover_keeps_nothing() {
        let _live = live_test_lock();
        let _ole = OleGuard::new().unwrap();
        let mut renderer = Renderer::new().unwrap();
        let mut popover = ClipboardPopover::new(Rc::default()).unwrap();
        let state = clips(9);
        // SAFETY: no preconditions.
        let foreground = || unsafe { GetForegroundWindow() };
        let before = foreground();
        for _ in 0..2 {
            assert!(!popover.window().has_gpu_resources());
            popover.render(&mut renderer, &state).unwrap(); // No effect.
            let place = place(96, 1200, 1.0);
            popover.show(&mut renderer, &place, &state).unwrap();
            popover.render(&mut renderer, &state).unwrap();
            assert!(popover.window().is_open() && popover.window().has_gpu_resources());
            assert_eq!(foreground(), before, "it never takes the focus");
            popover.hide();
            assert!(!popover.window().is_open() && !popover.window().has_gpu_resources());
            assert!(popover.page.is_none(), "nor any text");
        }
    }
}
