//! Machine-written pinned apps in `%APPDATA%\rust-dock\dock.json`.

use std::cell::Cell;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::config::write_atomic;
use crate::core::app_identity::{is_web_app, Identities};

/// An app that can be started: one that is pinned, installed or running.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PinnedApp {
    /// Identifies the pin and groups it with running windows. See `app_key`.
    pub id: String,
    /// The program whose windows belong to this pin.
    pub exe_path: String,
    #[serde(default)]
    pub aumid: Option<String>,
    pub display_name: String,
    /// The shortcut to open instead of `exe_path`. It carries arguments, a
    /// working directory and an icon that the program alone does not have.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub launch_path: Option<String>,
    /// What `exe_path` gets. Only a web app without a shortcut has some.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub arguments: String,
    /// Where its picture is, if none of the above has it: `C:\Web\app.ico,0`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
}

impl PinnedApp {
    /// What a click on the pin opens.
    pub fn launch_target(&self) -> &str {
        self.launch_path.as_deref().unwrap_or(&self.exe_path)
    }

    /// The ID that starts it, if it is a packaged app.
    pub fn package_id(&self) -> Option<&str> {
        self.aumid.as_deref().filter(|id| !id.is_empty())
    }

    /// Whether it is an app, and not a shortcut to a document or a web page. A web app of
    /// a browser opens no files either.
    pub fn is_program(&self) -> bool {
        self.package_id().is_some() || (self.has_program() && !is_web_app(&self.id))
    }

    fn has_program(&self) -> bool {
        let extension = Path::new(&self.exe_path).extension();
        extension.is_some_and(|kind| kind.eq_ignore_ascii_case("exe"))
    }

    /// Nothing is known about some windows but that they are no part of their program.
    pub fn can_start(&self) -> bool {
        self.package_id().is_some() || !self.launch_target().is_empty()
    }

    /// Whether Windows can start it as an administrator. It does not do that for packaged
    /// apps, it would not help a web app, and File Explorer never gets more rights.
    pub fn can_elevate(&self) -> bool {
        let program = self.exe_path.rsplit(['\\', '/']).next();
        let is_explorer = program.is_some_and(|name| name.eq_ignore_ascii_case("explorer.exe"));
        self.package_id().is_none() && self.is_program() && !is_explorer
    }

    /// The file that Explorer shows for it: the program, or the shortcut if that is
    /// something else, such as a web app. Packaged apps have none that a user may see.
    pub fn location(&self) -> Option<&str> {
        let own = self.is_program().then_some(self.exe_path.as_str());
        let file = own.or(self.launch_path.as_deref())?;
        let is_whole = Path::new(file).is_absolute();
        (is_whole && self.package_id().is_none()).then_some(file)
    }
}

const AUMID_PREFIX: &str = "aumid:";

/// The key that groups windows and pinned apps: the AUMID of packaged apps,
/// whose install path changes with every update, or else the executable path.
pub fn app_key(exe_path: &str, aumid: Option<&str>) -> String {
    match aumid.filter(|id| !id.is_empty()) {
        Some(aumid) => format!("{AUMID_PREFIX}{}", aumid.to_lowercase()),
        None => {
            let path = exe_path.replace('/', "\\");
            let path = path.strip_prefix("\\\\?\\").unwrap_or(&path).to_lowercase();
            without_version_folder(&path).unwrap_or(path)
        }
    }
}

/// Whether a key stands for an AppUserModelID rather than a path.
pub fn is_aumid_key(key: &str) -> bool {
    key.starts_with(AUMID_PREFIX)
}

/// Windows paths and AUMIDs are case-insensitive.
pub fn same_key(a: &str, b: &str) -> bool {
    a.eq_ignore_ascii_case(b) || a.to_lowercase() == b.to_lowercase()
}

/// Some apps run from a folder that has a new name after every update, and their
/// shortcut starts another program beside it.
fn without_version_folder(path: &str) -> Option<String> {
    let (folder, file) = path.rsplit_once('\\')?;
    let (root, version) = folder.rsplit_once('\\')?;
    is_version(version).then(|| format!("{root}\\{file}"))
}

/// `app-1.0.9163` of Discord and others that Squirrel has installed, `6.8.1.2758` of
/// CapCut, or `version-02c37bc51a384b8f` of Roblox.
fn is_version(folder: &str) -> bool {
    let is_number = |part: &str| !part.is_empty() && part.chars().all(|c| c.is_ascii_digit());
    let is_hash = |rest: &str| rest.len() > 7 && rest.chars().all(|c| c.is_ascii_hexdigit());
    let squirrel = folder.strip_prefix("app-");
    squirrel.is_some_and(|rest| rest.starts_with(|c: char| c.is_ascii_digit()))
        || folder.strip_prefix("version-").is_some_and(is_hash)
        || (folder.split('.').count() > 2 && folder.split('.').all(is_number))
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct DockFile {
    #[serde(default)]
    pinned: Vec<PinnedApp>,
}

#[derive(Debug)]
pub struct DockStore {
    path: PathBuf,
    pinned: Vec<PinnedApp>,
    /// The file on disk could not be parsed and must be backed up before saving.
    corrupt: Cell<bool>,
}

impl DockStore {
    /// Loads the pinned apps. `first_run` is used when no readable file exists.
    pub fn load(path: PathBuf, first_run: Vec<PinnedApp>) -> Self {
        let mut corrupt = false;
        let pinned = match fs::read(&path) {
            Ok(bytes) => serde_json::from_slice::<DockFile>(&bytes)
                .map(|file| file.pinned)
                .unwrap_or_else(|error| {
                    tracing::warn!(%error, "dock.json is invalid, using default pins");
                    corrupt = true;
                    first_run
                }),
            Err(_) => first_run,
        };
        let mut store = Self {
            path,
            pinned: Vec::with_capacity(pinned.len()),
            corrupt: Cell::new(corrupt),
        };
        for mut app in pinned {
            // The key of an older version of the dock, or of the app.
            if let Some(id) = without_version_folder(&app.id.to_lowercase()) {
                app.id = id;
            }
            store.pin(app);
        }
        store
    }

    /// Takes over the keys that the installed apps have now, so that nothing is listed
    /// twice. Returns whether there were others.
    pub fn adopt(&mut self, installed: &Identities) -> bool {
        let mut is_new = false;
        for index in 0..self.pinned.len() {
            let Some(app) = installed.renamed(&self.pinned[index].id) else {
                continue;
            };
            if self.is_pinned(&app.id) {
                continue; // Both stay, because the user has pinned both.
            }
            let pin = &mut self.pinned[index];
            pin.id.clone_from(&app.id);
            if !pin.has_program() {
                // The shortcut of File Explorer does not say what it starts.
                pin.exe_path.clone_from(&app.exe_path);
            }
            is_new = true;
        }
        is_new
    }

    pub fn pinned(&self) -> &[PinnedApp] {
        &self.pinned
    }

    fn position(&self, id: &str) -> Option<usize> {
        let id = id.to_lowercase();
        self.pinned.iter().position(|p| p.id.to_lowercase() == id)
    }

    pub fn is_pinned(&self, id: &str) -> bool {
        self.position(id).is_some()
    }

    /// Appends `app`. Returns `false` when it is already pinned.
    pub fn pin(&mut self, app: PinnedApp) -> bool {
        if self.is_pinned(&app.id) {
            return false;
        }
        self.pinned.push(app);
        true
    }

    pub fn unpin(&mut self, id: &str) -> bool {
        self.position(id)
            .map(|index| self.pinned.remove(index))
            .is_some()
    }

    /// Moves the app at `from` so that it ends up at index `to`.
    pub fn reorder(&mut self, from: usize, to: usize) -> bool {
        let len = self.pinned.len();
        if from == to || from >= len || to >= len {
            return false;
        }
        let app = self.pinned.remove(from);
        self.pinned.insert(to, app);
        true
    }

    pub fn save(&self) -> io::Result<()> {
        if self.corrupt.get() {
            let mut backup = self.path.as_os_str().to_owned();
            backup.push(".corrupt");
            fs::copy(&self.path, backup)?;
            self.corrupt.set(false);
        }
        let file = DockFile {
            pinned: self.pinned.clone(),
        };
        write_atomic(&self.path, &serde_json::to_vec_pretty(&file)?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app(id: &str) -> PinnedApp {
        PinnedApp {
            id: id.to_owned(),
            exe_path: format!("C:\\Apps\\{id}.exe"),
            display_name: id.to_owned(),
            ..PinnedApp::default()
        }
    }

    fn ids(store: &DockStore) -> Vec<&str> {
        store.pinned().iter().map(|p| p.id.as_str()).collect()
    }

    #[test]
    fn keys_ignore_case_separators_and_long_path_prefixes() {
        let key = app_key("C:\\Program Files\\App\\App.exe", None);
        assert_eq!(key, app_key("c:/program files/app/APP.EXE", None));
        assert_eq!(key, app_key("\\\\?\\C:\\Program Files\\App\\App.exe", None));
        assert_ne!(key, app_key("C:\\Other\\App.exe", None));
    }

    #[test]
    fn packaged_apps_are_keyed_by_aumid_across_updates() {
        let old = app_key("C:\\WindowsApps\\Term_1.0\\wt.exe", Some("Term_8wek!App"));
        let new = app_key("C:\\WindowsApps\\Term_2.0\\wt.exe", Some("term_8WEK!app"));
        assert_eq!(old, new);
        assert_eq!(app_key("C:\\a.exe", Some("")), app_key("C:\\a.exe", None));
    }

    #[test]
    fn versioned_install_folders_do_not_split_an_app() {
        let key = app_key(
            "C:\\Users\\u\\AppData\\Local\\Discord\\app-1.0.9163\\Discord.exe",
            None,
        );
        assert_eq!(key, "c:\\users\\u\\appdata\\local\\discord\\discord.exe");
        assert_eq!(
            key,
            app_key("C:\\Users\\u\\AppData\\Local\\Discord\\Discord.exe", None)
        );
        // The shortcut of CapCut starts a program above the folder of its version.
        let shortcut = app_key("C:\\CapCut\\Apps\\CapCut.exe", None);
        let window = app_key("C:\\CapCut\\Apps\\6.8.1.2758\\CapCut.exe", None);
        assert_eq!(shortcut, window);
        let roblox = "C:\\Roblox\\Versions\\version-02c37bc51a384b8f\\Player.exe";
        assert_eq!(app_key(roblox, None), "c:\\roblox\\versions\\player.exe");
        for other in [
            "c:\\x\\app-data\\a.exe",
            "c:\\app-1.0\\sub\\a.exe",
            "c:\\windowspowershell\\v1.0\\powershell.exe",
            "c:\\tools\\1.0\\a.exe",
            "c:\\tools\\1.2.x\\a.exe",
            "c:\\tools\\version-new\\a.exe",
            "a.exe",
            "",
        ] {
            assert_eq!(app_key(other, None), other);
        }
    }

    /// A pin from before an update still stands for the same app.
    #[test]
    fn stored_keys_forget_the_version_as_well() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("dock.json");
        let old = PinnedApp {
            id: "c:\\capcut\\apps\\6.8.1.2758\\capcut.exe".into(),
            ..app("CapCut")
        };
        let file = serde_json::json!({ "pinned": [old, app("Code")] });
        fs::write(&path, file.to_string()).unwrap();
        let store = DockStore::load(path, vec![]);
        assert_eq!(ids(&store), ["c:\\capcut\\apps\\capcut.exe", "Code"]);
    }

    /// The index of installed apps knows an app under the path of its program now, and
    /// not under the ID of its shortcut any more.
    #[test]
    fn pins_take_over_the_keys_of_the_installed_apps() {
        let mut installed = Identities::default();
        installed.rename("aumid:brave", &app("c:\\brave.exe"));
        installed.rename("aumid:chrome", &app("c:\\chrome.exe"));
        installed.rename("aumid:explorer", &app("c:\\explorer.exe"));
        let explorer = PinnedApp {
            exe_path: "C:\\links\\File Explorer.lnk".into(),
            ..app("aumid:explorer")
        };
        let twice = [app("aumid:chrome"), app("c:\\chrome.exe")];
        let pins = [vec![app("aumid:Brave"), explorer], twice.to_vec()].concat();
        let mut store = DockStore::load(PathBuf::from("unused"), pins);
        assert!(store.adopt(&installed));
        let expected = [
            "c:\\brave.exe",
            "c:\\explorer.exe",
            "aumid:chrome",
            "c:\\chrome.exe",
        ];
        assert_eq!(ids(&store), expected, "nothing that is pinned gets lost");
        assert!(store.pinned()[1].is_program(), "it opens files again");
        assert_eq!(store.pinned()[0].display_name, "aumid:Brave", "as it was");
        assert!(!store.adopt(&installed), "that was all");
    }

    #[test]
    fn an_app_knows_what_can_be_done_with_it() {
        let shortcut = |id: &str, exe: &str| PinnedApp {
            exe_path: exe.into(),
            launch_path: Some("C:\\links\\it.lnk".into()),
            ..app(id)
        };
        let packaged = PinnedApp {
            exe_path: String::new(),
            aumid: Some("Family!App".into()),
            ..app("aumid:family!app")
        };
        let web = shortcut(
            "aumid:brave._crx_a.userdata.default",
            "C:\\chrome_proxy.exe",
        );
        let explorer = shortcut("c:\\windows\\explorer.exe", "C:\\Windows\\Explorer.EXE");
        let document = shortcut("c:\\links\\it.lnk", "C:\\links\\it.lnk");
        let unknown = PinnedApp {
            exe_path: String::new(),
            ..app("aumid:x._crx_y")
        };
        // Whether it opens files, can be elevated and started, and where it is.
        let program = Some("C:\\Apps\\code.exe");
        let link = Some("C:\\links\\it.lnk");
        for (app, facts, location) in [
            (app("code"), (true, true, true), program),
            (
                shortcut("code", "C:\\Apps\\code.exe"),
                (true, true, true),
                program,
            ),
            (packaged, (true, false, true), None),
            (web, (false, false, true), link),
            (
                explorer,
                (true, false, true),
                Some("C:\\Windows\\Explorer.EXE"),
            ),
            (document, (false, false, true), link),
            (unknown, (false, false, false), None),
        ] {
            let known = (app.is_program(), app.can_elevate(), app.can_start());
            assert_eq!((known, app.location()), (facts, location), "{app:?}");
        }
    }

    #[test]
    fn a_web_app_without_a_shortcut_keeps_its_arguments_and_its_picture() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("dock.json");
        let web = PinnedApp {
            arguments: "--app-id=abc".into(),
            icon: Some("C:\\Web\\abc.ico,0".into()),
            ..app("aumid:chrome._crx_abc")
        };
        let mut store = DockStore::load(path.clone(), vec![web.clone(), app("plain")]);
        store.save().unwrap();
        assert_eq!(DockStore::load(path.clone(), vec![]).pinned()[0], web);
        // Nobody else gets new lines in the file.
        let text = fs::read_to_string(&path).unwrap();
        assert_eq!(text.matches("arguments").count(), 1);
        assert_eq!(text.matches("icon").count(), 1);
        store.unpin("plain");
    }

    #[test]
    fn files_from_older_versions_load_without_a_launch_path() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("dock.json");
        let old = r#"{"pinned":[{"id":"c:\\a.exe","exe_path":"C:\\a.exe","aumid":null,"display_name":"A"}]}"#;
        fs::write(&path, old).unwrap();
        let mut store = DockStore::load(path.clone(), vec![]);
        assert_eq!(store.pinned()[0].launch_path, None);
        assert_eq!(store.pinned()[0].launch_target(), "C:\\a.exe");
        store.save().unwrap();
        assert!(!fs::read_to_string(&path).unwrap().contains("launch_path"));

        let link = PinnedApp {
            launch_path: Some("C:\\links\\B.lnk".into()),
            ..app("b")
        };
        store.pin(link.clone());
        store.save().unwrap();
        let loaded = DockStore::load(path, vec![]);
        assert_eq!(loaded.pinned()[1], link);
        assert_eq!(loaded.pinned()[1].launch_target(), "C:\\links\\B.lnk");
    }

    #[test]
    fn missing_file_uses_first_run_pins_without_writing() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("dock.json");
        let store = DockStore::load(path.clone(), vec![app("explorer")]);
        assert_eq!(ids(&store), ["explorer"]);
        assert!(!path.exists());
    }

    #[test]
    fn save_and_load_round_trip_leaves_no_temp_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("nested").join("dock.json");
        let mut store = DockStore::load(path.clone(), vec![]);
        assert!(store.pin(app("a")));
        assert!(store.pin(PinnedApp {
            aumid: Some("Pkg!App".into()),
            ..app("b")
        }));
        store.save().unwrap();
        store.save().unwrap();

        let loaded = DockStore::load(path.clone(), vec![app("ignored")]);
        assert_eq!(loaded.pinned(), store.pinned());
        let names: Vec<_> = fs::read_dir(path.parent().unwrap())
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(names, ["dock.json"]);
    }

    #[test]
    fn an_emptied_dock_stays_empty_on_the_next_run() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("dock.json");
        let mut store = DockStore::load(path.clone(), vec![app("explorer")]);
        assert!(store.unpin("explorer"));
        store.save().unwrap();
        let loaded = DockStore::load(path, vec![app("explorer")]);
        assert!(loaded.pinned().is_empty());
    }

    #[test]
    fn corrupted_json_falls_back_and_keeps_a_backup() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("dock.json");
        fs::write(&path, "{ not json").unwrap();
        let mut store = DockStore::load(path.clone(), vec![app("explorer")]);
        assert_eq!(ids(&store), ["explorer"]);
        assert_eq!(fs::read_to_string(&path).unwrap(), "{ not json");

        store.pin(app("new"));
        store.save().unwrap();
        let backup = dir.path().join("dock.json.corrupt");
        assert_eq!(fs::read_to_string(backup).unwrap(), "{ not json");
        assert_eq!(ids(&DockStore::load(path, vec![])), ["explorer", "new"]);
    }

    #[test]
    fn pins_are_deduplicated_case_insensitively() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("dock.json");
        let mut store = DockStore::load(path.clone(), vec![]);
        assert!(store.pin(app("C:\\Apps\\Code.exe")));
        assert!(!store.pin(app("c:\\apps\\CODE.EXE")));
        assert!(store.is_pinned("C:\\APPS\\code.exe"));
        assert_eq!(store.pinned().len(), 1);

        let twice = serde_json::json!({ "pinned": [app("X"), app("x"), app("y")] });
        fs::write(&path, twice.to_string()).unwrap();
        assert_eq!(ids(&DockStore::load(path, vec![])), ["X", "y"]);
    }

    #[test]
    fn unpin_is_case_insensitive_and_reports_misses() {
        let mut store = DockStore::load(PathBuf::from("unused"), vec![app("Code")]);
        assert!(!store.unpin("other"));
        assert!(store.unpin("CODE"));
        assert!(store.pinned().is_empty());
    }

    #[test]
    fn reorder_moves_within_bounds_only() {
        let mut store =
            DockStore::load(PathBuf::from("unused"), vec![app("a"), app("b"), app("c")]);
        assert!(store.reorder(0, 2));
        assert_eq!(ids(&store), ["b", "c", "a"]);
        assert!(store.reorder(2, 0));
        assert_eq!(ids(&store), ["a", "b", "c"]);
        assert!(!store.reorder(1, 1));
        assert!(!store.reorder(3, 0));
        assert!(!store.reorder(0, 3));
        assert_eq!(ids(&store), ["a", "b", "c"]);
    }
}
