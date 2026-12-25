//! What can be done with an app, or with anything else that the launcher has found. The menus
//! of the dock and of the launcher offer it in the same words, and so does the card beside
//! the results.

use std::borrow::Cow;

use crate::core::dock_state::DockItem;
use crate::core::launcher_state::Item;
use crate::core::system_catalog::{Action, SystemEntry};
use crate::dock_store::PinnedApp;

/// The page of the Windows settings that lists all apps.
pub const APP_SETTINGS: &str = "ms-settings:appsfeatures";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AppAction {
    Open,
    /// Another window of an app that runs already.
    NewWindow,
    /// Something of Windows that does not open: a way to end the session, or the eyedropper.
    Run(&'static SystemEntry),
    /// Looks for the typed text.
    SearchWeb,
    Pin,
    Unpin,
    RunAsAdmin,
    /// Shows its file in File Explorer.
    ShowInFolder,
    /// The settings that Windows has for the apps of its store.
    AppSettings,
    CopyPath,
    /// Of a calculation.
    CopyResult,
    /// This many windows. They may still ask whether something should be saved.
    CloseWindows(usize),
    /// Everything that belongs to the app, without asking it. See `core::end_task`.
    EndTask,
}

impl AppAction {
    pub fn label(self) -> Cow<'static, str> {
        let label = match self {
            Self::CloseWindows(count) if count > 1 => {
                return format!("Close {count} windows").into();
            }
            Self::CloseWindows(_) => "Close window",
            Self::Open => "Open",
            Self::NewWindow => "New window",
            Self::Run(entry) => entry.name,
            Self::SearchWeb => "Search the web",
            Self::Pin => "Pin to dock",
            Self::Unpin => "Unpin from dock",
            Self::RunAsAdmin => "Run as administrator",
            Self::ShowInFolder => "Open file location",
            Self::AppSettings => "App settings",
            Self::CopyPath => "Copy path",
            Self::CopyResult => "Copy result",
            Self::EndTask => "End task",
        };
        label.into()
    }

    /// Whether a slip of the pointer would cost work that is not saved.
    pub fn needs_confirmation(self) -> bool {
        match self {
            Self::Run(entry) => entry.action.needs_confirmation(),
            _ => self == Self::EndTask,
        }
    }

    /// Whether it is what a click or Enter does.
    pub fn is_main(self) -> bool {
        let is_open = matches!(self, Self::Open | Self::NewWindow | Self::Run(_));
        is_open || matches!(self, Self::SearchWeb | Self::CopyResult)
    }

    /// Whether it ends something. These stand apart from the others.
    pub fn is_ending(self) -> bool {
        matches!(self, Self::CloseWindows(_) | Self::EndTask)
    }
}

/// What works with every app, whether it runs or not.
fn of_app(app: &PinnedApp, is_pinned: bool) -> impl Iterator<Item = AppAction> {
    let pin = if is_pinned {
        AppAction::Unpin
    } else {
        AppAction::Pin
    };
    [
        // A pin that opens nothing would be of no use, but it can always go.
        (is_pinned || app.can_start()).then_some(pin),
        app.can_elevate().then_some(AppAction::RunAsAdmin),
        app.location().map(|_| AppAction::ShowInFolder),
    ]
    .into_iter()
    .flatten()
}

/// The menu of an app on the dock. Whether it may be ended is the decision of
/// `core::end_task`, and of Windows.
pub fn on_dock(item: &DockItem, may_end: bool) -> Vec<AppAction> {
    let windows = item.windows.len();
    let first = match windows {
        0 => AppAction::Open,
        _ => AppAction::NewWindow,
    };
    let first = item.app.can_start().then_some(first);
    let mut actions: Vec<_> = first.into_iter().collect();
    actions.extend(of_app(&item.app, item.pinned));
    if windows > 0 {
        actions.push(AppAction::CloseWindows(windows));
        actions.extend(may_end.then_some(AppAction::EndTask));
    }
    actions
}

/// What the launcher offers for something that it has found. The main thing comes first.
pub fn on_found(item: &Item, is_pinned: bool) -> Vec<AppAction> {
    match item {
        Item::App(app) => {
            let settings = app.package_id().map(|_| AppAction::AppSettings);
            let open = std::iter::once(AppAction::Open);
            open.chain(of_app(app, is_pinned)).chain(settings).collect()
        }
        Item::System(entry) => match entry.action {
            Action::Page(_) => vec![AppAction::Open],
            Action::Tool(..) => {
                let as_admin = entry.action.elevated().map(|_| AppAction::RunAsAdmin);
                std::iter::once(AppAction::Open).chain(as_admin).collect()
            }
            _ => vec![AppAction::Run(entry)],
        },
        Item::File(_) => vec![
            AppAction::Open,
            AppAction::ShowInFolder,
            AppAction::CopyPath,
        ],
        Item::Sum(_) => vec![AppAction::CopyResult],
        Item::Web(_) => vec![AppAction::SearchWeb],
    }
}

#[cfg(test)]
mod tests {
    use super::AppAction::*;
    use super::*;
    use crate::config::VisibilityMode;
    use crate::core::dock_state::{DockState, RunningWindow};
    use crate::core::launcher_state::{Folder, LocalFile};
    use crate::core::system_catalog::CATALOG;
    use crate::dock_store::app_key;

    fn desktop() -> PinnedApp {
        let exe_path = "C:\\Tools\\tool.exe".to_owned();
        PinnedApp {
            id: app_key(&exe_path, None),
            exe_path,
            display_name: "Tool".into(),
            ..PinnedApp::default()
        }
    }

    fn packaged() -> PinnedApp {
        let aumid = "Family_x!App";
        PinnedApp {
            id: app_key("", Some(aumid)),
            aumid: Some(aumid.into()),
            display_name: "Store app".into(),
            ..PinnedApp::default()
        }
    }

    fn web_app() -> PinnedApp {
        PinnedApp {
            id: "aumid:brave._crx_abc".into(),
            exe_path: "C:\\Brave\\chrome_proxy.exe".into(),
            launch_path: Some("C:\\Start Menu\\Web app.lnk".into()),
            display_name: "Web app".into(),
            ..PinnedApp::default()
        }
    }

    fn item(app: &PinnedApp, is_pinned: bool, windows: usize) -> DockItem {
        let mut state = DockState::new(VisibilityMode::AlwaysVisible);
        let pins = if is_pinned { vec![app.clone()] } else { vec![] };
        let running = (0..windows).map(|index| RunningWindow {
            id: index as isize + 1,
            app: app.clone(),
            ..RunningWindow::default()
        });
        state.reconcile(&pins, &running.collect::<Vec<_>>(), None);
        state.items()[0].clone()
    }

    #[test]
    fn an_app_on_the_dock_offers_what_it_can_do() {
        let tool = desktop();
        assert_eq!(
            on_dock(&item(&tool, true, 0), false),
            [Open, Unpin, RunAsAdmin, ShowInFolder]
        );
        assert_eq!(
            on_dock(&item(&tool, false, 1), true),
            [
                NewWindow,
                Pin,
                RunAsAdmin,
                ShowInFolder,
                CloseWindows(1),
                EndTask
            ]
        );
        let labels = |actions: &[AppAction]| {
            let labels = actions.iter().map(|action| action.label().into_owned());
            labels.collect::<Vec<_>>()
        };
        assert_eq!(
            labels(&on_dock(&item(&tool, true, 3), true)),
            [
                "New window",
                "Unpin from dock",
                "Run as administrator",
                "Open file location",
                "Close 3 windows",
                "End task",
            ]
        );
        assert_eq!(CloseWindows(1).label(), "Close window");
    }

    /// Windows cannot give more rights to an app of its store, and hides its files.
    #[test]
    fn apps_of_the_store_and_web_apps_have_no_administrator() {
        let actions = on_dock(&item(&packaged(), true, 1), true);
        assert_eq!(actions, [NewWindow, Unpin, CloseWindows(1), EndTask]);
        let actions = on_dock(&item(&web_app(), true, 1), true);
        assert_eq!(
            actions,
            [NewWindow, Unpin, ShowInFolder, CloseWindows(1), EndTask],
            "its file is the shortcut"
        );
    }

    #[test]
    fn what_must_not_be_ended_offers_only_to_close_its_windows() {
        let explorer = PinnedApp {
            id: "c:\\windows\\explorer.exe".into(),
            exe_path: "C:\\Windows\\explorer.exe".into(),
            display_name: "File Explorer".into(),
            ..PinnedApp::default()
        };
        let actions = on_dock(&item(&explorer, true, 2), false);
        assert_eq!(actions, [NewWindow, Unpin, ShowInFolder, CloseWindows(2)]);
        // Nothing runs, so there is nothing to end either.
        assert!(!on_dock(&item(&desktop(), true, 0), true).contains(&EndTask));
    }

    #[test]
    fn a_window_that_nobody_knows_cannot_be_pinned_or_opened_again() {
        let unknown = PinnedApp {
            id: "aumid:private".into(),
            display_name: "Private".into(),
            ..PinnedApp::default()
        };
        let actions = on_dock(&item(&unknown, false, 1), true);
        assert_eq!(actions, [CloseWindows(1), EndTask]);
    }

    fn entry(name: &str) -> &'static SystemEntry {
        CATALOG.iter().find(|entry| entry.name == name).unwrap()
    }

    #[test]
    fn the_launcher_offers_what_fits_to_what_it_has_found() {
        let app = |app: &PinnedApp, is_pinned| on_found(&Item::App(app), is_pinned);
        assert_eq!(
            app(&desktop(), false),
            [Open, Pin, RunAsAdmin, ShowInFolder]
        );
        assert_eq!(app(&packaged(), true), [Open, Unpin, AppSettings]);
        assert_eq!(app(&web_app(), false), [Open, Pin, ShowInFolder]);
        let system = |name| on_found(&Item::System(entry(name)), false);
        assert_eq!(system("Bluetooth"), [Open]);
        assert_eq!(system("Device Manager"), [Open, RunAsAdmin]);
        assert_eq!(system("Registry Editor"), [Open, RunAsAdmin]);
        for name in [
            "File Explorer",
            "Run",
            "Recycle Bin",
            "Programs and Features",
        ] {
            assert_eq!(system(name), [Open], "{name} never has more rights");
        }
        assert_eq!(on_found(&Item::Sum("42"), false), [CopyResult]);
        assert_eq!(on_found(&Item::Web("cats"), false), [SearchWeb]);
        let folder = Folder {
            path: "C:\\Me".into(),
            name: "Me".into(),
        };
        let file = LocalFile::new(folder.into(), "notes.txt".into(), false);
        assert_eq!(
            on_found(&Item::File(&file), false),
            [Open, ShowInFolder, CopyPath]
        );
    }

    #[test]
    fn the_first_offer_is_what_enter_does() {
        for entry in CATALOG {
            let actions = on_found(&Item::System(entry), false);
            assert!(actions[0].is_main(), "{}", entry.name);
            assert!(!actions[1..].iter().any(|action| action.is_main()));
            // The session is never ended by a single click, here as everywhere.
            let needs_two = matches!(entry.action, Action::Restart | Action::ShutDown);
            assert_eq!(actions[0].needs_confirmation(), needs_two, "{}", entry.name);
        }
        assert_eq!(Run(entry("Restart")).label(), "Restart");
        assert_eq!(Run(entry("Pick color")).label(), "Pick color");
    }

    #[test]
    fn only_ending_a_task_needs_two_clicks() {
        let all = [
            Open,
            NewWindow,
            Pin,
            Unpin,
            RunAsAdmin,
            ShowInFolder,
            AppSettings,
            CopyPath,
            CopyResult,
            CloseWindows(1),
            EndTask,
        ];
        for action in all {
            assert_eq!(action.needs_confirmation(), action == EndTask);
            assert!(!action.label().is_empty());
            let ends = matches!(action, CloseWindows(_) | EndTask);
            assert_eq!(action.is_ending(), ends);
        }
    }
}
