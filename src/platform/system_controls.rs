//! Volume, brightness, Wi-Fi, Bluetooth and power.
//!
//! Every part of Windows that may answer slowly has a thread of its own. The
//! threads write what they find on a common board and wake the dock's window. They
//! sleep until Windows reports something or the user changes something.

use std::marker::PhantomData;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use windows::core::{implement, w, Error, Ref, Result, BSTR, HRESULT, PCWSTR};
use windows::Devices::Radios::{Radio as WindowsRadio, RadioAccessStatus, RadioKind, RadioState};
use windows::Foundation::TypedEventHandler;
use windows::Networking::Connectivity::{
    ConnectionProfile, NetworkConnectivityLevel, NetworkInformation,
    NetworkStatusChangedEventHandler,
};
use windows::Win32::Foundation::{
    E_ACCESSDENIED, E_FAIL, HANDLE, HWND, LPARAM, PROPERTYKEY, WPARAM,
};
use windows::Win32::Media::Audio::Endpoints::{
    IAudioEndpointVolume, IAudioEndpointVolumeCallback, IAudioEndpointVolumeCallback_Impl,
};
use windows::Win32::Media::Audio::{
    eCapture, eConsole, eRender, EDataFlow, ERole, IMMDeviceEnumerator, IMMNotificationClient,
    IMMNotificationClient_Impl, MMDeviceEnumerator, AUDIO_VOLUME_NOTIFICATION_DATA, DEVICE_STATE,
};
use windows::Win32::Security::{
    AdjustTokenPrivileges, LookupPrivilegeValueW, LUID_AND_ATTRIBUTES, SE_PRIVILEGE_ENABLED,
    SE_SHUTDOWN_NAME, TOKEN_ADJUST_PRIVILEGES, TOKEN_PRIVILEGES, TOKEN_QUERY,
};
use windows::Win32::System::Com::{
    CoCreateInstance, CoSetProxyBlanket, CLSCTX_ALL, CLSCTX_INPROC_SERVER, EOAC_NONE,
    RPC_C_AUTHN_LEVEL_CALL, RPC_C_IMP_LEVEL_IMPERSONATE,
};
use windows::Win32::System::Power::{
    GetPwrCapabilities, SetSuspendState, SetThreadExecutionState, ES_CONTINUOUS,
    ES_DISPLAY_REQUIRED, SYSTEM_POWER_CAPABILITIES,
};
use windows::Win32::System::Shutdown::{
    ExitWindowsEx, LockWorkStation, EWX_HYBRID_SHUTDOWN, EWX_LOGOFF, EWX_POWEROFF, EWX_REBOOT,
    EWX_SHUTDOWN, EXIT_WINDOWS_FLAGS, SHTDN_REASON_FLAG_PLANNED,
};
use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::System::Wmi::{
    IWbemCallResult, IWbemClassObject, IWbemLocator, IWbemObjectSink, IWbemObjectSink_Impl,
    IWbemServices, WbemLocator, WBEM_FLAG_CONNECT_USE_MAX_WAIT, WBEM_FLAG_FORWARD_ONLY,
    WBEM_FLAG_RETURN_IMMEDIATELY, WBEM_FLAG_RETURN_WBEM_COMPLETE,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYBD_EVENT_FLAGS,
    KEYEVENTF_KEYUP, VIRTUAL_KEY, VK_B, VK_CONTROL, VK_D, VK_ESCAPE, VK_LCONTROL, VK_LMENU,
    VK_LSHIFT, VK_LWIN, VK_N, VK_OEM_PERIOD, VK_RCONTROL, VK_RETURN, VK_RMENU, VK_RSHIFT, VK_RWIN,
    VK_TAB, VK_V,
};
use windows::Win32::UI::WindowsAndMessaging::{
    FindWindowW, GetForegroundWindow, IsWindowVisible, PostMessageW, SetWindowPos, SC_MONITORPOWER,
    SWP_NOACTIVATE, SWP_NOSIZE, SWP_NOZORDER, WM_SYSCOMMAND,
};

use super::audio_events::OWN_CHANGE;
use super::hand_off::Press;
use super::window::window_rect;
use super::worker::{latest_only, Board, Outbox, Requests, Signal, Worker};
use super::{flyout, hwnd, window_class, OwnedHandle};
use crate::core::control_state::{
    signal_from_bars, Brightness, Change, Handled, Network, Radio, Subsystem, SystemStatus, Volume,
};
use crate::core::events::WindowId;
use crate::core::geometry::RectPx;
use crate::core::osd::{Changes, Source};

/// A radio needs about a second to start.
const RADIO_TIMEOUT: Duration = Duration::from_secs(3);
const RADIO_POLL: Duration = Duration::from_millis(50);
/// Joining a network causes a burst of events.
const NETWORK_SETTLE: Duration = Duration::from_millis(50);
/// A drag moves the brightness slider faster than a display can follow.
const BRIGHTNESS_SETTLE: Duration = Duration::from_millis(30);
const WMI_TIMEOUT_MS: i32 = 2000;
/// WMI needs most of a second to forget a listener. Nobody has to wait for that.
const BRIGHTNESS_PATIENCE: Duration = Duration::from_millis(100);
/// For this long after a change of this dock, Windows may still report what came of it.
const VOLUME_ECHO: Duration = Duration::from_millis(300);
const BRIGHTNESS_ECHO: Duration = Duration::from_secs(1);
const RADIO_ECHO: Duration = Duration::from_secs(3);
/// Lets the hand leave the mouse. Its last movement would wake the PC again.
const SLEEP_DELAY: Duration = Duration::from_millis(400);
/// The taskbar gets the focus after about 15 ms, and is ready for a key soon after.
const TRAY_TIMEOUT: Duration = Duration::from_secs(1);
const TRAY_SETTLE: Duration = Duration::from_millis(60);
/// Clicks that follow each other this quickly are meant as one.
const DOUBLE_CLICK: Duration = Duration::from_millis(400);

#[derive(Debug, Clone, Copy, PartialEq)]
enum Message {
    /// Carry out a change with this number.
    Change(u64, Change),
    /// Look at everything again.
    Refresh,
    /// Nobody is looking. Give back what takes memory.
    Rest,
    /// The default device is another one now.
    DeviceChanged(Flow),
    /// Somebody else has changed the volume of a device, or has muted it.
    VolumeChanged(Flow),
    /// The display has another brightness, whoever has set it.
    BrightnessChanged(f32),
    /// Hear of everything that is changed elsewhere, or do not.
    Listen(bool),
}

/// The direction of the sound.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Flow {
    Speaker,
    Microphone,
}

/// What the workers have found, which changes they have finished, and what was changed
/// elsewhere.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Report {
    pub status: SystemStatus,
    pub handled: Handled,
    pub changes: Changes,
}

impl Board<Report> {
    /// Notes what a subsystem knows after it has finished the change `number`.
    fn report(&self, subsystem: Subsystem, number: u64, note: impl FnOnce(&mut Report)) {
        self.write(|report| {
            note(report);
            report.handled = report.handled.with(subsystem, number);
        });
    }
}

/// When this dock has changed something itself. What Windows reports right after that
/// is no news.
#[derive(Debug, Clone, Copy, Default)]
struct OwnChange(Option<Instant>);

impl OwnChange {
    fn mark(&mut self) {
        self.0 = Some(Instant::now());
    }

    fn echoes(&self, time: Duration) -> bool {
        self.0.is_some_and(|then| then.elapsed() < time)
    }
}

/// The threads behind the Control Center. They end when this is dropped.
pub struct SystemControls {
    /// In the order of `Subsystem`.
    workers: [Worker<Message>; 3],
    board: Arc<Board<Report>>,
    last_number: u64,
    is_listening: bool,
}

impl SystemControls {
    /// `window` receives `WM_SYSTEM_CHANGED` when there is something to `read`.
    pub fn start(window: Option<WindowId>) -> Self {
        let board = Arc::new(Board::new(Report::default(), window));
        let start = |name, serve: fn(&Requests<Message>, &Board<Report>)| {
            let board = board.clone();
            Worker::start(name, move |requests| serve(&requests, &board))
        };
        Self {
            workers: [
                start("audio", serve_audio),
                start("brightness", serve_brightness).with_patience(BRIGHTNESS_PATIENCE),
                start("radios", serve_radios),
            ],
            board,
            last_number: 0,
            is_listening: false,
        }
    }

    /// Whether to hear of the microphone, and of a brightness that is changed elsewhere.
    pub fn listen(&mut self, is_wanted: bool) {
        if std::mem::replace(&mut self.is_listening, is_wanted) != is_wanted {
            let tell = |worker: &Worker<Message>| worker.send(Message::Listen(is_wanted));
            self.workers.iter().for_each(tell);
        }
    }

    /// Returns the number of the change, for `ControlState::request`.
    pub fn change(&mut self, change: Change) -> u64 {
        self.last_number += 1;
        self.workers[change.subsystem() as usize].send(Message::Change(self.last_number, change));
        self.last_number
    }

    /// Looks for changes that Windows does not announce.
    pub fn refresh(&self) {
        self.workers.iter().for_each(|w| w.send(Message::Refresh));
    }

    /// The Control Center was closed.
    pub fn rest(&self) {
        self.workers.iter().for_each(|w| w.send(Message::Rest));
    }

    pub fn read(&self) -> Report {
        self.board.read()
    }
}

impl Drop for SystemControls {
    fn drop(&mut self) {
        // All at once, so that nobody waits for one after the other.
        self.workers.iter().for_each(Worker::stop);
    }
}

fn log_failure(what: &str, result: Result<()>) {
    if let Err(error) = result {
        tracing::warn!(%error, "{what}");
    }
}

// ----- audio --------------------------------------------------------------

/// Watches for another default device, such as headphones.
#[implement(IMMNotificationClient)]
struct DeviceWatch(Outbox<Message>);

impl IMMNotificationClient_Impl for DeviceWatch_Impl {
    fn OnDeviceStateChanged(&self, _: &PCWSTR, _: DEVICE_STATE) -> Result<()> {
        Ok(())
    }
    fn OnDeviceAdded(&self, _: &PCWSTR) -> Result<()> {
        Ok(())
    }
    fn OnDeviceRemoved(&self, _: &PCWSTR) -> Result<()> {
        Ok(())
    }
    fn OnDefaultDeviceChanged(&self, flow: EDataFlow, role: ERole, _: &PCWSTR) -> Result<()> {
        if role == eConsole && [eRender, eCapture].contains(&flow) {
            let is_speaker = flow == eRender;
            let flow = if is_speaker {
                Flow::Speaker
            } else {
                Flow::Microphone
            };
            self.0.send(Message::DeviceChanged(flow));
        }
        Ok(())
    }
    fn OnPropertyValueChanged(&self, _: &PCWSTR, _: &PROPERTYKEY) -> Result<()> {
        Ok(())
    }
}

/// Watches the volume of one device.
#[implement(IAudioEndpointVolumeCallback)]
struct VolumeWatch(Outbox<Message>, Flow);

impl IAudioEndpointVolumeCallback_Impl for VolumeWatch_Impl {
    fn OnNotify(&self, data: *mut AUDIO_VOLUME_NOTIFICATION_DATA) -> Result<()> {
        // SAFETY: valid for the call, and maybe not aligned.
        let context = (!data.is_null())
            .then(|| unsafe { (&raw const (*data).guidEventContext).read_unaligned() });
        let is_own = context == Some(OWN_CHANGE);
        // Many apps move the level of the microphone all the time.
        if !is_own && self.1 == Flow::Speaker {
            flyout::expect();
        }
        // The level in the data can be outdated when it is its turn, so the
        // worker asks for the current one.
        self.0.send(if is_own {
            Message::Refresh
        } else {
            Message::VolumeChanged(self.1)
        });
        Ok(())
    }
}

/// The default device of one direction. A microphone that is only asked for its volume
/// does not record.
struct AudioDevice {
    volume: IAudioEndpointVolume,
    watch: IAudioEndpointVolumeCallback,
}

impl AudioDevice {
    fn open(devices: &IMMDeviceEnumerator, flow: Flow, outbox: Outbox<Message>) -> Result<Self> {
        let direction = match flow {
            Flow::Speaker => eRender,
            Flow::Microphone => eCapture,
        };
        // SAFETY: plain COM calls on a thread that has initialized COM.
        unsafe {
            let device = devices.GetDefaultAudioEndpoint(direction, eConsole)?;
            let volume: IAudioEndpointVolume = device.Activate(CLSCTX_ALL, None)?;
            let watch: IAudioEndpointVolumeCallback = VolumeWatch(outbox, flow).into();
            volume.RegisterControlChangeNotify(&watch)?;
            Ok(Self { volume, watch })
        }
    }

    /// `None` after the device was unplugged.
    fn read(&self) -> Option<Volume> {
        // SAFETY: as above.
        unsafe {
            Some(Volume {
                level: self.volume.GetMasterVolumeLevelScalar().ok()?,
                muted: self.volume.GetMute().ok()?.as_bool(),
            })
        }
    }

    fn set(&self, change: Change) -> Result<()> {
        // SAFETY: as above.
        unsafe {
            let this_dock = &OWN_CHANGE;
            match change {
                Change::Volume(level) => {
                    let level = level.clamp(0.0, 1.0);
                    self.volume.SetMasterVolumeLevelScalar(level, this_dock)?;
                    self.volume.SetMute(false, this_dock)
                }
                Change::Muted(muted) => self.volume.SetMute(muted, this_dock),
                _ => Ok(()),
            }
        }
    }
}

impl Drop for AudioDevice {
    fn drop(&mut self) {
        // SAFETY: registered in `open`.
        unsafe {
            let _ = self.volume.UnregisterControlChangeNotify(&self.watch);
        }
    }
}

fn serve_audio(requests: &Requests<Message>, board: &Board<Report>) {
    // SAFETY: plain COM calls on a thread that has initialized COM.
    let devices = unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) };
    let devices: IMMDeviceEnumerator = match devices {
        Ok(devices) => devices,
        Err(error) => return tracing::warn!(%error, "no audio devices"),
    };
    let watch: IMMNotificationClient = DeviceWatch(requests.outbox()).into();
    // SAFETY: as above. The watch is unregistered below.
    let watching = unsafe { devices.RegisterEndpointNotificationCallback(&watch) };
    let open = |flow| {
        AudioDevice::open(&devices, flow, requests.outbox())
            .map_err(|error| tracing::debug!(%error, ?flow, "no audio device"))
            .ok()
    };

    let mut speaker = open(Flow::Speaker);
    let mut microphone: Option<AudioDevice> = None;
    let mut is_listening = false;
    let mut own = OwnChange::default();
    let mut handled = 0;
    // What was changed elsewhere since the last report.
    let mut changed: Vec<Flow> = Vec::new();
    loop {
        let volume = speaker.as_ref().and_then(AudioDevice::read);
        if volume.is_none() {
            speaker = None; // Its device is gone.
        }
        let recording = microphone.as_ref().and_then(AudioDevice::read);
        if recording.is_none() {
            microphone = None;
        }
        let is_muted = recording.map(|recording| recording.muted);
        board.report(Subsystem::Audio, handled, |report| {
            let Report {
                status, changes, ..
            } = report;
            if changed.contains(&Flow::Speaker) {
                changes.count(Source::Volume);
            }
            // Many apps move the level of the microphone all the time.
            if changed.contains(&Flow::Microphone) && status.microphone != is_muted {
                changes.count(Source::Microphone);
            }
            (status.volume, status.microphone) = (volume, is_muted);
        });
        changed.clear();
        let Some(batch) = requests.next_batch(Duration::ZERO) else {
            break;
        };
        let is_level = |message: &_| matches!(message, Message::Change(_, Change::Volume(_)));
        for message in latest_only(batch, is_level) {
            match message {
                Message::Change(number, change) => {
                    if let Some(speaker) = &speaker {
                        log_failure("cannot change the volume", speaker.set(change));
                    }
                    own.mark();
                    handled = number;
                }
                Message::DeviceChanged(Flow::Speaker) => {
                    drop(speaker.take());
                    speaker = open(Flow::Speaker);
                }
                Message::DeviceChanged(Flow::Microphone) => {
                    drop(microphone.take());
                    microphone = is_listening.then(|| open(Flow::Microphone)).flatten();
                }
                // Some devices answer a change with one of their own.
                Message::VolumeChanged(Flow::Speaker) if own.echoes(VOLUME_ECHO) => {}
                Message::VolumeChanged(flow) => changed.push(flow),
                Message::Listen(is_wanted) => {
                    is_listening = is_wanted;
                    microphone = is_wanted.then(|| open(Flow::Microphone)).flatten();
                }
                Message::Refresh if speaker.is_none() => speaker = open(Flow::Speaker),
                Message::Refresh | Message::Rest | Message::BrightnessChanged(_) => {}
            }
        }
    }
    drop((speaker, microphone));
    if watching.is_ok() {
        // SAFETY: registered above.
        unsafe {
            let _ = devices.UnregisterEndpointNotificationCallback(&watch);
        }
    }
}

// ----- brightness ---------------------------------------------------------

/// The built-in display, through WMI. It is connected only while the Control
/// Center is open, or while somebody wants to hear of every change.
struct Display {
    wmi: IWbemServices,
    /// The object that sets the brightness, and the input that it takes.
    path: BSTR,
    input: IWbemClassObject,
}

impl Display {
    fn connect() -> Result<Self> {
        // From `rpcdce.h`: NTLM, without a separate authorization service.
        const RPC_C_AUTHN_WINNT: u32 = 10;
        const RPC_C_AUTHZ_NONE: u32 = 0;
        // SAFETY: plain COM calls with valid out pointers, on a thread that has
        // initialized COM.
        unsafe {
            let locator: IWbemLocator = CoCreateInstance(&WbemLocator, None, CLSCTX_INPROC_SERVER)?;
            let (space, none) = (BSTR::from("ROOT\\WMI"), BSTR::new());
            let flags = WBEM_FLAG_CONNECT_USE_MAX_WAIT.0;
            let wmi = locator.ConnectServer(&space, &none, &none, &none, flags, &none, None)?;
            CoSetProxyBlanket(
                &wmi,
                RPC_C_AUTHN_WINNT,
                RPC_C_AUTHZ_NONE,
                None,
                RPC_C_AUTHN_LEVEL_CALL,
                RPC_C_IMP_LEVEL_IMPERSONATE,
                None,
                EOAC_NONE,
            )?;
            let query = "SELECT * FROM WmiMonitorBrightnessMethods WHERE Active = TRUE";
            let object = first_row(&wmi, query)?;
            let mut path = VARIANT::default();
            object.Get(w!("__PATH"), 0, &mut path, None, None)?;

            let (mut class, mut input) = (None, None);
            wmi.GetObject(
                &BSTR::from("WmiMonitorBrightnessMethods"),
                WBEM_FLAG_RETURN_WBEM_COMPLETE,
                None,
                Some(&mut class),
                None,
            )?;
            let class: IWbemClassObject = class.ok_or(E_FAIL)?;
            let mut output = None;
            class.GetMethod(w!("WmiSetBrightness"), 0, &mut input, &mut output)?;
            Ok(Self {
                wmi,
                path: BSTR::try_from(&path)?,
                input: input.ok_or(E_FAIL)?,
            })
        }
    }

    fn read(&self) -> Result<f32> {
        let query = "SELECT CurrentBrightness FROM WmiMonitorBrightness WHERE Active = TRUE";
        // SAFETY: as in `connect`.
        unsafe {
            let row = first_row(&self.wmi, query)?;
            let mut percent = VARIANT::default();
            row.Get(w!("CurrentBrightness"), 0, &mut percent, None, None)?;
            Ok((i32::try_from(&percent)? as f32 / 100.0).clamp(0.0, 1.0))
        }
    }

    fn set(&self, level: f32) -> Result<()> {
        let percent = (level.clamp(0.0, 1.0) * 100.0).round() as i32;
        // SAFETY: as in `connect`.
        unsafe {
            let input = self.input.SpawnInstance(0)?;
            input.Put(w!("Timeout"), 0, &VARIANT::from(0), 0)?;
            input.Put(w!("Brightness"), 0, &VARIANT::from(percent), 0)?;
            let mut call: Option<IWbemCallResult> = None;
            self.wmi.ExecMethod(
                &self.path,
                &BSTR::from("WmiSetBrightness"),
                WBEM_FLAG_RETURN_IMMEDIATELY,
                None,
                &input,
                None,
                Some(&mut call),
            )?;
            HRESULT(call.ok_or(E_FAIL)?.GetCallStatus(WMI_TIMEOUT_MS)?).ok()
        }
    }
}

/// Gets every new brightness of the display from WMI.
#[implement(IWbemObjectSink)]
struct BrightnessSink(Outbox<Message>);

impl IWbemObjectSink_Impl for BrightnessSink_Impl {
    fn Indicate(&self, count: i32, events: *const Option<IWbemClassObject>) -> Result<()> {
        if events.is_null() {
            return Ok(());
        }
        flyout::expect();
        // SAFETY: WMI passes `count` events, which are valid for the call.
        let events = unsafe { std::slice::from_raw_parts(events, count.max(0) as usize) };
        for event in events.iter().flatten() {
            let mut percent = VARIANT::default();
            // SAFETY: a valid out pointer.
            unsafe { event.Get(w!("Brightness"), 0, &mut percent, None, None)? };
            let level = i32::try_from(&percent)? as f32 / 100.0;
            self.0
                .send(Message::BrightnessChanged(level.clamp(0.0, 1.0)));
        }
        Ok(())
    }

    fn SetStatus(&self, _: i32, _: HRESULT, _: &BSTR, _: Ref<IWbemClassObject>) -> Result<()> {
        Ok(())
    }
}

/// Listens for as long as it exists. WMI waits for the driver of the display, so nothing
/// runs until the brightness changes.
struct BrightnessWatch {
    wmi: IWbemServices,
    sink: IWbemObjectSink,
}

impl BrightnessWatch {
    fn start(display: &Display, outbox: Outbox<Message>) -> Result<Self> {
        let sink: IWbemObjectSink = BrightnessSink(outbox).into();
        let (language, query) = ("WQL", "SELECT * FROM WmiMonitorBrightnessEvent");
        let (language, query) = (BSTR::from(language), BSTR::from(query));
        let flags = Default::default();
        // SAFETY: a COM call. The listener is cancelled in `drop`.
        unsafe {
            let wmi = display.wmi.clone();
            wmi.ExecNotificationQueryAsync(&language, &query, flags, None, &sink)?;
            Ok(Self { wmi, sink })
        }
    }
}

impl Drop for BrightnessWatch {
    fn drop(&mut self) {
        // SAFETY: started in `start`.
        unsafe {
            let _ = self.wmi.CancelAsyncCall(&self.sink);
        }
    }
}

/// # Safety
/// COM is initialized on this thread.
unsafe fn first_row(wmi: &IWbemServices, query: &str) -> Result<IWbemClassObject> {
    let flags = WBEM_FLAG_FORWARD_ONLY | WBEM_FLAG_RETURN_IMMEDIATELY;
    let rows = wmi.ExecQuery(&BSTR::from("WQL"), &BSTR::from(query), flags, None)?;
    let (mut row, mut count) = ([None], 0);
    rows.Next(WMI_TIMEOUT_MS, &mut row, &mut count).ok()?;
    let [row] = row;
    // No row is no error for WMI, and neither is a timeout.
    row.ok_or_else(|| Error::new(E_FAIL, "WMI has no answer"))
}

fn serve_brightness(requests: &Requests<Message>, board: &Board<Report>) {
    let read = |display: &Option<Display>| {
        let level = display.as_ref().and_then(|display| display.read().ok());
        level.map_or(Brightness::Unsupported, Brightness::Level)
    };
    let mut display: Option<Display> = None;
    let mut watch: Option<BrightnessWatch> = None;
    let mut own = OwnChange::default();
    let mut handled = 0;
    while let Some(batch) = requests.next_batch(BRIGHTNESS_SETTLE) {
        // The last known level stays on the board while nobody is looking.
        let mut news = None;
        let mut is_changed = false;
        let is_level = |message: &_| matches!(message, Message::Change(..));
        for message in latest_only(batch, is_level) {
            match message {
                Message::Change(number, Change::Brightness(level)) => {
                    let done = display.as_ref().map(|display| display.set(level));
                    // The display can take a moment, and would still report the
                    // old level.
                    news = Some(match done {
                        Some(Ok(())) => Brightness::Level(level),
                        Some(Err(error)) => {
                            tracing::warn!(%error, "cannot change the brightness");
                            read(&display)
                        }
                        None => Brightness::Unsupported,
                    });
                    own.mark();
                    handled = number;
                }
                // The slider is ahead of the display.
                Message::BrightnessChanged(_) if own.echoes(BRIGHTNESS_ECHO) => {}
                Message::BrightnessChanged(level) => {
                    news = Some(Brightness::Level(level));
                    is_changed = true;
                }
                Message::Refresh | Message::Listen(true) => {
                    if display.is_none() {
                        display = Display::connect()
                            .map_err(|error| tracing::debug!(%error, "no brightness control"))
                            .ok();
                    }
                    if message == Message::Listen(true) {
                        let start = |display| BrightnessWatch::start(display, requests.outbox());
                        watch = display.as_ref().map(start).and_then(|watch| {
                            watch
                                .map_err(|error| tracing::warn!(%error, "no brightness events"))
                                .ok()
                        });
                    }
                    news = Some(read(&display));
                }
                Message::Listen(false) => (watch, display) = (None, None),
                Message::Rest if watch.is_none() => display = None,
                _ => {}
            }
        }
        board.report(Subsystem::Brightness, handled, |report| {
            let brightness = &mut report.status.brightness;
            *brightness = news.unwrap_or(*brightness);
            if is_changed {
                report.changes.count(Source::Brightness);
            }
        });
    }
}

// ----- radios and network -------------------------------------------------

fn radio_from(state: RadioState) -> Radio {
    if state == RadioState::On {
        Radio::On
    } else {
        Radio::Off
    }
}

/// Whether somebody has pressed the switch of a radio. One that was plugged in or out
/// is something else.
fn is_switched(before: Radio, now: Radio) -> bool {
    before != now && before != Radio::Missing && now != Radio::Missing
}

struct WatchedRadio {
    radio: WindowsRadio,
    watch: Option<i64>,
}

impl WatchedRadio {
    fn new(radio: WindowsRadio, outbox: Outbox<Message>) -> Self {
        let handler = TypedEventHandler::new(move |_, _| {
            outbox.send(Message::Refresh);
            Ok(())
        });
        let watch = radio.StateChanged(&handler).ok();
        Self { radio, watch }
    }

    fn read(&self) -> Radio {
        self.radio.State().map_or(Radio::Missing, radio_from)
    }

    fn switch(&self, on: bool, signal: &Arc<Signal>) -> Result<()> {
        let state = if on { RadioState::On } else { RadioState::Off };
        // Asking first is what Windows wants. The answer is part of the result.
        let _ = signal.wait(&WindowsRadio::RequestAccessAsync()?, RADIO_TIMEOUT);
        let access = signal.wait(&self.radio.SetStateAsync(state)?, RADIO_TIMEOUT)?;
        if access != RadioAccessStatus::Allowed {
            return Err(E_ACCESSDENIED.into());
        }
        // The answer can be a little ahead of the state.
        for _ in 0..20 {
            if self.read() == radio_from(state) {
                break;
            }
            signal.sleep(RADIO_POLL);
        }
        Ok(())
    }
}

impl Drop for WatchedRadio {
    fn drop(&mut self) {
        if let Some(watch) = self.watch {
            let _ = self.radio.RemoveStateChanged(watch);
        }
    }
}

#[derive(Default)]
struct Radios {
    wifi: Option<WatchedRadio>,
    bluetooth: Option<WatchedRadio>,
}

impl Radios {
    fn find(requests: &Requests<Message>) -> Result<Self> {
        let radios = WindowsRadio::GetRadiosAsync()?;
        let mut found = Self::default();
        for radio in requests.signal.wait(&radios, RADIO_TIMEOUT)? {
            let slot = match radio.Kind()? {
                RadioKind::WiFi => &mut found.wifi,
                RadioKind::Bluetooth => &mut found.bluetooth,
                _ => continue,
            };
            slot.get_or_insert_with(|| WatchedRadio::new(radio, requests.outbox()));
        }
        Ok(found)
    }
}

/// The connected Wi-Fi. The internet connection comes first, in case that there
/// are several.
fn connected_network() -> Option<Network> {
    let first = NetworkInformation::GetInternetConnectionProfile();
    let others = NetworkInformation::GetConnectionProfiles();
    let others = others.into_iter().flatten();
    first.into_iter().chain(others).find_map(|profile| {
        network_from(&profile)
            .map_err(|error| tracing::debug!(%error, "cannot read a network"))
            .ok()?
    })
}

fn network_from(profile: &ConnectionProfile) -> Result<Option<Network>> {
    if !profile.IsWlanConnectionProfile()?
        || profile.GetNetworkConnectivityLevel()? == NetworkConnectivityLevel::None
    {
        return Ok(None);
    }
    let details = profile.WlanConnectionProfileDetails();
    let ssid = details.and_then(|details| details.GetConnectedSsid());
    let name = match ssid {
        Ok(ssid) if !ssid.is_empty() => ssid,
        _ => profile.ProfileName()?,
    };
    let bars = profile.GetSignalBars().and_then(|bars| bars.Value());
    Ok(Some(Network {
        name: name.to_string(),
        signal: signal_from_bars(bars.unwrap_or(1)).max(1),
    }))
}

fn serve_radios(requests: &Requests<Message>, board: &Board<Report>) {
    let outbox = requests.outbox();
    let handler = NetworkStatusChangedEventHandler::new(move |_| {
        outbox.send(Message::Refresh);
        Ok(())
    });
    let watch = NetworkInformation::NetworkStatusChanged(&handler).ok();
    let find = || {
        Radios::find(requests)
            .map_err(|error| tracing::debug!(%error, "no radios"))
            .unwrap_or_default()
    };

    let mut radios = find();
    let mut before = (Radio::Missing, Radio::Missing);
    let mut own = OwnChange::default();
    let mut handled = 0;
    loop {
        let read = |radio: &Option<WatchedRadio>| {
            radio.as_ref().map_or(Radio::Missing, WatchedRadio::read)
        };
        let (mut wifi, bluetooth) = (read(&radios.wifi), read(&radios.bluetooth));
        let is_own = own.echoes(RADIO_ECHO);
        let is_news = |before, now| !is_own && is_switched(before, now);
        let news = [
            (Source::Wifi, is_news(before.0, wifi)),
            (Source::Bluetooth, is_news(before.1, bluetooth)),
        ];
        before = (wifi, bluetooth);
        let network = connected_network().filter(|_| wifi != Radio::Off);
        if network.is_some() {
            wifi = Radio::On; // Also if Windows does not let us switch it.
        }
        board.report(Subsystem::Radios, handled, |report| {
            let status = &mut report.status;
            status.wifi = wifi;
            status.bluetooth = bluetooth;
            status.network = network;
            for (source, _) in news.into_iter().filter(|(_, is_new)| *is_new) {
                report.changes.count(source);
            }
        });
        let Some(batch) = requests.next_batch(NETWORK_SETTLE) else {
            break;
        };
        for message in batch {
            let (number, radio, on) = match message {
                Message::Change(number, Change::Wifi(on)) => (number, &radios.wifi, on),
                Message::Change(number, Change::Bluetooth(on)) => (number, &radios.bluetooth, on),
                // The adapter may have been plugged in only now.
                Message::Refresh if radios.wifi.is_none() || radios.bluetooth.is_none() => {
                    radios = find();
                    continue;
                }
                _ => continue,
            };
            if let Some(radio) = radio {
                log_failure("cannot switch a radio", radio.switch(on, &requests.signal));
            }
            own.mark();
            handled = number;
        }
    }
    if let Some(watch) = watch {
        let _ = NetworkInformation::RemoveNetworkStatusChanged(watch);
    }
}

// ----- power --------------------------------------------------------------

/// Keeps the display on, and the PC awake with it, for as long as it exists.
/// Windows keeps the request for the thread that made it, so it cannot move to
/// another one.
pub struct KeepAwake(PhantomData<*const ()>);

impl KeepAwake {
    pub fn start() -> Option<Self> {
        // SAFETY: plain call. It returns the previous state, or 0 if it failed.
        let previous = unsafe { SetThreadExecutionState(ES_CONTINUOUS | ES_DISPLAY_REQUIRED) };
        if previous.0 == 0 {
            tracing::warn!("Windows does not let us keep the PC awake");
            return None;
        }
        Some(Self(PhantomData))
    }
}

impl Drop for KeepAwake {
    fn drop(&mut self) {
        // SAFETY: plain call. It ends the request of this thread.
        unsafe { SetThreadExecutionState(ES_CONTINUOUS) };
    }
}

/// Locks the PC. Returns at once.
pub fn lock_screen() {
    // SAFETY: plain call.
    log_failure("cannot lock the PC", unsafe { LockWorkStation() });
}

/// Modern Standby (S0) PCs have no S3 sleep: calling `SetSuspendState(false, ..)`
/// while Hibernate is enabled silently puts them into S4 Hibernate (which powers
/// off and boots back up like a shutdown). Turning the display off enters S0 sleep.
fn prefers_display_off_sleep(aoac: bool, system_s3: bool) -> bool {
    aoac || !system_s3
}

fn modern_standby_only() -> bool {
    let mut capabilities = SYSTEM_POWER_CAPABILITIES::default();
    // SAFETY: `capabilities` is an initialized out struct for the call.
    if unsafe { GetPwrCapabilities(&mut capabilities) } {
        prefers_display_off_sleep(capabilities.AoAc, capabilities.SystemS3)
    } else {
        false
    }
}

/// Puts the PC to sleep. Returns at once.
pub fn sleep(window: WindowId) {
    std::thread::spawn(move || {
        std::thread::sleep(SLEEP_DELAY);
        if !modern_standby_only() {
            // Returns only after the PC has woken up.
            match suspend() {
                Ok(()) => return,
                Err(error) => tracing::debug!(%error, "turning the display off instead"),
            }
        }
        // PCs with Modern Standby fall into S0 sleep when their display turns off.
        const TURN_OFF: isize = 2;
        let command = WPARAM(SC_MONITORPOWER as usize);
        // SAFETY: posting to a window that is gone fails harmlessly.
        unsafe {
            let _ = PostMessageW(Some(hwnd(window)), WM_SYSCOMMAND, command, LPARAM(TURN_OFF));
        }
    });
}

fn suspend() -> Result<()> {
    allow_shutdown()?;
    // SAFETY: plain call.
    if unsafe { SetSuspendState(false, false, false) } {
        Ok(())
    } else {
        Err(Error::from_thread())
    }
}

/// How the user leaves Windows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionEnd {
    SignOut,
    Restart,
    ShutDown,
}

impl SessionEnd {
    /// Without force: an app with unsaved work may ask about it first.
    fn flags(self) -> EXIT_WINDOWS_FLAGS {
        match self {
            Self::SignOut => EWX_LOGOFF,
            Self::Restart => EWX_REBOOT,
            // With the fast startup, if that is on in the settings of Windows.
            Self::ShutDown => EWX_SHUTDOWN | EWX_POWEROFF | EWX_HYBRID_SHUTDOWN,
        }
    }
}

/// Signs the user out, and may restart the PC or turn it off after that. Returns
/// at once.
pub fn end_session(how: SessionEnd) {
    // SAFETY: plain call.
    let end = || unsafe { ExitWindowsEx(how.flags(), SHTDN_REASON_FLAG_PLANNED) };
    log_failure(
        "cannot end the session",
        allow_shutdown().and_then(|()| end()),
    );
}

/// Windows wants every program to ask for the right to turn the PC off.
fn allow_shutdown() -> Result<()> {
    // SAFETY: all pointers are valid for the calls, and the token is closed by its
    // guard.
    unsafe {
        let mut token = HANDLE::default();
        let access = TOKEN_ADJUST_PRIVILEGES | TOKEN_QUERY;
        OpenProcessToken(GetCurrentProcess(), access, &mut token)?;
        let token = OwnedHandle(token);
        let mut privilege = LUID_AND_ATTRIBUTES {
            Attributes: SE_PRIVILEGE_ENABLED,
            ..Default::default()
        };
        LookupPrivilegeValueW(None, SE_SHUTDOWN_NAME, &mut privilege.Luid)?;
        let privileges = TOKEN_PRIVILEGES {
            PrivilegeCount: 1,
            Privileges: [privilege],
        };
        AdjustTokenPrivileges(token.0, false, Some(&privileges), 0, None, None)
    }
}

// ----- shell --------------------------------------------------------------

/// Marks the keys that the dock presses itself.
pub const OWN_KEY: usize = 0x5244_6F63;

/// Keys that are pressed together: each key, and whether it goes up.
fn strokes(keys: &[VIRTUAL_KEY]) -> Vec<(VIRTUAL_KEY, bool)> {
    let down = keys.iter().map(|key| (*key, false));
    let up = keys.iter().rev().map(|key| (*key, true));
    down.chain(up).collect()
}

/// Returns whether Windows took all of them.
fn press(keys: &[VIRTUAL_KEY]) -> bool {
    send(&strokes(keys))
}

/// Windows lets no other key come between these.
fn send(strokes: &[(VIRTUAL_KEY, bool)]) -> bool {
    let input = |&(key, is_up): &(VIRTUAL_KEY, bool)| INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: key,
                dwFlags: if is_up {
                    KEYEVENTF_KEYUP
                } else {
                    KEYBD_EVENT_FLAGS(0)
                },
                dwExtraInfo: OWN_KEY,
                ..Default::default()
            },
        },
    };
    let inputs: Vec<INPUT> = strokes.iter().map(input).collect();
    // SAFETY: the slice holds initialized keyboard inputs.
    let sent = unsafe { SendInput(&inputs, size_of::<INPUT>() as i32) };
    sent as usize == inputs.len()
}

fn press_for_shell(key: VIRTUAL_KEY) {
    if !press(&[VK_LWIN, key]) {
        tracing::warn!("Windows took no input");
    }
}

/// Opens the notifications of Windows.
pub fn open_notifications() {
    press_for_shell(VK_N);
}

/// Shows the desktop, or brings all windows back.
pub fn show_desktop() {
    press_for_shell(VK_D);
}

/// Opens the overview of Windows, which also has its desktops. The hook of the dock lets
/// this key pass, because the dock has pressed it.
pub fn show_desktops() {
    press_for_shell(VK_TAB);
}

/// Presses a key that no keyboard has and that means nothing to any app.
///
/// Whoever sees it knows that Alt or the Windows key, which is still down, was not pressed
/// alone. So neither the menu bar of an app opens when it goes up, nor Start. And whoever
/// has pressed the last key may take the focus.
pub fn press_unassigned_key() {
    press(&[UNASSIGNED]);
}

const UNASSIGNED: VIRTUAL_KEY = VIRTUAL_KEY(0xE8);
/// Each side has a key of its own.
const MODIFIERS: [VIRTUAL_KEY; 8] = [
    VK_LSHIFT,
    VK_RSHIFT,
    VK_LCONTROL,
    VK_RCONTROL,
    VK_LMENU,
    VK_RMENU,
    VK_LWIN,
    VK_RWIN,
];

/// The modifiers that are held down now, and Enter.
pub fn held_keys() -> Vec<VIRTUAL_KEY> {
    // SAFETY: no preconditions. The highest bit is set while the key is down.
    let is_held = |key: &VIRTUAL_KEY| unsafe { GetAsyncKeyState(key.0.into()) } < 0;
    let keys = MODIFIERS.into_iter().chain([VK_RETURN]);
    keys.filter(is_held).collect()
}

/// These keys and nothing else: a modifier that is still held goes up before them.
fn strokes_alone(keys: &[VIRTUAL_KEY], held: &[VIRTUAL_KEY]) -> Vec<(VIRTUAL_KEY, bool)> {
    let modifiers = held.iter().filter(|key| MODIFIERS.contains(key));
    let up: Vec<_> = modifiers.map(|key| (*key, true)).collect();
    // See `press_unassigned_key`.
    let before = if up.is_empty() {
        Vec::new()
    } else {
        strokes(&[UNASSIGNED])
    };
    [before, up, strokes(keys)].concat()
}

/// Presses it in the app in front, where `held_keys` are held. Returns whether Windows
/// took it.
///
/// An app that runs as administrator gets nothing of it, and Windows does not tell.
pub fn press_for_app(what: Press, held: &[VIRTUAL_KEY]) -> bool {
    let keys = match what {
        Press::Paste => [VK_CONTROL, VK_V],
        Press::Picker => [VK_LWIN, VK_OEM_PERIOD],
    };
    send(&strokes_alone(&keys, held))
}

/// A flag that is set as long as this exists.
struct Busy(&'static AtomicBool);

impl Busy {
    /// `None` while the flag is taken.
    fn claim(flag: &'static AtomicBool) -> Option<Self> {
        (!flag.swap(true, Ordering::AcqRel)).then(|| Self(flag))
    }
}

impl Drop for Busy {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

/// Where the hidden icons should appear, in screen pixels.
#[derive(Debug, Clone, Copy)]
pub struct TrayAnchor {
    pub monitor: RectPx,
    /// The middle of the button that opens them.
    pub x: i32,
    pub bottom: i32,
    /// They never go above this line.
    pub top: i32,
    /// The empty space that Windows leaves around them, inside of their window.
    pub margin: i32,
}

impl TrayAnchor {
    /// The top left corner of their window, which has the given size.
    fn corner(&self, width: i32, height: i32) -> (i32, i32) {
        let rightmost = self.monitor.right + self.margin - width;
        let x = (self.x - width / 2)
            .min(rightmost)
            .max(self.monitor.left - self.margin);
        let y = self.bottom + self.margin - height;
        (x, y.max(self.top - self.margin))
    }
}

/// The window with the hidden icons, if it is open.
fn open_overflow() -> Option<HWND> {
    // SAFETY: plain calls with static strings.
    let find = |class: PCWSTR| unsafe {
        let window = FindWindowW(class, None).ok()?;
        IsWindowVisible(window).as_bool().then_some(window)
    };
    find(w!("TopLevelWindowForOverflowXamlIsland")).or_else(|| find(w!("NotifyIconOverflowWindow")))
}

/// Whether the taskbar has the focus. It keeps it after its flyouts are closed.
pub fn taskbar_has_focus() -> bool {
    // SAFETY: no preconditions.
    window_class(unsafe { GetForegroundWindow() }) == "Shell_TrayWnd"
}

/// Closes the hidden icons, if they are open.
pub fn close_tray() {
    // SAFETY: no preconditions.
    let foreground = unsafe { GetForegroundWindow() };
    // Escape must never go to any other window.
    if open_overflow() == Some(foreground) {
        press(&[VK_ESCAPE]);
    }
}

/// Opens the hidden icons of the Windows taskbar, also while the taskbar itself
/// is hidden. If they are open already, it closes them. Returns at once.
///
/// The second click of a double click does nothing, and neither does any other
/// click while the first one is still at work.
pub fn toggle_tray(anchor: TrayAnchor) {
    static IS_BUSY: AtomicBool = AtomicBool::new(false);
    let Some(busy) = Busy::claim(&IS_BUSY) else {
        return;
    };
    let started = Instant::now();
    std::thread::spawn(move || {
        if open_overflow().is_some() {
            close_tray();
        } else {
            open_tray(&anchor);
        }
        std::thread::sleep(DOUBLE_CLICK.saturating_sub(started.elapsed()));
        drop(busy);
    });
}

fn open_tray(anchor: &TrayAnchor) {
    press(&[VK_LWIN, VK_B]); // Moves the focus to these icons.
                             // Enter must never go to any other window.
    if !wait_until(TRAY_TIMEOUT, taskbar_has_focus) {
        return;
    }
    std::thread::sleep(TRAY_SETTLE);
    if !taskbar_has_focus() {
        return;
    }
    press(&[VK_RETURN]);
    if wait_until(TRAY_TIMEOUT, || open_overflow().is_some()) {
        if let Some(window) = open_overflow() {
            move_overflow(window, anchor);
        }
    }
}

/// Windows opens the hidden icons above its own taskbar. They belong to our
/// button. If Windows does not let us move them, they stay where they are.
fn move_overflow(window: HWND, anchor: &TrayAnchor) {
    let Some(rect) = window_rect(window) else {
        return;
    };
    let (x, y) = anchor.corner(rect.width(), rect.height());
    let flags = SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE;
    // SAFETY: if the window is gone, the call fails harmlessly.
    let moved = unsafe { SetWindowPos(window, None, x, y, 0, 0, flags) };
    log_failure("cannot move the hidden icons", moved);
}

fn wait_until(timeout: Duration, mut condition: impl FnMut() -> bool) -> bool {
    let start = Instant::now();
    while !condition() {
        if start.elapsed() > timeout {
            return false;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::control_state::ControlState;
    use crate::platform::live_test_lock;
    use windows::core::GUID;
    use windows::Win32::System::Power::ES_SYSTEM_REQUIRED;
    use windows::Win32::System::Shutdown::{EWX_FORCE, EWX_FORCEIFHUNG};

    /// A Windows key that stays down would turn every letter into a shortcut.
    #[test]
    fn every_pressed_key_is_released_again() {
        let (down, up) = (false, true);
        assert_eq!(strokes(&[VK_LWIN]), [(VK_LWIN, down), (VK_LWIN, up)]);
        assert_eq!(
            strokes(&[VK_LWIN, VK_B]),
            [(VK_LWIN, down), (VK_B, down), (VK_B, up), (VK_LWIN, up)]
        );
        assert_eq!(strokes(&[]), []);
    }

    /// Ctrl+Shift+V or Ctrl+Alt+V would mean something else.
    #[test]
    fn no_other_modifier_is_down_while_the_dock_pastes() {
        let (down, up) = (false, true);
        let paste = [
            (VK_CONTROL, down),
            (VK_V, down),
            (VK_V, up),
            (VK_CONTROL, up),
        ];
        assert_eq!(strokes_alone(&[VK_CONTROL, VK_V], &[]), paste);
        // Enter has only chosen something. It means nothing together with these.
        assert_eq!(strokes_alone(&[VK_CONTROL, VK_V], &[VK_RETURN]), paste);
        let held = [VK_RSHIFT, VK_LMENU, VK_LWIN];
        let strokes = strokes_alone(&[VK_CONTROL, VK_V], &held);
        let (before, rest) = strokes.split_at(5);
        // The app and Windows do not take them for keys that were pressed alone.
        assert_eq!(before[..2], [(UNASSIGNED, down), (UNASSIGNED, up)]);
        assert_eq!(before[2..], held.map(|key| (key, up)));
        assert_eq!(rest, paste);
    }

    /// Every quick click would send another Win+B and Enter into the first one.
    #[test]
    fn only_one_click_at_a_time_opens_the_tray() {
        static FLAG: AtomicBool = AtomicBool::new(false);
        let first = Busy::claim(&FLAG);
        assert!(first.is_some());
        assert!(Busy::claim(&FLAG).is_none());
        let elsewhere = std::thread::spawn(|| Busy::claim(&FLAG).is_none());
        assert!(elsewhere.join().unwrap());
        drop(first);
        assert!(Busy::claim(&FLAG).is_some(), "ready for the next click");
        assert!(Busy::claim(&FLAG).is_some(), "it was dropped at once");
    }

    #[test]
    fn the_hidden_icons_go_above_their_button() {
        let anchor = TrayAnchor {
            monitor: RectPx::new(0, 0, 1920, 1200),
            x: 1100,
            bottom: 1129,
            top: 240,
            margin: 12,
        };
        // Windows leaves a margin around the icons, inside of the window.
        assert_eq!(anchor.corner(234, 114), (983, 1027));
        assert_eq!(1027 + 114 - anchor.margin, anchor.bottom);
        for (x, left) in [(40, -12), (1900, 1920 + 12 - 234)] {
            assert_eq!(TrayAnchor { x, ..anchor }.corner(234, 114).0, left);
        }
        // So many icons that they would reach Nusa.
        assert_eq!(anchor.corner(234, 1000).1, 240 - 12);
        let second = TrayAnchor {
            monitor: RectPx::new(-1920, 0, 0, 1200),
            x: -900,
            ..anchor
        };
        assert_eq!(second.corner(234, 114), (-1017, 1027));
    }

    /// Windows keeps the request for each thread, and tells about the last one.
    #[test]
    fn keep_awake_ends_when_it_is_dropped() {
        let requested = || {
            // Without `ES_CONTINUOUS`, this only asks and changes nothing.
            // SAFETY: plain call.
            unsafe { SetThreadExecutionState(ES_SYSTEM_REQUIRED) }
        };
        std::thread::spawn(move || {
            assert_eq!(requested(), ES_CONTINUOUS);
            let awake = KeepAwake::start().expect("Windows accepts the request");
            assert_eq!(requested(), ES_CONTINUOUS | ES_DISPLAY_REQUIRED);
            drop(awake);
            assert_eq!(requested(), ES_CONTINUOUS);
        })
        .join()
        .unwrap();
    }

    /// Nobody loses unsaved work, and nothing else than asked for happens.
    #[test]
    fn a_session_ends_without_force() {
        assert_eq!(SessionEnd::SignOut.flags(), EWX_LOGOFF);
        assert_eq!(SessionEnd::Restart.flags(), EWX_REBOOT);
        let shut_down = SessionEnd::ShutDown.flags();
        assert!(shut_down.contains(EWX_SHUTDOWN) && shut_down.contains(EWX_POWEROFF));
        assert!(!shut_down.contains(EWX_REBOOT));
        for end in [
            SessionEnd::SignOut,
            SessionEnd::Restart,
            SessionEnd::ShutDown,
        ] {
            let force = EWX_FORCE | EWX_FORCEIFHUNG;
            assert_eq!(end.flags() & force, EXIT_WINDOWS_FLAGS(0), "{end:?}");
        }
    }

    /// Only asks for the right to restart the PC, and does not use it.
    #[test]
    fn the_right_to_shut_down_can_be_had() {
        allow_shutdown().unwrap();
    }

    #[test]
    fn waiting_ends_with_the_condition_or_the_timeout() {
        let start = Instant::now();
        let mut looks = 0;
        assert!(wait_until(Duration::from_secs(5), || {
            looks += 1;
            looks == 3
        }));
        assert!(start.elapsed() < Duration::from_secs(1));
        assert!(!wait_until(Duration::from_millis(30), || false));
    }

    #[test]
    fn a_finished_change_is_news_even_if_all_looks_the_same() {
        let board: Board<Report> = Board::new(Report::default(), None);
        board.report(Subsystem::Radios, 4, |report| {
            report.status.wifi = Radio::On
        });
        board.report(Subsystem::Audio, 7, |_| ());
        let Report {
            status, handled, ..
        } = board.read();
        assert_eq!(status.wifi, Radio::On);
        let expected = Handled::default()
            .with(Subsystem::Radios, 4)
            .with(Subsystem::Audio, 7);
        assert_eq!(handled, expected);
        let number = |report: &mut Report| report.handled = handled.with(Subsystem::Audio, 8);
        assert!(board.write(number));
        // The same is true for a key that has no effect any more.
        board.read();
        assert!(board.write(|report| report.changes.count(Source::Volume)));
    }

    /// Starts a worker for everything that the callbacks of Windows would send to one.
    fn messages(send: impl FnOnce(Outbox<Message>) + Send + 'static) -> Vec<Message> {
        let (sender, results) = std::sync::mpsc::channel();
        let _worker = Worker::start("test", move |requests: Requests<Message>| {
            send(requests.outbox());
            requests.outbox().send(Message::Rest); // The last one.
            while let Some(message) = requests.next() {
                sender.send(message).unwrap();
            }
        });
        let is_other = |message: &Message| *message != Message::Rest;
        results.iter().take_while(is_other).collect()
    }

    #[test]
    fn changes_of_this_dock_are_no_news() {
        let heard = messages(|outbox| {
            for flow in [Flow::Speaker, Flow::Microphone] {
                let watch: IAudioEndpointVolumeCallback = VolumeWatch(outbox.clone(), flow).into();
                for context in [GUID::zeroed(), GUID::from_u128(7), OWN_CHANGE] {
                    let mut data = AUDIO_VOLUME_NOTIFICATION_DATA {
                        guidEventContext: context,
                        ..Default::default()
                    };
                    // SAFETY: a call into our own object with valid data.
                    unsafe { watch.OnNotify(&mut data) }.unwrap();
                }
            }
        });
        let expected = [Flow::Speaker, Flow::Microphone].map(|flow| {
            let news = Message::VolumeChanged(flow);
            [news, news, Message::Refresh]
        });
        assert_eq!(heard, expected.concat());
    }

    #[test]
    fn only_the_default_devices_are_followed() {
        use windows::Win32::Media::Audio::{eCommunications, eMultimedia};
        let heard = messages(|outbox| {
            let watch: IMMNotificationClient = DeviceWatch(outbox).into();
            for flow in [eRender, eCapture] {
                for role in [eMultimedia, eConsole, eCommunications] {
                    // SAFETY: a call into our own object, which ignores the string.
                    unsafe { watch.OnDefaultDeviceChanged(flow, role, PCWSTR::null()) }.unwrap();
                }
            }
        });
        let expected = [Flow::Speaker, Flow::Microphone].map(Message::DeviceChanged);
        assert_eq!(heard, expected);
    }

    #[test]
    fn what_comes_right_after_an_own_change_is_its_echo() {
        let mut own = OwnChange::default();
        assert!(!own.echoes(Duration::MAX), "there was none");
        own.mark();
        assert!(own.echoes(RADIO_ECHO));
        std::thread::sleep(Duration::from_millis(20));
        assert!(!own.echoes(Duration::from_millis(10)));
    }

    #[test]
    fn only_a_switch_turns_a_radio_on_or_off() {
        let states = [Radio::Missing, Radio::Off, Radio::On];
        for before in states {
            for now in states {
                let expected = [(Radio::Off, Radio::On), (Radio::On, Radio::Off)];
                let expected = expected.contains(&(before, now));
                assert_eq!(is_switched(before, now), expected, "{before:?} to {now:?}");
            }
        }
    }

    /// The events are real ones of WMI, but nobody has touched the display.
    #[test]
    fn an_event_of_the_display_tells_its_brightness() {
        let _live = live_test_lock();
        let heard = messages(|outbox| {
            let sink: IWbemObjectSink = BrightnessSink(outbox.clone()).into();
            let send = || -> Result<()> {
                let display = Display::connect()?;
                let (name, mut class) = (BSTR::from("WmiMonitorBrightnessEvent"), None);
                let flags = WBEM_FLAG_RETURN_WBEM_COMPLETE;
                // SAFETY: as in `Display::connect`. The events live for the calls.
                unsafe {
                    display
                        .wmi
                        .GetObject(&name, flags, None, Some(&mut class), None)?;
                    let class: IWbemClassObject = class.ok_or(E_FAIL)?;
                    let event = |percent: u8| -> Result<Option<IWbemClassObject>> {
                        let event = class.SpawnInstance(0)?;
                        event.Put(w!("Brightness"), 0, &VARIANT::from(percent), 0)?;
                        Ok(Some(event))
                    };
                    sink.Indicate(&[event(44)?, None, event(100)?])?;
                    sink.Indicate(&[])
                }
            };
            if send().is_err() {
                outbox.send(Message::Refresh);
            }
        });
        let has_display = heard != [Message::Refresh];
        let expected = [0.44, 1.0].map(Message::BrightnessChanged);
        assert!(!has_display || heard == expected, "{heard:?}");
    }

    #[test]
    fn radio_states_that_windows_cannot_switch_count_as_off() {
        for (state, radio) in [
            (RadioState::On, Radio::On),
            (RadioState::Off, Radio::Off),
            (RadioState::Disabled, Radio::Off),
            (RadioState::Unknown, Radio::Off),
        ] {
            assert_eq!(radio_from(state), radio);
        }
    }

    /// Asks this PC, and changes nothing that anyone could notice: the sound is
    /// muted if it was muted already.
    #[test]
    fn the_workers_answer_and_end_promptly() {
        let _live = live_test_lock();
        let mut controls = SystemControls::start(None);
        controls.listen(true);
        controls.refresh();
        let mut state = ControlState::default();
        let mut wait_for = |done: &dyn Fn(&ControlState) -> bool, controls: &SystemControls| {
            let start = Instant::now();
            while start.elapsed() < Duration::from_secs(10) {
                let report = controls.read();
                state.update(report.status, report.handled);
                if done(&state) {
                    return state.status().clone();
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            state.status().clone()
        };
        // Windows on a PC with a display always knows about its brightness.
        let status = wait_for(
            &|state| state.status().brightness != Brightness::Unknown,
            &controls,
        );
        assert_ne!(status.brightness, Brightness::Unknown);
        if let Brightness::Level(level) = status.brightness {
            assert!((0.0..=1.0).contains(&level));
        }
        if let Some(volume) = status.volume {
            assert!((0.0..=1.0).contains(&volume.level));
            let number = controls.change(Change::Muted(volume.muted));
            let start = Instant::now();
            while controls.read().handled != Handled::default().with(Subsystem::Audio, number) {
                assert!(start.elapsed() < Duration::from_secs(5), "no answer");
                std::thread::sleep(Duration::from_millis(5));
            }
            assert_eq!(controls.read().status.volume, Some(volume));
        }
        let changes = controls.read().changes;
        assert_eq!(changes, Changes::default(), "this dock did it");
        if let Some(network) = status.network {
            assert!(!network.name.is_empty() && (1..=3).contains(&network.signal));
            assert_eq!(status.wifi, Radio::On);
        }
        controls.rest();
        controls.refresh();
        let start = Instant::now();
        drop(controls);
        assert!(
            start.elapsed() < Duration::from_secs(1),
            "{:?}",
            start.elapsed()
        );
    }

    #[test]
    fn modern_standby_uses_display_off_instead_of_hibernate() {
        // Modern Standby (AoAc) and S3-less laptops must avoid SetSuspendState
        // so Windows enters S0 sleep rather than silently hibernating (S4).
        assert!(prefers_display_off_sleep(true, false));
        assert!(prefers_display_off_sleep(true, true));
        assert!(prefers_display_off_sleep(false, false));
        // Classic desktop/laptop with S3 and no Modern Standby uses SetSuspendState.
        assert!(!prefers_display_off_sleep(false, true));
    }

    #[test]
    fn power_capabilities_can_be_queried() {
        let mut caps = SYSTEM_POWER_CAPABILITIES::default();
        // SAFETY: `caps` is a valid out struct for `GetPwrCapabilities`.
        assert!(unsafe { GetPwrCapabilities(&mut caps) });
        assert_eq!(
            modern_standby_only(),
            prefers_display_off_sleep(caps.AoAc, caps.SystemS3)
        );
    }
}
