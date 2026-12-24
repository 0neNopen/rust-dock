//! The networks nearby, for the Wi-Fi page of the Control Center.
//!
//! Since Windows 11 24H2, an app sees them only while it may know where the PC is.
//! The connection to the WLAN service exists as long as the page is open, and with it
//! goes everything that Windows keeps for this app.

use std::ffi::c_void;
use std::mem::offset_of;
use std::sync::Arc;
use std::time::{Duration, Instant};

use windows::core::{GUID, HSTRING, PCWSTR};
use windows::Win32::Foundation::{ERROR_ACCESS_DENIED, ERROR_SUCCESS, HANDLE, WIN32_ERROR};
use windows::Win32::NetworkManagement::WiFi::{
    dot11_BSS_type_infrastructure, wlan_connection_mode_discovery_unsecure,
    wlan_connection_mode_profile, wlan_interface_state_connected,
    wlan_notification_acm_connection_complete, wlan_notification_acm_connection_start,
    wlan_notification_acm_disconnected, wlan_notification_acm_interface_arrival,
    wlan_notification_acm_interface_removal, wlan_notification_acm_profile_change,
    wlan_notification_acm_scan_complete, wlan_notification_acm_scan_fail,
    wlan_notification_acm_scan_list_refresh, wlan_notification_msm_radio_state_change,
    WlanCloseHandle, WlanConnect, WlanDisconnect, WlanEnumInterfaces, WlanFreeMemory,
    WlanGetAvailableNetworkList, WlanOpenHandle, WlanRegisterNotification, WlanScan, DOT11_SSID,
    L2_NOTIFICATION_DATA, WLAN_AVAILABLE_NETWORK, WLAN_AVAILABLE_NETWORK_CONNECTED,
    WLAN_AVAILABLE_NETWORK_HAS_PROFILE, WLAN_AVAILABLE_NETWORK_LIST,
    WLAN_CONNECTION_NOTIFICATION_DATA, WLAN_CONNECTION_PARAMETERS, WLAN_INTERFACE_INFO,
    WLAN_INTERFACE_INFO_LIST, WLAN_NOTIFICATION_ACM, WLAN_NOTIFICATION_MSM,
    WLAN_NOTIFICATION_SOURCES, WLAN_NOTIFICATION_SOURCE_ACM, WLAN_NOTIFICATION_SOURCE_MSM,
    WLAN_NOTIFICATION_SOURCE_NONE, WLAN_REASON_CODE_SUCCESS,
};

use super::from_wide;
use super::worker::{Board, Outbox, Requests, Wake, Worker};
use crate::core::control_state::signal_from_bars;
use crate::core::events::WindowId;

/// The interface that Windows Vista and everything after it have.
const CLIENT_VERSION: u32 = 2;
/// A search takes at most four seconds, if the driver keeps to the rules.
const SCAN_TIME: Duration = Duration::from_secs(8);
/// Some routers need a while.
const CONNECTION_TIME: Duration = Duration::from_secs(25);
/// How long the dock waits for the thread. Its calls only leave a request behind.
const PATIENCE: Duration = Duration::from_millis(50);

/// The name of a network, as it is sent: up to 32 bytes that need not be text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Ssid {
    length: u8,
    bytes: [u8; 32],
}

impl Ssid {
    /// `None` for a network that hides its name.
    pub fn new(name: &[u8]) -> Option<Self> {
        let mut bytes = [0; 32];
        bytes.get_mut(..name.len())?.copy_from_slice(name);
        let is_hidden = name.iter().all(|byte| *byte == 0);
        (!is_hidden).then_some(Self {
            length: name.len() as u8,
            bytes,
        })
    }

    fn of(ssid: &DOT11_SSID) -> Option<Self> {
        Self::new(ssid.ucSSID.get(..ssid.uSSIDLength as usize)?)
    }

    fn to_windows(self) -> DOT11_SSID {
        DOT11_SSID {
            uSSIDLength: self.length.into(),
            ucSSID: self.bytes,
        }
    }

    pub fn name(&self) -> String {
        String::from_utf8_lossy(&self.bytes[..usize::from(self.length)]).into_owned()
    }
}

/// A network that can be reached from here.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Nearby {
    pub ssid: Ssid,
    pub name: String,
    /// From 1 to 3.
    pub signal: u8,
    pub is_secured: bool,
    pub is_connected: bool,
    /// What Windows has saved for this network goes by this name.
    pub profile: Option<String>,
    /// From 0 to 100.
    pub quality: u32,
}

impl Nearby {
    fn of(entry: &WLAN_AVAILABLE_NETWORK) -> Option<Self> {
        let ssid = Ssid::of(&entry.dot11Ssid)?;
        let has = |flag: u32| entry.dwFlags & flag != 0;
        let quality = entry.wlanSignalQuality.min(100);
        Some(Self {
            ssid,
            name: ssid.name(),
            signal: signal_from_bars((quality / 20 + 1) as u8),
            is_secured: entry.bSecurityEnabled.as_bool(),
            is_connected: has(WLAN_AVAILABLE_NETWORK_CONNECTED),
            profile: has(WLAN_AVAILABLE_NETWORK_HAS_PROFILE)
                .then(|| from_wide(&entry.strProfileName)),
            quality,
        })
    }

    /// Adds what another entry says about the same network.
    fn merge(&mut self, other: Self) {
        if self.profile.is_none() || other.is_connected {
            self.profile = other.profile.or(self.profile.take());
        }
        self.is_connected |= other.is_connected;
        // Anybody can give an open network the name of a secured one.
        self.is_secured |= other.is_secured;
        self.quality = self.quality.max(other.quality);
        self.signal = self.signal.max(other.signal);
    }

    /// Whether a connection needs something that only the user knows.
    pub fn needs_password(&self) -> bool {
        self.is_secured && self.profile.is_none()
    }
}

/// Every network once, in the order of the page. Windows lists a network once for each
/// of its profiles, and once more for itself.
fn nearby(entries: &[WLAN_AVAILABLE_NETWORK]) -> Vec<Nearby> {
    let mut networks: Vec<Nearby> = Vec::new();
    for entry in entries.iter().filter_map(Nearby::of) {
        match networks.iter_mut().find(|known| known.ssid == entry.ssid) {
            Some(known) => known.merge(entry),
            None => networks.push(entry),
        }
    }
    networks.sort_by(|a, b| {
        let rank = |network: &Nearby| {
            let is_saved = network.profile.is_some();
            (network.is_connected, is_saved, network.quality)
        };
        rank(b).cmp(&rank(a)).then_with(|| a.name.cmp(&b.name))
    });
    networks
}

/// The networks, or why there are none.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum Networks {
    /// Windows has not answered yet.
    #[default]
    Unknown,
    /// Apps may not know where the PC is, and these networks would tell them.
    Hidden,
    /// There is no adapter, or its service does not run.
    NoAdapter,
    Found(Vec<Nearby>),
}

/// What goes on right now.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Activity {
    pub is_scanning: bool,
    pub connecting: Option<Ssid>,
    /// The last network that the user asked for in vain.
    pub failed: Option<Ssid>,
}

/// Everything that the page shows.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Report {
    pub networks: Networks,
    pub activity: Activity,
}

// ----- what goes on -------------------------------------------------------

/// What Windows tells while the page is open.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Notice {
    /// The list of networks is another one.
    Changed,
    RadioChanged,
    Scanned,
    Connecting(Ssid),
    /// An attempt to connect is over.
    Connected {
        ssid: Ssid,
        is_successful: bool,
    },
}

impl Notice {
    #[allow(non_upper_case_globals)] // They are named as in the headers of Windows.
    fn of(data: &L2_NOTIFICATION_DATA) -> Option<Self> {
        let code = data.NotificationCode as i32;
        if data.NotificationSource == WLAN_NOTIFICATION_SOURCE_MSM {
            let is_radio = WLAN_NOTIFICATION_MSM(code) == wlan_notification_msm_radio_state_change;
            return is_radio.then_some(Self::RadioChanged);
        }
        if data.NotificationSource != WLAN_NOTIFICATION_SOURCE_ACM {
            return None;
        }
        let connection = || {
            /// What follows is a text of any length.
            const FIXED: usize = offset_of!(WLAN_CONNECTION_NOTIFICATION_DATA, strProfileXml);
            let details = data.pData.cast::<WLAN_CONNECTION_NOTIFICATION_DATA>();
            if details.is_null() || (data.dwDataSize as usize) < FIXED {
                return None;
            }
            // SAFETY: Windows passes this structure with these codes, and both fields
            // are in the part that was just measured.
            let (name, reason) = unsafe {
                (
                    (&raw const (*details).dot11Ssid).read_unaligned(),
                    (&raw const (*details).wlanReasonCode).read_unaligned(),
                )
            };
            Some((Ssid::of(&name)?, reason == WLAN_REASON_CODE_SUCCESS))
        };
        match WLAN_NOTIFICATION_ACM(code) {
            wlan_notification_acm_scan_complete | wlan_notification_acm_scan_fail => {
                Some(Self::Scanned)
            }
            wlan_notification_acm_connection_start => {
                connection().map(|(ssid, _)| Self::Connecting(ssid))
            }
            wlan_notification_acm_connection_complete => {
                connection().map(|(ssid, is_successful)| Self::Connected {
                    ssid,
                    is_successful,
                })
            }
            wlan_notification_acm_disconnected
            | wlan_notification_acm_interface_arrival
            | wlan_notification_acm_interface_removal
            | wlan_notification_acm_profile_change
            | wlan_notification_acm_scan_list_refresh => Some(Self::Changed),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct Attempt {
    ssid: Ssid,
    until: Instant,
    /// By the user. Windows also connects on its own.
    is_asked: bool,
}

/// What Windows was asked for, and until when an answer is expected.
#[derive(Debug, Default)]
struct Pending {
    scan: Option<Instant>,
    connection: Option<Attempt>,
    failed: Option<Ssid>,
}

impl Pending {
    fn scan_started(&mut self, now: Instant) {
        self.scan = Some(now + SCAN_TIME);
    }

    fn connection_asked(&mut self, ssid: Ssid, now: Instant) {
        self.failed = None;
        self.connection = Some(Attempt {
            ssid,
            until: now + CONNECTION_TIME,
            is_asked: true,
        });
    }

    fn connection_ended(&mut self, is_successful: bool) {
        let attempt = self.connection.take();
        if let Some(attempt) = attempt.filter(|attempt| attempt.is_asked && !is_successful) {
            self.failed = Some(attempt.ssid);
        }
    }

    fn notice(&mut self, notice: Notice, now: Instant) {
        match notice {
            Notice::Changed | Notice::RadioChanged => {}
            Notice::Scanned => self.scan = None,
            Notice::Connecting(ssid) => {
                let is_asked = |attempt: &Attempt| attempt.is_asked;
                if !self.connection.as_ref().is_some_and(is_asked) {
                    self.connection = Some(Attempt {
                        ssid,
                        until: now + CONNECTION_TIME,
                        is_asked: false,
                    });
                }
            }
            Notice::Connected {
                ssid,
                is_successful,
            } => {
                if self.connection.is_some_and(|attempt| attempt.ssid == ssid) {
                    self.connection_ended(is_successful);
                }
                if is_successful && self.failed == Some(ssid) {
                    self.failed = None;
                }
            }
        }
    }

    /// Gives up what takes too long.
    fn expire(&mut self, now: Instant) {
        self.scan = self.scan.filter(|until| now < *until);
        if self.connection.is_some_and(|attempt| now >= attempt.until) {
            self.connection_ended(false);
        }
    }

    fn deadline(&self) -> Option<Instant> {
        let connection = self.connection.map(|attempt| attempt.until);
        self.scan.into_iter().chain(connection).min()
    }

    fn activity(&self) -> Activity {
        Activity {
            is_scanning: self.scan.is_some(),
            connecting: self.connection.map(|attempt| attempt.ssid),
            failed: self.failed,
        }
    }
}

// ----- Windows ------------------------------------------------------------

/// Memory of the WLAN service.
struct Owned<T>(*mut T);

impl<T> Drop for Owned<T> {
    fn drop(&mut self) {
        // SAFETY: the service allocated it, and nothing refers to it any more.
        unsafe { WlanFreeMemory(self.0.cast()) };
    }
}

fn check(status: u32) -> Result<(), WIN32_ERROR> {
    match WIN32_ERROR(status) {
        ERROR_SUCCESS => Ok(()),
        error => Err(error),
    }
}

/// A connection to the WLAN service, which reports to the worker until it is closed.
struct Client {
    handle: HANDLE,
    /// The callback refers to it, so it is dropped after the handle was closed.
    _outbox: Box<Outbox<Request>>,
}

unsafe extern "system" fn on_notification(data: *mut L2_NOTIFICATION_DATA, context: *mut c_void) {
    // SAFETY: Windows passes valid data. The context is the outbox of the client, which
    // lives until this function cannot be called any more.
    let (data, outbox) = unsafe { (data.as_ref(), context.cast::<Outbox<Request>>().as_ref()) };
    let notice = data.and_then(Notice::of);
    if let (Some(notice), Some(outbox)) = (notice, outbox) {
        outbox.send(Request::Notice(notice));
    }
}

impl Client {
    fn open(outbox: Outbox<Request>) -> Result<Self, WIN32_ERROR> {
        let (mut version, mut handle) = (0, HANDLE::default());
        // SAFETY: valid out pointers.
        check(unsafe { WlanOpenHandle(CLIENT_VERSION, None, &mut version, &mut handle) })?;
        let client = Self {
            handle,
            _outbox: Box::new(outbox),
        };
        let sources = WLAN_NOTIFICATION_SOURCE_ACM.0 | WLAN_NOTIFICATION_SOURCE_MSM.0;
        client.listen(WLAN_NOTIFICATION_SOURCES(sources))?;
        Ok(client)
    }

    fn listen(&self, sources: WLAN_NOTIFICATION_SOURCES) -> Result<(), WIN32_ERROR> {
        let context: *const Outbox<Request> = &*self._outbox;
        let callback = (sources != WLAN_NOTIFICATION_SOURCE_NONE).then_some(on_notification as _);
        // SAFETY: the handle is open, and the context lives longer than it.
        check(unsafe {
            WlanRegisterNotification(
                self.handle,
                sources,
                true,
                callback,
                Some(context.cast()),
                None,
                None,
            )
        })
    }

    /// The adapter that is in use, or else the first one. It stays the one that it was
    /// before, as long as that is there.
    fn adapter(&self, before: Option<GUID>) -> Result<Option<GUID>, WIN32_ERROR> {
        let mut list: *mut WLAN_INTERFACE_INFO_LIST = std::ptr::null_mut();
        // SAFETY: valid out pointer.
        check(unsafe { WlanEnumInterfaces(self.handle, None, &mut list) })?;
        let list = Owned(list);
        // SAFETY: the list has as many entries as it says, one behind the other.
        let adapters = unsafe {
            let first = (&raw const (*list.0).InterfaceInfo).cast::<WLAN_INTERFACE_INFO>();
            std::slice::from_raw_parts(first, (*list.0).dwNumberOfItems as usize)
        };
        Ok(choose_adapter(adapters, before))
    }

    fn networks(&self, adapter: &GUID) -> Result<Vec<Nearby>, WIN32_ERROR> {
        let mut list: *mut WLAN_AVAILABLE_NETWORK_LIST = std::ptr::null_mut();
        // SAFETY: valid pointers.
        check(unsafe { WlanGetAvailableNetworkList(self.handle, adapter, 0, None, &mut list) })?;
        let list = Owned(list);
        // SAFETY: the list has as many entries as it says, one behind the other.
        let entries = unsafe {
            let first = (&raw const (*list.0).Network).cast::<WLAN_AVAILABLE_NETWORK>();
            std::slice::from_raw_parts(first, (*list.0).dwNumberOfItems as usize)
        };
        Ok(nearby(entries))
    }

    fn scan(&self, adapter: &GUID) -> Result<(), WIN32_ERROR> {
        // SAFETY: plain call. The answer comes as a notice.
        check(unsafe { WlanScan(self.handle, adapter, None, None, None) })
    }

    fn connect(&self, adapter: &GUID, network: &Nearby) -> Result<(), WIN32_ERROR> {
        let mut ssid = network.ssid.to_windows();
        let profile = network.profile.as_deref().map(HSTRING::from);
        let mut how = WLAN_CONNECTION_PARAMETERS {
            dot11BssType: dot11_BSS_type_infrastructure,
            ..Default::default()
        };
        if let Some(profile) = &profile {
            how.wlanConnectionMode = wlan_connection_mode_profile;
            how.strProfile = PCWSTR(profile.as_ptr());
        } else {
            how.wlanConnectionMode = wlan_connection_mode_discovery_unsecure;
            how.pDot11Ssid = &mut ssid;
        }
        // SAFETY: the name and the profile live for the call.
        check(unsafe { WlanConnect(self.handle, adapter, &how, None) })
    }

    fn disconnect(&self, adapter: &GUID) -> Result<(), WIN32_ERROR> {
        // SAFETY: plain call.
        check(unsafe { WlanDisconnect(self.handle, adapter, None) })
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        // Waits for a notice that arrives right now. After it, there is no other one.
        let _ = self.listen(WLAN_NOTIFICATION_SOURCE_NONE);
        // SAFETY: the handle is open, and is not used again.
        unsafe { WlanCloseHandle(self.handle, None) };
    }
}

fn choose_adapter(adapters: &[WLAN_INTERFACE_INFO], before: Option<GUID>) -> Option<GUID> {
    let is_same = |adapter: &&WLAN_INTERFACE_INFO| Some(adapter.InterfaceGuid) == before;
    let is_in_use =
        |adapter: &&WLAN_INTERFACE_INFO| adapter.isState == wlan_interface_state_connected;
    let same = adapters.iter().find(is_same);
    let used = || adapters.iter().find(is_in_use);
    let adapter = same.or_else(used).or(adapters.first())?;
    Some(adapter.InterfaceGuid)
}

// ----- worker -------------------------------------------------------------

#[derive(Debug)]
enum Request {
    Scan,
    Connect(Ssid),
    Disconnect,
    Notice(Notice),
}

struct Session {
    client: Client,
    adapter: Option<GUID>,
    networks: Networks,
    pending: Pending,
}

/// What it means that Windows has answered with this.
fn answer(found: Result<Option<Vec<Nearby>>, WIN32_ERROR>) -> Networks {
    match found {
        Ok(Some(networks)) => Networks::Found(networks),
        Ok(None) => Networks::NoAdapter,
        Err(ERROR_ACCESS_DENIED) => Networks::Hidden,
        Err(error) => {
            // For example while the radio is off. The list comes when it is on.
            tracing::debug!(?error, "no list of networks");
            Networks::Unknown
        }
    }
}

impl Session {
    /// Asks Windows for the list that it has. That takes a few milliseconds.
    fn look(&mut self) {
        let found = self.client.adapter(self.adapter).and_then(|adapter| {
            self.adapter = adapter;
            let networks = adapter.map(|adapter| self.client.networks(&adapter));
            networks.transpose()
        });
        self.networks = answer(found);
    }

    /// Lets the adapter look for networks. That takes seconds.
    fn scan(&mut self) {
        let Some(adapter) = self.adapter.filter(|_| self.pending.scan.is_none()) else {
            return;
        };
        match self.client.scan(&adapter) {
            Ok(()) => self.pending.scan_started(Instant::now()),
            Err(error) => tracing::debug!(?error, "cannot look for networks"),
        }
    }

    fn connect(&mut self, ssid: Ssid) {
        let Networks::Found(networks) = &self.networks else {
            return;
        };
        let network = networks.iter().find(|network| network.ssid == ssid);
        let (Some(network), Some(adapter)) = (network, self.adapter) else {
            return;
        };
        self.pending.connection_asked(ssid, Instant::now());
        if let Err(error) = self.client.connect(&adapter, network) {
            tracing::warn!(?error, "cannot connect to a network");
            self.pending.connection_ended(false);
        }
    }

    fn disconnect(&mut self) {
        let result = self.adapter.map(|adapter| self.client.disconnect(&adapter));
        if let Some(Err(error)) = result {
            tracing::warn!(?error, "cannot leave the network");
        }
    }

    fn handle(&mut self, request: Request) {
        match request {
            Request::Scan => {
                self.look(); // An adapter may have come.
                self.scan();
            }
            Request::Connect(ssid) => self.connect(ssid),
            Request::Disconnect => self.disconnect(),
            Request::Notice(notice) => {
                self.pending.notice(notice, Instant::now());
                self.look();
                if notice == Notice::RadioChanged {
                    self.scan();
                }
            }
        }
    }
}

fn serve(requests: &Requests<Request>, board: &Board<Report>) {
    let client = match Client::open(requests.outbox()) {
        Ok(client) => client,
        Err(error) => {
            tracing::warn!(?error, "no connection to the WLAN service");
            board.write(|report| report.networks = Networks::NoAdapter);
            return;
        }
    };
    let mut session = Session {
        client,
        adapter: None,
        networks: Networks::Unknown,
        pending: Pending::default(),
    };
    session.handle(Request::Scan);
    loop {
        board.write(|report| {
            report.networks.clone_from(&session.networks);
            report.activity = session.pending.activity();
        });
        match requests.next_until(session.pending.deadline()) {
            Wake::Request(request) => session.handle(request),
            Wake::Overdue => session.pending.expire(Instant::now()),
            Wake::End => return,
        }
    }
}

/// Looks for networks, and connects to them, for as long as this value exists.
pub struct WifiScan {
    worker: Worker<Request>,
    board: Arc<Board<Report>>,
}

impl WifiScan {
    /// The window is told about every new report with `WM_SYSTEM_CHANGED`.
    pub fn start(window: Option<WindowId>) -> Self {
        let board = Arc::new(Board::new(Report::default(), window));
        let shared = board.clone();
        let worker = Worker::start("wifi", move |requests| serve(&requests, &shared));
        Self {
            worker: worker.with_patience(PATIENCE),
            board,
        }
    }

    /// Looks again.
    pub fn scan(&self) {
        self.worker.send(Request::Scan);
    }

    /// Connects to a network that is open, or whose password Windows knows.
    pub fn connect(&self, ssid: Ssid) {
        self.worker.send(Request::Connect(ssid));
    }

    pub fn disconnect(&self) {
        self.worker.send(Request::Disconnect);
    }

    pub fn read(&self) -> Report {
        self.board.read()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::platform::live_test_lock;
    use windows::Win32::NetworkManagement::WiFi::{
        wlan_interface_state_disconnected, wlan_notification_acm_connection_attempt_fail,
        wlan_notification_msm_signal_quality_change, WLAN_REASON_CODE_NETWORK_NOT_AVAILABLE,
    };

    fn ssid(name: &str) -> Ssid {
        Ssid::new(name.as_bytes()).unwrap()
    }

    fn raw(name: &[u8]) -> DOT11_SSID {
        let mut ssid = DOT11_SSID {
            uSSIDLength: name.len() as u32,
            ..Default::default()
        };
        ssid.ucSSID[..name.len()].copy_from_slice(name);
        ssid
    }

    fn entry(name: &str, quality: u32) -> WLAN_AVAILABLE_NETWORK {
        WLAN_AVAILABLE_NETWORK {
            dot11Ssid: raw(name.as_bytes()),
            wlanSignalQuality: quality,
            bSecurityEnabled: true.into(),
            ..Default::default()
        }
    }

    fn saved(name: &str, quality: u32) -> WLAN_AVAILABLE_NETWORK {
        let mut entry = entry(name, quality);
        for (place, unit) in entry.strProfileName.iter_mut().zip(name.encode_utf16()) {
            *place = unit;
        }
        entry.dwFlags = WLAN_AVAILABLE_NETWORK_HAS_PROFILE;
        entry
    }

    fn connected(name: &str, quality: u32) -> WLAN_AVAILABLE_NETWORK {
        let mut entry = saved(name, quality);
        entry.dwFlags |= WLAN_AVAILABLE_NETWORK_CONNECTED;
        entry
    }

    fn names(networks: &[Nearby]) -> Vec<&str> {
        networks
            .iter()
            .map(|network| network.name.as_str())
            .collect()
    }

    #[test]
    fn the_name_of_a_network_is_up_to_32_bytes() {
        assert_eq!(ssid("Café 5G").name(), "Café 5G");
        assert_eq!(Ssid::of(&raw(b"Home")), Some(ssid("Home")));
        assert_eq!(Ssid::new(&[b'x'; 32]).unwrap().name(), "x".repeat(32));
        assert_eq!(Ssid::new(&[b'x'; 33]), None);
        // It hides, or sends as many zeros as its name is long.
        assert_eq!(Ssid::new(b""), None);
        assert_eq!(Ssid::new(&[0; 9]), None);
        // Not text, but still a name that can be connected to.
        let strange = Ssid::new(&[b'a', 0xFF, b'b']).unwrap();
        assert_eq!(strange.name(), "a\u{FFFD}b");
        assert_ne!(ssid("home"), ssid("Home"));
        let wrong = DOT11_SSID {
            uSSIDLength: 4000,
            ..Default::default()
        };
        assert_eq!(Ssid::of(&wrong), None);
    }

    #[test]
    fn networks_are_sorted_by_what_the_user_needs_first() {
        let networks = nearby(&[
            entry("Far", 10),
            entry("Near", 95),
            saved("Office", 20),
            connected("Home", 40),
            saved("Phone", 60),
            entry("Beach", 95),
        ]);
        let order = ["Home", "Phone", "Office", "Beach", "Near", "Far"];
        assert_eq!(names(&networks), order);
        assert!(networks[0].is_connected);
        assert!(networks[1..].iter().all(|network| !network.is_connected));
        let saved = networks.iter().map(|network| network.profile.is_some());
        let expected = [true, true, true, false, false, false];
        assert_eq!(saved.collect::<Vec<_>>(), expected);
    }

    /// Windows lists a network once for each of its profiles, and once for itself.
    #[test]
    fn a_network_with_several_entries_is_shown_once() {
        let networks = nearby(&[
            entry("Home", 80),
            connected("Home", 70),
            entry("", 99),
            entry("Home", 30),
            entry("Other", 50),
        ]);
        assert_eq!(names(&networks), ["Home", "Other"]);
        let home = &networks[0];
        assert!(home.is_connected && home.is_secured);
        assert_eq!(home.profile.as_deref(), Some("Home"));
        assert_eq!((home.quality, home.signal), (80, 3), "the strongest one");
        assert!(nearby(&[]).is_empty());
    }

    /// A connection goes through the profile that is in use, whatever its name is.
    #[test]
    fn the_profile_in_use_wins() {
        let mut other = connected("Home", 50);
        for (place, unit) in other.strProfileName.iter_mut().zip("Home 2".encode_utf16()) {
            *place = unit;
        }
        for entries in [[saved("Home", 60), other], [other, saved("Home", 60)]] {
            let networks = nearby(&entries);
            assert_eq!(networks.len(), 1);
            assert_eq!(networks[0].profile.as_deref(), Some("Home 2"));
        }
    }

    /// Anybody can give an open network the name of another one.
    #[test]
    fn an_open_twin_does_not_open_a_secured_network() {
        let mut twin = entry("Bank", 99);
        twin.bSecurityEnabled = false.into();
        for entries in [[twin, entry("Bank", 40)], [entry("Bank", 40), twin]] {
            let networks = nearby(&entries);
            assert!(networks[0].is_secured && networks[0].needs_password());
        }
        let alone = nearby(&[twin]);
        assert!(!alone[0].is_secured && !alone[0].needs_password());
        assert!(!nearby(&[saved("Home", 1)])[0].needs_password());
    }

    #[test]
    fn a_network_in_reach_has_some_signal() {
        let signal = |quality| nearby(&[entry("Home", quality)])[0].signal;
        let steps = [0, 19, 39, 40, 79, 80, 100, 900].map(signal);
        assert_eq!(steps, [1, 1, 1, 2, 2, 3, 3, 3]);
    }

    fn notification(source: u32, code: i32) -> L2_NOTIFICATION_DATA {
        let mut data = L2_NOTIFICATION_DATA {
            NotificationCode: code as u32,
            ..Default::default()
        };
        data.NotificationSource.0 = source;
        data
    }

    #[test]
    fn notices_of_windows_are_understood() {
        let acm = |code| Notice::of(&notification(WLAN_NOTIFICATION_SOURCE_ACM.0, code));
        let msm = |code| Notice::of(&notification(WLAN_NOTIFICATION_SOURCE_MSM.0, code));
        for code in [
            wlan_notification_acm_scan_complete,
            wlan_notification_acm_scan_fail,
        ] {
            assert_eq!(acm(code.0), Some(Notice::Scanned));
        }
        for code in [
            wlan_notification_acm_disconnected,
            wlan_notification_acm_interface_arrival,
            wlan_notification_acm_interface_removal,
            wlan_notification_acm_profile_change,
            wlan_notification_acm_scan_list_refresh,
        ] {
            assert_eq!(acm(code.0), Some(Notice::Changed));
        }
        let radio = wlan_notification_msm_radio_state_change.0;
        assert_eq!(msm(radio), Some(Notice::RadioChanged));
        // It comes many times a minute.
        assert_eq!(msm(wlan_notification_msm_signal_quality_change.0), None);
        assert_eq!(acm(wlan_notification_acm_connection_attempt_fail.0), None);
        assert_eq!(acm(9999), None);
        assert_eq!(Notice::of(&notification(1 << 20, radio)), None);
        // Without the data that belongs to it.
        assert_eq!(acm(wlan_notification_acm_connection_complete.0), None);
    }

    #[test]
    fn a_connection_names_its_network() {
        let about = |code: i32, name: &str, reason: u32| {
            let mut details = WLAN_CONNECTION_NOTIFICATION_DATA {
                dot11Ssid: raw(name.as_bytes()),
                wlanReasonCode: reason,
                ..Default::default()
            };
            let mut data = notification(WLAN_NOTIFICATION_SOURCE_ACM.0, code);
            data.dwDataSize = size_of_val(&details) as u32;
            data.pData = (&raw mut details).cast();
            Notice::of(&data)
        };
        let start = wlan_notification_acm_connection_start.0;
        let end = wlan_notification_acm_connection_complete.0;
        let home = ssid("Home");
        assert_eq!(about(start, "Home", 0), Some(Notice::Connecting(home)));
        for (reason, is_successful) in [
            (WLAN_REASON_CODE_SUCCESS, true),
            (WLAN_REASON_CODE_NETWORK_NOT_AVAILABLE, false),
        ] {
            let expected = Notice::Connected {
                ssid: home,
                is_successful,
            };
            assert_eq!(about(end, "Home", reason), Some(expected));
        }
    }

    const SECOND: Duration = Duration::from_secs(1);

    #[test]
    fn a_search_ends_with_an_answer_or_after_a_while() {
        let start = Instant::now();
        let mut pending = Pending::default();
        assert_eq!(pending.deadline(), None, "nothing to wait for");
        pending.scan_started(start);
        assert!(pending.activity().is_scanning);
        assert_eq!(pending.deadline(), Some(start + SCAN_TIME));
        pending.notice(Notice::Scanned, start + SECOND);
        assert_eq!(pending.activity(), Activity::default());
        assert_eq!(pending.deadline(), None);

        pending.scan_started(start);
        pending.expire(start + SCAN_TIME - SECOND);
        assert!(pending.activity().is_scanning);
        pending.expire(start + SCAN_TIME);
        assert_eq!(pending.activity(), Activity::default());
    }

    #[test]
    fn a_connection_that_was_asked_for_succeeds_or_fails_visibly() {
        let start = Instant::now();
        let home = ssid("Home");
        let ended = |is_successful| Notice::Connected {
            ssid: home,
            is_successful,
        };
        let mut pending = Pending::default();
        pending.connection_asked(home, start);
        assert_eq!(pending.activity().connecting, Some(home));
        // Windows confirms it.
        pending.notice(Notice::Connecting(home), start);
        assert_eq!(pending.activity().connecting, Some(home));
        pending.notice(ended(true), start);
        assert_eq!(pending.activity(), Activity::default());

        let failed = Activity {
            failed: Some(home),
            ..Activity::default()
        };
        pending.connection_asked(home, start);
        pending.notice(ended(false), start);
        assert_eq!(pending.activity(), failed);
        // The next attempt starts without it, and may never end.
        pending.connection_asked(home, start);
        assert_eq!(pending.activity().failed, None);
        assert_eq!(pending.deadline(), Some(start + CONNECTION_TIME));
        pending.expire(start + CONNECTION_TIME);
        assert_eq!(pending.activity(), failed);
    }

    /// Windows gives up the old network while it connects to the new one.
    #[test]
    fn what_windows_does_on_its_own_is_no_failure_of_the_user() {
        let start = Instant::now();
        let (home, cafe) = (ssid("Home"), ssid("Cafe"));
        let mut pending = Pending::default();
        pending.notice(Notice::Connecting(home), start);
        assert_eq!(pending.activity().connecting, Some(home));
        let ended = |ssid, is_successful| Notice::Connected {
            ssid,
            is_successful,
        };
        pending.notice(ended(home, false), start);
        assert_eq!(pending.activity(), Activity::default());

        pending.connection_asked(cafe, start);
        pending.notice(ended(home, false), start);
        let activity = pending.activity();
        assert_eq!((activity.connecting, activity.failed), (Some(cafe), None));
        // It goes back to the old one after that failed.
        pending.notice(ended(cafe, false), start);
        pending.notice(Notice::Connecting(home), start);
        pending.notice(ended(home, true), start);
        let activity = pending.activity();
        assert_eq!((activity.connecting, activity.failed), (None, Some(cafe)));
        // Until that one works.
        pending.notice(ended(cafe, true), start);
        assert_eq!(pending.activity(), Activity::default());
    }

    #[test]
    fn the_first_deadline_comes_first() {
        let start = Instant::now();
        let mut pending = Pending::default();
        pending.connection_asked(ssid("Home"), start);
        pending.scan_started(start);
        assert_eq!(pending.deadline(), Some(start + SCAN_TIME));
        pending.expire(start + SCAN_TIME);
        assert_eq!(pending.deadline(), Some(start + CONNECTION_TIME));
    }

    #[test]
    fn the_adapter_in_use_is_chosen_and_kept() {
        let adapter = |id: u128, state| WLAN_INTERFACE_INFO {
            InterfaceGuid: GUID::from_u128(id),
            isState: state,
            ..Default::default()
        };
        let (on, off) = (
            wlan_interface_state_connected,
            wlan_interface_state_disconnected,
        );
        let id = |id: u128| Some(GUID::from_u128(id));
        assert_eq!(choose_adapter(&[], None), None);
        assert_eq!(choose_adapter(&[], id(1)), None);
        let both = [adapter(1, off), adapter(2, on)];
        assert_eq!(choose_adapter(&both, None), id(2));
        assert_eq!(choose_adapter(&both, id(1)), id(1), "not another one");
        assert_eq!(choose_adapter(&both, id(9)), id(2), "it was unplugged");
        assert_eq!(choose_adapter(&both[..1], None), id(1));
    }

    #[test]
    fn every_answer_of_windows_has_a_meaning() {
        assert_eq!(answer(Ok(None)), Networks::NoAdapter);
        assert_eq!(answer(Ok(Some(vec![]))), Networks::Found(vec![]));
        assert_eq!(answer(Err(ERROR_ACCESS_DENIED)), Networks::Hidden);
        // As while the radio is off. There may be a list later.
        let radio_is_off = WIN32_ERROR(0x8034_2002);
        assert_eq!(answer(Err(radio_is_off)), Networks::Unknown);
    }

    /// Whatever adapter this PC has. It connects to nothing.
    #[test]
    fn the_worker_ends_promptly() {
        let _live = live_test_lock();
        let start = Instant::now();
        let scan = WifiScan::start(None);
        // There is no list while the radio is off.
        while scan.read().networks == Networks::Unknown && start.elapsed() < 2 * SECOND {
            std::thread::sleep(Duration::from_millis(5));
        }
        // A name that is not in the list changes nothing.
        scan.connect(ssid("\u{1}no such network\u{1}"));
        scan.scan();
        let start = Instant::now();
        drop(scan);
        assert!(start.elapsed() < SECOND);
    }
}
