//! The texts that were copied last, so that an older one can be copied again.
//!
//! They are in memory and nowhere else. Nothing here writes them to a file or a log, and
//! their letters are overwritten as soon as they are forgotten. That is all that the dock
//! can do: what Windows needs to hand them over and to draw them belongs to Windows.

use std::fmt;
use std::time::{Duration, Instant};

use super::password::wipe;

/// The most texts that are kept.
pub const MOST_CLIPS: usize = 25;
/// The longest text that is kept, in bytes. Half of a longer one would be of no use.
pub const LONGEST_CLIP: usize = 256 * 1024;
/// The most bytes of all texts together. With everything around them, it is less than 2 MB.
pub const MOST_BYTES: usize = 1_900_000;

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

/// Stays the same for as long as the text is kept.
pub type ClipId = u32;

#[derive(Debug)]
pub struct Clip {
    pub id: ClipId,
    pub text: PrivateText,
    pub copied: Instant,
    /// The user wants to keep it until the dock ends.
    pub is_pinned: bool,
}

impl Clip {
    /// What the list shows of it: its first two lines with anything in them.
    pub fn lines(&self) -> Vec<PrivateText> {
        let lines = self.text.as_str().lines().map(clean);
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
    pub fn copy(&mut self, text: PrivateText, now: Instant) -> bool {
        if let Some(index) = self.clips.iter().position(|clip| clip.text == text) {
            self.raise(index, now);
            return true;
        }
        let is_empty = text.as_str().trim().is_empty();
        if is_empty || !self.make_room(text.as_str().len()) {
            return false;
        }
        self.next_id = self.next_id.wrapping_add(1);
        let clip = Clip {
            id: self.next_id,
            text: text.compact(),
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

    /// Forgets the oldest texts until there is room for one of this size. Returns `false`
    /// if the pins need too much of it, or if there will never be enough.
    fn make_room(&mut self, size: usize) -> bool {
        let bytes = |clips: &mut dyn Iterator<Item = &Clip>| -> usize {
            clips.map(|clip| clip.text.as_str().len()).sum()
        };
        let mut pins = self.clips.iter().filter(|clip| clip.is_pinned);
        let is_full = pins.clone().count() >= MOST_CLIPS || bytes(&mut pins) + size > MOST_BYTES;
        if is_full || size > LONGEST_CLIP {
            return false;
        }
        while self.clips.len() >= MOST_CLIPS || bytes(&mut self.clips.iter()) + size > MOST_BYTES {
            let Some(oldest) = self.clips.iter().rposition(|clip| !clip.is_pinned) else {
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

    fn text(text: impl Into<String>) -> PrivateText {
        PrivateText::new(text.into())
    }

    fn state(texts: &[&str]) -> ClipboardState {
        let mut state = ClipboardState::default();
        for copied in texts {
            assert!(state.copy(text(*copied), Instant::now()));
        }
        state
    }

    fn texts(state: &ClipboardState) -> Vec<&str> {
        state
            .clips()
            .iter()
            .map(|clip| clip.text.as_str())
            .collect()
    }

    fn id_of(state: &ClipboardState, wanted: &str) -> ClipId {
        let clip = state
            .clips()
            .iter()
            .find(|clip| clip.text.as_str() == wanted);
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
            let used: usize = state.clips().iter().map(|c| c.text.as_str().len()).sum();
            assert!(used <= MOST_BYTES);
        }
        assert!(texts(&state)[0].starts_with('j'), "the last one is there");
        assert!(state.clips().len() >= 7);
        // The memory that is really used counts, and not only the letters.
        let mut roomy = String::with_capacity(50 * 1024 * 1024);
        roomy.push_str("short");
        state.copy(PrivateText::new(roomy), Instant::now());
        assert!(state.clips()[0].text.0.capacity() < 100);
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
        assert_eq!(again.text.as_str(), "one");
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
        let state = state(&["my secret"]);
        assert!(!format!("{state:?}").contains("secret"));
    }
}
