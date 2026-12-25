//! The menus above the dock: the power menu of the launcher, and one for each app, on the
//! dock as well as in the launcher.

use std::borrow::Cow;
use std::rc::Rc;
use std::time::Instant;

use windows::core::Result;

use crate::core::app_actions::AppAction;
use crate::core::events::{Key, Surface};
use crate::core::geometry::RectF;
use crate::platform::window::{cursor_position, EventQueue};
use crate::ui::compositor::{Glass, Renderer, Rim, TextAlign};
use crate::ui::icons_vec::Symbol;
use crate::ui::painter::Painter;
use crate::ui::popover::{Armed, Placement, PopoverWindow, Selection};
use crate::ui::theme;

/// What a choice does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Command {
    /// Opens a page of the Windows settings, or one of the tools of Windows.
    Open(&'static str),
    Terminal {
        as_admin: bool,
    },
    Search,
    Run,
    Lock,
    Sleep,
    SignOut,
    Restart,
    ShutDown,
    ShowDesktop,
    /// Does something with the app that the menu belongs to.
    App(AppAction),
}

impl Command {
    /// Whether a slip of the pointer would cost work that is not saved.
    fn needs_confirmation(self) -> bool {
        match self {
            Self::App(action) => action.needs_confirmation(),
            _ => matches!(self, Self::Restart | Self::ShutDown),
        }
    }
}

/// One line of a menu, or the buttons that stand side by side in it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Entry {
    Item(Command, Cow<'static, str>),
    Separator,
    /// Only symbols. The line below them names the chosen one, or else all of them.
    Buttons(&'static str, &'static [(Command, Symbol, &'static str)]),
}

const SESSION: [(Command, Symbol, &str); 5] = [
    (Command::Lock, Symbol::Lock, "Lock"),
    (Command::Sleep, Symbol::Sleep, "Sleep"),
    (Command::SignOut, Symbol::SignOut, "Sign out"),
    (Command::Restart, Symbol::Restart, "Restart"),
    (Command::ShutDown, Symbol::ShutDown, "Shut down"),
];

/// The entries of the menu that Windows opens with Win+X, in the same order.
pub fn power_menu() -> Vec<Entry> {
    let item = |command, label: &'static str| Entry::Item(command, label.into());
    let open = |label, target| item(Command::Open(target), label);
    vec![
        open("Installed apps", "ms-settings:appsfeatures"),
        open("Power Options", "ms-settings:powersleep"),
        open("Event Viewer", "eventvwr.msc"),
        open("System", "ms-settings:about"),
        open("Device Manager", "devmgmt.msc"),
        open("Network Connections", "ncpa.cpl"),
        open("Disk Management", "diskmgmt.msc"),
        open("Computer Management", "compmgmt.msc"),
        Entry::Separator,
        item(Command::Terminal { as_admin: false }, "Terminal"),
        item(Command::Terminal { as_admin: true }, "Terminal (Admin)"),
        Entry::Separator,
        open("Task Manager", "taskmgr.exe"),
        open("Settings", "ms-settings:"),
        open("File Explorer", "explorer.exe"),
        item(Command::Search, "Search"),
        item(Command::Run, "Run"),
        Entry::Separator,
        Entry::Buttons("Shut down or sign out", &SESSION),
        item(Command::ShowDesktop, "Show Desktop"),
    ]
}

/// The menu of an app. What ends something stands apart, at the end.
pub fn app_menu(actions: &[AppAction]) -> Vec<Entry> {
    let mut entries = Vec::with_capacity(actions.len() + 1);
    let mut before: Option<&AppAction> = None;
    for action in actions {
        if action.is_ending() && before.is_some_and(|before| !before.is_ending()) {
            entries.push(Entry::Separator);
        }
        entries.push(Entry::Item(Command::App(*action), action.label()));
        before = Some(action);
    }
    entries
}

// ----- layout -------------------------------------------------------------

const WIDTH: f32 = theme::GLASS_MENU_WIDTH;
/// Between the edge of the pane and its entries. The marked line has the same
/// center for its corners as the pane.
const INSET: f32 = 6.0;
const ITEM_HEIGHT: f32 = 28.0;
const TEXT_INSET: f32 = 12.0;
const SEPARATOR_HEIGHT: f32 = 9.0;
const BUTTONS_HEIGHT: f32 = 40.0;
const BUTTON_DIAMETER: f32 = 34.0;
const HINT_HEIGHT: f32 = 20.0;

/// Something that a click or Enter chooses.
#[derive(Debug, Clone, PartialEq)]
struct Choice {
    command: Command,
    label: Cow<'static, str>,
    /// `None` for a line of text.
    symbol: Option<Symbol>,
    area: RectF,
}

/// Where everything is, in window DIPs.
#[derive(Debug, Clone, PartialEq)]
struct Layout {
    /// The scale of the popover, or less where the monitor is too low for that.
    scale: f32,
    pane: RectF,
    /// From top to bottom.
    choices: Vec<Choice>,
    rules: Vec<RectF>,
    /// The line below the buttons, and what it says when none of them is chosen.
    hint: Option<(RectF, &'static str)>,
}

impl Layout {
    fn new(entries: &[Entry], place: &Placement) -> Self {
        let height_of = |entry: &Entry| match entry {
            Entry::Item(..) => ITEM_HEIGHT,
            Entry::Separator => SEPARATOR_HEIGHT,
            Entry::Buttons(..) => BUTTONS_HEIGHT + HINT_HEIGHT,
        };
        let height = 2.0 * INSET + entries.iter().map(height_of).sum::<f32>();
        let s = place.fit(WIDTH, height);
        let rect = |x: f32, y: f32, w: f32, h: f32| RectF::new(x * s, y * s, w * s, h * s);

        let mut layout = Self {
            scale: s,
            pane: rect(0.0, 0.0, WIDTH, height),
            choices: Vec::new(),
            rules: Vec::new(),
            hint: None,
        };
        let (width, mut y) = (WIDTH - 2.0 * INSET, INSET);
        for entry in entries {
            match entry {
                Entry::Item(command, label) => layout.choices.push(Choice {
                    command: *command,
                    label: label.clone(),
                    symbol: None,
                    area: rect(INSET, y, width, ITEM_HEIGHT),
                }),
                Entry::Separator => {
                    let x = INSET + TEXT_INSET;
                    let middle = y + SEPARATOR_HEIGHT / 2.0;
                    let width = width - 2.0 * TEXT_INSET;
                    layout.rules.push(rect(x, middle, width, 1.0));
                }
                Entry::Buttons(hint, buttons) => {
                    let step = width / buttons.len() as f32;
                    for (index, (command, symbol, label)) in buttons.iter().enumerate() {
                        let x = INSET + index as f32 * step;
                        layout.choices.push(Choice {
                            command: *command,
                            label: (*label).into(),
                            symbol: Some(*symbol),
                            area: rect(x, y, step, BUTTONS_HEIGHT),
                        });
                    }
                    let line = rect(INSET, y + BUTTONS_HEIGHT, width, HINT_HEIGHT - 2.0);
                    layout.hint = Some((line, *hint));
                }
            }
            y += height_of(entry);
        }
        layout
    }

    fn hit_test(&self, x: f32, y: f32) -> Option<usize> {
        let mut choices = self.choices.iter();
        choices.position(|choice| choice.area.contains(x, y))
    }

    /// Where an arrow key leads. Up and down go through everything, in a circle.
    fn step(&self, from: Option<usize>, key: Key) -> Option<usize> {
        let last = self.choices.len().checked_sub(1)?;
        let is_button = |index: usize| {
            let choice = self.choices.get(index);
            choice.is_some_and(|choice| choice.symbol.is_some())
        };
        match (key, from) {
            (Key::Down, None) => Some(0),
            (Key::Down, Some(index)) => Some(if index == last { 0 } else { index + 1 }),
            (Key::Up, None | Some(0)) => Some(last),
            (Key::Up, Some(index)) => Some(index - 1),
            (Key::Left, Some(index)) if index > 0 && is_button(index) && is_button(index - 1) => {
                Some(index - 1)
            }
            (Key::Right, Some(index)) if is_button(index) && is_button(index + 1) => {
                Some(index + 1)
            }
            _ => from,
        }
    }
}

// ----- page ---------------------------------------------------------------

/// An open menu.
#[derive(Debug)]
struct Page {
    entries: Vec<Entry>,
    layout: Layout,
    selection: Selection,
    /// The line or the button that is waiting for its second click.
    armed: Armed,
}

impl Page {
    fn new(entries: Vec<Entry>, layout: Layout) -> Self {
        Self {
            entries,
            layout,
            selection: Selection::default(),
            armed: Armed::default(),
        }
    }

    fn command(&self, index: usize) -> Command {
        self.layout.choices[index].command
    }

    /// Changes what is chosen. What is not chosen any more needs two clicks again.
    fn select<T>(&mut self, change: impl FnOnce(&mut Selection) -> T) -> T {
        let result = change(&mut self.selection);
        self.armed.keep(self.selection.chosen());
        result
    }

    /// Returns what a click or Enter does. The first one on something that needs two of
    /// them only arms it.
    fn confirm(&mut self, index: usize, now: Instant) -> Option<Command> {
        let command = self.command(index);
        let is_confirmed = !command.needs_confirmation() || self.armed.confirm(index, now);
        is_confirmed.then_some(command)
    }

    /// Returns what Enter has confirmed.
    fn key(&mut self, key: Key, now: Instant) -> Option<Command> {
        let chosen = self.selection.chosen();
        match key {
            Key::Enter => return self.confirm(chosen?, now),
            Key::Escape | Key::Backspace | Key::Delete => {}
            Key::Tab | Key::BackTab | Key::Copy => {}
            Key::Up | Key::Down | Key::Left | Key::Right => {
                let next = self.layout.step(chosen, key);
                self.select(|selection| selection.choose(next));
            }
        }
        None
    }

    fn is_armed(&self, index: usize) -> bool {
        self.armed.is_on(index)
    }

    /// What the line below the buttons says about the chosen one.
    fn hint(&self) -> Option<Cow<'_, str>> {
        let (index, _) = self.selection.active()?;
        let choice = &self.layout.choices[index];
        choice.symbol?;
        Some(self.label(index))
    }

    /// What it says there, or the warning before the second click.
    fn label(&self, index: usize) -> Cow<'_, str> {
        let label = &*self.layout.choices[index].label;
        if self.is_armed(index) {
            format!("Click again to {label}").into()
        } else {
            label.into()
        }
    }

    fn draw(&self, painter: &mut Painter, glass: &Glass) {
        let (layout, ink, s) = (&self.layout, painter.ink, painter.s);
        let active = self.selection.active();
        let state = |index: usize| active.filter(|(on, _)| *on == index);
        let choices = || layout.choices.iter().enumerate();

        for (index, choice) in choices().filter(|(_, choice)| choice.symbol.is_none()) {
            let line = painter.canvas.on_pixels(&choice.area);
            if self.is_armed(index) {
                painter.canvas.fill(&line, line.h / 2.0, theme::ACCENT_RED);
                if let Some((_, true)) = state(index) {
                    let pressed = theme::CARD_HIGHLIGHT;
                    painter.canvas.fill(&line, line.h / 2.0, pressed);
                }
            } else if let Some((_, is_pressed)) = state(index) {
                // Clearer than elsewhere, because Enter goes to this line.
                painter.canvas.recess(&line, line.h / 2.0);
                painter.highlight(&line, line.h / 2.0, is_pressed);
            }
        }
        painter.canvas.glass(glass);
        for rule in &layout.rules {
            painter.canvas.rule(rule);
        }

        for (index, choice) in choices() {
            let area = &choice.area;
            let Some(symbol) = choice.symbol else {
                let inset = TEXT_INSET * s;
                let text = RectF::new(area.x + inset, area.y, area.w - 2.0 * inset, area.h);
                let label = self.label(index);
                if self.is_armed(index) {
                    painter.leading_on_accent(&label, &text);
                } else {
                    painter.label(&label, &text, TextAlign::Leading, ink.primary);
                }
                continue;
            };
            let (x, y) = (area.center_x(), area.center_y());
            let circle = painter.square(x, y, BUTTON_DIAMETER);
            if self.is_armed(index) {
                painter.badge(symbol, &circle, 18.0, theme::ACCENT_RED);
                if let Some((_, true)) = state(index) {
                    painter.highlight(&circle, circle.w / 2.0, false);
                }
                continue;
            }
            painter.canvas.recess(&circle, circle.w / 2.0);
            if let Some((_, is_pressed)) = state(index) {
                painter.highlight(&circle, circle.w / 2.0, is_pressed);
            }
            let square = painter.square(x, y, 18.0);
            painter.canvas.symbol(symbol, &square, ink.primary);
        }
        if let Some((line, all)) = &layout.hint {
            let hint = self.hint().unwrap_or((*all).into());
            painter.caption(&hint, line, TextAlign::Center);
        }
    }
}

// ----- window -------------------------------------------------------------

pub struct GlassMenu {
    /// `None` while no menu is open.
    page: Option<Page>,
    /// It lies on the launcher, and not on the desktop.
    is_above_icons: bool,
    window: PopoverWindow,
}

impl GlassMenu {
    pub fn new(queue: Rc<EventQueue>) -> Result<Self> {
        Ok(Self {
            page: None,
            is_above_icons: false,
            window: PopoverWindow::new(Surface::Menu, queue)?,
        })
    }

    pub fn window(&self) -> &PopoverWindow {
        &self.window
    }

    /// Opens a menu with these entries, or moves it: above the dock, or beside a point in
    /// the launcher, in monitor DIPs. The caller renders it next.
    pub fn show(
        &mut self,
        renderer: &Renderer,
        place: &Placement,
        beside: Option<(f32, f32)>,
        entries: Vec<Entry>,
    ) -> Result<()> {
        let layout = Layout::new(&entries, place);
        let pane = layout.pane;
        let scaled = Placement {
            scale: layout.scale,
            ..*place
        };
        let rect = match beside {
            Some(point) => place.rect_beside(point, pane.w, pane.h),
            None => place.rect(pane.w, pane.h),
        };
        self.window.open(renderer, &scaled, &rect)?;
        self.is_above_icons = beside.is_some();
        match &mut self.page {
            // What was chosen stays while the entries do.
            Some(page) if page.entries == entries => page.layout = layout,
            _ => {
                let mut page = Page::new(entries, layout);
                let bounds = self.window.bounds();
                let cursor = cursor_position();
                let cursor = cursor.map(|(x, y)| (x - bounds.left, y - bounds.top));
                page.selection = Selection::around(cursor);
                self.page = Some(page);
            }
        }
        Ok(())
    }

    pub fn hide(&mut self) {
        self.page = None;
        self.window.hide();
    }

    fn hit_test(&self, x: i32, y: i32) -> Option<usize> {
        let (x, y) = self.window.to_dips(x, y);
        self.page.as_ref()?.layout.hit_test(x, y)
    }

    pub fn press(&mut self, x: i32, y: i32) {
        let on = self.hit_test(x, y);
        if let Some(page) = &mut self.page {
            page.select(|selection| selection.press(on));
        }
    }

    /// Returns whether something looks different.
    pub fn moved(&mut self, x: i32, y: i32) -> bool {
        let on = self.hit_test(x, y);
        let page = self.page.as_mut();
        page.is_some_and(|page| page.select(|selection| selection.moved((x, y), on)))
    }

    /// Returns what was clicked.
    pub fn release(&mut self, x: i32, y: i32) -> Option<Command> {
        let on = self.hit_test(x, y);
        let page = self.page.as_mut()?;
        let index = page.select(|selection| selection.release(on))?;
        page.confirm(index, Instant::now())
    }

    /// Returns whether something looks different.
    pub fn left(&mut self) -> bool {
        let page = self.page.as_mut();
        page.is_some_and(|page| page.select(Selection::left))
    }

    /// The pointer was taken away in the middle of a press.
    pub fn cancel(&mut self) {
        if let Some(page) = &mut self.page {
            page.selection.cancel();
        }
    }

    /// Follows the arrow keys, and returns what Enter has confirmed.
    pub fn key(&mut self, key: Key) -> Option<Command> {
        self.page.as_mut()?.key(key, Instant::now())
    }

    pub fn tick(&mut self, dt: f32) {
        self.window.tick(dt);
    }

    /// Draws a frame. Does nothing while no menu is open.
    pub fn render(&mut self, renderer: &mut Renderer) -> Result<()> {
        let Some(page) = &self.page else {
            return Ok(());
        };
        let style = renderer.style();
        let glass = Glass {
            rect: page.layout.pane,
            radius: theme::PANE_RADIUS * page.layout.scale,
            tint: if self.is_above_icons {
                style.above_icons(&renderer.ink())
            } else {
                style.popover()
            },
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
    use crate::platform::{live_test_lock, OleGuard};
    use crate::ui::popover::tests::place;
    use crate::ui::popover::DOUBLE_CLICK;
    use std::time::Duration;

    fn labels(entries: &[Entry]) -> Vec<String> {
        let label = |entry: &Entry| match entry {
            Entry::Item(_, label) => label.to_string(),
            Entry::Separator => "-".into(),
            Entry::Buttons(_, buttons) => {
                let names = buttons.iter().map(|(_, _, name)| *name);
                names.collect::<Vec<_>>().join(" | ")
            }
        };
        entries.iter().map(label).collect()
    }

    fn page(entries: Vec<Entry>) -> Page {
        let layout = Layout::new(&entries, &place(96, 1200, 1.0));
        Page::new(entries, layout)
    }

    fn index_of(page: &Page, command: Command) -> usize {
        let mut choices = page.layout.choices.iter();
        choices
            .position(|choice| choice.command == command)
            .unwrap()
    }

    /// The same groups as in the menu that Windows keeps on Win+X.
    #[test]
    fn the_power_menu_has_everything_of_win_x() {
        let expected = [
            "Installed apps",
            "Power Options",
            "Event Viewer",
            "System",
            "Device Manager",
            "Network Connections",
            "Disk Management",
            "Computer Management",
            "-",
            "Terminal",
            "Terminal (Admin)",
            "-",
            "Task Manager",
            "Settings",
            "File Explorer",
            "Search",
            "Run",
            "-",
            "Lock | Sleep | Sign out | Restart | Shut down",
            "Show Desktop",
        ];
        assert_eq!(labels(&power_menu()), expected);
        let page = page(power_menu());
        let commands: Vec<_> = page.layout.choices.iter().map(|c| c.command).collect();
        for (index, command) in commands.iter().enumerate() {
            assert!(
                !commands[index + 1..].contains(command),
                "{command:?} twice"
            );
        }
        for (name, target) in [
            ("Installed apps", "ms-settings:appsfeatures"),
            ("Power Options", "ms-settings:powersleep"),
            ("Event Viewer", "eventvwr.msc"),
            ("System", "ms-settings:about"),
            ("Device Manager", "devmgmt.msc"),
            ("Network Connections", "ncpa.cpl"),
            ("Disk Management", "diskmgmt.msc"),
            ("Computer Management", "compmgmt.msc"),
            ("Task Manager", "taskmgr.exe"),
            ("Settings", "ms-settings:"),
            ("File Explorer", "explorer.exe"),
        ] {
            let entry = Entry::Item(Command::Open(target), name.into());
            assert!(power_menu().contains(&entry), "{name}");
        }
    }

    /// An app that runs with this many windows.
    fn running(windows: usize) -> Vec<Entry> {
        app_menu(&[
            AppAction::NewWindow,
            AppAction::Unpin,
            AppAction::RunAsAdmin,
            AppAction::ShowInFolder,
            AppAction::CloseWindows(windows),
            AppAction::EndTask,
        ])
    }

    fn resting() -> Vec<Entry> {
        app_menu(&[AppAction::Open, AppAction::Unpin])
    }

    #[test]
    fn what_ends_something_stands_apart_in_the_menu_of_an_app() {
        assert_eq!(labels(&resting()), ["Open", "Unpin from dock"]);
        assert_eq!(
            labels(&running(3)),
            [
                "New window",
                "Unpin from dock",
                "Run as administrator",
                "Open file location",
                "-",
                "Close 3 windows",
                "End task",
            ]
        );
        let only = app_menu(&[AppAction::CloseWindows(1), AppAction::EndTask]);
        assert_eq!(labels(&only), ["Close window", "End task"], "from nothing");
        assert_eq!(app_menu(&[]), []);
    }

    #[test]
    fn end_task_needs_a_second_click_and_says_so_in_its_line() {
        let (mut page, start) = (page(running(1)), Instant::now());
        let end = Command::App(AppAction::EndTask);
        let index = index_of(&page, end);
        assert_eq!(index, page.layout.choices.len() - 1, "the last line");
        page.select(|selection| selection.choose(Some(index)));
        assert_eq!(page.label(index), "End task");
        assert_eq!(page.confirm(index, start), None);
        assert!(page.is_armed(index));
        assert_eq!(page.label(index), "Click again to End task");
        assert_eq!(page.hint(), None, "there is no line below it");
        // The second half of a double click does not count.
        let soon = start + Duration::from_millis(100);
        assert_eq!(page.confirm(index, soon), None);
        assert_eq!(page.confirm(index, soon + SECOND), Some(end));

        // Closing a window is polite, and the app can still ask.
        let close = Command::App(AppAction::CloseWindows(1));
        let above = index_of(&page, close);
        page.select(|selection| selection.choose(Some(above)));
        assert!(!page.is_armed(index), "forgotten on the way");
        assert_eq!(page.confirm(above, start), Some(close));
        // The keys need two as well.
        page.key(Key::Down, start);
        assert_eq!(page.key(Key::Enter, start), None);
        assert_eq!(page.key(Key::Enter, start + SECOND), Some(end));
    }

    #[test]
    fn everything_has_a_place_of_its_own() {
        for entries in [power_menu(), resting(), running(2)] {
            for scale in [1.0, 1.4] {
                let place = place(96, 1600, scale);
                let layout = Layout::new(&entries, &place);
                assert_eq!(layout.scale, scale);
                assert!((layout.pane.w - 236.0 * scale).abs() < 0.01);
                let mut parts: Vec<RectF> = layout.choices.iter().map(|c| c.area).collect();
                parts.extend(&layout.rules);
                parts.extend(layout.hint.map(|(rect, _)| rect));
                let count = parts.len();
                parts.sort_by(|a, b| (a.y, a.x).partial_cmp(&(b.y, b.x)).unwrap());
                for (index, part) in parts.iter().enumerate() {
                    assert_eq!(layout.pane.union(*part), layout.pane, "{part:?}");
                    for other in &parts[index + 1..count] {
                        let apart = part.right() <= other.x + 0.01
                            || other.right() <= part.x + 0.01
                            || part.bottom() <= other.y + 0.01;
                        assert!(apart, "{part:?} and {other:?} overlap");
                    }
                }
                // No gap where a click would do nothing between two items.
                let (first, second) = (layout.choices[0].area, layout.choices[1].area);
                assert!((first.bottom() - second.y).abs() < 0.01);
            }
        }
    }

    #[test]
    fn menus_stay_out_of_nusas_zone() {
        for dpi in [96, 120, 144] {
            for height in [1600, 1200, 1080, 900] {
                for scale in [1.0, 1.4] {
                    for anchor_x in [20.0, 400.0, 1200.0] {
                        let place = Placement {
                            anchor_x,
                            ..place(dpi, height, scale)
                        };
                        let layout = Layout::new(&power_menu(), &place);
                        let rect = place.rect(layout.pane.w, layout.pane.h);
                        assert!(rect.y >= 240.0, "{height} px, {dpi} dpi: {rect:?}");
                        assert_eq!(rect.bottom(), place.bottom);
                        assert!(rect.x >= 8.0 && layout.scale <= scale);
                    }
                }
            }
        }
        // The laptop of this project shows it in full size.
        assert_eq!(Layout::new(&power_menu(), &place(96, 1200, 1.0)).scale, 1.0);
    }

    fn chosen(page: &Page) -> Option<Command> {
        let chosen = page.selection.chosen();
        chosen.map(|index| page.command(index))
    }

    #[test]
    fn arrow_keys_reach_everything_and_start_over() {
        let (mut page, now) = (page(power_menu()), Instant::now());
        let count = page.layout.choices.len();
        assert_eq!(count, 8 + 2 + 5 + 5 + 1);
        assert_eq!(chosen(&page), None, "nothing is chosen in advance");
        for index in (0..count).chain([0, 1]) {
            assert_eq!(page.key(Key::Down, now), None);
            assert_eq!(page.selection.chosen(), Some(index));
        }
        page.key(Key::Up, now);
        page.key(Key::Up, now);
        assert_eq!(chosen(&page), Some(Command::ShowDesktop), "backwards");
        page.key(Key::Up, now);
        assert_eq!(chosen(&page), Some(Command::ShutDown));

        let mut page = super::tests::page(running(1));
        page.key(Key::Up, now);
        let end = Command::App(AppAction::EndTask);
        assert_eq!(chosen(&page), Some(end), "from the end");
    }

    #[test]
    fn left_and_right_stay_among_the_buttons() {
        let (mut page, now) = (page(power_menu()), Instant::now());
        page.key(Key::Right, now);
        assert_eq!(chosen(&page), None);
        page.key(Key::Down, now);
        for key in [Key::Right, Key::Left] {
            page.key(key, now);
            assert_eq!(page.selection.chosen(), Some(0), "an item is not in a row");
        }
        let lock = index_of(&page, Command::Lock);
        page.selection.choose(Some(lock));
        for expected in [
            Command::Sleep,
            Command::SignOut,
            Command::Restart,
            Command::ShutDown,
            Command::ShutDown,
        ] {
            page.key(Key::Right, now);
            assert_eq!(chosen(&page), Some(expected));
        }
        for _ in 0..6 {
            page.key(Key::Left, now);
        }
        assert_eq!(chosen(&page), Some(Command::Lock));
    }

    #[test]
    fn enter_confirms_what_is_chosen_and_nothing_else() {
        let (mut page, now) = (page(running(1)), Instant::now());
        assert_eq!(page.key(Key::Enter, now), None);
        page.key(Key::Down, now);
        page.key(Key::Down, now);
        let unpin = Command::App(AppAction::Unpin);
        assert_eq!(page.key(Key::Enter, now), Some(unpin));
        assert_eq!(page.key(Key::Escape, now), None, "that is not a choice");
    }

    const SECOND: Duration = Duration::from_secs(1);

    #[test]
    fn restart_and_shut_down_need_a_second_click() {
        let start = Instant::now();
        for (command, hint) in [
            (Command::Restart, "Click again to Restart"),
            (Command::ShutDown, "Click again to Shut down"),
        ] {
            let mut page = page(power_menu());
            let index = index_of(&page, command);
            page.select(|selection| selection.choose(Some(index)));
            let name = page.hint().unwrap().into_owned();
            assert!(!page.is_armed(index) && hint.ends_with(&name));
            assert_eq!(page.confirm(index, start), None);
            assert!(page.is_armed(index));
            assert_eq!(page.hint().unwrap(), hint);
            assert_eq!(page.confirm(index, start + SECOND), Some(command));
        }
        for command in [Command::Lock, Command::Sleep, Command::SignOut] {
            let mut page = page(power_menu());
            let index = index_of(&page, command);
            assert_eq!(page.confirm(index, start), Some(command), "one is enough");
        }
    }

    /// Nobody has read the warning between the two clicks of a double click.
    #[test]
    fn a_double_click_is_no_confirmation() {
        let (mut page, start) = (page(power_menu()), Instant::now());
        let index = index_of(&page, Command::ShutDown);
        page.select(|selection| selection.choose(Some(index)));
        let mut now = start;
        for _ in 0..5 {
            assert_eq!(page.confirm(index, now), None);
            now += Duration::from_millis(150);
        }
        now += DOUBLE_CLICK;
        assert_eq!(page.confirm(index, now), Some(Command::ShutDown));
    }

    #[test]
    fn whatever_else_is_chosen_disarms_the_button() {
        let start = Instant::now();
        let menu = || {
            let mut page = page(power_menu());
            let index = index_of(&page, Command::ShutDown);
            page.select(|selection| selection.moved((200, 560), Some(index)));
            assert_eq!(page.confirm(index, start), None);
            // It is still the same button.
            page.select(|selection| selection.moved((201, 560), Some(index)));
            assert!(page.is_armed(index));
            (page, index)
        };
        type Leave = fn(&mut Page, usize, Instant);
        let ways: [Leave; 5] = [
            |page, index, _| {
                page.select(|selection| selection.moved((160, 560), Some(index - 1)));
            },
            |page, _, _| {
                page.select(|selection| selection.moved((100, 590), None));
            },
            |page, _, _| {
                page.select(Selection::left);
            },
            |page, _, now| {
                page.key(Key::Left, now);
            },
            // The other button has to be armed itself.
            |page, index, now| {
                page.select(|selection| selection.choose(Some(index - 1)));
                assert_eq!(page.confirm(index - 1, now), None);
            },
        ];
        for leave in ways {
            let (mut page, index) = menu();
            leave(&mut page, index, start + SECOND);
            assert!(!page.is_armed(index));
            page.select(|selection| selection.choose(Some(index)));
            assert_eq!(page.hint().unwrap(), "Shut down");
            assert_eq!(page.confirm(index, start + 2 * SECOND), None);
        }
        // The keys work in the same way.
        let (mut page, _) = menu();
        let confirmed = page.key(Key::Enter, start + SECOND);
        assert_eq!(confirmed, Some(Command::ShutDown));
    }

    #[test]
    fn a_closed_menu_keeps_nothing_on_the_gpu() {
        let _live = live_test_lock();
        let _ole = OleGuard::new().unwrap();
        let mut renderer = Renderer::new().unwrap();
        let mut menu = GlassMenu::new(Rc::default()).unwrap();
        for dpi in [96, 120, 144] {
            let place = place(dpi, 1200, 1.0);
            menu.show(&renderer, &place, None, power_menu()).unwrap();
            menu.render(&mut renderer).unwrap();
            assert!(menu.window().is_open() && menu.window().has_gpu_resources());
            let (bounds, k) = (menu.window().bounds(), dpi as f32 / 96.0);
            assert!(bounds.top as f32 >= 240.0 * k);

            // A choice stays while the menu is only drawn again.
            menu.key(Key::Down);
            menu.show(&renderer, &place, None, power_menu()).unwrap();
            assert_eq!(
                menu.key(Key::Enter),
                Some(Command::Open("ms-settings:appsfeatures"))
            );
            // But not in the menu of an app, which replaces this one.
            menu.show(&renderer, &place, None, resting()).unwrap();
            menu.render(&mut renderer).unwrap();
            assert_eq!(menu.key(Key::Enter), None);
            assert!(menu.window().bounds().height() < bounds.height());

            let area = Layout::new(&resting(), &place).choices[1].area;
            let (x, y) = ((area.center_x() * k) as i32, (area.center_y() * k) as i32);
            assert!(menu.moved(x, y));
            menu.press(x, y);
            assert_eq!(menu.release(x, y), Some(Command::App(AppAction::Unpin)));
            assert_eq!(menu.release(x, y), None, "without a press");
            assert!(menu.left() && !menu.left());

            // The menu only names a command, and not even that after one click here.
            menu.show(&renderer, &place, None, power_menu()).unwrap();
            let layout = Layout::new(&power_menu(), &place);
            let mut choices = layout.choices.iter();
            let button = choices.find(|choice| choice.command == Command::ShutDown);
            let area = button.unwrap().area;
            let (x, y) = ((area.center_x() * k) as i32, (area.center_y() * k) as i32);
            menu.press(x, y);
            assert_eq!(menu.release(x, y), None);
            menu.render(&mut renderer).unwrap();

            menu.hide();
            assert!(!menu.window().is_open() && !menu.window().has_gpu_resources());
            menu.show(&renderer, &place, None, power_menu()).unwrap();
            let armed = menu.page.as_ref().unwrap().armed;
            assert_eq!(armed, Armed::default(), "closing forgets the first click");
            menu.hide();
            assert!(!menu.moved(x, y + 1));
            assert_eq!(menu.key(Key::Down), None);
            menu.render(&mut renderer).unwrap();
            assert!(!menu.window().has_gpu_resources(), "stays closed");
        }
    }
}
