//! The page with the paired Bluetooth devices.

use std::borrow::Cow;

use crate::core::control_state::{Radio, SystemStatus};
use crate::core::geometry::RectF;
use crate::platform::bluetooth_devices::{Activity, Device, DeviceKind, Devices, Report};
use crate::ui::icons_vec::Symbol;
use crate::ui::painter::Painter;

use super::page::{row_button, row_parts, Note, Pointer, Row, Rows};
use super::Control;

const ROW: f32 = 44.0;

/// How it is with a device.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum State {
    Connected,
    Connecting,
    Disconnecting,
    Failed,
    Paired,
}

impl State {
    fn of(device: &Device, activity: &Activity) -> Self {
        let is = |id| id == Some(device.id);
        match device.is_connected {
            true if is(activity.changing) => Self::Disconnecting,
            true => Self::Connected,
            false if is(activity.changing) => Self::Connecting,
            false if is(activity.failed) => Self::Failed,
            false => Self::Paired,
        }
    }

    fn detail(self, battery: Option<u8>) -> Cow<'static, str> {
        match (self, battery) {
            (Self::Connected, Some(percent)) => format!("Connected · Battery {percent}%").into(),
            (Self::Connected, None) => "Connected".into(),
            (Self::Connecting, _) => "Connecting…".into(),
            (Self::Disconnecting, _) => "Disconnecting…".into(),
            (Self::Failed, _) => "Can’t connect".into(),
            (Self::Paired, _) => "Paired".into(),
        }
    }
}

fn symbol_of(kind: DeviceKind) -> Symbol {
    match kind {
        DeviceKind::Headphones => Symbol::Headphones,
        DeviceKind::Speaker => Symbol::Speaker,
        DeviceKind::Mouse => Symbol::Mouse,
        DeviceKind::Keyboard => Symbol::Keyboard,
        DeviceKind::Gamepad => Symbol::Gamepad,
        DeviceKind::Phone => Symbol::Phone,
        DeviceKind::Computer => Symbol::Laptop,
        DeviceKind::Other => Symbol::Bluetooth,
    }
}

struct DeviceRow<'a> {
    device: &'a Device,
    state: State,
}

impl DeviceRow<'_> {
    /// What the button of the row does, and whether only the button does it. Otherwise,
    /// a click anywhere on the row is enough. Nothing can be done while it connects.
    fn button(&self) -> Option<(&'static str, bool)> {
        match self.state {
            State::Connecting | State::Disconnecting => None,
            // A mouse, for example, connects by itself when it is moved.
            _ if !self.device.can_connect => Some(("Settings…", false)),
            State::Connected => Some(("Disconnect", true)),
            State::Failed | State::Paired => Some(("Connect", false)),
        }
    }

    fn control(&self) -> Control {
        Control::Device(self.device.id)
    }
}

impl Row<Control> for DeviceRow<'_> {
    fn height(&self, _: f32) -> f32 {
        ROW
    }

    fn parts(&self, row: &RectF, s: f32) -> Vec<(Control, RectF)> {
        let area = self.button().map(
            |(_, is_alone)| {
                if is_alone {
                    row_button(row, s)
                } else {
                    *row
                }
            },
        );
        area.map(|area| (self.control(), area))
            .into_iter()
            .collect()
    }

    fn draw(&self, painter: &mut Painter, row: &RectF, pointer: &Pointer) {
        let s = painter.s;
        let (device, on) = (self.device, pointer.on(self.control()));
        let (label, is_alone) = self.button().unzip();
        let is_alone = is_alone.unwrap_or_default();
        if let Some(is_pressed) = on.filter(|_| !is_alone) {
            painter.highlight_row(row, is_pressed);
        }
        let label = label.filter(|_| is_alone || on.is_some());
        let button = row_button(row, s);
        let taken = label.map_or(0.0, |_| (row.right() - button.x) / s);
        let parts = row_parts(row, taken + 8.0, s);
        let symbol = symbol_of(device.kind);
        painter.row_badge(symbol, &parts.badge, device.is_connected);
        let detail = self.state.detail(device.battery);
        painter.row_text(&parts, &device.name, Some(&detail));
        if let Some(label) = label {
            painter.capsule(&button, label, on.filter(|_| is_alone));
        }
    }
}

pub(super) fn rows<'a>(status: &SystemStatus, report: &'a Report) -> Rows<'a> {
    let note = |symbol, title| Note::new(symbol, title);
    let note = match (status.bluetooth, &report.devices) {
        (Radio::Off, _) => note(Symbol::BluetoothOff, "Bluetooth is off"),
        (Radio::Missing, _) => note(Symbol::BluetoothOff, "No Bluetooth adapter"),
        (Radio::On, Devices::Unknown) => note(Symbol::Bluetooth, "Looking for devices…"),
        (Radio::On, Devices::Unavailable) => note(Symbol::Bluetooth, "Can’t list the devices"),
        (Radio::On, Devices::Found(devices)) if devices.is_empty() => Note {
            detail: Some("Add one in the settings of Windows."),
            button: Some(("Add device", Control::BluetoothSettings)),
            ..note(Symbol::Bluetooth, "No paired devices")
        },
        (Radio::On, Devices::Found(devices)) => {
            let row = |device: &'a Device| -> Box<dyn Row<Control> + 'a> {
                let state = State::of(device, &report.activity);
                Box::new(DeviceRow { device, state })
            };
            return devices.iter().map(row).collect();
        }
    };
    vec![Box::new(note)]
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    /// A headset that is not connected.
    pub(crate) fn headset(id: u32) -> Device {
        Device {
            id,
            name: format!("Headset {id}"),
            kind: DeviceKind::Headphones,
            is_connected: false,
            battery: None,
            can_connect: true,
        }
    }

    pub(crate) fn found(devices: Vec<Device>) -> Report {
        Report {
            devices: Devices::Found(devices),
            ..Report::default()
        }
    }

    fn mouse(id: u32) -> Device {
        Device {
            kind: DeviceKind::Mouse,
            can_connect: false,
            ..headset(id)
        }
    }

    fn connected(device: Device) -> Device {
        Device {
            is_connected: true,
            ..device
        }
    }

    /// Small texts, and how wide they may be.
    pub(crate) const TEXTS: [(&str, f32); 7] = [
        // Beside the button of the row.
        ("Connected · Battery 100%", 180.0),
        ("Disconnecting…", 180.0),
        ("Disconnect", 68.0),
        ("Connect", 68.0),
        ("Settings…", 68.0),
        ("Add device", 110.0),
        ("Add one in the settings of Windows.", 316.0),
    ];

    fn status(bluetooth: Radio) -> SystemStatus {
        SystemStatus {
            bluetooth,
            ..SystemStatus::default()
        }
    }

    #[test]
    fn a_device_says_how_it_is() {
        let idle = Activity::default();
        let changing = Activity {
            changing: Some(1),
            ..idle
        };
        let failed = Activity {
            failed: Some(1),
            ..idle
        };
        let on = connected(headset(1));
        for (device, activity, state, detail) in [
            (&on, &idle, State::Connected, "Connected"),
            (&headset(1), &idle, State::Paired, "Paired"),
            (&headset(1), &changing, State::Connecting, "Connecting…"),
            (&on, &changing, State::Disconnecting, "Disconnecting…"),
            (&headset(1), &failed, State::Failed, "Can’t connect"),
            (&headset(2), &changing, State::Paired, "Paired"),
            (&headset(2), &failed, State::Paired, "Paired"),
        ] {
            assert_eq!(State::of(device, activity), state);
            assert_eq!(state.detail(None), detail);
        }
    }

    #[test]
    fn the_battery_is_told_only_if_it_is_known() {
        let on = State::Connected;
        assert_eq!(on.detail(Some(80)), "Connected · Battery 80%");
        assert_eq!(on.detail(None), "Connected");
        // It is on its way out.
        assert_eq!(State::Disconnecting.detail(Some(80)), "Disconnecting…");
    }

    #[test]
    fn every_kind_has_its_symbol() {
        for (kind, symbol) in [
            (DeviceKind::Headphones, Symbol::Headphones),
            (DeviceKind::Speaker, Symbol::Speaker),
            (DeviceKind::Mouse, Symbol::Mouse),
            (DeviceKind::Keyboard, Symbol::Keyboard),
            (DeviceKind::Gamepad, Symbol::Gamepad),
            (DeviceKind::Phone, Symbol::Phone),
            (DeviceKind::Computer, Symbol::Laptop),
            (DeviceKind::Other, Symbol::Bluetooth),
        ] {
            assert_eq!(symbol_of(kind), symbol);
        }
    }

    /// What is in use must not go away with a careless click.
    #[test]
    fn one_click_connects_and_only_the_button_disconnects() {
        let row = RectF::new(6.0, 58.0, 336.0, 44.0);
        let button = row_button(&row, 1.0);
        let idle = Activity::default();
        let look = |device: &Device, activity: &Activity| {
            let state = State::of(device, activity);
            let row_of = DeviceRow { device, state };
            let label = row_of.button().map(|(label, _)| label);
            (row_of.parts(&row, 1.0), label)
        };
        let control = Control::Device(1);
        let (on, off) = (connected(headset(1)), headset(1));
        assert_eq!(
            look(&on, &idle),
            (vec![(control, button)], Some("Disconnect"))
        );
        assert_eq!(look(&off, &idle), (vec![(control, row)], Some("Connect")));
        let failed = Activity {
            failed: Some(1),
            ..idle
        };
        assert_eq!(look(&off, &failed), (vec![(control, row)], Some("Connect")));
        // Windows cannot be stopped in the middle.
        let changing = Activity {
            changing: Some(1),
            ..idle
        };
        assert_eq!(look(&on, &changing), (vec![], None));
        assert_eq!(look(&off, &changing), (vec![], None));
    }

    /// A mouse connects by itself when it is moved.
    #[test]
    fn what_windows_does_not_connect_leads_to_its_settings() {
        let row = RectF::new(6.0, 58.0, 336.0, 44.0);
        for device in [mouse(1), connected(mouse(1))] {
            let state = State::of(&device, &Activity::default());
            let row_of = DeviceRow {
                device: &device,
                state,
            };
            assert_eq!(row_of.button(), Some(("Settings…", false)));
            assert_eq!(row_of.parts(&row, 1.0), [(Control::Device(1), row)]);
        }
    }

    #[test]
    fn an_empty_list_says_why() {
        let button = |bluetooth, report: &Report| {
            let rows = rows(&status(bluetooth), report);
            assert_eq!(rows.len(), 1);
            let room = RectF::new(6.0, 58.0, 336.0, 148.0);
            assert_eq!(rows[0].height(room.h), room.h);
            let parts = rows[0].parts(&room, 1.0);
            parts.first().map(|(control, _)| *control)
        };
        let settings = Some(Control::BluetoothSettings);
        assert_eq!(button(Radio::On, &found(vec![])), settings);
        assert_eq!(button(Radio::On, &Report::default()), None);
        let unavailable = Report {
            devices: Devices::Unavailable,
            ..Report::default()
        };
        assert_eq!(button(Radio::On, &unavailable), None);
        // Nothing can connect without the radio.
        assert_eq!(button(Radio::Off, &found(vec![headset(1)])), None);
        assert_eq!(button(Radio::Missing, &found(vec![])), None);
    }

    #[test]
    fn every_device_has_a_row_in_the_same_order() {
        let report = found(vec![connected(mouse(3)), headset(1), headset(2)]);
        let rows = rows(&status(Radio::On), &report);
        let row = RectF::new(0.0, 0.0, 336.0, 44.0);
        let controls: Vec<_> = rows.iter().map(|r| r.parts(&row, 1.0)[0].0).collect();
        assert_eq!(controls, [3, 1, 2].map(Control::Device));
    }
}
