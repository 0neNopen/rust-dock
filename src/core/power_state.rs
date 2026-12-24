//! What the dock knows about the power supply, and what the user changes about it.

use super::energy_saver::Refusal;

/// The battery of a laptop.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Battery {
    pub percent: u8,
    pub plugged_in: bool,
    /// It fills up. One that is plugged in may also be full, or rest where its maker wants
    /// it to.
    pub is_charging: bool,
    /// How long it lasts, if Windows has an idea.
    pub seconds_left: Option<u32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Health {
    /// Plugged in, whether it is full or not.
    Charging,
    Good,
    Low,
    Critical,
}

impl Battery {
    pub fn health(&self) -> Health {
        match self.percent {
            _ if self.plugged_in => Health::Charging,
            0..=10 => Health::Critical,
            11..=20 => Health::Low,
            _ => Health::Good,
        }
    }

    /// What it does right now.
    pub fn activity(&self) -> &'static str {
        match self.plugged_in {
            false => "On battery",
            true if self.percent >= 100 => "Fully charged",
            true if self.is_charging => "Charging",
            true => "Plugged in",
        }
    }

    /// How long it lasts, in words.
    pub fn time_left(&self) -> Option<String> {
        let seconds = self.seconds_left.filter(|_| !self.plugged_in)?;
        let minutes = (seconds / 60).max(1);
        Some(match (minutes / 60, minutes % 60) {
            (0, minutes) => format!("{minutes} min left"),
            (hours, 0) => format!("{hours} h left"),
            (hours, minutes) => format!("{hours} h {minutes} min left"),
        })
    }
}

/// What Windows says about the power supply.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Power {
    /// `None` on a PC without one.
    pub battery: Option<Battery>,
    /// Energy Saver is on. A PC without a battery can have it as well.
    pub is_saving: bool,
}

impl Power {
    /// The battery in a few words, for the pointer on the dock.
    pub fn summary(&self) -> String {
        const SAVER: &str = "Energy Saver";
        let Some(battery) = &self.battery else {
            return SAVER.to_owned();
        };
        let mut words = vec![format!("{}%", battery.percent)];
        if battery.plugged_in {
            words.push(battery.activity().to_owned());
        }
        if self.is_saving {
            words.push(SAVER.to_owned());
        }
        if words.len() == 1 {
            let time = battery.time_left();
            words.push(time.unwrap_or_else(|| battery.activity().to_owned()));
        }
        words.join(" \u{b7} ")
    }
}

/// What Windows prefers: a battery that lasts, or an app that is ready sooner.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PowerMode {
    Efficiency,
    Balanced,
    Performance,
}

impl PowerMode {
    pub const ALL: [Self; 3] = [Self::Efficiency, Self::Balanced, Self::Performance];

    pub fn name(self) -> &'static str {
        match self {
            Self::Efficiency => "Efficiency",
            Self::Balanced => "Balanced",
            Self::Performance => "Performance",
        }
    }
}

/// Whether the PC has these modes, and which one is chosen.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Modes {
    /// Windows has not answered yet.
    #[default]
    Unknown,
    /// The PC or its power plan has none.
    Missing,
    Chosen(PowerMode),
}

/// How much memory the PC has, and how much of it is in use. In bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Memory {
    pub used: u64,
    pub total: u64,
    /// As Windows counts it.
    pub percent: u8,
}

impl Memory {
    /// Whether it is nearly full. Everything gets slow then.
    pub fn is_tight(&self) -> bool {
        self.percent >= 88
    }

    pub fn summary(&self) -> String {
        const GB: f64 = (1_u64 << 30) as f64;
        let (used, total) = (self.used as f64 / GB, self.total as f64 / GB);
        format!("{used:.1} / {total:.1} GB \u{b7} {}%", self.percent)
    }
}

/// What takes Windows a moment, so that a thread of its own asks for it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Vitals {
    /// All requests up to this number are finished, whatever has come of them.
    pub handled: u64,
    /// Why Energy Saver is not as it was asked for last.
    pub refusal: Option<Refusal>,
    /// The mode is not the one that was asked for last.
    pub mode_refused: bool,
    pub modes: Modes,
    /// `None` until somebody has looked.
    pub memory: Option<Memory>,
}

/// The state behind the battery on the dock and its page in the Control Center.
///
/// What the user asks for is visible at once. Windows needs a moment for it, and may refuse.
#[derive(Debug, Default)]
pub struct PowerState {
    power: Power,
    vitals: Vitals,
    /// Energy Saver as the user wants it, with the number of the request.
    saver: Option<(u64, bool)>,
    /// The same for the mode.
    mode: Option<(u64, PowerMode)>,
}

/// Everything that can be seen.
type Look = (Power, Modes, Option<Memory>, Option<Refusal>, bool);

impl PowerState {
    /// What Windows says, or what the user has just asked for.
    pub fn power(&self) -> Power {
        let is_saving = self.saver.map(|(_, on)| on);
        Power {
            is_saving: is_saving.unwrap_or(self.power.is_saving),
            ..self.power
        }
    }

    pub fn battery(&self) -> Option<Battery> {
        self.power.battery
    }

    pub fn is_saving(&self) -> bool {
        self.power().is_saving
    }

    /// The same for the mode.
    pub fn modes(&self) -> Modes {
        let wanted = self.mode.map(|(_, mode)| Modes::Chosen(mode));
        wanted.unwrap_or(self.vitals.modes)
    }

    pub fn memory(&self) -> Option<Memory> {
        self.vitals.memory
    }

    /// Why Energy Saver is not as the user wants it. Nothing of that is worth telling while
    /// Windows is still at work.
    pub fn refusal(&self) -> Option<Refusal> {
        self.vitals.refusal.filter(|_| self.saver.is_none())
    }

    pub fn is_mode_refused(&self) -> bool {
        self.vitals.mode_refused && self.mode.is_none()
    }

    /// Returns whether something looks different now, like the functions below.
    pub fn set_power(&mut self, power: Power) -> bool {
        self.change(|state| state.power = power)
    }

    /// The user wants Energy Saver on or off. That is the request with this number.
    pub fn request_saver(&mut self, number: u64, on: bool) -> bool {
        self.change(|state| state.saver = Some((number, on)))
    }

    pub fn request_mode(&mut self, number: u64, mode: PowerMode) -> bool {
        self.change(|state| state.mode = Some((number, mode)))
    }

    /// Takes what the thread has found. Windows was asked for its `power` after that.
    pub fn update(&mut self, vitals: Vitals, power: Power) -> bool {
        self.change(|state| {
            (state.vitals, state.power) = (vitals, power);
            state.saver = state.saver.filter(|(number, _)| *number > vitals.handled);
            state.mode = state.mode.filter(|(number, _)| *number > vitals.handled);
        })
    }

    /// The page was closed. What it showed is old when it opens again.
    pub fn forget_vitals(&mut self) {
        (self.vitals, self.mode, self.saver) = Default::default();
    }

    fn look(&self) -> Look {
        (
            self.power(),
            self.modes(),
            self.memory(),
            self.refusal(),
            self.is_mode_refused(),
        )
    }

    fn change(&mut self, change: impl FnOnce(&mut Self)) -> bool {
        let before = self.look();
        change(self);
        self.look() != before
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FULL: Battery = Battery {
        percent: 100,
        plugged_in: false,
        is_charging: false,
        seconds_left: None,
    };

    fn power(battery: Battery, is_saving: bool) -> Power {
        Power {
            battery: Some(battery),
            is_saving,
        }
    }

    #[test]
    fn the_battery_warns_before_it_is_empty() {
        let battery = |percent, plugged_in| Battery {
            percent,
            plugged_in,
            ..FULL
        };
        let health = |percent| battery(percent, false).health();
        for percent in [21, 30, 100] {
            assert_eq!(health(percent), Health::Good, "{percent}");
        }
        for percent in [11, 15, 20] {
            assert_eq!(health(percent), Health::Low, "{percent}");
        }
        for percent in [0, 1, 10] {
            assert_eq!(health(percent), Health::Critical, "{percent}");
        }
        for percent in [0, 10, 20, 100] {
            assert_eq!(battery(percent, true).health(), Health::Charging);
        }
    }

    #[test]
    fn the_name_of_the_battery_says_what_it_does() {
        let on_battery = |percent, seconds_left| Battery {
            percent,
            seconds_left,
            ..FULL
        };
        let plugged_in = |percent, is_charging| Battery {
            percent,
            is_charging,
            plugged_in: true,
            ..FULL
        };
        for (battery, is_saving, summary) in [
            (plugged_in(84, true), false, "84% · Charging"),
            (plugged_in(84, true), true, "84% · Charging · Energy Saver"),
            // Some firmware goes on charging a full one.
            (plugged_in(100, true), false, "100% · Fully charged"),
            (plugged_in(100, false), false, "100% · Fully charged"),
            // Its maker does not let it get full.
            (plugged_in(80, false), false, "80% · Plugged in"),
            (on_battery(18, None), true, "18% · Energy Saver"),
            (on_battery(18, Some(3600)), true, "18% · Energy Saver"),
            (on_battery(62, None), false, "62% · On battery"),
            (on_battery(62, Some(11_520)), false, "62% · 3 h 12 min left"),
        ] {
            assert_eq!(power(battery, is_saving).summary(), summary);
        }
    }

    #[test]
    fn the_time_is_told_as_people_say_it() {
        let left = |seconds_left| {
            let battery = Battery {
                seconds_left: Some(seconds_left),
                ..FULL
            };
            battery.time_left().unwrap()
        };
        assert_eq!(left(0), "1 min left", "not a moment longer");
        assert_eq!(left(59), "1 min left");
        assert_eq!(left(45 * 60 + 59), "45 min left");
        assert_eq!(left(3600), "1 h left");
        assert_eq!(left(7_259), "2 h left");
        assert_eq!(left(7_260), "2 h 1 min left");
        assert_eq!(left(26 * 3600 + 300), "26 h 5 min left");
        assert_eq!(FULL.time_left(), None, "Windows does not know");
        let plugged_in = Battery {
            plugged_in: true,
            seconds_left: Some(3600),
            ..FULL
        };
        assert_eq!(plugged_in.time_left(), None, "it does not get empty");
    }

    /// All requests up to this number are finished.
    fn handled(number: u64) -> Vitals {
        Vitals {
            handled: number,
            ..Vitals::default()
        }
    }

    #[test]
    fn energy_saver_shows_at_once_and_stays_until_windows_has_answered() {
        let (off, on) = (power(FULL, false), power(FULL, true));
        let mut state = PowerState::default();
        assert!(state.set_power(off));
        assert!(state.request_saver(1, true));
        assert_eq!(state.power(), on);
        // The charge changes meanwhile.
        let lower = Battery {
            percent: 99,
            ..FULL
        };
        assert!(state.set_power(power(lower, false)));
        assert_eq!(state.power(), power(lower, true));
        let same = state.update(handled(1), power(lower, true));
        assert!(!same, "as it was shown");
        // Somebody turns it off in the settings of Windows.
        assert!(state.set_power(power(lower, false)));
        assert!(!state.is_saving());
    }

    #[test]
    fn a_refusal_falls_back_to_the_truth_and_says_why() {
        let off = power(FULL, false);
        let mut state = PowerState::default();
        state.set_power(off);
        state.request_saver(4, true);
        let refused = Vitals {
            refusal: Some(Refusal::PluggedIn),
            ..handled(4)
        };
        assert!(state.update(refused, off));
        assert_eq!(state.power(), off);
        assert_eq!(state.refusal(), Some(Refusal::PluggedIn));
        // The next attempt begins without it.
        assert!(state.request_saver(5, true));
        assert_eq!(state.refusal(), None);
        state.update(handled(5), power(FULL, true));
        assert!(state.is_saving() && state.refusal().is_none());
    }

    /// On, and off again before Windows was ready.
    #[test]
    fn only_the_last_request_counts() {
        let (off, on) = (power(FULL, false), power(FULL, true));
        let mut state = PowerState::default();
        state.set_power(off);
        state.request_saver(1, true);
        state.request_saver(2, false);
        state.update(handled(1), on);
        assert!(!state.is_saving(), "the second one is still open");
        state.update(handled(2), off);
        assert_eq!(state.power(), off);
    }

    #[test]
    fn a_mode_is_chosen_like_energy_saver() {
        let chosen = |mode, number| Vitals {
            modes: Modes::Chosen(mode),
            ..handled(number)
        };
        let now = power(FULL, false);
        let mut state = PowerState::default();
        assert_eq!(state.modes(), Modes::Unknown);
        assert!(state.update(chosen(PowerMode::Balanced, 0), now));
        assert!(state.request_mode(1, PowerMode::Performance));
        assert_eq!(state.modes(), Modes::Chosen(PowerMode::Performance));
        assert!(state.request_mode(2, PowerMode::Efficiency));
        assert!(!state.update(chosen(PowerMode::Performance, 1), now));
        assert_eq!(state.modes(), Modes::Chosen(PowerMode::Efficiency));
        // Windows has not taken it.
        let refused = Vitals {
            mode_refused: true,
            ..chosen(PowerMode::Performance, 2)
        };
        assert!(state.update(refused, now));
        assert_eq!(state.modes(), Modes::Chosen(PowerMode::Performance));
        assert!(state.is_mode_refused());
        state.request_mode(3, PowerMode::Balanced);
        assert!(!state.is_mode_refused(), "a new attempt");
    }

    #[test]
    fn a_closed_page_leaves_only_the_battery() {
        let now = power(FULL, false);
        let mut state = PowerState::default();
        let vitals = Vitals {
            refusal: Some(Refusal::Windows),
            memory: Some(memory(8 << 30, 70)),
            modes: Modes::Missing,
            ..handled(1)
        };
        state.update(vitals, now);
        state.forget_vitals();
        assert_eq!(state.power(), now);
        assert_eq!((state.memory(), state.refusal()), (None, None));
        assert_eq!(state.modes(), Modes::Unknown);
    }

    fn memory(total: u64, percent: u8) -> Memory {
        Memory {
            used: total / 100 * u64::from(percent),
            total,
            percent,
        }
    }

    #[test]
    fn memory_is_told_in_gigabytes() {
        let laptop = 8_300_000_000;
        assert_eq!(memory(laptop, 70).summary(), "5.4 / 7.7 GB \u{b7} 70%");
        assert_eq!(memory(64 << 30, 9).summary(), "5.8 / 64.0 GB \u{b7} 9%");
        for (percent, is_tight) in [(0, false), (87, false), (88, true), (100, true)] {
            assert_eq!(memory(laptop, percent).is_tight(), is_tight);
        }
    }

    #[test]
    fn only_visible_differences_cause_a_redraw() {
        let mut state = PowerState::default();
        assert!(!state.set_power(Power::default()));
        assert!(state.set_power(power(FULL, false)));
        assert!(!state.set_power(power(FULL, false)));
        assert!(!state.request_saver(1, false), "it is off already");
        assert!(state.set_power(Power::default()));
    }
}
