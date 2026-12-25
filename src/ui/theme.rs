//! Design tokens from `DESIGN_SYSTEM.md`. Lengths are DIPs at scale 1.

use crate::config::{Config, TextColorMode};
use crate::core::contrast::{linear, WEIGHTS};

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

    /// Between this color and another one. Keeps the alpha.
    fn mixed(self, other: Self, share: f32) -> Self {
        let mix = |a: f32, b: f32| a + (b - a) * share;
        Self {
            r: mix(self.r, other.r),
            g: mix(self.g, other.g),
            b: mix(self.b, other.b),
            a: self.a,
        }
    }

    /// What is seen where this color covers an opaque one.
    fn over(self, below: Self) -> Self {
        below.mixed(self, self.a)
    }

    /// The contrast of two opaque colors, as defined by the WCAG.
    fn contrast(self, other: Self) -> f32 {
        let light = |color: Self| {
            let [red, green, blue] = WEIGHTS;
            let (r, g, b) = (linear(color.r), linear(color.g), linear(color.b));
            red * r + green * g + blue * b + 0.05
        };
        let (a, b) = (light(self), light(other));
        a.max(b) / a.min(b)
    }

    /// The ink that can be read best on this opaque color.
    pub fn best_ink(self) -> Self {
        let (light, dark) = (TEXT_PRIMARY, TEXT_PRIMARY_DARK.with_alpha(1.0));
        if dark.contrast(self) > light.contrast(self) {
            dark
        } else {
            light
        }
    }

    /// How bright the color looks, from 0 to 1. Ignores the alpha.
    pub fn luminance(self) -> f32 {
        let [red, green, blue] = WEIGHTS;
        red * self.r + green * self.g + blue * self.b
    }
}

/// The default of `glass_tint_rgb`.
pub const GLASS_TINT_RGB: u32 = 0x121218;
/// A breath of smoke. The alpha is the default of `glass_opacity`.
pub const GLASS_TINT_DARK: ColorRgba = ColorRgba::hex(GLASS_TINT_RGB, 0.06);
/// Tooltips, for the default tint. See `GlassStyle::tooltip`.
pub const GLASS_TINT_ELEVATED: ColorRgba = ColorRgba::hex(0x1A1A20, 0.10);
/// The outer edge pixel. It separates glass from bright backgrounds, but never
/// looks like an outline there.
pub const GLASS_EDGE_DARK: ColorRgba = ColorRgba::hex(0x000000, 0.18);
/// The inner edge pixel: light on the top, the sides and the bottom.
pub const GLASS_RIM: [ColorRgba; 3] = [
    ColorRgba::hex(0xFFFFFF, 0.42),
    ColorRgba::hex(0xFFFFFF, 0.14),
    ColorRgba::hex(0xFFFFFF, 0.24),
];
/// The edge of everything that opens above the dock.
pub const GLASS_RIM_PILL_CONTROL: [ColorRgba; 3] = [
    ColorRgba::hex(0xFFFFFF, 0.48),
    ColorRgba::hex(0xFFFFFF, 0.20),
    ColorRgba::hex(0xFFFFFF, 0.30),
];
/// Light refracted inside the pane: top, middle and bottom. The middle stays
/// clear, so that nothing veils the view through the glass.
pub const GLASS_SHEEN: [ColorRgba; 3] = [
    ColorRgba::hex(0xFFFFFF, 0.08),
    ColorRgba::hex(0xFFFFFF, 0.0),
    ColorRgba::hex(0xFFFFFF, 0.03),
];
/// The upper edge of a layer in the settings. `Layer::gleam` scales it.
pub const GLASS_GLEAM: [ColorRgba; 3] = [
    ColorRgba::hex(0xFFFFFF, 1.0),
    ColorRgba::hex(0xFFFFFF, 0.4),
    ColorRgba::hex(0xFFFFFF, 0.0),
];
/// An engraved line: dark on its left side, light on its right side.
pub const GLASS_SEPARATOR: [ColorRgba; 2] = [
    ColorRgba::hex(0x000000, 0.16),
    ColorRgba::hex(0xFFFFFF, 0.16),
];
/// Between the pixels in the loupe. A gray that can be seen on black and on white.
pub const LOUPE_GRID: ColorRgba = ColorRgba::hex(0x808080, 0.24);
/// The ring around the pixel that would be picked, and the line around that.
pub const LOUPE_TARGET: [ColorRgba; 2] = [
    ColorRgba::hex(0xFFFFFF, 0.96),
    ColorRgba::hex(0x000000, 0.55),
];
/// The preview card under the pointer: a light film with a dark edge.
pub const CARD_HIGHLIGHT: ColorRgba = ColorRgba::hex(0xF5F5F7, 0.10);
pub const CARD_EDGE: ColorRgba = ColorRgba::hex(0x000000, 0.16);
pub const TEXT_PRIMARY: ColorRgba = ColorRgba::hex(0xF5F5F7, 1.0);
pub const TEXT_PRIMARY_DARK: ColorRgba = ColorRgba::hex(0x141418, 0.95);
pub const TEXT_SECONDARY: ColorRgba = ColorRgba::hex(0xA1A1A6, 1.0);
/// Secondary text directly on glass, where a fixed gray could vanish.
pub const TEXT_ON_GLASS: ColorRgba = ColorRgba::hex(0xF5F5F7, 0.92);
pub const DOT_ACTIVE: ColorRgba = ColorRgba::hex(0xF5F5F7, 0.95);
pub const DOT_RUNNING: ColorRgba = ColorRgba::hex(0xF5F5F7, 0.50);
/// Accents show a state of the system. They never decorate.
pub const ACCENT_BLUE: ColorRgba = ColorRgba::hex(0x0A84FF, 1.0);
pub const ACCENT_GREEN: ColorRgba = ColorRgba::hex(0x30D158, 1.0);
pub const ACCENT_AMBER: ColorRgba = ColorRgba::hex(0xFF9F0A, 1.0);
pub const ACCENT_RED: ColorRgba = ColorRgba::hex(0xFF453A, 1.0);
/// How dense the glass of a menu above the launcher is.
pub const MENU_DENSITY: f32 = 0.36;
/// Tint opacity when the live backdrop blur is unavailable.
pub const GLASS_OPAQUE_FALLBACK: f32 = 0.96;

/// Standard deviation of the blur behind the glass, in DIPs, and the default of
/// `glass_blur_dip`. Text and shapes lose their edges but not their place, so
/// the glass reads as clear.
pub const BACKDROP_BLUR: f32 = 3.5;
/// Slightly above 1, because blurring averages colors toward gray.
pub const BACKDROP_SATURATION: f32 = 1.25;

/// Clear glass may lie on a white window. Light text, symbols and dots therefore
/// bring their own shadow, instead of the glass getting darker for them. For
/// dark ink, the same outline is light and faint. See `Ink::halo`.
///
/// Text: how far each copy of the shadow is moved, in DIPs, and its opacity. The
/// copy below the text is the strongest. The others close the outline of every
/// letter. Without them, light text dissolves in a white window. Three of them
/// meet beside every stroke, so each one is faint.
pub const TEXT_SHADOW: [(f32, f32, f32); 8] = [
    (-1.0, -1.0, 0.14),
    (1.0, -1.0, 0.14),
    (-1.0, 1.0, 0.16),
    (1.0, 1.0, 0.16),
    (0.0, -1.0, 0.38),
    (-1.0, 0.0, 0.38),
    (1.0, 0.0, 0.38),
    (0.0, 1.0, 0.42),
];
/// Symbols and crosses.
pub const SYMBOL_SHADOW: f32 = 0.42;
/// Width of the pen that draws them, in DIPs.
pub const SYMBOL_STROKE: f32 = 1.5;
/// Dots and the drop indicator.
pub const MARK_SHADOW: f32 = 0.45;
/// How far the shadow of symbols and marks reaches beyond them, in DIPs.
pub const MARK_SHADOW_SPREAD: f32 = 0.75;

/// The ring around an app that would open the files above it. It catches the light at its
/// top, like the rim of a lens: the share of the ink at the top, in the middle and at the
/// bottom.
pub const DROP_RING: [f32; 3] = [1.0, 0.42, 0.72];
/// The glass inside of it: the share of `Ink::film`.
pub const DROP_RING_FILM: f32 = 0.7;

/// The knob of a slider, from the bottom to the top layer: how far the layer
/// reaches beyond the knob, how far it is moved down, and its color.
pub const KNOB: [(f32, f32, ColorRgba); 3] = [
    (1.5, 1.0, ColorRgba::hex(0x000000, 0.14)),
    (0.5, 0.5, ColorRgba::hex(0x000000, 0.28)),
    (0.0, 0.0, ColorRgba::hex(0xFFFFFF, 1.0)),
];

/// The colors of everything that is written on the glass.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Ink {
    pub primary: ColorRgba,
    /// Subtitles.
    pub secondary: ColorRgba,
    /// Labels that are not in focus, directly on clear glass.
    pub quiet: ColorRgba,
    pub dot_active: ColorRgba,
    pub dot_running: ColorRgba,
    /// A recess in the glass, and its inner edge: the badge of a switch that is
    /// off, or the empty part of a slider.
    pub film: ColorRgba,
    pub film_edge: ColorRgba,
    /// The outline that separates ink from a background of the same brightness.
    /// Its alpha scales the opacity of every shadow above.
    pub halo: ColorRgba,
}

impl Ink {
    pub const LIGHT: Self = Self {
        primary: TEXT_PRIMARY,
        secondary: TEXT_SECONDARY,
        quiet: TEXT_ON_GLASS,
        dot_active: DOT_ACTIVE,
        dot_running: DOT_RUNNING,
        film: ColorRgba::hex(0xFFFFFF, 0.16),
        film_edge: ColorRgba::hex(0x000000, 0.14),
        halo: ColorRgba::hex(0x000000, 1.0),
    };
    pub const DARK: Self = Self {
        primary: TEXT_PRIMARY_DARK,
        secondary: TEXT_PRIMARY_DARK.with_alpha(0.66),
        quiet: TEXT_PRIMARY_DARK.with_alpha(0.86),
        dot_active: TEXT_PRIMARY_DARK,
        dot_running: TEXT_PRIMARY_DARK.with_alpha(0.50),
        film: ColorRgba::hex(0x000000, 0.08),
        film_edge: ColorRgba::hex(0x000000, 0.14),
        halo: ColorRgba::hex(0xFFFFFF, 0.75),
    };

    /// The outline of something that casts a shadow of the given opacity.
    pub fn shadow(&self, opacity: f32) -> ColorRgba {
        self.halo.with_alpha(self.halo.a * opacity)
    }

    /// On the way from this ink to another one, from 0 to 1.
    pub fn toward(&self, other: &Self, share: f32) -> Self {
        if share <= 0.0 {
            return *self;
        }
        if share >= 1.0 {
            return *other; // Without any rounding.
        }
        let mix = |from: ColorRgba, to: ColorRgba| {
            let alpha = from.a + (to.a - from.a) * share;
            from.mixed(to, share).with_alpha(alpha)
        };
        Self {
            primary: mix(self.primary, other.primary),
            secondary: mix(self.secondary, other.secondary),
            quiet: mix(self.quiet, other.quiet),
            dot_active: mix(self.dot_active, other.dot_active),
            dot_running: mix(self.dot_running, other.dot_running),
            film: mix(self.film, other.film),
            film_edge: mix(self.film_edge, other.film_edge),
            halo: mix(self.halo, other.halo),
        }
    }
}

/// `TextColorMode::Auto` is dark on a tint that is brighter and denser than this.
const BRIGHT_TINT: f32 = 0.55;
const DENSE_TINT: f32 = 0.25;

/// How dense the smoked glass of the settings is, and how much it blurs. Bright and
/// colorful places behind it stay a soft light. Text behind it dissolves.
const DIALOG_OPACITY: f32 = 0.70;
pub const DIALOG_BLUR: f32 = 14.0;

/// A film of glass on the pane of a dialog.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Layer {
    pub fill: ColorRgba,
    /// The line all around it.
    pub line: ColorRgba,
    /// How much white light its upper edge catches.
    pub gleam: f32,
}

impl Layer {
    const fn new(fill: ColorRgba, line: ColorRgba, gleam: f32) -> Self {
        Self { fill, line, gleam }
    }
}

/// What lies on the pane of a dialog. Light and shade tell the layers apart, not
/// colors.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Layers {
    pub sidebar: Layer,
    /// Rows that belong together.
    pub card: Layer,
    /// The chosen one of several, or a button. On the sidebar, a card or a well.
    pub plate: Layer,
    /// Cut into a card: a field, or the ground of a few options.
    pub well: Layer,
    /// Below the pointer.
    pub wash: ColorRgba,
    /// The bright or dark rim of what is chosen, or typed into.
    pub rim: ColorRgba,
}

impl Layers {
    /// On dark glass, which carries light ink.
    const SMOKE: Self = {
        const fn white(a: f32) -> ColorRgba {
            ColorRgba::hex(0xFFFFFF, a)
        }
        Self {
            sidebar: Layer::new(white(0.04), white(0.14), 0.24),
            card: Layer::new(white(0.04), white(0.07), 0.22),
            plate: Layer::new(white(0.10), white(0.10), 0.30),
            well: Layer::new(ColorRgba::hex(0x000000, 0.20), white(0.10), 0.0),
            wash: white(0.05),
            rim: white(0.65),
        }
    };
    /// On bright glass, which carries dark ink. Its films are a bit less than white:
    /// brighter than the glass above a dark window, where it turns gray, but still
    /// there above a white one.
    const FROST: Self = {
        const fn black(a: f32) -> ColorRgba {
            ColorRgba::hex(0x000000, a)
        }
        Self {
            sidebar: Layer::new(ColorRgba::hex(0xEEEEEE, 0.45), black(0.08), 0.90),
            card: Layer::new(ColorRgba::hex(0xF0F0F0, 0.50), black(0.07), 0.90),
            plate: Layer::new(ColorRgba::hex(0xFFFFFF, 0.80), black(0.10), 0.90),
            well: Layer::new(black(0.07), black(0.10), 0.0),
            wash: black(0.045),
            rim: black(0.35),
        }
    };

    pub fn of(ink: &Ink) -> Self {
        if ink.primary.luminance() > 0.5 {
            Self::SMOKE
        } else {
            Self::FROST
        }
    }
}

/// How all glass looks. It follows the settings while the dock runs.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GlassStyle {
    /// The alpha is `glass_opacity`.
    pub tint: ColorRgba,
    /// `glass_blur_dip`.
    pub blur: f32,
    pub ink: TextColorMode,
    /// `adaptive_auto_contrast`: `TextColorMode::Auto` follows the light behind the glass.
    pub adapts: bool,
}

impl GlassStyle {
    pub fn of(config: &Config) -> Self {
        Self {
            tint: ColorRgba::hex(config.glass_tint_rgb, config.glass_opacity),
            blur: config.glass_blur_dip,
            ink: config.text_color_mode,
            adapts: config.adaptive_auto_contrast,
        }
    }

    /// Popovers are exactly as clear as the dock. More tint would turn into gray
    /// mud above a white window.
    pub fn popover(&self) -> ColorRgba {
        self.tint
    }

    /// A menu above the launcher lies on colored icons and on their names, and its own text
    /// has to win. So it is denser, in the color that its ink stands out from: smoke below
    /// light text, and milk below dark text, which stays white on white.
    pub fn above_icons(&self, ink: &Ink) -> ColorRgba {
        if self.tint.a >= MENU_DENSITY {
            return self.tint;
        }
        ink.halo.with_alpha(MENU_DENSITY)
    }

    /// Above the dock by as much as `GLASS_TINT_ELEVATED` is above the default
    /// tint: slightly brighter and denser.
    pub fn tooltip(&self) -> ColorRgba {
        const LIFT: f32 = GLASS_TINT_ELEVATED.r - GLASS_TINT_DARK.r;
        const DENSER: f32 = GLASS_TINT_ELEVATED.a - GLASS_TINT_DARK.a;
        let lift = |channel: f32| (channel + LIFT).min(1.0);
        ColorRgba {
            r: lift(self.tint.r),
            g: lift(self.tint.g),
            b: lift(self.tint.b),
            a: (self.tint.a + DENSER).min(0.85),
        }
    }

    /// The pane of a window full of text, and the ink on it. The pane has the hue of
    /// the tint, and is as dark or bright as the text needs. The ink that was chosen
    /// for clear glass does not matter here.
    pub fn dialog(&self) -> (ColorRgba, Ink) {
        /// Of small text, as the WCAG wants it.
        const CONTRAST: f32 = 4.5;
        let mut pane = self.tint.with_alpha(DIALOG_OPACITY);
        let white = ColorRgba::hex(0xFFFFFF, 1.0);
        let black = ColorRgba::hex(0x000000, 1.0);
        let is_bright = pane.luminance() > BRIGHT_TINT;
        // The desktop that is worst for the ink, and the way out.
        let (ink, desktop, better) = if is_bright {
            (Ink::DARK, black, white)
        } else {
            (Ink::LIGHT, white, black)
        };
        // What text stands on, from the bottom to the top.
        let layers = Layers::of(&ink);
        let (sidebar, card) = (layers.sidebar.fill, layers.card.fill);
        let (plate, well, wash) = (layers.plate.fill, layers.well.fill, layers.wash);
        let titles: [&[ColorRgba]; 6] = [
            &[],
            &[sidebar, wash],
            &[sidebar, plate],
            &[card, plate],
            &[card, well, wash],
            &[card, well, plate],
        ];
        let notes: [&[ColorRgba]; 4] = [&[], &[sidebar], &[card], &[card, well]];
        let is_readable = |pane: ColorRgba, text: ColorRgba, places: &[&[ColorRgba]]| {
            places.iter().all(|films| {
                let glass = pane.over(desktop);
                let below = films.iter().fold(glass, |below, film| film.over(below));
                text.over(below).contrast(below) >= CONTRAST
            })
        };
        while !is_readable(pane, ink.primary, &titles) && pane != better.with_alpha(pane.a) {
            pane = pane.mixed(better, 0.08);
        }
        // Small text is as quiet as it can be.
        let mut share = 0.66;
        let secondary = |share: f32| ink.primary.with_alpha(ink.primary.a * share);
        while !is_readable(pane, secondary(share), &notes) && share < 1.0 {
            share += 0.02;
        }
        let ink = Ink {
            secondary: secondary(share.min(1.0)),
            halo: ink.halo.with_alpha(0.0),
            ..ink
        };
        (pane, ink)
    }

    /// Whether the ink depends on what is behind the glass. Opaque glass shows nothing of
    /// that.
    pub fn follows_light(&self, blurred: bool) -> bool {
        self.adapts && blurred && self.ink == TextColorMode::Auto
    }

    /// The ink for panes that show a live blur, or for opaque ones. `dark` is how much
    /// the light behind the glass asks for the dark one, from 0 to 1.
    pub fn ink(&self, blurred: bool, dark: f32) -> Ink {
        let bright =
            self.tint.luminance() > BRIGHT_TINT && tint_opacity(self.tint.a, blurred) >= DENSE_TINT;
        match self.ink {
            TextColorMode::Dark => Ink::DARK,
            _ if self.follows_light(blurred) => Ink::LIGHT.toward(&Ink::DARK, dark),
            TextColorMode::Auto if bright => Ink::DARK,
            TextColorMode::Auto | TextColorMode::Light => Ink::LIGHT,
        }
    }
}

/// The soft black shadow of a large pane, such as the dock. Never a colored glow.
pub const SHADOW_OPACITY: f32 = 0.30;
pub const SHADOW_BLUR: f32 = 18.0;
pub const SHADOW_OFFSET_Y: f32 = 6.0;
/// The tight shadow of each card, where several stand close together.
pub const SHADOW_OPACITY_TILE: f32 = 0.20;
pub const SHADOW_BLUR_TILE: f32 = 8.0;
pub const SHADOW_OFFSET_Y_TILE: f32 = 2.0;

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
/// The default of `bottom_margin_dip`: low above the edge of the screen.
pub const DOCK_BOTTOM_MARGIN: f32 = 6.0;
/// The least space between the dock and a visible Windows taskbar.
pub const TASKBAR_CLEARANCE: f32 = 10.0;
pub const DOCK_CORNER_RADIUS: f32 = 20.0;
/// How high the loudest music lifts the wave above the pill.
pub const WAVE_HEIGHT: f32 = 28.0;
pub const DOCK_PAD_X: f32 = 12.0;
pub const ICON_BASE_SIZE: f32 = 44.0;
/// Between resting icons. A short row has wider gaps, because they hold the room
/// for the magnification wave, but never wider than `ICON_GAP_MAX`.
pub const ICON_GAP: f32 = 8.0;
pub const ICON_GAP_MAX: f32 = 10.0;
/// What should remain of a gap while the wave passes, and what has to.
pub const WAVE_GAP: f32 = 4.0;
pub const WAVE_GAP_MIN: f32 = 1.5;
pub const MAGNIFY_RADIUS: f32 = 110.0;
/// Space between the icon baseline and the pill bottom. Holds the dots.
pub const ICON_BOTTOM_INSET: f32 = 10.0;
pub const DOT_SIZE_ACTIVE: f32 = 4.0;
pub const DOT_SIZE_RUNNING: f32 = 3.5;
/// For an app with several windows.
pub const DOTS_SIZE_ACTIVE: f32 = 3.5;
pub const DOTS_SIZE_RUNNING: f32 = 3.0;
pub const DOTS_STEP: f32 = 6.0;
pub const MOST_DOTS: usize = 3;
pub const DOT_BOTTOM_INSET: f32 = 4.0;
pub const SEPARATOR_HEIGHT: f32 = 30.0;
/// The ring around an app that would open the files above it: how far it is from the
/// icon, its corners, and its width.
pub const DROP_RING_GAP: f32 = 3.0;
pub const DROP_RING_RADIUS: f32 = 14.0;
pub const DROP_RING_WIDTH: f32 = 2.0;

/// The highlight below the launcher and the zones of the island.
pub const BUTTON_RADIUS: f32 = 14.0;
/// The launcher symbol, inside a slot of `ICON_BASE_SIZE`.
pub const LAUNCHER_ICON_SIZE: f32 = 36.0;
/// Between the dock and the detached Mini Control & Status Island.
pub const CONTROL_ISLAND_GAP: f32 = 10.0;
pub const CONTROL_ISLAND_HEIGHT: f32 = DOCK_PILL_HEIGHT;
pub const CONTROL_ICON_SIZE: f32 = 22.0;
pub const CONTROL_ICON_GAP: f32 = 13.0;
pub const TRAY_ICON_SIZE: f32 = 20.0;
/// The battery on the island: its case and the contact beside it.
pub const BATTERY_WIDTH: f32 = 26.0;
pub const BATTERY_HEIGHT: f32 = 13.0;
/// Between the battery and its percentage.
pub const BATTERY_GAP: f32 = 6.0;
/// Between the content of a zone and its dividers, or the ends of the island.
pub const ZONE_PAD_X: f32 = 14.0;

/// The corners of a large pane above the dock.
pub const PANE_RADIUS: f32 = 20.0;
pub const CALENDAR_WIDTH: f32 = 312.0;
pub const GLASS_MENU_WIDTH: f32 = 236.0;
pub const PROJECT_POPOVER_WIDTH: f32 = 276.0;
/// The clipboard with its emoji, faces and symbols. It is less high on a low monitor.
pub const CLIPBOARD_POPOVER_WIDTH: f32 = 380.0;
pub const CLIPBOARD_POPOVER_HEIGHT: f32 = 444.0;
/// Between the dock and what a click opens above it. The scale does not change it.
pub const POPOVER_GAP: f32 = 10.0;
/// Between the largest icon and a live preview.
pub const PREVIEW_GAP: f32 = 8.0;

/// The launcher is as high as this, or less on a low monitor. It gets wider for the results,
/// which have a card beside them.
pub const LAUNCHER_WIDTH: f32 = 580.0;
pub const LAUNCHER_WIDTH_RESULTS: f32 = 650.0;
pub const LAUNCHER_MAX_HEIGHT: f32 = 440.0;

/// The settings, an ordinary window. It is less high on a low monitor.
pub const SETTINGS_WINDOW_SIZE: (f32, f32) = (760.0, 708.0);
pub const SETTINGS_SIDEBAR_WIDTH: f32 = 190.0;
/// The corners that Windows 11 gives to every window.
pub const WINDOW_RADIUS: f32 = 8.0;

pub const CONTROL_CENTER_WIDTH: f32 = 348.0;
/// Between the cards of the Control Center.
pub const CONTROL_CARD_GAP: f32 = 8.0;
/// The pill that shows what a key has changed.
pub const OSD_WIDTH: f32 = 250.0;
pub const OSD_HEIGHT: f32 = 44.0;
/// How large the loupe of the eyedropper shows each pixel of the screen.
pub const LOUPE_CELL: f32 = 10.0;
/// The glass around the pixels.
pub const LOUPE_BEZEL: f32 = 7.0;
/// Between the pointer and the loupe.
pub const LOUPE_DISTANCE: f32 = 8.0;
pub const CONTROL_PILL_RADIUS: f32 = 18.0;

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
/// The colored pictures of Windows 11.
pub const FONT_EMOJI: &str = "Segoe UI Emoji";
pub const FONT_SIZE_LABEL: f32 = 12.5;
pub const FONT_SIZE_CAPTION: f32 = 11.0;
/// The name of a page in the settings.
pub const FONT_SIZE_TITLE: f32 = 17.0;
/// The clock in the calendar.
pub const FONT_SIZE_HEADLINE: f32 = 28.0;
/// A number on the cards of the flip clock.
pub const FONT_SIZE_FLIP: f32 = 40.0;
/// The same on the dock, with the date below the cards and without it.
pub const FONT_SIZE_FLIP_DOCK: [f32; 2] = [19.0, 26.0];
/// The name of a page of the Control Center.
pub const FONT_SIZE_PAGE: f32 = 14.0;
/// The clock on the island, which gets smaller together with the dock.
pub const FONT_SIZE_TIME: f32 = 14.5;
pub const FONT_SIZE_DATE: f32 = 12.0;
/// What is typed, and the result of a sum.
pub const FONT_SIZE_INPUT: f32 = 15.0;
/// What the cells of the clipboard popover offer.
pub const FONT_SIZE_EMOJI: f32 = 26.0;
pub const FONT_SIZE_KAOMOJI: f32 = 14.0;
pub const FONT_SIZE_SIGN: f32 = 19.0;
/// The names below the icons of the launcher, in two lines at most.
pub const FONT_SIZE_APP: f32 = 11.5;
pub const LINE_HEIGHT_APP: f32 = 15.0;
/// The whole name of what is selected in the launcher, in two lines at most.
pub const FONT_SIZE_FULL_NAME: f32 = 15.0;
pub const LINE_HEIGHT_FULL_NAME: f32 = 20.0;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hex_colors_are_straight_srgb() {
        let tint = GLASS_TINT_DARK;
        assert_eq!(tint.r, 18.0 / 255.0);
        assert_eq!(tint.b, 24.0 / 255.0);
        assert_eq!(tint.a, 0.06);
        assert_eq!(ACCENT_RED.with_alpha(0.5).a, 0.5);
    }

    /// The dock chrome must stay neutral: no channel may stand out.
    #[test]
    fn chrome_colors_are_neutral() {
        for color in [
            GLASS_TINT_DARK,
            GLASS_TINT_ELEVATED,
            GLASS_EDGE_DARK,
            CARD_HIGHLIGHT,
            CARD_EDGE,
            TEXT_PRIMARY,
            TEXT_SECONDARY,
            DOT_ACTIVE,
            DOT_RUNNING,
            TEXT_PRIMARY_DARK,
        ]
        .into_iter()
        .chain(GLASS_RIM)
        .chain(GLASS_RIM_PILL_CONTROL)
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

    fn style(rgb: u32, opacity: f32, ink: TextColorMode) -> GlassStyle {
        GlassStyle {
            tint: ColorRgba::hex(rgb, opacity),
            blur: BACKDROP_BLUR,
            ink,
            adapts: false,
        }
    }

    #[test]
    fn a_menu_above_icons_is_denser_in_the_color_that_its_ink_needs() {
        let clear = GlassStyle::of(&Config::default());
        let smoke = clear.above_icons(&Ink::LIGHT);
        assert_eq!((smoke.luminance(), smoke.a), (0.0, MENU_DENSITY));
        let milk = clear.above_icons(&Ink::DARK);
        assert!(milk.luminance() > 0.99 && milk.a == MENU_DENSITY);
        // Whoever has chosen denser glass keeps it.
        let dense = style(0x203040, 0.70, TextColorMode::Auto);
        assert_eq!(dense.above_icons(&Ink::LIGHT), dense.popover());
    }

    #[test]
    fn popovers_and_tooltips_follow_the_configured_tint() {
        let near = |color: ColorRgba, rgb: u32, a: f32| {
            let wanted = ColorRgba::hex(rgb, a);
            let off = |a: f32, b: f32| (a - b).abs() > 1e-4;
            let wrong = off(color.r, wanted.r)
                || off(color.g, wanted.g)
                || off(color.b, wanted.b)
                || off(color.a, wanted.a);
            assert!(!wrong, "{color:?} is not {wanted:?}");
        };
        let of = |opacity| style(GLASS_TINT_RGB, opacity, TextColorMode::Auto);
        let default = GlassStyle::of(&Config::default());
        let adapts = true;
        assert_eq!(default, GlassStyle { adapts, ..of(0.06) });
        let elevated = GLASS_TINT_ELEVATED;
        near(default.tooltip(), 0x1A1A20, elevated.a);
        assert_eq!(elevated, ColorRgba::hex(0x1A1A20, 0.10));
        near(of(0.0).tooltip(), 0x1A1A20, 0.04);
        near(of(0.85).tooltip(), 0x1A1A20, 0.85);
        // A tint of the user is not mixed with the default one.
        let frost = style(0xF4F6FA, 0.40, TextColorMode::Auto);
        near(frost.tooltip(), 0xFCFEFF, 0.44);
        // Popovers are as clear as the user wants the glass to be.
        for style in [default, of(0.0), of(0.85), frost] {
            assert_eq!(style.popover(), style.tint);
        }
    }

    /// White behind the glass has to stay luminous, without any gray mud.
    #[test]
    fn clear_glass_over_white_is_luminous() {
        let style = GlassStyle::of(&Config::default());
        for tint in [style.tint, style.popover()] {
            let over_white = |channel: f32| channel * tint.a + 1.0 - tint.a;
            let seen = ColorRgba {
                r: over_white(tint.r),
                g: over_white(tint.g),
                b: over_white(tint.b),
                a: 1.0,
            };
            assert!(seen.luminance() > 0.92, "{}", seen.luminance());
        }
        assert_eq!(GLASS_EDGE_DARK.a, 0.18);
        assert_eq!(GLASS_RIM.map(|color| color.a), [0.42, 0.14, 0.24]);
        let small = GLASS_RIM_PILL_CONTROL.map(|color| color.a);
        assert_eq!(small, [0.48, 0.20, 0.30]);
        assert_eq!(GLASS_SHEEN.map(|color| color.a), [0.08, 0.0, 0.03]);
    }

    #[test]
    fn auto_ink_is_dark_only_on_a_bright_and_dense_tint() {
        let auto = |rgb, opacity| style(rgb, opacity, TextColorMode::Auto).ink(true, 0.0);
        for (rgb, opacity, wanted) in [
            (GLASS_TINT_RGB, 0.10, Ink::LIGHT),
            (GLASS_TINT_RGB, 0.85, Ink::LIGHT),
            (0xF4F6FA, 0.10, Ink::LIGHT),
            (0xF4F6FA, 0.24, Ink::LIGHT),
            (0xF4F6FA, 0.25, Ink::DARK),
            (0xF4F6FA, 0.85, Ink::DARK),
            (0x1A2A4A, 0.60, Ink::LIGHT), // midnight
            (0x64748B, 0.60, Ink::LIGHT), // slate
            (0xFFFF00, 0.60, Ink::DARK),  // bright, although it has no blue
            (0x0000FF, 0.60, Ink::LIGHT),
        ] {
            assert_eq!(auto(rgb, opacity), wanted, "#{rgb:06X} at {opacity}");
        }
        // The threshold itself, in gray: 0.55 is between 140 and 141.
        assert_eq!(auto(0x8C8C8C, 0.5), Ink::LIGHT);
        assert_eq!(auto(0x8D8D8D, 0.5), Ink::DARK);
    }

    /// Without a live blur the pane is opaque, however clear it was meant to be.
    #[test]
    fn auto_ink_follows_the_tint_that_is_really_shown() {
        let frost = style(0xF4F6FA, 0.10, TextColorMode::Auto);
        assert_eq!(frost.ink(true, 0.0), Ink::LIGHT);
        assert_eq!(frost.ink(false, 0.0), Ink::DARK);
        let clear = GlassStyle::of(&Config::default());
        assert_eq!(clear.ink(false, 0.0), Ink::LIGHT);
    }

    #[test]
    fn auto_ink_follows_the_light_behind_the_glass() {
        let clear = GlassStyle::of(&Config::default());
        assert!(clear.follows_light(true), "that is the default");
        assert_eq!(clear.ink(true, 0.0), Ink::LIGHT);
        assert_eq!(clear.ink(true, 1.0), Ink::DARK);
        // The light says more than the tint, which hardly covers a dark window.
        let frost = GlassStyle {
            adapts: true,
            ..style(0xF4F6FA, 0.30, TextColorMode::Auto)
        };
        assert_eq!(frost.ink(true, 0.0), Ink::LIGHT);
        // Opaque glass shows nothing of what is behind it.
        assert!(!frost.follows_light(false));
        assert_eq!(frost.ink(false, 0.0), Ink::DARK);
        assert_eq!(clear.ink(false, 1.0), Ink::LIGHT);
    }

    #[test]
    fn a_fixed_ink_ignores_the_light() {
        for (mode, ink) in [
            (TextColorMode::Dark, Ink::DARK),
            (TextColorMode::Light, Ink::LIGHT),
        ] {
            let fixed = GlassStyle {
                ink: mode,
                ..GlassStyle::of(&Config::default())
            };
            assert!(!fixed.follows_light(true));
            for dark in [0.0, 0.5, 1.0] {
                assert_eq!(fixed.ink(true, dark), ink);
            }
        }
        let still = style(GLASS_TINT_RGB, 0.06, TextColorMode::Auto);
        assert_eq!(still.ink(true, 1.0), Ink::LIGHT, "switched off");
    }

    #[test]
    fn one_ink_fades_into_the_other() {
        let halfway = Ink::LIGHT.toward(&Ink::DARK, 0.5);
        let between = |a: f32, b: f32, seen: f32| (seen - (a + b) / 2.0).abs() < 1e-6;
        let (light, dark) = (Ink::LIGHT, Ink::DARK);
        assert!(between(light.primary.r, dark.primary.r, halfway.primary.r));
        assert!(between(light.primary.a, dark.primary.a, halfway.primary.a));
        assert!(between(light.halo.g, dark.halo.g, halfway.halo.g));
        assert!(between(light.film.a, dark.film.a, halfway.film.a));
        assert_eq!(light.toward(&dark, 0.0), light);
        assert_eq!(light.toward(&dark, 1.0), dark);
    }

    #[test]
    fn a_fixed_ink_ignores_the_tint() {
        for rgb in [GLASS_TINT_RGB, 0xFFFFFF] {
            for opacity in [0.0, 0.5] {
                for blurred in [true, false] {
                    let ink = |mode| style(rgb, opacity, mode).ink(blurred, 0.0);
                    assert_eq!(ink(TextColorMode::Dark), Ink::DARK);
                    assert_eq!(ink(TextColorMode::Light), Ink::LIGHT);
                }
            }
        }
        assert_eq!(Ink::DARK.primary, ColorRgba::hex(0x141418, 0.95));
        assert_eq!(Ink::LIGHT.primary, ColorRgba::hex(0xF5F5F7, 1.0));
        assert_eq!(Ink::LIGHT.halo.r, 0.0, "a dark outline");
        assert_eq!(Ink::DARK.halo.r, 1.0, "no dark outline");
        const { assert!(Ink::DARK.halo.a < Ink::LIGHT.halo.a, "only a faint one") };
    }

    /// The glass itself, as gray values: `glass_opacity` above a gray backdrop.
    fn through_glass(opacity: f32, background: f32) -> f32 {
        GLASS_TINT_DARK.r * opacity + background * (1.0 - opacity)
    }

    #[test]
    fn white_stays_white_and_black_stays_black_behind_the_glass() {
        for opacity in [0.0, GLASS_TINT_DARK.a] {
            assert!(through_glass(opacity, 1.0) > 0.92, "no gray veil on white");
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

    /// The shadow beside the weakest edge of a letter. Three copies meet there: the
    /// one that is moved to that side, and its two neighbors.
    fn text_outline() -> f32 {
        let alpha = |x: f32, y: f32| {
            let mut copies = TEXT_SHADOW.iter();
            copies.find(|copy| (copy.0, copy.1) == (x, y)).unwrap().2
        };
        let edges = [
            [(-1.0, 0.0), (-1.0, -1.0), (-1.0, 1.0)],
            [(1.0, 0.0), (1.0, -1.0), (1.0, 1.0)],
            [(0.0, -1.0), (-1.0, -1.0), (1.0, -1.0)],
            [(0.0, 1.0), (-1.0, 1.0), (1.0, 1.0)],
        ];
        let shade = |edge: [(f32, f32); 3]| {
            let light: f32 = edge.iter().map(|(x, y)| 1.0 - alpha(*x, *y)).product();
            1.0 - light
        };
        edges.into_iter().map(shade).fold(1.0, f32::min)
    }

    /// Light marks stand out from the glass or, where it is bright, from their
    /// own shadow. Text needs more contrast than symbols, which are larger.
    #[test]
    fn marks_stay_readable_on_every_background() {
        let text = text_outline();
        for step in 0..=20 {
            let glass = through_glass(GLASS_TINT_DARK.a, step as f32 / 20.0);
            for (mark, shadow, wanted) in [
                (TEXT_PRIMARY, text, 4.5),
                (TEXT_ON_GLASS, text, 4.0),
                (TEXT_PRIMARY, SYMBOL_SHADOW, 3.0),
                (DOT_ACTIVE, MARK_SHADOW, 3.0),
                (DOT_RUNNING, MARK_SHADOW, 1.5),
            ] {
                let dark = glass * (1.0 - shadow);
                let light = mark.r * mark.a + dark * (1.0 - mark.a);
                let best = contrast(light, glass).max(contrast(light, dark));
                assert!(best >= wanted, "{mark:?} on {glass}: {best}");
            }
        }
    }

    /// Dark ink on every tint that selects it, and where the user forces it onto
    /// clear glass. Its light outline has to carry it over a dark desktop.
    #[test]
    fn dark_ink_stays_readable_on_every_background() {
        let halo = text_outline() * Ink::DARK.halo.a;
        let ink = Ink::DARK.primary;
        for (tint, opacity, wanted) in [
            (0.555, 0.25, 4.0),
            (0.96, 0.25, 4.5),
            (0.96, 0.85, 12.0),
            (GLASS_TINT_DARK.r, GLASS_TINT_DARK.a, 3.0),
        ] {
            for step in 0..=20 {
                let glass = tint * opacity + step as f32 / 20.0 * (1.0 - opacity);
                let light = glass + halo * (1.0 - glass);
                let dark = |below: f32| ink.r * ink.a + below * (1.0 - ink.a);
                let best = contrast(dark(glass), glass).max(contrast(dark(light), light));
                assert!(best >= wanted, "{tint} at {opacity} on {step}: {best}");
            }
        }
    }

    /// What is seen of films above a gray desktop, from the bottom to the top.
    fn stacked(films: &[ColorRgba], desktop: f32) -> ColorRgba {
        let desktop = ColorRgba {
            r: desktop,
            g: desktop,
            b: desktop,
            a: 1.0,
        };
        films.iter().fold(desktop, |below, film| film.over(below))
    }

    fn contrast_on(films: &[ColorRgba], ink: ColorRgba, desktop: f32) -> f32 {
        let below = stacked(films, desktop);
        ink.over(below).contrast(below)
    }

    #[test]
    fn contrast_is_measured_like_the_wcag_does() {
        let (white, black) = (ColorRgba::hex(0xFFFFFF, 1.0), ColorRgba::hex(0, 1.0));
        assert!((white.contrast(black) - 21.0).abs() < 0.01);
        assert_eq!(black.contrast(white), white.contrast(black));
        // The usual example of a gray that just passes on white.
        let gray = ColorRgba::hex(0x767676, 1.0);
        assert!((4.5..4.6).contains(&white.contrast(gray)));
        assert_eq!(stacked(&[white.with_alpha(0.25)], 0.2).g, 0.4);
    }

    fn every_tint() -> Vec<u32> {
        let steps = [0x00, 0x33, 0x66, 0x99, 0xCC, 0xFF];
        let mut tints = vec![GLASS_TINT_RGB, 0x64748B, 0x8C8C8C, 0x8D8D8D, 0x1A2A4A];
        for r in steps {
            for g in steps {
                tints.extend(steps.map(|b| r << 16 | g << 8 | b));
            }
        }
        tints
    }

    /// The desktop breathes through the settings. They are no opaque slab.
    #[test]
    fn the_name_of_a_color_can_be_read_on_it() {
        let is_dark = |rgb| ColorRgba::hex(rgb, 1.0).best_ink().luminance() < 0.5;
        for rgb in [0xFFFFFF, 0xFFFF00, 0x30D158, 0x0A84FF] {
            assert!(is_dark(rgb), "{rgb:06X}");
        }
        for rgb in [0x000000, 0x0000FF, 0x7A1F2B, 0x121218] {
            assert!(!is_dark(rgb), "{rgb:06X}");
        }
        let steps = [0x00, 0x33, 0x66, 0x99, 0xCC, 0xFF];
        for red in steps {
            for green in steps {
                for blue in steps {
                    let color = ColorRgba::hex(red << 16 | green << 8 | blue, 1.0);
                    let contrast = color.best_ink().contrast(color);
                    assert!(contrast >= 4.0, "{color:?}: {contrast}");
                }
            }
        }
    }

    #[test]
    fn dialogs_are_smoked_glass() {
        assert!((12.0..=14.0).contains(&DIALOG_BLUR));
        for rgb in every_tint() {
            let (pane, ink) = style(rgb, 0.06, TextColorMode::Auto).dialog();
            assert!((0.66..=0.70).contains(&pane.a), "#{rgb:06X}: {}", pane.a);
            let through = |desktop| stacked(&[pane], desktop).luminance();
            assert!(through(1.0) - through(0.0) >= 0.299, "#{rgb:06X}");
            assert_eq!(ink.shadow(1.0).a, 0.0, "it needs no outline");
        }
    }

    /// A window full of text has to be readable with every tint that the user can
    /// choose in it, on each of its layers, whatever lies behind.
    #[test]
    fn dialogs_are_readable_with_every_tint() {
        for rgb in every_tint() {
            for mode in [
                TextColorMode::Auto,
                TextColorMode::Dark,
                TextColorMode::Light,
            ] {
                let (pane, ink) = style(rgb, 0.06, mode).dialog();
                let Layers {
                    sidebar,
                    card,
                    plate,
                    well,
                    wash,
                    ..
                } = Layers::of(&ink);
                let films = |films: &[ColorRgba]| [&[pane], films].concat();
                let titles = [
                    films(&[]),
                    films(&[sidebar.fill]),
                    films(&[sidebar.fill, wash]),
                    films(&[sidebar.fill, plate.fill]),
                    films(&[card.fill]),
                    films(&[card.fill, plate.fill]),
                    films(&[card.fill, well.fill]),
                    films(&[card.fill, well.fill, wash]),
                    films(&[card.fill, well.fill, plate.fill]),
                ];
                let notes = [
                    films(&[]),
                    films(&[sidebar.fill]),
                    films(&[card.fill]),
                    films(&[card.fill, well.fill]),
                ];
                // The worst case is a desktop that is white, or black, everywhere.
                for desktop in [0.0, 0.25, 0.5, 0.75, 1.0] {
                    let check = |films: &[ColorRgba], ink, wanted| {
                        let contrast = contrast_on(films, ink, desktop);
                        let place = &films[1..];
                        assert!(
                            contrast >= wanted,
                            "#{rgb:06X} on {desktop}: {contrast} on {place:?}"
                        );
                    };
                    for place in &titles {
                        check(place, ink.primary, 4.5);
                    }
                    for place in &notes {
                        check(place, ink.secondary, 4.5);
                    }
                    // Something in between, like most windows and photos.
                    if (0.25..=0.75).contains(&desktop) {
                        check(&films(&[card.fill]), ink.primary, 6.5);
                    }
                }
            }
        }
    }

    /// The window shows which tint was chosen.
    #[test]
    fn dialogs_keep_the_hue_of_the_tint() {
        let pane = |rgb| style(rgb, 0.2, TextColorMode::Auto).dialog().0;
        let near = |color: ColorRgba, rgb: u32| {
            let wanted = ColorRgba::hex(rgb, 1.0);
            let off = (color.r - wanted.r).abs() + (color.g - wanted.g).abs();
            off + (color.b - wanted.b).abs() < 0.01
        };
        for rgb in [GLASS_TINT_RGB, 0xFFFFFF, 0x101016] {
            assert!(near(pane(rgb), rgb), "{:?}", pane(rgb));
        }
        let (midnight, forest, wine) = (pane(0x1A2A4A), pane(0x1C3A30), pane(0x40202C));
        assert!(midnight.b > midnight.r + 0.08);
        assert!(forest.g > forest.r + 0.04);
        assert!(wine.r > wine.g + 0.05);
    }

    /// Light and shade make the layers of a dialog, but no color does.
    #[test]
    fn the_layers_of_a_dialog_are_restrained() {
        let (white, black) = (0xFFFFFF, 0x000000);
        let (smoke, frost) = (Layers::of(&Ink::LIGHT), Layers::of(&Ink::DARK));
        assert_ne!(smoke, frost);
        assert_eq!(smoke.sidebar.line, ColorRgba::hex(white, 0.14));
        assert_eq!(frost.sidebar.line, ColorRgba::hex(black, 0.08));
        assert_eq!(smoke.rim, ColorRgba::hex(white, 0.65));
        assert_eq!(frost.rim, ColorRgba::hex(black, 0.35));
        for (layers, desktop) in [(smoke, 0.1), (frost, 0.9)] {
            let Layers {
                sidebar,
                card,
                plate,
                well,
                wash,
                rim,
            } = layers;
            for layer in [sidebar, card, plate, well] {
                assert!(layer.line.a <= 0.16, "a line, but no outline: {layer:?}");
                for color in [layer.fill, layer.line] {
                    assert!(color.r == color.g && color.g == color.b, "{color:?}");
                }
            }
            assert!(rim.r == rim.g && rim.g == rim.b);
            // All that lies on the glass catches light. What is cut into it does not.
            for layer in [sidebar, card, plate] {
                assert!(layer.gleam > 0.0);
            }
            assert_eq!(well.gleam, 0.0);
            let base = stacked(&[sidebar.fill], desktop).r;
            let lift = |film: ColorRgba| (stacked(&[sidebar.fill, film], desktop).r - base).abs();
            assert!(lift(plate.fill) > lift(wash), "the pointer is quieter");
            assert!(lift(wash) > 0.02, "but it can be seen");
        }
    }

    /// White glass is gray above a black window. What lies on it is brighter there, and
    /// a bit darker above a white one, so it can be seen on both.
    #[test]
    fn frosted_layers_can_be_seen_on_every_desktop() {
        let (pane, ink) = style(0xFFFFFF, 0.18, TextColorMode::Dark).dialog();
        let layers = Layers::of(&ink);
        for film in [layers.sidebar.fill, layers.card.fill] {
            let lift = |desktop| stacked(&[pane, film], desktop).r - stacked(&[pane], desktop).r;
            assert!(lift(0.0) > 0.08, "{}", lift(0.0));
            assert!((-0.05..-0.02).contains(&lift(1.0)), "{}", lift(1.0));
        }
    }

    /// No heavy charcoal outline: a soft shade is enough to carry the letters.
    #[test]
    fn outlines_are_soft() {
        assert_eq!(SYMBOL_SHADOW, 0.42);
        assert!(text_outline() < 0.60, "{}", text_outline());
        for (x, y, alpha) in TEXT_SHADOW {
            let limit = if x * y == 0.0 { 0.45 } else { 0.20 };
            assert!(alpha <= limit, "{x},{y}: {alpha}");
        }
    }

    /// What is off or empty is a shallow recess: a film with a faint inner edge.
    #[test]
    fn recesses_are_translucent() {
        assert_eq!(Ink::LIGHT.film, ColorRgba::hex(0xFFFFFF, 0.16));
        assert_eq!(Ink::LIGHT.film_edge, ColorRgba::hex(0x000000, 0.14));
        // Dark ink is for bright glass, where nobody would see a white film.
        assert_eq!(Ink::DARK.film, ColorRgba::hex(0x000000, 0.08));
        assert_eq!(Ink::DARK.film_edge, ColorRgba::hex(0x000000, 0.14));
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
