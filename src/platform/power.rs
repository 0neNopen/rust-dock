//! Whether Windows saves the battery, and whether the display is on. Whoever moves
//! something on the dock without being asked has to know both.

use windows::Win32::Foundation::{HANDLE, HWND, LPARAM, WPARAM};
use windows::Win32::System::Power::{
    GetSystemPowerStatus, RegisterPowerSettingNotification, UnregisterPowerSettingNotification,
    HPOWERNOTIFY, POWERBROADCAST_SETTING, SYSTEM_POWER_STATUS,
};
use windows::Win32::System::SystemServices::{
    GUID_CONSOLE_DISPLAY_STATE, GUID_POWER_SAVING_STATUS,
};
use windows::Win32::UI::WindowsAndMessaging::{
    DEVICE_NOTIFY_WINDOW_HANDLE, PBT_POWERSETTINGCHANGE,
};

use crate::core::events::AppEvent;

/// Whether the battery saver is on. Newer versions of Windows call it energy saver, and
/// have it on a PC without a battery as well.
pub fn saves_power() -> bool {
    let mut status = SYSTEM_POWER_STATUS::default();
    // SAFETY: valid out pointer.
    unsafe { GetSystemPowerStatus(&mut status) }.is_ok() && status.SystemStatusFlag == 1
}

/// Lets a window hear of both with `WM_POWERBROADCAST`, for as long as it exists. The
/// window gets what is true now at once.
pub struct PowerWatch(Vec<HPOWERNOTIFY>);

impl PowerWatch {
    pub fn start(window: HWND) -> Self {
        let register = |setting| {
            let window = HANDLE(window.0);
            // SAFETY: the window is alive. The registration is taken back in `drop`.
            unsafe {
                RegisterPowerSettingNotification(window, setting, DEVICE_NOTIFY_WINDOW_HANDLE)
            }
            .map_err(|error| tracing::warn!(%error, "no news about the power"))
            .ok()
        };
        let settings = [&GUID_POWER_SAVING_STATUS, &GUID_CONSOLE_DISPLAY_STATE];
        Self(settings.into_iter().filter_map(|s| register(s)).collect())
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
    use windows::core::GUID;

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
        let saving = event(changed, GUID_POWER_SAVING_STATUS, 1);
        assert_eq!(saving, AppEvent::PowerChanged);
        // The charger was plugged in: there is no setting.
        // SAFETY: a null pointer is allowed.
        let plugged = unsafe { event_of(WPARAM(10), LPARAM(0)) };
        assert_eq!(plugged, AppEvent::PowerChanged);
    }
}
