//! Listens to what the PC plays, for the wave on the dock.
//!
//! The thread takes a copy of the sound from the output, up to 30 times a second, and
//! only while something can be heard. Then it sleeps until an app begins to play. Some
//! apps keep their stream open without a sound. Meanwhile, the thread only looks at the
//! level meter of Windows, twice a second.

use std::sync::Arc;
use std::time::{Duration, Instant};

use windows::core::{Interface, Result};
use windows::Win32::Media::Audio::Endpoints::IAudioMeterInformation;
use windows::Win32::Media::Audio::{
    eConsole, eRender, AudioSessionStateActive, IAudioCaptureClient, IAudioClient,
    IAudioSessionControl2, IAudioSessionEvents, IAudioSessionManager2, IAudioSessionNotification,
    IMMDevice, IMMDeviceEnumerator, IMMNotificationClient, MMDeviceEnumerator,
    AUDCLNT_BUFFERFLAGS_SILENT, AUDCLNT_E_UNSUPPORTED_FORMAT, AUDCLNT_SHAREMODE_SHARED,
    AUDCLNT_STREAMFLAGS_LOOPBACK, WAVEFORMATEX, WAVEFORMATEXTENSIBLE,
};
use windows::Win32::Media::KernelStreaming::WAVE_FORMAT_EXTENSIBLE;
use windows::Win32::Media::Multimedia::{KSDATAFORMAT_SUBTYPE_IEEE_FLOAT, WAVE_FORMAT_IEEE_FLOAT};
use windows::Win32::System::Com::{CoCreateInstance, CoTaskMemFree, CLSCTX_ALL};
use windows::Win32::System::Threading::{
    CreateWaitableTimerExW, GetCurrentProcessId, SetWaitableTimer, WaitForSingleObject,
    CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, TIMER_ALL_ACCESS,
};

use super::audio_events::{AudioEvent, AudioWatch};
use super::window::WM_WAVE_MOVED;
use super::worker::{Board, Outbox, Requests, Wake, Worker};
use super::OwnedHandle;
use crate::core::events::WindowId;
use crate::core::spectrum::{Ripple, Spectrum, SILENCE};

/// 30 frames in a second.
const FRAME: Duration = Duration::from_micros(33_333);
/// How often the thread looks at the meter while an app plays silence.
const PEEK: Duration = Duration::from_millis(500);
/// How much sound Windows keeps for the thread, in units of 100 ns.
const BUFFER: i64 = 2_000_000;
/// How long the dock waits for the thread.
const PATIENCE: Duration = Duration::from_millis(100);

/// The format of the mixture that an output plays.
struct MixFormat(*mut WAVEFORMATEX);

impl MixFormat {
    /// The number of channels and the samples in a second. Windows always mixes floating
    /// point numbers, so everything else is `None`.
    fn of_floats(&self) -> Option<(usize, f32)> {
        // SAFETY: Windows returned a valid format, and says in it how long it is.
        unsafe {
            let format = self.0.read_unaligned();
            let is_float = match u32::from(format.wFormatTag) {
                WAVE_FORMAT_IEEE_FLOAT => true,
                WAVE_FORMAT_EXTENSIBLE => {
                    let format = self.0.cast::<WAVEFORMATEXTENSIBLE>().read_unaligned();
                    let kind = format.SubFormat;
                    kind == KSDATAFORMAT_SUBTYPE_IEEE_FLOAT
                }
                _ => false,
            };
            let (channels, bits) = (format.nChannels, format.wBitsPerSample);
            let is_usable = is_float && bits == 32 && channels > 0;
            is_usable.then_some((channels.into(), format.nSamplesPerSec as f32))
        }
    }
}

impl Drop for MixFormat {
    fn drop(&mut self) {
        // SAFETY: the caller of `GetMixFormat` owns the memory.
        unsafe { CoTaskMemFree(Some(self.0.cast_const().cast())) };
    }
}

/// A copy of everything that an output plays.
struct Loopback {
    client: IAudioClient,
    capture: IAudioCaptureClient,
    channels: usize,
    rate: f32,
}

impl Loopback {
    fn start(device: &IMMDevice) -> Result<Self> {
        // SAFETY: COM calls. The format is valid until the end of the block.
        unsafe {
            let client: IAudioClient = device.Activate(CLSCTX_ALL, None)?;
            let format = MixFormat(client.GetMixFormat()?);
            let (channels, rate) = format.of_floats().ok_or(AUDCLNT_E_UNSUPPORTED_FORMAT)?;
            let (mode, flags) = (AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_LOOPBACK);
            client.Initialize(mode, flags, BUFFER, 0, format.0, None)?;
            let capture = client.GetService()?;
            client.Start()?;
            Ok(Self {
                client,
                capture,
                channels,
                rate,
            })
        }
    }

    /// Passes on what was played since the last time.
    fn read(&self, spectrum: &mut Spectrum) -> Result<()> {
        // SAFETY: the buffer has `frames` samples for each channel, and is not used
        // after it was released.
        unsafe {
            while self.capture.GetNextPacketSize()? > 0 {
                let (mut data, mut frames, mut flags) = (std::ptr::null_mut(), 0, 0);
                self.capture
                    .GetBuffer(&mut data, &mut frames, &mut flags, None, None)?;
                let count = frames as usize;
                if data.is_null() || flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0 {
                    spectrum.hear(std::iter::repeat_n(0.0, count));
                } else {
                    let samples = data.cast::<f32>();
                    let samples = std::slice::from_raw_parts(samples, count * self.channels);
                    spectrum.hear(samples.chunks_exact(self.channels).map(mono));
                }
                self.capture.ReleaseBuffer(frames)?;
            }
        }
        Ok(())
    }
}

impl Drop for Loopback {
    fn drop(&mut self) {
        // SAFETY: a COM call.
        unsafe {
            let _ = self.client.Stop();
        }
    }
}

fn mono(channels: &[f32]) -> f32 {
    channels.iter().sum::<f32>() / channels.len() as f32
}

/// The output in use, and the apps that have a stream on it.
struct Output {
    apps: Vec<IAudioSessionControl2>,
    hears_apps: IAudioSessionEvents,
    hears_new: IAudioSessionNotification,
    manager: IAudioSessionManager2,
    meter: IAudioMeterInformation,
    device: IMMDevice,
}

impl Output {
    fn open(devices: &IMMDeviceEnumerator, outbox: &Outbox<AudioEvent>) -> Result<Self> {
        let watch = || AudioWatch::new(outbox.clone(), |event| event);
        // SAFETY: COM calls.
        unsafe {
            let device = devices.GetDefaultAudioEndpoint(eRender, eConsole)?;
            let manager: IAudioSessionManager2 = device.Activate(CLSCTX_ALL, None)?;
            let hears_new = watch().into();
            manager.RegisterSessionNotification(&hears_new)?;
            Ok(Self {
                apps: Vec::new(),
                hears_apps: watch().into(),
                hears_new,
                manager,
                meter: device.Activate(CLSCTX_ALL, None)?,
                device,
            })
        }
    }

    /// Follows the apps that are there now. Returns whether one of them plays.
    fn look(&mut self) -> bool {
        self.leave_apps();
        let mut plays = false;
        // SAFETY: COM calls. What is registered here is taken back in `leave_apps`.
        unsafe {
            let list = self.manager.GetSessionEnumerator();
            let count = list.as_ref().map_or(0, |list| list.GetCount().unwrap_or(0));
            for index in 0..count {
                let app = list.as_ref().map(|list| list.GetSession(index)?.cast());
                let Ok(Ok(app)) = app.map(|app: Result<IAudioSessionControl2>| app) else {
                    continue;
                };
                // The copy that this thread takes has a session as well.
                if app.GetProcessId() == Ok(GetCurrentProcessId()) {
                    continue;
                }
                plays |= app.GetState() == Ok(AudioSessionStateActive);
                let followed = app.RegisterAudioSessionNotification(&self.hears_apps);
                if followed.is_ok() {
                    self.apps.push(app);
                }
            }
        }
        plays
    }

    fn leave_apps(&mut self) {
        for app in self.apps.drain(..) {
            // SAFETY: it was registered in `look`.
            unsafe {
                let _ = app.UnregisterAudioSessionNotification(&self.hears_apps);
            }
        }
    }

    fn is_loud(&self) -> bool {
        // SAFETY: a COM call.
        unsafe { self.meter.GetPeakValue() }.is_ok_and(|peak| peak > SILENCE)
    }
}

impl Drop for Output {
    fn drop(&mut self) {
        self.leave_apps();
        // SAFETY: registered in `open`.
        unsafe {
            let _ = self.manager.UnregisterSessionNotification(&self.hears_new);
        }
    }
}

/// Beats 30 times a second. The usual timers of Windows only know steps of 16 ms, and
/// the wave would stumble.
struct Metronome {
    timer: Option<OwnedHandle>,
    next: Instant,
}

impl Metronome {
    fn new() -> Self {
        let flags = CREATE_WAITABLE_TIMER_HIGH_RESOLUTION;
        // SAFETY: a plain call. The handle is closed when it is dropped.
        let timer = unsafe { CreateWaitableTimerExW(None, None, flags, TIMER_ALL_ACCESS.0) };
        Self {
            timer: timer.ok().map(OwnedHandle),
            next: Instant::now(),
        }
    }

    /// Waits for the next beat. Whoever is late never gets two of them in a row.
    fn wait(&mut self) {
        let now = Instant::now();
        self.next = (self.next + FRAME).max(now + FRAME / 4).min(now + FRAME);
        let left = self.next - now;
        let set = self.timer.as_ref().filter(|timer| {
            let due = -(left.as_nanos() as i64 / 100);
            // SAFETY: the timer is alive, and the time is relative.
            unsafe { SetWaitableTimer(timer.0, &due, 0, None, None, false) }.is_ok()
        });
        match set {
            // SAFETY: as above. The wait ends in any case.
            Some(timer) => unsafe {
                WaitForSingleObject(timer.0, 2 * FRAME.as_millis() as u32);
            },
            None => std::thread::sleep(left),
        }
    }
}

struct Ear<'a> {
    requests: &'a Requests<AudioEvent>,
    board: &'a Board<Ripple>,
    devices: IMMDeviceEnumerator,
    output: Option<Output>,
    /// An app has an open stream, with or without a sound.
    plays: bool,
    metronome: Metronome,
}

impl Ear<'_> {
    fn hear_of(&mut self, event: AudioEvent) {
        if event == AudioEvent::Outputs {
            self.output = None;
            self.output = Output::open(&self.devices, &self.requests.outbox())
                .map_err(|error| tracing::debug!(%error, "nothing to listen to"))
                .ok();
        }
        if event != AudioEvent::Volumes {
            self.plays = self.output.as_mut().is_some_and(Output::look);
        }
    }

    /// Sleeps while it is silent, and listens while it is not.
    fn live(&mut self) {
        self.hear_of(AudioEvent::Outputs);
        let mut has_begun = self.plays;
        loop {
            let is_loud = || self.output.as_ref().is_some_and(Output::is_loud);
            if self.plays && (has_begun || is_loud()) {
                let heard = self.listen();
                self.board.write(|ripple| *ripple = Ripple::default());
                match heard {
                    Ok(true) => {}
                    Ok(false) => return,
                    Err(error) => {
                        tracing::debug!(%error, "cannot listen any more");
                        self.plays = false; // Until Windows reports something.
                    }
                }
            }
            has_begun = false;
            let deadline = self.plays.then(|| Instant::now() + PEEK);
            match self.requests.next_until(deadline) {
                Wake::End => return,
                Wake::Overdue => {}
                Wake::Request(event) => {
                    let played = self.plays;
                    self.hear_of(event);
                    has_begun = self.plays && !played;
                }
            }
        }
    }

    /// Follows the sound until it has been silent for a while. Returns `false` if the
    /// thread has to end.
    fn listen(&mut self) -> Result<bool> {
        let Some(output) = &self.output else {
            return Ok(true);
        };
        let stream = Loopback::start(&output.device)?;
        let mut spectrum = Spectrum::new(stream.rate);
        let start = Instant::now();
        let mut last = start;
        loop {
            self.metronome.wait();
            loop {
                match self.requests.next_until(Some(Instant::now())) {
                    Wake::End => return Ok(false),
                    Wake::Overdue => break,
                    Wake::Request(event) => {
                        self.hear_of(event);
                        if event == AudioEvent::Outputs {
                            return Ok(true); // The sound may come from elsewhere now.
                        }
                    }
                }
            }
            stream.read(&mut spectrum)?;
            let elapsed = last.elapsed();
            last += elapsed;
            let look = spectrum.look(elapsed);
            let mut ripple = Ripple {
                bands: look.bands,
                time: (last - start).as_secs_f32(),
            };
            if ripple.is_still() {
                ripple = Ripple::default(); // Nobody has to draw it again.
            }
            self.board.write(|shown| *shown = ripple);
            if look.is_over {
                return Ok(true);
            }
        }
    }
}

fn serve(requests: &Requests<AudioEvent>, board: &Board<Ripple>) {
    // SAFETY: COM is initialized on this thread.
    let devices = unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) };
    let devices: IMMDeviceEnumerator = match devices {
        Ok(devices) => devices,
        Err(error) => return tracing::warn!(%error, "no audio devices"),
    };
    let watch: IMMNotificationClient = AudioWatch::new(requests.outbox(), |event| event).into();
    // SAFETY: as above. The watch is unregistered below.
    let watching = unsafe { devices.RegisterEndpointNotificationCallback(&watch) };
    let mut ear = Ear {
        requests,
        board,
        devices,
        output: None,
        plays: false,
        metronome: Metronome::new(),
    };
    ear.live();
    ear.output = None;
    if watching.is_ok() {
        // SAFETY: registered above.
        unsafe {
            let _ = ear.devices.UnregisterEndpointNotificationCallback(&watch);
        }
    }
}

/// Listens for as long as this value exists.
pub struct AudioWave {
    _worker: Worker<AudioEvent>,
    board: Arc<Board<Ripple>>,
}

impl AudioWave {
    /// The window is told about every move of the wave with `WM_WAVE_MOVED`.
    pub fn start(window: Option<WindowId>) -> Self {
        let board = Board::new(Ripple::default(), window).with_message(WM_WAVE_MOVED);
        let board = Arc::new(board);
        let shared = board.clone();
        let worker = Worker::start("wave", move |requests| serve(&requests, &shared));
        Self {
            _worker: worker.with_patience(PATIENCE),
            board,
        }
    }

    pub fn read(&self) -> Ripple {
        self.board.read()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::platform::live_test_lock;
    use windows::Win32::System::Com::CoTaskMemAlloc;

    #[test]
    fn the_format_of_the_mixture_is_understood() {
        let format = |tag: u32, channels, bits, kind| {
            let format = WAVEFORMATEXTENSIBLE {
                Format: WAVEFORMATEX {
                    wFormatTag: tag as u16,
                    nChannels: channels,
                    nSamplesPerSec: 48_000,
                    wBitsPerSample: bits,
                    ..Default::default()
                },
                SubFormat: kind,
                ..Default::default()
            };
            // SAFETY: as large as the format, and freed when `MixFormat` is dropped.
            let format = unsafe {
                let memory = CoTaskMemAlloc(size_of::<WAVEFORMATEXTENSIBLE>()).cast();
                std::ptr::write_unaligned(memory, format);
                MixFormat(memory.cast())
            };
            format.of_floats()
        };
        let float = KSDATAFORMAT_SUBTYPE_IEEE_FLOAT;
        let other = windows::core::GUID::from_u128(1);
        let (plain, extensible) = (WAVE_FORMAT_IEEE_FLOAT, WAVE_FORMAT_EXTENSIBLE);
        assert_eq!(format(plain, 2, 32, other), Some((2, 48_000.0)));
        assert_eq!(format(extensible, 8, 32, float), Some((8, 48_000.0)));
        assert_eq!(format(extensible, 2, 32, other), None);
        assert_eq!(format(plain, 2, 16, float), None);
        assert_eq!(format(plain, 0, 32, float), None);
        assert_eq!(format(1, 2, 16, other), None, "whole numbers");
    }

    #[test]
    fn all_channels_are_heard() {
        assert_eq!(mono(&[0.5]), 0.5);
        assert_eq!(mono(&[1.0, 0.0]), 0.5);
        assert_eq!(mono(&[0.4, 0.4, 0.4, 0.4]), 0.4);
    }

    #[test]
    fn the_metronome_never_beats_more_than_30_times_a_second() {
        let mut metronome = Metronome::new();
        assert!(metronome.timer.is_some());
        metronome.wait();
        let start = Instant::now();
        (0..10).for_each(|_| metronome.wait());
        let time = start.elapsed();
        assert!(time > 9 * FRAME, "{time:?}");
        assert!(time < 20 * FRAME, "{time:?}");
        // After a long pause, it does not catch up.
        std::thread::sleep(4 * FRAME);
        let start = Instant::now();
        (0..3).for_each(|_| metronome.wait());
        assert!(start.elapsed() > 2 * FRAME);
    }

    /// Whatever this PC plays right now. The test is silent.
    #[test]
    fn the_worker_ends_promptly_in_any_state() {
        let _live = live_test_lock();
        for wait in [0, 30, 300] {
            let wave = AudioWave::start(None);
            std::thread::sleep(Duration::from_millis(wait));
            assert!(wave
                .read()
                .bands
                .iter()
                .all(|band| (0.0..=1.0).contains(band)));
            let start = Instant::now();
            drop(wave);
            assert!(start.elapsed() < Duration::from_millis(700));
        }
    }
}
