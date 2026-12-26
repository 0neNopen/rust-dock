//! Overlay windows: creation, input, tight regions and timers.

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::ffi::c_void;
use std::rc::Rc;
use std::sync::Once;

use windows::core::{w, Result, PCWSTR};
use windows::Win32::Foundation::{HANDLE, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DwmSetWindowAttribute, DWMWA_BORDER_COLOR, DWMWA_COLOR_NONE, DWMWA_USE_IMMERSIVE_DARK_MODE,
    DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND,
};
use windows::Win32::Graphics::Gdi::{
    CombineRgn, CreateRectRgn, CreateRoundRectRgn, DeleteObject, GetMonitorInfoW, MonitorFromPoint,
    SetWindowRgn, HMONITOR, HRGN, MONITORINFO, MONITOR_DEFAULTTONEAREST, MONITOR_DEFAULTTOPRIMARY,
    RGN_DIFF, RGN_OR,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::WM_MOUSELEAVE;
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, GetDpiForWindow, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetCapture, GetKeyState, ReleaseCapture, SetCapture, TrackMouseEvent, TME_LEAVE,
    TRACKMOUSEEVENT, VIRTUAL_KEY, VK_CONTROL, VK_LWIN, VK_MENU, VK_RWIN, VK_SHIFT,
};
use windows::Win32::UI::Input::{
    GetRawInputData, RegisterRawInputDevices, HRAWINPUT, RAWINPUT, RAWINPUTDEVICE, RAWINPUTHEADER,
    RIDEV_INPUTSINK, RIDEV_REMOVE, RID_INPUT, RIM_TYPEMOUSE,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GetCursorPos, GetSystemMetrics, GetWindow,
    GetWindowLongPtrW, GetWindowRect, IsIconic, IsWindow, KillTimer, LoadCursorW, RegisterClassExW,
    RegisterWindowMessageW, RemovePropW, SetCursor, SetForegroundWindow, SetPropW, SetTimer,
    SetWindowLongPtrW, SetWindowPos, ShowWindow, CREATESTRUCTW, GWLP_USERDATA, GWL_EXSTYLE,
    GW_HWNDNEXT, HTCAPTION, HTCLIENT, HWND_TOPMOST, IDC_ARROW, IDC_CROSS, MA_ACTIVATE,
    MA_NOACTIVATE, RI_MOUSE_BUTTON_4_DOWN, RI_MOUSE_BUTTON_5_DOWN, RI_MOUSE_LEFT_BUTTON_DOWN,
    RI_MOUSE_MIDDLE_BUTTON_DOWN, RI_MOUSE_RIGHT_BUTTON_DOWN, SC_KEYMENU, SM_CXVIRTUALSCREEN,
    SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN, SWP_NOACTIVATE, SWP_NOMOVE,
    SWP_NOSIZE, SWP_NOZORDER, SW_HIDE, SW_RESTORE, SW_SHOWNOACTIVATE, WA_INACTIVE, WHEEL_DELTA,
    WM_ACTIVATE, WM_APP, WM_CAPTURECHANGED, WM_CHAR, WM_CLIPBOARDUPDATE, WM_CLOSE,
    WM_DISPLAYCHANGE, WM_DPICHANGED, WM_ENDSESSION, WM_ERASEBKGND, WM_HOTKEY, WM_INPUT, WM_KEYDOWN,
    WM_KEYUP, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MBUTTONUP, WM_MOUSEACTIVATE, WM_MOUSEMOVE,
    WM_MOUSEWHEEL, WM_NCACTIVATE, WM_NCCALCSIZE, WM_NCCREATE, WM_NCHITTEST, WM_POWERBROADCAST,
    WM_QUERYENDSESSION, WM_RBUTTONUP, WM_SETCURSOR, WM_SETTINGCHANGE, WM_SYSCHAR, WM_SYSCOMMAND,
    WM_SYSKEYDOWN, WM_SYSKEYUP, WM_TIMECHANGE, WM_TIMER, WNDCLASSEXW, WS_CAPTION, WS_EX_APPWINDOW,
    WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_NOREDIRECTIONBITMAP, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
    WS_EX_TRANSPARENT, WS_POPUP, WS_SYSMENU,
};

use super::{anim_guard, hotkeys, power, taskbar, win_key, win_tracker};
use crate::core::events::{AppEvent, KeyPress, Surface, TimerId};
use crate::core::geometry::RectPx;

/// Posted by the icon worker when results are waiting.
pub const WM_ICONS_READY: u32 = WM_APP + 1;
/// Posted by the window event hook. See `win_tracker::take_pending_events`.
pub const WM_WIN_EVENTS: u32 = WM_APP + 2;
/// A report from `SystemControls` is ready. `WM_APP + 3` is the tray icon.
pub const WM_SYSTEM_CHANGED: u32 = WM_APP + 4;
/// `AudioWave` has another shape for the wave.
pub const WM_WAVE_MOVED: u32 = WM_APP + 5;
/// The Windows key was pressed while the dock replaces it.
pub const WM_WIN_KEY: u32 = WM_APP + 6;
/// Alt+Tab was pressed, or what follows it. See `win_key`.
pub const WM_SWITCH_KEY: u32 = WM_APP + 8;
/// `PixelProbe` has seen something new.
pub const WM_PIXELS_SEEN: u32 = WM_APP + 7;

pub const WIN_EVENT_WINDOWS: u32 = 1;
pub const WIN_EVENT_FOREGROUND: u32 = 2;
pub const WIN_EVENT_MOVED: u32 = 4;
pub const WIN_EVENT_TASKBAR: u32 = 8;
pub const WIN_EVENT_FLYOUT: u32 = 16;
pub const WIN_EVENT_MINIMIZED: u32 = 32;
pub const WIN_EVENT_PRESSED: u32 = 64;
pub const WIN_EVENT_LET_GO: u32 = 128;

const CLASS_NAME: PCWSTR = w!("RustDockOverlay");
/// The shell looks for this property, see `ITaskbarList2::MarkFullscreenWindow`.
const NOT_FULL_SCREEN: PCWSTR = w!("NonRudeHWND");

/// Events from window procedures, drained by the app loop after each message.
/// Queueing keeps window procedures free of re-entrant application state.
#[derive(Default)]
pub struct EventQueue(RefCell<VecDeque<AppEvent>>);

impl EventQueue {
    pub fn push(&self, event: AppEvent) {
        let mut queue = self.0.borrow_mut();
        let is_outdated = match (queue.back(), &event) {
            (Some(AppEvent::PointerMove(last, ..)), AppEvent::PointerMove(next, ..)) => {
                last == next
            }
            (Some(AppEvent::ConfigPreviewChanged(_)), AppEvent::ConfigPreviewChanged(_)) => true,
            _ => false,
        };
        if is_outdated {
            queue.pop_back();
        }
        queue.push_back(event);
    }

    pub fn pop(&self) -> Option<AppEvent> {
        self.0.borrow_mut().pop_front()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MonitorInfo {
    pub bounds: RectPx,
    pub work: RectPx,
    pub dpi: u32,
}

impl MonitorInfo {
    pub fn dpi_scale(&self) -> f32 {
        self.dpi as f32 / 96.0
    }

    /// Whether the dock stands on a taskbar that is always visible.
    ///
    /// A taskbar that rust-dock hides keeps its work area, so `taskbar_hidden`
    /// has to be known separately.
    pub fn has_taskbar_below(&self, taskbar_hidden: bool) -> bool {
        !taskbar_hidden && self.bounds.bottom - self.work.bottom >= TASKBAR_MIN_INSET
    }
}

pub fn rect_px(rect: &RECT) -> RectPx {
    RectPx::new(rect.left, rect.top, rect.right, rect.bottom)
}

/// Where the pointer is on the screen, in pixels. `None` while the PC is locked.
pub fn cursor_position() -> Option<(i32, i32)> {
    let mut point = POINT::default();
    // SAFETY: valid out pointer.
    unsafe { GetCursorPos(&mut point) }.ok()?;
    Some((point.x, point.y))
}

/// `None` if there is no such window.
pub fn window_rect(window: HWND) -> Option<RectPx> {
    let mut rect = RECT::default();
    // SAFETY: valid out pointer.
    unsafe { GetWindowRect(window, &mut rect) }.ok()?;
    Some(rect_px(&rect))
}

pub fn primary_monitor() -> MonitorInfo {
    // SAFETY: no preconditions. The origin is always on the primary monitor.
    monitor_info(unsafe { MonitorFromPoint(POINT::default(), MONITOR_DEFAULTTOPRIMARY) })
}

/// The monitor that shows a pixel, or the one that is nearest to it.
pub fn monitor_at((x, y): (i32, i32)) -> MonitorInfo {
    // SAFETY: no preconditions.
    monitor_info(unsafe { MonitorFromPoint(POINT { x, y }, MONITOR_DEFAULTTONEAREST) })
}

fn monitor_info(monitor: HMONITOR) -> MonitorInfo {
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    let (mut dpi, mut dpi_y) = (96, 96);
    // SAFETY: all out pointers are valid. On failure the defaults remain.
    unsafe {
        let _ = GetMonitorInfoW(monitor, &mut info);
        let _ = GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi, &mut dpi_y);
    }
    MonitorInfo {
        bounds: rect_px(&info.rcMonitor),
        work: rect_px(&info.rcWork),
        dpi,
    }
}

/// The smallest rectangle around all monitors.
pub fn whole_screen() -> RectPx {
    // SAFETY: no preconditions.
    let [left, top, width, height] = [
        SM_XVIRTUALSCREEN,
        SM_YVIRTUALSCREEN,
        SM_CXVIRTUALSCREEN,
        SM_CYVIRTUALSCREEN,
    ]
    .map(|metric| unsafe { GetSystemMetrics(metric) });
    RectPx::new(left, top, left + width, top + height)
}

/// Work area insets smaller than this are not a visible taskbar.
pub const TASKBAR_MIN_INSET: i32 = 8;

/// The overlay canvas: full monitor width and `height_dip` tall. It ends at the
/// top of a taskbar, or at the bottom edge of the monitor.
pub fn dock_canvas_rect(monitor: &MonitorInfo, height_dip: f32, above_taskbar: bool) -> RectPx {
    let MonitorInfo { bounds, work, .. } = *monitor;
    let bottom = if above_taskbar {
        work.bottom
    } else {
        bounds.bottom
    };
    let height = (height_dip * monitor.dpi_scale()).ceil() as i32;
    RectPx {
        top: (bottom - height).max(bounds.top),
        bottom,
        ..bounds
    }
}

struct WindowState {
    queue: Rc<EventQueue>,
    /// `None` for a click-through window, which reports no pointer events.
    surface: Option<Surface>,
    kind: Kind,
    /// See `OverlayWindow::set_typed`.
    is_typed: Cell<bool>,
    /// Where a dialog can be moved: its first rows, without the button on the
    /// right. In pixels.
    drag_area: Cell<(i32, i32)>,
    /// The first half of a character that comes in two messages.
    half_typed: Cell<Option<u16>>,
    /// `TrackMouseEvent` is armed.
    tracking: Cell<bool>,
    taskbar_created: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    /// It never takes the focus.
    Overlay,
    /// An overlay that is typed into.
    Typed,
    /// An ordinary window, which can be moved and is in Alt+Tab.
    Dialog,
}

/// The part of a window that exists for the user, in client pixels.
#[derive(Debug, Clone, PartialEq)]
enum Region {
    Union(Vec<RectPx>),
    /// Everything but some rounded rectangles.
    Around {
        size: (i32, i32),
        holes: Vec<Hole>,
    },
}

/// A rounded rectangle in client pixels, and the radius of its corners.
pub type Hole = (RectPx, i32);

impl Region {
    /// # Safety
    /// The caller owns the returned region.
    unsafe fn create(&self) -> HRGN {
        match self {
            Self::Union(rects) => {
                let region = CreateRectRgn(0, 0, 0, 0);
                for rect in rects {
                    let part = CreateRectRgn(rect.left, rect.top, rect.right, rect.bottom);
                    CombineRgn(Some(region), Some(region), Some(part), RGN_OR);
                    let _ = DeleteObject(part.into());
                }
                region
            }
            Self::Around { size, holes } => {
                let region = CreateRectRgn(0, 0, size.0, size.1);
                for (hole, radius) in holes {
                    // Rounded regions exclude their last row and column.
                    let hole = CreateRoundRectRgn(
                        hole.left,
                        hole.top,
                        hole.right + 1,
                        hole.bottom + 1,
                        radius * 2,
                        radius * 2,
                    );
                    CombineRgn(Some(region), Some(region), Some(hole), RGN_DIFF);
                    let _ = DeleteObject(hole.into());
                }
                region
            }
        }
    }
}

/// A borderless topmost overlay, or a dialog. Only the windows that are typed into
/// take the focus.
pub struct OverlayWindow {
    hwnd: HWND,
    region: Option<Region>,
    visible: bool,
    /// Referenced by `GWLP_USERDATA` until `drop` clears it.
    _state: Box<WindowState>,
}

impl OverlayWindow {
    pub fn new(surface: Surface, queue: Rc<EventQueue>) -> Result<Self> {
        Self::create(Some(surface), Kind::Overlay, w!("rust-dock"), queue)
    }

    /// A window that is typed into. It reports keys, text and the mouse wheel.
    pub fn with_focus(surface: Surface, queue: Rc<EventQueue>) -> Result<Self> {
        Self::create(Some(surface), Kind::Typed, w!("rust-dock"), queue)
    }

    /// An ordinary window of a fixed size, without a title bar. Windows gives it
    /// round corners and a shadow.
    pub fn dialog(surface: Surface, title: PCWSTR, queue: Rc<EventQueue>) -> Result<Self> {
        let window = Self::create(Some(surface), Kind::Dialog, title, queue)?;
        let set = |attribute, value: u32| {
            // SAFETY: the value has the size that is given. Where Windows does not
            // know the attribute, nothing happens.
            unsafe {
                let (value, size) = ((&raw const value).cast(), size_of::<u32>() as u32);
                let _ = DwmSetWindowAttribute(window.hwnd, attribute, value, size);
            }
        };
        set(DWMWA_USE_IMMERSIVE_DARK_MODE, 1);
        set(DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND.0 as u32);
        // It draws its own rim.
        set(DWMWA_BORDER_COLOR, DWMWA_COLOR_NONE);
        Ok(window)
    }

    /// A window that lets every click through, to windows of any process.
    pub fn click_through(queue: Rc<EventQueue>) -> Result<Self> {
        Self::create(None, Kind::Overlay, w!("rust-dock"), queue)
    }

    fn create(
        surface: Option<Surface>,
        kind: Kind,
        title: PCWSTR,
        queue: Rc<EventQueue>,
    ) -> Result<Self> {
        static REGISTER: Once = Once::new();
        // SAFETY: the class and its procedure live as long as the process, and
        // the state box outlives the window because `drop` destroys the window
        // first.
        unsafe {
            let instance: HINSTANCE = GetModuleHandleW(None)?.into();
            REGISTER.call_once(|| {
                let class = WNDCLASSEXW {
                    cbSize: size_of::<WNDCLASSEXW>() as u32,
                    lpfnWndProc: Some(window_proc),
                    hInstance: instance,
                    hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
                    lpszClassName: CLASS_NAME,
                    ..Default::default()
                };
                RegisterClassExW(&class);
            });
            let state = Box::new(WindowState {
                queue,
                surface,
                kind,
                is_typed: Cell::new(false),
                drag_area: Cell::new((0, 0)),
                half_typed: Cell::new(None),
                tracking: Cell::new(false),
                taskbar_created: RegisterWindowMessageW(w!("TaskbarCreated")),
            });
            let mut style = WS_EX_NOREDIRECTIONBITMAP;
            style |= match kind {
                Kind::Overlay => WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                Kind::Typed => WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
                Kind::Dialog => WS_EX_APPWINDOW,
            };
            if surface.is_none() {
                // Unlike `HTTRANSPARENT`, these two work across processes.
                style |= WS_EX_LAYERED | WS_EX_TRANSPARENT;
            }
            let hwnd = CreateWindowExW(
                style,
                CLASS_NAME,
                title,
                if kind == Kind::Dialog {
                    // The caption is not drawn, but Windows casts a shadow for it.
                    WS_POPUP | WS_CAPTION | WS_SYSMENU
                } else {
                    WS_POPUP
                },
                0,
                0,
                1,
                1,
                None,
                None,
                Some(instance),
                Some(std::ptr::from_ref::<WindowState>(&state).cast::<c_void>()),
            )?;
            Ok(Self {
                hwnd,
                region: None,
                visible: false,
                _state: state,
            })
        }
    }

    pub fn hwnd(&self) -> HWND {
        self.hwnd
    }

    pub fn is_visible(&self) -> bool {
        self.visible
    }

    /// See `WindowState::drag_area`.
    pub fn set_drag_area(&self, height: i32, button: i32) {
        self._state.drag_area.set((height, button));
    }

    /// Lets an overlay report keys and text for a while, like one that was made
    /// `with_focus`. It needs the focus for that. Clicks still do not give it to it.
    pub fn set_typed(&self, is_typed: bool) {
        self._state.is_typed.set(is_typed);
    }

    /// Brings the window to the front and lets the user type. Windows allows it
    /// after a click or a hotkey. Returns whether it did.
    pub fn activate(&self) -> bool {
        // SAFETY: plain calls with our own window.
        unsafe {
            if IsIconic(self.hwnd).as_bool() {
                let _ = ShowWindow(self.hwnd, SW_RESTORE);
            }
            SetForegroundWindow(self.hwnd).as_bool()
        }
    }

    /// The DPI of the monitor that shows the window.
    pub fn dpi(&self) -> u32 {
        // SAFETY: plain call with our own window.
        unsafe { GetDpiForWindow(self.hwnd) }.max(96)
    }

    /// Moves the window and raises it above other topmost windows.
    pub fn set_bounds(&self, rect: &RectPx) {
        // SAFETY: the window is alive while `self` is.
        unsafe {
            let _ = SetWindowPos(
                self.hwnd,
                Some(HWND_TOPMOST),
                rect.left,
                rect.top,
                rect.width(),
                rect.height(),
                SWP_NOACTIVATE,
            );
        }
    }

    /// Moves the window without changing its place in the z-order.
    pub fn move_to(&self, rect: &RectPx) {
        // SAFETY: the window is alive while `self` is.
        unsafe {
            let _ = SetWindowPos(
                self.hwnd,
                None,
                rect.left,
                rect.top,
                rect.width(),
                rect.height(),
                SWP_NOACTIVATE | SWP_NOZORDER,
            );
        }
    }

    /// Tells the shell that this is no app in full screen, whatever its size. Otherwise,
    /// Windows would hold back notifications and lower the taskbar. Call it before the
    /// window is shown.
    pub fn is_no_full_screen_app(&self) {
        // SAFETY: the window is alive while `self` is, which removes the property again.
        unsafe {
            let _ = SetPropW(self.hwnd, NOT_FULL_SCREEN, Some(HANDLE(1 as *mut c_void)));
        }
    }

    /// Puts the window back above other topmost windows, such as a taskbar that
    /// was just clicked.
    pub fn raise(&self) {
        // SAFETY: the window is alive while `self` is.
        unsafe {
            let flags = SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE;
            let _ = SetWindowPos(self.hwnd, Some(HWND_TOPMOST), 0, 0, 0, 0, flags);
        }
    }

    /// Puts the window directly below another one.
    pub fn place_below(&self, above: HWND) {
        // SAFETY: the window is alive while `self` is. If the other one is not,
        // the call fails harmlessly.
        unsafe {
            let flags = SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE;
            let _ = SetWindowPos(self.hwnd, Some(above), 0, 0, 0, 0, flags);
        }
    }

    /// Puts the window above all apps, but below everything that is always on top. `dock`
    /// is one of those.
    pub fn place_above_apps(&self, dock: HWND) {
        /// The order may change meanwhile, and this must not go round and round.
        const MOST: usize = 512;
        let mut lowest = dock;
        let mut next = dock;
        for _ in 0..MOST {
            // SAFETY: read-only queries on handles that may be stale.
            let found = unsafe {
                GetWindow(next, GW_HWNDNEXT)
                    .ok()
                    .map(|window| (window, GetWindowLongPtrW(window, GWL_EXSTYLE) as u32))
            };
            match found {
                Some((window, style)) if style & WS_EX_TOPMOST.0 != 0 => next = window,
                _ => break,
            }
            if next != self.hwnd {
                lowest = next;
            }
        }
        self.place_below(lowest);
    }

    /// Follows a press to its end, also outside of the window. A press does that by
    /// itself, until the focus goes to another app.
    pub fn capture_pointer(&self) {
        // SAFETY: plain call with our own window.
        unsafe { SetCapture(self.hwnd) };
    }

    pub fn has_pointer(&self) -> bool {
        // SAFETY: no preconditions.
        unsafe { GetCapture() == self.hwnd }
    }

    pub fn set_visible(&mut self, visible: bool) {
        if self.visible != visible {
            self.visible = visible;
            // SAFETY: the window is alive while `self` is.
            unsafe {
                let _ = ShowWindow(self.hwnd, if visible { SW_SHOWNOACTIVATE } else { SW_HIDE });
            }
        }
    }

    /// Limits the window to the union of `rects`, in client pixels. Everything
    /// outside belongs to the windows below, in every process.
    pub fn set_region(&mut self, rects: &[RectPx]) {
        self.apply_region(Region::Union(rects.to_vec()));
    }

    /// Cuts rounded holes into a window of the given client size.
    pub fn set_region_around(&mut self, size: (i32, i32), holes: Vec<Hole>) {
        self.apply_region(Region::Around { size, holes });
    }

    fn apply_region(&mut self, region: Region) {
        if self.region.as_ref() == Some(&region) {
            return;
        }
        // SAFETY: the region is created here. Windows takes ownership of it only
        // when `SetWindowRgn` succeeds.
        unsafe {
            let handle = region.create();
            self.region = None;
            if handle.is_invalid() {
                // A null region would open the whole canvas, which then takes
                // the clicks of every window below. The old region stays.
                return;
            }
            // Without a redraw, the change could wait for the next one of this window.
            if SetWindowRgn(self.hwnd, Some(handle), true) == 0 {
                let _ = DeleteObject(handle.into());
            } else {
                self.region = Some(region);
            }
        }
    }

    /// Starts or restarts a one-shot timer.
    pub fn start_timer(&self, timer: TimerId, millis: u32) {
        // SAFETY: the window is alive while `self` is.
        unsafe {
            SetTimer(Some(self.hwnd), timer_code(timer), millis, None);
        }
    }

    pub fn stop_timer(&self, timer: TimerId) {
        // SAFETY: stopping a timer that is not running fails harmlessly.
        unsafe {
            let _ = KillTimer(Some(self.hwnd), timer_code(timer));
        }
    }
}

impl Drop for OverlayWindow {
    fn drop(&mut self) {
        // SAFETY: the state pointer is cleared before the window goes away, so
        // late messages find no state.
        unsafe {
            if IsWindow(Some(self.hwnd)).as_bool() {
                SetWindowLongPtrW(self.hwnd, GWLP_USERDATA, 0);
                let _ = RemovePropW(self.hwnd, NOT_FULL_SCREEN);
                let _ = DestroyWindow(self.hwnd);
            }
        }
    }
}

const TIMERS: [TimerId; 12] = [
    TimerId::PreviewIntent,
    TimerId::Leave,
    TimerId::Refresh,
    TimerId::Geometry,
    TimerId::IdleTrim,
    TimerId::Clock,
    TimerId::SaveConfig,
    TimerId::HideOsd,
    TimerId::Backdrop,
    TimerId::HandOff,
    TimerId::Switcher,
    TimerId::Genie,
];

fn timer_code(timer: TimerId) -> usize {
    TIMERS.iter().position(|t| *t == timer).map_or(0, |i| i + 1)
}

/// Watches for mouse clicks in any window, through raw input. Registered only
/// while a popover or menu is open, so there is no cost at any other time.
#[derive(Default)]
pub struct OutsideClickWatch {
    active: bool,
}

impl OutsideClickWatch {
    pub fn sync(&mut self, target: HWND, active: bool) {
        if self.active == active {
            return;
        }
        let device = RAWINPUTDEVICE {
            usUsagePage: 1, // generic desktop
            usUsage: 2,     // mouse
            dwFlags: if active {
                RIDEV_INPUTSINK
            } else {
                RIDEV_REMOVE
            },
            // Removal requires a null target.
            hwndTarget: if active { target } else { HWND::default() },
        };
        // SAFETY: one valid device description is passed with its size.
        match unsafe { RegisterRawInputDevices(&[device], size_of::<RAWINPUTDEVICE>() as u32) } {
            Ok(()) => self.active = active,
            Err(error) => tracing::warn!(%error, active, "raw input registration failed"),
        }
    }
}

impl Drop for OutsideClickWatch {
    fn drop(&mut self) {
        self.sync(HWND::default(), false);
    }
}

fn is_button_press(handle: LPARAM) -> bool {
    let mut input = RAWINPUT::default();
    let mut size = size_of::<RAWINPUT>() as u32;
    // SAFETY: `input` is large enough for a mouse packet, and the union is read
    // as a mouse packet only after its type was checked.
    unsafe {
        let copied = GetRawInputData(
            HRAWINPUT(handle.0 as *mut c_void),
            RID_INPUT,
            Some((&raw mut input).cast()),
            &mut size,
            size_of::<RAWINPUTHEADER>() as u32,
        );
        if copied == u32::MAX || input.header.dwType != RIM_TYPEMOUSE.0 {
            return false;
        }
        let presses = RI_MOUSE_LEFT_BUTTON_DOWN
            | RI_MOUSE_RIGHT_BUTTON_DOWN
            | RI_MOUSE_MIDDLE_BUTTON_DOWN
            | RI_MOUSE_BUTTON_4_DOWN
            | RI_MOUSE_BUTTON_5_DOWN;
        u32::from(input.data.mouse.Anonymous.Anonymous.usButtonFlags) & presses != 0
    }
}

/// The state behind a window, or `None` during creation and destruction.
///
/// # Safety
/// `GWLP_USERDATA` must be null or point to a live `WindowState`, which
/// `OverlayWindow` guarantees for windows of its class.
unsafe fn try_state<'a>(hwnd: HWND) -> Option<&'a WindowState> {
    (GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const WindowState).as_ref()
}

/// The key of a `WM_KEYDOWN`, and which modifiers are held down with it.
fn key_press(wparam: WPARAM, lparam: LPARAM) -> KeyPress {
    /// Set if the key was already down.
    const WAS_DOWN: isize = 1 << 30;
    // SAFETY: no preconditions. The highest bit is set while the key is down.
    let is_down = |key: VIRTUAL_KEY| unsafe { GetKeyState(key.0.into()) } < 0;
    KeyPress {
        code: wparam.0 as u16,
        ctrl: is_down(VK_CONTROL),
        shift: is_down(VK_SHIFT),
        alt: is_down(VK_MENU),
        win: is_down(VK_LWIN) || is_down(VK_RWIN),
        is_repeated: lparam.0 & WAS_DOWN != 0,
    }
}

/// Puts together a character from one message, or from two.
fn typed_character(state: &WindowState, wparam: WPARAM) -> Option<char> {
    let unit = wparam.0 as u16;
    let before = state.half_typed.take();
    if (0xD800..0xDC00).contains(&unit) {
        state.half_typed.set(Some(unit));
        return None;
    }
    let units = before.into_iter().chain([unit]);
    char::decode_utf16(units).last()?.ok()
}

/// Answers the messages about the frame of a dialog, which it does not have.
///
/// # Safety
/// The parameters must be those of the message.
unsafe fn dialog_message(
    hwnd: HWND,
    state: &WindowState,
    surface: Surface,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> Option<LRESULT> {
    match message {
        WM_CLOSE => {
            state.queue.push(AppEvent::CloseRequested(surface));
            Some(LRESULT(0))
        }
        WM_ACTIVATE if wparam.0 as u32 & 0xFFFF != WA_INACTIVE => {
            state.queue.push(AppEvent::Activated(surface));
            None // Windows sets the focus.
        }
        WM_DPICHANGED => {
            state.queue.push(AppEvent::DpiChanged(surface));
            Some(LRESULT(0))
        }
        // Everything belongs to the client area.
        WM_NCCALCSIZE if wparam.0 != 0 => Some(LRESULT(0)),
        // Otherwise, Windows would draw a caption over it.
        WM_NCACTIVATE => Some(DefWindowProcW(hwnd, message, wparam, LPARAM(-1))),
        WM_NCHITTEST => {
            let (x, y) = client_point(lparam);
            let window = window_rect(hwnd)?;
            let (x, y) = (x - window.left, y - window.top);
            let (height, button) = state.drag_area.get();
            let is_caption = (0..height).contains(&y) && (0..window.width() - button).contains(&x);
            let part = if is_caption { HTCAPTION } else { HTCLIENT };
            Some(LRESULT(part as isize))
        }
        _ => None,
    }
}

/// Answers the messages that only a window with the focus gets.
fn focus_message(
    state: &WindowState,
    surface: Surface,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> Option<LRESULT> {
    let push = |event| state.queue.push(event);
    match message {
        WM_CHAR => {
            if let Some(c) = typed_character(state, wparam) {
                push(AppEvent::Typed(surface, c));
            }
        }
        // Not to Windows: Alt+F4 would close the dock.
        WM_KEYDOWN | WM_SYSKEYDOWN => push(AppEvent::KeyDown(surface, key_press(wparam, lparam))),
        WM_KEYUP => push(AppEvent::KeyUp(surface)),
        // Alt alone opens the menu of a window, which this one does not have.
        WM_SYSKEYUP | WM_SYSCHAR => {}
        WM_SYSCOMMAND if wparam.0 as u32 & 0xFFF0 == SC_KEYMENU => {}
        WM_MOUSEACTIVATE => return Some(LRESULT(MA_ACTIVATE as isize)),
        WM_ACTIVATE => {
            if wparam.0 as u32 & 0xFFFF == WA_INACTIVE {
                push(AppEvent::Deactivated(surface));
            }
            return None; // Windows sets the focus.
        }
        _ => return None,
    }
    Some(LRESULT(0))
}

fn client_point(lparam: LPARAM) -> (i32, i32) {
    // Signed: captured coordinates may be negative.
    let x = (lparam.0 & 0xFFFF) as i16;
    let y = ((lparam.0 >> 16) & 0xFFFF) as i16;
    (i32::from(x), i32::from(y))
}

unsafe extern "system" fn window_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if message == WM_NCCREATE {
        let create = &*(lparam.0 as *const CREATESTRUCTW);
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, create.lpCreateParams as isize);
    }
    let Some(state) = try_state(hwnd) else {
        return DefWindowProcW(hwnd, message, wparam, lparam);
    };
    let push = |event| state.queue.push(event);
    let Some(surface) = state.surface else {
        if message == WM_CLOSE {
            push(AppEvent::Exit);
            return LRESULT(0);
        }
        return DefWindowProcW(hwnd, message, wparam, lparam);
    };
    if state.kind == Kind::Dialog {
        let reply = dialog_message(hwnd, state, surface, message, wparam, lparam);
        if let Some(reply) = reply {
            return reply;
        }
    }
    if state.kind != Kind::Overlay || state.is_typed.get() {
        if let Some(reply) = focus_message(state, surface, message, wparam, lparam) {
            return reply;
        }
    }
    match message {
        WM_MOUSEMOVE => {
            if !state.tracking.replace(true) {
                let mut track = TRACKMOUSEEVENT {
                    cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                    dwFlags: TME_LEAVE,
                    hwndTrack: hwnd,
                    dwHoverTime: 0,
                };
                let _ = TrackMouseEvent(&mut track);
            }
            let (x, y) = client_point(lparam);
            push(AppEvent::PointerMove(surface, x, y));
        }
        WM_MOUSELEAVE => {
            state.tracking.set(false);
            push(AppEvent::PointerLeave(surface));
        }
        WM_LBUTTONDOWN => {
            SetCapture(hwnd);
            let (x, y) = client_point(lparam);
            push(AppEvent::PointerDown(surface, x, y));
        }
        WM_LBUTTONUP => {
            let (x, y) = client_point(lparam);
            push(AppEvent::PointerUp(surface, x, y));
            let _ = ReleaseCapture();
        }
        // Windows sends it to the window under the pointer, also without the focus.
        WM_MOUSEWHEEL => {
            let delta = (wparam.0 >> 16) as u16 as i16;
            push(AppEvent::Wheel(
                surface,
                f32::from(delta) / WHEEL_DELTA as f32,
            ));
        }
        // Follows `PointerUp` after a normal release, when it has no effect.
        WM_CAPTURECHANGED => push(AppEvent::CaptureLost),
        WM_RBUTTONUP => {
            let (x, y) = client_point(lparam);
            push(AppEvent::ContextMenu(surface, x, y));
        }
        WM_MBUTTONUP => {
            let (x, y) = client_point(lparam);
            push(AppEvent::MiddleClick(surface, x, y));
        }
        WM_MOUSEACTIVATE => return LRESULT(MA_NOACTIVATE as isize),
        WM_SETCURSOR if surface == Surface::Eyedropper => {
            SetCursor(LoadCursorW(None, IDC_CROSS).ok());
            return LRESULT(1);
        }
        WM_ERASEBKGND => return LRESULT(1),
        WM_INPUT => {
            if is_button_press(lparam) {
                push(AppEvent::GlobalMouseDown);
            }
            return DefWindowProcW(hwnd, message, wparam, lparam);
        }
        WM_TIMER => {
            let _ = KillTimer(Some(hwnd), wparam.0);
            if let Some(timer) = wparam.0.checked_sub(1).and_then(|i| TIMERS.get(i)) {
                push(AppEvent::Timer(*timer));
            }
        }
        WM_ICONS_READY => push(AppEvent::IconsReady),
        WM_SYSTEM_CHANGED => push(AppEvent::SystemChanged),
        WM_WAVE_MOVED => push(AppEvent::WaveMoved),
        WM_CLIPBOARDUPDATE => push(AppEvent::ClipboardChanged),
        WM_PIXELS_SEEN => push(AppEvent::PixelsSeen),
        WM_HOTKEY => {
            if let Some(event) = hotkeys::event_of(wparam.0) {
                push(event);
            }
        }
        WM_WIN_KEY => {
            if let Some(event) = win_key::event_of(wparam.0) {
                push(event);
            }
        }
        WM_SWITCH_KEY => {
            if let Some(event) = win_key::switch_event_of(wparam.0, lparam.0) {
                push(event);
            }
        }
        WM_POWERBROADCAST => {
            if surface == Surface::Dock {
                push(power::event_of(wparam, lparam));
            }
            return LRESULT(1);
        }
        WM_WIN_EVENTS => {
            let bits = win_tracker::take_pending_events();
            for (bit, event) in [
                // First, and in the order of what has happened.
                (WIN_EVENT_PRESSED, AppEvent::MinimizePressed),
                (WIN_EVENT_LET_GO, AppEvent::MinimizeLetGo),
                (WIN_EVENT_MINIMIZED, AppEvent::WindowsMinimized),
                (WIN_EVENT_WINDOWS, AppEvent::WindowsChanged),
                (WIN_EVENT_FOREGROUND, AppEvent::ForegroundChanged),
                (WIN_EVENT_MOVED, AppEvent::ForegroundMoved),
                (WIN_EVENT_TASKBAR, AppEvent::TaskbarShown),
                (WIN_EVENT_FLYOUT, AppEvent::FlyoutShown),
            ] {
                if bits & bit != 0 {
                    push(event);
                }
            }
        }
        // Every top-level window receives these. One report is enough.
        WM_DPICHANGED | WM_DISPLAYCHANGE if surface == Surface::Dock => {
            push(AppEvent::DisplayChanged);
        }
        WM_SETTINGCHANGE if surface == Surface::Dock => push(AppEvent::SettingsChanged),
        WM_TIMECHANGE if surface == Surface::Dock => push(AppEvent::TimeChanged),
        WM_CLOSE => push(AppEvent::Exit),
        // The process may be terminated right after these return, so Windows gets
        // everything back here rather than from the event queue.
        WM_QUERYENDSESSION => {
            taskbar::restore_taskbar();
            anim_guard::restore_animation();
            return LRESULT(1);
        }
        WM_ENDSESSION => {
            taskbar::restore_taskbar();
            anim_guard::restore_animation();
            if wparam.0 != 0 {
                push(AppEvent::SessionEnding);
            }
        }
        // Registration returns 0 on failure, and 0 is `WM_NULL`.
        _ if state.taskbar_created != 0
            && message == state.taskbar_created
            && surface == Surface::Dock =>
        {
            push(AppEvent::ExplorerRestarted);
        }
        _ => return DefWindowProcW(hwnd, message, wparam, lparam),
    }
    LRESULT(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;
    use crate::core::events::{Key, KeyPress, Shortcut};
    use crate::platform::live_test_lock;
    use windows::Win32::Foundation::{LPARAM, RECT, WPARAM};
    use windows::Win32::Graphics::Gdi::GetWindowRgnBox;
    use windows::Win32::UI::Input::KeyboardAndMouse::{VK_BACK, VK_DOWN, VK_F4};
    use windows::Win32::UI::WindowsAndMessaging::*;

    use windows::core::w;

    fn monitor(left: i32, w: i32, h: i32, dpi: u32) -> MonitorInfo {
        let bounds = RectPx::new(left, 0, left + w, h);
        MonitorInfo {
            bounds,
            work: bounds,
            dpi,
        }
    }

    /// The dock shows the latest settings, not every step on the way.
    #[test]
    fn consecutive_settings_are_coalesced() {
        let queue = EventQueue::default();
        let preview = |scale: f32| {
            AppEvent::ConfigPreviewChanged(Box::new(Config {
                scale,
                ..Config::default()
            }))
        };
        queue.push(preview(0.9));
        queue.push(preview(1.0));
        queue.push(AppEvent::CaptureLost);
        queue.push(preview(1.1));
        queue.push(preview(1.2));
        let events: Vec<_> = std::iter::from_fn(|| queue.pop()).collect();
        assert_eq!(events, [preview(1.0), AppEvent::CaptureLost, preview(1.2)]);
    }

    #[test]
    fn the_canvas_hugs_the_bottom_edge_at_every_dpi() {
        for dpi in [96, 120, 144, 192] {
            let info = monitor(0, 1920, 1200, dpi);
            let rect = dock_canvas_rect(&info, 127.0, false);
            assert_eq!((rect.left, rect.right, rect.bottom), (0, 1920, 1200));
            assert_eq!(rect.height(), (127.0 * info.dpi_scale()).ceil() as i32);
        }
        let shifted = dock_canvas_rect(&monitor(-1280, 1280, 720, 96), 100.0, false);
        assert_eq!(shifted, RectPx::new(-1280, 620, 0, 720));
        let tiny = dock_canvas_rect(&monitor(0, 300, 80, 96), 127.0, false);
        assert_eq!(tiny.top, 0, "never taller than the monitor");
    }

    #[test]
    fn the_canvas_stands_on_a_visible_taskbar_only() {
        for dpi in [96, 120, 144] {
            let with_work_bottom = |bottom| MonitorInfo {
                work: RectPx::new(0, 0, 1920, bottom),
                ..monitor(0, 1920, 1200, dpi)
            };
            let canvas = |monitor: &MonitorInfo, hidden| {
                dock_canvas_rect(monitor, 127.0, monitor.has_taskbar_below(hidden))
            };
            let bottom = |work, hidden| canvas(&with_work_bottom(work), hidden).bottom;
            assert_eq!(bottom(1152, false), 1152, "always visible");
            assert_eq!(bottom(1152, true), 1200, "hidden by rust-dock");
            assert_eq!(bottom(1200, false), 1200, "auto-hidden");
            assert_eq!(bottom(1198, false), 1200, "auto-hidden, with its strip");
            let height = canvas(&with_work_bottom(1152), false).height();
            assert_eq!(height, (127.0 * dpi as f32 / 96.0).ceil() as i32);
        }
        let top_taskbar = MonitorInfo {
            work: RectPx::new(0, 48, 1920, 1200),
            ..monitor(0, 1920, 1200, 96)
        };
        assert!(!top_taskbar.has_taskbar_below(false));
    }

    #[test]
    fn consecutive_pointer_moves_are_coalesced() {
        let queue = EventQueue::default();
        queue.push(AppEvent::PointerMove(Surface::Dock, 1, 1));
        queue.push(AppEvent::PointerMove(Surface::Dock, 2, 2));
        queue.push(AppEvent::PointerMove(Surface::Popover, 3, 3));
        queue.push(AppEvent::PointerUp(Surface::Popover, 3, 3));
        assert_eq!(
            queue.pop(),
            Some(AppEvent::PointerMove(Surface::Dock, 2, 2))
        );
        assert_eq!(
            queue.pop(),
            Some(AppEvent::PointerMove(Surface::Popover, 3, 3))
        );
        assert_eq!(
            queue.pop(),
            Some(AppEvent::PointerUp(Surface::Popover, 3, 3))
        );
        assert_eq!(queue.pop(), None);
    }

    #[test]
    fn wm_close_requests_exit_and_only_drop_destroys_the_window() {
        let _live = live_test_lock();
        let queue = Rc::new(EventQueue::default());
        let window = OverlayWindow::new(Surface::Dock, queue.clone()).unwrap();
        let hwnd = window.hwnd();
        unsafe {
            SendMessageW(hwnd, WM_CLOSE, Some(WPARAM(0)), Some(LPARAM(0)));
            assert!(IsWindow(Some(hwnd)).as_bool());
            assert_eq!(queue.pop(), Some(AppEvent::Exit));
            let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32;
            for style in [
                WS_EX_TOPMOST,
                WS_EX_TOOLWINDOW,
                WS_EX_NOACTIVATE,
                WS_EX_NOREDIRECTIONBITMAP,
            ] {
                assert_ne!(ex & style.0, 0, "{style:?}");
            }
            drop(window);
            assert!(!IsWindow(Some(hwnd)).as_bool());
        }
    }

    #[test]
    fn news_about_the_system_arrives_once() {
        let _live = live_test_lock();
        let queue = Rc::new(EventQueue::default());
        let dock = OverlayWindow::new(Surface::Dock, queue.clone()).unwrap();
        let popover = OverlayWindow::new(Surface::ControlCenter, queue.clone()).unwrap();
        let send = |window: &OverlayWindow, message, wparam| unsafe {
            let reply = SendMessageW(window.hwnd(), message, Some(WPARAM(wparam)), None);
            (reply.0, queue.pop())
        };
        let power = PBT_APMPOWERSTATUSCHANGE as usize;
        let agrees = 1; // Zero would refuse a request to suspend.
        assert_eq!(
            send(&dock, WM_POWERBROADCAST, power),
            (agrees, Some(AppEvent::PowerChanged))
        );
        assert_eq!(send(&popover, WM_POWERBROADCAST, power), (agrees, None));
        assert_eq!(
            send(&dock, WM_SYSTEM_CHANGED, 0),
            (0, Some(AppEvent::SystemChanged))
        );
    }

    #[test]
    fn a_window_can_take_the_pointer_back() {
        let _live = live_test_lock();
        let queue = Rc::new(EventQueue::default());
        let window = OverlayWindow::new(Surface::Dock, queue.clone()).unwrap();
        assert!(!window.has_pointer());
        window.capture_pointer();
        assert!(window.has_pointer());
        // SAFETY: plain call.
        unsafe { ReleaseCapture() }.unwrap();
        assert_eq!(queue.pop(), Some(AppEvent::CaptureLost));
        assert!(!window.has_pointer());
        window.capture_pointer();
        assert!(window.has_pointer() && queue.pop().is_none());
    }

    #[test]
    fn a_watched_key_arrives_as_an_event() {
        let _live = live_test_lock();
        let queue = Rc::new(EventQueue::default());
        let window = OverlayWindow::new(Surface::Dock, queue.clone()).unwrap();
        for (id, event) in [
            (1, Some(AppEvent::Key(Key::Escape))),
            (16, Some(AppEvent::Shortcut(Shortcut::PowerMenu))),
            (17, Some(AppEvent::Shortcut(Shortcut::Launcher))),
            (18, Some(AppEvent::Shortcut(Shortcut::Project))),
            (20, Some(AppEvent::Shortcut(Shortcut::Overview))),
            (99, None),
        ] {
            // SAFETY: a plain message to our own window.
            unsafe { SendMessageW(window.hwnd(), WM_HOTKEY, Some(WPARAM(id)), None) };
            assert_eq!(queue.pop(), event);
        }
    }

    #[test]
    fn the_wheel_works_without_the_focus() {
        let _live = live_test_lock();
        let queue = Rc::new(EventQueue::default());
        let surface = Surface::ControlCenter;
        let window = OverlayWindow::new(surface, queue.clone()).unwrap();
        for (delta, notches) in [(120i16, 1.0), (-240, -2.0), (-12, -0.1)] {
            let wheel = WPARAM((delta as u16 as usize) << 16);
            // SAFETY: a message to our own window.
            unsafe { SendMessageW(window.hwnd(), WM_MOUSEWHEEL, Some(wheel), None) };
            assert_eq!(queue.pop(), Some(AppEvent::Wheel(surface, notches)));
        }
    }

    #[test]
    fn a_window_with_the_focus_reports_what_is_typed() {
        let _live = live_test_lock();
        let queue = Rc::new(EventQueue::default());
        let surface = Surface::Launcher;
        let window = OverlayWindow::with_focus(surface, queue.clone()).unwrap();
        let send = |message, wparam: usize| unsafe {
            let reply = SendMessageW(window.hwnd(), message, Some(WPARAM(wparam)), None);
            (reply.0, queue.pop())
        };
        // SAFETY: a read-only query of our own window.
        let style = unsafe { GetWindowLongPtrW(window.hwnd(), GWL_EXSTYLE) } as u32;
        assert_eq!(style & WS_EX_NOACTIVATE.0, 0);
        assert_ne!(style & WS_EX_TOOLWINDOW.0, 0, "not in Alt+Tab");

        let typed = |c| Some(AppEvent::Typed(surface, c));
        assert_eq!(send(WM_CHAR, 'a' as usize).1, typed('a'));
        assert_eq!(send(WM_CHAR, 0xE9).1, typed('é'));
        // Characters beyond the first 65536 arrive in two halves.
        assert_eq!(send(WM_CHAR, 0xD83D).1, None);
        assert_eq!(send(WM_CHAR, 0xDE00).1, typed('\u{1F600}'));
        assert_eq!(send(WM_CHAR, 0xDE00).1, None, "half of a character");
        assert_eq!(send(WM_CHAR, 'b' as usize).1, typed('b'));

        for (message, key) in [
            (WM_KEYDOWN, VK_DOWN),
            (WM_KEYDOWN, VK_BACK),
            (WM_SYSKEYDOWN, VK_F4),
        ] {
            let press = KeyPress {
                code: key.0,
                ..KeyPress::default()
            };
            let expected = Some(AppEvent::KeyDown(surface, press));
            assert_eq!(send(message, key.0.into()), (0, expected));
        }
        // Windows repeats a key that is held, and tells that it was already down.
        let held = unsafe {
            let (key, was_down) = (WPARAM(VK_DOWN.0.into()), LPARAM(1 << 30));
            SendMessageW(window.hwnd(), WM_KEYDOWN, Some(key), Some(was_down));
            queue.pop()
        };
        assert!(matches!(held, Some(AppEvent::KeyDown(_, press)) if press.is_repeated));
        let expected = Some(AppEvent::KeyUp(surface));
        assert_eq!(send(WM_KEYUP, VK_DOWN.0.into()), (0, expected));
        // Alt would open a menu that does not exist, and take the next key.
        assert_eq!(send(WM_SYSCOMMAND, SC_KEYMENU as usize), (0, None));

        let wheel = |delta: i16| (delta as u16 as usize) << 16;
        for (delta, notches) in [(120, 1.0), (-120, -1.0), (-30, -0.25)] {
            let expected = Some(AppEvent::Wheel(surface, notches));
            assert_eq!(send(WM_MOUSEWHEEL, wheel(delta)).1, expected);
        }
        let inactive = send(WM_ACTIVATE, WA_INACTIVE as usize).1;
        assert_eq!(inactive, Some(AppEvent::Deactivated(surface)));
        assert_eq!(send(WM_ACTIVATE, WA_ACTIVE as usize).1, None);
        assert_ne!(send(WM_MOUSEACTIVATE, 0).0, MA_NOACTIVATE as isize);
    }

    #[test]
    fn a_dialog_can_be_moved_and_closed_on_its_own() {
        let _live = live_test_lock();
        let queue = Rc::new(EventQueue::default());
        let surface = Surface::Settings;
        let window = OverlayWindow::dialog(surface, w!("test"), queue.clone()).unwrap();
        window.move_to(&RectPx::new(100, 300, 500, 600));
        window.set_drag_area(40, 60);
        let send = |message, wparam: usize, x: i32, y: i32| unsafe {
            let point = LPARAM(((y as isize) << 16) | (x as isize & 0xFFFF));
            SendMessageW(window.hwnd(), message, Some(WPARAM(wparam)), Some(point)).0 as u32
        };
        // SAFETY: read-only queries of our own window.
        let (style, ex) = unsafe {
            let long = |index| GetWindowLongPtrW(window.hwnd(), index) as u32;
            (long(GWL_STYLE), long(GWL_EXSTYLE))
        };
        assert_eq!(
            ex & (WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE).0,
            0
        );
        assert_eq!(style & WS_THICKFRAME.0, 0, "it has a fixed size");
        // The client area is the whole window.
        let mut client = RECT::default();
        unsafe { GetClientRect(window.hwnd(), &mut client) }.unwrap();
        assert_eq!((client.right, client.bottom), (400, 300));
        for (x, y, expected) in [
            (110, 310, HTCAPTION),
            (430, 339, HTCAPTION),
            (450, 310, HTCLIENT), // the button that closes it
            (110, 341, HTCLIENT),
        ] {
            assert_eq!(send(WM_NCHITTEST, 0, x, y), expected, "{x}, {y}");
        }
        while queue.pop().is_some() {}
        send(WM_CLOSE, 0, 0, 0);
        assert_eq!(queue.pop(), Some(AppEvent::CloseRequested(surface)));
        // SAFETY: plain call.
        assert!(unsafe { IsWindow(Some(window.hwnd())) }.as_bool());
        send(WM_CHAR, 'a' as usize, 0, 0);
        assert_eq!(queue.pop(), Some(AppEvent::Typed(surface, 'a')));
        for (state, expected) in [
            (WA_CLICKACTIVE, AppEvent::Activated(surface)),
            (WA_INACTIVE, AppEvent::Deactivated(surface)),
            (WA_ACTIVE, AppEvent::Activated(surface)),
        ] {
            send(WM_ACTIVATE, state as usize, 0, 0);
            assert_eq!(queue.pop(), Some(expected));
            // Windows may really give it the focus now.
            while queue.pop().is_some() {}
        }
        // Not `DisplayChanged`, which is for the dock.
        send(WM_DPICHANGED, 0x0090_0090, 0, 0);
        assert_eq!(queue.pop(), Some(AppEvent::DpiChanged(surface)));
        // Another program may minimize every window.
        // SAFETY: plain calls with our own window.
        unsafe {
            let _ = ShowWindow(window.hwnd(), SW_MINIMIZE);
            assert!(IsIconic(window.hwnd()).as_bool());
            window.activate();
            assert!(!IsIconic(window.hwnd()).as_bool());
        }
    }

    #[test]
    fn other_windows_take_no_keys() {
        let _live = live_test_lock();
        let queue = Rc::new(EventQueue::default());
        let window = OverlayWindow::new(Surface::Dock, queue.clone()).unwrap();
        for (message, wparam) in [
            (WM_CHAR, 'a' as usize),
            (WM_KEYDOWN, VK_DOWN.0.into()),
            (WM_ACTIVATE, WA_INACTIVE as usize),
        ] {
            // SAFETY: a plain message to our own window.
            unsafe { SendMessageW(window.hwnd(), message, Some(WPARAM(wparam)), None) };
            assert_eq!(queue.pop(), None);
        }
        // SAFETY: the same.
        let reply = unsafe { SendMessageW(window.hwnd(), WM_MOUSEACTIVATE, None, None) };
        assert_eq!(reply.0, MA_NOACTIVATE as isize);
    }

    /// The Control Center, while it asks for a password.
    #[test]
    fn an_overlay_can_be_typed_into_for_a_while() {
        let _live = live_test_lock();
        let queue = Rc::new(EventQueue::default());
        let surface = Surface::ControlCenter;
        let window = OverlayWindow::new(surface, queue.clone()).unwrap();
        let send = |message, wparam: usize| {
            // SAFETY: a plain message to our own window.
            unsafe { SendMessageW(window.hwnd(), message, Some(WPARAM(wparam)), None) };
            queue.pop()
        };
        let messages = [
            (WM_CHAR, 'a' as usize, AppEvent::Typed(surface, 'a')),
            (
                WM_ACTIVATE,
                WA_INACTIVE as usize,
                AppEvent::Deactivated(surface),
            ),
        ];
        for _ in 0..2 {
            window.set_typed(true);
            for (message, wparam, event) in messages.clone() {
                assert_eq!(send(message, wparam), Some(event));
            }
            window.set_typed(false);
            for (message, wparam, _) in messages.clone() {
                assert_eq!(send(message, wparam), None);
            }
        }
        // SAFETY: a read-only query of our own window.
        let style = unsafe { GetWindowLongPtrW(window.hwnd(), GWL_EXSTYLE) } as u32;
        assert_ne!(style & WS_EX_NOACTIVATE.0, 0);
    }

    #[test]
    fn the_region_bounds_the_hit_test_area() {
        let _live = live_test_lock();
        let queue = Rc::new(EventQueue::default());
        let mut window = OverlayWindow::new(Surface::Dock, queue).unwrap();
        let region_box = |window: &OverlayWindow| unsafe {
            let mut rect = RECT::default();
            GetWindowRgnBox(window.hwnd(), &mut rect);
            RectPx::new(rect.left, rect.top, rect.right, rect.bottom)
        };
        window.set_region(&[RectPx::new(10, 20, 110, 60), RectPx::new(40, 5, 80, 30)]);
        assert_eq!(region_box(&window), RectPx::new(10, 5, 110, 60));
        window.set_region(&[RectPx::new(0, 98, 300, 100)]);
        assert_eq!(region_box(&window), RectPx::new(0, 98, 300, 100));
        window.set_region(&[]);
        assert_eq!(region_box(&window), RectPx::default());
    }
}
