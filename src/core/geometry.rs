//! Rectangles in DIPs and in physical pixels.

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct RectF {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl RectF {
    pub const fn new(x: f32, y: f32, w: f32, h: f32) -> Self {
        Self { x, y, w, h }
    }
    pub fn right(&self) -> f32 {
        self.x + self.w
    }
    pub fn bottom(&self) -> f32 {
        self.y + self.h
    }
    pub fn center_x(&self) -> f32 {
        self.x + self.w / 2.0
    }
    pub fn center_y(&self) -> f32 {
        self.y + self.h / 2.0
    }
    /// Smaller by `dx` on the left and right, and by `dy` at the top and bottom.
    pub fn inset(&self, dx: f32, dy: f32) -> Self {
        Self::new(
            self.x + dx,
            self.y + dy,
            self.w - 2.0 * dx,
            self.h - 2.0 * dy,
        )
    }
    pub fn contains(&self, x: f32, y: f32) -> bool {
        x >= self.x && x < self.right() && y >= self.y && y < self.bottom()
    }
    pub fn union(self, other: Self) -> Self {
        let (x, y) = (self.x.min(other.x), self.y.min(other.y));
        Self::new(
            x,
            y,
            self.right().max(other.right()) - x,
            self.bottom().max(other.bottom()) - y,
        )
    }

    /// With its edges on the nearest whole pixels. An icon keeps its natural size
    /// that way, and the result stays within `to_px`.
    pub fn rounded(&self, dpi_scale: f32) -> Self {
        let round = |v: f32| (v * dpi_scale).round() / dpi_scale;
        let (x, y) = (round(self.x), round(self.y));
        Self::new(x, y, round(self.right()) - x, round(self.bottom()) - y)
    }

    /// The smallest pixel rectangle that covers this rectangle.
    pub fn to_px(&self, dpi_scale: f32) -> RectPx {
        RectPx {
            left: (self.x * dpi_scale + 0.01).floor() as i32,
            top: (self.y * dpi_scale + 0.01).floor() as i32,
            right: (self.right() * dpi_scale - 0.01).ceil() as i32,
            bottom: (self.bottom() * dpi_scale - 0.01).ceil() as i32,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct RectPx {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl RectPx {
    pub const fn new(left: i32, top: i32, right: i32, bottom: i32) -> Self {
        Self {
            left,
            top,
            right,
            bottom,
        }
    }

    pub fn covers(&self, other: &Self) -> bool {
        self.left <= other.left
            && self.top <= other.top
            && self.right >= other.right
            && self.bottom >= other.bottom
    }

    pub fn intersects(&self, other: &Self) -> bool {
        self.left < other.right
            && other.left < self.right
            && self.top < other.bottom
            && other.top < self.bottom
    }

    pub fn contains(&self, x: i32, y: i32) -> bool {
        x >= self.left && x < self.right && y >= self.top && y < self.bottom
    }

    pub fn union(self, other: Self) -> Self {
        Self {
            left: self.left.min(other.left),
            top: self.top.min(other.top),
            right: self.right.max(other.right),
            bottom: self.bottom.max(other.bottom),
        }
    }

    /// The part that both have. It is empty, or even inside out, if there is none.
    pub fn intersection(&self, other: &Self) -> Self {
        Self {
            left: self.left.max(other.left),
            top: self.top.max(other.top),
            right: self.right.min(other.right),
            bottom: self.bottom.min(other.bottom),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.left >= self.right || self.top >= self.bottom
    }

    /// Larger on every side.
    pub fn grown(&self, by: i32) -> Self {
        Self {
            left: self.left - by,
            top: self.top - by,
            right: self.right + by,
            bottom: self.bottom + by,
        }
    }

    pub fn offset(self, dx: i32, dy: i32) -> Self {
        Self {
            left: self.left + dx,
            top: self.top + dy,
            right: self.right + dx,
            bottom: self.bottom + dy,
        }
    }

    pub fn width(&self) -> i32 {
        self.right - self.left
    }
    pub fn height(&self) -> i32 {
        self.bottom - self.top
    }
}

/// The largest centered rectangle with the source's shape. Never enlarges.
pub fn aspect_fit(source_w: f32, source_h: f32, area: &RectF) -> RectF {
    let scale = if source_w > 0.0 && source_h > 0.0 {
        (area.w / source_w).min(area.h / source_h).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let (w, h) = (source_w * scale, source_h * scale);
    RectF::new(area.center_x() - w / 2.0, area.y + (area.h - h) / 2.0, w, h)
}

#[cfg(test)]
mod tests {
    use super::*;

    const AREA: RectF = RectF::new(10.0, 20.0, 184.0, 98.0);

    #[test]
    fn pictures_keep_their_shape_and_stay_centered() {
        for (w, h) in [(1920.0, 1080.0), (600.0, 1200.0), (3000.0, 100.0)] {
            let fit = aspect_fit(w, h, &AREA);
            assert!((fit.w / fit.h - w / h).abs() / (w / h) < 0.001);
            assert!(fit.w <= AREA.w + 0.001 && fit.h <= AREA.h + 0.001);
            assert!(
                fit.w > AREA.w - 0.001 || fit.h > AREA.h - 0.001,
                "fills one axis"
            );
            assert!((fit.center_x() - AREA.center_x()).abs() < 0.001);
            assert!((fit.y - AREA.y - (AREA.bottom() - fit.bottom())).abs() < 0.001);
        }
    }

    #[test]
    fn small_or_empty_pictures_are_not_enlarged() {
        let fit = aspect_fit(50.0, 20.0, &AREA);
        assert_eq!((fit.w, fit.h), (50.0, 20.0));
        for (w, h) in [(0.0, 100.0), (100.0, 0.0), (-5.0, 5.0)] {
            let fit = aspect_fit(w, h, &AREA);
            assert_eq!((fit.w, fit.h), (0.0, 0.0));
        }
    }
}
