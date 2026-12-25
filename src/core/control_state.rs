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

impl Volume {
    /// Nobody can hear anything. The lower end of the slider is as quiet as the mute button.
    pub fn is_silent(self) -> bool {
        self.muted || self.level <= 0.0
    }
}

/// How much one notch of the wheel changes the volume, in percents.
const PERCENTS_PER_NOTCH: f32 = 2.0;

/// Turns the wheel of a mouse into steps of the volume. A touchpad sends small parts of a
/// notch, which add up.
#[derive(Debug, Default)]
pub struct VolumeWheel {
    /// Less than one percent, that had no effect yet.
    rest: f32,
}

impl VolumeWheel {
    /// Returns what has to be changed. Up is louder, and ends the silence of the mute
    /// button. Down is no reason to hear something again.
    pub fn turn(&mut self, volume: Volume, notches: f32) -> Option<Change> {
        if self.rest * notches < 0.0 {
            self.rest = 0.0; // The other way now.
        }
        self.rest += notches * PERCENTS_PER_NOTCH;
        let percents = self.rest.trunc();
        self.rest -= percents;
        if percents == 0.0 || (volume.muted && percents < 0.0) {
            return None;
        }
        let before = (volume.level * 100.0).round();
        let after = (before + percents).clamp(0.0, 100.0);
        (after != before || volume.muted).then_some(Change::Volume(after / 100.0))
    }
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
}

impl ControlState {
    pub fn status(&self) -> &SystemStatus {
        &self.shown
    }

    /// Shows a change that was sent with the given number. Returns whether something looks
    /// different now, like the function below.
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

    #[test]
    fn the_lower_end_of_the_slider_is_as_quiet_as_the_mute_button() {
        let is_silent = |level, muted| Volume { level, muted }.is_silent();
        assert!(is_silent(0.0, false) && is_silent(0.0, true) && is_silent(0.8, true));
        assert!(!is_silent(0.01, false) && !is_silent(1.0, false));
    }

    fn at(percent: f32, muted: bool) -> Volume {
        let level = percent / 100.0;
        Volume { level, muted }
    }

    #[test]
    fn a_notch_of_the_wheel_is_two_percent_of_the_volume() {
        let turn = |volume, notches| VolumeWheel::default().turn(volume, notches);
        let level = |percent: f32| Some(Change::Volume(percent / 100.0));
        assert_eq!(turn(at(40.0, false), 1.0), level(42.0));
        assert_eq!(turn(at(40.0, false), -1.0), level(38.0));
        assert_eq!(turn(at(36.02, false), 1.0), level(38.0), "whole percents");
        assert_eq!(turn(at(40.0, false), 3.0), level(46.0), "several at once");
        // The scale has two ends.
        assert_eq!(turn(at(99.0, false), 1.0), level(100.0));
        assert_eq!(turn(at(1.0, false), -5.0), level(0.0));
        assert_eq!(turn(at(100.0, false), 1.0), None);
        assert_eq!(turn(at(0.0, false), -1.0), None);
    }

    #[test]
    fn louder_ends_the_silence_and_quieter_keeps_it() {
        let turn = |volume, notches| VolumeWheel::default().turn(volume, notches);
        assert_eq!(turn(at(40.0, true), 1.0), Some(Change::Volume(0.42)));
        assert_eq!(turn(at(100.0, true), 1.0), Some(Change::Volume(1.0)));
        assert_eq!(turn(at(40.0, true), -1.0), None);
    }

    #[test]
    fn the_small_steps_of_a_touchpad_add_up() {
        let mut wheel = VolumeWheel::default();
        let mut volume = at(40.0, false);
        let mut turn = |notches| {
            let change = wheel.turn(volume, notches);
            if let Some(Change::Volume(level)) = change {
                volume.level = level;
            }
            (change.is_some(), (volume.level * 100.0).round())
        };
        for _ in 0..3 {
            assert_eq!(turn(0.125), (false, 40.0));
        }
        assert_eq!(turn(0.125), (true, 41.0));
        // Nothing is left over when the fingers turn back.
        assert_eq!(turn(0.375), (false, 41.0));
        assert_eq!(turn(-0.125), (false, 41.0));
        for _ in 0..2 {
            assert_eq!(turn(-0.125), (false, 41.0));
        }
        assert_eq!(turn(-0.125), (true, 40.0));
        assert_eq!(turn(0.0), (false, 40.0));
    }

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
    fn only_visible_differences_cause_a_redraw() {
        let mut state = state();
        assert!(!state.update(system(), Handled::default()));
        assert!(!state.request(1, Change::Volume(0.4)), "already there");
        assert!(state.request(2, Change::Volume(0.41)));
    }
}
