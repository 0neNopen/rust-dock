//! The ink for each place of a wide pane. Several windows are behind it, some of them white
//! and others black, and one ink for all of it would be lost above half of them.

use std::rc::Rc;

use crate::core::contrast::LightMap;
use crate::core::geometry::{RectF, RectPx};
use crate::ui::compositor::Canvas;
use crate::ui::painter::Painter;
use crate::ui::theme::Ink;

pub struct Tones {
    /// `None` if the ink does not follow the light, or nothing was seen yet.
    pub light: Option<Rc<LightMap>>,
    /// The light one and the dark one.
    pub inks: [Ink; 2],
    /// Where the window is on the screen, in pixels.
    pub origin: (i32, i32),
    pub dpi_scale: f32,
}

impl Tones {
    /// The ink that can be read at a place, in window DIPs.
    fn ink(&self, place: &RectF) -> Option<Ink> {
        let place: RectPx = place.to_px(self.dpi_scale);
        let place = place.offset(self.origin.0, self.origin.1);
        let is_dark = self.light.as_ref()?.wants_dark_ink(&place)?;
        Some(self.inks[usize::from(is_dark)])
    }

    /// Draws with that ink. Without one, it is that of the whole pane.
    pub fn draw(&self, canvas: &mut Canvas, place: &RectF, draw: impl FnOnce(&mut Painter)) {
        let ink = self.ink(place).unwrap_or(canvas.ink());
        let scale = canvas.scale();
        canvas.with(ink, scale, |canvas| draw(&mut Painter::new(canvas)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_place_has_the_ink_that_can_be_read_there() {
        let area = RectPx::new(100, 300, 420, 332);
        // White on the left half, black on the right one.
        let cells = (0..40).map(|cell| if cell % 20 < 10 { 0.9 } else { 0.02 });
        let mut tones = Tones {
            light: Some(Rc::new(LightMap::new(area, 20, cells.collect()))),
            inks: [Ink::LIGHT, Ink::DARK],
            origin: (100, 300),
            dpi_scale: 2.0,
        };
        let [left, right] = [10.0, 100.0].map(|x| RectF::new(x, 2.0, 40.0, 10.0));
        assert_eq!(tones.ink(&left), Some(Ink::DARK));
        assert_eq!(tones.ink(&right), Some(Ink::LIGHT));
        assert_eq!(tones.ink(&RectF::new(900.0, 0.0, 9.0, 9.0)), None);
        tones.light = None;
        assert_eq!(tones.ink(&left), None);
    }
}
