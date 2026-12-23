//! Critically damped springs and the magnification wave.

/// A critically damped spring: it approaches its target without overshoot.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Spring1D {
    value: f32,
    velocity: f32,
    target: f32,
    /// Angular frequency in rad/s. Higher is snappier.
    omega: f32,
    /// Distance and speed below which the spring snaps to its target.
    epsilon: f32,
}

impl Spring1D {
    pub fn new(value: f32, omega: f32, epsilon: f32) -> Self {
        Self {
            value,
            velocity: 0.0,
            target: value,
            omega,
            epsilon,
        }
    }

    pub fn value(&self) -> f32 {
        self.value
    }

    pub fn target(&self) -> f32 {
        self.target
    }

    pub fn set_target(&mut self, target: f32) {
        self.target = target;
    }

    pub fn snap_to(&mut self, value: f32) {
        self.value = value;
        self.target = value;
        self.velocity = 0.0;
    }

    pub fn is_settled(&self) -> bool {
        self.value == self.target && self.velocity == 0.0
    }

    /// Advances by `dt` seconds. Long frames are capped, so a stall resumes the
    /// motion instead of skipping it.
    pub fn tick(&mut self, dt: f32) {
        const MAX_FRAME: f32 = 0.1;
        const SUBSTEP: f32 = 1.0 / 120.0;
        if self.is_settled() || !dt.is_finite() || dt <= 0.0 {
            return;
        }
        let mut remaining = dt.min(MAX_FRAME);
        while remaining > 0.0 {
            let step = remaining.min(SUBSTEP);
            remaining -= step;
            // Exact solution of x'' = -w^2 (x - target) - 2 w x'.
            let offset = self.value - self.target;
            let drive = self.velocity + self.omega * offset;
            let decay = (-self.omega * step).exp();
            self.value = self.target + (offset + drive * step) * decay;
            self.velocity = (self.velocity - self.omega * drive * step) * decay;
        }
        let near = (self.value - self.target).abs() < self.epsilon;
        if near && self.velocity.abs() < self.epsilon * self.omega {
            self.snap_to(self.target);
        }
    }
}

/// Icon sizes for cursor `cursor_x`, given the resting icon centers.
///
/// Anchoring the wave to resting positions keeps it free of feedback: growing
/// icons never move the point that decides how much they grow.
pub fn magnified_sizes_at(
    centers: &[f32],
    cursor_x: Option<f32>,
    base_size: f32,
    max_size: f32,
    radius: f32,
) -> Vec<f32> {
    let growth = (max_size - base_size).max(0.0);
    centers
        .iter()
        .map(|center| match cursor_x {
            Some(x) if radius > 0.0 && (x - center).abs() < radius => {
                let phase = std::f32::consts::PI * (x - center).abs() / radius;
                base_size + growth * (phase.cos() * 0.5 + 0.5)
            }
            _ => base_size,
        })
        .collect()
}

/// Icon sizes for a uniform row whose left edge is at `x = 0`.
pub fn compute_magnified_sizes(
    icon_count: usize,
    cursor_x: Option<f32>,
    base_size: f32,
    max_size: f32,
    gap: f32,
    radius: f32,
) -> Vec<f32> {
    let centers: Vec<f32> = (0..icon_count)
        .map(|i| base_size / 2.0 + i as f32 * (base_size + gap))
        .collect();
    magnified_sizes_at(&centers, cursor_x, base_size, max_size, radius)
}

#[cfg(test)]
mod tests {
    use super::*;

    const BASE: f32 = 44.0;
    const MAX: f32 = 62.0;
    const GAP: f32 = 8.0;
    const RADIUS: f32 = 110.0;

    fn sizes(count: usize, cursor: Option<f32>) -> Vec<f32> {
        compute_magnified_sizes(count, cursor, BASE, MAX, GAP, RADIUS)
    }

    fn center(index: usize) -> f32 {
        BASE / 2.0 + index as f32 * (BASE + GAP)
    }

    #[test]
    fn spring_converges_without_overshoot_and_settles_exactly() {
        let mut spring = Spring1D::new(0.0, 24.0, 0.001);
        spring.set_target(1.0);
        let mut previous = 0.0;
        for _ in 0..120 {
            spring.tick(1.0 / 60.0);
            assert!(spring.value() >= previous - 1e-5, "moved backwards");
            assert!(spring.value() <= 1.0 + 1e-5, "overshoot {}", spring.value());
            previous = spring.value();
        }
        assert!(spring.is_settled());
        assert_eq!(spring.value(), 1.0);
    }

    #[test]
    fn spring_is_stable_and_frame_rate_independent() {
        let run = |dt: f32, steps: usize| {
            let mut spring = Spring1D::new(0.0, 24.0, 0.0001);
            spring.set_target(100.0);
            (0..steps).for_each(|_| spring.tick(dt));
            spring.value()
        };
        assert!((run(1.0 / 60.0, 6) - run(1.0 / 240.0, 24)).abs() < 0.05);
        let mut spring = Spring1D::new(0.0, 24.0, 0.001);
        spring.set_target(1.0);
        spring.tick(30.0);
        assert!(spring.value().is_finite() && spring.value() <= 1.0);
        spring.tick(f32::NAN);
        spring.tick(-1.0);
        assert!(spring.value().is_finite());
    }

    #[test]
    fn spring_reports_settled_only_at_rest() {
        let mut spring = Spring1D::new(5.0, 20.0, 0.01);
        assert!(spring.is_settled());
        spring.set_target(6.0);
        assert!(!spring.is_settled());
        spring.snap_to(6.0);
        assert!(spring.is_settled());
        assert_eq!(spring.value(), 6.0);
    }

    #[test]
    fn no_cursor_means_resting_sizes() {
        assert_eq!(sizes(4, None), vec![BASE; 4]);
        assert!(sizes(0, Some(10.0)).is_empty());
    }

    #[test]
    fn the_wave_peaks_under_the_cursor_and_is_symmetric() {
        let row = sizes(7, Some(center(3)));
        assert!((row[3] - MAX).abs() < 1e-3);
        for offset in 1..=3 {
            assert!((row[3 - offset] - row[3 + offset]).abs() < 1e-3);
        }
        assert!(row[3] > row[4] && row[4] > row[5]);
        assert!(row[5] > BASE, "the second neighbour is still affected");
        assert_eq!(row[6], BASE, "the third neighbour is not");
    }

    #[test]
    fn sizes_stay_in_range_and_fade_out_at_the_radius() {
        for step in -40..80 {
            for size in sizes(9, Some(step as f32 * 10.0)) {
                assert!((BASE..=MAX).contains(&size));
            }
        }
        assert_eq!(sizes(1, Some(center(0) + RADIUS)), vec![BASE]);
        assert_eq!(sizes(1, Some(-10_000.0)), vec![BASE]);
    }

    #[test]
    fn a_maximum_below_the_base_never_shrinks_icons() {
        let row = compute_magnified_sizes(3, Some(center(1)), BASE, 20.0, GAP, RADIUS);
        assert_eq!(row, vec![BASE; 3]);
    }
}
