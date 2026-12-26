//! The picture of another window, also of one that was just minimized.
//!
//! No app is asked for it. `dwm.exe` keeps the last picture of every window and draws it
//! into a window of ours that nobody can see, and that one is copied. So an app that does
//! not answer holds up nothing, and one that runs as administrator is no exception.
//!
//! This takes 30 to 60 ms, so it has a thread of its own, which ends right after that.

use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Once;
use std::thread;
use std::time::{Duration, Instant};

use windows::core::{w, BOOL, PCWSTR};
use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::Graphics::Dwm::{DwmFlush, DwmSetWindowAttribute, DWMWA_CLOAK};
use windows::Win32::Storage::Xps::{PrintWindow, PRINT_WINDOW_FLAGS};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, RegisterClassExW, SetWindowPos, HWND_BOTTOM,
    SWP_NOACTIVATE, SWP_SHOWWINDOW, WNDCLASSEXW, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_POPUP,
};

use super::screen::Picture;
use super::thumbnail::Thumbnail;
use crate::core::events::WindowId;
use crate::core::geometry::RectPx;

/// Also draws what a window has composed on the GPU. Windows has no name for it.
const PW_RENDERFULLCONTENT: PRINT_WINDOW_FLAGS = PRINT_WINDOW_FLAGS(2);
/// Then there is no picture.
const PATIENCE: Duration = Duration::from_millis(120);
const CLASS_NAME: PCWSTR = w!("RustDockSnapshot");

/// The pixels of a window from top to bottom: blue, green, red and alpha, multiplied with
/// alpha. There is an empty column at the left and at the right.
#[derive(Clone, PartialEq)]
pub struct Shot {
    pub size: (u32, u32),
    pub bgra: Vec<u8>,
}

/// A window that is there for `dwm.exe`, but on no screen. It is black, because nobody ever
/// paints it.
struct Stage(HWND);

unsafe extern "system" fn stage_proc(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    DefWindowProcW(window, message, wparam, lparam)
}

impl Stage {
    fn new() -> Option<Self> {
        static REGISTER: Once = Once::new();
        // SAFETY: the class and its procedure live as long as the process. The new value
        // destroys the window.
        unsafe {
            let instance: HINSTANCE = GetModuleHandleW(None).ok()?.into();
            REGISTER.call_once(|| {
                let class = WNDCLASSEXW {
                    cbSize: size_of::<WNDCLASSEXW>() as u32,
                    lpfnWndProc: Some(stage_proc),
                    hInstance: instance,
                    lpszClassName: CLASS_NAME,
                    ..Default::default()
                };
                RegisterClassExW(&class);
            });
            let window = CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                CLASS_NAME,
                w!("rust-dock"),
                WS_POPUP,
                0,
                0,
                1,
                1,
                None,
                None,
                Some(instance),
                None,
            );
            let stage = Self(window.ok()?);
            // Before it is shown, so that it is never on the screen.
            let is_cloaked = BOOL::from(true);
            DwmSetWindowAttribute(
                stage.0,
                DWMWA_CLOAK,
                std::ptr::from_ref(&is_cloaked).cast(),
                size_of::<BOOL>() as u32,
            )
            .ok()?;
            Some(stage)
        }
    }

    /// Only for `dwm.exe`, which draws nothing into a window that is hidden.
    fn show(&self, (width, height): (i32, i32)) -> Option<()> {
        let flags = SWP_NOACTIVATE | SWP_SHOWWINDOW;
        // SAFETY: the window belongs to this thread.
        unsafe { SetWindowPos(self.0, Some(HWND_BOTTOM), 0, 0, width, height, flags) }.ok()
    }
}

impl Drop for Stage {
    fn drop(&mut self) {
        // SAFETY: created by this thread, and destroyed only here.
        unsafe {
            let _ = DestroyWindow(self.0);
        }
    }
}

/// What a copy of the stage shows.
#[derive(Debug, PartialEq, Eq)]
enum Seen {
    /// Nothing was drawn yet.
    Nothing,
    /// A window that Windows keeps out of all pictures. Only its outline is there.
    Outline,
    Picture,
}

/// Around the outline of a window, and its round corners.
const EDGE: usize = 12;

fn seen(pixels: &[[u8; 4]], width: usize) -> Seen {
    let is_drawn = |pixel: &[u8; 4]| pixel[..3] != [0; 3];
    let rows = pixels.chunks_exact(width.max(1));
    let inner = rows.len().saturating_sub(2 * EDGE);
    let mut inner = rows.skip(EDGE).take(inner);
    let is_picture = inner.any(|row| {
        let row = row.get(EDGE..width.saturating_sub(EDGE));
        row.is_some_and(|row| row.iter().any(is_drawn))
    });
    if is_picture {
        Seen::Picture
    } else if pixels.iter().any(is_drawn) {
        Seen::Outline
    } else {
        Seen::Nothing
    }
}

/// Lets the desktop through where the window does as well. The picture was taken above
/// black, so its colors are already multiplied with alpha.
fn let_through(pixels: &mut [[u8; 4]], width: usize, radius: f32) {
    /// Windows draws a gray hairline around each window. Above black it is as dark as this,
    /// and it covers so much of what is below it.
    const HAIRLINE: std::ops::RangeInclusive<u8> = 20..=80;
    const COVERS: u8 = 112;
    let height = pixels.len() / width.max(1);
    let has_corners = pixels.first().is_some_and(|first| first[..3] == [0; 3]);
    if !has_corners || width < 2 * EDGE || height < 2 * EDGE {
        return; // It fills the screen.
    }
    let is_line = |[b, g, r, _]: [u8; 4]| b == g && g == r && HAIRLINE.contains(&b);
    for y in 0..height {
        let from_edge = y.min(height - 1 - y);
        let row = &mut pixels[y * width..][..width];
        // Only its ends, where that is enough.
        let ends = match from_edge {
            0 => width.div_ceil(2),
            edge if (edge as f32) < radius => EDGE.max(radius.ceil() as usize).min(width / 2),
            _ => 1,
        };
        for x in (0..ends).chain(width - ends..width) {
            let side = x.min(width - 1 - x);
            let [b, g, r, mut alpha] = row[x];
            if (from_edge == 0 || side == 0) && is_line(row[x]) {
                alpha = COVERS;
            }
            let inwards = |distance: usize| (radius - 0.5 - distance as f32).max(0.0);
            let away = inwards(side).hypot(inwards(from_edge));
            let covered = (radius + 0.5 - away).clamp(0.0, 1.0);
            let alpha = alpha.min((covered * 255.0).round() as u8);
            row[x] = [b.min(alpha), g.min(alpha), r.min(alpha), alpha];
        }
    }
}

/// The pixels with an empty column at both sides. Whoever makes them narrower gets smooth
/// sides because of that.
fn with_margin(pixels: &[[u8; 4]], width: usize) -> Vec<u8> {
    let height = pixels.len() / width.max(1);
    let mut wider = Vec::with_capacity((width + 2) * height * 4);
    for row in pixels.chunks_exact(width.max(1)) {
        wider.extend([0; 4]);
        wider.extend_from_slice(row.as_flattened());
        wider.extend([0; 4]);
    }
    wider
}

/// `size` is about that of the window, and `radius` that of its corners, in pixels.
fn take(source: WindowId, size: (f32, f32), radius: f32, answer: &Sender<Shot>) -> Option<()> {
    let start = Instant::now();
    let stage = Stage::new()?;
    let thumbnail = Thumbnail::register(stage.0, source)?;
    if !thumbnail.is_picture_of(size) {
        return None;
    }
    let (width, height) = thumbnail.source_size();
    let size = (width.round() as i32, height.round() as i32);
    stage.show(size)?;
    thumbnail.show(&RectPx::new(0, 0, size.0, size.1), 1.0);
    let mut picture = Picture::new(size.0, size.1)?;
    let width = size.0 as usize;
    while start.elapsed() < PATIENCE {
        // SAFETY: the window belongs to this thread, and the device context to the picture.
        let is_done = unsafe { PrintWindow(stage.0, picture.dc(), PW_RENDERFULLCONTENT) };
        let pixels = picture.finished();
        match seen(pixels, width) {
            Seen::Picture if is_done.as_bool() => {
                let mut pixels = pixels.to_vec();
                let_through(&mut pixels, width, radius);
                let bgra = with_margin(&pixels, width);
                let size = (size.0 as u32 + 2, size.1 as u32);
                // Before the window goes, which takes some more time.
                return answer.send(Shot { size, bgra }).ok();
            }
            Seen::Outline => return None,
            // SAFETY: no preconditions. It waits for the next frame.
            _ => unsafe {
                let _ = DwmFlush();
            },
        }
    }
    None
}

/// Takes the picture of a window that is about as large as this, in pixels, on a thread of
/// its own. The receiver is closed without an answer if there is no real one.
pub fn request(source: WindowId, size: (f32, f32), radius: f32) -> Receiver<Shot> {
    let (answer, receiver) = channel();
    let run = move || {
        if take(source, size, radius, &answer).is_none() {
            tracing::debug!("no picture of a window");
        }
    };
    // Without a thread, the receiver sees at once that nobody will answer.
    let _ = thread::Builder::new().name("snapshot".into()).spawn(run);
    receiver
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::platform::{live_test_lock, window_id};
    use windows::Win32::Graphics::Gdi::{GetDC, PatBlt, ReleaseDC, WHITENESS};
    use windows::Win32::UI::WindowsAndMessaging::{
        SetWindowDisplayAffinity, WDA_MONITOR, WINDOW_DISPLAY_AFFINITY,
    };

    const BLACK: [u8; 4] = [0, 0, 0, 255];
    const GRAY: [u8; 4] = [47, 47, 47, 255];
    const BLUE: [u8; 4] = [200, 90, 20, 255];

    /// A blue window with a hairline around it and black outside of its corners.
    fn window(width: usize, height: usize, inside: [u8; 4]) -> Vec<[u8; 4]> {
        let place = |index: usize| (index % width, index / width);
        let pixel = |index: usize| {
            let (x, y) = place(index);
            let (side, edge) = (x.min(width - 1 - x), y.min(height - 1 - y));
            match (side, edge) {
                (side, edge) if side + edge < 3 => BLACK,
                (0, _) | (_, 0) => GRAY,
                _ => inside,
            }
        };
        (0..width * height).map(pixel).collect()
    }

    #[test]
    fn a_copy_is_only_a_picture_if_there_is_something_inside() {
        assert_eq!(seen(&vec![BLACK; 60 * 40], 60), Seen::Nothing);
        assert_eq!(seen(&window(60, 40, BLACK), 60), Seen::Outline);
        assert_eq!(seen(&window(60, 40, BLUE), 60), Seen::Picture);
        let mut dark = window(60, 40, BLACK);
        dark[20 * 60 + 30] = [1, 0, 0, 255];
        assert_eq!(seen(&dark, 60), Seen::Picture, "a window may be dark");
        assert_eq!(seen(&[], 0), Seen::Nothing);
        assert_eq!(seen(&vec![BLUE; 8 * 8], 8), Seen::Outline, "too small");
    }

    #[test]
    fn the_desktop_shows_through_the_corners_and_the_hairline() {
        let (width, height) = (60, 40);
        let mut pixels = window(width, height, BLUE);
        let_through(&mut pixels, width, 8.0);
        let at = |x: usize, y: usize| pixels[y * width + x];
        for (x, y) in [(0, 0), (59, 0), (0, 39), (59, 39), (1, 1)] {
            assert_eq!(at(x, y), [0; 4], "outside of the corner at {x}, {y}");
        }
        for (x, y) in [(30, 0), (30, 39), (0, 20), (59, 20)] {
            assert_eq!(at(x, y), [47, 47, 47, 112]);
        }
        for (x, y) in [(30, 20), (1, 20), (30, 1), (4, 4), (55, 35)] {
            assert_eq!(at(x, y), BLUE);
        }
        // Between them, there is no step.
        let alpha = at(2, 2)[3];
        assert!(alpha > 20 && alpha < 235, "{alpha}");
        for [b, g, r, a] in &pixels {
            assert!(b.max(g).max(r) <= a, "multiplied with alpha");
        }
    }

    #[test]
    fn a_window_that_fills_the_screen_stays_as_it_is() {
        let mut pixels = vec![GRAY; 60 * 40];
        let_through(&mut pixels, 60, 8.0);
        assert!(pixels.iter().all(|pixel| *pixel == GRAY));
        let_through(&mut [], 0, 8.0);
        let mut tiny = vec![BLACK; 9];
        let_through(&mut tiny, 3, 8.0);
        assert!(tiny.iter().all(|pixel| *pixel == BLACK));
    }

    #[test]
    fn a_picture_gets_an_empty_column_at_both_sides() {
        let wider = with_margin(&[BLUE, GRAY, GRAY, BLUE], 2);
        let empty = [0; 4];
        let expected = [empty, BLUE, GRAY, empty, empty, GRAY, BLUE, empty];
        assert_eq!(wider, expected.as_flattened());
        assert!(with_margin(&[], 0).is_empty());
    }

    /// `dwm.exe` has a picture of a window that nobody can see, as of any other one.
    #[test]
    fn a_picture_comes_from_a_thread_that_ends() {
        let _live = live_test_lock();
        let (size, whole) = ((320, 200), (320.0, 200.0));
        let source = Stage::new().unwrap();
        source.show(size).unwrap();
        // SAFETY: the device context is released right after its use.
        unsafe {
            let dc = GetDC(Some(source.0));
            let _ = PatBlt(dc, 0, 0, size.0, size.1, WHITENESS);
            ReleaseDC(Some(source.0), dc);
            let _ = DwmFlush();
        }
        let protect = |affinity: WINDOW_DISPLAY_AFFINITY| {
            // SAFETY: the window belongs to this thread.
            unsafe { SetWindowDisplayAffinity(source.0, affinity) }.is_ok()
        };
        let id = window_id(source.0);
        let wait = Duration::from_secs(3);
        // Without a desktop, such as on a build server, there is no picture.
        if let Ok(shot) = request(id, whole, 8.0).recv_timeout(wait) {
            assert_eq!(shot.size, (322, 200));
            assert_eq!(shot.bgra.len(), 322 * 200 * 4);
            let at = |x: usize| &shot.bgra[(100 * 322 + x) * 4..][..4];
            assert_eq!(at(161), [255; 4]);
            assert_eq!((at(0), at(321)), (&[0; 4][..], &[0; 4][..]));
            // As for a window that was never seen, and has only a small card.
            let larger = (900.0, 600.0);
            assert!(request(id, larger, 8.0).recv_timeout(wait).is_err());
            assert!(protect(WDA_MONITOR));
            assert!(request(id, whole, 8.0).recv_timeout(wait).is_err());
        }
        drop(source);
        let start = Instant::now();
        assert!(
            request(id, whole, 8.0).recv_timeout(wait).is_err(),
            "it is gone"
        );
        assert!(start.elapsed() < Duration::from_secs(1));
    }
}
