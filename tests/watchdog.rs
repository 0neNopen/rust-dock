//! Runs the real executable as a watchdog.
//!
//! A stand-in process plays the dock. No test says that the taskbar is hidden, so the
//! real one is never touched. The animation of Windows is off only for a moment.

use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use rust_dock::platform::anim_guard::{animation, set_animation};
use rust_dock::platform::watchdog::{Duty, Watchdog};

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

/// Puts the value of the user back, also if a test fails.
struct ValueOfUser(i32);

impl Drop for ValueOfUser {
    fn drop(&mut self) {
        let _ = set_animation(self.0);
    }
}

/// How long it takes until the animation is on after the dock was ended by force. `None`
/// if it stays off.
fn time_to_restore(is_our_change: bool) -> Option<Duration> {
    let dock = StandIn::new();
    let watchdog = Watchdog::start(Path::new(EXE), dock.0.id()).unwrap();
    watchdog.set(Duty::Animation, is_our_change);
    set_animation(0).unwrap();
    assert!(!watchdog.wait(50), "it does nothing while the dock lives");
    assert_eq!(animation().unwrap(), 0);
    let start = Instant::now();
    drop(dock);
    while start.elapsed() < Duration::from_secs(3) {
        if animation().unwrap() != 0 {
            return Some(start.elapsed());
        }
        if watchdog.wait(1) {
            // It has ended, so nobody will change it any more.
            return (animation().unwrap() != 0).then(|| start.elapsed());
        }
    }
    None
}

/// Both are in one test, because there is only one such setting.
#[test]
fn the_animation_of_windows_is_back_at_once_after_the_dock_was_ended_by_force() {
    let _user = ValueOfUser(animation().unwrap());
    // A busy PC may be late now and then.
    let times: Vec<_> = (0..3).map(|_| time_to_restore(true)).collect();
    println!("the animation was back after {times:?}");
    assert!(times.iter().all(Option::is_some), "{times:?}");
    let fastest = times.into_iter().flatten().min().unwrap();
    assert!(fastest < Duration::from_millis(100), "{fastest:?}");
    // What the dock has not changed is not the business of the watchdog.
    assert_eq!(time_to_restore(false), None);
}
