//! The Windows key opens the launcher of the dock instead of Start, if the user wants that.
//!
//! Windows has no other way for it than a hook that sees every key. So there is one only
//! while the setting is on and nothing covers the screen, and it looks at nothing but the
//! Windows key and the five letters that go with it. It stores no key and writes none down.

use std::cell::Cell;

use windows::Win32::Foundation::{LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::THREAD_PRIORITY_TIME_CRITICAL;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, VIRTUAL_KEY, VK_A, VK_CONTROL, VK_LWIN, VK_MENU, VK_P, VK_RWIN, VK_S,
    VK_SHIFT, VK_V, VK_X,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, GetMessageW, PostMessageW, SetWindowsHookExW, UnhookWindowsHookEx, HC_ACTION,
    KBDLLHOOKSTRUCT, MSG, WH_KEYBOARD_LL, WM_KEYDOWN, WM_KEYUP, WM_SYSKEYDOWN, WM_SYSKEYUP,
};

use super::hwnd;
use super::system_controls::{press_unassigned_key, OWN_KEY};
use super::window::WM_WIN_KEY;
use super::worker::MessageThread;
use crate::core::events::{AppEvent, WinKey, WindowId};

/// What the dock has for a letter.
const LETTERS: [(VIRTUAL_KEY, WinKey); 5] = [
    (VK_S, WinKey::Launcher),
    (VK_X, WinKey::PowerMenu),
    (VK_P, WinKey::Project),
    (VK_A, WinKey::ControlCenter),
    (VK_V, WinKey::Clipboard),
];

/// What the user can switch off in the dock. Its letter stays with Windows then.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Offer {
    pub control_center: bool,
    pub clipboard: bool,
}

impl Offer {
    fn has(self, opened: WinKey) -> bool {
        match opened {
            WinKey::ControlCenter => self.control_center,
            WinKey::Clipboard => self.clipboard,
            WinKey::Launcher | WinKey::PowerMenu | WinKey::Project => true,
        }
    }

    /// The place of a letter in `LETTERS`.
    fn letter(self, key: VIRTUAL_KEY) -> Option<usize> {
        let mut letters = LETTERS.iter();
        letters.position(|(letter, opened)| *letter == key && self.has(*opened))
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
}

/// All that is known between two keys.
#[derive(Debug, Clone, Copy, Default)]
struct Watch {
    /// The Windows key went down, and nothing else after it.
    is_alone: bool,
    /// The letters that were taken and are not up yet, and when they last went down.
    taken: [Option<u32>; LETTERS.len()],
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
        let has_modifier = || [VK_SHIFT, VK_CONTROL, VK_MENU].into_iter().any(&is_held);
        if key == VK_LWIN || key == VK_RWIN {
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
                self.is_alone = !has_modifier();
            }
            return Verdict::Pass;
        }
        let index = offer.letter(key);
        if !is_down {
            let taken = index.and_then(|index| self.taken[index].take());
            return taken.map_or(Verdict::Pass, |_| Verdict::Swallow);
        }
        self.is_alone = false;
        let Some(index) = index else {
            return Verdict::Pass;
        };
        // It repeats itself until it goes up, also without the Windows key.
        let last = self.taken[index].take();
        if last.is_some_and(|last| time.wrapping_sub(last) < REPEATS_WITHIN) {
            self.taken[index] = Some(time);
            return Verdict::Swallow;
        }
        // An app that has seen it go down waits until it goes up.
        let is_chord = (is_held(VK_LWIN) || is_held(VK_RWIN)) && !is_held(key);
        if !is_chord || has_modifier() {
            return Verdict::Pass;
        }
        self.taken[index] = Some(time);
        Verdict::Open(LETTERS[index].1)
    }
}

/// What the `wParam` of `WM_WIN_KEY` stands for.
pub fn event_of(code: usize) -> Option<AppEvent> {
    WinKey::ALL.get(code).copied().map(AppEvent::WinKey)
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

/// Replaces the Windows key for as long as this value exists.
///
/// The hook has a thread of its own, because every key of the PC waits for it.
pub struct WinKeyHook {
    offer: Offer,
    _thread: MessageThread,
}

impl WinKeyHook {
    /// `window` gets `WM_WIN_KEY`.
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
            Err(error) => return tracing::error!(%error, "the Windows key stays as it is"),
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

/// Opens what the key stands for. Returns whether nobody else may get it.
fn is_taken(stroke: Stroke) -> bool {
    let Some(mut hooked) = HOOKED.get() else {
        return false;
    };
    // SAFETY: no preconditions. The highest bit tells whether the key is down.
    let is_held = |key: VIRTUAL_KEY| unsafe { GetAsyncKeyState(key.0.into()) } < 0;
    let verdict = hooked.watch.judge(stroke, hooked.offer, is_held);
    HOOKED.set(Some(hooked));
    let (opened, is_taken) = match verdict {
        Verdict::Pass => return false,
        Verdict::Swallow => return true,
        Verdict::Open(opened) => (opened, true),
        Verdict::OpenAndPass(opened) => (opened, false),
    };
    // Windows sees this one before the Windows key goes up, and leaves Start closed.
    press_unassigned_key();
    // SAFETY: posting never waits, and fails harmlessly if the window is gone.
    unsafe {
        let window = Some(hwnd(hooked.window));
        let _ = PostMessageW(window, WM_WIN_KEY, WPARAM(opened as usize), LPARAM(0));
    }
    is_taken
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
        VK_F23, VK_LCONTROL, VK_LEFT, VK_LMENU, VK_RSHIFT, VK_SPACE, VK_TAB,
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
            "Tab" => VK_TAB,
            "Left" => VK_LEFT,
            "Space" => VK_SPACE,
            "F23" => VK_F23,
            letter => VIRTUAL_KEY(letter.bytes().next().unwrap().into()),
        }
    }

    const EVERYTHING: Offer = Offer {
        control_center: true,
        clipboard: true,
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
        /// What the dock opened.
        opened: Vec<WinKey>,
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
                opened: Vec::new(),
                did: Vec::new(),
                typed: String::new(),
            }
        }

        fn has_win(&self) -> bool {
            [VK_LWIN, VK_RWIN]
                .iter()
                .any(|key| self.held.contains(&key.0))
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
            let is_held = |key: VIRTUAL_KEY| match key {
                VK_SHIFT => self.held.contains(&VK_RSHIFT.0),
                VK_CONTROL => self.held.contains(&VK_LCONTROL.0),
                VK_MENU => self.held.contains(&VK_LMENU.0),
                key => self.held.contains(&key.0),
            };
            let stroke = Stroke { key, is_down, time };
            match self.watch.judge(stroke, self.offer, is_held) {
                Verdict::Pass => {}
                Verdict::Swallow => return,
                Verdict::Open(opened) => {
                    self.opened.push(opened);
                    self.is_alone = false;
                    return;
                }
                Verdict::OpenAndPass(opened) => {
                    self.opened.push(opened);
                    self.is_alone = false;
                }
            }
            let is_win = name.ends_with("Win");
            if !is_down {
                self.held.remove(&key.0);
                if is_win && std::mem::take(&mut self.is_alone) {
                    self.did.push("Start".to_owned());
                }
            } else {
                let is_new = self.held.insert(key.0);
                if is_win {
                    self.is_alone |= is_new;
                } else if self.has_win() {
                    self.is_alone = false;
                    self.did.push(format!("Win+{name}"));
                } else if name.len() == 1 {
                    self.typed.push_str(name);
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
    fn five_letters_open_what_the_dock_has_for_them() {
        for (letter, opened) in [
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
        let others = ["Tab", "Left", "Space"].map(String::from);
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
            for letter in ["S", "X", "P", "A", "V"] {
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
            let hook = WinKeyHook::start(window_id(window.hwnd()), offer);
            assert_eq!(hook.offer(), offer);
            assert!(is_seen_within(soon));
            let start = Instant::now();
            drop(hook);
            assert!(start.elapsed() < Duration::from_millis(150));
            assert!(!is_seen_within(moment), "it is gone");
        }
        // Also if it goes before it was there.
        drop(WinKeyHook::start(window_id(window.hwnd()), EVERYTHING));
        assert!(!is_seen_within(moment));
        // No key but the Windows key opens anything.
        let mut message = MSG::default();
        // SAFETY: a standard message loop.
        unsafe {
            while PeekMessageW(&mut message, None, 0, 0, PM_REMOVE).as_bool() {
                DispatchMessageW(&message);
            }
        }
        let events = std::iter::from_fn(|| queue.pop());
        assert_eq!(
            events.filter(|e| matches!(e, AppEvent::WinKey(_))).count(),
            0
        );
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
