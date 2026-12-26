//! What the user has pinned in the clipboard popover, on the disk: all texts and notes in
//! one list, and each picture in a file of its own.
//!
//! Nothing else of the clipboard is ever written down, and what loses its pin leaves the
//! disk at once. All files are sealed: only the Windows account of the user can read them
//! (see `sealed`). Those of an older version are sealed at the first start.
//!
//! A thread does the work in the order in which it was asked for, and finishes it before
//! the dock ends. A picture that has lost its pin is deleted first of all, because whatever
//! is written may have to wait for the disk. A new one gets its file before the list names
//! it. So a crash can leave a file that no list names, or a name without a file, and the
//! next start forgets both.

use std::borrow::Cow;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use std::{fs, io};

use serde::{Deserialize, Serialize};

use super::clipboard_history::Room;
use super::png;
use super::sealed::{self, is_sealed};
use super::worker::{Board, Requests, Worker};
use crate::config::write_atomic;
use crate::core::clipboard_state::{
    Clip, ClipId, ClipImage, ClipKind, ClipboardState, PrivateText,
};
use crate::core::dib::Dib;
use crate::core::events::WindowId;
use crate::core::password::wipe;

/// A virus scanner may have a file open for a moment.
const TRIES: u32 = 5;
const PAUSE: Duration = Duration::from_millis(40);

// ----- the list -----------------------------------------------------------

#[derive(Serialize, Deserialize)]
struct PinList<'a> {
    #[serde(default)]
    pins: Vec<Pin<'a>>,
}

/// A text, or a picture whose file has the same number.
#[derive(Serialize, Deserialize)]
struct Pin<'a> {
    id: ClipId,
    /// In seconds since 1970.
    copied: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    text: Option<Cow<'a, str>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    image: Option<Picture>,
}

#[derive(Serialize, Deserialize)]
struct Picture {
    width: u32,
    height: u32,
    /// See `Dib::print`.
    print: u64,
}

impl<'a> Pin<'a> {
    fn of(clip: &'a Clip) -> Self {
        let since = clip.copied.duration_since(UNIX_EPOCH).unwrap_or_default();
        let (text, image) = match &clip.content {
            ClipKind::Text(text) => (Some(text.as_str().into()), None),
            ClipKind::Image(image) => {
                let ((width, height), print) = (image.size, image.print);
                let picture = Picture {
                    width,
                    height,
                    print,
                };
                (None, Some(picture))
            }
        };
        Self {
            id: clip.id,
            copied: since.as_secs(),
            text,
            image,
        }
    }

    /// `None` if there is nothing in it.
    fn clip(self) -> Option<Clip> {
        let copied = UNIX_EPOCH.checked_add(Duration::from_secs(self.copied));
        let content = match (self.text, self.image) {
            (Some(text), _) => ClipKind::Text(PrivateText::new(text.into_owned())),
            (None, Some(image)) => {
                let size = (image.width, image.height);
                ClipKind::Image(ClipImage::in_a_file(size, image.print))
            }
            (None, None) => return None,
        };
        Some(Clip {
            id: self.id,
            content,
            copied: copied.unwrap_or(UNIX_EPOCH),
            is_pinned: true,
        })
    }
}

fn write_list(clips: &ClipboardState) -> serde_json::Result<Vec<u8>> {
    let pins: Vec<_> = clips.pins().map(Pin::of).collect();
    // Enough room for nearly every text. One that grows leaves copies of itself behind.
    let letters = |pin: &Pin| 200 + 2 * pin.text.as_ref().map_or(0, |text| text.len());
    let mut bytes = Vec::with_capacity(pins.iter().map(letters).sum());
    serde_json::to_writer_pretty(&mut bytes, &PinList { pins })?;
    Ok(bytes)
}

fn read_list(bytes: &[u8]) -> serde_json::Result<Vec<Clip>> {
    let text = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes);
    let list: PinList = serde_json::from_slice(text)?;
    Ok(list.pins.into_iter().filter_map(Pin::clip).collect())
}

// ----- the files ----------------------------------------------------------

#[derive(Clone)]
struct Files {
    list: PathBuf,
    /// Has the pictures.
    folder: PathBuf,
}

impl Files {
    fn picture(&self, id: ClipId) -> PathBuf {
        self.folder.join(format!("{id}.png"))
    }

    /// The numbers of all pictures. Deletes what was not finished.
    fn pictures(&self) -> BTreeSet<ClipId> {
        let entries = fs::read_dir(&self.folder).into_iter().flatten().flatten();
        let number = |name: &str| name.parse::<ClipId>().ok();
        let mut found = BTreeSet::new();
        for entry in entries {
            let name = entry.file_name();
            let Some((first, end)) = name.to_str().and_then(|name| name.split_once('.')) else {
                continue;
            };
            match (number(first), end) {
                (Some(id), "png") => {
                    found.insert(id);
                }
                (Some(_), "png.tmp") => delete(&entry.path()),
                _ => {} // Whatever it is, it is not ours.
            }
        }
        found
    }

    fn delete_picture(&self, id: ClipId) {
        delete(&self.picture(id));
        // It goes with the last one. Windows refuses that as long as there is any other.
        let _ = fs::remove_dir(&self.folder);
    }

    fn write_picture(&self, id: ClipId, image: &ClipImage) -> bool {
        let dib = image.dib().and_then(Dib::parse);
        let png = dib.map(|dib| png::encode(&dib).map_err(io::Error::from));
        let missing = || Err(io::ErrorKind::NotFound.into());
        let path = self.picture(id);
        let written = png.unwrap_or_else(missing);
        let written = written.and_then(|png| write_sealed(&path, png));
        written
            .map_err(|error| tracing::warn!(%error, "cannot keep a pinned picture"))
            .is_ok()
    }

    fn read_picture(&self, id: ClipId, room: Room) -> Option<ClipImage> {
        let dib = read_sealed(&self.picture(id)).and_then(|mut png| {
            let dib = png::decode(&png).map_err(io::Error::from);
            wipe(&mut png);
            dib
        });
        let dib = dib.map_err(|error| tracing::warn!(%error, "cannot read a pinned picture"));
        ClipImage::read(dib.ok()?, room)
    }

    /// Seals the picture of a version that did not do that.
    fn seal_picture(&self, id: ClipId) {
        let path = self.picture(id);
        let sealed = patiently(|| fs::read(&path)).and_then(|bytes| {
            if is_sealed(&bytes) {
                Ok(())
            } else {
                write_sealed(&path, bytes)
            }
        });
        if let Err(error) = sealed {
            tracing::warn!(%error, "cannot seal a pinned picture");
        }
    }

    /// Replaces the list. One that nobody could read is copied first, and `is_broken` tells
    /// that.
    fn write_list(&self, bytes: Vec<u8>, is_broken: &mut bool) {
        let copy = || {
            let mut copy = self.list.as_os_str().to_owned();
            copy.push(".corrupt");
            fs::copy(&self.list, copy).map(drop)
        };
        let copied = if *is_broken { copy() } else { Ok(()) };
        let written = copied.and_then(|()| {
            *is_broken = false;
            write_sealed(&self.list, bytes)
        });
        if let Err(error) = written {
            tracing::error!(%error, "cannot write down what is pinned");
        }
    }
}

/// Nobody finds the plain bytes later, neither on the disk nor in memory.
fn write_sealed(path: &Path, mut plain: Vec<u8>) -> io::Result<()> {
    let sealed = patiently(|| sealed::seal(&plain));
    wipe(&mut plain);
    let sealed = sealed?;
    patiently(|| write_atomic(path, &sealed))
}

/// The plain bytes, which have to be wiped after their use.
fn read_sealed(path: &Path) -> io::Result<Vec<u8>> {
    patiently(|| fs::read(path)).and_then(sealed::open)
}

/// Tries it a few times, unless there is no such file.
fn patiently<T>(mut work: impl FnMut() -> io::Result<T>) -> io::Result<T> {
    for _ in 1..TRIES {
        match work() {
            Err(error) if error.kind() != io::ErrorKind::NotFound => std::thread::sleep(PAUSE),
            result => return result,
        }
    }
    work()
}

fn delete(path: &Path) {
    match patiently(|| fs::remove_file(path)) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => {
            tracing::warn!(%error, "cannot delete a picture that is not pinned any more");
        }
        _ => {}
    }
}

// ----- the thread ---------------------------------------------------------

/// What the thread has to do.
enum Job {
    /// Writes the picture of a new pin into a file.
    File(ClipId, ClipImage),
    /// Writes down which pins there are.
    List(Vec<u8>),
    /// Seals the picture of an older version.
    Seal(ClipId),
    Delete(ClipId),
    /// The same for a picture that is in memory no longer, but belongs there again.
    TakeBack(ClipId, Room),
    /// Makes a thumbnail that fits into the room.
    Show(ClipId, Room),
    /// Reads all of a picture, to copy it.
    Fetch(ClipId, Room),
}

/// What has become of it.
#[derive(Clone, PartialEq)]
enum Done {
    Filed(ClipId),
    NotFiled(ClipId),
    Shown(ClipId, ClipImage),
    Fetched(ClipId, Option<ClipImage>),
    Back(ClipId, Option<ClipImage>),
}

fn serve(requests: &Requests<Job>, files: &Files, mut is_broken: bool, done: &Board<Vec<Done>>) {
    while let Some(job) = requests.next_to_finish() {
        let result = match job {
            Job::File(id, image) => Some(if files.write_picture(id, &image) {
                Done::Filed(id)
            } else {
                Done::NotFiled(id)
            }),
            Job::List(bytes) => {
                files.write_list(bytes, &mut is_broken);
                None
            }
            Job::Seal(id) => {
                files.seal_picture(id);
                None
            }
            Job::Delete(id) => {
                files.delete_picture(id);
                None
            }
            Job::TakeBack(id, room) => {
                let image = files.read_picture(id, room);
                files.delete_picture(id);
                Some(Done::Back(id, image))
            }
            Job::Show(id, room) => {
                let image = files.read_picture(id, room).map(ClipImage::without_dib);
                image.map(|image| Done::Shown(id, image))
            }
            Job::Fetch(id, room) => Some(Done::Fetched(id, files.read_picture(id, room))),
        };
        if let Some(result) = result {
            done.write(|done| done.push(result));
        }
    }
}

// ----- the store ----------------------------------------------------------

/// All of a picture, or nothing if its file cannot be read.
pub type Fetched = (ClipId, Option<ClipImage>);

/// Keeps the disk in line with the pins, for as long as this exists.
pub struct ClipboardStore {
    files: Files,
    /// Starts as soon as there is something to do.
    worker: Option<Worker<Job>>,
    done: Arc<Board<Vec<Done>>>,
    /// The pictures that have a file, or get one next.
    filed: BTreeSet<ClipId>,
    /// The pins that are in the list, and when they were copied.
    listed: Vec<(ClipId, SystemTime)>,
    /// Nobody could read the list.
    is_broken: bool,
}

impl ClipboardStore {
    /// Reads what was pinned the last time. The pictures are in a folder beside `list`, with
    /// the same name. `window` is told as soon as one of them was read.
    pub fn open(list: PathBuf, window: Option<WindowId>) -> (Self, ClipboardState) {
        let files = Files {
            folder: list.with_extension(""),
            list,
        };
        let mut is_plain = false;
        let list = fs::read(&files.list).and_then(|bytes| {
            is_plain = !is_sealed(&bytes);
            sealed::open(bytes)
        });
        let pins = match list {
            Ok(mut bytes) => {
                let pins = read_list(&bytes);
                wipe(&mut bytes);
                pins.map_err(|error| tracing::warn!(%error, "the list of pins is broken"))
                    .ok()
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => Some(Vec::new()),
            Err(error) => {
                tracing::warn!(%error, "cannot read the list of pins");
                None
            }
        };
        let is_broken = pins.is_none();
        let mut pins = pins.unwrap_or_default();
        let found = files.pictures();
        pins.retain(|pin| !pin.content.is_image() || found.contains(&pin.id));
        let last = found.last().copied().unwrap_or(0);
        let clips = ClipboardState::restore(pins, last);
        let mut store = Self {
            files,
            worker: None,
            done: Arc::new(Board::new(Vec::new(), window)),
            listed: listing(&clips),
            filed: BTreeSet::new(),
            is_broken,
        };
        for id in found {
            if clips.get(id).is_some() {
                store.filed.insert(id);
            } else if !is_broken {
                // Without a list, nobody knows whether it is still needed.
                store.files.delete_picture(id);
            }
        }
        if is_plain && !is_broken {
            store.seal_all(&clips);
        }
        (store, clips)
    }

    /// Nothing was sealed in Phase 3D. The list comes last: as long as it is plain, the next
    /// start does it again.
    fn seal_all(&mut self, clips: &ClipboardState) {
        for id in self.filed.clone() {
            self.send(Job::Seal(id));
        }
        match write_list(clips) {
            Ok(list) => self.send(Job::List(list)),
            Err(error) => tracing::error!(%error, "cannot list the pins"),
        }
    }

    fn send(&mut self, job: Job) {
        let worker = self.worker.get_or_insert_with(|| {
            let (files, done) = (self.files.clone(), self.done.clone());
            let is_broken = self.is_broken;
            let worker = Worker::start("clipboard-pins", move |requests| {
                serve(&requests, &files, is_broken, &done);
            });
            worker.that_finishes()
        });
        worker.send(job);
    }

    /// Brings the disk in line with the pins. `room` is for the thumbnail of a picture that
    /// comes back.
    pub fn follow(&mut self, clips: &ClipboardState, room: Room) {
        for job in self.work(clips, room) {
            self.send(job);
        }
    }

    /// What has to be done for that, in this order.
    fn work(&mut self, clips: &ClipboardState, room: Room) -> Vec<Job> {
        let listing = listing(clips);
        if listing == self.listed {
            return Vec::new();
        }
        let is_pinned = |id: &ClipId| listing.iter().any(|(pin, _)| pin == id);
        let filed = std::mem::take(&mut self.filed).into_iter();
        let (kept, gone): (BTreeSet<_>, BTreeSet<_>) = filed.partition(is_pinned);
        self.filed = kept;
        let mut jobs = Vec::new();
        for id in gone {
            let clip = clips.get(id).map(|clip| &clip.content);
            let is_only_there =
                matches!(clip, Some(ClipKind::Image(image)) if image.dib().is_none());
            jobs.push(if is_only_there {
                Job::TakeBack(id, room)
            } else {
                Job::Delete(id)
            });
        }
        for pin in clips.pins() {
            match &pin.content {
                ClipKind::Image(image) if image.dib().is_some() => {
                    jobs.extend(self.file(pin.id, image));
                }
                _ => {}
            }
        }
        match write_list(clips) {
            Ok(list) => jobs.push(Job::List(list)),
            Err(error) => tracing::error!(%error, "cannot list the pins"),
        }
        self.listed = listing;
        jobs
    }

    /// What gives a picture its file, unless it has one.
    fn file(&mut self, id: ClipId, image: &ClipImage) -> Option<Job> {
        let is_new = self.filed.insert(id);
        is_new.then(|| Job::File(id, image.clone()))
    }

    /// Asks for the thumbnails of pictures that nobody has seen since the start.
    pub fn show_all(&mut self, clips: &ClipboardState, room: Room) {
        for pin in clips.pins() {
            match &pin.content {
                ClipKind::Image(image) if image.thumbnail().is_none() => {
                    self.send(Job::Show(pin.id, room));
                }
                _ => {}
            }
        }
    }

    /// Asks for all of a picture. `deliver` returns it.
    pub fn fetch(&mut self, id: ClipId, room: Room) {
        // Without a file, it is on its way back into memory anyway.
        if self.filed.contains(&id) {
            self.send(Job::Fetch(id, room));
        }
    }

    /// Hands over what was read since the last time, and returns all pictures that have come
    /// out of their files as a whole. `None` if nothing has happened.
    pub fn deliver(&mut self, clips: &mut ClipboardState) -> Option<Vec<Fetched>> {
        let done = self.done.take();
        if done.is_empty() {
            return None;
        }
        let mut fetched = Vec::new();
        for done in done {
            match done {
                Done::Filed(id) if self.filed.contains(&id) => clips.was_filed(id),
                Done::Filed(_) => {}
                // It stays in memory, and is gone after the next start.
                Done::NotFiled(id) => drop(self.filed.remove(&id)),
                Done::Shown(id, image) => clips.fill_in(id, image),
                Done::Fetched(id, image) => fetched.push((id, image)),
                Done::Back(id, Some(image)) => {
                    // Perhaps it was pinned again meanwhile.
                    if clips.get(id).is_some_and(|clip| clip.is_pinned) {
                        if let Some(job) = self.file(id, &image) {
                            self.send(job);
                        }
                    }
                    clips.fill_in(id, image.clone());
                    fetched.push((id, Some(image)));
                }
                Done::Back(id, None) => drop(clips.delete(id)),
            }
        }
        Some(fetched)
    }

    #[cfg(test)]
    fn is_idle(&self) -> bool {
        self.worker.is_none()
    }
}

fn listing(clips: &ClipboardState) -> Vec<(ClipId, SystemTime)> {
    clips.pins().map(|pin| (pin.id, pin.copied)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::dib::tests::{picture, picture_v5};
    use std::time::Instant;
    use tempfile::TempDir;

    const ROOM: Room = (180, 54);

    fn text(text: &str) -> ClipKind {
        ClipKind::Text(PrivateText::new(text.to_owned()))
    }

    fn image(bytes: Vec<u8>) -> ClipKind {
        ClipKind::Image(ClipImage::read(bytes, ROOM).unwrap())
    }

    /// A picture that is a bit different for every `color`.
    fn photo(color: u32) -> ClipKind {
        image(picture(90, 40, |x, y| {
            0xFF00_0000 | color << 16 | x << 8 | y
        }))
    }

    fn open(dir: &TempDir) -> (ClipboardStore, ClipboardState) {
        ClipboardStore::open(dir.path().join("clipboard_pins.json"), None)
    }

    /// All files, with the folder of the pictures.
    fn files(dir: &TempDir) -> Vec<String> {
        let mut found = Vec::new();
        for folder in [dir.path().to_owned(), dir.path().join("clipboard_pins")] {
            let entries = fs::read_dir(folder).into_iter().flatten().flatten();
            let files = entries.filter(|entry| entry.path().is_file());
            found.extend(files.map(|entry| entry.file_name().into_string().unwrap()));
        }
        found.sort();
        found
    }

    /// Only the pictures. As long as the thread works, there may also be a list that is not
    /// finished.
    fn pictures(dir: &TempDir) -> Vec<String> {
        let mut found = files(dir);
        found.retain(|name| name.ends_with(".png"));
        found
    }

    /// Copies something and pins it. Returns its number.
    fn pin(clips: &mut ClipboardState, content: ClipKind) -> ClipId {
        assert!(clips.copy(content, SystemTime::now()));
        let id = clips.clips()[0].id;
        assert!(clips.toggle_pin(id));
        id
    }

    fn picture_of(clips: &ClipboardState, id: ClipId) -> &ClipImage {
        match clips.get(id).map(|clip| &clip.content) {
            Some(ClipKind::Image(image)) => image,
            other => panic!("no picture: {other:?}"),
        }
    }

    /// Takes over whatever comes, until this is so.
    fn until(
        store: &mut ClipboardStore,
        clips: &mut ClipboardState,
        is_so: impl Fn(&ClipboardState, &[Fetched]) -> bool,
    ) -> Vec<Fetched> {
        let (start, mut fetched) = (Instant::now(), Vec::new());
        loop {
            fetched.extend(store.deliver(clips).unwrap_or_default());
            if is_so(clips, &fetched) {
                return fetched;
            }
            assert!(start.elapsed() < Duration::from_secs(10), "it never comes");
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    #[test]
    fn everything_with_a_pin_is_there_again_after_the_next_start() {
        let dir = tempfile::tempdir().unwrap();
        let (mut store, mut clips) = open(&dir);
        assert!(clips.clips().is_empty() && files(&dir).is_empty());
        let clear = picture_v5(30, 20, |x, y| 0x8000_0000 | x << 8 | y);
        pin(&mut clips, image(clear));
        let line = pin(
            &mut clips,
            text("caf\u{e9} \"quoted\" \\ \u{1F600}\r\n\tsecond line"),
        );
        clips.copy(text("nobody wants to keep this"), SystemTime::now());
        let shot = pin(&mut clips, photo(1));
        clips.copy(photo(2), SystemTime::now());
        let note = clips.add_note("buy milk", SystemTime::now()).unwrap();
        store.follow(&clips, ROOM);
        let whole = picture_of(&clips, shot).clone();
        drop(store);
        assert_eq!(files(&dir), ["1.png", "4.png", "clipboard_pins.json"]);

        let (mut store, mut clips) = open(&dir);
        let ids: Vec<_> = clips.clips().iter().map(|clip| clip.id).collect();
        assert_eq!(ids, [note, shot, line, 1], "in the same order");
        assert!(clips.has_only_pins());
        let ClipKind::Text(kept) = &clips.get(line).unwrap().content else {
            panic!("a text");
        };
        assert_eq!(
            kept.as_str(),
            "caf\u{e9} \"quoted\" \\ \u{1F600}\r\n\tsecond line"
        );
        let age = SystemTime::now().duration_since(clips.clips()[0].copied);
        assert!(age.unwrap() < Duration::from_secs(60));

        // A start reads no picture. The popover asks for them, and a copy for one of them.
        assert!(store.is_idle(), "there is not even a thread");
        assert!(picture_of(&clips, shot).thumbnail().is_none());
        store.show_all(&clips, ROOM);
        until(&mut store, &mut clips, |clips, _| {
            [1, shot]
                .iter()
                .all(|id| picture_of(clips, *id).thumbnail().is_some())
        });
        assert_eq!(picture_of(&clips, shot).thumbnail(), whole.thumbnail());
        assert!(picture_of(&clips, shot).dib().is_none());
        store.fetch(shot, ROOM);
        let fetched = until(&mut store, &mut clips, |_, fetched| !fetched.is_empty());
        let [(id, Some(image))] = &fetched[..] else {
            panic!("one picture");
        };
        assert_eq!((*id, image), (shot, &whole));
        let (one, other) = (image.dib().unwrap(), whole.dib().unwrap());
        assert!(Dib::parse(one).unwrap().print() == Dib::parse(other).unwrap().print());
        assert!(picture_of(&clips, shot).dib().is_none(), "it does not stay");
    }

    #[test]
    fn nothing_without_a_pin_is_ever_written_down() {
        let dir = tempfile::tempdir().unwrap();
        let (mut store, mut clips) = open(&dir);
        clips.copy(text("my secret"), SystemTime::now());
        clips.copy(photo(3), SystemTime::now());
        store.follow(&clips, ROOM);
        assert!(store.is_idle() && files(&dir).is_empty());
        pin(&mut clips, text("not a secret"));
        store.follow(&clips, ROOM);
        drop(store);
        assert_eq!(files(&dir), ["clipboard_pins.json"]);
        let list = read_sealed(&dir.path().join("clipboard_pins.json")).unwrap();
        let list = String::from_utf8(list).unwrap();
        assert!(
            list.contains("not a secret") && !list.contains("my secret"),
            "{list}"
        );
        assert!(!list.contains("image"));
    }

    /// What the files of a folder have in them, one after the other.
    fn contents(dir: &TempDir) -> Vec<(String, Vec<u8>)> {
        let read = |name: String| {
            let path = dir.path().join(&name);
            let bytes = fs::read(&path);
            let bytes = bytes.or_else(|_| fs::read(dir.path().join("clipboard_pins").join(&name)));
            (name, bytes.unwrap())
        };
        files(dir).into_iter().map(read).collect()
    }

    fn assert_all_sealed(dir: &TempDir) {
        let contents = contents(dir);
        assert!(!contents.is_empty());
        for (name, bytes) in contents {
            assert!(bytes.starts_with(b"RDCP1\0"), "{name} is plain");
            let has = |part: &[u8]| bytes.windows(part.len()).any(|window| window == part);
            assert!(!has(b"pins") && !has(b"milk") && !has(b"PNG"), "{name}");
        }
    }

    #[test]
    fn nobody_can_read_the_files_without_the_account_of_the_user() {
        let dir = tempfile::tempdir().unwrap();
        let (mut store, mut clips) = open(&dir);
        pin(&mut clips, text("buy milk"));
        pin(&mut clips, photo(1));
        store.follow(&clips, ROOM);
        drop(store);
        assert_eq!(files(&dir), ["2.png", "clipboard_pins.json"]);
        assert_all_sealed(&dir);
        let (store, clips) = open(&dir);
        assert_eq!(clips.clips().len(), 2);
        assert!(store.is_idle(), "nothing has to be sealed again");
    }

    /// As it was written in Phase 3D.
    #[test]
    fn what_an_older_version_has_pinned_stays_and_is_sealed_at_the_next_start() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("clipboard_pins");
        fs::create_dir(&folder).unwrap();
        let ClipKind::Image(whole) = photo(7) else {
            unreachable!()
        };
        let dib = Dib::parse(whole.dib().unwrap()).unwrap();
        fs::write(folder.join("5.png"), png::encode(&dib).unwrap()).unwrap();
        let (width, height) = whole.size;
        let list = format!(
            "{{\n  \"pins\": [\n    {{ \"id\": 9, \"copied\": 1790000000, \"text\": \"buy milk\" }},\n    \
             {{ \"id\": 5, \"copied\": 1780000000, \"image\": {{ \"width\": {width}, \
             \"height\": {height}, \"print\": {} }} }}\n  ]\n}}",
            whole.print
        );
        fs::write(dir.path().join("clipboard_pins.json"), list).unwrap();

        let check = |clips: &ClipboardState| {
            let ids: Vec<_> = clips.clips().iter().map(|clip| clip.id).collect();
            assert_eq!(ids, [9, 5]);
            assert_eq!(clips.get(9).unwrap().content, text("buy milk"));
        };
        let (store, clips) = open(&dir);
        check(&clips);
        drop(store);
        assert_eq!(files(&dir), ["5.png", "clipboard_pins.json"]);
        assert_all_sealed(&dir);

        let (mut store, mut clips) = open(&dir);
        check(&clips);
        assert!(store.is_idle());
        store.fetch(5, ROOM);
        let fetched = until(&mut store, &mut clips, |_, fetched| !fetched.is_empty());
        assert_eq!(fetched[0].1.as_ref(), Some(&whole));
    }

    /// Such as after the folder was copied to another PC.
    #[test]
    fn a_list_of_somebody_else_is_kept_as_a_broken_one() {
        let dir = tempfile::tempdir().unwrap();
        let (mut store, mut clips) = open(&dir);
        pin(&mut clips, text("mine"));
        store.follow(&clips, ROOM);
        drop(store);
        let path = dir.path().join("clipboard_pins.json");
        let mut foreign = fs::read(&path).unwrap();
        let last = foreign.len() - 1;
        foreign[last] ^= 1;
        fs::write(&path, &foreign).unwrap();
        let (mut store, mut clips) = open(&dir);
        assert!(clips.clips().is_empty() && store.is_idle());
        assert!(fs::read(&path).unwrap() == foreign);
        pin(&mut clips, text("new"));
        store.follow(&clips, ROOM);
        drop(store);
        let copy = dir.path().join("clipboard_pins.json.corrupt");
        assert!(fs::read(copy).unwrap() == foreign);
        assert_eq!(open(&dir).1.clips().len(), 1);
    }

    #[test]
    fn a_picture_leaves_the_disk_together_with_its_pin() {
        let dir = tempfile::tempdir().unwrap();
        let (mut store, mut clips) = open(&dir);
        let (one, two) = (pin(&mut clips, photo(1)), pin(&mut clips, photo(2)));
        store.follow(&clips, ROOM);
        until(&mut store, &mut clips, |clips, _| {
            [one, two]
                .iter()
                .all(|id| picture_of(clips, *id).dib().is_none())
        });
        assert_eq!(pictures(&dir), ["1.png", "2.png"]);

        // Without its pin, it belongs into memory, and only there.
        clips.toggle_pin(one);
        store.follow(&clips, ROOM);
        until(&mut store, &mut clips, |clips, _| {
            picture_of(clips, one).dib().is_some()
        });
        assert_eq!(pictures(&dir), ["2.png"]);
        assert_eq!(ClipKind::Image(picture_of(&clips, one).clone()), photo(1));

        clips.delete(two);
        store.follow(&clips, ROOM);
        drop(store);
        assert_eq!(files(&dir), ["clipboard_pins.json"]);
        assert!(
            !dir.path().join("clipboard_pins").exists(),
            "nor its folder"
        );
        assert!(open(&dir).1.clips().is_empty());
    }

    /// To write something, the disk may need a while. A picture that the user does not want
    /// to keep must not wait for that.
    #[test]
    fn what_has_lost_its_pin_goes_before_anything_is_written() {
        let dir = tempfile::tempdir().unwrap();
        let (mut store, mut clips) = open(&dir);
        let order = |store: &mut ClipboardStore, clips: &ClipboardState| -> Vec<String> {
            let jobs = store.work(clips, ROOM);
            let name = |job: &Job| match job {
                Job::File(id, _) => format!("file {id}"),
                Job::List(_) => "list".to_owned(),
                Job::Seal(id) => format!("seal {id}"),
                Job::Delete(id) => format!("delete {id}"),
                Job::TakeBack(id, _) => format!("take back {id}"),
                Job::Show(id, _) | Job::Fetch(id, _) => format!("read {id}"),
            };
            jobs.iter().map(name).collect()
        };
        let (one, two) = (pin(&mut clips, photo(1)), pin(&mut clips, photo(2)));
        assert_eq!(order(&mut store, &clips), ["file 2", "file 1", "list"]);
        assert!(order(&mut store, &clips).is_empty(), "nothing is new");
        clips.was_filed(one);
        clips.toggle_pin(one);
        clips.delete(two);
        let three = pin(&mut clips, photo(3));
        assert_eq!(
            order(&mut store, &clips),
            ["take back 1", "delete 2", "file 3", "list"]
        );
        clips.delete(three);
        assert_eq!(order(&mut store, &clips), ["delete 3", "list"]);
    }

    /// The dock may have ended before the list was written.
    #[test]
    fn a_name_without_a_file_is_forgotten() {
        let dir = tempfile::tempdir().unwrap();
        let (mut store, mut clips) = open(&dir);
        let (gone, note) = (pin(&mut clips, photo(1)), pin(&mut clips, text("note")));
        store.follow(&clips, ROOM);
        drop(store);
        let folder = dir.path().join("clipboard_pins");
        fs::remove_file(folder.join(format!("{gone}.png"))).unwrap();
        let (_, clips) = open(&dir);
        let ids: Vec<_> = clips.clips().iter().map(|clip| clip.id).collect();
        assert_eq!(ids, [note]);
    }

    #[test]
    fn a_picture_whose_pin_comes_back_at_once_keeps_its_file() {
        let dir = tempfile::tempdir().unwrap();
        let (mut store, mut clips) = open(&dir);
        let id = pin(&mut clips, photo(1));
        store.follow(&clips, ROOM);
        until(&mut store, &mut clips, |clips, _| {
            picture_of(clips, id).dib().is_none()
        });
        for _ in 0..3 {
            // Nobody has looked at the results meanwhile. It can be copied all the same.
            clips.toggle_pin(id);
            store.follow(&clips, ROOM);
            clips.toggle_pin(id);
            store.follow(&clips, ROOM);
            store.fetch(id, ROOM);
            let fetched = until(&mut store, &mut clips, |_, fetched| !fetched.is_empty());
            assert!(matches!(&fetched[..], [(copied, Some(_))] if *copied == id));
            until(&mut store, &mut clips, |_, _| {
                dir.path().join("clipboard_pins/1.png").exists()
            });
        }
        store.fetch(id, ROOM);
        let fetched = until(&mut store, &mut clips, |_, fetched| !fetched.is_empty());
        assert!(fetched[0].1.is_some());
        drop(store);
        assert_eq!(files(&dir), ["1.png", "clipboard_pins.json"]);
        assert_eq!(open(&dir).1.clips().len(), 1);
    }

    #[test]
    fn clearing_the_pins_leaves_no_picture() {
        let dir = tempfile::tempdir().unwrap();
        let (mut store, mut clips) = open(&dir);
        pin(&mut clips, photo(1));
        pin(&mut clips, photo(2));
        pin(&mut clips, text("three"));
        store.follow(&clips, ROOM);
        assert!(!clips.clear() && clips.clear_pins());
        store.follow(&clips, ROOM);
        drop(store);
        assert_eq!(files(&dir), ["clipboard_pins.json"]);
        assert!(open(&dir).1.clips().is_empty());
    }

    /// A crash can leave a picture that no list names.
    #[test]
    fn files_that_belong_to_no_pin_are_deleted_at_the_next_start() {
        let dir = tempfile::tempdir().unwrap();
        let (mut store, mut clips) = open(&dir);
        pin(&mut clips, photo(1));
        store.follow(&clips, ROOM);
        drop(store);
        let folder = dir.path().join("clipboard_pins");
        for name in ["7.png", "8.png.tmp", "mine.png", "9.txt"] {
            fs::write(folder.join(name), b"anything").unwrap();
        }
        let (_, mut clips) = open(&dir);
        assert_eq!(
            files(&dir),
            ["1.png", "9.txt", "clipboard_pins.json", "mine.png"]
        );
        assert_eq!(clips.clips().len(), 1);
        assert_eq!(pin(&mut clips, text("next")), 8, "a new number");

        // The other way round: its picture was deleted by hand.
        fs::remove_file(folder.join("1.png")).unwrap();
        assert!(open(&dir).1.clips().is_empty());
    }

    #[test]
    fn a_broken_list_is_kept_and_so_are_its_pictures() {
        let dir = tempfile::tempdir().unwrap();
        let (mut store, mut clips) = open(&dir);
        pin(&mut clips, photo(1));
        store.follow(&clips, ROOM);
        drop(store);
        let list = dir.path().join("clipboard_pins.json");
        let broken = "{ \"pins\": [ { \"id\": 1, ";
        fs::write(&list, broken).unwrap();
        let (mut store, mut clips) = open(&dir);
        assert!(clips.clips().is_empty());
        assert_eq!(files(&dir), ["1.png", "clipboard_pins.json"]);
        assert_eq!(fs::read_to_string(&list).unwrap(), broken);
        assert_eq!(
            pin(&mut clips, photo(2)),
            2,
            "the old picture keeps its number"
        );
        store.follow(&clips, ROOM);
        drop(store);
        let copy = dir.path().join("clipboard_pins.json.corrupt");
        assert_eq!(fs::read_to_string(copy).unwrap(), broken);
        assert_eq!(open(&dir).1.clips().len(), 1);
    }

    #[test]
    fn a_list_can_be_edited_by_hand() {
        let dir = tempfile::tempdir().unwrap();
        let list = "\u{feff}{ \"pins\": [ { \"id\": 3, \"copied\": 18446744073709551615, \
                    \"text\": \"mine\" }, { \"id\": 4, \"copied\": 1 } ], \"more\": true }";
        fs::write(dir.path().join("clipboard_pins.json"), list).unwrap();
        let (_, clips) = open(&dir);
        assert_eq!(clips.clips().len(), 1);
        assert_eq!(clips.clips()[0].id, 3);
    }

    #[test]
    fn a_picture_whose_file_is_gone_cannot_be_copied() {
        let dir = tempfile::tempdir().unwrap();
        let (mut store, mut clips) = open(&dir);
        let id = pin(&mut clips, photo(1));
        store.follow(&clips, ROOM);
        until(&mut store, &mut clips, |clips, _| {
            picture_of(clips, id).dib().is_none()
        });
        fs::remove_file(dir.path().join("clipboard_pins/1.png")).unwrap();
        store.fetch(id, ROOM);
        let fetched = until(&mut store, &mut clips, |_, fetched| !fetched.is_empty());
        assert!(fetched[0].1.is_none());
        assert!(clips.get(id).is_some(), "the user decides about it");
        // Without its pin, there is nothing left of it.
        clips.toggle_pin(id);
        store.follow(&clips, ROOM);
        until(&mut store, &mut clips, |clips, _| clips.get(id).is_none());
    }
}
