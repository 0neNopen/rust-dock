//! Crash-safe hiding of the Windows taskbar.
//!
//! The taskbar is hidden only while a second process watches this one and shows
//! the taskbar again when this one ends, whatever the reason.
//!
//! The watchdog is not a child of this process. A short-lived trampoline starts
//! it and exits, which removes it from the process tree, so "End process tree"
//! and `taskkill /T` do not reach it.

use std::fs;
use std::io;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};

use windows::core::{w, HSTRING};
use windows::Win32::Foundation::{ERROR_ACCESS_DENIED, HWND, WAIT_OBJECT_0, WAIT_TIMEOUT};
use windows::Win32::System::Threading::{
    CreateEventW, OpenEventW, OpenProcess, SetEvent, WaitForMultipleObjects, WaitForSingleObject,
    CREATE_BREAKAWAY_FROM_JOB, CREATE_NEW_PROCESS_GROUP, CREATE_NO_WINDOW, EVENT_MODIFY_STATE,
    INFINITE, PROCESS_SYNCHRONIZE, SYNCHRONIZATION_SYNCHRONIZE,
};
use windows::Win32::UI::WindowsAndMessaging::{
    FindWindowW, IsWindowVisible, ShowWindow, SW_HIDE, SW_SHOWNA,
};

use super::{flyout, trim_working_set, OwnedHandle};
use crate::config;

const WATCH_FLAG: &str = "--taskbar-watchdog";
const SPAWN_FLAG: &str = "--taskbar-watchdog-spawn";
/// The watchdog runs from a copy with its own name, so that ending every
/// `rust-dock` process by name does not end the watchdog as well.
const WATCHDOG_IMAGE: &str = "rust-dock-watchdog.exe";
const READY_TIMEOUT_MS: u32 = 3000;
/// How long an exiting dock waits for its watchdog.
const EXIT_TIMEOUT_MS: u32 = 500;

/// Whether this process currently keeps the taskbar hidden.
static HIDDEN: AtomicBool = AtomicBool::new(false);

/// What a process that was started with a watchdog flag has to do. Both carry
/// the PID of the dock.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WatchdogCommand {
    /// Start the watchdog and report its PID as the exit code.
    Spawn(u32),
    /// Be the watchdog.
    Watch(u32),
}

pub fn parse_watchdog_args<I: IntoIterator<Item = String>>(args: I) -> Option<WatchdogCommand> {
    let mut args = args.into_iter();
    let command = match args.next()?.as_str() {
        SPAWN_FLAG => WatchdogCommand::Spawn,
        WATCH_FLAG => WatchdogCommand::Watch,
        _ => return None,
    };
    let pid = args.next()?.parse().ok().filter(|pid| *pid != 0)?;
    Some(command(pid))
}

/// Entry point of both watchdog processes. Returns the exit code.
pub fn run_watchdog(command: WatchdogCommand) -> i32 {
    match command {
        // No process has PID 0, so it stands for a failure.
        WatchdogCommand::Spawn(dock) => spawn_detached(dock).map_or(0, |pid| pid as i32),
        WatchdogCommand::Watch(dock) => {
            if watch(dock) {
                show_taskbar();
                flyout::repair();
            }
            0
        }
    }
}

/// Starts the watchdog outside the job of the dock, if the job allows it.
fn spawn_detached(dock: u32) -> io::Result<u32> {
    let image = std::env::current_exe()?;
    let flags = CREATE_NO_WINDOW | CREATE_NEW_PROCESS_GROUP;
    let spawn = |flags: u32| {
        Command::new(&image)
            .args([WATCH_FLAG, &dock.to_string()])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(flags)
            .spawn()
            .map(|child| child.id())
    };
    spawn((flags | CREATE_BREAKAWAY_FROM_JOB).0).or_else(|error| {
        if error.raw_os_error() == Some(ERROR_ACCESS_DENIED.0 as i32) {
            spawn(flags.0)
        } else {
            Err(error)
        }
    })
}

fn event_name(purpose: &str, dock: u32) -> HSTRING {
    HSTRING::from(format!("Local\\RustDockWatchdog{purpose}-{dock}"))
}

/// Waits until the dock is gone or dismisses the watchdog. Returns whether the
/// taskbar has to be shown.
fn watch(dock: u32) -> bool {
    // SAFETY: plain calls. Every handle is owned by a guard and stays open for
    // the whole wait.
    unsafe {
        let process = OpenProcess(PROCESS_SYNCHRONIZE, false, dock).map(OwnedHandle);
        let event = |purpose, access| {
            OpenEventW(access, false, &event_name(purpose, dock)).map(OwnedHandle)
        };
        let ready = event("Ready", EVENT_MODIFY_STATE);
        let stop = event("Stop", SYNCHRONIZATION_SYNCHRONIZE);
        let (Ok(process), Ok(ready), Ok(stop)) = (process, ready, stop) else {
            // The dock is gone already, or gave up waiting. It hides the taskbar
            // only after `Ready`, so showing it is harmless in any case.
            return true;
        };
        // Nothing but the wait is left, so the startup pages can go.
        trim_working_set();
        let _ = SetEvent(ready.0);
        drop(ready);
        WaitForMultipleObjects(&[stop.0, process.0], false, INFINITE) != WAIT_OBJECT_0
    }
}

/// A running watchdog process. Dropping it dismisses the watchdog, which then
/// exits without touching the taskbar.
pub struct Watchdog {
    process: OwnedHandle,
    stop: OwnedHandle,
}

impl Watchdog {
    /// Starts `image` as the watchdog of `dock` and waits until it observes that
    /// process.
    pub fn start(image: &Path, dock: u32) -> io::Result<Self> {
        // SAFETY: plain calls. Every handle is owned by a guard.
        unsafe {
            let event = |purpose| {
                CreateEventW(None, true, false, &event_name(purpose, dock)).map(OwnedHandle)
            };
            let (ready, stop) = (event("Ready")?, event("Stop")?);
            let trampoline = Command::new(image)
                .args([SPAWN_FLAG, &dock.to_string()])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .creation_flags(CREATE_NO_WINDOW.0)
                .status()?;
            let pid = trampoline.code().unwrap_or(0) as u32;
            let process = OwnedHandle(OpenProcess(PROCESS_SYNCHRONIZE, false, pid)?);
            let watchdog = Self { process, stop };
            if WaitForSingleObject(ready.0, READY_TIMEOUT_MS) == WAIT_OBJECT_0 {
                Ok(watchdog)
            } else {
                Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "the taskbar watchdog did not start",
                ))
            }
        }
    }

    pub fn is_running(&self) -> bool {
        // SAFETY: the handle is open.
        unsafe { WaitForSingleObject(self.process.0, 0) == WAIT_TIMEOUT }
    }

    /// Waits for the watchdog to exit. Returns whether it did.
    pub fn wait(&self, timeout_ms: u32) -> bool {
        // SAFETY: the handle is open.
        unsafe { WaitForSingleObject(self.process.0, timeout_ms) == WAIT_OBJECT_0 }
    }

    pub fn dismiss(&self) {
        // SAFETY: the handle is open.
        unsafe {
            let _ = SetEvent(self.stop.0);
        }
    }
}

impl Drop for Watchdog {
    fn drop(&mut self) {
        self.dismiss();
    }
}

fn find_taskbar() -> Option<HWND> {
    // SAFETY: plain query with a static class name.
    unsafe { FindWindowW(w!("Shell_TrayWnd"), None) }.ok()
}

fn show_taskbar() {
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
    watchdog: Watchdog,
}

impl TaskbarGuard {
    /// Starts the watchdog and hides the taskbar once the watchdog confirms
    /// that it observes this process.
    pub fn hide() -> io::Result<Self> {
        let guard = Self {
            watchdog: start_watchdog()?,
        };
        guard.apply();
        Ok(guard)
    }

    fn apply(&self) {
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
            self.watchdog = start_watchdog()?;
        }
        self.apply();
        Ok(())
    }
}

impl Drop for TaskbarGuard {
    fn drop(&mut self) {
        restore_taskbar();
        self.watchdog.dismiss();
        // The watchdog runs from a file that the next start or build may want to
        // replace, so it ends before this process does.
        let _ = self.watchdog.wait(EXIT_TIMEOUT_MS);
    }
}

fn start_watchdog() -> io::Result<Watchdog> {
    Watchdog::start(&watchdog_image()?, std::process::id())
}

/// A copy of this executable under the watchdog's own name.
fn watchdog_image() -> io::Result<PathBuf> {
    let own = std::env::current_exe()?;
    let Some(dir) = config::data_dir() else {
        return Ok(own);
    };
    let image = dir.join(WATCHDOG_IMAGE);
    match fs::create_dir_all(&dir).and_then(|()| refresh_copy(&own, &image)) {
        Ok(()) => Ok(image),
        // An outdated copy must not run. This executable works as well, only
        // ending every `rust-dock` by name would then include the watchdog.
        Err(error) => {
            tracing::warn!(%error, "cannot update the watchdog copy, using rust-dock.exe");
            Ok(own)
        }
    }
}

/// Makes `copy` identical to `original`. A copy that is up to date is left
/// alone, because it may be running.
fn refresh_copy(original: &Path, copy: &Path) -> io::Result<()> {
    // Copying keeps the modification time on Windows.
    let version = |path: &Path| {
        let data = fs::metadata(path)?;
        Ok::<_, io::Error>((data.len(), data.modified()?))
    };
    let wanted = version(original)?;
    if version(copy).is_ok_and(|current| current == wanted) {
        return Ok(());
    }
    fs::copy(original, copy).map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs::{File, OpenOptions};
    use std::os::windows::fs::OpenOptionsExt;
    use std::time::{Duration, SystemTime};

    fn parse(list: &[&str]) -> Option<WatchdogCommand> {
        parse_watchdog_args(list.iter().map(|s| s.to_string()))
    }

    #[test]
    fn only_a_complete_watchdog_command_line_is_accepted() {
        assert_eq!(
            parse(&["--taskbar-watchdog", "4242"]),
            Some(WatchdogCommand::Watch(4242))
        );
        assert_eq!(
            parse(&["--taskbar-watchdog-spawn", "4242"]),
            Some(WatchdogCommand::Spawn(4242))
        );
        for flag in ["--taskbar-watchdog", "--taskbar-watchdog-spawn"] {
            assert_eq!(parse(&[flag]), None);
            assert_eq!(parse(&[flag, "x"]), None);
            assert_eq!(parse(&[flag, "0"]), None);
            assert_eq!(parse(&[flag, "-5"]), None);
        }
        assert_eq!(parse(&["4242"]), None);
        assert_eq!(parse(&[]), None);
    }

    #[test]
    fn a_missing_dock_is_reported_at_once() {
        assert!(watch(0));
    }

    #[test]
    fn the_copy_is_replaced_only_when_it_differs() {
        let dir = tempfile::tempdir().unwrap();
        let (original, copy) = (dir.path().join("new.exe"), dir.path().join("copy.exe"));
        fs::write(&original, "version 2").unwrap();
        refresh_copy(&original, &copy).unwrap();
        assert_eq!(fs::read(&copy).unwrap(), b"version 2");

        // An identical copy may be running, so it must not even be opened.
        let locked = OpenOptions::new().read(true).share_mode(1).open(&copy);
        let locked = locked.unwrap();
        refresh_copy(&original, &copy).unwrap();

        // Same size, but another build.
        fs::write(&original, "version 3").unwrap();
        let later = SystemTime::now() + Duration::from_secs(60);
        let file = File::options().write(true).open(&original).unwrap();
        file.set_modified(later).unwrap();
        drop(file);
        assert!(refresh_copy(&original, &copy).is_err(), "still in use");
        drop(locked);
        refresh_copy(&original, &copy).unwrap();
        assert_eq!(fs::read(&copy).unwrap(), b"version 3");
    }
}
