//! The Control Center: small glass cards above the dock.
//!
//! Between the cards, the desktop stays visible as it is. Each card has its own
//! pane of glass, and all of them share one window, one swap chain and one shadow.
//! Nothing of that exists while the Control Center is closed.
//!
//! What needs more room, such as the list of networks, has a page that takes the place
//! of the cards.

mod battery;
mod bluetooth;
mod page;
mod prompt;
mod sound;
mod wifi;

use std::rc::Rc;

use windows::core::Result;
use windows_numerics::{Matrix3x2, Vector2};

use crate::core::animation::Spring1D;
use crate::core::control_state::{slider_value, Brightness, Change, Radio, SystemStatus, Volume};
use crate::core::events::{KeyPress, Surface};
use crate::core::geometry::RectF;
use crate::core::mixer_state::{MixerChange, Sounds};
use crate::core::password::{wipe, Password};
use crate::core::power_state::{PowerMode, PowerState};
use crate::platform::bluetooth_devices;
use crate::platform::clipboard;
use crate::platform::media::{Media, Track};
use crate::platform::wifi_scan::{self, Nearby, Ssid};
use crate::platform::window::EventQueue;
use crate::ui::compositor::{Glass, Renderer, Rim, TextAlign, TextStyle};
use crate::ui::icons_vec::Symbol;
use crate::ui::painter::{faded, Painter};
use crate::ui::popover::{Placement, PopoverWindow};
use crate::ui::theme;

use page::{List, Pointer, Rows, FOOT, HEAD, INSET};
use prompt::Prompt;

/// The key of the artwork in the icon cache. No app has a key like this.
pub const ARTWORK_KEY: &str = "\0artwork";

/// What the Control Center shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ControlView {
    /// All cards.
    #[default]
    Main,
    /// The networks nearby.
    WiFi,
    /// The paired devices.
    Bluetooth,
    /// The outputs, and the volume of each app.
    Sound,
    /// The battery, the memory and the power mode.
    Battery,
}

impl ControlView {
    fn title(self) -> &'static str {
        match self {
            Self::Main => "",
            Self::WiFi => "Wi-Fi",
            Self::Bluetooth => "Bluetooth",
            Self::Sound => "Sound",
            Self::Battery => "Battery & Power",
        }
    }

    /// The switch in the head, if the page is about a radio.
    fn switch(self) -> Option<Control> {
        match self {
            Self::Main | Self::Sound | Self::Battery => None,
            Self::WiFi => Some(Control::Wifi),
            Self::Bluetooth => Some(Control::Bluetooth),
        }
    }

    /// The button that leads to the settings of Windows.
    fn foot(self) -> (&'static str, Option<Control>) {
        match self {
            Self::Main => ("", None),
            Self::WiFi => ("More Wi-Fi settings", Some(Control::WifiSettings)),
            Self::Bluetooth => ("More Bluetooth settings", Some(Control::BluetoothSettings)),
            Self::Sound => ("More sound settings", Some(Control::SoundSettings)),
            Self::Battery => {
                let label = "More power & battery settings";
                (label, Some(Control::PowerSettings))
            }
        }
    }
}

/// Something in the Control Center that reacts to the pointer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Control {
    Screenshot,
    /// Opens the choices for a second display.
    Project,
    Settings,
    Wifi,
    /// Turns to the page with the networks.
    Networks,
    Bluetooth,
    /// Turns to the page with the paired devices.
    BluetoothDevices,
    /// Keeps the display on.
    KeepAwake,
    /// Lets Windows save energy.
    EnergySaver,
    Lock,
    Sleep,
    /// Turns to the page about the battery.
    Battery,
    Previous,
    PlayPause,
    Next,
    Brightness,
    Mute,
    Volume,
    /// Turns to the page with the outputs and the apps.
    Sounds,
    /// From a page back to the cards.
    Back,
    /// Looks for networks once more, or for devices.
    Rescan,
    /// Connects to it, or asks for its password.
    Network(Ssid),
    /// The field for the password of a network.
    Password,
    /// Shows letters instead of dots, or the other way round.
    ShowPassword,
    /// Connects with the password that was typed.
    Join,
    /// Does not ask for the password any more.
    CancelPassword,
    /// Leaves the network, or gives up the attempt to connect to it.
    Disconnect,
    /// The settings of Windows for the access to the location.
    LocationSettings,
    /// The settings of Windows for Wi-Fi.
    WifiSettings,
    /// Connects or disconnects a Bluetooth device.
    Device(u32),
    /// The settings of Windows for Bluetooth.
    BluetoothSettings,
    /// Plays everything there.
    Output(u32),
    AppMute(u32),
    AppVolume(u32),
    /// The settings of Windows for sound.
    SoundSettings,
    /// What Windows prefers.
    Mode(PowerMode),
    /// The settings of Windows for power and battery.
    PowerSettings,
}

impl Control {
    /// What a click changes, if this is a switch for something that exists.
    pub fn change(self, status: &SystemStatus) -> Option<Change> {
        let turned = |radio: Radio| (radio != Radio::Missing).then_some(radio == Radio::Off);
        match self {
            Self::Wifi => turned(status.wifi).map(Change::Wifi),
            Self::Bluetooth => turned(status.bluetooth).map(Change::Bluetooth),
            Self::Mute => status.volume.map(|volume| Change::Muted(!volume.muted)),
            _ => None,
        }
    }

    fn is_slider(self) -> bool {
        matches!(self, Self::Volume | Self::Brightness | Self::AppVolume(_))
    }

    /// The radio that this switches.
    fn radio(self, status: &SystemStatus) -> Radio {
        match self {
            Self::Wifi => status.wifi,
            Self::Bluetooth => status.bluetooth,
            _ => Radio::Missing,
        }
    }
}

/// What the user asks for with the pointer.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Command {
    Click(Control),
    Change(Change),
    /// Something about an app or an output.
    Mix(MixerChange),
}

/// Everything that the cards show.
#[derive(Debug, Clone, Copy)]
pub struct Content<'a> {
    pub status: &'a SystemStatus,
    pub power: &'a PowerState,
    /// `None` if the settings do not want a media card.
    pub media: Option<&'a Media>,
    pub keep_awake: bool,
    /// What the page with the networks shows.
    pub networks: &'a wifi_scan::Report,
    /// What the page with the paired devices shows.
    pub devices: &'a bluetooth_devices::Report,
    /// What the page with the outputs and the apps shows.
    pub sounds: &'a Sounds,
}

/// The symbols of the Mini Control Island. What does not exist is dimmed, like
/// everything until Windows has answered.
pub fn island_symbols(status: &SystemStatus) -> [Symbol; 3] {
    [wifi_symbol(status), volume_symbol(status), Symbol::Sliders]
}

fn wifi_symbol(status: &SystemStatus) -> Symbol {
    match (status.wifi, &status.network) {
        (Radio::On, Some(network)) => Symbol::Wifi(network.signal),
        (Radio::Off, _) => Symbol::WifiOff,
        _ => Symbol::Wifi(0),
    }
}

fn volume_symbol(status: &SystemStatus) -> Symbol {
    match status.volume {
        Some(Volume { level, muted }) => loudness(level, muted),
        None => Symbol::Volume(0),
    }
}

pub(super) fn loudness(level: f32, is_muted: bool) -> Symbol {
    if is_muted {
        return Symbol::VolumeMuted;
    }
    Symbol::Volume((level * 3.0).ceil().clamp(0.0, 3.0) as u8)
}

fn wifi_detail(status: &SystemStatus) -> &str {
    match (status.wifi, &status.network) {
        (Radio::On, Some(network)) if network.name.is_empty() => "Connected",
        (Radio::On, Some(network)) => &network.name,
        (Radio::On, None) => "Not connected",
        (Radio::Off, _) => "Off",
        (Radio::Missing, _) => "Not available",
    }
}

fn bluetooth_detail(radio: Radio) -> &'static str {
    match radio {
        Radio::On => "On",
        Radio::Off => "Off",
        Radio::Missing => "Not available",
    }
}

// ----- layout -------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Card {
    Screenshot,
    Project,
    Settings,
    Wifi,
    Bluetooth,
    KeepAwake,
    EnergySaver,
    Lock,
    Sleep,
    Media,
    Brightness,
    Volume,
    Battery,
    /// The three cards of a page.
    Head,
    List,
    Foot,
}

/// The rows from top to bottom, with their heights. The cards of a row share its
/// width equally.
const ROWS: [(f32, &[Card]); 7] = [
    (36.0, &[Card::Screenshot, Card::Project]),
    (56.0, &[Card::Wifi, Card::Bluetooth]),
    (
        52.0,
        &[Card::KeepAwake, Card::EnergySaver, Card::Lock, Card::Sleep],
    ),
    (72.0, &[Card::Media]),
    (44.0, &[Card::Brightness]),
    (44.0, &[Card::Volume]),
    (36.0, &[Card::Battery, Card::Settings]),
];

/// The cards that not every PC or user has.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
struct Modules {
    media: bool,
    brightness: bool,
    battery: bool,
}

impl Modules {
    fn of(content: &Content) -> Self {
        Self {
            media: content.media.is_some(),
            brightness: content.status.brightness != Brightness::Unsupported,
            battery: content.power.battery().is_some(),
        }
    }

    fn include(self, card: Card) -> bool {
        match card {
            Card::Media => self.media,
            Card::Brightness => self.brightness,
            // Windows saves energy only on battery.
            Card::Battery | Card::EnergySaver => self.battery,
            _ => true,
        }
    }
}

/// Where everything is, in window DIPs. The edges of the cards are on whole pixels.
#[derive(Debug, Default)]
struct Layout {
    view: ControlView,
    modules: Modules,
    /// The scale of the dock, or less where the monitor is too low for that.
    scale: f32,
    width: f32,
    height: f32,
    cards: Vec<(Card, RectF)>,
    parts: Vec<(Control, RectF)>,
    /// The rows of a page.
    list: Option<List>,
}

impl Layout {
    fn new(modules: Modules, place: &Placement) -> Self {
        const GAP: f32 = theme::CONTROL_CARD_GAP;
        const WIDTH: f32 = theme::CONTROL_CENTER_WIDTH;
        let rows: Vec<(f32, Vec<Card>)> = ROWS
            .iter()
            .map(|(height, cards)| {
                let cards = cards.iter().copied();
                (
                    *height,
                    cards.filter(|card| modules.include(*card)).collect(),
                )
            })
            .filter(|(_, cards): &(f32, Vec<Card>)| !cards.is_empty())
            .collect();
        let height = rows.iter().map(|(height, _)| height + GAP).sum::<f32>() - GAP;
        let scale = place.fit(WIDTH, height);

        let mut layout = Self {
            modules,
            scale,
            ..Self::default()
        };
        let mut y = 0.0;
        for (height, cards) in &rows {
            let count = cards.len() as f32;
            let width = (WIDTH - GAP * (count - 1.0)) / count;
            for (column, card) in cards.iter().enumerate() {
                let x = column as f32 * (width + GAP);
                let rect = RectF::new(x * scale, y * scale, width * scale, height * scale);
                let rect = rect.rounded(place.monitor.dpi_scale());
                layout.cards.push((*card, rect));
                layout.add_parts(*card, &rect);
                layout.width = layout.width.max(rect.right());
                layout.height = layout.height.max(rect.bottom());
            }
            y += height + GAP;
        }
        layout
    }

    /// A page in the place of these cards.
    fn turned_to(mut self, view: ControlView, dpi_scale: f32) -> Self {
        let (s, bottom) = (self.scale, self.height);
        let gap = theme::CONTROL_CARD_GAP * s;
        let card = |top: f32, bottom: f32| {
            RectF::new(0.0, top, self.width, bottom - top).rounded(dpi_scale)
        };
        let head = card(0.0, HEAD * s);
        let foot = card(bottom - FOOT * s, bottom);
        let list = card(HEAD * s + gap, bottom - FOOT * s - gap);
        self.view = view;
        self.cards = vec![(Card::Head, head), (Card::List, list), (Card::Foot, foot)];
        self.list = Some(List::new(list.inset(INSET * s, INSET * s), s));
        let parts = page::head(&head, s);
        self.parts = vec![(Control::Back, parts.back)];
        let (_, settings) = view.foot();
        self.parts.extend(settings.map(|control| (control, foot)));
        if let Some(switch) = view.switch() {
            self.parts
                .extend([(Control::Rescan, parts.refresh), (switch, parts.switch)]);
        }
        self
    }

    fn add_parts(&mut self, card: Card, rect: &RectF) {
        let s = self.scale;
        let mut add = |control, area| self.parts.push((control, area));
        match card {
            Card::Screenshot => add(Control::Screenshot, *rect),
            Card::Project => add(Control::Project, *rect),
            Card::Settings => add(Control::Settings, *rect),
            Card::Wifi | Card::Bluetooth => {
                let (switch, more) = if card == Card::Wifi {
                    (Control::Wifi, Control::Networks)
                } else {
                    (Control::Bluetooth, Control::BluetoothDevices)
                };
                let more_width = toggle(rect, s).more.w;
                add(
                    switch,
                    RectF::new(rect.x, rect.y, rect.w - more_width, rect.h),
                );
                add(more, toggle(rect, s).more);
            }
            Card::KeepAwake => add(Control::KeepAwake, *rect),
            Card::EnergySaver => add(Control::EnergySaver, *rect),
            Card::Battery => add(Control::Battery, *rect),
            Card::Lock => add(Control::Lock, *rect),
            Card::Sleep => add(Control::Sleep, *rect),
            Card::Media => {
                let buttons = [Control::Previous, Control::PlayPause, Control::Next];
                for (control, area) in buttons.into_iter().zip(player(rect, s).buttons) {
                    add(control, area);
                }
            }
            Card::Brightness => add(Control::Brightness, slider(rect, s).area),
            Card::Volume => {
                add(Control::Mute, RectF::new(rect.x, rect.y, rect.h, rect.h));
                add(Control::Volume, slider(rect, s).area);
                add(Control::Sounds, slider(rect, s).more);
            }
            Card::Head | Card::List | Card::Foot => {}
        }
    }

    fn hit_test(&self, x: f32, y: f32) -> Option<Control> {
        let mut parts = self.parts.iter();
        let part = parts.find(|(_, area)| area.contains(x, y));
        let in_list = || self.list.as_ref()?.hit_test(x, y);
        part.map(|(control, _)| *control).or_else(in_list)
    }

    /// The track of a slider.
    fn track(&self, control: Control) -> Option<RectF> {
        let mut parts = self.parts.iter();
        let part = parts.find(|(known, _)| *known == control);
        let in_list = || self.list.as_ref()?.area(control);
        let area = part.map(|(_, area)| *area).or_else(in_list)?;
        let is_slider = control.is_slider();
        is_slider.then(|| area.inset(REACH * self.scale, 0.0))
    }

    fn radius(&self, card: Card, rect: &RectF) -> f32 {
        match card {
            Card::Brightness | Card::Volume | Card::Head => rect.h / 2.0,
            _ => (theme::CONTROL_PILL_RADIUS * self.scale).min(rect.h / 2.0),
        }
    }
}

struct SliderParts {
    icon: RectF,
    track: RectF,
    value: RectF,
    /// Where a press moves the knob.
    area: RectF,
    /// The button that opens more, along the right edge. Not every slider has one, but
    /// all of them leave the room, so that they are equally long.
    more: RectF,
}

/// The knob of a slider reaches beyond the ends of its track.
const REACH: f32 = 10.0;

fn slider(card: &RectF, s: f32) -> SliderParts {
    const ICON: f32 = 20.0;
    const TRACK: f32 = 6.0;
    const MORE: f32 = 32.0;
    let (left, middle) = (card.x + 50.0 * s, card.center_y());
    let more = card.right() - MORE * s;
    let right = more - 44.0 * s;
    let icon_x = card.x + 14.0 * s;
    let reach = REACH * s;
    SliderParts {
        icon: RectF::new(icon_x, middle - ICON / 2.0 * s, ICON * s, ICON * s),
        track: RectF::new(left, middle - TRACK / 2.0 * s, right - left, TRACK * s),
        value: RectF::new(more - 38.0 * s, card.y, 36.0 * s, card.h),
        area: RectF::new(left, card.y, right - left, card.h).inset(-reach, 0.0),
        more: RectF::new(more, card.y, MORE * s, card.h),
    }
}

struct ToggleParts {
    badge: RectF,
    title: RectF,
    detail: RectF,
    /// The button that opens more, along the right edge.
    more: RectF,
}

fn toggle(card: &RectF, s: f32) -> ToggleParts {
    let badge = 32.0 * s;
    let more = 32.0 * s;
    let x = card.x + 53.0 * s;
    let width = card.right() - more - x;
    let middle = card.center_y();
    ToggleParts {
        badge: RectF::new(card.x + 12.0 * s, middle - badge / 2.0, badge, badge),
        title: RectF::new(x, middle - 17.0 * s, width, 17.0 * s),
        detail: RectF::new(x, middle + 1.0 * s, width, 15.0 * s),
        more: RectF::new(card.right() - more, card.y, more, card.h),
    }
}

struct PlayerParts {
    artwork: RectF,
    title: RectF,
    subtitle: RectF,
    buttons: [RectF; 3],
}

fn player(card: &RectF, s: f32) -> PlayerParts {
    const SIDE: f32 = 32.0;
    let artwork = 48.0 * s;
    let middle = card.center_y();
    let buttons = card.right() - (10.0 + 3.0 * SIDE) * s;
    let button = |index: usize| {
        let x = buttons + index as f32 * SIDE * s;
        RectF::new(x, middle - SIDE / 2.0 * s, SIDE * s, SIDE * s)
    };
    let x = card.x + 72.0 * s;
    let width = buttons - 8.0 * s - x;
    PlayerParts {
        artwork: RectF::new(card.x + 12.0 * s, middle - artwork / 2.0, artwork, artwork),
        title: RectF::new(x, middle - 17.0 * s, width, 17.0 * s),
        subtitle: RectF::new(x, middle + 1.0 * s, width, 15.0 * s),
        buttons: [button(0), button(1), button(2)],
    }
}

// ----- pointer ------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq)]
struct Press {
    /// `None` on an empty place of a list.
    on: Option<Control>,
    x: f32,
    y: f32,
    /// How far the list was scrolled then.
    scrolled: f32,
    /// The pointer moves the list. That is no click.
    is_pull: bool,
}

/// The cards, and what the pointer does with them.
#[derive(Debug, Default)]
struct Panel {
    layout: Layout,
    /// Where the pointer was seen last, in window DIPs.
    pointer: Option<(f32, f32)>,
    hover: Option<Control>,
    press: Option<Press>,
}

impl Panel {
    /// Finds out what is below the pointer now, also after something has moved there.
    /// Returns whether that looks different.
    fn point(&mut self) -> bool {
        let on = self.pointer.and_then(|(x, y)| self.layout.hit_test(x, y));
        std::mem::replace(&mut self.hover, on) != on
    }

    fn press(&mut self, x: f32, y: f32) -> Option<Command> {
        self.pointer = Some((x, y));
        self.point();
        let list = self.layout.list.as_ref();
        let list = list.filter(|list| list.contains(x, y));
        if self.hover.is_none() && list.is_none() {
            return None;
        }
        self.press = Some(Press {
            on: self.hover,
            x,
            y,
            scrolled: list.map_or(0.0, List::scrolled),
            is_pull: false,
        });
        self.slide()
    }

    /// Returns whether something looks different, and what to do.
    fn moved(&mut self, x: f32, y: f32) -> (bool, Option<Command>) {
        self.pointer = Some((x, y));
        if let Some(press) = &mut self.press {
            if press.on.is_some_and(Control::is_slider) {
                press.x = x;
                return (true, self.slide());
            }
            if self.pull(y) {
                return (true, None);
            }
        }
        (self.point(), None)
    }

    /// Moves a list like paper that the pointer holds.
    fn pull(&mut self, y: f32) -> bool {
        /// A click may slip as far as this.
        const SLACK: f32 = 6.0;
        let (Some(press), Some(list)) = (&mut self.press, &mut self.layout.list) else {
            return false;
        };
        if !list.contains(press.x, press.y) {
            return false;
        }
        if !press.is_pull {
            if (y - press.y).abs() < SLACK * self.layout.scale {
                return false;
            }
            press.y = y;
        }
        press.is_pull = list.pull(press.scrolled, y - press.y);
        if press.is_pull {
            self.hover = None;
        }
        press.is_pull
    }

    fn release(&mut self, x: f32, y: f32) -> Option<Command> {
        let press = self.press.take();
        self.pointer = Some((x, y));
        self.point();
        let on = press.filter(|press| !press.is_pull)?.on?;
        (self.hover == Some(on) && !on.is_slider()).then_some(Command::Click(on))
    }

    /// The pointer went away. Returns whether something looks different.
    fn left(&mut self) -> bool {
        self.pointer = None;
        self.hover.take().is_some()
    }

    fn cancel(&mut self) {
        self.press = None;
    }

    /// The value below a pointer that drags a slider.
    fn slide(&self) -> Option<Command> {
        let press = self.press?;
        let on = press.on?;
        let track = self.layout.track(on)?;
        let value = slider_value(press.x, track.x, track.w);
        Some(match on {
            Control::Brightness => Command::Change(Change::Brightness(value)),
            Control::AppVolume(app) => Command::Mix(MixerChange::Level(app, value)),
            _ => Command::Change(Change::Volume(value)),
        })
    }

    /// Where the knob of a slider is while it is dragged, from 0 to 1. Values are
    /// whole percents, but the knob moves as smoothly as the pointer.
    fn dragged(&self) -> Option<(Control, f32)> {
        let press = self.press?;
        let on = press.on?;
        let track = self.layout.track(on)?;
        Some((on, ((press.x - track.x) / track.w).clamp(0.0, 1.0)))
    }

    /// The control under the pointer, and whether it is held down.
    fn active(&self) -> Option<(Control, bool)> {
        let hover = self.hover?;
        match self.press {
            Some(press) if press.on != Some(hover) => None,
            press => Some((hover, press.is_some())),
        }
    }

    fn pointer(&self) -> Pointer {
        Pointer {
            active: self.active(),
            dragged: self.dragged(),
        }
    }
}

// ----- drawing ------------------------------------------------------------

/// Everything about a device that does not exist or has not answered yet.
const INACTIVE: f32 = 0.45;
/// Beside the caption of a tile.
const TILE_PAD: f32 = 5.0;

impl Painter<'_, '_> {
    /// A symbol above its caption. If it is a switch that is on, it has a badge.
    fn tile(&mut self, card: &RectF, symbol: Symbol, caption: &str, is_on: bool) {
        let s = self.s;
        let (x, y) = (card.center_x(), card.y + 19.0 * s);
        if is_on {
            let disc = self.square(x, y, 26.0);
            self.badge(symbol, &disc, 17.0, theme::ACCENT_BLUE);
        } else {
            self.canvas
                .symbol(symbol, &self.square(x, y, 20.0), self.ink.primary);
        }
        let text = RectF::new(card.x, card.y + 31.0 * s, card.w, 15.0 * s);
        self.caption(caption, &text.inset(TILE_PAD * s, 0.0), TextAlign::Center);
    }

    fn switch(&mut self, card: &RectF, symbol: Symbol, title: &str, detail: &str, is_on: bool) {
        let parts = toggle(card, self.s);
        let disc = self.canvas.on_pixels(&parts.badge);
        if is_on {
            self.badge(symbol, &disc, 20.0, theme::ACCENT_BLUE);
        } else {
            self.canvas.recess(&disc, disc.w / 2.0);
            let square = self.square(disc.center_x(), disc.center_y(), 20.0);
            self.canvas.symbol(symbol, &square, self.ink.primary);
        }
        self.label(title, &parts.title, TextAlign::Leading, self.ink.primary);
        self.caption(detail, &parts.detail, TextAlign::Leading);
        self.chevron(&parts.more);
    }

    /// The button at the right end of a card that opens more.
    fn chevron(&mut self, area: &RectF) {
        let square = self.square(area.center_x(), area.center_y(), 16.0);
        let ink = self.ink.quiet;
        self.canvas.symbol(Symbol::Chevron, &square, ink);
    }

    /// `value` is `None` without a device. `knob` is where the pointer holds it.
    fn slider(
        &mut self,
        card: &RectF,
        symbol: Symbol,
        value: Option<f32>,
        knob: Option<f32>,
        is_on: bool,
    ) {
        let (parts, ink) = (slider(card, self.s), self.ink);
        let (x, y) = (parts.icon.center_x(), parts.icon.center_y());
        let icon = self.square(x, y, 20.0);
        let Some(value) = value else {
            let ink = faded(ink.primary, INACTIVE);
            self.canvas.symbol(symbol, &icon, ink);
            return self.canvas.recess(&parts.track, parts.track.h / 2.0);
        };
        self.canvas.symbol(symbol, &icon, ink.primary);
        self.track(&parts.track, value, knob, is_on);
        let percent = format!("{:.0}%", value * 100.0);
        let color = if is_on { ink.primary } else { ink.quiet };
        self.label(&percent, &parts.value, TextAlign::Trailing, color);
    }

    /// The track of a slider with its knob, which the pointer may hold elsewhere.
    fn track(&mut self, track: &RectF, value: f32, knob: Option<f32>, is_on: bool) {
        const KNOB: f32 = 16.0;
        let radius = track.h / 2.0;
        if is_on {
            self.canvas.recess(track, radius);
        }
        let filled = track.w * knob.unwrap_or(value);
        let fill = RectF::new(track.x, track.y, filled, track.h);
        let color = if is_on {
            theme::ACCENT_BLUE
        } else {
            faded(self.ink.primary, INACTIVE)
        };
        if filled > 0.0 {
            self.canvas.fill(&fill, radius.min(filled / 2.0), color);
        }
        if !is_on {
            // On top, because only its edge can be seen on white.
            self.canvas.recess(track, radius);
        }
        let (x, y) = (track.x + filled, track.center_y());
        self.canvas.knob(x, y, KNOB * self.s);
    }

    fn media(&mut self, card: &RectF, media: &Media, pointer: &Pointer) {
        let parts = player(card, self.s);
        let track = match media {
            Media::Track(track) => Some(track),
            Media::Unknown | Media::Nothing => None,
        };
        let artwork = self.canvas.on_pixels(&parts.artwork);
        if track.is_some_and(|track| track.artwork.is_some()) {
            self.canvas.icon(ARTWORK_KEY, "", &artwork, 1.0);
        } else {
            self.canvas.recess(&artwork, 10.0 * self.s);
            let square = self.square(artwork.center_x(), artwork.center_y(), 22.0);
            let color = self.ink.primary.with_alpha(INACTIVE);
            self.canvas.symbol(Symbol::Music, &square, color);
        }
        let ink = self.ink.primary;
        match (track, media) {
            (
                Some(Track {
                    title, subtitle, ..
                }),
                _,
            ) => {
                self.label(title, &parts.title, TextAlign::Leading, ink);
                self.caption(subtitle, &parts.subtitle, TextAlign::Leading);
            }
            (None, Media::Nothing) => {
                let line = parts.title.union(parts.subtitle);
                self.label("Nothing playing", &line, TextAlign::Leading, self.ink.quiet);
            }
            (None, _) => {}
        }
        let is_playing = track.is_some_and(|track| track.is_playing);
        let play = if is_playing {
            Symbol::Pause
        } else {
            Symbol::Play
        };
        let buttons = [
            (Control::Previous, Symbol::Previous),
            (Control::PlayPause, play),
            (Control::Next, Symbol::Next),
        ];
        for ((control, symbol), area) in buttons.into_iter().zip(parts.buttons) {
            if let Some(is_pressed) = pointer.on(control) {
                self.highlight_circle(area.center_x(), area.center_y(), 30.0, is_pressed);
            }
            let color = if track.is_some() {
                ink
            } else {
                ink.with_alpha(INACTIVE)
            };
            let square = self.square(area.center_x(), area.center_y(), 20.0);
            self.canvas.symbol(symbol, &square, color);
        }
    }
}

impl Painter<'_, '_> {
    /// The head of a page, up to its title.
    fn head(&mut self, card: &RectF, title: &str, pointer: &Pointer) {
        let (parts, s) = (page::head(card, self.s), self.s);
        let (x, y) = (parts.back.x + 22.0 * s, card.center_y());
        if let Some(is_pressed) = pointer.on(Control::Back) {
            self.highlight_circle(x, y, 30.0, is_pressed);
        }
        let square = self.square(x, y, 20.0);
        self.canvas.symbol(Symbol::Back, &square, self.ink.primary);
        let (style, ink) = (TextStyle::Page, self.ink.primary);
        self.canvas
            .text(title, &parts.title, style, TextAlign::Leading, ink);
    }

    /// The button that looks once more, and the switch of the radio.
    fn radio_head(
        &mut self,
        card: &RectF,
        pointer: &Pointer,
        (switch, radio): (Control, Radio),
        motion: &Motion,
    ) {
        const SWITCH: (f32, f32) = (40.0, 22.0);
        let (parts, y) = (page::head(card, self.s), card.center_y());
        let x = parts.refresh.center_x();
        let is_on = radio == Radio::On;
        let on = pointer.on(Control::Rescan).filter(|_| is_on);
        if let Some(is_pressed) = on {
            self.highlight_circle(x, y, 30.0, is_pressed);
        }
        let square = self.square(x, y, 18.0);
        let ink = self.ink.primary;
        let share = if is_on && !motion.is_busy {
            1.0
        } else {
            INACTIVE
        };
        let center = Vector2 {
            X: square.center_x(),
            Y: square.center_y(),
        };
        let turned = Matrix3x2::rotation_around(motion.spin, center);
        self.canvas.transformed(turned, |canvas| {
            canvas.symbol(Symbol::Restart, &square, ink.with_alpha(ink.a * share));
        });
        let (width, height) = (SWITCH.0 * self.s, SWITCH.1 * self.s);
        let x = parts.switch.center_x() - width / 2.0;
        let area = RectF::new(x, y - height / 2.0, width, height);
        let area = self.canvas.on_pixels(&area);
        let share = if radio == Radio::Missing {
            INACTIVE
        } else {
            1.0
        };
        let is_hovered = pointer.on(switch).is_some();
        self.toggle(&area, motion.switch.value(), share, is_hovered);
    }
}

/// What moves on a page.
#[derive(Debug)]
struct Motion {
    /// How far the content of a new page is away from its place: from 1 on the right,
    /// or from -1 on the left, to 0.
    turn: Spring1D,
    /// The switch of the page, from 0 to 1.
    switch: Spring1D,
    /// The angle of the arrow that stands for a search.
    spin: f32,
    /// A search goes on.
    is_busy: bool,
}

impl Default for Motion {
    fn default() -> Self {
        Self {
            turn: Spring1D::new(0.0, 24.0, 0.004),
            switch: Spring1D::new(0.0, 30.0, 0.004),
            spin: 0.0,
            is_busy: false,
        }
    }
}

impl Motion {
    fn tick(&mut self, dt: f32) {
        /// In degrees per second.
        const SPEED: f32 = 300.0;
        self.turn.tick(dt);
        self.switch.tick(dt);
        if self.is_busy || self.spin > 0.0 {
            self.spin += SPEED * dt;
        }
        if self.spin >= 360.0 {
            // It ends where it began, when the search is over.
            self.spin = if self.is_busy { self.spin % 360.0 } else { 0.0 };
        }
    }

    fn is_moving(&self) -> bool {
        let is_turning = !self.turn.is_settled() || !self.switch.is_settled();
        is_turning || self.is_busy || self.spin > 0.0
    }
}

impl Panel {
    /// The glass of all cards, and what lights up below their rims.
    fn draw_glass(&self, painter: &mut Painter, glass: &[Glass]) {
        let pointer = self.pointer();
        for ((card, rect), glass) in self.layout.cards.iter().zip(glass) {
            let control = match card {
                Card::Screenshot => Some(Control::Screenshot),
                Card::Project => Some(Control::Project),
                Card::Settings => Some(Control::Settings),
                Card::Wifi => Some(Control::Wifi),
                Card::Bluetooth => Some(Control::Bluetooth),
                Card::KeepAwake => Some(Control::KeepAwake),
                Card::EnergySaver => Some(Control::EnergySaver),
                Card::Lock => Some(Control::Lock),
                Card::Sleep => Some(Control::Sleep),
                Card::Battery => Some(Control::Battery),
                Card::Foot => self.layout.view.foot().1,
                Card::Media | Card::Brightness | Card::Volume => None,
                Card::Head | Card::List => None,
            };
            if let Some(is_pressed) = control.and_then(|control| pointer.on(control)) {
                painter.highlight(rect, glass.radius, is_pressed);
            }
            painter.canvas.glass(glass);
        }
    }

    fn draw(&self, painter: &mut Painter, content: &Content, rows: &Rows, motion: &Motion) {
        let s = self.layout.scale;
        let pointer = self.pointer();
        let status = content.status;
        for (card, rect) in &self.layout.cards {
            // The small buttons that the card itself does not stand for.
            let small = match card {
                Card::Wifi => vec![(Control::Networks, toggle(rect, s).more)],
                Card::Bluetooth => vec![(Control::BluetoothDevices, toggle(rect, s).more)],
                Card::Volume => {
                    let parts = slider(rect, s);
                    vec![(Control::Mute, parts.icon), (Control::Sounds, parts.more)]
                }
                _ => vec![],
            };
            for (control, area) in small {
                if let Some(is_pressed) = pointer.on(control) {
                    let (x, y) = (area.center_x(), rect.center_y());
                    painter.highlight_circle(x, y, 28.0, is_pressed);
                }
            }
            match card {
                Card::Screenshot => {
                    let badge = Some(theme::ACCENT_GREEN);
                    painter.button(rect, Symbol::Screenshot, badge, "Screenshot");
                }
                Card::Project => painter.button(rect, Symbol::Project, None, "Project"),
                Card::Settings => painter.button(rect, Symbol::Settings, None, "Settings"),
                Card::Wifi => {
                    let (symbol, detail) = (wifi_symbol(status), wifi_detail(status));
                    painter.switch(rect, symbol, "Wi-Fi", detail, status.wifi == Radio::On);
                }
                Card::Bluetooth => {
                    let is_on = status.bluetooth == Radio::On;
                    let symbol = if status.bluetooth == Radio::Off {
                        Symbol::BluetoothOff
                    } else {
                        Symbol::Bluetooth
                    };
                    let detail = bluetooth_detail(status.bluetooth);
                    painter.switch(rect, symbol, "Bluetooth", detail, is_on);
                }
                Card::KeepAwake => {
                    let is_on = content.keep_awake;
                    painter.tile(rect, Symbol::KeepAwake, "Keep Awake", is_on);
                }
                Card::EnergySaver => {
                    let is_on = content.power.is_saving();
                    painter.tile(rect, Symbol::Leaf, "Energy Saver", is_on);
                }
                Card::Lock => painter.tile(rect, Symbol::Lock, "Lock", false),
                Card::Sleep => painter.tile(rect, Symbol::Sleep, "Sleep", false),
                Card::Media => {
                    if let Some(media) = content.media {
                        painter.media(rect, media, &pointer);
                    }
                }
                Card::Brightness => {
                    let value = match status.brightness {
                        Brightness::Level(level) => Some(level),
                        Brightness::Unknown | Brightness::Unsupported => None,
                    };
                    let knob = pointer.knob(Control::Brightness);
                    painter.slider(rect, Symbol::Brightness, value, knob, true);
                }
                Card::Volume => {
                    let value = status.volume.map(|volume| volume.level);
                    let is_on = status.volume.is_some_and(|volume| !volume.muted);
                    let knob = pointer.knob(Control::Volume);
                    painter.slider(rect, volume_symbol(status), value, knob, is_on);
                    painter.chevron(&slider(rect, s).more);
                }
                Card::Battery => painter.battery_with_text(rect, &content.power.power(), true),
                Card::Head => {
                    painter.head(rect, self.layout.view.title(), &pointer);
                    if let Some(switch) = self.layout.view.switch() {
                        let switch = (switch, switch.radio(status));
                        painter.radio_head(rect, &pointer, switch, motion);
                    }
                }
                Card::List => {
                    if let Some(list) = &self.layout.list {
                        list.draw(painter, rows, &pointer);
                    }
                }
                Card::Foot => {
                    let (label, _) = self.layout.view.foot();
                    painter.button(rect, Symbol::Settings, None, label);
                }
            }
        }
    }
}

// ----- window -------------------------------------------------------------

pub struct ControlCenter {
    panel: Panel,
    view: ControlView,
    motion: Motion,
    /// On the page with the networks.
    prompt: Prompt,
    /// Where it was opened. `None` while it is closed.
    place: Option<Placement>,
    /// The hash of the artwork in the icon cache.
    artwork: Option<u64>,
    window: PopoverWindow,
}

/// What the page of a view lists.
///
/// `knob` is where the switch of the page is right now.
fn rows<'a>(view: ControlView, content: &Content<'a>, prompt: &'a Prompt, knob: f32) -> Rows<'a> {
    match view {
        ControlView::Main => Rows::new(),
        ControlView::WiFi => wifi::rows(content.status, content.networks, prompt),
        ControlView::Bluetooth => bluetooth::rows(content.status, content.devices),
        ControlView::Sound => sound::rows(content.sounds),
        ControlView::Battery => battery::rows(content.power, knob),
    }
}

impl ControlCenter {
    pub fn new(queue: Rc<EventQueue>) -> Result<Self> {
        Ok(Self {
            panel: Panel::default(),
            view: ControlView::Main,
            motion: Motion::default(),
            prompt: Prompt::default(),
            place: None,
            artwork: None,
            window: PopoverWindow::new(Surface::ControlCenter, queue)?,
        })
    }

    pub fn window(&self) -> &PopoverWindow {
        &self.window
    }

    pub fn view(&self) -> ControlView {
        self.view
    }

    /// Opens the Control Center, or moves it. The caller renders it next.
    pub fn show(
        &mut self,
        renderer: &Renderer,
        place: &Placement,
        content: &Content,
    ) -> Result<()> {
        let is_page = self.view != ControlView::Main;
        // A page stays as large as the cards were, also if one of them goes away.
        let modules = if is_page && self.place.is_some() {
            self.panel.layout.modules
        } else {
            Modules::of(content)
        };
        let mut layout = Layout::new(modules, place);
        if is_page {
            layout = layout.turned_to(self.view, place.monitor.dpi_scale());
        }
        if let Some(before) = &self.panel.layout.list {
            layout.list = layout.list.map(|list| list.with_scroll_of(before));
        }
        let rect = place.rect(layout.width, layout.height);
        let scaled = Placement {
            scale: layout.scale,
            ..*place
        };
        self.panel.layout = layout;
        self.place = Some(*place);
        self.window.open(renderer, &scaled, &rect)
    }

    /// What it shows when it opens the next time.
    pub fn begin_with(&mut self, view: ControlView, content: &Content) {
        if self.place.is_none() {
            self.view = view;
            self.motion.switch.snap_to(switch_of(view, content));
        }
    }

    /// Turns to another page, in the same place. The caller renders it next.
    pub fn turn_to(
        &mut self,
        view: ControlView,
        renderer: &Renderer,
        content: &Content,
    ) -> Result<()> {
        let Some(place) = self.place.filter(|_| view != self.view) else {
            return Ok(());
        };
        self.view = view;
        self.prompt = Prompt::default();
        self.sync_keys();
        self.panel.press = None;
        self.panel.layout.list = None;
        self.motion = Motion::default();
        // Forward from the right, and back from the left.
        let is_back = view == ControlView::Main;
        self.motion.turn.snap_to(if is_back { -1.0 } else { 1.0 });
        self.motion.turn.set_target(0.0);
        self.motion.switch.snap_to(switch_of(view, content));
        self.show(renderer, &place, content)
    }

    pub fn hide(&mut self, renderer: &mut Renderer) {
        self.prompt = Prompt::default();
        self.window.hide();
        self.panel = Panel::default();
        self.view = ControlView::Main;
        self.motion = Motion::default();
        self.place = None;
        if self.artwork.take().is_some() {
            renderer.remove_icon(ARTWORK_KEY);
        }
    }

    fn upload_artwork(&mut self, renderer: &mut Renderer, media: Option<&Media>) -> Result<()> {
        let Some(Media::Track(Track {
            artwork: Some(artwork),
            ..
        })) = media
        else {
            return Ok(());
        };
        if self.artwork != Some(artwork.hash) || !renderer.has_icon(ARTWORK_KEY) {
            renderer.upload_icon(ARTWORK_KEY, Some(&artwork.image))?;
            self.artwork = Some(artwork.hash);
        }
        Ok(())
    }

    pub fn press(&mut self, x: i32, y: i32) -> Option<Command> {
        let (x, y) = self.window.to_dips(x, y);
        self.panel.press(x, y)
    }

    /// Returns whether something looks different, and what to do.
    pub fn moved(&mut self, x: i32, y: i32) -> (bool, Option<Command>) {
        let (x, y) = self.window.to_dips(x, y);
        self.panel.moved(x, y)
    }

    pub fn release(&mut self, x: i32, y: i32) -> Option<Command> {
        let (x, y) = self.window.to_dips(x, y);
        self.panel.release(x, y)
    }

    /// Scrolls a page. Returns whether something looks different.
    pub fn wheel(&mut self, notches: f32) -> bool {
        let list = self.panel.layout.list.as_mut();
        list.is_some_and(|list| list.wheel(notches))
    }

    /// Returns whether something looks different.
    pub fn left(&mut self) -> bool {
        self.panel.left()
    }

    /// The pointer was taken away in the middle of a press.
    pub fn cancel(&mut self) {
        self.panel.cancel();
    }

    /// Asks for the password of a network, in its row. Returns whether the user can type
    /// it there.
    pub fn ask_password(&mut self, network: &Nearby) -> bool {
        self.prompt.open(network);
        let has_focus = self.window.take_focus();
        if !has_focus {
            self.stop_typing();
        }
        has_focus
    }

    /// Whether the user types a password.
    pub fn is_typing(&self) -> bool {
        self.prompt.is_open()
    }

    /// Whether the keys belong to the Control Center, and not to the app behind it.
    pub fn needs_keys(&self) -> bool {
        self.prompt.needs_keys()
    }

    /// Gives the keys back as soon as nobody here needs them.
    fn sync_keys(&mut self) {
        if !self.needs_keys() {
            self.window.give_back_focus();
        }
    }

    /// Takes the password, if it can be one.
    pub fn take_password(&mut self) -> Option<(Ssid, Password)> {
        let taken = self.prompt.take();
        self.sync_keys();
        taken
    }

    /// Forgets the password.
    pub fn stop_typing(&mut self) {
        self.prompt.close();
        self.sync_keys();
    }

    pub fn key_up(&mut self) {
        self.prompt.key_up();
        self.sync_keys();
    }

    pub fn turn_password_shown(&mut self) {
        self.prompt.turn_shown();
    }

    /// Returns whether something looks different.
    pub fn typed(&mut self, c: char) -> bool {
        self.prompt.typed(c)
    }

    /// Returns whether something looks different, and what to do.
    pub fn key(&mut self, press: KeyPress) -> (bool, Option<Command>) {
        if self.is_typing() && clipboard::is_paste(press) {
            let text = clipboard::text(self.window.hwnd()).unwrap_or_default();
            let is_new = self.prompt.insert(&text);
            wipe(&mut text.into_bytes());
            return (is_new, None);
        }
        let (is_new, control) = self.prompt.key(press);
        (is_new, control.map(Command::Click))
    }

    pub fn needs_animation_tick(&self) -> bool {
        let list = self.panel.layout.list.as_ref();
        let is_moving = self.motion.is_moving() || list.is_some_and(List::is_moving);
        self.window.is_open() && (is_moving || self.prompt.is_moving())
    }

    pub fn tick(&mut self, dt: f32) {
        self.window.tick(dt);
        self.motion.tick(dt);
        self.prompt.tick(dt);
        if let Some(list) = &mut self.panel.layout.list {
            list.tick(dt);
        }
    }

    /// Draws a frame. Does nothing while the Control Center is closed.
    pub fn render(&mut self, renderer: &mut Renderer, content: &Content) -> Result<()> {
        let Some(place) = self.place else {
            return Ok(());
        };
        let is_main = self.view == ControlView::Main;
        if is_main && self.panel.layout.modules != Modules::of(content) {
            self.show(renderer, &place, content)?;
        }
        self.upload_artwork(renderer, content.media)?;
        let has_row = wifi::has_row_for(&self.prompt, content.status, content.networks);
        if self.is_typing() && !has_row {
            self.stop_typing();
        }
        let needs_place = self.prompt.needs_place();
        let knob = self.motion.switch.value();
        let rows = rows(self.view, content, &self.prompt, knob);
        if let Some(list) = &mut self.panel.layout.list {
            list.fill(&rows);
            if needs_place {
                list.reveal(Control::Password);
            }
            let switch = switch_of(self.view, content);
            self.motion.switch.set_target(switch);
            self.motion.is_busy = is_busy(self.view, content);
        }
        // Something else may be below the pointer now.
        self.panel.point();
        let (panel, motion) = (&self.panel, &self.motion);
        let tint = renderer.style().popover();
        let pane = |(card, rect): &(Card, RectF)| Glass {
            rect: *rect,
            radius: panel.layout.radius(*card, rect),
            tint,
            rim: Rim::Control,
        };
        let glass: Vec<Glass> = panel.layout.cards.iter().map(pane).collect();
        self.window.render(renderer, &glass, |canvas| {
            panel.draw_glass(&mut Painter::new(canvas), &glass);
            /// How far the content of a new page comes from.
            const WAY: f32 = 26.0;
            let away = motion.turn.value();
            let slide = Matrix3x2::translation(away * WAY * canvas.scale(), 0.0);
            canvas.faded(1.0 - away.abs(), |canvas| {
                canvas.transformed(slide, |canvas| {
                    panel.draw(&mut Painter::new(canvas), content, &rows, motion);
                });
            });
        })
    }
}

/// Where the switch of the page belongs.
fn switch_of(view: ControlView, content: &Content) -> f32 {
    let radio = view.switch().map(|switch| switch.radio(content.status));
    let is_on = if view == ControlView::Battery {
        content.power.is_saving()
    } else {
        radio == Some(Radio::On)
    };
    f32::from(u8::from(is_on))
}

/// Whether the page is looking for something.
fn is_busy(view: ControlView, content: &Content) -> bool {
    match view {
        ControlView::Main | ControlView::Sound | ControlView::Battery => false,
        ControlView::WiFi => content.networks.activity.is_scanning,
        ControlView::Bluetooth => content.devices.activity.is_looking,
    }
}

#[cfg(test)]
mod tests {
    use super::battery::tests as batteries;
    use super::bluetooth::tests as devices;
    use super::sound::tests::sounds;
    use super::wifi::tests::{found, network, ssid};
    use super::*;
    use crate::core::control_state::Network;
    use crate::core::power_state::Modes;
    use crate::platform::icons::IconImage;
    use crate::platform::media::Artwork;
    use crate::platform::wifi_scan::{Activity, Nearby, Networks, Report};
    use crate::platform::window::OverlayWindow;
    use crate::platform::{live_test_lock, OleGuard};
    use crate::ui::compositor::TextStyle;
    use crate::ui::popover::tests::place;
    use crate::ui::theme::Ink;
    use std::sync::{Arc, LazyLock};

    static NO_BATTERY: LazyLock<PowerState> = LazyLock::new(PowerState::default);

    /// On a PC without a battery.
    fn content<'a>(status: &'a SystemStatus, media: Option<&'a Media>) -> Content<'a> {
        const NOTHING: &wifi_scan::Report = &wifi_scan::Report {
            networks: Networks::Unknown,
            activity: Activity {
                is_scanning: false,
                connecting: None,
                failed: None,
                is_joining: false,
            },
        };
        const NO_DEVICES: &bluetooth_devices::Report = &bluetooth_devices::Report {
            devices: bluetooth_devices::Devices::Unknown,
            activity: bluetooth_devices::Activity {
                is_looking: false,
                changing: None,
                failed: None,
                refused: None,
            },
        };
        Content {
            status,
            power: &NO_BATTERY,
            media,
            keep_awake: true,
            networks: NOTHING,
            devices: NO_DEVICES,
            sounds: const {
                &Sounds {
                    outputs: None,
                    apps: Vec::new(),
                }
            },
        }
    }

    impl Layout {
        fn card(&self, card: Card) -> Option<RectF> {
            let mut cards = self.cards.iter();
            cards.find(|(c, _)| *c == card).map(|(_, rect)| *rect)
        }
    }

    const EVERYTHING: Modules = Modules {
        media: true,
        brightness: true,
        battery: true,
    };
    const CONTROLS: [Control; 19] = [
        Control::Screenshot,
        Control::Project,
        Control::Settings,
        Control::Wifi,
        Control::Networks,
        Control::Bluetooth,
        Control::BluetoothDevices,
        Control::KeepAwake,
        Control::EnergySaver,
        Control::Lock,
        Control::Sleep,
        Control::Battery,
        Control::Previous,
        Control::PlayPause,
        Control::Next,
        Control::Brightness,
        Control::Mute,
        Control::Volume,
        Control::Sounds,
    ];

    fn every_combination() -> impl Iterator<Item = Modules> {
        (0..8).map(|bits| Modules {
            media: bits & 1 != 0,
            brightness: bits & 2 != 0,
            battery: bits & 4 != 0,
        })
    }

    #[test]
    fn cards_fill_their_rows_and_leave_clear_gaps() {
        for dpi in [96, 120, 144] {
            for modules in every_combination() {
                let place = place(dpi, 1600, 1.0);
                let layout = Layout::new(modules, &place);
                let pixel = 96.0 / dpi as f32;
                assert_eq!(layout.scale, 1.0);
                assert!((layout.width - 348.0).abs() < pixel);
                for (index, (card, rect)) in layout.cards.iter().enumerate() {
                    for edge in [rect.x, rect.y, rect.right(), rect.bottom()] {
                        let px = edge / pixel;
                        assert!(
                            (px - px.round()).abs() < 0.01,
                            "{card:?} at {dpi}: {rect:?}"
                        );
                    }
                    let row = || layout.cards.iter().filter(|(_, other)| other.y == rect.y);
                    let right = row().map(|(_, other)| other.right()).fold(0.0, f32::max);
                    assert_eq!(right, layout.width, "the row of {card:?} is not full");
                    let around = rect.inset(pixel - 8.0, pixel - 8.0);
                    let (_, rest) = layout.cards.split_at(index + 1);
                    for (other, below) in rest {
                        let apart = below.x >= around.right()
                            || below.right() <= around.x
                            || below.y >= around.bottom();
                        assert!(apart, "{card:?} and {other:?} are too close");
                    }
                }
                let bottom = layout.cards.last().unwrap().1.bottom();
                assert_eq!(bottom, layout.height);
            }
        }
    }

    /// The tray has a button of its own on the dock, and Settings sits in the footer.
    #[test]
    fn the_top_row_has_two_equal_pills() {
        for dpi in [96, 120, 144] {
            let layout = Layout::new(EVERYTHING, &place(dpi, 1200, 1.0));
            let top = layout.cards.iter().filter(|(_, rect)| rect.y == 0.0);
            let (cards, widths): (Vec<_>, Vec<_>) = top.map(|(card, rect)| (*card, rect.w)).unzip();
            assert_eq!(cards, [Card::Screenshot, Card::Project]);
            let half = (348.0 - 8.0) / 2.0;
            let pixel = 96.0 / dpi as f32;
            assert!(widths.iter().all(|width| (width - half).abs() <= pixel));
        }
    }

    #[test]
    fn no_button_is_too_narrow_for_its_name() {
        let _live = live_test_lock();
        let _ole = OleGuard::new().unwrap();
        let mut renderer = Renderer::new().unwrap();
        let layout = Layout::new(EVERYTHING, &place(96, 1200, 1.0));
        for (card, name) in [
            (Card::Screenshot, "Screenshot"),
            (Card::Project, "Project"),
            (Card::Settings, "Settings"),
        ] {
            let width = renderer.measure(name, TextStyle::Label);
            let room = Painter::button_room(&layout.card(card).unwrap(), 1.0);
            assert!(width <= room, "{name}: {width} of {room}");
        }
        for (card, name) in [
            (Card::KeepAwake, "Keep Awake"),
            (Card::EnergySaver, "Energy Saver"),
        ] {
            let width = renderer.measure(name, TextStyle::Caption);
            let room = layout.card(card).unwrap().w - 2.0 * TILE_PAD;
            assert!(width <= room, "{name}: {width} of {room}");
        }
    }

    /// Four tiles where there is a battery, and otherwise three.
    #[test]
    fn the_quick_toggles_share_their_row_equally() {
        let tiles = |battery| {
            let modules = Modules {
                battery,
                ..EVERYTHING
            };
            let layout = Layout::new(modules, &place(96, 1200, 1.0));
            let y = layout.card(Card::KeepAwake).unwrap().y;
            let row = layout.cards.iter().filter(|(_, rect)| rect.y == y);
            let (cards, widths): (Vec<_>, Vec<_>) = row.map(|(card, rect)| (*card, rect.w)).unzip();
            let widest = widths.iter().copied().fold(0.0, f32::max);
            assert!(widths.iter().all(|width| widest - width <= 1.0));
            cards
        };
        let (awake, saver) = (Card::KeepAwake, Card::EnergySaver);
        assert_eq!(tiles(true), [awake, saver, Card::Lock, Card::Sleep]);
        assert_eq!(tiles(false), [awake, Card::Lock, Card::Sleep]);
    }

    #[test]
    fn missing_hardware_leaves_no_hole() {
        let height = |modules| Layout::new(modules, &place(96, 1200, 1.0)).height;
        assert_eq!(height(EVERYTHING), 388.0);
        let laptop = Modules {
            media: false,
            ..EVERYTHING
        };
        assert_eq!(height(laptop), 308.0);
        let desktop = Modules {
            brightness: false,
            battery: false,
            ..laptop
        };
        assert_eq!(height(desktop), 256.0);
        let layout = Layout::new(desktop, &place(96, 1200, 1.0));
        assert_eq!(layout.card(Card::Settings).unwrap().w, 348.0);
        assert_eq!(layout.card(Card::Battery), None);
    }

    #[test]
    fn every_control_can_be_reached_at_every_size() {
        for dpi in [96, 120, 144] {
            for scale in [0.85, 1.0, 1.5] {
                let layout = Layout::new(EVERYTHING, &place(dpi, 1600, scale));
                assert_eq!(layout.parts.len(), CONTROLS.len());
                for control in CONTROLS {
                    let (_, area) = *layout.parts.iter().find(|(c, _)| *c == control).unwrap();
                    let hit = layout.hit_test(area.center_x(), area.center_y());
                    assert_eq!(hit, Some(control), "{dpi} dpi, {scale}");
                    let least = 25.0 * layout.scale;
                    assert!(area.w >= least && area.h >= least, "{control:?}: {area:?}");
                    let inside = |card: &RectF| card.union(area) == *card;
                    assert!(layout.cards.iter().any(|(_, card)| inside(card)));
                }
                let first = layout.card(Card::Screenshot).unwrap();
                let gap = 4.0 * layout.scale;
                assert_eq!(layout.hit_test(first.right() + gap, first.center_y()), None);
                assert_eq!(
                    layout.hit_test(first.center_x(), first.bottom() + gap),
                    None
                );
                assert_eq!(layout.hit_test(-1.0, 5.0), None);
            }
        }
    }

    #[test]
    fn the_panel_stays_out_of_nusas_zone() {
        for dpi in [96, 120, 144] {
            for scale in [0.85, 1.0, 1.5] {
                for height in [1600, 1200, 1080, 900] {
                    for modules in every_combination() {
                        let place = place(dpi, height, scale);
                        let layout = Layout::new(modules, &place);
                        let rect = place.rect(layout.width, layout.height);
                        assert!(rect.y >= 240.0, "{height} px, {dpi} dpi, {rect:?}");
                        assert_eq!(rect.bottom(), place.bottom);
                        assert!((rect.center_x() - place.anchor_x).abs() < 0.01);
                        assert!(layout.scale <= scale);
                    }
                }
            }
        }
        // The laptop of this project, with a dock of the normal size.
        for dpi in [96, 120, 144] {
            let layout = Layout::new(EVERYTHING, &place(dpi, 1200, 1.0));
            assert_eq!(layout.scale, 1.0, "nothing has to shrink at {dpi} dpi");
        }
    }

    fn panel() -> Panel {
        Panel {
            layout: Layout::new(EVERYTHING, &place(96, 1200, 1.0)),
            ..Panel::default()
        }
    }

    fn center(panel: &Panel, control: Control) -> (f32, f32) {
        let mut parts = panel.layout.parts.iter();
        let (_, area) = parts.find(|(c, _)| *c == control).unwrap();
        (area.center_x(), area.center_y())
    }

    #[test]
    fn a_slider_follows_the_pointer_until_it_is_released() {
        let mut panel = panel();
        for (card, control, change) in [
            (
                Card::Volume,
                Control::Volume,
                Change::Volume as fn(f32) -> Change,
            ),
            (Card::Brightness, Control::Brightness, Change::Brightness),
        ] {
            let slide = |value| Some(Command::Change(change(value)));
            let SliderParts { track, .. } = slider(&panel.layout.card(card).unwrap(), 1.0);
            let y = track.center_y();
            assert_eq!(panel.press(track.center_x(), y), slide(0.5));
            assert_eq!(panel.dragged(), Some((control, 0.5)));
            for (x, y, value) in [
                (track.x + track.w * 0.25, -900.0, 0.25),
                (-900.0, y, 0.0),
                (9000.0, y, 1.0),
            ] {
                assert_eq!(panel.moved(x, y), (true, slide(value)));
            }
            // The knob is exactly below the pointer, not at a whole percent.
            panel.moved(track.x + track.w * 0.3333, y);
            assert!((panel.dragged().unwrap().1 - 0.3333).abs() < 0.0001);
            assert_eq!(panel.release(9000.0, y), None, "the last value was sent");
            assert_eq!(panel.dragged(), None);
            assert_eq!(panel.moved(track.center_x(), y).1, None, "only a hover");
        }
    }

    #[test]
    fn a_click_ends_where_it_began() {
        let mut panel = panel();
        let (x, y) = center(&panel, Control::Lock);
        let elsewhere = center(&panel, Control::Sleep);
        assert_eq!(panel.press(x, y), None);
        assert_eq!(panel.release(x, y), Some(Command::Click(Control::Lock)));
        panel.press(x, y);
        assert_eq!(panel.release(elsewhere.0, elsewhere.1), None);
        assert_eq!(panel.release(x, y), None, "without a press");
        panel.press(x, y);
        panel.cancel();
        assert_eq!(panel.release(x, y), None, "the capture was lost");
    }

    #[test]
    fn hovering_is_reported_once() {
        let mut panel = panel();
        let (x, y) = center(&panel, Control::Settings);
        assert_eq!(panel.moved(x, y), (true, None));
        assert_eq!(panel.moved(x + 1.0, y), (false, None));
        assert!(panel.left());
        assert!(!panel.left());
    }

    /// A click on the sun would darken the display completely.
    #[test]
    fn only_the_speaker_is_a_button_of_its_slider() {
        let panel = panel();
        let icon = |card| slider(&panel.layout.card(card).unwrap(), 1.0).icon;
        let hit = |icon: RectF| panel.layout.hit_test(icon.center_x(), icon.center_y());
        assert_eq!(hit(icon(Card::Volume)), Some(Control::Mute));
        assert_eq!(hit(icon(Card::Brightness)), None);
    }

    #[test]
    fn both_sliders_are_equally_long() {
        let panel = panel();
        let parts = |card| slider(&panel.layout.card(card).unwrap(), 1.0);
        let (light, sound) = (parts(Card::Brightness), parts(Card::Volume));
        assert_eq!(
            (light.track.x, light.track.w),
            (sound.track.x, sound.track.w)
        );
        for parts in [light, sound] {
            assert!(parts.area.right() <= parts.value.x + 0.01 + REACH);
            assert!(parts.track.right() < parts.value.x);
            assert!(parts.value.right() <= parts.more.x);
        }
    }

    // ----- pages -----

    const PAGES: [ControlView; 4] = [
        ControlView::WiFi,
        ControlView::Bluetooth,
        ControlView::Sound,
        ControlView::Battery,
    ];

    #[test]
    fn a_page_takes_exactly_the_place_of_the_cards() {
        for view in PAGES {
            for dpi in [96, 120, 144] {
                for (height, scale) in [(1600, 1.5), (1200, 1.0), (1080, 0.85), (900, 1.0)] {
                    for modules in every_combination() {
                        let place = place(dpi, height, scale);
                        let dpi_scale = place.monitor.dpi_scale();
                        let cards = Layout::new(modules, &place);
                        let size = (cards.width, cards.height);
                        let page = cards.turned_to(view, dpi_scale);
                        assert_eq!((page.width, page.height), size);
                        let around = page.cards.iter().map(|(_, rect)| *rect);
                        let around = around.reduce(RectF::union).unwrap();
                        assert_eq!((around.x, around.y), (0.0, 0.0));
                        assert_eq!((around.w, around.h), size, "nothing is stacked");
                        let [(_, head), (_, list), (_, foot)] = page.cards[..] else {
                            panic!("a page has three cards");
                        };
                        let gap = 8.0 * page.scale;
                        for (above, below) in [(head, list), (list, foot)] {
                            let apart = below.y - above.bottom();
                            assert!((apart - gap).abs() < 1.01 / dpi_scale, "{apart}");
                        }
                        assert!(list.h >= 3.0 * 44.0 * page.scale, "{list:?}");
                    }
                }
            }
        }
    }

    fn names(count: usize) -> Vec<String> {
        (1..=count).map(|n| format!("Network {n}")).collect()
    }

    /// The page with the networks, on the laptop of this project.
    fn page_of(networks: Vec<Nearby>) -> Panel {
        let place = place(96, 1200, 1.0);
        let mut panel = Panel {
            layout: Layout::new(EVERYTHING, &place).turned_to(ControlView::WiFi, 1.0),
            ..Panel::default()
        };
        fill(&mut panel, networks);
        panel
    }

    fn fill(panel: &mut Panel, networks: Vec<Nearby>) {
        let status = status(Radio::On, None, None);
        let report = found(networks);
        let content = Content {
            networks: &report,
            ..content(&status, None)
        };
        let prompt = Prompt::default();
        let rows = rows(ControlView::WiFi, &content, &prompt, 0.0);
        panel.layout.list.as_mut().unwrap().fill(&rows);
        panel.point();
    }

    fn unknown(names: &[String]) -> Vec<Nearby> {
        names.iter().map(|name| network(name)).collect()
    }

    fn click_at(panel: &mut Panel, (x, y): (f32, f32)) -> Option<Command> {
        panel.press(x, y);
        panel.release(x, y)
    }

    fn middle(area: RectF) -> (f32, f32) {
        (area.center_x(), area.center_y())
    }

    #[test]
    fn everything_on_a_page_can_be_reached() {
        let names = names(12);
        let mut networks = unknown(&names);
        networks[0].is_connected = true;
        let mut panel = page_of(networks);
        for control in [
            Control::Back,
            Control::Rescan,
            Control::Wifi,
            Control::WifiSettings,
        ] {
            let at = center(&panel, control);
            let expected = Some(Command::Click(control));
            assert_eq!(click_at(&mut panel, at), expected);
        }
        let rows = names[1..].iter().map(|name| Control::Network(ssid(name)));
        for control in std::iter::once(Control::Disconnect).chain(rows) {
            // The wheel brings it into view.
            let list = |panel: &Panel| panel.layout.list.as_ref().unwrap().area(control);
            for _ in 0..40 {
                let (x, y) = middle(list(&panel).unwrap());
                if panel.layout.hit_test(x, y) == Some(control) {
                    break;
                }
                let list = panel.layout.list.as_mut().unwrap();
                list.wheel(-0.25);
                list.tick(0.1);
            }
            let at = middle(list(&panel).unwrap());
            let expected = Some(Command::Click(control));
            assert_eq!(click_at(&mut panel, at), expected);
        }
    }

    /// The strongest network is another one after every search.
    #[test]
    fn a_list_that_changes_during_a_click_connects_to_nothing_else() {
        let names = names(3);
        let mut panel = page_of(unknown(&names));
        let list = panel.layout.list.as_ref().unwrap();
        let first = Control::Network(ssid(&names[0]));
        let (x, y) = middle(list.area(first).unwrap());
        panel.press(x, y);
        assert_eq!(panel.active(), Some((first, true)));
        let mut other = unknown(&names);
        other.swap(0, 1);
        fill(&mut panel, other);
        assert_eq!(panel.active(), None, "nothing is lit any more");
        assert_eq!(panel.release(x, y), None);
        // The pointer has not moved, but it is on another row now.
        let second = Control::Network(ssid(&names[1]));
        assert_eq!(panel.active(), Some((second, false)));
        fill(&mut panel, vec![]);
        assert_eq!(panel.active(), None);
    }

    /// The page with one output and `apps` apps.
    fn sound_page(apps: u32) -> Panel {
        let place = place(96, 1200, 1.0);
        let layout = Layout::new(EVERYTHING, &place).turned_to(ControlView::Sound, 1.0);
        let mut panel = Panel {
            layout,
            ..Panel::default()
        };
        fill_sound(&mut panel, &sounds(1, apps));
        panel
    }

    fn fill_sound(panel: &mut Panel, sounds: &Sounds) {
        let status = SystemStatus::default();
        let content = Content {
            sounds,
            ..content(&status, None)
        };
        let prompt = Prompt::default();
        let rows = rows(ControlView::Sound, &content, &prompt, 0.0);
        panel.layout.list.as_mut().unwrap().fill(&rows);
        panel.point();
    }

    #[test]
    fn the_slider_of_an_app_changes_only_that_app() {
        let mut panel = sound_page(6);
        let level = |value| Some(Command::Mix(MixerChange::Level(1, value)));
        let slider = Control::AppVolume(1);
        // The same after scrolling: the knob is where it can be seen.
        for scrolled in [0.0, 40.0] {
            panel.layout.list.as_mut().unwrap().pull(0.0, -scrolled);
            let track = panel.layout.track(slider).unwrap();
            let y = track.center_y();
            assert_eq!(panel.press(track.center_x(), y), level(0.5));
            assert_eq!(panel.dragged(), Some((slider, 0.5)));
            // Far away from the row, and the list stays where it is.
            let quarter = track.x + track.w * 0.25;
            assert_eq!(panel.moved(quarter, y + 200.0), (true, level(0.25)));
            let list = panel.layout.list.as_ref().unwrap();
            assert_eq!(list.scrolled(), scrolled);
            assert_eq!(panel.release(quarter, y + 200.0), None);
        }
    }

    #[test]
    fn an_app_that_ends_during_a_drag_takes_the_slider_with_it() {
        let mut panel = sound_page(2);
        let track = panel.layout.track(Control::AppVolume(1)).unwrap();
        panel.press(track.center_x(), track.center_y());
        fill_sound(&mut panel, &sounds(1, 1));
        assert_eq!(panel.dragged(), None);
        let (x, y) = (track.x, track.center_y());
        assert_eq!(panel.moved(x, y).1, None, "nothing else gets quieter");
        assert_eq!(panel.release(x, y), None);
    }

    #[test]
    fn outputs_and_silent_apps_are_buttons() {
        let mut panel = sound_page(2);
        for control in [
            Control::Output(0),
            Control::AppMute(1),
            Control::SoundSettings,
            Control::Back,
        ] {
            let list = panel.layout.list.as_ref().unwrap();
            let area = list.area(control);
            let at = area.map_or_else(|| center(&panel, control), middle);
            let expected = Some(Command::Click(control));
            assert_eq!(click_at(&mut panel, at), expected);
        }
        let nowhere = panel.layout.card(Card::Head).unwrap();
        let at = (nowhere.right() - 30.0, nowhere.center_y());
        assert_eq!(click_at(&mut panel, at), None, "no switch of a radio");
    }

    /// Also for those who have no wheel, or have switched it off in the background.
    #[test]
    fn a_list_that_is_held_moves_and_is_not_clicked() {
        let mut panel = page_of(unknown(&names(12)));
        let scrolled = |panel: &Panel| panel.layout.list.as_ref().unwrap().scrolled();
        let (x, y) = middle(panel.layout.card(Card::List).unwrap());
        assert_eq!(panel.press(x, y), None);
        assert_eq!(panel.moved(x, y - 5.0), (false, None), "a click may slip");
        assert_eq!(scrolled(&panel), 0.0);
        assert_eq!(panel.moved(x, y - 10.0), (true, None));
        assert_eq!(panel.moved(x, y - 50.0), (true, None));
        assert_eq!(scrolled(&panel), 40.0);
        assert_eq!(panel.active(), None);
        assert_eq!(panel.release(x, y - 50.0), None, "no click");
        // A short list has nothing to move. A long way on one row is still a click.
        let names = names(2);
        let mut panel = page_of(unknown(&names));
        let first = Control::Network(ssid(&names[0]));
        let area = panel.layout.list.as_ref().unwrap().area(first).unwrap();
        let (x, top) = (area.center_x(), area.y + 2.0);
        panel.press(x, top);
        panel.moved(x, top + 30.0);
        let expected = Some(Command::Click(first));
        assert_eq!(panel.release(x, top + 30.0), expected);
    }

    #[test]
    fn a_press_beside_the_list_does_not_move_it() {
        let mut panel = page_of(unknown(&names(12)));
        let (x, y) = center(&panel, Control::Rescan);
        panel.press(x, y);
        panel.moved(x, y + 200.0);
        assert_eq!(panel.layout.list.as_ref().unwrap().scrolled(), 0.0);
        assert_eq!(panel.release(x, y + 200.0), None);
    }

    #[test]
    fn a_page_opens_in_place_and_leads_back() {
        let _live = live_test_lock();
        let _ole = OleGuard::new().unwrap();
        let mut renderer = Renderer::new().unwrap();
        let mut control_center = ControlCenter::new(Rc::default()).unwrap();
        let status = status(Radio::On, Some("Home"), Some((0.4, false)));
        let mut networks = unknown(&names(12));
        networks[0].is_connected = true;
        let report = Report {
            activity: Activity {
                is_scanning: true,
                ..Activity::default()
            },
            ..found(networks)
        };
        let sounds = sounds(2, 8);
        let devices = devices::found((0..12).map(devices::headset).collect());
        for dpi in [96, 120, 144] {
            let place = place(dpi, 1200, 1.0);
            let mut content = Content {
                networks: &report,
                devices: &devices,
                sounds: &sounds,
                ..content(&status, Some(&Media::Nothing))
            };
            control_center.show(&renderer, &place, &content).unwrap();
            control_center.render(&mut renderer, &content).unwrap();
            let bounds = control_center.window().bounds();
            // The other page is never longer than its place.
            for view in PAGES.into_iter().filter(|v| *v != ControlView::Battery) {
                control_center.turn_to(view, &renderer, &content).unwrap();
                assert_eq!(control_center.view(), view);
                control_center.render(&mut renderer, &content).unwrap();
                assert_eq!(control_center.window().bounds(), bounds);
                assert!(control_center.needs_animation_tick(), "it slides in");
                assert!(control_center.wheel(-2.0));
                (0..90).for_each(|_| control_center.tick(1.0 / 60.0));
                let list = control_center.panel.layout.list.as_ref().unwrap();
                assert_eq!(list.scrolled(), 176.0);
                // The dock lays out again when a window opens somewhere.
                control_center.show(&renderer, &place, &content).unwrap();
                control_center.render(&mut renderer, &content).unwrap();
                let list = control_center.panel.layout.list.as_ref().unwrap();
                assert_eq!(list.scrolled(), 176.0, "it stays where it was");
                // A card that goes away meanwhile does not move the page.
                content.media = None;
                control_center.render(&mut renderer, &content).unwrap();
                control_center.show(&renderer, &place, &content).unwrap();
                assert_eq!(control_center.window().bounds(), bounds);
                content.media = Some(&Media::Nothing);
                let back = ControlView::Main;
                control_center.turn_to(back, &renderer, &content).unwrap();
                control_center.render(&mut renderer, &content).unwrap();
                assert_eq!(control_center.window().bounds(), bounds);
                assert!(!control_center.wheel(-2.0), "cards do not scroll");
            }
            // The next time, it begins with the cards.
            control_center
                .turn_to(PAGES[0], &renderer, &content)
                .unwrap();
            control_center.hide(&mut renderer);
            assert_eq!(control_center.view(), ControlView::Main);
            assert!(!control_center.window().has_gpu_resources());
            assert!(!control_center.needs_animation_tick());
        }
    }

    /// The battery on the dock leads directly to its page.
    #[test]
    fn the_control_center_can_begin_with_a_page() {
        let _live = live_test_lock();
        let _ole = OleGuard::new().unwrap();
        let mut renderer = Renderer::new().unwrap();
        let mut control_center = ControlCenter::new(Rc::default()).unwrap();
        let status = SystemStatus {
            brightness: Brightness::Level(0.4),
            ..SystemStatus::default()
        };
        let vitals = batteries::vitals(Modes::Chosen(PowerMode::Balanced));
        let mut power = batteries::state(62, true, vitals);
        power.request_saver(1, true);
        let content = Content {
            power: &power,
            ..content(&status, Some(&Media::Nothing))
        };
        let place = place(96, 1200, 1.0);
        control_center.begin_with(ControlView::Battery, &content);
        control_center.show(&renderer, &place, &content).unwrap();
        control_center.render(&mut renderer, &content).unwrap();
        assert_eq!(control_center.view(), ControlView::Battery);
        assert!(!control_center.motion.is_moving(), "it is already there");
        assert_eq!(control_center.motion.switch.value(), 1.0);
        assert!(!control_center.wheel(-2.0), "everything can be seen");
        let bounds = control_center.window().bounds();
        // It has the size of the cards, which are behind it.
        control_center.begin_with(ControlView::Sound, &content);
        assert_eq!(control_center.view(), ControlView::Battery, "too late");
        let back = ControlView::Main;
        control_center.turn_to(back, &renderer, &content).unwrap();
        control_center.render(&mut renderer, &content).unwrap();
        assert_eq!(control_center.window().bounds(), bounds);
        assert_eq!(control_center.panel.layout.modules, EVERYTHING);
        control_center.hide(&mut renderer);
        control_center.show(&renderer, &place, &content).unwrap();
        assert_eq!(control_center.view(), back, "as usual");
        control_center.hide(&mut renderer);
    }

    /// Each page looks at its own radio.
    #[test]
    fn the_switch_and_the_arrow_belong_to_the_page() {
        let status = SystemStatus {
            wifi: Radio::Off,
            bluetooth: Radio::On,
            ..SystemStatus::default()
        };
        let mut looking = devices::found(vec![]);
        looking.activity.is_looking = true;
        let content = Content {
            devices: &looking,
            ..content(&status, None)
        };
        let look = |view| (switch_of(view, &content), is_busy(view, &content));
        assert_eq!(look(ControlView::Bluetooth), (1.0, true));
        assert_eq!(look(ControlView::WiFi), (0.0, false));
        assert_eq!(look(ControlView::Sound), (0.0, false));

        let layout = Layout::new(EVERYTHING, &place(96, 1200, 1.0));
        let page = layout.turned_to(ControlView::Bluetooth, 1.0);
        let controls: Vec<_> = page.parts.iter().map(|(control, _)| *control).collect();
        let expected = [
            Control::Back,
            Control::BluetoothSettings,
            Control::Rescan,
            Control::Bluetooth,
        ];
        assert_eq!(controls, expected);
    }

    /// An idle page takes no time of the processor.
    #[test]
    fn a_page_comes_to_rest_when_the_search_is_over() {
        let mut motion = Motion::default();
        assert!(!motion.is_moving());
        motion.turn.snap_to(1.0);
        motion.turn.set_target(0.0);
        motion.is_busy = true;
        (0..200).for_each(|_| motion.tick(1.0 / 60.0));
        assert!(motion.turn.is_settled() && motion.is_moving());
        assert!((0.0..360.0).contains(&motion.spin));
        motion.is_busy = false;
        let turns = (0..200).take_while(|_| {
            motion.tick(1.0 / 60.0);
            motion.is_moving()
        });
        assert!(turns.count() < 75, "it only ends its turn");
        assert_eq!(motion.spin, 0.0);
    }

    #[test]
    fn the_texts_of_the_pages_fit() {
        let _live = live_test_lock();
        let _ole = OleGuard::new().unwrap();
        let mut renderer = Renderer::new().unwrap();
        for view in PAGES {
            let layout = Layout::new(EVERYTHING, &place(96, 1200, 1.0)).turned_to(view, 1.0);
            let foot = layout.card(Card::Foot).unwrap();
            let width = renderer.measure(view.foot().0, TextStyle::Label);
            assert!(width <= Painter::button_room(&foot, 1.0));
            let head = page::head(&layout.card(Card::Head).unwrap(), 1.0);
            assert!(renderer.measure(view.title(), TextStyle::Page) <= head.title.w);
        }
        let texts = wifi::tests::TEXTS.into_iter().chain(devices::TEXTS);
        for (text, room) in texts.chain(batteries::TEXTS) {
            let width = renderer.measure(text, TextStyle::Caption);
            assert!(width <= room, "{text}: {width} of {room}");
        }
    }

    fn status(wifi: Radio, name: Option<&str>, volume: Option<(f32, bool)>) -> SystemStatus {
        SystemStatus {
            wifi,
            bluetooth: wifi,
            network: name.map(|name| Network {
                name: name.to_owned(),
                signal: 2,
            }),
            volume: volume.map(|(level, muted)| Volume { level, muted }),
            ..SystemStatus::default()
        }
    }

    #[test]
    fn the_island_shows_the_state_of_the_system() {
        for (wifi, name, symbol) in [
            (Radio::On, Some("Home"), Symbol::Wifi(2)),
            (Radio::On, None, Symbol::Wifi(0)),
            (Radio::Off, None, Symbol::WifiOff),
            (Radio::Missing, None, Symbol::Wifi(0)),
        ] {
            assert_eq!(island_symbols(&status(wifi, name, None))[0], symbol);
        }
        for (volume, symbol) in [
            (None, Symbol::Volume(0)),
            (Some((0.7, true)), Symbol::VolumeMuted),
            (Some((0.0, false)), Symbol::Volume(0)),
            (Some((0.01, false)), Symbol::Volume(1)),
            (Some((0.33, false)), Symbol::Volume(1)),
            (Some((0.34, false)), Symbol::Volume(2)),
            (Some((0.66, false)), Symbol::Volume(2)),
            (Some((0.67, false)), Symbol::Volume(3)),
            (Some((1.0, false)), Symbol::Volume(3)),
        ] {
            let symbols = island_symbols(&status(Radio::On, None, volume));
            assert_eq!(symbols[1..], [symbol, Symbol::Sliders]);
        }
    }

    #[test]
    fn the_wifi_card_names_the_network() {
        for (wifi, name, detail) in [
            (Radio::On, Some("Home"), "Home"),
            (Radio::On, Some(""), "Connected"),
            (Radio::On, None, "Not connected"),
            (Radio::Off, None, "Off"),
            (Radio::Missing, None, "Not available"),
        ] {
            assert_eq!(wifi_detail(&status(wifi, name, None)), detail);
        }
    }

    #[test]
    fn switches_turn_to_the_other_state() {
        let mut status = status(Radio::On, None, Some((0.4, false)));
        status.bluetooth = Radio::Off;
        assert_eq!(Control::Wifi.change(&status), Some(Change::Wifi(false)));
        let on = Some(Change::Bluetooth(true));
        assert_eq!(Control::Bluetooth.change(&status), on);
        assert_eq!(Control::Mute.change(&status), Some(Change::Muted(true)));
        status.volume.as_mut().unwrap().muted = true;
        assert_eq!(Control::Mute.change(&status), Some(Change::Muted(false)));
        for control in [Control::Wifi, Control::Bluetooth, Control::Mute] {
            assert_eq!(
                control.change(&SystemStatus::default()),
                None,
                "nothing there"
            );
        }
        assert_eq!(Control::Lock.change(&status), None, "not a switch");
    }

    /// Without its blue, the filled part is white, and so is the page of a browser.
    #[test]
    fn a_muted_slider_has_an_edge_on_white() {
        let _live = live_test_lock();
        let _ole = OleGuard::new().unwrap();
        let mut renderer = Renderer::new().unwrap();
        let window = OverlayWindow::new(Surface::ControlCenter, Rc::default()).unwrap();
        let mut surface = renderer.create_surface(window.hwnd()).unwrap();
        let track = RectF::new(10.0, 17.0, 200.0, 6.0);
        for dpi in [96, 120, 144] {
            let scale = dpi as f32 / 96.0;
            let px = |dips: f32| (dips * scale) as u32;
            renderer
                .resize_surface(&mut surface, px(220.0), px(40.0), dpi)
                .unwrap();
            for value in [1.0, 0.6] {
                let frame = renderer.pixels(&surface, Ink::LIGHT, |canvas| {
                    Painter::new(canvas).track(&track, value, None, false);
                });
                let on_white = |x: f32, y: f32| {
                    let [_, light, _, alpha] = frame.at(x * scale, y);
                    255 - alpha + light
                };
                for x in [40.0, 100.0, 180.0] {
                    let edge = on_white(x, (track.y * scale).round());
                    let middle = on_white(x, track.center_y() * scale);
                    assert!(edge < 230 && middle > 240, "{edge}, {middle} at {x}");
                }
            }
        }
    }

    #[test]
    fn artwork_is_uploaded_once_and_only_while_it_is_shown() {
        let _live = live_test_lock();
        let _ole = OleGuard::new().unwrap();
        let mut renderer = Renderer::new().unwrap();
        let mut control_center = ControlCenter::new(Rc::default()).unwrap();
        let track = |hash| {
            Media::Track(Track {
                title: "Title".into(),
                subtitle: "Artist".into(),
                is_playing: true,
                artwork: Some(Artwork {
                    hash,
                    image: Arc::new(IconImage {
                        width: 2,
                        height: 2,
                        bgra: vec![255; 16],
                    }),
                }),
            })
        };
        let (status, place) = (SystemStatus::default(), place(96, 1200, 1.0));
        for hash in [1, 2] {
            let media = track(hash);
            let content = content(&status, Some(&media));
            if hash == 1 {
                control_center.show(&renderer, &place, &content).unwrap();
            }
            control_center.render(&mut renderer, &content).unwrap();
            assert_eq!(control_center.artwork, Some(hash));
            assert!(renderer.has_icon(ARTWORK_KEY));
        }
        control_center.hide(&mut renderer);
        assert!(!renderer.has_icon(ARTWORK_KEY));
    }

    /// The driver keeps some memory for the next time, but never more of it.
    #[test]
    fn opening_it_again_takes_no_more_video_memory() {
        let _live = live_test_lock();
        let _ole = OleGuard::new().unwrap();
        let mut renderer = Renderer::new().unwrap();
        let mut control_center = ControlCenter::new(Rc::default()).unwrap();
        let (status, place) = (SystemStatus::default(), place(96, 1200, 1.0));
        let content = content(&status, None);
        let mut open_and_close = |times: usize| {
            for _ in 0..times {
                control_center.show(&renderer, &place, &content).unwrap();
                control_center.render(&mut renderer, &content).unwrap();
                control_center.hide(&mut renderer);
            }
            renderer.trim();
            renderer.video_memory()
        };
        let first = open_and_close(2);
        let later = open_and_close(10);
        // Its two buffers alone have 0.8 MB.
        assert!(later < first + 2_000_000, "{first} bytes, then {later}");
    }

    #[test]
    fn a_closed_control_center_keeps_nothing_on_the_gpu() {
        let _live = live_test_lock();
        let _ole = OleGuard::new().unwrap();
        let mut renderer = Renderer::new().unwrap();
        let mut control_center = ControlCenter::new(Rc::default()).unwrap();
        let mut status = status(Radio::On, Some("Home"), Some((0.4, false)));
        for dpi in [96, 120, 144] {
            let place = place(dpi, 1200, 1.0);
            let mut content = content(&status, Some(&Media::Nothing));
            control_center.show(&renderer, &place, &content).unwrap();
            control_center.render(&mut renderer, &content).unwrap();
            let window = control_center.window();
            assert!(window.is_open() && window.has_gpu_resources());
            let (bounds, limit) = (window.bounds(), 240.0 * place.monitor.dpi_scale());
            assert!(bounds.top as f32 >= limit, "{bounds:?} at {dpi} dpi");
            // The window follows when a card goes away.
            content.media = None;
            control_center.render(&mut renderer, &content).unwrap();
            let lower = control_center.window().bounds();
            assert!(lower.top > bounds.top && lower.bottom == bounds.bottom);
            control_center.hide(&mut renderer);
            let window = control_center.window();
            assert!(!window.is_open() && !window.has_gpu_resources());
        }
        status.brightness = Brightness::Unsupported;
        let content = content(&status, None);
        control_center.render(&mut renderer, &content).unwrap();
        let window = control_center.window();
        assert!(
            !window.is_open() && !window.has_gpu_resources(),
            "stays closed"
        );
    }
}
