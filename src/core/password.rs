//! The password of a network while it is typed.
//!
//! Its letters are in memory only once, and are overwritten as soon as Windows has
//! taken them. Nothing here shows them, not even an error report.

use std::fmt;
use std::sync::atomic::{compiler_fence, Ordering};

/// Every place counts: 64 hexadecimal digits are the key itself.
const LONGEST: usize = 64;

/// How a network is protected, from the weakest to the strictest.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Security {
    /// Not at all.
    Open,
    /// With a password that everybody shares: WPA2-Personal.
    Wpa2,
    /// The same with WPA3-Personal.
    Wpa3,
    /// With an account, or in a way that only the settings of Windows know.
    Other,
}

impl Security {
    /// Whether a password is all that it needs.
    pub fn takes_password(self) -> bool {
        matches!(self, Self::Wpa2 | Self::Wpa3)
    }
}

/// Overwrites memory, even if nobody reads it any more.
pub fn wipe<T: Copy + Default>(memory: &mut [T]) {
    for place in memory {
        // SAFETY: a reference can always be written to. Unlike an ordinary write, the
        // compiler may not leave this one out.
        unsafe { std::ptr::write_volatile(place, T::default()) };
    }
    compiler_fence(Ordering::SeqCst);
}

pub struct Password {
    /// They never move, so no copy of them stays behind.
    letters: Box<[u8; LONGEST]>,
    length: usize,
}

impl Default for Password {
    fn default() -> Self {
        Self {
            letters: Box::new([0; LONGEST]),
            length: 0,
        }
    }
}

impl Drop for Password {
    fn drop(&mut self) {
        self.clear();
    }
}

impl fmt::Debug for Password {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("Password")
    }
}

impl Password {
    /// Returns whether there is a new letter.
    pub fn push(&mut self, c: char) -> bool {
        let is_known = matches!(c, ' '..='~');
        let place = self.letters.get_mut(self.length).filter(|_| is_known);
        let Some(place) = place else {
            return false;
        };
        *place = c as u8;
        self.length += 1;
        true
    }

    /// Adds as much of a text as can be a password.
    pub fn insert(&mut self, text: &str) -> bool {
        let before = self.length;
        for c in text.chars() {
            self.push(c);
        }
        self.length > before
    }

    pub fn pop(&mut self) -> bool {
        self.shorten(self.length.saturating_sub(1))
    }

    pub fn clear(&mut self) -> bool {
        self.shorten(0)
    }

    /// Returns whether something has gone.
    fn shorten(&mut self, length: usize) -> bool {
        let rest = &mut self.letters[length..self.length];
        wipe(rest);
        let is_shorter = !rest.is_empty();
        self.length = length;
        is_shorter
    }

    pub fn len(&self) -> usize {
        self.length
    }

    pub fn is_empty(&self) -> bool {
        self.length == 0
    }

    pub fn as_str(&self) -> &str {
        // Always text, because every letter is ASCII.
        std::str::from_utf8(&self.letters[..self.length]).unwrap_or_default()
    }

    /// Whether these are 64 hexadecimal digits: the key itself, and not a phrase.
    pub fn is_key(&self) -> bool {
        self.length == LONGEST && self.letters.iter().all(u8::is_ascii_hexdigit)
    }

    /// Whether a network that is protected like this can have such a password.
    pub fn fits(&self, security: Security) -> bool {
        let is_phrase = (8..=63).contains(&self.length);
        match security {
            Security::Wpa2 => is_phrase || self.is_key(),
            Security::Wpa3 => is_phrase,
            Security::Open | Security::Other => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn password(text: &str) -> Password {
        let mut password = Password::default();
        password.insert(text);
        password
    }

    #[test]
    fn letters_come_and_go_at_the_end() {
        let mut typed = Password::default();
        assert!(typed.is_empty() && !typed.pop());
        assert!(typed.push('a') && typed.push(' ') && typed.push('~'));
        assert_eq!((typed.as_str(), typed.len()), ("a ~", 3));
        assert!(typed.pop());
        assert_eq!(typed.as_str(), "a ");
        assert!(typed.clear() && !typed.clear());
        assert!(typed.is_empty());
    }

    /// 802.11 knows only these characters. Line breaks come along when a password is
    /// copied from a file.
    #[test]
    fn only_what_can_be_in_a_password_is_taken() {
        let mut typed = Password::default();
        for c in ['\u{8}', '\r', '\u{7F}', 'é', '•', '\u{1F600}'] {
            assert!(!typed.push(c), "{c:?}");
        }
        assert!(typed.insert("to be\r\n or\tnot"));
        assert_eq!(typed.as_str(), "to be ornot");
        assert!(!typed.insert("\r\n"));
    }

    #[test]
    fn there_is_an_end() {
        let mut typed = password(&"x".repeat(80));
        assert_eq!(typed.len(), 64);
        assert!(!typed.push('y') && !typed.insert("y"));
        assert_eq!(typed.as_str(), "x".repeat(64));
    }

    /// Otherwise, a copy of the letters could stay behind in free memory.
    #[test]
    fn the_letters_never_move() {
        let mut typed = Password::default();
        let place = typed.letters.as_ptr();
        typed.insert(&"x".repeat(64));
        assert_eq!(typed.letters.as_ptr(), place);
        let moved = Box::new(typed);
        assert_eq!(moved.letters.as_ptr(), place);
    }

    #[test]
    fn what_was_deleted_is_overwritten() {
        let mut typed = password("correct horse");
        typed.pop();
        assert_eq!(typed.letters[12], 0);
        typed.clear();
        assert_eq!(*typed.letters, [0; LONGEST]);
        let mut units: Vec<u16> = "battery staple".encode_utf16().collect();
        wipe(&mut units);
        assert_eq!(units, [0; 14]);
    }

    #[test]
    fn it_is_not_in_any_log() {
        let shown = format!("{:?}", Some(password("correct horse")));
        assert_eq!(shown, "Some(Password)");
    }

    #[test]
    fn a_password_has_8_to_63_characters() {
        for security in [Security::Wpa2, Security::Wpa3] {
            assert!(security.takes_password());
            for (length, fits) in [(0, false), (7, false), (8, true), (63, true), (64, false)] {
                let typed = password(&"x".repeat(length));
                assert_eq!(typed.fits(security), fits, "{security:?} {length}");
            }
        }
        for security in [Security::Open, Security::Other] {
            assert!(!security.takes_password());
            assert!(!password("correct horse").fits(security));
        }
    }

    /// WPA2 also takes the key that others work out from the password.
    #[test]
    fn with_64_digits_it_is_the_key_itself() {
        let key = password(&"0123456789abcdefABCDEF0123456789".repeat(2));
        assert!(key.is_key() && key.fits(Security::Wpa2) && !key.fits(Security::Wpa3));
        let phrase = password(&"0123456789abcdef".repeat(3));
        assert!(!phrase.is_key() && phrase.fits(Security::Wpa2));
    }
}
