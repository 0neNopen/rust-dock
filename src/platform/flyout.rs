//! The small window of Windows that shows a new volume or brightness.
//!
//! It opens in the place where this dock shows the same on a pill of glass. So it is
//! hidden while the pill is there. Windows itself hides it in the same way when its time
//! is over, and shows it again with the next key. It can be seen for about a millisecond
//! then, and sometimes that is when the display takes its next frame. So it is
//! transparent as well until the pill has gone.

use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::time::Duration;

use windows::core::HSTRING;
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, WPARAM};
use windows::Win32::System::SystemInformation::GetTickCount64;
use windows::Win32::System::Threading::{GetCurrentThreadId, THREAD_PRIORITY_HIGHEST};
use windows::Win32::UI::Accessibility::{SetWinEventHook, UnhookWinEvent, HWINEVENTHOOK};
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, FindWindowExW, GetForegroundWindow, GetLayeredWindowAttributes, GetMessageW,
    GetShellWindow, GetWindowLongPtrW, IsWindowVisible, KillTimer, PostThreadMessageW,
    SetLayeredWindowAttributes, SetTimer, SetWindowLongPtrW, SetWindowPos, CHILDID_SELF,
    EVENT_OBJECT_SHOW, EVENT_OBJECT_UNCLOAKED, GWL_EXSTYLE, LAYERED_WINDOW_ATTRIBUTES_FLAGS,
    LWA_ALPHA, MSG, OBJID_WINDOW, SWP_HIDEWINDOW, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSENDCHANGING,
    SWP_NOSIZE, SWP_NOZORDER, WINEVENT_OUTOFCONTEXT, WM_APP, WM_TIMER, WS_EX_LAYERED,
};

use super::window::window_rect;
use super::worker::MessageThread;
use super::{window_class, window_process_id};
use crate::core::geometry::RectPx;
use crate::core::osd::SHOWN_FOR;

/// The size that it never exceeds, in DIPs. Alt+Tab and Task View are windows of the same
/// class, but they are as large as the screen as soon as they can be seen.
const LARGEST: (i32, i32) = (420, 110);
/// How often the guard looks for one that has appeared without a word.
const LOOK_AGAIN_MS: u32 = 50;
/// As long as the pill can be seen, and a bit longer.
const EXPECTED_FOR: Duration = Duration::from_millis(SHOWN_FOR.as_millis() as u64 + 300);

/// What the size of a window tells.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Size {
    /// It has none yet.
    Unknown,
    Small,
    Large,
}

impl Size {
    fn of(rect: &RectPx, dpi: u32) -> Self {
        let fits = |size: i32, largest: i32| size * 96 <= largest * dpi as i32;
        if rect.width() <= 0 || rect.height() <= 0 {
            Self::Unknown
        } else if fits(rect.width(), LARGEST.0) && fits(rect.height(), LARGEST.1) {
            Self::Small
        } else {
            Self::Large
        }
    }
}

/// Where the flyout comes from.
#[derive(Debug, Clone, Copy)]
struct Host {
    class: &'static str,
    process: u32,
}

impl Host {
    fn explorer() -> Self {
        Self {
            class: "XamlExplorerHostIslandWindow",
            // SAFETY: no preconditions.
            process: window_process_id(unsafe { GetShellWindow() }),
        }
    }

    fn owns(&self, window: HWND) -> bool {
        window_class(window) == self.class && window_process_id(window) == self.process
    }

    /// Whether this window is the flyout.
    fn is_flyout(&self, window: HWND) -> bool {
        if !self.owns(window) {
            return false;
        }
        // SAFETY: read-only queries. A window that is gone has no DPI. Alt+Tab has the
        // focus, and the flyout never does.
        let (dpi, front) = unsafe { (GetDpiForWindow(window), GetForegroundWindow()) };
        let rect = window_rect(window).filter(|_| window != front);
        rect.is_some_and(|rect| Size::of(&rect, dpi) == Size::Small)
    }

    /// Every window of the class, from the top down. `EnumWindows` would leave out the
    /// flyout, because Windows keeps it above all windows of apps.
    fn windows(&self) -> impl Iterator<Item = HWND> {
        /// More than there ever are. A window that is gone ends the search.
        const MOST: usize = 64;
        let class = HSTRING::from(self.class);
        // SAFETY: the class lives for the call.
        let below = move |last| unsafe { FindWindowExW(None, last, &class, None) }.ok();
        std::iter::successors(below(None), move |last| below(Some(*last))).take(MOST)
    }

    fn flyouts(&self) -> impl Iterator<Item = HWND> + '_ {
        self.windows().filter(|window| self.is_flyout(*window))
    }

    /// Puts a veil over every flyout that has none.
    fn cover(&self, veils: &mut Vec<Veil>, opacity: u8) {
        for window in self.flyouts() {
            if !veils.iter().any(|veil| veil.window == window) {
                veils.extend(Veil::over(*self, window, opacity));
            }
        }
    }

    /// Makes every flyout transparent, and hides it.
    fn put_away(&self, veils: &mut Vec<Veil>) {
        // One that has grown is another window of the same class.
        veils.retain(|veil| self.is_flyout(veil.window));
        // First that, because it works at once.
        for veil in veils.iter() {
            veil.set_opacity(0);
        }
        self.flyouts().for_each(hide);
        self.cover(veils, 0);
    }

    /// Lifts the veils that a dock has left behind, because it ended without a warning.
    fn repair(&self) {
        let is_left = |window: &HWND| opacity(*window) == Some(0);
        for window in self.flyouts().filter(is_left) {
            drop(Veil::over(*self, window, u8::MAX));
        }
    }
}

/// Hides a window, if it can be seen now, and waits until Explorer knows of that.
///
/// `ShowWindowAsync` would leave it to Explorer, which is busy just then: that took up to
/// 36 ms after the first key, and this never more than 10.
fn hide(window: HWND) {
    let only_that = SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE;
    let flags = SWP_HIDEWINDOW | SWP_NOSENDCHANGING | only_that;
    // SAFETY: a window that is gone makes these fail harmlessly.
    unsafe {
        if IsWindowVisible(window).as_bool() {
            let _ = SetWindowPos(window, None, 0, 0, 0, 0, flags);
        }
    }
}

// ----- veil ---------------------------------------------------------------

const LAYERED: isize = WS_EX_LAYERED.0 as isize;

/// The opacity that somebody has given to a whole window. Most have none.
fn opacity(window: HWND) -> Option<u8> {
    let (mut opacity, mut flags) = (0, LAYERED_WINDOW_ATTRIBUTES_FLAGS(0));
    let (alpha, kind) = (&raw mut opacity, &raw mut flags);
    // SAFETY: both can be written, and a window that is gone makes it fail.
    let known = unsafe { GetLayeredWindowAttributes(window, None, Some(alpha), Some(kind)) };
    known.ok().filter(|()| flags.contains(LWA_ALPHA))?;
    Some(opacity)
}

/// Can make a window transparent at any time, whoever shows it.
///
/// The window needs a style for that, and Explorer has to agree to it. That can take some
/// milliseconds while the flyout opens. So the window gets it long before, and keeps it
/// for as long as this value exists. The opacity then changes without Explorer.
struct Veil {
    host: Host,
    window: HWND,
    /// Whether the window has the style only because of this.
    adds_style: bool,
}

impl Veil {
    /// Fails if Windows itself lets this window fade.
    fn over(host: Host, window: HWND, opacity: u8) -> Option<Self> {
        let adds_style = match self::opacity(window) {
            // The other one is a veil that was left behind.
            None | Some(0) => true,
            Some(u8::MAX) => false,
            Some(_) => return None,
        };
        // SAFETY: both fail harmlessly if the window is gone, or belongs to somebody who
        // does not allow it.
        unsafe {
            let style = GetWindowLongPtrW(window, GWL_EXSTYLE);
            SetWindowLongPtrW(window, GWL_EXSTYLE, style | LAYERED);
        }
        let veil = Self {
            host,
            window,
            adds_style,
        };
        veil.set_opacity(opacity).then_some(veil)
    }

    /// Returns whether it worked.
    fn set_opacity(&self, opacity: u8) -> bool {
        // SAFETY: fails harmlessly if the window is gone.
        unsafe { SetLayeredWindowAttributes(self.window, COLORREF(0), opacity, LWA_ALPHA) }.is_ok()
    }
}

impl Drop for Veil {
    fn drop(&mut self) {
        // Its number may belong to another window by now.
        if !self.host.owns(self.window) {
            return;
        }
        // First that, because it works even if Explorer hangs.
        self.set_opacity(u8::MAX);
        if self.adds_style {
            // SAFETY: as above.
            unsafe {
                let style = GetWindowLongPtrW(self.window, GWL_EXSTYLE);
                SetWindowLongPtrW(self.window, GWL_EXSTYLE, style & !LAYERED);
            }
        }
    }
}

/// Gives the flyout back to Windows after a crash of the dock. There is nothing to do
/// otherwise.
pub fn repair() {
    Host::explorer().repair();
}

// ----- guard --------------------------------------------------------------

/// The thread of the guard. Zero while there is none.
static GUARD: AtomicU32 = AtomicU32::new(0);
/// Until when the flyout is hidden, in milliseconds since the start of Windows.
static EXPECTED_UNTIL: AtomicU64 = AtomicU64::new(0);
/// Tells the guard to look at once.
const WM_LOOK: u32 = WM_APP;

fn look_at_once(guard: u32) {
    // SAFETY: posting to a thread that is gone fails harmlessly.
    unsafe {
        let _ = PostThreadMessageW(guard, WM_LOOK, WPARAM(0), LPARAM(0));
    }
}

fn now() -> u64 {
    // SAFETY: no preconditions.
    unsafe { GetTickCount64() }
}

fn is_expected() -> bool {
    now() < EXPECTED_UNTIL.load(Ordering::Acquire)
}

/// A key has changed something, so the pill is about to open in the place of the flyout.
///
/// Call it as early as possible, from any thread: the flyout appears within a few
/// milliseconds, and the dock is still busy with the first frame of the pill then.
pub fn expect() {
    expect_for(EXPECTED_FOR);
}

fn expect_for(time: Duration) {
    let guard = GUARD.load(Ordering::Acquire);
    if guard == 0 {
        return;
    }
    let until = now() + time.as_millis() as u64;
    EXPECTED_UNTIL.fetch_max(until, Ordering::AcqRel);
    look_at_once(guard);
}

/// Returns whether a window that was just shown is the flyout. It tells that a key was
/// pressed, also if that has changed nothing. Without a guard, nobody looks.
pub fn recognize(window: HWND) -> bool {
    GUARD.load(Ordering::Acquire) != 0 && Host::explorer().is_flyout(window)
}

/// Hides the flyout whenever it is expected, for as long as this value exists. There is
/// at most one guard, and it knows only the Explorer that runs at its start.
///
/// It has a thread of its own, which sleeps until Explorer shows a window.
pub struct Guard(MessageThread);

impl Guard {
    pub fn start() -> Self {
        Self::start_for(Host::explorer())
    }

    fn start_for(host: Host) -> Self {
        // Every millisecond counts, because the display shows a new frame every 16 of them.
        let serve = move || serve(host);
        Self(MessageThread::start(
            "flyout",
            THREAD_PRIORITY_HIGHEST,
            serve,
        ))
    }
}

impl Drop for Guard {
    fn drop(&mut self) {
        // It hangs if Explorer does, and is left behind then.
        self.0.end();
        GUARD.store(0, Ordering::Release);
        EXPECTED_UNTIL.store(0, Ordering::Release);
    }
}

fn serve(host: Host) {
    let mut veils = Vec::new();
    let mut message = MSG::default();
    // SAFETY: a standard message loop. The hooks and the timer belong to this thread.
    unsafe {
        let hook = |event| {
            let (how, process) = (WINEVENT_OUTOFCONTEXT, host.process);
            SetWinEventHook(event, event, None, Some(on_shown), process, 0, how)
        };
        let hooks = [hook(EVENT_OBJECT_SHOW), hook(EVENT_OBJECT_UNCLOAKED)];
        GUARD.store(GetCurrentThreadId(), Ordering::Release);
        host.cover(&mut veils, u8::MAX);
        // Runs only while the flyout is expected.
        let mut timer = 0;
        while GetMessageW(&mut message, None, 0, 0).0 > 0 {
            match message.message {
                WM_LOOK | WM_TIMER if is_expected() => {
                    host.put_away(&mut veils);
                    if timer == 0 {
                        timer = SetTimer(None, 0, LOOK_AGAIN_MS, None);
                    }
                }
                WM_TIMER => {
                    let _ = KillTimer(None, timer);
                    timer = 0;
                    for veil in &veils {
                        veil.set_opacity(u8::MAX);
                    }
                }
                _ => {}
            }
            DispatchMessageW(&message);
        }
        for hook in hooks.into_iter().filter(|hook| !hook.is_invalid()) {
            let _ = UnhookWinEvent(hook);
        }
    }
}

/// Runs on the thread of the guard.
unsafe extern "system" fn on_shown(
    _hook: HWINEVENTHOOK,
    _event: u32,
    _window: HWND,
    object: i32,
    child: i32,
    _thread: u32,
    _time: u32,
) {
    if object == OBJID_WINDOW.0 && child == CHILDID_SELF as i32 && is_expected() {
        // SAFETY: no preconditions.
        look_at_once(unsafe { GetCurrentThreadId() });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::events::Surface;
    use crate::platform::window::{EventQueue, OverlayWindow};
    use crate::platform::{hwnd, live_test_lock};
    use std::rc::Rc;
    use std::time::{Duration, Instant};
    use windows::core::{w, BOOL, PCWSTR};
    use windows::Win32::Foundation::LRESULT;
    use windows::Win32::System::Threading::GetCurrentProcessId;
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DestroyWindow, EnumWindows, PeekMessageW, RegisterClassW,
        ShowWindow, PM_REMOVE, SW_SHOWNOACTIVATE, WNDCLASSW, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
        WS_POPUP,
    };

    #[test]
    fn only_a_small_window_can_be_the_flyout() {
        let size = |width, height, dpi| {
            let rect = RectPx::new(100, 100, 100 + width, 100 + height);
            Size::of(&rect, dpi)
        };
        // As measured, with its shadow: open, and before it has its size.
        for (width, height, dpi) in [(234, 62, 96), (169, 61, 96), (351, 93, 144)] {
            assert_eq!(size(width, height, dpi), Size::Small, "{width}x{height}");
        }
        for (width, height, dpi) in [
            (1920, 1152, 96), // Alt+Tab, as measured.
            (1920, 1200, 96),
            (560, 300, 96),
            (234, 220, 96),
            (900, 62, 96),
            (234, 62, 0), // It is gone.
        ] {
            assert_eq!(size(width, height, dpi), Size::Large, "{width}x{height}");
        }
        for (width, height) in [(0, 0), (0, 62), (234, 0)] {
            assert_eq!(size(width, height, 96), Size::Unknown);
        }
    }

    /// A window that looks like the flyout of a host that only this test has.
    struct Fake(HWND);

    impl Fake {
        const CLASS: PCWSTR = w!("RustDockFakeFlyout");

        fn host() -> Host {
            Host {
                class: "RustDockFakeFlyout",
                // SAFETY: no preconditions.
                process: unsafe { GetCurrentProcessId() },
            }
        }

        fn new(width: i32, height: i32) -> Self {
            unsafe extern "system" fn procedure(
                window: HWND,
                message: u32,
                wparam: WPARAM,
                lparam: LPARAM,
            ) -> LRESULT {
                DefWindowProcW(window, message, wparam, lparam)
            }
            let class = WNDCLASSW {
                lpfnWndProc: Some(procedure),
                lpszClassName: Self::CLASS,
                ..Default::default()
            };
            // SAFETY: the class lives as long as the process. Registering it again fails
            // harmlessly.
            let window = unsafe {
                RegisterClassW(&class);
                let style = WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE;
                CreateWindowExW(
                    style,
                    Self::CLASS,
                    PCWSTR::null(),
                    WS_POPUP,
                    0,
                    0,
                    width,
                    height,
                    None,
                    None,
                    None,
                    None,
                )
            };
            let fake = Self(window.unwrap());
            fake.show();
            fake
        }

        fn show(&self) {
            // SAFETY: the window belongs to this test.
            unsafe {
                let _ = ShowWindow(self.0, SW_SHOWNOACTIVATE);
            }
        }

        fn style(&self) -> isize {
            // SAFETY: as above.
            unsafe { GetWindowLongPtrW(self.0, GWL_EXSTYLE) }
        }

        fn resize(&self, width: i32, height: i32) {
            let flags = SWP_NOACTIVATE | SWP_NOZORDER;
            // SAFETY: as above.
            unsafe { SetWindowPos(self.0, None, 0, 0, width, height, flags) }.unwrap();
        }

        /// After everything that was asked of it has happened.
        fn is_visible(&self) -> bool {
            // SAFETY: the message lives for each call, and the window for the last one.
            unsafe {
                let mut message = MSG::default();
                while PeekMessageW(&mut message, None, 0, 0, PM_REMOVE).as_bool() {
                    DispatchMessageW(&message);
                }
                IsWindowVisible(self.0).as_bool()
            }
        }
    }

    impl Drop for Fake {
        fn drop(&mut self) {
            // SAFETY: created on this thread.
            unsafe { DestroyWindow(self.0) }.unwrap();
        }
    }

    /// Like `expect`, but for longer than a test ever takes. The disk of a busy PC can
    /// stand still for two seconds, and the pill would be gone by then.
    fn expect_for_long() {
        expect_for(Duration::from_secs(60));
    }

    /// Whether something is true before long. The windows of a test need its messages.
    fn soon(window: &Fake, is_true: impl Fn() -> bool) -> bool {
        let start = Instant::now();
        loop {
            window.is_visible();
            if is_true() {
                return true;
            }
            if start.elapsed() > Duration::from_secs(10) {
                return false;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    fn is_hidden_soon(flyout: &Fake) -> bool {
        soon(flyout, || !flyout.is_visible())
    }

    fn stays_visible(window: &Fake) -> bool {
        std::thread::sleep(Duration::from_millis(3 * u64::from(LOOK_AGAIN_MS)));
        window.is_visible()
    }

    /// A guard that is ready for the fake flyout.
    fn guard_for(host: Host) -> Guard {
        let guard = Guard::start_for(host);
        let start = Instant::now();
        while GUARD.load(Ordering::Acquire) == 0 {
            assert!(start.elapsed() < Duration::from_secs(5));
            std::thread::yield_now();
        }
        guard
    }

    #[test]
    fn the_guard_hides_it_as_often_as_it_appears() {
        let _live = live_test_lock();
        let flyout = Fake::new(234, 62);
        let guard = guard_for(Fake::host());
        assert!(
            stays_visible(&flyout),
            "without a key, it belongs to Windows"
        );
        // It can be there before anybody knows of the key.
        expect_for_long();
        assert!(is_hidden_soon(&flyout));
        for _ in 0..3 {
            flyout.show();
            assert!(is_hidden_soon(&flyout));
        }
        drop(guard);
        flyout.show();
        expect();
        assert!(stays_visible(&flyout), "nobody is there any more");
    }

    #[test]
    fn the_guard_rests_when_the_pill_is_gone() {
        let _live = live_test_lock();
        let flyout = Fake::new(234, 62);
        let _guard = guard_for(Fake::host());
        let time = Duration::from_millis(150);
        expect_for(time);
        assert!(is_hidden_soon(&flyout));
        std::thread::sleep(2 * time);
        flyout.show();
        assert!(stays_visible(&flyout));
        // The next key begins again.
        expect_for(time);
        assert!(is_hidden_soon(&flyout));
        // A longer time is not cut short by another key.
        expect_for(Duration::from_secs(5));
        expect_for(Duration::ZERO);
        assert!(is_expected());
    }

    /// Hiding it takes a moment, and the display may take its next frame just then.
    #[test]
    fn it_is_transparent_for_as_long_as_it_is_expected() {
        let _live = live_test_lock();
        let flyout = Fake::new(234, 62);
        let style = flyout.style();
        assert_eq!(opacity(flyout.0), None);
        let guard = guard_for(Fake::host());
        // The second time it is still hidden when the key is pressed.
        for _ in 0..2 {
            assert!(soon(&flyout, || opacity(flyout.0) == Some(255)));
            assert!(!is_expected());
            expect_for(Duration::from_millis(200));
            assert!(soon(&flyout, || opacity(flyout.0) == Some(0)));
            flyout.show();
            assert_eq!(opacity(flyout.0), Some(0));
            assert!(is_hidden_soon(&flyout));
        }
        assert!(soon(&flyout, || opacity(flyout.0) == Some(255)));
        flyout.show();
        assert!(stays_visible(&flyout));
        drop(guard);
        assert!(soon(&flyout, || flyout.style() == style));
        assert_eq!(opacity(flyout.0), None);
    }

    /// Explorer is busy while the flyout opens, and here it does not answer at all.
    #[test]
    fn it_is_transparent_without_the_help_of_its_host() {
        let _live = live_test_lock();
        let flyout = Fake::new(234, 62);
        let _guard = guard_for(Fake::host());
        assert!(soon(&flyout, || opacity(flyout.0) == Some(255)));
        expect_for_long();
        let start = Instant::now();
        while opacity(flyout.0) != Some(0) {
            assert!(start.elapsed() < Duration::from_secs(10));
            std::thread::yield_now();
        }
        assert!(is_hidden_soon(&flyout));
    }

    #[test]
    fn nothing_stays_transparent_after_the_guard() {
        let _live = live_test_lock();
        let flyout = Fake::new(234, 62);
        let style = flyout.style();
        let guard = guard_for(Fake::host());
        expect_for_long();
        assert!(soon(&flyout, || opacity(flyout.0) == Some(0)));
        // Hiding it needs its answers, and from now on there are none.
        let start = Instant::now();
        let is_over = || start.elapsed() > Duration::from_millis(100);
        assert!(soon(&flyout, is_over) && !flyout.is_visible());
        drop(guard);
        // At once, even if the window itself hangs like here.
        assert_eq!(opacity(flyout.0).unwrap_or(255), 255);
        assert!(soon(&flyout, || flyout.style() == style));
    }

    /// Alt+Tab is a window of the same class. It must never be transparent.
    #[test]
    fn a_window_that_grows_is_no_flyout_any_more() {
        let _live = live_test_lock();
        let window = Fake::new(234, 62);
        let style = window.style();
        let _guard = guard_for(Fake::host());
        expect_for_long();
        assert!(soon(&window, || opacity(window.0) == Some(0)));
        window.resize(1920, 1152);
        window.show();
        assert!(soon(&window, || window.style() == style));
        assert!(is_expected());
        assert!(stays_visible(&window));
    }

    #[test]
    fn a_window_that_fades_by_itself_is_only_hidden() {
        let _live = live_test_lock();
        let flyout = Fake::new(234, 62);
        // SAFETY: the window belongs to this test.
        unsafe {
            SetWindowLongPtrW(flyout.0, GWL_EXSTYLE, flyout.style() | LAYERED);
            SetLayeredWindowAttributes(flyout.0, COLORREF(0), 200, LWA_ALPHA).unwrap();
        }
        let style = flyout.style();
        let _guard = guard_for(Fake::host());
        expect_for_long();
        assert!(is_hidden_soon(&flyout));
        assert!(!stays_visible(&flyout));
        assert_eq!((flyout.style(), opacity(flyout.0)), (style, Some(200)));
    }

    #[test]
    fn what_a_dock_has_left_transparent_is_repaired() {
        let _live = live_test_lock();
        let flyout = Fake::new(234, 62);
        let style = flyout.style();
        let crash = || std::mem::forget(Veil::over(Fake::host(), flyout.0, 0).unwrap());
        // By the watchdog of that dock.
        crash();
        assert_eq!(opacity(flyout.0), Some(0));
        Fake::host().repair();
        assert_eq!((flyout.style(), opacity(flyout.0)), (style, None));
        assert!(stays_visible(&flyout));
        // Or by the next dock.
        crash();
        let guard = guard_for(Fake::host());
        assert!(soon(&flyout, || opacity(flyout.0) == Some(255)));
        drop(guard);
        assert!(soon(&flyout, || flyout.style() == style));
    }

    /// Windows shows some windows first, and gives them their size later. Nobody is told.
    #[test]
    fn the_guard_finds_one_that_grows_without_a_word() {
        let _live = live_test_lock();
        let flyout = Fake::new(0, 0);
        let _guard = guard_for(Fake::host());
        expect_for_long();
        assert!(stays_visible(&flyout), "it may be anything");
        flyout.resize(234, 62);
        assert!(is_hidden_soon(&flyout));
    }

    #[test]
    fn the_guard_touches_nothing_else() {
        let _live = live_test_lock();
        let queue = Rc::new(EventQueue::default());
        let mut dock = OverlayWindow::new(Surface::Dock, queue).unwrap();
        dock.set_bounds(&RectPx::new(0, 0, 200, 60));
        dock.set_visible(true);
        // The same class, but as large as Alt+Tab.
        let large = Fake::new(1920, 1152);
        let style = large.style();
        let guard = guard_for(Fake::host());
        expect();
        assert!(stays_visible(&large));
        assert_eq!((large.style(), opacity(large.0)), (style, None));
        drop(guard);
        // The same class and size, but another process.
        let small = Fake::new(234, 62);
        let elsewhere = Host {
            process: Host::explorer().process,
            ..Fake::host()
        };
        let _guard = guard_for(elsewhere);
        expect();
        assert!(stays_visible(&small));
        // SAFETY: a read-only query.
        assert!(unsafe { IsWindowVisible(dock.hwnd()) }.as_bool());
    }

    #[test]
    fn the_guard_ends_at_once() {
        let _live = live_test_lock();
        for wait in [0, 1, 20, 120] {
            let guard = Guard::start_for(Fake::host());
            expect();
            std::thread::sleep(Duration::from_millis(wait));
            let start = Instant::now();
            drop(guard);
            // A busy PC may need some time to begin a thread.
            assert!(start.elapsed() < Duration::from_secs(2));
            assert_eq!(GUARD.load(Ordering::Acquire), 0);
            assert!(!is_expected());
        }
    }

    /// The flyout is hidden by its own thread, so an Explorer that hangs keeps the guard
    /// waiting, but never the dock.
    #[test]
    fn nobody_waits_for_a_guard_whose_host_hangs() {
        let _live = live_test_lock();
        let flyout = Fake::new(234, 62);
        let style = flyout.style();
        let guard = guard_for(Fake::host());
        assert!(soon(&flyout, || opacity(flyout.0) == Some(255)));
        expect();
        std::thread::sleep(Duration::from_millis(100)); // Without a look at the messages.
        let start = Instant::now();
        drop(guard);
        assert!(start.elapsed() < MessageThread::PATIENCE + Duration::from_millis(300));
        assert!(is_hidden_soon(&flyout), "it was only late");
        assert!(soon(&flyout, || flyout.style() == style));
    }

    /// The setting is off: there is no guard, and nobody looks at any window.
    #[test]
    fn nothing_happens_without_a_guard() {
        let _live = live_test_lock();
        expect();
        assert!(!is_expected());
        let flyout = Host::explorer().windows().next().unwrap_or_default();
        assert!(!recognize(flyout));
        let guard = guard_for(Host::explorer());
        assert_eq!(recognize(flyout), Host::explorer().is_flyout(flyout));
        // SAFETY: no preconditions.
        let shell = unsafe { GetShellWindow() };
        let small = Fake::new(234, 62);
        assert!(Fake::host().is_flyout(small.0));
        for other in [small.0, shell, HWND::default(), hwnd(0x1234)] {
            assert!(!recognize(other));
        }
        drop(guard);
        assert!(!recognize(flyout));
    }

    /// The reason for `FindWindowExW`: it knows every window that `EnumWindows` knows, and
    /// the flyout itself on top of that.
    #[test]
    fn the_search_misses_no_window() {
        unsafe extern "system" fn collect(window: HWND, found: LPARAM) -> BOOL {
            // SAFETY: the vector below outlives the call.
            let found = unsafe { &mut *(found.0 as *mut Vec<HWND>) };
            found.push(window);
            true.into()
        }
        let host = Host::explorer();
        let mut all: Vec<HWND> = Vec::new();
        // SAFETY: the vector lives for the call.
        unsafe { EnumWindows(Some(collect), LPARAM(&raw mut all as isize)) }.unwrap();
        let of_class = |window: &HWND| window_class(*window) == host.class;
        let found: Vec<HWND> = host.windows().collect();
        // SAFETY: a read-only query. Windows may close one of them meanwhile.
        let is_there = |window: &HWND| unsafe { IsWindowVisible(*window) }.as_bool();
        for window in all.into_iter().filter(of_class).filter(is_there) {
            assert!(found.contains(&window));
        }
    }
}
