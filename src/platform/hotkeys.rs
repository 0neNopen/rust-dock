//! Keys that work although the dock never has the focus.

use windows::core::Result;
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    RegisterHotKey, UnregisterHotKey, HOT_KEY_MODIFIERS, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT,
    MOD_SHIFT, MOD_WIN, VIRTUAL_KEY, VK_DOWN, VK_ESCAPE, VK_F1, VK_LEFT, VK_RETURN, VK_RIGHT,
    VK_SPACE, VK_UP,
};

use crate::core::events::{AppEvent, Key};

/// The keys of a menu. Their identifiers begin at 1.
const KEYS: [(Key, VIRTUAL_KEY); 6] = [
    (Key::Escape, VK_ESCAPE),
    (Key::Enter, VK_RETURN),
    (Key::Up, VK_UP),
    (Key::Down, VK_DOWN),
    (Key::Left, VK_LEFT),
    (Key::Right, VK_RIGHT),
];

/// The identifier of the hotkey for the power menu.
pub const POWER_MENU: i32 = 16;

/// What the `wParam` of `WM_HOTKEY` stands for.
pub fn event_of(id: usize) -> Option<AppEvent> {
    if id == POWER_MENU as usize {
        return Some(AppEvent::PowerMenuKey);
    }
    let (key, _) = KEYS.get(id.checked_sub(1)?)?;
    Some(AppEvent::Key(*key))
}

/// Which keys something above the dock needs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Watched {
    #[default]
    Nothing,
    Escape,
    /// Also Enter and the arrow keys.
    Menu,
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
            let count = match watched {
                Watched::Nothing => 0,
                Watched::Escape => 1,
                Watched::Menu => KEYS.len(),
            };
            for (id, (key, code)) in (1..).zip(&KEYS[..count]) {
                let modifiers = match key {
                    Key::Escape | Key::Enter => MOD_NOREPEAT,
                    // Held down, they run through the menu.
                    _ => HOT_KEY_MODIFIERS(0),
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
    /// function key or the space bar.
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

fn key_code(name: &str) -> Option<VIRTUAL_KEY> {
    if name == "space" {
        return Some(VK_SPACE);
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::events::Surface;
    use crate::platform::live_test_lock;
    use crate::platform::window::OverlayWindow;
    use std::rc::Rc;
    use windows::Win32::UI::Input::KeyboardAndMouse::{VK_F13, VK_F5};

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

    fn is_free(key: VIRTUAL_KEY) -> bool {
        // SAFETY: plain calls. The key is given back at once.
        unsafe {
            let mine = RegisterHotKey(None, 99, HOT_KEY_MODIFIERS(0), u32::from(key.0));
            mine.is_ok() && UnregisterHotKey(None, 99).is_ok()
        }
    }

    /// No other app gets the keys while the dock has them.
    #[test]
    fn keys_are_taken_only_while_they_are_watched() {
        let _live = live_test_lock();
        let window = OverlayWindow::new(Surface::Dock, Rc::default()).unwrap();
        let keys: Vec<VIRTUAL_KEY> = KEYS.map(|(_, key)| key).into();
        if !keys.iter().all(|key| is_free(*key)) {
            return; // Another app watches one of them right now.
        }
        let taken = || keys.iter().filter(|key| !is_free(**key)).count();
        let mut watch = KeyWatch::default();
        watch.sync(window.hwnd(), Watched::Nothing);
        assert_eq!(taken(), 0);
        watch.sync(window.hwnd(), Watched::Escape);
        watch.sync(window.hwnd(), Watched::Escape);
        assert!(!is_free(VK_ESCAPE));
        assert_eq!(taken(), 1);
        watch.sync(window.hwnd(), Watched::Menu);
        assert_eq!(taken(), 6);
        watch.sync(window.hwnd(), Watched::Escape);
        assert_eq!(taken(), 1);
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
        let register = || GlobalHotkey::register(window.hwnd(), POWER_MENU, hotkey);
        let first = register().unwrap();
        // The setting may be loaded again. The same key works once more then.
        drop(first);
        let second = register().unwrap();
        let elsewhere = OverlayWindow::new(Surface::Popover, Rc::default()).unwrap();
        assert!(GlobalHotkey::register(elsewhere.hwnd(), POWER_MENU, hotkey).is_err());
        drop(second);
        assert!(GlobalHotkey::register(elsewhere.hwnd(), POWER_MENU, hotkey).is_ok());
    }

    #[test]
    fn every_key_has_its_event() {
        assert_eq!(event_of(1), Some(AppEvent::Key(Key::Escape)));
        let keys: Vec<_> = (1..=6).filter_map(event_of).collect();
        assert_eq!(keys, KEYS.map(|(key, _)| AppEvent::Key(key)));
        assert_eq!(event_of(POWER_MENU as usize), Some(AppEvent::PowerMenuKey));
        for unknown in [0, 7, 99] {
            assert_eq!(event_of(unknown), None);
        }
    }
}
