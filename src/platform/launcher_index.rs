//! The apps of the launcher: shortcuts of the Start Menu and packaged apps.
//!
//! A thread of low priority reads them once after the start, and again whenever
//! the launcher opens. The launcher shows the last list until then.

use std::collections::{HashMap, HashSet};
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
    BHID_EnumItems, FOLDERID_CommonStartMenu, FOLDERID_LocalAppData, FOLDERID_StartMenu,
    FOLDERID_System, IEnumShellItems, IShellItem, SHCreateItemFromParsingName, SIGDN_NORMALDISPLAY,
    SIGDN_PARENTRELATIVEPARSING,
};

use super::drag_drop::{pin_from_shortcut, read_shortcut, Shortcut};
use super::win_tracker::take_shell_string;
use super::worker::{Board, Signal, Worker};
use super::{file_name_lower, known_folder};
use crate::core::app_identity::{is_ordinary, Identities};
use crate::core::events::WindowId;
use crate::dock_store::{app_key, is_aumid_key, PinnedApp};

/// All installed apps, sorted by name.
pub type AppList = Arc<Vec<PinnedApp>>;

/// What the Start Menu has.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Installed {
    pub apps: AppList,
    /// The same apps by the IDs of their windows.
    pub identities: Arc<Identities>,
}

/// An app that was found, and what else its shortcut says.
#[derive(Debug, Clone, PartialEq)]
struct Listed {
    app: PinnedApp,
    /// The AppUserModelID of its windows.
    aumid: Option<String>,
    /// Squirrel has installed it for this user.
    is_squirrel: bool,
}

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

/// The shortcut of File Explorer has this ID, and no target path.
const EXPLORER: &str = "Microsoft.Windows.Explorer";
/// An app that removes others is no uninstaller.
const UNINSTALL_TOOL: &str = "uninstall tool";

/// Whether a shortcut opens an app, and not a manual, a web page or an
/// uninstaller. Parts of Windows such as the Control Panel have no target path.
fn opens_app(name: &str, target: &str, arguments: &str) -> bool {
    let lowercase = |part: Option<&std::ffi::OsStr>| {
        let part = part.map(|part| part.to_string_lossy().to_lowercase());
        part.unwrap_or_default()
    };
    let name = name.trim().to_lowercase();
    let is_beside_uninstaller = target.to_lowercase().contains("\\uninstall\\");
    let target = Path::new(target);
    let (stem, extension) = (lowercase(target.file_stem()), lowercase(target.extension()));
    let arguments = arguments.to_lowercase();
    let is_numbered = |rest: &str| rest.chars().all(|c| c.is_ascii_digit());
    let removes_app = ["uninst", "uninstall", "uninstaller"].contains(&stem.as_str())
        || stem.strip_prefix("unins").is_some_and(is_numbered)
        || (stem == "msiexec" && arguments.contains("/x"))
        || arguments.contains("uninstall")
        || is_beside_uninstaller
        || (name.starts_with("uninstall ") && name != UNINSTALL_TOOL);
    !removes_app && !DOCUMENTS.contains(&extension.as_str())
}

/// The old version of an app that is in the store now. Squirrel leaves its shortcut in the
/// Start Menu, although nobody updates it any more.
fn forget_left_overs(listed: &mut Vec<Listed>) {
    let name = |app: &PinnedApp| app.display_name.trim().to_lowercase();
    let packaged = listed.iter().filter(|item| item.app.package_id().is_some());
    let packaged: HashSet<String> = packaged.map(|item| name(&item.app)).collect();
    listed.retain(|item| !(item.is_squirrel && packaged.contains(&name(&item.app))));
}

/// A running program is known under its path. So is the app that starts it, even if its
/// shortcut has arguments or an ID, unless several apps start the same program.
fn name_by_program(listed: &mut [Listed]) {
    let program_of = |item: &Listed| {
        let is_own = item.aumid.as_deref().is_none_or(is_ordinary);
        let is_starter = file_name_lower(&item.app.exe_path).ends_with("_proxy.exe");
        let is_program = item.app.package_id().is_none() && item.app.is_program();
        (is_own && is_program && !is_starter).then(|| app_key(&item.app.exe_path, None))
    };
    let mut names: HashMap<String, HashSet<String>> = HashMap::new();
    for item in listed.iter() {
        if let Some(program) = program_of(item) {
            let name = item.app.display_name.trim().to_lowercase();
            names.entry(program).or_default().insert(name);
        }
    }
    for item in listed {
        let program = program_of(item).filter(|program| names[program].len() == 1);
        if let Some(program) = program {
            item.app.id = program;
        }
    }
}

/// Programs of Windows that only start an app from its store, and the ID of that app. Who has
/// pinned one of them has pinned the app.
fn starters() -> Vec<(PathBuf, &'static str)> {
    let system = known_folder(&FOLDERID_System);
    let aliases = known_folder(&FOLDERID_LocalAppData);
    let aliases = aliases.map(|folder| folder.join("Microsoft\\WindowsApps"));
    // Windows still has the old Notepad. It opens as long as this is switched off.
    let has_alias = |file: &str| aliases.is_some_and(|it| it.join(file).symlink_metadata().is_ok());
    let notepad = has_alias("notepad.exe")
        .then_some(("notepad.exe", "Microsoft.WindowsNotepad_8wekyb3d8bbwe!App"));
    let calculator = ("calc.exe", "Microsoft.WindowsCalculator_8wekyb3d8bbwe!App");
    let files = std::iter::once(calculator).chain(notepad);
    let whole = |(file, aumid)| Some((system.as_ref()?.join(file), aumid));
    files.filter_map(whole).collect()
}

/// All apps, and what is known about their windows.
fn arrange(mut listed: Vec<Listed>, starters: &[(PathBuf, &str)]) -> Installed {
    forget_left_overs(&mut listed);
    let before: Vec<String> = listed.iter().map(|item| item.app.id.clone()).collect();
    name_by_program(&mut listed);
    let apps = tidy(listed.iter().map(|item| item.app.clone()).collect());
    let mut identities = Identities::default();
    for (item, old) in listed.iter().zip(&before) {
        // One of several alike was left out, but its windows still belong to the app.
        let same = apps.iter().find(|app| app.id == item.app.id);
        let same = same.or_else(|| apps.iter().find(|app| is_double(app, &item.app)));
        let Some(app) = same else {
            continue;
        };
        if let Some(aumid) = &item.aumid {
            identities.add(aumid, app);
            if !is_aumid_key(&app.id) {
                identities.rename(&app_key("", Some(aumid)), app);
            }
        }
        identities.rename(old, app);
    }
    for (program, aumid) in starters {
        if let Some(app) = identities.get(aumid).cloned() {
            identities.rename(&app_key(&program.to_string_lossy(), None), &app);
        }
    }
    Installed {
        apps: Arc::new(apps),
        identities: Arc::new(identities),
    }
}

/// The name and the program of an app. Nobody could tell apart two with the same.
fn look(app: &PinnedApp) -> (String, String) {
    let name = app.display_name.trim().to_lowercase();
    (name, app_key(&app.exe_path, app.aumid.as_deref()))
}

fn is_double(a: &PinnedApp, b: &PinnedApp) -> bool {
    look(a) == look(b)
}

/// Lists every app once, sorted by name. The first of several alike wins.
fn tidy(mut apps: Vec<PinnedApp>) -> Vec<PinnedApp> {
    let (mut ids, mut looks) = (HashSet::new(), HashSet::new());
    apps.retain(|app| {
        let look = look(app);
        !look.0.is_empty() && ids.insert(app.id.clone()) && looks.insert(look)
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

/// Whether Squirrel has installed the program behind a shortcut. It has an ID like
/// `com.squirrel.Discord.Discord`, and its updater is beside it.
fn is_squirrel(link: &Shortcut) -> bool {
    let has_id = link.aumid.as_deref().is_some_and(|id| {
        let id = id.to_lowercase();
        id.starts_with("com.squirrel.")
    });
    let folder = Path::new(&link.target).parent();
    has_id || folder.is_some_and(|folder| folder.join("Update.exe").is_file())
}

fn shortcut_app(path: &Path) -> Option<Listed> {
    let mut link = read_shortcut(path).ok()?;
    let is_left_over = !link.target.is_empty() && !Path::new(&link.target).exists();
    let name = shown_name(path)?;
    if is_left_over || !opens_app(&name, &link.target, &link.arguments) {
        return None;
    }
    let is_explorer = |id: &str| id.eq_ignore_ascii_case(EXPLORER);
    if link.target.is_empty() && link.aumid.as_deref().is_some_and(is_explorer) {
        link.target = explorer_path();
    }
    let (aumid, is_squirrel) = (link.aumid.clone(), is_squirrel(&link));
    let file = path.to_str()?.to_owned();
    let mut app = pin_from_shortcut(file.clone(), name, link);
    if app.aumid.is_none() {
        // With its own icon and working directory, as from the Start Menu.
        app.launch_path = Some(file);
    }
    Some(Listed {
        app,
        aumid,
        is_squirrel,
    })
}

/// File Explorer itself, which is in the folder of Windows.
pub fn explorer_path() -> String {
    let windows = std::env::var("WINDIR").unwrap_or_else(|_| "C:\\Windows".into());
    format!("{windows}\\explorer.exe")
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
unsafe fn packaged_app(item: &IShellItem) -> Option<Listed> {
    let name = |form| {
        let name = item.GetDisplayName(form).ok();
        name.map(|name| take_shell_string(name))
    };
    // Only the ID of a packaged app has the form `family!app`.
    let id = name(SIGDN_PARENTRELATIVEPARSING).filter(|id| id.contains('!'))?;
    Some(Listed {
        app: PinnedApp {
            id: app_key("", Some(&id)),
            aumid: Some(id.clone()),
            display_name: name(SIGDN_NORMALDISPLAY)?,
            ..PinnedApp::default()
        },
        aumid: Some(id),
        is_squirrel: false,
    })
}

/// Adds the packaged apps. The same folder lists shortcuts, too, but without
/// what is needed to group their windows with them.
fn packaged_apps(signal: &Signal, apps: &mut Vec<Listed>) -> Result<()> {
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
fn scan(shortcuts: &[Found], signal: &Signal) -> Option<(Installed, bool)> {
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
    (!signal.is_stopped()).then(|| (arrange(apps, &starters()), packaged.is_ok()))
}

/// Lists the installed apps in the background.
pub struct LauncherIndex {
    board: Arc<Board<Installed>>,
    worker: Worker<()>,
}

impl LauncherIndex {
    /// Begins at once. `window` is told when there is a new list.
    pub fn start(window: Option<WindowId>) -> Self {
        let board = Arc::new(Board::new(Installed::default(), window));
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
                if let Some((installed, is_complete)) = scan(&shortcuts, &requests.signal) {
                    tracing::debug!(count = installed.apps.len(), "listed the installed apps");
                    output.write(|list| *list = installed);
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

    pub fn installed(&self) -> Installed {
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
            // An app with this name, which removes others.
            ("Uninstall Tool", "C:\\Tools\\UninstallTool.exe", ""),
            ("Uninstaller Pro", "C:\\Tools\\pro.exe", ""),
        ] {
            assert!(opens_app(name, target, arguments), "{name}");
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
            // Nothing but the name, or nothing but the folder.
            (
                "Uninstall Zoom Workplace",
                "C:\\Zoom\\bin\\Installer.exe",
                "",
            ),
            ("UNINSTALL App", "C:\\App\\setup.exe", ""),
            ("Zoom", "C:\\Zoom\\Uninstall\\Installer.exe", ""),
        ] {
            assert!(!opens_app(name, target, arguments), "{name}");
        }
    }

    fn app(id: &str, name: &str, exe: &str) -> PinnedApp {
        PinnedApp {
            id: id.to_owned(),
            exe_path: exe.to_owned(),
            display_name: name.to_owned(),
            ..PinnedApp::default()
        }
    }

    /// A shortcut of the Start Menu, as `shortcut_app` finds it.
    fn listed(name: &str, target: &str, arguments: &str, aumid: Option<&str>) -> Listed {
        let link = Shortcut {
            target: target.into(),
            arguments: arguments.into(),
            aumid: aumid.map(str::to_owned),
        };
        let is_squirrel = is_squirrel(&link);
        let file = format!("C:\\Menu\\{name}.lnk");
        let mut app = pin_from_shortcut(file.clone(), name.into(), link);
        if app.aumid.is_none() {
            app.launch_path = Some(file);
        }
        Listed {
            app,
            aumid: aumid.map(str::to_owned),
            is_squirrel,
        }
    }

    fn of(listed: Vec<Listed>) -> Installed {
        arrange(listed, &[])
    }

    /// `calc.exe` has been nothing but a starter since the calculator is in the store.
    #[test]
    fn a_pinned_starter_becomes_the_app_that_it_opens() {
        let aumid = "Maker.Calculator_1a!App";
        let store = PinnedApp {
            id: app_key("", Some(aumid)),
            aumid: Some(aumid.into()),
            display_name: "Calculator".into(),
            ..PinnedApp::default()
        };
        let store = Listed {
            app: store,
            aumid: Some(aumid.into()),
            is_squirrel: false,
        };
        let program = "C:\\Windows\\System32\\calc.exe";
        let starters = [(PathBuf::from(program), aumid)];
        let installed = arrange(vec![store], &starters);
        let app = installed.identities.renamed(&app_key(program, None));
        assert_eq!(app.unwrap().aumid.as_deref(), Some(aumid));
        // Whoever has removed the app keeps the pin as it is.
        let without = arrange(Vec::new(), &starters).identities;
        assert_eq!(without.renamed(&app_key(program, None)), None);
    }

    #[test]
    fn the_starters_of_this_pc_are_programs() {
        let starters = starters();
        assert!(!starters.is_empty(), "the calculator always has one");
        assert!(starters.iter().all(|(program, _)| program.is_file()));
    }

    fn list(installed: &Installed) -> Vec<(&str, &str)> {
        let apps = installed.apps.iter();
        apps.map(|app| (&*app.display_name, &*app.id)).collect()
    }

    /// Chrome puts arguments into its shortcut, and has one for all users and one for this
    /// one. A pinned Chrome that is running is known under its path.
    #[test]
    fn a_browser_is_listed_once_and_under_its_program() {
        let chrome = "C:\\Chrome\\chrome.exe";
        let installed = of(vec![
            listed(
                "Google Chrome",
                chrome,
                "--source=start-menu",
                Some("Chrome"),
            ),
            listed("Google Chrome", chrome, "--remote-debugging-port=1", None),
            listed(
                "Work",
                chrome,
                "--profile-directory=W",
                Some("Chrome.UserData.W"),
            ),
            listed(
                "Radio",
                "C:\\Chrome\\chrome_proxy.exe",
                "--app-id=r",
                Some("Chrome._crx_r"),
            ),
            listed("Page", "C:\\Chrome\\chrome_proxy.exe", "https://a.b", None),
        ]);
        let expected = [
            ("Google Chrome", "c:\\chrome\\chrome.exe"),
            ("Page", "c:\\menu\\page.lnk"),
            ("Radio", "aumid:chrome._crx_r"),
            ("Work", "aumid:chrome.userdata.w"),
        ];
        assert_eq!(list(&installed), expected);
        let name = |id: &str| Some(&*installed.identities.get(id)?.display_name);
        assert_eq!(name("chrome"), Some("Google Chrome"));
        assert_eq!(name("Chrome._crx_r"), Some("Radio"));
        // Pins from before know it under the ID of its shortcut, or under that itself.
        for old in ["aumid:chrome", "c:\\menu\\google chrome.lnk"] {
            let app = installed.identities.renamed(old).unwrap();
            assert_eq!(app.id, "c:\\chrome\\chrome.exe");
        }
        assert_eq!(installed.identities.renamed("aumid:chrome._crx_r"), None);
    }

    /// Several apps with one program each keep what tells them apart.
    #[test]
    fn apps_that_share_a_program_keep_their_own_keys() {
        let (starter, notes) = ("C:\\WPS\\launch.exe", "C:\\Office\\ONENOTE.EXE");
        let installed = of(vec![
            listed("WPS Sheets", starter, "/et", Some("Kingsoft.Office.ET")),
            listed("WPS Slides", starter, "/wpp", Some("Kingsoft.Office.WPP")),
            listed(
                "OneNote",
                notes,
                "",
                Some("Microsoft.Office.ONENOTE.EXE.15"),
            ),
            listed(
                "Sticky Notes",
                notes,
                "/memory",
                Some("Microsoft.Office.Memory"),
            ),
        ]);
        let expected = [
            ("OneNote", "c:\\office\\onenote.exe"),
            ("Sticky Notes", "aumid:microsoft.office.memory"),
            ("WPS Sheets", "aumid:kingsoft.office.et"),
            ("WPS Slides", "aumid:kingsoft.office.wpp"),
        ];
        assert_eq!(list(&installed), expected);
    }

    /// WhatsApp was a program once, and is in the store now.
    #[test]
    fn what_squirrel_has_left_behind_makes_room_for_the_app_of_the_store() {
        let store = Listed {
            app: PinnedApp {
                aumid: Some("Whats_x!App".into()),
                ..app("aumid:whats_x!app", "WhatsApp", "")
            },
            aumid: Some("Whats_x!App".into()),
            is_squirrel: false,
        };
        let old = |name: &str, id: &str| {
            let target = format!("C:\\Local\\{name}\\{name}.exe");
            listed(name, &target, "", Some(id))
        };
        let left_over = old("WhatsApp", "com.squirrel.WhatsApp.WhatsApp");
        let discord = old("Discord", "com.squirrel.Discord.Discord");
        let installed = of(vec![store.clone(), left_over.clone(), discord.clone()]);
        let names: Vec<_> = list(&installed).into_iter().map(|(name, _)| name).collect();
        assert_eq!(names, ["Discord", "WhatsApp"]);
        assert!(installed.apps[1].aumid.is_some(), "the one of the store");
        // Without that, it is the only one. And two real apps may share a name.
        let installed = of(vec![left_over, discord]);
        assert_eq!(installed.apps.len(), 2);
        let desktop = listed("WhatsApp", "C:\\Other\\WhatsApp.exe", "", None);
        assert_eq!(of(vec![store, desktop]).apps.len(), 2);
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
        assert!(index.installed().apps.is_empty(), "nobody waits for it");
        let start = Instant::now();
        while index.installed().apps.is_empty() {
            assert!(start.elapsed() < Duration::from_secs(60));
            std::thread::sleep(Duration::from_millis(20));
        }
        let Installed { apps, identities } = index.installed();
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
        for item in &packaged {
            assert!(apps.contains(&item.app), "{item:?}");
        }
        // File Explorer is the one that is pinned at the first start.
        let explorer = identities.get(EXPLORER).unwrap();
        assert_eq!(explorer.id, app_key(&explorer_path(), None));
        assert!(explorer.is_program() && !explorer.can_elevate());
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
