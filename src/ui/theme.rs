//! Design tokens from `DESIGN_SYSTEM.md`. Lengths are DIPs at scale 1.

/// Straight-alpha sRGB, the form Direct2D brushes take.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ColorRgba {
    pub r: f32,
    pub g: f32,
    pub b: f32,
    pub a: f32,
}

impl ColorRgba {
    pub const fn hex(rgb: u32, a: f32) -> Self {
        Self {
            r: ((rgb >> 16) & 0xFF) as f32 / 255.0,
            g: ((rgb >> 8) & 0xFF) as f32 / 255.0,
            b: (rgb & 0xFF) as f32 / 255.0,
            a,
        }
    }

    pub const fn with_alpha(self, a: f32) -> Self {
        Self { a, ..self }
    }
}

/// A breath of smoke. The alpha is the default of `glass_opacity`.
pub const GLASS_TINT_DARK: ColorRgba = ColorRgba::hex(0x121218, 0.10);
/// Tooltips. The alpha comes from `tooltip_opacity`.
pub const GLASS_TINT_ELEVATED: ColorRgba = ColorRgba::hex(0x1A1A20, 0.16);
/// The outer edge pixel, which separates glass from bright backgrounds.
pub const GLASS_EDGE_DARK: ColorRgba = ColorRgba::hex(0x000000, 0.35);
/// The inner edge pixel: light on the top, the sides and the bottom.
pub const GLASS_RIM: [ColorRgba; 3] = [
    ColorRgba::hex(0xFFFFFF, 0.36),
    ColorRgba::hex(0xFFFFFF, 0.12),
    ColorRgba::hex(0xFFFFFF, 0.22),
];
/// Light refracted inside the pane: top, middle and bottom. The middle stays
/// clear, so that nothing veils the view through the glass.
pub const GLASS_SHEEN: [ColorRgba; 3] = [
    ColorRgba::hex(0xFFFFFF, 0.06),
    ColorRgba::hex(0xFFFFFF, 0.0),
    ColorRgba::hex(0xFFFFFF, 0.025),
];
/// An engraved line: dark on its left side, light on its right side.
pub const GLASS_SEPARATOR: [ColorRgba; 2] = [
    ColorRgba::hex(0x000000, 0.16),
    ColorRgba::hex(0xFFFFFF, 0.16),
];
/// The preview card under the pointer: a light film with a dark edge.
pub const CARD_HIGHLIGHT: ColorRgba = ColorRgba::hex(0xF5F5F7, 0.10);
pub const CARD_EDGE: ColorRgba = ColorRgba::hex(0x000000, 0.16);
pub const TEXT_PRIMARY: ColorRgba = ColorRgba::hex(0xF5F5F7, 1.0);
pub const TEXT_SECONDARY: ColorRgba = ColorRgba::hex(0xA1A1A6, 1.0);
/// Secondary text directly on glass, where a fixed gray could vanish.
pub const TEXT_ON_GLASS: ColorRgba = ColorRgba::hex(0xF5F5F7, 0.92);
pub const DOT_ACTIVE: ColorRgba = ColorRgba::hex(0xF5F5F7, 0.95);
pub const DOT_RUNNING: ColorRgba = ColorRgba::hex(0xF5F5F7, 0.50);
pub const ACCENT_RED: ColorRgba = ColorRgba::hex(0xFF453A, 1.0);
/// Tint opacity when the live backdrop blur is unavailable.
pub const GLASS_OPAQUE_FALLBACK: f32 = 0.96;

/// Standard deviation of the blur behind the glass, in DIPs. Text and shapes lose
/// their edges but not their place, so the glass reads as clear.
pub const BACKDROP_BLUR: f32 = 3.5;
/// Slightly above 1, because blurring averages colors toward gray.
pub const BACKDROP_SATURATION: f32 = 1.25;

/// Clear glass may lie on a white window. Light text, crosses and dots therefore
/// bring their own shadow, instead of the glass getting darker for them.
///
/// Text: how far each copy of the shadow is moved, in DIPs, and its opacity. The
/// copy below the text is the strongest. The others close the outline of every
/// letter. Without them, light text dissolves in a white window.
pub const TEXT_SHADOW: [(f32, f32, f32); 8] = [
    (-1.0, -1.0, 0.30),
    (1.0, -1.0, 0.30),
    (-1.0, 1.0, 0.30),
    (1.0, 1.0, 0.30),
    (0.0, -1.0, 0.55),
    (-1.0, 0.0, 0.55),
    (1.0, 0.0, 0.55),
    (0.0, 1.0, 0.60),
];
pub const CROSS_SHADOW: ColorRgba = ColorRgba::hex(0x000000, 0.55);
/// Dots and the drop indicator.
pub const MARK_SHADOW: ColorRgba = ColorRgba::hex(0x000000, 0.45);
/// How far the shadow of crosses and marks reaches beyond them, in DIPs.
pub const MARK_SHADOW_SPREAD: f32 = 0.75;

/// A soft black shadow. Never a colored glow.
pub const SHADOW: ColorRgba = ColorRgba::hex(0x000000, 0.35);
pub const SHADOW_BLUR: f32 = 18.0;
pub const SHADOW_OFFSET_Y: f32 = 6.0;

/// Previews carry more text than the dock, so they are slightly denser.
pub fn popover_opacity(glass_opacity: f32) -> f32 {
    (glass_opacity + 0.04).clamp(0.04, 0.85)
}

pub fn tooltip_opacity(glass_opacity: f32) -> f32 {
    (glass_opacity + 0.06).clamp(0.06, 0.85)
}

/// The tint opacity to draw. A pane without a live blur must be opaque, or the
/// unblurred desktop would show through it.
pub fn tint_opacity(requested: f32, blurred: bool) -> f32 {
    if blurred {
        requested
    } else {
        requested.max(GLASS_OPAQUE_FALLBACK)
    }
}

pub const DOCK_PILL_HEIGHT: f32 = 62.0;
pub const DOCK_BOTTOM_MARGIN: f32 = 10.0;
pub const DOCK_CORNER_RADIUS: f32 = 20.0;
pub const DOCK_PAD_X: f32 = 12.0;
pub const ICON_BASE_SIZE: f32 = 44.0;
pub const ICON_GAP: f32 = 8.0;
pub const MAGNIFY_RADIUS: f32 = 110.0;
/// Space between the icon baseline and the pill bottom. Holds the dots.
pub const ICON_BOTTOM_INSET: f32 = 10.0;
pub const DOT_SIZE_ACTIVE: f32 = 4.0;
pub const DOT_SIZE_RUNNING: f32 = 3.5;
pub const DOT_BOTTOM_INSET: f32 = 4.0;
pub const SEPARATOR_HEIGHT: f32 = 30.0;

pub const TOOLTIP_HEIGHT: f32 = 26.0;
/// Distance from the icon top to the tooltip top.
pub const TOOLTIP_RISE: f32 = 32.0;
pub const TOOLTIP_PAD_X: f32 = 11.0;
pub const TOOLTIP_MAX_WIDTH: f32 = 280.0;
pub const TOOLTIP_RADIUS: f32 = 9.0;

pub const PREVIEW_CARD_WIDTH: f32 = 200.0;
pub const PREVIEW_CARD_HEIGHT: f32 = 132.0;

pub const FONT_FAMILY: &str = "Segoe UI Variable Text";
pub const FONT_FALLBACK: &str = "Segoe UI";
pub const FONT_SIZE_LABEL: f32 = 12.5;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hex_colors_are_straight_srgb() {
        let tint = GLASS_TINT_DARK;
        assert_eq!(tint.r, 18.0 / 255.0);
        assert_eq!(tint.b, 24.0 / 255.0);
        assert_eq!(tint.a, 0.10);
        assert_eq!(ACCENT_RED.with_alpha(0.5).a, 0.5);
    }

    /// The dock chrome must stay neutral: no channel may stand out.
    #[test]
    fn chrome_colors_are_neutral() {
        for color in [
            GLASS_TINT_DARK,
            GLASS_TINT_ELEVATED,
            GLASS_EDGE_DARK,
            SHADOW,
            CROSS_SHADOW,
            MARK_SHADOW,
            CARD_HIGHLIGHT,
            CARD_EDGE,
            TEXT_PRIMARY,
            TEXT_SECONDARY,
            DOT_ACTIVE,
            DOT_RUNNING,
        ]
        .into_iter()
        .chain(GLASS_RIM)
        .chain(GLASS_SEPARATOR)
        .chain(GLASS_SHEEN)
        {
            let max = color.r.max(color.g).max(color.b);
            let min = color.r.min(color.g).min(color.b);
            assert!(max - min <= 0.03, "{color:?} is tinted");
        }
    }

    #[test]
    fn panes_without_blur_are_opaque() {
        for requested in [0.0, 0.10, 0.85] {
            assert_eq!(tint_opacity(requested, true), requested);
            assert_eq!(tint_opacity(requested, false), GLASS_OPAQUE_FALLBACK);
        }
    }

    #[test]
    fn popovers_and_tooltips_follow_the_configured_opacity() {
        let both = |opacity| (popover_opacity(opacity), tooltip_opacity(opacity));
        let near = |(a, b): (f32, f32), (c, d): (f32, f32)| {
            assert!((a - c).abs() < 1e-6 && (b - d).abs() < 1e-6, "{a} {b}");
        };
        near(both(GLASS_TINT_DARK.a), (0.14, 0.16));
        assert_eq!(GLASS_TINT_ELEVATED.a, 0.16);
        near(both(0.0), (0.04, 0.06));
        near(both(0.85), (0.85, 0.85));
    }

    /// The glass itself, as gray values: `glass_opacity` above a gray backdrop.
    fn through_glass(opacity: f32, background: f32) -> f32 {
        GLASS_TINT_DARK.r * opacity + background * (1.0 - opacity)
    }

    #[test]
    fn white_stays_white_and_black_stays_black_behind_the_glass() {
        for opacity in [0.0, GLASS_TINT_DARK.a, popover_opacity(GLASS_TINT_DARK.a)] {
            assert!(through_glass(opacity, 1.0) > 0.85, "no gray veil on white");
            assert!(through_glass(opacity, 0.0) < 0.02, "no haze on black");
        }
        assert_eq!(through_glass(0.0, 0.4), 0.4, "pure blur without a tint");
    }

    /// WCAG contrast of two gray values.
    fn contrast(a: f32, b: f32) -> f32 {
        let luminance = |v: f32| ((v + 0.055) / 1.055).powf(2.4) + 0.05;
        let (a, b) = (luminance(a), luminance(b));
        a.max(b) / a.min(b)
    }

    /// Light marks stand out from the glass or, where it is bright, from their
    /// own shadow.
    #[test]
    fn marks_stay_readable_on_every_background() {
        // The weakest side of a letter decides, corners aside.
        let sides = TEXT_SHADOW.iter().filter(|(x, y, _)| x * y == 0.0);
        let text = sides.map(|(.., alpha)| *alpha).fold(1.0, f32::min);
        let opacity = popover_opacity(GLASS_TINT_DARK.a);
        for step in 0..=20 {
            let glass = through_glass(opacity, step as f32 / 20.0);
            for (mark, shadow, wanted) in [
                (TEXT_PRIMARY, text, 4.5),
                (TEXT_ON_GLASS, text, 4.0),
                (TEXT_ON_GLASS, CROSS_SHADOW.a, 4.0),
                (DOT_ACTIVE, MARK_SHADOW.a, 3.0),
                (DOT_RUNNING, MARK_SHADOW.a, 1.5),
            ] {
                let dark = glass * (1.0 - shadow);
                let light = mark.r * mark.a + dark * (1.0 - mark.a);
                let best = contrast(light, glass).max(contrast(light, dark));
                assert!(best >= wanted, "{mark:?} on {glass}: {best}");
            }
        }
    }

    /// The shadow surrounds the text and falls down, never up.
    #[test]
    fn the_text_shadow_is_closed_and_heaviest_below() {
        let sum = |part: fn(&(f32, f32, f32)) -> f32| TEXT_SHADOW.iter().map(part).sum::<f32>();
        assert_eq!(sum(|(x, ..)| *x), 0.0, "balanced to both sides");
        assert!(sum(|(_, y, alpha)| y * alpha) > 0.0);
        for (x, y) in [(0.0, 1.0), (0.0, -1.0), (1.0, 0.0), (-1.0, 0.0)] {
            assert!(TEXT_SHADOW.iter().any(|copy| (copy.0, copy.1) == (x, y)));
        }
    }
}
