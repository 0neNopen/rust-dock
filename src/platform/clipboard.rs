//! Plain text on the clipboard.

use std::time::Duration;

use windows::core::{Error, Result};
use windows::Win32::Foundation::{GlobalFree, HANDLE, HGLOBAL, HWND};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, GetClipboardData, IsClipboardFormatAvailable, OpenClipboard,
    SetClipboardData,
};
use windows::Win32::System::Memory::{
    GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock, GMEM_MOVEABLE,
};
use windows::Win32::System::Ole::CF_UNICODETEXT;
use windows::Win32::UI::Input::KeyboardAndMouse::{VIRTUAL_KEY, VK_INSERT, VK_V};

use super::clipboard_history::Formats;
use crate::core::events::KeyPress;

/// How often to try while another app has the clipboard open. That takes a moment only.
const TRIES: u32 = 5;

/// Memory that the clipboard can take over.
struct Memory(HGLOBAL);

impl Memory {
    /// The text goes there directly, so no other copy of it stays behind.
    fn of(text: &str) -> Result<Self> {
        let units = || text.encode_utf16().chain([0]);
        let size = units().count() * size_of::<u16>();
        // SAFETY: the block has room for all units, and is locked while they are
        // written. On failure, `memory` frees it.
        unsafe {
            let memory = Self(GlobalAlloc(GMEM_MOVEABLE, size)?);
            let target = GlobalLock(memory.0).cast::<u16>();
            if target.is_null() {
                return Err(Error::from_thread());
            }
            for (index, unit) in units().enumerate() {
                target.add(index).write(unit);
            }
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

/// Reads text up to its end, but not beyond the block. `None` if it has more than
/// `longest` bytes.
///
/// # Safety
/// The handle must be null or refer to a block of UTF-16 text.
unsafe fn read(memory: HGLOBAL, longest: usize) -> Option<String> {
    let source = GlobalLock(memory).cast::<u16>().cast_const();
    if source.is_null() {
        return None;
    }
    let units = std::slice::from_raw_parts(source, GlobalSize(memory) / 2);
    let end = units.iter().position(|unit| *unit == 0);
    let units = &units[..end.unwrap_or(units.len())];
    let letters = || {
        let letters = char::decode_utf16(units.iter().copied());
        letters.map(|letter| letter.unwrap_or(char::REPLACEMENT_CHARACTER))
    };
    // A unit has at least one byte. So nobody has to unpack a book to find out.
    let size = (units.len() <= longest).then(|| letters().map(char::len_utf8).sum());
    let text = size.filter(|size| *size <= longest).map(|size| {
        // All of its room at once. A text that grows leaves copies of itself behind.
        let mut text = String::with_capacity(size);
        text.extend(letters());
        text
    });
    let _ = GlobalUnlock(memory);
    text
}

/// The clipboard, for as long as this exists. Other apps have to wait meanwhile.
pub(super) struct Clipboard;

impl Clipboard {
    /// Only somebody who writes needs an owner.
    pub(super) fn open(owner: Option<HWND>, tries: u32) -> Result<Self> {
        let mut result = Ok(());
        for _ in 0..tries {
            // SAFETY: plain call. It is closed when this value is dropped.
            result = unsafe { OpenClipboard(owner) };
            if result.is_ok() {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        result.map(|()| Self)
    }

    /// `None` without anything in this format. The clipboard still owns the memory.
    fn data(&self, format: u32) -> Option<HGLOBAL> {
        // SAFETY: the clipboard is open.
        let data = unsafe { GetClipboardData(format) };
        data.ok().map(|data| HGLOBAL(data.0))
    }
}

impl Formats for Clipboard {
    fn has(&self, format: u32) -> bool {
        // SAFETY: plain call.
        unsafe { IsClipboardFormatAvailable(format).is_ok() }
    }

    fn number(&self, format: u32) -> Option<u32> {
        let memory = self.data(format)?;
        // SAFETY: the block is locked while it is read, and large enough for that.
        unsafe {
            let source = GlobalLock(memory).cast::<u32>().cast_const();
            let is_there = !source.is_null() && GlobalSize(memory) >= size_of::<u32>();
            let number = is_there.then(|| source.read_unaligned());
            let _ = GlobalUnlock(memory);
            number
        }
    }

    fn text(&self, longest: usize) -> Option<String> {
        let memory = self.data(CF_UNICODETEXT.0.into())?;
        // SAFETY: the clipboard is open, and in this format, it has such text.
        unsafe { read(memory, longest) }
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
    let _clipboard = Clipboard::open(Some(owner), TRIES)?;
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
    let clipboard = Clipboard::open(Some(owner), TRIES).ok()?;
    clipboard.text(usize::MAX)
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
            let copy = |longest| unsafe { read(memory.0, longest) };
            let whole = copy(usize::MAX).unwrap();
            assert_eq!(whole, text);
            assert_eq!(whole.capacity(), text.len(), "it never had to grow");
            assert_eq!(copy(text.len()).as_deref(), Some(text));
            if let Some(less) = text.len().checked_sub(1) {
                assert_eq!(copy(less), None, "nobody wants half of it");
            }
        }
        // What follows the end is not text, even if the block is larger.
        let memory = Memory::of("abc\0def").unwrap();
        // SAFETY: the same.
        assert_eq!(unsafe { read(memory.0, 3) }.as_deref(), Some("abc"));
        // SAFETY: a null handle is allowed.
        assert_eq!(unsafe { read(HGLOBAL::default(), 9) }, None);
    }
}
