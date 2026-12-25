//! The launcher: a field to type into, and below it all apps, or what fits.
//!
//! What fits has a second column: a card with more about the selected result, and with
//! everything that can be done with it.
//!
//! Unlike everything else above the dock, it takes the focus. It closes as soon as
//! the user goes on in another window.

mod card;

use std::borrow::Cow;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use windows::core::Result;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    VIRTUAL_KEY, VK_APPS, VK_BACK, VK_DOWN, VK_END, VK_ESCAPE, VK_F10, VK_F4, VK_HOME, VK_LEFT,
    VK_NEXT, VK_PRIOR, VK_RETURN, VK_RIGHT, VK_TAB, VK_UP,
};

use crate::core::animation::Spring1D;
use crate::core::app_actions::{self, AppAction};
use crate::core::events::{Key, KeyPress, Surface};
use crate::core::geometry::RectF;
use crate::core::launcher_state::{Filter, Item, LauncherState, LocalFile, Section, COLUMNS};
use crate::core::system_catalog::{Action, SystemEntry};
use crate::dock_store::PinnedApp;
use crate::platform::clipboard;
use crate::platform::icons::IconRequest;
use crate::platform::window::EventQueue;
use crate::ui::compositor::{Glass, Renderer, Rim, TextAlign, TextStyle};
use crate::ui::icons_vec::Symbol;
use crate::ui::painter::Painter;
use crate::ui::popover::{Armed, Buttons, Placement, PopoverWindow};
use crate::ui::theme;
use card::Card;

/// What a click or Enter asks for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Choice {
    Launch(PinnedApp),
    System(&'static SystemEntry),
    OpenFile(PathBuf),
    Copy(String),
    SearchWeb(String),
}

/// Something in the launcher, and what can be done with it.
#[derive(Debug, Clone, PartialEq)]
pub struct Subject {
    pub choice: Choice,
    pub actions: Vec<AppAction>,
    /// Where its menu opens, in monitor DIPs.
    pub corner: (f32, f32),
}

/// What a key has done.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reaction {
    Nothing,
    /// Something looks different.
    Changed,
    Close,
    Use(AppAction, Choice),
    /// Opens the menu of what is selected.
    Menu,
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

/// The tabs above the results, the track around them, and the gap above it.
const TAB: (f32, f32) = (74.0, 28.0);
const TRACK_PAD: f32 = 2.0;
const TABS_GAP: f32 = 8.0;
/// How much of the width the results have. The rest belongs to the card beside them.
const LIST_SHARE: f32 = 0.555;
/// Between both, also for the handle that shows how far the results are scrolled.
const GUTTER: f32 = 12.0;
/// How wide the end of a title is, which leads to more of the same.
const MORE: f32 = 84.0;

const WIDEN_OMEGA: f32 = 24.0;
const SLIDE_OMEGA: f32 = 30.0;
/// A pointer that rests this long on a line has chosen it, wherever it came from.
const REST: Duration = Duration::from_millis(110);

/// The window in DIPs, and the scale of what is in it. It always has the room for two
/// columns, so that nothing but the glass has to grow.
fn room_of(place: &Placement) -> ((f32, f32), f32) {
    let s = place.fit(theme::LAUNCHER_WIDTH_RESULTS, MIN_HEIGHT);
    // The window is rounded up to whole pixels.
    let most = place.max_size().1 - 1.0 / place.monitor.dpi_scale();
    let height = (theme::LAUNCHER_MAX_HEIGHT * s).min(most);
    ((theme::LAUNCHER_WIDTH_RESULTS * s, height), s)
}

/// The pane in the middle of its window, on whole pixels: from 0 for the grid of apps to 1
/// for the results.
fn pane_in(room: (f32, f32), s: f32, dpi_scale: f32, spread: f32) -> RectF {
    let (narrow, wide) = (theme::LAUNCHER_WIDTH, theme::LAUNCHER_WIDTH_RESULTS);
    let width = (narrow + (wide - narrow) * spread) * s;
    let left = ((room.0 - width) / 2.0 * dpi_scale).round() / dpi_scale;
    RectF::new(left, 0.0, room.0 - 2.0 * left, room.1)
}

/// Everything that reacts to the pointer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Target {
    Item(usize),
    /// A tab, or the title of a group that has more to show there.
    Filter(Filter),
    /// A button on the card, by its place.
    Action(usize),
}

#[derive(Debug)]
struct Title {
    text: &'static str,
    area: RectF,
    /// How many more there are, and the tab that shows them.
    more: Option<(usize, Filter)>,
}

impl Title {
    fn more_area(&self, s: f32) -> RectF {
        let area = &self.area;
        RectF::new(area.right() - MORE * s, area.y, MORE * s, area.h)
    }
}

/// Where everything is, in window DIPs. The items and titles are where they were if
/// nothing had been scrolled.
#[derive(Debug, Default)]
struct Layout {
    field: RectF,
    /// Around the tabs. Empty above the grid, which has none.
    track: RectF,
    /// The part below that, which scrolls.
    view: RectF,
    titles: Vec<Title>,
    /// One for each item of the state, in the same order.
    items: Vec<RectF>,
    /// Where the content ends.
    bottom: f32,
    /// Beside the results.
    card: Option<RectF>,
}

impl Layout {
    fn new(state: &LauncherState, pane: &RectF, s: f32) -> Self {
        let (left, width) = (pane.x + INSET * s, pane.w - 2.0 * INSET * s);
        let field = RectF::new(left, INSET * s, width, FIELD_HEIGHT * s);
        if state.is_grid() {
            let top = field.bottom() + FIELD_GAP * s;
            let layout = Self {
                field,
                view: RectF::new(pane.x, top, pane.w, pane.h - top - BOTTOM * s),
                ..Self::default()
            };
            return layout.with_grid(state, left, width, s);
        }
        let top = field.bottom() + TABS_GAP * s;
        let tabs = state.filters().len() as f32 * TAB.0 + 2.0 * TRACK_PAD;
        let track = RectF::new(left, top, tabs * s, (TAB.1 + 2.0 * TRACK_PAD) * s);
        let list = track.bottom() + FIELD_GAP * s;
        let height = pane.h - INSET * s - top;
        let has_card = !state.is_empty() && height >= card::LEAST_HEIGHT * s;
        let column = if has_card { width * LIST_SHARE } else { width };
        let beside = left + column + GUTTER * s;
        let card = RectF::new(beside, top, left + width - beside, height);
        let layout = Self {
            field,
            track,
            view: RectF::new(pane.x, list, beside - pane.x, pane.h - list - BOTTOM * s),
            card: has_card.then_some(card),
            ..Self::default()
        };
        layout.with_rows(state, left, column, s)
    }

    /// Adds a title, and returns where the items below it begin.
    fn add_title(&mut self, section: &Section, left: f32, y: f32, width: f32, s: f32) -> f32 {
        let area = RectF::new(left, y, width, TITLE_HEIGHT * s);
        self.titles.push(Title {
            text: section.title,
            area,
            more: section.more,
        });
        area.bottom()
    }

    fn with_grid(mut self, state: &LauncherState, left: f32, width: f32, s: f32) -> Self {
        let cell = width / COLUMNS as f32;
        let mut y = self.view.y;
        for section in state.sections() {
            y = self.add_title(section, left, y, width, s);
            for index in 0..section.len {
                let (row, column) = (index / COLUMNS, index % COLUMNS);
                self.items.push(RectF::new(
                    left + column as f32 * cell,
                    y + row as f32 * CELL_HEIGHT * s,
                    cell,
                    CELL_HEIGHT * s,
                ));
            }
            y += section.len.div_ceil(COLUMNS) as f32 * CELL_HEIGHT * s;
        }
        self.bottom = y + BOTTOM * s;
        self
    }

    fn with_rows(mut self, state: &LauncherState, left: f32, width: f32, s: f32) -> Self {
        let mut y = self.view.y;
        for section in state.sections() {
            y = self.add_title(section, left, y, width, s);
            for _ in 0..section.len {
                let row = RectF::new(left, y, width, ROW_HEIGHT * s);
                self.items.push(row);
                y = row.bottom();
            }
        }
        self.bottom = y + BOTTOM * s;
        self
    }

    /// The pill of a tab, which can be between two of them.
    fn tab(&self, place: f32, s: f32) -> RectF {
        let pad = TRACK_PAD * s;
        let x = self.track.x + pad + place * TAB.0 * s;
        RectF::new(x, self.track.y + pad, TAB.0 * s, TAB.1 * s)
    }

    fn max_scroll(&self) -> f32 {
        (self.bottom - self.view.bottom()).max(0.0)
    }
}

// ----- page ---------------------------------------------------------------

/// The open launcher.
#[derive(Debug)]
struct Page {
    /// The window, and the scale of what is in it.
    room: (f32, f32),
    scale: f32,
    dpi_scale: f32,
    state: LauncherState,
    layout: Layout,
    /// How wide the pane is: from 0 for the grid to 1 for the results.
    spread: Spring1D,
    /// Where the pill is on its way to the tab, in tabs.
    slide: Spring1D,
    scroll: Spring1D,
    /// The selection of the state is what is highlighted among the items.
    buttons: Buttons<Target>,
    /// Where the pointer was seen last, in pixels.
    pointer: Option<(i32, i32)>,
    /// The same place in window DIPs.
    spot: (f32, f32),
    /// The pointer selects, and not the keys.
    is_pointed: bool,
    /// Since when the pointer is on a line that it may only cross on its way to the card.
    passing: Option<Instant>,
    /// The button on the card that the keys have marked.
    marked: Option<usize>,
    /// The item that is waiting for its second click.
    armed: Armed,
}

impl Page {
    fn new(place: &Placement, offers_web: bool) -> Self {
        let mut state = LauncherState::default();
        state.reset(offers_web);
        let (room, scale) = room_of(place);
        let mut page = Self {
            room,
            scale,
            dpi_scale: place.monitor.dpi_scale(),
            state,
            layout: Layout::default(),
            spread: Spring1D::new(0.0, WIDEN_OMEGA, 0.002),
            slide: Spring1D::new(0.0, SLIDE_OMEGA, 0.004),
            scroll: Spring1D::new(0.0, SCROLL_OMEGA, 0.25),
            buttons: Buttons::default(),
            pointer: None,
            spot: (0.0, 0.0),
            is_pointed: false,
            passing: None,
            marked: None,
            armed: Armed::default(),
        };
        page.lay_out();
        page
    }

    /// The monitor has changed.
    fn move_to(&mut self, place: &Placement) {
        (self.room, self.scale) = room_of(place);
        self.dpi_scale = place.monitor.dpi_scale();
    }

    fn pane(&self) -> RectF {
        pane_in(self.room, self.scale, self.dpi_scale, self.spread.value())
    }

    /// The part of the window that takes clicks. It has its final size at once when the pane
    /// grows, and keeps it until the pane is small again.
    fn extent(&self) -> RectF {
        let is_small = self.spread.is_settled() && self.spread.target() == 0.0;
        let spread = if is_small { 0.0 } else { 1.0 };
        pane_in(self.room, self.scale, self.dpi_scale, spread)
    }

    fn lay_out(&mut self) {
        self.layout = Layout::new(&self.state, &self.pane(), self.scale);
    }

    fn set_apps(&mut self, pinned: &[PinnedApp], installed: Arc<Vec<PinnedApp>>) {
        self.state.set_apps(pinned, installed);
        self.arrange();
    }

    /// `None` if the user does not want to find files.
    fn set_files(&mut self, files: Option<Arc<Vec<LocalFile>>>) {
        self.state.set_finds_files(files.is_some());
        self.state.set_files(files.unwrap_or_default());
        self.arrange();
    }

    /// Lays out again, and stays as far down as before if that is possible.
    fn arrange(&mut self) {
        self.lay_out();
        self.scroll_to(self.scroll.target());
        self.slide_to_tab();
        self.armed = Armed::default();
    }

    /// Returns whether it scrolls.
    fn scroll_to(&mut self, target: f32) -> bool {
        let target = target.clamp(0.0, self.layout.max_scroll());
        let is_new = target != self.scroll.target();
        self.scroll.set_target(target);
        is_new
    }

    fn slide_to_tab(&mut self) {
        let mut filters = self.state.filters().iter();
        let place = filters.position(|filter| *filter == self.state.filter());
        self.slide.set_target(place.unwrap_or(0) as f32);
    }

    fn wheel(&mut self, notches: f32) -> bool {
        self.is_pointed |= self.pointer.is_some();
        self.scroll_to(self.scroll.target() - notches * NOTCH * self.scale)
    }

    fn is_moving(&self) -> bool {
        let springs = [&self.spread, &self.slide, &self.scroll];
        springs.iter().any(|spring| !spring.is_settled()) || self.passing.is_some()
    }

    fn tick(&mut self, dt: f32) {
        self.scroll.tick(dt);
        self.slide.tick(dt);
        if !self.spread.is_settled() {
            self.spread.tick(dt);
            self.lay_out();
        }
        if self.passing.is_some_and(|since| since.elapsed() < REST) {
            return;
        }
        self.passing = None;
        // Another item may be below the pointer now.
        let on = self.hit_test(self.spot.0, self.spot.1);
        if let (true, Some(Target::Item(index))) = (self.is_pointed, on) {
            self.select(Some(index));
        }
    }

    /// What is not selected any more has to be confirmed twice again.
    fn select(&mut self, index: Option<usize>) -> bool {
        let is_new = self.state.select(index);
        if is_new {
            self.marked = None;
        }
        self.armed.keep(self.state.selected());
        is_new
    }

    /// Scrolls just as far as the selected item needs.
    fn reveal_selected(&mut self) {
        let Some(item) = self.state.selected().map(|index| self.layout.items[index]) else {
            return;
        };
        // The first row of a section comes with its title.
        let titles = self.layout.titles.iter().map(|title| title.area);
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

    /// The query or the tab has changed, and everything below the field with it.
    fn edited(&mut self, is_new: bool) -> bool {
        self.is_pointed = false;
        self.passing = None;
        if is_new {
            self.marked = None;
            let is_grid = self.state.is_grid();
            self.spread.set_target(if is_grid { 0.0 } else { 1.0 });
            self.lay_out();
            self.slide_to_tab();
            if is_grid {
                self.slide.snap_to(0.0); // Nobody sees it.
            }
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
        self.passing = None;
        // All of them, not only until the first one that has an effect.
        let is_new = (0..times).filter(|_| self.state.step(key)).count() > 0;
        self.armed.keep(self.state.selected().filter(|_| !is_new));
        self.reveal_selected();
        is_new
    }

    /// The keys walk from the results to the buttons on the card, and back. `None` if this
    /// one has another meaning.
    fn step_on_card(&mut self, key: VIRTUAL_KEY) -> Option<bool> {
        let last = self.card()?.len().checked_sub(1)?;
        let next = match (key, self.marked) {
            (VK_RIGHT, None) => Some(0),
            (VK_RIGHT, marked) => marked,
            (VK_LEFT, Some(_)) => None,
            (VK_UP, Some(place)) => Some(place.saturating_sub(1)),
            (VK_DOWN, Some(place)) => Some((place + 1).min(last)),
            _ => return None,
        };
        Some(std::mem::replace(&mut self.marked, next) != next)
    }

    fn key(&mut self, press: KeyPress) -> Reaction {
        let row = if self.state.is_grid() {
            CELL_HEIGHT
        } else {
            ROW_HEIGHT
        };
        let page = (self.layout.view.h / (row * self.scale)).max(1.0) as usize;
        let key = VIRTUAL_KEY(press.code);
        if let Some(is_new) = self.step_on_card(key) {
            return Reaction::of(is_new);
        }
        let is_new = match key {
            VK_ESCAPE => return Reaction::Close,
            // As everywhere in Windows.
            VK_APPS => return Reaction::Menu,
            VK_F10 if press.shift => return Reaction::Menu,
            VK_F4 if press.alt => return Reaction::Close,
            // Whoever holds the key has not read what the line asks.
            VK_RETURN if press.is_repeated => false,
            VK_RETURN => {
                let Some(index) = self.state.selected() else {
                    return Reaction::Nothing;
                };
                let place = self.marked.unwrap_or(0);
                return match self.use_item(index, place, Instant::now()) {
                    Some((action, choice)) => Reaction::Use(action, choice),
                    None => Reaction::Changed,
                };
            }
            VK_TAB => {
                let is_new = self.state.step_filter(!press.shift);
                self.edited(is_new)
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
                self.passing = None;
                let last = self.state.len().saturating_sub(1);
                let index = if key == VK_HOME { 0 } else { last };
                let is_new = self.select(Some(index));
                self.reveal_selected();
                is_new
            }
            _ => false,
        };
        Reaction::of(is_new)
    }

    /// Returns what a click or Enter asks for: the main thing that can be done with an item,
    /// or what is in another place on its card. The first one on something that costs unsaved
    /// work only asks back.
    fn use_item(
        &mut self,
        index: usize,
        place: usize,
        now: Instant,
    ) -> Option<(AppAction, Choice)> {
        let action = *self.actions(index).get(place)?;
        let choice = self.choice(index)?;
        let is_confirmed = !action.needs_confirmation() || self.armed.confirm(index, now);
        is_confirmed.then_some((action, choice))
    }

    /// What can be done with an item.
    fn actions(&self, index: usize) -> Vec<AppAction> {
        let item = self.state.item(index);
        let is_pinned = matches!(item, Some(Item::App(app)) if self.state.is_pinned(app));
        item.map_or(Vec::new(), |item| app_actions::on_found(&item, is_pinned))
    }

    /// The card of what is selected.
    fn card(&self) -> Option<Card> {
        let actions = self.actions(self.state.selected()?);
        Some(Card::new(self.layout.card?, self.scale, &actions))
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

    /// The tabs, and where they are. The grid has none.
    fn tabs(&self) -> impl Iterator<Item = (Filter, RectF)> + '_ {
        let filters = match self.state.is_grid() {
            true => &[],
            false => self.state.filters(),
        };
        let place = |index: usize| self.layout.tab(index as f32, self.scale);
        filters
            .iter()
            .enumerate()
            .map(move |(index, filter)| (*filter, place(index)))
    }

    fn hit_test(&self, x: f32, y: f32) -> Option<Target> {
        let tab = self.tabs().find(|(_, area)| area.contains(x, y));
        if let Some((filter, _)) = tab {
            return Some(Target::Filter(filter));
        }
        if let Some(place) = self.card().and_then(|card| card.hit_test(x, y)) {
            return Some(Target::Action(place));
        }
        if !self.layout.view.contains(x, y) {
            return None;
        }
        let titles = self.layout.titles.iter();
        let more = titles.filter_map(|title| Some((title.more?.1, title.more_area(self.scale))));
        let on_more = |(_, area): &(Filter, RectF)| self.on_screen(area).contains(x, y);
        if let Some((filter, _)) = more.into_iter().find(on_more) {
            return Some(Target::Filter(filter));
        }
        let mut visible = self.visible(0.0);
        visible.find_map(|(index, item)| item.contains(x, y).then_some(Target::Item(index)))
    }

    /// Whether the pointer goes on to the card, if it keeps its direction. The lines that it
    /// crosses on the way are not chosen.
    fn heads_for_card(&self, (from_x, from_y): (f32, f32), (x, y): (f32, f32)) -> bool {
        let Some(card) = self.layout.card else {
            return false;
        };
        let (right, down) = (x - from_x, y - from_y);
        let arrival = y + down / right * (card.x - x);
        right > 0.0 && (card.y..card.bottom()).contains(&arrival)
    }

    /// Returns whether something looks different.
    fn moved(&mut self, pointer: (i32, i32), spot: (f32, f32), on: Option<Target>) -> bool {
        // Windows also reports a pointer that rests, as soon as the launcher opens
        // below it. That was not a choice, and Enter must not confirm it.
        if self.pointer.replace(pointer) == Some(pointer) {
            return false;
        }
        let from = std::mem::replace(&mut self.spot, spot);
        self.is_pointed = true;
        let was_marked = self.marked.take().is_some();
        let is_new = self.buttons.moved(on) || was_marked;
        self.passing = None;
        let Some(Target::Item(index)) = on else {
            return is_new;
        };
        if self.state.selected() != Some(index) && self.heads_for_card(from, spot) {
            self.passing = Some(Instant::now());
            return is_new;
        }
        self.select(Some(index)) || is_new
    }

    fn press(&mut self, on: Option<Target>) {
        self.passing = None;
        self.marked = None;
        if let Some(Target::Item(index)) = on {
            self.select(Some(index));
        }
        self.buttons.press(on);
    }

    /// Returns what was clicked, unless it only concerns the launcher itself.
    fn release(&mut self, on: Option<Target>) -> Option<(AppAction, Choice)> {
        let (index, place) = match self.buttons.release(on)? {
            Target::Item(index) => (index, 0),
            Target::Action(place) => (self.state.selected()?, place),
            Target::Filter(filter) => {
                let is_new = self.state.set_filter(filter);
                self.edited(is_new);
                return None;
            }
        };
        self.use_item(index, place, Instant::now())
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
            return (!self.state.is_indexed()).then_some("Looking for apps…");
        }
        let note = match self.state.filter() {
            Filter::All => "No results",
            Filter::Apps => "No apps found",
            Filter::Settings => "No settings found",
            Filter::Files => "No files found",
        };
        self.state.is_empty().then_some(note)
    }

    fn draw(&self, painter: &mut Painter, glass: &Glass) {
        painter.canvas.glass(glass);
        self.draw_field(painter);
        if !self.state.is_grid() {
            self.draw_tabs(painter);
        }
        painter.canvas.clipped(&self.layout.view, |canvas| {
            let painter = &mut Painter::new(canvas);
            for title in &self.layout.titles {
                self.draw_title(painter, title);
            }
            for (index, rect) in self.visible(0.0) {
                self.draw_item(painter, index, &rect);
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
        self.draw_card(painter);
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
        if self.state.finds_files() {
            "Search apps, settings and files"
        } else {
            "Search apps and settings"
        }
    }

    /// What the pointer does with a button. `None` if it is elsewhere.
    fn pointer_on(&self, target: Target) -> Option<bool> {
        let active = self.buttons.active().filter(|(on, _)| *on == target);
        active.map(|(_, is_pressed)| is_pressed)
    }

    fn draw_tabs(&self, painter: &mut Painter) {
        let ink = painter.ink;
        let track = painter.canvas.on_pixels(&self.layout.track);
        painter.canvas.recess(&track, track.h / 2.0);
        let pill = self.layout.tab(self.slide.value(), self.scale);
        let pill = painter.canvas.on_pixels(&pill);
        let chosen = Target::Filter(self.state.filter());
        painter.highlight(&pill, pill.h / 2.0, self.pointer_on(chosen) == Some(true));
        for (filter, area) in self.tabs() {
            let target = Target::Filter(filter);
            let is_on = target == chosen || self.pointer_on(target).is_some();
            let color = if is_on { ink.primary } else { ink.quiet };
            painter.label(filter.label(), &area, TextAlign::Center, color);
        }
    }

    fn draw_title(&self, painter: &mut Painter, title: &Title) {
        let (s, ink) = (painter.s, painter.ink);
        let area = self.on_screen(&title.area);
        let inset = 6.0 * s;
        let text = RectF::new(area.x + inset, area.y, area.w - 2.0 * inset, area.h);
        painter.caption(title.text, &text, TextAlign::Leading);
        let Some((count, filter)) = title.more else {
            return;
        };
        let is_on = self.pointer_on(Target::Filter(filter)).is_some();
        let color = if is_on { ink.primary } else { ink.quiet };
        let area = self.on_screen(&title.more_area(s));
        let arrow = painter.square(area.right() - 11.0 * s, area.center_y(), 11.0);
        painter.canvas.symbol(Symbol::Chevron, &arrow, color);
        let text = RectF::new(area.x, area.y, arrow.x - 3.0 * s - area.x, area.h);
        let (style, end) = (TextStyle::Caption, TextAlign::Trailing);
        let more = format!("{count} more");
        painter.canvas.text(&more, &text, style, end, color);
    }

    fn draw_item(&self, painter: &mut Painter, index: usize, rect: &RectF) {
        let s = painter.s;
        let is_selected = self.state.selected() == Some(index);
        if is_selected {
            // Clearer than elsewhere, because Enter goes to this item.
            let area = painter.canvas.on_pixels(rect);
            let radius = ITEM_RADIUS * s;
            let is_pressed = self.pointer_on(Target::Item(index)) == Some(true);
            painter.canvas.recess(&area, radius);
            painter.highlight(&area, radius, is_pressed);
        }
        if self.state.is_best_match(index) {
            const BAR: (f32, f32) = (3.0, 18.0);
            let height = BAR.1 * s;
            let bar = RectF::new(rect.x, rect.center_y() - height / 2.0, BAR.0 * s, height);
            let bar = painter.canvas.on_pixels(&bar);
            painter.canvas.fill(&bar, bar.w / 2.0, theme::ACCENT_BLUE);
        }
        match self.state.item(index) {
            Some(Item::App(app)) if self.state.is_grid() => draw_cell(painter, app, rect),
            Some(Item::System(entry)) if self.armed.is_on(index) => {
                draw_question(painter, entry, rect);
            }
            Some(item) => {
                // The card says it already.
                let has_verb = is_selected && self.layout.card.is_none();
                draw_row(painter, &item, rect, has_verb);
            }
            None => {}
        }
    }

    fn draw_card(&self, painter: &mut Painter) {
        let (Some(card), Some(index)) = (self.card(), self.state.selected()) else {
            return;
        };
        let Some(item) = self.state.item(index) else {
            return;
        };
        let pointed = match self.buttons.active() {
            Some((Target::Action(place), is_pressed)) => Some((place, is_pressed)),
            _ => None,
        };
        let active = self.marked.map(|place| (place, false)).or(pointed);
        let is_armed = self.armed.is_on(index);
        card.draw(painter, &item, self.state.query(), active, is_armed);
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

/// `None` for an app, which has a picture of its own.
fn symbol_of(item: &Item) -> Option<Symbol> {
    match item {
        Item::App(_) => None,
        Item::System(entry) => Some(entry.symbol),
        Item::File(file) => Some(file.symbol()),
        Item::Sum(_) => Some(Symbol::Calculator),
        Item::Web(_) => Some(Symbol::Globe),
    }
}

/// The place of the icon in a line, and that of the text beside it.
fn row_areas(painter: &Painter, row: &RectF) -> (RectF, RectF) {
    let s = painter.s;
    let x = row.x + (10.0 + ROW_ICON / 2.0) * s;
    let icon = painter.square(x, row.center_y(), ROW_ICON);
    let (left, right) = (icon.right() + 12.0 * s, row.right() - 14.0 * s);
    (icon, RectF::new(left, row.y, right - left, row.h))
}

/// A line of the results. It tells what Enter does with it, if nothing else does.
fn draw_row(painter: &mut Painter, item: &Item, row: &RectF, has_verb: bool) {
    let (ink, s) = (painter.ink, painter.s);
    let (icon, text) = row_areas(painter, row);
    if let Item::App(app) = item {
        painter.canvas.icon(&app.id, &app.display_name, &icon, 1.0);
    }
    if let Some(symbol) = symbol_of(item) {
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
            // The title above it says that it is a setting.
            let is_tool = matches!(entry.action, Action::Tool(..));
            let place = if is_tool { entry.place() } else { "" };
            (entry.name.into(), place, verb)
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
    let hint_width = if has_verb { 56.0 * s } else { 0.0 };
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
    if has_verb {
        let hint = RectF::new(text.right() - hint_width, row.y, hint_width, row.h);
        painter.caption(verb, &hint, TextAlign::Trailing);
    }
}

/// The line of something that costs unsaved work, after the first click.
fn draw_question(painter: &mut Painter, entry: &SystemEntry, row: &RectF) {
    let (icon, text) = row_areas(painter, row);
    painter.badge(entry.symbol, &icon, 17.0, theme::ACCENT_RED);
    let color = painter.ink.primary;
    let question = card::question(entry.name);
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
        let ((width, height), scale) = room_of(place);
        let scaled = Placement { scale, ..*place };
        self.window
            .open(renderer, &scaled, &place.rect(width, height))?;
        let window = &self.window;
        let page = self.page.get_or_insert_with(|| {
            let mut page = Page::new(place, offers_web);
            page.pointer = window.cursor();
            page.spot = page
                .pointer
                .map_or(page.spot, |(x, y)| window.to_dips(x, y));
            page
        });
        page.move_to(place);
        page.set_apps(pinned, installed);
        page.set_files(files);
        let extent = page.extent();
        self.window.limit_to(&extent);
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

    fn hit_test(&self, x: i32, y: i32) -> Option<Target> {
        let (x, y) = self.window.to_dips(x, y);
        self.page.as_ref()?.hit_test(x, y)
    }

    pub fn press(&mut self, x: i32, y: i32) {
        let on = self.hit_test(x, y);
        if let Some(page) = &mut self.page {
            page.press(on);
        }
    }

    /// Returns whether something looks different.
    pub fn moved(&mut self, x: i32, y: i32) -> bool {
        let on = self.hit_test(x, y);
        let spot = self.window.to_dips(x, y);
        let page = self.page.as_mut();
        page.is_some_and(|page| page.moved((x, y), spot, on))
    }

    /// Returns what was clicked, unless it only concerns the launcher itself.
    pub fn release(&mut self, x: i32, y: i32) -> Option<(AppAction, Choice)> {
        let on = self.hit_test(x, y);
        self.page.as_mut()?.release(on)
    }

    /// Returns whether something looks different.
    pub fn left(&mut self) -> bool {
        let page = self.page.as_mut();
        page.is_some_and(|page| page.buttons.left())
    }

    /// What the menu for a right click in this place is about, which is selected from now
    /// on. Without a place, it is the menu of what is selected already.
    pub fn subject(&mut self, at: Option<(i32, i32)>) -> Option<Subject> {
        let on = at.and_then(|(x, y)| self.hit_test(x, y));
        let spot = at.map(|(x, y)| self.window.to_dips(x, y));
        let page = self.page.as_mut()?;
        page.buttons.cancel();
        if at.is_some() {
            let Some(Target::Item(index)) = on else {
                return None;
            };
            page.press(None);
            page.select(Some(index));
        }
        let index = page.state.selected()?;
        let area = page.on_screen(&page.layout.items[index]);
        let (x, y) = spot.unwrap_or((area.center_x(), area.center_y()));
        let (left, top) = self.window.origin();
        Some(Subject {
            choice: page.choice(index)?,
            actions: page.actions(index),
            corner: (left + x, top + y),
        })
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

    /// The pictures that are missing: the large one of what is selected, and those of the
    /// apps in sight or close to it.
    pub fn missing_icons(&self, renderer: &Renderer) -> Vec<IconRequest> {
        let Some(page) = &self.page else {
            return Vec::new();
        };
        let app = |index| match page.state.item(index) {
            Some(Item::App(app)) => Some(app),
            _ => None,
        };
        let request = |app: &PinnedApp, side: f32| {
            let pixels = (side * page.scale * self.window.dpi_scale()).ceil() as u32;
            IconRequest::new(app, None, pixels)
        };
        let selected = page.state.selected().filter(|_| page.layout.card.is_some());
        let large = selected.and_then(app).map(|app| IconRequest {
            key: card::picture_key(app),
            ..request(app, card::PICTURE)
        });
        let near = page.visible(CELL_HEIGHT * page.scale);
        let near = near.filter_map(|(index, _)| app(index));
        let near = near.map(|app| request(app, CELL_ICON));
        let wanted = large.into_iter().chain(near);
        wanted
            .filter(|request| !renderer.has_icon(&request.key))
            .collect()
    }

    pub fn needs_animation_tick(&self) -> bool {
        self.window.needs_animation_tick() || self.page.as_ref().is_some_and(Page::is_moving)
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
            rect: page.pane(),
            radius: theme::PANE_RADIUS * page.scale,
            tint: renderer.style().popover(),
            rim: Rim::Control,
        };
        self.window.limit_to(&page.extent());
        self.window.render(renderer, &[glass], |canvas| {
            page.draw(&mut Painter::new(canvas), &glass);
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::geometry::RectPx;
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
            display_name: name.to_owned(),
            ..PinnedApp::default()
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
        let mut page = Page::new(place, true);
        page.set_apps(&apps(pinned), Arc::new(apps(installed)));
        page
    }

    /// Lets all motion end.
    fn settle(page: &mut Page) {
        while page.is_moving() {
            page.tick(1.0 / 60.0);
        }
    }

    /// The pointer comes to an item from above or below.
    fn point(page: &mut Page, index: usize) -> bool {
        let area = shown(page, index);
        let spot = (area.center_x(), area.center_y());
        page.spot = (spot.0, spot.1 - 1.0);
        let pixel = (spot.0 as i32, spot.1 as i32);
        page.moved(pixel, spot, Some(Target::Item(index)))
    }

    fn click(page: &mut Page, target: Target) -> Option<(AppAction, Choice)> {
        page.press(Some(target));
        page.release(Some(target))
    }

    /// The middle of a button on the card.
    fn button(page: &Page, place: usize) -> (f32, f32) {
        let card = page.layout.card.unwrap();
        let inside = (0..card.h as usize).map(|y| (card.center_x(), card.y + y as f32));
        let on = |(x, y): &(f32, f32)| page.hit_test(*x, *y) == Some(Target::Action(place));
        let inside: Vec<_> = inside.filter(on).collect();
        inside[inside.len() / 2]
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
                    let (room, s) = room_of(&place);
                    let rect = place.rect(room.0, room.1);
                    assert!(rect.y >= 240.0 - 1e-3, "{height} px, {dpi} dpi: {rect:?}");
                    assert_eq!(rect.bottom(), place.bottom);
                    let monitor = 1920.0 / place.monitor.dpi_scale();
                    assert!((rect.center_x() - monitor / 2.0).abs() < 0.01, "centered");
                    assert!(s <= scale && room.1 <= 440.0 * s + 0.01);
                    // There is always room for the field and for some apps.
                    assert!(room.1 >= 200.0 * s, "{height} px, {dpi} dpi");
                    for (spread, width) in [(0.0, 580.0), (0.4, 608.0), (1.0, 650.0)] {
                        let k = place.monitor.dpi_scale();
                        let pane = pane_in(room, s, k, spread);
                        assert!((pane.w - width * s).abs() <= 1.0 / k + 0.01);
                        assert!((pane.center_x() - room.0 / 2.0).abs() < 0.01);
                        assert!(pane.x >= 0.0 && pane.h == room.1 && pane.y == 0.0);
                        assert!((pane.x * k).fract() < 0.01 || (pane.x * k).fract() > 0.99);
                    }
                }
            }
        }
        let (room, s) = room_of(&place(96, 1200, 1.0));
        assert_eq!((room, s), ((650.0, 440.0), 1.0));
        assert_eq!(
            pane_in(room, s, 1.0, 0.0),
            RectF::new(35.0, 0.0, 580.0, 440.0)
        );
    }

    #[test]
    fn the_pane_grows_for_the_results_and_shrinks_again() {
        for dpi in [96, 120, 144] {
            let mut page = page(2, 40, &place(dpi, 1200, 1.0));
            let small = page.pane();
            assert_eq!(page.extent(), small);
            page.typed('5');
            assert!(page.is_moving());
            assert_eq!(page.pane(), small, "it begins where it was");
            let wide = page.extent();
            assert!(wide.w > small.w + 60.0, "the results take clicks at once");
            let mut last = small.w;
            while page.is_moving() {
                page.tick(1.0 / 60.0);
                let (pane, layout) = (page.pane(), &page.layout);
                assert!(pane.w >= last - 1.1 && pane.w <= wide.w + 1.1);
                last = pane.w;
                let inside = |area: &RectF| area.x > pane.x && area.right() < pane.right();
                assert!(inside(&layout.field) && inside(&layout.card.unwrap()));
                assert!(layout.items.iter().all(inside));
            }
            assert_eq!((page.pane(), page.extent()), (wide, wide));
            page.key(press(VK_BACK));
            assert_eq!(page.extent(), wide, "nothing is cut off while it shrinks");
            settle(&mut page);
            assert_eq!((page.pane(), page.extent()), (small, small));
            assert_eq!(page.layout.card, None);
        }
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
        assert!(titles[0].area.bottom() <= items[0].y);
        assert!(items[7].bottom() <= titles[1].area.y);
        assert!(titles[1].area.bottom() <= items[8].y);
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
        let item = |index| Some(Target::Item(index));
        assert_eq!(on(&page, first.center_x(), first.center_y()), item(0));
        assert_eq!(on(&page, first.center_x(), view.y - 5.0), None, "the field");
        page.scroll.snap_to(page.layout.items[6].y - first.y);
        assert_eq!(on(&page, first.center_x(), first.center_y()), item(6));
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
        settle(&mut page);
        let (layout, row) = (&page.layout, page.layout.items[0]);
        let card = layout.card.unwrap();
        let share = |width: f32| width / layout.field.w;
        assert!((0.54..0.58).contains(&share(row.w)), "{}", share(row.w));
        assert!((0.41..0.45).contains(&share(card.w)), "{}", share(card.w));
        assert!(row.right() < card.x && card.right() <= layout.field.right() + 0.01);
        assert!(layout.track.y > layout.field.bottom() && layout.track.bottom() < row.y);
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
        let open = Reaction::Use(AppAction::Open, second.clone());
        assert_eq!(page.key(press(VK_RETURN)), open);
        let on = |index| Some(Target::Item(index));
        page.press(on(1));
        assert_eq!(page.release(on(2)), None, "released elsewhere");
        page.press(on(1));
        assert_eq!(page.release(on(1)), Some((AppAction::Open, second)));
        assert_eq!(page.release(on(1)), None, "without a press");

        "18406 * 15".chars().for_each(|c| {
            page.typed(c);
        });
        let copy = Reaction::Use(AppAction::CopyResult, Choice::Copy("276090".into()));
        assert_eq!(page.key(press(VK_RETURN)), copy);
        page.key(press(VK_DOWN));
        let web = Choice::SearchWeb("18406 * 15".into());
        let web = Reaction::Use(AppAction::SearchWeb, web);
        assert_eq!(page.key(press(VK_RETURN)), web);

        assert_eq!(page.key(press(VK_ESCAPE)), Reaction::Close);
        let alt_f4 = KeyPress {
            alt: true,
            ..press(VK_F4)
        };
        assert_eq!(page.key(alt_f4), Reaction::Close);
    }

    /// The menu offers the same as a click, and more.
    #[test]
    fn the_menu_of_an_item_knows_what_it_can_do() {
        let mut page = page(1, 9, &place(96, 1200, 1.0));
        use AppAction::{Open, Pin, RunAsAdmin, ShowInFolder, Unpin};
        assert_eq!(page.actions(0), [Open, Unpin, RunAsAdmin, ShowInFolder]);
        // The same app is pinned wherever it appears.
        assert_eq!(page.actions(1)[1], Unpin);
        assert_eq!(page.actions(2), [Open, Pin, RunAsAdmin, ShowInFolder]);
        assert_eq!(page.actions(99), []);
        let mut menu = |key, shift| {
            page.key(KeyPress {
                shift,
                ..press(key)
            })
        };
        assert_eq!(menu(VK_APPS, false), Reaction::Menu);
        assert_eq!(menu(VK_F10, true), Reaction::Menu);
        assert_eq!(menu(VK_F10, false), Reaction::Nothing);
        type_in(&mut page, "restart");
        let AppAction::Run(entry) = page.actions(0)[0] else {
            panic!("it does not open");
        };
        assert!(entry.name == "Restart" && page.actions(0)[0].needs_confirmation());
    }

    #[test]
    fn a_right_click_selects_what_its_menu_is_about() {
        let _live = live_test_lock();
        let _ole = OleGuard::new().unwrap();
        let mut renderer = Renderer::new().unwrap();
        let mut launcher = LauncherPopover::new(Rc::default()).unwrap();
        assert_eq!(launcher.subject(Some((100, 200))), None, "it is closed");
        for dpi in [96, 144] {
            let place = place(dpi, 1200, 1.0);
            let apps = Arc::new(apps(20));
            launcher
                .show(&renderer, &place, &[], apps, None, true)
                .unwrap();
            launcher.render(&mut renderer).unwrap();
            assert_eq!(launcher.subject(None), None, "nothing is selected");
            let area = launcher.page.as_ref().unwrap().layout.items[7];
            let k = dpi as f32 / 96.0;
            let at = ((area.center_x() * k) as i32, (area.center_y() * k) as i32);
            let found = launcher.subject(Some(at)).unwrap();
            assert_eq!(found.choice, Choice::Launch(app("App 007")));
            assert_eq!(found.actions[0], AppAction::Open);
            // The menu begins where the pointer is.
            let (left, top) = launcher.window().origin();
            let (x, y) = (found.corner.0 - left, found.corner.1 - top);
            assert!((x - area.center_x()).abs() <= 1.0 && (y - area.center_y()).abs() <= 1.0);
            let same = launcher.subject(None).unwrap();
            assert_eq!(same.choice, found.choice, "the key knows it as well");
            assert_eq!(
                launcher.subject(Some((2, 2))),
                None,
                "the field has no menu"
            );
            launcher.hide();
        }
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
        let hotspot = Reaction::Use(AppAction::Open, hotspot);
        assert_eq!(page.key(press(VK_RETURN)), hotspot);
        type_in(&mut page, "lock");
        let lock = Choice::System(entry("Lock"));
        let lock = Reaction::Use(AppAction::Run(entry("Lock")), lock);
        assert_eq!(page.key(press(VK_RETURN)), lock);
        page.state.set_files(files(&["Thesis.docx"]));
        type_in(&mut page, "thesis");
        let file = Choice::OpenFile("C:\\Me\\Documents\\Thesis.docx".into());
        let file = Reaction::Use(AppAction::Open, file);
        assert_eq!(page.key(press(VK_RETURN)), file);
    }

    #[test]
    fn the_card_offers_what_the_menu_offers() {
        let mut page = page(0, 9, &place(96, 1200, 1.0));
        assert!(page.card().is_none(), "the grid has none");
        type_in(&mut page, "app 00");
        settle(&mut page);
        let actions = page.actions(0);
        assert_eq!(page.card().unwrap().len(), actions.len());
        for (place, action) in actions.into_iter().enumerate() {
            let (x, y) = button(&page, place);
            let on = page.hit_test(x, y).unwrap();
            assert_eq!(on, Target::Action(place));
            let choice = Choice::Launch(app("App 000"));
            assert_eq!(click(&mut page, on), Some((action, choice)));
        }
        // It belongs to what is selected, and not to the first one.
        page.key(press(VK_DOWN));
        let second = click(&mut page, Target::Action(1)).unwrap();
        assert_eq!(second, (AppAction::Pin, Choice::Launch(app("App 001"))));
        // The app is pinned, the launcher stays open, and the button says so.
        let pinned = [app("App 001")];
        page.set_apps(&pinned, Arc::new(apps(9)));
        let again = click(&mut page, Target::Action(1)).unwrap();
        assert_eq!(again, (AppAction::Unpin, Choice::Launch(app("App 001"))));
        type_in(&mut page, "~~~~");
        page.state.reset(false);
        page.typed('~');
        assert!(page.card().is_none(), "nothing is selected");
    }

    #[test]
    fn keys_walk_to_the_card_and_back() {
        let mut page = page(0, 9, &place(96, 1200, 1.0));
        type_in(&mut page, "app 00");
        let mut go = |key| (page.key(press(key)) == Reaction::Changed, page.marked);
        assert_eq!(go(VK_LEFT), (false, None));
        assert_eq!(go(VK_RIGHT), (true, Some(0)));
        assert_eq!(go(VK_RIGHT), (false, Some(0)));
        assert_eq!(go(VK_UP), (false, Some(0)));
        assert_eq!(go(VK_DOWN), (true, Some(1)));
        let pin = Reaction::Use(AppAction::Pin, Choice::Launch(app("App 000")));
        assert_eq!(page.key(press(VK_RETURN)), pin);
        (0..9).for_each(|_| {
            page.key(press(VK_DOWN));
        });
        assert_eq!(page.marked, Some(3), "the last one");
        assert_eq!(page.key(press(VK_LEFT)), Reaction::Changed);
        assert_eq!((page.marked, page.state.selected()), (None, Some(0)));
        page.key(press(VK_DOWN));
        assert_eq!(page.state.selected(), Some(1), "back in the list");
        page.key(press(VK_RIGHT));
        page.typed('1');
        assert_eq!(page.marked, None);
        page.key(press(VK_RIGHT));
        assert!(point(&mut page, 0));
        assert_eq!(page.marked, None, "the pointer takes over");
    }

    #[test]
    fn tab_and_clicks_turn_to_another_kind_of_results() {
        let mut page = page(0, 30, &place(96, 1200, 1.0));
        assert_eq!(page.key(press(VK_TAB)), Reaction::Nothing, "in the grid");
        assert_eq!(page.tabs().count(), 0);
        page.set_files(Some(files(&["App notes.txt"])));
        type_in(&mut page, "app");
        settle(&mut page);
        let back = KeyPress {
            shift: true,
            ..press(VK_TAB)
        };
        page.key(press(VK_DOWN));
        assert_eq!(page.key(press(VK_TAB)), Reaction::Changed);
        assert_eq!(page.state.filter(), Filter::Apps);
        assert_eq!(page.state.selected(), Some(0));
        assert_eq!(page.layout.items.len(), 30);
        page.key(back);
        page.key(back);
        assert_eq!(page.state.filter(), Filter::Files);
        // The pill slides to the tab, and every tab can be clicked.
        settle(&mut page);
        for (filter, area) in page.tabs().collect::<Vec<_>>() {
            let on = page.hit_test(area.center_x(), area.center_y()).unwrap();
            assert_eq!(on, Target::Filter(filter));
            assert_eq!(click(&mut page, on), None);
            assert_eq!(page.state.filter(), filter);
            settle(&mut page);
            assert_eq!(page.layout.tab(page.slide.value(), page.scale), area);
        }
        // The title of a long group leads to the rest of it.
        page.key(press(VK_TAB));
        let title = page.layout.titles.iter().find(|title| title.more.is_some());
        let area = title.unwrap().more_area(page.scale);
        let on = page.hit_test(area.center_x(), area.center_y());
        assert_eq!(on, Some(Target::Filter(Filter::Apps)));
        // A new search begins with everything.
        page.key(press(VK_TAB));
        type_in(&mut page, "app");
        assert_eq!(
            (page.state.filter(), page.slide.target()),
            (Filter::All, 0.0)
        );
    }

    /// Between a line and the card are other lines.
    #[test]
    fn a_pointer_on_its_way_to_the_card_selects_nothing() {
        let mut page = page(0, 30, &place(96, 1200, 1.0));
        type_in(&mut page, "app");
        settle(&mut page);
        point(&mut page, 3);
        assert_eq!(page.state.selected(), Some(3));
        // From the fourth line to the main button, which is higher.
        let from = shown(&page, 3);
        let (from, to) = ((from.center_x(), from.center_y()), button(&page, 0));
        let mut crossed = 0;
        for step in 1..=20 {
            let share = step as f32 / 20.0;
            let spot = (
                from.0 + (to.0 - from.0) * share,
                from.1 + (to.1 - from.1) * share,
            );
            let on = page.hit_test(spot.0, spot.1);
            crossed += usize::from(matches!(on, Some(Target::Item(index)) if index != 3));
            page.moved((spot.0 as i32, spot.1 as i32), spot, on);
            page.tick(1.0 / 60.0);
        }
        assert!(crossed > 0, "it has crossed another line");
        assert_eq!(page.state.selected(), Some(3));
        assert_eq!(page.passing, None, "it has arrived");
        // Whoever stops on a line has chosen it.
        let (start, stop) = (shown(&page, 3), shown(&page, 2));
        page.spot = (start.x + 20.0, start.y + 2.0);
        let spot = (start.x + 60.0, stop.bottom() - 2.0);
        page.moved((1, 1), spot, Some(Target::Item(2)));
        assert_eq!(page.state.selected(), Some(3));
        assert!(page.is_moving(), "it waits");
        page.passing = Some(Instant::now() - REST);
        page.tick(1.0 / 60.0);
        assert_eq!((page.state.selected(), page.passing), (Some(2), None));
        // A click does not wait, and neither do those who go up or down.
        page.spot = (start.x + 20.0, stop.y + 2.0);
        let spot = (start.x + 60.0, start.y + 2.0);
        page.moved((2, 2), spot, Some(Target::Item(3)));
        let clicked = click(&mut page, Target::Item(3)).unwrap().1;
        assert_eq!(Some(clicked), page.choice(3));
        assert!(point(&mut page, 1) && page.state.selected() == Some(1));
    }

    #[test]
    fn a_low_pane_has_no_card_and_whole_lines() {
        let place = place(192, 1200, 1.4);
        let mut page = page(0, 9, &place);
        type_in(&mut page, "app");
        settle(&mut page);
        let is_low = page.layout.card.is_none();
        let row = page.layout.items[0];
        assert_eq!(is_low, (row.w - page.layout.field.w).abs() < 0.01);
        if is_low {
            assert_eq!(page.key(press(VK_RIGHT)), Reaction::Nothing);
        }
        page.room.1 = 200.0 * page.scale;
        page.lay_out();
        assert_eq!(page.layout.card, None);
        assert!((page.layout.items[0].w - page.layout.field.w).abs() < 0.01);
        assert_eq!(page.key(press(VK_RIGHT)), Reaction::Nothing);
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
            let entry = entry(name);
            let choice = Some((AppAction::Run(entry), Choice::System(entry)));
            assert_eq!(page.use_item(0, 0, start), None);
            assert!(page.armed.is_on(0));
            let soon = start + DOUBLE_CLICK / 2;
            assert_eq!(page.use_item(0, 0, soon), None, "a double click");
            assert_eq!(page.use_item(0, 0, start + SECOND), choice);
            // The key changes what the line says.
            type_in(&mut page, query);
            assert!(!page.armed.is_on(0), "another text forgets the first press");
            assert_eq!(page.key(press(VK_RETURN)), Reaction::Changed);
            assert!(page.armed.is_on(0));
            // The button on the card asks as well.
            type_in(&mut page, query);
            assert_eq!(click(&mut page, Target::Action(0)), None);
            assert!(page.armed.is_on(0));
            assert_eq!(page.use_item(0, 0, Instant::now() + SECOND), choice);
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
                point(page, 1);
                point(page, 0);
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
            assert_eq!(page.use_item(0, 0, start), None);
            leave(&mut page);
            assert_eq!(page.state.selected(), Some(0));
            assert_eq!(page.use_item(0, 0, start + SECOND), None);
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
        page.use_item(0, 0, Instant::now() - SECOND);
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
        let names: Vec<_> = titles.iter().map(|title| title.text).collect();
        assert_eq!(names[..2], ["Best match", "Apps"]);
        assert_eq!(names[names.len() - 2..], ["Files & Folders", "Web"]);
        assert_eq!(items.len(), page.state.len());
        for (title, section) in titles.iter().zip(page.state.sections()) {
            assert!(title.area.bottom() <= items[section.start].y);
            if section.start > 0 {
                assert!(title.area.y >= items[section.start - 1].bottom());
            }
            let rows = &items[section.start..section.end()];
            assert!(rows.windows(2).all(|pair| pair[0].bottom() == pair[1].y));
        }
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
            settle(&mut page);
            let main = {
                let (x, y) = button(&page, 0);
                let width = page.layout.card.unwrap().w;
                RectF::new(x - width / 2.0, y - 18.0, width, 36.0).to_px(scale)
            };
            let px = |dips: f32| (dips * scale).ceil() as u32;
            let size = (px(page.room.0), px(page.room.1));
            renderer
                .resize_surface(&mut surface, size.0, size.1, dpi)
                .unwrap();
            let glass = Glass {
                rect: page.pane(),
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
                page.use_item(index, 0, Instant::now());
                let red = red(&page);
                let row = page.on_screen(&page.layout.items[index]).to_px(scale);
                let on = |area: &RectPx| red.iter().filter(|(x, y)| area.contains(*x, *y)).count();
                assert!(on(&row) > 100 && on(&main) > 1000, "both ask");
                assert_eq!(on(&row) + on(&main), red.len(), "and nothing else");
            }
        }
    }

    /// The launcher may open below the pointer. Enter must not start that app.
    #[test]
    fn a_pointer_that_rests_selects_nothing() {
        let mut page = page(0, 9, &place(96, 1200, 1.0));
        page.pointer = Some((90, 200));
        let (spot, third) = ((90.0, 200.0), Some(Target::Item(3)));
        assert!(!page.moved((90, 200), spot, third));
        assert_eq!(page.state.selected(), None);
        assert!(page.moved((91, 200), spot, third));
        assert_eq!(page.state.selected(), Some(3));
        // The keys win until the pointer moves again.
        page.key(press(VK_RIGHT));
        assert!(!page.moved((91, 200), spot, third));
        assert_eq!(page.state.selected(), Some(4));
        // Between two items, the last one stays.
        page.moved((91, 201), spot, None);
        assert_eq!(page.state.selected(), Some(4));
    }

    #[test]
    fn the_wheel_selects_what_comes_below_the_pointer() {
        let mut page = page(0, 60, &place(96, 1200, 1.0));
        point(&mut page, 0);
        assert_eq!(page.state.selected(), Some(0));
        page.wheel(-1.0);
        settle(&mut page);
        let on = page.hit_test(page.spot.0, page.spot.1);
        let selected = page.state.selected();
        assert!(selected > Some(0) && selected.map(Target::Item) == on);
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
        page.key(press(VK_TAB));
        assert_eq!(page.note(), Some("No apps found"));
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
                    settle(&mut page);
                    let px = |dips: f32| (dips * scale).ceil() as u32;
                    let size = (px(page.room.0), px(page.room.1));
                    renderer
                        .resize_surface(&mut surface, size.0, size.1, dpi)
                        .unwrap();
                    let glass = Glass {
                        rect: page.pane(),
                        radius: theme::PANE_RADIUS,
                        tint: renderer.style().popover(),
                        rim: Rim::Control,
                    };
                    let frame = renderer.pixels(&surface, ink, |canvas| {
                        page.draw(&mut Painter::new(canvas), &glass);
                    });
                    let blue = frame.places(|[b, _, r, _]| b.saturating_sub(*r) > 100);
                    let field = page.layout.field.to_px(scale);
                    // The best match has a thin bar at its left edge, which is just as blue.
                    let is_caret = |(x, y): &(i32, i32)| field.contains(*x, *y);
                    let (blue, bar): (Vec<_>, Vec<_>) = blue.into_iter().partition(is_caret);
                    let first = page.layout.items[0];
                    let edge = RectF { w: 5.0, ..first }.to_px(scale);
                    assert!(bar.iter().all(|(x, y)| edge.contains(*x, *y)));
                    assert_eq!(bar.is_empty(), !page.state.is_best_match(0), "{text:?}");
                    let columns: Vec<_> = blue.iter().map(|(x, _)| *x).collect();
                    let (left, right) = (columns.iter().min(), columns.iter().max());
                    let (left, right) = (*left.unwrap(), *right.unwrap());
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
            let k = dpi as f32 / 96.0;
            let width = |launcher: &LauncherPopover| launcher.window().bounds().width() as f32 / k;
            assert!(
                (width(&launcher) - 580.0).abs() < 1.5,
                "not where it could grow"
            );
            let wanted = launcher.missing_icons(&renderer);
            assert!(wanted.len() > 12 && wanted.len() < 50, "{}", wanted.len());
            renderer.upload_icon(&wanted[0].key, None).unwrap();
            let left = launcher.missing_icons(&renderer).len();
            assert!(left < wanted.len(), "nothing is loaded twice");
            renderer.clear_icons();

            // Also what is typed is drawn, and stays when the dock changes.
            launcher.typed('4');
            launcher
                .show(&renderer, &place, &apps(4), installed, files, true)
                .unwrap();
            launcher.render(&mut renderer).unwrap();
            assert!((width(&launcher) - 650.0).abs() < 1.5);
            // What is selected has a large picture of its own.
            launcher.key(press(VK_DOWN));
            let wanted = launcher.missing_icons(&renderer);
            let (large, small) = (&wanted[0], &wanted[1]);
            assert!(large.key.starts_with(&small.key) || large.size > small.size);
            assert_eq!(large.size, (52.0 * k).ceil() as u32);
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
