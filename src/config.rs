//! Human-edited settings in `%APPDATA%\rust-dock\config.toml`.
//!
//! The file belongs to the user. It is never rewritten as a whole: a corrupted
//! file is left untouched and the defaults are used, and a tray toggle edits
//! only the one line it changes.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use crate::ui::theme;

pub const DATA_DIR_NAME: &str = "rust-dock";

const TEMPLATE: &str = r##"# rust-dock settings. Use "Reload Config" in the tray menu after editing.

# Overall dock size, 0.70 to 1.40.
scale = 0.88

# Space below the dock, 0.0 to 24.0. Above a visible Windows taskbar it is at
# least 10.
bottom_margin_dip = 6.0

# "dodge_active", "auto_hide" or "always_visible".
visibility_mode = "dodge_active"

# Icon growth under the cursor, 1.0 to 1.6. A row of few icons has less room
# for it, because their gaps stay narrow.
magnification_enabled = true
magnification_scale = 1.32

# Glass: density of the tint, 0.0 (clear, only blurred) to 0.85 (dense), blur
# behind it, 2.0 (crisp) to 8.0 (soft), and color of the tint.
glass_opacity = 0.06
glass_blur_dip = 3.5
glass_tint_rgb = "#121218"

# Color of text and symbols on the glass: "light", "dark", or "auto", which is
# dark on a bright and dense tint.
text_color_mode = "auto"

# The launcher symbol at the left end of the dock, and its hotkey.
enable_launcher = true
launcher_hotkey = "Alt+Space"

# Opens the power menu, like a right click on the launcher symbol. Windows keeps
# Win+X for itself. "" for no hotkey.
power_menu_hotkey = "Alt+X"

# The island on the right side: "detached" from the dock or "attached" to it.
# It holds up to three buttons: the hidden tray icons, the Control Center with
# Wi-Fi and volume, and the clock with the calendar.
control_pill_style = "detached"
show_tray_button = true
enable_control_center = true
show_clock = true
clock_24h = true

# Media controls in the Control Center. Nusa has its own.
control_center_media = false

# Hides the Windows taskbar while rust-dock runs. A watchdog restores it.
hide_windows_taskbar = false

# Writes rust-dock.log next to this file.
debug_log = false
"##;

/// A setting with a fixed set of values, each with its name in the file.
pub trait Choice: Copy + PartialEq + 'static {
    const NAMES: &'static [(&'static str, Self)];

    fn as_str(self) -> &'static str {
        let mut names = Self::NAMES.iter();
        names.find(|(_, v)| *v == self).map_or("", |(name, _)| name)
    }

    fn parse(text: &str) -> Option<Self> {
        let mut names = Self::NAMES.iter();
        names.find(|(name, _)| *name == text).map(|(_, v)| *v)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum VisibilityMode {
    #[default]
    DodgeActive,
    AutoHide,
    AlwaysVisible,
}

impl Choice for VisibilityMode {
    const NAMES: &'static [(&'static str, Self)] = &[
        ("dodge_active", Self::DodgeActive),
        ("auto_hide", Self::AutoHide),
        ("always_visible", Self::AlwaysVisible),
    ];
}

/// The color of text and symbols on the glass.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TextColorMode {
    #[default]
    Auto,
    Dark,
    Light,
}

impl Choice for TextColorMode {
    const NAMES: &'static [(&'static str, Self)] = &[
        ("auto", Self::Auto),
        ("dark", Self::Dark),
        ("light", Self::Light),
    ];
}

/// Where the Mini Control & Status Island is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ControlPillStyle {
    /// A pill of its own, right of the dock.
    #[default]
    Detached,
    /// The right end of the dock, behind a divider.
    Attached,
}

impl Choice for ControlPillStyle {
    const NAMES: &'static [(&'static str, Self)] =
        &[("detached", Self::Detached), ("attached", Self::Attached)];
}

/// Reads a color like `#121218`.
pub fn parse_rgb(text: &str) -> Option<u32> {
    let digits = text.strip_prefix('#')?;
    if digits.len() != 6 || !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    u32::from_str_radix(digits, 16).ok()
}

pub fn format_rgb(rgb: u32) -> String {
    format!("#{:06X}", rgb & 0xFF_FFFF)
}

#[derive(Debug, Clone, PartialEq)]
pub struct Config {
    pub scale: f32,
    pub bottom_margin_dip: f32,
    pub visibility_mode: VisibilityMode,
    pub magnification_enabled: bool,
    pub magnification_scale: f32,
    pub glass_opacity: f32,
    pub glass_blur_dip: f32,
    /// `0xRRGGBB`.
    pub glass_tint_rgb: u32,
    pub text_color_mode: TextColorMode,
    pub enable_launcher: bool,
    pub launcher_hotkey: String,
    pub power_menu_hotkey: String,
    pub control_pill_style: ControlPillStyle,
    pub show_tray_button: bool,
    pub enable_control_center: bool,
    pub show_clock: bool,
    pub clock_24h: bool,
    pub control_center_media: bool,
    pub hide_windows_taskbar: bool,
    pub debug_log: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            scale: 0.88,
            bottom_margin_dip: theme::DOCK_BOTTOM_MARGIN,
            visibility_mode: VisibilityMode::default(),
            magnification_enabled: true,
            magnification_scale: 1.32,
            glass_opacity: theme::GLASS_TINT_DARK.a,
            glass_blur_dip: theme::BACKDROP_BLUR,
            glass_tint_rgb: theme::GLASS_TINT_RGB,
            text_color_mode: TextColorMode::default(),
            enable_launcher: true,
            launcher_hotkey: "Alt+Space".into(),
            power_menu_hotkey: "Alt+X".into(),
            control_pill_style: ControlPillStyle::default(),
            show_tray_button: true,
            enable_control_center: true,
            show_clock: true,
            clock_24h: true,
            control_center_media: false,
            hide_windows_taskbar: false,
            debug_log: false,
        }
    }
}

impl Config {
    /// Parses `text`. A key with a wrong type or an unknown value falls back to
    /// its own default, so that one typo does not reset the whole file.
    pub fn parse(text: &str) -> Result<Self, String> {
        fn choice<T: Choice>(text: Option<&str>, default: T) -> T {
            text.and_then(T::parse).unwrap_or(default)
        }
        let table: toml::Table = text.parse().map_err(|e: toml::de::Error| e.to_string())?;
        let defaults = Self::default();
        let number = |key: &str, default: f32, min: f32, max: f32| {
            let value = match table.get(key) {
                Some(toml::Value::Float(v)) => *v as f32,
                Some(toml::Value::Integer(v)) => *v as f32,
                _ => default,
            };
            if value.is_finite() {
                value.clamp(min, max)
            } else {
                default
            }
        };
        let flag = |key: &str, default: bool| {
            table
                .get(key)
                .and_then(toml::Value::as_bool)
                .unwrap_or(default)
        };
        let string = |key: &str| table.get(key).and_then(toml::Value::as_str);
        let text = |key: &str, default: String| string(key).map_or(default, str::to_owned);
        Ok(Self {
            scale: number("scale", defaults.scale, 0.70, 1.40),
            bottom_margin_dip: number("bottom_margin_dip", defaults.bottom_margin_dip, 0.0, 24.0),
            visibility_mode: choice(string("visibility_mode"), defaults.visibility_mode),
            magnification_enabled: flag("magnification_enabled", defaults.magnification_enabled),
            magnification_scale: number(
                "magnification_scale",
                defaults.magnification_scale,
                1.0,
                1.6,
            ),
            glass_opacity: number("glass_opacity", defaults.glass_opacity, 0.0, 0.85),
            glass_blur_dip: number("glass_blur_dip", defaults.glass_blur_dip, 2.0, 8.0),
            glass_tint_rgb: string("glass_tint_rgb")
                .and_then(parse_rgb)
                .unwrap_or(defaults.glass_tint_rgb),
            text_color_mode: choice(string("text_color_mode"), defaults.text_color_mode),
            enable_launcher: flag("enable_launcher", defaults.enable_launcher),
            launcher_hotkey: text("launcher_hotkey", defaults.launcher_hotkey),
            power_menu_hotkey: text("power_menu_hotkey", defaults.power_menu_hotkey),
            control_pill_style: choice(string("control_pill_style"), defaults.control_pill_style),
            show_tray_button: flag("show_tray_button", defaults.show_tray_button),
            enable_control_center: flag("enable_control_center", defaults.enable_control_center),
            show_clock: flag("show_clock", defaults.show_clock),
            clock_24h: flag("clock_24h", defaults.clock_24h),
            control_center_media: flag("control_center_media", defaults.control_center_media),
            hide_windows_taskbar: flag("hide_windows_taskbar", defaults.hide_windows_taskbar),
            debug_log: flag("debug_log", defaults.debug_log),
        })
    }

    pub fn load(path: &Path) -> Self {
        let text = match fs::read_to_string(path) {
            Ok(text) => text,
            Err(error) => {
                if error.kind() != io::ErrorKind::NotFound {
                    tracing::warn!(%error, "config.toml is unreadable, using defaults");
                }
                return Self::default();
            }
        };
        Self::parse(text.trim_start_matches('\u{feff}')).unwrap_or_else(|error| {
            tracing::warn!(%error, "config.toml is invalid, using defaults");
            Self::default()
        })
    }
}

/// Returns `text` with the top-level `key` set to `value`, or `None` when the
/// file cannot be edited without risking the user's content.
pub fn set_key(text: &str, key: &str, value: &str) -> Option<String> {
    let before: toml::Table = text.parse().ok()?;
    let expected = format!("{key} = {value}").parse::<toml::Table>().ok()?;

    let newline = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let mut lines: Vec<String> = text.lines().map(str::to_owned).collect();
    let table_start = lines
        .iter()
        .position(|line| line.trim_start().starts_with('['))
        .unwrap_or(lines.len());
    let existing = lines[..table_start].iter().position(|line| {
        line.trim_start()
            .strip_prefix(key)
            .is_some_and(|rest| rest.trim_start().starts_with('='))
    });
    match existing {
        Some(index) => {
            let comment = trailing_comment(&lines[index]).unwrap_or_default();
            lines[index] = format!("{key} = {value}{comment}");
        }
        None => lines.insert(table_start, format!("{key} = {value}")),
    }
    let edited = lines.join(newline) + newline;

    // Accept the edit only if it changed exactly the requested key.
    let mut wanted = before;
    wanted.insert(key.to_owned(), expected[key].clone());
    (edited.parse::<toml::Table>().ok()? == wanted).then_some(edited)
}

/// The whitespace and `# comment` that end `line`, ignoring `#` inside strings.
fn trailing_comment(line: &str) -> Option<&str> {
    let mut quote = None;
    for (index, ch) in line.char_indices() {
        match (quote, ch) {
            (None, '"' | '\'') => quote = Some(ch),
            (Some(open), _) if open == ch => quote = None,
            (None, '#') => {
                let start = line[..index].trim_end().len();
                return Some(&line[start..]);
            }
            _ => {}
        }
    }
    None
}

/// Stores one key in the user's file, keeping its comments. Returns `false`
/// when the file is corrupted, in which case it is left as it is.
pub fn persist_key(path: &Path, key: &str, value: &str) -> io::Result<bool> {
    let text = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            ensure_exists(path)?;
            fs::read_to_string(path)?
        }
        Err(error) => return Err(error),
    };
    let Some(edited) = set_key(&text, key, value) else {
        return Ok(false);
    };
    write_atomic(path, edited.as_bytes())?;
    Ok(true)
}

/// Creates a commented template. An existing file is never touched.
pub fn ensure_exists(path: &Path) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    match OpenOptions::new().write(true).create_new(true).open(path) {
        Ok(mut file) => file.write_all(TEMPLATE.as_bytes()),
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => Ok(()),
        Err(error) => Err(error),
    }
}

/// Writes through a sibling `.tmp` file so readers never see a partial file.
pub(crate) fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".tmp");
    let tmp = PathBuf::from(tmp);
    let mut file = File::create(&tmp)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    drop(file);
    fs::rename(&tmp, path)
}

pub fn data_dir() -> Option<PathBuf> {
    std::env::var_os("APPDATA").map(|root| PathBuf::from(root).join(DATA_DIR_NAME))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_file_yields_defaults_and_creates_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        assert_eq!(Config::load(&path), Config::default());
        assert!(!path.exists());
    }

    #[test]
    fn corrupted_file_yields_defaults_without_clobbering() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        let broken = "scale = = 1.2\n# my notes\n";
        fs::write(&path, broken).unwrap();
        assert_eq!(Config::load(&path), Config::default());
        assert!(!persist_key(&path, "visibility_mode", "\"auto_hide\"").unwrap());
        assert_eq!(fs::read_to_string(&path).unwrap(), broken);
    }

    /// Every key with a value that is not its default.
    const EVERY_KEY: &str = r##"
scale = 1.2
bottom_margin_dip = 12
visibility_mode = "auto_hide"
magnification_enabled = false
magnification_scale = 1.3
glass_opacity = 0.5
glass_blur_dip = 5.5
glass_tint_rgb = "#F2F3f7"
text_color_mode = "dark"
enable_launcher = false
launcher_hotkey = "Ctrl+Alt+K"
power_menu_hotkey = "Ctrl+Shift+X"
control_pill_style = "attached"
show_tray_button = false
enable_control_center = false
show_clock = false
clock_24h = false
control_center_media = true
hide_windows_taskbar = true
debug_log = true
"##;

    fn every_key() -> Config {
        Config {
            scale: 1.2,
            bottom_margin_dip: 12.0,
            visibility_mode: VisibilityMode::AutoHide,
            magnification_enabled: false,
            magnification_scale: 1.3,
            glass_opacity: 0.5,
            glass_blur_dip: 5.5,
            glass_tint_rgb: 0xF2F3F7,
            text_color_mode: TextColorMode::Dark,
            enable_launcher: false,
            launcher_hotkey: "Ctrl+Alt+K".into(),
            power_menu_hotkey: "Ctrl+Shift+X".into(),
            control_pill_style: ControlPillStyle::Attached,
            show_tray_button: false,
            enable_control_center: false,
            show_clock: false,
            clock_24h: false,
            control_center_media: true,
            hide_windows_taskbar: true,
            debug_log: true,
        }
    }

    #[test]
    fn reads_every_documented_key() {
        assert_eq!(Config::parse(EVERY_KEY).unwrap(), every_key());
    }

    /// A key that only exists in the parser cannot be discovered by anyone.
    #[test]
    fn the_template_documents_every_key() {
        let template: toml::Table = TEMPLATE.parse().unwrap();
        let known: toml::Table = EVERY_KEY.parse().unwrap();
        let mut keys: Vec<_> = template.keys().collect();
        let mut expected: Vec<_> = known.keys().collect();
        keys.sort();
        expected.sort();
        assert_eq!(keys, expected);
        assert_eq!(Config::parse(TEMPLATE).unwrap(), Config::default());
    }

    #[test]
    fn the_phase_2_defaults_are_the_documented_ones() {
        let config = Config::default();
        assert_eq!(config.scale, 0.88);
        assert_eq!(config.magnification_scale, 1.32);
        assert_eq!(config.glass_opacity, 0.06);
        assert_eq!(config.bottom_margin_dip, 6.0);
        assert_eq!(config.glass_blur_dip, 3.5);
        assert_eq!(config.glass_tint_rgb, 0x121218);
        assert_eq!(config.text_color_mode, TextColorMode::Auto);
        assert_eq!(config.control_pill_style, ControlPillStyle::Detached);
        assert!(config.enable_control_center && config.enable_launcher);
        assert!(config.show_tray_button && config.show_clock && config.clock_24h);
        assert!(!config.control_center_media);
        assert_eq!(config.launcher_hotkey, "Alt+Space");
        assert_eq!(config.power_menu_hotkey, "Alt+X");
    }

    /// The file that Phase 1 created, with a key that has no use any more.
    #[test]
    fn a_phase_1_file_keeps_its_values_and_gets_the_new_defaults() {
        let phase_1 = r#"# rust-dock settings. Use "Reload Config" in the tray menu after editing.
scale = 1.1
visibility_mode = "always_visible"
magnification_enabled = true
magnification_scale = 1.5
glass_opacity = 0.2
hide_windows_taskbar = true
# Reserved for the Phase 2 menu bar: clearance around Nusa's notch.
nusa_center_gap_dip = 340.0
debug_log = true
"#;
        let expected = Config {
            scale: 1.1,
            visibility_mode: VisibilityMode::AlwaysVisible,
            magnification_scale: 1.5,
            glass_opacity: 0.2,
            hide_windows_taskbar: true,
            debug_log: true,
            ..Config::default()
        };
        assert_eq!(Config::parse(phase_1).unwrap(), expected);
        let edited = set_key(phase_1, "bottom_margin_dip", "8.0").unwrap();
        assert!(edited.starts_with(phase_1.trim_end()), "nothing is lost");
        assert_eq!(Config::parse(&edited).unwrap().bottom_margin_dip, 8.0);
    }

    #[test]
    fn a_tint_needs_a_hash_and_six_hex_digits() {
        assert_eq!(parse_rgb("#121218"), Some(0x121218));
        assert_eq!(parse_rgb("#FfFfFf"), Some(0xFFFFFF));
        assert_eq!(parse_rgb("#000000"), Some(0));
        for wrong in [
            "", "#", "121218", "#12121", "#1212188", "#fff", "#12121G", "#+12121", "# 12121",
            "#ééé", "red",
        ] {
            assert_eq!(parse_rgb(wrong), None, "{wrong:?}");
            let text = format!("glass_tint_rgb = \"{wrong}\"");
            assert_eq!(Config::parse(&text).unwrap(), Config::default());
        }
        let number = Config::parse("glass_tint_rgb = 1184280").unwrap();
        assert_eq!(number.glass_tint_rgb, Config::default().glass_tint_rgb);
        for rgb in [0, 0x121218, 0xFFFFFF, 0x0000FF] {
            assert_eq!(parse_rgb(&format_rgb(rgb)), Some(rgb));
        }
    }

    #[test]
    fn clamps_out_of_range_and_non_finite_numbers() {
        let all = |value: &str| {
            let keys = [
                "scale",
                "magnification_scale",
                "glass_opacity",
                "glass_blur_dip",
                "bottom_margin_dip",
            ];
            let text: String = keys.iter().map(|k| format!("{k} = {value}\n")).collect();
            let config = Config::parse(&text).unwrap();
            [
                config.scale,
                config.magnification_scale,
                config.glass_opacity,
                config.glass_blur_dip,
                config.bottom_margin_dip,
            ]
        };
        assert_eq!(all("99999"), [1.4, 1.6, 0.85, 8.0, 24.0]);
        assert_eq!(all("-5.0"), [0.7, 1.0, 0.0, 2.0, 0.0]);
        for text in ["nan", "inf", "-inf", "\"6\"", "true"] {
            assert_eq!(all(text), [0.88, 1.32, 0.06, 3.5, 6.0], "{text}");
        }
    }

    #[test]
    fn one_bad_value_only_resets_that_key() {
        let config = Config::parse(
            r#"
scale = 1.25
visibility_mode = "sideways"
debug_log = "yes"
text_color_mode = "Dark"
control_pill_style = 1
enable_launcher = "no"
launcher_hotkey = false
power_menu_hotkey = 7
show_clock = 1
clock_24h = "24"
"#,
        )
        .unwrap();
        let expected = Config {
            scale: 1.25,
            ..Config::default()
        };
        assert_eq!(config, expected);
    }

    #[test]
    fn every_choice_round_trips() {
        fn check<T: Choice + std::fmt::Debug>(count: usize) {
            assert_eq!(T::NAMES.len(), count);
            for (name, value) in T::NAMES {
                assert_eq!(value.as_str(), *name);
                assert_eq!(T::parse(name), Some(*value));
            }
            assert_eq!(T::parse("nope"), None);
            assert_eq!(T::parse(""), None);
        }
        check::<VisibilityMode>(3);
        check::<TextColorMode>(3);
        check::<ControlPillStyle>(2);
    }

    /// What a settings window will do: store one value after the other.
    #[test]
    fn every_key_survives_being_stored_one_by_one() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        let wanted: toml::Table = EVERY_KEY.parse().unwrap();
        for (key, value) in &wanted {
            assert!(persist_key(&path, key, &value.to_string()).unwrap());
        }
        assert_eq!(Config::load(&path), every_key());
        let text = fs::read_to_string(&path).unwrap();
        let comments = |text: &str| text.lines().filter(|l| l.starts_with('#')).count();
        assert_eq!(comments(&text), comments(TEMPLATE));
    }

    #[test]
    fn set_key_preserves_comments_and_other_keys() {
        let text = "# mine\nscale = 1.1 # big\nvisibility_mode = \"dodge_active\"  # mode\n";
        let edited = set_key(text, "visibility_mode", "\"always_visible\"").unwrap();
        assert!(edited.contains("# mine\nscale = 1.1 # big\n"));
        assert!(edited.contains("visibility_mode = \"always_visible\"  # mode"));
        assert_eq!(
            Config::parse(&edited).unwrap().visibility_mode,
            VisibilityMode::AlwaysVisible
        );
    }

    #[test]
    fn set_key_inserts_missing_key_before_the_first_table() {
        let edited = set_key("scale = 1.1\n\n[future]\na = 1\n", "debug_log", "true").unwrap();
        assert!(Config::parse(&edited).unwrap().debug_log);
        assert!(edited.find("debug_log").unwrap() < edited.find("[future]").unwrap());
    }

    #[test]
    fn set_key_refuses_a_corrupted_document() {
        assert_eq!(set_key("scale = = 2", "debug_log", "true"), None);
    }

    #[test]
    fn ensure_exists_writes_a_parseable_template_once() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("nested").join("config.toml");
        ensure_exists(&path).unwrap();
        assert_eq!(Config::load(&path), Config::default());
        fs::write(&path, "scale = 1.3").unwrap();
        ensure_exists(&path).unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "scale = 1.3");
    }
}
