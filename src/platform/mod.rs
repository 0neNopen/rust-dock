//! Win32 and COM integration.

pub mod drag_drop;
pub mod fullscreen;
pub mod icons;
pub mod taskbar;
pub mod tray;
pub mod win_tracker;
pub mod window;

use std::marker::PhantomData;

use windows::core::{Result, PWSTR};
use windows::Win32::Foundation::{CloseHandle, HANDLE, HWND};
use windows::Win32::System::Ole::{OleInitialize, OleUninitialize};
use windows::Win32::System::Threading::{
    GetCurrentProcess, OpenProcess, QueryFullProcessImageNameW, SetProcessWorkingSetSize,
    PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
};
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

/// Keeps OLE and COM initialized on the current thread.
///
/// Declare it before every COM object of the thread, so that it is dropped last.
pub struct OleGuard {
    /// `OleUninitialize` must run on the thread that initialized.
    _thread_bound: PhantomData<*const ()>,
}

impl OleGuard {
    pub fn new() -> Result<Self> {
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
