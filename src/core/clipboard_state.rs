//! The texts and pictures that were copied last, so that an older one can be copied again.
//!
//! They are in memory and nowhere else. Nothing here writes them to a file or a log, and
//! they are overwritten as soon as they are forgotten. That is all that the dock can do:
//! what Windows needs to hand them over and to draw them belongs to Windows.

use std::fmt;
use std::time::{Duration, Instant};

use super::dib::{Dib, Thumbnail};
use super::password::wipe;

/// The most texts that are kept.
pub const MOST_CLIPS: usize = 25;
/// The longest text that is kept, in bytes. Half of a longer one would be of no use.
pub const LONGEST_CLIP: usize = 256 * 1024;
/// The most bytes of all texts together. With everything around them, it is less than 2 MB.
pub const MOST_BYTES: usize = 1_900_000;

/// The most pictures that are kept, besides the texts.
pub const MOST_IMAGES: usize = 5;
/// The largest picture that is kept, in bytes.
pub const LARGEST_IMAGE: usize = 8 * 1024 * 1024;
/// The largest one that is looked at. It may get smaller, see `ClipImage::read`.
pub const LARGEST_COPY: usize = LARGEST_IMAGE / 3 * 4 + 1024;
/// The most bytes of all pictures together, with their thumbnails.
pub const MOST_IMAGE_BYTES: usize = 12 * 1024 * 1024;

/// How much of a line is shown at most, in letters.
const LINE: usize = 200;
/// Ends the last line that is shown, if there are more of them.
const MORE: &str = " \u{2026}";

/// A text that nobody else has to know. It is overwritten when it is dropped, and a report
/// about an error does not show it.
#[derive(Clone, PartialEq, Eq)]
pub struct PrivateText(String);

impl PrivateText {
    pub fn new(text: String) -> Self {
        Self(text)
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// The same text, without any memory that it does not need.
    fn compact(self) -> Self {
        Self(self.0.as_str().to_owned())
    }
}

impl Drop for PrivateText {
    fn drop(&mut self) {
        // SAFETY: zeros are valid text.
        wipe(unsafe { self.0.as_bytes_mut() });
    }
}

#[cfg(test)]
impl PartialEq<&str> for PrivateText {
    fn eq(&self, other: &&str) -> bool {
        self.0 == *other
    }
}

impl fmt::Debug for PrivateText {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("PrivateText")
    }
}

/// Bytes that nobody else has to know. They are overwritten as well.
#[derive(Clone, PartialEq, Eq)]
struct PrivateBytes(Vec<u8>);

impl Drop for PrivateBytes {
    fn drop(&mut self) {
        // A picture has millions of them, so most of them go in groups of eight.
        // SAFETY: every group of eight bytes is a number.
        let (start, middle, end) = unsafe { self.0.align_to_mut::<u64>() };
        wipe(start);
        wipe(middle);
        wipe(end);
    }
}

/// A picture as an app has put it on the clipboard.
#[derive(Clone)]
pub struct ClipImage {
    dib: PrivateBytes,
    thumbnail: PrivateBytes,
    thumbnail_size: (u32, u32),
    /// In pixels.
    pub size: (u32, u32),
}

impl ClipImage {
    /// Makes a thumbnail of it that fits into `room`. `None` if it is broken, or too large.
    ///
    /// All of the screen in one picture often is, only because an app leaves room for a
    /// transparency that is not there. Then it is kept without that.
    pub fn read(bytes: Vec<u8>, room: (u32, u32)) -> Option<Self> {
        let bytes = PrivateBytes(bytes);
        let dib = Dib::parse(&bytes.0)?;
        let smaller = if bytes.0.len() > LARGEST_IMAGE {
            let without_alpha = dib.without_alpha().map(PrivateBytes);
            Some(without_alpha.filter(|bytes| bytes.0.len() <= LARGEST_IMAGE)?)
        } else {
            None
        };
        let Thumbnail {
            width,
            height,
            bgra,
        } = dib.thumbnail(room);
        Some(Self {
            thumbnail: PrivateBytes(bgra),
            thumbnail_size: (width, height),
            size: (dib.width, dib.height),
            dib: smaller.unwrap_or(bytes),
        })
    }

    /// The picture with its header, as the clipboard wants it.
    pub fn dib(&self) -> &[u8] {
        &self.dib.0
    }

    /// Its size, and four bytes for each pixel: see `Thumbnail`.
    pub fn thumbnail(&self) -> ((u32, u32), &[u8]) {
        (self.thumbnail_size, &self.thumbnail.0)
    }
}

impl PartialEq for ClipImage {
    fn eq(&self, other: &Self) -> bool {
        self.dib == other.dib
    }
}

impl fmt::Debug for ClipImage {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "ClipImage {}x{}", self.size.0, self.size.1)
    }
}

/// What was copied.
#[derive(Debug, Clone, PartialEq)]
pub enum ClipKind {
    Text(PrivateText),
    Image(ClipImage),
}

impl ClipKind {
    fn is_image(&self) -> bool {
        matches!(self, Self::Image(_))
    }

    fn bytes(&self) -> usize {
        match self {
            Self::Text(text) => text.as_str().len(),
            Self::Image(image) => image.dib.0.len() + image.thumbnail.0.len(),
        }
    }

    /// How many of its kind are kept, how large each of them can be, and all together.
    fn limits(&self) -> (usize, usize, usize) {
        match self {
            Self::Text(_) => (MOST_CLIPS, LONGEST_CLIP, MOST_BYTES),
            // The picture itself was measured when it was read.
            Self::Image(_) => (MOST_IMAGES, MOST_IMAGE_BYTES, MOST_IMAGE_BYTES),
        }
    }
}

/// Stays the same for as long as it is kept.
pub type ClipId = u32;

#[derive(Debug)]
pub struct Clip {
    pub id: ClipId,
    pub content: ClipKind,
    pub copied: Instant,
    /// The user wants to keep it until the dock ends.
    pub is_pinned: bool,
}

impl Clip {
    /// What the list shows of a text: its first two lines with anything in them.
    pub fn lines(&self) -> Vec<PrivateText> {
        let ClipKind::Text(text) = &self.content else {
            return Vec::new();
        };
        let lines = text.as_str().lines().map(clean);
        let mut lines = lines.filter(|line| !line.0.is_empty());
        let mut shown: Vec<_> = lines.by_ref().take(2).collect();
        if let (Some(last), Some(_)) = (shown.last_mut(), lines.next()) {
            last.0.push_str(MORE);
        }
        shown
    }
}

/// The beginning of a line, with single spaces and without anything that cannot be seen.
fn clean(line: &str) -> PrivateText {
    // As much room as it can ever need. A text that grows leaves copies of itself behind.
    let mut clean = String::with_capacity(LINE * '\u{10FFFF}'.len_utf8() + MORE.len());
    let mut length = 0;
    'line: for word in line.split_whitespace() {
        let space = (length > 0).then_some(' ');
        let letters = word.chars().filter(|letter| !letter.is_control());
        for letter in space.into_iter().chain(letters) {
            if length == LINE {
                break 'line;
            }
            clean.push(letter);
            length += 1;
        }
    }
    PrivateText(clean)
}

/// How long ago something was, in a few letters.
pub fn age(since: Duration) -> String {
    match since.as_secs() / 60 {
        0 => "now".to_owned(),
        minutes @ 1..=59 => format!("{minutes}m"),
        minutes @ 60..=1439 => format!("{}h", minutes / 60),
        minutes => format!("{}d", minutes / 1440),
    }
}

#[derive(Debug, Default)]
pub struct ClipboardState {
    /// The last one comes first.
    clips: Vec<Clip>,
    next_id: ClipId,
}

impl ClipboardState {
    pub fn clips(&self) -> &[Clip] {
        &self.clips
    }

    pub fn get(&self, id: ClipId) -> Option<&Clip> {
        self.clips.iter().find(|clip| clip.id == id)
    }

    fn position(&self, id: ClipId) -> Option<usize> {
        self.clips.iter().position(|clip| clip.id == id)
    }

    /// Something was copied. Returns whether the list is another one now.
    pub fn copy(&mut self, content: ClipKind, now: Instant) -> bool {
        let mut clips = self.clips.iter();
        if let Some(index) = clips.position(|clip| clip.content == content) {
            self.raise(index, now);
            return true;
        }
        let is_empty = match &content {
            ClipKind::Text(text) => text.as_str().trim().is_empty(),
            ClipKind::Image(_) => false,
        };
        if is_empty || !self.make_room(&content) {
            return false;
        }
        self.next_id = self.next_id.wrapping_add(1);
        let clip = Clip {
            id: self.next_id,
            content: match content {
                ClipKind::Text(text) => ClipKind::Text(text.compact()),
                image => image,
            },
            copied: now,
            is_pinned: false,
        };
        self.clips.insert(0, clip);
        true
    }

    fn raise(&mut self, index: usize, now: Instant) {
        self.clips[..=index].rotate_right(1);
        self.clips[0].copied = now;
    }

    /// Forgets the oldest texts until there is room for one more, or the oldest pictures
    /// for a picture. Returns `false` if the pins need too much of it, or if there will
    /// never be enough.
    fn make_room(&mut self, content: &ClipKind) -> bool {
        let (most, largest, room) = content.limits();
        let (size, is_image) = (content.bytes(), content.is_image());
        let is_alike = |clip: &&Clip| clip.content.is_image() == is_image;
        let has_room = |clips: &mut dyn Iterator<Item = &Clip>| {
            let (mut count, mut used) = (0, 0);
            for clip in clips.filter(is_alike) {
                count += 1;
                used += clip.content.bytes();
            }
            count < most && used + size <= room
        };
        let mut pins = self.clips.iter().filter(|clip| clip.is_pinned);
        if size > largest || !has_room(&mut pins) {
            return false;
        }
        while !has_room(&mut self.clips.iter()) {
            let can_go = |clip: &Clip| !clip.is_pinned && is_alike(&clip);
            let Some(oldest) = self.clips.iter().rposition(can_go) else {
                return false;
            };
            self.clips.remove(oldest);
        }
        true
    }

    /// Copied again from the list. Returns what to put on the clipboard.
    pub fn copy_again(&mut self, id: ClipId, now: Instant) -> Option<&Clip> {
        self.raise(self.position(id)?, now);
        self.clips.first()
    }

    pub fn toggle_pin(&mut self, id: ClipId) -> bool {
        let clip = self.clips.iter_mut().find(|clip| clip.id == id);
        clip.is_some_and(|clip| {
            clip.is_pinned = !clip.is_pinned;
            true
        })
    }

    pub fn delete(&mut self, id: ClipId) -> bool {
        let deleted = self.position(id).map(|index| self.clips.remove(index));
        deleted.is_some()
    }

    /// Whether there is nothing but pins, so that `clear` takes them as well.
    pub fn has_only_pins(&self) -> bool {
        !self.clips.is_empty() && self.clips.iter().all(|clip| clip.is_pinned)
    }

    /// Forgets everything but the pins, or the pins if there is nothing else. Returns
    /// whether there was anything.
    pub fn clear(&mut self) -> bool {
        let takes_pins = self.has_only_pins();
        let count = self.clips.len();
        self.clips.retain(|clip| clip.is_pinned && !takes_pins);
        self.clips.len() < count
    }

    /// Forgets everything at once.
    pub fn forget(&mut self) {
        self.clips = Vec::new();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::dib::tests::picture;

    fn text(text: impl Into<String>) -> ClipKind {
        ClipKind::Text(PrivateText::new(text.into()))
    }

    /// A picture in one color, with this many bytes in each pixel row of 250.
    fn image(color: u32, height: u32) -> ClipKind {
        let bytes = picture(250, height, |_, _| color);
        ClipKind::Image(ClipImage::read(bytes, (180, 54)).unwrap())
    }

    fn letters(clip: &Clip) -> &str {
        match &clip.content {
            ClipKind::Text(text) => text.as_str(),
            ClipKind::Image(_) => "a picture",
        }
    }

    fn state(texts: &[&str]) -> ClipboardState {
        let mut state = ClipboardState::default();
        for copied in texts {
            assert!(state.copy(text(*copied), Instant::now()));
        }
        state
    }

    fn texts(state: &ClipboardState) -> Vec<&str> {
        state.clips().iter().map(letters).collect()
    }

    fn id_of(state: &ClipboardState, wanted: &str) -> ClipId {
        let clip = state.clips().iter().find(|clip| letters(clip) == wanted);
        clip.unwrap().id
    }

    #[test]
    fn the_last_text_comes_first() {
        let state = state(&["one", "two", "three"]);
        assert_eq!(texts(&state), ["three", "two", "one"]);
    }

    #[test]
    fn the_same_text_moves_to_the_top_instead_of_being_there_twice() {
        let mut state = state(&["one", "two", "three"]);
        let one = id_of(&state, "one");
        let later = Instant::now() + Duration::from_secs(60);
        assert!(state.copy(text("one"), later));
        assert_eq!(texts(&state), ["one", "three", "two"]);
        assert_eq!(state.clips()[0].id, one, "it is still the same entry");
        assert_eq!(state.clips()[0].copied, later);
        // Letters that look alike are not the same text.
        assert!(state.copy(text("One"), later));
        assert!(state.copy(text("one "), later));
        assert_eq!(state.clips().len(), 5);
    }

    #[test]
    fn only_so_many_texts_are_kept_and_the_oldest_ones_go() {
        let mut state = ClipboardState::default();
        for number in 0..40 {
            state.copy(text(number.to_string()), Instant::now());
        }
        assert_eq!(state.clips().len(), MOST_CLIPS);
        assert_eq!(texts(&state)[0], "39");
        assert_eq!(texts(&state)[MOST_CLIPS - 1], "15");
    }

    #[test]
    fn all_texts_together_need_less_than_two_megabytes() {
        let mut state = ClipboardState::default();
        let long = |letter: &str| text(letter.repeat(LONGEST_CLIP));
        for letter in ["a", "b", "c", "d", "e", "f", "g", "h", "i", "j"] {
            assert!(state.copy(long(letter), Instant::now()));
            let used: usize = state.clips().iter().map(|c| c.content.bytes()).sum();
            assert!(used <= MOST_BYTES);
        }
        assert!(texts(&state)[0].starts_with('j'), "the last one is there");
        assert!(state.clips().len() >= 7);
        // The memory that is really used counts, and not only the letters.
        let mut roomy = String::with_capacity(50 * 1024 * 1024);
        roomy.push_str("short");
        state.copy(text(roomy), Instant::now());
        let ClipKind::Text(kept) = &state.clips()[0].content else {
            panic!("a text");
        };
        assert!(kept.0.capacity() < 100);
    }

    #[test]
    fn nothing_is_kept_of_what_is_empty_or_too_long() {
        let mut state = state(&["one"]);
        for nothing in ["", "   ", "\r\n\t \u{a0}"] {
            assert!(!state.copy(text(nothing), Instant::now()));
        }
        let long = "x".repeat(LONGEST_CLIP + 1);
        assert!(!state.copy(text(long), Instant::now()));
        assert_eq!(texts(&state), ["one"]);
    }

    #[test]
    fn a_pin_outlives_the_limits_but_not_the_order() {
        let mut state = state(&["keep me", "other"]);
        let kept = id_of(&state, "keep me");
        assert!(state.toggle_pin(kept));
        assert_eq!(texts(&state), ["other", "keep me"], "it stays where it was");
        for number in 0..60 {
            state.copy(text(number.to_string()), Instant::now());
        }
        assert_eq!(state.clips().len(), MOST_CLIPS);
        assert_eq!(texts(&state).last(), Some(&"keep me"));
        assert!(state.toggle_pin(kept), "it can go again");
        state.copy(text("next"), Instant::now());
        assert_eq!(state.get(kept).map(|clip| clip.id), None);
        assert!(!state.toggle_pin(kept));
    }

    #[test]
    fn a_new_text_never_pushes_out_a_pin() {
        let mut state = ClipboardState::default();
        for number in 0..MOST_CLIPS {
            state.copy(text(number.to_string()), Instant::now());
            let id = state.clips()[0].id;
            state.toggle_pin(id);
        }
        assert!(!state.copy(text("one more"), Instant::now()));
        assert_eq!(state.clips().len(), MOST_CLIPS);
        assert!(!texts(&state).contains(&"one more"));
        // One that is pinned already can still come to the top.
        assert!(state.copy(text("3"), Instant::now()));
        assert_eq!(texts(&state)[0], "3");
        assert!(state.clips()[0].is_pinned);
    }

    #[test]
    fn copying_from_the_list_moves_to_the_top() {
        let mut state = state(&["one", "two"]);
        let one = id_of(&state, "one");
        let again = state.copy_again(one, Instant::now()).unwrap();
        assert_eq!(letters(again), "one");
        assert_eq!(texts(&state), ["one", "two"]);
        assert!(state.copy_again(999, Instant::now()).is_none());
    }

    #[test]
    fn texts_are_deleted_one_by_one_or_all_at_once() {
        let mut state = state(&["one", "two", "three", "four"]);
        let two = id_of(&state, "two");
        assert!(state.delete(two) && !state.delete(two));
        assert_eq!(texts(&state), ["four", "three", "one"]);
        let three = id_of(&state, "three");
        state.toggle_pin(three);
        assert!(!state.has_only_pins());
        assert!(state.clear());
        assert_eq!(texts(&state), ["three"], "a pin is kept at first");
        assert!(state.has_only_pins());
        assert!(state.clear(), "but it can go as well");
        assert!(state.clips().is_empty() && !state.has_only_pins());
        assert!(!state.clear());
        state.copy(text("private"), Instant::now());
        state.forget();
        assert!(state.clips().is_empty());
    }

    #[test]
    fn the_list_shows_the_first_lines_with_something_in_them() {
        let lines = |copied: &str| {
            let state = state(&[copied]);
            state.clips()[0].lines()
        };
        assert_eq!(lines("just this"), ["just this"]);
        assert_eq!(
            lines("\r\n\n  fn main() {\r\n\t\tprint!(\"a\tb\");\r\n}"),
            ["fn main() {", "print!(\"a b\"); \u{2026}"]
        );
        assert_eq!(lines("a\u{0}b\u{1b}[0m"), ["ab[0m"]);
        assert_eq!(lines("one\ntwo\n\n \n"), ["one", "two"], "that is all");
        assert_eq!(lines("one\ntwo\nthree\nfour"), ["one", "two \u{2026}"]);
        // Nobody needs all of a long line, and it takes no time to find that out.
        let long = "word ".repeat(40_000);
        let start = Instant::now();
        let shown = lines(&long);
        assert_eq!(shown.len(), 1);
        let first = shown[0].as_str();
        assert!(first.starts_with("word word") && first.chars().count() <= LINE);
        assert!(start.elapsed() < Duration::from_millis(200));
        // The widest letters, and more lines: it still never had to grow.
        let widest = format!("{}\nmore\nand more", "\u{1F600}".repeat(5000));
        let shown = lines(&widest);
        assert_eq!(shown[0].as_str().chars().count(), LINE);
        let room = LINE * 4 + MORE.len();
        assert!(shown.iter().all(|line| line.0.capacity() == room));
    }

    #[test]
    fn a_picture_is_kept_as_it_is_and_with_a_thumbnail() {
        let bytes = picture(320, 200, |x, y| 0xFF00_0000 | x << 8 | y);
        let read = |bytes: &[u8]| ClipImage::read(bytes.to_vec(), (180, 54));
        let image = read(&bytes).unwrap();
        assert_eq!(image.dib(), bytes);
        assert_eq!(image.size, (320, 200));
        let (size, pixels) = image.thumbnail();
        assert_eq!((size, pixels.len()), ((86, 54), 86 * 54 * 4));
        assert!(read(&bytes[..bytes.len() - 1]).is_none());
        assert!(read(b"no picture").is_none());
    }

    /// The screen of this PC has more than 8 MB with four bytes for each pixel.
    #[test]
    fn a_picture_of_the_whole_screen_is_kept_but_nothing_larger() {
        let screen = |w: u32, h: u32| picture(w, h, |x, _| 0xFF00_0000 | x);
        let read = |bytes: &[u8]| ClipImage::read(bytes.to_vec(), (180, 54));
        let hd = screen(1920, 1080);
        assert!(read(&hd).unwrap().dib() == hd, "as it is");
        let screen_of_this_pc = screen(1920, 1200);
        assert!((LARGEST_IMAGE..LARGEST_COPY).contains(&screen_of_this_pc.len()));
        let kept = read(&screen_of_this_pc).unwrap();
        assert_eq!(kept.dib().len(), 40 + 1920 * 1200 * 3);
        assert_eq!(kept.size, (1920, 1200));
        assert!(read(&screen(2560, 1440)).is_none());
    }

    #[test]
    fn pictures_and_texts_do_not_push_out_each_other() {
        let mut state = state(&["one", "two"]);
        for color in 0..8 {
            assert!(state.copy(image(color, 10), Instant::now()));
        }
        assert_eq!(state.clips().len(), 2 + MOST_IMAGES);
        for number in 0..40 {
            state.copy(text(number.to_string()), Instant::now());
        }
        let pictures = state.clips().iter().filter(|clip| clip.content.is_image());
        assert_eq!(pictures.count(), MOST_IMAGES);
        assert_eq!(state.clips().len(), MOST_CLIPS + MOST_IMAGES);
        // The same picture comes to the top, and is not there twice.
        assert!(state.copy(image(5, 10), Instant::now()));
        assert!(state.clips()[0].content.is_image());
        assert_eq!(state.clips().len(), MOST_CLIPS + MOST_IMAGES);
        assert!(state.clips()[0].lines().is_empty());
    }

    #[test]
    fn all_pictures_together_need_at_most_twelve_megabytes() {
        let mut state = ClipboardState::default();
        let used = |state: &ClipboardState| -> usize {
            state.clips().iter().map(|clip| clip.content.bytes()).sum()
        };
        // 3 MB each: 250 pixels with 4 bytes in 3000 rows.
        for color in 0..5 {
            assert!(state.copy(image(color, 3000), Instant::now()));
            assert!(used(&state) <= MOST_IMAGE_BYTES);
        }
        assert_eq!(state.clips().len(), 4);
        // Pins stay, even if there is no room for another one then.
        for index in 0..4 {
            let id = state.clips()[index].id;
            state.toggle_pin(id);
        }
        assert!(!state.copy(image(9, 3000), Instant::now()));
        assert!(state.copy(image(9, 10), Instant::now()), "a small one fits");
        assert_eq!(state.clips().len(), 5);
        assert!(!state.copy(image(10, 3000), Instant::now()));
        assert_eq!(state.clips().len(), 5, "nothing was forgotten for nothing");
        assert!(state.clear() && state.clear() && used(&state) == 0);
    }

    #[test]
    fn an_age_has_only_a_few_letters() {
        for (seconds, expected) in [
            (0, "now"),
            (59, "now"),
            (60, "1m"),
            (3599, "59m"),
            (3600, "1h"),
            (86_399, "23h"),
            (86_400, "1d"),
            (900_000, "10d"),
        ] {
            assert_eq!(age(Duration::from_secs(seconds)), expected);
        }
    }

    #[test]
    fn a_report_about_an_error_shows_no_text() {
        let mut state = state(&["my secret"]);
        state.copy(image(0x5353_5353, 3), Instant::now());
        let report = format!("{state:?}");
        assert!(
            !report.contains("secret") && !report.contains("83, 83"),
            "{report}"
        );
    }
}
