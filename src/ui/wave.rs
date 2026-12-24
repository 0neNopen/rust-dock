//! The wave that music makes on the dock: like water that stands in the glass, along
//! its bottom edge.
//!
//! It is painted here and not by Direct2D, which would need twice the time for it. That
//! counts for something that moves 30 times in a second.

use std::f32::consts::TAU;

use crate::core::geometry::RectF;
use crate::core::spectrum::{Bands, Ripple, BANDS};
use crate::platform::icons::IconImage;
use crate::ui::theme::{self, ColorRgba};

/// The place on the dock, and the height above the bottom edge, from left to right.
type Points = Vec<(f32, f32)>;

/// Two surfaces, one behind the other. They flow in different ways, and that makes it
/// look like water.
#[derive(Debug, Clone, PartialEq)]
struct Water {
    front: Points,
    back: Points,
    /// How much of it can be seen, from 0 to 1.
    strength: f32,
}

/// Between two points, in DIPs at the scale 1. The line between them is a curve.
const STEP: f32 = 8.0;
/// How far the wave needs to rise from the edge at its ends.
const SHORE: f32 = 44.0;
/// Each tone moves its neighbors as well, or it would be a spike. In parts.
const SPREAD: f32 = 1.5;
/// How much already a little music moves. The surface never gets higher than allowed.
const EAGER: f32 = 2.2;

/// How a surface flows: the part of its height that stays, and two waves on it. Each has
/// a height, a length, and a distance for every second. They move against each other.
struct Flow {
    calm: f32,
    waves: [(f32, f32, f32); 2],
}

const FRONT: Flow = Flow {
    calm: 0.62,
    waves: [(0.26, 140.0, 54.0), (0.12, 64.0, -34.0)],
};
const BACK: Flow = Flow {
    calm: 0.56,
    waves: [(0.26, 186.0, -40.0), (0.12, 84.0, 46.0)],
};

impl Flow {
    /// The share of the height at a place, from 0 to 1.
    fn at(&self, x: f32, time: f32) -> f32 {
        let waves = self.waves.iter().map(|(height, length, speed)| {
            // Kept small, because the time goes on for hours.
            let turns = (time * speed / length).fract() - x / length;
            height * (TAU * turns).sin()
        });
        self.calm + waves.sum::<f32>()
    }
}

/// `None` while the water is still, or if there is no room for it.
fn water(ripple: &Ripple, pill: &RectF, s: f32) -> Option<Water> {
    let corner = theme::DOCK_CORNER_RADIUS * s;
    let (left, width) = (pill.x + corner, pill.w - 2.0 * corner);
    if ripple.is_still() || width < 2.0 * SHORE * s {
        return None;
    }
    let count = (width / (STEP * s)).ceil() as usize;
    let place = |index: usize| {
        let share = index as f32 / count as f32;
        let x = left + width * share;
        // The low tones are in the middle, and the high ones at both ends.
        let part = (2.0 * share - 1.0).abs() * (BANDS - 1) as f32;
        let height = 1.0 - (-EAGER * strength_at(&ripple.bands, part)).exp();
        let to_end = (x - left).min(left + width - x).max(0.0);
        (
            x,
            height * smooth(to_end / (SHORE * s)) * theme::WAVE_HEIGHT * s,
        )
    };
    let places: Points = (0..=count).map(place).collect();
    let surface = |flow: &Flow| -> Points {
        let points = places.iter();
        let raised = |(x, height): &(f32, f32)| (*x, height * flow.at((x - left) / s, ripple.time));
        points.map(raised).collect()
    };
    let highest = places.iter().map(|(_, height)| *height).fold(0.0, f32::max);
    // Water that is almost still lies on the edge of the glass, which has light already.
    Some(Water {
        front: surface(&FRONT),
        back: surface(&BACK),
        strength: smooth(highest / (0.3 * theme::WAVE_HEIGHT * s)),
    })
}

/// From 0 to 1, without an edge at either end.
fn smooth(share: f32) -> f32 {
    let share = share.clamp(0.0, 1.0);
    share * share * (3.0 - 2.0 * share)
}

/// How strong the music is between two parts.
fn strength_at(bands: &Bands, part: f32) -> f32 {
    let mut sum = (0.0, 0.0);
    for (index, band) in bands.iter().enumerate() {
        let far = (index as f32 - part) / SPREAD;
        let share = (-0.5 * far * far).exp();
        sum = (sum.0 + share * band, sum.1 + share);
    }
    sum.0 / sum.1
}

/// A pixel of the picture: its light, which is multiplied with its opacity already, and
/// its opacity.
#[derive(Clone, Copy, Default)]
struct Pixel {
    light: f32,
    alpha: f32,
}

impl Pixel {
    /// Puts a neutral color on top.
    fn add(&mut self, color: ColorRgba, share: f32) {
        let alpha = color.a * share;
        self.light = color.r * alpha + self.light * (1.0 - alpha);
        self.alpha = alpha + self.alpha * (1.0 - alpha);
    }

    fn bgra(self) -> [u8; 4] {
        let byte = |value: f32| (value * 255.0).round() as u8;
        let light = byte(self.light);
        [light, light, light, byte(self.alpha)]
    }
}

/// A gradient from 0 to 1. Its three stops differ in nothing but their opacity.
fn blend(stops: &[ColorRgba; 3], share: f32) -> ColorRgba {
    let place = 2.0 * share.clamp(0.0, 1.0);
    let (from, to) = (stops[place as usize], stops[(place as usize + 1).min(2)]);
    let share = place.fract();
    from.with_alpha(from.a + (to.a - from.a) * share)
}

/// The height at any place, on a curve through all points. Beyond them, there is none.
fn height_at(points: &[(f32, f32)], x: f32) -> f32 {
    let last = points.len() - 1;
    let step = (points[last].0 - points[0].0) / last as f32;
    let place = (x - points[0].0) / step;
    if place < 0.0 || place > last as f32 {
        return 0.0;
    }
    let from = (place as usize).min(last - 1);
    let height = |index: usize| points[index.min(last)].1;
    // A curve by Catmull and Rom, from `a` to `b`.
    let (before, a) = (height(from.saturating_sub(1)), height(from));
    let (b, after) = (height(from + 1), height(from + 2));
    let t = place - from as f32;
    let slope = b - before;
    let bend = 2.0 * before - 5.0 * a + 4.0 * b - after;
    let twist = after - before + 3.0 * (a - b);
    (a + 0.5 * t * (slope + t * (bend + t * twist))).max(0.0)
}

/// The lower end of a pane that is `width` pixels wide, with everything that the wave
/// adds to it. `None` while the water is still.
pub fn paint(ripple: &Ripple, width: u32, scale: f32, dpi_scale: f32) -> Option<IconImage> {
    /// The lines and the rim need some room beside the highest wave, in DIPs.
    const ROOM: f32 = 6.0;
    /// What is farther away has less light.
    const FAR: f32 = 0.5;
    let s = scale * dpi_scale;
    let pane = RectF::new(0.0, 0.0, width as f32, theme::DOCK_PILL_HEIGHT * s);
    let water = water(ripple, &pane, s)?;
    let height = (theme::WAVE_HEIGHT * s + ROOM * dpi_scale).ceil() as u32;
    // The water ends at the rim. Its surface stays above that, together with the shade
    // below it.
    let line = dpi_scale.round().max(1.0);
    let (bottom, lowest) = (height as f32 - 2.0 * line, height as f32 - 3.0 * line);
    let deep = theme::WAVE_HEIGHT * s;

    let mut pixels = vec![Pixel::default(); (width * height) as usize];
    for column in 0..width {
        let x = column as f32 + 0.5;
        // The light is strongest in the middle, and gone where the wave ends.
        let across = x / width as f32;
        let light = blend(&theme::WAVE_CREST, across);
        let shade = blend(&theme::WAVE_SHADE, across);
        for (points, share) in [(&water.back, FAR), (&water.front, 1.0)] {
            let share = share * water.strength;
            let raised = height_at(points, x);
            if raised == 0.0 {
                continue;
            }
            // A steep line is as thick as a flat one.
            let slope = height_at(points, x + 0.5) - height_at(points, x - 0.5);
            let thick = line * (1.0 + slope * slope).sqrt();
            let surface = lowest - raised;
            // How much of a row lies between two heights.
            let within = |row: u32, from: f32, to: f32| {
                let top = row as f32;
                (to.min(top + 1.0) - from.max(top)).clamp(0.0, 1.0)
            };
            let first = (surface - thick).floor().max(0.0) as u32;
            for row in first..height {
                let pixel = &mut pixels[(row * width + column) as usize];
                let depth = 1.0 - (height as f32 - row as f32 - 0.5) / deep;
                let body = blend(&theme::WAVE_BODY, depth);
                pixel.add(body, share * within(row, surface, bottom));
                for (color, middle) in [(shade, surface + line), (light, surface)] {
                    let half = thick / 2.0;
                    pixel.add(color, share * within(row, middle - half, middle + half));
                }
            }
        }
    }
    Some(IconImage {
        width,
        height,
        bgra: pixels.into_iter().flat_map(Pixel::bgra).collect(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const PILL: RectF = RectF {
        x: 100.0,
        y: 40.0,
        w: 620.0,
        h: 62.0,
    };

    fn ripple(level: impl Fn(usize) -> f32, time: f32) -> Ripple {
        Ripple {
            bands: std::array::from_fn(level),
            time,
        }
    }

    /// Loud music has strong low tones, and weaker ones above.
    fn music(time: f32) -> Ripple {
        ripple(|band| 1.0 - 0.7 * band as f32 / BANDS as f32, time)
    }

    fn highest(points: &[(f32, f32)]) -> (f32, f32) {
        let mut points = points.to_vec();
        points.sort_by(|a, b| a.1.total_cmp(&b.1));
        *points.last().unwrap()
    }

    #[test]
    fn still_water_is_not_drawn() {
        assert_eq!(water(&ripple(|_| 0.0, 3.0), &PILL, 1.0), None);
        let narrow = RectF { w: 80.0, ..PILL };
        assert_eq!(water(&music(0.0), &narrow, 1.0), None);
        assert!(water(&music(0.0), &PILL, 1.0).is_some());
    }

    #[test]
    fn the_wave_stays_low_and_between_the_round_corners() {
        for s in [0.7, 0.88, 1.0, 1.4] {
            for step in 0..90 {
                let loud = ripple(|_| 1.0, step as f32 / 30.0);
                let shapes = [loud, music(step as f32 / 30.0)];
                let shapes = shapes.map(|ripple| water(&ripple, &PILL, s).unwrap());
                for points in shapes.into_iter().flat_map(|w| [w.front, w.back]) {
                    let corner = theme::DOCK_CORNER_RADIUS * s;
                    let (first, last) = (points[0], *points.last().unwrap());
                    assert_eq!((first.1, last.1), (0.0, 0.0), "it ends on the edge");
                    assert!((first.0 - PILL.x - corner).abs() < 0.01);
                    assert!((last.0 - PILL.right() + corner).abs() < 0.01);
                    assert!(points.windows(2).all(|pair| pair[1].0 > pair[0].0));
                    let limit = theme::WAVE_HEIGHT * s;
                    assert!(points.iter().all(|(_, h)| (0.0..=limit).contains(h)));
                }
            }
        }
        const { assert!(theme::WAVE_HEIGHT <= 16.0, "a rim, and no equalizer") };
    }

    /// Bars would jump from one place to the next.
    #[test]
    fn the_wave_is_smooth_and_flows() {
        let spike = ripple(|band| if band == 3 { 1.0 } else { 0.0 }, 0.0);
        for ripple in [music(0.0), music(7.7), spike] {
            let now = water(&ripple, &PILL, 1.0).unwrap().front;
            for pair in now.windows(2) {
                let slope = (pair[1].1 - pair[0].1) / (pair[1].0 - pair[0].0);
                assert!(slope.abs() < 0.8, "{slope} at {pair:?}");
            }
            let time = ripple.time + 1.0 / 30.0;
            let next = water(&Ripple { time, ..ripple }, &PILL, 1.0).unwrap().front;
            let moved = now.iter().zip(&next).map(|(a, b)| (a.1 - b.1).abs());
            let most = moved.fold(0.0, f32::max);
            assert!((0.02..1.5).contains(&most), "{most}");
        }
    }

    #[test]
    fn low_tones_move_the_middle_and_high_ones_the_ends() {
        let place = |band: usize| {
            let only = ripple(|index| if index == band { 1.0 } else { 0.0 }, 0.0);
            let points = water(&only, &PILL, 1.0).unwrap().front;
            (highest(&points).0 - PILL.center_x()).abs()
        };
        assert!(place(0) < 40.0, "{}", place(0));
        assert!(place(16) > 150.0, "{}", place(16));
    }

    #[test]
    fn the_curve_goes_through_all_points_and_not_beyond_the_ends() {
        let points = [
            (10.0, 0.0),
            (18.0, 4.0),
            (26.0, 9.0),
            (34.0, 3.0),
            (42.0, 0.0),
        ];
        for (x, height) in points {
            assert!((height_at(&points, x) - height).abs() < 1e-4, "at {x}");
        }
        assert_eq!(
            (height_at(&points, 9.0), height_at(&points, 43.0)),
            (0.0, 0.0)
        );
        for step in 0..320 {
            let x = 10.0 + step as f32 / 10.0;
            let (here, next) = (height_at(&points, x), height_at(&points, x + 0.1));
            assert!((0.0..=9.6).contains(&here), "{here} at {x}");
            assert!((next - here).abs() < 0.12, "a jump at {x}");
        }
    }

    /// The wave is light in the glass and no colorful equalizer. Whatever stands on the
    /// dock stays readable.
    #[test]
    fn the_picture_is_neutral_light_at_the_bottom_of_the_glass() {
        for dpi_scale in [1.0, 1.25, 1.5] {
            let width = (600.0 * dpi_scale) as u32;
            let paint =
                |level: f32, time: f32| paint(&ripple(|_| level, time), width, 0.88, dpi_scale);
            assert!(paint(0.0, 1.0).is_none());
            let picture = paint(1.0, 1.0).unwrap();
            assert_eq!(picture.width, width);
            assert_eq!(picture.bgra.len() as u32, 4 * width * picture.height);
            assert!((picture.height as f32) < 24.0 * dpi_scale, "a low strip");
            let at = |x: u32, y: u32| {
                let index = 4 * (y * width + x) as usize;
                <[u8; 4]>::try_from(&picture.bgra[index..index + 4]).unwrap()
            };
            for y in 0..picture.height {
                for x in 0..width {
                    let [b, g, r, a] = at(x, y);
                    assert!(b == g && g == r, "no color at {x},{y}");
                    assert!(r <= a && a < 230, "glass, and not paint");
                }
                assert_eq!((at(0, y), at(width - 1, y)), ([0; 4], [0; 4]));
            }
            let line = dpi_scale.round() as u32;
            for x in 0..width {
                assert_eq!(at(x, 0), [0; 4], "nothing is cut off");
                for y in picture.height - line..picture.height {
                    assert_eq!(at(x, y), [0; 4], "the rim stays as it is");
                }
            }
            // There is light, and a shade that a white window needs.
            let middle = (0..picture.height).map(|y| at(width / 2, y));
            let (mut light, mut shade) = (0, 0);
            for [.., r, a] in middle {
                light = light.max(r);
                shade = shade.max(a - r);
            }
            assert!(light > 140 && shade > 25, "{light} and {shade}");
            // The next frame differs a little everywhere, and nowhere a lot.
            let next = paint(1.0, 1.0 + 1.0 / 30.0).unwrap();
            let changed = picture.bgra.iter().zip(&next.bgra);
            let changed = changed.filter(|(a, b)| a != b).count();
            assert!(changed > 1000, "{changed}");
        }
    }

    #[test]
    fn quiet_music_fades_before_it_ends() {
        let strength = |level: f32| {
            let ripple = ripple(|_| level, 1.0);
            water(&ripple, &PILL, 1.0).map_or(0.0, |water| water.strength)
        };
        assert_eq!(
            (strength(0.0), strength(1.0), strength(0.5)),
            (0.0, 1.0, 1.0)
        );
        assert!(strength(0.02) < strength(0.1) && strength(0.1) < 1.0);
    }
}
