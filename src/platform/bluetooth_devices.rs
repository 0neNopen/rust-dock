//! The paired Bluetooth devices, for the page of the Control Center.
//!
//! The thread sleeps until Windows reports a change or the user wants one. It exists as
//! long as the page is open, and with it everything that it holds.

use std::collections::{HashMap, HashSet};
use std::ptr::null_mut;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use windows::core::{Array, Error, Interface, Result, RuntimeType, GUID, HSTRING, PCWSTR};
use windows::Devices::Enumeration::{
    DeviceInformation, DeviceInformationCollection, DeviceInformationKind, DeviceInformationUpdate,
    DeviceWatcher,
};
use windows::Foundation::{IPropertyValue, TypedEventHandler};
use windows::Win32::Devices::FunctionDiscovery::PKEY_Device_ContainerId;
use windows::Win32::Foundation::{ERROR_NOT_FOUND, PROPERTYKEY};
use windows::Win32::Media::Audio::{
    eAll, IDeviceTopology, IMMDevice, IMMDeviceEnumerator, MMDeviceEnumerator, DEVICE_STATE,
    DEVICE_STATEMASK_ALL,
};
use windows::Win32::Media::KernelStreaming::{
    IKsControl, KSPROPSETID_BtAudio, KSIDENTIFIER, KSIDENTIFIER_0, KSIDENTIFIER_0_0,
    KSPROPERTY_ONESHOT_DISCONNECT, KSPROPERTY_ONESHOT_RECONNECT, KSPROPERTY_TYPE_GET,
};
use windows::Win32::System::Com::StructuredStorage::PropVariantToGUID;
use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_ALL, STGM_READ};
use windows_collections::IIterable;

use super::win_tracker::take_shell_string;
use super::worker::{Board, Outbox, Requests, Signal, Wake, Worker};
use crate::core::events::WindowId;
use crate::core::mixer_state::Roster;

/// How long a device may take to connect. Windows looks for it for some seconds, once
/// for the music and once for calls.
const CONNECT_PATIENCE: Duration = Duration::from_secs(12);
const DISCONNECT_PATIENCE: Duration = Duration::from_secs(6);

/// What a device is, for its symbol.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DeviceKind {
    Headphones,
    Speaker,
    Mouse,
    Keyboard,
    Gamepad,
    Phone,
    Computer,
    #[default]
    Other,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Device {
    /// Stays the same as long as the page is open.
    pub id: u32,
    pub name: String,
    pub kind: DeviceKind,
    pub is_connected: bool,
    /// In percent, if the device tells it to Windows.
    pub battery: Option<u8>,
    /// Windows connects and disconnects it when somebody asks. It does that only for what
    /// plays sound.
    pub can_connect: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum Devices {
    /// Windows has not answered yet.
    #[default]
    Unknown,
    /// It gave no list.
    Unavailable,
    Found(Vec<Device>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Activity {
    /// Windows is asked for the devices.
    pub is_looking: bool,
    /// Connects or disconnects.
    pub changing: Option<u32>,
    /// It did not connect.
    pub failed: Option<u32>,
    /// Only the settings of Windows can go on with it.
    pub refused: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Report {
    pub devices: Devices,
    pub activity: Activity,
}

// ----- what a device is ---------------------------------------------------

/// The numbers of the Bluetooth specification that tell what a device is, and the words
/// that Windows has for it.
#[derive(Debug, Clone, Default)]
struct Traits {
    /// The major and the minor device class. Bluetooth Classic has it.
    class: Option<(u16, u16)>,
    /// Bluetooth LE has it. Zero means nothing.
    appearance: Option<u16>,
    /// For example `Communication.Headset.Bluetooth`.
    categories: Vec<String>,
}

impl Traits {
    fn kind(&self) -> DeviceKind {
        let class = self.class.map(kind_of_class);
        let appearance = self.appearance.map(kind_of_appearance);
        let words = self.categories.iter().map(|text| kind_of_words(text));
        let known = class.into_iter().chain(appearance).chain(words);
        let mut known = known.filter(|kind| *kind != DeviceKind::Other);
        known.next().unwrap_or_default()
    }
}

/// The classes are in the Assigned Numbers of the Bluetooth specification.
fn kind_of_class((major, minor): (u16, u16)) -> DeviceKind {
    const KEYBOARD: u16 = 0x10;
    const POINTER: u16 = 0x20;
    match (major, minor) {
        (1, _) => DeviceKind::Computer,
        (2, _) => DeviceKind::Phone,
        // A loudspeaker, a portable player, a car, a hi-fi system, and a television.
        (4, 5 | 7 | 8 | 10 | 15) => DeviceKind::Speaker,
        (4, _) => DeviceKind::Headphones,
        (5, minor) if minor & KEYBOARD != 0 => DeviceKind::Keyboard,
        (5, minor) if minor & POINTER != 0 => DeviceKind::Mouse,
        // A joystick, and a gamepad.
        (5, 1 | 2) => DeviceKind::Gamepad,
        _ => DeviceKind::Other,
    }
}

/// The same for the appearance values.
fn kind_of_appearance(value: u16) -> DeviceKind {
    const SUBCATEGORY_BITS: u32 = 6;
    let subcategory = value & ((1 << SUBCATEGORY_BITS) - 1);
    match (value >> SUBCATEGORY_BITS, subcategory) {
        (0x01, _) => DeviceKind::Phone,
        (0x02, _) => DeviceKind::Computer,
        (0x0F, 1) => DeviceKind::Keyboard,
        // The other one is a touchpad.
        (0x0F, 2 | 9) => DeviceKind::Mouse,
        (0x0F, 3 | 4) => DeviceKind::Gamepad,
        (0x21, _) => DeviceKind::Speaker,
        (0x25, _) => DeviceKind::Headphones,
        _ => DeviceKind::Other,
    }
}

fn kind_of_words(text: &str) -> DeviceKind {
    /// The first one that fits counts. A speakerphone is no phone.
    const WORDS: [(&str, DeviceKind); 9] = [
        ("headphone", DeviceKind::Headphones),
        ("headset", DeviceKind::Headphones),
        ("speaker", DeviceKind::Speaker),
        ("mouse", DeviceKind::Mouse),
        ("keyboard", DeviceKind::Keyboard),
        ("gaming", DeviceKind::Gamepad),
        ("game", DeviceKind::Gamepad),
        ("phone", DeviceKind::Phone),
        ("computer", DeviceKind::Computer),
    ];
    let text = text.to_lowercase();
    let mut words = WORDS.into_iter();
    let word = words.find(|(word, _)| text.contains(word));
    word.map(|(_, kind)| kind).unwrap_or_default()
}

/// One way to reach a device. Many devices have two of them: Classic and LE.
#[derive(Debug, Clone)]
struct Endpoint {
    /// The hardware. Both ways lead to the same.
    hardware: String,
    name: String,
    kind: DeviceKind,
    is_connected: bool,
}

/// One device for all ways that lead to the same hardware. The connected ones come first.
fn devices_from(
    endpoints: &[Endpoint],
    batteries: &HashMap<String, u8>,
    audio: &HashSet<String>,
    numbers: &mut Roster,
) -> Vec<Device> {
    const NAMELESS: &str = "Bluetooth device";
    let mut found: Vec<Device> = Vec::new();
    for endpoint in endpoints {
        let id = numbers.number(&endpoint.hardware);
        let name = endpoint.name.trim();
        if let Some(known) = found.iter_mut().find(|known| known.id == id) {
            known.is_connected |= endpoint.is_connected;
            if known.name.is_empty() {
                known.name = name.to_owned();
            }
            if known.kind == DeviceKind::Other {
                known.kind = endpoint.kind;
            }
            continue;
        }
        let battery = batteries.get(&endpoint.hardware).copied();
        found.push(Device {
            id,
            name: name.to_owned(),
            kind: endpoint.kind,
            is_connected: endpoint.is_connected,
            battery: battery.filter(|percent| *percent <= 100),
            can_connect: audio.contains(&endpoint.hardware),
        });
    }
    for device in &mut found {
        if device.name.is_empty() {
            device.name = NAMELESS.to_owned();
        }
        // Windows keeps the last value of a device that is gone.
        device.battery = device.battery.filter(|_| device.is_connected);
    }
    found.sort_by_cached_key(|device| {
        let name = device.name.to_lowercase();
        (!device.is_connected, name, device.id)
    });
    found
}

// ----- what the user wants ------------------------------------------------

/// The user wants a device to be connected, or not to be.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Wish {
    device: u32,
    is_connected: bool,
    /// Windows does not say when it gives up.
    until: Instant,
}

impl Wish {
    fn new(device: u32, is_connected: bool, now: Instant) -> Self {
        let patience = if is_connected {
            CONNECT_PATIENCE
        } else {
            DISCONNECT_PATIENCE
        };
        Self {
            device,
            is_connected,
            until: now + patience,
        }
    }
}

impl Report {
    /// Right after a click, before anything has happened.
    fn begin(&mut self, device: u32) {
        self.activity = Activity {
            changing: Some(device),
            is_looking: self.activity.is_looking,
            ..Activity::default()
        };
    }

    /// Whether a device is connected. `None` if it is not there any more.
    fn is_connected(&self, id: u32) -> Option<bool> {
        let Devices::Found(found) = &self.devices else {
            return None;
        };
        let device = found.iter().find(|device| device.id == id)?;
        Some(device.is_connected)
    }

    /// Nobody waits for this device any more. The user may have clicked on another one
    /// by now. Returns whether it was this one.
    fn end(&mut self, wish: Wish) -> bool {
        let is_shown = self.activity.changing == Some(wish.device);
        if is_shown {
            self.activity.changing = None;
        }
        is_shown
    }

    /// Takes a new list. Returns the wish if it still has to come true.
    fn update(&mut self, devices: Devices, wish: Option<Wish>) -> Option<Wish> {
        self.devices = devices;
        let has_come = |id: &u32| self.is_connected(*id) == Some(true);
        if self.activity.failed.as_ref().is_some_and(has_come) {
            self.activity.failed = None;
        }
        let wish = wish?;
        if self.is_connected(wish.device) == Some(!wish.is_connected) {
            return Some(wish);
        }
        self.end(wish);
        None
    }

    /// Nothing has happened for long enough.
    fn give_up(&mut self, wish: Wish) {
        if self.end(wish) && wish.is_connected {
            self.activity.failed = Some(wish.device);
        }
    }

    /// Windows does not do it for anybody else.
    fn refuse(&mut self, wish: Wish) {
        if self.end(wish) {
            self.activity.refused = Some(wish.device);
        }
    }
}

// ----- Windows ------------------------------------------------------------

/// The words of Windows itself for devices of both kinds that are paired. It starts no
/// search, which would disturb the ones that are connected.
const PAIRED: &str = "System.Devices.DevObjectType:=5 AND \
    (System.Devices.Aep.ProtocolId:=\"{e0cbf06c-cd8b-4647-bb8a-263b43f0f974}\" OR \
    System.Devices.Aep.ProtocolId:=\"{bb7bb05e-5972-42b5-94fc-76eaa7084d49}\") AND \
    (System.Devices.Aep.IsPaired:=System.StructuredQueryType.Boolean#True OR \
    System.Devices.Aep.Bluetooth.IssueInquiry:=System.StructuredQueryType.Boolean#False)";
const IS_CONNECTED: &str = "System.Devices.Aep.IsConnected";
const HARDWARE: &str = "System.Devices.Aep.ContainerId";
const CATEGORIES: &str = "System.Devices.Aep.Category";
const MAJOR_CLASS: &str = "System.Devices.Aep.Bluetooth.Cod.Major";
const MINOR_CLASS: &str = "System.Devices.Aep.Bluetooth.Cod.Minor";
const APPEARANCE: &str = "System.Devices.Aep.Bluetooth.Le.Appearance";

/// What Windows has installed for them.
const INSTALLED: &str = "System.Devices.DeviceInstanceId:~<\"BTH\"";
const INSTALLED_FOR: &str = "System.Devices.ContainerId";
/// The battery of a Bluetooth device in percent. There is no name for it, and a name that
/// Windows does not know makes a whole search fail.
const BATTERY: &str = "{104EA319-6EE2-4701-BD47-8DDBF425BBE5} 2";

/// Windows has to load a lot when it is asked for the first time.
const LOOK_TIMEOUT: Duration = Duration::from_secs(10);
/// How long the dock waits for the thread.
const PATIENCE: Duration = Duration::from_millis(100);

#[derive(Debug, Clone, Copy, PartialEq)]
enum Request {
    Look,
    /// Connect this device, or disconnect it.
    Connect(u32, bool),
}

/// Makes the worker look again, once for any number of changes.
#[derive(Clone)]
struct Bell {
    outbox: Outbox<Request>,
    is_rung: Arc<AtomicBool>,
}

impl Bell {
    fn ring(&self) {
        if !self.is_rung.swap(true, Ordering::AcqRel) {
            self.outbox.send(Request::Look);
        }
    }

    /// Call it before looking, so that anything after that rings again.
    fn is_heard(&self) {
        self.is_rung.store(false, Ordering::Release);
    }

    fn handler<T: RuntimeType + 'static>(&self) -> TypedEventHandler<DeviceWatcher, T> {
        let bell = self.clone();
        TypedEventHandler::new(move |_, _| {
            bell.ring();
            Ok(())
        })
    }
}

fn names(properties: &[&str]) -> IIterable<HSTRING> {
    let names: Vec<HSTRING> = properties.iter().map(|name| HSTRING::from(*name)).collect();
    names.into()
}

/// Rings when something about these devices changes.
struct Watch(DeviceWatcher);

impl Watch {
    fn start(
        filter: &str,
        properties: &[&str],
        kind: DeviceInformationKind,
        bell: &Bell,
    ) -> Result<Self> {
        let (filter, names) = (HSTRING::from(filter), names(properties));
        let watcher = DeviceInformation::CreateWatcherWithKindAqsFilterAndAdditionalProperties(
            &filter, &names, kind,
        )?;
        // Windows tells nothing unless somebody listens to all three.
        watcher.Added(&bell.handler::<DeviceInformation>())?;
        watcher.Updated(&bell.handler::<DeviceInformationUpdate>())?;
        watcher.Removed(&bell.handler::<DeviceInformationUpdate>())?;
        watcher.Start()?;
        Ok(Self(watcher))
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        let _ = self.0.Stop();
    }
}

fn find(
    filter: &str,
    properties: &[&str],
    kind: DeviceInformationKind,
    signal: &Arc<Signal>,
) -> Result<DeviceInformationCollection> {
    let (filter, names) = (HSTRING::from(filter), names(properties));
    let search = DeviceInformation::FindAllAsyncWithKindAqsFilterAndAdditionalProperties(
        &filter, &names, kind,
    )?;
    signal.wait(&search, LOOK_TIMEOUT)
}

/// `None` if Windows does not know it.
fn property(device: &DeviceInformation, name: &str) -> Option<IPropertyValue> {
    let properties = device.Properties().ok()?;
    properties.Lookup(&HSTRING::from(name)).ok()?.cast().ok()
}

fn number(device: &DeviceInformation, name: &str) -> Option<u16> {
    property(device, name)?.GetUInt16().ok()
}

/// The name of the hardware behind something. Everything that belongs to one device has
/// the same.
fn hardware_name(id: &GUID) -> Option<String> {
    (*id != GUID::zeroed()).then(|| format!("{id:?}"))
}

fn hardware_of(device: &DeviceInformation, name: &str) -> Option<String> {
    hardware_name(&property(device, name)?.GetGuid().ok()?)
}

fn traits_of(device: &DeviceInformation) -> Traits {
    let words = || {
        let mut words = Array::<HSTRING>::new();
        property(device, CATEGORIES)?
            .GetStringArray(&mut words)
            .ok()?;
        Some(words.iter().map(HSTRING::to_string).collect())
    };
    Traits {
        class: number(device, MAJOR_CLASS).zip(number(device, MINOR_CLASS)),
        appearance: number(device, APPEARANCE),
        categories: words().unwrap_or_default(),
    }
}

fn endpoint_of(device: &DeviceInformation) -> Result<Endpoint> {
    let hardware = hardware_of(device, HARDWARE);
    let is_connected = property(device, IS_CONNECTED).and_then(|value| value.GetBoolean().ok());
    Ok(Endpoint {
        // Without a name for the hardware, this way is the only one.
        hardware: hardware.map_or_else(|| Ok(device.Id()?.to_string()), Ok::<_, Error>)?,
        name: device.Name()?.to_string(),
        kind: traits_of(device).kind(),
        is_connected: is_connected.unwrap_or_default(),
    })
}

/// The batteries that Windows knows, also of devices that are gone.
fn batteries(signal: &Arc<Signal>) -> Result<HashMap<String, u8>> {
    let properties = [BATTERY, INSTALLED_FOR];
    let found = find(
        INSTALLED,
        &properties,
        DeviceInformationKind::Device,
        signal,
    )?;
    let battery = |device: DeviceInformation| {
        let percent = property(&device, BATTERY)?.GetUInt8().ok()?;
        Some((hardware_of(&device, INSTALLED_FOR)?, percent))
    };
    Ok(found.into_iter().filter_map(battery).collect())
}

// ----- audio devices ------------------------------------------------------

/// The hardware that an audio device belongs to.
const AUDIO_HARDWARE: PROPERTYKEY = PKEY_Device_ContainerId;

/// All audio devices with their hardware, also those that are not there now.
fn audio_devices(devices: &IMMDeviceEnumerator) -> Result<Vec<(String, IMMDevice)>> {
    // SAFETY: COM calls. The property store owns its values.
    unsafe {
        let found = devices.EnumAudioEndpoints(eAll, DEVICE_STATE(DEVICE_STATEMASK_ALL))?;
        let hardware = |device: &IMMDevice| {
            let store = device.OpenPropertyStore(STGM_READ).ok()?;
            let value = store.GetValue(&AUDIO_HARDWARE).ok()?;
            hardware_name(&PropVariantToGUID(&value).ok()?)
        };
        let found = (0..found.GetCount()?).filter_map(|index| found.Item(index).ok());
        let found = found.filter_map(|device| Some((hardware(&device)?, device)));
        Ok(found.collect())
    }
}

/// The driver behind an audio device, and what Windows calls it.
fn driver_of(devices: &IMMDeviceEnumerator, device: &IMMDevice) -> Result<(String, IKsControl)> {
    // SAFETY: COM calls. The string is copied and then freed.
    unsafe {
        let topology: IDeviceTopology = device.Activate(CLSCTX_ALL, None)?;
        let id = topology.GetConnector(0)?.GetDeviceIdConnectedTo()?;
        let driver = devices.GetDevice(PCWSTR(id.0));
        let id = take_shell_string(id);
        Ok((id, driver?.Activate(CLSCTX_ALL, None)?))
    }
}

/// Asks the drivers of a device to connect it, or to disconnect it. They answer at once,
/// and then try for some seconds. This is what Windows itself does for a headset.
fn ask_drivers(devices: &IMMDeviceEnumerator, hardware: &str, is_connected: bool) -> Result<()> {
    let request = if is_connected {
        KSPROPERTY_ONESHOT_RECONNECT
    } else {
        KSPROPERTY_ONESHOT_DISCONNECT
    };
    let request = KSIDENTIFIER {
        Anonymous: KSIDENTIFIER_0 {
            Anonymous: KSIDENTIFIER_0_0 {
                Set: KSPROPSETID_BtAudio,
                Id: request.0 as u32,
                Flags: KSPROPERTY_TYPE_GET,
            },
        },
    };
    // One driver plays the music, and another one is for calls. They are listed more than
    // once.
    let mut asked: Vec<String> = Vec::new();
    let mut result = Err(ERROR_NOT_FOUND.into());
    let parts = audio_devices(devices)?.into_iter();
    for (_, device) in parts.filter(|(known, _)| known == hardware) {
        let answer = driver_of(devices, &device).and_then(|(id, driver)| {
            if asked.contains(&id) {
                return Ok(());
            }
            asked.push(id);
            let (size, mut written) = (size_of_val(&request) as u32, 0);
            // SAFETY: the request lives for the call, and there is no value to return.
            unsafe { driver.KsProperty(&request, size, null_mut(), 0, &mut written) }
        });
        // One that agrees is enough.
        if result.is_err() {
            result = answer;
        }
    }
    result
}

// ----- worker -------------------------------------------------------------

struct Finder {
    /// `None` if this PC cannot play sound.
    audio: Option<IMMDeviceEnumerator>,
    numbers: Roster,
}

impl Finder {
    fn look(&mut self, signal: &Arc<Signal>) -> Result<Devices> {
        let properties = [
            IS_CONNECTED,
            HARDWARE,
            CATEGORIES,
            MAJOR_CLASS,
            MINOR_CLASS,
            APPEARANCE,
        ];
        let kind = DeviceInformationKind::AssociationEndpoint;
        let found = find(PAIRED, &properties, kind, signal)?;
        let endpoints: Vec<Endpoint> = found
            .into_iter()
            .filter_map(|device| endpoint_of(&device).ok())
            .collect();
        // The list is worth something without the rest.
        let batteries = batteries(signal).unwrap_or_default();
        let audio = self.audio.as_ref().map(audio_devices);
        let audio = audio.and_then(Result::ok).unwrap_or_default();
        let audio = audio.into_iter().map(|(hardware, _)| hardware).collect();
        let numbers = &mut self.numbers;
        let devices = devices_from(&endpoints, &batteries, &audio, numbers);
        Ok(Devices::Found(devices))
    }

    fn connect(&self, wish: Wish) -> Result<()> {
        let hardware = self.numbers.name(wish.device).ok_or(ERROR_NOT_FOUND)?;
        let audio = self.audio.as_ref().ok_or(ERROR_NOT_FOUND)?;
        ask_drivers(audio, hardware, wish.is_connected)
    }
}

fn serve(requests: &Requests<Request>, board: &Board<Report>) {
    let mut finder = Finder {
        // SAFETY: COM is initialized on this thread.
        audio: unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }.ok(),
        numbers: Roster::default(),
    };
    let bell = Bell {
        outbox: requests.outbox(),
        is_rung: Arc::default(),
    };
    let mut watches: Option<[Result<Watch>; 2]> = None;
    let mut wish: Option<Wish> = None;
    loop {
        match requests.next_until(wish.map(|wish| wish.until)) {
            Wake::Request(Request::Look) => {
                bell.is_heard();
                let found = finder.look(&requests.signal);
                if let Err(error) = &found {
                    tracing::warn!(%error, "cannot list the Bluetooth devices");
                }
                board.write(|report| {
                    let devices = match (found, &report.devices) {
                        (Ok(devices), _) => devices,
                        (Err(_), Devices::Unknown) => Devices::Unavailable,
                        (Err(_), known) => known.clone(),
                    };
                    wish = report.update(devices, wish);
                    report.activity.is_looking = false;
                });
                // Only now, so that the list does not wait for them. They begin with
                // everything that is there, so nothing is missed.
                watches.get_or_insert_with(|| {
                    let devices = DeviceInformationKind::AssociationEndpoint;
                    let installed = DeviceInformationKind::Device;
                    [
                        Watch::start(PAIRED, &[IS_CONNECTED], devices, &bell),
                        Watch::start(INSTALLED, &[BATTERY], installed, &bell),
                    ]
                });
            }
            Wake::Request(Request::Connect(device, is_connected)) => {
                let new = Wish::new(device, is_connected, Instant::now());
                if let Err(error) = finder.connect(new) {
                    tracing::warn!(%error, is_connected, "Windows does not connect a device");
                    board.write(|report| report.refuse(new));
                    continue;
                }
                wish = Some(new);
            }
            Wake::Overdue => {
                if let Some(wish) = wish.take() {
                    board.write(|report| report.give_up(wish));
                }
            }
            Wake::End => break,
        }
    }
}

/// Follows the paired devices, and connects them, for as long as this value exists.
pub struct BluetoothDevices {
    worker: Worker<Request>,
    board: Arc<Board<Report>>,
}

impl BluetoothDevices {
    /// The window is told about every new report with `WM_SYSTEM_CHANGED`.
    pub fn start(window: Option<WindowId>) -> Self {
        let board = Arc::new(Board::new(Report::default(), window));
        let shared = board.clone();
        let worker = Worker::start("bluetooth", move |requests| serve(&requests, &shared));
        Self {
            worker: worker.with_patience(PATIENCE),
            board,
        }
    }

    pub fn look(&self) {
        self.board.write(|report| report.activity.is_looking = true);
        self.worker.send(Request::Look);
    }

    /// Connects a device, or disconnects it.
    pub fn connect(&self, device: u32, is_connected: bool) {
        self.board.write(|report| report.begin(device));
        self.worker.send(Request::Connect(device, is_connected));
    }

    pub fn read(&self) -> Report {
        self.board.read()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn class(major: u16, minor: u16) -> DeviceKind {
        let class = Some((major, minor));
        Traits {
            class,
            ..Traits::default()
        }
        .kind()
    }

    fn appearance(category: u16, subcategory: u16) -> DeviceKind {
        let appearance = Some(category << 6 | subcategory);
        Traits {
            appearance,
            ..Traits::default()
        }
        .kind()
    }

    fn category(text: &str) -> DeviceKind {
        let categories = vec![text.to_owned()];
        Traits {
            categories,
            ..Traits::default()
        }
        .kind()
    }

    #[test]
    fn a_classic_device_is_known_by_its_class() {
        use DeviceKind::*;
        let expected = [
            ((4, 1), Headphones), // headset
            ((4, 2), Headphones), // hands-free
            ((4, 6), Headphones),
            ((4, 5), Speaker),
            ((4, 8), Speaker),  // car
            ((4, 10), Speaker), // hi-fi
            ((5, 0b01_0000), Keyboard),
            ((5, 0b10_0000), Mouse),
            ((5, 0b11_0000), Keyboard), // with a touchpad
            ((5, 0b00_0001), Gamepad),  // joystick
            ((5, 0b00_0010), Gamepad),
            ((2, 3), Phone),
            ((1, 3), Computer),
            ((5, 0), Other),
            ((31, 0), Other),
        ];
        for ((major, minor), kind) in expected {
            assert_eq!(class(major, minor), kind, "class {major}, {minor}");
        }
    }

    #[test]
    fn a_device_with_low_energy_is_known_by_its_appearance() {
        use DeviceKind::*;
        let expected = [
            ((1, 0), Phone),
            ((2, 3), Computer),
            ((15, 1), Keyboard),
            ((15, 2), Mouse),
            ((15, 3), Gamepad),
            ((15, 4), Gamepad),
            ((33, 1), Speaker),
            ((37, 1), Headphones),
            ((3, 0), Other), // watch
            ((15, 0), Other),
        ];
        for ((of, sub), kind) in expected {
            assert_eq!(appearance(of, sub), kind, "appearance {of}, {sub}");
        }
    }

    #[test]
    fn the_words_of_windows_help_where_the_numbers_say_nothing() {
        use DeviceKind::*;
        let expected = [
            ("Communication.Headset.Bluetooth", Headphones),
            ("Audio.Headphone", Headphones),
            ("Audio.Speakerphone", Speaker),
            ("Audio.Speaker", Speaker),
            ("Input.Mouse", Mouse),
            ("Input.Keyboard", Keyboard),
            ("Input.Gaming", Gamepad),
            ("Communication.Phone", Phone),
            ("Computer.Laptop", Computer),
            ("Other", Other),
        ];
        for (text, kind) in expected {
            assert_eq!(category(text), kind, "{text}");
        }
        // An appearance of zero says nothing.
        let phone = Traits {
            class: None,
            appearance: Some(0),
            categories: vec!["Communication.Phone".to_owned()],
        };
        assert_eq!(phone.kind(), Phone);
        assert_eq!(Traits::default().kind(), Other);
    }

    fn endpoint(hardware: &str, name: &str, kind: DeviceKind, is_connected: bool) -> Endpoint {
        Endpoint {
            hardware: hardware.to_owned(),
            name: name.to_owned(),
            kind,
            is_connected,
        }
    }

    fn found(endpoints: &[Endpoint]) -> Vec<Device> {
        let batteries = HashMap::from([("a".to_owned(), 50), ("c".to_owned(), 101)]);
        let audio = HashSet::from(["a".to_owned()]);
        devices_from(endpoints, &batteries, &audio, &mut Roster::default())
    }

    #[test]
    fn a_device_that_can_be_reached_in_two_ways_is_listed_once() {
        let classic = endpoint("a", "Phone", DeviceKind::Phone, false);
        let low_energy = endpoint("a", "", DeviceKind::Other, true);
        for endpoints in [
            [classic.clone(), low_energy.clone()],
            [low_energy.clone(), classic.clone()],
        ] {
            let found = found(&endpoints);
            assert_eq!(found.len(), 1);
            let device = &found[0];
            assert_eq!((&*device.name, device.kind), ("Phone", DeviceKind::Phone));
            assert!(device.is_connected, "one way is enough");
        }
    }

    #[test]
    fn connected_devices_come_first_and_then_the_names() {
        let kind = DeviceKind::Other;
        let found = found(&[
            endpoint("1", "zebra", kind, false),
            endpoint("2", "Beta", kind, true),
            endpoint("3", "alpha", kind, true),
            endpoint("4", "Mouse", kind, false),
        ]);
        let names: Vec<&str> = found.iter().map(|device| &*device.name).collect();
        assert_eq!(names, ["alpha", "Beta", "Mouse", "zebra"]);
    }

    #[test]
    fn a_device_keeps_its_number_when_the_order_changes() {
        let mut numbers = Roster::default();
        let mut look = |first: bool, second: bool| {
            let kind = DeviceKind::Other;
            let endpoints = [
                endpoint("1", "First", kind, first),
                endpoint("2", "Second", kind, second),
            ];
            let (batteries, audio) = (HashMap::new(), HashSet::new());
            let found = devices_from(&endpoints, &batteries, &audio, &mut numbers);
            let number = |device: &Device| (device.name.clone(), device.id);
            found.iter().map(number).collect::<HashMap<_, _>>()
        };
        let before = look(true, false);
        assert_eq!(before.len(), 2);
        assert_eq!(look(false, true), before);
    }

    /// Windows keeps the last value of a device that is not there any more.
    #[test]
    fn only_a_connected_device_has_a_battery() {
        let headset = |is_connected| endpoint("a", "Headset", DeviceKind::Headphones, is_connected);
        assert_eq!(found(&[headset(true)])[0].battery, Some(50));
        assert_eq!(found(&[headset(false)])[0].battery, None);
        let other = endpoint("b", "Mouse", DeviceKind::Mouse, true);
        assert_eq!(found(&[other])[0].battery, None, "it does not tell it");
        let odd = endpoint("c", "Odd", DeviceKind::Other, true);
        assert_eq!(found(&[odd])[0].battery, None, "that is no percentage");
    }

    #[test]
    fn windows_connects_only_what_plays_sound() {
        let headset = endpoint("a", "Headset", DeviceKind::Headphones, false);
        let mouse = endpoint("b", "Mouse", DeviceKind::Mouse, false);
        let found = found(&[headset, mouse]);
        let can_connect: Vec<bool> = found.iter().map(|device| device.can_connect).collect();
        assert_eq!(can_connect, [true, false]);
    }

    fn device(id: u32, is_connected: bool) -> Device {
        Device {
            id,
            name: format!("Device {id}"),
            kind: DeviceKind::Headphones,
            is_connected,
            battery: None,
            can_connect: true,
        }
    }

    fn list(first: bool, second: bool) -> Devices {
        Devices::Found(vec![device(1, first), device(2, second)])
    }

    #[test]
    fn a_wish_ends_when_it_has_come_true() {
        let now = Instant::now();
        let mut report = Report::default();
        assert_eq!(report.update(list(false, false), None), None);
        report.begin(1);
        assert_eq!(report.activity.changing, Some(1));
        let wish = Wish::new(1, true, now);
        // Another device does not matter.
        assert_eq!(report.update(list(false, true), Some(wish)), Some(wish));
        assert_eq!(report.activity.changing, Some(1));
        assert_eq!(report.devices, list(false, true));
        assert_eq!(report.update(list(true, true), Some(wish)), None);
        assert_eq!(report.activity, Activity::default());

        report.begin(1);
        let wish = Wish::new(1, false, now);
        assert_eq!(report.update(list(true, true), Some(wish)), Some(wish));
        assert_eq!(report.update(list(false, true), Some(wish)), None);
        assert_eq!(report.activity, Activity::default());
    }

    #[test]
    fn nobody_waits_for_a_device_that_was_removed() {
        let mut report = Report::default();
        report.begin(3);
        let wish = Wish::new(3, true, Instant::now());
        assert_eq!(report.update(list(false, false), Some(wish)), None);
        assert_eq!(report.activity, Activity::default());
    }

    #[test]
    fn a_device_that_does_not_connect_says_so_until_the_next_try() {
        let mut report = Report::default();
        report.update(list(false, false), None);
        report.begin(1);
        report.give_up(Wish::new(1, true, Instant::now()));
        let expected = Activity {
            failed: Some(1),
            ..Activity::default()
        };
        assert_eq!(report.activity, expected);
        // A new list does not change that, unless it is connected by now.
        report.update(list(false, true), None);
        assert_eq!(report.activity, expected);
        report.update(list(true, true), None);
        assert_eq!(report.activity, Activity::default());

        report.activity = expected;
        report.begin(2);
        assert_eq!(report.activity.failed, None);
        // One that stays connected can be seen without words.
        report.give_up(Wish::new(2, false, Instant::now()));
        assert_eq!(report.activity, Activity::default());
    }

    #[test]
    fn what_windows_refuses_goes_on_in_its_settings() {
        let mut report = Report::default();
        report.begin(2);
        report.refuse(Wish::new(2, true, Instant::now()));
        let expected = Activity {
            refused: Some(2),
            ..Activity::default()
        };
        assert_eq!(report.activity, expected);
    }

    /// A headset that is off takes some seconds, and longer than one that is there.
    #[test]
    fn windows_gets_time_to_look_for_the_device() {
        let now = Instant::now();
        let connecting = Wish::new(1, true, now).until - now;
        let disconnecting = Wish::new(1, false, now).until - now;
        assert!(connecting > disconnecting);
        assert!(connecting <= Duration::from_secs(15));
    }

    fn wait_for(devices: &BluetoothDevices, is_there: impl Fn(&Report) -> bool) -> Report {
        let start = Instant::now();
        loop {
            let report = devices.read();
            if is_there(&report) || start.elapsed() > LOOK_TIMEOUT {
                return report;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// With the devices of this PC, if it has any. Nothing is connected.
    #[test]
    fn the_worker_answers_and_ends_promptly() {
        let devices = BluetoothDevices::start(None);
        devices.look();
        let report = wait_for(&devices, |report| !report.activity.is_looking);
        assert_ne!(report.devices, Devices::Unknown);
        assert_eq!(report.activity, Activity::default());

        // Nobody has this number, so no driver is asked.
        devices.connect(u32::MAX, true);
        let report = wait_for(&devices, |report| report.activity.refused.is_some());
        assert_eq!(report.activity.refused, Some(u32::MAX));
        assert_eq!(report.activity.changing, None);

        let start = Instant::now();
        drop(devices);
        assert!(start.elapsed() < Duration::from_secs(1));
    }

    #[test]
    fn many_changes_ring_the_bell_once() {
        let (sender, rung) = std::sync::mpsc::channel();
        let worker = Worker::start("test", move |requests: Requests<Request>| {
            let bell = Bell {
                outbox: requests.outbox(),
                is_rung: Arc::default(),
            };
            (0..5).for_each(|_| bell.ring());
            let heard = |requests: &Requests<Request>| {
                let soon = Instant::now() + Duration::from_millis(20);
                requests.next_until(Some(soon))
            };
            let first = [heard(&requests), heard(&requests)];
            bell.is_heard();
            bell.ring();
            let _ = sender.send((first, heard(&requests)));
        });
        let (first, second) = rung.recv_timeout(Duration::from_secs(5)).unwrap();
        let look = || Wake::Request(Request::Look);
        assert_eq!(first, [look(), Wake::Overdue]);
        assert_eq!(second, look());
        drop(worker);
    }

    #[test]
    fn a_device_without_a_name_is_still_something() {
        let nameless = endpoint("a", "  ", DeviceKind::Other, false);
        assert_eq!(found(&[nameless])[0].name, "Bluetooth device");
    }
}
