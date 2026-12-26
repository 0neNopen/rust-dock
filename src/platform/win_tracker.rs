//! Taskbar-eligible windows: enumeration, change events and window actions.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use windows::core::{w, Error, Result, BOOL, HSTRING, PCWSTR, PWSTR};
use windows::Win32::Foundation::{
    ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND, ERROR_SUCCESS, HWND, LPARAM, PROPERTYKEY, RECT,
    WIN32_ERROR, WPARAM,
};
use windows::Win32::Graphics::Dwm::{
    DwmGetWindowAttribute, DWMWA_CAPTION_BUTTON_BOUNDS, DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS,
};
use windows::Win32::Storage::EnhancedStorage::{
    PKEY_AppUserModel_ID, PKEY_AppUserModel_RelaunchCommand,
    PKEY_AppUserModel_RelaunchDisplayNameResource, PKEY_AppUserModel_RelaunchIconResource,
    PKEY_FileDescription,
};
use windows::Win32::Storage::Packaging::Appx::GetApplicationUserModelId;
use windows::Win32::System::Com::StructuredStorage::PropVariantToStringAlloc;
use windows::Win32::System::Com::{
    CoAllowSetForegroundWindow, CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize,
    CLSCTX_LOCAL_SERVER, COINIT_APARTMENTTHREADED,
};
use windows::Win32::System::Threading::GetCurrentProcessId;
use windows::Win32::UI::Accessibility::{SetWinEventHook, UnhookWinEvent, HWINEVENTHOOK};
use windows::Win32::UI::HiDpi::{GetDpiForWindow, GetSystemMetricsForDpi};
use windows::Win32::UI::Shell::PropertiesSystem::{IPropertyStore, SHGetPropertyStoreForWindow};
use windows::Win32::UI::Shell::{
    ApplicationActivationManager, IApplicationActivationManager, IShellItem, IShellItem2,
    SHCreateItemFromParsingName, SHLoadIndirectString, ShellExecuteExW, AO_NONE,
    SEE_MASK_FLAG_NO_UI, SEE_MASK_NOASYNC, SHELLEXECUTEINFOW, SIGDN_NORMALDISPLAY,
};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, FindWindowExW, GetAncestor, GetForegroundWindow, GetWindow, GetWindowLongPtrW,
    GetWindowPlacement, GetWindowRect, GetWindowTextW, GetWindowThreadProcessId, IsIconic,
    IsWindowVisible, PostMessageW, SetForegroundWindow, ShowWindowAsync, SwitchToThisWindow,
    CHILDID_SELF, EVENT_OBJECT_CLOAKED, EVENT_OBJECT_CREATE, EVENT_OBJECT_DESTROY,
    EVENT_OBJECT_HIDE, EVENT_OBJECT_LOCATIONCHANGE, EVENT_OBJECT_NAMECHANGE, EVENT_OBJECT_SHOW,
    EVENT_OBJECT_UNCLOAKED, EVENT_SYSTEM_CAPTUREEND, EVENT_SYSTEM_CAPTURESTART,
    EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_MINIMIZEEND, EVENT_SYSTEM_MINIMIZESTART,
    EVENT_SYSTEM_MOVESIZEEND, GA_ROOT, GWL_EXSTYLE, GWL_STYLE, GW_OWNER, OBJID_WINDOW,
    SM_CXPADDEDBORDER, SM_CXSIZEFRAME, SW_MINIMIZE, SW_RESTORE, SW_SHOWNORMAL, WINDOWPLACEMENT,
    WINEVENT_OUTOFCONTEXT, WINEVENT_SKIPOWNPROCESS, WM_CLOSE, WPF_RESTORETOMAXIMIZED,
    WS_EX_APPWINDOW, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_THICKFRAME,
};

use super::window::{
    cursor_position, rect_px, MonitorInfo, WIN_EVENT_FLYOUT, WIN_EVENT_FOREGROUND,
    WIN_EVENT_LET_GO, WIN_EVENT_MINIMIZED, WIN_EVENT_MOVED, WIN_EVENT_PRESSED, WIN_EVENT_TASKBAR,
    WIN_EVENT_WINDOWS, WM_WIN_EVENTS,
};
use super::{
    file_name_lower, flyout, hwnd, open_process_for_query, process_image_path, window_class,
    window_id, window_process_id, NUSA_EXE,
};
use crate::core::app_identity::{
    is_browser, is_packaged, is_private, own_app, Identities, WindowIdentity,
};
use crate::core::dock_state::{Process, RunningWindow};
use crate::core::events::WindowId;
use crate::core::geometry::RectPx;
use crate::dock_store::{app_key, same_key, PinnedApp};

const FRAME_CLASS: &str = "ApplicationFrameWindow";

/// What the dock needs to know to decide whether a window belongs on it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WindowTraits {
    pub visible: bool,
    pub owned: bool,
    pub cloaked: bool,
    /// The app inside an `ApplicationFrameWindow` is suspended or hidden.
    pub core_child_cloaked: bool,
    pub ex_style: u32,
    pub width: i32,
    pub height: i32,
    pub class: String,
    pub exe_name: String,
    pub own_process: bool,
}

pub fn is_dock_window(traits: &WindowTraits) -> bool {
    const SHELL_CLASSES: [&str; 5] = [
        "Progman",
        "WorkerW",
        "Shell_TrayWnd",
        "Shell_SecondaryTrayWnd",
        "Windows.UI.Core.CoreWindow",
    ];
    let helper_style = traits.ex_style & (WS_EX_TOOLWINDOW.0 | WS_EX_NOACTIVATE.0) != 0
        && traits.ex_style & WS_EX_APPWINDOW.0 == 0;
    traits.visible
        && !traits.owned
        && !traits.cloaked
        && !traits.core_child_cloaked
        && !helper_style
        && traits.width > 0
        && traits.height > 0
        && !traits.own_process
        && traits.exe_name != NUSA_EXE
        && traits.exe_name != "rust-dock.exe"
        && !SHELL_CLASSES.contains(&traits.class.as_str())
}

/// A name fit for display, never a raw file name or browser identifier.
pub fn friendly_name(description: &str, exe_path: &str) -> String {
    if file_name_lower(exe_path) == "explorer.exe" {
        return "File Explorer".to_owned();
    }
    let description = description.trim();
    if !description.is_empty() && !description.to_lowercase().ends_with(".exe") {
        return description.to_owned();
    }
    let stem = Path::new(exe_path)
        .file_stem()
        .map(|stem| stem.to_string_lossy().into_owned())
        .unwrap_or_default();
    let mut chars = stem.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => "App".to_owned(),
    }
}

/// The parsing name of an app for the shell namespace.
pub fn shell_path(exe_path: &str, aumid: Option<&str>) -> String {
    match aumid.filter(|id| !id.is_empty()) {
        Some(aumid) => format!("shell:AppsFolder\\{aumid}"),
        None => exe_path.to_owned(),
    }
}

/// Copies and frees a string that the shell allocated.
///
/// # Safety
/// `text` must be null or a NUL-terminated string from `CoTaskMemAlloc`.
pub(crate) unsafe fn take_shell_string(text: PWSTR) -> String {
    if text.is_null() {
        return String::new();
    }
    let copy = String::from_utf16_lossy(text.as_wide());
    CoTaskMemFree(Some(text.0.cast_const().cast()));
    copy
}

/// The display name of an app, from its package or its version resource.
pub fn lookup_app_name(exe_path: &str, aumid: Option<&str>) -> String {
    let path = HSTRING::from(shell_path(exe_path, aumid));
    // SAFETY: COM is initialized on every thread that calls this, and returned
    // strings are owned by the caller.
    let name = unsafe {
        if aumid.is_some_and(|id| !id.is_empty()) {
            SHCreateItemFromParsingName::<_, _, IShellItem>(&path, None)
                .and_then(|item| item.GetDisplayName(SIGDN_NORMALDISPLAY))
                .map(|text| take_shell_string(text))
        } else {
            SHCreateItemFromParsingName::<_, _, IShellItem2>(&path, None)
                .and_then(|item| item.GetString(&PKEY_FileDescription))
                .map(|text| take_shell_string(text))
        }
    };
    friendly_name(&name.unwrap_or_default(), exe_path)
}

fn is_cloaked(window: HWND) -> bool {
    let mut cloaked = 0u32;
    // SAFETY: the out pointer matches the attribute's size.
    unsafe {
        DwmGetWindowAttribute(
            window,
            DWMWA_CLOAKED,
            (&raw mut cloaked).cast(),
            size_of::<u32>() as u32,
        )
    }
    .is_ok()
        && cloaked != 0
}

fn window_title(window: HWND) -> String {
    let mut buffer = [0u16; 256];
    // SAFETY: the buffer outlives the call. For other processes this reads the
    // cached caption and never waits for the target.
    let len = unsafe { GetWindowTextW(window, &mut buffer) };
    String::from_utf16_lossy(&buffer[..len.max(0) as usize])
}

fn core_child(frame: HWND) -> Option<HWND> {
    // SAFETY: plain query with a static class name.
    unsafe { FindWindowExW(Some(frame), None, w!("Windows.UI.Core.CoreWindow"), None) }.ok()
}

/// What a window has told the taskbar about itself.
struct WindowProperties(IPropertyStore);

impl WindowProperties {
    fn of(window: HWND) -> Option<Self> {
        // SAFETY: the store is released when it is dropped.
        unsafe { SHGetPropertyStoreForWindow(window) }
            .ok()
            .map(Self)
    }

    /// Empty if the window has not set it.
    fn text(&self, key: &PROPERTYKEY) -> String {
        // SAFETY: the string is owned by the caller.
        unsafe {
            let value = self.0.GetValue(key).ok();
            let text = value.and_then(|value| PropVariantToStringAlloc(&value).ok());
            text.map_or(String::new(), |text| take_shell_string(text))
        }
    }

    fn aumid(&self) -> Option<String> {
        Some(self.text(&PKEY_AppUserModel_ID)).filter(|id| !id.is_empty())
    }

    /// The rest of it, which is set by some of the windows that have an ID.
    fn identity(&self, aumid: String) -> WindowIdentity {
        WindowIdentity {
            aumid,
            command: self.text(&PKEY_AppUserModel_RelaunchCommand),
            name: resolved(&self.text(&PKEY_AppUserModel_RelaunchDisplayNameResource)),
            icon: self.text(&PKEY_AppUserModel_RelaunchIconResource),
        }
    }
}

fn window_aumid(window: HWND) -> Option<String> {
    WindowProperties::of(window)?.aumid()
}

/// The text behind a reference to a resource such as `@C:\\app.dll,-100`.
fn resolved(text: &str) -> String {
    if !text.starts_with('@') {
        return text.to_owned();
    }
    let mut buffer = [0u16; 256];
    // SAFETY: the buffer outlives the call.
    let found = unsafe { SHLoadIndirectString(&HSTRING::from(text), &mut buffer, None) };
    found.map_or(String::new(), |()| super::from_wide(&buffer))
}

#[derive(Debug, Clone)]
struct AppIdentity {
    /// The process that the window belongs to.
    pid: u32,
    /// That of the app itself, which is another one for an app in a frame of Windows.
    app_pid: u32,
    exe_path: String,
    /// Only for packaged apps, which can be launched through it.
    aumid: Option<String>,
}

fn identify(window: HWND, class: &str) -> Option<AppIdentity> {
    let pid = window_process_id(window);
    if class == FRAME_CLASS {
        // The frame belongs to a host process. The app owns the child window.
        let app_pid = core_child(window).map_or(pid, window_process_id);
        let process = open_process_for_query(app_pid)?;
        return Some(AppIdentity {
            pid,
            app_pid,
            exe_path: process_image_path(&process)?,
            // Set late during launch. Until then the window is skipped, and
            // uncloaking it triggers the next enumeration.
            aumid: Some(window_aumid(window)?),
        });
    }
    let (exe_path, aumid) = app_of_process(pid)?;
    Some(AppIdentity {
        pid,
        app_pid: pid,
        exe_path,
        aumid,
    })
}

/// The executable of a process, and the AUMID if it belongs to a packaged app.
pub(crate) fn app_of_process(pid: u32) -> Option<(String, Option<String>)> {
    let process = open_process_for_query(pid)?;
    let mut buffer = [0u16; 256];
    let mut len = buffer.len() as u32;
    // SAFETY: `len` holds the buffer capacity. The call fails for processes
    // without package identity, which is the common case.
    let packaged =
        unsafe { GetApplicationUserModelId(process.0, &mut len, Some(PWSTR(buffer.as_mut_ptr()))) }
            == ERROR_SUCCESS;
    let aumid = packaged.then(|| super::from_wide(&buffer));
    Some((process_image_path(&process)?, aumid))
}

/// Lists dock windows and caches what is slow to look up.
#[derive(Default)]
pub struct WindowTracker {
    identities: HashMap<WindowId, AppIdentity>,
    names: HashMap<String, String>,
    /// The installed apps, by the IDs of their windows.
    installed: Arc<Identities>,
}

impl WindowTracker {
    /// Takes over what the Start Menu has now.
    pub fn set_installed(&mut self, installed: Arc<Identities>) {
        self.installed = installed;
    }

    /// All dock windows in z-order, most recently used first.
    pub fn enumerate(&mut self) -> Vec<RunningWindow> {
        unsafe extern "system" fn collect(window: HWND, list: LPARAM) -> BOOL {
            // SAFETY: `list` is the vector passed to `EnumWindows` below.
            unsafe { (*(list.0 as *mut Vec<HWND>)).push(window) };
            true.into()
        }
        let mut handles: Vec<HWND> = Vec::with_capacity(256);
        // SAFETY: the callback only runs during this call.
        unsafe {
            let _ = EnumWindows(Some(collect), LPARAM(&raw mut handles as isize));
        }

        let windows: Vec<RunningWindow> = handles
            .into_iter()
            .filter_map(|window| self.describe(window))
            .collect();
        let seen: HashSet<WindowId> = windows.iter().map(|w| w.id).collect();
        self.identities.retain(|id, _| seen.contains(id));
        TRACKED.with_borrow_mut(|tracked| *tracked = seen);
        windows
    }

    fn describe(&mut self, window: HWND) -> Option<RunningWindow> {
        // Cheap checks first: most windows are invisible helpers.
        // SAFETY: read-only queries. A window that vanishes reads as hidden.
        let (visible, owned, ex_style) = unsafe {
            (
                IsWindowVisible(window).as_bool(),
                GetWindow(window, GW_OWNER).is_ok_and(|owner| !owner.is_invalid()),
                GetWindowLongPtrW(window, GWL_EXSTYLE) as u32,
            )
        };
        if !visible || owned || is_cloaked(window) {
            return None;
        }
        let class = window_class(window);
        let id = window_id(window);
        let pid = window_process_id(window);
        let identity = match self.identities.get(&id) {
            Some(known) if known.pid == pid => known.clone(),
            _ => identify(window, &class)?,
        };
        let mut rect = RECT::default();
        // SAFETY: valid out pointer. Failure leaves an empty rectangle.
        let minimized = unsafe {
            let _ = GetWindowRect(window, &mut rect);
            IsIconic(window).as_bool()
        };
        let traits = WindowTraits {
            visible,
            owned,
            cloaked: false,
            core_child_cloaked: class == FRAME_CLASS
                && !minimized
                && core_child(window).is_some_and(is_cloaked),
            ex_style,
            width: rect.right - rect.left,
            height: rect.bottom - rect.top,
            exe_name: file_name_lower(&identity.exe_path),
            // SAFETY: no preconditions.
            own_process: pid == unsafe { GetCurrentProcessId() },
            class,
        };
        if !is_dock_window(&traits) {
            return None;
        }
        self.identities.insert(id, identity.clone());
        let title = window_title(window);
        // Classic apps set an ID for each browser profile or installed web app. They may
        // do so at any time, so it is not part of the cached identity. A frame has the ID
        // of its app, which is known already.
        let is_frame = traits.class == FRAME_CLASS;
        let properties = (!is_frame).then(|| WindowProperties::of(window)).flatten();
        let aumid = properties.as_ref().and_then(WindowProperties::aumid);
        let (app, is_host) = match (properties, &aumid) {
            (Some(properties), Some(aumid)) => {
                self.app_of(&properties.identity(aumid.clone()), &identity, &title)
            }
            _ => (
                self.program(&identity.exe_path, identity.aumid.as_deref()),
                false,
            ),
        };
        // The profiles of a browser may have pins of their own.
        let is_plain = !is_host && app.aumid.is_none();
        let window_key = aumid.filter(|_| is_plain);
        let package = identity.aumid.as_deref().and_then(family_of);
        Some(RunningWindow {
            id,
            app,
            window_key: window_key.map(|id| app_key("", Some(&id))),
            title,
            minimized,
            process: Process {
                id: identity.app_pid,
                exe_path: identity.exe_path,
                package: package.map(str::to_owned),
                is_host,
            },
        })
    }

    /// The app of a window with an ID, and whether that is another one than the program
    /// that runs it.
    fn app_of(
        &mut self,
        window: &WindowIdentity,
        process: &AppIdentity,
        title: &str,
    ) -> (PinnedApp, bool) {
        let (exe_path, aumid) = (&process.exe_path, process.aumid.as_deref());
        let is_same = aumid.is_some_and(|id| same_key(id, &window.aumid));
        if let Some(mut app) = own_app(window, exe_path, &self.installed) {
            if app.display_name.is_empty() {
                app.display_name = self.name_of_own(&app, exe_path, title);
            }
            // Edge may run with the ID of the store app that has started it.
            let is_host = !is_same || is_browser(exe_path);
            return (app, is_host);
        }
        // Then this ID is not the one of an ordinary window of the browser.
        let is_borrowed = !is_same && self.installed.get(&window.aumid).is_some();
        (
            self.program(exe_path, aumid.filter(|_| !is_borrowed)),
            false,
        )
    }

    /// An app that has only this window to tell what it is called.
    fn name_of_own(&mut self, app: &PinnedApp, exe_path: &str, title: &str) -> String {
        if let Some(name) = self.names.get(&app.id) {
            return name.clone();
        }
        let name = match &app.aumid {
            Some(id) => lookup_app_name("", Some(id)),
            None if is_private(&app.id) => {
                format!("{} Private Browsing", lookup_app_name(exe_path, None))
            }
            None if title.trim().is_empty() => return lookup_app_name(exe_path, None),
            None => title.trim().to_owned(),
        };
        self.names.insert(app.id.clone(), name.clone());
        name
    }

    /// The app of an ordinary window.
    fn program(&mut self, exe_path: &str, aumid: Option<&str>) -> PinnedApp {
        let id = app_key(exe_path, aumid);
        let name = self.names.entry(id.clone());
        let name = name.or_insert_with(|| lookup_app_name(exe_path, aumid));
        PinnedApp {
            display_name: name.clone(),
            id,
            exe_path: exe_path.to_owned(),
            aumid: aumid.map(str::to_owned),
            ..PinnedApp::default()
        }
    }
}

/// The part of the ID of a packaged app that all apps of its package share.
fn family_of(aumid: &str) -> Option<&str> {
    aumid.split_once('!').map(|(family, _)| family)
}

pub fn foreground_window() -> Option<WindowId> {
    // SAFETY: no preconditions.
    let window = unsafe { GetForegroundWindow() };
    (!window.is_invalid()).then(|| window_id(window))
}

// The hook procedure has no user data, so its state is thread-local. Windows
// calls it on the thread that installed the hooks, while that thread pumps.
thread_local! {
    static TARGET: Cell<WindowId> = const { Cell::new(0) };
    static PENDING: Cell<u32> = const { Cell::new(0) };
    static FOREGROUND: Cell<WindowId> = const { Cell::new(0) };
    static TRACKED: RefCell<HashSet<WindowId>> = RefCell::new(HashSet::new());
    static MINIMIZED: RefCell<Vec<WindowId>> = const { RefCell::new(Vec::new()) };
    static PRESSED: Cell<WindowId> = const { Cell::new(0) };
    static HELD: Cell<WindowId> = const { Cell::new(0) };
}

/// The window whose button to minimize it was pressed since the last call.
pub fn take_pressed() -> Option<WindowId> {
    Some(PRESSED.take()).filter(|id| *id != 0)
}

/// The windows on the dock that were minimized since the last call, whoever did that.
pub fn take_minimized() -> Vec<WindowId> {
    MINIMIZED.take()
}

/// The `WIN_EVENT_*` bits collected since the last call.
pub fn take_pending_events() -> u32 {
    PENDING.take()
}

fn notify(bits: u32) {
    // Without a target, the message would go to this thread instead.
    if TARGET.get() == 0 {
        return;
    }
    let pending = PENDING.get();
    PENDING.set(pending | bits);
    if pending == 0 {
        // SAFETY: posting to a destroyed window fails harmlessly.
        let posted = unsafe {
            PostMessageW(
                Some(hwnd(TARGET.get())),
                WM_WIN_EVENTS,
                WPARAM(0),
                LPARAM(0),
            )
        };
        if posted.is_err() {
            PENDING.set(0);
        }
    }
}

fn is_tracked(id: WindowId) -> bool {
    TRACKED.with_borrow(|tracked| tracked.contains(&id))
}

unsafe extern "system" fn on_win_event(
    _hook: HWINEVENTHOOK,
    event: u32,
    window: HWND,
    object: i32,
    child: i32,
    _thread: u32,
    _time: u32,
) {
    // Carets, cursors and controls report through the same events.
    if object != OBJID_WINDOW.0 || child != CHILDID_SELF as i32 || window.is_invalid() {
        return;
    }
    let id = window_id(window);
    let bits = match event {
        EVENT_SYSTEM_FOREGROUND => WIN_EVENT_FOREGROUND | WIN_EVENT_WINDOWS,
        EVENT_SYSTEM_CAPTURESTART => {
            // Whatever is pressed gets the pointer until it is let go. It may be a part of
            // the window.
            // SAFETY: a read-only query on a handle that may already be stale.
            let id = window_id(unsafe { GetAncestor(window, GA_ROOT) });
            if is_tracked(id) && is_on_minimize_button(id) {
                PRESSED.set(id);
                HELD.set(id);
                WIN_EVENT_PRESSED
            } else {
                0
            }
        }
        EVENT_SYSTEM_CAPTUREEND if HELD.take() != 0 => WIN_EVENT_LET_GO,
        EVENT_SYSTEM_MINIMIZESTART if is_tracked(id) => {
            MINIMIZED.with_borrow_mut(|minimized| minimized.push(id));
            WIN_EVENT_MINIMIZED | WIN_EVENT_WINDOWS | WIN_EVENT_MOVED
        }
        EVENT_SYSTEM_MINIMIZESTART | EVENT_SYSTEM_MINIMIZEEND => {
            WIN_EVENT_WINDOWS | WIN_EVENT_MOVED
        }
        EVENT_SYSTEM_MOVESIZEEND => WIN_EVENT_MOVED,
        EVENT_OBJECT_LOCATIONCHANGE if id == FOREGROUND.get() => WIN_EVENT_MOVED,
        EVENT_OBJECT_DESTROY | EVENT_OBJECT_HIDE | EVENT_OBJECT_NAMECHANGE if is_tracked(id) => {
            WIN_EVENT_WINDOWS
        }
        EVENT_OBJECT_CREATE | EVENT_OBJECT_SHOW | EVENT_OBJECT_CLOAKED | EVENT_OBJECT_UNCLOAKED => {
            // SAFETY: read-only queries on a handle that may already be stale.
            let (root, ex_style) = unsafe {
                (
                    GetAncestor(window, GA_ROOT),
                    GetWindowLongPtrW(window, GWL_EXSTYLE) as u32,
                )
            };
            if root != window {
                // A packaged app cloaks its content inside a frame that belongs
                // to another process, when it is suspended or resumed.
                let cloaking = matches!(event, EVENT_OBJECT_CLOAKED | EVENT_OBJECT_UNCLOAKED);
                if cloaking && !root.is_invalid() && window_class(root) == FRAME_CLASS {
                    WIN_EVENT_WINDOWS
                } else {
                    0
                }
            } else if event == EVENT_OBJECT_SHOW && window_class(window) == "Shell_TrayWnd" {
                WIN_EVENT_TASKBAR
            } else if matches!(event, EVENT_OBJECT_SHOW | EVENT_OBJECT_UNCLOAKED)
                && flyout::recognize(window)
            {
                WIN_EVENT_FLYOUT
            } else if ex_style & WS_EX_TOOLWINDOW.0 != 0 && ex_style & WS_EX_APPWINDOW.0 == 0 {
                0
            } else {
                WIN_EVENT_WINDOWS
            }
        }
        _ => 0,
    };
    if bits != 0 {
        notify(bits);
    }
}

/// Subscribes to window changes. There is no polling.
pub struct WinEventHooks {
    hooks: Vec<HWINEVENTHOOK>,
    /// Move and size events of the foreground process only. System-wide, they
    /// would fire for every cursor movement.
    location: Option<HWINEVENTHOOK>,
    /// Only while somebody wants to know it.
    presses: Option<HWINEVENTHOOK>,
}

impl WinEventHooks {
    /// `target` receives `WM_WIN_EVENTS` on the calling thread.
    pub fn install(target: HWND) -> Self {
        TARGET.set(window_id(target));
        let hooks = [
            (EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_FOREGROUND),
            (EVENT_SYSTEM_MOVESIZEEND, EVENT_SYSTEM_MOVESIZEEND),
            (EVENT_SYSTEM_MINIMIZESTART, EVENT_SYSTEM_MINIMIZEEND),
            (EVENT_OBJECT_CREATE, EVENT_OBJECT_HIDE),
            (EVENT_OBJECT_NAMECHANGE, EVENT_OBJECT_NAMECHANGE),
            (EVENT_OBJECT_CLOAKED, EVENT_OBJECT_UNCLOAKED),
        ]
        .into_iter()
        .filter_map(|(first, last)| hook(first, last, 0, 0))
        .collect();
        let mut this = Self {
            hooks,
            location: None,
            presses: None,
        };
        this.follow_foreground();
        this
    }

    /// Also reports `WIN_EVENT_PRESSED` and `WIN_EVENT_LET_GO`, or does not any more.
    /// Windows tells of each press then, but nobody follows the pointer.
    pub fn watch_presses(&mut self, is_wanted: bool) {
        if is_wanted != self.presses.is_some() {
            let (first, last) = (EVENT_SYSTEM_CAPTURESTART, EVENT_SYSTEM_CAPTUREEND);
            let new = is_wanted.then(|| hook(first, last, 0, 0)).flatten();
            if let Some(old) = std::mem::replace(&mut self.presses, new) {
                unhook(old);
            }
        }
    }

    /// Points the move and size hook at the current foreground window.
    ///
    /// Maximizing, snapping and F11 raise no other event.
    pub fn follow_foreground(&mut self) {
        let id = foreground_window().unwrap_or(0);
        if FOREGROUND.replace(id) == id && self.location.is_some() {
            return;
        }
        if let Some(old) = self.location.take() {
            unhook(old);
        }
        let mut pid = 0;
        // SAFETY: valid out pointer. A stale window yields thread 0.
        let thread = unsafe { GetWindowThreadProcessId(hwnd(id), Some(&mut pid)) };
        if thread != 0 {
            let event = EVENT_OBJECT_LOCATIONCHANGE;
            self.location = hook(event, event, pid, thread);
        }
    }
}

fn hook(first: u32, last: u32, pid: u32, thread: u32) -> Option<HWINEVENTHOOK> {
    // SAFETY: the callback is a static function and needs no module handle for
    // out-of-context delivery.
    let hook = unsafe {
        SetWinEventHook(
            first,
            last,
            None,
            Some(on_win_event),
            pid,
            thread,
            WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS,
        )
    };
    (!hook.is_invalid()).then_some(hook)
}

fn unhook(hook: HWINEVENTHOOK) {
    // SAFETY: the handle came from `SetWinEventHook` on this thread.
    unsafe {
        let _ = UnhookWinEvent(hook);
    }
}

impl Drop for WinEventHooks {
    fn drop(&mut self) {
        self.hooks
            .drain(..)
            .chain(self.location.take())
            .chain(self.presses.take())
            .for_each(unhook);
        TARGET.set(0);
        PENDING.set(0);
        FOREGROUND.set(0);
        TRACKED.with_borrow_mut(HashSet::clear);
        MINIMIZED.take();
        PRESSED.set(0);
        HELD.set(0);
    }
}

/// The first of the three buttons in a title bar. `buttons` is where all of them are, seen
/// from the corner of the window.
fn minimize_button(window: &RectPx, buttons: &RectPx) -> RectPx {
    let first = RectPx {
        right: buttons.left + buttons.width() / 3,
        ..*buttons
    };
    first.offset(window.left, window.top)
}

/// Whether the pointer is on the button that minimizes a window. An app that draws its own
/// buttons somewhere else has bad luck: its window is minimized as well, but the dock does
/// not know that a moment before.
fn is_on_minimize_button(id: WindowId) -> bool {
    let (mut whole, mut buttons) = (RECT::default(), RECT::default());
    // SAFETY: valid out pointers of the given size. A stale window is an error.
    let is_known = unsafe {
        let asked = DwmGetWindowAttribute(
            hwnd(id),
            DWMWA_CAPTION_BUTTON_BOUNDS,
            (&raw mut buttons).cast(),
            size_of::<RECT>() as u32,
        );
        asked.is_ok() && GetWindowRect(hwnd(id), &mut whole).is_ok()
    };
    let button = minimize_button(&rect_px(&whole), &rect_px(&buttons));
    is_known && cursor_position().is_some_and(|(x, y)| button.contains(x, y))
}

fn placement(id: WindowId) -> Option<WINDOWPLACEMENT> {
    let mut placement = WINDOWPLACEMENT {
        length: size_of::<WINDOWPLACEMENT>() as u32,
        ..Default::default()
    };
    // SAFETY: valid out pointer, and the length is set. A stale window is an error.
    unsafe { GetWindowPlacement(hwnd(id), &mut placement) }.ok()?;
    Some(placement)
}

/// How large a window is when it is not minimized, in pixels.
pub fn restored_size(id: WindowId) -> Option<(f32, f32)> {
    let place = rect_px(&placement(id)?.rcNormalPosition);
    Some((place.width() as f32, place.height() as f32))
}

/// What people see of a window, without the invisible border around it. `None` while it is
/// minimized.
pub fn visible_frame(id: WindowId) -> Option<RectPx> {
    let mut frame = RECT::default();
    // SAFETY: valid out pointer of the given size. A stale window is an error.
    unsafe {
        DwmGetWindowAttribute(
            hwnd(id),
            DWMWA_EXTENDED_FRAME_BOUNDS,
            (&raw mut frame).cast(),
            size_of::<RECT>() as u32,
        )
        .ok()?;
    }
    (!is_minimized(id)).then(|| rect_px(&frame))
}

/// Where a minimized window comes back to. Better ask what was seen of it before: this is
/// for one that was minimized before the dock was there.
pub fn resting_place(id: WindowId, monitor: &MonitorInfo) -> Option<RectPx> {
    let placement = placement(id)?;
    if placement.flags.contains(WPF_RESTORETOMAXIMIZED) {
        return Some(monitor.work);
    }
    // SAFETY: read-only queries on a handle that may be stale.
    let border = unsafe {
        let is_sizable = GetWindowLongPtrW(hwnd(id), GWL_STYLE) as u32 & WS_THICKFRAME.0 != 0;
        let dpi = GetDpiForWindow(hwnd(id)).max(96);
        let metric = |index| GetSystemMetricsForDpi(index, dpi);
        // Only its last pixel is seen.
        let whole = metric(SM_CXSIZEFRAME) + metric(SM_CXPADDEDBORDER) - 1;
        if is_sizable {
            whole
        } else {
            0
        }
    };
    let place = rect_px(&placement.rcNormalPosition);
    // It is counted from the corner of the room beside the taskbar.
    let (x, y) = (
        monitor.work.left - monitor.bounds.left,
        monitor.work.top - monitor.bounds.top,
    );
    let place = RectPx {
        left: place.left + border,
        right: place.right - border,
        bottom: place.bottom - border,
        ..place
    };
    Some(place.offset(x, y))
}

pub fn is_minimized(id: WindowId) -> bool {
    // SAFETY: a stale window is not iconic.
    unsafe { IsIconic(hwnd(id)) }.as_bool()
}

pub fn activate_window(id: WindowId) {
    let window = hwnd(id);
    // SAFETY: a stale window makes these calls fail harmlessly.
    unsafe {
        if IsIconic(window).as_bool() {
            let _ = ShowWindowAsync(window, SW_RESTORE);
        }
        if !SetForegroundWindow(window).as_bool() {
            SwitchToThisWindow(window, true);
        }
    }
}

/// The window goes a few frames later.
pub fn minimize_window(id: WindowId) {
    // SAFETY: a stale window makes this call fail harmlessly.
    unsafe {
        let _ = ShowWindowAsync(hwnd(id), SW_MINIMIZE);
    }
}

/// Asks a window to close. The app may still prompt the user.
pub fn close_window(id: WindowId) {
    // SAFETY: posting to a stale window fails harmlessly.
    unsafe {
        let _ = PostMessageW(Some(hwnd(id)), WM_CLOSE, WPARAM(0), LPARAM(0));
    }
}

/// The working directory for a launch. Shortcuts and packaged apps bring their
/// own, which any other value would replace, even an empty one.
pub(super) fn launch_directory<'a>(path: &'a str, aumid: Option<&str>) -> Option<&'a Path> {
    let path = Path::new(path);
    let is_shortcut = path
        .extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("lnk"));
    // Neither is there one for a web page or a page of the settings.
    if is_shortcut || !path.is_absolute() || aumid.is_some_and(|id| !id.is_empty()) {
        return None;
    }
    path.parent()
}

/// Something for the shell to start.
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct Start<'a> {
    pub file: &'a str,
    pub arguments: &'a str,
    pub directory: Option<&'a Path>,
    pub as_admin: bool,
    /// Windows shows no message if there is no such file.
    pub is_quiet: bool,
}

impl Start<'_> {
    /// The shell may block for seconds, for example on an elevation prompt.
    pub fn run(&self) -> Result<()> {
        let file = HSTRING::from(self.file);
        let arguments = (!self.arguments.is_empty()).then(|| HSTRING::from(self.arguments));
        let directory = self.directory.map(HSTRING::from);
        let pointer = |text: &Option<HSTRING>| {
            let text = text.as_ref();
            text.map_or(PCWSTR::null(), |text| PCWSTR(text.as_ptr()))
        };
        let mut info = SHELLEXECUTEINFOW {
            cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
            fMask: SEE_MASK_NOASYNC,
            lpFile: PCWSTR(file.as_ptr()),
            lpParameters: pointer(&arguments),
            lpDirectory: pointer(&directory),
            nShow: SW_SHOWNORMAL.0,
            ..Default::default()
        };
        if self.as_admin {
            info.lpVerb = w!("runas");
        }
        if self.is_quiet {
            info.fMask |= SEE_MASK_FLAG_NO_UI;
        }
        // SAFETY: the strings outlive the synchronous call, and COM is balanced.
        unsafe {
            let com = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            let started = ShellExecuteExW(&mut info);
            if com.is_ok() {
                CoUninitialize();
            }
            started
        }
    }
}

fn is_missing(error: &Error) -> bool {
    [ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND].contains(&WIN32_ERROR(
        // The code of Windows is in the lower half.
        error.code().0 as u32 & 0xFFFF,
    ))
}

/// Opens a file, a web page or a page of the settings. Returns at once.
pub fn open(path: &str) {
    launch_app(&PinnedApp {
        exe_path: path.to_owned(),
        ..PinnedApp::default()
    });
}

/// Starts an app, or opens another window of it. Returns at once.
pub fn launch_app(app: &PinnedApp) {
    start_app(app, false);
}

/// The same, after Windows has asked the user whether it may change this PC.
pub fn launch_as_admin(app: &PinnedApp) {
    start_app(app, true);
}

/// The same for a tool of Windows.
pub fn open_as_admin(file: &str) {
    launch_as_admin(&PinnedApp {
        exe_path: file.to_owned(),
        ..PinnedApp::default()
    });
}

fn start_app(app: &PinnedApp, as_admin: bool) {
    let aumid = app.package_id().map(str::to_owned);
    let file = shell_path(app.launch_target(), aumid.as_deref());
    let directory = launch_directory(app.launch_target(), aumid.as_deref()).map(Path::to_owned);
    let arguments = match &app.launch_path {
        Some(_) => String::new(), // The shortcut brings its own.
        None => app.arguments.clone(),
    };
    std::thread::spawn(move || {
        if let Some(id) = aumid.as_deref().filter(|id| is_packaged(id)) {
            match activate(id) {
                Ok(()) => return,
                Err(error) => tracing::info!(%error, "started by the shell instead"),
            }
        }
        let start = Start {
            file: &file,
            arguments: &arguments,
            directory: directory.as_deref(),
            as_admin,
            ..Start::default()
        };
        if let Err(error) = start.run() {
            tracing::warn!(%error, "launch failed");
        }
    });
}

/// Starts a packaged app. A web app of the store gets its own window in this way, and not
/// just one of the browser that shows it.
fn activate(aumid: &str) -> Result<()> {
    // SAFETY: COM is balanced on this thread, and the strings outlive the call.
    unsafe {
        let com = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let start = || -> Result<()> {
            let manager: IApplicationActivationManager =
                CoCreateInstance(&ApplicationActivationManager, None, CLSCTX_LOCAL_SERVER)?;
            // The app may come to the front if the dock itself may do that right now.
            let _ = CoAllowSetForegroundWindow(&manager, None);
            manager.ActivateApplication(&HSTRING::from(aumid), None, AO_NONE)?;
            Ok(())
        };
        let started = start();
        if com.is_ok() {
            CoUninitialize();
        }
        started
    }
}

/// Shows a file in its folder.
pub fn show_in_folder(path: &str) {
    let arguments = select_argument(path);
    std::thread::spawn(move || {
        let start = Start {
            file: "explorer.exe",
            arguments: &arguments,
            ..Start::default()
        };
        if let Err(error) = start.run() {
            tracing::warn!(%error, "cannot show the folder");
        }
    });
}

/// Explorer takes everything up to the end for the path, also commas and spaces. A path
/// never has quotes.
fn select_argument(path: &str) -> String {
    format!("/select,\"{}\"", path.replace('"', ""))
}

/// Starts the first of these programs that is installed, in the folder of the
/// user. Returns at once.
pub fn launch_program(programs: &'static [&'static str], arguments: &'static str, as_admin: bool) {
    std::thread::spawn(move || {
        let home = std::env::var_os("USERPROFILE").map(PathBuf::from);
        for (index, file) in programs.iter().enumerate() {
            let start = Start {
                file,
                arguments,
                directory: home.as_deref(),
                as_admin,
                // Only the last one is really missed.
                is_quiet: index + 1 < programs.len(),
            };
            match start.run() {
                Ok(()) => return,
                Err(error) => {
                    tracing::warn!(%error, file, "launch failed");
                    if !is_missing(&error) {
                        return; // The user has refused it.
                    }
                }
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::platform::live_test_lock;
    use crate::platform::window::OverlayWindow;
    use std::rc::Rc;
    use windows::Win32::Foundation::ERROR_CANCELLED;

    /// The next program is for PCs without the first one, not for a user who has
    /// refused it.
    #[test]
    fn only_a_missing_program_is_replaced() {
        for missing in [ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND] {
            assert!(is_missing(&missing.into()));
        }
        assert!(!is_missing(&ERROR_CANCELLED.into()));
        let nothing = Start {
            file: "rust-dock-test-no-such-program.exe",
            is_quiet: true,
            ..Start::default()
        };
        assert!(is_missing(&nothing.run().unwrap_err()));
    }
    use windows::Win32::UI::WindowsAndMessaging::{
        WS_EX_APPWINDOW, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
    };

    fn window(class: &str, exe: &str) -> WindowTraits {
        WindowTraits {
            visible: true,
            owned: false,
            cloaked: false,
            core_child_cloaked: false,
            ex_style: 0,
            width: 800,
            height: 600,
            class: class.into(),
            exe_name: exe.into(),
            own_process: false,
        }
    }

    /// Windows counts the buttons from the corner of the window, and the invisible border
    /// belongs to it.
    #[test]
    fn the_first_of_the_three_buttons_minimizes_a_window() {
        let window = RectPx::new(300, 200, 1100, 700);
        let buttons = RectPx::new(655, 1, 793, 31);
        let button = minimize_button(&window, &buttons);
        assert_eq!(button, RectPx::new(955, 201, 1001, 231));
        assert!(button.contains(956, 202) && button.contains(1000, 230));
        assert!(!button.contains(1001, 210), "this one maximizes it");
        assert!(!button.contains(954, 210) && !button.contains(960, 231));

        // A window of another app that has no buttons there.
        let nothing = minimize_button(&window, &RectPx::default());
        assert!(!nothing.contains(300, 200));
    }

    /// The picture above a window has to go again if nothing comes of the press.
    #[test]
    fn the_dock_hears_when_the_button_of_a_window_is_let_go() {
        let _live = live_test_lock();
        let window = OverlayWindow::click_through(Rc::default()).unwrap();
        TARGET.set(window_id(window.hwnd()));
        let let_go = || {
            let (hook, event) = (HWINEVENTHOOK::default(), EVENT_SYSTEM_CAPTUREEND);
            let (object, child) = (OBJID_WINDOW.0, CHILDID_SELF as i32);
            // SAFETY: as Windows calls it, and the window is alive.
            unsafe { on_win_event(hook, event, window.hwnd(), object, child, 0, 0) };
            take_pending_events()
        };
        assert_eq!(let_go(), 0, "it was some other button");
        HELD.set(7);
        assert_eq!(let_go(), WIN_EVENT_LET_GO);
        assert_eq!(let_go(), 0, "only once");
        TARGET.set(0);
    }

    #[test]
    fn ordinary_app_windows_are_eligible() {
        assert!(is_dock_window(&window("Chrome_WidgetWin_1", "brave.exe")));
        assert!(is_dock_window(&window("CabinetWClass", "explorer.exe")));
        assert!(is_dock_window(&window(
            "ApplicationFrameWindow",
            "applicationframehost.exe"
        )));
    }

    #[test]
    fn hidden_helper_and_shell_windows_are_not() {
        let app = window("App", "app.exe");
        for (reason, traits) in [
            (
                "invisible",
                WindowTraits {
                    visible: false,
                    ..app.clone()
                },
            ),
            (
                "owned",
                WindowTraits {
                    owned: true,
                    ..app.clone()
                },
            ),
            (
                "cloaked",
                WindowTraits {
                    cloaked: true,
                    ..app.clone()
                },
            ),
            (
                "suspended",
                WindowTraits {
                    core_child_cloaked: true,
                    ..app.clone()
                },
            ),
            (
                "tool window",
                WindowTraits {
                    ex_style: WS_EX_TOOLWINDOW.0,
                    ..app.clone()
                },
            ),
            (
                "no-activate",
                WindowTraits {
                    ex_style: WS_EX_NOACTIVATE.0,
                    ..app.clone()
                },
            ),
            (
                "zero size",
                WindowTraits {
                    width: 0,
                    ..app.clone()
                },
            ),
            (
                "ours",
                WindowTraits {
                    own_process: true,
                    ..app.clone()
                },
            ),
            ("nusa", window("Nusa", "nusa.exe")),
            ("dock", window("App", "rust-dock.exe")),
            ("desktop", window("Progman", "explorer.exe")),
            ("worker", window("WorkerW", "explorer.exe")),
            ("taskbar", window("Shell_TrayWnd", "explorer.exe")),
            (
                "start menu",
                window("Windows.UI.Core.CoreWindow", "searchhost.exe"),
            ),
        ] {
            assert!(!is_dock_window(&traits), "{reason}");
        }
    }

    #[test]
    fn app_window_style_overrides_tool_window() {
        let traits = WindowTraits {
            ex_style: WS_EX_TOOLWINDOW.0 | WS_EX_APPWINDOW.0,
            ..window("App", "app.exe")
        };
        assert!(is_dock_window(&traits));
    }

    #[test]
    fn shortcuts_and_packaged_apps_keep_their_own_directory() {
        let exe = "C:\\Apps\\Editor\\editor.exe";
        assert_eq!(
            launch_directory(exe, None),
            Some(Path::new("C:\\Apps\\Editor"))
        );
        assert_eq!(
            launch_directory(exe, Some("")),
            Some(Path::new("C:\\Apps\\Editor"))
        );
        assert_eq!(launch_directory(exe, Some("Family!App")), None);
        assert_eq!(launch_directory("C:\\Desktop\\Game.lnk", None), None);
        assert_eq!(launch_directory("C:\\Desktop\\Game.LNK", None), None);
        for elsewhere in ["editor.exe", "ms-settings:about", "https://a.b/c?q=1"] {
            assert_eq!(launch_directory(elsewhere, None), None);
        }
    }

    const TIKTOK: &str = "BytedancePte.Ltd.TikTok_6yccndn6064se!App";
    const EDGE: &str = "C:\\Edge\\msedge.exe";

    /// What `identify` finds out about a process.
    fn process(exe_path: &str, aumid: Option<&str>) -> AppIdentity {
        AppIdentity {
            pid: 7,
            app_pid: 7,
            exe_path: exe_path.into(),
            aumid: aumid.map(str::to_owned),
        }
    }

    fn named(aumid: &str) -> WindowIdentity {
        WindowIdentity {
            aumid: aumid.into(),
            ..WindowIdentity::default()
        }
    }

    /// A tracker that knows what is installed.
    fn tracker() -> WindowTracker {
        let mut installed = Identities::default();
        let tiktok = PinnedApp {
            id: app_key("", Some(TIKTOK)),
            aumid: Some(TIKTOK.into()),
            display_name: "TikTok".into(),
            ..PinnedApp::default()
        };
        let edge = PinnedApp {
            id: app_key(EDGE, None),
            exe_path: EDGE.into(),
            display_name: "Microsoft Edge".into(),
            ..PinnedApp::default()
        };
        installed.add(TIKTOK, &tiktok);
        installed.add("MSEdge", &edge);
        let mut tracker = WindowTracker::default();
        tracker.set_installed(Arc::new(installed));
        tracker
    }

    #[test]
    fn a_window_of_edge_can_be_an_app_of_the_store() {
        let mut tracker = tracker();
        let (app, is_host) = tracker.app_of(&named(TIKTOK), &process(EDGE, None), "For you");
        assert_eq!(
            (&*app.display_name, app.package_id()),
            ("TikTok", Some(TIKTOK))
        );
        assert!(is_host, "Edge only shows it");
        let (app, is_host) = tracker.app_of(&named("MSEdge"), &process(EDGE, None), "Page");
        assert_eq!((&*app.id, is_host), ("c:\\edge\\msedge.exe", false));
    }

    /// Started by the app of the store, all of Edge has its package identity.
    #[test]
    fn a_borrowed_package_identity_does_not_change_what_a_window_is() {
        let mut tracker = tracker();
        let borrowed = process(EDGE, Some(TIKTOK));
        let (app, is_host) = tracker.app_of(&named("MSEdge"), &borrowed, "Page");
        assert_eq!((&*app.id, app.package_id()), ("c:\\edge\\msedge.exe", None));
        assert!(!is_host);
        let (app, is_host) = tracker.app_of(&named(TIKTOK), &borrowed, "For you");
        assert_eq!(app.display_name, "TikTok");
        assert!(is_host, "it is still nothing but a window of Edge");
    }

    #[test]
    fn a_packaged_app_with_a_program_of_its_own_is_no_guest() {
        let mut tracker = tracker();
        let exe = "C:\\Program Files\\WindowsApps\\Chat_1_x64__x\\chat.exe";
        let own = process(exe, Some("Chat_x!App"));
        for aumid in ["Chat_x!App", "CHAT_X!app", "com.chat.window"] {
            let (app, is_host) = tracker.app_of(&named(aumid), &own, "Chat");
            assert_eq!(app.id, "aumid:chat_x!app", "{aumid}");
            assert!(!is_host && app.package_id().is_some(), "{aumid}");
        }
        assert_eq!(family_of("Chat_x!App"), Some("Chat_x"));
        assert_eq!(family_of("com.chat.window"), None);
    }

    /// Never an ID, and never a new one with every page.
    #[test]
    fn a_web_app_that_nobody_knows_is_called_like_its_window() {
        let _live = crate::platform::live_test_lock();
        let _ole = crate::platform::OleGuard::new().unwrap();
        let mut tracker = tracker();
        let web = named("Browser._crx_abc.UserData.Default");
        let program = process("C:\\Windows\\explorer.exe", None);
        let mut name = |window: &WindowIdentity, title: &str| {
            tracker.app_of(window, &program, title).0.display_name
        };
        assert_eq!(name(&web, "  "), "File Explorer", "there is no title yet");
        assert_eq!(name(&web, "Radio - Now playing"), "Radio - Now playing");
        assert_eq!(name(&web, "Radio - Paused"), "Radio - Now playing");
        let private = named("0123;PrivateBrowsingAUMID");
        assert_eq!(name(&private, "Page"), "File Explorer Private Browsing");
    }

    /// The properties of the shell, as Chromium sets them for a window.
    #[test]
    fn a_window_tells_who_it_is_and_how_it_is_started() {
        use windows::Win32::System::Com::StructuredStorage::PROPVARIANT;
        let _live = crate::platform::live_test_lock();
        let _ole = crate::platform::OleGuard::new().unwrap();
        let window = crate::platform::window::OverlayWindow::new(
            crate::core::events::Surface::Popover,
            Default::default(),
        )
        .unwrap();
        let properties = WindowProperties::of(window.hwnd()).unwrap();
        assert_eq!(properties.aumid(), None);
        let expected = WindowIdentity {
            aumid: "Browser._crx_abc.UserData.Default".into(),
            command: "\"C:\\B\\b.exe\" --app-id=abc".into(),
            name: "Radio".into(),
            icon: "C:\\B\\radio.ico,0".into(),
        };
        let set = |key: &PROPERTYKEY, text: &str| unsafe {
            properties
                .0
                .SetValue(key, &PROPVARIANT::from(text))
                .unwrap();
        };
        // The ID comes last, because Windows looks at the others with it.
        set(&PKEY_AppUserModel_RelaunchCommand, &expected.command);
        set(
            &PKEY_AppUserModel_RelaunchDisplayNameResource,
            &expected.name,
        );
        set(&PKEY_AppUserModel_RelaunchIconResource, &expected.icon);
        set(&PKEY_AppUserModel_ID, &expected.aumid);
        let aumid = window_aumid(window.hwnd()).unwrap();
        let found = WindowProperties::of(window.hwnd()).unwrap().identity(aumid);
        assert_eq!(found, expected);
        // Windows keeps the memory of properties that nobody has taken away.
        for key in [
            &PKEY_AppUserModel_ID,
            &PKEY_AppUserModel_RelaunchCommand,
            &PKEY_AppUserModel_RelaunchDisplayNameResource,
            &PKEY_AppUserModel_RelaunchIconResource,
        ] {
            unsafe { properties.0.SetValue(key, &PROPVARIANT::default()).unwrap() };
        }
        assert_eq!(window_aumid(window.hwnd()), None);
    }

    /// A name can be in a library, where Windows finds it in the language of the user.
    #[test]
    fn a_reference_to_a_name_is_followed() {
        assert_eq!(resolved("Radio"), "Radio");
        let recycle_bin = resolved("@%SystemRoot%\\system32\\shell32.dll,-8964");
        assert!(!recycle_bin.is_empty() && !recycle_bin.starts_with('@'));
        assert_eq!(resolved("@C:\\missing.dll,-1"), "");
    }

    #[test]
    fn explorer_is_told_the_whole_path() {
        assert_eq!(
            select_argument("C:\\My Apps, all\\app.exe"),
            "/select,\"C:\\My Apps, all\\app.exe\""
        );
    }

    /// An ID that no app has. Nothing is started, and Windows shows no message.
    #[test]
    fn a_packaged_app_that_is_gone_is_an_ordinary_error() {
        assert!(activate("No.Such.App_8wekyb3d8bbwe!App").is_err());
    }

    #[test]
    fn dropping_the_hooks_forgets_their_state() {
        let _live = crate::platform::live_test_lock();
        let hooks = WinEventHooks::install(hwnd(0x1234));
        assert_eq!(TARGET.get(), 0x1234);
        PENDING.set(WIN_EVENT_WINDOWS);
        TRACKED.with_borrow_mut(|tracked| tracked.insert(7));
        drop(hooks);
        assert_eq!((TARGET.get(), PENDING.get(), FOREGROUND.get()), (0, 0, 0));
        assert!(TRACKED.with_borrow(HashSet::is_empty));
        notify(WIN_EVENT_WINDOWS);
        assert_eq!(take_pending_events(), 0, "nobody is left to notify");
    }

    #[test]
    fn names_are_presentable() {
        assert_eq!(
            friendly_name("Brave Browser", "C:\\brave.exe"),
            "Brave Browser"
        );
        assert_eq!(friendly_name("  ", "C:\\x\\foo.exe"), "Foo");
        assert_eq!(friendly_name("tool.EXE", "C:\\x\\tool.exe"), "Tool");
        assert_eq!(
            friendly_name("Windows Explorer", "C:\\Windows\\explorer.exe"),
            "File Explorer"
        );
        assert_eq!(friendly_name("", ""), "App");
    }
}
