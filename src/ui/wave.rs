//! The wave that music makes in the glass of the dock. The upper edge of the glass rises and
//! falls with it, as if the glass was liquid.
//!
//! All pills of the dock show one wave. It is laid over the whole row, from the left end
//! of the first pill to the right end of the last one, and the edge of each pill follows its
//! own part. Nothing is between two pills.
//!
//! This is only the shape. `wave_window` shows it.

use std::f32::consts::TAU;
use std::ops::Range;

use crate::core::animation::Spring1D;
use crate::core::control_state::Volume;
use crate::core::geometry::RectF;
use crate::core::spectrum::{Bands, Ripple, BANDS};
use crate::ui::theme;

/// About how far two points of the edge are from each other, in DIPs at the scale 1. The
/// line between them is a curve.
const STEP: f32 = 9.0;
/// How far the edge needs from a round corner to its full height. A short pill has less
/// room for that.
const SHORE: f32 = 56.0;
/// Each tone moves its neighbors as well, or it would be a spike. In parts, and at least
/// so many DIPs.
const SPREAD: f32 = 0.8;
const LEAST_SPREAD: f32 = 13.0;

/// How much of its height the wave keeps while something is open above the dock.
pub const LOW: f32 = 0.25;

/// Its neighbors and the crests take something from every height. This gives it back.
const GAIN: f32 = 1.9;

/// Two waves that run along the edge and part it into crests. Each has a share of its
/// height, a length, and a distance for every second. They run against each other. Where
/// the music lifts nothing, there is nothing to run over.
const FLOW: [(f32, f32, f32); 2] = [(0.30, 112.0, 42.0), (0.14, 63.0, -30.0)];

/// The share of the height at a place, up to 1.
fn flow(x: f32, time: f32) -> f32 {
    let (mut height, mut most) = (1.0, 1.0);
    for (share, length, speed) in FLOW {
        // Kept small, because the time goes on for hours.
        let turns = (time * speed / length).fract() - x / length;
        height += share * (TAU * turns).sin();
        most += share;
    }
    height / most
}

/// How much of its height the wave has at this volume. Whoever turns it down makes the
/// wave smaller, but it can be seen for as long as something can be heard.
pub fn lift(volume: Option<Volume>) -> f32 {
    const LEAST: f32 = 0.25;
    let share = |volume: Volume| LEAST + (1.0 - LEAST) * volume.level.clamp(0.0, 1.0);
    volume.map_or(1.0, share)
}

/// How much of its height the wave has right now, from 0 to 1. It makes room for what opens
/// above the dock, and follows the volume of the PC. Whatever happens, the glass never jumps.
pub struct Room(Spring1D);

impl Default for Room {
    fn default() -> Self {
        /// It takes about as long as a popover needs to appear.
        const OMEGA: f32 = 26.0;
        Self(Spring1D::new(0.0, OMEGA, 0.01))
    }
}

impl Room {
    pub fn share(&self) -> f32 {
        self.0.value()
    }

    /// Goes on towards another share for so many seconds.
    pub fn follow(&mut self, share: f32, seconds: f32) {
        /// After a rest, which may have been hours, the first beat only opens the window.
        const FIRST: f32 = 0.004;
        let is_at_rest = self.share() == 0.0;
        self.0.set_target(share);
        self.0.tick(if is_at_rest { FIRST } else { seconds });
    }

    /// So little of the height cannot be seen any more.
    pub fn is_flat(&self) -> bool {
        self.share() < 0.02
    }

    /// The glass is flat. The next music lifts it from there.
    pub fn rest(&mut self) {
        self.0.snap_to(0.0);
    }
}

/// What the wave stands on, and how high it may be right now.
#[derive(Debug, Clone, PartialEq)]
pub struct Scene {
    /// The pills of the dock from left to right, in DIPs.
    pub pills: Vec<RectF>,
    /// The scale of the dock.
    pub scale: f32,
    pub dpi_scale: f32,
    /// How much of its height the wave may have, from 0 to 1.
    pub room: f32,
}

impl Scene {
    /// Pixels for each DIP at the scale 1.
    pub fn pixels(&self) -> f32 {
        self.scale * self.dpi_scale
    }

    /// The pills on whole pixels, as the dock draws them at rest.
    pub fn pills_px(&self) -> Vec<RectF> {
        let on_pixels = |pill: &RectF| {
            let pill = pill.to_px(self.dpi_scale);
            let [x, y, w, h] = [pill.left, pill.top, pill.width(), pill.height()];
            RectF::new(x as f32, y as f32, w as f32, h as f32)
        };
        self.pills.iter().map(on_pixels).collect()
    }
}

/// A point of a line in pixels, and how far the line falls there for each pixel to the
/// right.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Node {
    pub x: f32,
    pub y: f32,
    pub slope: f32,
}

/// A smooth line from left to right. All of its nodes have the same distance, and it is
/// level at both ends.
#[derive(Debug, Clone, PartialEq)]
pub struct Curve(Vec<Node>);

impl Curve {
    fn through(points: impl IntoIterator<Item = (f32, f32)>) -> Self {
        let level = |(x, y)| Node { x, y, slope: 0.0 };
        let mut nodes: Vec<Node> = points.into_iter().map(level).collect();
        for index in 1..nodes.len().saturating_sub(1) {
            let (before, after) = (nodes[index - 1], nodes[index + 1]);
            nodes[index].slope = (after.y - before.y) / (after.x - before.x);
        }
        Self(nodes)
    }

    pub fn nodes(&self) -> &[Node] {
        &self.0
    }

    /// The line that is everywhere so many pixels below this one.
    pub fn below(&self, distance: f32) -> Self {
        // Straight down, that is farther where the line is steep.
        let lower = |node: &Node| {
            let long = (1.0 + node.slope * node.slope).sqrt();
            (node.x, node.y + distance * long)
        };
        Self::through(self.0.iter().map(lower))
    }
}

/// The glass of one pill, in pixels of the canvas.
#[derive(Debug, Clone, PartialEq)]
pub struct Body {
    /// At rest.
    pub pill: RectF,
    pub radius: f32,
    /// Its upper edge between the round corners. `None` where they touch each other.
    pub edge: Option<Curve>,
}

/// Where the upper edge of a pill is straight, between its round corners and on whole
/// pixels.
pub fn straight_edge(pill: &RectF, radius: f32) -> Range<f32> {
    (pill.x + radius).ceil()..(pill.right() - radius).floor()
}

/// The room above the pills that the highest wave needs, in pixels.
pub fn rise(scale: f32) -> f32 {
    (theme::WAVE_HEIGHT * scale).ceil() + 1.0
}

/// The music over the whole width of the dock.
struct Field<'a> {
    ripple: &'a Ripple,
    left: f32,
    width: f32,
    /// How many parts of the music are moved together by each of them.
    spread: f32,
    /// Pixels for each DIP at the scale 1.
    s: f32,
}

impl Field<'_> {
    /// How high the wave is here, from 0 to 1.
    fn at(&self, x: f32) -> f32 {
        // The low tones are in the middle, and the high ones at both ends.
        let share = (x - self.left) / self.width;
        let part = (2.0 * share - 1.0).abs() * (BANDS - 1) as f32;
        let strength = strength_at(&self.ripple.bands, part, self.spread);
        limited(GAIN * strength * flow((x - self.left) / self.s, self.ripple.time))
    }
}

/// How the music bends the glass of each pill. `None` while the glass is at rest.
pub fn bodies(ripple: &Ripple, scene: &Scene) -> Option<Vec<Body>> {
    if ripple.is_still() || scene.room <= 0.0 {
        return None;
    }
    let (pills, s) = (scene.pills_px(), scene.pixels());
    let (left, right) = (pills.first()?.x, pills.last()?.right());
    let width = (right - left).max(1.0);
    let part = width / 2.0 / (BANDS - 1) as f32;
    let field = Field {
        ripple,
        left,
        width,
        spread: SPREAD.max(LEAST_SPREAD * s / part),
        s,
    };
    let most = scene.room * theme::WAVE_HEIGHT * s;
    let bend = |pill: RectF| {
        let radius = theme::DOCK_CORNER_RADIUS * s;
        let Range { start, end } = straight_edge(&pill, radius);
        let width = end - start;
        let shore = (SHORE * s).min(width / 2.0);
        let count = (width / (STEP * s)).ceil().max(4.0) as usize;
        let point = |index: usize| {
            let x = start + width * index as f32 / count as f32;
            let to_end = (x - start).min(end - x).max(0.0);
            (x, pill.y - most * smooth(to_end / shore) * field.at(x))
        };
        Body {
            pill,
            radius,
            edge: (width >= 1.0).then(|| Curve::through((0..=count).map(point))),
        }
    };
    Some(pills.into_iter().map(bend).collect())
}

/// The same height, but never more than 1, and without an edge where that begins.
fn limited(height: f32) -> f32 {
    height / (1.0 + height.powi(8)).powf(1.0 / 8.0)
}

/// From 0 to 1. At both ends, not even the bend of the line changes suddenly: that would
/// look like a corner in the glass.
fn smooth(share: f32) -> f32 {
    let share = share.clamp(0.0, 1.0);
    share.powi(3) * (10.0 + share * (6.0 * share - 15.0))
}

/// How strong the music is between two parts.
fn strength_at(bands: &Bands, part: f32, spread: f32) -> f32 {
    let mut sum = (0.0, 0.0);
    for (index, band) in bands.iter().enumerate() {
        let far = (index as f32 - part) / spread;
        let share = (-0.5 * far * far).exp();
        sum = (sum.0 + share * band, sum.1 + share);
    }
    sum.0 / sum.1
}

#[cfg(test)]
mod tests {
    use super::*;

    const WHOLE: RectF = RectF::new(100.0, 40.0, 760.0, 62.0);
    /// The same row in two pills.
    const DOCK: RectF = RectF::new(100.0, 40.0, 540.0, 62.0);
    const ISLAND: RectF = RectF::new(650.0, 40.0, 210.0, 62.0);

    fn ripple(level: impl Fn(usize) -> f32, time: f32) -> Ripple {
        let bands = std::array::from_fn(level);
        Ripple { bands, time }
    }

    fn loud(time: f32) -> Ripple {
        ripple(|_| 1.0, time)
    }

    /// Loud music has strong low tones, and weaker ones above.
    fn music(time: f32) -> Ripple {
        ripple(|band| 1.0 - 0.7 * band as f32 / BANDS as f32, time)
    }

    fn scene(pills: &[RectF]) -> Scene {
        Scene {
            pills: pills.to_vec(),
            scale: 1.0,
            dpi_scale: 1.0,
            room: 1.0,
        }
    }

    /// The upper edges of all pills.
    fn edges(ripple: &Ripple, pills: &[RectF]) -> Vec<Curve> {
        let bodies = bodies(ripple, &scene(pills)).unwrap().into_iter();
        bodies.map(|body| body.edge.unwrap()).collect()
    }

    /// Where a line is at this place, as Direct2D draws it.
    fn y_at(curve: &Curve, x: f32) -> f32 {
        let nodes = curve.nodes();
        let step = nodes[1].x - nodes[0].x;
        let index = ((x - nodes[0].x) / step) as usize;
        let (a, b) = (nodes[index], nodes[(index + 1).min(nodes.len() - 1)]);
        let t = (x - a.x) / step;
        let handles = (a.y + a.slope * step / 3.0, b.y - b.slope * step / 3.0);
        let u = 1.0 - t;
        u.powi(3) * a.y
            + 3.0 * u * u * t * handles.0
            + 3.0 * u * t * t * handles.1
            + t.powi(3) * b.y
    }

    fn highest(curve: &Curve) -> Node {
        let nodes = curve.nodes().iter();
        *nodes.min_by(|a, b| a.y.total_cmp(&b.y)).unwrap()
    }

    /// A song often begins with its full loudness, and the last one was hours ago.
    #[test]
    fn the_glass_swells_softly_when_music_begins() {
        const BEAT: f32 = 1.0 / 30.0;
        let mut room = Room::default();
        assert!(room.is_flat() && room.share() == 0.0);
        room.follow(1.0, 3600.0);
        assert!(room.share() > 0.0, "it has begun");
        assert!(room.is_flat(), "but nothing can be seen yet");
        let mut shares = vec![room.share()];
        for _ in 0..8 {
            room.follow(1.0, BEAT);
            shares.push(room.share());
        }
        for pair in shares.windows(2) {
            let step = pair[1] - pair[0];
            assert!((0.0..0.4).contains(&step), "{shares:?}");
        }
        assert!(shares[1] < 0.35 && shares[6] > 0.9, "{shares:?}");

        // Somebody mutes it. The glass sinks, and the next song begins from there.
        room.follow(0.0, BEAT);
        assert!(room.share() > 0.6, "{}", room.share());
        let beats = (0..20).take_while(|_| {
            room.follow(0.0, BEAT);
            !room.is_flat()
        });
        assert!((3..9).contains(&beats.count()));
        room.rest();
        assert_eq!(room.share(), 0.0);
        room.follow(0.0, BEAT);
        assert_eq!(room.share(), 0.0, "nothing moves without music");
    }

    #[test]
    fn glass_is_at_rest_without_music() {
        let pills = [WHOLE];
        let quiet = Ripple {
            time: 3.0,
            ..Ripple::default()
        };
        assert_eq!(bodies(&quiet, &scene(&pills)), None);
        assert_eq!(bodies(&music(0.0), &scene(&[])), None);
        let hidden = Scene {
            room: 0.0,
            ..scene(&pills)
        };
        assert_eq!(bodies(&music(0.0), &hidden), None);
        // The round corners of a small pill touch each other. It has no edge to bend.
        let ball = RectF { w: 40.0, ..ISLAND };
        let all = bodies(&music(0.0), &scene(&[DOCK, ball])).unwrap();
        assert!(all[0].edge.is_some() && all[1].edge.is_none());
        assert_eq!(all[1].pill, ball);
    }

    /// The straight edge becomes the wave. It leaves both round corners level, so that the
    /// rim goes on without a kink.
    #[test]
    fn the_wave_begins_and_ends_level_at_the_round_corners() {
        const { assert!(theme::WAVE_HEIGHT >= 24.0 && theme::WAVE_HEIGHT <= 28.0) };
        for (scale, dpi_scale) in [
            (0.7, 1.0),
            (0.88, 1.0),
            (0.88, 1.25),
            (1.0, 1.5),
            (1.4, 2.0),
        ] {
            for ripple in [loud(0.4), music(7.7), music(88.0)] {
                let pills = [DOCK, ISLAND];
                let scene = Scene {
                    scale,
                    dpi_scale,
                    ..scene(&pills)
                };
                let bodies = bodies(&ripple, &scene).unwrap();
                assert_eq!(bodies.len(), 2);
                for (body, pill) in bodies.iter().zip(pills) {
                    let place = pill.to_px(dpi_scale);
                    assert_eq!(body.pill.x, place.left as f32);
                    assert_eq!(body.pill.right(), place.right as f32);
                    assert_eq!(body.radius, 20.0 * scale * dpi_scale);
                    let nodes = body.edge.as_ref().unwrap().nodes();
                    let (first, last) = (nodes[0], nodes[nodes.len() - 1]);
                    for end in [first, last] {
                        assert_eq!((end.y, end.slope), (body.pill.y, 0.0), "level");
                        assert_eq!(end.x.fract(), 0.0, "on a whole pixel");
                    }
                    let corner = first.x - body.pill.x - body.radius;
                    assert!((0.0..1.0).contains(&corner), "{corner}");
                    let corner = body.pill.right() - body.radius - last.x;
                    assert!((0.0..1.0).contains(&corner), "{corner}");
                    // The rim still seems to be straight next to the corners.
                    for x in [first.x + 4.0 * dpi_scale, last.x - 4.0 * dpi_scale] {
                        let near = body.pill.y - y_at(body.edge.as_ref().unwrap(), x);
                        assert!((-0.1..0.35 * dpi_scale).contains(&near), "{near}");
                    }
                }
            }
        }
    }

    #[test]
    fn loud_music_lifts_the_edge_and_never_too_high() {
        for (scale, time) in [(0.7, 0.0), (0.88, 0.23), (1.0, 1.0), (1.4, 2.9)] {
            for (ripple, least) in [(loud(time), 0.75), (music(time), 0.25)] {
                let pills = [DOCK, ISLAND];
                let scene = Scene {
                    scale,
                    ..scene(&pills)
                };
                let limit = theme::WAVE_HEIGHT * scale;
                assert!(limit < rise(scale));
                for body in bodies(&ripple, &scene).unwrap() {
                    let edge = body.edge.unwrap();
                    let height = |node: &Node| body.pill.y - node.y;
                    let heights = edge.nodes().iter().map(height);
                    assert!(heights.clone().all(|h| (-0.001..=limit).contains(&h)));
                    assert!(heights.fold(0.0, f32::max) > least * limit, "{ripple:?}");
                }
            }
        }
    }

    /// Two pills show what one would show in their place. Only at their ends, the wave
    /// falls to the edge.
    #[test]
    fn all_pills_are_parts_of_one_wave() {
        for time in [0.0, 1.7, 333.3] {
            let one = &edges(&music(time), &[WHOLE])[0];
            let two = edges(&music(time), &[DOCK, ISLAND]);
            for (pill, part) in [DOCK, ISLAND].iter().zip(&two) {
                let inside = theme::DOCK_CORNER_RADIUS + SHORE;
                let from = pill.x + inside;
                let count = ((pill.right() - inside - from) / 5.0) as usize;
                assert!(count > 10);
                for x in (0..count).map(|index| from + 5.0 * index as f32) {
                    let (part, whole) = (y_at(part, x), y_at(one, x));
                    assert!((part - whole).abs() < 0.35, "{part} for {whole} at {x}");
                }
            }
        }
        // Any number of them.
        let many = [0.0, 200.0, 400.0, 600.0].map(|x| RectF {
            x,
            w: 190.0,
            ..DOCK
        });
        assert_eq!(edges(&music(0.0), &many).len(), 4);
    }

    /// Each pill has a shape of its own. The gap between two of them stays open.
    #[test]
    fn nothing_is_between_two_pills() {
        for dpi_scale in [1.0, 1.25, 1.5] {
            let pills = [DOCK, ISLAND];
            let scene = Scene {
                dpi_scale,
                ..scene(&pills)
            };
            let bodies = bodies(&loud(0.4), &scene).unwrap();
            let [dock, island] = [&bodies[0], &bodies[1]];
            assert!(dock.pill.right() + 9.0 * dpi_scale < island.pill.x);
            for body in [dock, island] {
                let nodes = body.edge.as_ref().unwrap().nodes();
                let is_above = |node: &Node| {
                    let (from, to) = (body.pill.x + body.radius, body.pill.right() - body.radius);
                    (from..=to).contains(&node.x)
                };
                assert!(nodes.iter().all(is_above), "also not above the corners");
            }
        }
    }

    /// Bars would jump from one place to the next.
    #[test]
    fn the_wave_is_smooth_and_flows() {
        let spike = ripple(|band| if band == 3 { 1.0 } else { 0.0 }, 0.0);
        for ripple in [music(0.0), music(7.7), spike] {
            let now = &edges(&ripple, &[WHOLE])[0];
            assert!(now.nodes().iter().all(|node| node.slope.abs() < 1.6));
            for step in 0..7000 {
                let x = 120.0 + step as f32 / 10.0;
                let moved = (y_at(now, x + 0.1) - y_at(now, x)).abs();
                assert!(moved < 0.17, "a jump of {moved} at {x}");
            }
            let time = ripple.time + 1.0 / 30.0;
            let next = &edges(&Ripple { time, ..ripple }, &[WHOLE])[0];
            let pairs = now.nodes().iter().zip(next.nodes());
            let most = pairs.map(|(a, b)| (a.y - b.y).abs()).fold(0.0, f32::max);
            assert!((0.02..1.5).contains(&most), "{most}");
        }
        // A few apps only: the tones are close together, and still no spikes.
        let short = RectF { w: 260.0, ..WHOLE };
        let edge = &edges(&music(0.0), &[short])[0];
        assert!(edge.nodes().iter().all(|node| node.slope.abs() < 1.6));
    }

    /// What moves without any music only pretends to follow it.
    #[test]
    fn the_height_comes_from_the_music_alone() {
        let height = |level: f32, time: f32| {
            let Some(bodies) = bodies(&ripple(|_| level, time), &scene(&[WHOLE])) else {
                return 0.0;
            };
            let nodes = bodies[0].edge.as_ref().unwrap().nodes();
            nodes.iter().map(|node| WHOLE.y - node.y).sum::<f32>() / nodes.len() as f32
        };
        let full = height(1.0, 0.0);
        for time in [0.0, 0.9, 4.2, 61.0] {
            assert!((height(1.0, time) / full - 1.0).abs() < 0.08, "at {time}");
            assert!((height(0.2, time) / height(0.4, time) - 0.5).abs() < 0.01);
            assert!(height(0.4, time) < 0.7 * height(1.0, time));
            assert_eq!(height(0.0, time), 0.0);
        }
    }

    #[test]
    fn low_tones_move_the_middle_and_high_ones_the_ends() {
        let place = |band: usize| {
            let only = ripple(|index| if index == band { 1.0 } else { 0.0 }, 0.0);
            (highest(&edges(&only, &[WHOLE])[0]).x - WHOLE.center_x()).abs()
        };
        assert!(place(0) < 30.0, "{}", place(0));
        assert!((150.0..250.0).contains(&place(10)), "{}", place(10));
        assert!(place(16) > 260.0, "{}", place(16));
    }

    /// A popover is only ten DIPs above the dock.
    #[test]
    fn the_wave_makes_room_for_what_opens_above_the_dock() {
        let height = |room: f32| {
            let pills = [WHOLE];
            let scene = Scene {
                room,
                ..scene(&pills)
            };
            let bodies = bodies(&loud(0.0), &scene).unwrap();
            WHOLE.y - highest(bodies[0].edge.as_ref().unwrap()).y
        };
        assert!(height(1.0) > 24.0, "{}", height(1.0));
        assert!((height(LOW) / height(1.0) - LOW).abs() < 0.01);
        assert!(height(LOW) < theme::POPOVER_GAP - 2.0, "{}", height(LOW));
    }

    #[test]
    fn the_volume_of_the_pc_lifts_the_wave() {
        let at = |level: f32| {
            let muted = false;
            lift(Some(Volume { level, muted }))
        };
        for (level, wanted) in [(0.0, 0.25), (0.2, 0.4), (0.5, 0.625), (1.0, 1.0)] {
            assert!((at(level) - wanted).abs() < 1e-6, "{level}: {}", at(level));
        }
        // Windows has not answered yet, or something is wrong with its answer.
        assert_eq!(lift(None), 1.0);
        assert_eq!((at(-3.0), at(7.0)), (0.25, 1.0));
    }

    /// The two lines of the rim keep their distance on every slope, or the rim would be
    /// thinner there.
    #[test]
    fn a_line_below_the_edge_keeps_its_distance() {
        let edge = &edges(&loud(0.7), &[WHOLE])[0];
        for distance in [0.5, 1.0, 1.5, 3.0] {
            let line = edge.below(distance);
            assert_eq!(line.nodes().len(), edge.nodes().len());
            let steps = |curve: &Curve| -> Vec<(f32, f32)> {
                let place = |step| 121.0 + step as f32 / 4.0;
                let point = |step| (place(step), y_at(curve, place(step)));
                (0..2870).map(point).collect()
            };
            let above = steps(edge);
            for (x, y) in steps(&line) {
                let away = |(a, b): &(f32, f32)| (x - a).hypot(y - b);
                let nearest = above.iter().map(away).fold(f32::MAX, f32::min);
                let off = (nearest - distance).abs();
                assert!(off < 0.05 + 0.08 * distance, "{nearest} at {x}");
            }
            for (end, at) in [(0, 120.0), (edge.nodes().len() - 1, 840.0)] {
                let Node { x, y, slope } = line.nodes()[end];
                assert_eq!((x, y, slope), (at, WHOLE.y + distance, 0.0));
            }
        }
    }
}
