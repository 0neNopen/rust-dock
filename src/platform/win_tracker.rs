//! Taskbar-eligible windows: enumeration, change events and window actions.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use windows::core::{w, Error, Result, BOOL, HSTRING, PCWSTR, PWSTR};
use windows::Win32::Foundation::{
    ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND, ERROR_SUCCESS, HWND, LPARAM, RECT, WIN32_ERROR,
    WPARAM,
};
use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_CLOAKED};
use windows::Win32::Storage::EnhancedStorage::{PKEY_AppUserModel_ID, PKEY_FileDescription};
use windows::Win32::Storage::Packaging::Appx::GetApplicationUserModelId;
use windows::Win32::System::Com::StructuredStorage::PropVariantToStringAlloc;
use windows::Win32::System::Com::{
    CoInitializeEx, CoTaskMemFree, CoUninitialize, COINIT_APARTMENTTHREADED,
};
use windows::Win32::System::Threading::GetCurrentProcessId;
use windows::Win32::UI::Accessibility::{SetWinEventHook, UnhookWinEvent, HWINEVENTHOOK};
use windows::Win32::UI::Shell::PropertiesSystem::{IPropertyStore, SHGetPropertyStoreForWindow};
use windows::Win32::UI::Shell::{
    IShellItem, IShellItem2, SHCreateItemFromParsingName, ShellExecuteExW, SEE_MASK_FLAG_NO_UI,
    SEE_MASK_NOASYNC, SHELLEXECUTEINFOW, SIGDN_NORMALDISPLAY,
};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, FindWindowExW, GetAncestor, GetForegroundWindow, GetWindow, GetWindowLongPtrW,
    GetWindowRect, GetWindowTextW, GetWindowThreadProcessId, IsIconic, IsWindowVisible,
    PostMessageW, SetForegroundWindow, ShowWindowAsync, SwitchToThisWindow, CHILDID_SELF,
    EVENT_OBJECT_CLOAKED, EVENT_OBJECT_CREATE, EVENT_OBJECT_DESTROY, EVENT_OBJECT_HIDE,
    EVENT_OBJECT_LOCATIONCHANGE, EVENT_OBJECT_NAMECHANGE, EVENT_OBJECT_SHOW,
    EVENT_OBJECT_UNCLOAKED, EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_MINIMIZEEND,
    EVENT_SYSTEM_MINIMIZESTART, EVENT_SYSTEM_MOVESIZEEND, GA_ROOT, GWL_EXSTYLE, GW_OWNER,
    OBJID_WINDOW, SW_MINIMIZE, SW_RESTORE, SW_SHOWNORMAL, WINEVENT_OUTOFCONTEXT,
    WINEVENT_SKIPOWNPROCESS, WM_CLOSE, WS_EX_APPWINDOW, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
};

use super::window::{
    WIN_EVENT_FLYOUT, WIN_EVENT_FOREGROUND, WIN_EVENT_MOVED, WIN_EVENT_TASKBAR, WIN_EVENT_WINDOWS,
    WM_WIN_EVENTS,
};
use super::{
    file_name_lower, flyout, hwnd, open_process_for_query, process_image_path, window_class,
    window_id, window_process_id, NUSA_EXE,
};
use crate::core::dock_state::RunningWindow;
use crate::core::events::WindowId;
use crate::dock_store::app_key;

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

fn window_aumid(window: HWND) -> Option<String> {
    // SAFETY: the property store and the string are released before returning.
    unsafe {
        let store: IPropertyStore = SHGetPropertyStoreForWindow(window).ok()?;
        let value = store.GetValue(&PKEY_AppUserModel_ID).ok()?;
        let text = take_shell_string(PropVariantToStringAlloc(&value).ok()?);
        (!text.is_empty()).then_some(text)
    }
}

#[derive(Debug, Clone)]
struct AppIdentity {
    pid: u32,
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
            exe_path: process_image_path(&process)?,
            // Set late during launch. Until then the window is skipped, and
            // uncloaking it triggers the next enumeration.
            aumid: Some(window_aumid(window)?),
        });
    }
    let (exe_path, aumid) = app_of_process(pid)?;
    Some(AppIdentity {
        pid,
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
}

impl WindowTracker {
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
        let AppIdentity {
            exe_path, aumid, ..
        } = identity;
        // Classic apps set an ID for each browser profile or installed web app.
        // They may do so at any time, so it is not part of the cached identity.
        let window_key = match aumid {
            Some(_) => None,
            None => window_aumid(window).map(|id| app_key("", Some(&id))),
        };
        let app_key = app_key(&exe_path, aumid.as_deref());
        let app_name = self.app_name(&app_key, &exe_path, aumid.as_deref());
        Some(RunningWindow {
            id,
            app_key,
            window_key,
            exe_path,
            aumid,
            app_name,
            title: window_title(window),
            minimized,
        })
    }

    fn app_name(&mut self, key: &str, exe_path: &str, aumid: Option<&str>) -> String {
        self.names
            .entry(key.to_owned())
            .or_insert_with(|| lookup_app_name(exe_path, aumid))
            .clone()
    }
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
        EVENT_SYSTEM_MINIMIZESTART | EVENT_SYSTEM_MINIMIZEEND => {
            WIN_EVENT_WINDOWS | WIN_EVENT_MOVED
        }
        EVENT_SYSTEM_MOVESIZEEND => WIN_EVENT_MOVED,
        EVENT_OBJECT_LOCATIONCHANGE if id == FOREGROUND.get() => WIN_EVENT_MOVED,
        EVENT_OBJECT_DESTROY | EVENT_OBJECT_HIDE | EVENT_OBJECT_NAMECHANGE
            if TRACKED.with_borrow(|tracked| tracked.contains(&id)) =>
        {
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
        };
        this.follow_foreground();
        this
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
            .for_each(unhook);
        TARGET.set(0);
        PENDING.set(0);
        FOREGROUND.set(0);
        TRACKED.with_borrow_mut(HashSet::clear);
    }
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

/// Taskbar behavior: the focused window is minimized, any other is activated.
pub fn activate_or_toggle_window(id: WindowId) {
    let window = hwnd(id);
    // SAFETY: a stale window makes these calls fail harmlessly.
    unsafe {
        if foreground_window() == Some(id) && !IsIconic(window).as_bool() {
            let _ = ShowWindowAsync(window, SW_MINIMIZE);
            return;
        }
    }
    activate_window(id);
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

/// Starts an app or opens a file. Returns at once.
pub fn launch_app(path: &str, aumid: Option<&str>) {
    let file = shell_path(path, aumid);
    let directory = launch_directory(path, aumid).map(Path::to_owned);
    std::thread::spawn(move || {
        let start = Start {
            file: &file,
            directory: directory.as_deref(),
            ..Start::default()
        };
        if let Err(error) = start.run() {
            tracing::warn!(%error, "launch failed");
        }
    });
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
