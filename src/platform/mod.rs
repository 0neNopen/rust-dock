//! Win32 and COM integration.

pub mod anim_guard;
pub mod audio_events;
pub mod audio_mixer;
pub mod audio_wave;
pub mod backdrop;
pub mod bluetooth_devices;
pub mod clipboard;
pub mod clipboard_history;
pub mod clipboard_store;
pub mod clock;
pub mod display_project;
pub mod drag_drop;
pub mod end_task;
pub mod flyout;
pub mod fullscreen;
pub mod hand_off;
pub mod hotkeys;
pub mod icons;
pub mod launcher_index;
pub mod local_files;
pub mod media;
pub mod open_with;
pub mod pixel_probe;
pub mod png;
pub mod power;
pub mod power_vitals;
pub mod screen;
pub mod sealed;
pub mod snapshot;
pub mod system_controls;
pub mod taskbar;
pub mod thumbnail;
pub mod tray;
pub mod watchdog;
pub mod wifi_scan;
pub mod win_key;
pub mod win_tracker;
pub mod window;
pub mod worker;

use std::marker::PhantomData;
use std::path::PathBuf;
use std::sync::Once;
use std::time::Duration;

use windows::core::{Result, GUID, PWSTR};
use windows::Win32::Foundation::{CloseHandle, HANDLE, HWND};
use windows::Win32::System::Com::CoIncrementMTAUsage;
use windows::Win32::System::Ole::{OleInitialize, OleUninitialize};
use windows::Win32::System::Threading::{
    GetCurrentProcess, OpenProcess, QueryFullProcessImageNameW, SetProcessWorkingSetSize,
    PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows::Win32::UI::Shell::{SHGetKnownFolderPath, KF_FLAG_DEFAULT};
use windows::Win32::UI::WindowsAndMessaging::{GetClassNameW, GetWindowThreadProcessId};

use crate::core::events::WindowId;

/// The notch application that owns the top-center of the screen.
pub const NUSA_EXE: &str = "nusa.exe";

pub fn hwnd(id: WindowId) -> HWND {
    HWND(id as *mut _)
}

pub fn window_id(hwnd: HWND) -> WindowId {
    hwnd.0 as WindowId
}

/// A NUL-terminated UTF-16 copy of `text`.
pub fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(Some(0)).collect()
}

/// A folder with a purpose, such as Downloads, wherever the user has moved it.
pub fn known_folder(id: &GUID) -> Option<PathBuf> {
    // SAFETY: the string is owned by the caller.
    unsafe {
        let path = SHGetKnownFolderPath(id, KF_FLAG_DEFAULT, None).ok()?;
        Some(PathBuf::from(win_tracker::take_shell_string(path)))
    }
}

/// The text before the first NUL.
pub fn from_wide(buffer: &[u16]) -> String {
    let len = buffer.iter().position(|c| *c == 0).unwrap_or(buffer.len());
    String::from_utf16_lossy(&buffer[..len])
}

/// The file name of a Windows path, in lower case.
pub fn file_name_lower(path: &str) -> String {
    path.rsplit(['\\', '/'])
        .next()
        .unwrap_or_default()
        .to_lowercase()
}

/// Returns every page that is not in use right now to the system.
pub fn trim_working_set() {
    // SAFETY: the two maximum values are the documented request to empty the
    // working set.
    unsafe {
        let _ = SetProcessWorkingSetSize(GetCurrentProcess(), usize::MAX, usize::MAX);
    }
}

/// How long everything has to be quiet before a trim.
pub const TRIM_SETTLE: Duration = Duration::from_secs(3);

/// How long to wait for the next trim, after the last one and after something was
/// drawn for the last time.
///
/// What was trimmed has to be fetched again when it is needed, so the dock alone
/// waits for half a minute. A large popover leaves much more behind, which is not
/// needed again before the user opens the next one.
pub fn trim_delay(
    since_trim: Option<Duration>,
    since_draw: Duration,
    after_popover: bool,
) -> Duration {
    const COOLDOWN: Duration = Duration::from_secs(30);
    const COOLDOWN_AFTER_POPOVER: Duration = Duration::from_secs(5);
    let cooldown = if after_popover {
        COOLDOWN_AFTER_POPOVER
    } else {
        COOLDOWN
    };
    let rest = since_trim.map_or(Duration::ZERO, |since| cooldown.saturating_sub(since));
    rest.max(TRIM_SETTLE.saturating_sub(since_draw))
}

/// Keeps OLE and COM initialized on the current thread.
///
/// Declare it before every COM object of the thread, so that it is dropped last.
pub struct OleGuard {
    /// `OleUninitialize` must run on the thread that initialized.
    _thread_bound: PhantomData<*const ()>,
}

/// Keeps COM and its libraries in the process, also without an apartment.
///
/// The bindings hold on to the factory of each WinRT class they have used. COM would
/// unload the code of these factories together with its last apartment.
fn keep_com_loaded() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        // SAFETY: a plain call. The count is meant to stay until the process ends.
        if let Err(error) = unsafe { CoIncrementMTAUsage() } {
            tracing::warn!(%error, "cannot keep COM loaded");
        }
    });
}

impl OleGuard {
    pub fn new() -> Result<Self> {
        keep_com_loaded();
        // SAFETY: balanced in `drop`.
        unsafe { OleInitialize(None)? };
        Ok(Self {
            _thread_bound: PhantomData,
        })
    }
}

impl Drop for OleGuard {
    fn drop(&mut self) {
        // SAFETY: every COM object was declared later and is already released.
        unsafe { OleUninitialize() };
    }
}

/// Closes a kernel handle on drop.
pub struct OwnedHandle(pub HANDLE);

impl Drop for OwnedHandle {
    fn drop(&mut self) {
        // SAFETY: this type is the only owner of the handle.
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

pub fn window_class(hwnd: HWND) -> String {
    let mut buffer = [0u16; 128];
    // SAFETY: the buffer outlives the call and its length is passed along.
    let len = unsafe { GetClassNameW(hwnd, &mut buffer) };
    String::from_utf16_lossy(&buffer[..len.max(0) as usize])
}

pub fn window_process_id(hwnd: HWND) -> u32 {
    let mut pid = 0;
    // SAFETY: `pid` is a valid out pointer. A stale window leaves it at 0.
    unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
    pid
}

pub fn open_process_for_query(pid: u32) -> Option<OwnedHandle> {
    // SAFETY: plain call. The handle is owned by the returned guard.
    unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }
        .ok()
        .map(OwnedHandle)
}

pub fn process_image_path(process: &OwnedHandle) -> Option<String> {
    let mut buffer = [0u16; 1024];
    let mut len = buffer.len() as u32;
    // SAFETY: `len` holds the buffer capacity and receives the length written.
    unsafe {
        QueryFullProcessImageNameW(
            process.0,
            PROCESS_NAME_WIN32,
            PWSTR(buffer.as_mut_ptr()),
            &mut len,
        )
    }
    .ok()?;
    Some(String::from_utf16_lossy(&buffer[..len as usize]))
}

/// Serializes tests that create real windows, GPU devices or COM objects.
#[cfg(test)]
pub(crate) fn live_test_lock() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    LOCK.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;

    use windows::Devices::Radios::Radio;

    #[test]
    fn a_closed_popover_is_trimmed_soon() {
        let seconds = Duration::from_secs_f32;
        let delay = |since_trim: Option<f32>, since_draw, after_popover| {
            let since_trim = since_trim.map(seconds);
            trim_delay(since_trim, seconds(since_draw), after_popover).as_secs_f32()
        };
        // The first trim only waits until everything is quiet.
        assert_eq!(delay(None, 0.0, false), 3.0);
        assert_eq!(delay(None, 0.0, true), 3.0);
        // The dock alone needs little, and a trim is not free.
        assert_eq!(delay(Some(0.0), 0.0, false), 30.0);
        assert_eq!(delay(Some(20.0), 0.0, false), 10.0);
        assert_eq!(delay(Some(29.0), 0.0, false), 3.0);
        assert_eq!(delay(Some(500.0), 0.0, false), 3.0);
        // A popover leaves much more behind.
        assert_eq!(delay(Some(0.0), 0.0, true), 5.0);
        assert_eq!(delay(Some(1.0), 0.0, true), 4.0);
        assert_eq!(delay(Some(20.0), 0.0, true), 3.0);
        // The pointer left the dock while the timer was running: only the rest of
        // the time is missing.
        assert_eq!(delay(Some(20.0), 2.5, true), 0.5);
        assert_eq!(delay(Some(20.0), 2.5, false), 10.0);
        assert_eq!(delay(Some(500.0), 60.0, false), 0.0);
    }

    /// The bindings keep the factory of a class for the rest of the process.
    #[test]
    fn factories_outlive_the_guard() {
        let _live = live_test_lock();
        for _ in 0..3 {
            let _ole = OleGuard::new().unwrap();
            assert!(!Radio::GetDeviceSelector().unwrap().is_empty());
        }
    }

    /// Like switching the Control Center off and on again in the settings.
    #[test]
    fn factories_outlive_the_threads_that_made_them() {
        let _live = live_test_lock();
        for _ in 0..3 {
            let (send, receive) = std::sync::mpsc::channel();
            let worker = worker::Worker::<()>::start("test", move |_| {
                let _ = send.send(Radio::GetDeviceSelector().map(|text| text.len()));
            });
            assert!(receive.recv().unwrap().unwrap() > 0);
            drop(worker);
        }
    }
}
