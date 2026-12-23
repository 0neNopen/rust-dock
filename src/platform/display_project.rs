//! What a second display shows, like Win+P.
//!
//! Windows remembers an arrangement of every kind for the displays that are
//! connected, and this module asks for one of them. It never does so while there is
//! only one display: the last picture must not go away.

use std::sync::Arc;
use std::time::Duration;

use windows::Win32::Devices::Display::{
    GetDisplayConfigBufferSizes, QueryDisplayConfig, SetDisplayConfig, DISPLAYCONFIG_MODE_INFO,
    DISPLAYCONFIG_PATH_INFO, DISPLAYCONFIG_TOPOLOGY_CLONE, DISPLAYCONFIG_TOPOLOGY_EXTEND,
    DISPLAYCONFIG_TOPOLOGY_EXTERNAL, DISPLAYCONFIG_TOPOLOGY_ID, DISPLAYCONFIG_TOPOLOGY_INTERNAL,
    QDC_ALL_PATHS, QDC_DATABASE_CURRENT, QUERY_DISPLAY_CONFIG_FLAGS, SDC_APPLY, SDC_TOPOLOGY_CLONE,
    SDC_TOPOLOGY_EXTEND, SDC_TOPOLOGY_EXTERNAL, SDC_TOPOLOGY_INTERNAL, SET_DISPLAY_CONFIG_FLAGS,
};
use windows::Win32::Foundation::{ERROR_INSUFFICIENT_BUFFER, ERROR_SUCCESS, WIN32_ERROR};

use super::worker::{Board, Requests, Worker};
use crate::core::events::WindowId;

/// Displays may come and go while Windows is asked about them.
const ATTEMPTS: usize = 4;
/// How long the dock waits for the thread. It may be in the middle of a switch.
const PATIENCE: Duration = Duration::from_millis(50);

/// How the desktop is spread over the displays.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DisplayTopology {
    /// Only the display of the PC.
    Internal,
    /// The same picture on both.
    Clone,
    /// One desktop across both.
    Extend,
    /// Only the second display.
    External,
}

impl DisplayTopology {
    pub const ALL: [Self; 4] = [Self::Internal, Self::Clone, Self::Extend, Self::External];

    fn from_id(id: DISPLAYCONFIG_TOPOLOGY_ID) -> Option<Self> {
        match id {
            DISPLAYCONFIG_TOPOLOGY_INTERNAL => Some(Self::Internal),
            DISPLAYCONFIG_TOPOLOGY_CLONE => Some(Self::Clone),
            DISPLAYCONFIG_TOPOLOGY_EXTEND => Some(Self::Extend),
            DISPLAYCONFIG_TOPOLOGY_EXTERNAL => Some(Self::External),
            _ => None,
        }
    }

    fn flag(self) -> SET_DISPLAY_CONFIG_FLAGS {
        match self {
            Self::Internal => SDC_TOPOLOGY_INTERNAL,
            Self::Clone => SDC_TOPOLOGY_CLONE,
            Self::Extend => SDC_TOPOLOGY_EXTEND,
            Self::External => SDC_TOPOLOGY_EXTERNAL,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Displays {
    /// Also those that are connected, but show nothing.
    pub connected: usize,
    /// `None` for an arrangement that is none of the four.
    pub topology: Option<DisplayTopology>,
}

impl Displays {
    pub fn has_second(self) -> bool {
        self.connected > 1
    }
}

/// Why the displays are as they were.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Failure {
    NoSecondDisplay,
    /// The error code of Windows.
    Refused(u32),
}

/// What is known about the displays.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Report {
    /// `None` until Windows has answered.
    pub displays: Option<Displays>,
    /// How many requests are done, and why the last one failed.
    pub finished: u32,
    pub failure: Option<Failure>,
}

// ----- Windows ------------------------------------------------------------

fn paths(
    flags: QUERY_DISPLAY_CONFIG_FLAGS,
) -> Result<(Vec<DISPLAYCONFIG_PATH_INFO>, DISPLAYCONFIG_TOPOLOGY_ID), WIN32_ERROR> {
    let mut status = ERROR_INSUFFICIENT_BUFFER;
    for _ in 0..ATTEMPTS {
        let (mut path_count, mut mode_count) = (0, 0);
        // SAFETY: both counts live for the call.
        status = unsafe { GetDisplayConfigBufferSizes(flags, &mut path_count, &mut mode_count) };
        if status != ERROR_SUCCESS {
            break;
        }
        let mut paths = vec![DISPLAYCONFIG_PATH_INFO::default(); path_count as usize];
        let mut modes = vec![DISPLAYCONFIG_MODE_INFO::default(); mode_count as usize];
        let mut current = DISPLAYCONFIG_TOPOLOGY_ID::default();
        // Windows only takes the last pointer together with this flag.
        let wanted = (flags == QDC_DATABASE_CURRENT).then_some(&raw mut current);
        // SAFETY: both arrays are as long as their counts say.
        status = unsafe {
            QueryDisplayConfig(
                flags,
                &mut path_count,
                paths.as_mut_ptr(),
                &mut mode_count,
                modes.as_mut_ptr(),
                wanted,
            )
        };
        match status {
            ERROR_SUCCESS => {
                paths.truncate(path_count as usize);
                return Ok((paths, current));
            }
            ERROR_INSUFFICIENT_BUFFER => {}
            _ => break,
        }
    }
    Err(status)
}

/// Every display has one path for each picture that it could show.
fn connected(paths: &[DISPLAYCONFIG_PATH_INFO]) -> usize {
    let targets = paths.iter().map(|path| &path.targetInfo);
    let targets = targets.filter(|target| target.targetAvailable.as_bool());
    let mut displays: Vec<_> = targets
        .map(|target| {
            (
                target.adapterId.HighPart,
                target.adapterId.LowPart,
                target.id,
            )
        })
        .collect();
    displays.sort_unstable();
    displays.dedup();
    displays.len()
}

fn query() -> Result<Displays, WIN32_ERROR> {
    let (all, _) = paths(QDC_ALL_PATHS)?;
    let (_, current) = paths(QDC_DATABASE_CURRENT)?;
    Ok(Displays {
        connected: connected(&all),
        topology: DisplayTopology::from_id(current),
    })
}

fn set(how: SET_DISPLAY_CONFIG_FLAGS, topology: DisplayTopology) -> WIN32_ERROR {
    // SAFETY: without arrays, Windows takes the arrangement from its own database.
    WIN32_ERROR(unsafe { SetDisplayConfig(None, None, how | topology.flag()) } as u32)
}

// ----- worker -------------------------------------------------------------

/// Changes to `topology`, if there is a second display. It may have been taken away
/// since the user has looked.
fn switch(
    topology: DisplayTopology,
    query: impl Fn() -> Result<Displays, WIN32_ERROR>,
    apply: impl FnOnce(DisplayTopology) -> WIN32_ERROR,
) -> Result<(), Failure> {
    let displays = query().map_err(|error| Failure::Refused(error.0))?;
    if !displays.has_second() {
        return Err(Failure::NoSecondDisplay);
    }
    if displays.topology == Some(topology) {
        return Ok(());
    }
    match apply(topology) {
        ERROR_SUCCESS => Ok(()),
        error => Err(Failure::Refused(error.0)),
    }
}

fn serve(requests: &Requests<DisplayTopology>, board: &Board<Report>) {
    let look = |report: &mut Report| match query() {
        Ok(displays) => report.displays = Some(displays),
        Err(error) => tracing::warn!(?error, "Windows does not tell about the displays"),
    };
    board.write(look);
    while let Some(topology) = requests.next() {
        let switched = switch(topology, query, |topology| set(SDC_APPLY, topology));
        if let Err(failure) = switched {
            tracing::warn!(?failure, ?topology, "the displays stay as they are");
        }
        board.write(|report| {
            look(report);
            report.finished += 1;
            report.failure = switched.err();
        });
    }
}

/// Asks Windows about the displays, and changes them. Windows may need seconds for
/// that, so it happens on a thread. That lives as long as this value.
pub struct DisplaySwitch {
    worker: Worker<DisplayTopology>,
    board: Arc<Board<Report>>,
}

impl DisplaySwitch {
    /// The window is told about every new report with `WM_SYSTEM_CHANGED`.
    pub fn start(window: Option<WindowId>) -> Self {
        let board = Arc::new(Board::new(Report::default(), window));
        let shared = board.clone();
        let worker = Worker::start("displays", move |requests| serve(&requests, &shared));
        Self {
            worker: worker.with_patience(PATIENCE),
            board,
        }
    }

    pub fn request(&self, topology: DisplayTopology) {
        self.worker.send(topology);
    }

    pub fn read(&self) -> Report {
        self.board.read()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::platform::live_test_lock;
    use std::cell::Cell;
    use std::time::Instant;
    use windows::Win32::Devices::Display::{DISPLAYCONFIG_PATH_TARGET_INFO, SDC_VALIDATE};
    use windows::Win32::Foundation::{ERROR_ACCESS_DENIED, ERROR_GEN_FAILURE, LUID};

    #[test]
    fn every_arrangement_of_windows_is_known() {
        for (id, expected) in [
            (DISPLAYCONFIG_TOPOLOGY_INTERNAL, DisplayTopology::Internal),
            (DISPLAYCONFIG_TOPOLOGY_CLONE, DisplayTopology::Clone),
            (DISPLAYCONFIG_TOPOLOGY_EXTEND, DisplayTopology::Extend),
            (DISPLAYCONFIG_TOPOLOGY_EXTERNAL, DisplayTopology::External),
        ] {
            assert_eq!(DisplayTopology::from_id(id), Some(expected));
            assert_eq!(expected.flag().0, id.0 as u32, "both have the same bits");
        }
        for id in [0, 3, 16, -1] {
            let id = DISPLAYCONFIG_TOPOLOGY_ID(id);
            assert_eq!(DisplayTopology::from_id(id), None);
        }
    }

    fn path(adapter: u32, target: u32, is_available: bool) -> DISPLAYCONFIG_PATH_INFO {
        DISPLAYCONFIG_PATH_INFO {
            targetInfo: DISPLAYCONFIG_PATH_TARGET_INFO {
                adapterId: LUID {
                    LowPart: adapter,
                    HighPart: 0,
                },
                id: target,
                targetAvailable: is_available.into(),
                ..Default::default()
            },
            ..Default::default()
        }
    }

    #[test]
    fn a_display_counts_once_and_an_empty_socket_never() {
        assert_eq!(connected(&[]), 0);
        let laptop = [path(1, 7, true), path(1, 7, true), path(1, 8, false)];
        assert_eq!(connected(&laptop), 1);
        assert_eq!(connected(&[path(1, 7, true), path(1, 8, true)]), 2);
        // The numbers of two graphics cards may be the same.
        assert_eq!(connected(&[path(1, 7, true), path(2, 7, true)]), 2);
    }

    fn displays(connected: usize, topology: DisplayTopology) -> Displays {
        Displays {
            connected,
            topology: Some(topology),
        }
    }

    /// The only picture would go out with `External`.
    #[test]
    fn a_single_display_is_never_touched() {
        for topology in DisplayTopology::ALL {
            for connected in [0, 1] {
                let query = || Ok(displays(connected, DisplayTopology::Internal));
                let switched = switch(topology, query, |_| unreachable!());
                assert_eq!(switched, Err(Failure::NoSecondDisplay));
            }
        }
    }

    #[test]
    fn a_second_display_gets_what_was_chosen() {
        let applied = Cell::new(None);
        let query = || Ok(displays(2, DisplayTopology::Extend));
        for topology in DisplayTopology::ALL {
            applied.set(None);
            let switched = switch(topology, query, |topology| {
                applied.set(Some(topology));
                ERROR_SUCCESS
            });
            assert_eq!(switched, Ok(()));
            let is_new = topology != DisplayTopology::Extend;
            assert_eq!(applied.get(), is_new.then_some(topology));
        }
    }

    #[test]
    fn what_windows_refuses_is_reported() {
        let query = || Ok(displays(2, DisplayTopology::Extend));
        let switched = switch(DisplayTopology::Clone, query, |_| ERROR_GEN_FAILURE);
        assert_eq!(switched, Err(Failure::Refused(31)));
        let query = || Err(ERROR_ACCESS_DENIED);
        let switched = switch(DisplayTopology::Clone, query, |_| unreachable!());
        assert_eq!(switched, Err(Failure::Refused(5)), "in a remote session");
    }

    /// Asks Windows whether the arrangement of now is possible. Nothing is applied.
    #[test]
    fn windows_answers_and_understands_the_flags() {
        let _live = live_test_lock();
        let now = query().unwrap();
        assert!(now.connected > 0, "{now:?}");
        let topology = now.topology.unwrap();
        assert_eq!(set(SDC_VALIDATE, topology), ERROR_SUCCESS);
    }

    #[test]
    fn the_thread_reports_and_ends() {
        let _live = live_test_lock();
        let displays = DisplaySwitch::start(None);
        let began = Instant::now();
        while displays.read().displays.is_none() {
            assert!(began.elapsed() < Duration::from_secs(5));
            std::thread::sleep(Duration::from_millis(5));
        }
        let report = displays.read();
        assert_eq!(report.displays, query().ok());
        assert_eq!((report.finished, report.failure), (0, None));
        // What is there already is no change, and a single display stays.
        let now = report.displays.and_then(|now| now.topology).unwrap();
        displays.request(now);
        while displays.read().finished == 0 {
            assert!(began.elapsed() < Duration::from_secs(5));
            std::thread::sleep(Duration::from_millis(5));
        }
        let has_second = report.displays.unwrap().has_second();
        let expected = (!has_second).then_some(Failure::NoSecondDisplay);
        assert_eq!(displays.read().failure, expected);
        let ended = Instant::now();
        drop(displays);
        assert!(ended.elapsed() < Duration::from_secs(1));
    }
}
