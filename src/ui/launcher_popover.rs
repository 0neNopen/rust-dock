//! The launcher: a field to type into, and below it all apps, or what fits.
//!
//! Unlike everything else above the dock, it takes the focus. It closes as soon as
//! the user goes on in another window.

use std::borrow::Cow;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Instant;

use windows::core::Result;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    VIRTUAL_KEY, VK_BACK, VK_DOWN, VK_END, VK_ESCAPE, VK_F4, VK_HOME, VK_LEFT, VK_NEXT, VK_PRIOR,
    VK_RETURN, VK_RIGHT, VK_UP,
};

use crate::core::animation::Spring1D;
use crate::core::events::{Key, KeyPress, Surface};
use crate::core::geometry::RectF;
use crate::core::launcher_state::{Item, LauncherState, LocalFile, COLUMNS};
use crate::core::system_catalog::{Action, SystemEntry};
use crate::dock_store::PinnedApp;
use crate::platform::clipboard;
use crate::platform::window::{cursor_position, EventQueue};
use crate::ui::compositor::{Glass, Renderer, Rim, TextAlign, TextStyle};
use crate::ui::icons_vec::Symbol;
use crate::ui::painter::Painter;
use crate::ui::popover::{Armed, Buttons, Placement, PopoverWindow};
use crate::ui::theme;

/// What a click or Enter asks for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Choice {
    Launch(PinnedApp),
    System(&'static SystemEntry),
    OpenFile(PathBuf),
    Copy(String),
    SearchWeb(String),
}

/// What a key has done.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reaction {
    Nothing,
    /// Something looks different.
    Changed,
    Close,
    Use(Choice),
}

impl Reaction {
    pub fn of(is_new: bool) -> Self {
        if is_new {
            Self::Changed
        } else {
            Self::Nothing
        }
    }
}

// ----- layout -------------------------------------------------------------

/// The field and one row of apps.
const MIN_HEIGHT: f32 = 200.0;
/// Between the edge of the pane and everything in it.
const INSET: f32 = 12.0;
const FIELD_HEIGHT: f32 = 40.0;
const FIELD_GAP: f32 = 4.0;
/// Below the last item, also where the pane cuts off what scrolls.
const BOTTOM: f32 = 6.0;
const TITLE_HEIGHT: f32 = 28.0;
const CELL_HEIGHT: f32 = 90.0;
const CELL_ICON: f32 = 40.0;
const ROW_HEIGHT: f32 = 44.0;
const ROW_ICON: f32 = 28.0;
/// The corners of what is selected.
const ITEM_RADIUS: f32 = 12.0;
/// How far one notch of the mouse wheel goes.
const NOTCH: f32 = 96.0;
const SCROLL_OMEGA: f32 = 26.0;
const THUMB_WIDTH: f32 = 3.0;
const THUMB_MIN: f32 = 28.0;

/// The pane in window DIPs, and the scale of what is in it.
fn pane_of(place: &Placement) -> (RectF, f32) {
    let s = place.fit(theme::LAUNCHER_WIDTH, MIN_HEIGHT);
    // The window is rounded up to whole pixels.
    let room = place.max_size().1 - 1.0 / place.monitor.dpi_scale();
    let height = (theme::LAUNCHER_MAX_HEIGHT * s).min(room);
    (RectF::new(0.0, 0.0, theme::LAUNCHER_WIDTH * s, height), s)
}

/// Where everything is, in window DIPs. The items and titles are where they were if
/// nothing had been scrolled.
#[derive(Debug, Default)]
struct Layout {
    field: RectF,
    /// The part below the field, which scrolls.
    view: RectF,
    titles: Vec<(&'static str, RectF)>,
    /// One for each item of the state, in the same order.
    items: Vec<RectF>,
    /// Where the content ends.
    bottom: f32,
}

impl Layout {
    fn new(state: &LauncherState, pane: &RectF, s: f32) -> Self {
        let (inset, width) = (INSET * s, pane.w - 2.0 * INSET * s);
        let field = RectF::new(inset, inset, width, FIELD_HEIGHT * s);
        let top = field.bottom() + FIELD_GAP * s;
        let mut layout = Self {
            field,
            view: RectF::new(0.0, top, pane.w, pane.h - top - BOTTOM * s),
            ..Self::default()
        };
        let mut y = top;
        if state.is_grid() {
            let cell = width / COLUMNS as f32;
            for section in state.sections() {
                let title = RectF::new(inset, y, width, TITLE_HEIGHT * s);
                layout.titles.push((section.title, title));
                y += title.h;
                for index in 0..section.len {
                    let (row, column) = (index / COLUMNS, index % COLUMNS);
                    layout.items.push(RectF::new(
                        inset + column as f32 * cell,
                        y + row as f32 * CELL_HEIGHT * s,
                        cell,
                        CELL_HEIGHT * s,
                    ));
                }
                y += section.len.div_ceil(COLUMNS) as f32 * CELL_HEIGHT * s;
            }
        } else {
            let sections = state.sections();
            for index in 0..state.len() {
                if let Some(section) = sections.iter().find(|section| section.start == index) {
                    let title = RectF::new(inset, y, width, TITLE_HEIGHT * s);
                    layout.titles.push((section.title, title));
                    y += title.h;
                }
                let row = RectF::new(inset, y, width, ROW_HEIGHT * s);
                layout.items.push(row);
                y += row.h;
            }
        }
        layout.bottom = y + BOTTOM * s;
        layout
    }

    fn max_scroll(&self) -> f32 {
        (self.bottom - self.view.bottom()).max(0.0)
    }
}

// ----- page ---------------------------------------------------------------

/// The open launcher.
#[derive(Debug)]
struct Page {
    pane: RectF,
    scale: f32,
    state: LauncherState,
    layout: Layout,
    scroll: Spring1D,
    /// Only what is pressed. The selection of the state is what is highlighted.
    buttons: Buttons<usize>,
    /// Where the pointer was seen last, in pixels.
    pointer: Option<(i32, i32)>,
    /// The same place in window DIPs.
    spot: (f32, f32),
    /// The pointer selects, and not the keys.
    is_pointed: bool,
    /// The item that is waiting for its second click.
    armed: Armed,
    finds_files: bool,
}

impl Page {
    fn new(pane: RectF, scale: f32, offers_web: bool) -> Self {
        let mut state = LauncherState::default();
        state.reset(offers_web);
        Self {
            layout: Layout::new(&state, &pane, scale),
            pane,
            scale,
            state,
            scroll: Spring1D::new(0.0, SCROLL_OMEGA, 0.25),
            buttons: Buttons::default(),
            pointer: None,
            spot: (0.0, 0.0),
            is_pointed: false,
            armed: Armed::default(),
            finds_files: false,
        }
    }

    fn set_apps(&mut self, pinned: &[PinnedApp], installed: Arc<Vec<PinnedApp>>) {
        self.state.set_apps(pinned, installed);
        self.arrange();
    }

    /// `None` if the user does not want to find files.
    fn set_files(&mut self, files: Option<Arc<Vec<LocalFile>>>) {
        self.finds_files = files.is_some();
        self.state.set_files(files.unwrap_or_default());
        self.arrange();
    }

    /// Lays out again, and stays as far down as before if that is possible.
    fn arrange(&mut self) {
        self.layout = Layout::new(&self.state, &self.pane, self.scale);
        self.scroll_to(self.scroll.target());
        self.armed = Armed::default();
    }

    /// Returns whether it scrolls.
    fn scroll_to(&mut self, target: f32) -> bool {
        let target = target.clamp(0.0, self.layout.max_scroll());
        let is_new = target != self.scroll.target();
        self.scroll.set_target(target);
        is_new
    }

    fn wheel(&mut self, notches: f32) -> bool {
        self.is_pointed |= self.pointer.is_some();
        self.scroll_to(self.scroll.target() - notches * NOTCH * self.scale)
    }

    fn tick(&mut self, dt: f32) {
        self.scroll.tick(dt);
        // Another item may be below the pointer now.
        let on = self.hit_test(self.spot.0, self.spot.1);
        if self.is_pointed && on.is_some() {
            self.select(on);
        }
    }

    /// What is not selected any more has to be confirmed twice again.
    fn select(&mut self, index: Option<usize>) -> bool {
        let is_new = self.state.select(index);
        self.armed.keep(self.state.selected());
        is_new
    }

    /// Scrolls just as far as the selected item needs.
    fn reveal_selected(&mut self) {
        let Some(item) = self.state.selected().map(|index| self.layout.items[index]) else {
            return;
        };
        // The first row of a section comes with its title.
        let titles = self.layout.titles.iter().map(|(_, title)| title);
        let title = titles.rev().find(|title| title.y < item.y);
        let title = title.filter(|title| item.y - title.bottom() < 1.0);
        let top = title.map_or(item.y, |title| title.y);
        let (view, target) = (self.layout.view, self.scroll.target());
        let (highest, lowest) = (
            top - view.y,
            item.bottom() + BOTTOM * self.scale - view.bottom(),
        );
        self.scroll_to(target.max(lowest).min(highest));
    }

    /// The query has changed, and everything below the field with it.
    fn edited(&mut self, is_new: bool) -> bool {
        self.is_pointed = false;
        if is_new {
            self.layout = Layout::new(&self.state, &self.pane, self.scale);
            self.scroll.snap_to(0.0);
            self.buttons.cancel();
            self.armed = Armed::default();
        }
        is_new
    }

    fn insert(&mut self, text: &str) -> bool {
        let is_new = self.state.insert(text);
        self.edited(is_new)
    }

    fn typed(&mut self, c: char) -> bool {
        self.insert(c.encode_utf8(&mut [0; 4]))
    }

    fn step(&mut self, key: Key, times: usize) -> bool {
        self.is_pointed = false;
        // All of them, not only until the first one that has an effect.
        let is_new = (0..times).filter(|_| self.state.step(key)).count() > 0;
        self.armed.keep(self.state.selected().filter(|_| !is_new));
        self.reveal_selected();
        is_new
    }

    fn key(&mut self, press: KeyPress) -> Reaction {
        let row = if self.state.is_grid() {
            CELL_HEIGHT
        } else {
            ROW_HEIGHT
        };
        let page = (self.layout.view.h / (row * self.scale)).max(1.0) as usize;
        let is_new = match VIRTUAL_KEY(press.code) {
            VK_ESCAPE => return Reaction::Close,
            VK_F4 if press.alt => return Reaction::Close,
            // Whoever holds the key has not read what the line asks.
            VK_RETURN if press.is_repeated => false,
            VK_RETURN => {
                let Some(index) = self.state.selected() else {
                    return Reaction::Nothing;
                };
                let choice = self.confirm(index, Instant::now());
                return choice.map_or(Reaction::Changed, Reaction::Use);
            }
            VK_BACK => {
                let is_new = self.state.delete(press.ctrl);
                self.edited(is_new)
            }
            VK_UP => self.step(Key::Up, 1),
            VK_DOWN => self.step(Key::Down, 1),
            VK_LEFT => self.step(Key::Left, 1),
            VK_RIGHT => self.step(Key::Right, 1),
            VK_PRIOR => self.step(Key::Up, page),
            VK_NEXT => self.step(Key::Down, page),
            VK_HOME | VK_END => {
                self.is_pointed = false;
                let last = self.state.len().saturating_sub(1);
                let index = if press.code == VK_HOME.0 { 0 } else { last };
                let is_new = self.select(Some(index));
                self.reveal_selected();
                is_new
            }
            _ => false,
        };
        Reaction::of(is_new)
    }

    /// Returns what a click or Enter asks for. The first one on something that costs
    /// unsaved work only asks back.
    fn confirm(&mut self, index: usize, now: Instant) -> Option<Choice> {
        let choice = self.choice(index)?;
        let is_confirmed = match choice {
            Choice::System(entry) if entry.action.needs_confirmation() => {
                self.armed.confirm(index, now)
            }
            _ => true,
        };
        is_confirmed.then_some(choice)
    }

    fn choice(&self, index: usize) -> Option<Choice> {
        Some(match self.state.item(index)? {
            Item::App(app) => Choice::Launch(app.clone()),
            Item::System(entry) => Choice::System(entry),
            Item::File(file) => Choice::OpenFile(file.path()),
            Item::Sum(result) => Choice::Copy(result.to_owned()),
            Item::Web(query) => Choice::SearchWeb(query.to_owned()),
        })
    }

    fn on_screen(&self, rect: &RectF) -> RectF {
        RectF::new(rect.x, rect.y - self.scroll.value(), rect.w, rect.h)
    }

    /// The items that can be seen now, or that are less than `margin` away.
    fn visible(&self, margin: f32) -> impl Iterator<Item = (usize, RectF)> + '_ {
        let (top, bottom) = (
            self.layout.view.y - margin,
            self.layout.view.bottom() + margin,
        );
        let items = self.layout.items.iter().map(|item| self.on_screen(item));
        items
            .enumerate()
            .filter(move |(_, item)| item.bottom() > top && item.y < bottom)
    }

    fn hit_test(&self, x: f32, y: f32) -> Option<usize> {
        if !self.layout.view.contains(x, y) {
            return None;
        }
        let mut visible = self.visible(0.0);
        visible.find_map(|(index, item)| item.contains(x, y).then_some(index))
    }

    /// Returns whether something looks different.
    fn moved(&mut self, pointer: (i32, i32), on: Option<usize>) -> bool {
        // Windows also reports a pointer that rests, as soon as the launcher opens
        // below it. That was not a choice, and Enter must not confirm it.
        if self.pointer.replace(pointer) == Some(pointer) {
            return false;
        }
        self.is_pointed = true;
        let is_new = self.buttons.moved(on);
        on.is_some() && (self.select(on) || is_new)
    }

    fn release(&mut self, on: Option<usize>) -> Option<Choice> {
        let index = self.buttons.release(on)?;
        self.confirm(index, Instant::now())
    }

    /// The handle on the right, if there is more than the view has room for.
    fn thumb(&self) -> Option<RectF> {
        let (view, max) = (self.layout.view, self.layout.max_scroll());
        if max <= 0.0 {
            return None;
        }
        let s = self.scale;
        let share = view.h / (view.h + max);
        let height = (view.h * share).max(THUMB_MIN * s);
        let progress = (self.scroll.value() / max).clamp(0.0, 1.0);
        Some(RectF::new(
            view.right() - (INSET / 2.0 + THUMB_WIDTH / 2.0) * s,
            view.y + (view.h - height) * progress,
            THUMB_WIDTH * s,
            height,
        ))
    }

    /// What to say instead of the items that are missing.
    fn note(&self) -> Option<&'static str> {
        if self.state.is_grid() {
            (!self.state.is_indexed()).then_some("Looking for apps…")
        } else {
            self.state.is_empty().then_some("No results")
        }
    }

    fn draw(&self, painter: &mut Painter, glass: &Glass) {
        painter.canvas.glass(glass);
        self.draw_field(painter);
        let selected = self.state.selected();
        let is_pressed = self.buttons.active().is_some_and(|(_, pressed)| pressed);
        painter.canvas.clipped(&self.layout.view, |canvas| {
            let painter = &mut Painter::new(canvas);
            for (title, rect) in &self.layout.titles {
                let rect = self.on_screen(rect);
                let inset = 6.0 * painter.s;
                let text = RectF::new(rect.x + inset, rect.y, rect.w - 2.0 * inset, rect.h);
                painter.caption(title, &text, TextAlign::Leading);
            }
            for (index, rect) in self.visible(0.0) {
                let is_selected = selected == Some(index);
                if is_selected {
                    // Clearer than elsewhere, because Enter goes to this item.
                    let area = painter.canvas.on_pixels(&rect);
                    let radius = ITEM_RADIUS * painter.s;
                    painter.canvas.recess(&area, radius);
                    painter.highlight(&area, radius, is_pressed);
                }
                match self.state.item(index) {
                    Some(Item::App(app)) if self.state.is_grid() => draw_cell(painter, app, &rect),
                    Some(Item::System(entry)) if self.armed.is_on(index) => {
                        draw_question(painter, entry, &rect);
                    }
                    Some(item) => draw_row(painter, item, &rect, is_selected),
                    None => {}
                }
            }
            if let Some(note) = self.note() {
                let view = self.layout.view;
                let y = self.layout.bottom.max(view.y);
                let line = RectF::new(view.x, y, view.w, ROW_HEIGHT * painter.s);
                painter.caption(note, &line, TextAlign::Center);
            }
        });
        if let Some(thumb) = self.thumb() {
            let color = painter.ink.dot_running;
            painter.canvas.mark(&thumb, thumb.w / 2.0, color);
        }
    }

    fn draw_field(&self, painter: &mut Painter) {
        let (field, ink, s) = (self.layout.field, painter.ink, painter.s);
        let area = painter.canvas.on_pixels(&field);
        let radius = area.h / 2.0;
        // The field always has the focus. Its caret shows that, so its edge is only glass.
        painter.canvas.fill(&area, radius, ink.film);
        painter.canvas.rim(&area, radius, Rim::Control);
        let symbol = painter.square(area.x + 21.0 * s, area.center_y(), 18.0);
        painter.canvas.symbol(Symbol::Search, &symbol, ink.primary);

        let (left, right) = (area.x + 40.0 * s, area.right() - 18.0 * s);
        let room = RectF::new(left, area.y, right - left, area.h);
        painter.input(
            self.state.query(),
            self.hint(),
            &room,
            TextStyle::Input,
            Some(18.0),
        );
    }

    /// What the empty field says.
    fn hint(&self) -> &'static str {
        if self.finds_files {
            "Search apps, settings and files"
        } else {
            "Search apps and settings"
        }
    }
}

fn draw_cell(painter: &mut Painter, app: &PinnedApp, cell: &RectF) {
    let s = painter.s;
    let icon = painter.square(
        cell.center_x(),
        cell.y + (9.0 + CELL_ICON / 2.0) * s,
        CELL_ICON,
    );
    painter.canvas.icon(&app.id, &app.display_name, &icon, 1.0);
    let text = RectF::new(
        cell.x + 4.0 * s,
        icon.bottom() + 4.0 * s,
        cell.w - 8.0 * s,
        // A bit more than two lines, which rounding must not turn into one.
        (2.0 * theme::LINE_HEIGHT_APP + 0.5) * s,
    );
    let color = painter.ink.primary;
    painter.canvas.text(
        &app.display_name,
        &text,
        TextStyle::App,
        TextAlign::Center,
        color,
    );
}

/// The place of the icon in a line, and that of the text beside it.
fn row_areas(painter: &Painter, row: &RectF) -> (RectF, RectF) {
    let s = painter.s;
    let x = row.x + (10.0 + ROW_ICON / 2.0) * s;
    let icon = painter.square(x, row.center_y(), ROW_ICON);
    let (left, right) = (icon.right() + 12.0 * s, row.right() - 14.0 * s);
    (icon, RectF::new(left, row.y, right - left, row.h))
}

fn draw_row(painter: &mut Painter, item: Item, row: &RectF, is_selected: bool) {
    let (ink, s) = (painter.ink, painter.s);
    let (icon, text) = row_areas(painter, row);
    let symbol = match item {
        Item::App(app) => {
            painter.canvas.icon(&app.id, &app.display_name, &icon, 1.0);
            None
        }
        Item::System(entry) => Some(entry.symbol),
        Item::File(file) => Some(file.symbol()),
        Item::Sum(_) => Some(Symbol::Calculator),
        Item::Web(_) => Some(Symbol::Globe),
    };
    if let Some(symbol) = symbol {
        painter.canvas.recess(&icon, icon.w / 2.0);
        let square = painter.square(icon.center_x(), icon.center_y(), 17.0);
        painter.canvas.symbol(symbol, &square, ink.primary);
    }
    // What it is called, where it is, and what Enter does with it.
    let (name, place, verb) = match item {
        Item::App(app) => (Cow::Borrowed(&*app.display_name), "", "Open"),
        Item::System(entry) => {
            let verb = match entry.action {
                Action::PickColor => "Pick",
                action if action.ends_session() => "",
                _ => "Open",
            };
            (entry.name.into(), entry.place(), verb)
        }
        Item::File(file) => (file.name().into(), &*file.folder.name, "Open"),
        Item::Sum(result) => (format!("= {result}").into(), "", "Copy"),
        Item::Web(query) => {
            let text = format!("Search the web for “{query}”");
            (text.into(), "", "Search")
        }
    };
    let style = match item {
        Item::Sum(_) => TextStyle::Input,
        _ => TextStyle::Label,
    };
    let hint_width = 56.0 * s;
    let line = RectF {
        w: text.w - hint_width,
        ..text
    };
    // A long name leaves room for the place, but not for all of a long one.
    let width = |painter: &mut Painter, text: &str, style| {
        painter.canvas.text_width(text, style).ceil() + 1.0
    };
    let gap = 8.0 * s;
    let place_width = match place {
        "" => 0.0,
        _ => (width(painter, place, TextStyle::Caption) + gap).min(line.w * 0.45),
    };
    let name_width = width(painter, &name, style).min(line.w - place_width);
    let (align, color) = (TextAlign::Leading, ink.primary);
    let area = RectF {
        w: name_width,
        ..line
    };
    painter.canvas.text(&name, &area, style, align, color);
    if !place.is_empty() {
        let area = RectF::new(area.right() + gap, line.y, place_width - gap, line.h);
        painter.caption(place, &area, align);
    }
    if is_selected {
        let hint = RectF::new(text.right() - hint_width, row.y, hint_width, row.h);
        painter.caption(verb, &hint, TextAlign::Trailing);
    }
}

/// The line of something that costs unsaved work, after the first click.
fn draw_question(painter: &mut Painter, entry: &SystemEntry, row: &RectF) {
    let (icon, text) = row_areas(painter, row);
    painter.badge(entry.symbol, &icon, 17.0, theme::ACCENT_RED);
    let question = format!("Press again to {}", entry.name.to_lowercase());
    let color = painter.ink.primary;
    painter.label(&question, &text, TextAlign::Leading, color);
}

// ----- window -------------------------------------------------------------

pub struct LauncherPopover {
    /// `None` while it is closed.
    page: Option<Page>,
    window: PopoverWindow,
}

impl LauncherPopover {
    pub fn new(queue: Rc<EventQueue>) -> Result<Self> {
        Ok(Self {
            page: None,
            window: PopoverWindow::with_focus(Surface::Launcher, queue)?,
        })
    }

    pub fn window(&self) -> &PopoverWindow {
        &self.window
    }

    /// Opens the launcher with nothing typed, or shows other apps in the open one.
    /// The caller renders it next.
    pub fn show(
        &mut self,
        renderer: &Renderer,
        place: &Placement,
        pinned: &[PinnedApp],
        installed: Arc<Vec<PinnedApp>>,
        files: Option<Arc<Vec<LocalFile>>>,
        offers_web: bool,
    ) -> Result<()> {
        let (pane, scale) = pane_of(place);
        let scaled = Placement { scale, ..*place };
        self.window
            .open(renderer, &scaled, &place.rect(pane.w, pane.h))?;
        let (bounds, window) = (self.window.bounds(), &self.window);
        let to_dips = |x, y| window.to_dips(x, y);
        let page = self.page.get_or_insert_with(|| {
            let mut page = Page::new(pane, scale, offers_web);
            let cursor = cursor_position();
            page.pointer = cursor.map(|(x, y)| (x - bounds.left, y - bounds.top));
            page.spot = page.pointer.map_or(page.spot, |(x, y)| to_dips(x, y));
            page
        });
        (page.pane, page.scale) = (pane, scale);
        page.set_apps(pinned, installed);
        page.set_files(files);
        Ok(())
    }

    /// Lets the user type.
    pub fn take_focus(&mut self) {
        self.window.take_focus();
    }

    pub fn hide(&mut self) {
        self.page = None;
        self.window.hide();
    }

    fn hit_test(&self, x: i32, y: i32) -> Option<usize> {
        let (x, y) = self.window.to_dips(x, y);
        self.page.as_ref()?.hit_test(x, y)
    }

    pub fn press(&mut self, x: i32, y: i32) {
        let on = self.hit_test(x, y);
        if let Some(page) = &mut self.page {
            page.buttons.press(on);
        }
    }

    /// Returns whether something looks different.
    pub fn moved(&mut self, x: i32, y: i32) -> bool {
        let on = self.hit_test(x, y);
        let spot = self.window.to_dips(x, y);
        self.page.as_mut().is_some_and(|page| {
            page.spot = spot;
            page.moved((x, y), on)
        })
    }

    /// Returns what was clicked.
    pub fn release(&mut self, x: i32, y: i32) -> Option<Choice> {
        let on = self.hit_test(x, y);
        self.page.as_mut()?.release(on)
    }

    /// The pointer was taken away in the middle of a press.
    pub fn cancel(&mut self) {
        if let Some(page) = &mut self.page {
            page.buttons.cancel();
        }
    }

    /// Scrolls by notches of the mouse wheel. Returns whether that is possible.
    pub fn wheel(&mut self, notches: f32) -> bool {
        self.page.as_mut().is_some_and(|page| page.wheel(notches))
    }

    /// Returns whether something looks different.
    pub fn typed(&mut self, c: char) -> bool {
        self.page.as_mut().is_some_and(|page| page.typed(c))
    }

    pub fn key(&mut self, press: KeyPress) -> Reaction {
        let Some(page) = &mut self.page else {
            return Reaction::Nothing;
        };
        if clipboard::is_paste(press) {
            let text = clipboard::text(self.window.hwnd()).unwrap_or_default();
            return Reaction::of(page.insert(&text));
        }
        page.key(press)
    }

    /// The apps in sight, or close to it, that have no icon yet.
    pub fn missing_icons(&self, renderer: &Renderer) -> Vec<PinnedApp> {
        let Some(page) = &self.page else {
            return Vec::new();
        };
        let app = |index| match page.state.item(index) {
            Some(Item::App(app)) => Some(app),
            _ => None,
        };
        page.visible(CELL_HEIGHT * page.scale)
            .filter_map(|(index, _)| app(index))
            .filter(|app| !renderer.has_icon(&app.id))
            .cloned()
            .collect()
    }

    /// Side of the largest icon, in pixels.
    pub fn icon_pixels(&self) -> u32 {
        let scale = self.page.as_ref().map_or(1.0, |page| page.scale);
        (CELL_ICON * scale * self.window.dpi_scale()).ceil() as u32
    }

    pub fn needs_animation_tick(&self) -> bool {
        let page = self.page.as_ref();
        self.window.needs_animation_tick() || page.is_some_and(|page| !page.scroll.is_settled())
    }

    pub fn tick(&mut self, dt: f32) {
        self.window.tick(dt);
        if let Some(page) = &mut self.page {
            page.tick(dt);
        }
    }

    /// Draws a frame. Does nothing while the launcher is closed.
    pub fn render(&mut self, renderer: &mut Renderer) -> Result<()> {
        let Some(page) = &self.page else {
            return Ok(());
        };
        let glass = Glass {
            rect: page.pane,
            radius: theme::PANE_RADIUS * page.scale,
            tint: renderer.style().popover(),
            rim: Rim::Control,
        };
        self.window.render(renderer, &[glass], |canvas| {
            page.draw(&mut Painter::new(canvas), &glass);
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::launcher_state::Folder;
    use crate::core::system_catalog::CATALOG;
    use crate::platform::window::OverlayWindow;
    use crate::platform::{live_test_lock, OleGuard};
    use crate::ui::popover::tests::place;
    use crate::ui::popover::DOUBLE_CLICK;
    use crate::ui::theme::Ink;
    use std::time::Duration;

    fn app(name: &str) -> PinnedApp {
        PinnedApp {
            id: name.to_lowercase(),
            exe_path: format!("C:\\Apps\\{name}.exe"),
            aumid: None,
            display_name: name.to_owned(),
            launch_path: None,
        }
    }

    fn apps(count: usize) -> Vec<PinnedApp> {
        (0..count).map(|i| app(&format!("App {i:03}"))).collect()
    }

    fn files(names: &[&str]) -> Arc<Vec<LocalFile>> {
        let documents = Arc::new(Folder {
            path: "C:\\Me\\Documents".into(),
            name: "Documents".into(),
        });
        let names = names.iter().map(|name| name.to_string());
        let files = names.map(|name| LocalFile::new(documents.clone(), name, false));
        Arc::new(files.collect())
    }

    fn page(pinned: usize, installed: usize, place: &Placement) -> Page {
        let (pane, scale) = pane_of(place);
        let mut page = Page::new(pane, scale, true);
        page.set_apps(&apps(pinned), Arc::new(apps(installed)));
        page
    }

    fn press(key: VIRTUAL_KEY) -> KeyPress {
        KeyPress {
            code: key.0,
            ..KeyPress::default()
        }
    }

    /// Where an item is drawn after all motion has ended.
    fn shown(page: &Page, index: usize) -> RectF {
        let RectF { x, y, w, h } = page.layout.items[index];
        RectF::new(x, y - page.scroll.target(), w, h)
    }

    #[test]
    fn the_launcher_stays_out_of_nusas_zone() {
        for dpi in [96, 120, 144, 192] {
            for height in [1600, 1200, 1080, 900] {
                for scale in [1.0, 1.4] {
                    let place = place(dpi, height, scale);
                    let (pane, s) = pane_of(&place);
                    let rect = place.rect(pane.w, pane.h);
                    assert!(rect.y >= 240.0 - 1e-3, "{height} px, {dpi} dpi: {rect:?}");
                    assert_eq!(rect.bottom(), place.bottom);
                    assert!(s <= scale && pane.w <= 580.0 * scale + 0.01);
                    assert!(pane.h <= 440.0 * s + 0.01);
                    let monitor = 1920.0 / place.monitor.dpi_scale();
                    assert!((rect.center_x() - monitor / 2.0).abs() < 0.01, "centered");
                    // There is always room for the field and for some apps.
                    assert!(pane.h >= 200.0 * s, "{height} px, {dpi} dpi");
                }
            }
        }
        let (pane, _) = pane_of(&place(96, 1200, 1.0));
        assert_eq!((pane.w, pane.h), (580.0, 440.0));
    }

    #[test]
    fn apps_stand_in_six_columns_below_the_title_of_their_section() {
        let page = page(8, 20, &place(96, 1200, 1.0));
        let Layout {
            field,
            view,
            titles,
            items,
            ..
        } = &page.layout;
        assert!(field.bottom() < view.y && view.bottom() < 440.0);
        assert_eq!(items.len(), 28);
        assert_eq!(titles.len(), 2);
        for (row, first) in [(0, 0), (1, 6), (2, 8), (3, 14)] {
            assert!(
                items[first].x < field.x + 1.0,
                "row {row} starts on the left"
            );
        }
        assert!((items[5].right() - field.right()).abs() < 0.01);
        assert!(titles[0].1.bottom() <= items[0].y);
        assert!(items[7].bottom() <= titles[1].1.y);
        assert!(titles[1].1.bottom() <= items[8].y);
        for (index, item) in items.iter().enumerate() {
            for other in &items[index + 1..] {
                let apart = item.right() <= other.x + 0.01
                    || other.right() <= item.x + 0.01
                    || item.bottom() <= other.y + 0.01;
                assert!(apart, "{item:?} and {other:?} overlap");
            }
        }
    }

    #[test]
    fn the_wheel_scrolls_to_both_ends_and_no_further() {
        let mut page = page(4, 60, &place(96, 1200, 1.0));
        assert!(!page.wheel(1.0), "it is at the top");
        assert!(page.wheel(-1.0));
        let step = page.scroll.target();
        assert!(step > 40.0 && step < 200.0);
        assert!(page.wheel(-0.25), "a touchpad scrolls in small steps");
        assert!(page.scroll.target() - step < step);
        assert!(page.wheel(-1000.0));
        let view = page.layout.view;
        let last = shown(&page, 63);
        assert!(last.bottom() <= view.bottom() && last.bottom() > view.bottom() - 20.0);
        assert!(!page.wheel(-1.0), "it is at the end");
        assert!(page.wheel(1000.0));
        assert_eq!(page.scroll.target(), 0.0);
        // Everything fits, so nothing scrolls.
        let mut small = self::page(3, 6, &place(96, 1200, 1.0));
        assert!(!small.wheel(-5.0));
        assert_eq!(small.thumb(), None);
        page.wheel(-1000.0);
        page.scroll.snap_to(page.scroll.target());
        let thumb = page.thumb().unwrap();
        assert!(thumb.y >= view.y && (thumb.bottom() - view.bottom()).abs() < 0.01);
    }

    #[test]
    fn keys_scroll_to_the_app_that_they_select() {
        let mut page = page(4, 100, &place(120, 1200, 1.0));
        let view = page.layout.view;
        let is_visible = |page: &Page| {
            let index = page.state.selected().unwrap();
            let item = shown(page, index);
            item.y >= view.y - 0.01 && item.bottom() <= view.bottom() + 0.01
        };
        for key in [VK_DOWN, VK_NEXT, VK_END, VK_UP, VK_PRIOR, VK_LEFT, VK_HOME] {
            for _ in 0..3 {
                page.key(press(key));
                assert!(is_visible(&page), "{key:?}");
            }
        }
        assert_eq!(page.state.selected(), Some(0));
        assert_eq!(page.scroll.target(), 0.0, "also the title is visible");
        page.key(press(VK_END));
        assert_eq!(page.state.selected(), Some(103));
        // One page is about as many rows as there is room for.
        page.key(press(VK_HOME));
        page.key(press(VK_NEXT));
        let rows = page.state.selected().unwrap() / COLUMNS;
        assert!((2..=5).contains(&rows), "{rows}");
    }

    #[test]
    fn only_what_is_visible_can_be_clicked() {
        let mut page = page(0, 60, &place(96, 1200, 1.0));
        let view = page.layout.view;
        let first = page.layout.items[0];
        let on = |page: &Page, x, y| page.hit_test(x, y);
        assert_eq!(on(&page, first.center_x(), first.center_y()), Some(0));
        assert_eq!(on(&page, first.center_x(), view.y - 5.0), None, "the field");
        page.scroll.snap_to(page.layout.items[6].y - first.y);
        assert_eq!(on(&page, first.center_x(), first.center_y()), Some(6));
        // The first row is behind the field now.
        assert_eq!(on(&page, first.center_x(), first.y - first.h / 2.0), None);
        assert_eq!(on(&page, first.center_x(), view.bottom() + 3.0), None);
        let visible: Vec<usize> = page.visible(0.0).map(|(index, _)| index).collect();
        assert!(visible.contains(&6) && !visible.contains(&59));
        assert!(visible.len() < 40);
        assert!(
            page.visible(100.0).count() > visible.len(),
            "icons load early"
        );
    }

    #[test]
    fn typing_changes_the_grid_into_a_list_and_back() {
        let mut page = page(2, 60, &place(96, 1200, 1.0));
        page.wheel(-3.0);
        assert!(page.typed('5') && page.typed('9'));
        assert_eq!(page.state.query(), "59");
        assert_eq!(page.scroll.target(), 0.0);
        assert_eq!(page.layout.items.len(), page.state.len());
        assert!(page.layout.titles.is_empty());
        let row = page.layout.items[0];
        assert!((row.w - page.layout.field.w).abs() < 0.01, "a whole line");
        assert_eq!(page.state.selected(), Some(0));
        assert!(!page.typed('\u{8}'), "the key does that");
        assert_eq!(page.key(press(VK_BACK)), Reaction::Changed);
        assert_eq!(page.state.query(), "5");
        let word = KeyPress {
            ctrl: true,
            ..press(VK_BACK)
        };
        assert_eq!(page.key(word), Reaction::Changed);
        assert!(page.state.is_grid() && page.layout.titles.len() == 2);
        assert_eq!(page.key(press(VK_BACK)), Reaction::Nothing);
        assert_eq!(page.key(press(VK_F4)), Reaction::Nothing);
    }

    #[test]
    fn enter_and_clicks_use_an_item() {
        let mut page = page(0, 9, &place(96, 1200, 1.0));
        assert_eq!(
            page.key(press(VK_RETURN)),
            Reaction::Nothing,
            "no choice yet"
        );
        page.key(press(VK_RIGHT));
        page.key(press(VK_RIGHT));
        let second = Choice::Launch(app("App 001"));
        assert_eq!(page.key(press(VK_RETURN)), Reaction::Use(second.clone()));
        page.buttons.press(Some(1));
        assert_eq!(page.release(Some(2)), None, "released elsewhere");
        page.buttons.press(Some(1));
        assert_eq!(page.release(Some(1)), Some(second));
        assert_eq!(page.release(Some(1)), None, "without a press");

        "18406 * 15".chars().for_each(|c| {
            page.typed(c);
        });
        let copy = Choice::Copy("276090".into());
        assert_eq!(page.key(press(VK_RETURN)), Reaction::Use(copy));
        page.key(press(VK_DOWN));
        let web = Choice::SearchWeb("18406 * 15".into());
        assert_eq!(page.key(press(VK_RETURN)), Reaction::Use(web));

        assert_eq!(page.key(press(VK_ESCAPE)), Reaction::Close);
        let alt_f4 = KeyPress {
            alt: true,
            ..press(VK_F4)
        };
        assert_eq!(page.key(alt_f4), Reaction::Close);
    }

    fn type_in(page: &mut Page, text: &str) {
        page.state.reset(true);
        page.edited(true);
        text.chars().for_each(|c| {
            page.typed(c);
        });
    }

    fn entry(name: &str) -> &'static SystemEntry {
        let mut entries = CATALOG.iter();
        entries.find(|entry| entry.name == name).unwrap()
    }

    #[test]
    fn settings_files_and_the_session_are_used_like_apps() {
        let mut page = page(0, 9, &place(96, 1200, 1.0));
        type_in(&mut page, "tethering");
        let hotspot = Choice::System(entry("Mobile hotspot"));
        assert_eq!(page.key(press(VK_RETURN)), Reaction::Use(hotspot));
        type_in(&mut page, "lock");
        let lock = Choice::System(entry("Lock"));
        assert_eq!(page.key(press(VK_RETURN)), Reaction::Use(lock));
        page.state.set_files(files(&["Thesis.docx"]));
        type_in(&mut page, "thesis");
        let file = Choice::OpenFile("C:\\Me\\Documents\\Thesis.docx".into());
        assert_eq!(page.key(press(VK_RETURN)), Reaction::Use(file));
    }

    #[test]
    fn the_empty_field_tells_what_can_be_found() {
        let mut page = page(0, 9, &place(96, 1200, 1.0));
        assert_eq!(page.hint(), "Search apps and settings");
        page.set_files(Some(Arc::default())); // They are not read yet.
        assert_eq!(page.hint(), "Search apps, settings and files");
        page.set_files(None);
        assert_eq!(page.hint(), "Search apps and settings");
    }

    const SECOND: Duration = Duration::from_secs(1);

    #[test]
    fn restart_and_shut_down_have_to_be_confirmed() {
        let start = Instant::now();
        for (query, name) in [("restart", "Restart"), ("power off", "Shut down")] {
            let mut page = page(0, 9, &place(96, 1200, 1.0));
            type_in(&mut page, query);
            let choice = Some(Choice::System(entry(name)));
            assert_eq!(page.confirm(0, start), None);
            assert!(page.armed.is_on(0));
            assert_eq!(
                page.confirm(0, start + DOUBLE_CLICK / 2),
                None,
                "a double click"
            );
            assert_eq!(page.confirm(0, start + SECOND), choice);
            // The key changes what the line says.
            type_in(&mut page, query);
            assert!(!page.armed.is_on(0), "another text forgets the first press");
            assert_eq!(page.key(press(VK_RETURN)), Reaction::Changed);
            assert!(page.armed.is_on(0));
        }
    }

    #[test]
    fn whatever_else_is_chosen_forgets_the_first_press() {
        let start = Instant::now();
        type Leave = fn(&mut Page);
        let ways: [Leave; 5] = [
            |page| {
                page.key(press(VK_DOWN));
                page.key(press(VK_UP));
            },
            |page| {
                page.moved((5, 5), Some(1));
                page.moved((6, 6), Some(0));
            },
            |page| {
                page.typed('t');
                page.key(press(VK_BACK));
            },
            |page| page.set_apps(&apps(1), Arc::default()),
            |page| page.set_files(Some(files(&["Restart.txt"]))),
        ];
        for leave in ways {
            let mut page = page(0, 9, &place(96, 1200, 1.0));
            type_in(&mut page, "restar");
            assert_eq!(page.confirm(0, start), None);
            leave(&mut page);
            assert_eq!(page.state.selected(), Some(0));
            assert_eq!(page.confirm(0, start + SECOND), None);
        }
    }

    /// Who leans on Enter has not read the question.
    #[test]
    fn a_held_enter_confirms_nothing() {
        let mut page = page(0, 9, &place(96, 1200, 1.0));
        type_in(&mut page, "restart");
        let held = KeyPress {
            is_repeated: true,
            ..press(VK_RETURN)
        };
        assert_eq!(page.key(held), Reaction::Nothing);
        assert!(!page.armed.is_on(0));
        page.confirm(0, Instant::now() - SECOND);
        assert_eq!(page.key(held), Reaction::Nothing);
        assert!(page.armed.is_on(0));
    }

    #[test]
    fn files_stand_below_a_title_of_their_own() {
        let mut page = page(0, 0, &place(96, 1200, 1.0));
        page.set_apps(&[], Arc::new(vec![app("Notepad"), app("Notes")]));
        page.set_files(Some(files(&["Notes.txt", "Nothing.txt"])));
        type_in(&mut page, "not");
        let Layout { titles, items, .. } = &page.layout;
        let names: Vec<_> = titles.iter().map(|(title, _)| *title).collect();
        assert_eq!(names, ["Files & Folders", "Web"]);
        assert_eq!(items.len(), page.state.len());
        let first = page.state.sections()[0].start;
        assert!(titles[0].1.y >= items[first - 1].bottom());
        assert!(titles[0].1.bottom() <= items[first].y);
        assert_eq!(items[first].bottom(), items[first + 1].y);
        assert!(titles[1].1.bottom() <= items.last().unwrap().y);
        // The first file is revealed together with the title.
        page.key(press(VK_END));
        page.scroll.snap_to(page.scroll.target());
        assert!(page.layout.bottom - page.scroll.target() <= page.layout.view.bottom() + 0.01);
    }

    /// Everything that a line can show, over light and dark ink.
    #[test]
    fn only_a_line_that_waits_for_its_confirmation_is_red() {
        let _live = live_test_lock();
        let _ole = OleGuard::new().unwrap();
        let mut renderer = Renderer::new().unwrap();
        let window = OverlayWindow::new(Surface::Launcher, Rc::default()).unwrap();
        let mut surface = renderer.create_surface(window.hwnd()).unwrap();
        for dpi in [96, 144] {
            let scale = dpi as f32 / 96.0;
            let mut page = page(0, 9, &place(dpi, 1200, 1.0));
            page.set_files(Some(files(&["Restaurants.png"])));
            type_in(&mut page, "resta");
            let index = (0..page.state.len()).find(|index| {
                let item = page.state.item(*index);
                matches!(item, Some(Item::System(entry)) if entry.name == "Restart")
            });
            let index = index.unwrap();
            page.state.select(Some(index));
            let px = |dips: f32| (dips * scale).ceil() as u32;
            let size = (px(page.pane.right()), px(page.pane.bottom()));
            renderer
                .resize_surface(&mut surface, size.0, size.1, dpi)
                .unwrap();
            let glass = Glass {
                rect: page.pane,
                radius: theme::PANE_RADIUS,
                tint: renderer.style().popover(),
                rim: Rim::Control,
            };
            for ink in [Ink::LIGHT, Ink::DARK] {
                let mut red = |page: &Page| {
                    let frame = renderer.pixels(&surface, ink, |canvas| {
                        page.draw(&mut Painter::new(canvas), &glass);
                    });
                    frame.places(|[b, _, r, _]| r.saturating_sub(*b) > 100)
                };
                page.armed = Armed::default();
                assert!(red(&page).is_empty(), "nothing is red at first");
                page.confirm(index, Instant::now());
                let red = red(&page);
                let row = page.layout.items[index].to_px(scale);
                assert!(!red.is_empty() && red.iter().all(|(x, y)| row.contains(*x, *y)));
            }
        }
    }

    /// The launcher may open below the pointer. Enter must not start that app.
    #[test]
    fn a_pointer_that_rests_selects_nothing() {
        let mut page = page(0, 9, &place(96, 1200, 1.0));
        page.pointer = Some((90, 200));
        assert!(!page.moved((90, 200), Some(3)));
        assert_eq!(page.state.selected(), None);
        assert!(page.moved((91, 200), Some(3)));
        assert_eq!(page.state.selected(), Some(3));
        // The keys win until the pointer moves again.
        page.key(press(VK_RIGHT));
        assert!(!page.moved((91, 200), Some(3)));
        assert_eq!(page.state.selected(), Some(4));
        // Between two items, the last one stays.
        assert!(!page.moved((91, 201), None));
        assert_eq!(page.state.selected(), Some(4));
    }

    #[test]
    fn the_wheel_selects_what_comes_below_the_pointer() {
        let mut page = page(0, 60, &place(96, 1200, 1.0));
        let item = page.layout.items[0];
        page.spot = (item.center_x(), item.center_y());
        page.moved((90, 200), Some(0));
        assert_eq!(page.state.selected(), Some(0));
        page.wheel(-1.0);
        let settle = |page: &mut Page| {
            while !page.scroll.is_settled() {
                page.tick(1.0 / 60.0);
            }
        };
        settle(&mut page);
        let on = page.hit_test(page.spot.0, page.spot.1);
        assert!(on > Some(0) && page.state.selected() == on);
        // Not while the keys are in charge.
        page.key(press(VK_END));
        settle(&mut page);
        assert_eq!(page.state.selected(), Some(59));
    }

    #[test]
    fn a_new_index_keeps_the_place_in_the_list() {
        let mut page = page(0, 60, &place(96, 1200, 1.0));
        page.wheel(-1000.0);
        let end = page.scroll.target();
        page.set_apps(&[], Arc::new(apps(30)));
        assert!(page.scroll.target() < end, "the list is shorter");
        assert!(page.scroll.target() > 0.0);
        page.set_apps(&[], Arc::new(Vec::new()));
        assert_eq!(page.scroll.target(), 0.0);
        assert_eq!(page.note(), Some("Looking for apps…"));
        page.typed('x');
        assert_eq!(page.note(), None, "the web is always there");
        page.state.reset(false);
        page.typed('~');
        assert_eq!(page.note(), Some("No results"));
    }

    /// The field is a frosted pill like the glass around it, and not a form with a blue
    /// border. Its caret alone says that it has the focus.
    #[test]
    fn only_the_caret_of_the_field_is_blue() {
        let _live = live_test_lock();
        let _ole = OleGuard::new().unwrap();
        let mut renderer = Renderer::new().unwrap();
        let window = OverlayWindow::new(Surface::Launcher, Rc::default()).unwrap();
        let mut surface = renderer.create_surface(window.hwnd()).unwrap();
        for (dpi, width) in [(96, 2), (120, 3), (144, 3)] {
            let scale = dpi as f32 / 96.0;
            for ink in [Ink::LIGHT, Ink::DARK] {
                for text in ["", "c", "ca", "cal", "calculator"] {
                    let mut page = page(3, 30, &place(dpi, 1200, 1.0));
                    for c in text.chars() {
                        page.typed(c);
                    }
                    let px = |dips: f32| (dips * scale).ceil() as u32;
                    let size = (px(page.pane.right()), px(page.pane.bottom()));
                    renderer
                        .resize_surface(&mut surface, size.0, size.1, dpi)
                        .unwrap();
                    let glass = Glass {
                        rect: page.pane,
                        radius: theme::PANE_RADIUS,
                        tint: renderer.style().popover(),
                        rim: Rim::Control,
                    };
                    let frame = renderer.pixels(&surface, ink, |canvas| {
                        page.draw(&mut Painter::new(canvas), &glass);
                    });
                    let blue = frame.places(|[b, _, r, _]| b.saturating_sub(*r) > 100);
                    let field = page.layout.field.to_px(scale);
                    let columns: Vec<_> = blue.iter().map(|(x, _)| *x).collect();
                    let (left, right) = (columns.iter().min(), columns.iter().max());
                    let (left, right) = (*left.unwrap(), *right.unwrap());
                    assert!(blue.iter().all(|(x, y)| field.contains(*x, *y)));
                    assert_eq!(right - left + 1, width, "{text:?} at {dpi}");
                    let height = blue.len() as i32 / width;
                    assert_eq!(height * width, blue.len() as i32, "sharp edges");
                    assert!((height as f32 - 18.0 * scale).abs() < 1.6, "{height}");
                    // The rim catches light inside of a soft dark line.
                    let x = page.layout.field.center_x() * scale;
                    let top = (page.layout.field.y * scale).round();
                    let (outer, inner) = (frame.at(x, top), frame.at(x, top + scale.round()));
                    let below = frame.at(x, top + 4.0 * scale.round());
                    assert!(inner[1] > below[1] + 60, "{inner:?} {below:?}");
                    assert!(outer[1] < inner[1] - 60, "{outer:?} {inner:?}");
                }
            }
        }
    }

    #[test]
    fn a_closed_launcher_keeps_nothing_on_the_gpu() {
        let _live = live_test_lock();
        let _ole = OleGuard::new().unwrap();
        let mut renderer = Renderer::new().unwrap();
        let mut launcher = LauncherPopover::new(Rc::default()).unwrap();
        assert_eq!(launcher.key(press(VK_DOWN)), Reaction::Nothing);
        for dpi in [96, 120, 144] {
            let place = place(dpi, 1200, 1.0);
            let installed = Arc::new(apps(50));
            let files = Some(files(&["4 steps.txt"]));
            launcher
                .show(
                    &renderer,
                    &place,
                    &apps(3),
                    installed.clone(),
                    files.clone(),
                    true,
                )
                .unwrap();
            launcher.render(&mut renderer).unwrap();
            let window = launcher.window();
            assert!(window.is_open() && window.has_gpu_resources());
            assert!(window.bounds().top as f32 >= 240.0 * dpi as f32 / 96.0);
            let wanted = launcher.missing_icons(&renderer);
            assert!(wanted.len() > 12 && wanted.len() < 50, "{}", wanted.len());
            renderer.upload_icon(&wanted[0].id, None).unwrap();
            let left = launcher.missing_icons(&renderer).len();
            assert!(left < wanted.len(), "nothing is loaded twice");
            renderer.clear_icons();

            // Also what is typed is drawn, and stays when the dock changes.
            launcher.typed('4');
            launcher
                .show(&renderer, &place, &apps(4), installed, files, true)
                .unwrap();
            launcher.render(&mut renderer).unwrap();
            assert_ne!(launcher.key(press(VK_RETURN)), Reaction::Nothing);

            launcher.hide();
            let window = launcher.window();
            assert!(!window.is_open() && !window.has_gpu_resources());
            assert!(launcher.missing_icons(&renderer).is_empty());
            assert!(!launcher.typed('a') && !launcher.wheel(-1.0));
            launcher.render(&mut renderer).unwrap();
            assert!(!launcher.window().has_gpu_resources(), "stays closed");
        }
    }
}
