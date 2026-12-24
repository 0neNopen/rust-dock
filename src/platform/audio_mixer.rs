//! The outputs of this PC and the volume of each app, for the Sound page of the Control
//! Center.
//!
//! The thread sleeps until Windows reports something or the user changes something. It
//! exists as long as the page is open, and with it everything that it holds.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use windows::core::{Interface, Result, GUID, PCWSTR};
use windows::Win32::Devices::FunctionDiscovery::{
    PKEY_DeviceInterface_FriendlyName, PKEY_Device_DeviceDesc,
};
use windows::Win32::Foundation::{E_FAIL, PROPERTYKEY, S_OK};
use windows::Win32::Media::Audio::{
    eCommunications, eConsole, eMultimedia, eRender, AudioSessionStateActive,
    AudioSessionStateExpired, DigitalAudioDisplayDevice, ERole, EndpointFormFactor, Handset,
    Headphones, Headset, IAudioSessionControl2, IAudioSessionEvents, IAudioSessionManager2,
    IAudioSessionNotification, IMMDevice, IMMDeviceEnumerator, IMMNotificationClient,
    ISimpleAudioVolume, MMDeviceEnumerator, PKEY_AudioEndpoint_FormFactor, DEVICE_STATE_ACTIVE,
};
use windows::Win32::System::Com::StructuredStorage::{
    PropVariantToStringAlloc, PropVariantToUInt32,
};
use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_ALL, STGM_READ};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::Threading::GetCurrentProcessId;
use windows::Win32::UI::Shell::PropertiesSystem::IPropertyStore;

use self::policy::IPolicyConfig;
use super::audio_events::{AudioEvent, AudioWatch, OWN_CHANGE};
use super::win_tracker::{app_of_process, lookup_app_name, take_shell_string};
use super::worker::{Board, Outbox, Requests, Worker};
use super::{from_wide, wide, OwnedHandle};
use crate::core::events::WindowId;
use crate::core::mixer_state::{
    AppVolume, IconSource, MixerChange, Output, OutputKind, Report, Roster,
};
use crate::dock_store::app_key;

/// An app that starts to play causes several events.
const SETTLE: Duration = Duration::from_millis(10);
/// How long the dock waits for the thread.
const PATIENCE: Duration = Duration::from_millis(50);
/// The browser inside of other apps. They play their sound through it.
const WEB_VIEW: &str = "msedgewebview2.exe";

#[derive(Debug, Clone, Copy, PartialEq)]
enum Request {
    /// Carry out a change with this number.
    Change(u64, MixerChange),
    /// Look at what may have changed.
    Heard(AudioEvent),
}

// ----- outputs ------------------------------------------------------------

#[allow(non_snake_case, dead_code)] // Named as in Windows, and only one is used.
mod policy {
    use windows::core::{interface, IUnknown, IUnknown_Vtbl, HRESULT, PCWSTR};
    use windows::Win32::Media::Audio::ERole;

    /// What Windows itself uses to change the output. There is no documented way, and
    /// every app that can do it calls this. Only the last method has its parameters,
    /// because the others are never called. A Windows without this interface returns an
    /// error for its identifier.
    #[interface("f8679f50-850a-41cf-9c72-430f290290c8")]
    pub unsafe trait IPolicyConfig: IUnknown {
        unsafe fn GetMixFormat(&self) -> HRESULT;
        unsafe fn GetDeviceFormat(&self) -> HRESULT;
        unsafe fn ResetDeviceFormat(&self) -> HRESULT;
        unsafe fn SetDeviceFormat(&self) -> HRESULT;
        unsafe fn GetProcessingPeriod(&self) -> HRESULT;
        unsafe fn SetProcessingPeriod(&self) -> HRESULT;
        unsafe fn GetShareMode(&self) -> HRESULT;
        unsafe fn SetShareMode(&self) -> HRESULT;
        unsafe fn GetPropertyValue(&self) -> HRESULT;
        unsafe fn SetPropertyValue(&self) -> HRESULT;
        pub unsafe fn SetDefaultEndpoint(&self, device: PCWSTR, role: ERole) -> HRESULT;
    }
}

/// `CPolicyConfigClient`.
const POLICY_CONFIG: GUID = GUID::from_u128(0x870af99c_171d_4f9e_af0d_e63df40c2bc9);

/// The name of a device that Windows gives it, such as `{0.0.0.00000000}.{…}`.
fn device_name(device: &IMMDevice) -> Result<String> {
    // SAFETY: a COM call. The caller owns the string.
    unsafe { Ok(take_shell_string(device.GetId()?)) }
}

fn default_device(devices: &IMMDeviceEnumerator, role: ERole) -> Option<String> {
    // SAFETY: a COM call.
    let device = unsafe { devices.GetDefaultAudioEndpoint(eRender, role) }.ok()?;
    device_name(&device).ok()
}

/// Plays everything on another device. Calls keep a device of their own, if the user
/// has chosen one for them.
fn use_device(devices: &IMMDeviceEnumerator, name: &str) -> Result<()> {
    let has_own_calls =
        default_device(devices, eCommunications) != default_device(devices, eConsole);
    let roles = [eConsole, eMultimedia, eCommunications];
    let roles = &roles[..if has_own_calls { 2 } else { 3 }];
    let name = wide(name);
    // SAFETY: the name is NUL-terminated and lives for the calls.
    unsafe {
        let policy: IPolicyConfig = CoCreateInstance(&POLICY_CONFIG, None, CLSCTX_ALL)?;
        let set = |role: &ERole| policy.SetDefaultEndpoint(PCWSTR(name.as_ptr()), *role).ok();
        roles.iter().try_for_each(set)
    }
}

fn kind_of(form: EndpointFormFactor) -> OutputKind {
    #[allow(non_upper_case_globals)] // They are named as in the headers of Windows.
    match form {
        Headphones | Headset | Handset => OutputKind::Headphones,
        DigitalAudioDisplayDevice => OutputKind::Display,
        _ => OutputKind::Speakers,
    }
}

/// What a device is called: its name, and the name of the hardware behind it.
fn describe(device: &IMMDevice) -> Result<(String, String, OutputKind)> {
    // SAFETY: COM calls. The property store owns its values, and the strings are freed.
    unsafe {
        let store: IPropertyStore = device.OpenPropertyStore(STGM_READ)?;
        let text = |key: &PROPERTYKEY| -> String {
            let value = store.GetValue(key);
            let text = value.and_then(|value| PropVariantToStringAlloc(&value));
            text.map(|text| take_shell_string(text)).unwrap_or_default()
        };
        let form = store.GetValue(&PKEY_AudioEndpoint_FormFactor);
        let form = form.and_then(|value| PropVariantToUInt32(&value));
        let form = EndpointFormFactor(form.unwrap_or_default() as i32);
        let name = text(&PKEY_Device_DeviceDesc);
        let detail = text(&PKEY_DeviceInterface_FriendlyName);
        Ok((name, detail, kind_of(form)))
    }
}

// ----- apps ---------------------------------------------------------------

/// The part of an app that plays on one device. An app can have several of them.
struct Session {
    /// The number of the app.
    app: u32,
    control: IAudioSessionControl2,
    volume: ISimpleAudioVolume,
    watch: IAudioSessionEvents,
}

impl Session {
    fn read(&self) -> Result<(f32, bool)> {
        // SAFETY: COM calls.
        unsafe {
            Ok((
                self.volume.GetMasterVolume()?,
                self.volume.GetMute()?.as_bool(),
            ))
        }
    }

    fn set(&self, level: Option<f32>, is_muted: bool) -> Result<()> {
        // SAFETY: COM calls. The context lives for them.
        unsafe {
            if let Some(level) = level {
                self.volume
                    .SetMasterVolume(level.clamp(0.0, 1.0), &OWN_CHANGE)?;
            }
            self.volume.SetMute(is_muted, &OWN_CHANGE)
        }
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        // SAFETY: it was registered when the session was found.
        unsafe {
            let _ = self.control.UnregisterAudioSessionNotification(&self.watch);
        }
    }
}

/// The output in use, with everything that plays on it.
struct Endpoint {
    /// Dropped first: a session refers to its manager.
    sessions: Vec<Session>,
    manager: IAudioSessionManager2,
    watch: IAudioSessionNotification,
}

impl Endpoint {
    fn open(devices: &IMMDeviceEnumerator, watch: IAudioSessionNotification) -> Result<Self> {
        // SAFETY: COM calls.
        unsafe {
            let device = devices.GetDefaultAudioEndpoint(eRender, eConsole)?;
            let manager: IAudioSessionManager2 = device.Activate(CLSCTX_ALL, None)?;
            manager.RegisterSessionNotification(&watch)?;
            Ok(Self {
                sessions: Vec::new(),
                manager,
                watch,
            })
        }
    }
}

impl Drop for Endpoint {
    fn drop(&mut self) {
        self.sessions.clear();
        // SAFETY: registered in `open`.
        unsafe {
            let _ = self.manager.UnregisterSessionNotification(&self.watch);
        }
    }
}

/// The process that a sound belongs to: the app around a browser that plays for it.
fn host_of(pid: u32, processes: &HashMap<u32, (u32, String)>) -> u32 {
    const DEEP: usize = 8;
    let mut host = pid;
    for _ in 0..DEEP {
        match processes.get(&host) {
            Some((parent, name)) if name == WEB_VIEW => host = *parent,
            Some(_) => return host,
            None => break,
        }
    }
    pid
}

/// The parent and the file name of every process.
fn processes() -> HashMap<u32, (u32, String)> {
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

/// Drivers and services of Windows open an output and may never play on it. Whoever
/// wants to turn down an app does not look for them.
fn is_background(path: &str, is_playing: bool, windows: &str) -> bool {
    let (path, windows) = (path.to_lowercase(), windows.to_lowercase());
    let rest = path.strip_prefix(&windows).filter(|_| !windows.is_empty());
    !is_playing && rest.is_some_and(|rest| rest.starts_with('\\'))
}

/// An app that has been seen.
struct App {
    name: String,
    icon: Option<IconSource>,
}

/// How loud the parts of an app are together. The loudest one counts, and it is silent
/// only if all of them are.
fn together(parts: impl Iterator<Item = (f32, bool)>) -> Option<(f32, bool)> {
    parts.reduce(|(level, is_muted), (other, other_muted)| {
        (level.max(other), is_muted && other_muted)
    })
}

/// Of apps that are seen at the same time, those that play come first.
fn sort_new(apps: &mut [(String, String, bool)]) {
    apps.sort_by(|(_, a, a_plays), (_, b, b_plays)| {
        let by_name = || a.to_lowercase().cmp(&b.to_lowercase());
        b_plays.cmp(a_plays).then_with(by_name)
    });
}

struct Mixer {
    endpoint: Option<Endpoint>,
    devices: IMMDeviceEnumerator,
    outbox: Outbox<Request>,
    device_numbers: Roster,
    app_numbers: Roster,
    /// By the keys in `app_numbers`. Looking them up takes time.
    apps: HashMap<String, App>,
}

/// The key of the sounds of Windows. No path is like this.
const SYSTEM_SOUNDS: &str = "\0system";

impl Mixer {
    fn open_endpoint(&mut self) {
        self.endpoint = None;
        let watch = AudioWatch::new(self.outbox.clone(), Request::Heard).into();
        self.endpoint = Endpoint::open(&self.devices, watch)
            .map_err(|error| tracing::debug!(%error, "no audio output"))
            .ok();
    }

    fn outputs(&mut self) -> Result<Vec<Output>> {
        let current = default_device(&self.devices, eConsole);
        // SAFETY: COM calls.
        unsafe {
            let found = self
                .devices
                .EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE)?;
            let devices = (0..found.GetCount()?).filter_map(|index| found.Item(index).ok());
            let mut outputs = Vec::new();
            for device in devices {
                let device_name = device_name(&device)?;
                let (name, detail, kind) = describe(&device)?;
                outputs.push(Output {
                    id: self.device_numbers.number(&device_name),
                    name,
                    detail,
                    kind,
                    is_default: current.as_deref() == Some(&*device_name),
                });
            }
            Ok(outputs)
        }
    }

    /// The key of the app that a session belongs to.
    fn app_of(&mut self, control: &IAudioSessionControl2) -> Option<String> {
        // SAFETY: COM calls, and one without preconditions.
        let (is_system, pid, own) = unsafe {
            (
                control.IsSystemSoundsSession() == S_OK,
                control.GetProcessId(),
                GetCurrentProcessId(),
            )
        };
        if is_system {
            let app = || App {
                name: "System sounds".to_owned(),
                icon: None,
            };
            self.apps
                .entry(SYSTEM_SOUNDS.to_owned())
                .or_insert_with(app);
            return Some(SYSTEM_SOUNDS.to_owned());
        }
        // The dock itself listens to the output for its wave.
        let pid = pid.ok().filter(|pid| *pid != 0 && *pid != own)?;
        let (mut path, mut aumid) = app_of_process(pid)?;
        if super::file_name_lower(&path) == WEB_VIEW {
            if let Some(host) = app_of_process(host_of(pid, &processes())) {
                (path, aumid) = host;
            }
        }
        let key = app_key(&path, aumid.as_deref());
        self.apps.entry(key.clone()).or_insert_with(|| App {
            name: lookup_app_name(&path, aumid.as_deref()),
            icon: Some(IconSource {
                key: key.clone(),
                path,
                aumid,
            }),
        });
        Some(key)
    }

    /// Finds everything that plays, or that could go on.
    fn look_at_apps(&mut self) {
        let Some(mut endpoint) = self.endpoint.take() else {
            return;
        };
        endpoint.sessions.clear();
        let watch: IAudioSessionEvents =
            AudioWatch::new(self.outbox.clone(), Request::Heard).into();
        // SAFETY: COM calls.
        let controls = unsafe {
            endpoint.manager.GetSessionEnumerator().and_then(|list| {
                let controls = (0..list.GetCount()?).map(|index| list.GetSession(index)?.cast());
                Ok(controls.collect::<Vec<Result<IAudioSessionControl2>>>())
            })
        };
        let windows = std::env::var("WINDIR").unwrap_or_default();
        let mut found = Vec::new();
        for control in controls.unwrap_or_default().into_iter().flatten() {
            // SAFETY: a COM call.
            let state = unsafe { control.GetState() }.unwrap_or(AudioSessionStateExpired);
            if state == AudioSessionStateExpired {
                continue;
            }
            let is_playing = state == AudioSessionStateActive;
            let Some(key) = self.app_of(&control) else {
                continue;
            };
            let icon = self.apps[&key].icon.as_ref();
            let is_quiet = |icon: &IconSource| is_background(&icon.path, is_playing, &windows);
            // What was listed once stays, or it would jump away between two songs.
            if self.app_numbers.is_known(&key) || !icon.is_some_and(is_quiet) {
                found.push((key, control, is_playing));
            }
        }
        let is_known = |key: &str| self.app_numbers.is_known(key);
        let new = found.iter().filter(|(key, ..)| !is_known(key));
        let mut new: Vec<_> = new
            .map(|(key, _, plays)| (key.clone(), self.apps[key].name.clone(), *plays))
            .collect();
        sort_new(&mut new);
        for (key, ..) in &new {
            self.app_numbers.number(key);
        }
        for (key, control, _) in found {
            let session = control.cast().and_then(|volume| {
                // SAFETY: a COM call. The session is unregistered when it is dropped.
                unsafe { control.RegisterAudioSessionNotification(&watch)? };
                Ok(Session {
                    app: self.app_numbers.number(&key),
                    control,
                    volume,
                    watch: watch.clone(),
                })
            });
            match session {
                Ok(session) => endpoint.sessions.push(session),
                Err(error) => tracing::debug!(%error, "cannot follow an app"),
            }
        }
        self.endpoint = Some(endpoint);
    }

    fn sessions(&self) -> &[Session] {
        let endpoint = self.endpoint.as_ref();
        endpoint.map_or(&[], |endpoint| &endpoint.sessions)
    }

    /// What the page lists: the apps in the order in which they were seen, and then
    /// Windows itself.
    fn volumes(&self) -> Vec<AppVolume> {
        let sessions = self.sessions();
        let mut ids: Vec<u32> = sessions.iter().map(|session| session.app).collect();
        ids.sort_unstable();
        ids.dedup();
        let volume = |id: u32| {
            let parts = sessions.iter().filter(|session| session.app == id);
            let (level, is_muted) = together(parts.filter_map(|part| part.read().ok()))?;
            let App { name, icon } = self.apps.get(self.app_numbers.name(id)?)?;
            Some(AppVolume {
                id,
                name: name.clone(),
                icon: icon.clone(),
                level,
                is_muted,
            })
        };
        let mut apps: Vec<_> = ids.into_iter().filter_map(volume).collect();
        apps.sort_by_key(|app| app.icon.is_none());
        apps
    }

    fn change(&self, change: MixerChange) -> Result<()> {
        let of = |id: u32| {
            let sessions = self.sessions().iter();
            sessions.filter(move |session| session.app == id)
        };
        match change {
            MixerChange::Level(id, level) => {
                of(id).try_for_each(|session| session.set(Some(level), false))
            }
            MixerChange::Muted(id, is_muted) => {
                of(id).try_for_each(|session| session.set(None, is_muted))
            }
            MixerChange::Output(id) => {
                let name = self.device_numbers.name(id).ok_or(E_FAIL)?;
                use_device(&self.devices, name)
            }
        }
    }
}

/// Leaves out changes that later ones make pointless.
fn latest(batch: Vec<Request>) -> Vec<Request> {
    let mut latest: Vec<Request> = Vec::new();
    for request in batch {
        latest.retain(|old| match (old, &request) {
            (Request::Change(_, old), Request::Change(_, new)) => !old.is_replaced_by(new),
            (old, new) => old != new,
        });
        latest.push(request);
    }
    latest
}

fn serve(requests: &Requests<Request>, board: &Board<Report>) {
    // SAFETY: COM is initialized on this thread.
    let devices = unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) };
    let devices: IMMDeviceEnumerator = match devices {
        Ok(devices) => devices,
        Err(error) => {
            tracing::warn!(%error, "no audio devices");
            board.write(|report| report.sounds.outputs = Some(Vec::new()));
            return;
        }
    };
    let watch: IMMNotificationClient = AudioWatch::new(requests.outbox(), Request::Heard).into();
    // SAFETY: as above. The watch is unregistered below.
    let watching = unsafe { devices.RegisterEndpointNotificationCallback(&watch) };
    let mut mixer = Mixer {
        endpoint: None,
        devices,
        outbox: requests.outbox(),
        device_numbers: Roster::default(),
        app_numbers: Roster::default(),
        apps: HashMap::new(),
    };
    let mut batch = vec![Request::Heard(AudioEvent::Outputs)];
    let mut report = Report::default();
    loop {
        let batch_now = latest(batch);
        let has_heard = |event| batch_now.contains(&Request::Heard(event));
        let has_new_outputs = has_heard(AudioEvent::Outputs);
        for request in &batch_now {
            let Request::Change(number, change) = request else {
                continue;
            };
            report.handled = *number;
            match (mixer.change(*change), change) {
                // Windows says so itself only a moment later.
                (Ok(()), MixerChange::Output(_)) => change.apply_to(&mut report.sounds),
                (Ok(()), _) => {}
                (Err(error), MixerChange::Output(_)) => {
                    tracing::warn!(%error, "cannot change the output");
                    report.refused = *number;
                }
                (Err(error), _) => {
                    tracing::warn!(%error, ?change, "cannot change the volume of an app");
                }
            }
        }
        if has_new_outputs {
            mixer.open_endpoint();
            report.sounds.outputs = Some(mixer.outputs().unwrap_or_default());
        }
        if has_new_outputs || has_heard(AudioEvent::Apps) {
            mixer.look_at_apps();
        }
        report.sounds.apps = mixer.volumes();
        board.write(|shown| shown.clone_from(&report));
        match requests.next_batch(SETTLE) {
            Some(next) => batch = next,
            None => break,
        }
    }
    mixer.endpoint = None;
    if watching.is_ok() {
        // SAFETY: registered above.
        unsafe {
            let _ = mixer.devices.UnregisterEndpointNotificationCallback(&watch);
        }
    }
}

/// Follows the outputs and the apps, and changes them, for as long as this value exists.
pub struct AudioMixer {
    worker: Worker<Request>,
    board: Arc<Board<Report>>,
}

impl AudioMixer {
    /// The window is told about every new report with `WM_SYSTEM_CHANGED`.
    pub fn start(window: Option<WindowId>) -> Self {
        let board = Arc::new(Board::new(Report::default(), window));
        let shared = board.clone();
        let worker = Worker::start("mixer", move |requests| serve(&requests, &shared));
        Self {
            worker: worker.with_patience(PATIENCE),
            board,
        }
    }

    /// Carries out a change with the number of `MixerState::request`.
    pub fn change(&self, number: u64, change: MixerChange) {
        self.worker.send(Request::Change(number, change));
    }

    pub fn read(&self) -> Report {
        self.board.read()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::platform::live_test_lock;
    use std::time::Instant;
    use windows::Win32::Media::Audio::{LineLevel, Speakers, UnknownFormFactor, SPDIF};

    #[test]
    fn outputs_have_the_symbol_of_what_they_are() {
        for form in [Headphones, Headset, Handset] {
            assert_eq!(kind_of(form), OutputKind::Headphones);
        }
        assert_eq!(kind_of(DigitalAudioDisplayDevice), OutputKind::Display);
        for form in [Speakers, LineLevel, SPDIF, UnknownFormFactor] {
            assert_eq!(kind_of(form), OutputKind::Speakers);
        }
    }

    #[test]
    fn an_app_is_as_loud_as_its_loudest_part() {
        assert_eq!(together(std::iter::empty()), None);
        let parts = [(0.2, true), (0.7, false), (0.5, true)];
        assert_eq!(together(parts.into_iter()), Some((0.7, false)));
        let silent = [(0.2, true), (0.7, true)];
        assert_eq!(together(silent.into_iter()), Some((0.7, true)));
    }

    #[test]
    fn what_plays_now_is_listed_first() {
        let app = |name: &str, plays| (name.to_lowercase(), name.to_owned(), plays);
        let mut apps = [app("zebra", true), app("Beta", false), app("alpha", false)];
        sort_new(&mut apps);
        let names: Vec<_> = apps.iter().map(|(_, name, _)| name.as_str()).collect();
        assert_eq!(names, ["zebra", "alpha", "Beta"]);
    }

    #[test]
    fn silent_services_of_windows_are_left_out() {
        let windows = "C:\\WINDOWS";
        let service = "C:\\Windows\\System32\\DriverStore\\service.exe";
        assert!(is_background(service, false, windows));
        assert!(!is_background(service, true, windows), "it can be heard");
        for app in [
            "C:\\Program Files\\Player\\player.exe",
            "C:\\WindowsApps\\player.exe",
            "",
        ] {
            assert!(!is_background(app, false, windows), "{app}");
        }
        assert!(!is_background(service, false, ""), "nobody knows");
    }

    #[test]
    fn a_page_in_a_window_belongs_to_the_app_around_it() {
        let process = |parent: u32, name: &str| (parent, name.to_owned());
        let processes = HashMap::from([
            (10, process(4, "chat.exe")),
            (11, process(10, WEB_VIEW)),
            (12, process(11, WEB_VIEW)),
            (20, process(99, WEB_VIEW)),
            (30, process(4, "player.exe")),
            // Windows uses numbers again, so this may happen.
            (40, process(41, WEB_VIEW)),
            (41, process(40, WEB_VIEW)),
        ]);
        assert_eq!(host_of(12, &processes), 10);
        assert_eq!(host_of(11, &processes), 10);
        assert_eq!(host_of(30, &processes), 30);
        assert_eq!(host_of(20, &processes), 20, "its app has ended");
        assert_eq!(host_of(40, &processes), 40, "a circle ends as well");
        assert_eq!(host_of(77, &processes), 77);
    }

    #[test]
    fn a_drag_leaves_only_its_last_value() {
        let level = |number, app, level| Request::Change(number, MixerChange::Level(app, level));
        let apps = Request::Heard(AudioEvent::Apps);
        let batch = vec![
            level(1, 0, 0.1),
            apps,
            level(2, 1, 0.5),
            level(3, 0, 0.2),
            apps,
            level(4, 0, 0.3),
            Request::Change(5, MixerChange::Muted(0, true)),
        ];
        let expected = [
            level(2, 1, 0.5),
            apps,
            level(4, 0, 0.3),
            Request::Change(5, MixerChange::Muted(0, true)),
        ];
        assert_eq!(latest(batch), expected);
    }

    #[test]
    fn this_process_has_a_parent() {
        // SAFETY: no preconditions.
        let own = unsafe { GetCurrentProcessId() };
        let processes = processes();
        let (parent, name) = &processes[&own];
        assert!(*parent != 0 && name.ends_with(".exe"));
    }

    /// Whatever this PC has. It changes nothing.
    #[test]
    fn the_worker_answers_and_ends_promptly() {
        let _live = live_test_lock();
        let start = Instant::now();
        let mixer = AudioMixer::start(None);
        let sounds = loop {
            let sounds = mixer.read().sounds;
            if sounds.outputs.is_some() {
                break sounds;
            }
            assert!(start.elapsed() < Duration::from_secs(10), "no answer");
            std::thread::sleep(Duration::from_millis(5));
        };
        let outputs = sounds.outputs.unwrap();
        let used = outputs.iter().filter(|output| output.is_default).count();
        assert!(used <= 1 && (used == 1 || sounds.apps.is_empty()));
        for app in &sounds.apps {
            assert!(!app.name.is_empty() && !app.name.to_lowercase().ends_with(".exe"));
            assert!((0.0..=1.0).contains(&app.level));
        }
        // What does not exist is left alone.
        mixer.change(1, MixerChange::Level(999, 0.5));
        while mixer.read().handled < 1 {
            assert!(start.elapsed() < Duration::from_secs(10), "no answer");
            std::thread::sleep(Duration::from_millis(5));
        }
        let start = Instant::now();
        drop(mixer);
        assert!(start.elapsed() < Duration::from_secs(1));
    }
}
