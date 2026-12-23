//! Messages exchanged between the Win32 layer, the workers and the app loop.

use std::path::PathBuf;

use crate::config::VisibilityMode;

/// An `HWND` value, kept as an integer so that core code stays platform-free.
pub type WindowId = isize;

/// Which overlay window produced a pointer event.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Surface {
    Dock,
    Popover,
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
    TrayMenu,
    Timer(TimerId),
    SessionEnding,
    Exit,
}

/// What a click on a dock icon should do.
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
}
