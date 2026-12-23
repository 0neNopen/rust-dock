//! What is playing, from the media controls of Windows.
//!
//! Nusa shows the media most of the time, so this is an option that is off by
//! default. Even then, it is connected to Windows only while the Control Center is
//! open.

use std::sync::Arc;
use std::time::Duration;

use windows::core::{Interface, Result, HSTRING};
use windows::Foundation::TypedEventHandler;
use windows::Media::Control::{
    GlobalSystemMediaTransportControlsSession as WindowsSession,
    GlobalSystemMediaTransportControlsSessionManager as Manager,
    GlobalSystemMediaTransportControlsSessionPlaybackStatus as PlaybackStatus,
};
use windows::Storage::Streams::{DataReader, IRandomAccessStreamReference};
use windows::Win32::Foundation::E_INVALIDARG;
use windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory, GUID_WICPixelFormat32bppPBGRA, IWICImagingFactory,
    WICBitmapDitherTypeNone, WICBitmapInterpolationModeFant, WICBitmapPaletteTypeCustom,
    WICDecodeMetadataCacheOnDemand, WICRect,
};
use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER};
use windows_future::IAsyncOperation;

use super::icons::IconImage;
use super::worker::{Board, Outbox, Requests, Signal, Worker};
use crate::core::events::WindowId;

const TIMEOUT: Duration = Duration::from_secs(2);
/// A new track causes several events in a row.
const SETTLE: Duration = Duration::from_millis(20);
/// Side of the artwork: 48 DIPs on a display with 200 %.
const ARTWORK_PX: u32 = 96;
const ARTWORK_RADIUS: f32 = 20.0;
const MAX_ARTWORK_BYTES: u64 = 16 << 20;

/// A small square picture. Two are equal if they were made from the same file.
#[derive(Debug, Clone)]
pub struct Artwork {
    pub hash: u64,
    pub image: Arc<IconImage>,
}

impl PartialEq for Artwork {
    fn eq(&self, other: &Self) -> bool {
        self.hash == other.hash
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Track {
    pub title: String,
    /// The artist, or the app if there is none.
    pub subtitle: String,
    pub is_playing: bool,
    pub artwork: Option<Artwork>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub enum Media {
    /// Windows has not answered yet.
    #[default]
    Unknown,
    Nothing,
    Track(Track),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MediaCommand {
    Previous,
    PlayPause,
    Next,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Message {
    Wake,
    Rest,
    /// Another app plays now.
    SessionChanged,
    /// The app plays something else, or was paused.
    TrackChanged,
    Command(MediaCommand),
}

/// The thread behind the media card. It ends when this is dropped.
pub struct MediaWatch {
    worker: Worker<Message>,
    board: Arc<Board<Media>>,
}

impl MediaWatch {
    /// `window` receives `WM_SYSTEM_CHANGED` when there is something to `read`.
    pub fn start(window: Option<WindowId>) -> Self {
        let board = Arc::new(Board::new(Media::Unknown, window));
        let copy = board.clone();
        Self {
            worker: Worker::start("media", move |requests| serve(&requests, &copy)),
            board,
        }
    }

    /// Follows the media until `rest`.
    pub fn wake(&self) {
        self.worker.send(Message::Wake);
    }

    /// Lets go of everything from Windows.
    pub fn rest(&self) {
        self.worker.send(Message::Rest);
    }

    pub fn send(&self, command: MediaCommand) {
        self.worker.send(Message::Command(command));
    }

    pub fn read(&self) -> Media {
        self.board.read()
    }
}

fn serve(requests: &Requests<Message>, board: &Board<Media>) {
    let mut player: Option<Player> = None;
    while let Some(batch) = requests.next_batch(SETTLE) {
        let mut has_failed = false;
        for message in batch {
            match (message, &mut player) {
                (Message::Wake, None) => match Player::connect(requests) {
                    Ok(connected) => player = Some(connected),
                    Err(error) => {
                        tracing::debug!(%error, "no media controls");
                        has_failed = true;
                    }
                },
                (Message::Rest, _) => player = None,
                (Message::SessionChanged, Some(player)) => player.follow(requests.outbox()),
                (Message::Command(command), Some(player)) => {
                    if let Err(error) = player.command(command, &requests.signal) {
                        tracing::warn!(%error, ?command, "the player did not answer");
                    }
                }
                _ => {}
            }
        }
        if let Some(player) = &mut player {
            let media = player.read(&requests.signal);
            board.write(|latest| *latest = media);
        } else if has_failed {
            board.write(|latest| *latest = Media::Nothing);
        }
    }
}

/// The app that has the media controls right now.
struct Session {
    session: WindowsSession,
    track_watch: Option<i64>,
    playback_watch: Option<i64>,
}

impl Session {
    fn new(session: WindowsSession, outbox: Outbox<Message>) -> Self {
        let copy = outbox.clone();
        let on_track = TypedEventHandler::new(move |_, _| {
            copy.send(Message::TrackChanged);
            Ok(())
        });
        let on_playback = TypedEventHandler::new(move |_, _| {
            outbox.send(Message::TrackChanged);
            Ok(())
        });
        Self {
            track_watch: session.MediaPropertiesChanged(&on_track).ok(),
            playback_watch: session.PlaybackInfoChanged(&on_playback).ok(),
            session,
        }
    }

    fn track(&self, signal: &Arc<Signal>, known: Option<&Artwork>) -> Result<Track> {
        let text = |text: Result<HSTRING>| {
            let text = text.map(|text| text.to_string()).unwrap_or_default();
            text.trim().to_owned()
        };
        let properties = signal.wait(&self.session.TryGetMediaPropertiesAsync()?, TIMEOUT)?;
        let (mut title, mut subtitle) = (text(properties.Title()), text(properties.Artist()));
        if title.is_empty() || subtitle.is_empty() {
            let app = app_name(&text(self.session.SourceAppUserModelId()));
            let empty = if title.is_empty() {
                &mut title
            } else {
                &mut subtitle
            };
            *empty = app;
        }
        let picture = properties
            .Thumbnail()
            .and_then(|picture| read_picture(&picture, signal));
        let artwork = picture.ok().and_then(|picture| {
            let hash = fnv1a(&picture);
            if let Some(known) = known.filter(|known| known.hash == hash) {
                return Some(known.clone());
            }
            let mut image = decode(&picture)
                .map_err(|error| tracing::debug!(%error, "cannot decode the artwork"))
                .ok()?;
            round_corners(&mut image, ARTWORK_RADIUS);
            Some(Artwork {
                hash,
                image: Arc::new(image),
            })
        });
        let status = self.session.GetPlaybackInfo()?.PlaybackStatus()?;
        Ok(Track {
            title,
            subtitle,
            is_playing: status == PlaybackStatus::Playing,
            artwork,
        })
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        if let Some(watch) = self.track_watch {
            let _ = self.session.RemoveMediaPropertiesChanged(watch);
        }
        if let Some(watch) = self.playback_watch {
            let _ = self.session.RemovePlaybackInfoChanged(watch);
        }
    }
}

struct Player {
    manager: Manager,
    watch: Option<i64>,
    session: Option<Session>,
    /// Kept, so that a picture is decoded only once.
    artwork: Option<Artwork>,
}

impl Player {
    fn connect(requests: &Requests<Message>) -> Result<Self> {
        let manager = requests.signal.wait(&Manager::RequestAsync()?, TIMEOUT)?;
        let outbox = requests.outbox();
        let on_change = TypedEventHandler::new(move |_, _| {
            outbox.send(Message::SessionChanged);
            Ok(())
        });
        let mut player = Self {
            watch: manager.CurrentSessionChanged(&on_change).ok(),
            manager,
            session: None,
            artwork: None,
        };
        player.follow(requests.outbox());
        Ok(player)
    }

    fn follow(&mut self, outbox: Outbox<Message>) {
        // An error stands for "none".
        let session = self.manager.GetCurrentSession().ok();
        self.session = session.map(|session| Session::new(session, outbox));
    }

    fn read(&mut self, signal: &Arc<Signal>) -> Media {
        let Some(session) = &self.session else {
            return Media::Nothing;
        };
        match session.track(signal, self.artwork.as_ref()) {
            Ok(track) => {
                self.artwork.clone_from(&track.artwork);
                Media::Track(track)
            }
            Err(error) => {
                tracing::debug!(%error, "cannot read the track");
                Media::Nothing
            }
        }
    }

    fn command(&self, command: MediaCommand, signal: &Arc<Signal>) -> Result<()> {
        let Some(Session { session, .. }) = &self.session else {
            return Ok(());
        };
        let done = match command {
            MediaCommand::Previous => session.TrySkipPreviousAsync()?,
            MediaCommand::PlayPause => session.TryTogglePlayPauseAsync()?,
            MediaCommand::Next => session.TrySkipNextAsync()?,
        };
        signal.wait(&done, TIMEOUT).map(|_| ())
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        if let Some(watch) = self.watch {
            let _ = self.manager.RemoveCurrentSessionChanged(watch);
        }
    }
}

/// The name of an app for people, from its application ID or its file.
///
/// `Brave.UserData.Profile8` becomes `Brave`.
fn app_name(id: &str) -> String {
    // "Publisher.Product_hash!App" is an app from a package.
    let packaged = id.split_once('!');
    let name = match packaged {
        Some((family, app)) if app.is_empty() || app.eq_ignore_ascii_case("app") => {
            family.split('_').next().unwrap_or_default()
        }
        Some((_, app)) => app,
        None => id,
    };
    let name = name.rsplit(['\\', '/']).next().unwrap_or_default();
    let before = |end: &str| {
        let position = name.to_ascii_lowercase().find(end);
        position.unwrap_or(name.len())
    };
    // Browsers append the folder of the profile.
    let name = &name[..before(".userdata").min(before(".exe"))];
    let name = match packaged {
        Some(_) => name.rsplit('.').next().unwrap_or_default(),
        None => name,
    };
    match name.to_ascii_lowercase().as_str() {
        "msedge" => "Edge".to_owned(),
        "zunemusic" => "Media Player".to_owned(),
        "vlc" => "VLC".to_owned(),
        "308046b0af4a39cb" => "Firefox".to_owned(),
        _ => {
            let mut letters = name.chars();
            let first = letters.next().into_iter().flat_map(char::to_uppercase);
            first.chain(letters).collect()
        }
    }
}

/// The 64-bit FNV-1a hash.
fn fnv1a(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |hash, byte| {
        (hash ^ u64::from(*byte)).wrapping_mul(0x0100_0000_01b3)
    })
}

fn read_picture(picture: &IRandomAccessStreamReference, signal: &Arc<Signal>) -> Result<Vec<u8>> {
    let stream = signal.wait(&picture.OpenReadAsync()?, TIMEOUT)?;
    let size = stream.Size()?;
    if size == 0 || size > MAX_ARTWORK_BYTES {
        return Err(E_INVALIDARG.into());
    }
    let reader = DataReader::CreateDataReader(&stream.GetInputStreamAt(0)?)?;
    let load: IAsyncOperation<u32> = reader.LoadAsync(size as u32)?.cast()?;
    let mut bytes = vec![0; signal.wait(&load, TIMEOUT)? as usize];
    reader.ReadBytes(&mut bytes)?;
    Ok(bytes)
}

/// The largest square from the middle of a picture, scaled to `ARTWORK_PX`.
fn decode(picture: &[u8]) -> Result<IconImage> {
    // SAFETY: plain COM calls on a thread that has initialized COM. The stream
    // reads from `picture`, which outlives it, and the pixels fit their buffer.
    unsafe {
        let factory: IWICImagingFactory =
            CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
        let stream = factory.CreateStream()?;
        stream.InitializeFromMemory(picture)?;
        let decoder = factory.CreateDecoderFromStream(
            &stream,
            std::ptr::null(),
            WICDecodeMetadataCacheOnDemand,
        )?;
        let frame = decoder.GetFrame(0)?;
        let (mut width, mut height) = (0, 0);
        frame.GetSize(&mut width, &mut height)?;
        let side = width.min(height);
        let square = WICRect {
            X: ((width - side) / 2) as i32,
            Y: ((height - side) / 2) as i32,
            Width: side as i32,
            Height: side as i32,
        };
        let clipper = factory.CreateBitmapClipper()?;
        clipper.Initialize(&frame, &square)?;
        let scaler = factory.CreateBitmapScaler()?;
        scaler.Initialize(
            &clipper,
            ARTWORK_PX,
            ARTWORK_PX,
            WICBitmapInterpolationModeFant,
        )?;
        let converter = factory.CreateFormatConverter()?;
        converter.Initialize(
            &scaler,
            &GUID_WICPixelFormat32bppPBGRA,
            WICBitmapDitherTypeNone,
            None,
            0.0,
            WICBitmapPaletteTypeCustom,
        )?;
        let mut bgra = vec![0; (ARTWORK_PX * ARTWORK_PX * 4) as usize];
        converter.CopyPixels(std::ptr::null(), ARTWORK_PX * 4, &mut bgra)?;
        Ok(IconImage {
            width: ARTWORK_PX,
            height: ARTWORK_PX,
            bgra,
        })
    }
}

/// Fades the corners out along a circle, with premultiplied alpha.
fn round_corners(image: &mut IconImage, radius: f32) {
    let (width, height) = (image.width as f32, image.height as f32);
    for (index, pixel) in image.bgra.chunks_exact_mut(4).enumerate() {
        let index = index as u32;
        let x = (index % image.width) as f32 + 0.5;
        let y = (index / image.width) as f32 + 0.5;
        // How far the pixel is inside the corner square, from the circle's center.
        let dx = (radius - x.min(width - x)).max(0.0);
        let dy = (radius - y.min(height - y)).max(0.0);
        let coverage = (radius + 0.5 - dx.hypot(dy)).clamp(0.0, 1.0);
        if coverage < 1.0 {
            for channel in pixel {
                *channel = (f32::from(*channel) * coverage).round() as u8;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::platform::{live_test_lock, OleGuard};
    use std::time::Instant;

    #[test]
    fn app_names_carry_no_technical_parts() {
        for (id, name) in [
            ("Brave.UserData.Profile8", "Brave"),
            ("Brave", "Brave"),
            ("Chrome.UserData.Default", "Chrome"),
            ("MSEdge.UserData.Profile1", "Edge"),
            ("MSEdge", "Edge"),
            ("chrome.exe", "Chrome"),
            ("Spotify.exe", "Spotify"),
            ("C:\\Program Files\\VideoLAN\\VLC\\vlc.exe", "VLC"),
            ("SpotifyAB.SpotifyMusic_zpdnekdrzrea0!Spotify", "Spotify"),
            (
                "Microsoft.ZuneMusic_8wekyb3d8bbwe!Microsoft.ZuneMusic",
                "Media Player",
            ),
            ("Contoso.TinyPlayer_8wekyb3d8bbwe!App", "TinyPlayer"),
            ("308046B0AF4A39CB", "Firefox"),
            ("firefox.exe", "Firefox"),
            ("", ""),
            ("!", ""),
        ] {
            assert_eq!(app_name(id), name, "{id}");
        }
        for id in [
            "Brave.UserData.Profile8",
            "x.UserData.y.exe",
            "a.EXE",
            "b_1234567890123!App",
        ] {
            let name = app_name(id);
            let lower = name.to_lowercase();
            assert!(!lower.contains("userdata") && !lower.contains("profile"));
            assert!(!lower.ends_with(".exe") && !name.contains(['!', '_', '\\']));
        }
    }

    #[test]
    fn hashes_follow_the_fnv_1a_reference() {
        assert_eq!(fnv1a(b""), 0xcbf2_9ce4_8422_2325);
        assert_eq!(fnv1a(b"a"), 0xaf63_dc4c_8601_ec8c);
        assert_eq!(fnv1a(b"foobar"), 0x8594_4171_f739_67e8);
        assert_ne!(fnv1a(&[1, 2]), fnv1a(&[2, 1]));
    }

    /// A 24-bit bitmap file of one color, except for its outer columns.
    fn bitmap(width: i32, height: i32) -> Vec<u8> {
        let stride = ((width * 3 + 3) / 4 * 4) as usize;
        let size = stride * height as usize;
        let mut file = b"BM".to_vec();
        for value in [54 + size as u32, 0, 54, 40, width as u32, height as u32] {
            file.extend(value.to_le_bytes());
        }
        file.extend([1, 0, 24, 0]);
        file.extend([0; 24]);
        for _ in 0..height {
            let row = (0..width).flat_map(|x| {
                let is_outside = x < (width - height) / 2 || x >= (width + height) / 2;
                [if is_outside { 0 } else { 200 }, 100, 50]
            });
            let row: Vec<u8> = row.collect();
            file.extend(&row);
            file.extend(vec![0; stride - row.len()]);
        }
        file
    }

    #[test]
    fn artwork_becomes_a_small_square_from_the_middle() {
        let _ole = OleGuard::new().unwrap();
        for (width, height) in [(320, 180), (100, 100)] {
            let image = decode(&bitmap(width, height)).unwrap();
            assert_eq!((image.width, image.height), (ARTWORK_PX, ARTWORK_PX));
            assert_eq!(image.bgra.len(), (ARTWORK_PX * ARTWORK_PX * 4) as usize);
            let middle = (ARTWORK_PX * ARTWORK_PX / 2 + ARTWORK_PX / 2) as usize * 4;
            assert_eq!(image.bgra[middle..middle + 4], [200, 100, 50, 255]);
            let near_the_edge = 4 * 4;
            assert_eq!(image.bgra[near_the_edge], 200, "the sides are cut off");
        }
        assert!(decode(b"this is no picture").is_err());
        assert!(decode(&[]).is_err());
    }

    #[test]
    fn the_corners_of_artwork_are_cut_smoothly() {
        let mut image = IconImage {
            width: 40,
            height: 40,
            bgra: vec![200; 40 * 40 * 4],
        };
        round_corners(&mut image, 10.0);
        let at = |x: usize, y: usize| image.bgra[(y * 40 + x) * 4 + 3];
        for (x, y) in [(0, 0), (39, 0), (0, 39), (39, 39)] {
            assert_eq!(at(x, y), 0);
        }
        for (x, y) in [(20, 0), (0, 20), (39, 20), (20, 39), (5, 5), (20, 20)] {
            assert_eq!(at(x, y), 200, "{x},{y}");
        }
        let edge: Vec<_> = (0..10).map(|x| at(x, 0)).collect();
        assert!(
            edge.iter().any(|alpha| (1..200).contains(alpha)),
            "{edge:?}"
        );
        assert_eq!(edge, (30..40).rev().map(|x| at(x, 39)).collect::<Vec<_>>());
        assert_eq!(edge, (0..10).map(|y| at(0, y)).collect::<Vec<_>>());
    }

    /// Reads what is playing on this PC, if anything, and controls nothing.
    #[test]
    fn the_watch_answers_rests_and_ends_promptly() {
        let _live = live_test_lock();
        let watch = MediaWatch::start(None);
        for _ in 0..2 {
            watch.wake();
            let start = Instant::now();
            while watch.read() == Media::Unknown {
                assert!(start.elapsed() < Duration::from_secs(8), "no answer");
                std::thread::sleep(Duration::from_millis(5));
            }
            watch.rest();
        }
        watch.wake();
        let start = Instant::now();
        drop(watch);
        assert!(
            start.elapsed() < Duration::from_secs(1),
            "{:?}",
            start.elapsed()
        );
    }
}
