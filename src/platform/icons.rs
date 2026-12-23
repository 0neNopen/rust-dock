//! High-resolution app icons, extracted on a background STA thread.

use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;
use std::thread::JoinHandle;

use windows::core::HSTRING;
use windows::Win32::Foundation::{LPARAM, SIZE, WPARAM};
use windows::Win32::Graphics::Gdi::{
    CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, GdiFlush, GetDIBits, GetObjectW,
    SelectObject, BITMAP, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS, HBITMAP,
};
use windows::Win32::Storage::FileSystem::FILE_ATTRIBUTE_NORMAL;
use windows::Win32::System::Com::{
    CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE,
};
use windows::Win32::System::Threading::{
    GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_BELOW_NORMAL,
};
use windows::Win32::UI::Shell::{
    IShellItemImageFactory, SHCreateItemFromParsingName, SHGetFileInfoW, SHFILEINFOW, SHGFI_FLAGS,
    SHGFI_ICON, SHGFI_LARGEICON, SHGFI_USEFILEATTRIBUTES, SIIGBF_ICONONLY,
};
use windows::Win32::UI::WindowsAndMessaging::{
    DestroyIcon, DrawIconEx, PostMessageW, DI_NORMAL, HICON,
};

use super::hwnd;
use super::win_tracker::shell_path;
use super::window::WM_ICONS_READY;
use crate::core::events::WindowId;

/// Upper bound for icon dimensions, in pixels.
pub const MAX_ICON_PX: u32 = 512;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IconRequest {
    pub key: String,
    /// A program or a shortcut.
    pub path: String,
    pub aumid: Option<String>,
    pub size: u32,
}

/// Premultiplied, top-down BGRA pixels.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IconImage {
    pub width: u32,
    pub height: u32,
    pub bgra: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IconResult {
    pub key: String,
    pub image: Option<IconImage>,
}

/// How the color channels of a source relate to its alpha channel.
///
/// The pixels do not tell: a dark icon with straight alpha looks like a
/// premultiplied one, and would get bright fringes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AlphaKind {
    /// `IShellItemImageFactory::GetImage`.
    Straight,
    /// `DrawIconEx` on a cleared bitmap, which blends with black.
    Premultiplied,
}

/// Turns whatever GDI and the shell return into premultiplied BGRA.
pub fn normalize_alpha(bgra: &mut [u8], kind: AlphaKind) {
    let mut any_alpha = false;
    let mut any_color = false;
    let mut straight = kind == AlphaKind::Straight;
    for pixel in bgra.chunks_exact(4) {
        let brightest = pixel[0].max(pixel[1]).max(pixel[2]);
        any_alpha |= pixel[3] != 0;
        any_color |= brightest != 0;
        // Impossible with premultiplied alpha, whatever the source promises.
        straight |= brightest > pixel[3];
    }
    for pixel in bgra.chunks_exact_mut(4) {
        if !any_alpha && any_color {
            // Icons from before Windows XP carry no alpha channel.
            pixel[3] = 255;
        } else if straight {
            let alpha = u32::from(pixel[3]);
            for channel in &mut pixel[..3] {
                *channel = ((u32::from(*channel) * alpha + 127) / 255) as u8;
            }
        }
    }
}

fn bitmap_info(width: i32, height: i32) -> BITMAPINFO {
    BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: width,
            // Negative height selects top-down rows.
            biHeight: -height,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    }
}

fn is_valid_size(width: i32, height: i32) -> bool {
    let range = 1..=MAX_ICON_PX as i32;
    range.contains(&width) && range.contains(&height)
}

/// Reads a bitmap from the shell and deletes it.
fn read_bitmap(bitmap: HBITMAP) -> Option<IconImage> {
    // SAFETY: the bitmap is owned here. The buffer matches the described size.
    unsafe {
        let mut info = BITMAP::default();
        let described = GetObjectW(
            bitmap.into(),
            size_of::<BITMAP>() as i32,
            Some((&raw mut info).cast()),
        );
        let (width, height) = (info.bmWidth, info.bmHeight.abs());
        let mut image = None;
        if described != 0 && is_valid_size(width, height) {
            let mut bgra = vec![0u8; (width * height * 4) as usize];
            let dc = CreateCompatibleDC(None);
            let rows = GetDIBits(
                dc,
                bitmap,
                0,
                height as u32,
                Some(bgra.as_mut_ptr().cast()),
                &mut bitmap_info(width, height),
                DIB_RGB_COLORS,
            );
            let _ = DeleteDC(dc);
            if rows == height {
                normalize_alpha(&mut bgra, AlphaKind::Straight);
                image = Some(IconImage {
                    width: width as u32,
                    height: height as u32,
                    bgra,
                });
            }
        }
        let _ = DeleteObject(bitmap.into());
        image
    }
}

/// The preferred source: scaled from the largest image in the file or package.
fn shell_item_icon(path: &str, size: u32) -> Option<IconImage> {
    let size = SIZE {
        cx: size as i32,
        cy: size as i32,
    };
    // SAFETY: COM is initialized on the worker thread.
    let bitmap = unsafe {
        let factory: IShellItemImageFactory =
            SHCreateItemFromParsingName(&HSTRING::from(path), None).ok()?;
        factory.GetImage(size, SIIGBF_ICONONLY).ok()?
    };
    read_bitmap(bitmap)
}

/// The classic icon of a file, or the one of its type when the file does not
/// exist any more.
fn file_info_icon(path: &str, size: u32) -> Option<IconImage> {
    const OWN: SHGFI_FLAGS = SHGFI_FLAGS(SHGFI_ICON.0 | SHGFI_LARGEICON.0);
    query_file_icon(path, size, OWN)
        .or_else(|| query_file_icon(path, size, OWN | SHGFI_USEFILEATTRIBUTES))
}

fn query_file_icon(path: &str, size: u32, flags: SHGFI_FLAGS) -> Option<IconImage> {
    let mut info = SHFILEINFOW::default();
    // SAFETY: `info` is valid for its size, and the icon is destroyed below.
    unsafe {
        let found = SHGetFileInfoW(
            &HSTRING::from(path),
            FILE_ATTRIBUTE_NORMAL,
            Some(&mut info),
            size_of::<SHFILEINFOW>() as u32,
            flags,
        );
        if found == 0 || info.hIcon.is_invalid() {
            return None;
        }
        let image = render_icon(info.hIcon, size);
        let _ = DestroyIcon(info.hIcon);
        image
    }
}

/// # Safety
/// `icon` must be a valid icon handle.
unsafe fn render_icon(icon: HICON, size: u32) -> Option<IconImage> {
    let side = size as i32;
    let len = (size * size * 4) as usize;
    let mut bits: *mut c_void = std::ptr::null_mut();
    let info = bitmap_info(side, side);
    let bitmap = CreateDIBSection(None, &info, DIB_RGB_COLORS, &mut bits, None, 0).ok()?;
    if bits.is_null() {
        let _ = DeleteObject(bitmap.into());
        return None;
    }
    let dc = CreateCompatibleDC(None);
    let previous = SelectObject(dc, bitmap.into());
    // GDI writes to this memory, so no Rust reference to it may exist yet.
    std::ptr::write_bytes(bits.cast::<u8>(), 0, len);
    let drawn = DrawIconEx(dc, 0, 0, icon, side, side, 0, None, DI_NORMAL).is_ok();
    let _ = GdiFlush();
    let image = drawn.then(|| {
        let mut bgra = std::slice::from_raw_parts(bits.cast::<u8>(), len).to_vec();
        normalize_alpha(&mut bgra, AlphaKind::Premultiplied);
        IconImage {
            width: size,
            height: size,
            bgra,
        }
    });
    SelectObject(dc, previous);
    let _ = DeleteDC(dc);
    let _ = DeleteObject(bitmap.into());
    image
}

fn extract_icon(request: &IconRequest) -> Option<IconImage> {
    let size = request.size.clamp(16, MAX_ICON_PX);
    let path = shell_path(&request.path, request.aumid.as_deref());
    shell_item_icon(&path, size)
        .or_else(|| shell_item_icon(&request.path, size))
        .or_else(|| file_info_icon(&request.path, size))
}

/// Serves requests until the queue closes or `stop` is set.
fn run_worker(
    requests: &Receiver<IconRequest>,
    results: &Sender<IconResult>,
    stop: &AtomicBool,
    mut extract: impl FnMut(&IconRequest) -> Option<IconImage>,
    notify: impl Fn(),
) {
    while let Ok(request) = requests.recv() {
        if stop.load(Ordering::Acquire) {
            return;
        }
        let image = extract(&request);
        let key = request.key;
        if stop.load(Ordering::Acquire) || results.send(IconResult { key, image }).is_err() {
            return;
        }
        notify();
    }
}

/// Owns the extraction thread and joins it on drop.
pub struct IconWorker {
    requests: Option<Sender<IconRequest>>,
    results: Receiver<IconResult>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl IconWorker {
    /// `notify` receives `WM_ICONS_READY` for every result.
    pub fn start(notify: Option<WindowId>) -> Self {
        let (requests, request_rx) = channel();
        let (result_tx, results) = channel();
        let stop = Arc::new(AtomicBool::new(false));
        let worker_stop = stop.clone();
        let thread = std::thread::Builder::new()
            .name("icon-worker".into())
            .spawn(move || {
                // SAFETY: COM is balanced on this thread, and every shell object
                // is released before the thread ends.
                unsafe {
                    let com =
                        CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE);
                    let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL);
                    let post = || {
                        if let Some(id) = notify {
                            let _ =
                                PostMessageW(Some(hwnd(id)), WM_ICONS_READY, WPARAM(0), LPARAM(0));
                        }
                    };
                    run_worker(&request_rx, &result_tx, &worker_stop, extract_icon, post);
                    if com.is_ok() {
                        CoUninitialize();
                    }
                }
            })
            .map_err(|error| tracing::error!(%error, "cannot start the icon worker"))
            .ok();
        Self {
            requests: Some(requests),
            results,
            stop,
            thread,
        }
    }

    pub fn request(&mut self, request: IconRequest) {
        if let Some(requests) = &self.requests {
            let _ = requests.send(request);
        }
    }

    pub fn drain(&mut self) -> Vec<IconResult> {
        self.results.try_iter().collect()
    }
}

impl Drop for IconWorker {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        // Closing the queue wakes a worker that is waiting for work.
        self.requests = None;
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;
    use std::sync::atomic::Ordering;
    use std::sync::mpsc::channel;
    use std::time::{Duration, Instant};

    fn request(key: &str) -> IconRequest {
        IconRequest {
            key: key.into(),
            path: String::new(),
            aumid: None,
            size: 64,
        }
    }

    #[test]
    fn straight_alpha_is_premultiplied() {
        let mut pixels = [200, 100, 50, 128, 255, 255, 255, 255, 9, 9, 9, 0];
        normalize_alpha(&mut pixels, AlphaKind::Straight);
        assert_eq!(pixels, [100, 50, 25, 128, 255, 255, 255, 255, 0, 0, 0, 0]);
    }

    /// No channel exceeds its alpha here, so the pixels alone look fine.
    #[test]
    fn dark_straight_icons_are_premultiplied_too() {
        let mut pixels = [40, 40, 40, 128, 40, 40, 40, 64, 40, 40, 40, 255];
        normalize_alpha(&mut pixels, AlphaKind::Straight);
        assert_eq!(pixels, [20, 20, 20, 128, 10, 10, 10, 64, 40, 40, 40, 255]);
    }

    #[test]
    fn a_wrong_promise_of_premultiplied_pixels_is_noticed() {
        let mut pixels = [200, 100, 50, 128];
        normalize_alpha(&mut pixels, AlphaKind::Premultiplied);
        assert_eq!(pixels, [100, 50, 25, 128]);
    }

    #[test]
    fn existing_programs_get_their_own_icon_and_missing_ones_a_generic_icon() {
        let _live = crate::platform::live_test_lock();
        let _ole = crate::platform::OleGuard::new().unwrap();
        let generic = file_info_icon("C:\\missing\\nothing.exe", 32).unwrap();
        let own = file_info_icon("C:\\Windows\\explorer.exe", 32).unwrap();
        assert_ne!(own, generic);
    }

    #[test]
    fn premultiplied_pixels_are_left_alone() {
        let mut pixels = [100, 50, 25, 128, 0, 0, 0, 0, 255, 0, 0, 255];
        let before = pixels;
        normalize_alpha(&mut pixels, AlphaKind::Premultiplied);
        assert_eq!(pixels, before);
    }

    #[test]
    fn legacy_bitmaps_without_alpha_become_opaque() {
        for kind in [AlphaKind::Straight, AlphaKind::Premultiplied] {
            let mut pixels = [10, 20, 30, 0, 0, 0, 0, 0];
            normalize_alpha(&mut pixels, kind);
            assert_eq!(pixels, [10, 20, 30, 255, 0, 0, 0, 255]);
        }
    }

    #[test]
    fn a_fully_empty_bitmap_stays_transparent() {
        let mut pixels = [0; 8];
        normalize_alpha(&mut pixels, AlphaKind::Straight);
        assert_eq!(pixels, [0; 8]);
    }

    #[test]
    fn the_worker_answers_every_request_and_ends_with_its_queue() {
        let (tx, rx) = channel();
        let (result_tx, result_rx) = channel();
        tx.send(request("a")).unwrap();
        tx.send(request("b")).unwrap();
        drop(tx);
        let notified = Cell::new(0);
        let extract = |r: &IconRequest| {
            (r.key == "a").then(|| IconImage {
                width: 1,
                height: 1,
                bgra: vec![0; 4],
            })
        };
        run_worker(&rx, &result_tx, &AtomicBool::new(false), extract, || {
            notified.set(notified.get() + 1)
        });
        let results: Vec<_> = result_rx.try_iter().collect();
        assert_eq!(results.len(), 2);
        assert!(results[0].image.is_some() && results[1].image.is_none());
        assert_eq!(notified.get(), 2);
    }

    #[test]
    fn the_stop_flag_skips_the_backlog() {
        let (tx, rx) = channel();
        let (result_tx, result_rx) = channel();
        (0..100).for_each(|i| tx.send(request(&i.to_string())).unwrap());
        let stop = AtomicBool::new(false);
        let extract = |_: &IconRequest| {
            stop.store(true, Ordering::Relaxed);
            None
        };
        run_worker(&rx, &result_tx, &stop, extract, || {});
        assert!(result_rx.try_iter().count() <= 1);
    }

    #[test]
    fn dropping_an_idle_worker_returns_promptly() {
        let worker = IconWorker::start(None);
        let started = Instant::now();
        drop(worker);
        assert!(started.elapsed() < Duration::from_secs(2));
    }

    #[test]
    fn a_real_icon_is_sharp_and_premultiplied() {
        let mut worker = IconWorker::start(None);
        worker.request(IconRequest {
            path: "C:\\Windows\\explorer.exe".into(),
            size: 96,
            ..request("explorer")
        });
        let started = Instant::now();
        let image = loop {
            if let Some(result) = worker.drain().pop() {
                break result.image.expect("explorer.exe has an icon");
            }
            assert!(started.elapsed() < Duration::from_secs(20));
            std::thread::sleep(Duration::from_millis(10));
        };
        assert!(image.width >= 64 && image.height >= 64);
        assert_eq!(image.bgra.len(), (image.width * image.height * 4) as usize);
        let pixels = || image.bgra.chunks_exact(4);
        assert!(pixels().all(|p| p[..3].iter().all(|c| *c <= p[3])));
        assert!(pixels().any(|p| p[3] == 255) && pixels().any(|p| p[3] == 0));
    }
}
