//! The symbols of the dock's own chrome, as Direct2D geometry.
//!
//! Every symbol is drawn with one pen in the color of the ink, so it follows the
//! theme and stays sharp at every DPI. There are no bitmaps, no icon font and no
//! emoji.
//!
//! The shapes use the syntax of SVG paths on a grid of 24 by 24 units, with
//! absolute commands only, and two more for common figures: `O` is a circle (center
//! and radius), `R` a rounded rectangle (left, top, width, height and radius).

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use windows::core::Result;
use windows::Win32::Foundation::E_INVALIDARG;
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_FIGURE_BEGIN_FILLED, D2D1_FIGURE_END_CLOSED, D2D1_FIGURE_END_OPEN, D2D_SIZE_F,
};
use windows::Win32::Graphics::Direct2D::{
    ID2D1Factory, ID2D1GeometrySink, ID2D1PathGeometry, D2D1_ARC_SEGMENT, D2D1_ARC_SIZE_LARGE,
    D2D1_ARC_SIZE_SMALL, D2D1_SWEEP_DIRECTION_CLOCKWISE, D2D1_SWEEP_DIRECTION_COUNTER_CLOCKWISE,
};
use windows_numerics::Vector2;

/// Width and height of the grid that the shapes are drawn on.
pub const GRID: f32 = 24.0;

pub use crate::core::symbol::Symbol;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Pen {
    Line,
    /// A line that is there, but not lit: a signal that is too weak.
    Dim,
    Fill,
}

/// Opacity of `Pen::Dim`, relative to the ink.
pub const DIM: f32 = 0.35;

type Part = (Pen, &'static str);

const SPEAKER: Part = (
    Pen::Line,
    "M 3.3 9.6 H 6.7 L 11.3 5.6 V 18.4 L 6.7 14.4 H 3.3 Z",
);
const WAVES: [&str; 3] = [
    "M 14.4 9.7 A 3.6 3.6 0 0 1 14.4 14.3",
    "M 16.6 7.9 A 6.4 6.4 0 0 1 16.6 16.1",
    "M 18.8 6.1 A 9.2 9.2 0 0 1 18.8 17.9",
];
const WIFI_DOT: &str = "O 12 17.9 1.25";
const ARCS: [&str; 3] = [
    "M 9.03 14.83 A 4.2 4.2 0 0 1 14.97 14.83",
    "M 6.2 12 A 8.2 8.2 0 0 1 17.8 12",
    "M 3.37 9.17 A 12.2 12.2 0 0 1 20.63 9.17",
];
/// What is off has a gap for the slash.
const ARCS_CUT: &str = "M 9.03 14.83 A 4.2 4.2 0 0 1 11.39 13.65 \
                        M 6.2 12 A 8.2 8.2 0 0 1 8.25 10.51 \
                        M 11.86 9.6 A 8.2 8.2 0 0 1 17.8 12 \
                        M 3.37 9.17 A 12.2 12.2 0 0 1 5.33 7.59 \
                        M 8.4 6.14 A 12.2 12.2 0 0 1 20.63 9.17";
const BLUETOOTH: &str = "M 7 7.5 L 17 16.5 L 12 21 V 3 L 17 7.5 L 7 16.5";
/// The slash takes the place of one of its lines.
const BLUETOOTH_CUT: &str = "M 15.55 17.81 L 12 21 V 14.26 M 12 9.74 V 3 L 17 7.5 L 13.19 10.93 \
                             M 10.81 13.07 L 7 16.5";
const MICROPHONE: &str = "R 8.7 2.8 6.6 11.4 3.3 M 5.3 11 A 6.7 6.7 0 0 0 18.7 11 \
                          M 12 17.7 V 21 M 8.6 21 H 15.4";
const MICROPHONE_CUT: &str = "M 8.7 6.5 V 6.1 A 3.3 3.3 0 0 1 15.3 6.1 V 10.9 \
                              A 3.3 3.3 0 0 1 14.86 12.55 M 8.7 10.9 A 3.3 3.3 0 0 0 12 14.2 \
                              M 18.7 11 A 6.7 6.7 0 0 1 17.28 15.12 \
                              M 5.3 11 A 6.7 6.7 0 0 0 14.94 17.02 \
                              M 12 17.7 V 21 M 8.6 21 H 15.4";
/// Both edges of the eye and its iris, without the place of the slash.
const EYE_CUT: &str = "M 3 12 A 9.88 9.88 0 0 1 6.02 8.22 M 8.9 6.7 A 9.88 9.88 0 0 1 21 12 \
                       A 9.88 9.88 0 0 1 17.98 15.78 M 15.1 17.3 A 9.88 9.88 0 0 1 3 12 \
                       M 11.37 9.17 A 2.9 2.9 0 0 1 14.83 12.63 \
                       M 12.63 14.83 A 2.9 2.9 0 0 1 9.17 11.37";
const SLASH: Part = (Pen::Line, "M 4.2 4.2 L 19.8 19.8");
/// Two displays side by side, and a window on each of them.
const DISPLAYS: [&str; 2] = [
    "R 2.4 6.2 8.5 7.4 1.7 M 6.65 13.6 V 17 M 4.5 17 H 8.8",
    "R 13.1 6.2 8.5 7.4 1.7 M 17.35 13.6 V 17 M 15.2 17 H 19.5",
];
const SCREENS: [&str; 2] = ["R 4.35 8.3 4.6 3.2 0.7", "R 15.05 8.3 4.6 3.2 0.7"];

/// The first `level` of `steps` are lit, the others only hinted at.
fn meter(first: Part, steps: [&'static str; 3], level: u8) -> Vec<Part> {
    let pen = |index: usize| {
        if index < usize::from(level) {
            Pen::Line
        } else {
            Pen::Dim
        }
    };
    let steps = steps.into_iter().enumerate();
    std::iter::once(first)
        .chain(steps.map(|(index, step)| (pen(index), step)))
        .collect()
}

impl Symbol {
    fn parts(self) -> Vec<Part> {
        use Pen::{Dim, Fill, Line};
        match self {
            Self::Launcher => vec![(
                Line,
                "R 3.4 3.4 7.2 7.2 2.2 R 13.4 3.4 7.2 7.2 2.2 \
                 R 3.4 13.4 7.2 7.2 2.2 R 13.4 13.4 7.2 7.2 2.2",
            )],
            Self::Wifi(level) => meter((Fill, WIFI_DOT), ARCS, level),
            Self::WifiOff => vec![(Fill, WIFI_DOT), (Line, ARCS_CUT), SLASH],
            Self::Bluetooth => vec![(Line, BLUETOOTH)],
            Self::BluetoothOff => vec![(Line, BLUETOOTH_CUT), SLASH],
            Self::Volume(level) => meter(SPEAKER, WAVES, level),
            Self::VolumeMuted => vec![SPEAKER, (Line, "M 15.2 9.4 L 20.4 14.6 M 20.4 9.4 L 15.2 14.6")],
            Self::Brightness => vec![(
                Line,
                "O 12 12 4 M 12 2.8 V 4.8 M 12 19.2 V 21.2 M 2.8 12 H 4.8 M 19.2 12 H 21.2 \
                 M 5.5 5.5 L 6.9 6.9 M 17.1 17.1 L 18.5 18.5 M 18.5 5.5 L 17.1 6.9 \
                 M 6.9 17.1 L 5.5 18.5",
            )],
            Self::Battery => vec![(Line, "R 2.5 7.5 16.5 9 2.8 M 21.6 10.8 V 13.2")],
            Self::Bolt => vec![(Fill, "M 13.2 3 L 6.4 13.2 H 11.2 L 10.4 21 L 17.6 10.4 H 12.6 Z")],
            Self::Leaf => vec![(
                Line,
                "M 6.4 17.6 V 12 A 7.6 7.6 0 0 1 14 4.4 H 19.6 V 10 A 7.6 7.6 0 0 1 12 17.6 Z \
                 M 3.6 20.4 L 13.2 10.8",
            )],
            Self::LeafBadge => vec![
                (Fill, "M 6.4 17.6 V 12 A 7.6 7.6 0 0 1 14 4.4 H 19.6 V 10 A 7.6 7.6 0 0 1 12 17.6 Z"),
                (Line, "M 3.6 20.4 L 8 16"),
            ],
            Self::Sliders => vec![(
                Line,
                "M 3.2 7.4 H 12.6 O 15.4 7.4 2.8 M 18.2 7.4 H 20.8 \
                 M 3.2 16.6 H 5.8 O 8.6 16.6 2.8 M 11.4 16.6 H 20.8",
            )],
            Self::Screenshot => vec![(
                Line,
                "M 3.5 8 V 6.3 A 2.8 2.8 0 0 1 6.3 3.5 H 8 \
                 M 16 3.5 H 17.7 A 2.8 2.8 0 0 1 20.5 6.3 V 8 \
                 M 20.5 16 V 17.7 A 2.8 2.8 0 0 1 17.7 20.5 H 16 \
                 M 8 20.5 H 6.3 A 2.8 2.8 0 0 1 3.5 17.7 V 16 O 12 12 3.2",
            )],
            Self::Settings => vec![(
                Line,
                "M 10.3 4.9 L 10.61 2.7 A 9.4 9.4 0 0 1 13.39 2.7 L 13.7 4.9 \
                 A 7.3 7.3 0 0 1 15.82 5.78 L 17.59 4.45 A 9.4 9.4 0 0 1 19.55 6.41 L 18.22 8.18 \
                 A 7.3 7.3 0 0 1 19.1 10.3 L 21.3 10.61 A 9.4 9.4 0 0 1 21.3 13.39 L 19.1 13.7 \
                 A 7.3 7.3 0 0 1 18.22 15.82 L 19.55 17.59 A 9.4 9.4 0 0 1 17.59 19.55 L 15.82 18.22 \
                 A 7.3 7.3 0 0 1 13.7 19.1 L 13.39 21.3 A 9.4 9.4 0 0 1 10.61 21.3 L 10.3 19.1 \
                 A 7.3 7.3 0 0 1 8.18 18.22 L 6.41 19.55 A 9.4 9.4 0 0 1 4.45 17.59 L 5.78 15.82 \
                 A 7.3 7.3 0 0 1 4.9 13.7 L 2.7 13.39 A 9.4 9.4 0 0 1 2.7 10.61 L 4.9 10.3 \
                 A 7.3 7.3 0 0 1 5.78 8.18 L 4.45 6.41 A 9.4 9.4 0 0 1 6.41 4.45 L 8.18 5.78 \
                 A 7.3 7.3 0 0 1 10.3 4.9 Z O 12 12 2.9",
            )],
            Self::KeepAwake => vec![(
                Line,
                "M 4.2 9.8 H 16.4 V 15 A 4.8 4.8 0 0 1 11.6 19.8 H 9 A 4.8 4.8 0 0 1 4.2 15 Z \
                 M 16.4 11.4 H 17.8 A 2.7 2.7 0 0 1 17.8 16.8 H 16.1 M 8.2 3.6 V 6.4 M 12.4 3.6 V 6.4",
            )],
            Self::Lock => vec![(
                Line,
                "R 4.8 10.6 14.4 10 2.8 M 8 10.6 V 7.4 A 4 4 0 0 1 16 7.4 V 10.6 M 12 14.6 V 16.6",
            )],
            Self::Sleep => vec![(
                Line,
                "M 4 10 H 12 L 4 19.6 H 12 M 14.6 4.4 H 20 L 14.6 11 H 20",
            )],
            Self::SignOut => vec![(
                Line,
                "M 10.5 4.5 H 7.3 A 2.8 2.8 0 0 0 4.5 7.3 V 16.7 A 2.8 2.8 0 0 0 7.3 19.5 H 10.5 \
                 M 10.4 12 H 19.8 M 16 8 L 20 12 L 16 16",
            )],
            Self::Restart => vec![(
                Line,
                "M 19.4 14.6 A 7.9 7.9 0 1 1 17.5 6.3 L 20.6 9.2 M 20.6 4.6 V 9.2 H 16",
            )],
            Self::ShutDown => vec![(
                Line,
                "M 12 3.2 V 11.4 M 7.3 6.2 A 7.8 7.8 0 1 0 16.7 6.2",
            )],
            Self::Chevron => vec![(Line, "M 9.4 6.4 L 15 12 L 9.4 17.6")],
            Self::ChevronLeft => vec![(Line, "M 14.6 6.4 L 9 12 L 14.6 17.6")],
            Self::Back => vec![(Line, "M 19.4 12 H 4.6 M 10.8 5.8 L 4.6 12 L 10.8 18.2")],
            Self::Bell => vec![(
                Line,
                "M 12 2.9 V 4.6 M 6 17.2 V 10.6 A 6 6 0 0 1 18 10.6 V 17.2 M 4.2 17.2 H 19.8 \
                 M 9.8 20.2 A 2.5 2.5 0 0 0 14.2 20.2",
            )],
            Self::ChevronUp => vec![(Line, "M 5.2 15.2 L 12 8.4 L 18.8 15.2")],
            Self::Search => vec![(Line, "O 10.8 10.8 6.8 M 15.8 15.8 L 20.6 20.6")],
            Self::Check => vec![(Line, "M 4.2 12.8 L 9.4 18 L 19.8 6.4")],
            Self::Play => vec![(Fill, "M 8 5.2 L 18.8 12 L 8 18.8 Z")],
            Self::Pause => vec![(Fill, "R 6.8 5.4 3.6 13.2 1.2 R 13.6 5.4 3.6 13.2 1.2")],
            Self::Previous => vec![
                (Fill, "M 18.4 6 L 9.2 12 L 18.4 18 Z"),
                (Line, "M 6.2 6.4 V 17.6"),
            ],
            Self::Next => vec![
                (Fill, "M 5.6 6 L 14.8 12 L 5.6 18 Z"),
                (Line, "M 17.8 6.4 V 17.6"),
            ],
            Self::Music => vec![(
                Line,
                "M 9.4 17.6 V 6 L 19.4 4 V 15.6 O 6.9 17.6 2.5 O 16.9 15.6 2.5",
            )],
            Self::Calculator => vec![(
                Line,
                "R 5 3 14 18 2.8 M 8.6 7.4 H 15.4 M 8.6 12 H 9.4 M 14.6 12 H 15.4 \
                 M 8.6 16.6 H 9.4 M 14.6 16.6 H 15.4",
            )],
            Self::Globe => vec![(
                Line,
                "O 12 12 9 M 3 12 H 21 M 12 3 A 12.6 12.6 0 0 1 12 21 \
                 A 12.6 12.6 0 0 1 12 3",
            )],
            Self::Dock => vec![
                (Line, "R 2.8 7.4 18.4 9.2 3.4"),
                (Fill, "O 8 12 1.3 O 12 12 1.3 O 16 12 1.3"),
            ],
            Self::Project => vec![(
                Line,
                "R 2.4 9 13 8.6 2.1 M 8.9 17.6 V 20.6 M 5.9 20.6 H 11.9 \
                 M 8.4 5.8 A 2.1 2.1 0 0 1 10.5 3.7 H 19.5 A 2.1 2.1 0 0 1 21.6 5.8 \
                 V 11 A 2.1 2.1 0 0 1 19.5 13.1 H 18.8",
            )],
            Self::PcScreen => vec![
                (Line, DISPLAYS[0]),
                (Fill, SCREENS[0]),
                (Dim, DISPLAYS[1]),
            ],
            Self::Duplicate => vec![
                (Line, DISPLAYS[0]),
                (Fill, SCREENS[0]),
                (Line, DISPLAYS[1]),
                (Fill, SCREENS[1]),
            ],
            // One window that goes on from the first display to the second.
            Self::Extend => vec![
                (Line, DISPLAYS[0]),
                (Fill, "M 10.9 8.3 V 11.5 H 6.3 A 0.7 0.7 0 0 1 5.6 10.8 V 9 A 0.7 0.7 0 0 1 6.3 8.3 Z"),
                (Line, DISPLAYS[1]),
                (Fill, "M 13.1 8.3 H 17.7 A 0.7 0.7 0 0 1 18.4 9 V 10.8 A 0.7 0.7 0 0 1 17.7 11.5 H 13.1 Z"),
            ],
            Self::SecondScreen => vec![
                (Dim, DISPLAYS[0]),
                (Line, DISPLAYS[1]),
                (Fill, SCREENS[1]),
            ],
            Self::Speaker => vec![
                (Line, "R 6 2.8 12 18.4 2.8 O 12 14.6 3.3"),
                (Fill, "O 12 7 0.9"),
            ],
            Self::Headphones => vec![(
                Line,
                "M 4.8 13.6 V 11.6 A 7.2 7.2 0 0 1 19.2 11.6 V 13.6 \
                 R 3 13.4 4.4 6.8 1.9 R 16.6 13.4 4.4 6.8 1.9",
            )],
            Self::Monitor => vec![(
                Line,
                "R 2.8 4 18.4 12.2 2.4 M 12 16.2 V 19.8 M 8.2 19.8 H 15.8",
            )],
            Self::Mouse => vec![(Line, "R 6.8 2.9 10.4 18.2 5.2 M 12 6.8 V 9.8")],
            Self::Keyboard => vec![(
                Line,
                "R 2.4 5.8 19.2 12.4 2.6 M 6.4 10 H 6.6 M 10.1 10 H 10.3 M 13.8 10 H 14 \
                 M 17.4 10 H 17.6 M 8.4 14.2 H 15.6",
            )],
            Self::Gamepad => vec![(
                Line,
                "M 7.8 6.6 H 16.2 A 4.9 4.9 0 0 1 21 10.8 L 21.55 14.9 A 2.7 2.7 0 0 1 16.75 17 \
                 L 15.3 15.1 H 8.7 L 7.25 17 A 2.7 2.7 0 0 1 2.45 14.9 L 3 10.8 \
                 A 4.9 4.9 0 0 1 7.8 6.6 Z M 8.5 9.3 V 12.3 M 7 10.8 H 10 M 14.5 10.8 H 14.7 \
                 M 17.1 10.8 H 17.3",
            )],
            Self::Phone => vec![(Line, "R 6.6 2.6 10.8 18.8 2.8 M 10.8 18 H 13.2")],
            Self::Laptop => vec![(Line, "R 4.4 4.8 15.2 10.6 2.2 M 2.4 19.2 H 21.6")],
            Self::Microphone => vec![(Line, MICROPHONE)],
            Self::MicrophoneMuted => vec![(Line, MICROPHONE_CUT), SLASH],
            Self::Eye => vec![(
                Line,
                "M 3 12 A 9.88 9.88 0 0 1 21 12 A 9.88 9.88 0 0 1 3 12 Z O 12 12 2.9",
            )],
            Self::EyeOff => vec![(Line, EYE_CUT), SLASH],
            Self::Drop => vec![(
                Line,
                "M 12 3 L 17.24 11.28 A 6.2 6.2 0 1 1 6.76 11.28 Z",
            )],
            Self::Hotspot => vec![
                (
                    Line,
                    "M 8.2 8.2 A 5.4 5.4 0 0 0 8.2 15.8 M 15.8 8.2 \
                     A 5.4 5.4 0 0 1 15.8 15.8 M 5.4 5.4 \
                     A 9.34 9.34 0 0 0 5.4 18.6 M 18.6 5.4 \
                     A 9.34 9.34 0 0 1 18.6 18.6",
                ),
                (Fill, "O 12 12 1.7"),
            ],
            Self::Airplane => vec![(
                Line,
                "M 10.3 9 V 4.6 A 1.7 1.7 0 0 1 13.7 4.6 V 9 L 21 13.6 V 15.6 \
                 L 13.7 13.3 V 18 L 16 19.8 V 21.2 L 12 20 L 8 21.2 V 19.8 \
                 L 10.3 18 V 13.3 L 3 15.6 V 13.6 Z",
            )],
            Self::Shield => vec![(
                Line,
                "M 12 2.8 L 19.6 5.6 V 11.4 A 10.4 10.4 0 0 1 12 21.2 \
                 A 10.4 10.4 0 0 1 4.4 11.4 V 5.6 Z",
            )],
            Self::Key => vec![(
                Line,
                "O 7.9 16.1 4.4 M 11 13 L 19.8 4.2 M 16.4 7.6 L 19.2 10.4 \
                 M 13.2 10.8 L 15.2 12.8",
            )],
            Self::Ethernet => vec![(
                Line,
                "R 8.8 3 6.4 5.6 1.4 R 3 15.4 6.4 5.6 1.4 \
                 R 14.6 15.4 6.4 5.6 1.4 M 12 8.6 V 12 M 6.2 15.4 V 13.4 \
                 A 1.4 1.4 0 0 1 7.6 12 H 16.4 A 1.4 1.4 0 0 1 17.8 13.4 V 15.4",
            )],
            Self::Activity => vec![(
                Line,
                "R 2.8 4 18.4 16 2.8 M 6 12.4 H 8.4 L 10.4 8 L 13.6 16 \
                 L 15.6 12.4 H 18",
            )],
            Self::Cast => vec![
                (
                    Line,
                    "M 3 8.6 V 6.9 A 2.4 2.4 0 0 1 5.4 4.5 H 18.6 \
                     A 2.4 2.4 0 0 1 21 6.9 V 17.1 A 2.4 2.4 0 0 1 18.6 19.5 \
                     H 14.2 M 3 12 A 7.5 7.5 0 0 1 10.5 19.5 M 3 15.6 \
                     A 3.9 3.9 0 0 1 6.9 19.5",
                ),
                (Fill, "O 3.8 18.7 1.1"),
            ],
            Self::Printer => vec![(
                Line,
                "M 6.8 8.4 V 3.4 H 17.2 V 8.4 M 6.8 17.2 H 5.2 \
                 A 2.2 2.2 0 0 1 3 15 V 10.6 A 2.2 2.2 0 0 1 5.2 8.4 H 18.8 \
                 A 2.2 2.2 0 0 1 21 10.6 V 15 A 2.2 2.2 0 0 1 18.8 17.2 H 17.2 \
                 M 6.8 13.8 H 17.2 V 20.6 H 6.8 Z",
            )],
            Self::Camera => vec![(
                Line,
                "M 8.2 6.8 L 9.6 4.6 H 14.4 L 15.8 6.8 H 18.4 \
                 A 2.6 2.6 0 0 1 21 9.4 V 16.8 A 2.6 2.6 0 0 1 18.4 19.4 H 5.6 \
                 A 2.6 2.6 0 0 1 3 16.8 V 9.4 A 2.6 2.6 0 0 1 5.6 6.8 Z \
                 O 12 13 3.5",
            )],
            Self::Touchpad => vec![(Line, "R 2.8 4.6 18.4 14.8 2.6 M 2.8 15 H 21.2 M 12 15 V 19.4")],
            Self::Pen => vec![(
                Line,
                "M 4 20 L 5.2 15.2 L 16.2 4.2 A 2.2 2.2 0 0 1 19.3 4.2 \
                 L 19.8 4.7 A 2.2 2.2 0 0 1 19.8 7.8 L 8.8 18.8 Z M 13.8 6.6 \
                 L 17.4 10.2",
            )],
            Self::Usb => vec![(
                Line,
                "R 6.6 10 10.8 11.2 2.4 M 8.8 10 V 3.2 H 15.2 V 10 M 10.9 6.6 \
                 H 11.1 M 12.9 6.6 H 13.1",
            )],
            Self::Chip => vec![(
                Line,
                "R 6.2 6.2 11.6 11.6 2 R 9.9 9.9 4.2 4.2 0.8 M 9.4 2.8 V 6.2 \
                 M 14.6 2.8 V 6.2 M 9.4 17.8 V 21.2 M 14.6 17.8 V 21.2 \
                 M 2.8 9.4 H 6.2 M 2.8 14.6 H 6.2 M 17.8 9.4 H 21.2 M 17.8 14.6 \
                 H 21.2",
            )],
            Self::Focus => vec![
                (Line, "O 12 12 9 O 12 12 4.7"),
                (Fill, "O 12 12 1.4"),
            ],
            Self::Drive => vec![
                (
                    Line,
                    "R 2.8 12.4 18.4 7 2.2 M 3.4 13 L 6.1 5.9 \
                     A 2.2 2.2 0 0 1 8.1 4.6 H 15.9 A 2.2 2.2 0 0 1 17.9 5.9 \
                     L 20.6 13",
                ),
                (Fill, "O 17 15.9 1.1"),
            ],
            Self::Panes => vec![(Line, "R 2.8 4 18.4 16 2.6 M 12 4 V 20 M 12 12 H 21.2")],
            Self::Wrench => vec![(
                Line,
                "M 17.6 3.9 A 5.2 5.2 0 0 0 10.9 10.8 L 4.3 17.4 \
                 A 1.63 1.63 0 0 0 6.6 19.7 L 13.2 13.1 \
                 A 5.2 5.2 0 0 0 20.1 6.4 L 16.8 9.7 L 14.3 7.2 Z",
            )],
            Self::History => vec![(
                Line,
                "M 4.4 8.3 A 8.4 8.4 0 1 1 3.7 13.2 M 3.6 4 V 8.4 H 8 M 12 7.6 \
                 V 12.4 L 15.2 14.2",
            )],
            Self::Eyedropper => vec![(
                Line,
                "M 11.31 9.36 L 5.34 15.34 A 2.35 2.35 0 0 0 8.66 18.66 L 14.64 12.69 \
                 M 5.34 18.66 L 3.78 20.22 M 9.3 7.35 L 16.65 14.7 \
                 M 10.85 8.9 L 15.66 4.1 A 3 3 0 0 1 19.9 8.34 L 15.1 13.15",
            )],
            Self::Pushpin(is_set) => vec![
                (
                    if is_set { Fill } else { Line },
                    "M 8.6 3.4 H 15.4 V 9.6 L 18.2 14 H 5.8 L 8.6 9.6 Z",
                ),
                (Line, "M 7.4 3.4 H 16.6 M 5.8 14 H 18.2 M 12 14 V 20.8"),
            ],
            Self::Clipboard => vec![(
                Line,
                "M 8.8 4.6 H 7.6 A 2.6 2.6 0 0 0 5 7.2 V 18.4 \
                 A 2.6 2.6 0 0 0 7.6 21 H 16.4 A 2.6 2.6 0 0 0 19 18.4 V 7.2 \
                 A 2.6 2.6 0 0 0 16.4 4.6 H 15.2 R 8.8 2.8 6.4 3.6 1.2 \
                 M 8.6 11.6 H 15.4 M 8.6 15.6 H 13",
            )],
            Self::Smiley => vec![
                (Line, "O 12 12 9 M 7.9 13.9 A 4.7 4.7 0 0 0 16.1 13.9"),
                (Fill, "O 9 9.7 1.15 O 15 9.7 1.15"),
            ],
            Self::Kaomoji => vec![(
                Line,
                "M 6 4.6 A 11.6 11.6 0 0 0 6 19.4 M 18 4.6 A 11.6 11.6 0 0 1 18 19.4 \
                 M 7.5 11.4 L 9.2 9.4 L 10.9 11.4 M 13.1 11.4 L 14.8 9.4 L 16.5 11.4 \
                 M 10 14.6 A 2.9 2.9 0 0 0 14 14.6",
            )],
            Self::Omega => vec![(
                Line,
                "M 4.4 19.8 H 9.4 V 17.5 A 7.3 7.3 0 1 1 14.6 17.5 V 19.8 H 19.6",
            )],
            Self::ArrowOut => vec![(Line, "M 6.6 17.4 L 17.4 6.6 M 8.6 6.6 H 17.4 V 15.4")],
            Self::Info => vec![
                (Line, "O 12 12 9 M 12 11.2 V 16.4"),
                (Fill, "O 12 7.9 1.15"),
            ],
            Self::Update => vec![(
                Line,
                "M 4.2 10.6 A 8 8 0 0 1 18.6 7.6 M 18.9 3.4 V 7.8 H 14.5 \
                 M 19.8 13.4 A 8 8 0 0 1 5.4 16.4 M 5.1 20.6 V 16.2 H 9.5",
            )],
            Self::List => vec![
                (Line, "M 9 6 H 20.4 M 9 12 H 20.4 M 9 18 H 20.4"),
                (Fill, "O 4.7 6 1.4 O 4.7 12 1.4 O 4.7 18 1.4"),
            ],
            Self::Blocks => vec![(
                Line,
                "R 3.4 3.4 7.2 7.2 2 R 3.4 13.4 7.2 7.2 2 R 13.4 13.4 7.2 7.2 2 \
                 M 17 3.6 V 10.4 M 13.6 7 H 20.4",
            )],
            Self::Brush => vec![(
                Line,
                "M 9.6 12.4 L 17.9 3.9 A 1.77 1.77 0 0 1 20.4 6.4 L 11.9 14.7 \
                 M 9.6 12.4 A 3.9 3.9 0 0 0 5.2 16.6 A 3.6 3.6 0 0 1 3.2 19.8 \
                 A 6.8 6.8 0 0 0 8 20.9 A 4 4 0 0 0 11.9 14.7 Z",
            )],
            Self::Picture => vec![(
                Line,
                "R 2.8 4.2 18.4 15.6 2.8 O 8.2 9.4 1.7 M 4 18.4 L 9 13.4 \
                 L 11.8 15.8 L 16 11.6 L 20.8 16.2",
            )],
            Self::Letters => vec![(
                Line,
                "M 2.8 18.4 L 7.6 5.8 L 12.4 18.4 M 4.4 14.2 H 10.8 \
                 O 17.4 15.3 3.1 M 20.5 11.8 V 18.4",
            )],
            Self::User => vec![(Line, "O 12 7.8 4.3 M 4.2 20.6 A 8 8 0 0 1 19.8 20.6")],
            Self::Mail => vec![(Line, "R 2.8 5 18.4 14 2.6 M 3.8 7 L 12 13.2 L 20.2 7")],
            Self::Clock => vec![(Line, "O 12 12 9 M 12 6.8 V 12.2 L 15.6 14.4")],
            Self::Person => vec![
                (
                    Line,
                    "O 12 12 9 M 7.6 10 L 12 11 L 16.4 10 M 12 11 V 13.4 \
                     L 9.7 17.4 M 12 13.4 L 14.3 17.4",
                ),
                (Fill, "O 12 7.3 1.35"),
            ],
            Self::Pointer => vec![(Line, "M 5 4 L 19.6 10.2 L 13.2 13.2 L 10.2 19.6 Z")],
            Self::Contrast => vec![
                (Line, "O 12 12 9"),
                (Fill, "M 12 3 A 9 9 0 0 1 12 21 Z"),
            ],
            Self::Captions => vec![(
                Line,
                "R 2.8 4.8 18.4 14.4 2.8 M 6.6 15.2 H 11.4 M 14.2 15.2 H 17.4 \
                 M 6.6 11.4 H 8.4 M 11.2 11.4 H 17.4",
            )],
            Self::Pin => vec![(
                Line,
                "M 12 21.2 L 6.4 13.6 A 7 7 0 1 1 17.6 13.6 Z O 12 9.4 2.5",
            )],
            Self::Terminal => vec![(
                Line,
                "R 2.8 4 18.4 16 2.8 M 7 9 L 10.2 12 L 7 15 M 12.6 15.4 H 17",
            )],
            Self::Folder => vec![(
                Line,
                "M 3 17 V 7.2 A 2.4 2.4 0 0 1 5.4 4.8 H 8.9 L 11.2 7.2 H 18.6 \
                 A 2.4 2.4 0 0 1 21 9.6 V 17 A 2.4 2.4 0 0 1 18.6 19.4 H 5.4 \
                 A 2.4 2.4 0 0 1 3 17 Z",
            )],
            Self::File => vec![(
                Line,
                "M 13.4 2.8 H 7.4 A 2.4 2.4 0 0 0 5 5.2 V 18.8 \
                 A 2.4 2.4 0 0 0 7.4 21.2 H 16.6 A 2.4 2.4 0 0 0 19 18.8 V 8.4 \
                 Z M 13.4 2.8 V 8.4 H 19 M 8.8 12.8 H 15.2 M 8.8 16.6 H 13",
            )],
            Self::Copy => vec![(
                Line,
                "R 8.6 8.6 12 12 2.6 M 5.4 15.4 A 2.4 2.4 0 0 1 3.4 13 V 5.8 \
                 A 2.4 2.4 0 0 1 5.8 3.4 H 13 A 2.4 2.4 0 0 1 15.4 5.4",
            )],
            Self::Plus => vec![(Line, "M 12 4.8 V 19.2 M 4.8 12 H 19.2")],
            Self::Bin => vec![(
                Line,
                "M 3.8 6.6 H 20.2 M 9 6.4 V 4.8 A 1.8 1.8 0 0 1 10.8 3 H 13.2 \
                 A 1.8 1.8 0 0 1 15 4.8 V 6.4 M 5.8 6.8 L 6.8 18.8 \
                 A 2.4 2.4 0 0 0 9.2 21 H 14.8 A 2.4 2.4 0 0 0 17.2 18.8 \
                 L 18.2 6.8 M 10.2 10.8 V 16.6 M 13.8 10.8 V 16.6",
            )],
            Self::Moon => vec![(
                Line,
                "M 20 14.3 A 8.5 8.5 0 1 1 9.7 4 A 7.3 7.3 0 0 0 20 14.3 Z",
            )],
        }
    }
}

/// One step of a path, with absolute coordinates.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Step {
    Move(f32, f32),
    Line(f32, f32),
    Arc {
        rx: f32,
        ry: f32,
        large: bool,
        clockwise: bool,
        x: f32,
        y: f32,
    },
    Close,
}

/// Reads a path. `None` if it has a mistake.
fn parse(path: &str) -> Option<Vec<Step>> {
    let mut words = path.split_whitespace();
    let mut steps = Vec::new();
    let (mut x, mut y) = (0.0, 0.0);
    while let Some(command) = words.next() {
        let mut number = || words.next()?.parse::<f32>().ok();
        let arc = |r: f32, x: f32, y: f32| Step::Arc {
            rx: r,
            ry: r,
            large: false,
            clockwise: true,
            x,
            y,
        };
        match command {
            "M" => {
                (x, y) = (number()?, number()?);
                steps.push(Step::Move(x, y));
            }
            "L" => {
                (x, y) = (number()?, number()?);
                steps.push(Step::Line(x, y));
            }
            "H" => {
                x = number()?;
                steps.push(Step::Line(x, y));
            }
            "V" => {
                y = number()?;
                steps.push(Step::Line(x, y));
            }
            "A" => {
                let (rx, ry, _rotation) = (number()?, number()?, number()?);
                let (large, clockwise) = (number()? != 0.0, number()? != 0.0);
                (x, y) = (number()?, number()?);
                steps.push(Step::Arc {
                    rx,
                    ry,
                    large,
                    clockwise,
                    x,
                    y,
                });
            }
            "Z" => steps.push(Step::Close),
            "O" => {
                let (cx, cy, r) = (number()?, number()?, number()?);
                steps.extend([
                    Step::Move(cx - r, cy),
                    arc(r, cx + r, cy),
                    arc(r, cx - r, cy),
                    Step::Close,
                ]);
            }
            "R" => {
                let (left, top) = (number()?, number()?);
                let (right, bottom) = (left + number()?, top + number()?);
                let r = number()?;
                steps.extend([
                    Step::Move(left + r, top),
                    Step::Line(right - r, top),
                    arc(r, right, top + r),
                    Step::Line(right, bottom - r),
                    arc(r, right - r, bottom),
                    Step::Line(left + r, bottom),
                    arc(r, left, bottom - r),
                    Step::Line(left, top + r),
                    arc(r, left + r, top),
                    Step::Close,
                ]);
            }
            _ => return None,
        }
    }
    let starts_well = matches!(steps.first(), Some(Step::Move(..)));
    starts_well.then_some(steps)
}

/// Sends one path to Direct2D, which counts figures and not commands.
///
/// # Safety
/// The sink must be open.
unsafe fn trace(sink: &ID2D1GeometrySink, steps: &[Step]) {
    let point = |x: f32, y: f32| Vector2 { X: x, Y: y };
    let mut is_open = false;
    for step in steps {
        match *step {
            Step::Move(x, y) => {
                if is_open {
                    sink.EndFigure(D2D1_FIGURE_END_OPEN);
                }
                sink.BeginFigure(point(x, y), D2D1_FIGURE_BEGIN_FILLED);
                is_open = true;
            }
            Step::Line(x, y) => sink.AddLine(point(x, y)),
            Step::Arc {
                rx,
                ry,
                large,
                clockwise,
                x,
                y,
            } => sink.AddArc(&D2D1_ARC_SEGMENT {
                point: point(x, y),
                size: D2D_SIZE_F {
                    width: rx,
                    height: ry,
                },
                rotationAngle: 0.0,
                sweepDirection: if clockwise {
                    D2D1_SWEEP_DIRECTION_CLOCKWISE
                } else {
                    D2D1_SWEEP_DIRECTION_COUNTER_CLOCKWISE
                },
                arcSize: if large {
                    D2D1_ARC_SIZE_LARGE
                } else {
                    D2D1_ARC_SIZE_SMALL
                },
            }),
            Step::Close => {
                sink.EndFigure(D2D1_FIGURE_END_CLOSED);
                is_open = false;
            }
        }
    }
    if is_open {
        sink.EndFigure(D2D1_FIGURE_END_OPEN);
    }
}

/// A symbol that is ready to be drawn, in grid units: all parts for one pen are
/// one geometry.
pub struct Glyph {
    pub dim: Option<ID2D1PathGeometry>,
    pub line: Option<ID2D1PathGeometry>,
    pub fill: Option<ID2D1PathGeometry>,
    /// `line` and `fill` together. Their common shadow has the same strength
    /// everywhere, also where they touch.
    pub lit: ID2D1PathGeometry,
}

impl Glyph {
    fn new(factory: &ID2D1Factory, parts: &[Part]) -> Result<Self> {
        let geometry = |pens: &[Pen]| -> Result<ID2D1PathGeometry> {
            // SAFETY: the sink is open between `Open` and `Close`.
            unsafe {
                let geometry = factory.CreatePathGeometry()?;
                let sink = geometry.Open()?;
                for (_, path) in parts.iter().filter(|(pen, _)| pens.contains(pen)) {
                    trace(&sink, &parse(path).ok_or(E_INVALIDARG)?);
                }
                sink.Close()?;
                Ok(geometry)
            }
        };
        let only = |pen: Pen| {
            let is_used = parts.iter().any(|(used, _)| *used == pen);
            is_used.then(|| geometry(&[pen])).transpose()
        };
        Ok(Self {
            dim: only(Pen::Dim)?,
            line: only(Pen::Line)?,
            fill: only(Pen::Fill)?,
            lit: geometry(&[Pen::Line, Pen::Fill])?,
        })
    }
}

/// Creates each symbol when it is first drawn, and keeps it.
pub struct Glyphs {
    factory: ID2D1Factory,
    ready: RefCell<HashMap<Symbol, Rc<Glyph>>>,
}

impl Glyphs {
    pub fn new(factory: ID2D1Factory) -> Self {
        Self {
            factory,
            ready: RefCell::default(),
        }
    }

    pub fn get(&self, symbol: Symbol) -> Result<Rc<Glyph>> {
        if let Some(glyph) = self.ready.borrow().get(&symbol) {
            return Ok(glyph.clone());
        }
        let glyph = Rc::new(Glyph::new(&self.factory, &symbol.parts())?);
        self.ready.borrow_mut().insert(symbol, glyph.clone());
        Ok(glyph)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) const ALL: [Symbol; 109] = [
        Symbol::Launcher,
        Symbol::Wifi(0),
        Symbol::Wifi(1),
        Symbol::Wifi(2),
        Symbol::Wifi(3),
        Symbol::WifiOff,
        Symbol::Bluetooth,
        Symbol::BluetoothOff,
        Symbol::Volume(0),
        Symbol::Volume(1),
        Symbol::Volume(2),
        Symbol::Volume(3),
        Symbol::VolumeMuted,
        Symbol::Brightness,
        Symbol::Battery,
        Symbol::Bolt,
        Symbol::Leaf,
        Symbol::LeafBadge,
        Symbol::Sliders,
        Symbol::Screenshot,
        Symbol::Settings,
        Symbol::KeepAwake,
        Symbol::Lock,
        Symbol::Sleep,
        Symbol::SignOut,
        Symbol::Restart,
        Symbol::ShutDown,
        Symbol::Chevron,
        Symbol::ChevronLeft,
        Symbol::ChevronUp,
        Symbol::Back,
        Symbol::Bell,
        Symbol::Search,
        Symbol::Check,
        Symbol::Play,
        Symbol::Pause,
        Symbol::Previous,
        Symbol::Next,
        Symbol::Music,
        Symbol::Calculator,
        Symbol::Globe,
        Symbol::Dock,
        Symbol::Drop,
        Symbol::Project,
        Symbol::PcScreen,
        Symbol::Duplicate,
        Symbol::Extend,
        Symbol::SecondScreen,
        Symbol::Speaker,
        Symbol::Headphones,
        Symbol::Monitor,
        Symbol::Mouse,
        Symbol::Keyboard,
        Symbol::Gamepad,
        Symbol::Phone,
        Symbol::Laptop,
        Symbol::Microphone,
        Symbol::MicrophoneMuted,
        Symbol::Eye,
        Symbol::EyeOff,
        Symbol::Hotspot,
        Symbol::Airplane,
        Symbol::Shield,
        Symbol::Key,
        Symbol::Ethernet,
        Symbol::Activity,
        Symbol::Cast,
        Symbol::Printer,
        Symbol::Camera,
        Symbol::Touchpad,
        Symbol::Pen,
        Symbol::Usb,
        Symbol::Chip,
        Symbol::Focus,
        Symbol::Drive,
        Symbol::Panes,
        Symbol::Wrench,
        Symbol::History,
        Symbol::Clipboard,
        Symbol::Smiley,
        Symbol::Kaomoji,
        Symbol::Omega,
        Symbol::ArrowOut,
        Symbol::Eyedropper,
        Symbol::Pushpin(false),
        Symbol::Pushpin(true),
        Symbol::Info,
        Symbol::Update,
        Symbol::List,
        Symbol::Blocks,
        Symbol::Brush,
        Symbol::Picture,
        Symbol::Letters,
        Symbol::User,
        Symbol::Mail,
        Symbol::Clock,
        Symbol::Person,
        Symbol::Pointer,
        Symbol::Contrast,
        Symbol::Captions,
        Symbol::Pin,
        Symbol::Terminal,
        Symbol::Folder,
        Symbol::File,
        Symbol::Bin,
        Symbol::Moon,
        Symbol::Copy,
        Symbol::Plus,
        // Beyond the top of the scale.
        Symbol::Volume(9),
    ];

    #[test]
    fn paths_are_read_into_absolute_steps() {
        assert_eq!(
            parse("M 1 2 H 5 V 7 L 1 7 Z"),
            Some(vec![
                Step::Move(1.0, 2.0),
                Step::Line(5.0, 2.0),
                Step::Line(5.0, 7.0),
                Step::Line(1.0, 7.0),
                Step::Close,
            ])
        );
        let arc = parse("M 0 0 A 3 4 0 1 0 6 0").unwrap();
        assert_eq!(
            arc[1],
            Step::Arc {
                rx: 3.0,
                ry: 4.0,
                large: true,
                clockwise: false,
                x: 6.0,
                y: 0.0
            }
        );
        let after = parse("M 0 0 A 3 3 0 0 1 5 6 H 9").unwrap();
        assert_eq!(after[2], Step::Line(9.0, 6.0), "continues at its end");
        for wrong in [
            "",
            "M",
            "M 1",
            "M 1 x",
            "L 1 2",
            "M 1 2 C 1 2 3 4 5 6",
            "m 1 2",
        ] {
            assert_eq!(parse(wrong), None, "{wrong:?}");
        }
    }

    #[test]
    fn circles_and_rounded_rectangles_are_closed() {
        let circle = parse("O 10 10 4").unwrap();
        assert_eq!(circle[0], Step::Move(6.0, 10.0));
        assert_eq!(circle.last(), Some(&Step::Close));
        let rect = parse("R 2 3 10 6 2").unwrap();
        assert_eq!(rect[0], Step::Move(4.0, 3.0));
        assert_eq!(rect.last(), Some(&Step::Close));
        let arcs = |steps: &[Step]| {
            let arc = |step: &&Step| matches!(step, Step::Arc { .. });
            steps.iter().filter(arc).count()
        };
        assert_eq!((arcs(&circle), arcs(&rect)), (2, 4));
    }

    /// Every end point keeps room for half of the pen and its shadow.
    #[test]
    fn every_symbol_is_valid_and_stays_on_the_grid() {
        for symbol in ALL {
            let parts = symbol.parts();
            assert!(!parts.is_empty());
            for (_, path) in parts {
                let steps = parse(path).unwrap_or_else(|| panic!("{symbol:?}: {path}"));
                for step in steps {
                    let (x, y) = match step {
                        Step::Move(x, y) | Step::Line(x, y) | Step::Arc { x, y, .. } => (x, y),
                        Step::Close => continue,
                    };
                    let inside = 2.4..=GRID - 2.4;
                    assert!(
                        inside.contains(&x) && inside.contains(&y),
                        "{symbol:?} {step:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn meters_light_up_from_the_bottom() {
        let lit = |symbol: Symbol| {
            let parts = symbol.parts();
            let steps = parts[1..].iter().map(|(pen, _)| *pen == Pen::Line);
            steps.collect::<Vec<_>>()
        };
        for meter in [Symbol::Wifi, Symbol::Volume] {
            assert_eq!(lit(meter(0)), [false, false, false]);
            assert_eq!(lit(meter(1)), [true, false, false]);
            assert_eq!(lit(meter(2)), [true, true, false]);
            assert_eq!(lit(meter(3)), [true, true, true]);
            assert_eq!(lit(meter(9)), [true, true, true]);
        }
    }

    /// Otherwise "off" could not be told from "on". Nothing of it is dim, because only the
    /// slash would be left of it on white.
    #[test]
    fn switched_off_symbols_are_struck_through() {
        for (on, off) in [
            (Symbol::Wifi(3), Symbol::WifiOff),
            (Symbol::Bluetooth, Symbol::BluetoothOff),
            (Symbol::Microphone, Symbol::MicrophoneMuted),
            (Symbol::Eye, Symbol::EyeOff),
        ] {
            assert!(!on.parts().contains(&SLASH));
            let parts = off.parts();
            assert_eq!(parts.last(), Some(&SLASH));
            for (pen, path) in &parts[..parts.len() - 1] {
                assert_ne!(*pen, Pen::Dim, "{off:?}");
                // The slash is where both are equal. A gap keeps the lines apart from it.
                for step in parse(path).unwrap() {
                    if let Step::Move(x, y) | Step::Line(x, y) | Step::Arc { x, y, .. } = step {
                        assert!((x - y).abs() > 2.0, "{off:?} {step:?}");
                    }
                }
            }
        }
    }
}
