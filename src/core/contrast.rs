//! Which ink can be read on glass, depending on how bright the glass is.
//!
//! Clear glass shows what is behind it. Light text is lost above a white window, and
//! dark text above a black one, so the ink follows the light. It does that with some
//! patience: something in between keeps the ink that is there.

use crate::core::animation::Spring1D;
use crate::core::geometry::RectPx;

/// The ink turns dark above the first luminance, and light again below the second one.
const TURNS_DARK: f32 = 0.60;
const TURNS_LIGHT: f32 = 0.46;
/// How fast one ink fades into the other. It takes about a fifth of a second.
const FADE_OMEGA: f32 = 28.0;

/// How much each channel of a color adds to its luminance.
pub const WEIGHTS: [f32; 3] = [0.2126, 0.7152, 0.0722];

/// How much light a channel gives, both from 0 to 1. This and `WEIGHTS` are the relative
/// luminance of the WCAG.
pub fn linear(channel: f32) -> f32 {
    if channel <= 0.04045 {
        channel / 12.92
    } else {
        ((channel + 0.055) / 1.055).powf(2.4)
    }
}

/// A color that covers something, such as the tint of glass.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Film {
    pub rgb: [f32; 3],
    /// Without any, the film is not there.
    pub alpha: f32,
}

/// Measures the luminance of pixels, as they look below a film.
pub struct Meter([[f32; 256]; 3]);

impl Meter {
    pub fn below(film: &Film) -> Self {
        let table = |channel: usize| {
            let mut values = [0.0; 256];
            for (value, light) in values.iter_mut().enumerate() {
                let seen = value as f32 / 255.0;
                let seen = seen + (film.rgb[channel] - seen) * film.alpha;
                *light = linear(seen) * WEIGHTS[channel];
            }
            values
        };
        Self([0, 1, 2].map(table))
    }

    /// Of a red, green and blue value, from 0 to 1.
    pub fn luminance(&self, pixel: [u8; 3]) -> f32 {
        let lights = self.0.iter().zip(pixel);
        lights.map(|(table, value)| table[value as usize]).sum()
    }

    /// The average of many pixels. `None` without any.
    pub fn average(&self, pixels: impl Iterator<Item = [u8; 3]>) -> Option<f32> {
        let add = |(sum, count): (f64, u32), pixel| {
            let light = f64::from(self.luminance(pixel));
            (sum + light, count + 1)
        };
        let (sum, count) = pixels.fold((0.0, 0), add);
        (count > 0).then(|| (sum / f64::from(count)) as f32)
    }
}

/// The parts of the screen beside a pane and above it, without everything that covers
/// them. What is there goes on behind the pane. Music may lift the glass of the pane by up
/// to `rise` pixels, and that is not to be measured either.
///
/// A pane cannot be looked at itself. A copy of the screen often shows blurred glass as it
/// was before the last window came to the front.
pub fn surroundings(
    pane: &RectPx,
    rise: i32,
    screen: &RectPx,
    scale: f32,
    covers: &[RectPx],
) -> Vec<RectPx> {
    /// Beyond the shadow of the pane, and above the largest icon of the dock.
    const GAP: f32 = 20.0;
    /// Together, both sides of the dock are about as large as the strip above it.
    const SIDE: f32 = 60.0;
    const ABOVE: f32 = 12.0;
    let [gap, side, above] = [GAP, SIDE, ABOVE].map(|dips| (dips * scale).round() as i32);
    let RectPx {
        left,
        top,
        right,
        bottom,
    } = *pane;
    let lowest = top - gap.max(rise + 1);
    let mut parts = vec![
        RectPx::new(left - gap - side, top, left - gap, bottom),
        RectPx::new(right + gap, top, right + gap + side, bottom),
        RectPx::new(left, lowest - above, right, lowest),
    ];
    for part in &mut parts {
        *part = part.intersection(screen);
    }
    // The shadow of a window darkens what is around it as well.
    for cover in covers.iter().map(|cover| cover.grown(gap)) {
        let beside = |part: RectPx| {
            if !part.intersects(&cover) {
                return vec![part];
            }
            let (from, to) = (cover.left, cover.right);
            vec![
                RectPx {
                    right: from,
                    ..part
                },
                RectPx { left: to, ..part },
            ]
        };
        let is_there = |part: &RectPx| !part.is_empty();
        parts.retain(is_there);
        parts = parts
            .into_iter()
            .flat_map(beside)
            .filter(is_there)
            .collect();
    }
    parts.retain(|part| !part.is_empty());
    parts
}

/// The ink on the glass of one window. It fades from light to dark and back.
#[derive(Debug, Clone, Copy)]
pub struct AutoInk {
    /// 0 for the light ink, 1 for the dark one.
    share: Spring1D,
}

impl Default for AutoInk {
    fn default() -> Self {
        Self {
            share: Spring1D::new(0.0, FADE_OMEGA, 0.01),
        }
    }
}

impl AutoInk {
    /// Whether the ink is dark, or about to be.
    pub fn is_dark(&self) -> bool {
        self.share.target() == 1.0
    }

    /// How much of the dark ink there is right now, from 0 to 1.
    pub fn share(&self) -> f32 {
        self.share.value().clamp(0.0, 1.0)
    }

    /// Begins with one of the inks.
    pub fn start(&mut self, is_dark: bool) {
        self.share.snap_to(if is_dark { 1.0 } else { 0.0 });
    }

    /// Takes how bright the glass is now. The ink does not fade where nobody sees it
    /// (`at_once`). Returns whether it changes.
    pub fn see(&mut self, luminance: f32, at_once: bool) -> bool {
        let was_dark = self.is_dark();
        let is_dark = if was_dark {
            luminance >= TURNS_LIGHT
        } else {
            luminance > TURNS_DARK
        };
        if at_once {
            self.start(is_dark);
        } else {
            self.share.set_target(if is_dark { 1.0 } else { 0.0 });
        }
        is_dark != was_dark
    }

    pub fn needs_animation_tick(&self) -> bool {
        !self.share.is_settled()
    }

    pub fn tick(&mut self, dt: f32) {
        self.share.tick(dt);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WHITE: [u8; 3] = [255; 3];
    const BLACK: [u8; 3] = [0; 3];

    fn plain() -> Meter {
        Meter::below(&Film::default())
    }

    #[test]
    fn luminance_is_measured_like_the_wcag_does() {
        let meter = plain();
        for (pixel, expected) in [
            (WHITE, 1.0),
            (BLACK, 0.0),
            ([255, 0, 0], 0.2126),
            ([0, 255, 0], 0.7152),
            ([0, 0, 255], 0.0722),
            // Middle gray is much darker than half of the light.
            ([128; 3], 0.2159),
            ([188; 3], 0.5029),
        ] {
            let luminance = meter.luminance(pixel);
            assert!((luminance - expected).abs() < 1e-3, "{pixel:?} {luminance}");
        }
    }

    #[test]
    fn the_average_is_the_average_of_the_light() {
        let meter = plain();
        // Not that of the numbers: half white and half black give half of the light.
        let half = [WHITE, BLACK].into_iter().cycle().take(1000);
        assert!((meter.average(half).unwrap() - 0.5).abs() < 1e-4);
        // Black text on a page covers about a tenth of it.
        let page = (0..1000).map(|i| if i % 10 == 0 { BLACK } else { WHITE });
        assert!((meter.average(page).unwrap() - 0.9).abs() < 1e-3);
        assert_eq!(meter.average(std::iter::empty()), None);
    }

    #[test]
    fn a_film_changes_what_is_seen_through_it() {
        let smoke = |alpha| {
            let rgb = [
                0x12 as f32 / 255.0,
                0x12 as f32 / 255.0,
                0x18 as f32 / 255.0,
            ];
            Meter::below(&Film { rgb, alpha })
        };
        // The clear glass of the default hardly matters, but dense smoke does.
        assert!(smoke(0.06).luminance(WHITE) > 0.85);
        assert!(smoke(0.5).luminance(WHITE) < TURNS_LIGHT);
        let opaque = Film {
            rgb: [1.0; 3],
            alpha: 1.0,
        };
        assert_eq!(Meter::below(&opaque).luminance(BLACK), 1.0);
    }

    const SCREEN: RectPx = RectPx::new(0, 0, 1920, 1200);
    const DOCK: RectPx = RectPx::new(634, 1087, 1286, 1142);

    #[test]
    fn the_surroundings_of_a_pane_are_beside_it_and_above_it() {
        let parts = surroundings(&DOCK, 0, &SCREEN, 1.0, &[]);
        let expected = [
            RectPx::new(554, 1087, 614, 1142),
            RectPx::new(1306, 1087, 1366, 1142),
            RectPx::new(634, 1055, 1286, 1067),
        ];
        assert_eq!(parts, expected);
        // Both directions matter: a window may be narrower than the dock, and another one
        // may end above it.
        let area = |part: &RectPx| part.width() * part.height();
        let (sides, above) = (area(&parts[0]) + area(&parts[1]), area(&parts[2]));
        assert!((0.7..1.3).contains(&(sides as f32 / above as f32)));
        for scale in [1.25, 1.5] {
            let parts = surroundings(&DOCK, 0, &SCREEN, scale, &[]);
            assert!(parts.iter().all(|part| !part.intersects(&DOCK.grown(24))));
        }
        // The wave stands on the dock, and would be brighter than what is behind it.
        for (rise, bottom) in [(12, 1067), (19, 1067), (27, 1059), (44, 1042)] {
            let parts = surroundings(&DOCK, rise, &SCREEN, 1.0, &[]);
            assert_eq!(parts[2], RectPx::new(634, bottom - 12, 1286, bottom));
            assert_eq!(parts[..2], expected[..2]);
        }
    }

    #[test]
    fn the_surroundings_end_at_the_edge_of_the_screen() {
        let wide = RectPx {
            left: 30,
            right: 1890,
            ..DOCK
        };
        let parts = surroundings(&wide, 0, &SCREEN, 1.0, &[]);
        assert_eq!(parts[0], RectPx::new(0, 1087, 10, 1142));
        let full = RectPx {
            left: 0,
            right: 1920,
            ..DOCK
        };
        let parts = surroundings(&full, 0, &SCREEN, 1.0, &[]);
        assert_eq!(parts, [RectPx::new(0, 1055, 1920, 1067)]);
    }

    #[test]
    fn the_surroundings_have_nothing_of_our_other_windows() {
        let popover = RectPx::new(786, 769, 1134, 1077);
        let tooltip = RectPx::new(1200, 1050, 1300, 1075);
        let parts = surroundings(&DOCK, 0, &SCREEN, 1.0, &[popover, tooltip]);
        assert_eq!(parts.len(), 4, "{parts:?}");
        for part in &parts {
            assert!(!part.intersects(&popover.grown(19)), "{part:?}");
            assert!(!part.intersects(&tooltip.grown(19)), "{part:?}");
            assert!(SCREEN.covers(part) && !part.is_empty());
        }
        assert!(parts.contains(&RectPx::new(634, 1055, 766, 1067)));
        // The settings may cover everything above the dock.
        let settings = RectPx::new(500, 400, 1400, 1060);
        let parts = surroundings(&DOCK, 0, &SCREEN, 1.0, &[settings]);
        assert!(parts.is_empty() || parts.iter().all(|part| part.top >= 1080));
        let all = surroundings(&DOCK, 0, &SCREEN, 1.0, &[SCREEN]);
        assert!(all.is_empty());
    }

    fn settled(ink: &mut AutoInk) -> f32 {
        for _ in 0..240 {
            ink.tick(1.0 / 60.0);
        }
        assert!(!ink.needs_animation_tick(), "never settled");
        ink.share()
    }

    #[test]
    fn the_ink_is_dark_on_bright_glass_and_light_on_dark_glass() {
        let mut ink = AutoInk::default();
        assert!(!ink.is_dark(), "nothing was seen yet");
        assert!(ink.see(0.95, false));
        assert!(ink.is_dark() && ink.share() == 0.0, "it fades");
        assert_eq!(settled(&mut ink), 1.0);
        assert!(!ink.see(0.95, false), "that is not new");
        assert!(ink.see(0.02, false));
        assert_eq!(settled(&mut ink), 0.0);
    }

    #[test]
    fn the_ink_does_not_flicker_on_something_in_between() {
        let mut ink = AutoInk::default();
        // A gray window, a photo, a scrolled page: always near the middle.
        for luminance in [0.47, 0.59, 0.50, 0.60, 0.46] {
            assert!(!ink.see(luminance, false), "{luminance}");
            assert!(!ink.is_dark());
        }
        assert!(ink.see(0.61, false));
        for luminance in [0.59, 0.47, 0.60, 0.46, 0.9] {
            assert!(!ink.see(luminance, false), "{luminance}");
            assert!(ink.is_dark());
        }
        assert!(ink.see(0.45, false));
        assert!(!ink.is_dark());
    }

    #[test]
    fn the_ink_fades_quickly_and_without_overshoot() {
        let mut ink = AutoInk::default();
        ink.see(1.0, false);
        let mut shares = vec![0.0];
        while ink.needs_animation_tick() {
            ink.tick(1.0 / 60.0);
            shares.push(ink.share());
        }
        assert!(shares.windows(2).all(|pair| pair[0] < pair[1]));
        // At the display's rate, that is between an eighth and a third of a second.
        assert!((8..20).contains(&shares.len()), "{} frames", shares.len());
    }

    #[test]
    fn nobody_sees_the_ink_change_on_a_hidden_dock() {
        let mut ink = AutoInk::default();
        assert!(ink.see(1.0, true));
        assert_eq!(ink.share(), 1.0);
        assert!(!ink.needs_animation_tick());
        // Also in the middle of a fade.
        ink.see(0.0, false);
        ink.tick(1.0 / 60.0);
        assert!(!ink.see(0.0, true), "the target is the same");
        assert_eq!(ink.share(), 0.0);
        ink.start(true);
        assert!(ink.is_dark() && !ink.needs_animation_tick());
    }
}
