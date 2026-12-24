//! The page with the outputs and the volume of each app.

use crate::core::geometry::RectF;
use crate::core::mixer_state::{AppVolume, Output, OutputKind, Sounds};
use crate::ui::compositor::TextAlign;
use crate::ui::icons_vec::Symbol;
use crate::ui::painter::Painter;

use super::page::{row_parts, Note, Pointer, Row, Rows};
use super::{loudness, Control, REACH};

const OUTPUT: f32 = 44.0;
const APP: f32 = 54.0;
const TITLE: f32 = 24.0;
const HINT: f32 = 34.0;

/// What stands above the rows of a kind.
struct Title(&'static str);

impl Row<Control> for Title {
    fn height(&self, _: f32) -> f32 {
        TITLE
    }

    fn parts(&self, _: &RectF, _: f32) -> Vec<(Control, RectF)> {
        Vec::new()
    }

    fn draw(&self, painter: &mut Painter, row: &RectF, _: &Pointer) {
        let line = row.inset(9.0 * painter.s, 0.0);
        painter.caption(self.0, &line, TextAlign::Leading);
    }
}

/// Stands where a row would be.
struct Hint(&'static str);

impl Row<Control> for Hint {
    fn height(&self, _: f32) -> f32 {
        HINT
    }

    fn parts(&self, _: &RectF, _: f32) -> Vec<(Control, RectF)> {
        Vec::new()
    }

    fn draw(&self, painter: &mut Painter, row: &RectF, _: &Pointer) {
        let (line, color) = (row.inset(9.0 * painter.s, 0.0), painter.ink.quiet);
        painter.label(self.0, &line, TextAlign::Leading, color);
    }
}

struct OutputRow<'a>(&'a Output);

impl Row<Control> for OutputRow<'_> {
    fn height(&self, _: f32) -> f32 {
        OUTPUT
    }

    fn parts(&self, row: &RectF, _: f32) -> Vec<(Control, RectF)> {
        vec![(Control::Output(self.0.id), *row)]
    }

    fn draw(&self, painter: &mut Painter, row: &RectF, pointer: &Pointer) {
        let (output, s) = (self.0, painter.s);
        if let Some(is_pressed) = pointer.on(Control::Output(output.id)) {
            painter.highlight_row(row, is_pressed);
        }
        let end = if output.is_default { 34.0 } else { 8.0 };
        let parts = row_parts(row, end, s);
        let symbol = match output.kind {
            OutputKind::Speakers => Symbol::Speaker,
            OutputKind::Headphones => Symbol::Headphones,
            OutputKind::Display => Symbol::Monitor,
        };
        painter.row_badge(symbol, &parts.badge, output.is_default);
        let detail = Some(output.detail.as_str()).filter(|detail| !detail.is_empty());
        painter.row_text(&parts, &output.name, detail);
        if output.is_default {
            // Not only the color says which one it is.
            let square = painter.square(row.right() - 19.0 * s, row.center_y(), 16.0);
            let ink = painter.ink.primary;
            painter.canvas.symbol(Symbol::Check, &square, ink);
        }
    }
}

struct AppRow<'a>(&'a AppVolume);

struct AppParts {
    icon: RectF,
    name: RectF,
    value: RectF,
    track: RectF,
    /// Where a press moves the knob.
    slider: RectF,
    mute: RectF,
}

fn app_parts(row: &RectF, s: f32) -> AppParts {
    const ICON: f32 = 28.0;
    const TRACK: f32 = 6.0;
    const MUTE: f32 = 40.0;
    const VALUE: f32 = 40.0;
    let mute = RectF::new(row.right() - MUTE * s, row.y, MUTE * s, row.h);
    let (left, right) = (row.x + 46.0 * s, mute.x - 6.0 * s);
    let line = RectF::new(left, row.y + 8.0 * s, right - left, 17.0 * s);
    let track = RectF::new(left, row.y + 34.0 * s, right - left, TRACK * s);
    let (reach, top) = (REACH * s, line.bottom());
    AppParts {
        icon: RectF::new(
            row.x + 8.0 * s,
            row.center_y() - ICON / 2.0 * s,
            ICON * s,
            ICON * s,
        ),
        name: RectF::new(line.x, line.y, line.w - (VALUE + 4.0) * s, line.h),
        value: RectF::new(line.right() - VALUE * s, line.y, VALUE * s, line.h),
        track,
        slider: RectF::new(left - reach, top, track.w + 2.0 * reach, row.bottom() - top),
        mute,
    }
}

impl Row<Control> for AppRow<'_> {
    fn height(&self, _: f32) -> f32 {
        APP
    }

    fn parts(&self, row: &RectF, s: f32) -> Vec<(Control, RectF)> {
        let parts = app_parts(row, s);
        vec![
            (Control::AppMute(self.0.id), parts.mute),
            (Control::AppVolume(self.0.id), parts.slider),
        ]
    }

    fn draw(&self, painter: &mut Painter, row: &RectF, pointer: &Pointer) {
        let (app, s, ink) = (self.0, painter.s, painter.ink);
        let parts = app_parts(row, s);
        match &app.icon {
            Some(icon) => {
                let place = painter.canvas.on_pixels(&parts.icon);
                painter.canvas.icon(&icon.key, &app.name, &place, 1.0);
            }
            None => painter.row_badge(Symbol::Bell, &parts.icon, false),
        }
        painter.label(&app.name, &parts.name, TextAlign::Leading, ink.primary);
        let percent = format!("{:.0}%", app.level * 100.0);
        painter.caption(&percent, &parts.value, TextAlign::Trailing);
        let knob = pointer.knob(Control::AppVolume(app.id));
        painter.track(&parts.track, app.level, knob, !app.is_muted);
        let (x, y) = (parts.mute.center_x(), parts.mute.center_y());
        if let Some(is_pressed) = pointer.on(Control::AppMute(app.id)) {
            painter.highlight_circle(x, y, 30.0, is_pressed);
        }
        let square = painter.square(x, y, 19.0);
        let symbol = loudness(app.level, app.is_muted);
        painter.canvas.symbol(symbol, &square, ink.primary);
    }
}

pub(super) fn rows(sounds: &Sounds) -> Rows<'_> {
    let Some(outputs) = &sounds.outputs else {
        return Rows::new(); // Windows answers before the page is there.
    };
    if outputs.is_empty() {
        return vec![Box::new(Note::new(Symbol::Speaker, "No sound output"))];
    }
    let mut rows: Rows = vec![Box::new(Title("Output"))];
    rows.extend(
        outputs
            .iter()
            .map(|output| Box::new(OutputRow(output)) as _),
    );
    rows.push(Box::new(Title("Apps")));
    rows.extend(sounds.apps.iter().map(|app| Box::new(AppRow(app)) as _));
    if sounds.apps.is_empty() {
        rows.push(Box::new(Hint("No app plays sound right now")));
    }
    rows
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::core::mixer_state::IconSource;

    pub(crate) fn output(id: u32, is_default: bool) -> Output {
        Output {
            id,
            name: "Speakers".into(),
            detail: format!("Device {id}"),
            kind: OutputKind::Speakers,
            is_default,
        }
    }

    pub(crate) fn app(id: u32) -> AppVolume {
        AppVolume {
            id,
            name: format!("App {id}"),
            icon: Some(IconSource {
                key: format!("app{id}"),
                path: String::new(),
                aumid: None,
            }),
            level: 0.5,
            is_muted: false,
        }
    }

    pub(crate) fn sounds(outputs: u32, apps: u32) -> Sounds {
        Sounds {
            outputs: Some((0..outputs).map(|id| output(id, id == 0)).collect()),
            apps: (0..apps).map(app).collect(),
        }
    }

    fn controls(sounds: &Sounds) -> Vec<Control> {
        let row = RectF::new(6.0, 58.0, 336.0, 54.0);
        let rows = rows(sounds);
        let parts = rows.iter().flat_map(|r| r.parts(&row, 1.0));
        parts.map(|(control, _)| control).collect()
    }

    #[test]
    fn every_output_and_every_app_has_its_controls() {
        let expected = [
            Control::Output(0),
            Control::Output(1),
            Control::AppMute(0),
            Control::AppVolume(0),
            Control::AppMute(1),
            Control::AppVolume(1),
        ];
        assert_eq!(controls(&sounds(2, 2)), expected);
        assert_eq!(rows(&sounds(2, 2)).len(), 6, "with two titles");
        assert_eq!(controls(&sounds(1, 0)), [Control::Output(0)]);
        assert_eq!(
            rows(&sounds(1, 0)).len(),
            4,
            "a hint in the place of an app"
        );
        assert!(controls(&sounds(0, 0)).is_empty());
        assert!(rows(&Sounds::default()).is_empty(), "nobody has looked yet");
    }

    #[test]
    fn the_parts_of_an_app_do_not_overlap() {
        for s in [0.85, 1.0, 1.5] {
            let row = RectF::new(6.0, 58.0, 336.0 * s, APP * s);
            let parts = app_parts(&row, s);
            assert!(parts.icon.right() <= parts.slider.x + 0.01);
            assert!(parts.slider.right() <= parts.mute.x + 4.01 * s);
            assert!(parts.name.right() < parts.value.x);
            assert!(parts.name.bottom() <= parts.slider.y + 0.01);
            assert!(parts.slider.h >= 28.0 * s && parts.mute.w >= 28.0 * s);
            assert!(parts.slider.contains(parts.track.x, parts.track.center_y()));
            assert!((parts.slider.inset(REACH * s, 0.0).w - parts.track.w).abs() < 0.01);
            assert!(parts.mute.right() <= row.right() + 0.01);
        }
    }
}
