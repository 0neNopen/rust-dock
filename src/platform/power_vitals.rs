//! What the page about the battery needs from Windows: Energy Saver, the power mode and
//! the memory.
//!
//! To choose a power plan takes up to a tenth of a second, and Energy Saver begins even
//! later. So a thread does it. It exists only while the page is open, or until there is
//! nothing left to do.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::ptr;
use std::sync::Arc;
use std::time::{Duration, Instant};

use windows::core::{s, w, GUID, PCSTR};
use windows::Win32::Foundation::{LocalFree, ERROR_SUCCESS, HLOCAL, WIN32_ERROR};
use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
use windows::Win32::System::Power::{
    PowerGetActiveScheme, PowerReadACValueIndex, PowerReadDCValueIndex, PowerSetActiveScheme,
    PowerWriteACValueIndex, PowerWriteDCValueIndex,
};
use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
use windows::Win32::System::SystemServices::{
    GUID_ENERGY_SAVER_BATTERY_THRESHOLD, GUID_ENERGY_SAVER_SUBGROUP,
};

use super::power;
use super::worker::{latest_only, Board, Requests, Signal, Wake, Worker};
use crate::config;
use crate::core::energy_saver::{self, Charge, Loan, PowerPlans, Thresholds};
use crate::core::events::WindowId;
use crate::core::power_state::{Memory, Modes, PowerMode, Vitals};

/// How long Energy Saver may take to begin or to end.
const SAVER_TIMEOUT: Duration = Duration::from_millis(1200);
const SAVER_POLL: Duration = Duration::from_millis(50);
/// How often the open page looks at the memory and the mode.
const LOOK_EVERY: Duration = Duration::from_secs(2);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Message {
    /// Look at everything again and again, or stop that.
    Watch(bool),
    /// Switch Energy Saver on or off.
    Saver(u64, bool),
    Mode(u64, PowerMode),
    /// Give back what is not needed any more.
    Settle(u64),
}

pub struct PowerVitals {
    worker: Worker<Message>,
    board: Arc<Board<Vitals>>,
    last_number: u64,
    is_watching: bool,
}

impl PowerVitals {
    /// `window` receives `WM_SYSTEM_CHANGED` when there is something to `read`. The user's
    /// own thresholds are kept in `file`.
    pub fn start(window: Option<WindowId>, file: PathBuf) -> Self {
        let board = Arc::new(Board::new(Vitals::default(), window));
        let shared = board.clone();
        let worker = Worker::start("power", move |requests| serve(&requests, &shared, &file));
        Self {
            worker: worker.that_finishes(), // It gives back what it has changed in Windows.
            board,
            last_number: 0,
            is_watching: false,
        }
    }

    /// The page was opened, or closed. Only an open one costs any time.
    pub fn watch(&mut self, is_watching: bool) {
        if is_watching != self.is_watching {
            self.is_watching = is_watching;
            self.worker.send(Message::Watch(is_watching));
        }
    }

    fn send(&mut self, message: impl FnOnce(u64) -> Message) -> u64 {
        self.last_number += 1;
        self.worker.send(message(self.last_number));
        self.last_number
    }

    /// Returns the number of the request, for `PowerState::request_saver`.
    pub fn switch_saver(&mut self, on: bool) -> u64 {
        self.send(|number| Message::Saver(number, on))
    }

    /// The same for `PowerState::request_mode`.
    pub fn choose_mode(&mut self, mode: PowerMode) -> u64 {
        self.send(|number| Message::Mode(number, mode))
    }

    /// The battery is charged now.
    pub fn settle(&mut self) {
        self.send(Message::Settle);
    }

    pub fn read(&self) -> Vitals {
        self.board.read()
    }

    /// Whether nobody needs this thread any more.
    pub fn is_idle(&self) -> bool {
        !self.is_watching && self.read().handled == self.last_number
    }
}

/// Whether the dock has changed something about Energy Saver that it has to give back.
pub fn has_loan(file: &Path) -> bool {
    file.exists()
}

fn serve(requests: &Requests<Message>, board: &Board<Vitals>, file: &Path) {
    let is_saver = |message: &_| matches!(message, Message::Saver(..));
    let is_mode = |message: &_| matches!(message, Message::Mode(..));
    let overlay = Overlay::load();
    let look = || {
        let (modes, memory) = (Overlay::modes(overlay.as_ref()), memory());
        board.write(|vitals| (vitals.modes, vitals.memory) = (modes, memory));
    };
    // `None` while nobody watches.
    let mut next_look = None;
    loop {
        let batch = match requests.batch_until(next_look) {
            Wake::Request(batch) => batch,
            Wake::Overdue => {
                look();
                next_look = Some(Instant::now() + LOOK_EVERY);
                continue;
            }
            Wake::End => return,
        };
        for message in latest_only(latest_only(batch, is_saver), is_mode) {
            let mut plans = Plans {
                signal: &requests.signal,
                file,
            };
            match message {
                Message::Watch(is_watching) => next_look = is_watching.then(Instant::now),
                Message::Saver(number, on) => {
                    let refusal = energy_saver::switch(&mut plans, on).err();
                    if let Some(refusal) = refusal {
                        tracing::warn!(?refusal, on, "Energy Saver stays as it is");
                    }
                    board.write(|vitals| {
                        (vitals.handled, vitals.refusal) = (number, refusal);
                    });
                }
                Message::Mode(number, mode) => {
                    let has_chosen = overlay.as_ref().is_some_and(|o| o.choose(mode));
                    look();
                    board.write(|vitals| {
                        (vitals.handled, vitals.mode_refused) = (number, !has_chosen);
                    });
                }
                Message::Settle(number) => {
                    energy_saver::settle(&mut plans, power::read().is_saving);
                    board.write(|vitals| vitals.handled = number);
                }
            }
            if requests.signal.is_stopped() {
                return;
            }
        }
    }
}

fn memory() -> Option<Memory> {
    let mut status = MEMORYSTATUSEX {
        dwLength: size_of::<MEMORYSTATUSEX>() as u32,
        ..Default::default()
    };
    // SAFETY: valid out pointer, with its size.
    let result = unsafe { GlobalMemoryStatusEx(&mut status) };
    result
        .map_err(|error| tracing::warn!(%error, "Windows says nothing about the memory"))
        .ok()?;
    Some(Memory {
        used: status.ullTotalPhys.saturating_sub(status.ullAvailPhys),
        total: status.ullTotalPhys,
        percent: status.dwMemoryLoad.min(100) as u8,
    })
}

// ----- power mode ---------------------------------------------------------

/// The modes of the settings of Windows. An overlay changes a few values of the power plan
/// that is in use. The one without any changes is the balanced mode.
const EFFICIENCY: GUID = GUID::from_u128(0x961cc777_2547_4f9d_8174_7d86181b8a7a);
const BALANCED: GUID = GUID::zeroed();
const PERFORMANCE: GUID = GUID::from_u128(0xded574b5_45a0_4f42_8737_46345c09c238);
/// Some PCs use these as well.
const BALANCED_PLAN: GUID = GUID::from_u128(0x381b4222_f694_41f0_9685_ff5bb260df2e);
const BETTER_PERFORMANCE: GUID = GUID::from_u128(0x3af9b8d9_7c97_431d_ad78_34a8bfea439f);

fn mode_of(overlay: GUID) -> Option<PowerMode> {
    match overlay {
        EFFICIENCY => Some(PowerMode::Efficiency),
        BALANCED | BALANCED_PLAN => Some(PowerMode::Balanced),
        PERFORMANCE | BETTER_PERFORMANCE => Some(PowerMode::Performance),
        _ => None,
    }
}

type Get = unsafe extern "system" fn(*mut GUID) -> WIN32_ERROR;
type Set = unsafe extern "system" fn(GUID) -> WIN32_ERROR;

/// Two functions that no library of the SDK knows, so they may also be missing.
struct Overlay {
    get: Get,
    set: Set,
}

impl Overlay {
    fn load() -> Option<Self> {
        // SAFETY: the library is in use as long as the dock runs, and the functions are
        // those of these names. An overlay is chosen by its value.
        unsafe {
            let library = GetModuleHandleW(w!("powrprof.dll")).ok()?;
            let find = |name: PCSTR| GetProcAddress(library, name);
            let get = find(s!("PowerGetActualOverlayScheme"))?;
            let set = find(s!("PowerSetActiveOverlayScheme"))?;
            Some(Self {
                get: std::mem::transmute::<unsafe extern "system" fn() -> isize, Get>(get),
                set: std::mem::transmute::<unsafe extern "system" fn() -> isize, Set>(set),
            })
        }
    }

    fn mode(&self) -> Option<PowerMode> {
        let mut overlay = GUID::zeroed();
        // SAFETY: valid out pointer.
        let result = unsafe { (self.get)(&mut overlay) };
        (result == ERROR_SUCCESS)
            .then(|| mode_of(overlay))
            .flatten()
    }

    fn modes(this: Option<&Self>) -> Modes {
        this.and_then(Self::mode)
            .map_or(Modes::Missing, Modes::Chosen)
    }

    /// Returns whether Windows has taken it.
    fn choose(&self, mode: PowerMode) -> bool {
        let overlay = match mode {
            PowerMode::Efficiency => EFFICIENCY,
            PowerMode::Balanced => BALANCED,
            PowerMode::Performance => PERFORMANCE,
        };
        // SAFETY: it takes only this value.
        let result = unsafe { (self.set)(overlay) };
        is_done("cannot choose the power mode", result) && self.mode() == Some(mode)
    }
}

// ----- power plans --------------------------------------------------------

/// The power plans of Windows. Everybody may change them.
struct Plans<'a> {
    signal: &'a Signal,
    file: &'a Path,
}

const SUBGROUP: Option<*const GUID> = Some(&GUID_ENERGY_SAVER_SUBGROUP);
const THRESHOLD: Option<*const GUID> = Some(&GUID_ENERGY_SAVER_BATTERY_THRESHOLD);

fn is_done(what: &str, result: WIN32_ERROR) -> bool {
    match result.ok() {
        Ok(()) => true,
        Err(error) => {
            tracing::warn!(%error, "{what}");
            false
        }
    }
}

impl PowerPlans for Plans<'_> {
    fn active(&self) -> Option<String> {
        let mut plan: *mut GUID = ptr::null_mut();
        // SAFETY: Windows allocates the result, which is copied before it is freed.
        unsafe {
            let result = PowerGetActiveScheme(None, &mut plan);
            let id = plan.as_ref().map(|plan| format!("{plan:?}"));
            LocalFree(Some(HLOCAL(plan.cast())));
            id.filter(|_| is_done("no active power plan", result))
        }
    }

    fn read(&self, plan: &str) -> Option<Thresholds> {
        let plan = GUID::try_from(plan).ok()?;
        let mut now = Thresholds { ac: 0, dc: 0 };
        // SAFETY: all pointers are valid for the calls.
        let (ac, dc) = unsafe {
            (
                PowerReadACValueIndex(None, Some(&plan), SUBGROUP, THRESHOLD, &mut now.ac),
                PowerReadDCValueIndex(None, Some(&plan), SUBGROUP, THRESHOLD, &mut now.dc),
            )
        };
        let has_both = is_done("no threshold for the charger", ac)
            && is_done("no threshold for the battery", WIN32_ERROR(dc));
        has_both.then_some(now)
    }

    fn write(&mut self, plan: &str, thresholds: Thresholds) -> bool {
        let Ok(id) = GUID::try_from(plan) else {
            return false;
        };
        // SAFETY: as above.
        let (ac, dc) = unsafe {
            (
                PowerWriteACValueIndex(None, &id, SUBGROUP, THRESHOLD, thresholds.ac),
                PowerWriteDCValueIndex(None, &id, SUBGROUP, THRESHOLD, thresholds.dc),
            )
        };
        let has_both = is_done("cannot set the threshold for the charger", ac)
            && is_done("cannot set the threshold for the battery", WIN32_ERROR(dc));
        // Windows looks at new values when their plan is chosen, also if it was before.
        // SAFETY: as above.
        let choose = || unsafe { PowerSetActiveScheme(None, Some(&id)) };
        let is_active = self.active().as_deref() == Some(plan);
        has_both && (!is_active || is_done("cannot choose the power plan", choose()))
    }

    fn becomes(&mut self, is_saving: bool) -> bool {
        let deadline = Instant::now() + SAVER_TIMEOUT;
        loop {
            if power::read().is_saving == is_saving {
                return true;
            }
            if Instant::now() >= deadline || self.signal.is_stopped() {
                return false;
            }
            self.signal.sleep(SAVER_POLL);
        }
    }

    fn charge(&self) -> Option<Charge> {
        power::read().battery.map(|battery| Charge {
            percent: battery.percent,
            plugged_in: battery.plugged_in,
        })
    }

    fn loan(&self) -> Option<Loan> {
        Loan::parse(&fs::read_to_string(self.file).ok()?)
    }

    fn set_loan(&mut self, loan: Option<Loan>) {
        let result = match loan {
            Some(loan) => config::write_atomic(self.file, loan.to_text().as_bytes()),
            None => fs::remove_file(self.file),
        };
        match result {
            Err(error) if error.kind() != io::ErrorKind::NotFound => {
                tracing::warn!(%error, "cannot remember the thresholds of Energy Saver");
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::platform::live_test_lock;

    fn plans<'a>(signal: &'a Signal, file: &'a Path) -> Plans<'a> {
        Plans { signal, file }
    }

    /// Only looks, and changes nothing on this PC.
    #[test]
    fn the_active_plan_can_be_read() {
        let _live = live_test_lock();
        let signal = Signal::default();
        let plans = plans(&signal, Path::new("nowhere"));
        let active = plans.active().expect("Windows always has a plan");
        assert!(GUID::try_from(active.as_str()).is_ok(), "{active}");
        let now = plans.read(&active).expect("it has both thresholds");
        assert!(now.ac <= 100 && now.dc <= 100, "{now:?}");
        assert_eq!(plans.read("no plan"), None);
        assert_eq!(plans.loan(), None);
    }

    #[test]
    fn a_plan_that_does_not_exist_cannot_be_changed() {
        let signal = Signal::default();
        let mut plans = plans(&signal, Path::new("nowhere"));
        assert!(!plans.write("no plan", Thresholds::ALWAYS));
    }

    #[test]
    fn a_loan_is_kept_in_its_file_until_it_is_given_back() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("energy-saver.toml");
        let signal = Signal::default();
        let mut plans = plans(&signal, &file);
        assert!(!has_loan(&file));
        assert_eq!(plans.loan(), None);
        plans.set_loan(None); // There is nothing to forget, and that is fine.
        let loan = Loan {
            plan: "8C5E7FDA-E8BF-4A96-9A85-A6E23A8C635C".into(),
            own: Thresholds { ac: 0, dc: 30 },
            set: Thresholds::ALWAYS,
        };
        plans.set_loan(Some(loan.clone()));
        assert!(has_loan(&file));
        assert_eq!(plans.loan(), Some(loan));
        plans.set_loan(None);
        assert!(!has_loan(&file));
    }

    #[test]
    fn every_overlay_is_one_of_three_modes() {
        for (overlay, mode) in [
            (EFFICIENCY, Some(PowerMode::Efficiency)),
            (BALANCED, Some(PowerMode::Balanced)),
            (BALANCED_PLAN, Some(PowerMode::Balanced)),
            (PERFORMANCE, Some(PowerMode::Performance)),
            (BETTER_PERFORMANCE, Some(PowerMode::Performance)),
            (GUID::from_u128(7), None),
        ] {
            assert_eq!(mode_of(overlay), mode, "{overlay:?}");
        }
        assert_eq!(Overlay::modes(None), Modes::Missing, "an old Windows");
    }

    #[test]
    fn the_memory_of_this_pc_makes_sense() {
        let memory = memory().unwrap();
        assert!(memory.total > 1 << 30 && memory.used < memory.total);
        let share = 100.0 * memory.used as f64 / memory.total as f64;
        assert!(
            (share - f64::from(memory.percent)).abs() < 2.0,
            "{memory:?}"
        );
    }

    /// Only looks. The page needs both as soon as it opens.
    #[test]
    fn an_open_page_is_told_everything_until_it_is_closed() {
        let dir = tempfile::tempdir().unwrap();
        let mut vitals = PowerVitals::start(None, dir.path().join("energy-saver.toml"));
        assert_eq!(vitals.read(), Vitals::default(), "nobody has asked");
        vitals.watch(true);
        let start = Instant::now();
        while vitals.read().memory.is_none() && start.elapsed() < Duration::from_secs(5) {
            std::thread::sleep(Duration::from_millis(5));
        }
        let seen = vitals.read();
        assert!(seen.memory.is_some() && seen.modes != Modes::Unknown);
        assert!(!vitals.is_idle());
        vitals.watch(false);
        assert!(vitals.is_idle());
    }

    /// Without a loan there is nothing to do, whatever this PC is doing right now.
    #[test]
    fn the_thread_tells_when_it_is_done() {
        let _live = live_test_lock();
        let dir = tempfile::tempdir().unwrap();
        let mut vitals = PowerVitals::start(None, dir.path().join("energy-saver.toml"));
        assert!(vitals.is_idle());
        vitals.settle();
        let start = Instant::now();
        while !vitals.is_idle() && start.elapsed() < Duration::from_secs(5) {
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(vitals.is_idle());
        assert_eq!(vitals.read().refusal, None);
    }
}
