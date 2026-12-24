//! Opening files with an app of the dock.

use std::path::{Path, PathBuf};

use windows::core::{w, Result, HSTRING};
use windows::Win32::System::Com::{
    CoAllowSetForegroundWindow, CoCreateInstance, CoInitializeEx, CoUninitialize,
    CLSCTX_LOCAL_SERVER, COINIT_APARTMENTTHREADED,
};
use windows::Win32::UI::Shell::Common::ITEMIDLIST;
use windows::Win32::UI::Shell::{
    ApplicationActivationManager, IApplicationActivationManager, ILCreateFromPathW, ILFree,
    IShellItemArray, SHCreateShellItemArrayFromIDLists, AO_NONE,
};

use super::drag_drop::{has_extension, read_shortcut};
use super::file_name_lower;
use super::win_tracker::{launch_directory, Start};

/// How long the arguments of a program can be, in UTF-16 units. Windows allows a little
/// more, but the path of the program has to fit in as well.
const LONGEST: usize = 30_000;
/// File Explorer takes one path at a time. It asks as well before it opens more windows
/// than this.
const MOST_WINDOWS: usize = 15;

/// Opens files and folders with a program, a shortcut to one, or a packaged app. Returns
/// at once. The names of the files are never logged.
pub fn open_with(app: &str, aumid: Option<&str>, files: Vec<PathBuf>) {
    let app = app.to_owned();
    let aumid = aumid.filter(|id| !id.is_empty()).map(str::to_owned);
    std::thread::spawn(move || {
        // SAFETY: balanced below, on the same thread.
        let com = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
        let files: Vec<_> = files.into_iter().map(behind_shortcut).collect();
        let opened = match &aumid {
            Some(id) => open_packaged(id, &files),
            None => open_with_program(&app, &files),
        };
        if let Err(error) = opened {
            tracing::warn!(%error, "the app does not open the files");
        }
        if com.is_ok() {
            // SAFETY: see above. Nothing of COM is left.
            unsafe { CoUninitialize() };
        }
    });
}

/// A shortcut stands for the file that it opens. A program would only find the shortcut
/// itself behind its path, which is a file that it does not know.
fn behind_shortcut(file: PathBuf) -> PathBuf {
    if !has_extension(&file, "lnk") {
        return file;
    }
    let target = read_shortcut(&file)
        .ok()
        .filter(|link| link.arguments.is_empty());
    let target = target.map(|link| PathBuf::from(link.target));
    target.filter(|target| target.exists()).unwrap_or(file)
}

fn open_with_program(app: &str, files: &[PathBuf]) -> Result<()> {
    let is_explorer = file_name_lower(app) == "explorer.exe";
    for arguments in argument_lists(files, is_explorer) {
        let start = Start {
            file: app,
            arguments: &arguments,
            directory: launch_directory(app, None),
            ..Start::default()
        };
        start.run()?;
    }
    Ok(())
}

/// The arguments for each start of a program that opens these files. It is started once,
/// unless that would be too long.
fn argument_lists(files: &[PathBuf], one_by_one: bool) -> Vec<String> {
    let paths = files.iter().map(|file| quoted(file));
    if one_by_one {
        return paths.take(MOST_WINDOWS).collect();
    }
    let mut lists: Vec<String> = Vec::new();
    let mut length = 0;
    for path in paths {
        let units = path.encode_utf16().count();
        let has_room = length + 1 + units <= LONGEST;
        if let Some(list) = lists.last_mut().filter(|_| has_room) {
            list.push(' ');
            list.push_str(&path);
            length += 1 + units;
        } else {
            lists.push(path);
            length = units;
        }
    }
    lists
}

/// A path as one argument, whatever is in it. A path has no quotes, but it may end with
/// backslashes, and one before a quote would be taken as a part of the name.
fn quoted(path: &Path) -> String {
    let path = path.to_string_lossy();
    let name = path.trim_end_matches('\\');
    let slashes = &path[name.len()..];
    let is_drive = name.len() == 2 && name.ends_with(':');
    if is_drive {
        return path.into_owned(); // Never has a space, and is understood by everyone.
    }
    format!("\"{path}{slashes}\"")
}

/// The items of the shell that belong to paths.
struct IdLists(Vec<*const ITEMIDLIST>);

impl IdLists {
    fn of(files: &[PathBuf]) -> Self {
        // SAFETY: valid strings. What is not there any more has no list.
        let lists = files
            .iter()
            .map(|file| unsafe { ILCreateFromPathW(&HSTRING::from(file.as_path())).cast_const() });
        Self(lists.filter(|list| !list.is_null()).collect())
    }

    fn items(&self) -> Result<IShellItemArray> {
        // SAFETY: the lists live as long as `self`, and the array copies them.
        unsafe { SHCreateShellItemArrayFromIDLists(&self.0) }
    }
}

impl Drop for IdLists {
    fn drop(&mut self) {
        for list in &self.0 {
            // SAFETY: created in `of`, and freed only here.
            unsafe { ILFree(Some(*list)) };
        }
    }
}

/// Packaged apps have no program that could be started with a path.
fn open_packaged(aumid: &str, files: &[PathBuf]) -> Result<()> {
    let id = HSTRING::from(aumid);
    // SAFETY: COM is initialized on this thread, and all arguments outlive their calls.
    unsafe {
        let manager: IApplicationActivationManager =
            CoCreateInstance(&ApplicationActivationManager, None, CLSCTX_LOCAL_SERVER)?;
        // The app may come to the front if the dock itself may do that right now.
        let _ = CoAllowSetForegroundWindow(&manager, None);
        let opened = IdLists::of(files)
            .items()
            .and_then(|items| manager.ActivateForFile(&id, &items, w!("open")));
        let Err(error) = opened else {
            return Ok(());
        };
        // It has not told Windows that it opens such files, or a folder. Many of them
        // are ordinary programs in a package, which look at their arguments.
        tracing::info!(%error, "started with a path instead of a file");
        for arguments in argument_lists(files, false) {
            manager.ActivateApplication(&id, &HSTRING::from(arguments), AO_NONE)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::core::PWSTR;
    use windows::Win32::Foundation::{LocalFree, HLOCAL};
    use windows::Win32::UI::Shell::CommandLineToArgvW;

    fn paths(names: &[&str]) -> Vec<PathBuf> {
        names.iter().map(PathBuf::from).collect()
    }

    /// The arguments as a program gets them.
    fn received(arguments: &str) -> Vec<String> {
        let line = HSTRING::from(format!("app.exe {arguments}"));
        let mut count = 0;
        unsafe {
            let list = CommandLineToArgvW(&line, &mut count);
            assert!(!list.is_null());
            let all: &[PWSTR] = std::slice::from_raw_parts(list, count as usize);
            let all = all
                .iter()
                .map(|argument| argument.to_string().unwrap())
                .collect();
            LocalFree(Some(HLOCAL(list.cast())));
            let mut all: Vec<String> = all;
            all.remove(0);
            all
        }
    }

    #[test]
    fn a_program_gets_every_path_as_one_argument() {
        let files = [
            "C:\\plain.txt",
            "C:\\My Documents\\two  spaces .txt",
            "C:\\a & b\\100% ^caret (1) 'quote', comma; semi=.txt",
            "\\\\server\\share name\\Übung 日本.txt",
            "C:\\",
            "\\\\?\\Volume{1}\\",
            "C:\\mount point\\",
            "D:\\--help",
        ];
        let lists = argument_lists(&paths(&files), false);
        assert_eq!(lists.len(), 1, "all in one start");
        assert_eq!(received(&lists[0]), files);
        for file in files {
            let alone = argument_lists(&paths(&[file]), false);
            assert_eq!(received(&alone[0]), [file]);
        }
        // Programs that split the line themselves know a drive without quotes.
        assert_eq!(quoted(Path::new("C:\\")), "C:\\");
        assert_eq!(quoted(Path::new("C:\\a b")), "\"C:\\a b\"");
    }

    #[test]
    fn a_shortcut_stands_for_the_document_that_it_opens() {
        use crate::platform::drag_drop::tests::create_shortcut;
        let _live = crate::platform::live_test_lock();
        let _ole = crate::platform::OleGuard::new().unwrap();
        let folder = tempfile::tempdir().unwrap();
        // Windows resolves short names, which a folder for tests often has.
        let folder = folder.path().canonicalize().unwrap();
        let folder = PathBuf::from(folder.to_string_lossy().trim_start_matches("\\\\?\\"));
        let document = folder.join("my plan.txt");
        std::fs::write(&document, "plan").unwrap();
        let link = |name: &str, target: &Path, arguments: &str| {
            let link = folder.join(name);
            create_shortcut(&link, &target.to_string_lossy(), arguments).unwrap();
            link
        };
        let same = |a: &Path, b: &Path| {
            a.to_string_lossy()
                .eq_ignore_ascii_case(&b.to_string_lossy())
        };
        let plain = link("plan.lnk", &document, "");
        assert!(same(&behind_shortcut(plain), &document));
        // Its arguments would be lost.
        let special = link("special.lnk", &document, "--read-only");
        assert_eq!(behind_shortcut(special.clone()), special);
        let lost = link("lost.lnk", &folder.join("deleted.txt"), "");
        assert_eq!(behind_shortcut(lost.clone()), lost);
        assert_eq!(behind_shortcut(document.clone()), document);
    }

    #[test]
    fn many_files_are_split_before_the_line_gets_too_long() {
        let name = |index: usize| format!("C:\\folder\\{index:04} {}.txt", "x".repeat(180));
        let files: Vec<PathBuf> = (0..400).map(|index| name(index).into()).collect();
        let lists = argument_lists(&files, false);
        assert!(lists.len() > 1 && lists.len() < 5, "{}", lists.len());
        let units = |line: &String| line.encode_utf16().count();
        assert!(lists.iter().all(|line| units(line) <= LONGEST));
        // Nothing is lost, and the order stays.
        let all: Vec<String> = lists.iter().flat_map(|line| received(line)).collect();
        assert_eq!(all.len(), 400);
        assert!(all
            .iter()
            .enumerate()
            .all(|(index, path)| *path == name(index)));
        // One that is too long by itself is still tried.
        let long = PathBuf::from(format!("C:\\{}", "y".repeat(LONGEST + 5)));
        let lists = argument_lists(&[long.clone(), long], false);
        assert_eq!(lists.len(), 2);
    }

    #[test]
    fn file_explorer_gets_one_path_at_a_time_and_not_too_many() {
        let files = paths(&["C:\\a b", "D:\\"]);
        assert_eq!(argument_lists(&files, true), ["\"C:\\a b\"", "D:\\"]);
        let many = vec![PathBuf::from("C:\\a"); 40];
        assert_eq!(argument_lists(&many, true).len(), MOST_WINDOWS);
        assert_eq!(argument_lists(&many, false).len(), 1);
        assert!(argument_lists(&[], false).is_empty(), "nothing to open");
    }
}
