//! Turns off the animation that Windows plays when a window is minimized or comes back,
//! while the dock plays one of its own. Otherwise people would see both.
//!
//! `iMinAnimate` is one switch for all programs. It is never written to the profile of the
//! user, and always put back: by the guard, by the panic hook, at the end of the session,
//! and by the watchdog if the dock was ended by force. See `watchdog`.

use std::io;
use std::rc::Rc;
use std::sync::atomic::{AtomicI32, Ordering};

use windows::core::{w, Result, BOOL};
use windows::Win32::System::Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_SZ};
use windows::Win32::UI::WindowsAndMessaging::{
    SystemParametersInfoW, ANIMATIONINFO, SPI_GETANIMATION, SPI_GETCLIENTAREAANIMATION,
    SPI_SETANIMATION, SYSTEM_PARAMETERS_INFO_ACTION, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS,
};

use super::from_wide;
use super::watchdog::{self, Duty, Watchdog};

/// What the user has, while this process keeps the animation off. 0 if there is nothing
/// to put back.
static BEFORE: AtomicI32 = AtomicI32::new(0);

fn call(action: SYSTEM_PARAMETERS_INFO_ACTION, value: i32) -> Result<i32> {
    let size = size_of::<ANIMATIONINFO>() as u32;
    let mut info = ANIMATIONINFO {
        cbSize: size,
        iMinAnimate: value,
    };
    // Nothing is written to the profile, and no other program is told.
    let flags = SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0);
    // SAFETY: both actions take this structure, with its size in two places.
    unsafe { SystemParametersInfoW(action, size, Some((&raw mut info).cast()), flags)? };
    Ok(info.iMinAnimate)
}

/// Whether Windows animates windows that are minimized, which is any value but 0.
pub fn animation() -> Result<i32> {
    call(SPI_GETANIMATION, 0)
}

pub fn set_animation(value: i32) -> Result<()> {
    call(SPI_SETANIMATION, value).map(|_| ())
}

/// For the watchdog. It has something to do only if the animation was on before.
pub(super) fn turn_on() {
    let _ = set_animation(1);
}

/// What the user has chosen in Windows, if that was ever written down.
fn chosen_in_windows() -> Option<bool> {
    let mut value = [0u16; 8];
    let mut size = size_of_val(&value) as u32;
    // SAFETY: the buffer has the given size in bytes.
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!("Control Panel\\Desktop\\WindowMetrics"),
            w!("MinAnimate"),
            RRF_RT_REG_SZ,
            None,
            Some(value.as_mut_ptr().cast()),
            Some(&mut size),
        )
    };
    let value = status.is_ok().then(|| from_wide(&value))?;
    value.trim().parse::<i32>().ok().map(|value| value != 0)
}

/// What to put back later. `known` is what that was until now, or 0, and `chosen` what the
/// profile of the user says.
fn value_to_put_back(now: i32, known: i32, chosen: Option<bool>) -> i32 {
    match (now, chosen) {
        // The user, or a program, has turned it on in the meantime.
        (1.., _) | (..=-1, _) => now,
        // It is off because the user wants that.
        (0, Some(false)) => 0,
        // It is off because of us.
        (0, _) if known != 0 => known,
        // A dock has left it like that, whose watchdog was ended as well.
        (0, Some(true)) => 1,
        (0, None) => 0,
    }
}

/// Whether the user wants to see animations at all.
pub fn has_animations() -> bool {
    let mut is_on = BOOL::from(true);
    let flags = SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0);
    // SAFETY: the action writes one `BOOL`. If it fails, the value stays as it is.
    unsafe {
        let is_on = Some((&raw mut is_on).cast());
        let _ = SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0, is_on, flags);
    }
    is_on.as_bool()
}

/// Puts the value of the user back if this process has changed it. Safe to call from a
/// panic hook or a window procedure, and more than once.
pub fn restore_animation() {
    let before = BEFORE.swap(0, Ordering::SeqCst);
    if before != 0 {
        let _ = set_animation(before);
    }
}

/// Turns the animation off, and tells the watchdog before that.
fn turn_off(watchdog: &Watchdog) -> io::Result<()> {
    let now = animation()?;
    let before = value_to_put_back(now, BEFORE.load(Ordering::SeqCst), chosen_in_windows());
    watchdog.set(Duty::Animation, before != 0);
    BEFORE.store(before, Ordering::SeqCst);
    if now != 0 {
        set_animation(0)?;
    }
    Ok(())
}

/// Keeps the animation of Windows off while the dock plays its own. Without a watchdog,
/// nothing is changed and Windows animates as usual.
#[derive(Default)]
pub struct AnimationGuard {
    /// Only while the settings ask for it, because a second process belongs to it.
    watchdog: Option<Rc<Watchdog>>,
    is_held: bool,
    /// Nobody tries it again with each window that comes to the front.
    has_failed: bool,
}

impl AnimationGuard {
    /// `is_wanted` is what the settings say. While the dock cannot play anything, such as
    /// below an app in full screen, Windows does.
    pub fn sync(&mut self, is_wanted: bool, can_play: bool) {
        if !is_wanted {
            *self = Self::default();
        } else if !can_play {
            self.release();
        } else if !self.is_held && !self.has_failed {
            self.hold();
        }
    }

    /// Whether the dock plays the animation, as far as is known.
    pub fn is_held(&self) -> bool {
        self.is_held
    }

    /// Whether the dock has to play the animation. Call it before that: somebody may have
    /// turned the one of Windows on again, or ended the watchdog.
    pub fn check(&mut self) -> bool {
        if self.is_held {
            self.hold();
        }
        self.is_held
    }

    fn hold(&mut self) {
        let held = self.try_hold();
        self.is_held = held.is_ok();
        if let Err(error) = held {
            tracing::error!(%error, "Windows goes on to animate minimized windows");
            restore_animation();
            self.has_failed = true;
        }
    }

    fn try_hold(&mut self) -> io::Result<()> {
        let running = self.watchdog.take();
        let watchdog = match running.filter(|watchdog| watchdog.is_running()) {
            Some(watchdog) => watchdog,
            None => {
                restore_animation(); // Nobody would do it after a crash now.
                watchdog::shared()?
            }
        };
        turn_off(&watchdog)?;
        self.watchdog = Some(watchdog);
        Ok(())
    }

    fn release(&mut self) {
        if std::mem::take(&mut self.is_held) {
            restore_animation();
            if let Some(watchdog) = &self.watchdog {
                watchdog.set(Duty::Animation, false);
            }
        }
    }
}

impl Drop for AnimationGuard {
    fn drop(&mut self) {
        self.release();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_value_of_the_user_is_put_back_and_no_other_one() {
        let on = Some(true);
        let off = Some(false);
        for chosen in [on, off, None] {
            assert_eq!(value_to_put_back(1, 0, chosen), 1);
            assert_eq!(
                value_to_put_back(1, 7, chosen),
                1,
                "it was changed meanwhile"
            );
            assert_eq!(value_to_put_back(-1, 0, chosen), -1);
        }
        // The guard looks again while it holds the animation.
        assert_eq!(value_to_put_back(0, 1, on), 1);
        assert_eq!(value_to_put_back(0, 1, None), 1);
        assert_eq!(
            value_to_put_back(0, 1, off),
            0,
            "turned off in Windows meanwhile"
        );
        // Nobody holds it.
        assert_eq!(value_to_put_back(0, 0, off), 0);
        assert_eq!(value_to_put_back(0, 0, None), 0);
        assert_eq!(value_to_put_back(0, 0, on), 1, "left behind by a crash");
    }

    #[test]
    fn a_guard_that_nobody_wants_changes_nothing() {
        let before = animation().unwrap();
        let mut guard = AnimationGuard::default();
        for can_play in [true, false] {
            guard.sync(false, can_play);
            assert!(!guard.check());
        }
        guard.sync(true, false);
        assert!(!guard.check());
        assert!(
            guard.watchdog.is_none(),
            "there is no second process for nothing"
        );
        drop(guard);
        assert_eq!(animation().unwrap(), before);
    }

    #[test]
    fn nothing_is_put_back_that_was_not_changed() {
        let before = animation().unwrap();
        restore_animation();
        restore_animation();
        assert_eq!(animation().unwrap(), before);
    }
}
