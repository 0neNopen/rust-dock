//! Messages exchanged between the Win32 layer, the workers and the app loop.

use std::path::PathBuf;

use crate::config::{Config, VisibilityMode};
use crate::core::dock_state::Popover;
use crate::core::drop_map::DropIntent;
use crate::dock_store::PinnedApp;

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
    Project,
    Launcher,
    Clipboard,
    /// The windows that Alt+Tab goes through.
    Switcher,
    /// All open windows.
    Overview,
    /// All of the screen, while a color is picked from it.
    Eyedropper,
    Settings,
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
    Backspace,
    Delete,
    /// To the next page.
    Tab,
    /// The same with Shift, to the page before.
    BackTab,
    /// `Ctrl+C`.
    Copy,
}

impl Key {
    pub fn is_arrow(self) -> bool {
        matches!(self, Self::Up | Self::Down | Self::Left | Self::Right)
    }
}

/// A key that went down in a window of ours that has the focus.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct KeyPress {
    /// The virtual key code of Windows.
    pub code: u16,
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
    pub win: bool,
    /// The key is held, and Windows repeats it.
    pub is_repeated: bool,
}

/// A hotkey from the settings. It works in every app.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shortcut {
    PowerMenu,
    Launcher,
    Project,
    Clipboard,
    Overview,
}

impl Shortcut {
    pub const ALL: [Self; 5] = [
        Self::PowerMenu,
        Self::Launcher,
        Self::Project,
        Self::Clipboard,
        Self::Overview,
    ];
}

/// What the Windows key opens while the dock replaces it: alone, or with another key.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WinKey {
    /// Alone, or with S.
    Launcher,
    /// With X.
    PowerMenu,
    /// With P.
    Project,
    /// With A.
    ControlCenter,
    /// With V.
    Clipboard,
    /// With Tab.
    Overview,
}

impl WinKey {
    pub const ALL: [Self; 6] = [
        Self::Launcher,
        Self::PowerMenu,
        Self::Project,
        Self::ControlCenter,
        Self::Clipboard,
        Self::Overview,
    ];
}

/// What a key means between Alt+Tab and the moment when Alt goes up.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SwitchKey {
    Next,
    Previous,
    /// To the row above.
    Up,
    Down,
    /// Closes the chosen window.
    Close,
    /// Everything stays as it was.
    Cancel,
    /// Alt went up: the chosen window comes to the front.
    Commit,
}

impl SwitchKey {
    pub const ALL: [Self; 7] = [
        Self::Next,
        Self::Previous,
        Self::Up,
        Self::Down,
        Self::Close,
        Self::Cancel,
        Self::Commit,
    ];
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
    /// The settings have not changed for a moment, so they can be written.
    SaveConfig,
    /// The pill that shows what a key has changed was there for long enough.
    HideOsd,
    /// It is quiet behind the glass, so its light can be measured.
    Backdrop,
    /// The app in front may be ready for the keys that the dock has for it.
    HandOff,
    /// Alt may have gone up unseen while the switcher is open.
    Switcher,
    /// Something was pressed, but no window has gone or come back.
    Genie,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayCommand {
    ToggleDock,
    SetMode(VisibilityMode),
    ToggleTaskbar,
    ToggleAutostart,
    OpenSettings,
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
    MiddleClick(Surface, i32, i32),
    CaptureLost,
    /// A mouse button went down anywhere (raw input, popover open only).
    GlobalMouseDown,
    /// Files from another app are held above the dock, and this is what a drop would do.
    DropHover(Option<DropIntent>),
    DropLeave,
    Dropped(Vec<PathBuf>, Option<DropIntent>),
    /// See `win_tracker::take_minimized`.
    WindowsMinimized,
    /// The button in the title bar that minimizes a window is held down. See
    /// `win_tracker::take_pressed`.
    MinimizePressed,
    /// That button was let go, perhaps somewhere else.
    MinimizeLetGo,
    WindowsChanged,
    ForegroundChanged,
    ForegroundMoved,
    TaskbarShown,
    /// Windows shows a new volume or brightness itself.
    FlyoutShown,
    DisplayChanged,
    SettingsChanged,
    ExplorerRestarted,
    IconsReady,
    /// The workers behind the Control Center have a report.
    SystemChanged,
    /// The charger was plugged in or out, the battery level changed, Windows begins or
    /// stops to save it, or the PC has woken up.
    PowerChanged,
    /// The display went on or off.
    DisplayPower(bool),
    /// There is another shape for the wave on the dock.
    WaveMoved,
    /// Something was copied in any app (only while the dock keeps a history of it).
    ClipboardChanged,
    /// The pixels around the pointer look different (only while a color is picked).
    PixelsSeen,
    /// The clock was set, or the time zone changed.
    TimeChanged,
    /// A key went down anywhere (only while something above the dock needs it).
    Key(Key),
    Shortcut(Shortcut),
    /// The Windows key, while the dock replaces it.
    WinKey(WinKey),
    /// Alt+Tab and what follows it, while the dock replaces that.
    Switch {
        key: SwitchKey,
        /// The key is held, and Windows repeats it.
        is_repeated: bool,
    },
    /// The next ones come only from windows that take the focus.
    Typed(Surface, char),
    KeyDown(Surface, KeyPress),
    KeyUp(Surface),
    /// The user works with an ordinary window of ours.
    Activated(Surface),
    /// The user went on in another window.
    Deactivated(Surface),
    /// An ordinary window was moved to a monitor with another DPI.
    DpiChanged(Surface),
    /// The user closes the window with Alt+F4 or from the taskbar.
    CloseRequested(Surface),
    /// A control of the settings window was moved. The dock follows at once.
    ConfigPreviewChanged(Box<Config>),
    /// The mouse wheel, in notches. Away from the user is positive.
    Wheel(Surface, f32),
    TrayMenu,
    Timer(TimerId),
    SessionEnding,
    Exit,
}

/// What a click on the dock should do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UiAction {
    Launch(PinnedApp),
    ToggleWindow(WindowId),
    OpenPreview(String),
    /// The pinned app at `from` was dropped at index `to`.
    Reorder {
        from: usize,
        to: usize,
    },
    /// Shows the tray icons that Windows hides.
    OpenTray,
    /// Opens what a button stands for, or closes it again.
    Toggle(Popover),
    /// The same for the page about the battery, which is a part of the Control Center.
    ToggleBattery,
    /// Switches the sound off, or on again.
    ToggleMute,
}
