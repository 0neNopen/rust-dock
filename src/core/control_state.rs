//! What the Control Center knows about the system, and what the user changes.

use std::mem::discriminant;

/// Whether a radio can be used.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Radio {
    /// There is none, or Windows does not tell.
    #[default]
    Missing,
    Off,
    On,
}

/// The Wi-Fi that this PC is connected to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Network {
    pub name: String,
    /// From 0 to 3.
    pub signal: u8,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Volume {
    pub level: f32,
    pub muted: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub enum Brightness {
    /// Windows has not answered yet.
    #[default]
    Unknown,
    /// Most external monitors.
    Unsupported,
    Level(f32),
}

/// Everything that Windows reports. Levels are from 0 to 1.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct SystemStatus {
    pub wifi: Radio,
    pub network: Option<Network>,
    pub bluetooth: Radio,
    /// `None` without any audio device.
    pub volume: Option<Volume>,
    /// Whether the microphone is muted. `None` if there is none, or if nobody asked.
    pub microphone: Option<bool>,
    pub brightness: Brightness,
}

/// Something that the user asks for.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Change {
    Volume(f32),
    Muted(bool),
    Brightness(f32),
    Wifi(bool),
    Bluetooth(bool),
}

/// The parts of Windows that carry out changes. Some take milliseconds and some
/// take seconds, so they work side by side.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Subsystem {
    Audio,
    Brightness,
    Radios,
}

impl Change {
    pub fn subsystem(&self) -> Subsystem {
        match self {
            Self::Volume(_) | Self::Muted(_) => Subsystem::Audio,
            Self::Brightness(_) => Subsystem::Brightness,
            Self::Wifi(_) | Self::Bluetooth(_) => Subsystem::Radios,
        }
    }

    /// What does not exist stays as it is.
    fn apply_to(&self, status: &mut SystemStatus) {
        let switch = |radio: &mut Radio, on: bool| {
            if *radio != Radio::Missing {
                *radio = if on { Radio::On } else { Radio::Off };
            }
        };
        match *self {
            Self::Volume(level) => {
                if let Some(volume) = &mut status.volume {
                    *volume = Volume {
                        level,
                        muted: false,
                    };
                }
            }
            Self::Muted(muted) => {
                if let Some(volume) = &mut status.volume {
                    volume.muted = muted;
                }
            }
            Self::Brightness(level) => {
                if let Brightness::Level(old) = &mut status.brightness {
                    *old = level;
                }
            }
            Self::Wifi(on) => {
                switch(&mut status.wifi, on);
                if status.wifi != Radio::On {
                    status.network = None;
                }
            }
            Self::Bluetooth(on) => switch(&mut status.bluetooth, on),
        }
    }
}

/// The last change that each subsystem has finished, by its number.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Handled([u64; 3]);

impl Handled {
    #[must_use]
    pub fn with(mut self, subsystem: Subsystem, number: u64) -> Self {
        self.0[subsystem as usize] = number;
        self
    }

    fn includes(&self, subsystem: Subsystem, number: u64) -> bool {
        self.0[subsystem as usize] >= number
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Battery {
    pub percent: u8,
    pub plugged_in: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Health {
    Charging,
    Good,
    Low,
    Critical,
}

impl Battery {
    pub fn health(&self) -> Health {
        match self.percent {
            _ if self.plugged_in => Health::Charging,
            0..15 => Health::Critical,
            15..30 => Health::Low,
            _ => Health::Good,
        }
    }
}

/// The state behind the Control Center and its island on the dock.
///
/// A change is visible at once, long before Windows has carried it out. It stays
/// visible until its subsystem has finished it. Otherwise, a slider would jump
/// back to every value that it passed a moment ago.
#[derive(Debug, Default)]
pub struct ControlState {
    system: SystemStatus,
    /// Unfinished changes with their numbers, in order.
    pending: Vec<(u64, Change)>,
    shown: SystemStatus,
    battery: Option<Battery>,
}

impl ControlState {
    pub fn status(&self) -> &SystemStatus {
        &self.shown
    }

    pub fn battery(&self) -> Option<Battery> {
        self.battery
    }

    /// Returns whether something looks different now, like all functions below.
    pub fn set_battery(&mut self, battery: Option<Battery>) -> bool {
        std::mem::replace(&mut self.battery, battery) != battery
    }

    /// Shows a change that was sent with the given number.
    pub fn request(&mut self, number: u64, change: Change) -> bool {
        // It replaces an older one of its kind.
        self.pending
            .retain(|(_, old)| discriminant(old) != discriminant(&change));
        self.pending.push((number, change));
        self.refresh()
    }

    /// Takes the latest report from the workers.
    pub fn update(&mut self, system: SystemStatus, handled: Handled) -> bool {
        self.system = system;
        self.pending
            .retain(|(number, change)| !handled.includes(change.subsystem(), *number));
        self.refresh()
    }

    fn refresh(&mut self) -> bool {
        let mut shown = self.system.clone();
        for (_, change) in &self.pending {
            change.apply_to(&mut shown);
        }
        let is_new = shown != self.shown;
        self.shown = shown;
        is_new
    }
}

/// The value of a slider for a pointer at `x`, in whole percents.
pub fn slider_value(x: f32, left: f32, width: f32) -> f32 {
    let value = (x - left) / width;
    if value.is_nan() {
        return 0.0;
    }
    (value.clamp(0.0, 1.0) * 100.0).round() / 100.0
}

/// Converts the 0 to 5 bars of Windows for `Network::signal`. A connection
/// always has some signal.
pub fn signal_from_bars(bars: u8) -> u8 {
    (bars.min(5) * 3 + 2) / 5
}

#[cfg(test)]
mod tests {
    use super::*;

    fn system() -> SystemStatus {
        SystemStatus {
            wifi: Radio::On,
            network: Some(Network {
                name: "Home".into(),
                signal: 2,
            }),
            bluetooth: Radio::Off,
            volume: Some(Volume {
                level: 0.4,
                muted: false,
            }),
            brightness: Brightness::Level(0.8),
            ..SystemStatus::default()
        }
    }

    fn state() -> ControlState {
        let mut state = ControlState::default();
        assert!(state.update(system(), Handled::default()));
        state
    }

    fn volume(level: f32) -> Option<Volume> {
        Some(Volume {
            level,
            muted: false,
        })
    }

    #[test]
    fn a_slider_follows_the_pointer_in_whole_percents_and_stops_at_its_ends() {
        let value = |x: f32| slider_value(x, 100.0, 200.0);
        assert_eq!(value(100.0), 0.0);
        assert_eq!(value(300.0), 1.0);
        assert_eq!(value(200.0), 0.5);
        assert_eq!(value(163.0), 0.32);
        for x in [-5000.0, 0.0, 99.9, f32::NEG_INFINITY] {
            assert_eq!(value(x), 0.0);
        }
        for x in [300.1, 5000.0, f32::INFINITY] {
            assert_eq!(value(x), 1.0);
        }
        assert_eq!(value(f32::NAN), 0.0);
        // A track without any width, such as before the first layout.
        for width in [0.0, -3.0, f32::NAN] {
            assert!((0.0..=1.0).contains(&slider_value(120.0, 100.0, width)));
        }
        let mut last = 0.0;
        for step in 0..=400 {
            let next = value(100.0 + step as f32 / 2.0);
            assert!(next >= last, "never moves back");
            assert_eq!(next, (next * 100.0).round() / 100.0);
            last = next;
        }
    }

    #[test]
    fn a_change_shows_at_once_and_stays_until_it_was_handled() {
        let mut state = state();
        assert!(state.request(1, Change::Volume(0.7)));
        assert_eq!(state.status().volume, volume(0.7));
        // The old level still arrives, because the worker was not there yet.
        assert!(!state.update(system(), Handled::default()));
        assert_eq!(state.status().volume, volume(0.7));
        let done = SystemStatus {
            volume: volume(0.7),
            ..system()
        };
        assert!(!state.update(done, Handled::default().with(Subsystem::Audio, 1)));
        assert_eq!(state.status().volume, volume(0.7));
        // From now on, another program can move the slider.
        assert!(state.update(system(), Handled::default().with(Subsystem::Audio, 1)));
        assert_eq!(state.status().volume, volume(0.4));
    }

    #[test]
    fn a_drag_never_jumps_back_to_a_value_on_its_way() {
        let mut state = state();
        for id in 1..=9 {
            state.request(id, Change::Volume(id as f32 / 10.0));
        }
        for id in 1..=8 {
            let level = volume(id as f32 / 10.0);
            let late = SystemStatus {
                volume: level,
                ..system()
            };
            state.update(late, Handled::default().with(Subsystem::Audio, id));
            assert_eq!(state.status().volume, volume(0.9), "after answer {id}");
        }
    }

    #[test]
    fn a_change_that_failed_falls_back_to_the_truth() {
        let mut state = state();
        state.request(5, Change::Wifi(false));
        assert_eq!(state.status().wifi, Radio::Off);
        assert_eq!(state.status().network, None, "gone with its radio");
        // Windows refused, so the worker reports the radio as it is.
        assert!(state.update(system(), Handled::default().with(Subsystem::Radios, 5)));
        assert_eq!(*state.status(), system());
    }

    #[test]
    fn subsystems_answer_independently() {
        let mut state = state();
        state.request(1, Change::Bluetooth(true));
        state.request(2, Change::Brightness(0.3));
        state.request(3, Change::Volume(0.9));
        // The radio takes seconds. Nothing else may wait for it.
        let handled = Handled::default()
            .with(Subsystem::Audio, 3)
            .with(Subsystem::Brightness, 2);
        state.update(system(), handled);
        let status = state.status();
        assert_eq!(status.bluetooth, Radio::On);
        assert_eq!(status.brightness, Brightness::Level(0.8));
        assert_eq!(status.volume, volume(0.4));
    }

    #[test]
    fn a_louder_slider_ends_the_silence() {
        let mut state = state();
        state.request(1, Change::Muted(true));
        assert!(state.status().volume.unwrap().muted);
        assert_eq!(state.status().volume.unwrap().level, 0.4, "kept for later");
        state.request(2, Change::Volume(0.5));
        assert_eq!(state.status().volume, volume(0.5));
    }

    #[test]
    fn what_does_not_exist_cannot_be_changed() {
        let desktop = SystemStatus {
            brightness: Brightness::Unsupported,
            ..SystemStatus::default()
        };
        for system in [SystemStatus::default(), desktop] {
            let mut state = ControlState::default();
            state.update(system.clone(), Handled::default());
            for (number, change) in [
                Change::Volume(0.5),
                Change::Muted(true),
                Change::Brightness(0.5),
                Change::Wifi(true),
                Change::Bluetooth(true),
            ]
            .into_iter()
            .enumerate()
            {
                assert!(!state.request(number as u64 + 1, change), "{change:?}");
                assert_eq!(*state.status(), system);
            }
        }
    }

    #[test]
    fn signal_bars_become_the_strokes_of_the_symbol() {
        let strokes = [0, 1, 2, 3, 4, 5, 9].map(signal_from_bars);
        assert_eq!(strokes, [0, 1, 1, 2, 2, 3, 3]);
    }

    #[test]
    fn the_battery_warns_before_it_is_empty() {
        let battery = |percent, plugged_in| Battery {
            percent,
            plugged_in,
        };
        let health = |percent| battery(percent, false).health();
        assert_eq!(health(100), Health::Good);
        assert_eq!(health(30), Health::Good);
        assert_eq!(health(29), Health::Low);
        assert_eq!(health(15), Health::Low);
        assert_eq!(health(14), Health::Critical);
        for percent in [0, 14, 29, 100] {
            assert_eq!(battery(percent, true).health(), Health::Charging);
        }
    }

    #[test]
    fn only_visible_differences_cause_a_redraw() {
        let mut state = state();
        assert!(!state.update(system(), Handled::default()));
        assert!(!state.request(1, Change::Volume(0.4)), "already there");
        assert!(state.request(2, Change::Volume(0.41)));
        let battery = Battery {
            percent: 50,
            plugged_in: false,
        };
        assert!(state.set_battery(Some(battery)));
        assert!(!state.set_battery(Some(battery)));
        assert!(state.set_battery(None));
    }
}
