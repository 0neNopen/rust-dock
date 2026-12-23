//! Primary-monitor fullscreen detection and dodge overlap.
//!
//! Chromium keeps `WS_CAPTION` and `IsZoomed` during F11 and video fullscreen,
//! so monitor coverage is always checked before window styles.

use windows::Win32::Foundation::{HWND, POINT, RECT};
use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_EXTENDED_FRAME_BOUNDS};
use windows::Win32::Graphics::Gdi::{
    MonitorFromPoint, MonitorFromWindow, MONITOR_DEFAULTTONEAREST, MONITOR_DEFAULTTOPRIMARY,
};
use windows::Win32::System::Threading::GetCurrentProcessId;
use windows::Win32::UI::Shell::{SHQueryUserNotificationState, QUNS_RUNNING_D3D_FULL_SCREEN};
use windows::Win32::UI::WindowsAndMessaging::{
    GetForegroundWindow, GetWindowLongPtrW, GetWindowRect, IsIconic, IsWindowVisible, IsZoomed,
    GWL_STYLE, WS_CAPTION,
};

use super::window::{rect_px, MonitorInfo, TASKBAR_MIN_INSET};
use super::{
    file_name_lower, open_process_for_query, process_image_path, window_class, window_process_id,
    NUSA_EXE,
};
use crate::core::geometry::RectPx;

/// Geometry and style of the foreground window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WindowFacts {
    /// `GetWindowRect`, which includes the invisible sizing borders.
    pub window: RectPx,
    /// `DWMWA_EXTENDED_FRAME_BOUNDS`, the visible frame.
    pub frame: RectPx,
    pub zoomed: bool,
    pub captioned: bool,
    pub monitor: RectPx,
    pub work: RectPx,
    /// `SHQueryUserNotificationState` reports exclusive Direct3D fullscreen.
    pub d3d_fullscreen: bool,
}

/// What kind of window has the focus.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ForegroundKind {
    /// The desktop itself: nothing covers the dock.
    Desktop,
    /// Start, Alt+Tab, the taskbar, Nusa or our own windows. They come and go
    /// on top of the real foreground window, so the last verdict stays valid.
    Transient,
    App,
}

const DESKTOP_CLASSES: [&str; 2] = ["Progman", "WorkerW"];
const SHELL_CLASSES: [&str; 8] = [
    "Shell_TrayWnd",
    "Shell_SecondaryTrayWnd",
    "DV2ControlHost",
    // Windows 11 Alt+Tab, Task View, Start, Search and flyouts. Several of
    // them span the whole monitor while they are open.
    "XamlExplorerHostIslandWindow",
    "Windows.UI.Core.CoreWindow",
    "TopLevelWindowForOverflowXamlIsland",
    "MultitaskingViewFrame",
    "ForegroundStaging",
];

pub fn classify_foreground(class: &str, exe_name: &str, own_process: bool) -> ForegroundKind {
    if own_process || exe_name == NUSA_EXE || SHELL_CLASSES.contains(&class) {
        ForegroundKind::Transient
    } else if DESKTOP_CLASSES.contains(&class) {
        ForegroundKind::Desktop
    } else {
        ForegroundKind::App
    }
}

pub fn is_fullscreen(facts: &WindowFacts) -> bool {
    let WindowFacts {
        window,
        frame,
        monitor,
        work,
        ..
    } = facts;
    if !frame.covers(monitor) {
        return facts.d3d_fullscreen && !facts.captioned;
    }
    let taskbar_visible = monitor.width() - work.width() >= TASKBAR_MIN_INSET
        || monitor.height() - work.height() >= TASKBAR_MIN_INSET;
    if taskbar_visible {
        // A maximized window stops at the taskbar. This one covers it.
        return true;
    }
    // With an auto-hidden taskbar, maximized windows cover the monitor too, but
    // their sizing borders hang over its edges. Fullscreen windows sit flush.
    let overhangs = window.left < monitor.left && window.top < monitor.top;
    !(facts.zoomed && facts.captioned && overhangs)
}

/// Whether the foreground window reaches into the resting dock.
pub fn overlaps_dock(frame: &RectPx, dock: &RectPx) -> bool {
    frame.intersects(dock)
}

/// What the foreground window does to the dock.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Environment {
    pub fullscreen: bool,
    pub overlapped: bool,
}

/// Classifies the window that has the focus now. `None` while no window has it.
pub fn foreground_kind() -> Option<ForegroundKind> {
    // SAFETY: no preconditions.
    let foreground = unsafe { GetForegroundWindow() };
    (!foreground.is_invalid()).then(|| kind_of(foreground))
}

fn kind_of(window: HWND) -> ForegroundKind {
    let pid = window_process_id(window);
    let exe = open_process_for_query(pid)
        .and_then(|process| process_image_path(&process))
        .map(|path| file_name_lower(&path))
        .unwrap_or_default();
    // SAFETY: no preconditions.
    let own = pid == unsafe { GetCurrentProcessId() };
    classify_foreground(&window_class(window), &exe, own)
}

/// Inspects the foreground window. `None` means that the previous verdict still
/// holds. `dock` is the resting pill in screen pixels.
pub fn probe_foreground(monitor: &MonitorInfo, dock: &RectPx) -> Option<Environment> {
    // SAFETY: read-only window queries with valid out pointers. A window that
    // is destroyed meanwhile makes them fail, which is handled below.
    unsafe {
        let foreground = GetForegroundWindow();
        if foreground.is_invalid() {
            return None;
        }
        match kind_of(foreground) {
            ForegroundKind::Transient => return None,
            ForegroundKind::Desktop => return Some(Environment::default()),
            ForegroundKind::App => {}
        }
        let primary = MonitorFromPoint(POINT::default(), MONITOR_DEFAULTTOPRIMARY);
        if IsIconic(foreground).as_bool()
            || !IsWindowVisible(foreground).as_bool()
            || MonitorFromWindow(foreground, MONITOR_DEFAULTTONEAREST) != primary
        {
            return Some(Environment::default());
        }

        let mut window = RECT::default();
        GetWindowRect(foreground, &mut window).ok()?;
        let mut frame = RECT::default();
        let queried = DwmGetWindowAttribute(
            foreground,
            DWMWA_EXTENDED_FRAME_BOUNDS,
            (&raw mut frame).cast(),
            size_of::<RECT>() as u32,
        );
        let window = rect_px(&window);
        let frame = queried.map_or(window, |()| rect_px(&frame));
        let style = GetWindowLongPtrW(foreground, GWL_STYLE) as u32;
        let facts = WindowFacts {
            window,
            frame,
            zoomed: IsZoomed(foreground).as_bool(),
            captioned: style & WS_CAPTION.0 == WS_CAPTION.0,
            monitor: monitor.bounds,
            work: monitor.work,
            d3d_fullscreen: SHQueryUserNotificationState()
                .is_ok_and(|state| state == QUNS_RUNNING_D3D_FULL_SCREEN),
        };
        Some(Environment {
            fullscreen: is_fullscreen(&facts),
            overlapped: overlaps_dock(&frame, dock),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MONITOR: RectPx = RectPx::new(0, 0, 1920, 1200);
    const WORK_TASKBAR: RectPx = RectPx::new(0, 0, 1920, 1152);
    const DOCK: RectPx = RectPx::new(700, 1128, 1220, 1190);

    fn facts(window: RectPx, frame: RectPx, work: RectPx) -> WindowFacts {
        WindowFacts {
            window,
            frame,
            zoomed: true,
            captioned: true,
            monitor: MONITOR,
            work,
            d3d_fullscreen: false,
        }
    }

    #[test]
    fn chromium_f11_is_fullscreen_despite_zoomed_and_caption() {
        assert!(is_fullscreen(&facts(MONITOR, MONITOR, WORK_TASKBAR)));
        let overhang = RectPx::new(-8, -8, 1928, 1208);
        assert!(is_fullscreen(&facts(overhang, MONITOR, WORK_TASKBAR)));
    }

    #[test]
    fn maximized_with_a_visible_taskbar_is_not_fullscreen() {
        let window = RectPx::new(-8, -8, 1928, 1160);
        assert!(!is_fullscreen(&facts(window, WORK_TASKBAR, WORK_TASKBAR)));
    }

    #[test]
    fn auto_hidden_taskbar_separates_maximized_from_fullscreen() {
        let maximized = RectPx::new(-8, -8, 1928, 1208);
        assert!(!is_fullscreen(&facts(maximized, MONITOR, MONITOR)));
        assert!(is_fullscreen(&facts(MONITOR, MONITOR, MONITOR)));
        let borderless = WindowFacts {
            captioned: false,
            zoomed: false,
            ..facts(MONITOR, MONITOR, MONITOR)
        };
        assert!(is_fullscreen(&borderless));
    }

    #[test]
    fn a_taskbar_on_another_edge_counts_as_visible() {
        let left = RectPx::new(62, 0, 1920, 1200);
        assert!(is_fullscreen(&facts(MONITOR, MONITOR, left)));
        assert!(!is_fullscreen(&facts(left, left, left)));
    }

    #[test]
    fn exclusive_direct3d_counts_only_without_a_caption() {
        let small = RectPx::new(0, 0, 1280, 720);
        let game = WindowFacts {
            captioned: false,
            zoomed: false,
            d3d_fullscreen: true,
            ..facts(small, small, MONITOR)
        };
        assert!(is_fullscreen(&game));
        assert!(!is_fullscreen(&WindowFacts {
            captioned: true,
            ..game
        }));
    }

    #[test]
    fn normal_windows_are_never_fullscreen() {
        let window = RectPx::new(100, 100, 1500, 900);
        let normal = WindowFacts {
            zoomed: false,
            ..facts(window, window, WORK_TASKBAR)
        };
        assert!(!is_fullscreen(&normal));
        assert!(!is_fullscreen(&WindowFacts {
            work: MONITOR,
            ..normal
        }));
    }

    #[test]
    fn dodge_overlap_needs_a_real_intersection() {
        assert!(overlaps_dock(&WORK_TASKBAR, &DOCK), "maximized");
        assert!(overlaps_dock(&RectPx::new(600, 900, 1000, 1140), &DOCK));
        assert!(
            !overlaps_dock(&RectPx::new(600, 200, 1000, 1128), &DOCK),
            "touching"
        );
        assert!(
            !overlaps_dock(&RectPx::new(0, 200, 700, 1200), &DOCK),
            "beside"
        );
        assert!(!overlaps_dock(&RectPx::default(), &DOCK));
    }

    #[test]
    fn foreground_windows_are_classified() {
        use ForegroundKind::*;
        let kind = |class, exe| classify_foreground(class, exe, false);
        assert_eq!(kind("Progman", "explorer.exe"), Desktop);
        assert_eq!(kind("WorkerW", "explorer.exe"), Desktop);
        for class in [
            "Shell_TrayWnd",
            "Shell_SecondaryTrayWnd",
            "DV2ControlHost",
            "XamlExplorerHostIslandWindow",
            "Windows.UI.Core.CoreWindow",
        ] {
            assert_eq!(kind(class, "explorer.exe"), Transient, "{class}");
        }
        assert_eq!(kind("NusaNotch", "nusa.exe"), Transient);
        assert_eq!(classify_foreground("Any", "rust-dock.exe", true), Transient);
        assert_eq!(kind("CabinetWClass", "explorer.exe"), App);
        assert_eq!(kind("Chrome_WidgetWin_1", "brave.exe"), App);
    }
}
