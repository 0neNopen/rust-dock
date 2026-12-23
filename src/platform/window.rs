//! Overlay windows: creation, input, tight regions and timers.

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::ffi::c_void;
use std::rc::Rc;
use std::sync::Once;

use windows::core::{w, Result, PCWSTR};
use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    CombineRgn, CreateRectRgn, CreateRoundRectRgn, DeleteObject, GetMonitorInfoW, MonitorFromPoint,
    SetWindowRgn, HRGN, MONITORINFO, MONITOR_DEFAULTTOPRIMARY, RGN_DIFF, RGN_OR,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::WM_MOUSELEAVE;
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    ReleaseCapture, SetCapture, TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT,
};
use windows::Win32::UI::Input::{
    GetRawInputData, RegisterRawInputDevices, HRAWINPUT, RAWINPUT, RAWINPUTDEVICE, RAWINPUTHEADER,
    RIDEV_INPUTSINK, RIDEV_REMOVE, RID_INPUT, RIM_TYPEMOUSE,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GetCursorPos, GetWindowLongPtrW, GetWindowRect,
    IsWindow, KillTimer, LoadCursorW, RegisterClassExW, RegisterWindowMessageW, SetTimer,
    SetWindowLongPtrW, SetWindowPos, ShowWindow, CREATESTRUCTW, GWLP_USERDATA, HWND_TOPMOST,
    IDC_ARROW, MA_NOACTIVATE, RI_MOUSE_BUTTON_4_DOWN, RI_MOUSE_BUTTON_5_DOWN,
    RI_MOUSE_LEFT_BUTTON_DOWN, RI_MOUSE_MIDDLE_BUTTON_DOWN, RI_MOUSE_RIGHT_BUTTON_DOWN,
    SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SW_HIDE, SW_SHOWNOACTIVATE, WM_APP,
    WM_CAPTURECHANGED, WM_CLOSE, WM_DISPLAYCHANGE, WM_DPICHANGED, WM_ENDSESSION, WM_ERASEBKGND,
    WM_HOTKEY, WM_INPUT, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEACTIVATE, WM_MOUSEMOVE, WM_NCCREATE,
    WM_POWERBROADCAST, WM_QUERYENDSESSION, WM_RBUTTONUP, WM_SETTINGCHANGE, WM_TIMECHANGE, WM_TIMER,
    WNDCLASSEXW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_NOREDIRECTIONBITMAP, WS_EX_TOOLWINDOW,
    WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
};

use super::{hotkeys, taskbar, win_tracker};
use crate::core::events::{AppEvent, Surface, TimerId};
use crate::core::geometry::RectPx;

/// Posted by the icon worker when results are waiting.
pub const WM_ICONS_READY: u32 = WM_APP + 1;
/// Posted by the window event hook. See `win_tracker::take_pending_events`.
pub const WM_WIN_EVENTS: u32 = WM_APP + 2;
/// A report from `SystemControls` is ready. `WM_APP + 3` is the tray icon.
pub const WM_SYSTEM_CHANGED: u32 = WM_APP + 4;

pub const WIN_EVENT_WINDOWS: u32 = 1;
pub const WIN_EVENT_FOREGROUND: u32 = 2;
pub const WIN_EVENT_MOVED: u32 = 4;
pub const WIN_EVENT_TASKBAR: u32 = 8;

const CLASS_NAME: PCWSTR = w!("RustDockOverlay");

/// Events from window procedures, drained by the app loop after each message.
/// Queueing keeps window procedures free of re-entrant application state.
#[derive(Default)]
pub struct EventQueue(RefCell<VecDeque<AppEvent>>);

impl EventQueue {
    pub fn push(&self, event: AppEvent) {
        let mut queue = self.0.borrow_mut();
        if let (Some(AppEvent::PointerMove(last, ..)), AppEvent::PointerMove(next, ..)) =
            (queue.back(), &event)
        {
            if last == next {
                queue.pop_back();
            }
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
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    let (mut dpi, mut dpi_y) = (96, 96);
    // SAFETY: all out pointers are valid. On failure the defaults remain.
    unsafe {
        let monitor = MonitorFromPoint(POINT::default(), MONITOR_DEFAULTTOPRIMARY);
        let _ = GetMonitorInfoW(monitor, &mut info);
        let _ = GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi, &mut dpi_y);
    }
    MonitorInfo {
        bounds: rect_px(&info.rcMonitor),
        work: rect_px(&info.rcWork),
        dpi,
    }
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
    /// `TrackMouseEvent` is armed.
    tracking: Cell<bool>,
    taskbar_created: u32,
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

/// A borderless topmost overlay that never takes the focus.
pub struct OverlayWindow {
    hwnd: HWND,
    region: Option<Region>,
    visible: bool,
    /// Referenced by `GWLP_USERDATA` until `drop` clears it.
    _state: Box<WindowState>,
}

impl OverlayWindow {
    pub fn new(surface: Surface, queue: Rc<EventQueue>) -> Result<Self> {
        Self::create(Some(surface), queue)
    }

    /// A window that lets every click through, to windows of any process.
    pub fn click_through(queue: Rc<EventQueue>) -> Result<Self> {
        Self::create(None, queue)
    }

    fn create(surface: Option<Surface>, queue: Rc<EventQueue>) -> Result<Self> {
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
                tracking: Cell::new(false),
                taskbar_created: RegisterWindowMessageW(w!("TaskbarCreated")),
            });
            let mut style =
                WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_NOREDIRECTIONBITMAP;
            if surface.is_none() {
                // Unlike `HTTRANSPARENT`, these two work across processes.
                style |= WS_EX_LAYERED | WS_EX_TRANSPARENT;
            }
            let hwnd = CreateWindowExW(
                style,
                CLASS_NAME,
                w!("rust-dock"),
                WS_POPUP,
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
            if SetWindowRgn(self.hwnd, Some(handle), false) == 0 {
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
                let _ = DestroyWindow(self.hwnd);
            }
        }
    }
}

const TIMERS: [TimerId; 6] = [
    TimerId::PreviewIntent,
    TimerId::Leave,
    TimerId::Refresh,
    TimerId::Geometry,
    TimerId::IdleTrim,
    TimerId::Clock,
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
        // Follows `PointerUp` after a normal release, when it has no effect.
        WM_CAPTURECHANGED => push(AppEvent::CaptureLost),
        WM_RBUTTONUP => {
            let (x, y) = client_point(lparam);
            push(AppEvent::ContextMenu(surface, x, y));
        }
        WM_MOUSEACTIVATE => return LRESULT(MA_NOACTIVATE as isize),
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
        WM_HOTKEY => {
            if let Some(event) = hotkeys::event_of(wparam.0) {
                push(event);
            }
        }
        WM_POWERBROADCAST => {
            if surface == Surface::Dock {
                push(AppEvent::PowerChanged);
            }
            return LRESULT(1);
        }
        WM_WIN_EVENTS => {
            let bits = win_tracker::take_pending_events();
            for (bit, event) in [
                (WIN_EVENT_WINDOWS, AppEvent::WindowsChanged),
                (WIN_EVENT_FOREGROUND, AppEvent::ForegroundChanged),
                (WIN_EVENT_MOVED, AppEvent::ForegroundMoved),
                (WIN_EVENT_TASKBAR, AppEvent::TaskbarShown),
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
        // The process may be terminated right after these return, so the taskbar
        // is restored here rather than from the event queue.
        WM_QUERYENDSESSION => {
            taskbar::restore_taskbar();
            return LRESULT(1);
        }
        WM_ENDSESSION => {
            taskbar::restore_taskbar();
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
    use crate::core::events::Key;
    use crate::platform::live_test_lock;
    use windows::Win32::Foundation::{LPARAM, RECT, WPARAM};
    use windows::Win32::Graphics::Gdi::GetWindowRgnBox;
    use windows::Win32::UI::WindowsAndMessaging::*;

    fn monitor(left: i32, w: i32, h: i32, dpi: u32) -> MonitorInfo {
        let bounds = RectPx::new(left, 0, left + w, h);
        MonitorInfo {
            bounds,
            work: bounds,
            dpi,
        }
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
    fn a_watched_key_arrives_as_an_event() {
        let _live = live_test_lock();
        let queue = Rc::new(EventQueue::default());
        let window = OverlayWindow::new(Surface::Dock, queue.clone()).unwrap();
        for (id, event) in [
            (1, Some(AppEvent::Key(Key::Escape))),
            (hotkeys::POWER_MENU as usize, Some(AppEvent::PowerMenuKey)),
            (99, None),
        ] {
            // SAFETY: a plain message to our own window.
            unsafe { SendMessageW(window.hwnd(), WM_HOTKEY, Some(WPARAM(id)), None) };
            assert_eq!(queue.pop(), event);
        }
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
