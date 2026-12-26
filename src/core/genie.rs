//! How a window flows into its icon on the dock, and out of it again.
//!
//! The picture of the window consists of thin rows. First its lower edge is pulled to the
//! icon, and the sides bend into a funnel. Then all rows fall through that funnel. The way
//! back is the same, from the end to the beginning.
//!
//! All places are in pixels of one common canvas.

use std::collections::HashMap;

use crate::core::events::WindowId;
use crate::core::geometry::{RectF, RectPx};

/// How long the way into the dock takes, and the way out of it, in seconds.
const WAY_IN: f32 = 0.27;
const WAY_OUT: f32 = 0.24;
/// Until this share of the way, the sides bend and the lower edge comes to the icon.
const BENT: f32 = 0.55;
const REACHED: f32 = 0.5;
/// From here on, the upper edge falls.
const FALLS: f32 = 0.18;
/// The icon feels the end of the stream here.
const CAUGHT: f32 = 0.86;
/// The real window has to come back below its picture, but not before that is in its place.
/// Even a quick app needs a frame or two.
const COMES_BACK: f32 = 0.07;
/// A stream that begins too late begins between these. It looks like a stream there, and no
/// longer like the window that has just gone.
const JOINS: [f32; 2] = [0.25, 0.45];
/// It is as faint as this then, and all there after so many seconds. A whole window that
/// appears where one has just gone would be a flash.
const FAINT: f32 = 0.3;
const EMERGES: f32 = 0.05;
/// No frame goes further than this, or a stall would leave a hole in the movement.
const LONGEST_FRAME: f32 = 1.0 / 30.0;
/// The funnel is at least this high, also for a window that begins below its icon.
const LOWEST_FUNNEL: f32 = 96.0;

/// How long an icon bounces that has caught a window, in seconds.
pub const BOUNCE: f32 = 0.13;

/// From 0 to 1 without a jolt at the beginning or the end. As a line, it is an S.
fn smooth(x: f32) -> f32 {
    let x = x.clamp(0.0, 1.0);
    x * x * (3.0 - 2.0 * x)
}

fn between(from: f32, to: f32, share: f32) -> f32 {
    from + (to - from) * share
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    /// The window is minimized.
    In,
    /// It comes back.
    Out,
}

/// How far the window is on its way.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Flow {
    direction: Direction,
    /// 0 where the window is, 1 inside of its icon.
    way: f32,
    /// Nobody has told the real window yet that it has to go, or to come back.
    is_owed: bool,
    /// Where it was when it began too late, if nobody had seen it by then.
    joined: Option<f32>,
}

/// What has to happen at a moment of the flow.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cue {
    /// The real window has to go now. Its picture is exactly above it.
    Leave,
    /// The icon catches the window.
    Catch,
    /// The real window has to come back now, to be there in time.
    Return,
}

impl Flow {
    pub fn new(direction: Direction) -> Self {
        let way = match direction {
            Direction::In => 0.0,
            Direction::Out => 1.0,
        };
        Self {
            direction,
            way,
            is_owed: false,
            joined: None,
        }
    }

    pub fn direction(&self) -> Direction {
        self.direction
    }

    /// Somebody wants it. `is_asked` is whether the real window does it already.
    pub fn start(&mut self, is_asked: bool) {
        self.is_owed = !is_asked;
    }

    /// What the real window has to be told before the end, if it does not know that yet.
    pub fn owed(&self) -> Option<Cue> {
        self.is_owed.then_some(match self.direction {
            Direction::In => Cue::Leave,
            Direction::Out => Cue::Return,
        })
    }

    fn tell(&mut self) -> Option<Cue> {
        let cue = self.owed();
        self.is_owed = false;
        cue
    }

    /// The picture is above the window, so nobody sees that go any more.
    pub fn covered(&mut self) -> Option<Cue> {
        match self.direction {
            Direction::In => self.tell(),
            Direction::Out => None,
        }
    }

    /// Nothing has covered the window when it went, so many seconds ago. At its beginning,
    /// the stream would bring it back for a moment, so it is on its way already. `is_seen`
    /// is whether its picture has just appeared after all.
    pub fn join(&mut self, missed: f32, is_seen: bool) {
        if self.direction == Direction::In {
            let [first, last] = JOINS;
            self.way = self.way.max((missed / WAY_IN).clamp(first, last));
            self.joined = (!is_seen).then_some(self.way);
        }
    }

    /// How much of the stream is to be seen.
    pub fn opacity(&self) -> f32 {
        self.joined.map_or(1.0, |joined| {
            let since = (self.way - joined) * WAY_IN;
            (FAINT + since / EMERGES).clamp(0.0, 1.0)
        })
    }

    /// The user has changed their mind. The window goes back from where it is.
    pub fn turn(&mut self, direction: Direction) -> Option<Cue> {
        if direction == self.direction {
            return None;
        }
        self.direction = direction;
        self.joined = None;
        // What it was told has to be taken back. What it does not know was never said.
        self.is_owed = !self.is_owed;
        // So close to its place, the real window has to be quick.
        let is_close = direction == Direction::In || self.way <= COMES_BACK;
        is_close.then(|| self.tell()).flatten()
    }

    pub fn way(&self) -> f32 {
        self.way
    }

    pub fn is_over(&self) -> bool {
        match self.direction {
            Direction::In => self.way >= 1.0,
            Direction::Out => self.way <= 0.0,
        }
    }

    pub fn tick(&mut self, dt: f32) -> Option<Cue> {
        let (before, dt) = (self.way, dt.clamp(0.0, LONGEST_FRAME));
        match self.direction {
            Direction::In => {
                self.way = (self.way + dt / WAY_IN).min(1.0);
                (before < CAUGHT && self.way >= CAUGHT).then_some(Cue::Catch)
            }
            Direction::Out => {
                self.way = (self.way - dt / WAY_OUT).max(0.0);
                (self.way <= COMES_BACK).then(|| self.tell()).flatten()
            }
        }
    }

    /// How much the picture has turned into glass, from 0 to 1. A window in its place is
    /// only a window.
    pub fn gloss(&self) -> f32 {
        smooth(self.way / BENT)
    }
}

/// Some thin rows of the picture, and where they are now.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Row {
    /// The first row of the picture, and the one after the last.
    pub from: u32,
    pub to: u32,
    pub left: f32,
    pub right: f32,
    pub top: f32,
    pub height: f32,
    /// How deep it is in the funnel, from 0 to 1.
    pub depth: f32,
}

/// The space between a window and its icon.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Funnel {
    pub window: RectF,
    /// The stream is as wide as the icon where it ends, in the middle of it.
    pub icon: RectF,
}

impl Funnel {
    /// How deep a height is in the funnel.
    fn depth(&self, y: f32) -> f32 {
        let end = self.icon.center_y();
        let start = self.window.y.min(end - LOWEST_FUNNEL);
        ((y - start) / (end - start)).clamp(0.0, 1.0)
    }

    /// The left and the right side at a depth.
    fn sides(&self, depth: f32, bend: f32) -> (f32, f32) {
        let share = smooth(depth) * bend;
        (
            between(self.window.x, self.icon.x, share),
            between(self.window.right(), self.icon.right(), share),
        )
    }

    /// The upper and the lower edge of the picture.
    fn edges(&self, way: f32) -> (f32, f32) {
        let end = self.icon.center_y();
        let fall = ((way - FALLS) / (1.0 - FALLS)).max(0.0);
        (
            between(self.window.y, end, fall * fall),
            between(self.window.bottom(), end, smooth(way / REACHED)),
        )
    }

    /// The rows of a picture with this height in pixels, from top to bottom and without any
    /// gap between them. At the beginning of the way, they are the window itself.
    pub fn rows(&self, way: f32, height: u32) -> Vec<Row> {
        let bend = smooth(way / BENT);
        let (top, bottom) = self.edges(way);
        // A window below its icon is upside down for a moment, but never on the screen.
        let (top, bottom) = (top.min(bottom), top.max(bottom));
        if height == 0 || bottom - top < 0.5 {
            return Vec::new();
        }
        let scale = (bottom - top) / height as f32;
        // As thin as they can be, or the sides would have steps. But several of them may
        // share a pixel of the screen.
        let step = (1.0 / scale).floor().max(1.0) as u32;
        let place = |row: u32| top + row as f32 * scale;
        let row = |from: u32| {
            let to = (from + step).min(height);
            let (upper, lower) = (place(from), place(to));
            let depth = self.depth((upper + lower) / 2.0);
            let (left, right) = self.sides(depth, bend);
            Row {
                from,
                to,
                left,
                right,
                top: upper,
                height: lower - upper,
                depth,
            }
        };
        (0..height).step_by(step as usize).map(row).collect()
    }

    /// Everything that the stream ever touches.
    pub fn reach(&self) -> RectF {
        self.window.union(self.icon)
    }
}

/// How large an icon is that has just caught a window, compared with one at rest. `share`
/// goes from 0 to 1 while it bounces. It swells, gets a little too small, and rests.
pub fn bounce(share: f32) -> f32 {
    const STRENGTH: f32 = 0.15;
    const DAMPING: f32 = 2.5;
    if !(0.0..1.0).contains(&share) {
        return 1.0;
    }
    let swing = (share * std::f32::consts::TAU).sin();
    1.0 + STRENGTH * (-DAMPING * share).exp() * swing
}

/// Where each window was seen last. Windows says of a minimized one only that it is
/// somewhere far away, but it comes back to its place.
#[derive(Debug, Default)]
pub struct Places(HashMap<WindowId, RectPx>);

impl Places {
    pub fn seen(&mut self, window: WindowId, place: RectPx) {
        self.0.insert(window, place);
    }

    pub fn of(&self, window: WindowId) -> Option<RectPx> {
        self.0.get(&window).copied()
    }

    /// Forgets the windows that are gone.
    pub fn retain(&mut self, is_there: impl Fn(WindowId) -> bool) {
        self.0.retain(|window, _| is_there(*window));
    }
}

/// Whether a window at this place can flow into a dock on this monitor. A tiny one is over
/// before anybody sees it, and one on another monitor would fly across both.
pub fn can_flow(window: &RectPx, monitor: &RectPx) -> bool {
    const SMALLEST: i32 = 48;
    let middle = (
        (window.left + window.right) / 2,
        (window.top + window.bottom) / 2,
    );
    window.width() >= SMALLEST
        && window.height() >= SMALLEST
        && monitor.contains(middle.0, middle.1)
}

#[cfg(test)]
mod tests {
    use super::*;

    const ICON: RectF = RectF {
        x: 900.0,
        y: 1144.0,
        w: 44.0,
        h: 44.0,
    };

    fn funnel(x: f32, y: f32, w: f32, h: f32) -> Funnel {
        Funnel {
            window: RectF::new(x, y, w, h),
            icon: ICON,
        }
    }

    /// In the middle, at the edges, everywhere, very small, and below the icon.
    fn funnels() -> [Funnel; 6] {
        [
            funnel(500.0, 300.0, 800.0, 500.0),
            funnel(0.0, 0.0, 300.0, 900.0),
            funnel(1500.0, 700.0, 420.0, 300.0),
            funnel(0.0, 0.0, 1920.0, 1200.0),
            funnel(880.0, 1100.0, 60.0, 50.0),
            funnel(200.0, 1170.0, 700.0, 400.0),
        ]
    }

    fn close(a: f32, b: f32) -> bool {
        (a - b).abs() < 0.01
    }

    /// The rows of a picture that has the size of its window.
    fn rows(funnel: &Funnel, way: f32) -> Vec<Row> {
        funnel.rows(way, funnel.window.h as u32)
    }

    #[test]
    fn it_begins_as_the_window_itself() {
        for funnel in funnels() {
            let RectF { x, y, w, h } = funnel.window;
            let rows = rows(&funnel, 0.0);
            assert_eq!(rows.len(), h as usize);
            for (index, row) in rows.iter().enumerate() {
                assert_eq!((row.left, row.right), (x, x + w));
                // Each pixel of the picture is on the pixel where it was.
                assert_eq!(row.from as usize, index);
                assert!(close(row.top, y + index as f32) && close(row.height, 1.0));
            }
        }
    }

    #[test]
    fn it_ends_inside_of_the_icon() {
        for funnel in &funnels()[..5] {
            assert!(rows(funnel, 1.0).is_empty());
            let rows = rows(funnel, 0.97);
            let last = rows.last().unwrap();
            assert!((last.top - ICON.center_y()).abs() < 3.0);
            assert!((last.left - ICON.x).abs() < 1.0);
            assert!((last.right - ICON.right()).abs() < 1.0);
        }
    }

    #[test]
    fn the_rows_have_no_gap_and_show_the_whole_picture() {
        for funnel in funnels() {
            let height = funnel.window.h as u32;
            for way in (0..98).map(|percent| percent as f32 / 100.0) {
                let rows = rows(&funnel, way);
                if rows.is_empty() {
                    // Only below the icon, where there is no way to go.
                    assert!(funnel.window.y > ICON.center_y() && way > 0.45);
                    continue;
                }
                assert_eq!((rows[0].from, rows.last().unwrap().to), (0, height));
                for pair in rows.windows(2) {
                    assert!((pair[0].top + pair[0].height - pair[1].top).abs() < 0.001);
                    assert_eq!(pair[0].to, pair[1].from);
                }
                // There are no more than pixels on the screen, by and large.
                let room = rows.last().unwrap().top - rows[0].top;
                assert!(rows.len() as f32 <= 2.0 * room + 2.0);
                for row in &rows {
                    let values = [row.left, row.right, row.top, row.height];
                    assert!(values.iter().all(|value| value.is_finite()));
                    assert!(row.left < row.right && row.height > 0.0);
                }
            }
        }
        assert!(funnels()[0].rows(0.5, 0).is_empty());
    }

    #[test]
    fn the_sides_are_curves_that_get_narrower_all_the_way_down() {
        let funnel = funnel(500.0, 100.0, 800.0, 700.0);
        // They leave the window straight down, bend, and come to the icon straight as well.
        let width = |depth: f32| {
            let (left, right) = funnel.sides(depth, 1.0);
            right - left
        };
        let slope = |depth: f32| (width(depth) - width(depth + 0.01)) * 100.0;
        let [first, middle, last] = [0.0, 0.5, 0.99].map(slope);
        assert!(
            middle > 20.0 * first && middle > 20.0 * last,
            "{first} {middle} {last}"
        );
        assert_eq!((width(0.0), width(1.0)), (800.0, 44.0));

        let rows = rows(&funnel, 0.55);
        let widths: Vec<f32> = rows.iter().map(|row| row.right - row.left).collect();
        assert!(widths.windows(2).all(|pair| pair[1] <= pair[0]));
        // No row is much narrower than the one above it, so that the edge has no steps.
        let steps = widths.windows(2).map(|pair| pair[0] - pair[1]);
        let largest = steps.fold(0.0, f32::max);
        assert!(largest < 2.0, "{largest}");
    }

    #[test]
    fn everything_goes_down_and_never_leaves_its_space() {
        for funnel in &funnels()[..4] {
            let reach = funnel.reach();
            let mut before = f32::MIN;
            for way in (0..=100).map(|percent| percent as f32 / 100.0) {
                let (top, bottom) = funnel.edges(way);
                assert!(top >= before, "the upper edge never goes back");
                before = top;
                assert!(top <= bottom + 0.01);
                for row in rows(funnel, way) {
                    assert!(row.left >= reach.x - 0.01);
                    assert!(row.right <= reach.right() + 0.01);
                    assert!(row.top >= reach.y - 1.0);
                    assert!(row.top + row.height <= reach.bottom() + 1.0);
                }
            }
        }
    }

    #[test]
    fn the_way_in_takes_270_ms_and_the_way_out_240() {
        let frames = |direction: Direction| {
            let mut flow = Flow::new(direction);
            flow.start(false);
            assert_eq!(flow.covered().is_some(), direction == Direction::In);
            let mut cues = Vec::new();
            let mut time = 0.0;
            while !flow.is_over() {
                time += 1.0 / 60.0;
                cues.extend(flow.tick(1.0 / 60.0).map(|cue| (cue, time)));
                assert!(time < 1.0);
            }
            (time, cues)
        };
        let (time, cues) = frames(Direction::In);
        assert!((0.26..=0.29).contains(&time), "{time}");
        assert_eq!(cues.len(), 1);
        assert_eq!(cues[0].0, Cue::Catch);
        assert!(time - cues[0].1 < 0.06, "just before the end");
        let (time, cues) = frames(Direction::Out);
        assert!((0.23..=0.26).contains(&time), "{time}");
        assert_eq!(cues.len(), 1);
        assert_eq!(cues[0].0, Cue::Return);
        assert!(
            time - cues[0].1 < 0.02,
            "the picture is in its place by then"
        );
    }

    #[test]
    fn a_stall_does_not_skip_the_movement() {
        let mut flow = Flow::new(Direction::In);
        flow.tick(5.0);
        assert!(flow.way() < 0.15 && !flow.is_over());
        flow.tick(-1.0);
        assert!(flow.way() > 0.1);
    }

    #[test]
    fn it_turns_around_where_it_is() {
        let mut flow = Flow::new(Direction::In);
        for _ in 0..8 {
            flow.tick(1.0 / 60.0);
        }
        let way = flow.way();
        assert!(way > 0.4 && way < 0.6);
        assert_eq!(flow.turn(Direction::In), None);
        assert_eq!(flow.turn(Direction::Out), None);
        assert_eq!(flow.way(), way);
        assert_eq!(flow.direction(), Direction::Out);
        flow.tick(1.0 / 60.0);
        assert!(flow.way() < way);
        let mut cues = Vec::new();
        while !flow.is_over() {
            cues.extend(flow.tick(1.0 / 60.0));
        }
        assert_eq!(flow.way(), 0.0);
        assert_eq!(cues, [Cue::Return]);
    }

    /// Windows that are asked twice, or never, would be somewhere else than their picture.
    #[test]
    fn a_window_is_told_once_what_it_has_to_do() {
        use Direction::{In, Out};
        // The button in its title bar was clicked, so it goes by itself.
        let mut flow = Flow::new(In);
        flow.start(true);
        assert_eq!((flow.owed(), flow.covered()), (None, None));
        // It has hardly begun to go.
        flow.tick(0.01);
        assert_eq!(flow.turn(Out), Some(Cue::Return));
        assert_eq!((flow.tick(1.0 / 60.0), flow.owed()), (None, None));
        // It is on its way back, so it has to be told that it has to go after all.
        assert_eq!(flow.turn(In), Some(Cue::Leave));
        assert_eq!((flow.covered(), flow.owed()), (None, None));

        // The icon was clicked. The window goes as soon as something covers it.
        let mut flow = Flow::new(In);
        assert_eq!(flow.owed(), None, "nobody wants it yet");
        flow.start(false);
        assert_eq!(flow.owed(), Some(Cue::Leave));
        let mut early = flow;
        assert_eq!(early.turn(Out), None, "it was never told to go");
        assert_eq!((early.tick(1.0 / 60.0), early.is_over()), (None, true));
        assert_eq!(flow.covered(), Some(Cue::Leave));
        assert_eq!((flow.covered(), flow.owed()), (None, None));

        // It comes back, and goes again before it was told so.
        let mut flow = Flow::new(Out);
        flow.start(false);
        assert_eq!((flow.covered(), flow.owed()), (None, Some(Cue::Return)));
        flow.tick(0.05);
        assert_eq!((flow.turn(In), flow.owed()), (None, None));
    }

    #[test]
    fn a_late_stream_joins_the_way_of_its_window() {
        let joined = |direction: Direction, missed: f32| {
            let mut flow = Flow::new(direction);
            flow.join(missed, false);
            flow.way()
        };
        assert_eq!(joined(Direction::In, 0.0), 0.25, "it looks like a stream");
        assert!(close(joined(Direction::In, 0.108), 0.4));
        assert_eq!(joined(Direction::In, 9.0), 0.45, "the rest is still seen");
        assert_eq!(joined(Direction::Out, 0.1), 1.0, "nothing has gone there");
    }

    /// The window has gone already, and must not flash up again.
    #[test]
    fn a_late_stream_does_not_appear_at_once() {
        let mut flow = Flow::new(Direction::In);
        assert_eq!(flow.opacity(), 1.0, "it covers its window");
        flow.join(0.07, false);
        let mut seen = vec![flow.opacity()];
        while !flow.is_over() {
            flow.tick(1.0 / 60.0);
            seen.push(flow.opacity());
        }
        assert!(seen[0] > 0.0 && seen[0] < 0.4, "{seen:?}");
        assert!(seen.windows(2).all(|pair| pair[0] <= pair[1]), "{seen:?}");
        assert!(seen[1] < 0.8 && seen[4] == 1.0, "{seen:?}");

        // Somebody wants the window back, and it has to be all there in its place.
        let mut flow = Flow::new(Direction::In);
        flow.join(0.07, false);
        flow.turn(Direction::Out);
        assert_eq!(flow.opacity(), 1.0);

        // It is there already, and would get darker for a moment.
        let mut flow = Flow::new(Direction::In);
        flow.join(0.01, true);
        assert_eq!((flow.way(), flow.opacity()), (0.25, 1.0));
        assert_eq!(Flow::new(Direction::Out).opacity(), 1.0);
    }

    #[test]
    fn a_window_in_its_place_is_not_made_of_glass() {
        assert_eq!(Flow::new(Direction::In).gloss(), 0.0);
        assert_eq!(Flow::new(Direction::Out).gloss(), 1.0);
    }

    #[test]
    fn an_icon_that_has_caught_a_window_swells_and_rests() {
        assert_eq!((bounce(0.0), bounce(1.0)), (1.0, 1.0));
        assert_eq!((bounce(-3.0), bounce(9.0)), (1.0, 1.0));
        let sizes: Vec<f32> = (0..100).map(|step| bounce(step as f32 / 100.0)).collect();
        let largest = sizes.iter().copied().fold(0.0, f32::max);
        let smallest = sizes.iter().copied().fold(9.0, f32::min);
        // An icon of 44 DIPs has 9 DIPs above it in its pill, and 4 to the next one.
        assert!((1.06..1.12).contains(&largest), "{largest}");
        assert!((0.96..0.99).contains(&smallest), "{smallest}");
        assert!((sizes[99] - 1.0).abs() < 0.01, "without a jolt at the end");
    }

    #[test]
    fn a_minimized_window_keeps_its_place() {
        let mut places = Places::default();
        let place = RectPx::new(10, 20, 500, 400);
        places.seen(7, place);
        places.seen(8, place.offset(5, 5));
        places.seen(8, place);
        assert_eq!((places.of(7), places.of(8)), (Some(place), Some(place)));
        places.retain(|window| window == 8);
        assert_eq!((places.of(7), places.of(8)), (None, Some(place)));
    }

    #[test]
    fn only_windows_on_the_monitor_of_the_dock_flow_into_it() {
        let monitor = RectPx::new(0, 0, 1920, 1200);
        assert!(can_flow(&RectPx::new(100, 100, 900, 700), &monitor));
        assert!(can_flow(&RectPx::new(0, 0, 1920, 1200), &monitor));
        assert!(can_flow(&RectPx::new(-300, 100, 900, 700), &monitor));
        assert!(!can_flow(&RectPx::new(1920, 0, 3840, 1080), &monitor));
        assert!(!can_flow(&RectPx::new(-900, 100, 700, 700), &monitor));
        assert!(!can_flow(&RectPx::new(100, 100, 140, 700), &monitor));
        assert!(!can_flow(
            &RectPx::new(-32000, -32000, -31840, -31972),
            &monitor
        ));
    }
}
