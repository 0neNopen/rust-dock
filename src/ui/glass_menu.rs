//! The menus above the dock: the power menu of the launcher, and one for each app.

use std::borrow::Cow;
use std::rc::Rc;

use windows::core::Result;

use crate::core::events::{Key, Surface};
use crate::core::geometry::RectF;
use crate::platform::window::{cursor_position, EventQueue};
use crate::ui::compositor::{Glass, Renderer, Rim, TextAlign};
use crate::ui::icons_vec::Symbol;
use crate::ui::painter::Painter;
use crate::ui::popover::{Buttons, Placement, PopoverWindow};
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
    /// Starts the app, or opens another window of it.
    Launch,
    TogglePin,
    CloseWindows,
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

/// The menu of an app that has this many windows.
pub fn app_menu(is_pinned: bool, windows: usize) -> Vec<Entry> {
    let launch = if windows == 0 { "Open" } else { "New Window" };
    let pin = if is_pinned {
        "Unpin from Dock"
    } else {
        "Pin to Dock"
    };
    let mut entries = vec![
        Entry::Item(Command::Launch, launch.into()),
        Entry::Item(Command::TogglePin, pin.into()),
    ];
    if windows > 0 {
        let close = match windows {
            1 => "Close Window".into(),
            _ => format!("Close {windows} Windows").into(),
        };
        entries.extend([Entry::Separator, Entry::Item(Command::CloseWindows, close)]);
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
    /// By index. The keys move what the pointer has marked, and the other way
    /// round.
    buttons: Buttons<usize>,
    /// Where the pointer was seen last, in pixels.
    pointer: Option<(i32, i32)>,
}

impl Page {
    fn new(entries: Vec<Entry>, layout: Layout) -> Self {
        Self {
            entries,
            layout,
            buttons: Buttons::default(),
            pointer: None,
        }
    }

    fn command(&self, index: usize) -> Command {
        self.layout.choices[index].command
    }

    fn chosen(&self) -> Option<Command> {
        self.buttons.hovered().map(|index| self.command(index))
    }

    /// Returns whether something looks different.
    fn moved(&mut self, pointer: (i32, i32), on: Option<usize>) -> bool {
        // Windows also reports a pointer that rests, as soon as the menu opens
        // below it. That was not a choice, and Enter must not confirm it.
        if self.pointer.replace(pointer) == Some(pointer) {
            return false;
        }
        self.buttons.moved(on)
    }

    /// Returns what Enter has confirmed.
    fn key(&mut self, key: Key) -> Option<Command> {
        match key {
            Key::Enter => return self.chosen(),
            Key::Escape => {}
            Key::Up | Key::Down | Key::Left | Key::Right => {
                let next = self.layout.step(self.buttons.hovered(), key);
                self.buttons.moved(next);
            }
        }
        None
    }

    fn draw(&self, painter: &mut Painter, glass: &Glass) {
        let (layout, ink, s) = (&self.layout, painter.ink, painter.s);
        let active = self.buttons.active();
        let state = |index: usize| active.filter(|(on, _)| *on == index);
        let choices = || layout.choices.iter().enumerate();

        for (index, choice) in choices().filter(|(_, choice)| choice.symbol.is_none()) {
            if let Some((_, is_pressed)) = state(index) {
                let line = painter.canvas.on_pixels(&choice.area);
                // Clearer than elsewhere, because Enter goes to this line.
                painter.canvas.recess(&line, line.h / 2.0);
                painter.highlight(&line, line.h / 2.0, is_pressed);
            }
        }
        painter.canvas.glass(glass);
        for rule in &layout.rules {
            painter.canvas.rule(rule);
        }

        let mut named = None;
        for (index, choice) in choices() {
            let area = &choice.area;
            let Some(symbol) = choice.symbol else {
                let inset = TEXT_INSET * s;
                let text = RectF::new(area.x + inset, area.y, area.w - 2.0 * inset, area.h);
                painter.label(&choice.label, &text, TextAlign::Leading, ink.primary);
                continue;
            };
            let (x, y) = (area.center_x(), area.center_y());
            let circle = painter.square(x, y, BUTTON_DIAMETER);
            painter.canvas.recess(&circle, circle.w / 2.0);
            if let Some((_, is_pressed)) = state(index) {
                painter.highlight(&circle, circle.w / 2.0, is_pressed);
                named = Some(&*choice.label);
            }
            let square = painter.square(x, y, 18.0);
            painter.canvas.symbol(symbol, &square, ink.primary);
        }
        if let Some((line, hint)) = &layout.hint {
            painter.caption(named.unwrap_or(hint), line, TextAlign::Center);
        }
    }
}

// ----- window -------------------------------------------------------------

pub struct GlassMenu {
    /// `None` while no menu is open.
    page: Option<Page>,
    window: PopoverWindow,
}

impl GlassMenu {
    pub fn new(queue: Rc<EventQueue>) -> Result<Self> {
        Ok(Self {
            page: None,
            window: PopoverWindow::new(Surface::Menu, queue)?,
        })
    }

    pub fn window(&self) -> &PopoverWindow {
        &self.window
    }

    /// Opens a menu with these entries, or moves it. The caller renders it next.
    pub fn show(
        &mut self,
        renderer: &Renderer,
        place: &Placement,
        entries: Vec<Entry>,
    ) -> Result<()> {
        let layout = Layout::new(&entries, place);
        let pane = layout.pane;
        let scaled = Placement {
            scale: layout.scale,
            ..*place
        };
        self.window
            .open(renderer, &scaled, &place.rect(pane.w, pane.h))?;
        match &mut self.page {
            // What was chosen stays while the entries do.
            Some(page) if page.entries == entries => page.layout = layout,
            _ => {
                let mut page = Page::new(entries, layout);
                let bounds = self.window.bounds();
                let cursor = cursor_position();
                page.pointer = cursor.map(|(x, y)| (x - bounds.left, y - bounds.top));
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
    pub fn release(&mut self, x: i32, y: i32) -> Option<Command> {
        let on = self.hit_test(x, y);
        let page = self.page.as_mut()?;
        let index = page.buttons.release(on)?;
        Some(page.command(index))
    }

    /// Returns whether something looks different.
    pub fn left(&mut self) -> bool {
        self.page.as_mut().is_some_and(|page| page.buttons.left())
    }

    /// The pointer was taken away in the middle of a press.
    pub fn cancel(&mut self) {
        if let Some(page) = &mut self.page {
            page.buttons.cancel();
        }
    }

    /// Follows the arrow keys, and returns what Enter has confirmed.
    pub fn key(&mut self, key: Key) -> Option<Command> {
        self.page.as_mut()?.key(key)
    }

    pub fn tick(&mut self, dt: f32) {
        self.window.tick(dt);
    }

    /// Draws a frame. Does nothing while no menu is open.
    pub fn render(&mut self, renderer: &mut Renderer) -> Result<()> {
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
            page.draw(&mut Painter::new(canvas), &glass);
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::platform::{live_test_lock, OleGuard};
    use crate::ui::popover::tests::place;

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

    #[test]
    fn an_app_menu_offers_what_the_app_can_do() {
        let labels = |is_pinned, windows| labels(&app_menu(is_pinned, windows));
        assert_eq!(labels(true, 0), ["Open", "Unpin from Dock"]);
        assert_eq!(
            labels(false, 1),
            ["New Window", "Pin to Dock", "-", "Close Window"]
        );
        assert_eq!(
            labels(true, 3),
            ["New Window", "Unpin from Dock", "-", "Close 3 Windows"]
        );
    }

    #[test]
    fn everything_has_a_place_of_its_own() {
        for entries in [power_menu(), app_menu(true, 0), app_menu(false, 2)] {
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

    #[test]
    fn arrow_keys_reach_everything_and_start_over() {
        let mut page = page(power_menu());
        let count = page.layout.choices.len();
        assert_eq!(count, 8 + 2 + 5 + 5 + 1);
        assert_eq!(page.chosen(), None, "nothing is chosen in advance");
        for index in (0..count).chain([0, 1]) {
            assert_eq!(page.key(Key::Down), None);
            assert_eq!(page.buttons.hovered(), Some(index));
        }
        page.key(Key::Up);
        page.key(Key::Up);
        assert_eq!(page.chosen(), Some(Command::ShowDesktop), "backwards");
        page.key(Key::Up);
        assert_eq!(page.chosen(), Some(Command::ShutDown));

        let mut page = super::tests::page(app_menu(true, 1));
        page.key(Key::Up);
        assert_eq!(page.chosen(), Some(Command::CloseWindows), "from the end");
    }

    #[test]
    fn left_and_right_stay_among_the_buttons() {
        let mut page = page(power_menu());
        page.key(Key::Right);
        assert_eq!(page.chosen(), None);
        page.key(Key::Down);
        for key in [Key::Right, Key::Left] {
            page.key(key);
            assert_eq!(page.buttons.hovered(), Some(0), "an item is not in a row");
        }
        let lock = index_of(&page, Command::Lock);
        page.buttons.moved(Some(lock));
        for expected in [
            Command::Sleep,
            Command::SignOut,
            Command::Restart,
            Command::ShutDown,
            Command::ShutDown,
        ] {
            page.key(Key::Right);
            assert_eq!(page.chosen(), Some(expected));
        }
        for _ in 0..6 {
            page.key(Key::Left);
        }
        assert_eq!(page.chosen(), Some(Command::Lock));
    }

    #[test]
    fn enter_confirms_what_is_chosen_and_nothing_else() {
        let mut page = page(app_menu(false, 1));
        assert_eq!(page.key(Key::Enter), None);
        page.key(Key::Down);
        page.key(Key::Down);
        assert_eq!(page.key(Key::Enter), Some(Command::TogglePin));
        assert_eq!(page.key(Key::Escape), None, "that is not a choice");
    }

    /// The menu may open below the pointer. Enter would then shut the PC down.
    #[test]
    fn a_pointer_that_rests_chooses_nothing() {
        let mut page = page(power_menu());
        page.pointer = Some((90, 500));
        assert!(!page.moved((90, 500), Some(3)));
        assert_eq!(page.chosen(), None);
        assert!(page.moved((91, 500), Some(3)));
        assert_eq!(page.buttons.hovered(), Some(3));
        // The keys win until the pointer moves again.
        page.key(Key::Down);
        assert!(!page.moved((91, 500), Some(3)));
        assert_eq!(page.buttons.hovered(), Some(4));
        assert!(page.moved((91, 501), Some(3)));
        assert_eq!(page.buttons.hovered(), Some(3));
    }

    #[test]
    fn a_closed_menu_keeps_nothing_on_the_gpu() {
        let _live = live_test_lock();
        let _ole = OleGuard::new().unwrap();
        let mut renderer = Renderer::new().unwrap();
        let mut menu = GlassMenu::new(Rc::default()).unwrap();
        for dpi in [96, 120, 144] {
            let place = place(dpi, 1200, 1.0);
            menu.show(&renderer, &place, power_menu()).unwrap();
            menu.render(&mut renderer).unwrap();
            assert!(menu.window().is_open() && menu.window().has_gpu_resources());
            let (bounds, k) = (menu.window().bounds(), dpi as f32 / 96.0);
            assert!(bounds.top as f32 >= 240.0 * k);

            // A choice stays while the menu is only drawn again.
            menu.key(Key::Down);
            menu.show(&renderer, &place, power_menu()).unwrap();
            assert_eq!(
                menu.key(Key::Enter),
                Some(Command::Open("ms-settings:appsfeatures"))
            );
            // But not in the menu of an app, which replaces this one.
            menu.show(&renderer, &place, app_menu(true, 0)).unwrap();
            menu.render(&mut renderer).unwrap();
            assert_eq!(menu.key(Key::Enter), None);
            assert!(menu.window().bounds().height() < bounds.height());

            let area = Layout::new(&app_menu(true, 0), &place).choices[1].area;
            let (x, y) = ((area.center_x() * k) as i32, (area.center_y() * k) as i32);
            assert!(menu.moved(x, y));
            menu.press(x, y);
            assert_eq!(menu.release(x, y), Some(Command::TogglePin));
            assert_eq!(menu.release(x, y), None, "without a press");
            assert!(menu.left() && !menu.left());

            menu.hide();
            assert!(!menu.window().is_open() && !menu.window().has_gpu_resources());
            assert!(!menu.moved(x, y + 1));
            assert_eq!(menu.key(Key::Down), None);
            menu.render(&mut renderer).unwrap();
            assert!(!menu.window().has_gpu_resources(), "stays closed");
        }
    }
}
