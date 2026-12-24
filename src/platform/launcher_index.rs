//! The apps of the launcher: shortcuts of the Start Menu and packaged apps.
//!
//! A thread of low priority reads them once after the start, and again whenever
//! the launcher opens. The launcher shows the last list until then.

use std::collections::HashSet;
use std::fs;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use windows::core::{w, Result, HSTRING};
use windows::Win32::Foundation::{ERROR_SUCCESS, FILETIME};
use windows::Win32::System::Registry::{
    RegCloseKey, RegOpenKeyExW, RegQueryInfoKeyW, HKEY, HKEY_CURRENT_USER, KEY_QUERY_VALUE,
};
use windows::Win32::System::Threading::{
    GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_BELOW_NORMAL,
};
use windows::Win32::UI::Shell::{
    BHID_EnumItems, FOLDERID_CommonStartMenu, FOLDERID_StartMenu, IEnumShellItems, IShellItem,
    SHCreateItemFromParsingName, SIGDN_NORMALDISPLAY, SIGDN_PARENTRELATIVEPARSING,
};

use super::drag_drop::{pin_from_shortcut, read_shortcut};
use super::known_folder;
use super::win_tracker::take_shell_string;
use super::worker::{Board, Signal, Worker};
use crate::core::events::WindowId;
use crate::dock_store::{app_key, PinnedApp};

/// All installed apps, sorted by name.
pub type AppList = Arc<Vec<PinnedApp>>;
/// A shortcut, and when it was last changed.
type Found = (PathBuf, Option<SystemTime>);

/// Shortcuts of the Start Menu to something else than an app.
const DOCUMENTS: [&str; 12] = [
    "chm", "doc", "docx", "hlp", "htm", "html", "md", "pdf", "rtf", "txt", "url", "xps",
];
/// Windows lists all packaged apps in one call that takes a second or two. The
/// exit of the dock does not wait for that.
const PATIENCE: Duration = Duration::from_millis(100);
/// Deeper than any Start Menu, in case that a folder contains itself.
const MAX_DEPTH: u32 = 8;

/// Whether a shortcut opens an app, and not a manual, a web page or an
/// uninstaller. Parts of Windows such as the Control Panel have no target path.
fn opens_app(target: &str, arguments: &str) -> bool {
    let lowercase = |part: Option<&std::ffi::OsStr>| {
        let part = part.map(|part| part.to_string_lossy().to_lowercase());
        part.unwrap_or_default()
    };
    let target = Path::new(target);
    let (stem, extension) = (lowercase(target.file_stem()), lowercase(target.extension()));
    let arguments = arguments.to_lowercase();
    let is_numbered = |rest: &str| rest.chars().all(|c| c.is_ascii_digit());
    let removes_app = ["uninst", "uninstall", "uninstaller"].contains(&stem.as_str())
        || stem.strip_prefix("unins").is_some_and(is_numbered)
        || (stem == "msiexec" && arguments.contains("/x"))
        || arguments.contains("uninstall");
    !removes_app && !DOCUMENTS.contains(&extension.as_str())
}

/// Lists every app once, sorted by name. The first of several alike wins.
fn tidy(mut apps: Vec<PinnedApp>) -> Vec<PinnedApp> {
    let (mut ids, mut programs) = (HashSet::new(), HashSet::new());
    apps.retain(|app| {
        let name = app.display_name.trim().to_lowercase();
        let program = app_key(&app.exe_path, app.aumid.as_deref());
        !name.is_empty() && ids.insert(app.id.clone()) && programs.insert((name, program))
    });
    apps.sort_by_cached_key(|app| (app.display_name.to_lowercase(), app.id.clone()));
    apps
}

fn collect_shortcuts(folder: &Path, depth: u32, found: &mut Vec<Found>) {
    let Ok(entries) = fs::read_dir(folder) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
            // These start with Windows, and are listed elsewhere if they are apps.
            if depth < MAX_DEPTH && entry.file_name() != "Startup" {
                collect_shortcuts(&path, depth + 1, found);
            }
        } else if path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("lnk"))
        {
            let changed = entry.metadata().and_then(|data| data.modified());
            found.push((path, changed.ok()));
        }
    }
}

/// The name of a file as Explorer shows it. Translations are in a file beside it.
fn shown_name(path: &Path) -> Option<String> {
    let translated = || -> Result<String> {
        // SAFETY: COM is initialized on this thread, and the string is owned.
        unsafe {
            let item: IShellItem = SHCreateItemFromParsingName(&HSTRING::from(path), None)?;
            Ok(take_shell_string(item.GetDisplayName(SIGDN_NORMALDISPLAY)?))
        }
    };
    let has_translations = path.with_file_name("desktop.ini").exists();
    let name = has_translations.then(|| translated().ok()).flatten();
    name.or_else(|| Some(path.file_stem()?.to_str()?.to_owned()))
}

fn shortcut_app(path: &Path) -> Option<PinnedApp> {
    let link = read_shortcut(path).ok()?;
    let is_left_over = !link.target.is_empty() && !Path::new(&link.target).exists();
    if is_left_over || !opens_app(&link.target, &link.arguments) {
        return None;
    }
    let file = path.to_str()?.to_owned();
    let mut app = pin_from_shortcut(file.clone(), shown_name(path)?, link);
    if app.aumid.is_none() {
        // With its own icon and working directory, as from the Start Menu.
        app.launch_path = Some(file);
    }
    Some(app)
}

/// The Start Menu of all users comes first: programs put their own shortcuts there. Most
/// are in its folder `Programs`, but some makers of PCs put theirs beside it.
fn start_menus() -> Vec<PathBuf> {
    let folders = [FOLDERID_CommonStartMenu, FOLDERID_StartMenu];
    folders.iter().filter_map(known_folder).collect()
}

fn shortcuts() -> Vec<Found> {
    let mut found = Vec::new();
    for folder in start_menus() {
        collect_shortcuts(&folder, 0, &mut found);
    }
    found
}

/// When a packaged app was last installed, updated or removed.
fn packages_changed() -> Option<FILETIME> {
    let packages = w!("Software\\Classes\\Local Settings\\Software\\Microsoft\\Windows\\CurrentVersion\\AppModel\\Repository\\Packages");
    let mut key = HKEY::default();
    let mut changed = FILETIME::default();
    // SAFETY: valid out pointers. The key is closed after its only use.
    unsafe {
        RegOpenKeyExW(HKEY_CURRENT_USER, packages, None, KEY_QUERY_VALUE, &mut key)
            .ok()
            .ok()?;
        let nothing = None;
        let status = RegQueryInfoKeyW(
            key,
            None,
            None,
            None,
            nothing,
            nothing,
            nothing,
            nothing,
            nothing,
            nothing,
            nothing,
            Some(&mut changed),
        );
        let _ = RegCloseKey(key);
        (status == ERROR_SUCCESS).then_some(changed)
    }
}

/// Differs as soon as an app was installed, changed or removed. Windows needs
/// seconds to list all packaged apps, but only a moment for this.
fn fingerprint(shortcuts: &[Found]) -> Option<u64> {
    let packages = packages_changed()?;
    let mut hasher = DefaultHasher::new();
    shortcuts.hash(&mut hasher);
    (packages.dwLowDateTime, packages.dwHighDateTime).hash(&mut hasher);
    Some(hasher.finish())
}

/// With what the next look is compared. After a list with gaps, everything is read again.
fn known_state(fingerprint: Option<u64>, is_complete: bool) -> Option<u64> {
    fingerprint.filter(|_| is_complete)
}

/// `None` for a shortcut, and for an app that has no name because it is just being removed.
///
/// # Safety
/// COM is initialized on this thread.
unsafe fn packaged_app(item: &IShellItem) -> Option<PinnedApp> {
    let name = |form| {
        let name = item.GetDisplayName(form).ok();
        name.map(|name| take_shell_string(name))
    };
    // Only the ID of a packaged app has the form `family!app`.
    let id = name(SIGDN_PARENTRELATIVEPARSING).filter(|id| id.contains('!'))?;
    Some(PinnedApp {
        id: app_key("", Some(&id)),
        exe_path: String::new(),
        aumid: Some(id),
        display_name: name(SIGDN_NORMALDISPLAY)?,
        launch_path: None,
    })
}

/// Adds the packaged apps. The same folder lists shortcuts, too, but without
/// what is needed to group their windows with them.
fn packaged_apps(signal: &Signal, apps: &mut Vec<PinnedApp>) -> Result<()> {
    // SAFETY: COM is initialized on this thread. The array has room for one item,
    // and all strings are owned.
    unsafe {
        let folder: IShellItem = SHCreateItemFromParsingName(w!("shell:AppsFolder"), None)?;
        let items: IEnumShellItems = folder.BindToHandler(None, &BHID_EnumItems)?;
        while !signal.is_stopped() {
            let mut next = [None];
            let mut count = 0;
            items.Next(&mut next, Some(&mut count))?;
            let Some(item) = next[0].take().filter(|_| count == 1) else {
                break;
            };
            apps.extend(packaged_app(&item));
        }
    }
    Ok(())
}

/// All apps, and whether the list has no gaps. `None` if the thread has to end.
fn scan(shortcuts: &[Found], signal: &Signal) -> Option<(Vec<PinnedApp>, bool)> {
    let mut apps = Vec::new();
    let packaged = packaged_apps(signal, &mut apps);
    if let Err(error) = &packaged {
        tracing::warn!(%error, "cannot list packaged apps");
    }
    for (path, _) in shortcuts {
        if signal.is_stopped() {
            break;
        }
        apps.extend(shortcut_app(path));
    }
    (!signal.is_stopped()).then(|| (tidy(apps), packaged.is_ok()))
}

/// Lists the installed apps in the background.
pub struct LauncherIndex {
    board: Arc<Board<AppList>>,
    worker: Worker<()>,
}

impl LauncherIndex {
    /// Begins at once. `window` is told when there is a new list.
    pub fn start(window: Option<WindowId>) -> Self {
        let board = Arc::new(Board::new(AppList::default(), window));
        let output = board.clone();
        let worker = Worker::start("launcher-index", move |requests| {
            // SAFETY: the pseudo handle of this thread is always valid.
            unsafe {
                let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL);
            }
            let mut last = None;
            while requests.next_batch(Duration::ZERO).is_some() {
                let shortcuts = shortcuts();
                let now = fingerprint(&shortcuts);
                if now.is_some() && now == last {
                    continue;
                }
                if let Some((apps, is_complete)) = scan(&shortcuts, &requests.signal) {
                    tracing::debug!(count = apps.len(), "listed the installed apps");
                    output.write(|list| *list = Arc::new(apps));
                    last = known_state(now, is_complete);
                }
            }
        });
        let worker = worker.with_patience(PATIENCE);
        worker.send(());
        Self { board, worker }
    }

    /// Looks for apps that are new or gone.
    pub fn refresh(&self) {
        self.worker.send(());
    }

    pub fn apps(&self) -> AppList {
        self.board.read()
    }

    /// Asks the thread to end. Dropping the index waits for that.
    pub fn stop(&self) {
        self.worker.stop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    #[test]
    fn manuals_web_pages_and_uninstallers_are_no_apps() {
        for (name, target, arguments) in [
            ("Paint", "C:\\Windows\\System32\\mspaint.exe", ""),
            ("Services", "C:\\Windows\\system32\\services.msc", ""),
            (
                "Node.js command prompt",
                "C:\\Windows\\cmd.exe",
                "/k \"C:\\nodevars.bat\"",
            ),
            // A part of Windows without a file, such as the Control Panel.
            ("Control Panel", "", ""),
            ("Old Projects", "D:\\Old Projects", ""),
            ("Node.js", "D:\\Work\\node.js", ""),
            ("Uninstall Tool", "C:\\Tools\\UninstallTool.exe", ""),
        ] {
            assert!(opens_app(target, arguments), "{name}");
        }
        for (name, target, arguments) in [
            ("Documentation", "C:\\VLC\\Documentation.url", ""),
            ("WinRAR help", "C:\\WinRAR\\WinRAR.CHM", ""),
            ("User manual", "C:\\VirtualBox\\UserManual.pdf", ""),
            ("Release Notes", "C:\\Git\\ReleaseNotes.html", ""),
            ("View README", "C:\\Greenfoot\\README.TXT", ""),
            ("Uninstall XAMPP", "C:\\xampp\\uninstall.exe", ""),
            ("Remove Telegram", "C:\\Telegram\\unins000.exe", ""),
            (
                "Uninstall Node.js",
                "C:\\Windows\\System32\\msiexec.exe",
                "/x {8985}",
            ),
            ("Zoom entfernen", "C:\\Zoom\\Installer.exe", "/uninstall"),
        ] {
            assert!(!opens_app(target, arguments), "{name}");
        }
    }

    fn app(id: &str, name: &str, exe: &str) -> PinnedApp {
        PinnedApp {
            id: id.to_owned(),
            exe_path: exe.to_owned(),
            aumid: None,
            display_name: name.to_owned(),
            launch_path: None,
        }
    }

    #[test]
    fn every_app_is_listed_once_and_in_order() {
        let packaged = |id: &str, name: &str| PinnedApp {
            aumid: Some(id.to_owned()),
            ..app(id, name, "")
        };
        let apps = tidy(vec![
            app("a", "zebra", "C:\\z.exe"),
            app("chrome", "Google Chrome", "C:\\Chrome\\chrome.exe"),
            app("7", "7-Zip", "C:\\7z.exe"),
            // The same shortcut for one user, and one with other arguments.
            app("chrome", "Google Chrome", "C:\\Chrome\\chrome.exe"),
            app("other", "google chrome", "c:\\chrome\\CHROME.exe"),
            app("web", "Mail", "C:\\Chrome\\chrome.exe"),
            // Two different apps that happen to have the same name.
            packaged("one", "Pinterest"),
            packaged("two", "Pinterest"),
            app("three", "Pinterest", "C:\\pinterest.exe"),
            app("nameless", " ", "C:\\x.exe"),
        ]);
        let names: Vec<_> = apps.iter().map(|app| app.display_name.as_str()).collect();
        let expected = [
            "7-Zip",
            "Google Chrome",
            "Mail",
            "Pinterest",
            "Pinterest",
            "Pinterest",
            "zebra",
        ];
        assert_eq!(names, expected);
        assert_eq!(apps[1].id, "chrome", "the first one wins");
    }

    /// The makers of PCs put some of theirs beside the folder `Programs`, and Windows shows
    /// them as well.
    #[test]
    fn the_whole_start_menu_is_searched() {
        let folders = start_menus();
        assert_eq!(folders.len(), 2, "that of all users, and that of this one");
        for folder in &folders {
            assert!(folder.join("Programs").is_dir(), "{folder:?}");
        }
        assert_ne!(folders[0], folders[1]);
    }

    /// A single app without a name must not hide those behind it, and a list with gaps
    /// must not stay until the next app is installed.
    #[test]
    fn what_could_not_be_read_is_read_again() {
        let found = Some(7);
        assert_eq!(known_state(found, true), Some(7));
        assert_eq!(known_state(found, false), None);
        assert_eq!(known_state(None, true), None);
    }

    #[test]
    fn shortcuts_are_found_in_folders_but_not_among_autostart_programs() {
        let folder = tempfile::tempdir().unwrap();
        let file = |path: &str| {
            let path = folder.path().join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, "").unwrap();
        };
        for path in [
            "Paint.lnk",
            "Tools/Deep/Editor.LNK",
            "Tools/desktop.ini",
            "Tools/Web.url",
            "Startup/Helper.lnk",
        ] {
            file(path);
        }
        let find = |path: &Path| {
            let mut found = Vec::new();
            collect_shortcuts(path, 0, &mut found);
            found
        };
        let found = find(folder.path());
        let mut names: Vec<_> = found
            .iter()
            .map(|(path, _)| path.file_name().unwrap().to_str().unwrap())
            .collect();
        names.sort();
        assert_eq!(names, ["Editor.LNK", "Paint.lnk"]);
        assert!(find(&folder.path().join("missing")).is_empty());

        // Nothing is read again until something has changed.
        let before = fingerprint(&found);
        assert!(before.is_some(), "Windows keeps a list of its packages");
        assert_eq!(fingerprint(&find(folder.path())), before);
        file("Tools/New.lnk");
        assert_ne!(fingerprint(&find(folder.path())), before);
        std::fs::remove_file(folder.path().join("Tools/New.lnk")).unwrap();
        assert_eq!(fingerprint(&find(folder.path())), before);
    }

    /// Only a few folders of Windows have translated names.
    #[test]
    fn names_come_from_the_file_or_from_its_folder() {
        let _live = crate::platform::live_test_lock();
        let _ole = crate::platform::OleGuard::new().unwrap();
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("My App.lnk");
        std::fs::write(&path, "").unwrap();
        assert_eq!(shown_name(&path).as_deref(), Some("My App"));
        std::fs::write(folder.path().join("desktop.ini"), "[x]").unwrap();
        assert_eq!(shown_name(&path).as_deref(), Some("My App"));
        assert_eq!(
            shown_name(&folder.path().join("Gone.lnk")).as_deref(),
            Some("Gone")
        );
    }

    /// Reads the Start Menu of this PC and changes nothing.
    #[test]
    fn the_apps_of_this_pc_are_found() {
        let index = LauncherIndex::start(None);
        assert!(index.apps().is_empty(), "nobody waits for it");
        let start = Instant::now();
        while index.apps().is_empty() {
            assert!(start.elapsed() < Duration::from_secs(60));
            std::thread::sleep(Duration::from_millis(20));
        }
        let apps = index.apps();
        let settings = |app: &&PinnedApp| {
            let aumid = app.aumid.as_deref().unwrap_or_default();
            aumid.starts_with("windows.immersivecontrolpanel_")
        };
        assert!(apps.iter().any(|app| settings(&app)), "a packaged app");
        assert!(apps.iter().any(|app| app.aumid.is_none()), "a shortcut");
        assert_eq!(tidy(apps.to_vec()), *apps);
        for app in apps.iter() {
            assert!(!app.display_name.ends_with(".lnk"), "{app:?}");
            assert!(!app.id.is_empty() && app.aumid.as_deref() != Some(""));
        }
        // Every packaged app that Windows lists is here, under the same name.
        let _live = crate::platform::live_test_lock();
        let _ole = crate::platform::OleGuard::new().unwrap();
        let mut packaged = Vec::new();
        packaged_apps(&Signal::default(), &mut packaged).unwrap();
        assert!(packaged.len() > 5);
        for app in &packaged {
            assert!(apps.contains(app), "{app:?}");
        }
    }

    #[test]
    fn the_index_ends_in_the_middle_of_its_work() {
        let index = LauncherIndex::start(None);
        // Long enough to be inside of the one call that takes seconds.
        std::thread::sleep(Duration::from_millis(200));
        let start = Instant::now();
        drop(index);
        assert!(start.elapsed() < Duration::from_secs(1));
    }
}
