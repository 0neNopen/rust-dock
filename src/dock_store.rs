//! Machine-written pinned apps in `%APPDATA%\rust-dock\dock.json`.

use std::cell::Cell;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::config::write_atomic;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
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
}

impl PinnedApp {
    /// What a click on the pin opens.
    pub fn launch_target(&self) -> &str {
        self.launch_path.as_deref().unwrap_or(&self.exe_path)
    }

    /// Whether it is an app, and not a shortcut to a document or a web page.
    pub fn is_program(&self) -> bool {
        let is_packaged = self.aumid.as_deref().is_some_and(|id| !id.is_empty());
        let extension = Path::new(&self.exe_path).extension();
        is_packaged || extension.is_some_and(|kind| kind.eq_ignore_ascii_case("exe"))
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

/// Apps installed by Squirrel, such as Discord, run from `app-<version>\\`
/// inside their folder. The version changes with every update.
fn without_version_folder(path: &str) -> Option<String> {
    let (folder, file) = path.rsplit_once('\\')?;
    let (root, version) = folder.rsplit_once('\\')?;
    let number = version.strip_prefix("app-")?;
    let is_version = number.starts_with(|c: char| c.is_ascii_digit());
    is_version.then(|| format!("{root}\\{file}"))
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
        for app in pinned {
            store.pin(app);
        }
        store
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
            aumid: None,
            display_name: id.to_owned(),
            launch_path: None,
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
        for other in [
            "c:\\x\\app-data\\a.exe",
            "c:\\app-1.0\\sub\\a.exe",
            "a.exe",
            "",
        ] {
            assert_eq!(app_key(other, None), other);
        }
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
