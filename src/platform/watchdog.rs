//! Puts back what the dock has changed on this PC, whatever ends the dock.
//!
//! The dock hides the Windows taskbar and turns off an animation of Windows. Nobody would
//! undo that after a crash, so a second process watches the dock. It does what is left to
//! do as soon as the dock is gone, and nothing if the dock has done everything itself.
//!
//! The watchdog is not a child of this process. A short-lived trampoline starts
//! it and exits, which removes it from the process tree, so "End process tree"
//! and `taskkill /T` do not reach it.

use std::cell::RefCell;
use std::fs;
use std::io;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::rc::{Rc, Weak};

use windows::core::HSTRING;
use windows::Win32::Foundation::{ERROR_ACCESS_DENIED, WAIT_OBJECT_0, WAIT_TIMEOUT};
use windows::Win32::System::Threading::{
    CreateEventW, OpenEventW, OpenProcess, ResetEvent, SetEvent, WaitForMultipleObjects,
    WaitForSingleObject, CREATE_BREAKAWAY_FROM_JOB, CREATE_NEW_PROCESS_GROUP, CREATE_NO_WINDOW,
    EVENT_MODIFY_STATE, INFINITE, PROCESS_SYNCHRONIZE, SYNCHRONIZATION_SYNCHRONIZE,
};

use super::{anim_guard, flyout, taskbar, trim_working_set, OwnedHandle};
use crate::config;

const WATCH_FLAG: &str = "--taskbar-watchdog";
const SPAWN_FLAG: &str = "--taskbar-watchdog-spawn";
/// The watchdog runs from a copy with its own name, so that ending every
/// `rust-dock` process by name does not end the watchdog as well.
const WATCHDOG_IMAGE: &str = "rust-dock-watchdog.exe";
const READY_TIMEOUT_MS: u32 = 3000;
/// How long an exiting dock waits for its watchdog.
const EXIT_TIMEOUT_MS: u32 = 500;

/// What a process that was started with a watchdog flag has to do. Both carry
/// the PID of the dock.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WatchdogCommand {
    /// Start the watchdog and report its PID as the exit code.
    Spawn(u32),
    /// Be the watchdog.
    Watch(u32),
}

/// Something that the dock has changed and that has to be put back.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Duty {
    /// The taskbar is hidden.
    Taskbar,
    /// Windows does not animate windows that are minimized.
    Animation,
}

impl Duty {
    const ALL: [Self; 2] = [Self::Taskbar, Self::Animation];

    fn name(self) -> &'static str {
        match self {
            Self::Taskbar => "Taskbar",
            Self::Animation => "Animation",
        }
    }

    fn fulfill(self) {
        match self {
            Self::Taskbar => taskbar::show_taskbar(),
            Self::Animation => anim_guard::turn_on(),
        }
    }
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
            if let Some(duties) = watch(dock) {
                duties.into_iter().for_each(Duty::fulfill);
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

/// Waits until the dock is gone or dismisses the watchdog. Returns what is left
/// to do, or `None` if the dock has taken care of everything.
fn watch(dock: u32) -> Option<Vec<Duty>> {
    // SAFETY: plain calls. Every handle is owned by a guard and stays open for
    // the whole wait.
    unsafe {
        let process = OpenProcess(PROCESS_SYNCHRONIZE, false, dock).map(OwnedHandle);
        let event = |purpose, access| {
            OpenEventW(access, false, &event_name(purpose, dock)).map(OwnedHandle)
        };
        let ready = event("Ready", EVENT_MODIFY_STATE);
        let stop = event("Stop", SYNCHRONIZATION_SYNCHRONIZE);
        let duties = Duty::ALL.map(|duty| event(duty.name(), SYNCHRONIZATION_SYNCHRONIZE));
        let (Ok(process), Ok(ready), Ok(stop)) = (process, ready, stop) else {
            // The dock is gone already, or gave up waiting. It changes something
            // only after `Ready`, so there is nothing to put back.
            return Some(Vec::new());
        };
        // Nothing but the wait is left, so the startup pages can go.
        trim_working_set();
        let _ = SetEvent(ready.0);
        drop(ready);
        if WaitForMultipleObjects(&[stop.0, process.0], false, INFINITE) == WAIT_OBJECT_0 {
            return None;
        }
        // The events live as long as they are open here.
        let is_left = |duty: &Duty| {
            let event = duties[*duty as usize].as_ref();
            event.is_ok_and(|event| WaitForSingleObject(event.0, 0) == WAIT_OBJECT_0)
        };
        Some(Duty::ALL.into_iter().filter(is_left).collect())
    }
}

/// A running watchdog process. Dropping it dismisses the watchdog, which then
/// exits without touching anything.
pub struct Watchdog {
    process: OwnedHandle,
    stop: OwnedHandle,
    duties: [OwnedHandle; 2],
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
            let [taskbar, animation] = Duty::ALL.map(|duty| event(duty.name()));
            let duties = [taskbar?, animation?];
            let trampoline = Command::new(image)
                .args([SPAWN_FLAG, &dock.to_string()])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .creation_flags(CREATE_NO_WINDOW.0)
                .status()?;
            let pid = trampoline.code().unwrap_or(0) as u32;
            let process = OwnedHandle(OpenProcess(PROCESS_SYNCHRONIZE, false, pid)?);
            let watchdog = Self {
                process,
                stop,
                duties,
            };
            if WaitForSingleObject(ready.0, READY_TIMEOUT_MS) == WAIT_OBJECT_0 {
                Ok(watchdog)
            } else {
                Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "the watchdog did not start",
                ))
            }
        }
    }

    /// Tells the watchdog what it has to put back if the dock ends now. This comes
    /// before every change, and is taken back only after it was undone.
    pub fn set(&self, duty: Duty, is_changed: bool) {
        let event = self.duties[duty as usize].0;
        // SAFETY: the handle is open.
        unsafe {
            let _ = if is_changed {
                SetEvent(event)
            } else {
                ResetEvent(event)
            };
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
        // The watchdog runs from a file that the next start or build may want to
        // replace, so it ends before this process does.
        let _ = self.wait(EXIT_TIMEOUT_MS);
    }
}

thread_local! {
    static SHARED: RefCell<Weak<Watchdog>> = const { RefCell::new(Weak::new()) };
}

/// The watchdog of this process. It is started if nobody has one yet, or if somebody
/// has ended it, and goes with the last one who holds it.
pub fn shared() -> io::Result<Rc<Watchdog>> {
    let running = SHARED.with_borrow(Weak::upgrade);
    if let Some(watchdog) = running.filter(|watchdog| watchdog.is_running()) {
        return Ok(watchdog);
    }
    let watchdog = Rc::new(Watchdog::start(&watchdog_image()?, std::process::id())?);
    SHARED.replace(Rc::downgrade(&watchdog));
    Ok(watchdog)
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
    fn a_missing_dock_is_reported_at_once_and_has_changed_nothing() {
        assert_eq!(watch(0), Some(Vec::new()));
    }

    #[test]
    fn each_duty_has_an_event_of_its_own() {
        for (index, duty) in Duty::ALL.into_iter().enumerate() {
            assert_eq!(duty as usize, index);
        }
        assert_ne!(Duty::Taskbar.name(), Duty::Animation.name());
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
