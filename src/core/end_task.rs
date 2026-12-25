//! What "End task" may end, and what it must never touch.
//!
//! An app goes with all of its processes, also those that would live on without a window.
//! Everything that Windows needs, and everything that other apps live in, stays.

use crate::core::app_identity::is_browser;
use crate::core::dock_state::{ItemWindow, Process};
use crate::core::events::WindowId;
use crate::dock_store::app_key;

/// Windows does not work without them, or they belong to all apps at once.
const PROTECTED: [&str; 37] = [
    "applicationframehost.exe",
    "audiodg.exe",
    "conhost.exe",
    "csrss.exe",
    "ctfmon.exe",
    "dllhost.exe",
    "dwm.exe",
    "explorer.exe",
    "fontdrvhost.exe",
    "lockapp.exe",
    "logonui.exe",
    "lsaiso.exe",
    "lsass.exe",
    "memory compression",
    "msmpeng.exe",
    "ntoskrnl.exe",
    "nusa.exe",
    "registry",
    "runtimebroker.exe",
    "rust-dock-watchdog.exe",
    "rust-dock.exe",
    "searchhost.exe",
    "searchindexer.exe",
    "secure system",
    "services.exe",
    "shellexperiencehost.exe",
    "shellhost.exe",
    "sihost.exe",
    "smss.exe",
    "spoolsv.exe",
    "startmenuexperiencehost.exe",
    "svchost.exe",
    "system",
    "taskhostw.exe",
    "textinputhost.exe",
    "wininit.exe",
    "winlogon.exe",
];

/// Programs that run something else each time. The others of the same name may do
/// something that nobody wants to lose.
const RUNNERS: [&str; 21] = [
    "cmd.exe",
    "control.exe",
    "cscript.exe",
    "dotnet.exe",
    "hh.exe",
    "java.exe",
    "javaw.exe",
    "mmc.exe",
    "mshta.exe",
    "node.exe",
    "perl.exe",
    "powershell.exe",
    "powershell_ise.exe",
    "pwsh.exe",
    "py.exe",
    "python.exe",
    "pythonw.exe",
    "pyw.exe",
    "ruby.exe",
    "rundll32.exe",
    "wscript.exe",
];

/// Windows keeps its search, the keyboard on the screen and a few apps in one package.
const SHARED_PACKAGE: &str = "microsoftwindows.client.";

/// The file name of a program, in lowercase.
fn name_of(program: &str) -> String {
    let name = program.rsplit(['\\', '/']).next();
    name.unwrap_or_default().trim().to_lowercase()
}

/// Whether nobody may end a process of this program.
pub fn is_protected(program: &str) -> bool {
    let name = name_of(program);
    // Without a name, nobody knows what it is.
    name.is_empty() || PROTECTED.contains(&&*name)
}

/// Whether each of its processes is something else.
fn is_runner(program: &str) -> bool {
    let name = name_of(program);
    RUNNERS.contains(&&*name) || name.starts_with("autohotkey")
}

/// Which processes belong together.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    /// All processes of this program. See `app_key`.
    Program(String),
    /// All processes of this package family.
    Package(String),
    /// Only this one.
    Process(u32),
}

/// What has to be done to end an app.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Plan {
    pub targets: Vec<Target>,
    /// Windows that a browser shows for a web app. They are only asked to close, because
    /// the process behind them is the whole browser.
    pub windows: Vec<WindowId>,
}

/// How a window's app would be ended. `None` if it must not be.
fn target_of(process: &Process) -> Option<Target> {
    // The frame around an app of the store is no part of that app. The package is.
    let family = process.package.as_ref().map(|family| family.to_lowercase());
    match family {
        Some(family) if family.starts_with(SHARED_PACKAGE) => {
            (!is_protected(&process.exe_path)).then_some(Target::Process(process.id))
        }
        Some(family) => Some(Target::Package(family)),
        None if is_protected(&process.exe_path) => None,
        None if is_runner(&process.exe_path) => Some(Target::Process(process.id)),
        None => Some(Target::Program(app_key(&process.exe_path, None))),
    }
}

/// How to end an app with these windows. `None` if one of them must stay, so that nobody
/// is offered something that does not happen.
pub fn plan(windows: &[ItemWindow]) -> Option<Plan> {
    let mut plan = Plan::default();
    for window in windows {
        if window.process.is_host {
            // Also Windows itself shows apps in this way, such as the Control Panel.
            if is_protected(&window.process.exe_path) {
                return None;
            }
            plan.windows.push(window.id);
            continue;
        }
        let target = target_of(&window.process)?;
        if !plan.targets.contains(&target) {
            plan.targets.push(target);
        }
    }
    (!windows.is_empty()).then_some(plan)
}

/// A process that runs right now.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Running {
    pub id: u32,
    pub parent: u32,
    pub exe_path: String,
    /// Its package family.
    pub package: Option<String>,
}

/// Whether a process goes with one of these targets. This decides alone, whatever a plan
/// says: it is asked again right before a process is ended.
pub fn is_wanted(targets: &[Target], process: &Running, dock: u32) -> bool {
    if process.id == dock || process.id <= 4 || is_protected(&process.exe_path) {
        return false;
    }
    let family = process.package.as_deref().map(str::to_lowercase);
    targets.iter().any(|target| match target {
        Target::Program(key) => app_key(&process.exe_path, None) == *key,
        // Edge has the package of a store app that has started it, and is still the
        // browser of the user.
        Target::Package(name) => family.as_deref() == Some(name) && !is_browser(&process.exe_path),
        Target::Process(id) => process.id == *id,
    })
}

/// The processes to end, in this order: the ones that have started others come first, or
/// they would start them again.
pub fn victims(targets: &[Target], running: &[Running], dock: u32) -> Vec<u32> {
    let running = running.iter();
    let wanted: Vec<&Running> = running
        .filter(|process| is_wanted(targets, process, dock))
        .collect();
    let is_child = |process: &&Running| {
        let mut others = wanted.iter();
        others.any(|other| other.id == process.parent && other.id != process.id)
    };
    let parents = wanted.iter().filter(|process| !is_child(process));
    let children = wanted.iter().filter(|process| is_child(process));
    parents.chain(children).map(|process| process.id).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const DOCK: u32 = 99;
    const EDGE: &str = "C:\\Program Files (x86)\\Microsoft\\Edge\\Application\\msedge.exe";
    const BRAVE: &str = "C:\\Program Files\\BraveSoftware\\Application\\brave.exe";
    const FRAME: &str = "C:\\Windows\\System32\\ApplicationFrameHost.exe";

    fn window(id: WindowId, exe_path: &str) -> ItemWindow {
        ItemWindow {
            id,
            title: String::new(),
            minimized: false,
            process: Process {
                id: id as u32 + 100,
                exe_path: exe_path.into(),
                package: None,
                is_host: false,
            },
        }
    }

    fn packaged(id: WindowId, exe_path: &str, family: &str) -> ItemWindow {
        let mut window = window(id, exe_path);
        window.process.package = Some(family.into());
        window
    }

    fn hosted(id: WindowId, exe_path: &str) -> ItemWindow {
        let mut window = window(id, exe_path);
        window.process.is_host = true;
        window
    }

    fn process(id: u32, exe_path: &str) -> Running {
        Running {
            id,
            exe_path: exe_path.into(),
            ..Running::default()
        }
    }

    fn of_package(id: u32, exe_path: &str, family: &str) -> Running {
        Running {
            package: Some(family.into()),
            ..process(id, exe_path)
        }
    }

    /// The absolute rule: neither shown nor done, in any spelling.
    #[test]
    fn windows_the_dock_and_file_explorer_are_never_ended() {
        for name in [
            "explorer.exe",
            "ApplicationFrameHost.exe",
            "rust-dock.exe",
            "rust-dock-watchdog.exe",
            "nusa.exe",
            "dwm.exe",
            "csrss.exe",
            "winlogon.exe",
            "svchost.exe",
            "lsass.exe",
            "smss.exe",
            "services.exe",
            "wininit.exe",
            "sihost.exe",
            "RuntimeBroker.exe",
            "System",
            "Registry",
        ] {
            for spelling in [name.to_owned(), name.to_uppercase(), name.to_lowercase()] {
                for folder in ["C:\\Windows\\", "C:\\Windows\\System32\\", "D:/Other/", ""] {
                    let path = format!("{folder}{spelling}");
                    assert_eq!(plan(&[window(1, &path)]), None, "offered for {path}");
                    assert_eq!(plan(&[hosted(1, &path)]), None, "offered for {path}");
                    // Even a wrong plan does not reach it.
                    let targets = [
                        Target::Program(app_key(&path, None)),
                        Target::Process(7),
                        Target::Package("family_x".into()),
                    ];
                    let running = [of_package(7, &path, "Family_x")];
                    assert!(victims(&targets, &running, DOCK).is_empty(), "ended {path}");
                }
            }
        }
        // One of two windows is enough to leave the app alone.
        let both = [
            window(1, "C:\\app.exe"),
            window(2, "C:\\Windows\\explorer.exe"),
        ];
        assert_eq!(plan(&both), None);
        assert_eq!(plan(&[]), None, "nothing runs");
        assert_eq!(plan(&[window(1, "")]), None, "nobody knows what it is");
    }

    #[test]
    fn the_dock_itself_stays_under_any_name() {
        let path = "C:\\Tests\\renamed.exe";
        let targets = [Target::Program(app_key(path, None))];
        let running = [process(DOCK, path), process(5, path)];
        assert_eq!(victims(&targets, &running, DOCK), [5]);
        // Neither the idle process nor the kernel.
        let kernel = [process(0, path), process(4, path)];
        assert!(victims(&targets, &kernel, DOCK).is_empty());
    }

    /// Discord and others live on in the tray without a window.
    #[test]
    fn an_app_goes_with_all_of_its_processes_and_nothing_else() {
        let app = "C:\\Local\\Discord\\app-1.0.9163\\Discord.exe";
        let plan = plan(&[window(1, app), window(2, app)]).unwrap();
        assert_eq!(
            plan.targets,
            [Target::Program("c:\\local\\discord\\discord.exe".into())],
            "once for both windows"
        );
        assert!(plan.windows.is_empty());
        let child = |id, parent, exe: &str| Running {
            parent,
            ..process(id, exe)
        };
        let running = [
            child(11, 10, app),
            child(12, 10, app),
            process(10, app),
            // Started by it, but an app of its own.
            child(13, 10, BRAVE),
            process(14, "C:\\Other\\Discord.exe"),
            process(15, "C:\\Local\\Discord\\Update.exe"),
            process(16, FRAME),
        ];
        assert_eq!(victims(&plan.targets, &running, DOCK), [10, 11, 12]);
    }

    /// The frame belongs to all apps of the store at once.
    #[test]
    fn an_app_of_the_store_goes_without_the_frame_around_it() {
        let family = "Microsoft.WindowsCalculator_8wekyb3d8bbwe";
        let app = "C:\\Program Files\\WindowsApps\\Calc\\CalculatorApp.exe";
        // While it is minimized, Windows tells nothing but the program of the frame.
        for exe in [app, FRAME] {
            let plan = plan(&[packaged(1, exe, family)]).unwrap();
            assert_eq!(plan.targets, [Target::Package(family.to_lowercase())]);
            let running = [
                of_package(20, app, family),
                process(21, FRAME),
                of_package(22, FRAME, family),
                of_package(23, "C:\\Windows\\System32\\RuntimeBroker.exe", family),
                of_package(24, "C:\\WindowsApps\\Other\\other.exe", "Other_x"),
                process(25, app),
            ];
            assert_eq!(victims(&plan.targets, &running, DOCK), [20]);
        }
    }

    /// TikTok in Edge, and a web app of Brave: never the browser of the user.
    #[test]
    fn a_web_app_closes_its_windows_and_leaves_the_browser_alone() {
        for browser in [EDGE, BRAVE, "C:\\Chrome\\chrome.exe"] {
            let mut windows = vec![hosted(1, browser), hosted(2, browser)];
            let plan = plan(&windows).unwrap();
            assert_eq!(plan.windows, [1, 2]);
            assert!(plan.targets.is_empty(), "no process at all");
            let running = [process(101, browser), process(102, browser)];
            assert!(victims(&plan.targets, &running, DOCK).is_empty());
            // Also if the browser runs with the package of the web app.
            windows[0].process.package = Some("TikTok_x".into());
            assert!(super::plan(&windows).unwrap().targets.is_empty());
        }
        let targets = [Target::Package("tiktok_x".into())];
        let running = [
            of_package(30, EDGE, "TikTok_x"),
            of_package(31, BRAVE, "TikTok_x"),
            of_package(32, "C:\\WindowsApps\\TikTok\\helper.exe", "TikTok_x"),
        ];
        assert_eq!(victims(&targets, &running, DOCK), [32]);
        // The browser itself is an app like any other, if that is what was chosen.
        let own = plan(&[window(1, BRAVE)]).unwrap();
        assert_eq!(own.targets, [Target::Program(app_key(BRAVE, None))]);
    }

    /// Another script may be running for hours.
    #[test]
    fn a_program_that_runs_scripts_goes_only_with_its_own_window() {
        for runner in [
            "C:\\Python\\python.exe",
            "C:\\Python\\PYTHONW.EXE",
            "C:\\Java\\javaw.exe",
            "C:\\Windows\\System32\\cmd.exe",
            "C:\\Tools\\AutoHotkey64.exe",
        ] {
            let plan = plan(&[window(1, runner)]).unwrap();
            assert_eq!(plan.targets, [Target::Process(101)], "{runner}");
            let running = [process(101, runner), process(102, runner)];
            assert_eq!(victims(&plan.targets, &running, DOCK), [101]);
        }
    }

    /// Windows Backup is in the same package as the search of the Start Menu.
    #[test]
    fn the_package_of_windows_is_not_ended_as_a_whole() {
        let family = "MicrosoftWindows.Client.CBS_cw5n1h2txyewy";
        let app = packaged(1, "C:\\Windows\\SystemApps\\Backup.exe", family);
        assert_eq!(plan(&[app]).unwrap().targets, [Target::Process(101)]);
        let search = packaged(1, "C:\\Windows\\SystemApps\\SearchHost.exe", family);
        assert_eq!(plan(&[search]), None);
    }
}
