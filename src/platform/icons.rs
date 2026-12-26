//! High-resolution app icons, extracted on a background STA thread.

use std::ffi::c_void;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::Duration;

use windows::core::{w, Result, HSTRING, PCWSTR};
use windows::Win32::Foundation::{E_INVALIDARG, LPARAM, PROPERTYKEY, SIZE, WPARAM};
use windows::Win32::Graphics::Gdi::{
    CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, GdiFlush, GetDIBits, GetObjectW,
    SelectObject, BITMAP, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS, HBITMAP,
};
use windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory, GUID_WICPixelFormat32bppPBGRA, IWICImagingFactory,
    WICBitmapDitherTypeNone, WICBitmapInterpolationModeFant, WICBitmapPaletteTypeCustom,
    WICDecodeMetadataCacheOnDemand, WICRect,
};
use windows::Win32::Storage::FileSystem::FILE_ATTRIBUTE_NORMAL;
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER,
    COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE,
};
use windows::Win32::System::Threading::{
    GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_BELOW_NORMAL,
};
use windows::Win32::UI::Shell::PropertiesSystem::PSGetPropertyKeyFromName;
use windows::Win32::UI::Shell::{
    IShellItem2, IShellItemImageFactory, SHCreateItemFromParsingName, SHDefExtractIconW,
    SHGetFileInfoW, SHFILEINFOW, SHGFI_FLAGS, SHGFI_ICON, SHGFI_LARGEICON, SHGFI_USEFILEATTRIBUTES,
    SIIGBF_ICONONLY,
};
use windows::Win32::UI::WindowsAndMessaging::{
    DestroyIcon, DrawIconEx, GetClassLongPtrW, PostMessageW, SendMessageTimeoutW, DI_NORMAL,
    GCLP_HICON, HICON, ICON_BIG, ICON_SMALL2, SMTO_ABORTIFHUNG, SMTO_BLOCK, WM_GETICON,
};

use super::hwnd;
use super::win_tracker::{shell_path, take_shell_string};
use super::window::WM_ICONS_READY;
use super::worker;
use crate::core::events::WindowId;
use crate::dock_store::{is_aumid_key, PinnedApp};

/// Upper bound for icon dimensions, in pixels.
pub const MAX_ICON_PX: u32 = 512;
/// The logo that apps bring for the taskbar is this large at 100 %.
const LOGO_SIDE: u32 = 44;
const MAX_LOGO_BYTES: u64 = 4 << 20;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IconRequest {
    pub key: String,
    /// A program or a shortcut.
    pub path: String,
    pub aumid: Option<String>,
    /// The file with the picture, if it is not in the program: `C:\\Web\\app.ico,0`.
    pub icon: Option<String>,
    /// A window with a picture of its own, which is better than that of the program.
    pub window: Option<WindowId>,
    pub size: u32,
}

impl IconRequest {
    /// `window` is one of the windows that the app has, if it is running.
    pub fn new(app: &PinnedApp, window: Option<WindowId>, size: u32) -> Self {
        // The program of a web app would have the picture of its browser.
        let may_be_guest = app.launch_path.is_none() && is_aumid_key(&app.id);
        Self {
            key: app.id.clone(),
            path: app.launch_target().to_owned(),
            aumid: app.aumid.clone(),
            icon: app.icon.clone(),
            window: window.filter(|_| may_be_guest),
            size,
        }
    }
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

/// The file and the number in `C:\\Web\\app.ico,0`. A negative number is the ID of a
/// resource.
fn split_location(location: &str) -> (&str, i32) {
    let location = location.trim();
    let split = location.rsplit_once(',');
    let split = split.and_then(|(file, index)| Some((file, index.trim().parse().ok()?)));
    let (file, index) = split.unwrap_or((location, 0));
    (file.trim().trim_matches('"'), index)
}

/// A picture from a file that has several of them.
fn located_icon(location: &str, size: u32) -> Option<IconImage> {
    let (file, index) = split_location(location);
    if file.is_empty() {
        return None;
    }
    let mut icon = HICON::default();
    // SAFETY: the out pointer is valid, and the icon is destroyed after its only use.
    unsafe {
        let file = HSTRING::from(file);
        SHDefExtractIconW(&file, index, 0, Some(&mut icon), None, size)
            .ok()
            .ok()?;
        if icon.is_invalid() {
            return None;
        }
        let image = render_icon(icon, size);
        let _ = DestroyIcon(icon);
        image
    }
}

/// The picture that a window shows in its caption and in Alt+Tab. It belongs to the
/// window, which may be busy.
fn window_icon(window: WindowId, size: u32) -> Option<IconImage> {
    /// Nobody waits longer than this for an app that hangs.
    const PATIENCE_MS: u32 = 200;
    let window = hwnd(window);
    let ask = |kind: u32| {
        let mut icon = 0usize;
        // SAFETY: the out pointer is valid. A stale window makes the call fail.
        let answer = unsafe {
            SendMessageTimeoutW(
                window,
                WM_GETICON,
                WPARAM(kind as usize),
                LPARAM(0),
                SMTO_ABORTIFHUNG | SMTO_BLOCK,
                PATIENCE_MS,
                Some(&mut icon),
            )
        };
        Some(icon).filter(|icon| answer.0 != 0 && *icon != 0)
    };
    // SAFETY: plain query.
    let of_class = || Some(unsafe { GetClassLongPtrW(window, GCLP_HICON) }).filter(|i| *i != 0);
    let icon = ask(ICON_BIG)
        .or_else(|| ask(ICON_SMALL2))
        .or_else(of_class)?;
    // SAFETY: an icon that is gone by now is not drawn. It is not ours, so it stays.
    unsafe { render_icon(HICON(icon as *mut c_void), size) }
}

/// # Safety
/// `icon` must be an icon handle.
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

/// The largest square from the middle of a picture, scaled to the side that
/// `target` returns for its own. Requires COM on this thread.
pub(super) fn decode_square(picture: &[u8], target: impl FnOnce(u32) -> u32) -> Result<IconImage> {
    // SAFETY: plain COM calls. The stream reads from `picture`, which outlives
    // it, and the pixels fit their buffer.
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
        let target = target(side);
        if !is_valid_size(target as i32, target as i32) {
            return Err(E_INVALIDARG.into());
        }
        // Premultiplied before it is scaled, or edges would get fringes.
        let converter = factory.CreateFormatConverter()?;
        converter.Initialize(
            &frame,
            &GUID_WICPixelFormat32bppPBGRA,
            WICBitmapDitherTypeNone,
            None,
            0.0,
            WICBitmapPaletteTypeCustom,
        )?;
        let square = WICRect {
            X: ((width - side) / 2) as i32,
            Y: ((height - side) / 2) as i32,
            Width: side as i32,
            Height: side as i32,
        };
        let clipper = factory.CreateBitmapClipper()?;
        clipper.Initialize(&converter, &square)?;
        let scaler = factory.CreateBitmapScaler()?;
        scaler.Initialize(&clipper, target, target, WICBitmapInterpolationModeFant)?;
        let mut bgra = vec![0; (target * target * 4) as usize];
        scaler.CopyPixels(std::ptr::null(), target * 4, &mut bgra)?;
        Ok(IconImage {
            width: target,
            height: target,
            bgra,
        })
    }
}

/// The side of an image that shows `logo` without a plate. The qualifiers of a
/// file, such as `Logo.targetsize-48_altform-unplated.png`, come in any order.
fn unplated_side(file: &str, logo: &str) -> Option<u32> {
    let file = file.to_lowercase();
    let qualifiers = file
        .strip_suffix(".png")?
        .strip_prefix(logo)?
        .strip_prefix(['.', '$'])?;
    let mut is_unplated = false;
    let mut side = LOGO_SIDE;
    for qualifier in qualifiers.split('_') {
        match qualifier.split_once('-')? {
            ("altform", "unplated") => is_unplated = true,
            ("targetsize", pixels) => side = pixels.parse().ok()?,
            ("scale", percent) => side = percent.parse::<u32>().ok()?.checked_mul(LOGO_SIDE)? / 100,
            ("theme", "dark") => {}
            // For a bright taskbar, high contrast or other scripts.
            _ => return None,
        }
    }
    (is_unplated && side > 0).then_some(side)
}

/// The smallest image without a plate that has `size` pixels, or the largest.
fn best_unplated(files: impl Iterator<Item = String>, logo: &str, size: u32) -> Option<String> {
    let logo = Path::new(logo).file_stem()?.to_str()?.to_lowercase();
    files
        .filter_map(|file| Some((unplated_side(&file, &logo)?, file)))
        .min_by_key(|(side, _)| match *side >= size {
            true => (false, *side),
            false => (true, u32::MAX - side),
        })
        .map(|(_, file)| file)
}

/// Where the package of an app is, and the path of its logo in there.
fn package_logo(aumid: &str) -> Option<(String, String)> {
    let path = HSTRING::from(shell_path("", Some(aumid)));
    // SAFETY: COM is initialized on the calling thread. The strings are owned.
    unsafe {
        let item: IShellItem2 = SHCreateItemFromParsingName(&path, None).ok()?;
        let read = |name: PCWSTR| {
            let mut key = PROPERTYKEY::default();
            PSGetPropertyKeyFromName(name, &mut key).ok()?;
            let text = take_shell_string(item.GetString(&key).ok()?);
            (!text.is_empty()).then_some(text)
        };
        Some((
            read(w!("System.AppUserModel.PackageInstallPath"))?,
            read(w!("System.Tile.SmallLogoPath"))?,
        ))
    }
}

/// The logo of a packaged app as the taskbar shows it, without a plate.
fn unplated_icon(aumid: &str, size: u32) -> Option<IconImage> {
    let (package, logo) = package_logo(aumid)?;
    let folder = Path::new(&package).join(&logo).parent()?.to_owned();
    let files = std::fs::read_dir(&folder).ok()?.flatten();
    let files = files.map(|file| file.file_name().to_string_lossy().into_owned());
    let image = folder.join(best_unplated(files, &logo, size)?);
    if std::fs::metadata(&image).ok()?.len() > MAX_LOGO_BYTES {
        return None;
    }
    decode_square(&std::fs::read(image).ok()?, |side| side.min(size)).ok()
}

/// The packaged app behind a program that does nothing but start it.
fn package_of(path: &str) -> Option<&'static str> {
    let path = path.replace('/', "\\").to_lowercase();
    let is_calculator = ["\\system32\\calc.exe", "\\syswow64\\calc.exe"]
        .iter()
        .any(|starter| path.ends_with(starter));
    is_calculator.then_some("Microsoft.WindowsCalculator_8wekyb3d8bbwe!App")
}

/// Black for an icon with a white outline, white for one with a black outline.
fn contour_color(icon: &IconImage) -> Option<u8> {
    let (width, height) = (icon.width as usize, icon.height as usize);
    let pixel = |x: usize, y: usize| &icon.bgra[(y * width + x) * 4..][..4];
    let is_solid = |x: usize, y: usize| pixel(x, y)[3] >= 128;
    let (mut outline, mut white, mut black) = (0, 0, 0);
    for y in 1..height.saturating_sub(1) {
        for x in 1..width.saturating_sub(1) {
            let is_inside = is_solid(x - 1, y)
                && is_solid(x + 1, y)
                && is_solid(x, y - 1)
                && is_solid(x, y + 1);
            if !is_solid(x, y) || is_inside {
                continue;
            }
            let [b, g, r, alpha] = *pixel(x, y) else {
                continue;
            };
            let (darkest, brightest) = (b.min(g).min(r), b.max(g).max(r));
            outline += 1;
            white += usize::from(u32::from(darkest) * 5 >= u32::from(alpha) * 4);
            black += usize::from(u32::from(brightest) * 5 <= u32::from(alpha));
        }
    }
    // Less than a full outline belongs to a tile that fills its image.
    let mostly = |part: usize| outline >= width.max(height) && part * 10 >= outline * 6;
    match (mostly(white), mostly(black)) {
        (true, _) => Some(0),
        (_, true) => Some(255),
        _ => None,
    }
}

/// Averages each value with its neighbors in the same row, up to `reach` away.
/// Values outside are zero.
fn blur_rows(values: &[u32], width: usize, reach: usize) -> Vec<u32> {
    let average = |row: &[u32], x: usize| {
        let window = &row[x.saturating_sub(reach)..(x + reach + 1).min(width)];
        window.iter().sum::<u32>() / (2 * reach as u32 + 1)
    };
    let rows = values.chunks_exact(width);
    rows.flat_map(|row| (0..width).map(move |x| average(row, x)))
        .collect()
}

fn transpose(values: &[u32], width: usize) -> Vec<u32> {
    let height = values.len() / width;
    (0..values.len())
        .map(|i| values[i % height * width + i / height])
        .collect()
}

/// Draws a soft contour behind an icon that is white or black at its outline.
///
/// Packaged apps bring such drawings for the taskbar, which has one color. Glass
/// lies above any window, and they would be lost on one of their own color.
fn contoured(icon: IconImage) -> IconImage {
    const STRENGTH: u32 = 128;
    let Some(contour) = contour_color(&icon) else {
        return icon;
    };
    let reach = icon.width.max(icon.height).div_ceil(96) as usize;
    // Two passes reach twice as far, and the contour needs that much room.
    let margin = 2 * reach;
    let (old_width, old_height) = (icon.width as usize, icon.height as usize);
    let (width, height) = (old_width + 2 * margin, old_height + 2 * margin);
    let mut bgra = vec![0; width * height * 4];
    for (y, row) in icon.bgra.chunks_exact(old_width * 4).enumerate() {
        let start = ((y + margin) * width + margin) * 4;
        bgra[start..start + row.len()].copy_from_slice(row);
    }
    let mut coverage: Vec<u32> = bgra.chunks_exact(4).map(|p| u32::from(p[3])).collect();
    for _ in 0..2 {
        coverage = transpose(&blur_rows(&coverage, width, reach), width);
        coverage = transpose(&blur_rows(&coverage, height, reach), height);
    }
    for (pixel, coverage) in bgra.chunks_exact_mut(4).zip(coverage) {
        let alpha = (coverage * 2).min(255) * STRENGTH / 255;
        let visible = alpha * (255 - u32::from(pixel[3])) / 255;
        for channel in &mut pixel[..3] {
            *channel += (u32::from(contour) * visible / 255) as u8;
        }
        pixel[3] += visible as u8;
    }
    IconImage {
        width: width as u32,
        height: height as u32,
        bgra,
    }
}

fn extract_icon(request: &IconRequest) -> Option<IconImage> {
    let size = request.size.clamp(16, MAX_ICON_PX);
    let aumid = request.aumid.as_deref();
    let path = shell_path(&request.path, aumid);
    // What only a browser shows has no picture of its own behind this path.
    let is_guest = request.window.is_some() && aumid.is_none();
    let own_icon = || shell_item_icon((!is_guest).then_some(&path)?, size);
    aumid
        .or_else(|| package_of(&request.path))
        .and_then(|aumid| unplated_icon(aumid, size))
        .or_else(|| located_icon(request.icon.as_deref()?, size))
        .or_else(own_icon)
        .or_else(|| window_icon(request.window?, size))
        .or_else(|| shell_item_icon(&path, size))
        .or_else(|| shell_item_icon(&request.path, size))
        .or_else(|| file_info_icon(&request.path, size))
        .map(contoured)
}

/// What the dock tells the thread besides its requests.
#[derive(Default)]
struct Control {
    stop: AtomicBool,
    /// Goes up when nothing that was asked for so far is wanted any more.
    epoch: AtomicU32,
}

impl Control {
    fn is_stopped(&self) -> bool {
        self.stop.load(Ordering::Acquire)
    }

    fn epoch(&self) -> u32 {
        self.epoch.load(Ordering::Acquire)
    }
}

/// A request or a result, and the epoch that it belongs to.
type Dated<T> = (u32, T);

/// Serves requests until the queue closes or it is stopped. The latest comes first:
/// that is what the user looks at now.
fn run_worker(
    requests: &Receiver<Dated<IconRequest>>,
    results: &Sender<Dated<IconResult>>,
    control: &Control,
    mut extract: impl FnMut(&IconRequest) -> Option<IconImage>,
    notify: impl Fn(),
) {
    let mut waiting = Vec::new();
    while let Ok(first) = requests.recv() {
        waiting.push(first);
        loop {
            waiting.extend(requests.try_iter());
            waiting.retain(|(epoch, _)| *epoch == control.epoch());
            let Some((epoch, request)) = waiting.pop() else {
                break;
            };
            if control.is_stopped() {
                return;
            }
            let image = extract(&request);
            let key = request.key;
            let result = (epoch, IconResult { key, image });
            if control.is_stopped() || results.send(result).is_err() {
                return;
            }
            notify();
        }
    }
}

/// Owns the extraction thread and joins it on drop.
pub struct IconWorker {
    requests: Option<Sender<Dated<IconRequest>>>,
    results: Receiver<Dated<IconResult>>,
    control: Arc<Control>,
    thread: Option<JoinHandle<()>>,
    /// Never gets anything. It is closed as soon as the thread has ended.
    ended: Receiver<()>,
}

/// The shell can take seconds for one icon, and nobody can interrupt it. The exit of
/// the dock does not wait for that.
const PATIENCE: Duration = Duration::from_millis(150);

impl IconWorker {
    /// `notify` receives `WM_ICONS_READY` for every result.
    pub fn start(notify: Option<WindowId>) -> Self {
        let (requests, request_rx) = channel();
        let (result_tx, results) = channel();
        let control = Arc::new(Control::default());
        let worker_control = control.clone();
        let (ending, ended) = channel();
        let thread = std::thread::Builder::new()
            .name("icon-worker".into())
            .spawn(move || {
                let _ending: Sender<()> = ending;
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
                    run_worker(&request_rx, &result_tx, &worker_control, extract_icon, post);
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
            control,
            thread,
            ended,
        }
    }

    pub fn request(&mut self, request: IconRequest) {
        if let Some(requests) = &self.requests {
            let _ = requests.send((self.control.epoch(), request));
        }
    }

    /// Drops all requests that wait, and all results that were not drained yet.
    pub fn forget(&mut self) {
        self.control.epoch.fetch_add(1, Ordering::AcqRel);
    }

    pub fn drain(&mut self) -> Vec<IconResult> {
        let results = self.results.try_iter();
        let wanted = results.filter(|(epoch, _)| *epoch == self.control.epoch());
        wanted.map(|(_, result)| result).collect()
    }
}

impl Drop for IconWorker {
    fn drop(&mut self) {
        self.control.stop.store(true, Ordering::Release);
        // Closing the queue wakes a worker that is waiting for work.
        self.requests = None;
        let Some(thread) = self.thread.take() else {
            return;
        };
        let patience = worker::patience(PATIENCE);
        if self.ended.recv_timeout(patience) == Err(RecvTimeoutError::Timeout) {
            tracing::warn!("the shell still reads an icon, its thread is left behind");
        } else {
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
    use std::time::Instant;

    fn request(key: &str) -> IconRequest {
        IconRequest {
            key: key.into(),
            path: String::new(),
            aumid: None,
            icon: None,
            window: None,
            size: 64,
        }
    }

    #[test]
    fn a_picture_in_a_file_has_a_number() {
        for (location, expected) in [
            ("C:\\Web\\Radio.ico,0", ("C:\\Web\\Radio.ico", 0)),
            ("C:\\a.dll,-101", ("C:\\a.dll", -101)),
            ("\"C:\\a b.dll\", 3", ("C:\\a b.dll", 3)),
            ("C:\\a, b.ico", ("C:\\a, b.ico", 0)),
            ("C:\\a.ico", ("C:\\a.ico", 0)),
            ("", ("", 0)),
        ] {
            assert_eq!(split_location(location), expected);
        }
    }

    /// The picture of a web app comes from its file or its window, and that of the browser
    /// is only the last resort.
    #[test]
    fn a_web_app_brings_a_picture_of_its_own() {
        let _live = crate::platform::live_test_lock();
        let _ole = crate::platform::OleGuard::new().unwrap();
        let explorer = "C:\\Windows\\explorer.exe";
        let library = "C:\\Windows\\System32\\imageres.dll,-27";
        let own = located_icon(library, 48).unwrap();
        assert_eq!((own.width, own.height), (48, 48));
        assert!(own.bgra.chunks_exact(4).any(|pixel| pixel[3] == 255));
        assert_eq!(located_icon("C:\\missing.ico,0", 48), None);
        let guest = IconRequest {
            path: explorer.into(),
            icon: Some(library.into()),
            size: 48,
            ..request("web")
        };
        assert_eq!(extract_icon(&guest), Some(contoured(own)));
        let host = IconRequest {
            icon: Some("C:\\missing.ico,0".into()),
            ..guest.clone()
        };
        assert_eq!(
            extract_icon(&host),
            extract_icon(&IconRequest {
                icon: None,
                ..guest
            })
        );
    }

    #[test]
    fn the_picture_of_a_window_is_the_one_that_it_has_set() {
        use crate::core::events::Surface;
        use windows::Win32::UI::WindowsAndMessaging::{
            LoadIconW, SendMessageW, IDI_WARNING, WM_SETICON,
        };
        let _live = crate::platform::live_test_lock();
        let _ole = crate::platform::OleGuard::new().unwrap();
        let window =
            crate::platform::window::OverlayWindow::new(Surface::Popover, Default::default())
                .unwrap();
        let id = crate::platform::window_id(window.hwnd());
        assert_eq!(window_icon(id, 32), None, "it has none yet");
        let picture = unsafe {
            let icon = LoadIconW(None, IDI_WARNING).unwrap();
            let kind = WPARAM(ICON_BIG as usize);
            SendMessageW(
                window.hwnd(),
                WM_SETICON,
                Some(kind),
                Some(LPARAM(icon.0 as isize)),
            );
            render_icon(icon, 32)
        };
        assert!(picture.is_some());
        assert_eq!(window_icon(id, 32), picture);
        assert_eq!(window_icon(0, 32), None, "the window is gone");
    }

    #[test]
    fn only_a_web_app_without_a_shortcut_asks_its_window() {
        let app = |id: &str| PinnedApp {
            id: id.into(),
            exe_path: "C:\\b.exe".into(),
            ..PinnedApp::default()
        };
        let asks = |app: &PinnedApp| IconRequest::new(app, Some(7), 64).window;
        assert_eq!(asks(&app("c:\\b.exe")), None);
        assert_eq!(asks(&app("aumid:b._crx_a")), Some(7));
        let linked = PinnedApp {
            launch_path: Some("C:\\a.lnk".into()),
            ..app("aumid:b._crx_a")
        };
        assert_eq!(asks(&linked), None);
        assert_eq!(IconRequest::new(&linked, None, 64).path, "C:\\a.lnk");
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

    fn best(files: &[&str], size: u32) -> Option<String> {
        let files = files.iter().map(|file| file.to_string());
        best_unplated(files, "Assets\\AppList.png", size)
    }

    #[test]
    fn unplated_images_are_found_in_any_order_of_qualifiers() {
        let side = |file| unplated_side(file, "applist");
        assert_eq!(side("AppList.targetsize-48_altform-unplated.png"), Some(48));
        assert_eq!(side("AppList.altform-unplated_targetsize-96.png"), Some(96));
        assert_eq!(side("applist$targetsize-44_ALTFORM-UNPLATED.PNG"), Some(44));
        assert_eq!(side("AppList.scale-200_altform-unplated.png"), Some(88));
        assert_eq!(side("AppList.altform-unplated.png"), Some(44));
        assert_eq!(
            side("AppList.theme-dark_targetsize-32_altform-unplated.png"),
            Some(32)
        );
    }

    #[test]
    fn plates_other_themes_and_other_logos_are_no_unplated_images() {
        for file in [
            "AppList.png",
            "AppList.targetsize-48.png",
            "AppList.scale-200.png",
            // Drawn for bright taskbars, and for high contrast.
            "AppList.targetsize-48_altform-lightunplated.png",
            "AppList.targetsize-48_altform-unplated_contrast-black.png",
            "AppList.contrast-white_targetsize-48_altform-unplated.png",
            "AppList.targetsize-48_altform-unplated_layoutdir-RTL.png",
            // Other files of the same folder.
            "AppListBadge.targetsize-48_altform-unplated.png",
            "Splash.targetsize-48_altform-unplated.png",
            "AppList.targetsize-48_altform-unplated.jpg",
            "AppList.targetsize-x_altform-unplated.png",
            "AppList.targetsize-0_altform-unplated.png",
            "AppList.targetsize-99999999999_altform-unplated.png",
            "AppList.scale-4294967295_altform-unplated.png",
            "AppList._altform-unplated.png",
            "AppList.",
            "",
        ] {
            assert_eq!(unplated_side(file, "applist"), None, "{file}");
        }
    }

    #[test]
    fn the_smallest_image_that_is_large_enough_wins() {
        let files = [
            "AppList.targetsize-256_altform-unplated.png",
            "AppList.targetsize-16_altform-unplated.png",
            "AppList.targetsize-96.png",
            "AppList.targetsize-96_altform-unplated.png",
            "AppList.targetsize-64_altform-unplated.png",
        ];
        let picked = |size| best(&files, size).unwrap();
        assert!(picked(8).contains("-16_"));
        assert!(picked(64).contains("-64_"));
        assert!(picked(65).contains("-96_"));
        assert!(picked(97).contains("-256_"));
        assert!(picked(512).contains("-256_"), "the largest one there is");
        assert_eq!(best(&files[2..3], 96), None);
        assert_eq!(best(&[], 96), None);
    }

    /// The program that Windows starts for `calc.exe` has a dark plate itself.
    #[test]
    fn the_starter_of_the_calculator_stands_for_its_package() {
        for path in [
            "C:\\Windows\\System32\\calc.exe",
            "c:/windows/syswow64/CALC.EXE",
        ] {
            assert!(package_of(path).unwrap().contains("WindowsCalculator_"));
        }
        for path in ["C:\\Tools\\calc.exe", "C:\\Windows\\System32\\cmd.exe", ""] {
            assert_eq!(package_of(path), None);
        }
    }

    /// The packages of this PC. Each brings an image without a plate.
    #[test]
    fn packaged_apps_have_a_transparent_background() {
        let _live = crate::platform::live_test_lock();
        let _ole = crate::platform::OleGuard::new().unwrap();
        let settings =
            "windows.immersivecontrolpanel_cw5n1h2txyewy!microsoft.windows.immersivecontrolpanel";
        let calculator = package_of("C:\\Windows\\System32\\calc.exe").unwrap();
        let mut found = 0;
        for aumid in [settings, calculator] {
            // Someone may have removed the app.
            let Some(image) = unplated_icon(aumid, 96) else {
                continue;
            };
            found += 1;
            assert_eq!((image.width, image.height), (96, 96), "{aumid}");
            assert_eq!(image.bgra.len(), 96 * 96 * 4);
            let alpha = |x: usize, y: usize| image.bgra[(y * 96 + x) * 4 + 3];
            for (x, y) in [(0, 0), (95, 0), (0, 95), (95, 95)] {
                assert_eq!(alpha(x, y), 0, "{aumid} has a plate");
            }
            let pixels = || image.bgra.chunks_exact(4);
            assert!(pixels().all(|p| p[..3].iter().all(|c| *c <= p[3])));
            assert!(pixels().filter(|p| p[3] == 255).count() > 96 * 96 / 4);
        }
        assert!(found > 0, "Settings is a part of Windows");
        assert_eq!(unplated_icon("No.Such.Package_8wekyb3d8bbwe!App", 96), None);
        assert_eq!(unplated_icon("Chrome", 96), None);
        assert_eq!(unplated_icon("", 96), None);
    }

    /// A disc of one color in the middle of a transparent image.
    fn disc(side: u32, color: [u8; 3]) -> IconImage {
        let center = side as f32 / 2.0;
        let bgra = (0..side * side)
            .flat_map(|i| {
                let (x, y) = ((i % side) as f32 + 0.5, (i / side) as f32 + 0.5);
                match (x - center).hypot(y - center) < center * 0.8 {
                    true => [color[0], color[1], color[2], 255],
                    false => [0; 4],
                }
            })
            .collect();
        IconImage {
            width: side,
            height: side,
            bgra,
        }
    }

    #[test]
    fn white_and_black_drawings_get_a_contour_in_the_other_color() {
        for (color, contour) in [([255; 3], 0), ([8; 3], 255)] {
            let plain = disc(96, color);
            let image = contoured(plain.clone());
            assert_eq!(image.width, image.height);
            let at = |x: u32, y: u32| {
                let start = ((y * image.width + x) * 4) as usize;
                <[u8; 4]>::try_from(&image.bgra[start..start + 4]).unwrap()
            };
            let middle = image.width / 2;
            assert_eq!(at(middle, middle), [color[0], color[1], color[2], 255]);
            assert_eq!(at(0, 0), [0; 4], "nothing reaches the corners");
            // Next to the disc, the contour is visible and fades out.
            let edge = (0..middle).find(|x| at(*x, middle)[3] == 255).unwrap();
            let [b, g, r, near] = at(edge - 1, middle);
            assert!((60..=200).contains(&near), "{near}");
            assert!([b, g, r].iter().all(|c| *c == contour.min(near)), "{b}");
            let fading: Vec<u8> = (0..edge).map(|x| at(x, middle)[3]).collect();
            assert!(fading.is_sorted(), "{fading:?}");
            assert_eq!(at(0, middle)[3], 0, "it is not cut off");
        }
    }

    #[test]
    fn colored_and_opaque_icons_stay_as_they_are() {
        for icon in [
            disc(96, [200, 120, 20]),
            disc(64, [128; 3]),
            // A photo or a tile has no silhouette that could get lost.
            IconImage {
                width: 32,
                height: 32,
                bgra: vec![255; 32 * 32 * 4],
            },
            IconImage {
                width: 32,
                height: 32,
                bgra: vec![0; 32 * 32 * 4],
            },
        ] {
            assert_eq!(contoured(icon.clone()), icon);
        }
    }

    #[test]
    fn the_worker_answers_every_request_and_ends_with_its_queue() {
        let (tx, rx) = channel();
        let (result_tx, result_rx) = channel();
        tx.send((0, request("a"))).unwrap();
        tx.send((0, request("b"))).unwrap();
        drop(tx);
        let notified = Cell::new(0);
        let extract = |r: &IconRequest| {
            (r.key == "a").then(|| IconImage {
                width: 1,
                height: 1,
                bgra: vec![0; 4],
            })
        };
        run_worker(&rx, &result_tx, &Control::default(), extract, || {
            notified.set(notified.get() + 1)
        });
        let results: Vec<_> = result_rx.try_iter().map(|(_, result)| result).collect();
        assert_eq!(results.len(), 2);
        // What was asked for last is what the user looks at now.
        let keys: Vec<_> = results.iter().map(|r| r.key.as_str()).collect();
        assert_eq!(keys, ["b", "a"]);
        assert!(results[0].image.is_none() && results[1].image.is_some());
        assert_eq!(notified.get(), 2);
    }

    #[test]
    fn nobody_waits_for_icons_that_are_not_wanted_any_more() {
        let mut worker = IconWorker::start(None);
        (0..50).for_each(|i| {
            worker.request(IconRequest {
                path: "C:\\Windows\\explorer.exe".into(),
                ..request(&i.to_string())
            })
        });
        worker.forget();
        worker.request(IconRequest {
            path: "C:\\Windows\\explorer.exe".into(),
            ..request("wanted")
        });
        let started = Instant::now();
        let mut keys = Vec::new();
        while !keys.contains(&"wanted".to_owned()) {
            keys.extend(worker.drain().into_iter().map(|result| result.key));
            assert!(started.elapsed() < Duration::from_secs(20));
            std::thread::sleep(Duration::from_millis(5));
        }
        std::thread::sleep(Duration::from_millis(50));
        keys.extend(worker.drain().into_iter().map(|result| result.key));
        assert_eq!(keys, ["wanted"]);
    }

    #[test]
    fn the_stop_flag_skips_the_backlog() {
        let (tx, rx) = channel();
        let (result_tx, result_rx) = channel();
        (0..100).for_each(|i| tx.send((0, request(&i.to_string()))).unwrap());
        let control = Control::default();
        let extract = |_: &IconRequest| {
            control.stop.store(true, Ordering::Relaxed);
            None
        };
        run_worker(&rx, &result_tx, &control, extract, || {});
        assert!(result_rx.try_iter().count() <= 1);
    }

    #[test]
    fn an_icon_that_takes_long_does_not_hold_up_the_exit() {
        let (requests, _request_rx) = channel();
        let (_result_tx, results) = channel();
        let (release, released) = channel::<()>();
        let (ending, ended) = channel();
        let thread = std::thread::spawn(move || {
            let _ending: Sender<()> = ending;
            let _ = released.recv(); // The shell does not answer.
        });
        let worker = IconWorker {
            requests: Some(requests),
            results,
            control: Arc::default(),
            thread: Some(thread),
            ended,
        };
        let started = Instant::now();
        drop(worker);
        let waited = started.elapsed();
        assert!(waited >= PATIENCE, "it gets a chance: {waited:?}");
        assert!(waited < PATIENCE + Duration::from_millis(250), "{waited:?}");
        drop(release);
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
        // Two threads that ask for the same icon at once disturb each other.
        let _live = crate::platform::live_test_lock();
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
