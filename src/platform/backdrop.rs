//! Looks at the screen around our glass, to find out how bright it is there.
//!
//! Nothing here runs on its own. The dock asks for a look when something behind its glass
//! may have changed, and the thread rests until the next time.
//!
//! A look takes parts of the screen that show no window of ours, or not yet. So none has to
//! be left out of the copy. `SetWindowDisplayAffinity` could do that, but the dock would
//! then disappear from every recording and every shared screen for as long, and flicker
//! there.

use std::ops::Range;
use std::sync::Arc;
use std::time::Duration;

use super::screen::Picture;
use super::worker::{Board, Requests, Wake, Worker};
use crate::core::contrast::{Film, LightMap, Meter};
use crate::core::events::WindowId;
use crate::core::geometry::RectPx;

/// A copy is smaller by this factor. Its pixels are averages of what is there.
const CELL: i32 = 4;
/// A look takes a frame. The exit of the dock does not wait much longer.
const PATIENCE: Duration = Duration::from_millis(300);

/// A question about the glass of one window.
#[derive(Debug, Clone, PartialEq)]
pub struct Look {
    pub window: WindowId,
    /// The parts of the screen that show the same as the glass.
    pub parts: Vec<RectPx>,
    /// The tint, which does not cover these parts.
    pub film: Film,
    /// Whether the glass is so wide that each place on it matters. Then there is only one
    /// part, and it is where the glass will be.
    pub wants_map: bool,
}

/// How bright the glass of a window is, from 0 to 1.
#[derive(Debug, Clone, PartialEq)]
pub struct Seen {
    pub window: WindowId,
    pub luminance: f32,
    pub map: Option<LightMap>,
}

/// The rows and columns of a part, in a copy of `area`. Without the cells that it only
/// has a share of.
fn cells(area: &RectPx, part: &RectPx) -> (Range<usize>, Range<usize>) {
    let first = |from: i32, start: i32| ((from - start + CELL - 1) / CELL).max(0) as usize;
    let end = |to: i32, start: i32| ((to - start) / CELL).max(0) as usize;
    (
        first(part.top, area.top)..end(part.bottom, area.top),
        first(part.left, area.left)..end(part.right, area.left),
    )
}

/// The average light of each place, from a copy of `area` with rows of this length.
fn map(area: &RectPx, rows: &[&[[u8; 4]]], columns: usize, meter: &Meter) -> LightMap {
    const SIDE: usize = (LightMap::CELL / CELL) as usize;
    let mut cells = Vec::new();
    for rows in rows.chunks(SIDE) {
        for left in (0..columns).step_by(SIDE) {
            let right = (left + SIDE).min(columns);
            let pixels = rows.iter().filter_map(|row| row.get(left..right)).flatten();
            cells.push(meter.average(pixels.map(rgb)).unwrap_or_default());
        }
    }
    LightMap::new(*area, columns.div_ceil(SIDE), cells)
}

fn rgb(&[blue, green, red, _]: &[u8; 4]) -> [u8; 3] {
    [red, green, blue]
}

fn measure(look: &Look) -> Option<Seen> {
    let around = look.parts.iter().copied().reduce(RectPx::union)?;
    let (columns, rows) = (around.width() / CELL, around.height() / CELL);
    let area = RectPx {
        right: around.left + columns * CELL,
        bottom: around.top + rows * CELL,
        ..around
    };
    let mut picture = Picture::new(columns, rows)?;
    if !picture.copy_screen(&area) {
        return None; // The PC is locked, or Windows asks for a permission.
    }
    let all: Vec<&[[u8; 4]]> = picture.pixels().chunks_exact(columns as usize).collect();
    let seen = look.parts.iter().flat_map(|part| {
        let (rows, columns) = cells(&area, part);
        let rows = all.get(rows).unwrap_or_default().iter();
        rows.filter_map(move |row| row.get(columns.clone()))
    });
    let meter = Meter::below(&look.film);
    let columns = columns as usize;
    Some(Seen {
        window: look.window,
        luminance: meter.average(seen.flatten().map(rgb))?,
        map: look.wants_map.then(|| map(&area, &all, columns, &meter)),
    })
}

/// Only the last question about each window matters.
fn newest(looks: Vec<Look>) -> Vec<Look> {
    let mut newest: Vec<Look> = Vec::new();
    for look in looks {
        newest.retain(|old| old.window != look.window);
        newest.push(look);
    }
    newest
}

fn serve(requests: &Requests<Look>, found: &Board<Vec<Seen>>) {
    while let Wake::Request(looks) = requests.batch_until(None) {
        for look in newest(looks) {
            let Some(new) = measure(&look) else {
                continue;
            };
            let (window, luminance) = (new.window, new.luminance);
            tracing::debug!(window, luminance, "light behind the glass");
            found.write(|seen| {
                seen.retain(|seen| seen.window != window);
                seen.push(new);
            });
        }
    }
}

/// The thread that looks. It tells `window` when it has seen something.
pub struct Backdrop {
    worker: Worker<Look>,
    found: Arc<Board<Vec<Seen>>>,
}

impl Backdrop {
    pub fn start(window: Option<WindowId>) -> Self {
        let found = Arc::new(Board::new(Vec::new(), window));
        let board = found.clone();
        let worker = Worker::start("backdrop", move |requests| serve(&requests, &board));
        Self {
            worker: worker.with_patience(PATIENCE),
            found,
        }
    }

    pub fn look(&self, look: Look) {
        self.worker.send(look);
    }

    /// What was seen since the last time.
    pub fn take(&self) -> Vec<Seen> {
        self.found.take()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::platform::live_test_lock;
    use std::time::Instant;

    fn look(window: WindowId, parts: &[RectPx]) -> Look {
        Look {
            window,
            parts: parts.to_vec(),
            film: Film::default(),
            wants_map: false,
        }
    }

    #[test]
    fn a_map_has_the_average_light_of_each_place() {
        let (white, black) = ([255; 4], [0, 0, 0, 255]);
        // 6 columns and 5 rows of a copy, which is 24 by 20 pixels on the screen.
        let picture: Vec<[u8; 4]> = (0..30)
            .map(|cell| if cell % 6 < 2 { white } else { black })
            .collect();
        let rows: Vec<&[[u8; 4]]> = picture.chunks_exact(6).collect();
        let area = RectPx::new(200, 300, 224, 320);
        let meter = Meter::below(&Film::default());
        let expected = LightMap::new(area, 2, vec![0.5, 0.0, 0.5, 0.0]);
        assert_eq!(map(&area, &rows, 6, &meter), expected);
    }

    #[test]
    fn a_part_has_only_the_cells_that_are_its_own() {
        let area = RectPx::new(554, 1055, 1366, 1142);
        let above = RectPx::new(634, 1055, 1286, 1067);
        assert_eq!(cells(&area, &above), (0..3, 20..183));
        // Three pixels into the next cell, on each side.
        let beside = RectPx::new(557, 1058, 617, 1138);
        assert_eq!(cells(&area, &beside), (1..20, 1..15));
        let tiny = RectPx::new(557, 1058, 559, 1060);
        let (rows, columns) = cells(&area, &tiny);
        assert!(rows.is_empty() && columns.is_empty());
    }

    #[test]
    fn a_window_that_moves_on_is_looked_at_once() {
        let [here, there] = [10, 20].map(|x| RectPx::new(x, 0, x + 5, 5));
        let looks = vec![look(1, &[here]), look(2, &[here]), look(1, &[there])];
        let expected = [look(2, &[here]), look(1, &[there])];
        assert_eq!(newest(looks), expected);
    }

    #[test]
    fn the_thread_sees_the_screen_and_ends() {
        let _live = live_test_lock();
        let backdrop = Backdrop::start(None);
        assert!(backdrop.take().is_empty(), "nobody has asked yet");
        backdrop.look(look(7, &[RectPx::new(100, 600, 400, 640)]));
        backdrop.look(look(8, &[]));
        let start = Instant::now();
        let mut seen = Vec::new();
        while seen.is_empty() && start.elapsed() < Duration::from_secs(5) {
            std::thread::sleep(Duration::from_millis(5));
            seen = backdrop.take();
        }
        // Without a desktop, such as on a build server, there is nothing to see.
        for seen in &seen {
            assert_eq!(seen.window, 7);
            assert!((0.0..=1.0).contains(&seen.luminance), "{seen:?}");
        }
        assert!(backdrop.take().is_empty(), "each answer is given once");
        let start = Instant::now();
        drop(backdrop);
        assert!(start.elapsed() < Duration::from_millis(250));
    }
}
