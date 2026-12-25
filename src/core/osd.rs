//! What was changed, but not in this dock: with the keys of the keyboard, by Windows or
//! by another app. The dock shows it for a moment, and also what the eyedropper has done.

use std::mem::discriminant;
use std::time::{Duration, Instant};

use super::control_state::{Brightness, Radio, SystemStatus, Volume};

/// How long something is shown.
pub const SHOWN_FOR: Duration = Duration::from_millis(1500);
/// A single word that says that something has worked.
const WORD_SHOWN_FOR: Duration = Duration::from_millis(1100);
/// After this time, Windows has finished what it changes together with the display.
const UNREST: Duration = Duration::from_secs(2);

/// How long a key that was pressed is still the most likely one.
const AGAIN: Duration = Duration::from_secs(10);

/// What is watched. Of several changes at once, the last one in this order is shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    Wifi,
    Bluetooth,
    Brightness,
    Microphone,
    Volume,
}

impl Source {
    const ALL: [Self; 5] = [
        Self::Wifi,
        Self::Bluetooth,
        Self::Brightness,
        Self::Microphone,
        Self::Volume,
    ];
}

/// How often each of them was changed. The workers only count: whoever looks late shows
/// what is true by then, and shows it once.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Changes([u32; 5]);

impl Changes {
    pub fn count(&mut self, source: Source) {
        let count = &mut self.0[source as usize];
        *count = count.wrapping_add(1);
    }

    fn of(&self, source: Source) -> u32 {
        self.0[source as usize]
    }
}

/// What there is to show.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Notice {
    Volume(Volume),
    Microphone {
        is_muted: bool,
    },
    Brightness(f32),
    Wifi(bool),
    Bluetooth(bool),
    /// Both of them, as in airplane mode.
    Radios(bool),
    /// The user has picked `0xRRGGBB`. It is not on the clipboard if another app was in the
    /// way.
    Color {
        rgb: u32,
        is_copied: bool,
    },
    /// What has become of something that the user wanted to copy or to keep.
    Clip(Outcome),
}

/// It is said in a few words.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    Copied,
    PictureCopied,
    /// Another app has the clipboard open.
    Busy,
    /// The file of a pinned picture cannot be read.
    Missing,
    /// There are as many pins as there can be.
    NoRoom,
}

impl Notice {
    pub fn shown_for(self) -> Duration {
        match self {
            Self::Clip(Outcome::Copied | Outcome::PictureCopied) => WORD_SHOWN_FOR,
            _ => SHOWN_FOR,
        }
    }

    /// `None` for something that this PC does not have.
    fn of(source: Source, status: &SystemStatus) -> Option<Self> {
        let is_on = |radio| (radio != Radio::Missing).then_some(radio == Radio::On);
        match (source, status.brightness) {
            (Source::Wifi, _) => is_on(status.wifi).map(Self::Wifi),
            (Source::Bluetooth, _) => is_on(status.bluetooth).map(Self::Bluetooth),
            (Source::Brightness, Brightness::Level(level)) => Some(Self::Brightness(level)),
            (Source::Brightness, _) => None,
            (Source::Microphone, _) => {
                let is_muted = status.microphone?;
                Some(Self::Microphone { is_muted })
            }
            (Source::Volume, _) => status.volume.map(Self::Volume),
        }
    }

    /// Whether one of its keys has no effect any more.
    fn is_at_an_end(self) -> bool {
        match self {
            Self::Volume(Volume { level, .. }) | Self::Brightness(level) => {
                !(0.005..0.995).contains(&level)
            }
            _ => false,
        }
    }

    /// The new state of a radio, or of both.
    fn radio(self) -> Option<bool> {
        match self {
            Self::Wifi(is_on) | Self::Bluetooth(is_on) | Self::Radios(is_on) => Some(is_on),
            _ => None,
        }
    }

    /// What to show after this, as long as this can still be seen. Airplane mode
    /// switches one radio shortly after the other.
    pub fn then(self, next: Self) -> Self {
        let is_another = discriminant(&self) != discriminant(&next);
        match next.radio() {
            Some(is_on) if is_another && self.radio() == next.radio() => Self::Radios(is_on),
            _ => next,
        }
    }
}

/// Decides what is worth showing.
#[derive(Debug, Default)]
pub struct Notices {
    seen: Changes,
    /// When something happened that changes more than itself.
    stirred: Option<Instant>,
    /// What was changed last, and when.
    last: Option<(Source, Instant)>,
}

impl Notices {
    /// The display went on, off or dark, or the charger was plugged in or out. Windows
    /// adapts the brightness to that, and may stop the radios.
    pub fn stir(&mut self, now: Instant) {
        self.stirred = Some(now);
    }

    /// Windows shows its own pop-up, but reports no change: a key was pressed once more
    /// at the end of its scale. Returns what to show instead.
    pub fn repeat(&mut self, status: &SystemStatus, now: Instant) -> Option<Notice> {
        let (source, then) = self.last?;
        let notice = Notice::of(source, status)?;
        let is_over = now.saturating_duration_since(then) >= AGAIN;
        if is_over || !notice.is_at_an_end() {
            return None;
        }
        self.last = Some((source, now));
        Some(notice)
    }

    /// Returns what was changed since the last time.
    pub fn take(
        &mut self,
        changes: Changes,
        status: &SystemStatus,
        now: Instant,
    ) -> Option<Notice> {
        let is_stirred = self
            .stirred
            .is_some_and(|then| now.saturating_duration_since(then) < UNREST);
        let seen = std::mem::replace(&mut self.seen, changes);
        let is_new = |source: &Source| {
            let is_asked_for = matches!(source, Source::Volume | Source::Microphone);
            changes.of(*source) != seen.of(*source) && (is_asked_for || !is_stirred)
        };
        let sources = Source::ALL.into_iter().filter(is_new);
        let mut last = None;
        let notice = sources
            .filter_map(|source| {
                let notice = Notice::of(source, status)?;
                last = Some((source, now));
                Some(notice)
            })
            .reduce(Notice::then);
        self.last = last.or(self.last);
        notice
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Source as On; // Short, for the lists below.

    fn status() -> SystemStatus {
        SystemStatus {
            wifi: Radio::On,
            bluetooth: Radio::Off,
            volume: Some(Volume {
                level: 0.4,
                muted: false,
            }),
            microphone: Some(true),
            brightness: Brightness::Level(0.7),
            ..SystemStatus::default()
        }
    }

    fn count(changes: &mut Changes, sources: &[Source]) -> Changes {
        sources.iter().for_each(|source| changes.count(*source));
        *changes
    }

    #[test]
    fn a_change_is_shown_once_with_the_value_of_now() {
        let (mut notices, mut changes) = (Notices::default(), Changes::default());
        let (mut status, now) = (status(), Instant::now());
        assert_eq!(notices.take(changes, &status, now), None, "nothing yet");
        for (source, notice) in [
            (On::Volume, Notice::Volume(status.volume.unwrap())),
            (On::Microphone, Notice::Microphone { is_muted: true }),
            (On::Brightness, Notice::Brightness(0.7)),
            (On::Wifi, Notice::Wifi(true)),
            (On::Bluetooth, Notice::Bluetooth(false)),
        ] {
            // A key that is held down changes it several times.
            let changes = count(&mut changes, &[source, source, source]);
            assert_eq!(notices.take(changes, &status, now), Some(notice));
            assert_eq!(notices.take(changes, &status, now), None, "only once");
        }
        status.brightness = Brightness::Level(0.1);
        let changes = count(&mut changes, &[On::Brightness]);
        let notice = notices.take(changes, &status, now);
        assert_eq!(notice, Some(Notice::Brightness(0.1)));
    }

    #[test]
    fn what_does_not_exist_is_not_shown() {
        let (mut notices, mut changes) = (Notices::default(), Changes::default());
        let all = [
            On::Wifi,
            On::Bluetooth,
            On::Brightness,
            On::Microphone,
            On::Volume,
        ];
        let changes = count(&mut changes, &all);
        let nothing = SystemStatus::default();
        assert_eq!(notices.take(changes, &nothing, Instant::now()), None);
        // Later, the same changes are no news.
        assert_eq!(notices.take(changes, &status(), Instant::now()), None);
    }

    #[test]
    fn of_several_changes_the_most_important_one_is_shown() {
        let (mut notices, mut changes) = (Notices::default(), Changes::default());
        let (status, now) = (status(), Instant::now());
        let volume = Some(Notice::Volume(status.volume.unwrap()));
        for others in [
            &[On::Wifi, On::Volume][..],
            &[On::Volume, On::Brightness],
            &[On::Volume],
        ] {
            let changes = count(&mut changes, others);
            assert_eq!(notices.take(changes, &status, now), volume);
        }
    }

    #[test]
    fn airplane_mode_is_one_notice() {
        let (mut notices, mut changes) = (Notices::default(), Changes::default());
        let mut status = status();
        for is_on in [false, true] {
            let radio = if is_on { Radio::On } else { Radio::Off };
            (status.wifi, status.bluetooth) = (radio, radio);
            let changes = count(&mut changes, &[On::Bluetooth, On::Wifi]);
            let notice = notices.take(changes, &status, Instant::now());
            assert_eq!(notice, Some(Notice::Radios(is_on)));
        }
        // One of them may take a little longer.
        let (wifi, bluetooth) = (Notice::Wifi(false), Notice::Bluetooth(false));
        let both = Notice::Radios(false);
        assert_eq!(wifi.then(bluetooth), both);
        assert_eq!(bluetooth.then(wifi), both);
        assert_eq!(both.then(wifi), both);
        assert_eq!(wifi.then(wifi), wifi);
        assert_eq!(wifi.then(Notice::Bluetooth(true)), Notice::Bluetooth(true));
        assert_eq!(both.then(Notice::Wifi(true)), Notice::Wifi(true));
        assert_eq!(both.then(Notice::Brightness(0.5)), Notice::Brightness(0.5));
        assert_eq!(Notice::Brightness(0.5).then(wifi), wifi);
    }

    #[test]
    fn a_key_at_the_end_of_its_scale_shows_the_end_again() {
        let mut notices = Notices::default();
        let mut changes = Changes::default();
        let (mut status, start) = (status(), Instant::now());
        let mut after = |notices: &mut Notices, source, status: &SystemStatus| {
            let changes = count(&mut changes, &[source]);
            notices.take(changes, status, start)
        };
        assert_eq!(notices.repeat(&status, start), None, "no key before");
        // Windows mutes the sound together with the last step.
        for (level, muted) in [(1.0, false), (0.0, true)] {
            status.volume = Some(Volume { level, muted });
            let notice = after(&mut notices, On::Volume, &status);
            assert!(notice.is_some());
            for _ in 0..3 {
                assert_eq!(notices.repeat(&status, start), notice);
            }
        }
        status.brightness = Brightness::Level(1.0);
        let notice = after(&mut notices, On::Brightness, &status);
        assert_eq!(notices.repeat(&status, start), notice, "the last key");

        // Anywhere else, a key has an effect. Then the pop-up is about something else,
        // such as another desktop.
        status.brightness = Brightness::Level(0.6);
        assert_eq!(notices.repeat(&status, start), None);
        after(&mut notices, On::Wifi, &status);
        assert_eq!(notices.repeat(&status, start), None);
        // The volume often rests at its end.
        status.volume = Some(Volume {
            level: 1.0,
            muted: false,
        });
        let notice = after(&mut notices, On::Volume, &status);
        let late = start + AGAIN;
        let soon = late - Duration::from_millis(1);
        assert_eq!(notices.repeat(&status, soon), notice);
        assert_eq!(notices.repeat(&status, late), notice, "it goes on");
        assert_eq!(notices.repeat(&status, late + AGAIN), None);
    }

    /// Windows dims the display before it turns it off, and has another brightness for
    /// the battery. Nobody has pressed a key for that.
    #[test]
    fn what_windows_changes_with_the_display_is_not_shown() {
        let (mut notices, mut changes) = (Notices::default(), Changes::default());
        let (status, start) = (status(), Instant::now());
        notices.stir(start);
        let soon = start + Duration::from_millis(300);
        for source in [On::Brightness, On::Wifi, On::Bluetooth] {
            let changes = count(&mut changes, &[source]);
            assert_eq!(notices.take(changes, &status, soon), None);
        }
        for source in [On::Volume, On::Microphone] {
            let changes = count(&mut changes, &[source]);
            assert!(notices.take(changes, &status, soon).is_some());
        }
        let later = start + UNREST;
        assert_eq!(notices.take(changes, &status, later), None, "it is over");
        let changes = count(&mut changes, &[On::Brightness]);
        assert!(notices.take(changes, &status, later).is_some());
    }
}
