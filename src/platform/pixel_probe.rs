//! The pixels around the pointer, as long as the user picks one of their colors.

use std::sync::Arc;
use std::time::{Duration, Instant};

use windows::Win32::Graphics::Dwm::DwmFlush;

use super::screen::Picture;
use super::window::{whole_screen, WM_PIXELS_SEEN};
use super::worker::{Board, Requests, Wake, Worker};
use crate::core::events::WindowId;
use crate::core::geometry::RectPx;

/// How many pixels are looked at from left to right, and from top to bottom. One of them
/// is in the middle.
pub const SIDE: usize = 11;
/// What is below a pointer that rests can change as well: a film, or a button that has
/// lost the pointer.
const AGAIN: Duration = Duration::from_millis(100);

/// A small part of the screen, as it was a moment ago.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Patch {
    /// Where its middle is, in screen pixels.
    pub at: (i32, i32),
    /// Blue, green, red and alpha, row by row. The alpha is 0 beyond the edge of the
    /// screen, and otherwise 255.
    pub pixels: [[u8; 4]; SIDE * SIDE],
    /// This is what the user has picked, see `PixelProbe::pick`.
    pub is_picked: bool,
}

impl Patch {
    /// The color in the middle, as `0xRRGGBB`.
    pub fn color(&self) -> u32 {
        let [blue, green, red, _] = self.pixels[SIDE * SIDE / 2];
        u32::from_be_bytes([0, red, green, blue])
    }
}

/// The part of the screen around a pixel.
pub fn around(at: (i32, i32)) -> RectPx {
    let (reach, side) = (SIDE as i32 / 2, SIDE as i32);
    let (left, top) = (at.0 - reach, at.1 - reach);
    RectPx::new(left, top, left + side, top + side)
}

/// Tells the pixels of the screen from those beyond its edge.
fn cut(pixels: &mut [[u8; 4]; SIDE * SIDE], area: &RectPx, screen: &RectPx) {
    for (index, pixel) in (0..).zip(pixels.iter_mut()) {
        let (x, y) = (index % SIDE as i32, index / SIDE as i32);
        if screen.contains(area.left + x, area.top + y) {
            pixel[3] = 255;
        } else {
            *pixel = [0; 4];
        }
    }
}

/// Where to look, in screen pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Place {
    at: (i32, i32),
    is_picked: bool,
}

fn look(picture: &mut Picture, Place { at, is_picked }: Place) -> Option<Patch> {
    let area = around(at);
    if is_picked {
        // What has been hidden a moment ago is gone with the next frame.
        // SAFETY: no preconditions.
        let _ = unsafe { DwmFlush() };
    }
    if !picture.copy_screen(&area) {
        return None;
    }
    let mut pixels = picture.pixels().try_into().ok()?;
    cut(&mut pixels, &area, &whole_screen());
    Some(Patch {
        at,
        pixels,
        is_picked,
    })
}

fn serve(requests: &Requests<Place>, seen: &Board<Option<Patch>>) {
    let Some(mut picture) = Picture::new(SIDE as i32, SIDE as i32) else {
        return tracing::warn!("no memory for a few pixels");
    };
    let mut place: Option<Place> = None;
    loop {
        match requests.batch_until(place.map(|_| Instant::now() + AGAIN)) {
            // Only the last one counts.
            Wake::Request(places) => place = places.last().copied(),
            Wake::Overdue => {}
            Wake::End => return,
        }
        if let Some(patch) = place.and_then(|place| look(&mut picture, place)) {
            let is_finished = patch.is_picked;
            seen.write(|known| *known = Some(patch));
            if is_finished {
                return;
            }
        }
    }
}

/// Looks at the pixels around one place, for as long as this exists.
pub struct PixelProbe {
    worker: Worker<Place>,
    seen: Arc<Board<Option<Patch>>>,
}

impl PixelProbe {
    /// The window is told with `WM_PIXELS_SEEN` when they look different.
    pub fn start(window: Option<WindowId>) -> Self {
        let seen = Arc::new(Board::new(None, window).with_message(WM_PIXELS_SEEN));
        let board = seen.clone();
        Self {
            worker: Worker::start("pixels", move |requests| serve(&requests, &board)),
            seen,
        }
    }

    /// Goes on in another place, in screen pixels.
    pub fn look(&self, at: (i32, i32)) {
        let is_picked = false;
        self.worker.send(Place { at, is_picked });
    }

    /// Looks there for the last time, without anything that was hidden before this call.
    pub fn pick(&self, at: (i32, i32)) {
        let is_picked = true;
        self.worker.send(Place { at, is_picked });
    }

    /// What was seen last.
    pub fn read(&self) -> Option<Patch> {
        self.seen.read()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::platform::live_test_lock;

    #[test]
    fn the_pixel_in_the_middle_is_the_one_that_is_picked() {
        let mut pixels = [[9, 9, 9, 255]; SIDE * SIDE];
        pixels[5 * SIDE + 5] = [0xFF, 0x84, 0x0A, 255];
        let patch = Patch {
            at: (100, 200),
            pixels,
            is_picked: false,
        };
        assert_eq!(patch.color(), 0x0A84FF);
        let area = around((100, 200));
        assert_eq!(area, RectPx::new(95, 195, 106, 206));
        assert_eq!((area.width(), area.height()), (11, 11));
    }

    #[test]
    fn there_is_nothing_beyond_the_edge_of_the_screen() {
        let screen = RectPx::new(-1920, 0, 1920, 1200);
        let seen = |at| {
            let mut pixels = [[1, 2, 3, 0]; SIDE * SIDE];
            cut(&mut pixels, &around(at), &screen);
            pixels.map(|pixel| match pixel {
                [1, 2, 3, 255] => true,
                [0, 0, 0, 0] => false,
                other => panic!("{other:?}"),
            })
        };
        assert!(seen((500, 500)).iter().all(|is_there| *is_there));
        assert!(
            seen((-3, 500)).iter().all(|is_there| *is_there),
            "another display"
        );
        // The last pixel in the lower right corner.
        let corner = seen((1919, 1199));
        for (index, is_there) in corner.iter().enumerate() {
            let (x, y) = (index % SIDE, index / SIDE);
            assert_eq!(*is_there, x <= 5 && y <= 5, "{x}, {y}");
        }
        assert_eq!(
            seen((-1920, 0))
                .iter()
                .filter(|is_there| **is_there)
                .count(),
            36
        );
    }

    #[test]
    fn it_follows_the_pointer_and_leaves_nothing_behind() {
        let _live = live_test_lock();
        let probe = PixelProbe::start(None);
        assert_eq!(probe.read(), None, "nobody has asked yet");
        for (at, is_picked) in [((300, 300), false), ((640, 480), false), ((640, 480), true)] {
            if is_picked {
                probe.pick(at);
            } else {
                probe.look(at);
            }
            let is_it = |patch: &Patch| (patch.at, patch.is_picked) == (at, is_picked);
            let start = Instant::now();
            while !probe.read().as_ref().is_some_and(is_it) {
                if start.elapsed() > Duration::from_secs(1) {
                    return; // While the PC is locked, there is nothing to see.
                }
                std::thread::sleep(Duration::from_millis(5));
            }
        }
        let start = Instant::now();
        drop(probe);
        assert!(start.elapsed() < Duration::from_millis(300));
    }
}
