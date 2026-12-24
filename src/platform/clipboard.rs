//! Plain text on the clipboard.

use std::time::Duration;

use windows::core::{Error, Result};
use windows::Win32::Foundation::{GlobalFree, HANDLE, HGLOBAL, HWND};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, GetClipboardData, OpenClipboard, SetClipboardData,
};
use windows::Win32::System::Memory::{
    GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock, GMEM_MOVEABLE,
};
use windows::Win32::System::Ole::CF_UNICODETEXT;
use windows::Win32::UI::Input::KeyboardAndMouse::{VIRTUAL_KEY, VK_INSERT, VK_V};

use crate::core::events::KeyPress;

/// Memory that the clipboard can take over.
struct Memory(HGLOBAL);

impl Memory {
    fn of(text: &str) -> Result<Self> {
        let units: Vec<u16> = text.encode_utf16().chain([0]).collect();
        // SAFETY: the block has room for all units, and is locked while they are
        // copied. On failure, `memory` frees it.
        unsafe {
            let memory = Self(GlobalAlloc(GMEM_MOVEABLE, size_of_val(&units[..]))?);
            let target = GlobalLock(memory.0).cast::<u16>();
            if target.is_null() {
                return Err(Error::from_thread());
            }
            std::ptr::copy_nonoverlapping(units.as_ptr(), target, units.len());
            let _ = GlobalUnlock(memory.0);
            Ok(memory)
        }
    }
}

impl Drop for Memory {
    fn drop(&mut self) {
        // SAFETY: nobody else has taken the block over.
        unsafe {
            let _ = GlobalFree(Some(self.0));
        }
    }
}

/// Reads text up to its end, but not beyond the block.
///
/// # Safety
/// The handle must be null or refer to a block of UTF-16 text.
unsafe fn read(memory: HGLOBAL) -> Option<String> {
    let source = GlobalLock(memory).cast::<u16>().cast_const();
    if source.is_null() {
        return None;
    }
    let units = std::slice::from_raw_parts(source, GlobalSize(memory) / 2);
    let end = units.iter().position(|unit| *unit == 0);
    let text = String::from_utf16_lossy(&units[..end.unwrap_or(units.len())]);
    let _ = GlobalUnlock(memory);
    Some(text)
}

/// The clipboard, for as long as this exists. Other apps have to wait meanwhile.
struct Clipboard;

impl Clipboard {
    fn open(owner: HWND) -> Result<Self> {
        const TRIES: u32 = 5;
        let mut result = Ok(());
        for _ in 0..TRIES {
            // SAFETY: plain call. It is closed when this value is dropped.
            result = unsafe { OpenClipboard(Some(owner)) };
            if result.is_ok() {
                break;
            }
            // Another app reads it. That takes a moment only.
            std::thread::sleep(Duration::from_millis(10));
        }
        result.map(|()| Self)
    }
}

impl Drop for Clipboard {
    fn drop(&mut self) {
        // SAFETY: opened in `open`.
        unsafe {
            let _ = CloseClipboard();
        }
    }
}

pub fn set_text(owner: HWND, text: &str) -> Result<()> {
    let memory = Memory::of(text)?;
    let _clipboard = Clipboard::open(owner)?;
    // SAFETY: the clipboard is open. It owns the memory only after success.
    unsafe {
        EmptyClipboard()?;
        SetClipboardData(CF_UNICODETEXT.0.into(), Some(HANDLE(memory.0 .0)))?;
    }
    std::mem::forget(memory);
    Ok(())
}

/// Whether this key inserts what is on the clipboard.
pub fn is_paste(press: KeyPress) -> bool {
    let code = VIRTUAL_KEY(press.code);
    (code == VK_V && press.ctrl && !press.alt && !press.shift) || (code == VK_INSERT && press.shift)
}

/// `None` if there is no text.
pub fn text(owner: HWND) -> Option<String> {
    let _clipboard = Clipboard::open(owner).ok()?;
    // SAFETY: the clipboard is open, and it owns the memory.
    unsafe {
        let memory = GetClipboardData(CF_UNICODETEXT.0.into()).ok()?;
        read(HGLOBAL(memory.0))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The clipboard itself belongs to the user, so tests leave it alone.
    #[test]
    fn text_survives_the_way_through_shared_memory() {
        for text in ["", "276090", "äöü €", "line 1\r\nline 2", "\u{1F600}"] {
            let memory = Memory::of(text).unwrap();
            // SAFETY: the block was just filled with text.
            assert_eq!(unsafe { read(memory.0) }.as_deref(), Some(text));
        }
        // What follows the end is not text, even if the block is larger.
        let memory = Memory::of("abc\0def").unwrap();
        // SAFETY: the same.
        assert_eq!(unsafe { read(memory.0) }.as_deref(), Some("abc"));
        // SAFETY: a null handle is allowed.
        assert_eq!(unsafe { read(HGLOBAL::default()) }, None);
    }
}
