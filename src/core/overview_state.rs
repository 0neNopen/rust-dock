//! All open windows at once: what the filter leaves of them, and which one is chosen.

use crate::core::events::{Key, WindowId};
use crate::core::geometry::RectF;
use crate::core::open_windows::{first_choice, keep_places, neighbor, OpenWindow};
use crate::core::text_field;

/// More than fits into the field.
const MOST_LETTERS: usize = 80;

#[derive(Debug, Default)]
pub struct OverviewState {
    /// The one that was used last comes first.
    windows: Vec<OpenWindow>,
    /// The window with the focus before the overview opened.
    front: Option<WindowId>,
    query: String,
    /// What the filter leaves of `windows`.
    shown: Vec<OpenWindow>,
    chosen: usize,
}

impl OverviewState {
    pub fn new(windows: Vec<OpenWindow>, front: Option<WindowId>) -> Self {
        let mut state = Self {
            windows,
            front,
            ..Self::default()
        };
        state.filter();
        state
    }

    /// What was typed.
    pub fn query(&self) -> &str {
        &self.query
    }

    /// The windows that have a card.
    pub fn shown(&self) -> &[OpenWindow] {
        &self.shown
    }

    /// `None` if no window has a card.
    pub fn chosen(&self) -> Option<usize> {
        (self.chosen < self.shown.len()).then_some(self.chosen)
    }

    pub fn chosen_window(&self) -> Option<&OpenWindow> {
        self.shown.get(self.chosen)
    }

    /// Whether there is any window, whatever the filter says.
    pub fn has_windows(&self) -> bool {
        !self.windows.is_empty()
    }

    fn filter(&mut self) {
        let words = self.query.split_whitespace();
        let words: Vec<_> = words.map(str::to_lowercase).collect();
        let all = self.windows.iter();
        self.shown = all.filter(|w| w.has_all(&words)).cloned().collect();
        // Whoever looks for a window does not mean the one that is in front already.
        self.chosen = first_choice(&self.shown, self.front);
    }

    /// Typed or pasted. Returns whether anything has changed.
    pub fn insert(&mut self, text: &str) -> bool {
        let is_new = text_field::insert(&mut self.query, text, MOST_LETTERS);
        if is_new {
            self.filter();
        }
        is_new
    }

    /// Deletes the last letter, or the last word. Returns whether anything has changed.
    pub fn delete(&mut self, whole_word: bool) -> bool {
        let is_new = text_field::delete(&mut self.query, whole_word);
        if is_new {
            self.filter();
        }
        is_new
    }

    /// Goes where an arrow key or Tab leads. Returns whether that is another card.
    pub fn step(&mut self, cards: &[RectF], key: Key) -> bool {
        let Some(from) = self.chosen() else {
            return false;
        };
        let count = self.shown.len();
        let index = match key {
            // These go round.
            Key::Tab => (from + 1) % count,
            Key::BackTab => (from + count - 1) % count,
            key => neighbor(cards, from, key),
        };
        self.choose(index)
    }

    /// Returns whether that is another one.
    pub fn choose(&mut self, index: usize) -> bool {
        let is_new = index < self.shown.len() && index != self.chosen;
        if is_new {
            self.chosen = index;
        }
        is_new
    }

    /// The windows have changed. Whatever is chosen stays it. If that was closed, the next
    /// one takes its place.
    pub fn refresh(&mut self, now: Vec<OpenWindow>) {
        let (index, chosen) = (self.chosen, self.chosen_window().map(|w| w.id));
        self.windows = keep_places(&self.windows, now);
        self.filter();
        if let Some(id) = chosen {
            let same = self.shown.iter().position(|window| window.id == id);
            let last = self.shown.len().saturating_sub(1);
            self.chosen = same.unwrap_or(index.min(last));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::open_windows::tests::{ids, window};
    use crate::core::open_windows::{arrange, CardSize};

    fn windows() -> Vec<OpenWindow> {
        vec![
            window(1, "Code Editor", "main.rs"),
            window(2, "Browser", "Mail – Inbox"),
            window(3, "Browser", "Code review"),
            window(4, "Notes", ""),
        ]
    }

    fn state() -> OverviewState {
        OverviewState::new(windows(), Some(1))
    }

    fn chosen(state: &OverviewState) -> Option<WindowId> {
        state.chosen_window().map(|window| window.id)
    }

    #[test]
    fn typing_leaves_the_windows_that_are_meant() {
        let mut state = state();
        assert_eq!(ids(state.shown()), [1, 2, 3, 4]);
        assert_eq!(chosen(&state), Some(2), "the one before");
        for letter in ["c", "O", "d"] {
            assert!(state.insert(letter));
        }
        assert_eq!(state.query(), "cOd");
        assert_eq!(ids(state.shown()), [1, 3]);
        assert_eq!(chosen(&state), Some(3), "the first one is in front already");
        // Words are found in any order, in the title and in the name of the app.
        assert!(state.insert("e browser"));
        assert_eq!(ids(state.shown()), [3]);
        assert_eq!(chosen(&state), Some(3));
        assert!(state.insert("xyz"));
        assert!(state.shown().is_empty() && state.chosen().is_none());
        assert!(state.has_windows());
        assert!(!state.step(&[], Key::Right));
        assert!(state.delete(true));
        assert_eq!(state.query(), "cOde ");
        assert_eq!(ids(state.shown()), [1, 3]);
        while state.delete(false) {}
        assert_eq!(ids(state.shown()), [1, 2, 3, 4]);
        assert!(!state.delete(true) && !state.insert(" "));
    }

    #[test]
    fn a_window_in_front_can_be_found_if_it_is_the_only_one() {
        let mut state = state();
        state.insert("main.rs");
        assert_eq!(chosen(&state), Some(1));
    }

    #[test]
    fn the_keys_go_from_card_to_card() {
        let size = CardSize {
            frame: (16.0, 42.0),
            gap: 6.0,
            picture: 300.0,
            narrowest: 148.0,
        };
        let cards = arrange(&[1.6; 4], (1200.0, 900.0), &size).cards;
        let mut state = state();
        assert!(state.step(&cards, Key::Down));
        assert_eq!(chosen(&state), Some(4));
        assert!(!state.step(&cards, Key::Right), "nothing on its right");
        assert!(state.step(&cards, Key::Tab));
        assert_eq!(chosen(&state), Some(1), "Tab goes round");
        assert!(state.step(&cards, Key::BackTab));
        assert_eq!(chosen(&state), Some(4));
        assert!(state.step(&cards, Key::Up) && state.step(&cards, Key::Left));
        assert_eq!(chosen(&state), Some(1));
        assert!(state.choose(2) && !state.choose(2) && !state.choose(9));
        assert_eq!(chosen(&state), Some(3));
    }

    #[test]
    fn closing_a_window_keeps_the_filter_and_the_places() {
        let mut state = state();
        state.insert("browser");
        assert_eq!(ids(state.shown()), [2, 3]);
        assert_eq!(chosen(&state), Some(2));
        let now = vec![
            window(3, "Browser", "Code review"),
            window(9, "Browser", "New tab"),
            window(1, "Code Editor", "main.rs"),
        ];
        state.refresh(now);
        assert_eq!(ids(state.shown()), [3, 9]);
        assert_eq!(chosen(&state), Some(3), "it took the place");
        state.choose(1);
        state.refresh(vec![window(3, "Browser", ""), window(9, "Browser", "")]);
        assert_eq!(chosen(&state), Some(9));
        state.refresh(Vec::new());
        assert!(!state.has_windows() && state.chosen().is_none());
        state.refresh(windows());
        assert_eq!(chosen(&state), Some(2));
    }
}
