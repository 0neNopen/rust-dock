//! Alt+Tab: which windows it goes through, and which one is chosen.

use crate::core::events::{Key, WindowId};
use crate::core::geometry::RectF;
use crate::core::open_windows::{first_choice, keep_places, neighbor, OpenWindow};

/// What has to happen a moment after Alt+Tab.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Moment {
    Nothing,
    /// Alt was held for long enough to show the windows.
    Appear,
    /// Alt went up without any key message: Windows has asked about an administrator, or the
    /// PC was locked. Everything stays as it was.
    Cancel,
}

/// Between Alt+Tab and the moment when Alt goes up.
#[derive(Debug, Default)]
pub struct SwitcherState {
    /// The one that was used last comes first.
    windows: Vec<OpenWindow>,
    chosen: usize,
    is_due: bool,
    was_up: bool,
}

impl SwitcherState {
    /// `front` is the window with the focus. It begins with the one before that, or with
    /// the last one if somebody goes backwards. `None` if there is no window.
    pub fn new(
        windows: Vec<OpenWindow>,
        front: Option<WindowId>,
        is_backwards: bool,
    ) -> Option<Self> {
        let last = windows.len().checked_sub(1)?;
        let chosen = if is_backwards {
            last
        } else {
            first_choice(&windows, front)
        };
        Some(Self {
            windows,
            chosen,
            ..Self::default()
        })
    }

    /// Whether the windows can be seen. A short press goes to the window before without
    /// showing anything.
    pub fn is_due(&self) -> bool {
        self.is_due
    }

    /// For a timer that runs as long as this exists.
    pub fn look(&mut self, is_alt_held: bool) -> Moment {
        if !is_alt_held {
            // The message of the key may only be a moment later than this one.
            let is_over = std::mem::replace(&mut self.was_up, true);
            return if is_over {
                Moment::Cancel
            } else {
                Moment::Nothing
            };
        }
        self.was_up = false;
        if std::mem::replace(&mut self.is_due, true) {
            Moment::Nothing
        } else {
            Moment::Appear
        }
    }

    pub fn windows(&self) -> &[OpenWindow] {
        &self.windows
    }

    pub fn chosen(&self) -> usize {
        self.chosen
    }

    pub fn chosen_window(&self) -> Option<&OpenWindow> {
        self.windows.get(self.chosen)
    }

    /// To the next window, or to the one before. A key that is held stops at the end.
    pub fn step(&mut self, is_forward: bool, is_repeated: bool) {
        let count = self.windows.len();
        let (end, start) = if is_forward {
            (count.saturating_sub(1), 0)
        } else {
            (0, count.saturating_sub(1))
        };
        self.chosen = match (self.chosen == end, is_forward) {
            (true, _) if is_repeated => end,
            (true, _) => start,
            (false, true) => self.chosen + 1,
            (false, false) => self.chosen - 1,
        };
    }

    /// To the row above or below.
    pub fn step_row(&mut self, cards: &[RectF], key: Key) {
        self.chosen = neighbor(cards, self.chosen, key).min(self.windows.len().saturating_sub(1));
    }

    /// Returns whether that is another one.
    pub fn choose(&mut self, index: usize) -> bool {
        let is_new = index < self.windows.len() && index != self.chosen;
        if is_new {
            self.chosen = index;
        }
        is_new
    }

    /// The windows have changed. Whatever is chosen stays it. If that was closed, the next
    /// one takes its place. Returns whether there is any window left.
    pub fn refresh(&mut self, now: Vec<OpenWindow>) -> bool {
        let chosen = self.chosen_window().map(|window| window.id);
        self.windows = keep_places(&self.windows, now);
        let same = |window: &OpenWindow| Some(window.id) == chosen;
        let last = self.windows.len().saturating_sub(1);
        let index = self.windows.iter().position(same);
        self.chosen = index.unwrap_or(self.chosen.min(last));
        !self.windows.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::open_windows::tests::{ids, window};
    use crate::core::open_windows::{arrange, CardSize};

    fn windows(count: isize) -> Vec<OpenWindow> {
        (1..=count).map(|id| window(id, "App", "")).collect()
    }

    fn state(count: isize) -> SwitcherState {
        SwitcherState::new(windows(count), Some(1), false).unwrap()
    }

    fn chosen(state: &SwitcherState) -> WindowId {
        state.chosen_window().unwrap().id
    }

    #[test]
    fn a_short_press_goes_to_the_window_before() {
        assert_eq!(chosen(&state(4)), 2);
        assert_eq!(chosen(&state(1)), 1);
        // The desktop is in front, so all windows are behind it.
        let from_desktop = SwitcherState::new(windows(4), None, false).unwrap();
        assert_eq!(chosen(&from_desktop), 1);
        let backwards = SwitcherState::new(windows(4), Some(1), true).unwrap();
        assert_eq!(chosen(&backwards), 4);
        assert!(SwitcherState::new(Vec::new(), Some(1), false).is_none());
    }

    #[test]
    fn it_appears_only_if_alt_is_held_for_a_moment() {
        let mut state = state(3);
        assert!(!state.is_due());
        assert_eq!(state.look(true), Moment::Appear);
        assert!(state.is_due());
        assert_eq!(state.look(true), Moment::Nothing);
    }

    /// The PC was locked. The hook sees no key there.
    #[test]
    fn it_never_stays_behind_without_alt() {
        for is_shown in [false, true] {
            let mut state = state(3);
            if is_shown {
                state.look(true);
            }
            assert_eq!(state.look(false), Moment::Nothing, "the key may follow");
            assert_eq!(state.look(false), Moment::Cancel);
        }
        let mut state = state(3);
        state.look(false);
        assert_eq!(state.look(true), Moment::Appear);
        assert_eq!(state.look(false), Moment::Nothing);
    }

    #[test]
    fn it_goes_round_but_not_while_a_key_is_held() {
        let mut state = state(3);
        let mut seen = Vec::new();
        for _ in 0..4 {
            state.step(true, false);
            seen.push(chosen(&state));
        }
        assert_eq!(seen, [3, 1, 2, 3]);
        for _ in 0..5 {
            state.step(false, true);
        }
        assert_eq!(chosen(&state), 1);
        state.step(false, false);
        assert_eq!(chosen(&state), 3);
        for _ in 0..5 {
            state.step(true, true);
        }
        assert_eq!(chosen(&state), 3, "it does not race through all of them");
    }

    #[test]
    fn a_single_window_stays_chosen() {
        let mut state = state(1);
        state.step(true, false);
        state.step(false, true);
        state.step(false, false);
        assert_eq!(chosen(&state), 1);
        assert!(!state.choose(0) && !state.choose(7));
    }

    #[test]
    fn two_rows_have_an_above_and_a_below() {
        let size = CardSize {
            frame: (16.0, 36.0),
            gap: 6.0,
            picture: 150.0,
            narrowest: 150.0,
        };
        let cards = arrange(&[1.6; 8], (1700.0, 860.0), &size).cards;
        let mut state = state(8);
        state.step_row(&cards, Key::Down);
        assert_eq!(chosen(&state), 6);
        state.step_row(&cards, Key::Down);
        assert_eq!(chosen(&state), 6);
        state.step_row(&cards, Key::Up);
        assert_eq!(chosen(&state), 2);
        assert!(state.choose(4));
        assert_eq!(chosen(&state), 5);
    }

    #[test]
    fn the_next_one_takes_the_place_of_a_closed_window() {
        let mut state = state(4);
        state.step(true, false);
        assert_eq!(chosen(&state), 3);
        // Windows puts another one in front as soon as one is closed.
        let now = vec![
            window(2, "App", ""),
            window(1, "App", ""),
            window(4, "App", ""),
        ];
        assert!(state.refresh(now));
        assert_eq!(ids(state.windows()), [1, 2, 4]);
        assert_eq!(chosen(&state), 4);
        assert!(state.refresh(vec![window(1, "App", ""), window(2, "App", "")]));
        assert_eq!(chosen(&state), 2, "or the last one");
        // Another one has opened meanwhile.
        assert!(state.refresh(vec![
            window(9, "App", ""),
            window(1, "App", ""),
            window(2, "App", "saved"),
        ]));
        assert_eq!(ids(state.windows()), [1, 2, 9]);
        assert_eq!(state.chosen_window().unwrap().title, "saved");
        assert!(!state.refresh(Vec::new()));
        assert!(state.chosen_window().is_none());
        state.step(true, false);
        state.step(false, false);
        assert!(state.chosen_window().is_none());
    }
}
