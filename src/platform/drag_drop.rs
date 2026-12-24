//! Files from Explorer that are dropped on the dock: on an app, which opens them, or
//! beside one, where `.exe` and `.lnk` files are pinned.

use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use windows::core::{implement, Interface, Ref, Result, HSTRING};
use windows::Win32::Foundation::{HWND, POINT, POINTL};
use windows::Win32::Graphics::Gdi::ScreenToClient;
use windows::Win32::Storage::EnhancedStorage::PKEY_AppUserModel_ID;
use windows::Win32::System::Com::StructuredStorage::PropVariantToStringAlloc;
use windows::Win32::System::Com::{
    CoCreateInstance, IDataObject, IPersistFile, CLSCTX_INPROC_SERVER, DVASPECT_CONTENT, FORMATETC,
    STGM_READ, TYMED_HGLOBAL,
};
use windows::Win32::System::Ole::{
    IDropTarget, IDropTarget_Impl, RegisterDragDrop, ReleaseStgMedium, RevokeDragDrop, CF_HDROP,
    DROPEFFECT, DROPEFFECT_COPY, DROPEFFECT_LINK, DROPEFFECT_NONE,
};
use windows::Win32::System::SystemServices::MODIFIERKEYS_FLAGS;
use windows::Win32::UI::Shell::PropertiesSystem::IPropertyStore;
use windows::Win32::UI::Shell::{DragQueryFileW, IShellLinkW, ShellLink, HDROP};

use super::from_wide;
use super::win_tracker::{lookup_app_name, take_shell_string};
use super::window::EventQueue;
use crate::core::drop_map::{DropIntent, DropMap, Payload};
use crate::core::events::AppEvent;
use crate::dock_store::{app_key, PinnedApp};

pub(super) fn has_extension(path: &Path, extension: &str) -> bool {
    path.extension()
        .is_some_and(|e| e.eq_ignore_ascii_case(extension))
}

pub fn is_pinnable(path: &Path) -> bool {
    has_extension(path, "exe") || has_extension(path, "lnk")
}

/// The effect to report, limited to what the source allows. Never a move: the
/// source would delete the user's file.
pub fn choose_effect(allowed: DROPEFFECT) -> DROPEFFECT {
    [DROPEFFECT_LINK, DROPEFFECT_COPY]
        .into_iter()
        .find(|effect| allowed.contains(*effect))
        .unwrap_or(DROPEFFECT_NONE)
}

/// What can be done with these files.
pub fn payload_of(files: &[PathBuf]) -> Payload {
    if files.is_empty() {
        Payload::Nothing
    } else if files.iter().any(|file| is_pinnable(file)) {
        Payload::Apps
    } else {
        Payload::Documents
    }
}

/// Turns a dropped file into a pinned app. Requires COM on this thread.
pub fn resolve_pin(path: &Path) -> Option<PinnedApp> {
    let file = path.to_string_lossy().into_owned();
    if has_extension(path, "exe") {
        return Some(PinnedApp {
            id: app_key(&file, None),
            display_name: lookup_app_name(&file, None),
            exe_path: file,
            aumid: None,
            launch_path: None,
        });
    }
    if !has_extension(path, "lnk") {
        return None;
    }
    let display_name = path.file_stem()?.to_string_lossy().into_owned();
    let link = read_shortcut(path)
        .map_err(|error| tracing::warn!(%error, "unreadable shortcut"))
        .ok()?;
    Some(pin_from_shortcut(file, display_name, link))
}

pub(super) fn pin_from_shortcut(file: String, display_name: String, link: Shortcut) -> PinnedApp {
    // Only packaged apps have an AUMID of the form `family!app`.
    let packaged = link.aumid.as_deref().is_some_and(|id| id.contains('!'));
    if packaged {
        return PinnedApp {
            id: app_key("", link.aumid.as_deref()),
            exe_path: file,
            aumid: link.aumid,
            display_name,
            launch_path: None,
        };
    }
    let has_program = has_extension(Path::new(&link.target), "exe");
    if has_program && link.arguments.is_empty() {
        return PinnedApp {
            id: app_key(&link.target, None),
            exe_path: link.target,
            aumid: None,
            display_name,
            launch_path: None,
        };
    }
    // Everything else opens through the shortcut, which keeps its arguments,
    // working directory and elevation. Its own identity comes first, because
    // several shortcuts may start the same program.
    let exe_path = squirrel_program(&link.target, &link.arguments)
        .or(has_program.then_some(link.target))
        .unwrap_or_else(|| file.clone());
    PinnedApp {
        id: link
            .aumid
            .map_or_else(|| app_key(&file, None), |id| app_key("", Some(&id))),
        exe_path,
        aumid: None,
        display_name,
        launch_path: Some(file),
    }
}

/// The program behind `Update.exe --processStart App.exe`, which is how apps
/// installed by Squirrel start. `app_key` ignores the version folder that the
/// program really runs from.
fn squirrel_program(target: &str, arguments: &str) -> Option<String> {
    let target = Path::new(target);
    if !target.file_name()?.eq_ignore_ascii_case("update.exe") {
        return None;
    }
    let (_, rest) = arguments.split_once("--processStart")?;
    let rest = rest.strip_prefix('=').unwrap_or(rest).trim_start();
    let name = match rest.strip_prefix('"') {
        Some(quoted) => quoted.split('"').next()?,
        None => rest.split_whitespace().next()?,
    };
    // A bare file name, so that the result stays inside the app's folder.
    let is_program = has_extension(Path::new(name), "exe") && !name.contains(['\\', '/', ':']);
    is_program.then(|| target.with_file_name(name).to_string_lossy().into_owned())
}

/// What a shortcut opens.
pub(super) struct Shortcut {
    pub target: String,
    pub arguments: String,
    pub aumid: Option<String>,
}

/// Requires COM on this thread.
pub(super) fn read_shortcut(path: &Path) -> Result<Shortcut> {
    // SAFETY: COM is initialized by the caller. All buffers outlive their calls.
    unsafe {
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
        link.cast::<IPersistFile>()?
            .Load(&HSTRING::from(path), STGM_READ)?;
        let mut target = [0u16; 1024];
        let mut arguments = [0u16; 2048];
        // Shortcuts to packaged apps have no target path.
        let _ = link.GetPath(&mut target, std::ptr::null_mut(), 0);
        let _ = link.GetArguments(&mut arguments);
        let aumid = link
            .cast::<IPropertyStore>()
            .and_then(|store| store.GetValue(&PKEY_AppUserModel_ID))
            .and_then(|value| PropVariantToStringAlloc(&value))
            .map(|text| take_shell_string(text))
            .ok()
            .filter(|id| !id.is_empty());
        Ok(Shortcut {
            target: from_wide(&target),
            arguments: from_wide(&arguments).trim().to_owned(),
            aumid,
        })
    }
}

/// The files and folders in a drag operation.
fn dropped_files(data: &IDataObject) -> Vec<PathBuf> {
    let format = FORMATETC {
        cfFormat: CF_HDROP.0,
        ptd: std::ptr::null_mut(),
        dwAspect: DVASPECT_CONTENT.0,
        lindex: -1,
        tymed: TYMED_HGLOBAL.0 as u32,
    };
    // SAFETY: the medium is read as an `HDROP` only after its type was checked,
    // because the source may ignore the request. It is released after the last
    // use.
    unsafe {
        let Ok(mut medium) = data.GetData(&format) else {
            return Vec::new();
        };
        if medium.tymed != TYMED_HGLOBAL.0 as u32 || medium.u.hGlobal.0.is_null() {
            ReleaseStgMedium(&mut medium);
            return Vec::new();
        }
        let drop = HDROP(medium.u.hGlobal.0);
        let count = DragQueryFileW(drop, u32::MAX, None);
        let files = (0..count)
            .filter_map(|index| {
                let len = DragQueryFileW(drop, index, None) as usize;
                let mut buffer = vec![0u16; len + 1];
                (DragQueryFileW(drop, index, Some(&mut buffer)) != 0)
                    .then(|| PathBuf::from(from_wide(&buffer)))
            })
            .collect();
        ReleaseStgMedium(&mut medium);
        files
    }
}

#[implement(IDropTarget)]
struct DropTarget {
    window: HWND,
    queue: Rc<EventQueue>,
    /// OLE wants an answer at once, so the dock says beforehand where its apps are.
    map: Rc<RefCell<DropMap>>,
    payload: Cell<Payload>,
}

impl DropTarget_Impl {
    fn client_point(&self, point: &POINTL) -> POINT {
        let mut point = POINT {
            x: point.x,
            y: point.y,
        };
        // SAFETY: valid pointer. The window outlives its registration.
        unsafe {
            let _ = ScreenToClient(self.window, &mut point);
        }
        point
    }

    /// What a drop would do at this point. Replaces the effects that the source allows
    /// with the one that applies.
    ///
    /// # Safety
    /// `effect` must be null or valid.
    unsafe fn answer(&self, point: &POINTL, effect: *mut DROPEFFECT) -> Option<DropIntent> {
        let effect = effect.as_mut()?;
        let POINT { x, y } = self.client_point(point);
        let intent = self.map.borrow().intent(x, y, self.payload.get());
        *effect = match intent {
            Some(_) => choose_effect(*effect),
            None => DROPEFFECT_NONE,
        };
        intent.filter(|_| *effect != DROPEFFECT_NONE)
    }

    /// Also tells the dock. It has to come up for files that it cannot take where they
    /// are, or the way to its icons would be closed.
    ///
    /// # Safety
    /// `effect` must be null or valid.
    unsafe fn hover(&self, point: &POINTL, effect: *mut DROPEFFECT) {
        let intent = self.answer(point, effect);
        if self.payload.get() != Payload::Nothing {
            self.queue.push(AppEvent::DropHover(intent));
        }
    }
}

impl IDropTarget_Impl for DropTarget_Impl {
    fn DragEnter(
        &self,
        data: Ref<IDataObject>,
        _keys: MODIFIERKEYS_FLAGS,
        point: &POINTL,
        effect: *mut DROPEFFECT,
    ) -> Result<()> {
        let files = data.as_ref().map(dropped_files).unwrap_or_default();
        self.payload.set(payload_of(&files));
        // SAFETY: OLE passes a valid effect pointer.
        unsafe { self.hover(point, effect) };
        Ok(())
    }

    fn DragOver(
        &self,
        _keys: MODIFIERKEYS_FLAGS,
        point: &POINTL,
        effect: *mut DROPEFFECT,
    ) -> Result<()> {
        // SAFETY: OLE passes a valid effect pointer.
        unsafe { self.hover(point, effect) };
        Ok(())
    }

    fn DragLeave(&self) -> Result<()> {
        self.queue.push(AppEvent::DropLeave);
        Ok(())
    }

    fn Drop(
        &self,
        data: Ref<IDataObject>,
        _keys: MODIFIERKEYS_FLAGS,
        point: &POINTL,
        effect: *mut DROPEFFECT,
    ) -> Result<()> {
        // SAFETY: OLE passes a valid effect pointer.
        let intent = unsafe { self.answer(point, effect) };
        let files = data.as_ref().map(dropped_files).unwrap_or_default();
        self.queue.push(AppEvent::Dropped(files, intent));
        Ok(())
    }
}

/// Keeps a window registered as a drop target.
pub struct DropRegistration {
    window: HWND,
}

impl DropRegistration {
    /// Requires `OleInitialize` on this thread. The window must outlive the
    /// registration.
    pub fn new(window: HWND, queue: Rc<EventQueue>, map: Rc<RefCell<DropMap>>) -> Result<Self> {
        let target: IDropTarget = DropTarget {
            window,
            queue,
            map,
            payload: Cell::default(),
        }
        .into();
        // SAFETY: OLE holds its own reference to the target until it is revoked.
        unsafe { RegisterDragDrop(window, &target)? };
        Ok(Self { window })
    }
}

impl Drop for DropRegistration {
    fn drop(&mut self) {
        // SAFETY: registered in `new` for a window that is still alive.
        unsafe {
            let _ = RevokeDragDrop(self.window);
        }
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use windows::Win32::System::Ole::DROPEFFECT_MOVE;

    #[test]
    fn only_programs_and_shortcuts_are_pinnable() {
        for path in [
            "C:\\a\\App.exe",
            "C:\\a\\App.EXE",
            "C:\\a\\My App.lnk",
            "x.Lnk",
        ] {
            assert!(is_pinnable(Path::new(path)), "{path}");
        }
        for path in [
            "C:\\a\\doc.pdf",
            "C:\\a\\exe",
            "C:\\folder.exe.txt",
            "",
            "C:\\a\\.exe",
        ] {
            assert!(!is_pinnable(Path::new(path)), "{path}");
        }
    }

    #[test]
    fn the_effect_respects_the_source_mask_and_never_moves() {
        let all = DROPEFFECT_COPY | DROPEFFECT_MOVE | DROPEFFECT_LINK;
        assert_eq!(choose_effect(all), DROPEFFECT_LINK);
        let without_link = DROPEFFECT_COPY | DROPEFFECT_MOVE;
        assert_eq!(choose_effect(without_link), DROPEFFECT_COPY);
        assert_eq!(choose_effect(DROPEFFECT_MOVE), DROPEFFECT_NONE);
    }

    #[test]
    fn one_program_among_the_files_is_enough_to_pin_something() {
        let payload = |files: &[&str]| {
            let files: Vec<_> = files.iter().map(PathBuf::from).collect();
            payload_of(&files)
        };
        assert_eq!(payload(&[]), Payload::Nothing);
        assert_eq!(payload(&["C:\\a.pdf", "C:\\folder"]), Payload::Documents);
        assert_eq!(payload(&["C:\\a.pdf", "C:\\b.LNK"]), Payload::Apps);
    }

    /// The real drop target, without a mouse.
    #[test]
    fn the_source_learns_at_once_what_a_drop_would_do() {
        use crate::core::drop_map::DropApp;
        use crate::core::events::Surface;
        use crate::core::geometry::RectPx;
        use crate::platform::window::OverlayWindow;
        let _live = crate::platform::live_test_lock();
        let _ole = crate::platform::OleGuard::new().unwrap();
        let queue = Rc::<EventQueue>::default();
        let window = OverlayWindow::new(Surface::Dock, Rc::default()).unwrap();
        let app = DropApp {
            area: RectPx::new(100, 0, 140, 50),
            opens_files: true,
        };
        let map = DropMap {
            apps: vec![app],
            pinned: 1,
        };
        let target: windows::core::ComObject<DropTarget> = DropTarget {
            window: window.hwnd(),
            queue: queue.clone(),
            map: Rc::new(RefCell::new(map)),
            payload: Cell::new(Payload::Documents),
        }
        .into();
        let mut origin = POINT::default();
        unsafe {
            let _ = windows::Win32::Graphics::Gdi::ClientToScreen(window.hwnd(), &mut origin);
        }
        let all = DROPEFFECT_COPY | DROPEFFECT_MOVE | DROPEFFECT_LINK;
        let hover = |x: i32, allowed: DROPEFFECT| {
            let point = POINTL {
                x: origin.x + x,
                y: origin.y + 20,
            };
            let mut effect = allowed;
            unsafe { target.hover(&point, &mut effect) };
            (effect, queue.pop())
        };
        let opens = Some(DropIntent::OpenWith(0));
        let told = |intent| Some(AppEvent::DropHover(intent));
        assert_eq!(hover(120, all), (DROPEFFECT_LINK, told(opens)));
        assert_eq!(hover(80, all), (DROPEFFECT_NONE, told(None)), "beside it");
        assert_eq!(hover(120, DROPEFFECT_MOVE), (DROPEFFECT_NONE, told(None)));
        target.payload.set(Payload::Apps);
        let pins = Some(DropIntent::Pin(0));
        assert_eq!(hover(80, all), (DROPEFFECT_LINK, told(pins)));
        // Text is none of our business, and brings up no dock.
        target.payload.set(Payload::Nothing);
        assert_eq!(hover(120, all), (DROPEFFECT_NONE, None));
    }

    #[test]
    fn an_executable_resolves_to_a_pin() {
        let _live = crate::platform::live_test_lock();
        let _ole = crate::platform::OleGuard::new().unwrap();
        let app = resolve_pin(Path::new("C:\\Windows\\explorer.exe")).unwrap();
        assert_eq!(app.id, "c:\\windows\\explorer.exe");
        assert_eq!(app.display_name, "File Explorer");
        assert_eq!(resolve_pin(Path::new("C:\\Windows\\win.ini")), None);
    }

    #[test]
    fn shortcuts_resolve_to_their_target_unless_they_carry_arguments() {
        let _live = crate::platform::live_test_lock();
        let _ole = crate::platform::OleGuard::new().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let target = "C:\\Windows\\System32\\notepad.exe";
        let plain = dir.path().join("My Editor.lnk");
        create_shortcut(&plain, target, "").unwrap();
        let app = resolve_pin(&plain).unwrap();
        assert_eq!(app.exe_path.to_lowercase(), target.to_lowercase());
        assert_eq!(app.id, target.to_lowercase());
        assert_eq!(app.display_name, "My Editor");

        let with_args = dir.path().join("Notes.lnk");
        create_shortcut(&with_args, target, "C:\\notes.txt").unwrap();
        let app = resolve_pin(&with_args).unwrap();
        assert_eq!(Path::new(app.launch_target()), with_args, "keeps arguments");
        assert_eq!(app.exe_path.to_lowercase(), target.to_lowercase());
        assert_ne!(app.id, target.to_lowercase(), "both can be pinned");
        assert_eq!(app.display_name, "Notes");
    }

    fn link(target: &str, arguments: &str, aumid: Option<&str>) -> PinnedApp {
        let shortcut = Shortcut {
            target: target.into(),
            arguments: arguments.into(),
            aumid: aumid.map(str::to_owned),
        };
        pin_from_shortcut("C:\\Links\\App.lnk".into(), "App".into(), shortcut)
    }

    #[test]
    fn browser_profiles_and_web_apps_are_known_by_their_aumid() {
        let app = link(
            "C:\\Brave\\brave.exe",
            "--profile-directory=\"Profile 2\"",
            Some("Brave.UserData.Profile2"),
        );
        assert_eq!(app.id, "aumid:brave.userdata.profile2");
        assert_eq!(app.exe_path, "C:\\Brave\\brave.exe");
        assert_eq!(app.launch_target(), "C:\\Links\\App.lnk");
        assert_eq!(app.aumid, None, "it is no packaged app");
        // The default profile has no arguments and stays the plain program.
        let app = link("C:\\Brave\\brave.exe", "", Some("Brave"));
        assert_eq!(
            (app.id.as_str(), app.launch_path),
            ("c:\\brave\\brave.exe", None)
        );
    }

    #[test]
    fn packaged_apps_are_launched_by_their_aumid() {
        let app = link("", "", Some("Family_x!App"));
        assert_eq!(app.id, "aumid:family_x!app");
        assert_eq!(app.aumid.as_deref(), Some("Family_x!App"));
        assert_eq!(app.launch_path, None);
    }

    #[test]
    fn squirrel_shortcuts_group_with_the_versioned_program() {
        let update = "C:\\Local\\Discord\\Update.exe";
        for arguments in [
            "--processStart Discord.exe",
            "--processStart \"Discord.exe\"",
            "--processStart=Discord.exe --process-start-args \"--minimized\"",
        ] {
            let app = link(update, arguments, Some("com.squirrel.Discord.Discord"));
            assert_eq!(app.exe_path, "C:\\Local\\Discord\\Discord.exe");
            let running = "C:\\Local\\Discord\\app-1.0.9163\\Discord.exe";
            assert_eq!(app_key(&app.exe_path, None), app_key(running, None));
            assert_eq!(app.launch_target(), "C:\\Links\\App.lnk");
        }
        for arguments in [
            "",
            "--processStart",
            "--processStart ..\\evil.exe",
            "--checkInstall",
        ] {
            assert_eq!(squirrel_program(update, arguments), None, "{arguments}");
        }
        assert_eq!(squirrel_program("C:\\a.exe", "--processStart b.exe"), None);
    }

    #[test]
    fn shortcuts_without_a_program_open_as_they_are() {
        let app = link("C:\\Docs\\plan.pdf", "", None);
        assert_eq!(app.exe_path, "C:\\Links\\App.lnk");
        assert_eq!(app.launch_target(), "C:\\Links\\App.lnk");
        assert_eq!(app.id, "c:\\links\\app.lnk");
    }

    pub(in crate::platform) fn create_shortcut(
        path: &Path,
        target: &str,
        args: &str,
    ) -> windows::core::Result<()> {
        use windows::core::{Interface, HSTRING};
        use windows::Win32::System::Com::{CoCreateInstance, IPersistFile, CLSCTX_INPROC_SERVER};
        use windows::Win32::UI::Shell::{IShellLinkW, ShellLink};
        unsafe {
            let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
            link.SetPath(&HSTRING::from(target))?;
            link.SetArguments(&HSTRING::from(args))?;
            link.cast::<IPersistFile>()?
                .Save(&HSTRING::from(path), true)
        }
    }
}
