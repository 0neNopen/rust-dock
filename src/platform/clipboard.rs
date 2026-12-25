//! Plain text and pictures on the clipboard.

use std::time::Duration;

use windows::core::{w, Error, Result};
use windows::Win32::Foundation::{GlobalFree, HANDLE, HGLOBAL, HWND};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, EnumClipboardFormats, GetClipboardData,
    IsClipboardFormatAvailable, OpenClipboard, SetClipboardData,
};
use windows::Win32::System::Memory::{
    GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock, GMEM_MOVEABLE,
};
use windows::Win32::System::Ole::{CF_DIB, CF_DIBV5, CF_UNICODETEXT};
use windows::Win32::UI::Input::KeyboardAndMouse::{VIRTUAL_KEY, VK_INSERT, VK_V};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DestroyWindow, HWND_MESSAGE, WINDOW_EX_STYLE, WINDOW_STYLE,
};

use super::clipboard_history::Formats;
use crate::core::dib::{Dib, HEADER_V5};
use crate::core::events::KeyPress;

/// How often to try while another app has the clipboard open. That takes a moment only.
const TRIES: u32 = 5;

/// Memory that the clipboard can take over.
struct Memory(HGLOBAL);

impl Memory {
    /// Copies all of them there, and nowhere else.
    fn of<T: Copy>(items: impl Iterator<Item = T> + Clone) -> Result<Self> {
        let size = items.clone().count() * size_of::<T>();
        // SAFETY: the block has room for all items, and is locked while they are
        // written. On failure, `memory` frees it.
        unsafe {
            let memory = Self(GlobalAlloc(GMEM_MOVEABLE, size)?);
            let target = GlobalLock(memory.0).cast::<T>();
            if target.is_null() {
                return Err(Error::from_thread());
            }
            for (index, item) in items.enumerate() {
                target.add(index).write(item);
            }
            let _ = GlobalUnlock(memory.0);
            Ok(memory)
        }
    }

    fn of_text(text: &str) -> Result<Self> {
        Self::of(text.encode_utf16().chain([0]))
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

/// Copies a picture, without what follows it in the block. `None` if it is broken, or has
/// more than `largest` bytes.
///
/// # Safety
/// The handle must be null or refer to a block of memory.
unsafe fn read_image(memory: HGLOBAL, largest: usize) -> Option<Vec<u8>> {
    let source = GlobalLock(memory).cast::<u8>().cast_const();
    if source.is_null() {
        return None;
    }
    let bytes = std::slice::from_raw_parts(source, GlobalSize(memory));
    let length = Dib::parse(bytes).map(|dib| dib.length());
    let image = length.filter(|length| *length <= largest);
    let image = image.map(|length| bytes[..length].to_vec());
    let _ = GlobalUnlock(memory);
    image
}

/// The clipboard, for as long as this exists. Other apps have to wait meanwhile.
pub(super) struct Clipboard;

impl Clipboard {
    fn open(owner: HWND, tries: u32) -> Result<Self> {
        let mut result = Ok(());
        for _ in 0..tries {
            // SAFETY: plain call. It is closed when this value is dropped.
            result = unsafe { OpenClipboard(Some(owner)) };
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

    /// In which form the app has copied a picture. Windows also offers the other one, but
    /// makes it itself.
    fn image_format(&self) -> Option<u32> {
        let mut format = 0;
        loop {
            // SAFETY: the clipboard is open. The formats of the app come first.
            format = unsafe { EnumClipboardFormats(format) };
            if format == 0
                || [CF_DIB, CF_DIBV5]
                    .iter()
                    .any(|dib| format == u32::from(dib.0))
            {
                return Some(format).filter(|format| *format != 0);
            }
        }
    }
}

/// Opens the clipboard for a thread that has no window otherwise.
///
/// That works without a window as well. But then, Windows lets in every other program that
/// has none either. The clipboard is taken away from the first one in the middle of its
/// work, and what was copied looks as if it were empty.
pub(super) struct Reader(HWND);

impl Reader {
    /// It belongs to this thread, which does not have to look for its messages.
    pub(super) fn new() -> Result<Self> {
        // SAFETY: a class of Windows, and a window that nobody sees or finds.
        let window = unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE(0),
                w!("STATIC"),
                None,
                WINDOW_STYLE(0),
                0,
                0,
                0,
                0,
                Some(HWND_MESSAGE),
                None,
                None,
                None,
            )?
        };
        Ok(Self(window))
    }

    pub(super) fn open(&self, tries: u32) -> Result<Clipboard> {
        Clipboard::open(self.0, tries)
    }
}

impl Drop for Reader {
    fn drop(&mut self) {
        // SAFETY: created on this thread, because a window cannot be sent to another one.
        unsafe {
            let _ = DestroyWindow(self.0);
        }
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

    fn image(&self, largest: usize) -> Option<Vec<u8>> {
        let memory = self.data(self.image_format()?)?;
        // SAFETY: the clipboard is open, and in this format, it has a block of memory.
        unsafe { read_image(memory, largest) }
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
    set(owner, [(CF_UNICODETEXT.0.into(), Memory::of_text(text)?)])
}

/// The same for a text that no history should keep. `mark` is the format that says so.
pub(super) fn set_passing_text(owner: HWND, text: &str, mark: u32) -> Result<()> {
    let text = (CF_UNICODETEXT.0.into(), Memory::of_text(text)?);
    // It only has to be there.
    set(owner, [(mark, Memory::of([0_u8].into_iter())?), text])
}

/// Puts a picture there again, in the form that `Dib::parse` has accepted.
pub fn set_image(owner: HWND, dib: &[u8]) -> Result<()> {
    let is_v5 = dib.starts_with(&(HEADER_V5 as u32).to_le_bytes());
    let format = if is_v5 { CF_DIBV5 } else { CF_DIB };
    set(owner, [(format.0.into(), Memory::of(dib.iter().copied())?)])
}

/// Replaces what is there by these formats.
fn set<const N: usize>(owner: HWND, contents: [(u32, Memory); N]) -> Result<()> {
    let _clipboard = Clipboard::open(owner, TRIES)?;
    // SAFETY: the clipboard is open. It owns each block only after success.
    unsafe {
        EmptyClipboard()?;
        for (format, memory) in contents {
            SetClipboardData(format, Some(HANDLE(memory.0 .0)))?;
            std::mem::forget(memory);
        }
    }
    Ok(())
}

/// Whether this key inserts what is on the clipboard.
pub fn is_paste(press: KeyPress) -> bool {
    let code = VIRTUAL_KEY(press.code);
    (code == VK_V && press.ctrl && !press.alt && !press.shift) || (code == VK_INSERT && press.shift)
}

/// `None` if there is no text.
pub fn text(owner: HWND) -> Option<String> {
    let clipboard = Clipboard::open(owner, TRIES).ok()?;
    clipboard.text(usize::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::dib::tests::picture;

    /// This only opens and closes it. Nothing is read or changed.
    #[test]
    fn no_other_program_gets_in_while_somebody_reads() {
        let reader = Reader::new().unwrap();
        // Something of the user may have it open right now.
        let clipboard = reader.open(200).unwrap();
        let other = std::thread::spawn(|| {
            // SAFETY: closed again if that worked.
            unsafe { OpenClipboard(None).map(|()| CloseClipboard()) }.is_ok()
        });
        assert!(!other.join().unwrap());
        assert!(Reader::new().unwrap().open(1).is_err());
        drop(clipboard);
        assert!(Reader::new().unwrap().open(200).is_ok());
    }

    /// The clipboard itself belongs to the user, so tests leave it alone.
    #[test]
    fn text_survives_the_way_through_shared_memory() {
        for text in ["", "276090", "äöü €", "line 1\r\nline 2", "\u{1F600}"] {
            let memory = Memory::of_text(text).unwrap();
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
        let memory = Memory::of_text("abc\0def").unwrap();
        // SAFETY: the same.
        assert_eq!(unsafe { read(memory.0, 3) }.as_deref(), Some("abc"));
        // SAFETY: a null handle is allowed.
        assert_eq!(unsafe { read(HGLOBAL::default(), 9) }, None);
    }

    #[test]
    fn a_picture_survives_the_way_through_shared_memory() {
        let picture = picture(50, 20, |x, y| x << 16 | y);
        let copy = |bytes: &[u8], largest: usize| {
            let memory = Memory::of(bytes.iter().copied()).unwrap();
            // SAFETY: the block was just filled.
            unsafe { read_image(memory.0, largest) }
        };
        assert_eq!(copy(&picture, picture.len()).as_ref(), Some(&picture));
        assert_eq!(copy(&picture, picture.len() - 1), None, "it is too large");
        // Windows gives away larger blocks than it was asked for.
        let roomy: Vec<_> = picture.iter().copied().chain([1; 90]).collect();
        assert_eq!(copy(&roomy, picture.len()).as_ref(), Some(&picture));
        assert_eq!(copy(b"no picture, only a few bytes", 999), None);
        // SAFETY: a null handle is allowed.
        assert_eq!(unsafe { read_image(HGLOBAL::default(), 9) }, None);
    }
}
