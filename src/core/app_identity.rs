//! Which app a window belongs to.
//!
//! One program may show many apps: a browser has windows of its own, some for each of its
//! profiles, and those of the web apps that were installed with it. Only the
//! AppUserModelID of a window tells them apart.

use std::collections::HashMap;

use crate::dock_store::{app_key, is_aumid_key, same_key, PinnedApp};

/// Chromium adds this to its ID for users who have installed it for themselves.
const USER_SUFFIX: usize = 26;

/// Programs that show web apps besides their own windows, and what starts these.
const BROWSERS: [&str; 16] = [
    "arc.exe",
    "brave.exe",
    "browser.exe",
    "chrome.exe",
    "chrome_proxy.exe",
    "chromium.exe",
    "firefox.exe",
    "librewolf.exe",
    "msedge.exe",
    "msedge_proxy.exe",
    "opera.exe",
    "private_browsing.exe",
    "thorium.exe",
    "vivaldi.exe",
    "waterfox.exe",
    "zen.exe",
];

/// Whether a program is a browser of this PC, and no part of a package.
pub fn is_browser(program: &str) -> bool {
    let lower = program.replace('/', "\\").to_lowercase();
    let name = lower.rsplit('\\').next().unwrap_or_default();
    BROWSERS.contains(&name) && !lower.contains("\\windowsapps\\")
}

/// What a window tells the taskbar about itself. Many have only the ID.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WindowIdentity {
    /// Its AppUserModelID.
    pub aumid: String,
    /// How it is started again.
    pub command: String,
    pub name: String,
    /// The file with its picture, and which of them it is: `C:\Web\app.ico,0`.
    pub icon: String,
}

/// Only the ID of a packaged app has the form `family!app`.
pub fn is_packaged(aumid: &str) -> bool {
    aumid.contains('!')
}

/// An app that a browser has installed: `Brave._crx_abcdef.UserData.Profile6`.
pub fn is_web_app(aumid: &str) -> bool {
    aumid.to_lowercase().contains("_crx_")
}

/// The private windows of Firefox: `E7CF176E110C211B;PrivateBrowsingAUMID`.
pub fn is_private(aumid: &str) -> bool {
    aumid.to_lowercase().contains("privatebrowsing")
}

/// Whether this is the ID of an ordinary program, and not of something that a browser
/// shows or of a package.
pub fn is_ordinary(aumid: &str) -> bool {
    !(is_packaged(aumid) || is_web_app(aumid) || is_private(aumid) || is_profile(aumid))
}

/// Another profile of a browser, such as `Brave.UserData.Profile6`. These are windows of
/// the browser itself. A web page in a window of its own has the name of the page there
/// as well: `Chrome.example.org_/.UserData.Default`.
fn is_profile(aumid: &str) -> bool {
    let lower = aumid.to_lowercase();
    let Some((browser, _)) = lower.split_once(".userdata.") else {
        return false;
    };
    let suffix = browser.split_once('.').map(|(_, suffix)| suffix);
    let is_user = |suffix: &str| {
        suffix.len() == USER_SUFFIX && suffix.chars().all(|c| c.is_ascii_alphanumeric())
    };
    !is_web_app(aumid) && suffix.is_none_or(is_user)
}

/// The program and the arguments of a command line. `None` for anything but a program on
/// a drive of this PC.
pub fn split_command(command: &str) -> Option<(String, String)> {
    let command = command.trim();
    let (program, arguments) = match command.strip_prefix('"') {
        Some(quoted) => quoted.split_once('"')?,
        // Without quotes, the path may still have spaces.
        None => command.split_at(command.to_ascii_lowercase().find(".exe")? + 4),
    };
    let is_program = program.to_ascii_lowercase().ends_with(".exe");
    let has_drive =
        matches!(program.as_bytes(), [drive, b':', b'\\', ..] if drive.is_ascii_alphabetic());
    let is_whole = arguments.is_empty() || arguments.starts_with(char::is_whitespace);
    let is_known = is_program && has_drive && is_whole;
    is_known.then(|| (program.to_owned(), arguments.trim().to_owned()))
}

/// The installed apps by the AppUserModelID of their windows.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Identities {
    apps: HashMap<String, PinnedApp>,
    /// The same by the keys that some of them had in older lists.
    renamed: HashMap<String, PinnedApp>,
}

impl Identities {
    /// Of several apps with one ID, the first one keeps it.
    pub fn add(&mut self, aumid: &str, app: &PinnedApp) {
        let key = app_key("", Some(aumid));
        self.apps.entry(key).or_insert_with(|| app.clone());
    }

    /// This app has another key now.
    pub fn rename(&mut self, old: &str, app: &PinnedApp) {
        let old = old.to_lowercase();
        self.renamed.entry(old).or_insert_with(|| app.clone());
    }

    pub fn get(&self, aumid: &str) -> Option<&PinnedApp> {
        self.apps.get(&app_key("", Some(aumid)))
    }

    /// The app that had this key earlier. `None` if it still has the same.
    pub fn renamed(&self, old: &str) -> Option<&PinnedApp> {
        let app = self.renamed.get(&old.to_lowercase())?;
        (!same_key(&app.id, old)).then_some(app)
    }
}

/// The app of a window that has an ID, if that is not simply the program that runs it. A
/// name that nobody knows stays empty.
pub fn own_app(
    window: &WindowIdentity,
    program: &str,
    installed: &Identities,
) -> Option<PinnedApp> {
    let aumid = window.aumid.trim();
    if aumid.is_empty() || is_profile(aumid) {
        return None;
    }
    if let Some(app) = installed.get(aumid) {
        let is_program = same_key(&app.id, &app_key(program, None));
        return (!is_program).then(|| app.clone());
    }
    let command = split_command(&window.command);
    let is_own = is_packaged(aumid) || is_web_app(aumid) || is_private(aumid);
    if !is_own && !starts_something_else(command.as_ref(), &window.name, program) {
        return None;
    }
    let (exe_path, arguments) = command.unwrap_or_default();
    Some(PinnedApp {
        id: app_key("", Some(aumid)),
        aumid: is_packaged(aumid).then(|| aumid.to_owned()),
        exe_path,
        arguments,
        display_name: window.name.trim().to_owned(),
        launch_path: None,
        icon: Some(window.icon.trim().to_owned()).filter(|icon| !icon.is_empty()),
    })
}

/// Whether a window of this program is started again in another way than the program
/// itself, and has a name for that.
fn starts_something_else(command: Option<&(String, String)>, name: &str, program: &str) -> bool {
    let Some((other, arguments)) = command else {
        return false;
    };
    let is_other = !same_key(&app_key(other, None), &app_key(program, None));
    !name.trim().is_empty() && (is_other || arguments.contains("--app"))
}

/// Whether an app is one of a browser, by the key of its windows.
pub fn is_shown_by_browser(app: &PinnedApp) -> bool {
    is_aumid_key(&app.id) && (is_web_app(&app.id) || is_private(&app.id))
}

#[cfg(test)]
mod tests {
    use super::*;

    const BRAVE: &str = "C:\\Brave\\brave.exe";
    const EDGE: &str = "C:\\Edge\\msedge.exe";
    const TIKTOK: &str = "BytedancePte.Ltd.TikTok_6yccndn6064se!App";
    const NOTEBOOK: &str = "Brave._crx_kjfmehoiomckhdb.UserData.Profile6";
    const PRIVATE: &str = "E7CF176E110C211B;PrivateBrowsingAUMID";

    fn window(aumid: &str) -> WindowIdentity {
        WindowIdentity {
            aumid: aumid.into(),
            ..WindowIdentity::default()
        }
    }

    fn app(id: &str, name: &str) -> PinnedApp {
        PinnedApp {
            id: id.into(),
            display_name: name.into(),
            ..PinnedApp::default()
        }
    }

    /// What the Start Menu of a real PC has.
    fn installed() -> Identities {
        let mut list = Identities::default();
        let shortcut = |id: &str, name: &str, exe: &str| PinnedApp {
            exe_path: exe.into(),
            launch_path: Some(format!("C:\\Start Menu\\{name}.lnk")),
            ..app(id, name)
        };
        let packaged = PinnedApp {
            aumid: Some(TIKTOK.into()),
            ..app(&app_key("", Some(TIKTOK)), "TikTok")
        };
        list.add(TIKTOK, &packaged);
        list.add("Brave", &shortcut("c:\\brave\\brave.exe", "Brave", BRAVE));
        list.add("MSEdge", &shortcut("c:\\edge\\msedge.exe", "Edge", EDGE));
        let notebook = app_key("", Some(NOTEBOOK));
        let proxy = "C:\\Brave\\chrome_proxy.exe";
        list.add(NOTEBOOK, &shortcut(&notebook, "Gemini Notebook", proxy));
        let private = shortcut(
            "c:\\firefox\\private_browsing.exe",
            "Firefox Private Browsing",
            "C:\\Firefox\\private_browsing.exe",
        );
        list.add(PRIVATE, &private);
        let panel = "aumid:microsoft.windows.controlpanel";
        let link = "C:\\Start Menu\\Control Panel.lnk";
        list.add(
            "Microsoft.Windows.ControlPanel",
            &shortcut(panel, "Control Panel", link),
        );
        let explorer = "C:\\Windows\\explorer.exe";
        list.add(
            "Microsoft.Windows.Explorer",
            &shortcut("c:\\windows\\explorer.exe", "File Explorer", explorer),
        );
        list
    }

    /// The case of this wave: a store app that is nothing but a window of Edge.
    #[test]
    fn a_store_web_app_is_itself_and_not_the_browser_that_shows_it() {
        let own = own_app(&window(TIKTOK), EDGE, &installed()).unwrap();
        assert_eq!(own.id, "aumid:bytedancepte.ltd.tiktok_6yccndn6064se!app");
        assert_eq!(own.display_name, "TikTok");
        assert_eq!(own.aumid.as_deref(), Some(TIKTOK), "it starts through this");
        // The list of installed apps is not there yet, right after the start.
        let early = own_app(&window(TIKTOK), EDGE, &Identities::default()).unwrap();
        assert_eq!((early.id, early.aumid), (own.id, own.aumid));
        assert_eq!(early.display_name, "", "someone else has to look it up");
        assert!(!early.exe_path.contains("msedge"));
    }

    #[test]
    fn a_web_app_of_a_browser_takes_name_and_shortcut_from_the_start_menu() {
        for case in [NOTEBOOK.to_owned(), NOTEBOOK.to_uppercase()] {
            let own = own_app(&window(&case), BRAVE, &installed()).unwrap();
            assert_eq!(own.display_name, "Gemini Notebook");
            assert_eq!(
                own.launch_target(),
                "C:\\Start Menu\\Gemini Notebook.lnk",
                "it opens the web app, and not the browser"
            );
            assert!(is_shown_by_browser(&own));
        }
        let own = own_app(&window(PRIVATE), "C:\\Firefox\\firefox.exe", &installed());
        assert_eq!(own.unwrap().display_name, "Firefox Private Browsing");
    }

    #[test]
    fn a_web_app_without_a_shortcut_tells_how_it_is_started() {
        let own = own_app(
            &WindowIdentity {
                aumid: "Chrome._crx_abc.UserData.Default".into(),
                command:
                    "\"C:\\Chrome\\chrome_proxy.exe\" --profile-directory=Default --app-id=abc"
                        .into(),
                name: "Radio".into(),
                icon: "C:\\Users\\u\\Radio.ico,0".into(),
            },
            "C:\\Chrome\\chrome.exe",
            &Identities::default(),
        )
        .unwrap();
        assert_eq!(own.id, "aumid:chrome._crx_abc.userdata.default");
        assert_eq!(own.display_name, "Radio");
        assert_eq!(own.exe_path, "C:\\Chrome\\chrome_proxy.exe");
        assert_eq!(own.arguments, "--profile-directory=Default --app-id=abc");
        assert_eq!(own.icon.as_deref(), Some("C:\\Users\\u\\Radio.ico,0"));
        assert_eq!((own.aumid, own.launch_path), (None, None));
    }

    /// Two profiles are two windows of the same browser. One icon is enough for them.
    #[test]
    fn ordinary_windows_belong_to_their_program() {
        let installed = installed();
        for (aumid, program) in [
            ("", BRAVE),
            ("Brave", BRAVE),
            ("BRAVE", "c:\\brave\\BRAVE.exe"),
            ("Brave.UserData.Profile6", BRAVE),
            (
                "Chrome.KXLQ3VZB5ZTYU6WNP2MR7DGF4A.UserData.Profile 1",
                BRAVE,
            ),
            ("MSEdge", EDGE),
            ("Microsoft.Windows.Explorer", "C:\\Windows\\explorer.exe"),
            // Nobody knows what this one stands for.
            ("Some.Company.Tool", "C:\\Tools\\tool.exe"),
        ] {
            assert_eq!(
                own_app(&window(aumid), program, &installed),
                None,
                "{aumid}"
            );
        }
        // The same with everything that a browser says about its profiles.
        let profile = WindowIdentity {
            aumid: "Brave.UserData.Profile6".into(),
            command: format!("\"{BRAVE}\" --profile-directory=\"Profile 6\""),
            name: "Brave".into(),
            icon: format!("{BRAVE},0"),
        };
        assert_eq!(own_app(&profile, BRAVE, &installed), None);
        let plain = WindowIdentity {
            aumid: "Chromium".into(),
            command: "\"D:\\Portable\\chrome.exe\"".into(),
            name: "Chromium".into(),
            ..WindowIdentity::default()
        };
        assert_eq!(
            own_app(&plain, "D:\\Portable\\chrome.exe", &installed),
            None
        );
    }

    /// Windows has a few of these itself.
    #[test]
    fn a_part_of_another_program_with_its_own_entry_stands_for_itself() {
        let own = own_app(
            &window("Microsoft.Windows.ControlPanel"),
            "C:\\Windows\\explorer.exe",
            &installed(),
        );
        assert_eq!(own.unwrap().display_name, "Control Panel");
        let page = WindowIdentity {
            aumid: "Chrome.example.org_/.UserData.Default".into(),
            command: "C:\\Chrome\\chrome.exe --app=https://example.org/".into(),
            name: "Example".into(),
            ..WindowIdentity::default()
        };
        let own = own_app(&page, "C:\\Chrome\\chrome.exe", &installed()).unwrap();
        assert_eq!(own.display_name, "Example");
        assert_eq!(own.arguments, "--app=https://example.org/");
    }

    #[test]
    fn a_command_is_a_program_on_a_drive_and_its_arguments() {
        let split = |command: &str| split_command(command);
        let both = |a: &str, b: &str| Some((a.to_owned(), b.to_owned()));
        assert_eq!(
            split("\"C:\\A b\\c.exe\" --x \"y z\""),
            both("C:\\A b\\c.exe", "--x \"y z\"")
        );
        assert_eq!(split("C:\\A b\\c.EXE --x"), both("C:\\A b\\c.EXE", "--x"));
        assert_eq!(split(" C:\\c.exe "), both("C:\\c.exe", ""));
        for other in [
            "",
            "\"",
            "\"C:\\c.exe",
            "c.exe --x",
            "\\\\server\\share\\c.exe",
            "https://example.org/c.exe",
            "C:\\c.exefile --x",
            "C:\\script.cmd",
            "\"C:\\c.exe\"--x",
        ] {
            assert_eq!(split(other), None, "{other}");
        }
    }

    #[test]
    fn browsers_are_known_by_their_program() {
        for browser in [EDGE, "C:/Google/Chrome.EXE", "D:\\Portable\\firefox.exe"] {
            assert!(is_browser(browser), "{browser}");
        }
        for other in [
            "",
            "C:\\Tools\\code.exe",
            "C:\\msedge.exe\\tool.exe",
            // Shows the page of one app only, which has started it.
            "C:\\EdgeWebView\\msedgewebview2.exe",
            // A browser from the store is an app like any other.
            "C:\\Program Files\\WindowsApps\\Mozilla.Firefox_1.0_x64__n80\\firefox.exe",
        ] {
            assert!(!is_browser(other), "{other}");
        }
    }

    #[test]
    fn the_first_app_keeps_an_id_and_old_keys_lead_to_the_new_ones() {
        let mut list = Identities::default();
        list.add("Chrome", &app("c:\\chrome.exe", "Google Chrome"));
        list.add("chrome", &app("other", "Another one"));
        assert_eq!(list.get("CHROME").unwrap().display_name, "Google Chrome");
        assert_eq!(list.get("Chrome.UserData.Default"), None);
        let chrome = app("c:\\chrome.exe", "Google Chrome");
        list.rename("aumid:Chrome", &chrome);
        list.rename("c:\\chrome.exe", &chrome);
        assert_eq!(list.renamed("AUMID:chrome"), Some(&chrome));
        assert_eq!(
            list.renamed("C:\\chrome.exe"),
            None,
            "it still has this one"
        );
        assert_eq!(list.renamed("c:\\other.exe"), None);
    }
}
