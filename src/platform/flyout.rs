//! The small window of Windows that shows a new volume or brightness.
//!
//! It opens in the place where this dock shows the same on a pill of glass. So it is
//! hidden while the pill is there. Windows itself hides it in the same way when its time
//! is over, and shows it again with the next key.

use std::cell::Cell;

use windows::Win32::Foundation::HWND;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::WindowsAndMessaging::{
    GetShellWindow, IsWindowVisible, ShowWindowAsync, SW_HIDE,
};

use super::window::window_rect;
use super::{hwnd, window_class, window_id, window_process_id};
use crate::core::events::WindowId;
use crate::core::geometry::RectPx;

/// The size that it never exceeds, in DIPs. Alt+Tab and Task View are windows of the same
/// class, but much larger.
const LARGEST: (i32, i32) = (420, 110);

// The hook that finds it runs on the thread of the dock, and has no other state.
thread_local! {
    static LAST: Cell<WindowId> = const { Cell::new(0) };
}

fn is_small(rect: &RectPx, dpi: u32) -> bool {
    let fits = |size: i32, largest: i32| size > 0 && size * 96 <= largest * dpi as i32;
    fits(rect.width(), LARGEST.0) && fits(rect.height(), LARGEST.1)
}

fn is_flyout(window: HWND) -> bool {
    if window_class(window) != "XamlExplorerHostIslandWindow" {
        return false;
    }
    // SAFETY: read-only queries. A window that is gone has no DPI.
    let (shell, dpi) = unsafe { (GetShellWindow(), GetDpiForWindow(window)) };
    window_process_id(window) == window_process_id(shell)
        && window_rect(window).is_some_and(|rect| is_small(&rect, dpi))
}

/// Remembers a window that was just shown, if it is the flyout. Returns whether it is.
pub fn recognize(window: HWND) -> bool {
    let is_flyout = is_flyout(window);
    if is_flyout {
        LAST.set(window_id(window));
    }
    is_flyout
}

/// Hides it, if it can be seen now.
pub fn hide() {
    let window = hwnd(LAST.get());
    // SAFETY: the request is sent only to a window that is still the flyout.
    unsafe {
        if IsWindowVisible(window).as_bool() && is_flyout(window) {
            let _ = ShowWindowAsync(window, SW_HIDE);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::events::Surface;
    use crate::platform::live_test_lock;
    use crate::platform::window::{EventQueue, OverlayWindow};
    use std::rc::Rc;

    #[test]
    fn only_a_small_window_can_be_the_flyout() {
        let rect = |width, height| RectPx::new(100, 100, 100 + width, 100 + height);
        // As measured, with its shadow: open, and before it has its size.
        for (width, height, dpi) in [(234, 62, 96), (169, 61, 96), (351, 93, 144)] {
            assert!(is_small(&rect(width, height), dpi), "{width}x{height}");
        }
        for (width, height, dpi) in [
            (1920, 1200, 96), // Task View.
            (560, 300, 96),   // Alt+Tab with a single window.
            (234, 220, 96),
            (900, 62, 96),
            (0, 62, 96),
            (234, 62, 0), // It is gone.
        ] {
            assert!(!is_small(&rect(width, height), dpi), "{width}x{height}");
        }
    }

    #[test]
    fn no_other_window_is_ever_hidden() {
        let _live = live_test_lock();
        let queue = Rc::new(EventQueue::default());
        let mut window = OverlayWindow::new(Surface::Dock, queue).unwrap();
        window.set_bounds(&RectPx::new(0, 0, 200, 60));
        window.set_visible(true);
        // SAFETY: no preconditions.
        let shell = unsafe { GetShellWindow() };
        for other in [window.hwnd(), shell, HWND::default(), hwnd(0x1234)] {
            assert!(!recognize(other));
        }
        assert_eq!(LAST.get(), 0);
        // Another window may get the number of one that is gone.
        LAST.set(window_id(window.hwnd()));
        hide();
        // SAFETY: a read-only query.
        assert!(unsafe { IsWindowVisible(window.hwnd()) }.as_bool());
        LAST.set(0);
        hide();
    }
}
