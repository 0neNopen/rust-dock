//! Runs the real executable as a watchdog.
//!
//! A stand-in process plays the dock, and the watchdog is dismissed before the
//! stand-in ends, so the real taskbar is never touched.

use std::path::Path;
use std::process::{Child, Command, Stdio};

use rust_dock::platform::taskbar::Watchdog;

const EXE: &str = env!("CARGO_BIN_EXE_rust-dock");

/// A process that waits until its input is closed.
struct StandIn(Child);

impl StandIn {
    fn new() -> Self {
        let child = Command::new("cmd.exe")
            .args(["/c", "pause"])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .spawn();
        Self(child.unwrap())
    }
}

impl Drop for StandIn {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
fn the_watchdog_outlives_its_trampoline_and_ends_when_dismissed() {
    let dock = StandIn::new();
    let watchdog = Watchdog::start(Path::new(EXE), dock.0.id()).unwrap();
    // `start` returns after the trampoline has exited.
    assert!(watchdog.is_running());
    assert!(!watchdog.wait(200), "it keeps watching");
    watchdog.dismiss();
    assert!(watchdog.wait(5000), "it exits on request");
    assert!(!watchdog.is_running());
}

#[test]
fn a_program_that_is_no_watchdog_is_an_error() {
    let dock = StandIn::new();
    assert!(Watchdog::start(Path::new("C:\\missing\\nothing.exe"), dock.0.id()).is_err());
    assert!(Watchdog::start(Path::new("C:\\Windows\\System32\\where.exe"), dock.0.id()).is_err());
}
