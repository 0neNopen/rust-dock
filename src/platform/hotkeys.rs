//! Keys that work although the dock never has the focus.

use std::fmt;

use windows::core::Result;
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    RegisterHotKey, UnregisterHotKey, HOT_KEY_MODIFIERS, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT,
    MOD_SHIFT, MOD_WIN, VIRTUAL_KEY, VK_BACK, VK_C, VK_CONTROL, VK_DELETE, VK_DOWN, VK_ESCAPE,
    VK_F1, VK_LEFT, VK_LWIN, VK_MENU, VK_OEM_3, VK_RETURN, VK_RIGHT, VK_RWIN, VK_SHIFT, VK_SPACE,
    VK_TAB, VK_UP,
};

use crate::core::events::{AppEvent, Key, KeyPress, Shortcut};

const ALONE: HOT_KEY_MODIFIERS = HOT_KEY_MODIFIERS(0);
const CTRL_SHIFT: HOT_KEY_MODIFIERS = HOT_KEY_MODIFIERS(MOD_CONTROL.0 | MOD_SHIFT.0);

/// The keys of everything above the dock. Their identifiers begin at 1.
const KEYS: [(Key, VIRTUAL_KEY, HOT_KEY_MODIFIERS); 13] = [
    (Key::Escape, VK_ESCAPE, ALONE),
    (Key::Enter, VK_RETURN, ALONE),
    (Key::Up, VK_UP, ALONE),
    (Key::Down, VK_DOWN, ALONE),
    (Key::Left, VK_LEFT, ALONE),
    (Key::Right, VK_RIGHT, ALONE),
    (Key::Backspace, VK_BACK, ALONE),
    (Key::Delete, VK_DELETE, ALONE),
    (Key::Tab, VK_TAB, ALONE),
    (Key::BackTab, VK_TAB, MOD_SHIFT),
    // The same for whoever knows them from a browser.
    (Key::Tab, VK_TAB, MOD_CONTROL),
    (Key::BackTab, VK_TAB, CTRL_SHIFT),
    (Key::Copy, VK_C, MOD_CONTROL),
];

/// The identifier of the first hotkey from the settings.
const FIRST_SHORTCUT: usize = 16;

/// What the `wParam` of `WM_HOTKEY` stands for.
pub fn event_of(id: usize) -> Option<AppEvent> {
    if let Some(index) = id.checked_sub(FIRST_SHORTCUT) {
        let shortcut = Shortcut::ALL.get(index)?;
        return Some(AppEvent::Shortcut(*shortcut));
    }
    let (key, ..) = KEYS.get(id.checked_sub(1)?)?;
    Some(AppEvent::Key(*key))
}

/// The same key, if it went down in a window of ours that has the focus.
pub fn key_of(press: KeyPress) -> Option<Key> {
    let is_it = |(_, code, modifiers): &&(Key, VIRTUAL_KEY, HOT_KEY_MODIFIERS)| {
        let is_wanted = |modifier: HOT_KEY_MODIFIERS| modifiers.0 & modifier.0 != 0;
        code.0 == press.code
            && is_wanted(MOD_CONTROL) == press.ctrl
            && is_wanted(MOD_SHIFT) == press.shift
            && !press.alt
            && !press.win
    };
    KEYS.iter().find(is_it).map(|(key, ..)| *key)
}

/// Whether it does nothing without another key.
pub fn is_modifier(press: KeyPress) -> bool {
    let keys = [VK_SHIFT, VK_CONTROL, VK_MENU, VK_LWIN, VK_RWIN];
    keys.iter().any(|key| key.0 == press.code)
}

/// Which keys something above the dock needs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Watched {
    #[default]
    Nothing,
    Escape,
    /// Also Backspace, which leads back.
    Page,
    /// Escape, Enter and the arrow keys.
    Menu,
    /// The same, Tab for another page, and Delete for a single line.
    Hub,
    /// The same, and `Ctrl+C` for a line that can be copied.
    Clips,
}

impl Watched {
    fn includes(self, key: Key) -> bool {
        match self {
            Self::Nothing => false,
            Self::Escape => key == Key::Escape,
            Self::Page => matches!(key, Key::Escape | Key::Backspace),
            Self::Menu => key.is_arrow() || matches!(key, Key::Escape | Key::Enter),
            Self::Hub => !matches!(key, Key::Backspace | Key::Copy),
            Self::Clips => key != Key::Backspace,
        }
    }
}

/// Takes keys from the app that has the focus. Our windows never have it, so all
/// keys go to that app. It does not get these keys meanwhile, so they are taken
/// only as long as something is open that needs them.
#[derive(Default)]
pub struct KeyWatch {
    /// The last request. A key that belongs to another app is not asked for again.
    watched: Watched,
    window: HWND,
    taken: Vec<i32>,
}

impl KeyWatch {
    pub fn sync(&mut self, window: HWND, watched: Watched) {
        if std::mem::replace(&mut self.watched, watched) == watched {
            return;
        }
        // SAFETY: plain calls. A window that is gone has lost its keys already.
        unsafe {
            for id in self.taken.drain(..) {
                let _ = UnregisterHotKey(Some(self.window), id);
            }
            self.window = window;
            let keys = (1..).zip(&KEYS);
            for (id, (key, code, held)) in keys.filter(|(_, (key, ..))| watched.includes(*key)) {
                // Held down, only the arrows run through the menu.
                let modifiers = if key.is_arrow() {
                    *held
                } else {
                    *held | MOD_NOREPEAT
                };
                match RegisterHotKey(Some(window), id, modifiers, u32::from(code.0)) {
                    Ok(()) => self.taken.push(id),
                    Err(error) => tracing::warn!(%error, ?key, "cannot watch a key"),
                }
            }
        }
    }
}

impl Drop for KeyWatch {
    fn drop(&mut self) {
        self.sync(HWND::default(), Watched::Nothing);
    }
}

/// A key with its modifiers, as it is written in the settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Hotkey {
    modifiers: HOT_KEY_MODIFIERS,
    key: VIRTUAL_KEY,
}

impl Hotkey {
    /// Reads "Alt+X" or "Ctrl+Shift+F5": any modifiers, and a letter, a digit, a
    /// function key, the space bar or the key below Escape.
    pub fn parse(text: &str) -> Option<Self> {
        let (mut modifiers, mut key) = (HOT_KEY_MODIFIERS(0), None);
        for name in text.split('+') {
            let name = name.trim().to_ascii_lowercase();
            modifiers |= match name.as_str() {
                "alt" => MOD_ALT,
                "ctrl" | "control" => MOD_CONTROL,
                "shift" => MOD_SHIFT,
                "win" => MOD_WIN,
                _ => {
                    if key.replace(key_code(&name)?).is_some() {
                        return None;
                    }
                    continue;
                }
            };
        }
        // With Shift alone, nobody could write that letter any more.
        let is_safe = (modifiers & (MOD_ALT | MOD_CONTROL | MOD_WIN)).0 != 0;
        Some(Self {
            modifiers,
            key: key.filter(|_| is_safe)?,
        })
    }
}

impl Hotkey {
    /// The hotkey that was just pressed. `None` while a key is missing, or if it
    /// cannot be a hotkey.
    pub fn of(press: KeyPress) -> Option<Self> {
        let modifiers = [
            (press.ctrl, "Ctrl+"),
            (press.alt, "Alt+"),
            (press.shift, "Shift+"),
            (press.win, "Win+"),
        ];
        let held = modifiers.iter().filter(|(is_held, _)| *is_held);
        let mut text: String = held.map(|(_, name)| *name).collect();
        text.push_str(&key_name(VIRTUAL_KEY(press.code))?);
        Self::parse(&text)
    }
}

impl fmt::Display for Hotkey {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        for (modifier, name) in [
            (MOD_CONTROL, "Ctrl+"),
            (MOD_ALT, "Alt+"),
            (MOD_SHIFT, "Shift+"),
            (MOD_WIN, "Win+"),
        ] {
            if (self.modifiers & modifier).0 != 0 {
                f.write_str(name)?;
            }
        }
        f.write_str(&key_name(self.key).unwrap_or_default())
    }
}

/// What the key below Escape is called. Not every keyboard writes this character with it.
const BELOW_ESCAPE: &str = "`";

/// The opposite of `key_code`.
fn key_name(key: VIRTUAL_KEY) -> Option<String> {
    let letter = u8::try_from(key.0).ok().map(char::from);
    match letter {
        _ if key == VK_SPACE => Some("Space".to_owned()),
        _ if key == VK_OEM_3 => Some(BELOW_ESCAPE.to_owned()),
        Some(letter @ ('A'..='Z' | '0'..='9')) => Some(letter.to_string()),
        _ => {
            let number = key.0.checked_sub(VK_F1.0)? + 1;
            (number <= 24).then(|| format!("F{number}"))
        }
    }
}

fn key_code(name: &str) -> Option<VIRTUAL_KEY> {
    match name {
        "space" => return Some(VK_SPACE),
        BELOW_ESCAPE => return Some(VK_OEM_3),
        _ => {}
    }
    if let [letter @ (b'a'..=b'z' | b'0'..=b'9')] = name.as_bytes() {
        return Some(VIRTUAL_KEY(letter.to_ascii_uppercase().into()));
    }
    let number: u16 = name.strip_prefix('f')?.parse().ok()?;
    (1..=24)
        .contains(&number)
        .then(|| VIRTUAL_KEY(VK_F1.0 + number - 1))
}

/// A hotkey that works in every app, for as long as this exists.
pub struct GlobalHotkey {
    window: HWND,
    id: i32,
}

impl GlobalHotkey {
    /// Fails if another app has this hotkey.
    pub fn register(window: HWND, id: i32, hotkey: Hotkey) -> Result<Self> {
        let modifiers = hotkey.modifiers | MOD_NOREPEAT;
        // SAFETY: plain call.
        unsafe { RegisterHotKey(Some(window), id, modifiers, u32::from(hotkey.key.0))? };
        Ok(Self { window, id })
    }
}

impl Drop for GlobalHotkey {
    fn drop(&mut self) {
        // SAFETY: plain call. A window that is gone has lost its keys already.
        unsafe {
            let _ = UnregisterHotKey(Some(self.window), self.id);
        }
    }
}

/// Why a hotkey from the settings does not work.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Problem {
    NotAHotkey,
    /// Another app has it, or Windows itself.
    Taken,
}

/// The hotkeys from the settings, in the order of `Shortcut::ALL`.
#[derive(Default)]
pub struct Shortcuts([Entry; Shortcut::ALL.len()]);

#[derive(Default)]
struct Entry {
    text: String,
    /// `None` without a hotkey, or with a problem.
    _key: Option<GlobalHotkey>,
    problem: Option<Problem>,
}

impl Entry {
    fn new(window: HWND, id: i32, text: &str) -> Self {
        let register = || {
            if text.trim().is_empty() {
                return Ok(None);
            }
            let hotkey = Hotkey::parse(text).ok_or(Problem::NotAHotkey)?;
            let key = GlobalHotkey::register(window, id, hotkey);
            key.map(Some).map_err(|_| Problem::Taken)
        };
        let result = register();
        Self {
            text: text.to_owned(),
            problem: result.as_ref().err().copied(),
            _key: result.unwrap_or_default(),
        }
    }
}

impl Shortcuts {
    /// Takes the hotkeys that are wanted now. An empty text stands for none.
    pub fn sync(&mut self, window: HWND, wanted: [&str; Shortcut::ALL.len()]) {
        let entries = self.0.iter_mut().zip(wanted);
        let mut changed: Vec<_> = entries
            .enumerate()
            .filter(|(_, (entry, text))| entry.text != *text || entry.problem.is_some())
            .map(|(index, (entry, text))| (index, std::mem::take(entry), entry, text))
            .collect();
        // First, or two that are exchanged would be in the way of each other.
        for (_, old, ..) in &mut changed {
            old._key = None;
        }
        for (index, old, entry, text) in changed {
            *entry = Entry::new(window, (FIRST_SHORTCUT + index) as i32, text);
            if let Some(problem) = entry.problem.filter(|_| old.text != text) {
                tracing::warn!(?problem, text, "a hotkey does not work");
            }
        }
    }

    pub fn problem(&self, shortcut: Shortcut) -> Option<Problem> {
        let index = Shortcut::ALL.iter().position(|known| *known == shortcut);
        self.0[index?].problem
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::events::Surface;
    use crate::platform::live_test_lock;
    use crate::platform::window::OverlayWindow;
    use std::rc::Rc;
    use windows::Win32::UI::Input::KeyboardAndMouse::{VK_F13, VK_F5};

    #[test]
    fn a_key_means_the_same_in_a_window_with_the_focus() {
        let press = |key: VIRTUAL_KEY| KeyPress {
            code: key.0,
            ..KeyPress::default()
        };
        let with = |key, ctrl, shift| KeyPress {
            ctrl,
            shift,
            ..press(key)
        };
        assert_eq!(key_of(press(VK_ESCAPE)), Some(Key::Escape));
        assert_eq!(key_of(press(VK_DOWN)), Some(Key::Down));
        assert_eq!(key_of(press(VK_TAB)), Some(Key::Tab));
        assert_eq!(key_of(with(VK_TAB, false, true)), Some(Key::BackTab));
        assert_eq!(key_of(with(VK_TAB, true, true)), Some(Key::BackTab));
        assert_eq!(key_of(with(VK_DOWN, true, false)), None);
        assert_eq!(key_of(press(VK_F5)), None);
        let alt = KeyPress {
            alt: true,
            ..press(VK_RETURN)
        };
        assert_eq!(key_of(alt), None);
        assert!(is_modifier(press(VK_SHIFT)) && !is_modifier(press(VK_RETURN)));
    }

    #[test]
    fn hotkeys_are_read_from_the_settings() {
        let hotkey = |modifiers, key: VIRTUAL_KEY| Some(Hotkey { modifiers, key });
        let letter = |letter: char| VIRTUAL_KEY(letter as u16);
        for (text, expected) in [
            ("Alt+X", hotkey(MOD_ALT, letter('X'))),
            (" alt + x ", hotkey(MOD_ALT, letter('X'))),
            ("Ctrl+Shift+7", hotkey(MOD_CONTROL | MOD_SHIFT, letter('7'))),
            ("Win+Alt+F5", hotkey(MOD_WIN | MOD_ALT, VK_F5)),
            ("Control+F13", hotkey(MOD_CONTROL, VK_F13)),
            ("Alt+Space", hotkey(MOD_ALT, VK_SPACE)),
            ("Alt+`", hotkey(MOD_ALT, VK_OEM_3)),
        ] {
            assert_eq!(Hotkey::parse(text), expected, "{text}");
        }
        for mistake in [
            "",
            "X",
            "Shift+X",
            "Alt",
            "Alt+",
            "+X",
            "Alt+X+Y",
            "Alt+Ö",
            "Alt+F25",
            "Alt+F0",
            "Alt+Enter",
            "Meta+X",
        ] {
            assert_eq!(Hotkey::parse(mistake), None, "{mistake}");
        }
    }

    #[test]
    fn hotkeys_are_recorded_from_the_keyboard() {
        let press = |code: u16, ctrl, shift, alt, win| KeyPress {
            code,
            ctrl,
            shift,
            alt,
            win,
            is_repeated: false,
        };
        let text = |press| Hotkey::of(press).map(|hotkey| hotkey.to_string());
        for (press, expected) in [
            (press(0x20, false, false, true, false), "Alt+Space"),
            (press(0x58, false, false, true, false), "Alt+X"),
            (press(0x4B, true, true, true, true), "Ctrl+Alt+Shift+Win+K"),
            (press(0x74, true, true, false, false), "Ctrl+Shift+F5"),
            (press(0x87, false, false, false, true), "Win+F24"),
            (press(0x30, true, false, false, false), "Ctrl+0"),
            (press(0xC0, false, false, true, false), "Alt+`"),
        ] {
            assert_eq!(text(press).as_deref(), Some(expected));
            // The settings read what was recorded.
            assert_eq!(Hotkey::parse(expected), Hotkey::of(press));
        }
        for press in [
            press(0x12, false, false, true, false), // Alt is not released yet.
            press(0x58, false, false, false, false),
            press(0x58, false, true, false, false),
            press(0x0D, false, false, true, false),
            press(0x26, true, false, false, false),
        ] {
            assert_eq!(text(press), None);
        }
        // Whatever the user has typed into the file, it is shown in one form.
        let shown = Hotkey::parse(" shift + control+ f5 ").unwrap().to_string();
        assert_eq!(shown, "Ctrl+Shift+F5");
    }

    fn is_free(key: VIRTUAL_KEY) -> bool {
        is_free_with(key, ALONE)
    }

    fn is_free_with(key: VIRTUAL_KEY, modifiers: HOT_KEY_MODIFIERS) -> bool {
        // SAFETY: plain calls. The key is given back at once.
        unsafe {
            let mine = RegisterHotKey(None, 99, modifiers, u32::from(key.0));
            mine.is_ok() && UnregisterHotKey(None, 99).is_ok()
        }
    }

    /// No other app gets the keys while the dock has them.
    #[test]
    fn keys_are_taken_only_while_they_are_watched() {
        let _live = live_test_lock();
        let window = OverlayWindow::new(Surface::Dock, Rc::default()).unwrap();
        let is_all_free = |(_, key, modifiers)| is_free_with(key, modifiers);
        if !KEYS.into_iter().all(is_all_free) {
            return; // Another app watches one of them right now.
        }
        let taken = || KEYS.into_iter().filter(|key| !is_all_free(*key)).count();
        let mut watch = KeyWatch::default();
        watch.sync(window.hwnd(), Watched::Nothing);
        assert_eq!(taken(), 0);
        watch.sync(window.hwnd(), Watched::Escape);
        watch.sync(window.hwnd(), Watched::Escape);
        assert!(!is_free(VK_ESCAPE));
        assert_eq!(taken(), 1);
        watch.sync(window.hwnd(), Watched::Menu);
        assert_eq!(taken(), 6);
        assert!(is_free(VK_BACK), "it corrects what is typed elsewhere");
        assert!(is_free(VK_DELETE));
        assert!(is_free(VK_TAB));
        watch.sync(window.hwnd(), Watched::Hub);
        assert_eq!(taken(), 11);
        assert!(!is_free(VK_DELETE) && !is_free(VK_TAB) && is_free(VK_BACK));
        assert!(
            is_free_with(VK_C, MOD_CONTROL),
            "only for a line with a text"
        );
        watch.sync(window.hwnd(), Watched::Clips);
        assert_eq!(taken(), 12);
        assert!(!is_free_with(VK_C, MOD_CONTROL) && is_free(VK_BACK));
        watch.sync(window.hwnd(), Watched::Escape);
        assert_eq!(taken(), 1);
        watch.sync(window.hwnd(), Watched::Page);
        assert!(!is_free(VK_ESCAPE) && !is_free(VK_BACK));
        assert_eq!(taken(), 2);
        watch.sync(window.hwnd(), Watched::Nothing);
        assert_eq!(taken(), 0);
        watch.sync(window.hwnd(), Watched::Menu);
        drop(watch);
        assert_eq!(taken(), 0);
    }

    #[test]
    fn a_global_hotkey_ends_when_it_is_dropped() {
        let _live = live_test_lock();
        let window = OverlayWindow::new(Surface::Dock, Rc::default()).unwrap();
        let hotkey = Hotkey::parse("Ctrl+Alt+Shift+F22").unwrap();
        let register = || GlobalHotkey::register(window.hwnd(), 16, hotkey);
        let first = register().unwrap();
        // The setting may be loaded again. The same key works once more then.
        drop(first);
        let second = register().unwrap();
        let elsewhere = OverlayWindow::new(Surface::Popover, Rc::default()).unwrap();
        assert!(GlobalHotkey::register(elsewhere.hwnd(), 16, hotkey).is_err());
        drop(second);
        assert!(GlobalHotkey::register(elsewhere.hwnd(), 16, hotkey).is_ok());
    }

    #[test]
    fn the_settings_decide_which_hotkeys_are_taken() {
        let _live = live_test_lock();
        let window = OverlayWindow::new(Surface::Dock, Rc::default()).unwrap();
        let (first, second) = ("Ctrl+Alt+Shift+F20", "Ctrl+Alt+Shift+F21");
        let mut shortcuts = Shortcuts::default();
        let mut sync = |[a, b, c, d]: [&str; 4]| {
            shortcuts.sync(window.hwnd(), [a, b, c, "", d]);
            let problems = Shortcut::ALL.map(|shortcut| shortcuts.problem(shortcut));
            assert_eq!(problems[3], None);
            [problems[0], problems[1], problems[2], problems[4]]
        };
        let (taken, wrong) = (Some(Problem::Taken), Some(Problem::NotAHotkey));
        assert_eq!(sync(["", " ", "", ""]), [None; 4], "all are switched off");
        assert_eq!(sync([first, "", "Alt", ""]), [None, None, wrong, None]);
        assert_eq!(sync([first, first, "", second]), [None, taken, None, None]);
        // Two of them change places.
        assert_eq!(sync([second, "", "", first]), [None; 4]);
        assert_eq!(sync(["", second, first, ""]), [None; 4]);
        // Another app has it for a while.
        let elsewhere = OverlayWindow::new(Surface::Popover, Rc::default()).unwrap();
        let hotkey = Hotkey::parse("Ctrl+Alt+Shift+F22").unwrap();
        let other = GlobalHotkey::register(elsewhere.hwnd(), 1, hotkey).unwrap();
        let wanted = ["Ctrl+Alt+Shift+F22", "", "", ""];
        assert_eq!(sync(wanted), [taken, None, None, None]);
        drop(other);
        assert_eq!(sync(wanted), [None; 4], "it is asked for again");
        drop(shortcuts);
        assert!(GlobalHotkey::register(elsewhere.hwnd(), 1, hotkey).is_ok());
    }

    #[test]
    fn every_key_has_its_event() {
        assert_eq!(event_of(1), Some(AppEvent::Key(Key::Escape)));
        assert_eq!(event_of(8), Some(AppEvent::Key(Key::Delete)));
        let keys: Vec<_> = (1..=13).filter_map(event_of).collect();
        assert_eq!(keys, KEYS.map(|(key, ..)| AppEvent::Key(key)));
        let shortcuts: Vec<_> = (16..=20).filter_map(event_of).collect();
        assert_eq!(shortcuts, Shortcut::ALL.map(AppEvent::Shortcut));
        for unknown in [0, 14, 15, 21, 99] {
            assert_eq!(event_of(unknown), None);
        }
    }
}
