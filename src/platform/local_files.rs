//! The files and folders that the launcher finds: those on the desktop, in Downloads and in
//! Documents, and one level below.
//!
//! A thread of low priority looks at them whenever the launcher opens, and reads them only
//! if something was added or removed. Nothing happens in between.

use std::cmp::Reverse;
use std::fs;
use std::os::windows::fs::MetadataExt;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use windows::Win32::Storage::FileSystem::{FILE_ATTRIBUTE_HIDDEN, FILE_ATTRIBUTE_SYSTEM};
use windows::Win32::System::Threading::{
    GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_BELOW_NORMAL,
};
use windows::Win32::UI::Shell::{FOLDERID_Desktop, FOLDERID_Documents, FOLDERID_Downloads};

use super::known_folder;
use super::worker::{Board, Signal, Worker};
use crate::core::events::WindowId;
use crate::core::launcher_state::{Folder, LocalFile};

/// The newest first.
pub type FileList = Arc<Vec<LocalFile>>;

/// A few hundred kilobytes, and more than there is on most desktops.
const MAX_FILES: usize = 1500;
/// Subfolders that are read, and what is read of each folder.
const MAX_FOLDERS: usize = 200;
const MAX_ENTRIES: usize = 10_000;
/// A folder can be on a server that does not answer. The exit does not wait for it.
const PATIENCE: Duration = Duration::from_millis(100);

/// What was found, and in which folders. The time tells when something was last added to
/// a folder, renamed in it or removed.
#[derive(Default)]
struct Scan {
    files: Vec<LocalFile>,
    folders: Vec<(Arc<Folder>, Option<SystemTime>)>,
}

impl Scan {
    /// Whether another one that starts with these folders would find the same.
    fn is_current(&self, roots: &[Arc<Folder>]) -> bool {
        let mut read = self.folders.iter();
        let is_same = roots
            .iter()
            .all(|root| read.next().is_some_and(|(folder, _)| folder == root));
        let mut folders = self.folders.iter();
        is_same && folders.all(|(folder, changed)| last_change(&folder.path) == *changed)
    }
}

fn last_change(folder: &Path) -> Option<SystemTime> {
    fs::metadata(folder).and_then(|data| data.modified()).ok()
}

/// Everything in a folder that Explorer shows, and when each of it was created or changed.
/// The files themselves are not touched, so nothing is downloaded from a cloud.
fn read_folder(folder: &Arc<Folder>) -> Vec<(LocalFile, Option<SystemTime>)> {
    const UNSEEN: u32 = FILE_ATTRIBUTE_HIDDEN.0 | FILE_ATTRIBUTE_SYSTEM.0;
    let Ok(entries) = fs::read_dir(&folder.path) else {
        return Vec::new();
    };
    let shown = entries.flatten().take(MAX_ENTRIES).filter_map(|entry| {
        let data = entry.metadata().ok()?;
        let name = entry.file_name().into_string().ok()?;
        // Many programs keep their settings in folders such as `.vscode`.
        let is_hidden = data.file_attributes() & UNSEEN != 0 || name.starts_with('.');
        let touched = data.modified().ok().max(data.created().ok());
        let file = LocalFile::new(folder.clone(), name, data.is_dir());
        (!is_hidden).then_some((file, touched))
    });
    shown.collect()
}

/// Lists what is in these folders and in their subfolders, but not more than `most`. What
/// was touched last matters most.
fn scan(roots: &[Arc<Folder>], most: usize, signal: &Signal) -> Scan {
    let (mut found, mut folders) = (Vec::new(), Vec::new());
    let mut read = |folder: &Arc<Folder>, found: &mut Vec<_>| {
        // Before it is read, so that a change in the meantime is noticed the next time.
        folders.push((folder.clone(), last_change(&folder.path)));
        found.append(&mut read_folder(folder));
    };
    roots.iter().for_each(|root| read(root, &mut found));
    found.sort_by_key(|(_, touched)| Reverse(*touched));
    let below = found.iter().filter(|(file, _)| file.is_folder());
    let below: Vec<_> = below
        .take(MAX_FOLDERS)
        .map(|(file, _)| {
            let name = format!("{} › {}", file.folder.name, file.name());
            let path = file.path();
            Arc::new(Folder { path, name })
        })
        .collect();
    for folder in &below {
        if found.len() >= most || signal.is_stopped() {
            break;
        }
        read(folder, &mut found);
    }
    found.sort_by_key(|(_, touched)| Reverse(*touched));
    found.truncate(most);
    let files = found.into_iter().map(|(file, _)| file).collect();
    Scan { files, folders }
}

/// Where the user has them, which may be in OneDrive or on another drive.
fn user_folders() -> Vec<Arc<Folder>> {
    let folders = [
        (FOLDERID_Desktop, "Desktop"),
        (FOLDERID_Downloads, "Downloads"),
        (FOLDERID_Documents, "Documents"),
    ];
    let folder = |(id, name): &(_, &str)| {
        let (path, name) = (known_folder(id)?, (*name).to_owned());
        Some(Arc::new(Folder { path, name }))
    };
    folders.iter().filter_map(folder).collect()
}

/// Lists the files of the user in the background.
pub struct LocalFiles {
    board: Arc<Board<FileList>>,
    worker: Worker<()>,
}

impl LocalFiles {
    /// Begins at once. `window` is told when there is a new list.
    pub fn start(window: Option<WindowId>) -> Self {
        Self::start_with(window, user_folders)
    }

    fn start_with(
        window: Option<WindowId>,
        roots: impl Fn() -> Vec<Arc<Folder>> + Send + 'static,
    ) -> Self {
        let board = Arc::new(Board::new(FileList::default(), window));
        let output = board.clone();
        let worker = Worker::start("local-files", move |requests| {
            // SAFETY: the pseudo handle of this thread is always valid.
            unsafe {
                let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL);
            }
            let mut last = Scan::default();
            while requests.next_batch(Duration::ZERO).is_some() {
                let roots = roots();
                if last.is_current(&roots) {
                    continue;
                }
                last = scan(&roots, MAX_FILES, &requests.signal);
                let files = std::mem::take(&mut last.files);
                tracing::debug!(count = files.len(), "listed the files of the user");
                output.write(|list| *list = Arc::new(files));
            }
        });
        let worker = worker.with_patience(PATIENCE);
        worker.send(());
        Self { board, worker }
    }

    /// Looks for files that are new or gone.
    pub fn refresh(&self) {
        self.worker.send(());
    }

    pub fn files(&self) -> FileList {
        self.board.read()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;
    use windows::core::HSTRING;
    use windows::Win32::Storage::FileSystem::{SetFileAttributesW, FILE_ATTRIBUTE_SYSTEM};

    /// A folder of a test, with what it has inside. A folder ends with `/`.
    fn folder_with(names: &[&str]) -> (tempfile::TempDir, Vec<Arc<Folder>>) {
        let folder = tempfile::tempdir().unwrap();
        for name in names {
            add(folder.path(), name);
        }
        let root = Folder {
            path: folder.path().to_owned(),
            name: "Documents".to_owned(),
        };
        (folder, vec![Arc::new(root)])
    }

    fn add(folder: &Path, name: &str) {
        let path = folder.join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        if name.ends_with('/') {
            std::fs::create_dir_all(path).unwrap();
        } else {
            std::fs::write(path, "").unwrap();
        }
    }

    fn names(scan: &Scan) -> Vec<String> {
        let name = |file: &LocalFile| format!("{}/{}", file.folder.name, file.name());
        scan.files.iter().map(name).collect()
    }

    fn scan_all(roots: &[Arc<Folder>]) -> Scan {
        scan(roots, MAX_FILES, &Signal::default())
    }

    #[test]
    fn two_levels_are_listed_without_what_is_hidden() {
        let (folder, roots) = folder_with(&[
            "Thesis/",
            "Thesis/Chapter 1.docx",
            "Thesis/Sources/",
            "Thesis/Sources/Too deep.pdf",
            "Notes.txt",
            ".settings",
            "Secret.txt",
            "Thesis/desktop.ini",
            "Hidden/Inside.txt",
        ]);
        let hide = |name: &str, how| unsafe {
            let path = HSTRING::from(folder.path().join(name).as_path());
            SetFileAttributesW(&path, how).unwrap();
        };
        hide("Secret.txt", FILE_ATTRIBUTE_HIDDEN);
        hide("Thesis\\desktop.ini", FILE_ATTRIBUTE_SYSTEM);
        hide("Hidden", FILE_ATTRIBUTE_HIDDEN);
        let scan = scan_all(&roots);
        let mut names = names(&scan);
        names.sort();
        assert_eq!(
            names,
            [
                "Documents › Thesis/Chapter 1.docx",
                "Documents › Thesis/Sources",
                "Documents/Notes.txt",
                "Documents/Thesis",
            ]
        );
        for file in &scan.files {
            assert!(file.path().exists(), "{file:?}");
        }
    }

    #[test]
    fn the_newest_come_first_and_the_oldest_are_left_out() {
        let (folder, roots) = folder_with(&["Old/", "Old/Older.txt"]);
        for index in 0..20 {
            let path = folder.path().join(format!("{index:02}.txt"));
            let file = std::fs::File::create(path).unwrap();
            // Created now, and so newer than all others that were changed in the past.
            let later = SystemTime::now() + Duration::from_secs(60 * (index + 1));
            file.set_modified(later).unwrap();
        }
        let few = scan(&roots, 5, &Signal::default());
        assert_eq!(
            names(&few),
            [19, 18, 17, 16, 15].map(|index| format!("Documents/{index:02}.txt"))
        );
        assert_eq!(few.folders.len(), 1, "there is no room for what is below");
        assert_eq!(names(&scan_all(&roots)).len(), 22);
    }

    #[test]
    fn a_missing_folder_is_no_error() {
        let (folder, roots) = folder_with(&["Notes.txt"]);
        drop(folder);
        let scan = scan_all(&roots);
        assert!(scan.files.is_empty());
        assert!(scan.is_current(&roots));
        assert!(scan_all(&[]).files.is_empty());
    }

    #[test]
    fn nothing_is_read_again_until_something_has_changed() {
        let (folder, roots) = folder_with(&["Thesis/", "Thesis/Old.txt", "Notes.txt"]);
        let is_noticed = |change: &dyn Fn(&Path)| {
            let scan = scan_all(&roots);
            assert!(scan.is_current(&roots));
            // The clock of the file system has to go on.
            std::thread::sleep(Duration::from_millis(30));
            change(folder.path());
            !scan.is_current(&roots)
        };
        assert!(is_noticed(&|path| add(path, "New.txt")));
        assert!(is_noticed(&|path| add(path, "Thesis/New.txt")));
        assert!(is_noticed(&|path| add(path, "More/")));
        assert!(is_noticed(&|path| {
            std::fs::rename(path.join("New.txt"), path.join("Newer.txt")).unwrap();
        }));
        assert!(is_noticed(&|path| {
            std::fs::remove_file(path.join("Thesis/Old.txt")).unwrap();
        }));
        // Nobody finds a file by what is in it.
        assert!(!is_noticed(&|path| {
            std::fs::write(path.join("Notes.txt"), "text").unwrap();
        }));
        let (_other, others) = folder_with(&["Notes.txt"]);
        assert!(!scan_all(&roots).is_current(&others), "another folder");
        assert!(!Scan::default().is_current(&roots), "nothing was read yet");
    }

    fn wait_for(files: &LocalFiles, is_done: impl Fn(&FileList) -> bool) -> FileList {
        let start = Instant::now();
        loop {
            let list = files.files();
            if is_done(&list) {
                return list;
            }
            assert!(start.elapsed() < Duration::from_secs(20));
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    #[test]
    fn the_worker_reads_when_it_is_asked() {
        let (folder, roots) = folder_with(&["Notes.txt"]);
        let files = LocalFiles::start_with(None, move || roots.clone());
        let first = wait_for(&files, |list| list.len() == 1);
        std::thread::sleep(Duration::from_millis(30));
        add(folder.path(), "More.txt");
        std::thread::sleep(Duration::from_millis(100));
        assert!(Arc::ptr_eq(&files.files(), &first), "nobody has asked");
        files.refresh();
        let second = wait_for(&files, |list| list.len() == 2);
        files.refresh();
        std::thread::sleep(Duration::from_millis(100));
        assert!(Arc::ptr_eq(&files.files(), &second), "there is nothing new");
    }

    /// Reads the folders of this PC and changes nothing.
    #[test]
    fn the_folders_of_this_pc_are_found() {
        let roots = user_folders();
        let names: Vec<_> = roots.iter().map(|root| root.name.as_str()).collect();
        assert_eq!(names, ["Desktop", "Downloads", "Documents"]);
        let scan = scan_all(&roots);
        assert!(scan.files.len() <= MAX_FILES && scan.folders.len() <= MAX_FOLDERS + 3);
        assert!(scan.is_current(&roots));
        let start = Instant::now();
        drop(LocalFiles::start(None));
        assert!(start.elapsed() < Duration::from_secs(1));
    }
}
