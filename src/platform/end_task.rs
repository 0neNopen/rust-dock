//! Ends an app with all of its processes, without a console or another program.
//! `core::end_task` decides which processes these may be.

use std::collections::HashMap;

use windows::core::{Result, PWSTR};
use windows::Win32::Foundation::{ERROR_SUCCESS, WAIT_OBJECT_0};
use windows::Win32::Storage::Packaging::Appx::GetPackageFamilyName;
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::Threading::{
    GetCurrentProcessId, OpenProcess, TerminateProcess, WaitForSingleObject, PROCESS_ACCESS_RIGHTS,
    PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE, PROCESS_TERMINATE,
};

use super::win_tracker::close_window;
use super::{file_name_lower, from_wide, open_process_for_query, process_image_path, OwnedHandle};
use crate::core::end_task::{is_wanted, victims, Plan, Running, Target};

/// How long a process may take to be gone.
const PATIENCE_MS: u32 = 1000;
/// Some apps have a second process that starts the first one again.
const ROUNDS: u32 = 3;

/// The parent and the file name of every process.
pub(super) fn processes() -> HashMap<u32, (u32, String)> {
    let mut found = HashMap::new();
    let mut entry = PROCESSENTRY32W {
        dwSize: size_of::<PROCESSENTRY32W>() as u32,
        ..Default::default()
    };
    // SAFETY: the snapshot is closed when it is dropped, and the entry has its size.
    unsafe {
        let Ok(snapshot) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else {
            return found;
        };
        let snapshot = OwnedHandle(snapshot);
        let mut next = Process32FirstW(snapshot.0, &mut entry);
        while next.is_ok() {
            let name = from_wide(&entry.szExeFile).to_lowercase();
            found.insert(entry.th32ProcessID, (entry.th32ParentProcessID, name));
            next = Process32NextW(snapshot.0, &mut entry);
        }
    }
    found
}

/// The family of the package that a process belongs to.
fn package_of(process: &OwnedHandle) -> Option<String> {
    let mut buffer = [0u16; 256];
    let mut len = buffer.len() as u32;
    // SAFETY: `len` holds the capacity of the buffer. Most processes have no package.
    let status =
        unsafe { GetPackageFamilyName(process.0, &mut len, Some(PWSTR(buffer.as_mut_ptr()))) };
    (status == ERROR_SUCCESS).then(|| from_wide(&buffer))
}

fn describe(id: u32, parent: u32, process: &OwnedHandle) -> Option<Running> {
    Some(Running {
        id,
        parent,
        exe_path: process_image_path(process)?,
        package: package_of(process),
    })
}

/// The processes that could belong to one of these targets.
fn candidates(targets: &[Target]) -> Vec<Running> {
    let may_be = |id: u32, name: &str| {
        targets.iter().any(|target| match target {
            Target::Program(key) => file_name_lower(key) == name,
            Target::Package(_) => true,
            Target::Process(wanted) => *wanted == id,
        })
    };
    let all = processes().into_iter();
    let near = all.filter(|(id, (_, name))| may_be(*id, name));
    near.filter_map(|(id, (parent, _))| describe(id, parent, &open_process_for_query(id)?))
        .collect()
}

fn open(id: u32, rights: PROCESS_ACCESS_RIGHTS) -> Result<OwnedHandle> {
    // SAFETY: plain call. The handle is owned by the returned guard.
    unsafe { OpenProcess(rights, false, id) }.map(OwnedHandle)
}

/// Whether Windows lets the dock end this process. It does not if the process runs as
/// administrator, or for another user.
pub fn may_end(id: u32) -> bool {
    open(id, PROCESS_TERMINATE).is_ok()
}

/// Ends one process, and waits until it is gone. While it is open, its ID cannot go to
/// another process, so what it is can be checked once more.
fn end_process(id: u32, targets: &[Target], dock: u32) -> Result<()> {
    let rights = PROCESS_TERMINATE | PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE;
    let process = open(id, rights)?;
    if !describe(id, 0, &process).is_some_and(|found| is_wanted(targets, &found, dock)) {
        return Ok(());
    }
    // SAFETY: the handle has the rights for both calls.
    unsafe {
        TerminateProcess(process.0, 1)?;
        if WaitForSingleObject(process.0, PATIENCE_MS) != WAIT_OBJECT_0 {
            tracing::warn!("an app takes long to end");
        }
    }
    Ok(())
}

fn end_processes(targets: &[Target]) {
    // SAFETY: no preconditions.
    let dock = unsafe { GetCurrentProcessId() };
    for _ in 0..ROUNDS {
        let found = victims(targets, &candidates(targets), dock);
        if found.is_empty() {
            return;
        }
        for id in found {
            if let Err(error) = end_process(id, targets, dock) {
                // Gone by itself, because it was a part of the one before, or protected.
                tracing::debug!(%error, "a process was not ended");
            }
        }
    }
}

/// Ends an app. Returns at once.
pub fn end(plan: Plan) {
    plan.windows.iter().for_each(|window| close_window(*window));
    if !plan.targets.is_empty() {
        std::thread::spawn(move || end_processes(&plan.targets));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dock_store::app_key;
    use std::path::Path;
    use std::process::{Child, Command, Stdio};

    /// A harmless program that only waits, under a name that nobody else has.
    fn start(folder: &Path, name: &str) -> Child {
        let program = folder.join(name);
        if !program.exists() {
            std::fs::create_dir_all(folder).unwrap();
            std::fs::copy("C:\\Windows\\System32\\PING.EXE", &program).unwrap();
        }
        Command::new(program)
            .args(["-n", "60", "127.0.0.1"])
            .stdout(Stdio::null())
            .spawn()
            .unwrap()
    }

    fn is_running(child: &mut Child) -> bool {
        child.try_wait().unwrap().is_none()
    }

    /// Ends real processes, which this test has started itself.
    #[test]
    fn every_process_of_a_program_ends_and_no_other_one() {
        let folder = tempfile::tempdir().unwrap();
        let (here, there) = (folder.path().join("app"), folder.path().join("other"));
        let name = "rust-dock-test-victim.exe";
        let mut own = [start(&here, name), start(&here, name)];
        // The same name in another folder, and another name in the same one.
        let mut others = [
            start(&there, name),
            start(&here, "rust-dock-test-friend.exe"),
        ];
        let key = app_key(&here.join(name).to_string_lossy(), None);
        assert!(own.iter().chain(&others).all(|child| may_end(child.id())));

        end_processes(&[Target::Program(key)]);
        assert!(own.iter_mut().all(|child| !is_running(child)));
        assert!(others.iter_mut().all(is_running), "nobody asked for these");

        end_processes(&[Target::Process(others[0].id())]);
        assert!(!is_running(&mut others[0]) && is_running(&mut others[1]));
        others[1].kill().unwrap();
        others.iter_mut().chain(&mut own).for_each(|child| {
            child.wait().unwrap();
        });
    }

    /// The last check is the one that counts. It has to hold for a plan that is wrong.
    #[test]
    fn a_process_that_is_protected_survives_a_wrong_plan() {
        let folder = tempfile::tempdir().unwrap();
        let mut double = start(folder.path(), "ApplicationFrameHost.exe");
        let key = app_key(
            &folder
                .path()
                .join("ApplicationFrameHost.exe")
                .to_string_lossy(),
            None,
        );
        let targets = [Target::Program(key), Target::Process(double.id())];
        end_processes(&targets);
        end_process(double.id(), &targets, 0).unwrap();
        assert!(is_running(&mut double));
        double.kill().unwrap();
        double.wait().unwrap();
        // Neither does this process end itself.
        end_processes(&[Target::Process(std::process::id())]);
    }

    #[test]
    fn processes_are_known_with_their_program_and_package() {
        let own = std::process::id();
        let found = candidates(&[Target::Process(own)]);
        assert_eq!(found.len(), 1);
        assert_eq!((found[0].id, &found[0].package), (own, &None));
        let path = std::env::current_exe().unwrap();
        assert_eq!(
            found[0].exe_path.to_lowercase(),
            path.to_string_lossy().to_lowercase()
        );
        assert!(may_end(own) && !may_end(4), "nobody ends the kernel");
        assert!(candidates(&[Target::Program("c:\\missing\\no.exe".into())]).is_empty());
    }
}
