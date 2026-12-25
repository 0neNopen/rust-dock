//! Asks for the password of a network, in the row of that network.

use std::borrow::Cow;

use windows::Win32::UI::Input::KeyboardAndMouse::{VIRTUAL_KEY, VK_BACK, VK_ESCAPE, VK_RETURN};

use crate::core::animation::Spring1D;
use crate::core::events::KeyPress;
use crate::core::geometry::RectF;
use crate::core::password::{Password, Security};
use crate::platform::wifi_scan::{Nearby, Ssid};
use crate::ui::compositor::{Rim, TextStyle};
use crate::ui::icons_vec::Symbol;
use crate::ui::painter::Painter;

use super::page::{Pointer, BUTTON};
use super::{Control, INACTIVE};

const FIELD: f32 = 30.0;
const EYE: f32 = 34.0;
/// Beside each other, and between the lines.
const GAP: (f32, f32) = (8.0, 6.0);
/// How much higher a row is while it is open. Two others fit above it.
const ROOM: f32 = FIELD + BUTTON.1 + 2.0 * GAP.1;
/// What the row of a network says after its password did not work.
pub(super) const CHECK: &str = "Check the password";

/// Only one network is asked about at a time.
#[derive(Debug)]
pub struct Prompt {
    /// The network whose row is open, or closes again.
    network: Option<(Ssid, Security)>,
    /// What is typed. `None` while the row closes.
    password: Option<Password>,
    /// As letters, and not as dots.
    is_shown: bool,
    /// The user wanted to connect with something that cannot be a password.
    is_refused: bool,
    /// The list has scrolled to the whole row.
    is_placed: bool,
    /// A key is held down that went down here.
    holds_key: bool,
    /// How far the row is open, from 0 to 1.
    unfold: Spring1D,
}

impl Default for Prompt {
    fn default() -> Self {
        Self {
            network: None,
            password: None,
            is_shown: false,
            is_refused: false,
            is_placed: false,
            holds_key: false,
            unfold: Spring1D::new(0.0, 24.0, 0.004),
        }
    }
}

/// Where everything is in an open row, below its usual parts.
struct Parts {
    field: RectF,
    text: RectF,
    eye: RectF,
    cancel: RectF,
    join: RectF,
}

fn parts(row: &RectF, s: f32) -> Parts {
    let (left, right) = (row.x + GAP.0 * s, row.right() - GAP.0 * s);
    let field = RectF::new(left, row.bottom(), right - left, FIELD * s);
    let eye = RectF::new(right - EYE * s, field.y, EYE * s, field.h);
    let text = left + 13.0 * s;
    let button = |right: f32| {
        let (width, height) = (BUTTON.0 * s, BUTTON.1 * s);
        RectF::new(right - width, field.bottom() + GAP.1 * s, width, height)
    };
    let join = button(right);
    Parts {
        field,
        text: RectF::new(text, field.y, eye.x - text, field.h),
        eye,
        cancel: button(join.x - GAP.0 * s),
        join,
    }
}

impl Prompt {
    /// Asks for the password of this network, and forgets what was typed for another one.
    pub fn open(&mut self, network: &Nearby) {
        *self = Self {
            network: Some((network.ssid, network.security)),
            password: Some(Password::default()),
            ..Self::default()
        };
        self.unfold.set_target(1.0);
    }

    /// Forgets what was typed. The row closes.
    pub fn close(&mut self) {
        self.password = None;
        self.unfold.set_target(0.0);
    }

    /// Whether something can be typed.
    pub fn is_open(&self) -> bool {
        self.password.is_some()
    }

    /// Whether the keys still belong here. The end of a press belongs to its beginning:
    /// a key that is held down repeats itself, and would do something in the app behind.
    pub fn needs_keys(&self) -> bool {
        self.is_open() || self.holds_key
    }

    pub fn key_up(&mut self) {
        self.holds_key = false;
    }

    /// Whether the row of this network is higher than the others.
    pub fn is_in(&self, ssid: Ssid) -> bool {
        self.network.is_some_and(|(network, _)| network == ssid)
    }

    /// How much higher, in DIPs at the scale 1.
    pub fn height(&self) -> f32 {
        ROOM * self.unfold.value()
    }

    /// How much of it can be seen, from 0 to 1.
    pub fn opacity(&self) -> f32 {
        self.unfold.value()
    }

    /// Takes the password out if the network can have it, and says so if not.
    pub fn take(&mut self) -> Option<(Ssid, Password)> {
        self.is_refused = !self.fits();
        if self.is_refused {
            return None;
        }
        let (network, _) = self.network?;
        let password = self.password.take()?;
        self.close();
        Some((network, password))
    }

    /// Returns whether something looks different.
    pub fn typed(&mut self, c: char) -> bool {
        let password = self.password.as_mut();
        password.is_some_and(|password| password.push(c))
    }

    pub fn insert(&mut self, text: &str) -> bool {
        let password = self.password.as_mut();
        password.is_some_and(|password| password.insert(text))
    }

    /// Returns whether something looks different, and what the key stands for.
    pub fn key(&mut self, press: KeyPress) -> (bool, Option<Control>) {
        let Some(password) = self.password.as_mut().filter(|_| !press.alt && !press.win) else {
            return (false, None);
        };
        self.holds_key = true;
        match VIRTUAL_KEY(press.code) {
            VK_RETURN => (false, Some(Control::Join)),
            VK_ESCAPE => (false, Some(Control::CancelPassword)),
            // Where words end is a secret as well, so it deletes all of them.
            VK_BACK if press.ctrl => (password.clear(), None),
            VK_BACK => (password.pop(), None),
            _ => (false, None),
        }
    }

    pub fn turn_shown(&mut self) {
        self.is_shown = !self.is_shown;
    }

    pub fn is_moving(&self) -> bool {
        !self.unfold.is_settled()
    }

    pub fn tick(&mut self, dt: f32) {
        self.unfold.tick(dt);
        if !self.is_open() && !self.is_moving() {
            self.network = None;
        }
    }

    /// Whether the list has to scroll, so that the whole row can be seen. The user can
    /// scroll it away later.
    pub fn needs_place(&mut self) -> bool {
        let is_settled = !self.is_moving();
        let is_placed = std::mem::replace(&mut self.is_placed, is_settled);
        self.is_open() && !is_placed
    }

    /// Whether the network can have what was typed as its password.
    fn fits(&self) -> bool {
        let password = self.password.as_ref().zip(self.network);
        password.is_some_and(|(password, (_, security))| password.fits(security))
    }

    /// What the row says about the network. The last attempt may have failed.
    pub fn hint(&self, has_failed: bool) -> &'static str {
        if self.is_refused && !self.fits() {
            "8 to 63 characters"
        } else if has_failed {
            CHECK
        } else {
            "Enter the password"
        }
    }

    /// What the field shows.
    fn text(&self) -> Cow<'_, str> {
        match &self.password {
            Some(password) if self.is_shown => password.as_str().into(),
            Some(password) => "•".repeat(password.len()).into(),
            None => "".into(),
        }
    }

    /// `row` is the row as it is while it is closed.
    pub fn controls(&self, row: &RectF, s: f32) -> Vec<(Control, RectF)> {
        if !self.is_open() {
            return vec![];
        }
        let parts = parts(row, s);
        let mut controls = vec![
            (Control::ShowPassword, parts.eye),
            (Control::Password, parts.field),
            (Control::CancelPassword, parts.cancel),
        ];
        if self.fits() {
            controls.push((Control::Join, parts.join));
        }
        controls
    }

    /// The part of the row that comes to light while it opens.
    pub fn draw(&self, painter: &mut Painter, row: &RectF, pointer: &Pointer) {
        if !self.is_open() {
            return;
        }
        let (s, ink) = (painter.s, painter.ink);
        let parts = parts(row, s);
        let field = painter.canvas.on_pixels(&parts.field);
        // It always has the focus. The caret shows that, so its edge is only glass.
        painter.canvas.fill(&field, field.h / 2.0, ink.film);
        painter.canvas.rim(&field, field.h / 2.0, Rim::Control);
        painter.input(
            &self.text(),
            "Password",
            &parts.text,
            TextStyle::Input,
            Some(16.0),
        );
        let (x, y) = (parts.eye.center_x(), parts.eye.center_y());
        if let Some(is_pressed) = pointer.on(Control::ShowPassword) {
            painter.highlight_circle(x, y, 24.0, is_pressed);
        }
        let symbol = if self.is_shown {
            Symbol::EyeOff
        } else {
            Symbol::Eye
        };
        let square = painter.square(x, y, 17.0);
        painter.canvas.symbol(symbol, &square, ink.primary);
        let cancel = pointer.on(Control::CancelPassword);
        painter.capsule(&parts.cancel, "Cancel", cancel);
        let share = if self.fits() { 1.0 } else { INACTIVE };
        painter.canvas.faded(share, |canvas| {
            let join = pointer.on(Control::Join);
            Painter::new(canvas).capsule(&parts.join, "Connect", join);
        });
    }
}

#[cfg(test)]
mod tests {
    use super::super::wifi::tests::{network, ssid};
    use super::*;

    fn key(code: VIRTUAL_KEY) -> KeyPress {
        KeyPress {
            code: code.0,
            ..KeyPress::default()
        }
    }

    fn asking() -> Prompt {
        let mut prompt = Prompt::default();
        prompt.open(&network("Far"));
        prompt
    }

    fn settle(prompt: &mut Prompt) {
        for _ in 0..200 {
            prompt.tick(0.016);
        }
        assert!(!prompt.is_moving());
    }

    #[test]
    fn a_row_opens_and_closes_smoothly() {
        let mut prompt = asking();
        assert!(prompt.is_open() && prompt.is_in(ssid("Far")) && !prompt.is_in(ssid("Near")));
        assert_eq!(prompt.height(), 0.0);
        prompt.tick(0.016);
        assert!(prompt.is_moving() && (0.1..ROOM).contains(&prompt.height()));
        settle(&mut prompt);
        assert_eq!(prompt.height(), ROOM);
        prompt.close();
        assert!(
            !prompt.is_open() && prompt.is_in(ssid("Far")),
            "still closing"
        );
        settle(&mut prompt);
        assert_eq!(prompt.height(), 0.0);
        assert!(!prompt.is_in(ssid("Far")));
    }

    #[test]
    fn what_was_typed_for_one_network_is_not_sent_to_another() {
        let mut prompt = asking();
        prompt.insert("correct horse");
        prompt.turn_shown();
        prompt.open(&network("Near"));
        assert!(prompt.is_in(ssid("Near")) && !prompt.is_shown);
        assert_eq!(prompt.text(), "");
        prompt.insert("battery staple");
        prompt.close();
        assert!(prompt.take().is_none());
        assert_eq!(prompt.text(), "");
    }

    #[test]
    fn dots_stand_for_the_letters_until_the_user_wants_to_see_them() {
        let mut prompt = asking();
        assert!(prompt.typed('a') && prompt.insert("b c"));
        assert!(!prompt.typed('\u{8}') && !prompt.typed('\r'));
        assert_eq!(prompt.text(), "••••");
        prompt.turn_shown();
        assert_eq!(prompt.text(), "ab c");
        prompt.turn_shown();
        assert_eq!(prompt.text(), "••••");
    }

    #[test]
    fn enter_connects_and_escape_gives_up() {
        let mut prompt = asking();
        prompt.insert("horses");
        assert_eq!(prompt.key(key(VK_BACK)), (true, None));
        assert_eq!(prompt.text(), "•••••");
        assert_eq!(prompt.key(key(VK_RETURN)), (false, Some(Control::Join)));
        let escape = (false, Some(Control::CancelPassword));
        assert_eq!(prompt.key(key(VK_ESCAPE)), escape);
        let word = KeyPress {
            ctrl: true,
            ..key(VK_BACK)
        };
        assert_eq!(prompt.key(word), (true, None), "all of it");
        assert_eq!(prompt.text(), "");
        assert_eq!(prompt.key(key(VK_BACK)), (false, None));
        assert_eq!(prompt.key(key(VIRTUAL_KEY(0x41))), (false, None));
        // Alt+Enter and the like mean something else.
        let other = KeyPress {
            alt: true,
            ..key(VK_RETURN)
        };
        assert_eq!(prompt.key(other), (false, None));
    }

    #[test]
    fn the_app_behind_gets_nothing_of_a_key_that_is_held_down() {
        let mut prompt = Prompt::default();
        assert!(!prompt.needs_keys());
        prompt.open(&network("Far"));
        assert!(prompt.needs_keys());
        // With the pointer, it is over at once.
        prompt.close();
        assert!(!prompt.needs_keys());

        prompt.open(&network("Far"));
        prompt.insert("correct horse");
        prompt.key(key(VK_RETURN));
        assert!(prompt.take().is_some());
        for _ in 0..3 {
            assert!(prompt.needs_keys() && !prompt.is_open());
            assert_eq!(prompt.key(key(VK_RETURN)), (false, None), "it repeats");
        }
        prompt.key_up();
        assert!(!prompt.needs_keys());
    }

    #[test]
    fn only_a_password_that_can_be_right_is_taken() {
        let mut prompt = asking();
        assert_eq!(prompt.hint(false), "Enter the password");
        assert_eq!(prompt.hint(true), "Check the password");
        prompt.insert("horse");
        assert!(prompt.take().is_none() && prompt.is_open());
        for has_failed in [false, true] {
            assert_eq!(prompt.hint(has_failed), "8 to 63 characters");
        }
        prompt.insert(" battery");
        assert_eq!(prompt.hint(false), "Enter the password", "it fits now");
        let (network, password) = prompt.take().unwrap();
        assert_eq!((network, password.as_str()), (ssid("Far"), "horse battery"));
        assert!(!prompt.is_open() && prompt.take().is_none());
        assert_eq!(prompt.text(), "");
    }

    #[test]
    fn everything_is_inside_of_the_row() {
        for s in [0.85, 1.0, 1.5] {
            // 44 DIPs belong to the usual parts.
            let row = RectF::new(6.0, 58.0, 336.0 * s, 44.0 * s);
            let whole = RectF::new(row.x, row.y, row.w, row.h + ROOM * s);
            let Parts {
                field,
                text,
                eye,
                cancel,
                join,
            } = parts(&row, s);
            for part in [field, text, eye, cancel, join] {
                assert!(part.w > 20.0 * s && part.h > 20.0 * s, "{part:?}");
                assert!(part.y >= row.bottom() && part.bottom() < whole.bottom());
                assert!(part.x > whole.x && part.right() < whole.right());
            }
            assert!(text.x > field.x && text.right() <= eye.x);
            assert_eq!(eye.right(), field.right());
            assert!(cancel.right() < join.x && join.right() == field.right());
            assert!(field.bottom() < join.y && cancel.y == join.y);
        }
    }

    #[test]
    fn the_button_works_as_soon_as_the_password_can_be_right() {
        let row = RectF::new(6.0, 58.0, 336.0, 44.0);
        let mut prompt = asking();
        let known = |prompt: &Prompt| {
            let controls = prompt.controls(&row, 1.0).into_iter();
            controls.map(|(control, _)| control).collect::<Vec<_>>()
        };
        // The eye is a part of the field, so it comes first.
        let always = [
            Control::ShowPassword,
            Control::Password,
            Control::CancelPassword,
        ];
        assert_eq!(known(&prompt), always);
        prompt.insert("correct horse");
        assert_eq!(known(&prompt)[..3], always);
        assert_eq!(known(&prompt)[3..], [Control::Join]);
        prompt.close();
        assert_eq!(known(&prompt), []);
    }

    /// Once it was in view, the user can scroll it away.
    #[test]
    fn the_list_follows_the_row_only_while_it_opens() {
        let mut prompt = asking();
        assert!(prompt.needs_place());
        prompt.tick(0.016);
        assert!(prompt.needs_place());
        settle(&mut prompt);
        assert!(prompt.needs_place(), "the last bit of it");
        assert!(!prompt.needs_place());
        prompt.typed('a');
        assert!(!prompt.needs_place());
        prompt.open(&network("Near"));
        assert!(prompt.needs_place());
        prompt.close();
        assert!(!prompt.needs_place());
    }
}
