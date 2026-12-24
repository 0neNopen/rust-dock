//! The page with the networks nearby.

use crate::core::control_state::{Radio, SystemStatus};
use crate::core::geometry::RectF;
use crate::platform::wifi_scan::{Activity, Nearby, Networks, Report};
use crate::ui::icons_vec::Symbol;
use crate::ui::painter::Painter;

use super::page::{row_button, row_parts, Note, Pointer, Row, Rows};
use super::Control;

const ROW: f32 = 44.0;

/// How it is with a network.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum State {
    Connected,
    Connecting,
    Failed,
    Saved,
    Open,
    /// Only the user knows its password.
    Locked,
}

impl State {
    fn of(network: &Nearby, activity: &Activity) -> Self {
        let is = |ssid| ssid == Some(network.ssid);
        match network {
            _ if is(activity.connecting) => Self::Connecting,
            network if network.is_connected => Self::Connected,
            _ if is(activity.failed) => Self::Failed,
            network if network.profile.is_some() => Self::Saved,
            network if !network.is_secured => Self::Open,
            _ => Self::Locked,
        }
    }

    fn detail(self) -> Option<&'static str> {
        match self {
            Self::Connected => Some("Connected"),
            Self::Connecting => Some("Connecting…"),
            Self::Failed => Some("Can’t connect"),
            Self::Saved => Some("Saved"),
            Self::Open => Some("Open"),
            Self::Locked => None,
        }
    }

    /// What the button of the row does. Windows asks for passwords in its settings.
    fn button(self) -> &'static str {
        match self {
            Self::Connected => "Disconnect",
            Self::Connecting => "Cancel",
            Self::Failed | Self::Saved | Self::Open => "Connect",
            Self::Locked => "Connect…",
        }
    }

    /// Whether the PC uses this network, or is about to. Only its button reacts to the
    /// pointer then. Otherwise, a click anywhere on the row connects.
    fn is_in_use(self) -> bool {
        matches!(self, Self::Connected | Self::Connecting)
    }
}

struct NetworkRow<'a> {
    network: &'a Nearby,
    state: State,
}

impl NetworkRow<'_> {
    fn control(&self) -> Control {
        if self.state.is_in_use() {
            Control::Disconnect
        } else {
            Control::Network(self.network.ssid)
        }
    }
}

impl Row for NetworkRow<'_> {
    fn height(&self, _: f32) -> f32 {
        ROW
    }

    fn parts(&self, row: &RectF, s: f32) -> Vec<(Control, RectF)> {
        let area = if self.state.is_in_use() {
            row_button(row, s)
        } else {
            *row
        };
        vec![(self.control(), area)]
    }

    fn draw(&self, painter: &mut Painter, row: &RectF, pointer: &Pointer) {
        const LOCK: f32 = 15.0;
        let (s, ink) = (painter.s, painter.ink);
        let (network, state) = (self.network, self.state);
        let on = pointer.on(self.control());
        let button = row_button(row, s);
        if let Some(is_pressed) = on.filter(|_| !state.is_in_use()) {
            painter.highlight_row(row, is_pressed);
        }
        let has_button = state.is_in_use() || on.is_some();
        // The lock makes way for the button, unless that is always there.
        let lock = if state.is_in_use() {
            button.x - 14.0 * s
        } else {
            row.right() - 18.0 * s
        };
        let shows_lock = network.is_secured && (state.is_in_use() || !has_button);
        let end = if has_button {
            row.right() - button.x
        } else {
            0.0
        };
        let end = end / s + if shows_lock { 30.0 } else { 8.0 };
        let parts = row_parts(row, end, s);
        let symbol = Symbol::Wifi(network.signal);
        painter.row_badge(symbol, &parts.badge, state == State::Connected);
        painter.row_text(&parts, &network.name, state.detail());
        if shows_lock {
            let square = painter.square(lock, row.center_y(), LOCK);
            painter.canvas.symbol(Symbol::Lock, &square, ink.quiet);
        }
        if has_button {
            let on = on.filter(|_| state.is_in_use());
            painter.capsule(&button, state.button(), on);
        }
    }
}

fn note(note: Note) -> Rows<'static> {
    vec![Box::new(note)]
}

pub(super) fn rows<'a>(status: &SystemStatus, report: &'a Report) -> Rows<'a> {
    if status.wifi == Radio::Off {
        return note(Note::new(Symbol::WifiOff, "Wi-Fi is off"));
    }
    let networks = match &report.networks {
        Networks::Found(networks) => networks,
        Networks::Unknown => {
            return note(Note::new(Symbol::Wifi(0), "Looking for networks…"));
        }
        Networks::NoAdapter => {
            return note(Note::new(Symbol::WifiOff, "No Wi-Fi adapter"));
        }
        Networks::Hidden => {
            return note(Note {
                detail: Some("Windows shows them only while location access is on."),
                button: Some(("Location settings", Control::LocationSettings)),
                ..Note::new(Symbol::Wifi(0), "Nearby networks are hidden")
            });
        }
    };
    if networks.is_empty() {
        let text = if report.activity.is_scanning {
            "Looking for networks…"
        } else {
            "No networks found"
        };
        return note(Note::new(Symbol::Wifi(0), text));
    }
    let row = |network: &'a Nearby| -> Box<dyn Row + 'a> {
        Box::new(NetworkRow {
            network,
            state: State::of(network, &report.activity),
        })
    };
    networks.iter().map(row).collect()
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::platform::wifi_scan::Ssid;

    pub(crate) fn ssid(name: &str) -> Ssid {
        Ssid::new(name.as_bytes()).unwrap()
    }

    /// A secured network that Windows does not know.
    pub(crate) fn network(name: &str) -> Nearby {
        Nearby {
            ssid: ssid(name),
            name: name.to_owned(),
            signal: 2,
            is_secured: true,
            is_connected: false,
            profile: None,
            quality: 50,
        }
    }

    pub(crate) fn saved(name: &str) -> Nearby {
        Nearby {
            profile: Some(name.to_owned()),
            ..network(name)
        }
    }

    pub(crate) fn found(networks: Vec<Nearby>) -> Report {
        Report {
            networks: Networks::Found(networks),
            ..Report::default()
        }
    }

    /// Small texts, and how wide they may be.
    pub(crate) const TEXTS: [(&str, f32); 6] = [
        ("Disconnect", 68.0),
        ("Cancel", 68.0),
        ("Connect", 68.0),
        ("Connect…", 68.0),
        ("Location settings", 110.0),
        (
            "Windows shows them only while location access is on.",
            316.0,
        ),
    ];

    fn status(wifi: Radio) -> SystemStatus {
        SystemStatus {
            wifi,
            ..SystemStatus::default()
        }
    }

    #[test]
    fn a_network_says_how_it_is() {
        let home = Nearby {
            is_connected: true,
            ..saved("Home")
        };
        let cafe = Nearby {
            is_secured: false,
            ..network("Cafe")
        };
        let idle = Activity::default();
        for (network, expected, detail, button) in [
            (&home, State::Connected, Some("Connected"), "Disconnect"),
            (&saved("Phone"), State::Saved, Some("Saved"), "Connect"),
            (&cafe, State::Open, Some("Open"), "Connect"),
            (&network("Far"), State::Locked, None, "Connect…"),
        ] {
            let state = State::of(network, &idle);
            assert_eq!(state, expected);
            assert_eq!((state.detail(), state.button()), (detail, button));
        }
        let busy = Activity {
            connecting: Some(ssid("Phone")),
            failed: Some(ssid("Cafe")),
            ..idle
        };
        assert_eq!(State::of(&home, &busy), State::Connected);
        assert_eq!(State::of(&saved("Phone"), &busy), State::Connecting);
        assert_eq!(State::of(&cafe, &busy), State::Failed);
    }

    /// The network that is in use must not go away with a careless click.
    #[test]
    fn only_the_button_leaves_the_network_in_use() {
        let row = RectF::new(6.0, 58.0, 336.0, 44.0);
        let part = |network: &Nearby, activity: &Activity| {
            let state = State::of(network, activity);
            let parts = NetworkRow { network, state }.parts(&row, 1.0);
            let [part] = parts.try_into().unwrap();
            part
        };
        let home = Nearby {
            is_connected: true,
            ..saved("Home")
        };
        let idle = Activity::default();
        let button = row_button(&row, 1.0);
        assert!(button.w < row.w / 3.0 && button.right() < row.right());
        assert_eq!(part(&home, &idle), (Control::Disconnect, button));
        let connecting = Activity {
            connecting: Some(ssid("Phone")),
            ..idle
        };
        let phone = saved("Phone");
        assert_eq!(part(&phone, &connecting), (Control::Disconnect, button));
        for network in [&phone, &network("Far")] {
            let expected = (Control::Network(network.ssid), row);
            assert_eq!(part(network, &idle), expected);
        }
    }

    #[test]
    fn an_empty_list_says_why() {
        let titles = |wifi, report: &Report| {
            let rows = rows(&status(wifi), report);
            assert_eq!(rows.len(), 1);
            let room = RectF::new(6.0, 58.0, 336.0, 148.0);
            assert_eq!(rows[0].height(room.h), room.h);
            let parts = rows[0].parts(&room, 1.0);
            parts.first().map(|(control, _)| *control)
        };
        let report = |networks| Report {
            networks,
            ..Report::default()
        };
        assert_eq!(titles(Radio::Off, &found(vec![network("Old")])), None);
        assert_eq!(titles(Radio::On, &Report::default()), None);
        assert_eq!(titles(Radio::On, &found(vec![])), None);
        assert_eq!(titles(Radio::Missing, &report(Networks::NoAdapter)), None);
        let hidden = titles(Radio::On, &report(Networks::Hidden));
        assert_eq!(hidden, Some(Control::LocationSettings));
    }

    #[test]
    fn every_network_has_a_row_in_the_same_order() {
        let report = found(vec![saved("Home"), network("Far"), network("Farther")]);
        let rows = rows(&status(Radio::On), &report);
        let row = RectF::new(0.0, 0.0, 336.0, 44.0);
        let controls: Vec<_> = rows.iter().map(|r| r.parts(&row, 1.0)[0].0).collect();
        let expected = ["Home", "Far", "Farther"].map(|name| Control::Network(ssid(name)));
        assert_eq!(controls, expected);
    }
}
