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

const TEMPLATE: &str = r#"# rust-dock settings. Use "Reload Config" in the tray menu after editing.

# Overall dock size, 0.85 to 1.5.
scale = 1.0

# "dodge_active", "auto_hide" or "always_visible".
visibility_mode = "dodge_active"

# Icon growth under the cursor, 1.0 to 1.6.
magnification_enabled = true
magnification_scale = 1.41

# Darkness of the glass tint, 0.0 (clear glass, only blurred) to 0.85 (dense).
glass_opacity = 0.10

# Hides the Windows taskbar while rust-dock runs. A watchdog restores it.
hide_windows_taskbar = false

# Reserved for the Phase 2 menu bar: clearance around Nusa's notch.
nusa_center_gap_dip = 340.0

# Writes rust-dock.log next to this file.
debug_log = false
"#;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum VisibilityMode {
    #[default]
    DodgeActive,
    AutoHide,
    AlwaysVisible,
}

impl VisibilityMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::DodgeActive => "dodge_active",
            Self::AutoHide => "auto_hide",
            Self::AlwaysVisible => "always_visible",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "dodge_active" => Some(Self::DodgeActive),
            "auto_hide" => Some(Self::AutoHide),
            "always_visible" => Some(Self::AlwaysVisible),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Config {
    pub scale: f32,
    pub visibility_mode: VisibilityMode,
    pub magnification_enabled: bool,
    pub magnification_scale: f32,
    pub glass_opacity: f32,
    pub hide_windows_taskbar: bool,
    pub nusa_center_gap_dip: f32,
    pub debug_log: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            scale: 1.0,
            visibility_mode: VisibilityMode::DodgeActive,
            magnification_enabled: true,
            magnification_scale: 1.41,
            glass_opacity: theme::GLASS_TINT_DARK.a,
            hide_windows_taskbar: false,
            nusa_center_gap_dip: 340.0,
            debug_log: false,
        }
    }
}

impl Config {
    /// Parses `text`. A key with a wrong type or an unknown value falls back to
    /// its own default, so that one typo does not reset the whole file.
    pub fn parse(text: &str) -> Result<Self, String> {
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
        Ok(Self {
            scale: number("scale", defaults.scale, 0.85, 1.5),
            visibility_mode: table
                .get("visibility_mode")
                .and_then(toml::Value::as_str)
                .and_then(VisibilityMode::parse)
                .unwrap_or(defaults.visibility_mode),
            magnification_enabled: flag("magnification_enabled", defaults.magnification_enabled),
            magnification_scale: number(
                "magnification_scale",
                defaults.magnification_scale,
                1.0,
                1.6,
            ),
            glass_opacity: number("glass_opacity", defaults.glass_opacity, 0.0, 0.85),
            hide_windows_taskbar: flag("hide_windows_taskbar", defaults.hide_windows_taskbar),
            nusa_center_gap_dip: number(
                "nusa_center_gap_dip",
                defaults.nusa_center_gap_dip,
                340.0,
                1200.0,
            ),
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

    #[test]
    fn reads_every_documented_key() {
        let config = Config::parse(
            r#"
scale = 1.2
visibility_mode = "auto_hide"
magnification_enabled = false
magnification_scale = 1.3
glass_opacity = 0.5
hide_windows_taskbar = true
nusa_center_gap_dip = 400
debug_log = true
"#,
        )
        .unwrap();
        assert_eq!(config.scale, 1.2);
        assert_eq!(config.visibility_mode, VisibilityMode::AutoHide);
        assert!(!config.magnification_enabled);
        assert_eq!(config.magnification_scale, 1.3);
        assert_eq!(config.glass_opacity, 0.5);
        assert!(config.hide_windows_taskbar);
        assert_eq!(config.nusa_center_gap_dip, 400.0);
        assert!(config.debug_log);
    }

    #[test]
    fn clamps_out_of_range_and_non_finite_numbers() {
        let high = Config::parse(
            "scale = 99\nmagnification_scale = 7.0\nglass_opacity = 3.0\nnusa_center_gap_dip = 99999",
        )
        .unwrap();
        assert_eq!(high.scale, 1.5);
        assert_eq!(high.magnification_scale, 1.6);
        assert_eq!(high.glass_opacity, 0.85);
        assert_eq!(high.nusa_center_gap_dip, 1200.0);

        let low = Config::parse(
            "scale = 0.0\nmagnification_scale = 0.2\nglass_opacity = -1.0\nnusa_center_gap_dip = 10",
        )
        .unwrap();
        assert_eq!(low.scale, 0.85);
        assert_eq!(low.magnification_scale, 1.0);
        assert_eq!(low.glass_opacity, 0.0);
        assert_eq!(Config::default().glass_opacity, 0.10);
        assert_eq!(low.nusa_center_gap_dip, 340.0);

        let nan = Config::parse("scale = nan\nglass_opacity = inf").unwrap();
        assert_eq!(nan.scale, Config::default().scale);
        assert_eq!(nan.glass_opacity, Config::default().glass_opacity);
    }

    #[test]
    fn one_bad_value_only_resets_that_key() {
        let config =
            Config::parse("scale = 1.25\nvisibility_mode = \"sideways\"\ndebug_log = \"yes\"")
                .unwrap();
        assert_eq!(config.scale, 1.25);
        assert_eq!(config.visibility_mode, VisibilityMode::DodgeActive);
        assert!(!config.debug_log);
    }

    #[test]
    fn visibility_mode_round_trips() {
        for mode in [
            VisibilityMode::DodgeActive,
            VisibilityMode::AutoHide,
            VisibilityMode::AlwaysVisible,
        ] {
            assert_eq!(VisibilityMode::parse(mode.as_str()), Some(mode));
        }
        assert_eq!(VisibilityMode::parse("nope"), None);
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
