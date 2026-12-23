//! Messages exchanged between the Win32 layer, the workers and the app loop.

use std::path::PathBuf;

use crate::config::VisibilityMode;
use crate::core::dock_state::Popover;

/// An `HWND` value, kept as an integer so that core code stays platform-free.
pub type WindowId = isize;

/// Which overlay window produced a pointer event.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Surface {
    Dock,
    Popover,
    ControlCenter,
    Calendar,
    Menu,
}

/// A key that something above the dock takes from the app with the focus.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Key {
    Escape,
    Enter,
    Up,
    Down,
    Left,
    Right,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TimerId {
    /// Hover intent before a live preview opens.
    PreviewIntent,
    /// Grace period after the pointer leaves the dock.
    Leave,
    /// Coalesces bursts of window events.
    Refresh,
    /// Re-checks fullscreen and overlap after the foreground window moved.
    Geometry,
    /// Trims the working set once the dock has been idle.
    IdleTrim,
    /// The minute on the clock is over.
    Clock,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayCommand {
    ToggleDock,
    SetMode(VisibilityMode),
    ToggleTaskbar,
    ToggleAutostart,
    OpenConfig,
    ReloadConfig,
    Exit,
}

/// Everything the UI thread reacts to. Pointer coordinates are client pixels.
#[derive(Debug, Clone, PartialEq)]
pub enum AppEvent {
    PointerMove(Surface, i32, i32),
    PointerLeave(Surface),
    PointerDown(Surface, i32, i32),
    PointerUp(Surface, i32, i32),
    ContextMenu(Surface, i32, i32),
    CaptureLost,
    /// A mouse button went down anywhere (raw input, popover open only).
    GlobalMouseDown,
    DropHover(i32),
    DropLeave,
    Dropped(Vec<PathBuf>, i32),
    WindowsChanged,
    ForegroundChanged,
    ForegroundMoved,
    TaskbarShown,
    DisplayChanged,
    SettingsChanged,
    ExplorerRestarted,
    IconsReady,
    /// The workers behind the Control Center have a report.
    SystemChanged,
    /// The charger was plugged in or out, the battery level changed, or the PC has
    /// woken up.
    PowerChanged,
    /// The clock was set, or the time zone changed.
    TimeChanged,
    /// A key went down anywhere (only while something above the dock needs it).
    Key(Key),
    /// The hotkey of the power menu.
    PowerMenuKey,
    TrayMenu,
    Timer(TimerId),
    SessionEnding,
    Exit,
}

/// What a click on the dock should do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UiAction {
    Launch {
        path: String,
        aumid: Option<String>,
    },
    ToggleWindow(WindowId),
    OpenPreview(String),
    /// The pinned app at `from` was dropped at index `to`.
    Reorder {
        from: usize,
        to: usize,
    },
    OpenLauncher,
    /// Shows the tray icons that Windows hides.
    OpenTray,
    /// Opens what a button stands for, or closes it again.
    Toggle(Popover),
}
