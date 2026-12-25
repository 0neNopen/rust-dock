//! What was copied, for the history of the clipboard.
//!
//! An app can ask that nobody keeps what it has put there, as password managers do. Then
//! nothing of it is read, neither a text nor a picture, not even to find out what it is.
//! And nobody is told about it.
//!
//! Windows says when there is something new. Nothing here looks on its own.

use std::sync::Arc;
use std::time::Duration;

use windows::core::{w, Error, Result, PCWSTR};
use windows::Win32::Foundation::{ERROR_NOT_READY, HWND};
use windows::Win32::System::DataExchange::{
    AddClipboardFormatListener, GetClipboardSequenceNumber, RegisterClipboardFormatW,
    RemoveClipboardFormatListener,
};
use windows::Win32::System::Ole::CF_UNICODETEXT;

use super::clipboard::{self, Reader};
use super::window_id;
use super::worker::{Board, Requests, Worker};
use crate::core::clipboard_state::{ClipImage, ClipKind, PrivateText, LARGEST_COPY, LONGEST_CLIP};

/// An app often needs a moment to put everything there, and a hasty reader would be in its
/// way.
const SETTLE: Duration = Duration::from_millis(60);
/// How often to try while another app has the clipboard open.
const TRIES: u32 = 20;
/// The app that has copied something may have to prepare it first, and may never answer.
const PATIENCE: Duration = Duration::from_millis(300);

/// The formats that say how private something is. Windows and most password managers know
/// them.
#[derive(Debug, Clone, Copy)]
struct Marks {
    /// Nobody may look at it. The last two are from the time before Windows had a history
    /// of its own: KeePass and others write the name with spaces.
    exclude: [u32; 3],
    /// A number. It must not be kept if that is 0.
    can_include: u32,
}

impl Marks {
    fn register() -> Result<Self> {
        let register = |name: PCWSTR| {
            // SAFETY: a valid string.
            let id = unsafe { RegisterClipboardFormatW(name) };
            // Without them, nobody could know what is private.
            (id != 0).then_some(id).ok_or_else(Error::from_thread)
        };
        Ok(Self {
            exclude: [
                register(w!("ExcludeClipboardContentFromMonitorProcessing"))?,
                register(w!("Clipboard Viewer Ignore"))?,
                register(w!("ClipboardViewerIgnore"))?,
            ],
            can_include: register(w!("CanIncludeInClipboardHistory"))?,
        })
    }
}

/// What is on the clipboard while it is open, and cannot change.
pub(super) trait Formats {
    fn has(&self, format: u32) -> bool;
    fn number(&self, format: u32) -> Option<u32>;
    /// `None` without any text, or with more than `longest` bytes of it.
    fn text(&self, longest: usize) -> Option<String>;
    /// `None` without a picture, or with more than `largest` bytes of it.
    fn image(&self, largest: usize) -> Option<Vec<u8>>;
}

/// The size that a thumbnail can have, in pixels.
pub type Room = (u32, u32);

/// What was found, before anybody has looked at it.
enum Copied {
    Text(PrivateText),
    Image(Vec<u8>),
}

fn is_private(clipboard: &impl Formats, marks: &Marks) -> bool {
    // An answer that cannot be read is no permission.
    let may_keep = |number: Option<u32>| number.is_some_and(|number| number != 0);
    marks.exclude.iter().any(|mark| clipboard.has(*mark))
        || clipboard.has(marks.can_include) && !may_keep(clipboard.number(marks.can_include))
}

/// Reads the text, or else the picture, unless something says that it is private.
fn read(clipboard: &impl Formats, marks: &Marks) -> Option<Copied> {
    if is_private(clipboard, marks) {
        return None;
    }
    // Some apps add a picture of their text. Nobody has copied that.
    if clipboard.has(CF_UNICODETEXT.0.into()) {
        let text = clipboard.text(LONGEST_CLIP);
        return text.map(PrivateText::new).map(Copied::Text);
    }
    clipboard.image(LARGEST_COPY).map(Copied::Image)
}

fn serve(requests: &Requests<Room>, reader: &Reader, marks: &Marks, found: &Board<Vec<ClipKind>>) {
    while let Some(batch) = requests.next_batch(SETTLE) {
        let Ok(clipboard) = reader.open(TRIES) else {
            tracing::debug!("another app keeps the clipboard open");
            continue;
        };
        let copied = read(&clipboard, marks);
        // The thumbnail takes a moment. Nobody has to wait for that.
        drop(clipboard);
        let room = batch.last().copied().unwrap_or_default();
        let clip = match copied {
            Some(Copied::Text(text)) => Some(ClipKind::Text(text)),
            Some(Copied::Image(bytes)) => ClipImage::read(bytes, room).map(ClipKind::Image),
            None => None,
        };
        if let Some(clip) = clip {
            found.write(|clips| clips.push(clip));
        }
    }
}

/// Hears of everything that is copied, for as long as this exists.
pub struct ClipboardWatch {
    window: HWND,
    worker: Worker<Room>,
    found: Arc<Board<Vec<ClipKind>>>,
    /// The number that Windows gave to what we have copied ourselves.
    own: Option<u32>,
    /// The mark for something that no history should keep.
    passing: u32,
}

impl ClipboardWatch {
    /// `window` gets `WM_CLIPBOARDUPDATE`, and has to outlive this.
    pub fn start(window: HWND) -> Result<Self> {
        let marks = Marks::register()?;
        let [passing, ..] = marks.exclude;
        let found = Arc::new(Board::new(Vec::new(), Some(window_id(window))));
        let board = found.clone();
        let worker = Worker::start("clipboard", move |requests| match Reader::new() {
            Ok(reader) => serve(&requests, &reader, &marks, &board),
            Err(error) => tracing::warn!(%error, "cannot read the clipboard"),
        });
        // SAFETY: the window is alive.
        unsafe { AddClipboardFormatListener(window)? };
        Ok(Self {
            window,
            worker: worker.with_patience(PATIENCE),
            found,
            own: None,
            passing,
        })
    }

    /// `WM_CLIPBOARDUPDATE` has come. The thumbnail of a picture has to fit into `room`.
    pub fn changed(&self, room: Room) {
        // SAFETY: no preconditions.
        let number = unsafe { GetClipboardSequenceNumber() };
        if self.own != Some(number) {
            self.worker.send(room);
        }
    }

    /// Copies something that is in the history already, so nobody has to read it. Of a
    /// picture, all has to be here, and not only in a file.
    pub fn copy_again(&mut self, clip: &ClipKind) -> Result<()> {
        match clip {
            ClipKind::Text(text) => clipboard::set_text(self.window, text.as_str())?,
            ClipKind::Image(image) => {
                let dib = image.dib().ok_or(Error::from(ERROR_NOT_READY))?;
                clipboard::set_image(self.window, dib)?;
            }
        }
        self.remember_own();
        Ok(())
    }

    /// Copies something for this moment only, such as an emoji. No history keeps it,
    /// neither this one nor that of Windows.
    pub fn copy_in_passing(&mut self, text: &str) -> Result<()> {
        clipboard::set_passing_text(self.window, text, self.passing)?;
        self.remember_own();
        Ok(())
    }

    fn remember_own(&mut self) {
        // SAFETY: no preconditions.
        self.own = Some(unsafe { GetClipboardSequenceNumber() });
    }

    /// What was copied since the last time, in this order.
    pub fn take(&self) -> Vec<ClipKind> {
        self.found.take()
    }
}

impl Drop for ClipboardWatch {
    fn drop(&mut self) {
        // SAFETY: added in `start`, for a window that is still alive.
        unsafe {
            let _ = RemoveClipboardFormatListener(self.window);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    const MARKS: Marks = Marks {
        exclude: [100, 101, 102],
        can_include: 103,
    };

    /// A clipboard with some formats. It knows whether somebody has read what is there.
    #[derive(Default)]
    struct Fake {
        marks: Vec<(u32, Option<u32>)>,
        text: Option<&'static str>,
        image: Option<Vec<u8>>,
        was_read: Cell<bool>,
    }

    impl Fake {
        /// One with a text, one with a picture, and one with both.
        fn with(marks: &[(u32, Option<u32>)]) -> [Self; 3] {
            let secret = Some("a password");
            let image = || Some(b"a picture of one".to_vec());
            [(secret, None), (None, image()), (secret, image())].map(|(text, image)| Self {
                marks: marks.to_vec(),
                text,
                image,
                was_read: Cell::default(),
            })
        }
    }

    impl Formats for Fake {
        fn has(&self, format: u32) -> bool {
            let is_text = format == u32::from(CF_UNICODETEXT.0);
            is_text && self.text.is_some() || self.marks.iter().any(|(mark, _)| *mark == format)
        }
        fn number(&self, format: u32) -> Option<u32> {
            let mark = self.marks.iter().find(|(mark, _)| *mark == format);
            mark.and_then(|(_, number)| *number)
        }
        fn text(&self, longest: usize) -> Option<String> {
            assert_eq!(longest, LONGEST_CLIP);
            self.was_read.set(true);
            self.text.map(str::to_owned)
        }
        fn image(&self, largest: usize) -> Option<Vec<u8>> {
            assert_eq!(largest, LARGEST_COPY);
            self.was_read.set(true);
            self.image.clone()
        }
    }

    /// Whether it was kept, and whether it was read at all.
    fn look(fake: &Fake) -> (bool, bool) {
        let kept = read(fake, &MARKS).is_some();
        (kept, fake.was_read.get())
    }

    #[test]
    fn neither_a_private_text_nor_a_private_picture_is_even_read() {
        for mark in MARKS.exclude {
            for marks in [
                vec![(mark, None)],
                vec![(mark, Some(1))],
                vec![(mark, Some(0))], // It only has to be there.
                // One permission does not take back what the other mark says.
                vec![(MARKS.can_include, Some(1)), (mark, None)],
            ] {
                for fake in Fake::with(&marks) {
                    assert_eq!(look(&fake), (false, false), "{marks:?}");
                }
            }
        }
        for number in [Some(0), None] {
            for fake in Fake::with(&[(MARKS.can_include, number)]) {
                assert_eq!(look(&fake), (false, false), "{number:?}");
            }
        }
    }

    #[test]
    fn everything_else_is_kept() {
        for marks in [
            vec![],
            vec![(MARKS.can_include, Some(1))],
            vec![(104, Some(0))], // The mark of another app, for something else.
        ] {
            for fake in Fake::with(&marks) {
                assert_eq!(look(&fake), (true, true), "{marks:?}");
            }
        }
        let files = Fake::default();
        assert_eq!(look(&files), (false, true), "neither a text nor a picture");
    }

    /// A table is copied as text and as a picture of it, and the text is what counts.
    #[test]
    fn a_picture_is_only_kept_without_any_text() {
        let [text, image, both] = Fake::with(&[]);
        for (fake, is_text) in [(text, true), (image, false), (both, true)] {
            let copied = read(&fake, &MARKS).unwrap();
            assert_eq!(matches!(copied, Copied::Text(_)), is_text);
        }
    }

    /// The names are what counts, and Windows gives the same number to the same name.
    #[test]
    fn the_marks_are_those_of_windows() {
        let marks = Marks::register().unwrap();
        for (mark, name) in [
            (
                marks.exclude[0],
                "ExcludeClipboardContentFromMonitorProcessing",
            ),
            (marks.exclude[1], "Clipboard Viewer Ignore"),
            (marks.exclude[2], "ClipboardViewerIgnore"),
            (marks.can_include, "CanIncludeInClipboardHistory"),
        ] {
            let name = windows::core::HSTRING::from(name);
            // SAFETY: a valid string.
            assert_eq!(mark, unsafe { RegisterClipboardFormatW(&name) });
            assert!(mark >= 0xC000);
        }
    }
}
