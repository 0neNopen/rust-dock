//! What the Sound page knows about the outputs and the apps, and what the user changes.

/// What an output is, for its symbol.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OutputKind {
    Speakers,
    Headphones,
    /// The speakers of a monitor or a TV.
    Display,
}

/// A device that can play the sound of this PC.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Output {
    /// The same for as long as the page is open.
    pub id: u32,
    pub name: String,
    /// The sound card or the headset that it belongs to.
    pub detail: String,
    pub kind: OutputKind,
    pub is_default: bool,
}

/// What the shell needs to find the icon of an app.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IconSource {
    /// The key of the app on the dock, which may have the icon already.
    pub key: String,
    pub path: String,
    pub aumid: Option<String>,
}

/// An app that plays something, or did so before.
#[derive(Debug, Clone, PartialEq)]
pub struct AppVolume {
    /// The same for as long as the page is open.
    pub id: u32,
    pub name: String,
    /// `None` for the sounds of Windows itself.
    pub icon: Option<IconSource>,
    /// From 0 to 1, as a part of the volume of the output.
    pub level: f32,
    pub is_muted: bool,
}

/// Something that the user asks for.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum MixerChange {
    Level(u32, f32),
    Muted(u32, bool),
    /// Everything is played there from now on.
    Output(u32),
}

impl MixerChange {
    /// Whether a later change makes this one pointless.
    pub fn is_replaced_by(&self, later: &Self) -> bool {
        match (self, later) {
            (Self::Level(app, _), Self::Level(other, _))
            | (Self::Muted(app, _), Self::Muted(other, _)) => app == other,
            (Self::Output(_), Self::Output(_)) => true,
            _ => false,
        }
    }

    /// How it is when it has happened. What does not exist stays as it is.
    pub fn apply_to(&self, sounds: &mut Sounds) {
        match *self {
            Self::Level(id, level) => {
                if let Some(app) = sounds.apps.iter_mut().find(|app| app.id == id) {
                    // A louder slider ends the silence.
                    (app.level, app.is_muted) = (level, false);
                }
            }
            Self::Muted(id, is_muted) => {
                if let Some(app) = sounds.apps.iter_mut().find(|app| app.id == id) {
                    app.is_muted = is_muted;
                }
            }
            Self::Output(id) => {
                let outputs = sounds.outputs.as_deref_mut().unwrap_or_default();
                if outputs.iter().any(|output| output.id == id) {
                    for output in outputs {
                        output.is_default = output.id == id;
                    }
                }
            }
        }
    }
}

/// Everything that the page lists.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Sounds {
    /// `None` until Windows has answered.
    pub outputs: Option<Vec<Output>>,
    pub apps: Vec<AppVolume>,
}

/// What the worker has found, and the last change that it has finished.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Report {
    pub sounds: Sounds,
    pub handled: u64,
    /// The last change of the output that Windows did not allow.
    pub refused: u64,
}

/// The state behind the page. Like in the `ControlState`, a change is visible at once
/// and stays so until the worker has finished it.
#[derive(Debug, Default)]
pub struct MixerState {
    known: Sounds,
    pending: Vec<(u64, MixerChange)>,
    shown: Sounds,
    last_number: u64,
    refused: u64,
    is_refused: bool,
}

impl MixerState {
    pub fn sounds(&self) -> &Sounds {
        &self.shown
    }

    pub fn app(&self, id: u32) -> Option<&AppVolume> {
        self.shown.apps.iter().find(|app| app.id == id)
    }

    /// Shows a change, and returns its number for the worker.
    pub fn request(&mut self, change: MixerChange) -> u64 {
        self.last_number += 1;
        self.pending.retain(|(_, old)| !old.is_replaced_by(&change));
        self.pending.push((self.last_number, change));
        self.refresh();
        self.last_number
    }

    /// Returns whether something looks different now.
    pub fn update(&mut self, report: Report) -> bool {
        self.known = report.sounds;
        self.is_refused |= report.refused > self.refused;
        self.refused = report.refused;
        self.pending.retain(|(number, _)| *number > report.handled);
        self.refresh()
    }

    /// Whether the user has to choose the output in the settings of Windows. That is
    /// said once for each time.
    pub fn take_refusal(&mut self) -> bool {
        std::mem::take(&mut self.is_refused)
    }

    fn refresh(&mut self) -> bool {
        let mut shown = self.known.clone();
        for (_, change) in &self.pending {
            change.apply_to(&mut shown);
        }
        let is_new = shown != self.shown;
        self.shown = shown;
        is_new
    }
}

/// Numbers for things that come and go, by their names. One that comes back gets the
/// number that it had.
#[derive(Debug, Default)]
pub struct Roster(Vec<String>);

impl Roster {
    pub fn number(&mut self, name: &str) -> u32 {
        let known = self.0.iter().position(|known| known == name);
        let index = known.unwrap_or_else(|| {
            self.0.push(name.to_owned());
            self.0.len() - 1
        });
        index as u32
    }

    pub fn is_known(&self, name: &str) -> bool {
        self.0.iter().any(|known| known == name)
    }

    pub fn name(&self, number: u32) -> Option<&str> {
        self.0.get(number as usize).map(String::as_str)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn output(id: u32, is_default: bool) -> Output {
        Output {
            id,
            name: "Speakers".into(),
            detail: format!("Device {id}"),
            kind: OutputKind::Speakers,
            is_default,
        }
    }

    fn app(id: u32, level: f32) -> AppVolume {
        AppVolume {
            id,
            name: format!("App {id}"),
            icon: None,
            level,
            is_muted: false,
        }
    }

    fn sounds() -> Sounds {
        Sounds {
            outputs: Some(vec![output(0, true), output(1, false)]),
            apps: vec![app(0, 0.4), app(1, 1.0)],
        }
    }

    fn report(handled: u64) -> Report {
        Report {
            sounds: sounds(),
            handled,
            refused: 0,
        }
    }

    fn state() -> MixerState {
        let mut state = MixerState::default();
        assert_eq!(state.sounds().outputs, None, "nobody has looked yet");
        assert!(state.update(report(0)));
        assert!(!state.update(report(0)), "nothing new");
        state
    }

    fn levels(state: &MixerState) -> Vec<f32> {
        state.sounds().apps.iter().map(|app| app.level).collect()
    }

    fn default_output(state: &MixerState) -> Vec<u32> {
        let outputs = state.sounds().outputs.iter().flatten();
        let used = outputs.filter(|output| output.is_default);
        used.map(|output| output.id).collect()
    }

    #[test]
    fn an_app_follows_its_slider_and_nothing_else_does() {
        let mut state = state();
        for step in 1..=9 {
            state.request(MixerChange::Level(1, step as f32 / 10.0));
        }
        assert_eq!(levels(&state), [0.4, 0.9]);
        // Windows still answers for the values on the way.
        for handled in 1..=8 {
            assert!(!state.update(report(handled)));
            assert_eq!(levels(&state), [0.4, 0.9], "after answer {handled}");
        }
        // Now it has the last one, and another program may change it.
        assert!(state.update(report(9)));
        assert_eq!(levels(&state), [0.4, 1.0]);
    }

    #[test]
    fn two_apps_can_be_changed_at_once() {
        let mut state = state();
        let first = state.request(MixerChange::Level(0, 0.1));
        let second = state.request(MixerChange::Muted(1, true));
        assert!(first < second);
        assert_eq!(levels(&state), [0.1, 1.0]);
        assert!(state.app(1).unwrap().is_muted && !state.app(0).unwrap().is_muted);
        state.update(report(first));
        assert_eq!(levels(&state), [0.4, 1.0]);
        assert!(state.app(1).unwrap().is_muted, "not finished yet");
    }

    #[test]
    fn a_louder_slider_ends_the_silence() {
        let mut state = state();
        state.request(MixerChange::Muted(0, true));
        assert_eq!(state.app(0).unwrap().level, 0.4, "kept for later");
        state.request(MixerChange::Level(0, 0.5));
        let app = state.app(0).unwrap();
        assert_eq!((app.level, app.is_muted), (0.5, false));
    }

    #[test]
    fn there_is_one_output_at_a_time() {
        let mut state = state();
        assert_eq!(default_output(&state), [0]);
        let number = state.request(MixerChange::Output(1));
        assert_eq!(default_output(&state), [1]);
        assert!(!state.take_refusal());
        // Windows refused, so the worker reports the old one.
        for times in 1..=2 {
            let refused = Report {
                refused: number + times,
                ..report(number + times)
            };
            state.update(refused.clone());
            assert_eq!(default_output(&state), [0]);
            assert!(state.take_refusal());
            state.update(refused);
            assert!(!state.take_refusal(), "that is known");
        }
    }

    #[test]
    fn what_has_gone_cannot_be_changed() {
        let mut state = state();
        for change in [
            MixerChange::Level(7, 0.5),
            MixerChange::Muted(7, true),
            MixerChange::Output(7),
        ] {
            state.request(change);
            assert_eq!(*state.sounds(), sounds(), "{change:?}");
        }
        assert_eq!(state.app(7), None);
    }

    #[test]
    fn only_the_same_wish_is_replaced() {
        let level = |app| MixerChange::Level(app, 0.5);
        let muted = |app| MixerChange::Muted(app, true);
        assert!(level(1).is_replaced_by(&MixerChange::Level(1, 0.9)));
        assert!(!level(1).is_replaced_by(&level(2)));
        assert!(!level(1).is_replaced_by(&muted(1)));
        assert!(muted(1).is_replaced_by(&MixerChange::Muted(1, false)));
        assert!(MixerChange::Output(1).is_replaced_by(&MixerChange::Output(2)));
        assert!(!MixerChange::Output(1).is_replaced_by(&level(1)));
    }

    #[test]
    fn a_number_belongs_to_one_name_for_good() {
        let mut roster = Roster::default();
        assert!(!roster.is_known("a"));
        assert_eq!(roster.number("a"), 0);
        assert_eq!(roster.number("b"), 1);
        assert!(roster.is_known("a"));
        assert_eq!(roster.number("a"), 0);
        assert_eq!(roster.name(1), Some("b"));
        assert_eq!(roster.name(2), None);
    }
}
