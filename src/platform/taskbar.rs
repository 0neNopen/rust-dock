//! Crash-safe hiding of the Windows taskbar.
//!
//! The taskbar is hidden only while a second process watches this one and shows
//! the taskbar again when this one ends, whatever the reason. See `watchdog`.

use std::io;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};

use windows::core::w;
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::WindowsAndMessaging::{
    FindWindowW, IsWindowVisible, ShowWindow, SW_HIDE, SW_SHOWNA,
};

use super::watchdog::{self, Duty, Watchdog};

/// Whether this process currently keeps the taskbar hidden.
static HIDDEN: AtomicBool = AtomicBool::new(false);

fn find_taskbar() -> Option<HWND> {
    // SAFETY: plain query with a static class name.
    unsafe { FindWindowW(w!("Shell_TrayWnd"), None) }.ok()
}

pub(super) fn show_taskbar() {
    if let Some(taskbar) = find_taskbar() {
        // Without the focus, which stays with the app that has it.
        // SAFETY: showing a window that vanished meanwhile fails harmlessly.
        unsafe {
            let _ = ShowWindow(taskbar, SW_SHOWNA);
        }
    }
}

/// Shows the taskbar if this process hid it. Safe to call from a panic hook or
/// a window procedure, and more than once.
pub fn restore_taskbar() {
    if HIDDEN.swap(false, Ordering::SeqCst) {
        show_taskbar();
    }
}

/// Keeps the taskbar hidden for as long as it lives.
pub struct TaskbarGuard {
    watchdog: Rc<Watchdog>,
}

impl TaskbarGuard {
    /// Hides the taskbar once the watchdog confirms that it observes this process.
    pub fn hide() -> io::Result<Self> {
        let guard = Self {
            watchdog: watchdog::shared()?,
        };
        guard.apply();
        Ok(guard)
    }

    fn apply(&self) {
        self.watchdog.set(Duty::Taskbar, true);
        // Every time, because `restore_taskbar` may have run in between: a
        // shutdown that the user cancelled shows the taskbar and goes on.
        HIDDEN.store(true, Ordering::SeqCst);
        if let Some(taskbar) = find_taskbar() {
            // SAFETY: as in `show_taskbar`.
            unsafe {
                if IsWindowVisible(taskbar).as_bool() {
                    let _ = ShowWindow(taskbar, SW_HIDE);
                }
            }
        }
    }

    /// Hides the taskbar again after Explorer showed or recreated it, and
    /// replaces a watchdog that died. Without one the taskbar stays visible.
    pub fn reapply(&mut self) -> io::Result<()> {
        if !self.watchdog.is_running() {
            restore_taskbar();
            self.watchdog = watchdog::shared()?;
        }
        self.apply();
        Ok(())
    }
}

impl Drop for TaskbarGuard {
    fn drop(&mut self) {
        restore_taskbar();
        self.watchdog.set(Duty::Taskbar, false);
    }
}
