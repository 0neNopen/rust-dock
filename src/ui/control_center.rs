//! The Control Center: small glass cards above the dock.
//!
//! Between the cards, the desktop stays visible as it is. Each card has its own
//! pane of glass, and all of them share one window, one swap chain and one shadow.
//! Nothing of that exists while the Control Center is closed.

use std::rc::Rc;

use windows::core::Result;

use crate::core::control_state::{
    slider_value, Battery, Brightness, Change, Health, Radio, SystemStatus, Volume,
};
use crate::core::events::Surface;
use crate::core::geometry::RectF;
use crate::platform::media::{Media, Track};
use crate::platform::window::EventQueue;
use crate::ui::compositor::{Glass, Renderer, Rim, TextAlign};
use crate::ui::icons_vec::{Symbol, BATTERY_CELL, GRID};
use crate::ui::painter::Painter;
use crate::ui::popover::{Placement, PopoverWindow};
use crate::ui::theme;

/// The key of the artwork in the icon cache. No app has a key like this.
pub const ARTWORK_KEY: &str = "\0artwork";

/// Something in the Control Center that reacts to the pointer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Control {
    Screenshot,
    /// Opens the choices for a second display.
    Project,
    Settings,
    Wifi,
    /// Opens the list of networks.
    Networks,
    Bluetooth,
    BluetoothDevices,
    /// Keeps the display on.
    KeepAwake,
    Lock,
    Sleep,
    Previous,
    PlayPause,
    Next,
    Brightness,
    Mute,
    Volume,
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
        matches!(self, Self::Volume | Self::Brightness)
    }
}

/// What the user asks for with the pointer.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Command {
    Click(Control),
    Change(Change),
}

/// Everything that the cards show.
#[derive(Debug, Clone, Copy)]
pub struct Content<'a> {
    pub status: &'a SystemStatus,
    /// `None` on a PC without a battery.
    pub battery: Option<Battery>,
    /// `None` if the settings do not want a media card.
    pub media: Option<&'a Media>,
    pub keep_awake: bool,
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
        Some(Volume { muted: true, .. }) => Symbol::VolumeMuted,
        Some(Volume { level, .. }) => Symbol::Volume((level * 3.0).ceil().clamp(0.0, 3.0) as u8),
        None => Symbol::Volume(0),
    }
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
    Lock,
    Sleep,
    Media,
    Brightness,
    Volume,
    Battery,
}

/// The rows from top to bottom, with their heights. The cards of a row share its
/// width equally.
const ROWS: [(f32, &[Card]); 7] = [
    (36.0, &[Card::Screenshot, Card::Project]),
    (56.0, &[Card::Wifi, Card::Bluetooth]),
    (52.0, &[Card::KeepAwake, Card::Lock, Card::Sleep]),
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
            battery: content.battery.is_some(),
        }
    }

    fn include(self, card: Card) -> bool {
        match card {
            Card::Media => self.media,
            Card::Brightness => self.brightness,
            Card::Battery => self.battery,
            _ => true,
        }
    }
}

/// Where everything is, in window DIPs. The edges of the cards are on whole pixels.
#[derive(Debug, Default)]
struct Layout {
    modules: Modules,
    /// The scale of the dock, or less where the monitor is too low for that.
    scale: f32,
    width: f32,
    height: f32,
    cards: Vec<(Card, RectF)>,
    parts: Vec<(Control, RectF)>,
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
            }
            Card::Battery => {}
        }
    }

    fn card(&self, card: Card) -> Option<RectF> {
        let mut cards = self.cards.iter();
        cards.find(|(c, _)| *c == card).map(|(_, rect)| *rect)
    }

    fn hit_test(&self, x: f32, y: f32) -> Option<Control> {
        let mut parts = self.parts.iter();
        let part = parts.find(|(_, area)| area.contains(x, y));
        part.map(|(control, _)| *control)
    }

    /// The track of a slider.
    fn track(&self, control: Control) -> Option<RectF> {
        let card = match control {
            Control::Volume => Card::Volume,
            Control::Brightness => Card::Brightness,
            _ => return None,
        };
        self.card(card).map(|card| slider(&card, self.scale).track)
    }

    fn radius(&self, card: Card, rect: &RectF) -> f32 {
        match card {
            Card::Brightness | Card::Volume => rect.h / 2.0,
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
}

fn slider(card: &RectF, s: f32) -> SliderParts {
    const ICON: f32 = 20.0;
    const TRACK: f32 = 6.0;
    /// The knob reaches beyond the ends of the track.
    const REACH: f32 = 10.0;
    let (left, middle) = (card.x + 50.0 * s, card.center_y());
    let right = card.right() - 60.0 * s;
    let icon_x = card.x + 14.0 * s;
    let reach = REACH * s;
    SliderParts {
        icon: RectF::new(icon_x, middle - ICON / 2.0 * s, ICON * s, ICON * s),
        track: RectF::new(left, middle - TRACK / 2.0 * s, right - left, TRACK * s),
        value: RectF::new(card.right() - 50.0 * s, card.y, 36.0 * s, card.h),
        area: RectF::new(left, card.y, right - left, card.h).inset(-reach, 0.0),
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
    on: Control,
    x: f32,
}

/// The cards, and what the pointer does with them.
#[derive(Debug, Default)]
struct Panel {
    layout: Layout,
    hover: Option<Control>,
    press: Option<Press>,
}

impl Panel {
    fn press(&mut self, x: f32, y: f32) -> Option<Command> {
        let on = self.layout.hit_test(x, y)?;
        self.hover = Some(on);
        self.press = Some(Press { on, x });
        self.slide()
    }

    /// Returns whether something looks different, and what to do.
    fn moved(&mut self, x: f32, y: f32) -> (bool, Option<Command>) {
        if let Some(press) = self.press.as_mut().filter(|press| press.on.is_slider()) {
            press.x = x;
            return (true, self.slide());
        }
        let hover = self.layout.hit_test(x, y);
        (std::mem::replace(&mut self.hover, hover) != hover, None)
    }

    fn release(&mut self, x: f32, y: f32) -> Option<Command> {
        let press = self.press.take();
        self.hover = self.layout.hit_test(x, y);
        let on = press?.on;
        (self.hover == Some(on) && !on.is_slider()).then_some(Command::Click(on))
    }

    /// The pointer went away. Returns whether something looks different.
    fn left(&mut self) -> bool {
        self.hover.take().is_some()
    }

    fn cancel(&mut self) {
        self.press = None;
    }

    /// The value below a pointer that drags a slider.
    fn slide(&self) -> Option<Command> {
        let press = self.press?;
        let track = self.layout.track(press.on)?;
        let value = slider_value(press.x, track.x, track.w);
        Some(Command::Change(match press.on {
            Control::Brightness => Change::Brightness(value),
            _ => Change::Volume(value),
        }))
    }

    /// Where the knob of a slider is while it is dragged, from 0 to 1. Values are
    /// whole percents, but the knob moves as smoothly as the pointer.
    fn dragged(&self, control: Control) -> Option<f32> {
        let press = self.press.filter(|press| press.on == control)?;
        let track = self.layout.track(control)?;
        Some(((press.x - track.x) / track.w).clamp(0.0, 1.0))
    }
}

// ----- drawing ------------------------------------------------------------

/// Everything about a device that does not exist or has not answered yet.
const INACTIVE: f32 = 0.45;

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
        self.caption(caption, &text.inset(8.0 * s, 0.0), TextAlign::Center);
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
        let chevron = self.square(parts.more.center_x(), card.center_y(), 16.0);
        self.canvas
            .symbol(Symbol::Chevron, &chevron, self.ink.quiet);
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
        const KNOB: f32 = 16.0;
        let parts = slider(card, self.s);
        let ink = self.ink.primary;
        let faded = ink.with_alpha(ink.a * INACTIVE);
        let (x, y) = (parts.icon.center_x(), parts.icon.center_y());
        let icon = self.square(x, y, 20.0);
        let color = if value.is_some() { ink } else { faded };
        self.canvas.symbol(symbol, &icon, color);

        let track = parts.track;
        let radius = track.h / 2.0;
        self.canvas.recess(&track, radius);
        let Some(value) = value else {
            return;
        };
        let filled = track.w * knob.unwrap_or(value);
        let fill = RectF::new(track.x, track.y, filled, track.h);
        let color = if is_on { theme::ACCENT_BLUE } else { faded };
        if filled > 0.0 {
            self.canvas.fill(&fill, radius.min(filled / 2.0), color);
        }
        self.canvas
            .knob(track.x + filled, track.center_y(), KNOB * self.s);
        let percent = format!("{:.0}%", value * 100.0);
        let color = if is_on { ink } else { self.ink.quiet };
        self.label(&percent, &parts.value, TextAlign::Trailing, color);
    }

    fn battery(&mut self, card: &RectF, battery: Battery) {
        let s = self.s;
        let health = battery.health();
        let color = match health {
            Health::Charging => theme::ACCENT_GREEN,
            Health::Good => self.ink.primary,
            Health::Low => theme::ACCENT_AMBER,
            Health::Critical => theme::ACCENT_RED,
        };
        let text = format!("{}%", battery.percent);
        let (case, gap, bolt) = (24.0 * s, 6.0 * s, 14.0 * s);
        let bolt = if battery.plugged_in { bolt } else { 0.0 };
        let width = self.canvas.label_width(&text);
        let x = card.center_x() - (case + gap + width + bolt) / 2.0;
        let square = self.square(x + case / 2.0, card.center_y(), 24.0);
        self.canvas
            .symbol(Symbol::Battery, &square, self.ink.primary);
        let unit = square.w / GRID;
        let [left, top, full, height] = BATTERY_CELL;
        // Wide enough to show the color of a warning, also when nearly empty.
        let charge = (full * f32::from(battery.percent) / 100.0).max(2.8);
        let cell = RectF::new(
            square.x + left * unit,
            square.y + top * unit,
            charge * unit,
            height * unit,
        );
        self.canvas
            .fill(&cell, (1.2 * unit).min(cell.w / 2.0), color);
        let label = RectF::new(x + case + gap, card.y, width, card.h);
        self.label(&text, &label, TextAlign::Leading, self.ink.primary);
        if battery.plugged_in {
            let square = self.square(label.right() + bolt / 2.0 + s, card.center_y(), 14.0);
            self.canvas.symbol(Symbol::Bolt, &square, color);
        }
    }

    fn media(&mut self, card: &RectF, media: &Media, hover: Option<(Control, bool)>) {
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
            if let Some((_, is_pressed)) = hover.filter(|(on, _)| *on == control) {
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

impl Panel {
    /// The control under the pointer, and whether it is held down.
    fn active(&self) -> Option<(Control, bool)> {
        let hover = self.hover?;
        match self.press {
            Some(press) if press.on != hover => None,
            press => Some((hover, press.is_some())),
        }
    }

    fn draw(&self, painter: &mut Painter, glass: &[Glass], content: &Content) {
        let s = self.layout.scale;
        let active = self.active();
        let status = content.status;
        for ((card, rect), glass) in self.layout.cards.iter().zip(glass) {
            let on = |control| active.filter(|(hover, _)| *hover == control);
            let whole = match card {
                Card::Screenshot => on(Control::Screenshot),
                Card::Project => on(Control::Project),
                Card::Settings => on(Control::Settings),
                Card::Wifi => on(Control::Wifi),
                Card::Bluetooth => on(Control::Bluetooth),
                Card::KeepAwake => on(Control::KeepAwake),
                Card::Lock => on(Control::Lock),
                Card::Sleep => on(Control::Sleep),
                Card::Media | Card::Brightness | Card::Volume | Card::Battery => None,
            };
            if let Some((_, is_pressed)) = whole {
                painter.highlight(rect, glass.radius, is_pressed);
            }
            painter.canvas.glass(glass);
            let small = match card {
                Card::Wifi => on(Control::Networks),
                Card::Bluetooth => on(Control::BluetoothDevices),
                Card::Volume => on(Control::Mute),
                _ => None,
            };
            if let Some((control, is_pressed)) = small {
                let center = if control == Control::Mute {
                    slider(rect, s).icon.center_x()
                } else {
                    toggle(rect, s).more.center_x()
                };
                painter.highlight_circle(center, rect.center_y(), 28.0, is_pressed);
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
                Card::Lock => painter.tile(rect, Symbol::Lock, "Lock", false),
                Card::Sleep => painter.tile(rect, Symbol::Sleep, "Sleep", false),
                Card::Media => {
                    if let Some(media) = content.media {
                        painter.media(rect, media, active);
                    }
                }
                Card::Brightness => {
                    let value = match status.brightness {
                        Brightness::Level(level) => Some(level),
                        Brightness::Unknown | Brightness::Unsupported => None,
                    };
                    let knob = self.dragged(Control::Brightness);
                    painter.slider(rect, Symbol::Brightness, value, knob, true);
                }
                Card::Volume => {
                    let value = status.volume.map(|volume| volume.level);
                    let is_on = status.volume.is_some_and(|volume| !volume.muted);
                    let knob = self.dragged(Control::Volume);
                    painter.slider(rect, volume_symbol(status), value, knob, is_on);
                }
                Card::Battery => {
                    if let Some(battery) = content.battery {
                        painter.battery(rect, battery);
                    }
                }
            }
        }
    }
}

// ----- window -------------------------------------------------------------

pub struct ControlCenter {
    panel: Panel,
    /// Where it was opened. `None` while it is closed.
    place: Option<Placement>,
    /// The hash of the artwork in the icon cache.
    artwork: Option<u64>,
    window: PopoverWindow,
}

impl ControlCenter {
    pub fn new(queue: Rc<EventQueue>) -> Result<Self> {
        Ok(Self {
            panel: Panel::default(),
            place: None,
            artwork: None,
            window: PopoverWindow::new(Surface::ControlCenter, queue)?,
        })
    }

    pub fn window(&self) -> &PopoverWindow {
        &self.window
    }

    /// Opens the Control Center, or moves it. The caller renders it next.
    pub fn show(
        &mut self,
        renderer: &Renderer,
        place: &Placement,
        content: &Content,
    ) -> Result<()> {
        let layout = Layout::new(Modules::of(content), place);
        let rect = place.rect(layout.width, layout.height);
        let scaled = Placement {
            scale: layout.scale,
            ..*place
        };
        self.panel.layout = layout;
        self.place = Some(*place);
        self.window.open(renderer, &scaled, &rect)
    }

    pub fn hide(&mut self, renderer: &mut Renderer) {
        self.window.hide();
        self.panel = Panel::default();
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

    /// Returns whether something looks different.
    pub fn left(&mut self) -> bool {
        self.panel.left()
    }

    /// The pointer was taken away in the middle of a press.
    pub fn cancel(&mut self) {
        self.panel.cancel();
    }

    pub fn tick(&mut self, dt: f32) {
        self.window.tick(dt);
    }

    /// Draws a frame. Does nothing while the Control Center is closed.
    pub fn render(&mut self, renderer: &mut Renderer, content: &Content) -> Result<()> {
        let Some(place) = self.place else {
            return Ok(());
        };
        if self.panel.layout.modules != Modules::of(content) {
            self.show(renderer, &place, content)?;
        }
        self.upload_artwork(renderer, content.media)?;
        let panel = &self.panel;
        let tint = renderer.style().popover();
        let pane = |(card, rect): &(Card, RectF)| Glass {
            rect: *rect,
            radius: panel.layout.radius(*card, rect),
            tint,
            rim: Rim::Control,
        };
        let glass: Vec<Glass> = panel.layout.cards.iter().map(pane).collect();
        self.window.render(renderer, &glass, |canvas| {
            panel.draw(&mut Painter::new(canvas), &glass, content);
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::control_state::Network;
    use crate::platform::icons::IconImage;
    use crate::platform::media::Artwork;
    use crate::platform::{live_test_lock, OleGuard};
    use crate::ui::compositor::TextStyle;
    use crate::ui::popover::tests::place;
    use std::sync::Arc;

    /// On a PC without a battery.
    fn content<'a>(status: &'a SystemStatus, media: Option<&'a Media>) -> Content<'a> {
        Content {
            status,
            battery: None,
            media,
            keep_awake: true,
        }
    }

    const EVERYTHING: Modules = Modules {
        media: true,
        brightness: true,
        battery: true,
    };
    const CONTROLS: [Control; 16] = [
        Control::Screenshot,
        Control::Project,
        Control::Settings,
        Control::Wifi,
        Control::Networks,
        Control::Bluetooth,
        Control::BluetoothDevices,
        Control::KeepAwake,
        Control::Lock,
        Control::Sleep,
        Control::Previous,
        Control::PlayPause,
        Control::Next,
        Control::Brightness,
        Control::Mute,
        Control::Volume,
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
            assert_eq!(panel.dragged(control), Some(0.5));
            for (x, y, value) in [
                (track.x + track.w * 0.25, -900.0, 0.25),
                (-900.0, y, 0.0),
                (9000.0, y, 1.0),
            ] {
                assert_eq!(panel.moved(x, y), (true, slide(value)));
            }
            // The knob is exactly below the pointer, not at a whole percent.
            panel.moved(track.x + track.w * 0.3333, y);
            assert!((panel.dragged(control).unwrap() - 0.3333).abs() < 0.0001);
            assert_eq!(panel.release(9000.0, y), None, "the last value was sent");
            assert_eq!(panel.dragged(control), None);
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

    fn status(wifi: Radio, name: Option<&str>, volume: Option<(f32, bool)>) -> SystemStatus {
        SystemStatus {
            wifi,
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
