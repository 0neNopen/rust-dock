//! The Windows key opens the launcher of the dock instead of Start, and Alt+Tab its
//! switcher, if the user wants that.
//!
//! Windows has no other way for either than a hook that sees every key. So there is one
//! only while one of the settings is on and nothing covers the screen. It looks at nothing
//! but the Windows key with the six keys that go with it, and Alt with Tab. It stores no
//! key and writes none down.

use std::cell::Cell;

use windows::Win32::Foundation::{LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::THREAD_PRIORITY_TIME_CRITICAL;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, VIRTUAL_KEY, VK_A, VK_BROWSER_BACK, VK_CAPITAL, VK_CONTROL, VK_DELETE,
    VK_DOWN, VK_ESCAPE, VK_LAUNCH_APP2, VK_LCONTROL, VK_LEFT, VK_LMENU, VK_LSHIFT, VK_LWIN,
    VK_MENU, VK_P, VK_RCONTROL, VK_RIGHT, VK_RMENU, VK_RSHIFT, VK_RWIN, VK_S, VK_SHIFT,
    VK_SNAPSHOT, VK_TAB, VK_UP, VK_V, VK_W, VK_X,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, GetMessageW, PostMessageW, SetWindowsHookExW, UnhookWindowsHookEx, HC_ACTION,
    KBDLLHOOKSTRUCT, MSG, WH_KEYBOARD_LL, WM_KEYDOWN, WM_KEYUP, WM_SYSKEYDOWN, WM_SYSKEYUP,
};

use super::hwnd;
use super::system_controls::{press_unassigned_key, OWN_KEY};
use super::window::{WM_SWITCH_KEY, WM_WIN_KEY};
use super::worker::MessageThread;
use crate::core::events::{AppEvent, SwitchKey, WinKey, WindowId};

/// What the dock has for a key that is pressed together with the Windows key.
const LETTERS: [(VIRTUAL_KEY, WinKey); 6] = [
    (VK_S, WinKey::Launcher),
    (VK_X, WinKey::PowerMenu),
    (VK_P, WinKey::Project),
    (VK_A, WinKey::ControlCenter),
    (VK_V, WinKey::Clipboard),
    (VK_TAB, WinKey::Overview),
];

/// What the dock does instead of Windows. The rest stays with Windows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Offer {
    /// The Windows key, and the keys that go with it.
    pub win_key: bool,
    /// The user can switch off these two in the dock. Their letters stay with Windows then.
    pub control_center: bool,
    pub clipboard: bool,
    /// Alt+Tab.
    pub switcher: bool,
}

impl Offer {
    /// Whether there is anything to look for.
    pub fn is_anything(self) -> bool {
        self.win_key || self.switcher
    }

    fn has(self, opened: WinKey) -> bool {
        match opened {
            WinKey::ControlCenter => self.control_center,
            WinKey::Clipboard => self.clipboard,
            WinKey::Launcher | WinKey::PowerMenu | WinKey::Project | WinKey::Overview => true,
        }
    }

    /// What a key opens together with the Windows key.
    fn letter(self, key: VIRTUAL_KEY) -> Option<WinKey> {
        let mut letters = LETTERS.iter().filter(|_| self.win_key);
        let (_, opened) = letters.find(|(letter, opened)| *letter == key && self.has(*opened))?;
        Some(*opened)
    }
}

/// A key that is held repeats itself more often than this, in milliseconds.
const REPEATS_WITHIN: u32 = 1500;

/// A key that goes down or up, before Windows or any app knows of it.
#[derive(Clone, Copy)]
struct Stroke {
    key: VIRTUAL_KEY,
    is_down: bool,
    /// In milliseconds. It begins again after 49 days.
    time: u32,
}

/// What happens to a key.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Verdict {
    /// Windows and the app in front get it.
    Pass,
    /// Nobody gets it.
    Swallow,
    /// Nobody gets it, because it opens this.
    Open(WinKey),
    /// It opens this and goes on, because Windows has seen how it went down.
    OpenAndPass(WinKey),
    /// Nobody gets it, because it is for the switcher. The second value tells whether the
    /// key is held and only repeats itself.
    Switch(SwitchKey, bool),
    /// Alt goes up, which ends the switcher. Windows has seen how it went down.
    Commit,
}

/// The keys that went down for nobody but the dock and are not up yet, and when they last
/// went down. Nobody presses more of them at once.
#[derive(Debug, Clone, Copy, Default)]
struct Taken([Option<(VIRTUAL_KEY, u32)>; 6]);

impl Taken {
    /// Forgets a key. Returns when it last went down.
    fn remove(&mut self, key: VIRTUAL_KEY) -> Option<u32> {
        let is_it = |taken: &Option<(VIRTUAL_KEY, u32)>| taken.is_some_and(|(k, _)| k == key);
        let (_, time) = self.0.iter_mut().find(|taken| is_it(taken))?.take()?;
        Some(time)
    }

    fn add(&mut self, key: VIRTUAL_KEY, time: u32) {
        // The first place is lost only if all of them are taken.
        let free = self.0.iter().position(Option::is_none).unwrap_or(0);
        self.0[free] = Some((key, time));
    }
}

/// All that is known between two keys.
#[derive(Debug, Clone, Copy, Default)]
struct Watch {
    /// The Windows key went down, and nothing else after it.
    is_alone: bool,
    /// Alt+Tab was pressed, and Alt is still down.
    is_switching: bool,
    taken: Taken,
}

impl Watch {
    /// `is_held` tells what Windows believes to be down. The hook may have missed a key:
    /// it sees nothing while the PC is locked.
    fn judge(
        &mut self,
        stroke: Stroke,
        offer: Offer,
        is_held: impl Fn(VIRTUAL_KEY) -> bool,
    ) -> Verdict {
        let Stroke { key, is_down, time } = stroke;
        match key {
            VK_LWIN | VK_RWIN => return self.judge_win(key, is_down, offer, is_held),
            VK_LMENU | VK_RMENU => {
                // Not if it goes down: whatever was open before is not any more.
                let ends = std::mem::take(&mut self.is_switching) && !is_down;
                self.is_alone = false;
                return if ends { Verdict::Commit } else { Verdict::Pass };
            }
            _ => {}
        }
        let last = self.taken.remove(key);
        if !is_down {
            return last.map_or(Verdict::Pass, |_| Verdict::Swallow);
        }
        self.is_alone = false;
        self.is_switching &= is_held(VK_MENU);
        // It repeats itself until it goes up, also without Alt or the Windows key.
        let is_repeated = last.is_some_and(|last| time.wrapping_sub(last) < REPEATS_WITHIN);
        let verdict = if self.is_switching {
            self.judge_switching(key, is_repeated, is_held(VK_SHIFT))
        } else if is_repeated {
            Verdict::Swallow
        } else if is_held(key) {
            // An app that has seen it go down waits until it goes up.
            Verdict::Pass
        } else {
            self.judge_chord(key, offer, is_held)
        };
        if verdict != Verdict::Pass {
            self.taken.add(key, time);
        }
        verdict
    }

    fn judge_win(
        &mut self,
        key: VIRTUAL_KEY,
        is_down: bool,
        offer: Offer,
        is_held: impl Fn(VIRTUAL_KEY) -> bool,
    ) -> Verdict {
        if !is_down {
            let is_alone = std::mem::take(&mut self.is_alone);
            return if is_alone {
                Verdict::OpenAndPass(WinKey::Launcher)
            } else {
                Verdict::Pass
            };
        }
        // Otherwise it only repeats itself.
        if !is_held(key) {
            let has_modifier = [VK_SHIFT, VK_CONTROL, VK_MENU].into_iter().any(is_held);
            self.is_alone = offer.win_key && !has_modifier;
        }
        Verdict::Pass
    }

    /// A key that goes down while nothing is open.
    fn judge_chord(
        &mut self,
        key: VIRTUAL_KEY,
        offer: Offer,
        is_held: impl Fn(VIRTUAL_KEY) -> bool,
    ) -> Verdict {
        let has_win = is_held(VK_LWIN) || is_held(VK_RWIN);
        let (shift, ctrl, alt) = (is_held(VK_SHIFT), is_held(VK_CONTROL), is_held(VK_MENU));
        // Ctrl+Alt+Tab is another shortcut of Windows, and AltGr is Ctrl and Alt.
        if offer.switcher && key == VK_TAB && alt && !ctrl && !has_win {
            self.is_switching = true;
            return self.judge_switching(key, false, shift);
        }
        match offer.letter(key) {
            Some(opened) if has_win && !(shift || ctrl || alt) => Verdict::Open(opened),
            _ => Verdict::Pass,
        }
    }

    /// A key that goes down while the switcher is open.
    fn judge_switching(&mut self, key: VIRTUAL_KEY, is_repeated: bool, shift: bool) -> Verdict {
        let meant = match key {
            VK_TAB if shift => SwitchKey::Previous,
            VK_TAB | VK_RIGHT => SwitchKey::Next,
            VK_LEFT => SwitchKey::Previous,
            VK_UP => SwitchKey::Up,
            VK_DOWN => SwitchKey::Down,
            // Each of these is meant once, however long it is held.
            VK_DELETE | VK_W if !is_repeated => SwitchKey::Close,
            VK_ESCAPE if !is_repeated => SwitchKey::Cancel,
            key if is_for_windows(key) => return Verdict::Pass,
            // The app behind the switcher would take it for a shortcut, such as Alt+F4.
            _ => return Verdict::Swallow,
        };
        self.is_switching = meant != SwitchKey::Cancel;
        Verdict::Switch(meant, is_repeated)
    }
}

/// Keys that mean nothing to the app in front: the modifiers, those for the volume and the
/// music, and the one that takes a picture of the screen.
fn is_for_windows(key: VIRTUAL_KEY) -> bool {
    let is_modifier = matches!(
        key,
        VK_LSHIFT | VK_RSHIFT | VK_SHIFT | VK_LCONTROL | VK_RCONTROL | VK_CONTROL | VK_CAPITAL
    );
    is_modifier || key == VK_SNAPSHOT || (VK_BROWSER_BACK.0..=VK_LAUNCH_APP2.0).contains(&key.0)
}

/// Whether Alt is down. Never while the PC is locked, or while Windows asks about an
/// administrator: nobody else sees the keys there.
pub fn is_alt_held() -> bool {
    // SAFETY: no preconditions. The highest bit tells whether the key is down.
    unsafe { GetAsyncKeyState(VK_MENU.0.into()) < 0 }
}

/// What the `wParam` of `WM_WIN_KEY` stands for.
pub fn event_of(code: usize) -> Option<AppEvent> {
    WinKey::ALL.get(code).copied().map(AppEvent::WinKey)
}

/// What the parameters of `WM_SWITCH_KEY` stand for.
pub fn switch_event_of(code: usize, is_repeated: isize) -> Option<AppEvent> {
    let key = SwitchKey::ALL.get(code).copied()?;
    let is_repeated = is_repeated != 0;
    Some(AppEvent::Switch { key, is_repeated })
}

/// `None` for a key that the dock has pressed itself.
fn stroke_of(message: u32, key: &KBDLLHOOKSTRUCT) -> Option<Stroke> {
    let is_down = match message {
        WM_KEYDOWN | WM_SYSKEYDOWN => true,
        WM_KEYUP | WM_SYSKEYUP => false,
        _ => return None,
    };
    let stroke = Stroke {
        key: VIRTUAL_KEY(key.vkCode as u16),
        is_down,
        time: key.time,
    };
    (key.dwExtraInfo != OWN_KEY).then_some(stroke)
}

// ----- hook ---------------------------------------------------------------

/// What the hook knows.
#[derive(Clone, Copy)]
struct Hooked {
    /// The dock.
    window: WindowId,
    offer: Offer,
    watch: Watch,
}

// Only the thread of the hook has one.
thread_local! {
    static HOOKED: Cell<Option<Hooked>> = const { Cell::new(None) };
}

/// Takes the keys of an offer from Windows for as long as this value exists.
///
/// The hook has a thread of its own, because every key of the PC waits for it.
pub struct KeyHook {
    offer: Offer,
    _thread: MessageThread,
}

impl KeyHook {
    /// `window` gets `WM_WIN_KEY` and `WM_SWITCH_KEY`.
    pub fn start(window: WindowId, offer: Offer) -> Self {
        let hooked = Hooked {
            window,
            offer,
            watch: Watch::default(),
        };
        let serve = move || serve(hooked);
        Self {
            offer,
            _thread: MessageThread::start("win-key", THREAD_PRIORITY_TIME_CRITICAL, serve),
        }
    }

    pub fn offer(&self) -> Offer {
        self.offer
    }
}

fn serve(hooked: Hooked) {
    HOOKED.set(Some(hooked));
    // SAFETY: the hook belongs to this thread and calls a function of this module, which
    // is always loaded.
    unsafe {
        let module = GetModuleHandleW(None).unwrap_or_default();
        let hook = SetWindowsHookExW(WH_KEYBOARD_LL, Some(on_key), Some(module.into()), 0);
        let hook = match hook {
            Ok(hook) => hook,
            Err(error) => return tracing::error!(%error, "the keys stay with Windows"),
        };
        // Windows calls the hook in here.
        while GetMessageW(&mut MSG::default(), None, 0, 0).0 > 0 {}
        if let Err(error) = UnhookWindowsHookEx(hook) {
            tracing::error!(%error, "cannot remove the hook");
        }
    }
}

/// Every key of the PC waits until this returns, so it only looks and posts.
unsafe extern "system" fn on_key(code: i32, message: WPARAM, data: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 {
        #[cfg(test)]
        tests::SEEN.fetch_add(1, std::sync::atomic::Ordering::AcqRel);
        // SAFETY: with this code, Windows passes such a structure.
        let key = unsafe { &*(data.0 as *const KBDLLHOOKSTRUCT) };
        if stroke_of(message.0 as u32, key).is_some_and(is_taken) {
            return LRESULT(1);
        }
    }
    // SAFETY: the parameters are passed on as they are.
    unsafe { CallNextHookEx(None, code, message, data) }
}

/// Tells the dock what the key stands for. Returns whether nobody else may get it.
fn is_taken(stroke: Stroke) -> bool {
    let Some(mut hooked) = HOOKED.get() else {
        return false;
    };
    // SAFETY: no preconditions. The highest bit tells whether the key is down.
    let is_held = |key: VIRTUAL_KEY| unsafe { GetAsyncKeyState(key.0.into()) } < 0;
    let verdict = hooked.watch.judge(stroke, hooked.offer, is_held);
    HOOKED.set(Some(hooked));
    let (message, code, is_repeated) = match verdict {
        Verdict::Pass => return false,
        Verdict::Swallow => return true,
        Verdict::Open(opened) | Verdict::OpenAndPass(opened) => {
            (WM_WIN_KEY, opened as usize, false)
        }
        Verdict::Switch(key, is_repeated) => (WM_SWITCH_KEY, key as usize, is_repeated),
        Verdict::Commit => (WM_SWITCH_KEY, SwitchKey::Commit as usize, false),
    };
    // Windows sees this one before the Windows key goes up, and leaves Start closed. The
    // same goes for Alt and the menu bar of the app in front.
    press_unassigned_key();
    // SAFETY: posting never waits, and fails harmlessly if the window is gone.
    unsafe {
        let window = Some(hwnd(hooked.window));
        let _ = PostMessageW(window, message, WPARAM(code), LPARAM(is_repeated.into()));
    }
    !matches!(verdict, Verdict::OpenAndPass(_) | Verdict::Commit)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::events::Surface;
    use crate::platform::window::{EventQueue, OverlayWindow};
    use crate::platform::{live_test_lock, window_id};
    use std::collections::HashSet;
    use std::rc::Rc;
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::time::{Duration, Instant};
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP,
    };
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        VK_F23, VK_F4, VK_LCONTROL, VK_RSHIFT, VK_SPACE, VK_VOLUME_UP,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        DispatchMessageW, PeekMessageW, PM_REMOVE, WM_NULL,
    };

    /// Every key that these tests press, and the name that it has in them.
    fn code(name: &str) -> VIRTUAL_KEY {
        match name {
            "Win" => VK_LWIN,
            "RWin" => VK_RWIN,
            "Shift" => VK_RSHIFT,
            "Ctrl" => VK_LCONTROL,
            "Alt" => VK_LMENU,
            "RAlt" => VK_RMENU,
            "Tab" => VK_TAB,
            "Esc" => VK_ESCAPE,
            "Del" => VK_DELETE,
            "Left" => VK_LEFT,
            "Right" => VK_RIGHT,
            "Up" => VK_UP,
            "Down" => VK_DOWN,
            "Space" => VK_SPACE,
            "F4" => VK_F4,
            "F23" => VK_F23,
            "Louder" => VK_VOLUME_UP,
            "Print" => VK_SNAPSHOT,
            letter => VIRTUAL_KEY(letter.bytes().next().unwrap().into()),
        }
    }

    const EVERYTHING: Offer = Offer {
        win_key: true,
        control_center: true,
        clipboard: true,
        switcher: true,
    };

    /// A keyboard, and behind the hook Windows with an app that somebody types into.
    struct Desk {
        watch: Watch,
        offer: Offer,
        time: u32,
        /// What Windows believes to be down. It does not know of a key that was taken.
        held: HashSet<u16>,
        /// Whether Windows would open Start now, if its key went up.
        is_alone: bool,
        /// Whether the app would go into its menu bar now, if Alt went up.
        is_alt_alone: bool,
        /// What the dock opened.
        opened: Vec<WinKey>,
        /// What the switcher of the dock was told, and whether the key only repeated itself.
        switched: Vec<(SwitchKey, bool)>,
        /// What Windows did, such as `Start` or `Win+E`.
        did: Vec<String>,
        typed: String,
    }

    impl Desk {
        fn new() -> Self {
            Self {
                watch: Watch::default(),
                offer: EVERYTHING,
                time: u32::MAX - 100, // It starts again every 49 days.
                held: HashSet::new(),
                is_alone: false,
                is_alt_alone: false,
                opened: Vec::new(),
                switched: Vec::new(),
                did: Vec::new(),
                typed: String::new(),
            }
        }

        fn has(&self, keys: [VIRTUAL_KEY; 2]) -> bool {
            keys.iter().any(|key| self.held.contains(&key.0))
        }

        /// The dock presses a key that nobody knows, so nothing was pressed alone.
        fn end_alone(&mut self) {
            (self.is_alone, self.is_alt_alone) = (false, false);
        }

        /// Presses and releases keys: `+Win +E -E -Win`. One that is held repeats itself.
        fn play(&mut self, strokes: &str) {
            for stroke in strokes.split(' ') {
                let (way, name) = stroke.split_at(1);
                self.time = self.time.wrapping_add(35);
                self.stroke(name, way == "+");
            }
        }

        fn stroke(&mut self, name: &str, is_down: bool) {
            let key = code(name);
            let time = self.time;
            let held = &self.held;
            let is_held = |key: VIRTUAL_KEY| match key {
                VK_SHIFT => held.contains(&VK_RSHIFT.0),
                VK_CONTROL => held.contains(&VK_LCONTROL.0),
                VK_MENU => held.contains(&VK_LMENU.0) || held.contains(&VK_RMENU.0),
                key => held.contains(&key.0),
            };
            let stroke = Stroke { key, is_down, time };
            match self.watch.judge(stroke, self.offer, is_held) {
                Verdict::Pass => {}
                Verdict::Swallow => return,
                Verdict::Open(opened) => {
                    self.opened.push(opened);
                    return self.end_alone();
                }
                Verdict::OpenAndPass(opened) => {
                    self.opened.push(opened);
                    self.end_alone();
                }
                Verdict::Switch(key, is_repeated) => {
                    self.switched.push((key, is_repeated));
                    return self.end_alone();
                }
                Verdict::Commit => {
                    self.switched.push((SwitchKey::Commit, false));
                    self.end_alone();
                }
            }
            let (is_win, is_alt) = (name.ends_with("Win"), name.ends_with("Alt"));
            let is_modifier = ["Shift", "Ctrl"].contains(&name);
            if !is_down {
                self.held.remove(&key.0);
                if is_win && std::mem::take(&mut self.is_alone) {
                    self.did.push("Start".to_owned());
                } else if is_alt && std::mem::take(&mut self.is_alt_alone) {
                    self.did.push("Menu bar".to_owned());
                }
            } else {
                let is_new = self.held.insert(key.0);
                if is_win {
                    self.is_alone |= is_new;
                } else if is_alt {
                    self.is_alt_alone |= is_new;
                } else {
                    self.end_alone();
                    if self.has([VK_LWIN, VK_RWIN]) {
                        self.did.push(format!("Win+{name}"));
                    } else if self.has([VK_LMENU, VK_RMENU]) && !is_modifier {
                        self.did.push(format!("Alt+{name}"));
                    } else if name.len() == 1 {
                        self.typed.push_str(name);
                    }
                }
            }
        }
    }

    /// What the dock opens, what Windows does, and what is typed.
    fn played(strokes: &str) -> (Vec<WinKey>, Vec<String>, String) {
        let mut desk = Desk::new();
        desk.play(strokes);
        assert!(
            desk.held.is_empty(),
            "{strokes}: Windows believes {:?}",
            desk.held
        );
        (desk.opened, desk.did, desk.typed)
    }

    #[test]
    fn the_windows_key_alone_opens_the_launcher_and_not_start() {
        for strokes in [
            "+Win -Win",
            "+RWin -RWin",
            // However long it is held.
            "+Win +Win +Win +Win -Win",
        ] {
            let expected = (vec![WinKey::Launcher], vec![], String::new());
            assert_eq!(played(strokes), expected, "{strokes}");
        }
        // Whoever types fast presses the next key before the last one is up.
        let (opened, did, typed) = played("+B +Win -B -Win");
        assert_eq!((opened, &*typed), (vec![WinKey::Launcher], "B"));
        assert!(did.is_empty());
        let (opened, ..) = played("+Win -Win +Win -Win");
        assert_eq!(opened.len(), 2, "it closes the launcher again");
    }

    #[test]
    fn six_keys_open_what_the_dock_has_for_them() {
        for (letter, opened) in [
            ("Tab", WinKey::Overview),
            ("S", WinKey::Launcher),
            ("X", WinKey::PowerMenu),
            ("P", WinKey::Project),
            ("A", WinKey::ControlCenter),
            ("V", WinKey::Clipboard),
        ] {
            for strokes in [
                "+Win +S -S -Win",
                "+RWin +S -S -RWin",
                "+Win +S -Win -S",
                // Held down, it repeats itself, also after the Windows key has gone up.
                "+Win +S +S +S -S -Win",
                "+Win +S +S -Win +S +S -S",
            ] {
                let strokes = strokes.replace('S', letter);
                let expected = (vec![opened], vec![], String::new());
                assert_eq!(played(&strokes), expected, "{strokes}");
            }
        }
        let (opened, did, _) = played("+Win +S -S +S -S +X -X -Win");
        let twice = [WinKey::Launcher, WinKey::Launcher, WinKey::PowerMenu];
        assert_eq!(opened, twice);
        assert!(did.is_empty());
    }

    #[test]
    fn every_other_shortcut_stays_with_windows() {
        let digits = ('0'..='9').map(String::from);
        let letters = ('B'..='Z')
            .filter(|c| !"SXPV".contains(*c))
            .map(String::from);
        let others = ["Left", "Right", "Space"].map(String::from);
        for key in digits.chain(letters).chain(others) {
            for strokes in [
                format!("+Win +{key} -{key} -Win"),
                format!("+Win +{key} -Win -{key}"),
                format!("+Win +Win +{key} -{key} -Win"),
            ] {
                let (opened, did, typed) = played(&strokes);
                assert!(opened.is_empty() && typed.is_empty(), "{strokes}");
                assert_eq!(did, [format!("Win+{key}")], "{strokes}");
            }
        }
    }

    /// Win+Shift+S takes a picture of the screen.
    #[test]
    fn a_second_modifier_makes_it_a_shortcut_of_windows() {
        for modifier in ["Shift", "Ctrl", "Alt"] {
            for letter in ["S", "X", "P", "A", "V", "Tab"] {
                let chord = format!("Win+{letter}");
                for strokes in [
                    format!("+Win +{modifier} +{letter} -{letter} -{modifier} -Win"),
                    format!("+{modifier} +Win +{letter} -{letter} -Win -{modifier}"),
                ] {
                    let (opened, did, _) = played(&strokes);
                    assert!(opened.is_empty(), "{strokes}");
                    assert_eq!(did.last(), Some(&chord), "{strokes}");
                }
            }
            // Neither is a modifier with the Windows key a key alone.
            for strokes in [
                format!("+{modifier} +Win -Win -{modifier}"),
                format!("+Win +{modifier} -{modifier} -Win"),
            ] {
                assert!(played(&strokes).0.is_empty(), "{strokes}");
            }
        }
        // The desktops of Windows.
        for key in ["Left", "Right", "D", "F4"] {
            let (opened, did, _) = played(&format!("+Win +Ctrl +{key} -{key} -Ctrl -Win"));
            assert!(opened.is_empty() && did.contains(&format!("Win+{key}")));
        }
        // The key for Copilot.
        let (opened, ..) = played("+Win +Shift +F23 -F23 -Shift -Win");
        assert!(opened.is_empty());
    }

    #[test]
    fn what_is_typed_arrives() {
        let (opened, did, typed) = played("+S -S +P +A -P +S -A -S +X -X +Shift +A -A -Shift");
        assert!(opened.is_empty() && did.is_empty());
        assert_eq!(typed, "SPASXA");
        // The app has seen it go down, and has to see it go up.
        let (opened, _, typed) = played("+S +Win +S -S -Win");
        assert!(opened.is_empty());
        assert_eq!(typed, "S");
    }

    /// Win+L: the keys go up while the PC is locked, and nobody tells the hook.
    #[test]
    fn a_key_that_went_up_unseen_is_forgotten() {
        let mut desk = Desk::new();
        desk.play("+Win +L");
        desk.held.clear();
        desk.play("+S -S +P -P");
        assert_eq!((&*desk.typed, desk.opened.len()), ("SP", 0));
        desk.play("+Win -Win");
        assert_eq!(desk.opened, [WinKey::Launcher]);

        let mut desk = Desk::new();
        desk.play("+Win +S");
        desk.held.clear();
        desk.time = desk.time.wrapping_add(5000);
        desk.play("+S -S +S -S");
        assert_eq!((&*desk.typed, desk.opened.len()), ("SS", 1));
    }

    #[test]
    fn a_letter_stays_with_windows_if_the_dock_has_nothing_for_it() {
        for (offer, letter) in [
            (
                Offer {
                    control_center: false,
                    ..EVERYTHING
                },
                'A',
            ),
            (
                Offer {
                    clipboard: false,
                    ..EVERYTHING
                },
                'V',
            ),
        ] {
            let mut desk = Desk::new();
            desk.offer = offer;
            desk.play(&format!(
                "+Win +{letter} +{letter} -{letter} -Win +Win +S -S -Win"
            ));
            assert_eq!(desk.did, [format!("Win+{letter}"), format!("Win+{letter}")]);
            assert_eq!(desk.opened, [WinKey::Launcher]);
        }
        for (letter, _) in LETTERS {
            assert!(EVERYTHING.letter(letter).is_some());
        }
    }

    /// What the switcher is told, for each key.
    fn switched(strokes: &str) -> Vec<(SwitchKey, bool)> {
        let mut desk = Desk::new();
        desk.play(strokes);
        assert!(desk.held.is_empty(), "{strokes}: {:?}", desk.held);
        // Neither the app in front nor Windows notices any of it.
        assert!(desk.did.is_empty(), "{strokes}: {:?}", desk.did);
        assert!(desk.typed.is_empty() && desk.opened.is_empty(), "{strokes}");
        desk.switched
    }

    #[test]
    fn alt_and_tab_go_through_the_windows() {
        use SwitchKey::{Cancel, Close, Commit, Down, Next, Previous, Up};
        for (strokes, expected) in [
            ("+Alt +Tab -Tab -Alt", &[Next, Commit] as &[_]),
            ("+RAlt +Tab -Tab -RAlt", &[Next, Commit]),
            // Whoever is fast lets go of Alt first.
            ("+Alt +Tab -Alt -Tab", &[Next, Commit]),
            ("+Alt +Tab -Tab +Tab -Tab -Alt", &[Next, Next, Commit]),
            ("+Alt +Shift +Tab -Tab -Shift -Alt", &[Previous, Commit]),
            ("+Shift +Alt +Tab -Tab -Alt -Shift", &[Previous, Commit]),
            (
                "+Alt +Tab -Tab +Shift +Tab -Tab -Shift -Alt",
                &[Next, Previous, Commit],
            ),
            (
                "+Alt +Tab -Tab +Right -Right +Left -Left +Up -Up +Down -Down -Alt",
                &[Next, Next, Previous, Up, Down, Commit],
            ),
            (
                "+Alt +Tab -Tab +Del -Del +W -W -Alt",
                &[Next, Close, Close, Commit],
            ),
            ("+Alt +Tab -Tab +Esc -Esc -Alt", &[Next, Cancel]),
            ("+Alt +Tab +Esc -Alt -Esc -Tab", &[Next, Cancel]),
            // It begins again while Alt is still held.
            (
                "+Alt +Tab -Tab +Esc -Esc +Tab -Tab -Alt",
                &[Next, Cancel, Next, Commit],
            ),
        ] {
            let expected: Vec<_> = expected.iter().map(|key| (*key, false)).collect();
            assert_eq!(switched(strokes), expected, "{strokes}");
        }
    }

    #[test]
    fn a_key_that_is_held_goes_on_but_closes_only_one_window() {
        use SwitchKey::{Cancel, Close, Commit, Next};
        assert_eq!(
            switched("+Alt +Tab +Tab +Tab -Tab -Alt"),
            [(Next, false), (Next, true), (Next, true), (Commit, false)]
        );
        // Tab repeats itself until it goes up, and the app must not see that.
        assert_eq!(
            switched("+Alt +Tab +Tab -Alt +Tab +Tab -Tab"),
            [(Next, false), (Next, true), (Commit, false)]
        );
        assert_eq!(
            switched("+Alt +Tab -Tab +Del +Del +Del -Del +W +W -W -Alt"),
            [
                (Next, false),
                (Close, false),
                (Close, false),
                (Commit, false)
            ]
        );
        assert_eq!(
            switched("+Alt +Tab -Tab +Esc +Esc +Esc -Esc -Alt"),
            [(Next, false), (Cancel, false)]
        );
    }

    /// Alt+F4 would close the app behind the switcher.
    #[test]
    fn the_app_in_front_gets_nothing_while_the_switcher_is_open() {
        use SwitchKey::{Commit, Next};
        let through = [(Next, false), (Commit, false)];
        for key in ["F4", "Space", "E", "S", "0"] {
            for strokes in [
                format!("+Alt +Tab -Tab +{key} +{key} -{key} -Alt"),
                format!("+Alt +Tab -Tab +{key} -Alt -{key}"),
            ] {
                assert_eq!(switched(&strokes), through, "{strokes}");
            }
        }
        // The volume and a picture of the screen are for Windows.
        for key in ["Louder", "Print"] {
            let mut desk = Desk::new();
            desk.play(&format!("+Alt +Tab -Tab +{key} -{key} -Alt"));
            assert_eq!(desk.did, [format!("Alt+{key}")]);
            assert_eq!(desk.switched, through);
        }
    }

    #[test]
    fn every_other_shortcut_with_alt_stays_as_it_is() {
        for key in ["F4", "Esc", "Space", "Left", "Del", "W", "E", "Print"] {
            let (_, did, typed) = played(&format!("+Alt +{key} -{key} -Alt"));
            assert_eq!(did, [format!("Alt+{key}")]);
            assert!(typed.is_empty());
        }
        assert_eq!(played("+Alt -Alt").1, ["Menu bar"]);
        // Ctrl+Alt+Tab stays open without a key, and AltGr is Ctrl and Alt.
        for strokes in [
            "+Ctrl +Alt +Tab -Tab -Alt -Ctrl",
            "+Alt +Ctrl +Tab -Tab -Ctrl -Alt",
            "+Ctrl +RAlt +Tab -Tab -RAlt -Ctrl",
            "+Win +Alt +Tab -Tab -Alt -Win",
            "+Tab -Tab",
            "+Shift +Tab -Tab -Shift",
        ] {
            let mut desk = Desk::new();
            desk.play(strokes);
            assert!(desk.switched.is_empty(), "{strokes}");
            assert!(desk.opened.is_empty() && desk.held.is_empty(), "{strokes}");
        }
        // The app has seen it go down, and has to see it go up.
        let mut desk = Desk::new();
        desk.play("+Tab +Alt +Tab -Tab -Alt");
        assert!(desk.switched.is_empty() && desk.held.is_empty());
    }

    /// The PC was locked, or a question of Windows about an administrator came up.
    #[test]
    fn alt_that_went_up_unseen_ends_the_switcher() {
        let mut desk = Desk::new();
        desk.play("+Alt +Tab -Tab");
        desk.held.clear();
        desk.play("+E -E +W -W +Del -Del");
        assert_eq!(desk.typed, "EW");
        assert_eq!(desk.switched, [(SwitchKey::Next, false)]);
        desk.play("+Alt -Alt");
        assert_eq!(desk.did, ["Menu bar"], "nothing to go to any more");
        assert_eq!(desk.switched.len(), 1);
        desk.play("+Alt +Tab -Tab -Alt");
        assert_eq!(desk.switched.len(), 3);
    }

    #[test]
    fn each_of_the_two_settings_works_without_the_other() {
        let mut desk = Desk::new();
        desk.offer = Offer {
            switcher: false,
            ..EVERYTHING
        };
        desk.play("+Alt +Tab -Tab -Alt +Win -Win +Win +Tab -Tab -Win");
        assert_eq!(desk.did, ["Alt+Tab"]);
        assert!(desk.switched.is_empty());
        assert_eq!(desk.opened, [WinKey::Launcher, WinKey::Overview]);

        let mut desk = Desk::new();
        desk.offer = Offer {
            win_key: false,
            ..EVERYTHING
        };
        desk.play("+Alt +Tab -Tab -Alt +Win -Win +Win +Tab -Tab -Win +Win +S -S -Win");
        assert_eq!(desk.did, ["Start", "Win+Tab", "Win+S"]);
        assert!(desk.opened.is_empty());
        assert_eq!(desk.switched.len(), 2);

        assert!(EVERYTHING.is_anything() && desk.offer.is_anything());
        assert!(!Offer::default().is_anything());
        let parts = Offer {
            win_key: false,
            switcher: false,
            ..EVERYTHING
        };
        assert!(!parts.is_anything(), "nothing to hook for");
    }

    #[test]
    fn the_keys_of_the_dock_itself_do_not_count() {
        let key = |own| KBDLLHOOKSTRUCT {
            vkCode: VK_LWIN.0.into(),
            time: 7,
            dwExtraInfo: own,
            ..Default::default()
        };
        for (message, is_down) in [
            (WM_KEYDOWN, true),
            (WM_SYSKEYDOWN, true),
            (WM_KEYUP, false),
            (WM_SYSKEYUP, false),
        ] {
            let stroke = stroke_of(message, &key(0)).unwrap();
            assert_eq!((stroke.key, stroke.time), (VK_LWIN, 7));
            assert_eq!(stroke.is_down, is_down);
            assert!(stroke_of(message, &key(OWN_KEY)).is_none());
        }
        assert!(stroke_of(WM_NULL, &key(0)).is_none());
    }

    #[test]
    fn the_message_tells_what_to_open() {
        for key in WinKey::ALL {
            assert_eq!(event_of(key as usize), Some(AppEvent::WinKey(key)));
        }
        assert_eq!(event_of(WinKey::ALL.len()), None);
        for key in SwitchKey::ALL {
            for is_repeated in [false, true] {
                let event = AppEvent::Switch { key, is_repeated };
                let found = switch_event_of(key as usize, isize::from(is_repeated));
                assert_eq!(found, Some(event));
            }
        }
        assert_eq!(switch_event_of(SwitchKey::ALL.len(), 0), None);
    }

    /// How often Windows has called the hook.
    pub(super) static SEEN: AtomicU32 = AtomicU32::new(0);

    /// Presses a key that means nothing to any app.
    fn press_nothing() {
        let input = |flags| INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: VIRTUAL_KEY(0xE8),
                    dwFlags: flags,
                    ..Default::default()
                },
            },
        };
        let inputs = [input(Default::default()), input(KEYEVENTF_KEYUP)];
        // SAFETY: the slice holds initialized keyboard inputs.
        let sent = unsafe { SendInput(&inputs, size_of::<INPUT>() as i32) };
        assert_eq!(sent, 2);
    }

    fn is_seen_within(time: Duration) -> bool {
        let (before, start) = (SEEN.load(Ordering::Acquire), Instant::now());
        while start.elapsed() < time {
            press_nothing();
            if SEEN.load(Ordering::Acquire) != before {
                return true;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        false
    }

    #[test]
    fn there_is_a_hook_only_as_long_as_it_is_wanted() {
        let _live = live_test_lock();
        let queue = Rc::new(EventQueue::default());
        let window = OverlayWindow::new(Surface::Dock, queue.clone()).unwrap();
        let (soon, moment) = (Duration::from_secs(5), Duration::from_millis(60));
        assert!(!is_seen_within(moment), "nobody has asked for one");
        let less = Offer {
            clipboard: false,
            ..EVERYTHING
        };
        for offer in [EVERYTHING, less] {
            let hook = KeyHook::start(window_id(window.hwnd()), offer);
            assert_eq!(hook.offer(), offer);
            assert!(is_seen_within(soon));
            let start = Instant::now();
            drop(hook);
            assert!(start.elapsed() < Duration::from_millis(150));
            assert!(!is_seen_within(moment), "it is gone");
        }
        // Also if it goes before it was there.
        drop(KeyHook::start(window_id(window.hwnd()), EVERYTHING));
        assert!(!is_seen_within(moment));
        // A key that nobody knows opens nothing.
        let mut message = MSG::default();
        // SAFETY: a standard message loop.
        unsafe {
            while PeekMessageW(&mut message, None, 0, 0, PM_REMOVE).as_bool() {
                DispatchMessageW(&message);
            }
        }
        let events = std::iter::from_fn(|| queue.pop());
        let opens = |e: &AppEvent| matches!(e, AppEvent::WinKey(_) | AppEvent::Switch { .. });
        assert_eq!(events.filter(opens).count(), 0);
    }

    /// Nothing else in the dock may look at the keys or the mouse of other apps.
    #[test]
    fn this_is_the_only_hook() {
        fn check(folder: &std::path::Path) {
            for entry in std::fs::read_dir(folder).unwrap().flatten() {
                let path = entry.path();
                if path.is_dir() {
                    check(&path);
                } else if !path.ends_with("win_key.rs") {
                    let text = std::fs::read_to_string(&path).unwrap();
                    for name in [
                        "SetWindowsHook",
                        "WH_KEYBOARD",
                        "WH_MOUSE",
                        "RIDEV_NOLEGACY",
                    ] {
                        assert!(!text.contains(name), "{name} in {path:?}");
                    }
                }
            }
        }
        check(&std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src"));
    }
}
