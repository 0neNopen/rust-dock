//! The outline of glass whose upper edge is a curve.
//!
//! The composition only knows rounded rectangles by itself. Everything else reaches it as a
//! path of Direct2D. `dwm.exe` then cuts the glass along the path and draws the rim on it.
//! All of that changes with the same frame, however many windows show a part of it.

use windows::core::{implement, Interface, Ref, Result};
use windows::Graphics::{IGeometrySource2D, IGeometrySource2D_Impl};
use windows::Win32::Foundation::E_NOTIMPL;
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_BEZIER_SEGMENT, D2D1_FIGURE_BEGIN_FILLED, D2D1_FIGURE_BEGIN_HOLLOW,
    D2D1_FIGURE_END_CLOSED, D2D1_FIGURE_END_OPEN, D2D1_FILL_MODE_ALTERNATE, D2D_SIZE_F,
};
use windows::Win32::Graphics::Direct2D::{
    ID2D1Factory, ID2D1Geometry, ID2D1GeometrySink, D2D1_ARC_SEGMENT, D2D1_ARC_SIZE_SMALL,
    D2D1_SWEEP_DIRECTION_CLOCKWISE,
};
use windows::Win32::System::WinRT::Graphics::Direct2D::{
    IGeometrySource2DInterop, IGeometrySource2DInterop_Impl,
};
use windows::UI::Composition::{CompositionPath, CompositionPathGeometry, Compositor};
use windows_numerics::Vector2;

use crate::core::geometry::RectF;
use crate::ui::wave::{Body, Curve};

/// Hands a shape of Direct2D over to the composition.
#[implement(IGeometrySource2D, IGeometrySource2DInterop)]
struct Source(ID2D1Geometry);

impl IGeometrySource2D_Impl for Source_Impl {}

impl IGeometrySource2DInterop_Impl for Source_Impl {
    fn GetGeometry(&self) -> Result<ID2D1Geometry> {
        Ok(self.0.clone())
    }

    fn TryGetGeometryUsingFactory(&self, _: Ref<ID2D1Factory>) -> Result<ID2D1Geometry> {
        Err(E_NOTIMPL.into())
    }
}

const fn point(x: f32, y: f32) -> Vector2 {
    Vector2 { X: x, Y: y }
}

/// Draws the figures of a path.
struct Pen<'a>(&'a ID2D1GeometrySink);

// SAFETY: a pen exists only while its sink is open. All calls take plain numbers.
#[allow(clippy::undocumented_unsafe_blocks)]
impl Pen<'_> {
    /// Follows a curve whose first node has been reached.
    fn follow(&self, curve: &Curve) {
        for pair in curve.nodes().windows(2) {
            let (from, to) = (pair[0], pair[1]);
            let third = (to.x - from.x) / 3.0;
            let segment = D2D1_BEZIER_SEGMENT {
                point1: point(from.x + third, from.y + from.slope * third),
                point2: point(to.x - third, to.y - to.slope * third),
                point3: point(to.x, to.y),
            };
            unsafe { self.0.AddBezier(&segment) };
        }
    }

    fn line_to(&self, x: f32, y: f32) {
        unsafe { self.0.AddLine(point(x, y)) };
    }

    /// Around a corner, clockwise.
    fn turn_to(&self, x: f32, y: f32, radius: f32) {
        let segment = D2D1_ARC_SEGMENT {
            point: point(x, y),
            size: D2D_SIZE_F {
                width: radius,
                height: radius,
            },
            rotationAngle: 0.0,
            sweepDirection: D2D1_SWEEP_DIRECTION_CLOCKWISE,
            arcSize: D2D1_ARC_SIZE_SMALL,
        };
        unsafe { self.0.AddArc(&segment) };
    }

    /// The whole glass of a pill, or what is left of it so many pixels inside of its rim.
    fn body(&self, body: &Body, inside: f32) {
        let pill = body.pill.inset(inside, inside);
        let r = (body.radius - inside).max(0.0);
        let (left, top, right, bottom) = (pill.x, pill.y, pill.right(), pill.bottom());
        unsafe {
            self.0
                .BeginFigure(point(left, top + r), D2D1_FIGURE_BEGIN_FILLED);
        }
        self.turn_to(left + r, top, r);
        if let Some(edge) = &body.edge {
            let edge = edge.below(inside);
            if let Some(first) = edge.nodes().first() {
                self.line_to(first.x, first.y);
            }
            self.follow(&edge);
        }
        self.line_to(right - r, top);
        self.turn_to(right, top + r, r);
        self.line_to(right, bottom - r);
        self.turn_to(right - r, bottom, r);
        self.line_to(left + r, bottom);
        self.turn_to(left, bottom - r, r);
        unsafe { self.0.EndFigure(D2D1_FIGURE_END_CLOSED) };
    }

    /// Only a line, from one end of a curve to the other.
    fn line(&self, curve: &Curve) {
        let Some(first) = curve.nodes().first() else {
            return;
        };
        unsafe {
            self.0
                .BeginFigure(point(first.x, first.y), D2D1_FIGURE_BEGIN_HOLLOW);
        }
        self.follow(curve);
        unsafe { self.0.EndFigure(D2D1_FIGURE_END_OPEN) };
    }

    /// The surroundings of all pills, also where the shadow of the last one ends. What is
    /// drawn afterwards is cut out of them.
    fn surroundings(&self, bodies: &[Body]) {
        const FAR: f32 = 8.0;
        let around = |body: &Body| body.pill.inset(-FAR * body.radius, -FAR * body.radius);
        let Some(all) = bodies.iter().map(around).reduce(RectF::union) else {
            return;
        };
        unsafe {
            self.0.SetFillMode(D2D1_FILL_MODE_ALTERNATE);
            self.0
                .BeginFigure(point(all.x, all.y), D2D1_FIGURE_BEGIN_FILLED);
        }
        self.line_to(all.right(), all.y);
        self.line_to(all.right(), all.bottom());
        self.line_to(all.x, all.bottom());
        unsafe { self.0.EndFigure(D2D1_FIGURE_END_CLOSED) };
    }
}

/// The curved glass of all pills, in pixels of the canvas of the dock. Each of these shapes
/// can be used in several places at once, and changes in all of them.
pub struct GlassShape {
    pub glass: CompositionPathGeometry,
    /// What is around the glass. Its outermost pixel, which is below the rim, still belongs
    /// to that.
    pub outside: CompositionPathGeometry,
    /// The middle of the two lines on each upper edge: the dark one, and the bright one
    /// inside of that.
    pub rim: [CompositionPathGeometry; 2],
    factory: ID2D1Factory,
}

impl GlassShape {
    pub fn new(compositor: &Compositor, factory: ID2D1Factory) -> Result<Self> {
        let empty = || compositor.CreatePathGeometry();
        Ok(Self {
            glass: empty()?,
            outside: empty()?,
            rim: [empty()?, empty()?],
            factory,
        })
    }

    /// `line` is the width of a line of the rim, in pixels.
    pub fn bend(&self, bodies: &[Body], line: f32) -> Result<()> {
        self.draw(&self.glass, |pen| {
            bodies.iter().for_each(|body| pen.body(body, 0.0));
        })?;
        self.draw(&self.outside, |pen| {
            pen.surroundings(bodies);
            bodies.iter().for_each(|body| pen.body(body, line));
        })?;
        for (index, geometry) in self.rim.iter().enumerate() {
            let depth = (index as f32 + 0.5) * line;
            self.draw(geometry, |pen| {
                let edges = bodies.iter().filter_map(|body| body.edge.as_ref());
                edges.for_each(|edge| pen.line(&edge.below(depth)));
            })?;
        }
        Ok(())
    }

    fn draw(&self, shape: &CompositionPathGeometry, draw: impl FnOnce(&Pen)) -> Result<()> {
        let source: IGeometrySource2D = Source(shape_of(&self.factory, draw)?).into();
        shape.SetPath(&CompositionPath::Create(&source)?)
    }
}

fn shape_of(factory: &ID2D1Factory, draw: impl FnOnce(&Pen)) -> Result<ID2D1Geometry> {
    // SAFETY: the sink is open until `Close`, and nobody uses it afterwards.
    unsafe {
        let geometry = factory.CreatePathGeometry()?;
        let sink = geometry.Open()?;
        draw(&Pen(&sink));
        sink.Close()?;
        geometry.cast()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::spectrum::{Ripple, BANDS};
    use crate::ui::wave::{self, Scene};
    use windows::Win32::Graphics::Direct2D::{
        D2D1CreateFactory, D2D1_FACTORY_TYPE_SINGLE_THREADED,
    };

    /// Two pills with a gap of 10 pixels, and a small one that is only a circle.
    const PILLS: [RectF; 3] = [
        RectF::new(40.0, 70.0, 420.0, 62.0),
        RectF::new(470.0, 70.0, 180.0, 62.0),
        RectF::new(660.0, 70.0, 40.0, 62.0),
    ];

    fn bodies(level: f32) -> Vec<Body> {
        let scene = Scene {
            pills: PILLS.to_vec(),
            scale: 1.0,
            dpi_scale: 1.0,
            room: 1.0,
        };
        let ripple = Ripple {
            bands: [level; BANDS],
            time: 1.0,
        };
        wave::bodies(&ripple, &scene).unwrap()
    }

    /// Whether a point is inside of a shape.
    fn finder(draw: impl FnOnce(&Pen)) -> impl Fn(f32, f32) -> bool {
        let factory: ID2D1Factory =
            unsafe { D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None) }.unwrap();
        let shape = shape_of(&factory, draw).unwrap();
        move |x, y| {
            unsafe { shape.FillContainsPoint(point(x, y), None, 0.05) }
                .unwrap()
                .as_bool()
        }
    }

    /// How high the glass is above the pill at this place.
    fn height(body: &Body, x: f32) -> f32 {
        let nodes = body.edge.as_ref().unwrap().nodes();
        let after = nodes.iter().position(|node| node.x >= x).unwrap().max(1);
        let (a, b) = (nodes[after - 1], nodes[after]);
        let share = (x - a.x) / (b.x - a.x);
        body.pill.y - (a.y + (b.y - a.y) * share)
    }

    #[test]
    fn the_glass_is_one_piece_for_each_pill() {
        let bodies = bodies(1.0);
        let is_glass = finder(|pen| bodies.iter().for_each(|body| pen.body(body, 0.0)));
        for body in &bodies[..2] {
            let pill = body.pill;
            for x in (pill.x as i32 + 30..pill.right() as i32 - 30).step_by(10) {
                let (x, top) = (x as f32, pill.y - height(body, x as f32));
                assert!(is_glass(x, top + 0.6) && !is_glass(x, top - 0.6), "{x}");
                // Without a gap where the wave stands on the pill.
                assert!([-0.5, 0.0, 0.5, 30.0, 61.5]
                    .iter()
                    .all(|y| is_glass(x, pill.y + y)));
            }
            let middle = pill.center_x();
            assert!(!is_glass(middle, pill.bottom() + 0.5));
            // The corners are as round as those of the dock.
            for x in [pill.x, pill.right()] {
                let inwards = (pill.center_x() - x).signum();
                for y in [pill.y, pill.bottom()] {
                    let down = (pill.center_y() - y).signum();
                    let at = |inside: f32| (x + inwards * inside, y + down * inside);
                    let (out, inside) = (at(5.0), at(6.6));
                    assert!(!is_glass(out.0, out.1) && is_glass(inside.0, inside.1));
                }
            }
        }
        // Nothing is between two pills, at any height.
        for y in 30..140 {
            assert!(!is_glass(465.0, y as f32), "{y}");
        }
        // A pill without a straight edge keeps its shape.
        assert!(is_glass(680.0, 71.0) && !is_glass(680.0, 69.0));
        assert!(!is_glass(662.0, 72.0));
    }

    /// The shadow is not seen through the glass, but it still begins below the rim.
    #[test]
    fn the_surroundings_end_one_line_inside_of_the_glass() {
        for (level, line) in [(1.0, 1.0), (0.05, 1.0), (1.0, 2.0)] {
            let bodies = bodies(level);
            let is_outside = finder(|pen| {
                pen.surroundings(&bodies);
                bodies.iter().for_each(|body| pen.body(body, line));
            });
            let dock = &bodies[0];
            for x in (80..420).step_by(20).map(|x| x as f32) {
                let top = dock.pill.y - height(dock, x);
                // Steep parts of the line are longer from top to bottom.
                assert!(is_outside(x, top - 9.0) && is_outside(x, top + 0.6 * line));
                assert!(!is_outside(x, top + 1.6 * line + 0.4), "{x}");
                assert!(!is_outside(x, dock.pill.y + 3.0), "no line at the seam");
            }
            let (left, bottom) = (dock.pill.x, dock.pill.bottom());
            assert!(is_outside(left + 0.5 * line, 100.0) && !is_outside(left + 1.5 * line, 100.0));
            assert!(is_outside(200.0, bottom - 0.5 * line));
            assert!(is_outside(200.0, bottom + 40.0) && is_outside(465.0, 100.0));
        }
    }

    /// The composition takes these shapes, and takes them again when they change.
    #[test]
    fn the_shapes_reach_the_composition() {
        let _live = crate::platform::live_test_lock();
        let _ole = crate::platform::OleGuard::new().unwrap();
        let renderer = crate::ui::compositor::Renderer::new().unwrap();
        let factory = renderer.factory().unwrap();
        let shape = GlassShape::new(renderer.compositor(), factory).unwrap();
        let all = [&shape.glass, &shape.outside, &shape.rim[0], &shape.rim[1]];
        for level in [1.0, 0.3] {
            let before = all.map(|geometry| geometry.Path().ok());
            shape.bend(&bodies(level), 1.0).unwrap();
            for (geometry, before) in all.iter().zip(before) {
                let now = geometry.Path().unwrap();
                assert_ne!(Some(now), before);
            }
        }
    }
}
