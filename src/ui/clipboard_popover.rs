//! What can be put into the app in front, on a pane of glass above the dock: what was
//! copied last, emoji, faces that are made of letters, and symbols.
//!
//! It does not take the focus, so what is chosen can be pasted into the same app right after
//! that. Only whoever clicks the field and wants to type gives it the focus for a while.
//! What was copied belongs to `core::clipboard_state`, and the rest to
//! `core::input_catalog`. This only shows it, and tells what the user wants to do with it.

mod history;
mod shelf;

use std::rc::Rc;

use windows::core::Result;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    VIRTUAL_KEY, VK_BACK, VK_DELETE, VK_DOWN, VK_ESCAPE, VK_F4, VK_LEFT, VK_RETURN, VK_RIGHT,
    VK_TAB, VK_UP,
};

use crate::core::animation::Spring1D;
use crate::core::clipboard_state::{ClipId, ClipboardState};
use crate::core::events::{Key, KeyPress, Surface};
use crate::core::geometry::RectF;
use crate::core::input_catalog::{self as catalog, Catalog, Recent};
use crate::platform::clipboard;
use crate::platform::window::{cursor_position, EventQueue};
use crate::ui::compositor::{Glass, Renderer, Rim, TextAlign, TextStyle};
use crate::ui::emoji::Stamps;
use crate::ui::icons_vec::Symbol;
use crate::ui::list::{List, Pointer};
use crate::ui::painter::Painter;
use crate::ui::popover::{Buttons, Placement, PopoverWindow};
use crate::ui::theme;
use history::History;
use shelf::{Places, Reply, Shelf};

/// What the user has asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Choice {
    /// Something that was copied before.
    Copy(ClipId),
    TogglePin(ClipId),
    Delete(ClipId),
    Clear,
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
    /// The field that is typed into, and the button that empties it.
    Search,
    Erase,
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
        _ => None,
    }
}

/// How much is left of a button that can do nothing.
const DISABLED: f32 = 0.45;

const PICK_COLOR: &str = "Pick color";
const CLEAR: &str = "Clear";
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
/// The line below the tabs: a title with its buttons, or the field.
const BAR: (f32, f32) = (52.0, 32.0);
const NAMES: (f32, f32) = (88.0, 24.0);
const BUTTON_HEIGHT: f32 = 26.0;
const GIF_WIDTH: f32 = 62.0;
const PICK_WIDTH: f32 = 98.0;
const CLEAR_WIDTH: f32 = 56.0;
const BUTTON_GAP: f32 = 6.0;

/// Where everything is, in window DIPs.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Layout {
    /// The scale of the popover, or less where the monitor is too low for that.
    scale: f32,
    pane: RectF,
    track: RectF,
    gifs: RectF,
    title: RectF,
    pick: RectF,
    clear: RectF,
    history: RectF,
    shelf: Places,
}

impl Layout {
    /// It has the same size on every tab, whatever is in it.
    fn new(place: &Placement) -> Self {
        let room = place.max_size().1 / place.scale - 1.0;
        let height = HEIGHT.min(room).max(LEAST_HEIGHT);
        let s = place.fit(WIDTH, height);
        let rect = |x: f32, y: f32, w: f32, h: f32| RectF::new(x * s, y * s, w * s, h * s);
        let tabs = Tab::ALL.len() as f32 * TAB.0 + 2.0 * TRACK_PAD;
        let track = rect(MARGIN, MARGIN, tabs, TAB.1 + 2.0 * TRACK_PAD);
        let end = WIDTH - MARGIN;
        let button = |right: f32, width: f32, middle: f32| {
            let y = middle - BUTTON_HEIGHT / 2.0;
            rect(right - width, y, width, BUTTON_HEIGHT)
        };
        let (header, bar) = (MARGIN + TRACK_PAD + TAB.1 / 2.0, BAR.0 + BAR.1 / 2.0);
        let pick_end = end - CLEAR_WIDTH - BUTTON_GAP;
        let left = INSET + TEXT_INSET;
        let list = |top: f32| rect(INSET, top, WIDTH - 2.0 * INSET, height - INSET - top);
        Self {
            scale: s,
            pane: rect(0.0, 0.0, WIDTH, height),
            track,
            gifs: button(end, GIF_WIDTH, header),
            title: rect(left, BAR.0, pick_end - PICK_WIDTH - left, BAR.1),
            pick: button(pick_end, PICK_WIDTH, bar),
            clear: button(end, CLEAR_WIDTH, bar),
            history: list(BAR.0 + BAR.1 + 4.0),
            shelf: Places {
                scale: s,
                field: rect(MARGIN, BAR.0, end - MARGIN, BAR.1),
                names: rect(INSET, NAMES.0, WIDTH - 2.0 * INSET, NAMES.1),
                list: list(NAMES.0 + NAMES.1 + 2.0),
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
}

// ----- page ---------------------------------------------------------------

struct Page {
    layout: Layout,
    tab: Tab,
    /// Where the pill is on its way to the tab, in tabs.
    slide: Spring1D,
    history: History,
    /// What the tab shows, unless it is the first one.
    shelf: Option<Shelf>,
    buttons: Buttons<Item>,
    /// Where the pointer was seen last, in pixels.
    pointer: Option<(i32, i32)>,
    /// The wheel moves the list below the pointer, and not a key.
    is_wheeled: bool,
}

impl Page {
    fn new(layout: Layout) -> Self {
        const SLIDE_OMEGA: f32 = 30.0;
        Self {
            layout,
            tab: Tab::Clipboard,
            slide: Spring1D::new(0.0, SLIDE_OMEGA, 0.004),
            history: History::new(layout.history, layout.scale),
            shelf: None,
            buttons: Buttons::default(),
            pointer: None,
            is_wheeled: false,
        }
    }

    fn turn_to(&mut self, tab: Tab, recent: &Recent, measure: impl FnMut(&str) -> f32) {
        if tab != self.tab {
            self.tab = tab;
            self.slide.set_target(tab.place() as f32);
            self.lay_out_shelf(recent, measure);
        }
    }

    /// Fills the shelf anew, without a search.
    fn lay_out_shelf(&mut self, recent: &Recent, measure: impl FnMut(&str) -> f32) {
        let new = |catalog| Shelf::new(catalog, self.layout.shelf, recent.of(catalog), measure);
        self.shelf = self.tab.catalog().map(new);
        self.is_wheeled = false;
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
        list || !self.slide.is_settled()
    }

    fn hit_test(&self, x: f32, y: f32) -> Option<Item> {
        let layout = &self.layout;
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
        if layout.pick.contains(x, y) {
            return Some(Item::Do(Choice::PickColor));
        }
        if !self.history.is_empty() && layout.clear.contains(x, y) {
            return Some(Item::Do(Choice::Clear));
        }
        self.history.hit_test(x, y)
    }

    /// Returns whether something looks different.
    fn mark(&mut self, on: Option<Item>) -> bool {
        let is_new = match (on, &mut self.shelf) {
            (Some(Item::Cell(cell)), Some(shelf)) => shelf.choose(cell),
            (Some(item), None) => clip_of(item).is_some_and(|id| self.history.choose(id)),
            _ => false,
        };
        self.buttons.moved(on) || is_new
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

    fn wheel(&mut self, notches: f32) -> bool {
        self.is_wheeled = true;
        match &mut self.shelf {
            Some(shelf) => shelf.wheel(notches),
            None => self.history.list().wheel(notches),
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
        self.draw_header(painter, &pointer);
        match &self.shelf {
            Some(shelf) => shelf.draw(painter, &pointer, has_focus, stamps),
            None => {
                self.history.draw(painter, &pointer, clips);
                self.draw_bar(painter, &pointer);
            }
        }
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
    fn draw_bar(&self, painter: &mut Painter, pointer: &Pointer<Item>) {
        let (layout, ink, s) = (&self.layout, painter.ink, painter.s);
        let start = TextAlign::Leading;
        painter.label("Clipboard", &layout.title, start, ink.primary);
        let pick = &layout.pick;
        painter.capsule(pick, "", pointer.on(Item::Do(Choice::PickColor)));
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
        // It stays where it is, so that a second click on it hits nothing else.
        let share = if self.history.is_empty() {
            DISABLED
        } else {
            1.0
        };
        painter.canvas.faded(share, |canvas| {
            let on = pointer.on(Item::Do(Choice::Clear));
            Painter::new(canvas).capsule(&layout.clear, CLEAR, on);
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

/// How wide a text of the history is.
fn measure(renderer: &mut Renderer, style: TextStyle) -> impl FnMut(&str) -> f32 + '_ {
    move |text| renderer.measure(text, style)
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
            let mut page = Page::new(layout);
            let bounds = self.window.bounds();
            page.pointer = cursor_position().map(|(x, y)| (x - bounds.left, y - bounds.top));
            self.page = Some(page);
        }
        self.update(renderer, clips);
        Ok(())
    }

    /// Nothing of it is left, neither a text nor a picture on the GPU.
    pub fn hide(&mut self) {
        self.page = None;
        self.stamps.close();
        self.window.hide();
    }

    /// Something was copied, pinned or deleted.
    pub fn update(&mut self, renderer: &mut Renderer, clips: &ClipboardState) {
        let Some(page) = &mut self.page else {
            return;
        };
        page.history
            .fill(clips, measure(renderer, TextStyle::Label));
        // Another row may be below the pointer now.
        if page.buttons.hovered().is_some() {
            self.follow_pointer();
        }
    }

    /// Offers it first the next time.
    pub fn remember(&mut self, catalog: Catalog, item: catalog::Item) {
        self.recent.remember(catalog, item);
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

    /// Returns what was clicked, unless it only concerns the popover itself.
    pub fn release(&mut self, renderer: &mut Renderer, x: i32, y: i32) -> Option<Choice> {
        let on = self.hit_test(x, y);
        let page = self.page.as_mut()?;
        match page.buttons.release(on)? {
            Item::Do(choice) => return Some(choice),
            Item::Cell(cell) => return page.shelf.as_ref()?.choice(cell),
            Item::Tab(tab) => {
                let measure = measure(renderer, TextStyle::Caption);
                page.turn_to(tab, &self.recent, measure);
            }
            Item::Section(section) => {
                if page.shelf.as_ref()?.is_searching() {
                    // The sections have to be there first.
                    page.lay_out_shelf(&self.recent, measure(renderer, TextStyle::Caption));
                }
                page.shelf.as_mut()?.show_section(section);
            }
            Item::Search => self.start_typing(),
            Item::Erase => {
                page.lay_out_shelf(&self.recent, measure(renderer, TextStyle::Caption));
            }
        }
        None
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
        let turns_to = match (key, &page.shelf) {
            (Key::Tab, _) | (Key::Right, None) => Some(page.tab.beside(true)),
            (Key::BackTab, _) | (Key::Left, None) => Some(page.tab.beside(false)),
            _ => None,
        };
        if let Some(tab) = turns_to {
            let measure = measure(renderer, TextStyle::Caption);
            page.turn_to(tab, &self.recent, measure);
            return None;
        }
        let Some(shelf) = &mut page.shelf else {
            return page.history.key(key);
        };
        match shelf.key(key) {
            Reply::Nothing => {}
            Reply::Choose(choice) => return Some(choice),
            Reply::Search => self.start_typing(),
        }
        None
    }

    /// Adds a typed letter to the search. Returns whether something looks different.
    pub fn typed(&mut self, c: char) -> bool {
        self.insert(c.encode_utf8(&mut [0; 4]))
    }

    fn insert(&mut self, text: &str) -> bool {
        let shelf = self.page.as_mut().and_then(|page| page.shelf.as_mut());
        shelf.is_some_and(|shelf| shelf.insert(text))
    }

    /// A key that went down while the popover has the focus. Returns what it means for the
    /// rest of the popover, unless it only changes the typed text.
    pub fn edit(&mut self, renderer: &mut Renderer, press: KeyPress) -> Option<Key> {
        if clipboard::is_paste(press) {
            let text = clipboard::text(self.window.hwnd()).unwrap_or_default();
            self.insert(&text);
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
            VK_BACK => {
                let page = self.page.as_mut()?;
                let (_, is_empty) = page.shelf.as_mut()?.delete(press.ctrl);
                if is_empty {
                    page.lay_out_shelf(&self.recent, measure(renderer, TextStyle::Caption));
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
        page.slide.tick(dt);
        let list = page.list();
        let is_moving = list.is_moving();
        list.tick(dt);
        if is_moving && page.is_wheeled {
            self.follow_pointer();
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
            rect: page.layout.pane,
            radius: theme::PANE_RADIUS * page.layout.scale,
            tint: renderer.style().popover(),
            rim: Rim::Control,
        };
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
    use std::time::Instant;
    use windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow;

    fn page(state: &ClipboardState) -> Page {
        let mut page = Page::new(Layout::new(&place(96, 1200, 1.0)));
        page.history.fill(state, wide);
        page
    }

    fn center(rect: &RectF) -> (f32, f32) {
        (rect.center_x(), rect.center_y())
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
                pick,
                clear,
                history,
                shelf,
                pane,
                ..
            } = layout;
            let Places {
                field, names, list, ..
            } = shelf;
            for part in [track, gifs, title, pick, clear, history, field, names, list] {
                assert_eq!(pane.union(part), pane, "{part:?}");
            }
            let tabs = [0.0, 1.0, 2.0, 3.0].map(|tab| layout.tab(tab));
            assert!(tabs
                .windows(2)
                .all(|pair| pair[0].right() <= pair[1].x + 0.01));
            assert!(tabs.iter().all(|tab| track.union(*tab) == track));
            assert!(track.right() < gifs.x);
            assert!(title.right() <= pick.x + 0.01 && pick.right() < clear.x);
            // From top to bottom, on both kinds of tabs.
            assert!(track.bottom() < title.y && clear.bottom() < history.y);
            assert!(track.bottom() < field.y && field.bottom() < names.y);
            assert!(names.bottom() < list.y);
            assert!((history.bottom() - list.bottom()).abs() < 0.01);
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
        let state = clips(3);
        let mut page = page(&state);
        let layout = page.layout;
        let (pick, clear) = (center(&layout.pick), center(&layout.clear));
        let on = |page: &Page, (x, y): (f32, f32)| page.hit_test(x, y);
        assert_eq!(on(&page, pick), Some(Item::Do(Choice::PickColor)));
        assert_eq!(on(&page, clear), Some(Item::Do(Choice::Clear)));
        assert_eq!(on(&page, center(&layout.title)), None);
        for tab in Tab::ALL.into_iter().rev() {
            page.turn_to(tab, &Recent::default(), wide);
            // The header is the same everywhere.
            for other in Tab::ALL {
                let area = layout.tab(other.place() as f32);
                assert_eq!(on(&page, center(&area)), Some(Item::Tab(other)));
            }
            let gifs = Some(Item::Do(Choice::OpenGifs));
            assert_eq!(on(&page, center(&layout.gifs)), gifs);
            let is_shelf = tab != Tab::Clipboard;
            assert_eq!(page.shelf.is_some(), is_shelf);
            let field = on(&page, center(&layout.title)) == Some(Item::Search);
            assert_eq!(field, is_shelf);
        }
        assert_eq!(on(&page, pick), Some(Item::Do(Choice::PickColor)));
        assert_eq!(page.slide.target(), 0.0);
    }

    #[test]
    fn without_any_text_there_is_nothing_to_clear() {
        let page = page(&ClipboardState::default());
        let (x, y) = center(&page.layout.clear);
        assert_eq!(page.hit_test(x, y), None);
        let (x, y) = center(&page.layout.pick);
        assert_eq!(page.hit_test(x, y), Some(Item::Do(Choice::PickColor)));
    }

    #[test]
    fn a_pointer_that_rests_chooses_nothing() {
        let state = clips(5);
        let ids: Vec<_> = state.clips().iter().map(|clip| clip.id).collect();
        let mut page = page(&state);
        let on = |index: usize| Some(Item::Do(Choice::Copy(ids[index])));
        let chosen = |page: &mut Page| page.history.key(Key::Enter);
        page.pointer = Some((50, 200));
        assert!(!page.moved((50, 200), on(3)));
        assert_eq!(chosen(&mut page), Some(Choice::Copy(ids[0])));
        assert!(page.moved((50, 201), on(3)));
        assert_eq!(chosen(&mut page), Some(Choice::Copy(ids[3])));
        // On its way to a button in the header, it does not change the choice.
        page.moved((50, 20), Some(Item::Do(Choice::Clear)));
        assert_eq!(chosen(&mut page), Some(Choice::Copy(ids[3])));
        page.history.key(Key::Up);
        let next = chosen(&mut page);
        assert_eq!(
            next,
            Some(Choice::Copy(ids[2])),
            "the keys go on from there"
        );
    }

    #[test]
    fn a_thumbnail_is_as_large_as_the_monitor_needs_it() {
        assert_eq!(thumbnail_room(1.0), (180, 54));
        assert_eq!(thumbnail_room(1.5), (270, 81));
    }

    #[test]
    fn every_label_has_enough_room() {
        let _live = live_test_lock();
        let _ole = OleGuard::new().unwrap();
        let mut renderer = Renderer::new().unwrap();
        let layout = Layout::new(&place(96, 1200, 1.0));
        for (text, style, room) in [
            ("Clipboard", TextStyle::Label, layout.title.w),
            (PICK_COLOR, TextStyle::Caption, layout.pick.w - 30.0 - 10.0),
            (CLEAR, TextStyle::Caption, layout.clear.w - 20.0),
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
        state.copy(image(300, 200), Instant::now());
        let newest = state.clips()[0].id;
        let place = place(96, 1200, 1.0);
        popover.show(&mut renderer, &place, &state).unwrap();
        let shift = KeyPress {
            shift: true,
            ..key(VK_TAB)
        };
        for (press, expected) in [
            (key(VK_ESCAPE), Some(Key::Escape)),
            (key(VK_TAB), Some(Key::Tab)),
            (shift, Some(Key::BackTab)),
            (key(VK_RETURN), Some(Key::Enter)),
            (key(VK_BACK), None),
            (key(VK_F4), None),
        ] {
            assert_eq!(popover.edit(&mut renderer, press), expected);
        }
        let choice = popover.key(&mut renderer, Key::Enter);
        assert_eq!(choice, Some(Choice::Copy(newest)));
        assert!(!popover.typed('a'), "there is nothing to search here");

        assert_eq!(popover.key(&mut renderer, Key::Right), None);
        assert!(popover.typed('a') && popover.typed('p') && popover.typed('i'));
        let choice = popover.key(&mut renderer, Key::Enter);
        assert_eq!(choice, Some(Choice::Insert(Catalog::Emoji, "🔥")));
        popover.render(&mut renderer, &state).unwrap();
        for _ in 0..3 {
            popover.edit(&mut renderer, key(VK_BACK));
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
        state.copy(image(800, 500), Instant::now());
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
