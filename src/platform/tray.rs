//! Tray icon, native menus and autostart.

use std::rc::Rc;
use std::sync::Once;

use windows::core::{w, Result, HSTRING, PCSTR, PCWSTR};
use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::Graphics::Gdi::{CreateBitmap, DeleteObject};
use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress, LoadLibraryW};
use windows::Win32::System::Registry::{
    RegDeleteKeyValueW, RegGetValueW, RegSetKeyValueW, HKEY_CURRENT_USER, REG_SZ, RRF_RT_REG_DWORD,
    RRF_RT_REG_SZ,
};
use windows::Win32::UI::HiDpi::GetSystemMetricsForDpi;
use windows::Win32::UI::Shell::{
    Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIF_SHOWTIP, NIF_TIP, NIM_ADD, NIM_DELETE,
    NIM_MODIFY, NIM_SETVERSION, NIN_SELECT, NOTIFYICONDATAW, NOTIFYICON_VERSION_4,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreateIconIndirect, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyIcon,
    DestroyMenu, DestroyWindow, GetCursorPos, GetForegroundWindow, GetWindowLongPtrW, IsWindow,
    PostMessageW, RegisterClassExW, SendMessageW, SetForegroundWindow, SetWindowLongPtrW,
    TrackPopupMenu, CREATESTRUCTW, GWLP_USERDATA, HICON, HMENU, ICONINFO, ICON_BIG, ICON_SMALL,
    MENU_ITEM_FLAGS, MF_CHECKED, MF_GRAYED, MF_POPUP, MF_SEPARATOR, MF_STRING, SM_CXICON,
    SM_CXSMICON, TPM_BOTTOMALIGN, TPM_CENTERALIGN, TPM_NONOTIFY, TPM_RETURNCMD, TPM_RIGHTBUTTON,
    WM_APP, WM_CLOSE, WM_CONTEXTMENU, WM_NCCREATE, WM_NULL, WM_SETICON, WNDCLASSEXW,
    WS_EX_TOOLWINDOW, WS_POPUP,
};

use super::wide;
use super::window::EventQueue;
use crate::config::VisibilityMode;
use crate::core::events::{AppEvent, TrayCommand};

const WM_TRAY: u32 = WM_APP + 3;
const TRAY_ICON_ID: u32 = 1;
const RUN_KEY: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
const RUN_VALUE: PCWSTR = w!("RustDock");

/// In menu ID order, starting at 1.
const COMMANDS: [TrayCommand; 10] = [
    TrayCommand::ToggleDock,
    TrayCommand::SetMode(VisibilityMode::DodgeActive),
    TrayCommand::SetMode(VisibilityMode::AutoHide),
    TrayCommand::SetMode(VisibilityMode::AlwaysVisible),
    TrayCommand::ToggleTaskbar,
    TrayCommand::ToggleAutostart,
    TrayCommand::OpenSettings,
    TrayCommand::OpenConfig,
    TrayCommand::ReloadConfig,
    TrayCommand::Exit,
];

/// The menu ID of a command. IDs start at 1 because 0 means "dismissed".
pub fn command_id(command: TrayCommand) -> u32 {
    COMMANDS
        .iter()
        .position(|c| *c == command)
        .map_or(0, |index| index as u32 + 1)
}

pub fn command_from_id(id: u32) -> Option<TrayCommand> {
    COMMANDS.get(id.checked_sub(1)? as usize).copied()
}

/// The `Run` value for autostart. The path is quoted because it may contain
/// spaces.
pub fn autostart_command(exe: &str) -> String {
    format!("\"{}\"", exe.trim_matches('"'))
}

pub fn autostart_enabled() -> bool {
    // SAFETY: only the existence of the value is queried.
    unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            RUN_KEY,
            RUN_VALUE,
            RRF_RT_REG_SZ,
            None,
            None,
            None,
        )
    }
    .is_ok()
}

pub fn set_autostart(enabled: bool) -> Result<()> {
    // SAFETY: the value buffer is NUL-terminated and its size is in bytes.
    unsafe {
        if enabled {
            let exe = std::env::current_exe()?;
            let value = wide(&autostart_command(&exe.to_string_lossy()));
            RegSetKeyValueW(
                HKEY_CURRENT_USER,
                RUN_KEY,
                RUN_VALUE,
                REG_SZ.0,
                Some(value.as_ptr().cast()),
                (value.len() * 2) as u32,
            )
            .ok()
        } else {
            RegDeleteKeyValueW(HKEY_CURRENT_USER, RUN_KEY, RUN_VALUE).ok()
        }
    }
}

/// White-on-transparent tray glyph: three icons on a dock. Premultiplied BGRA.
/// It turns black for light taskbars.
pub fn tray_glyph(size: u32, light_taskbar: bool) -> Vec<u8> {
    // Rounded rectangles in a 16 x 16 grid: x, y, width, height, radius.
    const SHAPES: [[f32; 5]; 4] = [
        [1.0, 10.5, 14.0, 3.5, 1.75],
        [2.0, 5.0, 3.2, 3.8, 0.9],
        [6.4, 3.0, 3.2, 5.8, 0.9],
        [10.8, 5.0, 3.2, 3.8, 0.9],
    ];
    let unit = 16.0 / size as f32;
    let coverage = |x: f32, y: f32| {
        SHAPES
            .iter()
            .map(|[left, top, w, h, radius]| {
                // Signed distance to a rounded rectangle.
                let dx = (x - left - w / 2.0).abs() - (w / 2.0 - radius);
                let dy = (y - top - h / 2.0).abs() - (h / 2.0 - radius);
                let outside = dx.max(0.0).hypot(dy.max(0.0));
                let distance = outside + dx.max(dy).min(0.0) - radius;
                (0.5 - distance / unit).clamp(0.0, 1.0)
            })
            .fold(0.0, f32::max)
    };
    (0..size * size)
        .flat_map(|i| {
            let x = ((i % size) as f32 + 0.5) * unit;
            let y = ((i / size) as f32 + 0.5) * unit;
            let alpha = (coverage(x, y) * 255.0).round() as u8;
            let color = if light_taskbar { 0 } else { alpha };
            [color, color, color, alpha]
        })
        .collect()
}

fn uses_light_taskbar() -> bool {
    let mut value = 0u32;
    let mut size = size_of::<u32>() as u32;
    // SAFETY: the out buffer matches the requested type and size.
    unsafe {
        let _ = RegGetValueW(
            HKEY_CURRENT_USER,
            w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize"),
            w!("SystemUsesLightTheme"),
            RRF_RT_REG_DWORD,
            None,
            Some((&raw mut value).cast()),
            Some(&mut size),
        );
    }
    value != 0
}

/// The icon of an ordinary window, for Alt+Tab and the taskbar.
pub struct WindowIcon(HICON);

impl WindowIcon {
    /// Shows the icon of the dock for `window`, for as long as this exists.
    pub fn set(window: HWND, dpi: u32) -> Result<Self> {
        // SAFETY: plain call.
        let size = unsafe { GetSystemMetricsForDpi(SM_CXICON, dpi) };
        let icon = create_icon(size)?;
        for kind in [ICON_SMALL, ICON_BIG] {
            let (kind, handle) = (WPARAM(kind as usize), LPARAM(icon.0 as isize));
            // SAFETY: the window only borrows the icon.
            unsafe { SendMessageW(window, WM_SETICON, Some(kind), Some(handle)) };
        }
        Ok(Self(icon))
    }
}

impl Drop for WindowIcon {
    fn drop(&mut self) {
        // SAFETY: created in `set`, and not used after its window is closed.
        unsafe {
            let _ = DestroyIcon(self.0);
        }
    }
}

fn create_tray_icon(dpi: u32) -> Result<HICON> {
    // SAFETY: plain call.
    create_icon(unsafe { GetSystemMetricsForDpi(SM_CXSMICON, dpi) })
}

fn create_icon(size: i32) -> Result<HICON> {
    // SAFETY: both bitmaps are created here and copied by `CreateIconIndirect`.
    unsafe {
        let size = size.max(16);
        let pixels = tray_glyph(size as u32, uses_light_taskbar());
        let color = CreateBitmap(size, size, 1, 32, Some(pixels.as_ptr().cast()));
        // The alpha channel decides visibility. The mask only has to exist.
        let mask_rows = vec![0u8; ((size + 15) / 16 * 2 * size) as usize];
        let mask = CreateBitmap(size, size, 1, 1, Some(mask_rows.as_ptr().cast()));
        let icon = CreateIconIndirect(&ICONINFO {
            fIcon: true.into(),
            hbmMask: mask,
            hbmColor: color,
            ..Default::default()
        });
        let _ = DeleteObject(color.into());
        let _ = DeleteObject(mask.into());
        icon
    }
}

/// One line of a native menu.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MenuEntry {
    Item {
        id: u32,
        label: String,
        checked: bool,
        enabled: bool,
    },
    Submenu(String, Vec<MenuEntry>),
    Separator,
}

impl MenuEntry {
    pub fn item(id: u32, label: impl Into<String>) -> Self {
        Self::Item {
            id,
            label: label.into(),
            checked: false,
            enabled: true,
        }
    }

    pub fn checked(self, on: bool) -> Self {
        match self {
            Self::Item {
                id, label, enabled, ..
            } => Self::Item {
                id,
                label,
                checked: on,
                enabled,
            },
            other => other,
        }
    }
}

/// What the tray menu displays as checked.
#[derive(Debug, Clone, Copy)]
pub struct TrayMenuState {
    pub dock_hidden: bool,
    pub mode: VisibilityMode,
    pub taskbar_hidden: bool,
    pub autostart: bool,
}

pub fn tray_menu(state: &TrayMenuState) -> Vec<MenuEntry> {
    let item = |command, label: &str| MenuEntry::item(command_id(command), label);
    let mode = |mode, label| item(TrayCommand::SetMode(mode), label).checked(state.mode == mode);
    vec![
        item(
            TrayCommand::ToggleDock,
            if state.dock_hidden {
                "Show Dock"
            } else {
                "Hide Dock"
            },
        ),
        MenuEntry::Submenu(
            "Visibility Mode".into(),
            vec![
                mode(VisibilityMode::DodgeActive, "Dodge Active Window"),
                mode(VisibilityMode::AutoHide, "Auto-Hide"),
                mode(VisibilityMode::AlwaysVisible, "Always Visible"),
            ],
        ),
        MenuEntry::Separator,
        item(TrayCommand::ToggleTaskbar, "Hide Windows Taskbar").checked(state.taskbar_hidden),
        item(TrayCommand::ToggleAutostart, "Start with Windows").checked(state.autostart),
        MenuEntry::Separator,
        item(TrayCommand::OpenSettings, "Settings..."),
        item(TrayCommand::OpenConfig, "Open Config"),
        item(TrayCommand::ReloadConfig, "Reload Config"),
        MenuEntry::Separator,
        item(TrayCommand::Exit, "Exit"),
    ]
}

/// # Safety
/// `menu` must be a valid menu handle.
unsafe fn fill_menu(menu: HMENU, entries: &[MenuEntry]) -> Result<()> {
    for entry in entries {
        match entry {
            MenuEntry::Separator => AppendMenuW(menu, MF_SEPARATOR, 0, None)?,
            MenuEntry::Submenu(label, children) => {
                let submenu = CreatePopupMenu()?;
                let attached = fill_menu(submenu, children).and_then(|()| {
                    AppendMenuW(menu, MF_POPUP, submenu.0 as usize, &HSTRING::from(label))
                });
                if let Err(error) = attached {
                    // An attached submenu is destroyed together with its parent.
                    let _ = DestroyMenu(submenu);
                    return Err(error);
                }
            }
            MenuEntry::Item {
                id,
                label,
                checked,
                enabled,
            } => {
                let mut flags: MENU_ITEM_FLAGS = MF_STRING;
                if *checked {
                    flags |= MF_CHECKED;
                }
                if !enabled {
                    flags |= MF_GRAYED;
                }
                // `&` would underline the next letter.
                let label = HSTRING::from(label.replace('&', "&&"));
                AppendMenuW(menu, flags, *id as usize, &label)?;
            }
        }
    }
    Ok(())
}

/// Lets native menus follow the dark theme of the dock.
///
/// The functions are exported by ordinal only. If they are missing, menus are
/// light.
pub fn enable_dark_menus() {
    const SET_PREFERRED_APP_MODE: usize = 135;
    const FLUSH_MENU_THEMES: usize = 136;
    const FORCE_DARK: i32 = 2;
    // SAFETY: the ordinals have had these signatures since Windows 10 1903, which
    // is older than any system that supports this dock's composition features.
    unsafe {
        let Ok(uxtheme) = LoadLibraryW(w!("uxtheme.dll")) else {
            return;
        };
        if let Some(address) = GetProcAddress(uxtheme, PCSTR(SET_PREFERRED_APP_MODE as *const u8)) {
            let set_mode: extern "system" fn(i32) -> i32 = std::mem::transmute(address);
            set_mode(FORCE_DARK);
        }
        if let Some(address) = GetProcAddress(uxtheme, PCSTR(FLUSH_MENU_THEMES as *const u8)) {
            let flush: extern "system" fn() = std::mem::transmute(address);
            flush();
        }
    }
}

/// The tray icon and the hidden window that owns every native menu.
pub struct TrayIcon {
    icon: HICON,
    window: HWND,
    /// Referenced by `GWLP_USERDATA` until `drop` clears it.
    _queue: Rc<EventQueue>,
}

impl TrayIcon {
    pub fn new(queue: Rc<EventQueue>, dpi: u32) -> Result<Self> {
        static REGISTER: Once = Once::new();
        const CLASS_NAME: PCWSTR = w!("RustDockTray");
        // SAFETY: the class lives as long as the process, and the shared queue
        // outlives the window because `drop` destroys the window first.
        unsafe {
            let instance: HINSTANCE = GetModuleHandleW(None)?.into();
            REGISTER.call_once(|| {
                RegisterClassExW(&WNDCLASSEXW {
                    cbSize: size_of::<WNDCLASSEXW>() as u32,
                    lpfnWndProc: Some(tray_proc),
                    hInstance: instance,
                    lpszClassName: CLASS_NAME,
                    ..Default::default()
                });
            });
            let window = CreateWindowExW(
                WS_EX_TOOLWINDOW,
                CLASS_NAME,
                w!("rust-dock tray"),
                WS_POPUP,
                0,
                0,
                0,
                0,
                None,
                None,
                Some(instance),
                Some(Rc::as_ptr(&queue).cast()),
            )?;
            let mut this = Self {
                icon: HICON::default(),
                window,
                _queue: queue,
            };
            this.refresh(dpi);
            Ok(this)
        }
    }

    fn data(&self) -> NOTIFYICONDATAW {
        let mut data = NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: self.window,
            uID: TRAY_ICON_ID,
            uFlags: NIF_MESSAGE | NIF_ICON | NIF_TIP | NIF_SHOWTIP,
            uCallbackMessage: WM_TRAY,
            hIcon: self.icon,
            ..Default::default()
        };
        for (target, source) in data.szTip.iter_mut().zip(wide("rust-dock")) {
            *target = source;
        }
        data.Anonymous.uVersion = NOTIFYICON_VERSION_4;
        data
    }

    /// Adds or updates the icon. Needed after Explorer restarts and after theme
    /// or DPI changes.
    pub fn refresh(&mut self, dpi: u32) {
        let old = self.icon;
        match create_tray_icon(dpi) {
            Ok(icon) => self.icon = icon,
            Err(error) => tracing::warn!(%error, "cannot create the tray icon"),
        }
        let data = self.data();
        // SAFETY: `data` is fully initialized. The old icon is destroyed only
        // after the shell copied the new one.
        unsafe {
            if !Shell_NotifyIconW(NIM_MODIFY, &data).as_bool()
                && Shell_NotifyIconW(NIM_ADD, &data).as_bool()
            {
                let _ = Shell_NotifyIconW(NIM_SETVERSION, &data);
            }
            if old != self.icon && !old.is_invalid() {
                let _ = DestroyIcon(old);
            }
        }
    }

    /// Shows a menu at the cursor and waits for the choice.
    pub fn popup_at_cursor(&self, entries: &[MenuEntry]) -> Option<u32> {
        let mut point = POINT::default();
        // SAFETY: valid out pointer.
        unsafe {
            let _ = GetCursorPos(&mut point);
        }
        self.popup(entries, point.x, point.y)
    }

    /// Shows a menu whose bottom edge is centered on a screen position.
    fn popup(&self, entries: &[MenuEntry], x: i32, y: i32) -> Option<u32> {
        // SAFETY: the menu is destroyed below, on every path after creation.
        unsafe {
            let menu = CreatePopupMenu().ok()?;
            let filled = fill_menu(menu, entries);
            let mut chosen = 0;
            if filled.is_ok() {
                // A menu closes on an outside click only if its owner is in the
                // foreground. The focus goes back afterwards.
                let previous = GetForegroundWindow();
                let _ = SetForegroundWindow(self.window);
                chosen = TrackPopupMenu(
                    menu,
                    TPM_RETURNCMD
                        | TPM_NONOTIFY
                        | TPM_RIGHTBUTTON
                        | TPM_BOTTOMALIGN
                        | TPM_CENTERALIGN,
                    x,
                    y,
                    None,
                    self.window,
                    None,
                )
                .0;
                // Without this, the next menu may close at once (KB135788).
                let _ = PostMessageW(Some(self.window), WM_NULL, WPARAM(0), LPARAM(0));
                if !previous.is_invalid() && GetForegroundWindow() == self.window {
                    let _ = SetForegroundWindow(previous);
                }
            }
            let _ = DestroyMenu(menu);
            u32::try_from(chosen).ok().filter(|id| *id != 0)
        }
    }
}

impl Drop for TrayIcon {
    fn drop(&mut self) {
        // SAFETY: the queue pointer is cleared before the window goes away.
        unsafe {
            let _ = Shell_NotifyIconW(NIM_DELETE, &self.data());
            if IsWindow(Some(self.window)).as_bool() {
                SetWindowLongPtrW(self.window, GWLP_USERDATA, 0);
                let _ = DestroyWindow(self.window);
            }
            if !self.icon.is_invalid() {
                let _ = DestroyIcon(self.icon);
            }
        }
    }
}

unsafe extern "system" fn tray_proc(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if message == WM_NCCREATE {
        let create = &*(lparam.0 as *const CREATESTRUCTW);
        SetWindowLongPtrW(window, GWLP_USERDATA, create.lpCreateParams as isize);
    }
    let queue = (GetWindowLongPtrW(window, GWLP_USERDATA) as *const EventQueue).as_ref();
    match (message, queue) {
        (WM_TRAY, Some(queue)) => {
            let notification = (lparam.0 & 0xFFFF) as u32;
            if notification == WM_CONTEXTMENU || notification == NIN_SELECT {
                queue.push(AppEvent::TrayMenu);
            }
            LRESULT(0)
        }
        (WM_CLOSE, Some(queue)) => {
            queue.push(AppEvent::Exit);
            LRESULT(0)
        }
        _ => DefWindowProcW(window, message, wparam, lparam),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::VisibilityMode;

    #[test]
    fn menu_ids_are_unique_nonzero_and_round_trip() {
        let commands = [
            TrayCommand::ToggleDock,
            TrayCommand::SetMode(VisibilityMode::DodgeActive),
            TrayCommand::SetMode(VisibilityMode::AutoHide),
            TrayCommand::SetMode(VisibilityMode::AlwaysVisible),
            TrayCommand::ToggleTaskbar,
            TrayCommand::ToggleAutostart,
            TrayCommand::OpenConfig,
            TrayCommand::ReloadConfig,
            TrayCommand::Exit,
        ];
        let mut ids: Vec<u32> = commands.iter().map(|c| command_id(*c)).collect();
        for (command, id) in commands.iter().zip(&ids) {
            assert_ne!(*id, 0);
            assert_eq!(command_from_id(*id), Some(*command));
        }
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), commands.len());
        assert_eq!(command_from_id(0), None);
        assert_eq!(command_from_id(9999), None);
    }

    #[test]
    fn the_autostart_path_is_quoted_once() {
        assert_eq!(
            autostart_command("C:\\Program Files\\Rust Dock\\rust-dock.exe"),
            "\"C:\\Program Files\\Rust Dock\\rust-dock.exe\""
        );
        assert_eq!(autostart_command("\"C:\\a b.exe\""), "\"C:\\a b.exe\"");
    }

    #[test]
    fn the_glyph_is_monochrome_and_not_blank() {
        for size in [16, 20, 24, 32] {
            for (light, expected) in [(false, 255), (true, 0)] {
                let glyph = tray_glyph(size, light);
                assert_eq!(glyph.len(), (size * size * 4) as usize);
                let solid = glyph.chunks_exact(4).filter(|p| p[3] == 255);
                assert!(solid.clone().count() > (size * size / 8) as usize);
                assert!(solid.clone().all(|p| p[..3] == [expected; 3]));
                assert_eq!(glyph[3], 0, "the corner is transparent");
            }
        }
    }
}
