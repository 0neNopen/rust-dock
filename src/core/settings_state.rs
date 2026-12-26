//! What the settings window offers: its pages, and what each control does to the
//! settings. Everything about windows and pixels is elsewhere.

use crate::config::{
    format_rgb, parse_rgb, Choice, ClockStyle, Config, ControlPillStyle, TextColorMode,
    VisibilityMode, WebSearch,
};
use crate::core::events::Shortcut;

/// The most tint that glass can have.
const MAX_OPACITY: f32 = 0.85;

/// A complete look of the glass.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Preset {
    pub name: &'static str,
    pub tint: u32,
    pub opacity: f32,
    pub blur: f32,
    pub ink: TextColorMode,
}

pub const PRESETS: [Preset; 4] = [
    Preset {
        name: "Pure Clear",
        tint: 0x121218,
        opacity: 0.06,
        blur: 3.5,
        ink: TextColorMode::Auto,
    },
    Preset {
        name: "Simple Island Frost",
        tint: 0xFFFFFF,
        opacity: 0.18,
        blur: 4.5,
        ink: TextColorMode::Dark,
    },
    Preset {
        name: "Obsidian Glass",
        tint: 0x101016,
        opacity: 0.28,
        blur: 4.0,
        ink: TextColorMode::Light,
    },
    Preset {
        name: "Midnight Glass",
        tint: 0x1A2A4A,
        opacity: 0.22,
        blur: 4.0,
        ink: TextColorMode::Light,
    },
];

impl Preset {
    pub fn apply(&self, config: &mut Config) {
        config.glass_tint_rgb = self.tint;
        config.glass_opacity = self.opacity;
        config.glass_blur_dip = self.blur;
        config.text_color_mode = self.ink;
    }

    /// The preset that the glass has now, as an index.
    pub fn of(config: &Config) -> Option<usize> {
        PRESETS.iter().position(|preset| {
            preset.tint == config.glass_tint_rgb
                && preset.ink == config.text_color_mode
                // Less than one step of the slider.
                && (preset.opacity - config.glass_opacity).abs() < 0.006
                && (preset.blur - config.glass_blur_dip).abs() < 0.05
        })
    }
}

/// Tints that look good as glass. The first one is the default.
pub const SWATCHES: [(&str, u32); 9] = [
    ("Smoke", 0x121218),
    ("Graphite", 0x2C2C34),
    ("Midnight", 0x1A2A4A),
    ("Forest", 0x1C3A30),
    ("Wine", 0x40202C),
    ("Slate", 0x64748B),
    ("Sand", 0xE8DCC8),
    ("Rose", 0xEBCFD2),
    ("Frost", 0xFFFFFF),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Switch {
    /// Windows keeps this one, not the settings file.
    Autostart,
    HideTaskbar,
    DebugLog,
    Magnification,
    /// The ink follows the light behind the glass.
    AdaptiveContrast,
    ControlCenter,
    Tray,
    /// The battery on the dock, and its percentage.
    Battery,
    BatteryPercent,
    Clock,
    Clock24h,
    /// The date below the time.
    DockDate,
    Media,
    Launcher,
    /// Files and folders among the results of the launcher.
    FileSearch,
    /// What was copied last.
    Clipboard,
    /// What is chosen there goes into the app in front.
    AutoPaste,
    /// The launcher instead of Start.
    WinKey,
    /// The switcher of the dock instead of that of Windows.
    AltTab,
    /// A window flows into its icon on the dock.
    Minimize,
    /// The wave that music makes on the dock.
    AudioWave,
    /// The pill that shows what the Fn keys change.
    HardwareOsd,
}

impl Switch {
    pub const ALL: [Self; 22] = [
        Self::Autostart,
        Self::HideTaskbar,
        Self::DebugLog,
        Self::Magnification,
        Self::AdaptiveContrast,
        Self::ControlCenter,
        Self::Tray,
        Self::Battery,
        Self::BatteryPercent,
        Self::Clock,
        Self::Clock24h,
        Self::DockDate,
        Self::Media,
        Self::Launcher,
        Self::FileSearch,
        Self::Clipboard,
        Self::AutoPaste,
        Self::WinKey,
        Self::AltTab,
        Self::Minimize,
        Self::AudioWave,
        Self::HardwareOsd,
    ];

    fn field(self, config: &mut Config) -> Option<&mut bool> {
        Some(match self {
            Self::Autostart => return None,
            Self::HideTaskbar => &mut config.hide_windows_taskbar,
            Self::DebugLog => &mut config.debug_log,
            Self::Magnification => &mut config.magnification_enabled,
            Self::AdaptiveContrast => &mut config.adaptive_auto_contrast,
            Self::ControlCenter => &mut config.enable_control_center,
            Self::Tray => &mut config.show_tray_button,
            Self::Battery => &mut config.show_dock_battery,
            Self::BatteryPercent => &mut config.dock_battery_percent,
            Self::Clock => &mut config.show_clock,
            Self::Clock24h => &mut config.clock_24h,
            Self::DockDate => &mut config.show_dock_date,
            Self::Media => &mut config.control_center_media,
            Self::Launcher => &mut config.enable_launcher,
            Self::FileSearch => &mut config.launcher_search_files,
            Self::Clipboard => &mut config.enable_clipboard_history,
            Self::AutoPaste => &mut config.clipboard_auto_paste,
            Self::WinKey => &mut config.intercept_win_key,
            Self::AltTab => &mut config.replace_alt_tab,
            Self::Minimize => &mut config.minimize_animation,
            Self::AudioWave => &mut config.dock_audio_wave,
            Self::HardwareOsd => &mut config.show_hardware_osd,
        })
    }

    /// `None` if the settings do not know it.
    pub fn get(self, config: &Config) -> Option<bool> {
        self.field(&mut config.clone()).copied()
    }

    pub fn set(self, config: &mut Config, on: bool) {
        if let Some(field) = self.field(config) {
            *field = on;
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            Self::Autostart => "Start with Windows",
            Self::HideTaskbar => "Hide the Windows taskbar",
            Self::DebugLog => "Debug log",
            Self::Magnification => "Magnify icons under the pointer",
            Self::AdaptiveContrast => "Adaptive contrast",
            Self::ControlCenter => "Control Center",
            Self::Tray => "Button for hidden icons",
            Self::Battery => "Battery on the dock",
            Self::BatteryPercent => "Battery percentage",
            Self::Clock => "Clock and calendar",
            Self::Clock24h => "24-hour clock",
            Self::DockDate => "Show date on the dock",
            Self::Media => "Media card",
            Self::Launcher => "Launcher button on the dock",
            Self::FileSearch => "Find files and folders",
            Self::Clipboard => "Clipboard history",
            Self::AutoPaste => "Paste emoji and symbols at once",
            Self::WinKey => "Replace Windows key shortcuts",
            Self::AltTab => "Replace Alt+Tab",
            Self::Minimize => "Liquid minimize animation",
            Self::AudioWave => "Liquid music wave",
            Self::HardwareOsd => "Show what the Fn keys change",
        }
    }

    /// What is written below the title, in one or two smaller lines.
    pub fn note(self) -> Option<&'static str> {
        match self {
            Self::HideTaskbar => Some("A watchdog brings it back if rust-dock ever stops."),
            Self::DebugLog => Some("Writes rust-dock.log from the next start on."),
            Self::AdaptiveContrast => {
                Some("Auto turns dark above bright windows, and light above dark ones.")
            }
            Self::ControlCenter => {
                Some("Wi-Fi, volume and quick toggles on the Mini Control Island.")
            }
            Self::Tray => Some("Shows the tray icons that Windows hides."),
            Self::Battery => Some("Opens Battery & Power. Hidden on a PC without a battery."),
            Self::Media => Some("Off by default, because Nusa has media controls."),
            Self::FileSearch => Some("On the desktop, in Downloads and in Documents."),
            Self::Clipboard => Some(
                "Pinned texts, notes and pictures stay after restart (encrypted for your \
                 Windows account).\nUnpinned history stays only in memory.",
            ),
            Self::AutoPaste => {
                Some("For emoji, kaomoji and symbols. The Clipboard tab only copies.")
            }
            Self::WinKey => Some(
                "Replaces Win, Win+S, Win+X, Win+P, Win+A, Win+V and Win+Tab.\n\
                 Uses a keyboard hook; turn off if a game anti-cheat objects.",
            ),
            Self::AltTab => Some(
                "Replaces Alt+Tab with Clear Liquid Glass previews.\n\
                 Uses a keyboard hook; off in fullscreen games.",
            ),
            Self::Minimize => {
                Some("Windows flow into their icon on the dock, and out of it again.")
            }
            Self::AudioWave => Some("Rests in silence and while the battery is saved."),
            Self::HardwareOsd => {
                Some("Volume, microphone, brightness and radios, instead of the Windows pop-up.")
            }
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Slider {
    Scale,
    BottomMargin,
    /// The size of the icon under the pointer.
    Peak,
    Transparency,
    Blur,
}

impl Slider {
    pub const ALL: [Self; 5] = [
        Self::Scale,
        Self::BottomMargin,
        Self::Peak,
        Self::Transparency,
        Self::Blur,
    ];

    pub fn title(self) -> &'static str {
        match self {
            Self::Scale => "Size",
            Self::BottomMargin => "Bottom margin",
            Self::Peak => "Largest size",
            Self::Transparency => "Transparency",
            Self::Blur => "Blur",
        }
    }

    /// The limits, in the unit that the user sees.
    pub fn range(self) -> (f32, f32) {
        match self {
            Self::Scale => (70.0, 140.0),
            Self::BottomMargin => (0.0, 24.0),
            Self::Peak => (1.0, 1.6),
            Self::Transparency => (0.0, 100.0),
            Self::Blur => (2.0, 8.0),
        }
    }

    /// How many steps make one unit.
    fn steps_per_unit(self) -> f32 {
        match self {
            Self::Scale | Self::BottomMargin | Self::Transparency => 1.0,
            Self::Peak => 100.0,
            Self::Blur => 10.0,
        }
    }

    /// In the unit that the user sees.
    pub fn get(self, config: &Config) -> f32 {
        match self {
            Self::Scale => config.scale * 100.0,
            Self::BottomMargin => config.bottom_margin_dip,
            Self::Peak => config.magnification_scale,
            Self::Transparency => (1.0 - config.glass_opacity / MAX_OPACITY) * 100.0,
            Self::Blur => config.glass_blur_dip,
        }
    }

    /// Goes to the nearest step within the limits.
    pub fn set(self, config: &mut Config, value: f32) {
        if value.is_nan() {
            return;
        }
        let (min, max) = self.range();
        let steps = self.steps_per_unit();
        let value = (value.clamp(min, max) * steps).round() / steps;
        match self {
            Self::Scale => config.scale = value / 100.0,
            Self::BottomMargin => config.bottom_margin_dip = value,
            Self::Peak => config.magnification_scale = value,
            Self::Transparency => {
                let opacity = f64::from(MAX_OPACITY) * f64::from(100.0 - value) / 100.0;
                // As many digits as are written into the file.
                config.glass_opacity = ((opacity * 1000.0).round() / 1000.0) as f32;
            }
            Self::Blur => config.glass_blur_dip = value,
        }
    }

    /// Where the knob is, from 0 to 1.
    pub fn share(self, config: &Config) -> f32 {
        let (min, max) = self.range();
        ((self.get(config) - min) / (max - min)).clamp(0.0, 1.0)
    }

    pub fn set_share(self, config: &mut Config, share: f32) {
        let (min, max) = self.range();
        self.set(config, min + (max - min) * share.clamp(0.0, 1.0));
    }

    /// Moves the knob by some steps. Returns whether that was possible.
    pub fn nudge(self, config: &mut Config, steps: f32) -> bool {
        let before = config.clone();
        let step = 1.0 / self.steps_per_unit();
        self.set(config, self.get(config) + steps * step);
        *config != before
    }

    pub fn text(self, config: &Config) -> String {
        let value = self.get(config);
        match self {
            Self::Scale | Self::Transparency => format!("{value:.0}%"),
            Self::BottomMargin => format!("{value:.0}"),
            Self::Peak => format!("{value:.2}×"),
            Self::Blur => format!("{value:.1}"),
        }
    }
}

/// One of a few options.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pick {
    Visibility,
    Island,
    Ink,
    WebSearch,
    ClockStyle,
}

/// The index of a value among all values that its setting can have.
fn index_of<T: Choice>(value: T) -> usize {
    let mut names = T::NAMES.iter();
    names.position(|(_, known)| *known == value).unwrap_or(0)
}

fn choose<T: Choice>(setting: &mut T, index: usize) {
    if let Some((_, value)) = T::NAMES.get(index) {
        *setting = *value;
    }
}

impl Pick {
    pub const ALL: [Self; 5] = [
        Self::Visibility,
        Self::Island,
        Self::Ink,
        Self::WebSearch,
        Self::ClockStyle,
    ];

    pub fn title(self) -> &'static str {
        match self {
            Self::Visibility => "Visibility",
            Self::Island => "Control island",
            Self::Ink => "Text and icons",
            Self::WebSearch => "Search the web with",
            Self::ClockStyle => "Clock style",
        }
    }

    /// In the order of the values of the setting.
    pub fn labels(self) -> &'static [&'static str] {
        match self {
            Self::Visibility => &["Dodge", "Auto-Hide", "Always"],
            Self::Island => &["Attached", "Detached"],
            Self::Ink => &["Auto", "Dark", "Light"],
            Self::WebSearch => &["Google", "Bing", "DuckDuckGo", "Off"],
            Self::ClockStyle => &["Clean", "Pixel Matrix", "Flip Glass"],
        }
    }

    pub fn get(self, config: &Config) -> usize {
        match self {
            Self::Visibility => index_of::<VisibilityMode>(config.visibility_mode),
            Self::Island => index_of::<ControlPillStyle>(config.control_pill_style),
            Self::Ink => index_of::<TextColorMode>(config.text_color_mode),
            Self::WebSearch => index_of::<WebSearch>(config.launcher_web_search),
            Self::ClockStyle => index_of::<ClockStyle>(config.calendar_clock_style),
        }
    }

    /// Ignores an option that does not exist.
    pub fn set(self, config: &mut Config, index: usize) {
        match self {
            Self::Visibility => choose(&mut config.visibility_mode, index),
            Self::Island => choose(&mut config.control_pill_style, index),
            Self::Ink => choose(&mut config.text_color_mode, index),
            Self::WebSearch => choose(&mut config.launcher_web_search, index),
            Self::ClockStyle => choose(&mut config.calendar_clock_style, index),
        }
    }

    /// What the chosen option means.
    pub fn note(self, config: &Config) -> Option<&'static str> {
        Some(match self {
            Self::Visibility => match config.visibility_mode {
                VisibilityMode::DodgeActive => "Hides while a window covers it.",
                VisibilityMode::AutoHide => "Hides until the pointer touches the edge.",
                VisibilityMode::AlwaysVisible => "Hides only in full screen.",
            },
            Self::ClockStyle => "Shown on the dock and in the calendar.",
            Self::Island | Self::Ink | Self::WebSearch => return None,
        })
    }
}

/// The text of a hotkey in the settings. It is empty without one.
pub fn hotkey(config: &Config, shortcut: Shortcut) -> &str {
    match shortcut {
        Shortcut::PowerMenu => &config.power_menu_hotkey,
        Shortcut::Launcher => &config.launcher_hotkey,
        Shortcut::Project => &config.project_hotkey,
        Shortcut::Clipboard => &config.clipboard_hotkey,
        Shortcut::Overview => &config.overview_hotkey,
    }
}

fn hotkey_mut(config: &mut Config, shortcut: Shortcut) -> &mut String {
    match shortcut {
        Shortcut::PowerMenu => &mut config.power_menu_hotkey,
        Shortcut::Launcher => &mut config.launcher_hotkey,
        Shortcut::Project => &mut config.project_hotkey,
        Shortcut::Clipboard => &mut config.clipboard_hotkey,
        Shortcut::Overview => &mut config.overview_hotkey,
    }
}

pub fn hotkey_title(shortcut: Shortcut) -> &'static str {
    match shortcut {
        Shortcut::PowerMenu => "Power menu",
        Shortcut::Launcher => "Launcher",
        Shortcut::Project => "Project to a display",
        Shortcut::Clipboard => "Show clipboard, emoji and symbols",
        Shortcut::Overview => "Window overview",
    }
}

/// The hotkeys to go back to when they are switched on again.
#[derive(Debug)]
pub struct Hotkeys([String; Shortcut::ALL.len()]);

impl Hotkeys {
    pub fn of(config: &Config) -> Self {
        let default = Config::default();
        Self(Shortcut::ALL.map(|shortcut| {
            let text = hotkey(config, shortcut);
            let is_off = text.trim().is_empty();
            let text = if is_off {
                hotkey(&default, shortcut)
            } else {
                text
            };
            text.to_owned()
        }))
    }

    fn last(&mut self, shortcut: Shortcut) -> &mut String {
        let index = Shortcut::ALL.iter().position(|known| *known == shortcut);
        &mut self.0[index.unwrap_or(0)]
    }

    pub fn set(&mut self, config: &mut Config, shortcut: Shortcut, text: String) {
        self.last(shortcut).clone_from(&text);
        *hotkey_mut(config, shortcut) = text;
    }

    pub fn switch(&mut self, config: &mut Config, shortcut: Shortcut, on: bool) {
        let text = if on {
            self.last(shortcut).clone()
        } else {
            String::new()
        };
        *hotkey_mut(config, shortcut) = text;
    }
}

/// A field for a color like `#121218`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HexField {
    text: String,
    /// What is typed next replaces everything.
    is_selected: bool,
}

impl HexField {
    pub fn of(rgb: u32) -> Self {
        Self {
            text: format_rgb(rgb),
            is_selected: true,
        }
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn is_selected(&self) -> bool {
        self.is_selected
    }

    /// `None` while digits are missing.
    pub fn color(&self) -> Option<u32> {
        parse_rgb(&self.text)
    }

    pub fn select_all(&mut self) {
        self.is_selected = true;
    }

    /// Takes hexadecimal digits, typed or pasted. Returns whether it did.
    pub fn insert(&mut self, text: &str) -> bool {
        const LENGTH: usize = "#RRGGBB".len();
        let digits = text.trim().trim_start_matches('#').to_ascii_uppercase();
        if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
            return false;
        }
        if std::mem::take(&mut self.is_selected) {
            self.text.truncate(1);
        }
        let room = LENGTH.saturating_sub(self.text.len()).min(digits.len());
        self.text.push_str(&digits[..room]);
        room > 0
    }

    /// Removes the last digit, or everything that is selected.
    pub fn delete(&mut self) -> bool {
        let keep = if std::mem::take(&mut self.is_selected) {
            1
        } else {
            self.text.len().saturating_sub(1).max(1)
        };
        let is_new = keep < self.text.len();
        self.text.truncate(keep);
        is_new
    }
}

/// One line of a page.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Row {
    Switch(Switch),
    Slider(Slider),
    Pick(Pick),
    Presets,
    Tint,
    Hotkey(Shortcut),
    /// Opens the folder of `config.toml`.
    Folder,
    /// Restores `Config::default()`.
    Reset,
}

impl Row {
    /// Whether it has any effect with these settings.
    pub fn is_enabled(self, config: &Config) -> bool {
        match self {
            Self::Slider(Slider::Peak) => config.magnification_enabled,
            Self::Switch(Switch::AdaptiveContrast) => config.text_color_mode == TextColorMode::Auto,
            Self::Switch(Switch::BatteryPercent) => config.show_dock_battery,
            Self::Switch(Switch::Clock24h | Switch::DockDate) | Self::Pick(Pick::ClockStyle) => {
                config.show_clock
            }
            Self::Switch(Switch::Media) => config.enable_control_center,
            Self::Hotkey(Shortcut::Clipboard) | Self::Switch(Switch::AutoPaste) => {
                config.enable_clipboard_history
            }
            Self::Reset => *config != Config::default(),
            _ => true,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Tab {
    #[default]
    General,
    Dock,
    Appearance,
    ControlCenter,
    Launcher,
}

impl Tab {
    pub const ALL: [Self; 5] = [
        Self::General,
        Self::Dock,
        Self::Appearance,
        Self::ControlCenter,
        Self::Launcher,
    ];

    pub fn title(self) -> &'static str {
        match self {
            Self::General => "General",
            Self::Dock => "Dock",
            Self::Appearance => "Appearance",
            Self::ControlCenter => "Control Center & Clock",
            Self::Launcher => "Launcher & Hotkeys",
        }
    }

    /// What can be done on the page, in one line.
    pub fn subtitle(self) -> &'static str {
        match self {
            Self::General => "Manage startup, the Windows taskbar, and the settings file.",
            Self::Dock => "Set visibility, size, position, and motion.",
            Self::Appearance => "Tune glass clarity, blur, tint, and contrast live.",
            Self::ControlCenter => "Choose what the island beside the dock shows.",
            Self::Launcher => "Choose what the launcher finds, and set the global hotkeys.",
        }
    }

    /// The rows of the page, in groups that belong together.
    pub fn cards(self) -> &'static [&'static [Row]] {
        match self {
            Self::General => &[
                &[
                    Row::Switch(Switch::Autostart),
                    Row::Switch(Switch::HideTaskbar),
                ],
                &[Row::Switch(Switch::DebugLog), Row::Folder, Row::Reset],
            ],
            Self::Dock => &[
                &[Row::Pick(Pick::Visibility), Row::Pick(Pick::Island)],
                &[
                    Row::Slider(Slider::Scale),
                    Row::Slider(Slider::BottomMargin),
                ],
                &[
                    Row::Switch(Switch::Magnification),
                    Row::Slider(Slider::Peak),
                ],
                &[
                    Row::Switch(Switch::Minimize),
                    Row::Switch(Switch::AudioWave),
                ],
            ],
            Self::Appearance => &[
                &[Row::Presets],
                &[Row::Slider(Slider::Transparency), Row::Slider(Slider::Blur)],
                &[
                    Row::Tint,
                    Row::Pick(Pick::Ink),
                    Row::Switch(Switch::AdaptiveContrast),
                ],
            ],
            Self::ControlCenter => &[
                &[
                    Row::Switch(Switch::ControlCenter),
                    Row::Switch(Switch::Media),
                ],
                &[Row::Switch(Switch::Tray), Row::Switch(Switch::HardwareOsd)],
                &[
                    Row::Switch(Switch::Battery),
                    Row::Switch(Switch::BatteryPercent),
                ],
                &[
                    Row::Switch(Switch::Clock),
                    Row::Switch(Switch::Clock24h),
                    Row::Pick(Pick::ClockStyle),
                    Row::Switch(Switch::DockDate),
                ],
            ],
            Self::Launcher => &[
                &[
                    Row::Switch(Switch::Launcher),
                    Row::Pick(Pick::WebSearch),
                    Row::Switch(Switch::FileSearch),
                ],
                &[
                    Row::Hotkey(Shortcut::Launcher),
                    Row::Hotkey(Shortcut::PowerMenu),
                    Row::Hotkey(Shortcut::Project),
                    Row::Hotkey(Shortcut::Overview),
                ],
                &[
                    Row::Switch(Switch::Clipboard),
                    Row::Hotkey(Shortcut::Clipboard),
                    Row::Switch(Switch::AutoPaste),
                ],
                &[Row::Switch(Switch::WinKey), Row::Switch(Switch::AltTab)],
            ],
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_page_says_what_it_is_for() {
        let lines = Tab::ALL.map(Tab::subtitle);
        assert_eq!(
            lines[2],
            "Tune glass clarity, blur, tint, and contrast live."
        );
        for (index, line) in lines.iter().enumerate() {
            assert!(line.ends_with('.') && line.len() < 70, "{line}");
            assert!(!lines[..index].contains(line), "{line}");
        }
    }

    #[test]
    fn the_presets_are_the_documented_ones() {
        let expected = [
            ("Pure Clear", 0x121218, 0.06, 3.5, TextColorMode::Auto),
            (
                "Simple Island Frost",
                0xFFFFFF,
                0.18,
                4.5,
                TextColorMode::Dark,
            ),
            ("Obsidian Glass", 0x101016, 0.28, 4.0, TextColorMode::Light),
            ("Midnight Glass", 0x1A2A4A, 0.22, 4.0, TextColorMode::Light),
        ];
        for (preset, (name, tint, opacity, blur, ink)) in PRESETS.iter().zip(expected) {
            assert_eq!(preset.name, name);
            let mut config = Config {
                scale: 1.1,
                ..Config::default()
            };
            preset.apply(&mut config);
            let wanted = Config {
                scale: 1.1,
                glass_tint_rgb: tint,
                glass_opacity: opacity,
                glass_blur_dip: blur,
                text_color_mode: ink,
                ..Config::default()
            };
            assert_eq!(config, wanted, "{name} changes nothing else");
        }
        assert_eq!(Preset::of(&Config::default()), Some(0));
    }

    #[test]
    fn a_preset_is_recognized_until_something_is_changed() {
        for (index, preset) in PRESETS.iter().enumerate() {
            let mut config = Config::default();
            preset.apply(&mut config);
            assert_eq!(Preset::of(&config), Some(index));
            // Also after it was written to the file and read again.
            let lines = config.entries().into_iter();
            let text: String = lines
                .map(|(key, value)| format!("{key} = {value}\n"))
                .collect();
            assert_eq!(Preset::of(&Config::parse(&text).unwrap()), Some(index));
            // And after its values went through the sliders.
            for slider in [Slider::Transparency, Slider::Blur] {
                let shown = slider.get(&config);
                slider.set(&mut config, shown);
            }
            assert_eq!(Preset::of(&config), Some(index), "{}", preset.name);
            Slider::Blur.set(&mut config, 7.0);
            assert_eq!(Preset::of(&config), None);
        }
    }

    #[test]
    fn transparency_is_the_opposite_of_the_tint() {
        let mut config = Config::default();
        for (percent, opacity) in [(0.0, 0.85), (100.0, 0.0), (50.0, 0.425), (93.0, 0.06)] {
            Slider::Transparency.set(&mut config, percent);
            assert!((config.glass_opacity - opacity).abs() < 1e-6, "{percent}");
        }
        assert_eq!(Slider::Transparency.text(&Config::default()), "93%");
        // Every percent survives the way into the file and back.
        for percent in 0..=100 {
            Slider::Transparency.set(&mut config, percent as f32);
            let entries = config.entries();
            let entry = entries.iter().find(|(key, _)| *key == "glass_opacity");
            config.glass_opacity = entry.unwrap().1.parse().unwrap();
            let expected = format!("{percent}%");
            assert_eq!(Slider::Transparency.text(&config), expected);
        }
    }

    #[test]
    fn sliders_stay_within_the_limits_of_the_settings() {
        for slider in Slider::ALL {
            let (min, max) = slider.range();
            for share in [-1.0, 0.0, 0.31, 0.5, 1.0, 9.0, f32::NAN] {
                let mut config = Config::default();
                slider.set_share(&mut config, share);
                let value = slider.get(&config);
                assert!(
                    value >= min - 1e-3 && value <= max + 1e-3,
                    "{slider:?}: {value}"
                );
                // The file accepts it as it is.
                let lines = config.entries().into_iter();
                let text: String = lines
                    .map(|(key, value)| format!("{key} = {value}\n"))
                    .collect();
                let read = Config::parse(&text).unwrap();
                assert!(
                    (slider.get(&read) - value).abs() < 0.06,
                    "{slider:?}: {value}"
                );
            }
            let mut config = Config::default();
            slider.set_share(&mut config, 0.0);
            assert_eq!(slider.share(&config), 0.0);
            assert!(!slider.nudge(&mut config, -1.0), "it is at its end");
            assert!(slider.nudge(&mut config, 1.0));
            assert!(slider.share(&config) > 0.0 && slider.share(&config) < 0.05);
            slider.set_share(&mut config, 1.0);
            assert_eq!(slider.share(&config), 1.0);
        }
    }

    #[test]
    fn sliders_show_the_value_that_people_expect() {
        let config = Config::default();
        let texts = Slider::ALL.map(|slider| slider.text(&config));
        assert_eq!(texts, ["88%", "6", "1.32×", "93%", "3.5"]);
        // They stop at whole steps.
        let mut config = config;
        Slider::Scale.set_share(&mut config, 0.4242);
        assert_eq!(config.scale, 1.0);
        Slider::BottomMargin.set_share(&mut config, 0.51);
        assert_eq!(config.bottom_margin_dip, 12.0);
        Slider::Peak.set_share(&mut config, 0.501);
        assert_eq!(config.magnification_scale, 1.3);
        Slider::Blur.set_share(&mut config, 0.333);
        assert_eq!(config.glass_blur_dip, 4.0);
    }

    #[test]
    fn every_switch_turns_its_own_setting() {
        let mut changed = Vec::new();
        for switch in Switch::ALL {
            let mut config = Config::default();
            let Some(before) = switch.get(&config) else {
                assert_eq!(switch, Switch::Autostart, "Windows keeps that one");
                continue;
            };
            switch.set(&mut config, !before);
            assert_eq!(switch.get(&config), Some(!before));
            let changes = config.changes_since(&Config::default());
            assert_eq!(changes.len(), 1, "{switch:?}");
            changed.push(changes[0].0);
        }
        changed.sort();
        changed.dedup();
        assert_eq!(changed.len(), Switch::ALL.len() - 1);
    }

    #[test]
    fn every_option_can_be_chosen() {
        for pick in Pick::ALL {
            let labels = pick.labels();
            assert!((2..=4).contains(&labels.len()));
            for index in 0..labels.len() {
                let mut config = Config::default();
                pick.set(&mut config, index);
                assert_eq!(pick.get(&config), index, "{pick:?}");
            }
            let mut config = Config::default();
            let before = pick.get(&config);
            pick.set(&mut config, 99);
            assert_eq!(pick.get(&config), before);
        }
        assert_eq!(Pick::Visibility.labels(), ["Dodge", "Auto-Hide", "Always"]);
        assert_eq!(Pick::Ink.labels(), ["Auto", "Dark", "Light"]);
        assert_eq!(Pick::Island.labels(), ["Attached", "Detached"]);
        let clocks = ["Clean", "Pixel Matrix", "Flip Glass"];
        assert_eq!(Pick::ClockStyle.labels(), clocks);
        // It is not only in the calendar any more.
        assert_eq!(Pick::ClockStyle.title(), "Clock style");
        let note = Pick::ClockStyle.note(&Config::default());
        assert_eq!(note, Some("Shown on the dock and in the calendar."));
    }

    /// A setting that has no control can only be found by reading the file.
    #[test]
    fn every_setting_has_a_control() {
        let mut config = Config::default();
        let rows = Tab::ALL.into_iter().flat_map(|tab| tab.cards()).copied();
        for row in rows.flatten() {
            match row {
                Row::Switch(switch) => {
                    if let Some(on) = switch.get(&config) {
                        switch.set(&mut config, !on);
                    }
                }
                Row::Slider(slider) => slider.set_share(&mut config, 0.77),
                Row::Pick(pick) => pick.set(&mut config, 1),
                Row::Tint => config.glass_tint_rgb = SWATCHES[3].1,
                Row::Hotkey(shortcut) => *hotkey_mut(&mut config, *shortcut) = "Alt+F9".into(),
                Row::Presets | Row::Folder | Row::Reset => {}
            }
        }
        let missing: Vec<_> = Config::default().changes_since(&config);
        assert_eq!(
            missing.len(),
            Config::default().entries().len(),
            "{missing:?}"
        );
    }

    #[test]
    fn a_control_without_effect_is_disabled() {
        let default = Config::default();
        let is_enabled = |row: Row, config: &Config| row.is_enabled(config);
        let peak = Row::Slider(Slider::Peak);
        let media = Row::Switch(Switch::Media);
        let format = Row::Switch(Switch::Clock24h);
        let style = Row::Pick(Pick::ClockStyle);
        let date = Row::Switch(Switch::DockDate);
        let percent = Row::Switch(Switch::BatteryPercent);
        let contrast = Row::Switch(Switch::AdaptiveContrast);
        let clipboard = Row::Hotkey(Shortcut::Clipboard);
        let paste = Row::Switch(Switch::AutoPaste);
        let depending = [
            peak, media, format, style, date, percent, contrast, clipboard, paste,
        ];
        for row in depending {
            assert!(is_enabled(row, &default));
        }
        let off = Config {
            magnification_enabled: false,
            enable_control_center: false,
            show_clock: false,
            show_dock_battery: false,
            enable_clipboard_history: false,
            text_color_mode: TextColorMode::Dark,
            ..default
        };
        for row in depending {
            assert!(!is_enabled(row, &off), "{row:?}");
        }
        assert!(is_enabled(Row::Switch(Switch::Clock), &off));
    }

    #[test]
    fn a_hotkey_comes_back_when_it_is_switched_on_again() {
        let mut config = Config {
            power_menu_hotkey: "Ctrl+Alt+K".into(),
            project_hotkey: String::new(),
            ..Config::default()
        };
        let mut hotkeys = Hotkeys::of(&config);
        for (shortcut, text) in [
            (Shortcut::PowerMenu, "Ctrl+Alt+K"),
            (Shortcut::Launcher, "Alt+Space"),
            // It was off from the beginning.
            (Shortcut::Project, "Alt+P"),
            (Shortcut::Overview, "Alt+`"),
        ] {
            hotkeys.switch(&mut config, shortcut, false);
            assert_eq!(hotkey(&config, shortcut), "");
            hotkeys.switch(&mut config, shortcut, true);
            assert_eq!(hotkey(&config, shortcut), text);
        }
        hotkeys.set(&mut config, Shortcut::Launcher, "Win+F7".into());
        hotkeys.switch(&mut config, Shortcut::Launcher, false);
        hotkeys.switch(&mut config, Shortcut::Launcher, true);
        assert_eq!(config.launcher_hotkey, "Win+F7");
    }

    #[test]
    fn a_color_is_typed_digit_by_digit() {
        let mut field = HexField::of(0x121218);
        assert_eq!(field.text(), "#121218");
        // The first character replaces everything, like in an address bar.
        for (c, text, color) in [
            ('f', "#F", None),
            ('x', "#F", None),
            ('#', "#F", None),
            ('0', "#F0", None),
            ('A', "#F0A", None),
            ('1', "#F0A1", None),
            ('2', "#F0A12", None),
            ('3', "#F0A123", Some(0xF0A123)),
            ('4', "#F0A123", Some(0xF0A123)),
        ] {
            field.insert(&c.to_string());
            assert_eq!((field.text(), field.color()), (text, color), "{c}");
        }
        assert!(field.delete());
        assert_eq!((field.text(), field.color()), ("#F0A12", None));
        field.select_all();
        assert!(field.insert(" #aabbcc\n"));
        assert_eq!((field.text(), field.color()), ("#AABBCC", Some(0xAABBCC)));
        field.select_all();
        assert!(field.insert("0A84FF"), "also without the sign");
        assert_eq!(field.color(), Some(0x0A84FF));
        field.select_all();
        assert!(field.delete());
        assert_eq!(field.text(), "#");
        assert!(!field.delete());
        assert!(!field.insert("rot"));
    }

    #[test]
    fn swatches_are_restrained() {
        for (name, rgb) in SWATCHES {
            assert!(!name.is_empty());
            let [r, g, b] = [rgb >> 16, rgb >> 8, rgb].map(|c| (c & 0xFF) as f32 / 255.0);
            let (max, min) = (r.max(g).max(b), r.min(g).min(b));
            let is_dark = max < 0.4;
            assert!(is_dark || (max - min) / max < 0.5, "{name} is a neon color");
        }
        assert_eq!(SWATCHES[0].1, Config::default().glass_tint_rgb);
        assert!(PRESETS.iter().skip(1).all(|p| p.tint != SWATCHES[0].1));
    }
}
