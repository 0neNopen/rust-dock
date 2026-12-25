//! Presses a few keys for the user, in the app that was in front before a popover was used.
//!
//! The dock closes its popover, and that app may have to get the focus back first. Keys
//! that come too early would be lost, and keys that go to another window could do harm. So
//! it waits for both, but not for long.

use std::time::{Duration, Instant};

use super::system_controls;
use super::win_tracker::foreground_window;
use crate::core::events::WindowId;

/// How often it looks, in milliseconds.
pub const LOOK_MS: u32 = 15;
/// What an app needs until it can use the focus.
const SETTLE: Duration = Duration::from_millis(30);
/// How long it waits for the app, and until no key is held any more.
const PATIENCE: Duration = Duration::from_millis(700);

/// What is pressed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Press {
    /// Ctrl+V.
    Paste,
    /// Opens the picker of Windows for emoji and GIFs.
    Picker,
}

/// Something that has to be pressed as soon as that is possible.
#[derive(Debug)]
pub struct HandOff {
    press: Press,
    /// The window that gets it.
    target: WindowId,
    asked: Instant,
    /// Since when the window is in front.
    in_front: Option<Instant>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Step {
    Wait,
    Press,
    GiveUp,
}

impl HandOff {
    pub fn new(press: Press, target: WindowId) -> Self {
        Self {
            press,
            target,
            asked: Instant::now(),
            in_front: None,
        }
    }

    /// `is_held` tells whether the user still holds a key that would change the meaning of
    /// these, or that would repeat itself in the app.
    fn step(&mut self, front: Option<WindowId>, is_held: bool, now: Instant) -> Step {
        let is_late = now.duration_since(self.asked) >= PATIENCE;
        if front != Some(self.target) {
            self.in_front = None;
            return if is_late { Step::GiveUp } else { Step::Wait };
        }
        let since = *self.in_front.get_or_insert(now);
        let is_ready = now.duration_since(since) >= SETTLE;
        if is_ready && (is_late || !is_held) {
            Step::Press
        } else {
            Step::Wait
        }
    }

    /// Goes on with it. Returns whether that is over, and otherwise wants to be called
    /// again after `LOOK_MS`.
    pub fn go_on(&mut self) -> bool {
        let held = system_controls::held_keys();
        match self.step(foreground_window(), !held.is_empty(), Instant::now()) {
            Step::Wait => return false,
            Step::Press => {
                if !system_controls::press_for_app(self.press, &held) {
                    tracing::warn!(press = ?self.press, "Windows took no input");
                }
            }
            // It is on the clipboard, so nothing is lost.
            Step::GiveUp => tracing::debug!("the app before the popover is not in front"),
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const APP: Option<WindowId> = Some(7);

    fn after(hand_off: &HandOff, ms: u64) -> Instant {
        hand_off.asked + Duration::from_millis(ms)
    }

    #[test]
    fn keys_are_pressed_as_soon_as_the_app_can_use_them() {
        let mut paste = HandOff::new(Press::Paste, 7);
        let mut step = |front, is_held, ms| {
            let now = after(&paste, ms);
            paste.step(front, is_held, now)
        };
        assert_eq!(step(Some(1), false, 0), Step::Wait, "the popover has it");
        assert_eq!(step(None, false, 15), Step::Wait, "nobody has it");
        assert_eq!(step(APP, false, 30), Step::Wait, "it was only activated");
        assert_eq!(step(APP, false, 45), Step::Wait);
        assert_eq!(step(APP, false, 60), Step::Press);
    }

    /// Enter is still down when it has chosen something. Its repetitions would end the
    /// line in the app, or even send a message.
    #[test]
    fn nothing_is_pressed_while_the_user_holds_a_key() {
        let mut paste = HandOff::new(Press::Paste, 7);
        for ms in (0..=600).step_by(15) {
            let now = after(&paste, ms);
            assert_eq!(paste.step(APP, true, now), Step::Wait);
        }
        let now = after(&paste, 615);
        assert_eq!(paste.step(APP, false, now), Step::Press);
        // A key that seems to be stuck does not stop it forever.
        let mut paste = HandOff::new(Press::Paste, 7);
        let now = after(&paste, 0);
        assert_eq!(paste.step(APP, true, now), Step::Wait);
        let now = after(&paste, 700);
        assert_eq!(paste.step(APP, true, now), Step::Press);
    }

    #[test]
    fn no_other_window_gets_the_keys() {
        let mut paste = HandOff::new(Press::Paste, 7);
        for ms in (0..700).step_by(15) {
            let now = after(&paste, ms);
            assert_eq!(paste.step(Some(8), false, now), Step::Wait);
        }
        let now = after(&paste, 700);
        assert_eq!(paste.step(Some(8), false, now), Step::GiveUp);
        // The user has only passed through it on the way elsewhere.
        let mut paste = HandOff::new(Press::Paste, 7);
        for (front, ms) in [(APP, 0), (Some(8), 15), (APP, 300), (APP, 315)] {
            let now = after(&paste, ms);
            assert_eq!(paste.step(front, false, now), Step::Wait, "{ms}");
        }
        let now = after(&paste, 330);
        assert_eq!(paste.step(APP, false, now), Step::Press);
    }
}
