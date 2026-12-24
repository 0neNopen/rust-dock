//! What Windows says about the power supply, and whether the display is on.
//!
//! Nobody has to ask again and again: Windows sends a message when any of this changes.

use windows::core::GUID;
use windows::Win32::Foundation::{HANDLE, HWND, LPARAM, WPARAM};
use windows::Win32::System::Power::{
    GetSystemPowerStatus, RegisterPowerSettingNotification, UnregisterPowerSettingNotification,
    HPOWERNOTIFY, POWERBROADCAST_SETTING, SYSTEM_POWER_STATUS,
};
use windows::Win32::System::SystemServices::{
    GUID_ACDC_POWER_SOURCE, GUID_BATTERY_PERCENTAGE_REMAINING, GUID_CONSOLE_DISPLAY_STATE,
    GUID_POWER_SAVING_STATUS,
};
use windows::Win32::UI::WindowsAndMessaging::{
    DEVICE_NOTIFY_WINDOW_HANDLE, PBT_POWERSETTINGCHANGE,
};

use crate::core::events::AppEvent;
use crate::core::power_state::{Battery, Power};

/// Whether Energy Saver is on, since Windows 11 24H2. Older versions only know
/// `GUID_POWER_SAVING_STATUS`.
const GUID_ENERGY_SAVER_STATUS: GUID = GUID::from_u128(0x550e8400_e29b_41d4_a716_446655440000);

/// What the dock wants to hear of.
const WATCHED: [&GUID; 5] = [
    &GUID_ACDC_POWER_SOURCE,
    &GUID_BATTERY_PERCENTAGE_REMAINING,
    &GUID_POWER_SAVING_STATUS,
    &GUID_ENERGY_SAVER_STATUS,
    &GUID_CONSOLE_DISPLAY_STATE,
];

fn power_from(status: &SYSTEM_POWER_STATUS) -> Power {
    const CHARGING: u8 = 8;
    const NO_BATTERY: u8 = 128;
    /// Also has the bits of all others.
    const UNKNOWN: u8 = 255;
    let is_known = status.BatteryFlag != UNKNOWN && status.BatteryLifePercent != UNKNOWN;
    let has_battery = is_known && status.BatteryFlag & NO_BATTERY == 0;
    let time = Some(status.BatteryLifeTime);
    Power {
        battery: has_battery.then(|| Battery {
            percent: status.BatteryLifePercent.min(100),
            plugged_in: status.ACLineStatus == 1,
            is_charging: status.BatteryFlag & CHARGING != 0,
            seconds_left: time.filter(|seconds| *seconds != u32::MAX),
        }),
        is_saving: status.SystemStatusFlag == 1,
    }
}

/// Windows keeps the answer ready, so this may run on any thread.
pub fn read() -> Power {
    let mut status = SYSTEM_POWER_STATUS::default();
    // SAFETY: valid out pointer.
    match unsafe { GetSystemPowerStatus(&mut status) } {
        Ok(()) => power_from(&status),
        Err(error) => {
            tracing::warn!(%error, "Windows says nothing about the power");
            Power::default()
        }
    }
}

/// Lets a window hear of everything with `WM_POWERBROADCAST`, for as long as it exists.
/// The window gets what is true now at once.
pub struct PowerWatch(Vec<HPOWERNOTIFY>);

impl PowerWatch {
    pub fn start(window: HWND) -> Self {
        let register = |setting| {
            let window = HANDLE(window.0);
            // SAFETY: the window is alive. The registration is taken back in `drop`.
            unsafe {
                RegisterPowerSettingNotification(window, setting, DEVICE_NOTIFY_WINDOW_HANDLE)
            }
            .map_err(|error| tracing::warn!(%error, ?setting, "no news about the power"))
            .ok()
        };
        Self(WATCHED.into_iter().filter_map(|s| register(s)).collect())
    }
}

impl Drop for PowerWatch {
    fn drop(&mut self) {
        for registration in self.0.drain(..) {
            // SAFETY: it was registered in `start`.
            unsafe {
                let _ = UnregisterPowerSettingNotification(registration);
            }
        }
    }
}

/// What `WM_POWERBROADCAST` means.
///
/// # Safety
/// The parameters come from Windows.
pub unsafe fn event_of(wparam: WPARAM, lparam: LPARAM) -> AppEvent {
    const OFF: u8 = 0; // 1 is on, and 2 is dimmed.
    let setting = (lparam.0 as *const POWERBROADCAST_SETTING)
        .as_ref()
        .filter(|_| wparam.0 as u32 == PBT_POWERSETTINGCHANGE);
    match setting {
        Some(setting) if setting.PowerSetting == GUID_CONSOLE_DISPLAY_STATE => {
            AppEvent::DisplayPower(setting.Data[0] != OFF)
        }
        _ => AppEvent::PowerChanged,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn news_about_the_power_are_understood() {
        let event = |kind: u32, setting: GUID, value: u8| {
            let setting = POWERBROADCAST_SETTING {
                PowerSetting: setting,
                DataLength: 4,
                Data: [value],
            };
            let lparam = LPARAM(&setting as *const _ as isize);
            // SAFETY: the setting lives for the call.
            unsafe { event_of(WPARAM(kind as usize), lparam) }
        };
        let changed = PBT_POWERSETTINGCHANGE;
        for (value, is_on) in [(0, false), (1, true), (2, true)] {
            let expected = AppEvent::DisplayPower(is_on);
            assert_eq!(event(changed, GUID_CONSOLE_DISPLAY_STATE, value), expected);
        }
        for setting in WATCHED {
            if *setting != GUID_CONSOLE_DISPLAY_STATE {
                assert_eq!(event(changed, *setting, 1), AppEvent::PowerChanged);
            }
        }
        // The charger was plugged in: there is no setting.
        // SAFETY: a null pointer is allowed.
        let plugged = unsafe { event_of(WPARAM(10), LPARAM(0)) };
        assert_eq!(plugged, AppEvent::PowerChanged);
    }

    #[test]
    fn a_battery_is_reported_only_when_there_is_one() {
        let read = |ac: u8, flag: u8, percent: u8, seconds: u32| {
            power_from(&SYSTEM_POWER_STATUS {
                ACLineStatus: ac,
                BatteryFlag: flag,
                BatteryLifePercent: percent,
                BatteryLifeTime: seconds,
                ..Default::default()
            })
            .battery
        };
        let battery = |percent, plugged_in, is_charging, seconds_left| {
            Some(Battery {
                percent,
                plugged_in,
                is_charging,
                seconds_left,
            })
        };
        const NEVER: u32 = u32::MAX;
        assert_eq!(read(0, 1, 87, 7200), battery(87, false, false, Some(7200)));
        assert_eq!(read(1, 8, 12, NEVER), battery(12, true, true, None));
        assert_eq!(read(1, 1, 100, NEVER), battery(100, true, false, None));
        let unknown_source = read(255, 0, 50, NEVER);
        assert_eq!(unknown_source, battery(50, false, false, None));
        assert_eq!(read(1, 128, 255, NEVER), None, "a desktop PC");
        assert_eq!(read(1, 128, 0, NEVER), None, "the same");
        assert_eq!(read(1, 255, 255, NEVER), None, "no information");
        assert_eq!(read(1, 1, 255, NEVER), None, "nothing about the charge");
        let too_full = read(0, 1, 104, NEVER);
        assert_eq!(too_full, battery(100, false, false, None));
    }

    #[test]
    fn a_pc_without_a_battery_can_save_energy() {
        for (flag, is_saving) in [(0, false), (1, true)] {
            let power = power_from(&SYSTEM_POWER_STATUS {
                ACLineStatus: 1,
                BatteryFlag: 128,
                BatteryLifePercent: 255,
                SystemStatusFlag: flag,
                ..Default::default()
            });
            assert_eq!(
                power,
                Power {
                    battery: None,
                    is_saving
                }
            );
        }
    }
}
