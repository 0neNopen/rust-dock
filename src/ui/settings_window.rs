//! The settings: an ordinary window, which exists only while it is open.
//!
//! The dock follows every change at once. The file follows a moment later.

use std::rc::Rc;

use windows::core::{w, Result};
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    VIRTUAL_KEY, VK_A, VK_BACK, VK_DELETE, VK_DOWN, VK_END, VK_ESCAPE, VK_F4, VK_HOME, VK_LEFT,
    VK_NEXT, VK_PRIOR, VK_RETURN, VK_RIGHT, VK_SPACE, VK_TAB, VK_UP,
};

use crate::config::{format_rgb, Config, ControlPillStyle};
use crate::core::animation::Spring1D;
use crate::core::dock_state::DockItem;
use crate::core::events::{AppEvent, KeyPress, Shortcut, Surface};
use crate::core::geometry::{RectF, RectPx};
use crate::core::settings_state::{
    hotkey, hotkey_title, HexField, Hotkeys, Pick, Preset, Row, Slider, Switch, Tab, PRESETS,
    SWATCHES,
};
use crate::platform::clipboard;
use crate::platform::hotkeys::{Hotkey, Problem};
use crate::platform::tray::WindowIcon;
use crate::platform::window::{window_rect, EventQueue, MonitorInfo, OverlayWindow};
use crate::ui::clock_face::DockLook;
use crate::ui::compositor::{
    Canvas, Dialog, Glass, GlassSurface, IslandContent, Picture, Renderer, Rim, TextAlign,
    TextStyle,
};
use crate::ui::icons_vec::Symbol;
use crate::ui::painter::{faded, Painter, WHITE};
use crate::ui::popover::{Buttons, NUSA_ZONE_HEIGHT};
use crate::ui::theme::{self, ColorRgba, GlassStyle, Layer, Layers};

/// What the app has to do after something was clicked, typed or scrolled.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reaction {
    Nothing,
    /// Something looks different.
    Changed,
    /// The settings are different. `ConfigPreviewChanged` is on its way.
    Applied,
    Close,
    /// The user wants to see where the settings file is.
    OpenFolder,
    SetAutostart(bool),
}

impl Reaction {
    fn of(is_new: bool) -> Self {
        if is_new {
            Self::Changed
        } else {
            Self::Nothing
        }
    }
}

/// What the settings file does not know.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Status {
    pub autostart: bool,
    pub taskbar_hidden: bool,
    /// Why a hotkey does not work, in the order of `Shortcut::ALL`.
    pub problems: [Option<Problem>; Shortcut::ALL.len()],
}

/// What the sample of glass shows: a part of the real dock.
pub struct Sample<'a> {
    pub items: &'a [DockItem],
    pub island: &'a IslandContent,
}

/// Everything that can be clicked, or reached with Tab.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Control {
    Close,
    Tab(Tab),
    Switch(Switch),
    Slider(Slider),
    Option(Pick, usize),
    Preset(usize),
    Swatch(usize),
    Hex,
    Record(Shortcut),
    HotkeySwitch(Shortcut),
    Folder,
    Reset,
}

impl Control {
    /// Stands for all controls that the arrow keys choose from. Tab goes to them
    /// only once.
    fn group(self) -> Self {
        match self {
            Self::Tab(_) => Self::Tab(Tab::General),
            Self::Option(pick, _) => Self::Option(pick, 0),
            Self::Preset(_) => Self::Preset(0),
            Self::Swatch(_) => Self::Swatch(0),
            other => other,
        }
    }

    /// How far beside it a click still counts.
    fn reach(self) -> (f32, f32) {
        match self {
            Self::Slider(_) => (10.0, 16.0),
            Self::Switch(_) | Self::HotkeySwitch(_) => (10.0, 10.0),
            Self::Swatch(_) => ((SWATCH_PITCH - SWATCH) / 2.0, 8.0),
            Self::Close => (6.0, 6.0),
            _ => (0.0, 0.0),
        }
    }
}

// ----- layout -------------------------------------------------------------

/// The least height on a very low monitor. Everything else has to be scrolled to.
const MIN_HEIGHT: f32 = 300.0;
/// Where the sidebar ends. It floats on the glass, away from the other edges.
const SIDEBAR: f32 = theme::SETTINGS_SIDEBAR_WIDTH;
const SIDE_INSET: f32 = 8.0;
const SIDE_RADIUS: f32 = 14.0;
/// The name of the page, and what it is for. The window can be moved by it.
const HEADER: f32 = 64.0;
const TITLE_TOP: f32 = 14.0;
const TITLE_HEIGHT: f32 = 24.0;
const TAB_HEIGHT: f32 = 36.0;
const TAB_GAP: f32 = 3.0;
/// Between the edge of the sidebar and its tabs.
const TAB_INSET: f32 = 6.0;
const TAB_RADIUS: f32 = SIDE_RADIUS - TAB_INSET;
const CLOSE: f32 = 28.0;
/// Beside the cards.
const INSET: f32 = 20.0;
/// Between the edge of a card and what is in it.
const PAD: f32 = 16.0;
const ROW: f32 = 46.0;
const ROW_WITH_NOTE: f32 = 60.0;
/// From one line of a note to the next.
const NOTE_LINE: f32 = 16.0;
const CARD_GAP: f32 = 12.0;
const CARD_RADIUS: f32 = 14.0;
/// Below the last card.
const BOTTOM: f32 = 18.0;
/// The sample of glass. It is less high in a low window.
const SAMPLE_HEIGHT: f32 = 132.0;
const SAMPLE_MIN_HEIGHT: f32 = 66.0;
/// The size of the sample, compared with the real dock.
const SAMPLE_SCALE: f32 = 0.8;
const SAMPLE_ITEMS: usize = 5;
const PRESET_HEIGHT: f32 = 80.0;
const PRESET_GAP: f32 = 10.0;
const PRESET_RADIUS: f32 = 12.0;
/// The rim of what is chosen, or typed into.
const RIM: f32 = 1.25;
/// How far the ring around the first row reaches beyond it.
const RING_ROOM: f32 = 5.0;
const TOGGLE: (f32, f32) = (40.0, 22.0);
const TRACK_WIDTH: f32 = 232.0;
const TRACK_HEIGHT: f32 = 6.0;
const KNOB: f32 = 18.0;
const VALUE_WIDTH: f32 = 54.0;
const FIELD_HEIGHT: f32 = 30.0;
const FIELD_RADIUS: f32 = 9.0;
const SEGMENT_WIDTH: f32 = 84.0;
const SWATCH: f32 = 22.0;
const SWATCH_PITCH: f32 = 30.0;
const HEX_WIDTH: f32 = 84.0;
const HOTKEY_WIDTH: f32 = 140.0;
const BUTTON_WIDTH: f32 = 152.0;
const OPEN_FOLDER: &str = "Open Config Folder";
const RESET_DEFAULTS: &str = "Reset to Defaults";
const CONFIRM_RESET: &str = "Click again to reset";
/// How far one notch of the mouse wheel goes.
const NOTCH: f32 = 72.0;
const SCROLL_OMEGA: f32 = 26.0;
const FLIP_OMEGA: f32 = 34.0;

/// A control on a page.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Part {
    control: Control,
    area: RectF,
    row: Row,
}

/// Where everything is, in window DIPs. The cards, rows and controls are where they
/// were if nothing had been scrolled.
#[derive(Debug, Default)]
struct Layout {
    sidebar: RectF,
    title: RectF,
    subtitle: RectF,
    /// The tabs and the button that closes the window.
    fixed: Vec<(Control, RectF)>,
    preview: Option<RectF>,
    view: RectF,
    cards: Vec<RectF>,
    rows: Vec<(Row, RectF)>,
    controls: Vec<Part>,
    /// Where the content ends.
    bottom: f32,
}

impl Layout {
    /// `note_lines` tells how much is written below the title of a row.
    fn new((width, height): (f32, f32), tab: Tab, note_lines: impl Fn(Row) -> usize) -> Self {
        let (side, side_height) = (SIDEBAR - SIDE_INSET, height - 2.0 * SIDE_INSET);
        let tabs = Tab::ALL.into_iter().enumerate().map(|(index, tab)| {
            let y = HEADER + index as f32 * (TAB_HEIGHT + TAB_GAP);
            let (x, width) = (SIDE_INSET + TAB_INSET, side - 2.0 * TAB_INSET);
            (Control::Tab(tab), RectF::new(x, y, width, TAB_HEIGHT))
        });
        let margin = TITLE_TOP + (TITLE_HEIGHT - CLOSE) / 2.0;
        let close = RectF::new(width - margin - CLOSE, margin, CLOSE, CLOSE);
        let left = SIDEBAR + INSET;
        let column = width - INSET - left;
        let title = RectF::new(left, TITLE_TOP, close.x - INSET - left, TITLE_HEIGHT);
        let mut layout = Self {
            sidebar: RectF::new(SIDE_INSET, SIDE_INSET, side, side_height),
            title,
            subtitle: RectF::new(left, title.bottom(), title.w, 17.0),
            fixed: tabs.chain([(Control::Close, close)]).collect(),
            ..Self::default()
        };
        let mut y = HEADER;
        if tab == Tab::Appearance {
            let spare = theme::SETTINGS_WINDOW_SIZE.1 - height;
            let sample = (SAMPLE_HEIGHT - spare).clamp(SAMPLE_MIN_HEIGHT, SAMPLE_HEIGHT);
            layout.preview = Some(RectF::new(left, y, column, sample));
            y += sample + CARD_GAP;
        }
        layout.view = RectF::new(SIDEBAR, y, width - SIDEBAR, height - y);
        for card in tab.cards() {
            let top = y;
            for row in *card {
                let height = match (row, note_lines(*row)) {
                    (Row::Presets, _) => PRESET_HEIGHT,
                    (_, 0) => ROW,
                    (_, lines) => ROW_WITH_NOTE + (lines - 1) as f32 * NOTE_LINE,
                };
                let area = RectF::new(left, y, column, height);
                layout.rows.push((*row, area));
                layout.add_controls(*row, &area);
                y = area.bottom();
            }
            if *card != [Row::Presets] {
                layout.cards.push(RectF::new(left, top, column, y - top));
            }
            y += CARD_GAP;
        }
        layout.bottom = y - CARD_GAP + BOTTOM;
        layout
    }

    fn add_controls(&mut self, row: Row, area: &RectF) {
        let right = area.right() - PAD;
        // Something that ends at `right`, in the middle of the row.
        let place = |right: f32, width: f32, height: f32| {
            RectF::new(right - width, area.center_y() - height / 2.0, width, height)
        };
        let toggle = place(right, TOGGLE.0, TOGGLE.1);
        let mut add = |control, area| self.controls.push(Part { control, area, row });
        match row {
            Row::Switch(switch) => add(Control::Switch(switch), toggle),
            Row::Slider(slider) => {
                let track = place(right - VALUE_WIDTH, TRACK_WIDTH, TRACK_HEIGHT);
                add(Control::Slider(slider), track);
            }
            Row::Pick(pick) => {
                let count = pick.labels().len();
                for index in 0..count {
                    let right = right - (count - 1 - index) as f32 * SEGMENT_WIDTH;
                    let segment = place(right, SEGMENT_WIDTH, FIELD_HEIGHT);
                    add(Control::Option(pick, index), segment);
                }
            }
            Row::Presets => {
                let count = PRESETS.len() as f32;
                let width = (area.w - (count - 1.0) * PRESET_GAP) / count;
                for index in 0..PRESETS.len() {
                    let x = area.x + index as f32 * (width + PRESET_GAP);
                    let tile = RectF::new(x, area.y, width, area.h);
                    add(Control::Preset(index), tile);
                }
            }
            Row::Tint => {
                let count = SWATCHES.len();
                let end = right - HEX_WIDTH - 14.0;
                for index in 0..count {
                    let right = end - (count - 1 - index) as f32 * SWATCH_PITCH;
                    add(Control::Swatch(index), place(right, SWATCH, SWATCH));
                }
                add(Control::Hex, place(right, HEX_WIDTH, FIELD_HEIGHT));
            }
            Row::Hotkey(shortcut) => {
                let field = place(toggle.x - 14.0, HOTKEY_WIDTH, FIELD_HEIGHT);
                add(Control::Record(shortcut), field);
                add(Control::HotkeySwitch(shortcut), toggle);
            }
            Row::Folder => add(Control::Folder, place(right, BUTTON_WIDTH, FIELD_HEIGHT)),
            Row::Reset => add(Control::Reset, place(right, BUTTON_WIDTH, FIELD_HEIGHT)),
        }
    }

    fn row(&self, row: Row) -> Option<RectF> {
        let mut rows = self.rows.iter();
        rows.find(|(known, _)| *known == row).map(|(_, area)| *area)
    }
}

/// The sample dock in the middle of its picture: one unified pill when attached, or
/// two pills separated by `CONTROL_ISLAND_GAP` when detached.
struct SampleLayout {
    dock: RectF,
    island: RectF,
    attached: bool,
}

fn sample_panes(picture: &RectF, items: usize, clock: f32, attached: bool) -> SampleLayout {
    let s = SAMPLE_SCALE;
    let items = items.min(SAMPLE_ITEMS) as f32;
    let icons = items * (theme::ICON_BASE_SIZE + theme::ICON_GAP);
    let dock = (2.0 * theme::DOCK_PAD_X + theme::LAUNCHER_ICON_SIZE + icons) * s;
    let controls = 3.0 * theme::CONTROL_ICON_SIZE + 2.0 * theme::CONTROL_ICON_GAP;
    let island = (controls + clock + 4.0 * theme::ZONE_PAD_X) * s;
    let gap = if attached {
        0.0
    } else {
        theme::CONTROL_ISLAND_GAP * s
    };
    let height = theme::DOCK_PILL_HEIGHT * s;
    let x = picture.center_x() - (dock + gap + island) / 2.0;
    let y = picture.center_y() - height / 2.0;
    SampleLayout {
        dock: RectF::new(x, y, dock, height),
        island: RectF::new(x + dock + gap, y, island, height),
        attached,
    }
}

/// Between Nusa and the dock, in the middle of the monitor. In screen pixels.
/// `dock_top` is measured in DIPs from the top of the monitor.
fn first_place(monitor: &MonitorInfo, dock_top: f32) -> RectPx {
    let scale = monitor.dpi_scale();
    let (width, height) = theme::SETTINGS_WINDOW_SIZE;
    let room = dock_top - theme::POPOVER_GAP - NUSA_ZONE_HEIGHT;
    let height = room.min(height).max(MIN_HEIGHT);
    let y = NUSA_ZONE_HEIGHT + (room - height).max(0.0) / 2.0;
    let px = |dips: f32| (dips * scale).round() as i32;
    let (width, height) = (px(width), (height * scale).floor() as i32);
    let left = monitor.bounds.left + (monitor.bounds.width() - width) / 2;
    let top = monitor.bounds.top + (y * scale).ceil() as i32;
    // Rounded up at the top, so it must not grow over the dock at the bottom.
    let limit = monitor.bounds.top + px(dock_top - theme::POPOVER_GAP);
    let bottom = (top + height).min(limit.max(top + px(MIN_HEIGHT)));
    RectPx::new(left, top, left + width, bottom)
}

/// The middle of a pixel, so that the last one still counts as inside.
fn to_dips((x, y): (i32, i32), scale: f32) -> (f32, f32) {
    ((x as f32 + 0.5) / scale, (y as f32 + 0.5) / scale)
}

// ----- page ---------------------------------------------------------------

/// The window without its pixels.
struct Page {
    size: (f32, f32),
    tab: Tab,
    config: Config,
    status: Status,
    hotkeys: Hotkeys,
    layout: Layout,
    scroll: Spring1D,
    buttons: Buttons<Control>,
    /// The slider that follows the pointer, and where that is.
    held: Option<(Slider, f32)>,
    /// What the keys go to, as a `Control::group`.
    focus: Control,
    /// Only after a key was used.
    shows_focus: bool,
    /// The color that is being typed.
    hex: Option<HexField>,
    /// The hotkey that waits for its keys.
    recording: Option<Shortcut>,
    /// First click on Reset arms it; second click restores `Config::default()`.
    reset_armed: bool,
    /// The knob of the toggle that was clicked last is on its way.
    flip: Option<(Control, Spring1D)>,
}

impl Page {
    fn new(size: (f32, f32), tab: Tab, config: Config, status: Status) -> Self {
        let mut page = Self {
            size,
            tab,
            hotkeys: Hotkeys::of(&config),
            config,
            status,
            layout: Layout::default(),
            scroll: Spring1D::new(0.0, SCROLL_OMEGA, 0.25),
            buttons: Buttons::default(),
            held: None,
            focus: Control::Tab(Tab::General),
            shows_focus: false,
            hex: None,
            recording: None,
            reset_armed: false,
            flip: None,
        };
        page.arrange();
        page
    }

    fn arrange(&mut self) {
        self.layout = Layout::new(self.size, self.tab, |row| {
            self.note(row).map_or(0, |(text, _)| text.lines().count())
        });
        self.scroll_to(self.scroll.target());
    }

    fn show_tab(&mut self, tab: Tab) -> Reaction {
        self.stop_typing();
        self.reset_armed = false;
        self.scroll.snap_to(0.0);
        if tab != self.tab {
            self.tab = tab;
            self.buttons.cancel();
            self.arrange();
        }
        Reaction::Changed
    }

    fn set_status(&mut self, status: Status) -> bool {
        std::mem::replace(&mut self.status, status) != status
    }

    /// Takes settings that were not changed here. Returns whether anything is new.
    fn update(&mut self, config: &Config, status: Status) -> bool {
        let is_new = self.config != *config;
        if is_new {
            self.config = config.clone();
            self.hotkeys = Hotkeys::of(config);
            self.reset_armed = false;
        }
        self.set_status(status) || is_new
    }

    fn recording(&self) -> Option<Shortcut> {
        self.recording
    }

    /// Whether another hotkey of ours needs the same keys.
    fn is_used_twice(&self, shortcut: Shortcut) -> bool {
        let keys = |shortcut| Hotkey::parse(hotkey(&self.config, shortcut));
        let mut others = Shortcut::ALL.into_iter().filter(|other| *other != shortcut);
        others.any(|other| keys(other).is_some() && keys(other) == keys(shortcut))
    }

    /// The small line below the title of a row, and whether it is a warning.
    fn note(&self, row: Row) -> Option<(&'static str, bool)> {
        let text = match row {
            Row::Switch(Switch::HideTaskbar) if self.status.taskbar_hidden => {
                "Hidden. A watchdog brings it back if rust-dock ever stops."
            }
            Row::Switch(Switch::HideTaskbar) => {
                "Visible. If you hide it, a watchdog can always bring it back."
            }
            Row::Switch(switch) => switch.note()?,
            Row::Pick(pick) => pick.note(&self.config)?,
            Row::Folder => "config.toml keeps the comments that you write.",
            Row::Reset if self.reset_armed => {
                return Some(("Click again to restore default settings.", true));
            }
            Row::Reset => "Restores default settings. Pinned apps stay.",
            Row::Hotkey(shortcut) => {
                let index = Shortcut::ALL.iter().position(|known| *known == shortcut);
                match self.status.problems[index?] {
                    Some(Problem::Taken) if self.is_used_twice(shortcut) => {
                        return Some(("Two hotkeys cannot be the same.", true));
                    }
                    Some(Problem::Taken) => return Some(("Another app has this hotkey.", true)),
                    Some(Problem::NotAHotkey) => return Some(("This is not a hotkey.", true)),
                    None => match shortcut {
                        Shortcut::Launcher => "Finds apps, settings and files.",
                        Shortcut::PowerMenu => "Lock, sleep, restart and system tools.",
                        Shortcut::Project => "Chooses what a second display shows.",
                        Shortcut::Clipboard => {
                            "Copies something again, keeps notes, picks a color."
                        }
                        Shortcut::Overview => "Shows all open windows at once, and finds one.",
                    },
                }
            }
            Row::Slider(_) | Row::Presets | Row::Tint => return None,
        };
        Some((text, false))
    }

    // ----- places -----

    fn max_scroll(&self) -> f32 {
        (self.layout.bottom - self.layout.view.bottom()).max(0.0)
    }

    /// Returns whether it scrolls.
    fn scroll_to(&mut self, target: f32) -> bool {
        let target = target.clamp(0.0, self.max_scroll());
        let is_new = target != self.scroll.target();
        self.scroll.set_target(target);
        is_new
    }

    fn on_screen(&self, area: &RectF) -> RectF {
        RectF::new(area.x, area.y - self.scroll.value(), area.w, area.h)
    }

    fn area(&self, control: Control) -> Option<RectF> {
        let mut fixed = self.layout.fixed.iter();
        if let Some((_, area)) = fixed.find(|(known, _)| *known == control) {
            return Some(*area);
        }
        let mut parts = self.layout.controls.iter();
        let part = parts.find(|part| part.control == control)?;
        Some(self.on_screen(&part.area))
    }

    /// The controls of a group, on the screen.
    fn group_area(&self, group: Control) -> Option<RectF> {
        let parts = self.layout.controls.iter();
        let areas = parts.filter(|part| part.control.group() == group);
        let all = areas.map(|part| part.area).reduce(RectF::union)?;
        Some(self.on_screen(&all))
    }

    fn hit_test(&self, x: f32, y: f32) -> Option<Control> {
        let is_hit = |control: Control, area: &RectF, y: f32| {
            let (dx, dy) = control.reach();
            area.inset(-dx, -dy).contains(x, y)
        };
        let mut fixed = self.layout.fixed.iter();
        if let Some((control, _)) = fixed.find(|(control, area)| is_hit(*control, area, y)) {
            return Some(*control);
        }
        if !self.layout.view.contains(x, y) {
            return None;
        }
        let y = y + self.scroll.value();
        let mut parts = self.layout.controls.iter();
        let part = parts.find(|part| is_hit(part.control, &part.area, y))?;
        part.row.is_enabled(&self.config).then_some(part.control)
    }

    /// Scrolls just as far as the row of a control needs.
    fn reveal(&mut self, control: Control) {
        let mut parts = self.layout.controls.iter();
        let part = parts.find(|part| part.control.group() == control.group());
        let Some(row) = part.and_then(|part| self.layout.row(part.row)) else {
            return;
        };
        let (view, target) = (self.layout.view, self.scroll.target());
        let lowest = row.bottom() + BOTTOM - view.bottom();
        self.scroll_to(target.max(lowest).min(row.y - view.y));
    }

    // ----- changes -----

    fn since(&self, before: &Config) -> Reaction {
        if self.config == *before {
            Reaction::Changed
        } else {
            Reaction::Applied
        }
    }

    /// What a click does, or the space bar.
    fn act(&mut self, control: Control) -> Reaction {
        let before = self.config.clone();
        match control {
            Control::Close => return Reaction::Close,
            Control::Folder => return Reaction::OpenFolder,
            Control::Reset => {
                if !self.reset_armed {
                    self.reset_armed = true;
                    return Reaction::Changed;
                }
                self.reset_armed = false;
                self.config = Config::default();
                self.hotkeys = Hotkeys::of(&self.config);
                if self.focus == Control::Reset {
                    self.focus = Control::Folder;
                }
            }
            Control::Tab(tab) => return self.show_tab(tab),
            Control::Switch(switch) => {
                let is_on = switch.get(&self.config);
                self.flip(control, is_on.unwrap_or(self.status.autostart));
                match is_on {
                    Some(is_on) => switch.set(&mut self.config, !is_on),
                    None => return Reaction::SetAutostart(!self.status.autostart),
                }
            }
            Control::HotkeySwitch(shortcut) => {
                let is_on = self.has_hotkey(shortcut);
                self.flip(control, is_on);
                self.hotkeys.switch(&mut self.config, shortcut, !is_on);
            }
            Control::Option(pick, index) => pick.set(&mut self.config, index),
            Control::Preset(index) => PRESETS[index].apply(&mut self.config),
            Control::Swatch(index) => self.config.glass_tint_rgb = SWATCHES[index].1,
            Control::Hex => self.hex = Some(HexField::of(self.config.glass_tint_rgb)),
            Control::Record(shortcut) => self.recording = Some(shortcut),
            Control::Slider(_) => {}
        }
        self.since(&before)
    }

    fn has_hotkey(&self, shortcut: Shortcut) -> bool {
        !hotkey(&self.config, shortcut).trim().is_empty()
    }

    /// Lets the knob of a toggle move to its other side.
    fn flip(&mut self, control: Control, was_on: bool) {
        let place = |on: bool| if on { 1.0 } else { 0.0 };
        let mut spring = Spring1D::new(place(was_on), FLIP_OMEGA, 0.01);
        spring.set_target(place(!was_on));
        self.flip = Some((control, spring));
    }

    /// Where the knob of a toggle is, from 0 to 1.
    fn knob(&self, control: Control, is_on: bool) -> f32 {
        let end = if is_on { 1.0 } else { 0.0 };
        match &self.flip {
            Some((flipped, spring)) if *flipped == control && spring.target() == end => {
                spring.value()
            }
            _ => end,
        }
    }

    /// Ends what waits for keys, without a change.
    fn stop_typing(&mut self) {
        self.hex = None;
        self.recording = None;
    }

    // ----- pointer -----

    fn press(&mut self, x: f32, y: f32) -> Reaction {
        let on = self.hit_test(x, y);
        self.buttons.press(on);
        self.shows_focus = false;
        if on != Some(Control::Reset) {
            self.reset_armed = false;
        }
        if on != Some(Control::Hex) || self.recording.is_some() {
            self.stop_typing();
        }
        let Some(on) = on else {
            return Reaction::Changed;
        };
        self.focus = on.group();
        match on {
            Control::Slider(slider) => self.slide(slider, x),
            _ => Reaction::Changed,
        }
    }

    fn slide(&mut self, slider: Slider, x: f32) -> Reaction {
        self.held = Some((slider, x));
        let Some(track) = self.area(Control::Slider(slider)) else {
            return Reaction::Nothing;
        };
        let before = self.config.clone();
        slider.set_share(&mut self.config, (x - track.x) / track.w);
        self.since(&before)
    }

    fn is_held(&self, control: Control) -> bool {
        matches!((control, self.held), (Control::Slider(a), Some((b, _))) if a == b)
    }

    fn moved(&mut self, x: f32, y: f32) -> Reaction {
        if let Some((slider, _)) = self.held {
            return self.slide(slider, x);
        }
        let on = self.hit_test(x, y);
        Reaction::of(self.buttons.moved(on))
    }

    fn release(&mut self, x: f32, y: f32) -> Reaction {
        self.held = None;
        let on = self.hit_test(x, y);
        match self.buttons.release(on) {
            // Clicking into the field again puts the cursor there.
            Some(Control::Hex) if self.hex.is_some() => Reaction::Changed,
            Some(control) => self.act(control),
            None => Reaction::Changed,
        }
    }

    fn cancel(&mut self) {
        self.held = None;
        self.buttons.cancel();
    }

    fn wheel(&mut self, notches: f32) -> Reaction {
        Reaction::of(self.scroll_to(self.scroll.target() - notches * NOTCH))
    }

    /// The user goes on in another window.
    fn deactivated(&mut self) -> Reaction {
        self.stop_typing();
        self.reset_armed = false;
        self.cancel();
        self.buttons.left();
        self.shows_focus = false;
        Reaction::Changed
    }

    // ----- keys -----

    fn typed(&mut self, c: char) -> Reaction {
        if self.hex.is_none() && !c.is_ascii_hexdigit() {
            return Reaction::Nothing;
        }
        self.insert(c.encode_utf8(&mut [0; 4]))
    }

    fn paste(&mut self, text: &str) -> Reaction {
        self.insert(text)
    }

    fn insert(&mut self, text: &str) -> Reaction {
        if self.recording.is_some() {
            return Reaction::Nothing;
        }
        if self.hex.is_none() && self.shows_focus && self.focus == Control::Hex {
            self.hex = Some(HexField::of(self.config.glass_tint_rgb));
        }
        let Some(field) = &mut self.hex else {
            return Reaction::Nothing;
        };
        if !field.insert(text) {
            return Reaction::Nothing;
        }
        let before = self.config.clone();
        if let Some(rgb) = field.color() {
            self.config.glass_tint_rgb = rgb;
        }
        self.since(&before)
    }

    fn hex_text(&self) -> String {
        match &self.hex {
            Some(field) => field.text().to_owned(),
            None => format_rgb(self.config.glass_tint_rgb),
        }
    }

    fn record(&mut self, shortcut: Shortcut, press: KeyPress) -> Reaction {
        if VIRTUAL_KEY(press.code) == VK_ESCAPE {
            self.recording = None;
            return Reaction::Changed;
        }
        let Some(hotkey) = Hotkey::of(press) else {
            return Reaction::Nothing;
        };
        self.recording = None;
        let before = self.config.clone();
        self.hotkeys
            .set(&mut self.config, shortcut, hotkey.to_string());
        self.since(&before)
    }

    fn key(&mut self, press: KeyPress) -> Reaction {
        let key = VIRTUAL_KEY(press.code);
        if key == VK_F4 && press.alt {
            return Reaction::Close;
        }
        if let Some(shortcut) = self.recording {
            return self.record(shortcut, press);
        }
        if let Some(field) = &mut self.hex {
            match key {
                VK_ESCAPE | VK_RETURN => {
                    self.hex = None;
                    return Reaction::Changed;
                }
                VK_BACK | VK_DELETE => return Reaction::of(field.delete()),
                VK_A if press.ctrl => {
                    field.select_all();
                    return Reaction::Changed;
                }
                VK_TAB => self.hex = None,
                _ => return Reaction::Nothing,
            }
        }
        match key {
            VK_ESCAPE if self.reset_armed => {
                self.reset_armed = false;
            }
            VK_ESCAPE => return Reaction::Close,
            VK_TAB if press.ctrl => {
                let step = if press.shift { Tab::ALL.len() - 1 } else { 1 };
                let index = Tab::ALL.iter().position(|tab| *tab == self.tab);
                let next = (index.unwrap_or(0) + step) % Tab::ALL.len();
                self.focus = Control::Tab(Tab::General);
                return self.show_tab(Tab::ALL[next]);
            }
            VK_TAB => self.move_focus(press.shift),
            VK_SPACE | VK_RETURN => {
                self.shows_focus = true;
                let is_choice = matches!(
                    self.focus,
                    Control::Tab(_) | Control::Option(..) | Control::Preset(_) | Control::Swatch(_)
                );
                if !is_choice {
                    return self.act(self.focus);
                }
            }
            VK_UP | VK_DOWN | VK_LEFT | VK_RIGHT | VK_PRIOR | VK_NEXT | VK_HOME | VK_END => {
                self.shows_focus = true;
                return self.arrow(key);
            }
            _ => return Reaction::Nothing,
        }
        Reaction::Changed
    }

    /// Everything that Tab goes to, in its order.
    fn stops(&self) -> Vec<Control> {
        let mut stops = vec![Control::Tab(Tab::General)];
        let parts = self.layout.controls.iter();
        for part in parts.filter(|part| part.row.is_enabled(&self.config)) {
            let group = part.control.group();
            if stops.last() != Some(&group) {
                stops.push(group);
            }
        }
        stops.push(Control::Close);
        stops
    }

    fn move_focus(&mut self, back: bool) {
        let stops = self.stops();
        let index = stops.iter().position(|stop| *stop == self.focus);
        let step = if back { stops.len() - 1 } else { 1 };
        self.focus = index.map_or(stops[0], |index| stops[(index + step) % stops.len()]);
        if self.focus != Control::Reset {
            self.reset_armed = false;
        }
        self.shows_focus = true;
        self.reveal(self.focus);
    }

    /// Which of the controls in a group is chosen now.
    fn chosen(&self, group: Control) -> Option<Control> {
        match group {
            Control::Tab(_) => Some(Control::Tab(self.tab)),
            Control::Option(pick, _) => Some(Control::Option(pick, pick.get(&self.config))),
            Control::Preset(_) => Preset::of(&self.config).map(Control::Preset),
            Control::Swatch(_) => {
                let tint = self.config.glass_tint_rgb;
                let index = SWATCHES.iter().position(|(_, rgb)| *rgb == tint);
                index.map(Control::Swatch)
            }
            other => Some(other),
        }
    }

    /// Where the focus is shown.
    fn focus_area(&self) -> Option<RectF> {
        let whole = matches!(self.focus, Control::Option(..));
        let chosen = self.chosen(self.focus).filter(|_| !whole);
        chosen
            .and_then(|control| self.area(control))
            .or_else(|| self.group_area(self.focus))
    }

    fn arrow(&mut self, key: VIRTUAL_KEY) -> Reaction {
        if let Control::Slider(slider) = self.focus {
            let before = self.config.clone();
            let config = &mut self.config;
            match key {
                VK_RIGHT | VK_UP => slider.nudge(config, 1.0),
                VK_LEFT | VK_DOWN => slider.nudge(config, -1.0),
                VK_PRIOR => slider.nudge(config, 10.0),
                VK_NEXT => slider.nudge(config, -10.0),
                _ => {
                    slider.set_share(config, if key == VK_HOME { 0.0 } else { 1.0 });
                    true
                }
            };
            return self.since(&before);
        }
        let next = |now: Option<usize>, count: usize| {
            let Some(now) = now else { return 0 };
            match key {
                VK_RIGHT | VK_DOWN => (now + 1).min(count - 1),
                VK_LEFT | VK_UP => now.saturating_sub(1),
                VK_PRIOR | VK_HOME => 0,
                _ => count - 1,
            }
        };
        let control = match self.chosen(self.focus) {
            Some(Control::Tab(tab)) => {
                let now = Tab::ALL.iter().position(|known| *known == tab);
                Control::Tab(Tab::ALL[next(now, Tab::ALL.len())])
            }
            Some(Control::Option(pick, now)) => {
                Control::Option(pick, next(Some(now), pick.labels().len()))
            }
            Some(Control::Preset(now)) => Control::Preset(next(Some(now), PRESETS.len())),
            Some(Control::Swatch(now)) => Control::Swatch(next(Some(now), SWATCHES.len())),
            Some(_) => return Reaction::Changed,
            // Neither a preset nor a swatch is chosen.
            None => self.focus,
        };
        self.act(control)
    }

    // ----- motion -----

    fn needs_animation_tick(&self) -> bool {
        let flips = self.flip.as_ref();
        !self.scroll.is_settled() || flips.is_some_and(|(_, spring)| !spring.is_settled())
    }

    fn tick(&mut self, dt: f32) {
        self.scroll.tick(dt);
        if let Some((_, spring)) = &mut self.flip {
            spring.tick(dt);
        }
    }
}

// ----- drawing ------------------------------------------------------------

/// Everything that has no effect at the moment.
const INACTIVE: f32 = 0.4;

/// What the pointer does with a control: whether it is there, and pressed.
type Hover = Option<bool>;

impl Page {
    fn draw(&self, canvas: &mut Canvas, base: &Glass) {
        canvas.glass(base);
        let painter = &mut Painter::new(canvas);
        self.draw_sidebar(painter);
        let (ink, layers) = (painter.ink, Layers::of(&painter.ink));
        for (text, line, style, color) in [
            (
                self.tab.title(),
                &self.layout.title,
                TextStyle::Title,
                ink.primary,
            ),
            (
                self.tab.subtitle(),
                &self.layout.subtitle,
                TextStyle::Caption,
                ink.secondary,
            ),
        ] {
            let align = TextAlign::Leading;
            painter.canvas.text(text, line, style, align, color);
        }
        for (control, area) in &self.layout.fixed {
            self.draw_control(painter, *control, area, 1.0);
        }
        if let Some(sample) = &self.layout.preview {
            // The picture lies below. Its white part would have no end on white glass.
            let edge = Layer {
                fill: WHITE.with_alpha(0.0),
                ..layers.sidebar
            };
            painter.canvas.layer(sample, CARD_RADIUS, &edge);
        }
        let is_fixed = matches!(self.focus, Control::Tab(_) | Control::Close);
        let RectF { x, y, w, h } = self.layout.view;
        let view = RectF::new(x, y - RING_ROOM, w, h + RING_ROOM);
        painter.canvas.clipped(&view, |canvas| {
            let painter = &mut Painter::new(canvas);
            for card in &self.layout.cards {
                let card = self.on_screen(card);
                painter.canvas.layer(&card, CARD_RADIUS, &layers.card);
            }
            for (row, area) in &self.layout.rows {
                self.draw_row(painter, *row, &self.on_screen(area));
            }
            if !is_fixed {
                self.draw_focus(painter);
            }
        });
        if is_fixed {
            self.draw_focus(painter);
        }
        let (view, max) = (self.layout.view, self.max_scroll());
        if max > 0.0 {
            let height = (view.h * view.h / (view.h + max)).max(28.0);
            let progress = (self.scroll.value() / max).clamp(0.0, 1.0);
            let y = view.y + (view.h - height - 6.0) * progress;
            let thumb = RectF::new(view.right() - 10.0, y, 3.0, height);
            painter.canvas.fill(&thumb, 1.5, painter.ink.dot_running);
        }
    }

    fn draw_sidebar(&self, painter: &mut Painter) {
        const VERSION: &str = concat!("rust-dock ", env!("CARGO_PKG_VERSION"));
        let (side, ink) = (self.layout.sidebar, painter.ink);
        let sidebar = Layers::of(&ink).sidebar;
        painter.canvas.layer(&side, SIDE_RADIUS, &sidebar);
        let text = side.inset(SIDE_RADIUS, 0.0);
        let title = RectF::new(text.x, TITLE_TOP, text.w, TITLE_HEIGHT);
        let version = RectF::new(text.x, side.bottom() - 28.0, text.w, 18.0);
        for (text, line, style, color) in [
            ("Settings", title, TextStyle::Title, ink.primary),
            (VERSION, version, TextStyle::Caption, ink.secondary),
        ] {
            let align = TextAlign::Leading;
            painter.canvas.text(text, &line, style, align, color);
        }
    }

    fn draw_row(&self, painter: &mut Painter, row: Row, area: &RectF) {
        let ink = painter.ink;
        let share = if row.is_enabled(&self.config) {
            1.0
        } else {
            INACTIVE
        };
        let is_first = |card: &RectF| (self.on_screen(card).y - area.y).abs() < 0.5;
        if row != Row::Presets && !self.layout.cards.iter().any(is_first) {
            let line = RectF::new(area.x + PAD, area.y, area.w - 2.0 * PAD, 1.0);
            painter.canvas.rule(&line);
        }
        let (line, mut below) = self.text_areas(row, area);
        let align = TextAlign::Leading;
        if let Some((note, is_warning)) = self.note(row) {
            let mut color = ink.secondary;
            if is_warning {
                let (x, y) = (below.x, below.center_y() + 0.5);
                painter.canvas.dot(x + 3.0, y, 6.0, theme::ACCENT_AMBER);
                below = RectF::new(x + 12.0, below.y, below.w - 12.0, below.h);
                color = ink.primary;
            }
            let (style, color) = (TextStyle::Caption, faded(color, share));
            for line in note.lines() {
                painter.canvas.text(line, &below, style, align, color);
                below.y += NOTE_LINE;
            }
        }
        painter.label(title_of(row), &line, align, faded(ink.primary, share));
        let parts = self.layout.controls.iter();
        for part in parts.filter(|part| part.row == row) {
            let area = self.on_screen(&part.area);
            self.draw_control(painter, part.control, &area, share);
        }
    }

    /// The lines for the title and for the note, left of all controls.
    fn text_areas(&self, row: Row, area: &RectF) -> (RectF, RectF) {
        let parts = self.layout.controls.iter();
        let parts = parts.filter(|part| part.row == row);
        let end = parts.map(|part| part.area.x).fold(area.right(), f32::min);
        let (x, width) = (area.x + PAD, end - 8.0 - area.x - PAD);
        let title = if self.note(row).is_some() {
            RectF::new(x, area.y + 11.0, width, 20.0)
        } else {
            RectF::new(x, area.y, width, area.h)
        };
        (title, RectF::new(x, area.y + 31.0, width, 17.0))
    }

    fn hover(&self, control: Control) -> Hover {
        let (on, is_pressed) = self.buttons.active()?;
        (on == control).then_some(is_pressed)
    }

    fn draw_control(&self, painter: &mut Painter, control: Control, area: &RectF, share: f32) {
        let area = &painter.canvas.on_pixels(area);
        let (ink, hover) = (painter.ink, self.hover(control));
        let layers = Layers::of(&ink);
        let is_chosen = self.chosen(control.group()) == Some(control);
        match control {
            Control::Close => {
                wash(painter, area, area.w / 2.0, hover);
                let inset = (area.w - 9.5) / 2.0;
                let cross = area.inset(inset, inset);
                painter.canvas.cross(&cross, 1.5, ink.primary);
            }
            Control::Tab(tab) => draw_tab(painter, tab, area, is_chosen, hover),
            Control::Switch(switch) => {
                let is_on = switch.get(&self.config).unwrap_or(self.status.autostart);
                painter.toggle(area, self.knob(control, is_on), share, hover.is_some());
            }
            Control::HotkeySwitch(shortcut) => {
                let is_on = self.has_hotkey(shortcut);
                painter.toggle(area, self.knob(control, is_on), share, hover.is_some());
            }
            Control::Slider(slider) => {
                let value = match self.held {
                    // The knob moves as smoothly as the pointer, not in steps.
                    Some((held, x)) if held == slider => (x - area.x) / area.w,
                    _ => slider.share(&self.config),
                };
                let is_held = self.is_held(control);
                draw_slider(painter, area, value.clamp(0.0, 1.0), share, is_held);
                let text = slider.text(&self.config);
                let (left, right) = (area.right() + 10.0, area.right() + VALUE_WIDTH);
                let line = RectF::new(left, area.center_y() - 10.0, right - left, 20.0);
                painter.label(&text, &line, TextAlign::Trailing, faded(ink.primary, share));
            }
            Control::Option(pick, index) => {
                if index == 0 {
                    if let Some(all) = self.group_area(control) {
                        painter.canvas.layer(&all, FIELD_RADIUS, &layers.well);
                    }
                }
                let (inner, radius) = (area.inset(2.0, 2.0), FIELD_RADIUS - 2.0);
                if is_chosen {
                    painter.canvas.layer(&inner, radius, &layers.plate);
                } else {
                    wash(painter, &inner, radius, hover);
                }
                let share = if is_chosen { 1.0 } else { 0.74 };
                let color = faded(ink.primary, share);
                painter.label(pick.labels()[index], area, TextAlign::Center, color);
            }
            Control::Preset(index) => {
                draw_preset(painter, &PRESETS[index], area, is_chosen, hover);
            }
            Control::Swatch(index) => {
                let color = ColorRgba::hex(SWATCHES[index].1, 1.0);
                draw_swatch(painter, color, area, is_chosen, hover);
            }
            Control::Hex => self.draw_hex(painter, area, hover),
            Control::Record(shortcut) => {
                let is_recording = self.recording == Some(shortcut);
                draw_field(painter, area, is_recording, hover);
                let text = hotkey(&self.config, shortcut);
                let known = Hotkey::parse(text).map(|hotkey| hotkey.to_string());
                let (text, color) = if is_recording {
                    ("Press the keys".to_owned(), ink.secondary)
                } else if self.has_hotkey(shortcut) {
                    (known.unwrap_or_else(|| text.to_owned()), ink.primary)
                } else {
                    ("Off".to_owned(), ink.secondary)
                };
                let line = area.inset(8.0, 0.0);
                painter.label(&text, &line, TextAlign::Center, faded(color, share));
            }
            Control::Folder => {
                painter.canvas.layer(area, FIELD_RADIUS, &layers.plate);
                wash(painter, area, FIELD_RADIUS, hover);
                painter.label(OPEN_FOLDER, area, TextAlign::Center, ink.primary);
            }
            Control::Reset => {
                if self.reset_armed {
                    painter.canvas.fill(area, FIELD_RADIUS, theme::ACCENT_RED);
                    wash(painter, area, FIELD_RADIUS, hover);
                    painter.label(CONFIRM_RESET, area, TextAlign::Center, WHITE);
                } else {
                    if share == 1.0 {
                        painter.canvas.layer(area, FIELD_RADIUS, &layers.plate);
                        wash(painter, area, FIELD_RADIUS, hover);
                    } else {
                        painter.canvas.layer(area, FIELD_RADIUS, &layers.well);
                    }
                    let color = faded(ink.primary, share);
                    painter.label(RESET_DEFAULTS, area, TextAlign::Center, color);
                }
            }
        }
    }

    fn draw_hex(&self, painter: &mut Painter, area: &RectF, hover: Hover) {
        draw_field(painter, area, self.hex.is_some(), hover);
        let (text, ink) = (self.hex_text(), painter.ink);
        if let Some(field) = &self.hex {
            let width = painter.canvas.label_width(&text);
            let height = 18.0;
            let (left, top) = (
                area.center_x() - width / 2.0,
                area.center_y() - height / 2.0,
            );
            if field.is_selected() {
                let all = RectF::new(left - 2.0, top, width + 4.0, height);
                let color = faded(theme::ACCENT_BLUE, 0.45);
                painter.canvas.fill(&all, 3.0, color);
            } else {
                painter.caret(left + width, area.center_y(), height - 2.0);
            }
        }
        painter.label(&text, area, TextAlign::Center, ink.primary);
    }

    /// A ring around what the keys go to.
    fn draw_focus(&self, painter: &mut Painter) {
        let Some(area) = self.focus_area().filter(|_| self.shows_focus) else {
            return;
        };
        let (gap, radius) = match self.focus {
            Control::Close | Control::Switch(_) | Control::HotkeySwitch(_) | Control::Swatch(_) => {
                (3.0, area.h / 2.0)
            }
            Control::Tab(_) => (3.0, TAB_RADIUS),
            Control::Slider(_) => (11.0, 1.0),
            Control::Preset(_) => (3.0, PRESET_RADIUS),
            _ => (3.0, FIELD_RADIUS),
        };
        let ring = area.inset(-gap, -gap);
        let accent = theme::ACCENT_BLUE;
        painter.canvas.outline(&ring, radius + gap, 2.0, accent);
        // Blue alone is hard to see where a white window shines through the glass.
        let (line, rim) = (ring.inset(-1.0, -1.0), Layers::of(&painter.ink).rim);
        painter.canvas.outline(&line, radius + gap + 1.0, 1.0, rim);
    }
}

fn title_of(row: Row) -> &'static str {
    match row {
        Row::Switch(switch) => switch.title(),
        Row::Slider(slider) => slider.title(),
        Row::Pick(pick) => pick.title(),
        Row::Tint => "Tint",
        Row::Hotkey(shortcut) => hotkey_title(shortcut),
        Row::Folder => "Settings file",
        Row::Reset => "Reset settings",
        Row::Presets => "",
    }
}

/// Marks what is under the pointer, more softly than what is chosen.
fn wash(painter: &mut Painter, area: &RectF, radius: f32, hover: Hover) {
    let film = Layers::of(&painter.ink).wash;
    let count = hover.map_or(0, |is_pressed| 1 + usize::from(is_pressed));
    for _ in 0..count {
        painter.canvas.fill(area, radius, film);
    }
}

/// Beside the symbol of a tab.
fn tab_label(area: &RectF) -> RectF {
    let left = area.x + 34.0;
    RectF::new(left, area.y, area.right() - 4.0 - left, area.h)
}

fn draw_tab(painter: &mut Painter, tab: Tab, area: &RectF, is_chosen: bool, hover: Hover) {
    let ink = painter.ink;
    if is_chosen {
        let plate = Layers::of(&ink).plate;
        painter.canvas.layer(area, TAB_RADIUS, &plate);
    } else {
        wash(painter, area, TAB_RADIUS, hover);
    }
    let symbol = match tab {
        Tab::General => Symbol::Settings,
        Tab::Dock => Symbol::Dock,
        Tab::Appearance => Symbol::Drop,
        Tab::ControlCenter => Symbol::Sliders,
        Tab::Launcher => Symbol::Search,
    };
    let color = if is_chosen || hover.is_some() {
        ink.primary
    } else {
        ink.secondary
    };
    let square = painter.square(area.x + 18.0, area.center_y(), 18.0);
    painter.canvas.symbol(symbol, &square, color);
    let line = tab_label(area);
    painter.label(tab.title(), &line, TextAlign::Leading, color);
}

fn draw_slider(painter: &mut Painter, track: &RectF, value: f32, share: f32, is_held: bool) {
    let radius = track.h / 2.0;
    painter.canvas.recess(track, radius);
    let filled = track.w * value;
    if filled > 0.0 {
        let fill = RectF::new(track.x, track.y, filled, track.h);
        let accent = faded(theme::ACCENT_BLUE, share);
        painter.canvas.fill(&fill, radius.min(filled / 2.0), accent);
    }
    let size = if is_held { KNOB + 2.0 } else { KNOB };
    painter.knob(track.x + filled, track.center_y(), size, share);
}

/// A well with text in it.
fn draw_field(painter: &mut Painter, area: &RectF, is_active: bool, hover: Hover) {
    let Layers { well, rim, .. } = Layers::of(&painter.ink);
    painter.canvas.layer(area, FIELD_RADIUS, &well);
    if is_active {
        painter.canvas.outline(area, FIELD_RADIUS, RIM, rim);
    } else {
        wash(painter, area, FIELD_RADIUS, hover);
    }
}

/// A round sample of a tint. The chosen one has a ring and a dot inside of its color,
/// as a radio button has.
fn draw_swatch(painter: &mut Painter, color: ColorRgba, area: &RectF, is_chosen: bool, on: Hover) {
    let radius = area.w / 2.0;
    painter.canvas.fill(area, radius, color);
    let share = if on.is_some() { 0.62 } else { 0.28 };
    let edge = faded(painter.ink.primary, share);
    painter.canvas.outline(area, radius, 1.0, edge);
    if is_chosen {
        let mark = if color.luminance() > 0.5 {
            theme::TEXT_PRIMARY_DARK
        } else {
            WHITE
        };
        let ring = area.inset(3.0, 3.0);
        painter.canvas.outline(&ring, ring.w / 2.0, 1.5, mark);
        let dot = painter.square(area.center_x(), area.center_y(), 6.0);
        painter.canvas.fill(&dot, dot.w / 2.0, mark);
    }
}

/// Where a preset is shown on its tile.
fn preset_picture(tile: &RectF) -> RectF {
    RectF::new(tile.x + 6.0, tile.y + 6.0, tile.w - 12.0, 46.0)
}

/// In the corner of the picture: this preset is chosen.
fn preset_badge(picture: &RectF) -> RectF {
    const SIDE: f32 = 14.0;
    RectF::new(picture.right() - 3.0 - SIDE, picture.y + 3.0, SIDE, SIDE)
}

/// A piece of glass with the look of the preset, half on something dark and half on
/// something bright.
fn draw_preset(painter: &mut Painter, preset: &Preset, area: &RectF, is_chosen: bool, on: Hover) {
    let (ink, Layers { card, rim, .. }) = (painter.ink, Layers::of(&painter.ink));
    painter.canvas.layer(area, PRESET_RADIUS, &card);
    wash(painter, area, PRESET_RADIUS, on);
    let picture = preset_picture(area);
    let half = picture.w / 2.0;
    for (x, rgb) in [(picture.x, 0x2B2F3A), (picture.x + half, 0xF2F2F5)] {
        let side = RectF::new(x, picture.y, half, picture.h);
        painter.canvas.clipped(&side, |canvas| {
            canvas.fill(&picture, 8.0, ColorRgba::hex(rgb, 1.0));
        });
    }
    let edge = faded(ink.primary, 0.14);
    painter.canvas.outline(&picture, 8.0, 1.0, edge);
    let look = GlassStyle {
        tint: ColorRgba::hex(preset.tint, preset.opacity),
        blur: preset.blur,
        ink: preset.ink,
        adapts: false,
    };
    let pane = Glass {
        rect: picture.inset(16.0, 10.0),
        radius: 10.0,
        tint: look.tint,
        rim: Rim::Dock,
    };
    painter.canvas.with(look.ink(true, 0.0), 1.0, |canvas| {
        canvas.fill(&pane.rect, pane.radius, pane.tint);
        canvas.glass(&pane);
        let color = canvas.ink().primary;
        let (style, align) = (TextStyle::Label, TextAlign::Center);
        canvas.text("Aa", &pane.rect, style, align, color);
    });
    let name = RectF::new(area.x + 4.0, picture.bottom() + 5.0, area.w - 8.0, 18.0);
    let color = if is_chosen {
        ink.primary
    } else {
        ink.secondary
    };
    let (style, align) = (TextStyle::Caption, TextAlign::Center);
    painter.canvas.text(preset.name, &name, style, align, color);
    if is_chosen {
        painter.canvas.outline(area, PRESET_RADIUS, RIM, rim);
        let badge = painter.canvas.on_pixels(&preset_badge(&picture));
        let disc = theme::TEXT_PRIMARY_DARK;
        painter.badge(Symbol::Check, &badge, 9.0, disc);
    }
}

/// What lies behind the sample: something dark, something colorful and something
/// white, because glass and text look different on each.
fn paint_desktop(canvas: &mut Canvas, (width, height): (f32, f32)) {
    let third = width / 3.0;
    let mut part = |index: usize, draw: &dyn Fn(&mut Canvas, f32)| {
        let x = third * index as f32;
        canvas.clipped(&RectF::new(x, 0.0, third, height), |canvas| draw(canvas, x));
    };
    let fill = |canvas: &mut Canvas, x: f32, y: f32, w: f32, h: f32, radius: f32, rgb: u32| {
        canvas.fill(&RectF::new(x, y, w, h), radius, ColorRgba::hex(rgb, 1.0));
    };
    // A dark editor with code.
    part(0, &|canvas, x| {
        fill(canvas, x, 0.0, third, height, 0.0, 0x1B1D24);
        let colors = [0x7AA2F7, 0x9ECE6A, 0xE0AF68, 0xBB9AF7, 0x8B93A7];
        for line in 0..(height / 11.0) as usize {
            let y = 9.0 + line as f32 * 11.0;
            let indent = [0.0, 12.0, 24.0, 24.0, 12.0][line % 5];
            let first = [34.0, 46.0, 28.0, 52.0, 22.0][line % 5];
            let second = [58.0, 30.0, 64.0, 24.0, 44.0][line % 5];
            let x = x + 16.0 + indent;
            fill(canvas, x, y, first, 4.0, 2.0, colors[line % 5]);
            let rgb = colors[(line + 4) % 5];
            fill(canvas, x + first + 7.0, y, second, 4.0, 2.0, rgb);
        }
    });
    // Hills in the evening.
    part(1, &|canvas, x| {
        fill(canvas, x, 0.0, third, height, 0.0, 0xF0A77B);
        fill(canvas, x, 0.0, third, height * 0.34, 0.0, 0x7D8FC4);
        fill(canvas, x, height * 0.3, third, height * 0.24, 0.0, 0xD9A0A8);
        fill(
            canvas,
            x + third * 0.56,
            height * 0.3,
            40.0,
            40.0,
            20.0,
            0xFFE3A8,
        );
        let hill = |canvas: &mut Canvas, x: f32, y: f32, side: f32, rgb: u32| {
            fill(canvas, x, y, side, side, side / 2.0, rgb);
        };
        hill(canvas, x - 60.0, height * 0.56, 190.0, 0x3F7F78);
        hill(canvas, x + third * 0.4, height * 0.64, 210.0, 0x2C5D62);
    });
    // A white page.
    part(2, &|canvas, x| {
        fill(canvas, x, 0.0, third, height, 0.0, 0xFFFFFF);
        fill(canvas, x + 18.0, 14.0, 84.0, 8.0, 3.0, 0x1D1D1F);
        for line in 0..(height / 10.0) as usize {
            let y = 32.0 + line as f32 * 10.0;
            let short = [22.0, 34.0, 18.0, 62.0][line % 4];
            let w = third - 18.0 - short;
            fill(canvas, x + 18.0, y, w, 4.0, 2.0, 0xB9B9C0);
        }
    });
}

/// A small dock on the sample, with the glass and the ink of the real one.
fn draw_sample(canvas: &mut Canvas, panes: &[Glass], layout: &SampleLayout, sample: &Sample) {
    let s = canvas.scale();
    for pane in panes {
        canvas.glass(pane);
    }
    let ink = canvas.ink();
    let square = |canvas: &Canvas, x: f32, y: f32, side: f32| {
        let half = side * s / 2.0;
        canvas.on_pixels(&RectF::new(x - half, y - half, 2.0 * half, 2.0 * half))
    };
    let y = layout.dock.center_y();
    let mut x = layout.dock.x + theme::DOCK_PAD_X * s;
    let launcher = theme::LAUNCHER_ICON_SIZE;
    let symbol = square(canvas, x + launcher * s / 2.0, y, launcher);
    canvas.symbol(Symbol::Launcher, &symbol, ink.primary);
    x += (launcher + theme::ICON_GAP) * s;
    for item in sample.items.iter().take(SAMPLE_ITEMS) {
        let icon = square(
            canvas,
            x + theme::ICON_BASE_SIZE * s / 2.0,
            y,
            theme::ICON_BASE_SIZE,
        );
        canvas.icon(item.key(), item.name(), &icon, 1.0);
        x += (theme::ICON_BASE_SIZE + theme::ICON_GAP) * s;
    }
    let (top, height) = (layout.island.y, layout.island.h);
    if layout.attached {
        let divider = RectF::new(layout.island.x, top + 15.0 * s, 1.0, height - 30.0 * s);
        canvas.separator(&divider);
    }
    let mut x = layout.island.x + theme::ZONE_PAD_X * s;
    for control in sample.island.controls {
        let size = theme::CONTROL_ICON_SIZE;
        let symbol = square(canvas, x + size * s / 2.0, y, size);
        canvas.symbol(control, &symbol, ink.primary);
        x += (size + theme::CONTROL_ICON_GAP) * s;
    }
    x += (theme::ZONE_PAD_X - theme::CONTROL_ICON_GAP) * s;
    let line = RectF::new(x, top + 15.0 * s, 1.0, height - 30.0 * s);
    canvas.separator(&line);
    let left = x + theme::ZONE_PAD_X * s;
    let room = RectF::new(
        left,
        y - theme::ICON_BASE_SIZE / 2.0 * s,
        layout.island.right() - theme::ZONE_PAD_X * s - left,
        theme::ICON_BASE_SIZE * s,
    );
    Painter::new(canvas).dock_clock(&room, &sample.island.clock);
}

// ----- window -------------------------------------------------------------

/// The open settings. Dropping them destroys the window and everything in it.
pub struct SettingsWindow {
    page: Page,
    surface: GlassSurface,
    scale: f32,
    window: OverlayWindow,
    _icon: Option<WindowIcon>,
    queue: Rc<EventQueue>,
}

impl SettingsWindow {
    /// Creates the window. The first `render` shows it.
    pub fn open(
        renderer: &Renderer,
        queue: Rc<EventQueue>,
        monitor: &MonitorInfo,
        dock_top: f32,
        tab: Tab,
        config: &Config,
    ) -> Result<Self> {
        let title = w!("rust-dock Settings");
        let window = OverlayWindow::dialog(Surface::Settings, title, queue.clone())?;
        let icon = WindowIcon::set(window.hwnd(), monitor.dpi)
            .map_err(|error| tracing::warn!(%error, "no icon for the settings"));
        let size = theme::SETTINGS_WINDOW_SIZE;
        let mut settings = Self {
            page: Page::new(size, tab, config.clone(), Status::default()),
            surface: renderer.create_dialog_surface(window.hwnd())?,
            scale: 1.0,
            window,
            _icon: icon.ok(),
            queue,
        };
        settings.place(renderer, &first_place(monitor, dock_top), monitor.dpi)?;
        Ok(settings)
    }

    fn place(&mut self, renderer: &Renderer, rect: &RectPx, dpi: u32) -> Result<()> {
        self.scale = dpi as f32 / 96.0;
        self.window.move_to(rect);
        let header = (HEADER * self.scale).round() as i32;
        self.window.set_drag_area(header, header);
        let (width, height) = (rect.width(), rect.height());
        renderer.resize_surface(&mut self.surface, width as u32, height as u32, dpi)?;
        self.page.size = (width as f32 / self.scale, height as f32 / self.scale);
        self.page.arrange();
        Ok(())
    }

    /// The window is on a monitor with another DPI now.
    pub fn rescale(&mut self, renderer: &Renderer) -> Result<()> {
        let Some(place) = window_rect(self.window.hwnd()) else {
            return Ok(());
        };
        let dpi = self.window.dpi();
        let px = |dips: f32| (dips * dpi as f32 / 96.0).round() as i32;
        let (width, height) = (px(self.page.size.0), px(self.page.size.1));
        let (right, bottom) = (place.left + width, place.top + height);
        self.place(
            renderer,
            &RectPx::new(place.left, place.top, right, bottom),
            dpi,
        )
    }

    pub fn hwnd(&self) -> HWND {
        self.window.hwnd()
    }

    /// Where the window is on the screen.
    pub fn bounds(&self) -> Option<RectPx> {
        window_rect(self.window.hwnd())
    }

    pub fn activate(&self) {
        if !self.window.activate() {
            tracing::warn!("the settings do not get the focus");
        }
    }

    pub fn show_tab(&mut self, tab: Tab) {
        self.page.show_tab(tab);
    }

    /// The hotkeys must be free, or Windows would not send them to this window.
    pub fn is_recording(&self) -> bool {
        self.page.recording().is_some()
    }

    /// Returns whether something looks different.
    pub fn set_status(&mut self, status: Status) -> bool {
        self.page.set_status(status)
    }

    /// Takes settings that were not changed in this window. Returns whether something
    /// looks different.
    pub fn update(&mut self, config: &Config, status: Status) -> bool {
        self.page.update(config, status)
    }

    /// Lets the dock know what has changed.
    fn report(&self, reaction: Reaction) -> Reaction {
        if reaction == Reaction::Applied {
            let config = Box::new(self.page.config.clone());
            self.queue.push(AppEvent::ConfigPreviewChanged(config));
        }
        reaction
    }

    pub fn press(&mut self, x: i32, y: i32) -> Reaction {
        let (x, y) = to_dips((x, y), self.scale);
        let reaction = self.page.press(x, y);
        self.report(reaction)
    }

    pub fn moved(&mut self, x: i32, y: i32) -> Reaction {
        let (x, y) = to_dips((x, y), self.scale);
        let reaction = self.page.moved(x, y);
        self.report(reaction)
    }

    pub fn release(&mut self, x: i32, y: i32) -> Reaction {
        let (x, y) = to_dips((x, y), self.scale);
        let reaction = self.page.release(x, y);
        self.report(reaction)
    }

    pub fn left(&mut self) -> Reaction {
        Reaction::of(self.page.buttons.left())
    }

    /// The pointer was taken away in the middle of a press.
    pub fn cancel(&mut self) {
        self.page.cancel();
    }

    pub fn wheel(&mut self, notches: f32) -> Reaction {
        self.page.wheel(notches)
    }

    pub fn deactivated(&mut self) -> Reaction {
        self.page.deactivated()
    }

    pub fn typed(&mut self, c: char) -> Reaction {
        let reaction = self.page.typed(c);
        self.report(reaction)
    }

    pub fn key(&mut self, press: KeyPress) -> Reaction {
        let reaction = if clipboard::is_paste(press) && !self.is_recording() {
            let text = clipboard::text(self.window.hwnd()).unwrap_or_default();
            self.page.paste(&text)
        } else {
            self.page.key(press)
        };
        self.report(reaction)
    }

    pub fn needs_animation_tick(&self) -> bool {
        self.page.needs_animation_tick()
    }

    pub fn tick(&mut self, dt: f32) {
        self.page.tick(dt);
    }

    /// Draws a frame. The first one makes the window visible.
    pub fn render(&mut self, renderer: &mut Renderer, sample: &Sample) -> Result<()> {
        let page = &self.page;
        let style = *renderer.style();
        let (tint, ink) = style.dialog();
        let mut glass = vec![Glass {
            rect: RectF::new(0.0, 0.0, page.size.0, page.size.1),
            radius: theme::WINDOW_RADIUS,
            tint,
            rim: Rim::Control,
        }];
        let picture = page.layout.preview.map(|rect| Picture {
            rect,
            radius: CARD_RADIUS,
            paint: paint_desktop,
        });
        let attached = page.config.control_pill_style == ControlPillStyle::Attached;
        let sample_layout = picture.as_ref().map(|picture| {
            let clock = DockLook::of(&page.config).measure(renderer, SAMPLE_SCALE * self.scale);
            sample_panes(&picture.rect, sample.items.len(), clock, attached)
        });
        if let Some(sample_layout) = &sample_layout {
            let pane = |rect| Glass {
                rect,
                radius: theme::DOCK_CORNER_RADIUS * SAMPLE_SCALE,
                tint: style.tint,
                rim: Rim::Dock,
            };
            if sample_layout.attached {
                glass.push(pane(sample_layout.dock.union(sample_layout.island)));
            } else {
                glass.push(pane(sample_layout.dock));
                glass.push(pane(sample_layout.island));
            }
        }
        let dialog = Dialog {
            glass: &glass,
            picture,
            ink,
        };
        let on_glass = renderer.ink();
        renderer.render_dialog(&mut self.surface, &dialog, |canvas| {
            page.draw(canvas, &glass[0]);
            if let Some(sample_layout) = &sample_layout {
                canvas.with(on_glass, SAMPLE_SCALE, |canvas| {
                    draw_sample(canvas, &glass[1..], sample_layout, sample);
                });
            }
        })?;
        // Shown last, so that the first visible frame is complete.
        self.window.set_visible(true);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::power_state::Power;
    use crate::platform::window::{primary_monitor, window_rect};
    use crate::platform::{live_test_lock, OleGuard};
    use crate::ui::clock_face::DockClock;
    use crate::ui::compositor::tests::Frame;
    use windows::Win32::System::Threading::{
        GetCurrentProcess, GetGuiResources, GR_GDIOBJECTS, GR_USEROBJECTS,
    };
    use windows::Win32::UI::Input::KeyboardAndMouse::{VK_F9, VK_MENU};
    use windows::Win32::UI::WindowsAndMessaging::IsWindow;

    const SIZE: (f32, f32) = theme::SETTINGS_WINDOW_SIZE;

    fn page_of(tab: Tab, height: f32) -> Page {
        let config = Config::default();
        Page::new((SIZE.0, height), tab, config, Status::default())
    }

    fn settle(page: &mut Page) {
        while page.needs_animation_tick() {
            page.tick(1.0 / 60.0);
        }
    }

    fn center(page: &Page, control: Control) -> (f32, f32) {
        let area = page.area(control).unwrap();
        (area.center_x(), area.center_y())
    }

    fn click(page: &mut Page, control: Control) -> Reaction {
        let (x, y) = center(page, control);
        let pressed = page.press(x, y);
        let released = page.release(x, y);
        if released == Reaction::Nothing || released == Reaction::Changed {
            return pressed;
        }
        released
    }

    fn press(key: VIRTUAL_KEY) -> KeyPress {
        KeyPress {
            code: key.0,
            ..KeyPress::default()
        }
    }

    fn contains(outer: &RectF, inner: &RectF) -> bool {
        inner.x >= outer.x - 0.01
            && inner.y >= outer.y - 0.01
            && inner.right() <= outer.right() + 0.01
            && inner.bottom() <= outer.bottom() + 0.01
    }

    fn overlap(a: &RectF, b: &RectF) -> bool {
        a.x < b.right() - 0.01
            && b.x < a.right() - 0.01
            && a.y < b.bottom() - 0.01
            && b.y < a.bottom() - 0.01
    }

    #[test]
    fn everything_has_its_own_place() {
        for tab in Tab::ALL {
            for height in [540.0, 460.0, 320.0] {
                let page = page_of(tab, height);
                let layout = &page.layout;
                let window = RectF::new(0.0, 0.0, SIZE.0, height);
                let column = RectF::new(SIDEBAR + INSET, 0.0, SIZE.0 - SIDEBAR - 2.0 * INSET, 9e3);
                for (_, area) in &layout.fixed {
                    assert!(contains(&window, area));
                }
                assert!(contains(&window, &layout.view));
                for (row, area) in &layout.rows {
                    assert!(contains(&column, area), "{row:?}: {area:?}");
                    let inside = layout.controls.iter().filter(|part| part.row == *row);
                    let inside: Vec<_> = inside.collect();
                    assert!(!inside.is_empty(), "{row:?} has no control");
                    for (index, part) in inside.iter().enumerate() {
                        assert!(contains(area, &part.area), "{part:?} in {area:?}");
                        for other in &inside[index + 1..] {
                            assert!(!overlap(&part.area, &other.area), "{part:?} {other:?}");
                        }
                    }
                }
                for (index, (row, area)) in layout.rows.iter().enumerate() {
                    for (other, below) in &layout.rows[index + 1..] {
                        assert!(area.bottom() <= below.y + 0.01, "{row:?} {other:?}");
                    }
                }
                if let Some(preview) = &layout.preview {
                    assert!(contains(&column, preview));
                    assert!(preview.bottom() <= layout.view.y);
                    // Also with the widest clock.
                    let samples = [(true, 40.0), (false, 40.0), (true, 160.0), (false, 160.0)];
                    for (attached, clock) in samples {
                        let sample = sample_panes(preview, 5, clock, attached);
                        assert!(contains(preview, &sample.dock));
                        assert!(contains(preview, &sample.island));
                        assert!(!overlap(&sample.dock, &sample.island));
                    }
                }
            }
        }
        assert!(page_of(Tab::Appearance, 540.0).layout.preview.is_some());
        assert!(page_of(Tab::Dock, 540.0).layout.preview.is_none());
    }

    /// The sidebar floats on the window. It is no column that ends at its edges.
    #[test]
    fn the_sidebar_is_a_pane_of_its_own() {
        assert!((12.0..=14.0).contains(&SIDE_RADIUS));
        assert_eq!(
            TAB_RADIUS + TAB_INSET,
            SIDE_RADIUS,
            "the corners are concentric"
        );
        for tab in Tab::ALL {
            for height in [540.0, 460.0, 300.0] {
                let page = page_of(tab, height);
                let layout = &page.layout;
                let side = layout.sidebar;
                assert_eq!((side.x, side.y), (8.0, 8.0));
                assert_eq!(side.bottom(), height - 8.0);
                assert!(side.right() + 8.0 <= layout.rows[0].1.x);
                for tab in Tab::ALL {
                    let area = page.area(Control::Tab(tab)).unwrap();
                    assert!(contains(&side.inset(TAB_INSET, 0.0), &area));
                    assert!(area.bottom() <= side.bottom() - TAB_INSET, "{height}");
                }
                // The names of the page, above everything that belongs to it.
                let (title, subtitle) = (layout.title, layout.subtitle);
                let close = page.area(Control::Close).unwrap();
                assert!(title.bottom() <= subtitle.y && subtitle.bottom() <= HEADER);
                assert!(title.right() < close.x && subtitle.right() < close.x);
                assert_eq!(title.center_y(), close.center_y());
                assert_eq!(title.x, layout.rows[0].1.x);
                let first = layout.preview.unwrap_or(layout.rows[0].1);
                assert_eq!(first.y, HEADER);
            }
        }
    }

    /// With the usual size, only the page with all hotkeys is longer than the window. On a
    /// low monitor, everything can still be reached.
    #[test]
    fn a_page_scrolls_only_if_it_has_to() {
        for tab in Tab::ALL {
            let mut page = page_of(tab, SIZE.1);
            let is_long = tab == Tab::Launcher;
            assert_eq!(page.max_scroll() > 0.0, is_long, "{tab:?}");
            assert_eq!(page.wheel(-1.0) != Reaction::Nothing, is_long);

            let mut page = page_of(tab, 300.0);
            for part in page.layout.controls.clone() {
                page.reveal(part.control);
                settle(&mut page);
                let (x, y) = center(&page, part.control);
                let expected = part.row.is_enabled(&page.config).then_some(part.control);
                assert_eq!(page.hit_test(x, y), expected);
            }
        }
        let mut page = page_of(Tab::Appearance, 300.0);
        assert_eq!(page.wheel(-9.0), Reaction::Changed);
        settle(&mut page);
        assert_eq!(page.scroll.value(), page.max_scroll());
        assert!(page.max_scroll() > 50.0);
        // What has scrolled out of sight cannot be clicked.
        let (x, y) = center(&page, Control::Preset(0));
        assert!(y < page.layout.view.y);
        assert_eq!(page.hit_test(x, y), None);
        assert_eq!(page.wheel(-1.0), Reaction::Nothing, "it is at its end");
    }

    #[test]
    fn sliders_agree_with_the_pixels_at_every_dpi() {
        for dpi in [96, 120, 144, 192] {
            let scale = dpi as f32 / 96.0;
            for (tab, slider) in [
                (Tab::Dock, Slider::Scale),
                (Tab::Dock, Slider::BottomMargin),
                (Tab::Dock, Slider::Peak),
                (Tab::Appearance, Slider::Transparency),
                (Tab::Appearance, Slider::Blur),
            ] {
                let mut page = page_of(tab, SIZE.1);
                let control = Control::Slider(slider);
                let track = page.area(control).unwrap();
                let y = (track.center_y() * scale) as i32;
                for step in 0..=40 {
                    let share = step as f32 / 40.0;
                    let x = ((track.x + track.w * share) * scale).round() as i32;
                    let (x, y) = to_dips((x, y), scale);
                    assert_eq!(page.hit_test(x, y), Some(control), "{slider:?} at {share}");
                    page.press(x, y);
                    page.release(x, y);
                    // No further off than one step, or one pixel.
                    let (min, max) = slider.range();
                    let wanted = min + (max - min) * share;
                    let mut nearest = Config::default();
                    slider.set(&mut nearest, wanted);
                    let off = slider.get(&page.config) - slider.get(&nearest);
                    let pixel = (max - min) / track.w * 1.1;
                    let mut next = nearest.clone();
                    if !slider.nudge(&mut next, 1.0) {
                        slider.nudge(&mut next, -1.0);
                    }
                    let one = (slider.get(&next) - slider.get(&nearest)).abs() * 1.01;
                    assert!(off.abs() <= one.max(pixel), "{slider:?} at {share}: {off}");
                }
            }
        }
    }

    #[test]
    fn a_slider_follows_the_pointer_beyond_its_ends() {
        let mut page = page_of(Tab::Dock, SIZE.1);
        let slider = Slider::Scale;
        let track = page.area(Control::Slider(slider)).unwrap();
        let y = track.center_y();
        assert_eq!(page.press(track.center_x(), y), Reaction::Applied);
        assert!(page.is_held(Control::Slider(slider)));
        assert_eq!(
            page.moved(track.right() + 300.0, y + 200.0),
            Reaction::Applied
        );
        assert_eq!(slider.share(&page.config), 1.0);
        // The knob is where the pointer is, but the value has not changed.
        assert_eq!(page.moved(track.right() + 200.0, y), Reaction::Changed);
        assert_eq!(page.moved(0.0, 0.0), Reaction::Applied);
        assert_eq!(slider.share(&page.config), 0.0);
        page.release(0.0, 0.0);
        assert!(!page.is_held(Control::Slider(slider)));
        assert_eq!(
            page.moved(track.right(), y),
            Reaction::Changed,
            "only hovered"
        );
        assert_eq!(slider.share(&page.config), 0.0);
    }

    #[test]
    fn each_click_changes_one_setting() {
        for tab in Tab::ALL {
            for part in page_of(tab, SIZE.1).layout.controls.clone() {
                let mut page = page_of(tab, SIZE.1);
                page.reveal(part.control);
                settle(&mut page);
                let before = page.config.clone();
                let reaction = click(&mut page, part.control);
                let changed = page.config.changes_since(&before).len();
                let (expected, count) = match part.control {
                    Control::Switch(Switch::Autostart) => (Reaction::SetAutostart(true), 0),
                    Control::Switch(_) | Control::HotkeySwitch(_) => (Reaction::Applied, 1),
                    Control::Folder => (Reaction::OpenFolder, 0),
                    // Already at defaults, so Reset is disabled until something changes.
                    Control::Reset => (Reaction::Changed, 0),
                    Control::Record(_) | Control::Hex => (Reaction::Changed, 0),
                    // The default is chosen already.
                    Control::Preset(0) | Control::Swatch(0) => (Reaction::Changed, 0),
                    Control::Option(pick, index) if index == pick.get(&before) => {
                        (Reaction::Changed, 0)
                    }
                    Control::Swatch(_) | Control::Option(..) => (Reaction::Applied, 1),
                    Control::Preset(index) => {
                        assert_eq!(Preset::of(&page.config), Some(index));
                        (Reaction::Applied, changed)
                    }
                    Control::Slider(_) => (Reaction::Applied, 1),
                    Control::Tab(_) | Control::Close => unreachable!("not on a page"),
                };
                assert_eq!((reaction, changed), (expected, count), "{:?}", part.control);
            }
        }
    }

    #[test]
    fn a_click_ends_where_it_began() {
        let mut page = page_of(Tab::General, SIZE.1);
        let (x, y) = center(&page, Control::Switch(Switch::DebugLog));
        page.press(x, y);
        assert_eq!(page.release(x, y - 200.0), Reaction::Changed);
        page.press(x, y);
        page.cancel();
        assert_eq!(page.release(x, y), Reaction::Changed);
        assert_eq!(page.config, Config::default());
    }

    #[test]
    fn pages_change_and_the_window_closes() {
        let mut page = page_of(Tab::General, 320.0);
        page.wheel(-3.0);
        for tab in Tab::ALL {
            click(&mut page, Control::Tab(tab));
            assert_eq!(page.tab, tab);
            assert_eq!(page.scroll.target(), 0.0);
            assert!(!page.layout.rows.is_empty());
        }
        assert_eq!(click(&mut page, Control::Close), Reaction::Close);
        assert_eq!(page.key(press(VK_ESCAPE)), Reaction::Close);
        let alt_f4 = KeyPress {
            alt: true,
            ..press(VK_F4)
        };
        assert_eq!(page.key(alt_f4), Reaction::Close);
    }

    #[test]
    fn reset_to_defaults_requires_two_clicks_and_preserves_safety() {
        let mut page = page_of(Tab::General, SIZE.1);
        let (x, y) = center(&page, Control::Reset);
        // Already at default: disabled and skipped by Tab.
        assert_eq!(page.hit_test(x, y), None);
        assert!(!page.stops().contains(&Control::Reset));

        // Change several settings across tabs; Reset becomes available.
        page.config.scale = 1.15;
        page.config.glass_opacity = 0.25;
        page.config.glass_tint_rgb = 0x1A2A4A;
        page.config.launcher_hotkey = "Alt+F9".into();
        page.hotkeys = Hotkeys::of(&page.config);
        assert_eq!(page.hit_test(x, y), Some(Control::Reset));
        assert!(page.stops().contains(&Control::Reset));

        // First click arms only, changing nothing yet.
        assert_eq!(click(&mut page, Control::Reset), Reaction::Changed);
        assert!(page.reset_armed);
        assert_ne!(page.config, Config::default());

        // Escape disarms without closing or resetting.
        assert_eq!(page.key(press(VK_ESCAPE)), Reaction::Changed);
        assert!(!page.reset_armed);
        assert_ne!(page.config, Config::default());

        // Clicking elsewhere, switching tabs, or deactivating disarms safely.
        assert_eq!(click(&mut page, Control::Reset), Reaction::Changed);
        assert!(page.reset_armed);
        page.show_tab(Tab::Dock);
        assert!(!page.reset_armed);
        page.show_tab(Tab::General);
        assert_eq!(click(&mut page, Control::Reset), Reaction::Changed);
        page.deactivated();
        assert!(!page.reset_armed);

        // Two clicks restore Config::default() and disarm + disable Reset again.
        assert_eq!(click(&mut page, Control::Reset), Reaction::Changed);
        assert!(page.reset_armed);
        assert_eq!(click(&mut page, Control::Reset), Reaction::Applied);
        assert!(!page.reset_armed);
        assert_eq!(page.config, Config::default());
        assert_eq!(page.hit_test(x, y), None);
        assert!(!page.stops().contains(&Control::Reset));
    }

    #[test]
    fn what_has_no_effect_is_disabled() {
        let mut page = page_of(Tab::Dock, SIZE.1);
        let peak = Control::Slider(Slider::Peak);
        let (x, y) = center(&page, peak);
        assert_eq!(page.hit_test(x, y), Some(peak));
        click(&mut page, Control::Switch(Switch::Magnification));
        assert_eq!(page.hit_test(x, y), None);
        assert!(!page.stops().contains(&peak));
        assert_eq!(page.press(x, y), Reaction::Changed);
        assert_eq!(page.config.magnification_scale, 1.32);
    }

    #[test]
    fn tab_reaches_everything_once() {
        for tab in Tab::ALL {
            for height in [SIZE.1, 300.0] {
                let mut page = page_of(tab, height);
                let stops = page.stops();
                assert_eq!(stops.first(), Some(&Control::Tab(Tab::General)));
                assert_eq!(stops.last(), Some(&Control::Close));
                let mut seen = vec![page.focus];
                for _ in 1..stops.len() {
                    page.key(press(VK_TAB));
                    settle(&mut page);
                    assert!(page.shows_focus);
                    seen.push(page.focus);
                    // It can be seen.
                    let area = page.focus_area().unwrap();
                    let (x, y) = (area.center_x(), area.center_y());
                    let window = RectF::new(0.0, 0.0, SIZE.0, height);
                    assert!(window.contains(x, y), "{:?} in {tab:?}", page.focus);
                }
                assert_eq!(seen, stops);
                page.key(press(VK_TAB));
                assert_eq!(page.focus, stops[0], "around the end");
                let back = KeyPress {
                    shift: true,
                    ..press(VK_TAB)
                };
                page.key(back);
                assert_eq!(page.focus, Control::Close);
            }
        }
    }

    #[test]
    fn the_keys_use_what_has_the_focus() {
        let mut page = page_of(Tab::General, SIZE.1);
        page.key(press(VK_DOWN));
        assert_eq!(page.tab, Tab::Dock);
        page.key(press(VK_UP));
        page.key(press(VK_UP));
        assert_eq!(page.tab, Tab::General, "the first one stays");
        page.key(press(VK_DOWN));

        page.focus = Control::Option(Pick::Visibility, 0);
        assert_eq!(page.key(press(VK_RIGHT)), Reaction::Applied);
        assert_eq!(Pick::Visibility.get(&page.config), 1);
        assert_eq!(page.key(press(VK_LEFT)), Reaction::Applied);
        assert_eq!(page.key(press(VK_LEFT)), Reaction::Changed);
        assert_eq!(Pick::Visibility.get(&page.config), 0);

        page.focus = Control::Slider(Slider::Scale);
        assert_eq!(page.key(press(VK_RIGHT)), Reaction::Applied);
        assert_eq!(Slider::Scale.text(&page.config), "89%");
        page.key(press(VK_NEXT));
        assert_eq!(Slider::Scale.text(&page.config), "79%");
        page.key(press(VK_PRIOR));
        assert_eq!(Slider::Scale.text(&page.config), "89%");
        page.key(press(VK_HOME));
        assert_eq!(Slider::Scale.text(&page.config), "70%");
        assert_eq!(page.key(press(VK_LEFT)), Reaction::Changed);
        page.key(press(VK_END));
        assert_eq!(Slider::Scale.text(&page.config), "140%");

        page.focus = Control::Switch(Switch::Magnification);
        assert_eq!(page.key(press(VK_SPACE)), Reaction::Applied);
        assert!(!page.config.magnification_enabled);
        assert_eq!(page.key(press(VK_RETURN)), Reaction::Applied);
        assert!(page.config.magnification_enabled);

        page.show_tab(Tab::Appearance);
        page.focus = Control::Preset(0);
        assert_eq!(page.key(press(VK_RIGHT)), Reaction::Applied);
        assert_eq!(Preset::of(&page.config), Some(1));
        page.focus = Control::Swatch(0);
        assert_eq!(page.key(press(VK_LEFT)), Reaction::Applied);
        let before_last = SWATCHES.len() - 2; // The preset is the last one, Frost.
        assert_eq!(page.config.glass_tint_rgb, SWATCHES[before_last].1);
        let next = KeyPress {
            ctrl: true,
            ..press(VK_TAB)
        };
        page.key(next);
        assert_eq!(page.tab, Tab::ControlCenter);
    }

    #[test]
    fn a_hotkey_is_recorded() {
        let alt = |key| KeyPress {
            alt: true,
            ..press(key)
        };
        let mut page = page_of(Tab::Launcher, SIZE.1);
        let record = Control::Record(Shortcut::Project);
        assert_eq!(page.recording(), None);
        click(&mut page, record);
        assert_eq!(page.recording(), Some(Shortcut::Project));
        // Alt goes down first, and a letter alone is no hotkey.
        assert_eq!(page.key(alt(VK_MENU)), Reaction::Nothing);
        assert_eq!(page.key(press(VK_F9)), Reaction::Nothing);
        assert_eq!(page.typed('x'), Reaction::Nothing);
        assert_eq!(page.key(alt(VK_F9)), Reaction::Applied);
        assert_eq!(page.config.project_hotkey, "Alt+F9");
        assert_eq!(page.recording(), None);

        // It gets the focus of the keys as well, and ends without a change.
        page.focus = record;
        page.key(press(VK_RETURN));
        assert_eq!(page.recording(), Some(Shortcut::Project));
        assert_eq!(page.key(press(VK_ESCAPE)), Reaction::Changed);
        assert_eq!(page.recording(), None);
        for end in [
            |page: &mut Page| page.deactivated(),
            |page: &mut Page| click(page, Control::Record(Shortcut::Launcher)),
            |page: &mut Page| page.show_tab(Tab::General),
        ] {
            page.show_tab(Tab::Launcher);
            click(&mut page, record);
            end(&mut page);
            assert_ne!(page.recording(), Some(Shortcut::Project));
        }
        assert_eq!(page.config.project_hotkey, "Alt+F9");

        // A hotkey that is off has nothing to record, until it is on again.
        page.show_tab(Tab::Launcher);
        click(&mut page, Control::HotkeySwitch(Shortcut::Project));
        assert_eq!(page.config.project_hotkey, "");
        click(&mut page, Control::HotkeySwitch(Shortcut::Project));
        assert_eq!(page.config.project_hotkey, "Alt+F9");
    }

    #[test]
    fn a_color_is_typed_or_pasted() {
        let mut page = page_of(Tab::Appearance, SIZE.1);
        assert_eq!(page.typed('a'), Reaction::Nothing, "nothing is typed into");
        click(&mut page, Control::Hex);
        for c in "1a2a4".chars() {
            assert_eq!(page.typed(c), Reaction::Changed);
        }
        assert_eq!(page.typed('x'), Reaction::Nothing);
        assert_eq!(page.typed('a'), Reaction::Applied);
        assert_eq!(page.config.glass_tint_rgb, 0x1A2A4A);
        assert_eq!(page.key(press(VK_BACK)), Reaction::Changed);
        assert_eq!(page.hex_text(), "#1A2A4");
        assert_eq!(
            page.config.glass_tint_rgb, 0x1A2A4A,
            "until there is another"
        );
        // An unfinished color is forgotten.
        assert_eq!(page.key(press(VK_ESCAPE)), Reaction::Changed);
        assert_eq!(page.hex_text(), "#1A2A4A");
        assert_eq!(page.key(press(VK_ESCAPE)), Reaction::Close);

        click(&mut page, Control::Hex);
        assert_eq!(page.paste("#C0FFEE"), Reaction::Applied);
        assert_eq!(page.config.glass_tint_rgb, 0xC0FFEE);
        click(&mut page, Control::Swatch(2));
        assert_eq!(page.hex_text(), format_rgb(SWATCHES[2].1));
        // With the focus of the keys, typing begins at once.
        page.focus = Control::Hex;
        page.shows_focus = true;
        assert_eq!(page.typed('F'), Reaction::Changed);
        assert_eq!(page.hex_text(), "#F");
    }

    /// The tray menu and the file can change the settings as well.
    #[test]
    fn it_follows_changes_from_elsewhere() {
        let mut page = page_of(Tab::Dock, SIZE.1);
        let other = Config {
            scale: 1.2,
            ..Config::default()
        };
        assert!(!page.update(&Config::default(), Status::default()));
        assert!(page.update(&other, Status::default()));
        assert_eq!(page.config, other);
        let hidden = Status {
            taskbar_hidden: true,
            ..Status::default()
        };
        assert!(page.update(&other, hidden));
        let (note, _) = page.note(Row::Switch(Switch::HideTaskbar)).unwrap();
        assert!(note.starts_with("Hidden"), "{note}");
        let taken = Status {
            problems: [None, Some(Problem::Taken), None, None, None],
            ..Status::default()
        };
        page.update(&other, taken);
        let (note, is_warning) = page.note(Row::Hotkey(Shortcut::ALL[1])).unwrap();
        assert!(is_warning && note.contains("Another app"), "{note}");
        // The other app may be the dock itself.
        let double = Config {
            power_menu_hotkey: "Ctrl+Alt+K".into(),
            launcher_hotkey: "alt + ctrl + k".into(),
            ..Config::default()
        };
        page.update(&double, taken);
        let (note, is_warning) = page.note(Row::Hotkey(Shortcut::ALL[1])).unwrap();
        assert!(is_warning && note.contains("Two hotkeys"), "{note}");
    }

    #[test]
    fn it_opens_between_nusa_and_the_dock() {
        for (dpi, height) in [
            (96, 1200),
            (120, 1200),
            (144, 1200),
            (96, 1080),
            (144, 1080),
            (96, 900),
        ] {
            let bounds = RectPx::new(-1920, 0, 0, height);
            let monitor = MonitorInfo {
                bounds,
                work: bounds,
                dpi,
            };
            let scale = monitor.dpi_scale();
            let dock_top = height as f32 / scale - 68.0;
            let place = first_place(&monitor, dock_top);
            let (top, bottom) = (place.top as f32 / scale, place.bottom as f32 / scale);
            assert!(top >= NUSA_ZONE_HEIGHT - 0.01, "{height} at {dpi}: {top}");
            let room = dock_top - theme::POPOVER_GAP - NUSA_ZONE_HEIGHT;
            if room >= MIN_HEIGHT {
                assert!(bottom <= dock_top - theme::POPOVER_GAP + 0.01);
                let wanted = room.min(SIZE.1);
                assert!((bottom - top - wanted).abs() < 1.1);
            }
            assert!((place.width() as f32 - SIZE.0 * scale).abs() < 1.1);
            assert!((place.left + place.right + 1920).abs() <= 1, "centered");
        }
    }

    /// Nothing in the window is cut off with an ellipsis.
    #[test]
    fn all_text_has_enough_room() {
        let _live = live_test_lock();
        let _ole = OleGuard::new().unwrap();
        let mut renderer = Renderer::new().unwrap();
        let mut check = |text: &str, style, room: f32| {
            let width = renderer.measure(text, style);
            assert!(width <= room, "{text}: {width} of {room}");
        };
        for tab in Tab::ALL {
            let page = page_of(tab, SIZE.1);
            let area = page.area(Control::Tab(tab)).unwrap();
            check(tab.title(), TextStyle::Label, tab_label(&area).w);
            check(tab.title(), TextStyle::Title, page.layout.title.w);
            check(tab.subtitle(), TextStyle::Caption, page.layout.subtitle.w);
            for (row, area) in &page.layout.rows {
                if *row == Row::Presets {
                    continue; // They have only names. See below.
                }
                let (title, note) = page.text_areas(*row, area);
                check(title_of(*row), TextStyle::Label, title.w);
                if let Row::Pick(pick) = row {
                    for label in pick.labels() {
                        check(label, TextStyle::Label, SEGMENT_WIDTH - 8.0);
                    }
                }
                let mut notes = vec![page.note(*row)];
                if let Row::Pick(pick) = row {
                    for index in 0..pick.labels().len() {
                        let mut page = page_of(tab, SIZE.1);
                        pick.set(&mut page.config, index);
                        notes.push(page.note(*row));
                    }
                }
                if let Row::Hotkey(_) = row {
                    let mut page = page_of(tab, SIZE.1);
                    page.status.problems = [Some(Problem::Taken); Shortcut::ALL.len()];
                    notes.push(page.note(*row));
                    page.status.problems = [Some(Problem::NotAHotkey); Shortcut::ALL.len()];
                    notes.push(page.note(*row));
                }
                for (text, is_warning) in notes.into_iter().flatten() {
                    let mark = if is_warning { 12.0 } else { 0.0 };
                    for (index, line) in text.lines().enumerate() {
                        check(line, TextStyle::Caption, note.w - mark);
                        assert!(line.ends_with('.'), "{line}");
                        let bottom = note.bottom() + index as f32 * NOTE_LINE;
                        assert!(bottom + 10.0 <= area.bottom() || is_warning, "{line}");
                    }
                }
            }
        }
        check(OPEN_FOLDER, TextStyle::Label, BUTTON_WIDTH - 16.0);
        check(RESET_DEFAULTS, TextStyle::Label, BUTTON_WIDTH - 16.0);
        check(CONFIRM_RESET, TextStyle::Label, BUTTON_WIDTH - 16.0);
        let mut armed = page_of(Tab::General, SIZE.1);
        armed.config.scale = 1.1;
        armed.reset_armed = true;
        let area = armed.layout.row(Row::Reset).unwrap();
        let (_, note_area) = armed.text_areas(Row::Reset, &area);
        let (text, is_warning) = armed.note(Row::Reset).unwrap();
        assert!(is_warning && text.ends_with('.'));
        check(text, TextStyle::Caption, note_area.w - 12.0);
        for preset in &PRESETS {
            let tile = page_of(Tab::Appearance, SIZE.1);
            let tile = tile.area(Control::Preset(0)).unwrap();
            check(preset.name, TextStyle::Caption, tile.w - 8.0);
        }
    }

    /// The pixels of a page, without the glass below it.
    fn painted(
        renderer: &mut Renderer,
        surface: &mut GlassSurface,
        page: &Page,
        dpi: u32,
    ) -> Frame {
        let px = |dips: f32| (dips * dpi as f32 / 96.0).round() as u32;
        let (width, height) = (px(page.size.0), px(page.size.1));
        renderer
            .resize_surface(surface, width, height, dpi)
            .unwrap();
        let (tint, ink) = GlassStyle::of(&page.config).dialog();
        let base = Glass {
            rect: RectF::new(0.0, 0.0, page.size.0, page.size.1),
            radius: theme::WINDOW_RADIUS,
            tint,
            rim: Rim::Control,
        };
        renderer.pixels(surface, ink, |canvas| page.draw(canvas, &base))
    }

    /// Blue says that something is on, or has the focus of the keys. It never
    /// decorates what rests.
    #[test]
    fn blue_only_shows_a_state() {
        let _live = live_test_lock();
        let _ole = OleGuard::new().unwrap();
        let mut renderer = Renderer::new().unwrap();
        let window = OverlayWindow::new(Surface::Settings, Rc::default()).unwrap();
        let mut surface = renderer.create_surface(window.hwnd()).unwrap();
        // What is blue, except for toggles that are on, sliders, and `also`.
        let mut blue = |page: &Page, dpi: u32, also: Option<Control>| {
            let scale = dpi as f32 / 96.0;
            let parts = page.layout.controls.iter();
            let parts = parts.filter(|part| {
                let control = part.control;
                matches!(
                    control,
                    Control::Switch(_) | Control::HotkeySwitch(_) | Control::Slider(_)
                ) || Some(control) == also
            });
            let allowed: Vec<_> = parts
                .map(|part| part.area.inset(-1.0, -1.0).to_px(scale))
                .collect();
            let frame = painted(&mut renderer, &mut surface, page, dpi);
            let mut places = frame.places(|[b, _, r, _]| b.saturating_sub(*r) > 70);
            let all = places.len();
            places.retain(|(x, y)| !allowed.iter().any(|area| area.contains(*x, *y)));
            (all, places)
        };
        // The first two presets are smoked glass and frosted glass.
        for preset in &PRESETS[..2] {
            for dpi in [96, 120, 144] {
                for tab in Tab::ALL {
                    let mut page = page_of(tab, SIZE.1);
                    preset.apply(&mut page.config);
                    let (all, elsewhere) = blue(&page, dpi, None);
                    // Everything on the first page is off by default.
                    assert_eq!(all > 100, tab != Tab::General, "{tab:?}: {all}");
                    assert_eq!(elsewhere, [], "{tab:?} at {dpi}");
                }
            }
            let mut page = page_of(Tab::Appearance, SIZE.1);
            preset.apply(&mut page.config);
            for focus in [Control::Preset(0), Control::Swatch(0), Control::Hex] {
                page.focus = focus;
                page.shows_focus = true;
                let (_, ring) = blue(&page, 96, None);
                assert!(ring.len() > 60, "{focus:?} has a ring");
                page.shows_focus = false;
                assert_eq!(blue(&page, 96, None).1, []);
            }
            // Only the caret, or what is selected.
            click(&mut page, Control::Hex);
            assert_ne!(blue(&page, 96, None).1, []);
            assert_eq!(blue(&page, 96, Some(Control::Hex)).1, []);
            page.typed('A');
            let (_, caret) = blue(&page, 96, None);
            assert!((10..60).contains(&caret.len()), "{}", caret.len());
            let mut page = page_of(Tab::Launcher, SIZE.1);
            preset.apply(&mut page.config);
            click(&mut page, Control::Record(Shortcut::Launcher));
            assert_eq!(blue(&page, 96, None).1, []);
        }
    }

    /// The ring around the first control of a page is not cut off, also not where
    /// the page is lower than its content.
    #[test]
    fn the_focus_ring_is_whole() {
        let _live = live_test_lock();
        let _ole = OleGuard::new().unwrap();
        let mut renderer = Renderer::new().unwrap();
        let window = OverlayWindow::new(Surface::Settings, Rc::default()).unwrap();
        let mut surface = renderer.create_surface(window.hwnd()).unwrap();
        for (dpi, height) in [(96, SIZE.1), (120, SIZE.1), (144, 489.0)] {
            let scale = dpi as f32 / 96.0;
            for tab in Tab::ALL {
                let mut page = page_of(tab, height);
                for _ in 0..page.stops().len() {
                    page.key(press(VK_TAB));
                    settle(&mut page);
                    let with = painted(&mut renderer, &mut surface, &page, dpi);
                    page.shows_focus = false;
                    let without = painted(&mut renderer, &mut surface, &page, dpi);
                    page.shows_focus = true;
                    // From the middle of each side to the outside, there is one ring.
                    let area = page.focus_area().unwrap();
                    let (x, y) = (area.center_x(), area.center_y());
                    let far = 20.0;
                    for (dx, dy) in [(0.0, -1.0), (0.0, 1.0), (-1.0, 0.0), (1.0, 0.0)] {
                        let edge = (x + dx * area.w / 2.0, y + dy * area.h / 2.0);
                        let is_new = |step: f32| {
                            let at = |frame: &Frame| {
                                let (x, y) = (edge.0 + dx * step, edge.1 + dy * step);
                                let (width, height) = (page.size.0, page.size.1);
                                let inside = x > 0.0 && y > 0.0 && x < width && y < height;
                                inside.then(|| frame.at(x * scale, y * scale))
                            };
                            at(&with) != at(&without)
                        };
                        let steps = (0..(far * 4.0) as i32).map(|step| step as f32 / 4.0);
                        let ring = steps.filter(|step| is_new(*step)).count();
                        let (focus, side) = (page.focus, (dx, dy));
                        assert!(ring >= 7, "{focus:?} in {tab:?} at {dpi}, {side:?}: {ring}");
                    }
                }
            }
        }
    }

    /// What is chosen carries its mark inside of itself.
    #[test]
    fn the_chosen_preset_and_swatch_are_marked() {
        let _live = live_test_lock();
        let _ole = OleGuard::new().unwrap();
        let mut renderer = Renderer::new().unwrap();
        let window = OverlayWindow::new(Surface::Settings, Rc::default()).unwrap();
        let mut surface = renderer.create_surface(window.hwnd()).unwrap();
        let mut page = page_of(Tab::Appearance, SIZE.1);
        let mut frames = Vec::new();
        for (index, (_, rgb)) in SWATCHES.iter().enumerate() {
            page.config.glass_tint_rgb = *rgb;
            assert_eq!(
                page.chosen(Control::Swatch(0)),
                Some(Control::Swatch(index))
            );
            // The same glass every time, so that only the marks are different.
            let base = Glass {
                rect: RectF::new(0.0, 0.0, SIZE.0, SIZE.1),
                radius: theme::WINDOW_RADIUS,
                tint: WHITE,
                rim: Rim::Control,
            };
            let (width, height) = (SIZE.0 as u32, SIZE.1 as u32);
            renderer
                .resize_surface(&mut surface, width, height, 96)
                .unwrap();
            let (_, ink) = GlassStyle::of(&Config::default()).dialog();
            frames.push(renderer.pixels(&surface, ink, |canvas| page.draw(canvas, &base)));
        }
        let differs = |a: &Frame, b: &Frame, area: &RectF| {
            let area = area.to_px(1.0);
            let mut count = 0;
            for y in area.top..area.bottom {
                for x in area.left..area.right {
                    let at = |frame: &Frame| frame.at(x as f32, y as f32);
                    count += usize::from(at(a) != at(b));
                }
            }
            count
        };
        for index in 0..SWATCHES.len() {
            let area = page.area(Control::Swatch(index)).unwrap();
            let other = &frames[(index + 1) % frames.len()];
            let inside = differs(&frames[index], other, &area);
            assert!(inside > 30, "{index}: {inside} pixels");
            let around = differs(&frames[index], other, &area.inset(-4.0, -4.0));
            assert_eq!(around, inside, "nothing beside it");
        }
        // The first preset is chosen with the first tint only.
        let tile = page.area(Control::Preset(0)).unwrap();
        let badge = preset_badge(&preset_picture(&tile));
        assert!(contains(&preset_picture(&tile), &badge));
        assert!(differs(&frames[0], &frames[1], &badge) > 60, "a check mark");
        let next = page.area(Control::Preset(1)).unwrap();
        assert_eq!(differs(&frames[0], &frames[1], &next), 0);
    }

    #[test]
    fn an_open_window_leaves_nothing_behind() {
        let _live = live_test_lock();
        let _ole = OleGuard::new().unwrap();
        let mut renderer = Renderer::new().unwrap();
        let queue = Rc::new(EventQueue::default());
        let monitor = primary_monitor();
        let island = IslandContent {
            controls: [Symbol::Wifi(3), Symbol::Volume(2), Symbol::Sliders],
            power: Power::default(),
            shows_percent: false,
            clock: DockClock {
                time: "10:24".into(),
                date: Some("Fri, Jul 24".into()),
                ..DockClock::default()
            },
        };
        let sample = Sample {
            items: &[],
            island: &island,
        };
        let count = || unsafe {
            let gui = |kind| GetGuiResources(GetCurrentProcess(), kind);
            (gui(GR_GDIOBJECTS), gui(GR_USEROBJECTS))
        };
        let mut open_and_close = |tab: Tab| {
            let config = Config::default();
            let mut window =
                SettingsWindow::open(&renderer, queue.clone(), &monitor, 1000.0, tab, &config)
                    .unwrap();
            let hwnd = window.hwnd();
            window.render(&mut renderer, &sample).unwrap();
            assert!(unsafe { IsWindow(Some(hwnd)) }.as_bool());
            let place = window_rect(hwnd).unwrap();
            assert!(place.width() > 700 && place.height() >= 300, "{place:?}");
            drop(window);
            assert!(!unsafe { IsWindow(Some(hwnd)) }.as_bool());
        };
        // The first ones load what stays.
        open_and_close(Tab::ALL[0]);
        open_and_close(Tab::ALL[1]);
        // Threads of other tests have handles as well, and some come or go meanwhile. What
        // is left behind here is there every time.
        let leaves_nothing = |_| {
            let before = count();
            Tab::ALL.into_iter().for_each(&mut open_and_close);
            let after = count();
            after.0 <= before.0 && after.1 <= before.1
        };
        assert!((0..3).any(leaves_nothing), "a handle is left each time");
    }
}
