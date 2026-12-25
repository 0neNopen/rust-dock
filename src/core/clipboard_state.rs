//! The texts and pictures that were copied last, so that an older one can be copied again.
//!
//! What nobody has pinned is in memory and nowhere else. Nothing here writes it to a file
//! or a log, and it is overwritten as soon as it is forgotten. That is all that the dock
//! can do: what Windows needs to hand it over and to draw it belongs to Windows.
//!
//! What the user pins, and every note, outlives the dock. `platform::clipboard_store` keeps
//! these, with a file for each picture. Then the picture does not have to be in memory as
//! well, and comes back only for a moment, when it is copied again.

use std::fmt;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use super::dib::{Dib, Thumbnail};
use super::password::wipe;

/// The most texts that are kept without a pin.
pub const MOST_CLIPS: usize = 25;
/// The longest text that is kept, in bytes. Half of a longer one would be of no use.
pub const LONGEST_CLIP: usize = 256 * 1024;
/// The most bytes of all these texts together, and of all that are pinned. With everything
/// around them, it is less than 2 MB each time.
pub const MOST_BYTES: usize = 1_900_000;
/// The most texts and notes that can be pinned.
pub const MOST_PINS: usize = 100;

/// The most pictures that are kept without a pin, besides the texts.
pub const MOST_IMAGES: usize = 5;
/// The most pictures that can be pinned. Each of them is a file.
pub const MOST_PINNED_IMAGES: usize = 20;
/// The largest picture that is kept, in bytes.
pub const LARGEST_IMAGE: usize = 8 * 1024 * 1024;
/// The largest one that is looked at. It may get smaller, see `ClipImage::read`.
pub const LARGEST_COPY: usize = LARGEST_IMAGE / 3 * 4 + 1024;
/// The most bytes of all pictures without a pin, together with their thumbnails.
pub const MOST_IMAGE_BYTES: usize = 12 * 1024 * 1024;
/// The same for those with a pin, which are in memory only until their files are written.
pub const MOST_PINNED_IMAGE_BYTES: usize = 2 * MOST_IMAGE_BYTES;

/// What a picture is found by, besides its size.
const PICTURE_WORDS: &str = "picture image screenshot gambar";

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
    /// `None` while only a file has it.
    dib: Option<Arc<PrivateBytes>>,
    /// Its size, and the pixels. `None` until it was read from that file.
    thumbnail: Option<((u32, u32), Arc<PrivateBytes>)>,
    /// In pixels.
    pub size: (u32, u32),
    /// Tells it from other pictures, also while it is not here: see `Dib::print`.
    pub print: u64,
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
            thumbnail: Some(((width, height), Arc::new(PrivateBytes(bgra)))),
            size: (dib.width, dib.height),
            print: dib.print(),
            dib: Some(Arc::new(smaller.unwrap_or(bytes))),
        })
    }

    /// One that only a file has.
    pub fn in_a_file(size: (u32, u32), print: u64) -> Self {
        Self {
            dib: None,
            thumbnail: None,
            size,
            print,
        }
    }

    /// The picture with its header, as the clipboard wants it, unless only a file has it.
    pub fn dib(&self) -> Option<&[u8]> {
        self.dib.as_ref().map(|dib| &dib.0[..])
    }

    /// Its size, and four bytes for each pixel: see `Thumbnail`.
    pub fn thumbnail(&self) -> Option<((u32, u32), &[u8])> {
        let (size, pixels) = self.thumbnail.as_ref()?;
        Some((*size, &pixels.0))
    }

    /// The same without the picture itself.
    pub fn without_dib(self) -> Self {
        Self { dib: None, ..self }
    }

    /// Takes over what this one does not have.
    fn complete(&mut self, other: Self) {
        self.dib = self.dib.take().or(other.dib);
        self.thumbnail = self.thumbnail.take().or(other.thumbnail);
    }

    fn bytes(&self) -> usize {
        let thumbnail = self.thumbnail.as_ref().map(|(_, pixels)| pixels);
        let parts = self.dib.iter().chain(thumbnail);
        parts.map(|part| part.0.len()).sum()
    }
}

impl PartialEq for ClipImage {
    fn eq(&self, other: &Self) -> bool {
        (self.size, self.print) == (other.size, other.print)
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
    pub fn is_image(&self) -> bool {
        matches!(self, Self::Image(_))
    }

    /// How many bytes of it are in memory.
    fn bytes(&self) -> usize {
        match self {
            Self::Text(text) => text.as_str().len(),
            Self::Image(image) => image.bytes(),
        }
    }

    /// Whether it is worth keeping. A picture was measured when it was read.
    fn is_wanted(&self) -> bool {
        match self {
            Self::Text(text) => {
                text.as_str().len() <= LONGEST_CLIP && !text.as_str().trim().is_empty()
            }
            Self::Image(_) => true,
        }
    }

    /// Whether all of these words are in it. They have small letters.
    fn has_all(&self, words: &[String]) -> bool {
        let has_all = |text: &str| words.iter().all(|word| has(text, word));
        match self {
            Self::Text(text) => has_all(text.as_str()),
            Self::Image(ClipImage { size: (w, h), .. }) => {
                has_all(&format!("{PICTURE_WORDS} {w} \u{d7} {h} {w}x{h}"))
            }
        }
    }
}

/// Whether `word`, which has small letters, is in the text, in letters of any size. No copy
/// of the text is made for that.
fn has(text: &str, word: &str) -> bool {
    let begins_here = |(at, _)| {
        let mut letters = text[at..].chars().flat_map(char::to_lowercase);
        word.chars().all(|wanted| letters.next() == Some(wanted))
    };
    text.char_indices().any(begins_here)
}

/// How many of a kind are kept, and how much memory all of them can take together.
fn limits(is_image: bool, is_pinned: bool) -> (usize, usize) {
    match (is_image, is_pinned) {
        (false, false) => (MOST_CLIPS, MOST_BYTES),
        (false, true) => (MOST_PINS, MOST_BYTES),
        (true, false) => (MOST_IMAGES, MOST_IMAGE_BYTES),
        (true, true) => (MOST_PINNED_IMAGES, MOST_PINNED_IMAGE_BYTES),
    }
}

/// Stays the same for as long as it is kept, also after the dock was started again.
pub type ClipId = u32;

#[derive(Debug)]
pub struct Clip {
    pub id: ClipId,
    pub content: ClipKind,
    pub copied: SystemTime,
    /// The user wants to keep it, also when the dock has ended.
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
    last_id: ClipId,
}

impl ClipboardState {
    /// Goes on with the pins of the last time. No number up to `last_id` is used again.
    pub fn restore(pins: Vec<Clip>, last_id: ClipId) -> Self {
        let last = pins.iter().map(|pin| pin.id).max().unwrap_or(0);
        Self {
            last_id: last.max(last_id),
            clips: pins,
        }
    }

    pub fn clips(&self) -> &[Clip] {
        &self.clips
    }

    pub fn pins(&self) -> impl Iterator<Item = &Clip> {
        self.clips.iter().filter(|clip| clip.is_pinned)
    }

    pub fn get(&self, id: ClipId) -> Option<&Clip> {
        self.clips.iter().find(|clip| clip.id == id)
    }

    /// The clips with all words of `query` in them, in letters of any size.
    pub fn find(&self, query: &str) -> Vec<&Clip> {
        let words: Vec<_> = query.split_whitespace().map(str::to_lowercase).collect();
        let clips = self.clips.iter();
        clips.filter(|clip| clip.content.has_all(&words)).collect()
    }

    fn position(&self, id: ClipId) -> Option<usize> {
        self.clips.iter().position(|clip| clip.id == id)
    }

    /// Something was copied. Returns whether the list is another one now.
    pub fn copy(&mut self, content: ClipKind, now: SystemTime) -> bool {
        let mut clips = self.clips.iter();
        if let Some(index) = clips.position(|clip| clip.content == content) {
            self.raise(index, now);
            if let ClipKind::Image(image) = content {
                self.fill_in(self.clips[0].id, image);
            }
            return true;
        }
        if !content.is_wanted() {
            return false;
        }
        let id = self.add(content, now);
        self.trim(id);
        true
    }

    /// Puts something on top. Returns its number.
    fn add(&mut self, content: ClipKind, now: SystemTime) -> ClipId {
        self.last_id = self.last_id.wrapping_add(1);
        let clip = Clip {
            id: self.last_id,
            content: match content {
                ClipKind::Text(text) => ClipKind::Text(text.compact()),
                image => image,
            },
            copied: now,
            is_pinned: false,
        };
        self.clips.insert(0, clip);
        self.last_id
    }

    fn raise(&mut self, index: usize, now: SystemTime) {
        self.clips[..=index].rotate_right(1);
        self.clips[0].copied = now;
    }

    /// How many clips there are of a kind, and how much memory they take.
    fn used(&self, is_image: bool, is_pinned: bool) -> (usize, usize) {
        let is_it =
            |clip: &&Clip| clip.is_pinned == is_pinned && clip.content.is_image() == is_image;
        let clips = self.clips.iter().filter(is_it);
        clips.fold((0, 0), |(count, bytes), clip| {
            (count + 1, bytes + clip.content.bytes())
        })
    }

    fn has_room_for_pin(&self, content: &ClipKind) -> bool {
        let is_image = content.is_image();
        let ((count, bytes), (most, room)) = (self.used(is_image, true), limits(is_image, true));
        count < most && bytes + content.bytes() <= room
    }

    /// Forgets the oldest texts and pictures without a pin, until there are not too many of
    /// them any more. `latest` stays in any case.
    fn trim(&mut self, latest: ClipId) {
        for is_image in [false, true] {
            let (most, room) = limits(is_image, false);
            loop {
                let (count, bytes) = self.used(is_image, false);
                let can_go = |clip: &Clip| {
                    !clip.is_pinned && clip.id != latest && clip.content.is_image() == is_image
                };
                let oldest = self.clips.iter().rposition(can_go);
                match oldest.filter(|_| count > most || bytes > room) {
                    Some(oldest) => drop(self.clips.remove(oldest)),
                    None => break,
                }
            }
        }
    }

    /// Copied again from the list. Returns what to put on the clipboard.
    pub fn copy_again(&mut self, id: ClipId, now: SystemTime) -> Option<&Clip> {
        self.raise(self.position(id)?, now);
        self.clips.first()
    }

    /// Keeps what the user has typed, as a pin on top. `None` if there is nothing in it, or
    /// no room for one more pin.
    pub fn add_note(&mut self, text: &str, now: SystemTime) -> Option<ClipId> {
        let content = ClipKind::Text(PrivateText::new(text.trim().to_owned()));
        let known = self.clips.iter().position(|clip| clip.content == content);
        let is_pinned = known.is_some_and(|index| self.clips[index].is_pinned);
        if !content.is_wanted() || !is_pinned && !self.has_room_for_pin(&content) {
            return None;
        }
        match known {
            Some(index) => self.raise(index, now),
            None => drop(self.add(content, now)),
        }
        self.clips[0].is_pinned = true;
        Some(self.clips[0].id)
    }

    /// Returns `false` if there is no room for one more pin.
    pub fn toggle_pin(&mut self, id: ClipId) -> bool {
        let Some(index) = self.position(id) else {
            return false;
        };
        let clip = &self.clips[index];
        if !clip.is_pinned && !self.has_room_for_pin(&clip.content) {
            return false;
        }
        self.clips[index].is_pinned ^= true;
        self.trim(id);
        true
    }

    /// The picture is in a file now, so it does not have to be here as well.
    pub fn was_filed(&mut self, id: ClipId) {
        let clip = self.clips.iter_mut().find(|clip| clip.id == id);
        if let Some(clip) = clip.filter(|clip| clip.is_pinned) {
            if let ClipKind::Image(image) = &mut clip.content {
                image.dib = None;
            }
        }
    }

    /// Something has come out of the file of a picture. One with a pin gets only its
    /// thumbnail, because the file still has the rest.
    pub fn fill_in(&mut self, id: ClipId, image: ClipImage) {
        let Some(clip) = self.clips.iter_mut().find(|clip| clip.id == id) else {
            return;
        };
        let is_pinned = clip.is_pinned;
        if let ClipKind::Image(known) = &mut clip.content {
            known.complete(if is_pinned {
                image.without_dib()
            } else {
                image
            });
        }
        self.trim(id);
    }

    pub fn delete(&mut self, id: ClipId) -> bool {
        let deleted = self.position(id).map(|index| self.clips.remove(index));
        deleted.is_some()
    }

    /// Whether there is nothing but pins.
    pub fn has_only_pins(&self) -> bool {
        !self.clips.is_empty() && self.clips.iter().all(|clip| clip.is_pinned)
    }

    /// Forgets everything but the pins. Returns whether there was anything.
    pub fn clear(&mut self) -> bool {
        let count = self.clips.len();
        self.clips.retain(|clip| clip.is_pinned);
        self.clips.len() < count
    }

    /// Forgets the pins. Returns whether there were any.
    pub fn clear_pins(&mut self) -> bool {
        let count = self.clips.len();
        self.clips.retain(|clip| !clip.is_pinned);
        self.clips.len() < count
    }

    /// Forgets everything at once, but takes no pin away from the files.
    pub fn forget(&mut self) {
        self.clips = Vec::new();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::dib::tests::picture;
    use std::time::Instant;

    fn now() -> SystemTime {
        SystemTime::now()
    }

    fn text(text: impl Into<String>) -> ClipKind {
        ClipKind::Text(PrivateText::new(text.into()))
    }

    /// A picture in one color, with a thousand bytes in each row.
    fn image(color: u32, height: u32) -> ClipKind {
        let bytes = picture(250, height, |_, _| color);
        ClipKind::Image(ClipImage::read(bytes, (180, 54)).unwrap())
    }

    fn picture_of(clip: &Clip) -> &ClipImage {
        match &clip.content {
            ClipKind::Image(image) => image,
            ClipKind::Text(_) => panic!("a text"),
        }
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
            assert!(state.copy(text(*copied), now()));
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
        let later = now() + Duration::from_secs(60);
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
            state.copy(text(number.to_string()), now());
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
            assert!(state.copy(long(letter), now()));
            let used: usize = state.clips().iter().map(|c| c.content.bytes()).sum();
            assert!(used <= MOST_BYTES);
        }
        assert!(texts(&state)[0].starts_with('j'), "the last one is there");
        assert!(state.clips().len() >= 7);
        // The memory that is really used counts, and not only the letters.
        let mut roomy = String::with_capacity(50 * 1024 * 1024);
        roomy.push_str("short");
        state.copy(text(roomy), now());
        let ClipKind::Text(kept) = &state.clips()[0].content else {
            panic!("a text");
        };
        assert!(kept.0.capacity() < 100);
    }

    #[test]
    fn nothing_is_kept_of_what_is_empty_or_too_long() {
        let mut state = state(&["one"]);
        for nothing in ["", "   ", "\r\n\t \u{a0}"] {
            assert!(!state.copy(text(nothing), now()));
        }
        let long = "x".repeat(LONGEST_CLIP + 1);
        assert!(!state.copy(text(long), now()));
        assert_eq!(texts(&state), ["one"]);
    }

    #[test]
    fn a_pin_outlives_the_limits_but_not_the_order() {
        let mut state = state(&["keep me", "other"]);
        let kept = id_of(&state, "keep me");
        assert!(state.toggle_pin(kept));
        assert_eq!(texts(&state), ["other", "keep me"], "it stays where it was");
        for number in 0..60 {
            state.copy(text(number.to_string()), now());
        }
        assert_eq!(
            state.clips().len(),
            MOST_CLIPS + 1,
            "it takes no place away"
        );
        assert_eq!(texts(&state).last(), Some(&"keep me"));
        assert!(state.toggle_pin(kept), "it can go again");
        assert_eq!(state.clips().len(), MOST_CLIPS);
        assert!(state.get(kept).is_some(), "but not at the same moment");
        state.copy(text("next"), now());
        assert!(state.get(kept).is_none());
        assert!(!state.toggle_pin(kept));
    }

    #[test]
    fn pins_never_keep_a_new_text_away() {
        let mut state = ClipboardState::default();
        for number in 0..MOST_PINS {
            state.copy(text(number.to_string()), now());
            let id = state.clips()[0].id;
            assert!(state.toggle_pin(id));
        }
        assert!(state.copy(text("one more"), now()));
        assert_eq!(texts(&state)[0], "one more");
        // But there is an end to it, and nothing happens to those that are there.
        let last = id_of(&state, "one more");
        assert!(!state.toggle_pin(last), "no room for this pin");
        assert!(!state.clips()[0].is_pinned);
        assert_eq!(state.add_note("a note", now()), None);
        assert_eq!(state.pins().count(), MOST_PINS);
        // One that is pinned already can still come to the top, and leave.
        assert!(state.copy(text("3"), now()));
        assert_eq!(texts(&state)[0], "3");
        assert!(state.clips()[0].is_pinned);
        assert!(state.add_note("3", now()).is_some());
        let three = id_of(&state, "3");
        assert!(state.toggle_pin(three) && state.toggle_pin(last));
    }

    #[test]
    fn a_note_is_a_pin_on_top_of_the_list() {
        let mut state = state(&["one", "two"]);
        let note = state.add_note("  buy milk\nand bread \n", now()).unwrap();
        assert_eq!(texts(&state), ["buy milk\nand bread", "two", "one"]);
        assert_eq!(state.clips()[0].id, note);
        assert!(state.clips()[0].is_pinned);
        for nothing in ["", " \n ", &"x".repeat(LONGEST_CLIP + 1)] {
            assert_eq!(state.add_note(nothing, now()), None);
        }
        // What is there already is not there twice.
        let one = id_of(&state, "one");
        assert_eq!(state.add_note("one", now()), Some(one));
        assert_eq!(state.add_note("one", now()), Some(one), "it stays pinned");
        assert_eq!(texts(&state), ["one", "buy milk\nand bread", "two"]);
        assert_eq!(state.pins().count(), 2);
    }

    #[test]
    fn a_search_finds_words_in_letters_of_any_size() {
        let mut state = state(&[
            "Ship the Parcel",
            "parcel number 42",
            "\u{c4}rger im Stra\u{df}enbau",
        ]);
        state.copy(image(7, 40), now());
        let find =
            |query: &str| -> Vec<&str> { state.find(query).into_iter().map(letters).collect() };
        assert_eq!(find("PARCEL"), ["parcel number 42", "Ship the Parcel"]);
        assert_eq!(find(" parcel  ship "), ["Ship the Parcel"], "in any order");
        assert_eq!(find("arc 4"), ["parcel number 42"], "also a part of a word");
        assert_eq!(find("\u{e4}RGER stra\u{df}en").len(), 1);
        assert_eq!(find("parcels"), [""; 0]);
        assert_eq!(find(""), texts(&state), "all of them");
        assert_eq!(find("   ").len(), 4);
        for picture in [
            "picture",
            "Image",
            "screenshot",
            "gambar",
            "250",
            "250x40",
            "250 \u{d7} 40",
        ] {
            assert_eq!(find(picture), ["a picture"], "{picture}");
        }
    }

    /// Even if there is as much text as there can be, with a word that is nowhere.
    #[test]
    fn a_search_takes_no_time() {
        let mut state = ClipboardState::default();
        for letter in ["a", "b", "c", "d", "e", "f", "g"] {
            state.copy(text(letter.repeat(LONGEST_CLIP)), now());
        }
        let start = Instant::now();
        assert!(state.find("gab").is_empty());
        let time = start.elapsed();
        assert!(
            time < Duration::from_millis(1500),
            "{time:?} without any optimization"
        );
    }

    #[test]
    fn the_pins_of_the_last_time_are_there_again() {
        let pin = |id: ClipId, letters: &str| Clip {
            id,
            content: text(letters),
            copied: now() - Duration::from_secs(3 * 86_400),
            is_pinned: true,
        };
        let mut state = ClipboardState::restore(vec![pin(4, "four"), pin(9, "nine")], 12);
        assert_eq!(texts(&state), ["four", "nine"]);
        assert!(state.has_only_pins());
        assert!(state.copy(text("new"), now()));
        assert_eq!(state.clips()[0].id, 13, "no number is used twice");
        let state = ClipboardState::restore(vec![pin(4, "four"), pin(9, "nine")], 0);
        assert_eq!(state.last_id, 9);
    }

    /// The file has the picture as long as it is pinned, and the memory only without a pin.
    #[test]
    fn a_pinned_picture_is_in_memory_only_until_a_file_has_it() {
        let mut state = ClipboardState::default();
        state.copy(image(1, 100), now());
        let id = state.clips()[0].id;
        state.was_filed(id);
        assert!(
            picture_of(&state.clips()[0]).dib().is_some(),
            "without a pin"
        );
        state.toggle_pin(id);
        assert!(picture_of(&state.clips()[0]).dib().is_some(), "not yet");
        let whole = picture_of(&state.clips()[0]).clone();
        state.was_filed(id);
        let kept = picture_of(&state.clips()[0]);
        assert!(kept.dib().is_none() && kept.thumbnail().is_some());
        assert_eq!(kept.size, (250, 100));

        // To copy it, somebody reads the file. That does not bring it back for good.
        state.fill_in(id, whole.clone());
        assert!(picture_of(&state.clips()[0]).dib().is_none());
        // The same picture was copied once more, as in every other case.
        assert!(state.copy(ClipKind::Image(whole.clone()), now()));
        assert_eq!(state.clips().len(), 1);
        assert!(picture_of(&state.clips()[0]).dib().is_none());

        // Without its pin, the file goes, so it has to come back.
        state.toggle_pin(id);
        assert!(picture_of(&state.clips()[0]).dib().is_none());
        state.fill_in(id, whole.clone());
        assert_eq!(picture_of(&state.clips()[0]).dib(), whole.dib());
        state.fill_in(99, whole);
        assert_eq!(state.clips().len(), 1);
    }

    #[test]
    fn a_picture_of_the_last_time_gets_its_thumbnail_later() {
        let ClipKind::Image(whole) = image(5, 60) else {
            panic!("a picture");
        };
        let pin = Clip {
            id: 1,
            content: ClipKind::Image(ClipImage::in_a_file(whole.size, whole.print)),
            copied: now(),
            is_pinned: true,
        };
        let mut state = ClipboardState::restore(vec![pin], 1);
        assert_eq!(picture_of(&state.clips()[0]).thumbnail(), None);
        assert_eq!(state.find("250x60").len(), 1);
        // It is known already, although nobody has seen it yet.
        assert!(state.copy(ClipKind::Image(whole.clone()), now()));
        assert_eq!(state.clips().len(), 1);
        let kept = picture_of(&state.clips()[0]);
        assert_eq!(kept.thumbnail(), whole.thumbnail());
        assert!(kept.dib().is_none());
    }

    #[test]
    fn copying_from_the_list_moves_to_the_top() {
        let mut state = state(&["one", "two"]);
        let one = id_of(&state, "one");
        let again = state.copy_again(one, now()).unwrap();
        assert_eq!(letters(again), "one");
        assert_eq!(texts(&state), ["one", "two"]);
        assert!(state.copy_again(999, now()).is_none());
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
        assert_eq!(texts(&state), ["three"], "a pin is kept");
        assert!(state.has_only_pins());
        assert!(!state.clear(), "however often");
        state.copy(text("five"), now());
        assert!(state.clear_pins(), "it has to be asked for");
        assert_eq!(texts(&state), ["five"]);
        assert!(!state.has_only_pins() && !state.clear_pins() && state.clear());
        assert!(state.clips().is_empty() && !state.has_only_pins());
        state.copy(text("private"), now());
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
        assert_eq!(image.dib(), Some(&bytes[..]));
        assert_eq!(image.size, (320, 200));
        let (size, pixels) = image.thumbnail().unwrap();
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
        assert!(read(&hd).unwrap().dib() == Some(&hd), "as it is");
        let screen_of_this_pc = screen(1920, 1200);
        assert!((LARGEST_IMAGE..LARGEST_COPY).contains(&screen_of_this_pc.len()));
        let kept = read(&screen_of_this_pc).unwrap();
        assert_eq!(kept.dib().unwrap().len(), 40 + 1920 * 1200 * 3);
        assert_eq!(kept.size, (1920, 1200));
        assert!(read(&screen(2560, 1440)).is_none());
    }

    #[test]
    fn pictures_and_texts_do_not_push_out_each_other() {
        let mut state = state(&["one", "two"]);
        for color in 0..8 {
            assert!(state.copy(image(color, 10), now()));
        }
        assert_eq!(state.clips().len(), 2 + MOST_IMAGES);
        for number in 0..40 {
            state.copy(text(number.to_string()), now());
        }
        let pictures = state.clips().iter().filter(|clip| clip.content.is_image());
        assert_eq!(pictures.count(), MOST_IMAGES);
        assert_eq!(state.clips().len(), MOST_CLIPS + MOST_IMAGES);
        // The same picture comes to the top, and is not there twice.
        assert!(state.copy(image(5, 10), now()));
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
            assert!(state.copy(image(color, 3000), now()));
            assert!(used(&state) <= MOST_IMAGE_BYTES);
        }
        assert_eq!(state.clips().len(), 4);
        // Pins that a file has take no room away.
        let pins: Vec<_> = state.clips().iter().map(|clip| clip.id).collect();
        for pin in &pins {
            assert!(state.toggle_pin(*pin));
            state.was_filed(*pin);
        }
        assert!(used(&state) < 200_000, "only thumbnails");
        for color in 5..9 {
            assert!(state.copy(image(color, 3000), now()));
        }
        assert_eq!(state.clips().len(), 8);
        // A picture that comes back needs its room again.
        let ClipKind::Image(whole) = image(0, 3000) else {
            panic!("a picture");
        };
        state.toggle_pin(pins[0]);
        state.fill_in(pins[0], whole);
        assert_eq!(state.clips().len(), 7);
        assert!(state.get(pins[0]).is_some());
        assert!(state.clear() && state.clear_pins() && used(&state) == 0);
    }

    /// Perhaps nothing can be written to the disk. That must not fill the memory.
    #[test]
    fn pinned_pictures_without_a_file_have_a_limit() {
        let mut state = ClipboardState::default();
        let mut pinned = 0;
        for color in 0..30 {
            state.copy(image(color, 3000), now());
            let id = state.clips()[0].id;
            pinned += usize::from(state.toggle_pin(id));
        }
        assert_eq!(pinned, 8);
        assert!(state.used(true, true).1 <= MOST_PINNED_IMAGE_BYTES);
        let mut state = ClipboardState::default();
        for color in 0..30 {
            state.copy(image(color, 10), now());
            let id = state.clips()[0].id;
            state.toggle_pin(id);
            state.was_filed(id);
        }
        assert_eq!(state.pins().count(), MOST_PINNED_IMAGES);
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
        state.copy(image(0x5353_5353, 3), now());
        let report = format!("{state:?}");
        assert!(
            !report.contains("secret") && !report.contains("83, 83"),
            "{report}"
        );
    }
}
