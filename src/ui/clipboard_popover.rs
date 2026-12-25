//! What can be copied again or put into the app in front, on a pane of glass above the
//! dock: what was copied last, notes, emoji, faces that are made of letters, and symbols.
//!
//! It does not take the focus, so an emoji can be pasted into the same app right after that.
//! Only whoever clicks a field and wants to type gives it the focus for a while. What was
//! copied belongs to `core::clipboard_state`, and the rest to `core::input_catalog`. This
//! only shows it, and tells what the user wants to do with it.

mod field;
mod history;
mod shelf;

use std::rc::Rc;
use std::time::Instant;

use windows::core::Result;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    VIRTUAL_KEY, VK_BACK, VK_C, VK_DELETE, VK_DOWN, VK_ESCAPE, VK_F4, VK_LEFT, VK_RETURN, VK_RIGHT,
    VK_TAB, VK_UP,
};
use windows_numerics::{Matrix3x2, Vector2};

use crate::core::animation::Spring1D;
use crate::core::clipboard_state::{ClipId, ClipboardState};
use crate::core::events::{Key, KeyPress, Surface};
use crate::core::geometry::RectF;
use crate::core::input_catalog::{self as catalog, Catalog, Recent};
use crate::platform::clipboard;
use crate::platform::window::EventQueue;
use crate::ui::compositor::{Glass, Renderer, Rim, TextAlign, TextStyle};
use crate::ui::emoji::Stamps;
use crate::ui::icons_vec::Symbol;
use crate::ui::list::{List, Pointer};
use crate::ui::painter::Painter;
use crate::ui::popover::{Armed, Buttons, Placement, PopoverWindow};
use crate::ui::theme;
use field::Note;
use history::History;
use shelf::{Places, Shelf};

/// What the user has asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Choice {
    /// Something that was copied before.
    Copy(ClipId),
    TogglePin(ClipId),
    Delete(ClipId),
    /// Forgets everything without a pin.
    Clear,
    /// Forgets the pins as well.
    ClearPins,
    /// Keeps the note that was typed.
    SaveNote,
    /// Copies the color of a pixel instead.
    PickColor,
    /// An emoji, a face or a symbol.
    Insert(Catalog, catalog::Item),
    /// Windows has a picker for moving pictures. This program never asks the internet.
    OpenGifs,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tab {
    Clipboard,
    Emoji,
    Kaomoji,
    Symbols,
}

impl Tab {
    const ALL: [Self; 4] = [Self::Clipboard, Self::Emoji, Self::Kaomoji, Self::Symbols];

    fn symbol(self) -> Symbol {
        match self {
            Self::Clipboard => Symbol::Clipboard,
            Self::Emoji => Symbol::Smiley,
            Self::Kaomoji => Symbol::Kaomoji,
            Self::Symbols => Symbol::Omega,
        }
    }

    /// `None` for what was copied.
    fn catalog(self) -> Option<Catalog> {
        match self {
            Self::Clipboard => None,
            Self::Emoji => Some(Catalog::Emoji),
            Self::Kaomoji => Some(Catalog::Kaomoji),
            Self::Symbols => Some(Catalog::Symbols),
        }
    }

    fn place(self) -> usize {
        Self::ALL.iter().position(|tab| *tab == self).unwrap_or(0)
    }

    /// The next one, or the one before. Behind the last one, it begins again.
    fn beside(self, is_next: bool) -> Self {
        let step = if is_next { 1 } else { Self::ALL.len() - 1 };
        Self::ALL[(self.place() + step) % Self::ALL.len()]
    }
}

/// Everything that reacts to the pointer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Item {
    Tab(Tab),
    /// The field that is searched with, and the button that empties it.
    Search,
    Erase,
    /// The button for a new note, and the field for it.
    Add,
    Note,
    /// A clip, but none of its buttons.
    Row(ClipId),
    Section(usize),
    /// Something in the rows of a shelf.
    Cell(usize),
    /// The rest of the dock has to do it.
    Do(Choice),
}

/// The clip that something belongs to.
fn clip_of(item: Item) -> Option<ClipId> {
    match item {
        Item::Do(Choice::Copy(id) | Choice::TogglePin(id) | Choice::Delete(id)) => Some(id),
        Item::Row(id) => Some(id),
        _ => None,
    }
}

/// What a key has done.
#[derive(Debug, PartialEq)]
enum Reply {
    Nothing,
    Choose(Choice),
    /// The user wants to type.
    Search,
}

/// How much is left of a button that can do nothing.
const DISABLED: f32 = 0.45;

const PICK_COLOR: &str = "Pick color";
const CLEAR: &str = "Clear";
/// What the same button asks before the second click.
const CLEAR_PINS: &str = "Clear pins?";
const SAVE: &str = "Save";
const GIF: &str = "GIF";

// ----- layout -------------------------------------------------------------

const WIDTH: f32 = theme::CLIPBOARD_POPOVER_WIDTH;
const HEIGHT: f32 = theme::CLIPBOARD_POPOVER_HEIGHT;
/// Below that, everything gets smaller instead.
const LEAST_HEIGHT: f32 = 290.0;
/// Between the edge of the pane and its rows, whose corners have the same center.
const INSET: f32 = 6.0;
/// Between a row and its text.
const TEXT_INSET: f32 = 14.0;
/// Between the edge of the pane and what stands in its own capsule.
const MARGIN: f32 = 10.0;
/// The tabs, and the track around them.
const TAB: (f32, f32) = (46.0, 30.0);
const TRACK_PAD: f32 = 2.0;
/// The line below the tabs: the field, and the button for a note beside it.
const BAR: (f32, f32) = (52.0, 32.0);
/// Below that: the names of the sections, or the title of the history with its buttons.
const NAMES: (f32, f32) = (88.0, 24.0);
const TITLE: (f32, f32) = (89.0, 26.0);
/// Where the field for a note opens, and how far it moves the history down.
const NOTE: (f32, f32) = (120.0, 34.0);
const NOTE_SPACE: f32 = 40.0;
/// Where the history begins without it.
const HISTORY: f32 = 118.0;
const BUTTON_HEIGHT: f32 = 26.0;
const GIF_WIDTH: f32 = 62.0;
const PICK_WIDTH: f32 = 98.0;
const CLEAR_WIDTH: f32 = 56.0;
const CLEAR_PINS_WIDTH: f32 = 88.0;
const SAVE_WIDTH: f32 = 54.0;
const BUTTON_GAP: f32 = 6.0;

const SLIDE_OMEGA: f32 = 30.0;
/// The pane and the field for a note move together, so that the rows stay where they are.
const GROW_OMEGA: f32 = 26.0;

/// Where everything is in the pane, in DIPs from its upper left corner on.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Layout {
    /// The scale of the popover, or less where the monitor is too low for that.
    scale: f32,
    /// As high as it can get.
    pane: RectF,
    track: RectF,
    gifs: RectF,
    title: RectF,
    /// What the history is searched with.
    field: RectF,
    add: RectF,
    note: RectF,
    save: RectF,
    shelf: Places,
}

impl Layout {
    fn new(place: &Placement) -> Self {
        let room = place.max_size().1 / place.scale - 1.0;
        let height = HEIGHT.min(room).max(LEAST_HEIGHT);
        let s = place.fit(WIDTH, height);
        let rect = |x: f32, y: f32, w: f32, h: f32| RectF::new(x * s, y * s, w * s, h * s);
        let tabs = Tab::ALL.len() as f32 * TAB.0 + 2.0 * TRACK_PAD;
        let end = WIDTH - MARGIN;
        let header = MARGIN + TRACK_PAD + TAB.1 / 2.0;
        let (left, add) = (INSET + TEXT_INSET, end - BAR.1);
        let list = NAMES.0 + NAMES.1 + 2.0;
        let save = NOTE.0 + (NOTE.1 - BUTTON_HEIGHT) / 2.0;
        Self {
            scale: s,
            pane: rect(0.0, 0.0, WIDTH, height),
            track: rect(MARGIN, MARGIN, tabs, TAB.1 + 2.0 * TRACK_PAD),
            gifs: rect(
                end - GIF_WIDTH,
                header - BUTTON_HEIGHT / 2.0,
                GIF_WIDTH,
                BUTTON_HEIGHT,
            ),
            title: rect(left, TITLE.0, 80.0, TITLE.1),
            field: rect(MARGIN, BAR.0, add - BUTTON_GAP - MARGIN, BAR.1),
            add: rect(add, BAR.0, BAR.1, BAR.1),
            note: rect(MARGIN, NOTE.0, end - MARGIN, NOTE.1),
            save: rect(end - 4.0 - SAVE_WIDTH, save, SAVE_WIDTH, BUTTON_HEIGHT),
            shelf: Places {
                scale: s,
                field: rect(MARGIN, BAR.0, end - MARGIN, BAR.1),
                names: rect(INSET, NAMES.0, WIDTH - 2.0 * INSET, NAMES.1),
                list: rect(INSET, list, WIDTH - 2.0 * INSET, height - INSET - list),
            },
        }
    }

    /// The pill of a tab, which can be between two of them.
    fn tab(&self, place: f32) -> RectF {
        let s = self.scale;
        let (pad, width) = (TRACK_PAD * s, TAB.0 * s);
        let x = self.track.x + pad + place * width;
        RectF::new(x, self.track.y + pad, width, TAB.1 * s)
    }

    /// The button that forgets what was copied, and the one beside it that picks a color.
    /// The first one needs more room for its question.
    fn buttons(&self, is_asking: bool) -> [RectF; 2] {
        let width = if is_asking {
            CLEAR_PINS_WIDTH
        } else {
            CLEAR_WIDTH
        };
        let (s, end) = (self.scale, WIDTH - MARGIN);
        let button = |right: f32, width: f32| {
            let x = (right - width) * s;
            RectF::new(x, TITLE.0 * s, width * s, BUTTON_HEIGHT * s)
        };
        [
            button(end, width),
            button(end - width - BUTTON_GAP, PICK_WIDTH),
        ]
    }

    /// The room for the text of a note.
    fn note_text(&self) -> RectF {
        let (note, left) = (self.note, self.note.x + 16.0 * self.scale);
        let right = self.save.x - 8.0 * self.scale;
        RectF::new(left, note.y, right - left, note.h)
    }

    /// The history in a pane of this height.
    fn history(&self, height: f32, has_note: bool) -> RectF {
        let top = HISTORY + if has_note { NOTE_SPACE } else { 0.0 };
        let (s, bottom) = (self.scale, height - INSET * self.scale);
        RectF::new(
            INSET * s,
            top * s,
            (WIDTH - 2.0 * INSET) * s,
            bottom - top * s,
        )
    }
}

// ----- page ---------------------------------------------------------------

struct Page {
    layout: Layout,
    dpi_scale: f32,
    tab: Tab,
    /// Where the pill is on its way to the tab, in tabs.
    slide: Spring1D,
    history: History,
    /// What the tab shows, unless it is the first one.
    shelf: Option<Shelf>,
    /// A note that was begun, and whether the letters go there instead of into the search.
    note: Option<Note>,
    is_writing: bool,
    /// How much of the field for it is there, from 0 to 1.
    opened: Spring1D,
    /// How high the pane is. It has no more room than the history needs.
    height: Spring1D,
    /// It does not get lower than this during a search, so that the field stays in place, and
    /// not after a click either until the pointer has left. Otherwise, the next click could
    /// hit something that has moved there.
    least: f32,
    is_held: bool,
    /// Whether the next click takes the pins as well.
    armed: Armed,
    buttons: Buttons<Item>,
    /// Where the pointer was seen last, in pixels.
    pointer: Option<(i32, i32)>,
    /// The wheel moves the list below the pointer, and not a key.
    is_wheeled: bool,
}

impl Page {
    fn new(layout: Layout, dpi_scale: f32) -> Self {
        let height = layout.pane.h;
        let view = layout.history(height, false);
        Self {
            layout,
            dpi_scale,
            tab: Tab::Clipboard,
            slide: Spring1D::new(0.0, SLIDE_OMEGA, 0.004),
            history: History::new(view, layout.field, layout.scale),
            shelf: None,
            note: None,
            is_writing: false,
            opened: Spring1D::new(0.0, GROW_OMEGA, 0.004),
            height: Spring1D::new(height, GROW_OMEGA, 0.2),
            least: 0.0,
            is_held: false,
            armed: Armed::default(),
            buttons: Buttons::default(),
            pointer: None,
            is_wheeled: false,
        }
    }

    fn turn_to(&mut self, tab: Tab, recent: &Recent, measure: impl FnMut(&str) -> f32) {
        if tab != self.tab {
            self.tab = tab;
            self.slide.set_target(tab.place() as f32);
            self.armed = Armed::default();
            self.is_held = false;
            self.lay_out_shelf(recent, measure);
            self.fit();
        }
    }

    /// Fills the shelf anew, without a search.
    fn lay_out_shelf(&mut self, recent: &Recent, measure: impl FnMut(&str) -> f32) {
        let new = |catalog| Shelf::new(catalog, self.layout.shelf, recent.of(catalog), measure);
        self.shelf = self.tab.catalog().map(new);
        self.is_wheeled = false;
    }

    /// Something was copied, pinned or deleted.
    fn fill(&mut self, clips: &ClipboardState) {
        self.history.fill(clips);
        self.fit();
    }

    /// Gives the pane the height that its tab needs, and the history its place in it.
    fn fit(&mut self) {
        let (layout, has_note) = (&self.layout, self.note.is_some());
        let full = layout.pane.h;
        if !self.is_held && !self.history.is_searching() {
            self.least = 0.0;
        }
        let above = layout.history(full, has_note).y;
        let needed = above + self.history.length() + INSET * layout.scale;
        let height = self.on_pixels(needed.max(self.least).min(full));
        self.history.move_to(layout.history(height, has_note));
        let height = if self.shelf.is_some() { full } else { height };
        self.height.set_target(height);
        self.opened.set_target(if has_note { 1.0 } else { 0.0 });
    }

    /// The user has clicked something that may take rows away.
    fn hold(&mut self) {
        if self.shelf.is_none() {
            self.is_held = true;
            self.least = self.height.target();
        }
    }

    /// The pointer is gone. Returns whether something looks different.
    fn left(&mut self) -> bool {
        let height = self.height.target();
        self.is_held = false;
        self.fit();
        let was_asking = std::mem::take(&mut self.armed).is_on(0);
        self.buttons.left() || was_asking || height != self.height.target()
    }

    fn on_pixels(&self, length: f32) -> f32 {
        (length * self.dpi_scale).round() / self.dpi_scale
    }

    /// The pane as it is now, in window DIPs. Its lower edge never moves.
    fn pane(&self) -> RectF {
        let full = self.layout.pane;
        let top = self.on_pixels(full.h - self.height.value()).max(0.0);
        RectF::new(full.x, top, full.w, full.h - top)
    }

    /// The part of the window that takes clicks.
    fn extent(&self) -> RectF {
        if self.height.is_settled() {
            self.pane()
        } else {
            self.layout.pane
        }
    }

    /// The letters go into a note.
    fn is_writing(&self) -> bool {
        self.is_writing && self.note.is_some() && self.shelf.is_none()
    }

    fn begin_note(&mut self) {
        self.note = Some(Note::default());
        self.is_writing = true;
        self.fit();
    }

    /// Returns whether there was one.
    fn end_note(&mut self) -> bool {
        self.is_writing = false;
        let had_note = self.note.take().is_some();
        self.fit();
        had_note
    }

    /// The first click forgets what has no pin, and asks about the pins. The second one takes
    /// them as well.
    fn clear(&mut self, now: Instant) -> Option<Choice> {
        if self.history.has_pins() && self.armed.confirm(0, now) {
            self.armed = Armed::default();
            return Some(Choice::ClearPins);
        }
        (!self.history.has_only_pins()).then_some(Choice::Clear)
    }

    fn list(&mut self) -> &mut List<Item> {
        match &mut self.shelf {
            Some(shelf) => shelf.list(),
            None => self.history.list(),
        }
    }

    fn is_moving(&self) -> bool {
        let shelf = self.shelf.as_ref();
        let list = shelf.map_or_else(|| self.history.is_moving(), Shelf::is_moving);
        let springs = [&self.slide, &self.opened, &self.height];
        list || springs.iter().any(|spring| !spring.is_settled())
    }

    fn tick(&mut self, dt: f32) {
        self.slide.tick(dt);
        self.opened.tick(dt);
        self.height.tick(dt);
        self.list().tick(dt);
    }

    /// What is at this point of the window, in DIPs.
    fn hit_test(&self, x: f32, y: f32) -> Option<Item> {
        let (layout, y) = (&self.layout, y - self.pane().y);
        let on_tab = |tab: &Tab| layout.tab(tab.place() as f32).contains(x, y);
        if let Some(tab) = Tab::ALL.into_iter().find(on_tab) {
            return Some(Item::Tab(tab));
        }
        if layout.gifs.contains(x, y) {
            return Some(Item::Do(Choice::OpenGifs));
        }
        if let Some(shelf) = &self.shelf {
            return shelf.hit_test(x, y);
        }
        if layout.add.contains(x, y) {
            return Some(Item::Add);
        }
        if let Some(note) = &self.note {
            if layout.save.contains(x, y) && !note.is_empty() {
                return Some(Item::Do(Choice::SaveNote));
            }
            if layout.note.contains(x, y) {
                return Some(Item::Note);
            }
        }
        let [clear, pick] = layout.buttons(self.armed.is_on(0));
        if pick.contains(x, y) {
            return Some(Item::Do(Choice::PickColor));
        }
        if !self.history.is_empty() && clear.contains(x, y) {
            return Some(Item::Do(Choice::Clear));
        }
        self.history.hit_test(x, y)
    }

    /// The pointer is there now. Returns whether something looks different. A clip is chosen
    /// only if the user `has_moved` the pointer or the list.
    fn mark(&mut self, on: Option<Item>, has_moved: bool) -> bool {
        let mut is_new = match (on, &mut self.shelf) {
            (Some(Item::Cell(cell)), Some(shelf)) => shelf.choose(cell),
            (Some(item), None) if has_moved => {
                clip_of(item).is_some_and(|id| self.history.point_at(id))
            }
            _ => false,
        };
        if on != Some(Item::Do(Choice::Clear)) {
            is_new |= std::mem::take(&mut self.armed).is_on(0);
        }
        self.buttons.moved(on) || is_new
    }

    /// Returns whether something looks different.
    fn moved(&mut self, pointer: (i32, i32), on: Option<Item>) -> bool {
        // Windows also reports a pointer that rests, as soon as the list opens below it.
        if self.pointer.replace(pointer) == Some(pointer) {
            return false;
        }
        self.is_wheeled = false;
        self.mark(on, true)
    }

    fn wheel(&mut self, notches: f32) -> bool {
        self.is_wheeled = true;
        match &mut self.shelf {
            Some(shelf) => shelf.wheel(notches),
            None => self.history.list().wheel(notches),
        }
    }

    /// Adds letters to whatever is typed. Returns whether something looks different.
    fn insert(&mut self, text: &str, clips: &ClipboardState) -> bool {
        if let Some(shelf) = &mut self.shelf {
            return shelf.insert(text);
        }
        if self.is_writing() {
            return self.note.as_mut().is_some_and(|note| note.insert(text));
        }
        if !self.history.is_searching() {
            self.least = self.least.max(self.height.target());
        }
        let is_new = self.history.insert(text, clips);
        self.fit();
        is_new
    }

    /// The same for Backspace, on every tab but the shelves.
    fn delete(&mut self, whole_word: bool, clips: &ClipboardState) {
        if self.is_writing() {
            let note = self.note.as_mut();
            note.map(|note| note.delete(whole_word));
        } else {
            self.history.delete(whole_word, clips);
            self.fit();
        }
    }

    fn draw(
        &self,
        painter: &mut Painter,
        glass: &Glass,
        clips: &ClipboardState,
        stamps: &Stamps,
        has_focus: bool,
    ) {
        let pointer = Pointer {
            active: self.buttons.active(),
            dragged: None,
        };
        painter.canvas.glass(glass);
        let inside = RectF::new(0.0, 0.0, glass.rect.w, glass.rect.h);
        let place = Matrix3x2::translation(glass.rect.x, glass.rect.y);
        painter.canvas.transformed(place, |canvas| {
            // What the pane has no room for yet does not stand beside it.
            canvas.clipped(&inside, |canvas| {
                let painter = &mut Painter::new(canvas);
                self.draw_header(painter, &pointer);
                match &self.shelf {
                    Some(shelf) => shelf.draw(painter, &pointer, has_focus, stamps),
                    None => self.draw_history(painter, &pointer, clips, has_focus),
                }
            });
        });
    }

    fn draw_history(
        &self,
        painter: &mut Painter,
        pointer: &Pointer<Item>,
        clips: &ClipboardState,
        has_focus: bool,
    ) {
        let is_searched = has_focus && !self.is_writing();
        self.history.draw_field(painter, pointer, is_searched);
        self.draw_add(painter, pointer);
        self.draw_title(painter, pointer);
        // The rows have their final place already, and are on their way there.
        let left = self.opened.value() - self.opened.target();
        let place = Matrix3x2::translation(0.0, left * NOTE_SPACE * painter.s);
        painter.canvas.transformed(place, |canvas| {
            self.history.draw(&mut Painter::new(canvas), pointer, clips);
        });
        if self.opened.value() > 0.0 {
            painter.canvas.faded(self.opened.value(), |canvas| {
                self.draw_note(&mut Painter::new(canvas), pointer, has_focus);
            });
        }
    }

    /// The button for a new note. While there is one, it is a cross that closes it.
    fn draw_add(&self, painter: &mut Painter, pointer: &Pointer<Item>) {
        let ink = painter.ink;
        let area = painter.canvas.on_pixels(&self.layout.add);
        let radius = area.h / 2.0;
        painter.canvas.fill(&area, radius, ink.film);
        painter.canvas.rim(&area, radius, Rim::Control);
        if let Some(is_pressed) = pointer.on(Item::Add) {
            painter.highlight(&area, radius, is_pressed);
        }
        let (x, y) = (area.center_x(), area.center_y());
        let square = painter.square(x, y, 16.0);
        let turned = Matrix3x2::rotation_around(45.0 * self.opened.value(), Vector2 { X: x, Y: y });
        painter.canvas.transformed(turned, |canvas| {
            canvas.symbol(Symbol::Plus, &square, ink.primary);
        });
    }

    fn draw_note(&self, painter: &mut Painter, pointer: &Pointer<Item>, has_focus: bool) {
        let layout = &self.layout;
        let nothing = Note::default(); // It is closed, and fades away.
        let note = self.note.as_ref().unwrap_or(&nothing);
        let state = (
            has_focus && self.is_writing(),
            pointer.on(Item::Note).is_some(),
        );
        note.draw(painter, &layout.note, &layout.note_text(), state);
        let share = if note.is_empty() { DISABLED } else { 1.0 };
        painter.canvas.faded(share, |canvas| {
            let on = pointer.on(Item::Do(Choice::SaveNote));
            Painter::new(canvas).capsule(&layout.save, SAVE, on);
        });
    }

    fn draw_header(&self, painter: &mut Painter, pointer: &Pointer<Item>) {
        let (layout, ink, s) = (&self.layout, painter.ink, painter.s);
        let track = painter.canvas.on_pixels(&layout.track);
        painter.canvas.recess(&track, track.h / 2.0);
        let pill = painter.canvas.on_pixels(&layout.tab(self.slide.value()));
        let is_pressed = pointer.on(Item::Tab(self.tab)) == Some(true);
        painter.highlight(&pill, pill.h / 2.0, is_pressed);
        for tab in Tab::ALL {
            let area = layout.tab(tab.place() as f32);
            let is_on = tab == self.tab || pointer.on(Item::Tab(tab)).is_some();
            let color = if is_on { ink.primary } else { ink.secondary };
            let square = painter.square(area.center_x(), area.center_y(), 18.0);
            painter.canvas.symbol(tab.symbol(), &square, color);
        }

        let gifs = &layout.gifs;
        painter.capsule(gifs, "", pointer.on(Item::Do(Choice::OpenGifs)));
        let text = RectF::new(gifs.x + 13.0 * s, gifs.y, gifs.w, gifs.h);
        let (style, start) = (TextStyle::Caption, TextAlign::Leading);
        painter.canvas.text(GIF, &text, style, start, ink.primary);
        let arrow = painter.square(gifs.right() - 17.0 * s, gifs.center_y(), 13.0);
        painter.canvas.symbol(Symbol::ArrowOut, &arrow, ink.primary);
    }

    /// The title of the history with its buttons.
    fn draw_title(&self, painter: &mut Painter, pointer: &Pointer<Item>) {
        let (layout, ink, s) = (&self.layout, painter.ink, painter.s);
        let start = TextAlign::Leading;
        painter.label("Clipboard", &layout.title, start, ink.primary);
        let is_asking = self.armed.is_on(0);
        let [clear, pick] = layout.buttons(is_asking);
        painter.capsule(&pick, "", pointer.on(Item::Do(Choice::PickColor)));
        let icon = painter.square(pick.x + 18.0 * s, pick.center_y(), 16.0);
        painter
            .canvas
            .symbol(Symbol::Eyedropper, &icon, ink.primary);
        let left = pick.x + 30.0 * s;
        let text = RectF::new(left, pick.y, pick.right() - left, pick.h);
        let style = TextStyle::Caption;
        painter
            .canvas
            .text(PICK_COLOR, &text, style, start, ink.primary);
        if is_asking {
            return painter.capsule_on_accent(&clear, CLEAR_PINS, theme::ACCENT_RED);
        }
        // It stays where it is, so that a second click on it hits nothing else.
        let share = if self.history.is_empty() {
            DISABLED
        } else {
            1.0
        };
        painter.canvas.faded(share, |canvas| {
            let on = pointer.on(Item::Do(Choice::Clear));
            Painter::new(canvas).capsule(&clear, CLEAR, on);
        });
    }
}

// ----- window -------------------------------------------------------------

pub struct ClipboardPopover {
    /// `None` while it is closed.
    page: Option<Page>,
    /// It stays when the popover closes, but not when the dock ends.
    recent: Recent,
    stamps: Stamps,
    window: PopoverWindow,
}

/// How wide the name of a section is.
fn measure(renderer: &mut Renderer) -> impl FnMut(&str) -> f32 + '_ {
    move |text| renderer.measure(text, TextStyle::Caption)
}

/// The size of a picture that is as sharp as this scale and the DPI allow, in pixels.
pub fn thumbnail_room(scale: f32) -> (u32, u32) {
    let pixels = |length: f32| (length * scale).ceil() as u32;
    let (width, height) = history::THUMBNAIL;
    (pixels(width), pixels(height))
}

impl ClipboardPopover {
    pub fn new(queue: Rc<EventQueue>) -> Result<Self> {
        Ok(Self {
            page: None,
            recent: Recent::default(),
            stamps: Stamps::default(),
            window: PopoverWindow::new(Surface::Clipboard, queue)?,
        })
    }

    pub fn window(&self) -> &PopoverWindow {
        &self.window
    }

    /// Opens the popover with what was copied, or moves it. The caller renders it next.
    pub fn show(
        &mut self,
        renderer: &mut Renderer,
        place: &Placement,
        clips: &ClipboardState,
    ) -> Result<()> {
        let layout = Layout::new(place);
        let scaled = Placement {
            scale: layout.scale,
            ..*place
        };
        let rect = place.rect(layout.pane.w, layout.pane.h);
        self.window.open(renderer, &scaled, &rect)?;
        if !matches!(&self.page, Some(page) if page.layout == layout) {
            let mut page = Page::new(layout, place.monitor.dpi_scale());
            page.pointer = self.window.cursor();
            page.fill(clips);
            page.height.snap_to(page.height.target());
            self.page = Some(page);
        }
        self.update(clips);
        Ok(())
    }

    /// Nothing of it is left, neither a text nor a picture on the GPU.
    pub fn hide(&mut self) {
        self.page = None;
        self.stamps.close();
        self.window.hide();
    }

    /// Something was copied, pinned or deleted.
    pub fn update(&mut self, clips: &ClipboardState) {
        let Some(page) = &mut self.page else {
            return;
        };
        page.fill(clips);
        // Another row may be below the pointer now.
        if page.buttons.hovered().is_some() {
            self.follow_pointer(false);
        }
        if let Some(page) = &self.page {
            self.window.limit_to(&page.extent());
        }
    }

    /// Whether it shows what was copied, which can be copied again with a key.
    pub fn shows_clips(&self) -> bool {
        let page = self.page.as_ref();
        page.is_some_and(|page| page.tab == Tab::Clipboard)
    }

    /// The note that the user has typed so far.
    pub fn note(&self) -> Option<&str> {
        let note = self.page.as_ref()?.note.as_ref()?;
        Some(note.text())
    }

    /// The note is the first clip now.
    pub fn note_saved(&mut self, clips: &ClipboardState) {
        if let Some(page) = &mut self.page {
            page.history.end_search(clips);
            page.end_note();
            page.fill(clips);
            page.history.choose_first();
        }
    }

    /// Returns whether there was a note that is gone now.
    pub fn cancel_note(&mut self) -> bool {
        let page = self.page.as_mut();
        page.is_some_and(|page| page.shelf.is_none() && page.end_note())
    }

    /// Offers it first the next time.
    pub fn remember(&mut self, catalog: Catalog, item: catalog::Item) {
        self.recent.remember(catalog, item);
    }

    /// Something else may be below the pointer, although it rests. `is_scrolled` tells that
    /// the user has done that with it.
    fn follow_pointer(&mut self, is_scrolled: bool) -> bool {
        let pointer = self.page.as_ref().and_then(|page| page.pointer);
        let on = pointer.and_then(|(x, y)| self.hit_test(x, y));
        let page = self.page.as_mut();
        page.is_some_and(|page| page.mark(on, is_scrolled))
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

    /// Returns what was clicked, unless it only concerns the popover itself.
    pub fn release(
        &mut self,
        renderer: &mut Renderer,
        x: i32,
        y: i32,
        clips: &ClipboardState,
    ) -> Option<Choice> {
        let on = self.hit_test(x, y);
        let page = self.page.as_mut()?;
        let clicked = page.buttons.release(on)?;
        page.hold();
        match clicked {
            Item::Do(Choice::Clear) => return page.clear(Instant::now()),
            Item::Do(choice) => {
                if let Some(id) = clip_of(Item::Do(choice)) {
                    page.history.choose(id);
                }
                return Some(choice);
            }
            // It is only chosen. Nobody copies something by accident.
            Item::Row(id) => page.history.choose(id),
            Item::Cell(cell) => return page.shelf.as_ref()?.choice(cell),
            Item::Tab(tab) => page.turn_to(tab, &self.recent, measure(renderer)),
            Item::Section(section) => {
                if page.shelf.as_ref()?.is_searching() {
                    // The sections have to be there first.
                    page.lay_out_shelf(&self.recent, measure(renderer));
                }
                page.shelf.as_mut()?.show_section(section);
            }
            Item::Add if page.note.is_some() => drop(page.end_note()),
            Item::Add => {
                page.begin_note();
                self.start_typing();
            }
            Item::Note => {
                page.is_writing = true;
                self.start_typing();
            }
            Item::Search => {
                page.is_writing = false;
                self.start_typing();
            }
            Item::Erase => {
                page.lay_out_shelf(&self.recent, measure(renderer));
                page.history.end_search(clips);
                page.fit();
            }
        }
        None
    }

    /// Returns whether something looks different.
    pub fn left(&mut self) -> bool {
        self.page.as_mut().is_some_and(Page::left)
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
        page.is_some_and(|page| page.wheel(notches))
    }

    /// The app in front gets the focus back as soon as the popover closes.
    fn start_typing(&mut self) {
        self.window.take_focus();
    }

    /// Follows the arrow keys and Tab, and returns what the others ask for.
    pub fn key(&mut self, renderer: &mut Renderer, key: Key) -> Option<Choice> {
        let page = self.page.as_mut()?;
        page.is_wheeled = false;
        page.is_held = false;
        // Whoever types would expect something else of these two arrows.
        let is_typing = page.is_writing() || page.history.is_searching();
        let turns_to = match key {
            Key::Tab => Some(page.tab.beside(true)),
            Key::BackTab => Some(page.tab.beside(false)),
            Key::Left | Key::Right if page.shelf.is_none() && !is_typing => {
                Some(page.tab.beside(key == Key::Right))
            }
            _ => None,
        };
        if let Some(tab) = turns_to {
            page.turn_to(tab, &self.recent, measure(renderer));
            return None;
        }
        if page.is_writing() {
            let has_text = page.note.as_ref().is_some_and(|note| !note.is_empty());
            return (key == Key::Enter && has_text).then_some(Choice::SaveNote);
        }
        let reply = match &mut page.shelf {
            Some(shelf) => shelf.key(key),
            None => page.history.key(key),
        };
        match reply {
            Reply::Nothing => None,
            Reply::Choose(choice) => Some(choice),
            Reply::Search => {
                self.start_typing();
                None
            }
        }
    }

    /// Adds a typed letter to a note or to the search. Returns whether something looks
    /// different.
    pub fn typed(&mut self, c: char, clips: &ClipboardState) -> bool {
        self.insert(c.encode_utf8(&mut [0; 4]), clips)
    }

    fn insert(&mut self, text: &str, clips: &ClipboardState) -> bool {
        let page = self.page.as_mut();
        page.is_some_and(|page| page.insert(text, clips))
    }

    /// A key that went down while the popover has the focus. Returns what it means for the
    /// rest of the popover, unless it only changes the typed text.
    pub fn edit(
        &mut self,
        renderer: &mut Renderer,
        press: KeyPress,
        clips: &ClipboardState,
    ) -> Option<Key> {
        if clipboard::is_paste(press) {
            let text = clipboard::text(self.window.hwnd()).unwrap_or_default();
            self.insert(&text, clips);
            return None;
        }
        Some(match VIRTUAL_KEY(press.code) {
            VK_ESCAPE => Key::Escape,
            VK_F4 if press.alt => Key::Escape,
            // Whoever holds the key has already chosen something with it.
            VK_RETURN if press.is_repeated => return None,
            VK_RETURN => Key::Enter,
            VK_TAB if press.shift => Key::BackTab,
            VK_TAB => Key::Tab,
            VK_UP => Key::Up,
            VK_DOWN => Key::Down,
            VK_LEFT => Key::Left,
            VK_RIGHT => Key::Right,
            VK_DELETE => Key::Delete,
            VK_C if press.ctrl && !press.alt && !press.shift => Key::Copy,
            VK_BACK => {
                let page = self.page.as_mut()?;
                let Some(shelf) = &mut page.shelf else {
                    page.delete(press.ctrl, clips);
                    return None;
                };
                let (_, is_empty) = shelf.delete(press.ctrl);
                if is_empty {
                    page.lay_out_shelf(&self.recent, measure(renderer));
                }
                return None;
            }
            _ => return None,
        })
    }

    pub fn needs_animation_tick(&self) -> bool {
        let page = self.page.as_ref();
        self.window.needs_animation_tick()
            || page.is_some_and(Page::is_moving)
            || self.stamps.is_waiting()
    }

    pub fn tick(&mut self, dt: f32) {
        self.window.tick(dt);
        let Some(page) = &mut self.page else {
            return;
        };
        let (scrolls, grows) = (page.list().is_moving(), !page.height.is_settled());
        page.tick(dt);
        if scrolls && page.is_wheeled {
            self.follow_pointer(true);
        } else if grows && page.buttons.hovered().is_some() {
            self.follow_pointer(false);
        }
    }

    /// Draws a frame. Does nothing while the popover is closed.
    pub fn render(&mut self, renderer: &mut Renderer, clips: &ClipboardState) -> Result<()> {
        let has_focus = self.window.has_focus();
        let Some(page) = &self.page else {
            return Ok(());
        };
        let font = TextStyle::Emoji.size() * page.layout.scale * self.window.dpi_scale();
        let shelf = page.shelf.as_ref();
        let (in_sight, soon) = shelf.map(Shelf::pictures).unwrap_or_default();
        self.stamps.prepare(renderer, font, &in_sight, &soon);
        let stamps = &self.stamps;
        let glass = Glass {
            rect: page.pane(),
            radius: theme::PANE_RADIUS * page.layout.scale,
            tint: renderer.style().popover(),
            rim: Rim::Control,
        };
        self.window.limit_to(&page.extent());
        self.window.render(renderer, &[glass], |canvas| {
            page.draw(&mut Painter::new(canvas), &glass, clips, stamps, has_focus);
        })
    }
}

#[cfg(test)]
mod tests {
    use super::history::tests::{clips, image, wide};
    use super::*;
    use crate::platform::{live_test_lock, OleGuard};
    use crate::ui::popover::tests::place;
    use std::time::{Duration, SystemTime};
    use windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow;

    fn page(state: &ClipboardState) -> Page {
        let mut page = Page::new(Layout::new(&place(96, 1200, 1.0)), 1.0);
        page.fill(state);
        settle(&mut page);
        page
    }

    fn settle(page: &mut Page) {
        for _ in 0..300 {
            page.tick(1.0 / 60.0);
        }
        assert!(!page.is_moving());
    }

    #[test]
    fn everything_has_a_place_of_its_own() {
        for scale in [1.0, 1.4] {
            let layout = Layout::new(&place(96, 1600, scale));
            assert_eq!(layout.scale, scale);
            assert!((layout.pane.w - 380.0 * scale).abs() < 0.01);
            assert!((layout.pane.h - 444.0 * scale).abs() < 0.01);
            let Layout {
                track,
                gifs,
                title,
                field,
                add,
                note,
                save,
                shelf,
                pane,
                ..
            } = layout;
            let ([clear, pick], [wide_clear, moved]) =
                (layout.buttons(false), layout.buttons(true));
            let (history, below) = (layout.history(pane.h, false), layout.history(pane.h, true));
            let parts = [track, gifs, title, field, add, note, save, clear, pick];
            let lists = [history, below, shelf.field, shelf.names, shelf.list];
            for part in parts.into_iter().chain(lists).chain([wide_clear, moved]) {
                assert_eq!(pane.union(part), pane, "{part:?}");
            }
            let tabs = [0.0, 1.0, 2.0, 3.0].map(|tab| layout.tab(tab));
            assert!(tabs
                .windows(2)
                .all(|pair| pair[0].right() <= pair[1].x + 0.01));
            assert!(tabs.iter().all(|tab| track.union(*tab) == track));
            assert!(track.right() < gifs.x);
            // The field is in the same line on every tab, with a button for a note beside it.
            assert_eq!((field.y, field.h), (shelf.field.y, shelf.field.h));
            assert!(field.right() < add.x && (add.right() - shelf.field.right()).abs() < 0.01);
            // The question needs more room than the word, and pushes only its neighbor.
            assert!(title.right() < moved.x && moved.right() < wide_clear.x);
            assert!(pick.right() < clear.x && wide_clear.x < clear.x);
            assert!((wide_clear.right() - clear.right()).abs() < 0.01);
            // From top to bottom, on both kinds of tabs.
            assert!(track.bottom() < field.y && field.bottom() < title.y);
            assert!(clear.bottom() < history.y && clear.bottom() < note.y);
            assert!(note.bottom() < below.y);
            assert!(note.x < save.x && save.right() < note.right());
            assert!(note.y < save.y && save.bottom() < note.bottom());
            assert!(layout.note_text().right() < save.x);
            assert!(shelf.field.bottom() < shelf.names.y && shelf.names.bottom() < shelf.list.y);
            assert!((history.bottom() - shelf.list.bottom()).abs() < 0.01);
            assert!((history.bottom() - below.bottom()).abs() < 0.01);
        }
    }

    #[test]
    fn the_popover_stays_out_of_nusas_zone() {
        for dpi in [96, 120, 144] {
            for height in [1600, 1200, 1080, 900] {
                for scale in [1.0, 1.4] {
                    let place = place(dpi, height, scale);
                    let layout = Layout::new(&place);
                    let rect = place.rect(layout.pane.w, layout.pane.h);
                    assert!(rect.y >= 240.0, "{height} px, {dpi} dpi: {rect:?}");
                    assert_eq!(rect.bottom(), place.bottom);
                    assert!((rect.center_x() - place.anchor_x).abs() < 0.01);
                }
            }
            let layout = Layout::new(&place(dpi, 1200, 1.0));
            assert_eq!(layout.scale, 1.0, "it is less high, but nothing is smaller");
        }
    }

    #[test]
    fn the_tabs_follow_one_another() {
        let mut tab = Tab::Clipboard;
        for expected in [Tab::Emoji, Tab::Kaomoji, Tab::Symbols, Tab::Clipboard] {
            assert_eq!(expected.beside(false), tab);
            tab = tab.beside(true);
            assert_eq!(tab, expected);
        }
        let catalogs: Vec<_> = Tab::ALL.into_iter().filter_map(Tab::catalog).collect();
        assert_eq!(catalogs, Catalog::ALL);
    }

    #[test]
    fn each_tab_has_its_own_controls() {
        let state = clips(9);
        let mut page = page(&state);
        let layout = page.layout;
        let [clear, pick] = layout.buttons(false);
        let on = |page: &Page, rect: &RectF| page.hit_test(rect.center_x(), rect.center_y());
        assert_eq!(on(&page, &pick), Some(Item::Do(Choice::PickColor)));
        assert_eq!(on(&page, &clear), Some(Item::Do(Choice::Clear)));
        assert_eq!(on(&page, &layout.add), Some(Item::Add));
        assert_eq!(on(&page, &layout.title), None);
        for tab in Tab::ALL.into_iter().rev() {
            page.turn_to(tab, &Recent::default(), wide);
            settle(&mut page);
            // The header and the field are the same everywhere.
            for other in Tab::ALL {
                let area = layout.tab(other.place() as f32);
                assert_eq!(on(&page, &area), Some(Item::Tab(other)));
            }
            let gifs = Some(Item::Do(Choice::OpenGifs));
            assert_eq!(on(&page, &layout.gifs), gifs);
            assert_eq!(on(&page, &layout.field), Some(Item::Search));
            assert_eq!(page.shelf.is_some(), tab != Tab::Clipboard);
            assert_eq!(
                on(&page, &layout.add) == Some(Item::Add),
                tab == Tab::Clipboard
            );
        }
        assert_eq!(on(&page, &pick), Some(Item::Do(Choice::PickColor)));
        assert_eq!(page.slide.target(), 0.0);
    }

    #[test]
    fn without_any_text_there_is_nothing_to_clear() {
        let page = page(&ClipboardState::default());
        let top = page.pane().y;
        let [clear, pick] = page.layout.buttons(false);
        let on = |rect: &RectF| page.hit_test(rect.center_x(), top + rect.center_y());
        assert_eq!(on(&clear), None);
        assert_eq!(on(&pick), Some(Item::Do(Choice::PickColor)));
    }

    /// One or two texts leave no empty space below them. The lower edge stays where it is.
    #[test]
    fn the_pane_is_as_high_as_its_texts_need_it() {
        let full = 444.0;
        for (count, height) in [(0, 252.0), (1, 174.0), (2, 224.0), (6, 424.0), (7, full)] {
            let mut page = page(&clips(count));
            let pane = page.pane();
            assert_eq!((pane.h, pane.bottom()), (height, full), "{count} texts");
            assert_eq!(page.extent(), pane);
            page.turn_to(Tab::Emoji, &Recent::default(), wide);
            assert_eq!(page.extent().h, full, "it takes the room at once");
            settle(&mut page);
            assert_eq!(page.pane().h, full, "the shelves have enough for all of it");
            page.turn_to(Tab::Clipboard, &Recent::default(), wide);
            settle(&mut page);
            assert_eq!(page.pane(), pane);
        }
    }

    /// Whoever deletes one row after the other must not hit something else all at once.
    #[test]
    fn nothing_moves_below_a_pointer_that_clicks() {
        let mut state = clips(4);
        let mut page = page(&state);
        let before = page.pane();
        page.moved((300, 200), None);
        for _ in 0..4 {
            page.hold();
            let last = state.clips()[0].id;
            state.delete(last);
            page.fill(&state);
            settle(&mut page);
            assert_eq!(page.pane(), before);
        }
        assert!(page.left(), "it gets lower as soon as the pointer is gone");
        settle(&mut page);
        assert_eq!(page.pane().h, 252.0);
        assert!(!page.left());

        // More rows still get their room, and another tab does not wait.
        page.hold();
        page.fill(&clips(6));
        settle(&mut page);
        assert_eq!(page.pane().h, 424.0);
        page.fill(&clips(1));
        assert_eq!(page.height.target(), 252.0, "as low as at the click");
        page.turn_to(Tab::Emoji, &Recent::default(), wide);
        page.turn_to(Tab::Clipboard, &Recent::default(), wide);
        assert_eq!(page.height.target(), 174.0);
    }

    #[test]
    fn the_field_stays_in_place_during_a_search() {
        let state = clips(5);
        let mut page = page(&state);
        let before = page.pane();
        for letter in ["t", "e", "x", "t", " ", "3"] {
            assert!(page.insert(letter, &state));
            settle(&mut page);
            assert_eq!(page.pane(), before, "{letter}");
        }
        assert_eq!(page.history.length(), 50.0);
        page.delete(true, &state);
        page.delete(true, &state);
        assert!(!page.history.is_searching());
        // Without a search, it follows the list again.
        page.fill(&clips(2));
        settle(&mut page);
        assert_eq!(page.pane().h, 224.0);
    }

    #[test]
    fn a_note_opens_above_the_list_and_takes_all_letters() {
        let state = clips(2);
        let mut page = page(&state);
        let layout = page.layout;
        let row = |page: &Page| page.pane().y + layout.history(0.0, page.note.is_some()).y;
        let before = row(&page);
        page.begin_note();
        assert!(page.is_writing());
        settle(&mut page);
        assert_eq!(page.pane().h, 264.0);
        assert_eq!(row(&page), before, "the rows stay where they are");
        let on = |page: &Page, rect: &RectF| {
            let top = page.pane().y;
            page.hit_test(rect.center_x(), top + rect.center_y())
        };
        assert_eq!(on(&page, &layout.save), Some(Item::Note), "nothing to save");
        for letter in ["b", "u", "y"] {
            assert!(page.insert(letter, &state));
        }
        assert_eq!(on(&page, &layout.save), Some(Item::Do(Choice::SaveNote)));
        assert_eq!(on(&page, &layout.note_text()), Some(Item::Note));
        assert_eq!(page.note.as_ref().map(Note::text), Some("buy"));
        assert!(!page.history.is_searching());
        page.delete(false, &state);
        assert_eq!(page.note.as_ref().map(Note::text), Some("bu"));

        // The other field takes the letters while the user is there.
        page.is_writing = false;
        assert!(page.insert("text", &state) && page.history.is_searching());
        page.is_writing = true;
        // So does the one of another tab, and the note is still there after that.
        page.turn_to(Tab::Symbols, &Recent::default(), wide);
        assert!(!page.is_writing() && page.insert("arrow", &state));
        page.turn_to(Tab::Clipboard, &Recent::default(), wide);
        assert_eq!(page.note.as_ref().map(Note::text), Some("bu"));
        assert!(page.is_writing() && page.end_note() && !page.end_note());
    }

    /// After a start, there is nothing but pins. One click must not take them away.
    #[test]
    fn pins_need_a_second_click_to_go() {
        let mut state = clips(3);
        let mut page = page(&state);
        let now = Instant::now();
        let later = |ms: u64| now + Duration::from_millis(ms);
        assert_eq!(page.clear(now), Some(Choice::Clear));
        assert_eq!(
            page.clear(later(900)),
            Some(Choice::Clear),
            "nothing to ask"
        );

        let id = state.clips()[1].id;
        state.toggle_pin(id);
        page.fill(&state);
        assert_eq!(page.clear(now), Some(Choice::Clear));
        assert!(page.armed.is_on(0), "it asks about the pin at once");
        state.clear();
        page.fill(&state);
        // A double click is no answer.
        assert_eq!(page.clear(later(150)), None);
        assert_eq!(page.clear(later(900)), Some(Choice::ClearPins));

        assert_eq!(page.clear(later(2000)), None, "only a pin: it asks first");
        assert!(page.armed.is_on(0));
        let clear = Some(Item::Do(Choice::Clear));
        page.moved((1, 1), clear);
        assert!(page.armed.is_on(0), "the pointer is still there");
        assert!(page.moved((2, 2), None), "it looks different again");
        assert!(!page.armed.is_on(0));
        assert_eq!(page.clear(later(9000)), None);
    }

    #[test]
    fn a_pointer_that_rests_chooses_nothing() {
        let state = clips(5);
        let ids: Vec<_> = state.clips().iter().map(|clip| clip.id).collect();
        let mut page = page(&state);
        let on = |index: usize| Some(Item::Row(ids[index]));
        let copy = |index: usize| Reply::Choose(Choice::Copy(ids[index]));
        let chosen = |page: &mut Page| page.history.key(Key::Enter);
        page.pointer = Some((50, 200));
        assert!(!page.moved((50, 200), on(3)));
        assert_eq!(chosen(&mut page), copy(0));
        assert!(page.moved((50, 201), on(3)));
        assert_eq!(chosen(&mut page), copy(3));
        // On its way to a button in the header, it does not change the choice.
        page.moved((50, 20), Some(Item::Do(Choice::Clear)));
        assert_eq!(chosen(&mut page), copy(3));
        // Nor if a row moves below it, because something else was deleted.
        assert!(page.mark(on(1), false), "but it is marked");
        assert_eq!(chosen(&mut page), copy(3));
        page.history.key(Key::Up);
        assert_eq!(chosen(&mut page), copy(2), "the keys go on from there");
    }

    #[test]
    fn a_thumbnail_is_as_large_as_the_monitor_needs_it() {
        assert_eq!(thumbnail_room(1.0), (150, 54));
        assert_eq!(thumbnail_room(1.5), (225, 81));
    }

    #[test]
    fn every_label_has_enough_room() {
        let _live = live_test_lock();
        let _ole = OleGuard::new().unwrap();
        let mut renderer = Renderer::new().unwrap();
        let layout = Layout::new(&place(96, 1200, 1.0));
        let ([clear, pick], [ask, _]) = (layout.buttons(false), layout.buttons(true));
        let hint = layout.field.w - 32.0 - 10.0 - 5.0;
        for (text, style, room) in [
            ("Clipboard", TextStyle::Label, layout.title.w),
            (PICK_COLOR, TextStyle::Caption, pick.w - 30.0 - 10.0),
            (CLEAR, TextStyle::Caption, clear.w - 20.0),
            (CLEAR_PINS, TextStyle::Caption, ask.w - 18.0),
            (SAVE, TextStyle::Caption, layout.save.w - 20.0),
            (Note::HINT, TextStyle::Label, layout.note_text().w - 5.0),
            ("Search clipboard & notes...", TextStyle::Label, hint),
            (GIF, TextStyle::Caption, layout.gifs.w - 13.0 - 24.0),
        ] {
            let width = renderer.measure(text, style);
            assert!(width <= room, "{text}: {width} of {room}");
        }
    }

    fn key(code: VIRTUAL_KEY) -> KeyPress {
        KeyPress {
            code: code.0,
            ..KeyPress::default()
        }
    }

    #[test]
    fn keys_mean_the_same_with_the_focus_and_without_it() {
        let _live = live_test_lock();
        let _ole = OleGuard::new().unwrap();
        let mut renderer = Renderer::new().unwrap();
        let mut popover = ClipboardPopover::new(Rc::default()).unwrap();
        let mut state = clips(2);
        state.copy(image(300, 200), SystemTime::now());
        let newest = state.clips()[0].id;
        let place = place(96, 1200, 1.0);
        popover.show(&mut renderer, &place, &state).unwrap();
        assert!(popover.shows_clips());
        let with = |press: KeyPress, ctrl: bool, shift: bool| KeyPress {
            ctrl,
            shift,
            ..press
        };
        for (press, expected) in [
            (key(VK_ESCAPE), Some(Key::Escape)),
            (key(VK_TAB), Some(Key::Tab)),
            (with(key(VK_TAB), false, true), Some(Key::BackTab)),
            (key(VK_RETURN), Some(Key::Enter)),
            (with(key(VK_C), true, false), Some(Key::Copy)),
            (key(VK_C), None),
            (key(VK_BACK), None),
            (key(VK_F4), None),
        ] {
            assert_eq!(popover.edit(&mut renderer, press, &state), expected);
        }
        for key in [Key::Enter, Key::Copy] {
            let choice = popover.key(&mut renderer, key);
            assert_eq!(choice, Some(Choice::Copy(newest)));
        }

        assert_eq!(popover.key(&mut renderer, Key::Right), None);
        assert!(!popover.shows_clips());
        assert_eq!(popover.key(&mut renderer, Key::Copy), None);
        for letter in ['a', 'p', 'i'] {
            assert!(popover.typed(letter, &state));
        }
        let choice = popover.key(&mut renderer, Key::Enter);
        assert_eq!(choice, Some(Choice::Insert(Catalog::Emoji, "🔥")));
        popover.render(&mut renderer, &state).unwrap();
        for _ in 0..3 {
            popover.edit(&mut renderer, key(VK_BACK), &state);
        }
        let choice = popover.key(&mut renderer, Key::Enter);
        assert_eq!(choice, Some(Choice::Insert(Catalog::Emoji, "😀")));

        popover.remember(Catalog::Emoji, "👍");
        popover.hide();
        popover.show(&mut renderer, &place, &state).unwrap();
        let choice = popover.key(&mut renderer, Key::Enter);
        assert_eq!(
            choice,
            Some(Choice::Copy(newest)),
            "it opens with the first tab"
        );
        popover.key(&mut renderer, Key::Tab);
        let choice = popover.key(&mut renderer, Key::Enter);
        assert_eq!(choice, Some(Choice::Insert(Catalog::Emoji, "👍")));
    }

    /// From the button to the first row, without a pointer that is really there.
    #[test]
    fn a_note_is_typed_saved_and_shown() {
        let _live = live_test_lock();
        let _ole = OleGuard::new().unwrap();
        let mut renderer = Renderer::new().unwrap();
        let mut popover = ClipboardPopover::new(Rc::default()).unwrap();
        let mut state = clips(3);
        popover
            .show(&mut renderer, &place(96, 1200, 1.0), &state)
            .unwrap();
        assert_eq!(popover.note(), None);
        assert!(!popover.cancel_note());
        // Something is searched, which the note does not have to fit to.
        assert!(popover.typed('2', &state));
        popover.page.as_mut().unwrap().begin_note();
        popover.render(&mut renderer, &state).unwrap();
        assert_eq!(popover.key(&mut renderer, Key::Enter), None, "it is empty");
        assert!(popover.cancel_note() && popover.note().is_none());

        popover.page.as_mut().unwrap().begin_note();
        for letter in "milk".chars() {
            assert!(popover.typed(letter, &state));
        }
        for key in [Key::Copy, Key::Delete, Key::Left, Key::Down] {
            assert_eq!(popover.key(&mut renderer, key), None);
        }
        assert_eq!(popover.note(), Some("milk"));
        let choice = popover.key(&mut renderer, Key::Enter);
        assert_eq!(choice, Some(Choice::SaveNote));
        let id = state.add_note("milk", SystemTime::now()).unwrap();
        popover.note_saved(&state);
        assert_eq!(popover.note(), None);
        popover.render(&mut renderer, &state).unwrap();
        let choice = popover.key(&mut renderer, Key::Enter);
        assert_eq!(choice, Some(Choice::Copy(id)), "it is the chosen one");
        popover.hide();
    }

    #[test]
    fn opening_it_again_takes_no_more_video_memory() {
        let _live = live_test_lock();
        let _ole = OleGuard::new().unwrap();
        let mut renderer = Renderer::new().unwrap();
        let mut popover = ClipboardPopover::new(Rc::default()).unwrap();
        let state = ClipboardState::default();
        let place = place(96, 1200, 1.0);
        let mut open_and_close = |times: usize| {
            for _ in 0..times {
                popover.show(&mut renderer, &place, &state).unwrap();
                popover.key(&mut renderer, Key::Tab);
                popover.render(&mut renderer, &state).unwrap();
                while popover.stamps.is_waiting() {
                    popover.render(&mut renderer, &state).unwrap();
                }
                popover.hide();
            }
            renderer.trim();
            renderer.video_memory()
        };
        let first = open_and_close(2);
        let later = open_and_close(30);
        // The emoji alone need 1 MB each time.
        assert!(later < first + 2_000_000, "{first} bytes, then {later}");
    }

    #[test]
    fn a_closed_popover_keeps_nothing() {
        let _live = live_test_lock();
        let _ole = OleGuard::new().unwrap();
        let mut renderer = Renderer::new().unwrap();
        let mut popover = ClipboardPopover::new(Rc::default()).unwrap();
        let mut state = clips(5);
        state.copy(image(800, 500), SystemTime::now());
        // SAFETY: no preconditions.
        let foreground = || unsafe { GetForegroundWindow() };
        let before = foreground();
        for _ in 0..2 {
            assert!(!popover.window().has_gpu_resources());
            popover.render(&mut renderer, &state).unwrap(); // No effect.
            let place = place(96, 1200, 1.0);
            popover.show(&mut renderer, &place, &state).unwrap();
            for _ in Tab::ALL {
                popover.render(&mut renderer, &state).unwrap();
                popover.key(&mut renderer, Key::Tab);
            }
            assert!(popover.window().is_open() && popover.window().has_gpu_resources());
            assert_eq!(foreground(), before, "it does not take the focus itself");
            popover.hide();
            assert!(!popover.window().is_open() && !popover.window().has_gpu_resources());
            assert!(popover.page.is_none(), "nor any text or picture");
            assert!(!popover.stamps.has_gpu_resources(), "nor any emoji");
        }
    }
}
