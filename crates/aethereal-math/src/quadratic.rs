//! Planar quadratic Bézier curves in `f64`.

use crate::{Roots, Vec2, cubic_roots};

/// A planar quadratic Bézier curve from `start` to `end` shaped by `control`, stored in `f64` so root finding for
/// nearest points and extrema keeps full precision.
#[derive(Debug, Clone, Copy, PartialEq)]
#[must_use]
pub struct QuadraticBezier {
    pub start: [f64; 2],
    pub control: [f64; 2],
    pub end: [f64; 2],
}

impl QuadraticBezier {
    /// Builds the curve from `start` to `end` with control point `control`.
    #[inline]
    pub const fn new(start: [f64; 2], control: [f64; 2], end: [f64; 2]) -> Self {
        Self { start, control, end }
    }

    /// Builds the curve by widening `f32` planar points to `f64`.
    #[inline]
    pub fn from_vec2(start: Vec2, control: Vec2, end: Vec2) -> Self {
        Self {
            start: [f64::from(start.x), f64::from(start.y)],
            control: [f64::from(control.x), f64::from(control.y)],
            end: [f64::from(end.x), f64::from(end.y)],
        }
    }

    /// Whether every control point coincides, so the curve has zero length.
    #[inline]
    #[must_use]
    pub fn is_degenerate(self) -> bool {
        self.start == self.control && self.control == self.end
    }

    /// The point `along` the curve, from `0.0` at `start` to `1.0` at `end`.
    #[inline]
    #[must_use]
    pub fn point(self, along: f64) -> [f64; 2] {
        let first = lerp(self.start, self.control, along);
        let second = lerp(self.control, self.end, along);
        lerp(first, second, along)
    }

    /// The curve's unnormalized tangent direction `along` it, falling back to `end - start` when the derivative
    /// vanishes at a collapsed control point.
    #[inline]
    #[must_use]
    pub fn tangent(self, along: f64) -> [f64; 2] {
        let tangent = lerp(sub(self.control, self.start), sub(self.end, self.control), along);
        let still = tangent[0] == 0.0 && tangent[1] == 0.0;
        if still {
            sub(self.end, self.start)
        } else {
            tangent
        }
    }

    /// Splits the curve at `along` by de Casteljau subdivision into `[0, along]` and `[along, 1]`.
    #[inline]
    pub fn split(self, along: f64) -> (Self, Self) {
        let first = lerp(self.start, self.control, along);
        let second = lerp(self.control, self.end, along);
        let middle = lerp(first, second, along);
        (Self::new(self.start, first, middle), Self::new(middle, second, self.end))
    }

    /// Cuts the curve into three equal parameter intervals `[0, 1/3]`, `[1/3, 2/3]`, and `[2/3, 1]`.
    #[inline]
    pub fn thirds(self) -> [Self; 3] {
        let first = self.point(1.0 / 3.0);
        let second = self.point(2.0 / 3.0);
        let middle = lerp(lerp(self.start, self.control, 5.0 / 9.0), lerp(self.control, self.end, 4.0 / 9.0), 0.5);
        [
            Self::new(self.start, lerp(self.start, self.control, 1.0 / 3.0), first),
            Self::new(first, middle, second),
            Self::new(second, lerp(self.control, self.end, 2.0 / 3.0), self.end),
        ]
    }

    /// The interior parameter `t` in `(0.0, 1.0)` where the curve's `y` derivative is zero, if it turns in `y`.
    #[inline]
    #[must_use]
    pub fn y_extremum(self) -> Option<f64> {
        axis_extremum(self.start[1], self.control[1], self.end[1])
    }

    /// The interior parameter `t` in `(0.0, 1.0)` where the curve's `x` derivative is zero, if it turns in `x`.
    #[inline]
    #[must_use]
    pub fn x_extremum(self) -> Option<f64> {
        axis_extremum(self.start[0], self.control[0], self.end[0])
    }

    /// The real parameters `t` where the vector from `origin` to `self.point(t)` is perpendicular to the curve's
    /// tangent: the stationary points of squared distance to `origin`, solved as a cubic equation.
    #[inline]
    pub fn nearest_candidates(self, origin: [f64; 2]) -> Roots {
        let to_start = sub(self.start, origin);
        let first = sub(self.control, self.start);
        let bend = sub(sub(self.end, self.control), first);
        cubic_roots(
            dot(bend, bend),
            3.0 * dot(first, bend),
            2.0 * dot(first, first) + dot(to_start, bend),
            dot(to_start, first),
        )
    }

    /// The tight axis-aligned bounding box `(min, max)` covering the curve, including any interior `x` or `y` extremum.
    #[inline]
    #[must_use]
    pub fn bounds(self) -> ([f64; 2], [f64; 2]) {
        let mut min = [self.start[0].min(self.end[0]), self.start[1].min(self.end[1])];
        let mut max = [self.start[0].max(self.end[0]), self.start[1].max(self.end[1])];
        if let Some(along) = self.x_extremum() {
            let x = self.point(along)[0];
            min[0] = min[0].min(x);
            max[0] = max[0].max(x);
        }
        if let Some(along) = self.y_extremum() {
            let y = self.point(along)[1];
            min[1] = min[1].min(y);
            max[1] = max[1].max(y);
        }
        (min, max)
    }
}

/// The interior parameter in `(0.0, 1.0)` where one coordinate's derivative vanishes.
fn axis_extremum(start: f64, control: f64, end: f64) -> Option<f64> {
    let bend = start - 2.0 * control + end;
    if bend == 0.0 {
        return None;
    }
    let turn = (start - control) / bend;
    let interior = turn > 0.0 && turn < 1.0;
    if interior {
        Some(turn)
    } else {
        None
    }
}

fn sub(a: [f64; 2], b: [f64; 2]) -> [f64; 2] {
    [a[0] - b[0], a[1] - b[1]]
}

fn dot(a: [f64; 2], b: [f64; 2]) -> f64 {
    a[0] * b[0] + a[1] * b[1]
}

fn lerp(a: [f64; 2], b: [f64; 2], amount: f64) -> [f64; 2] {
    [a[0] + (b[0] - a[0]) * amount, a[1] + (b[1] - a[1]) * amount]
}

#[cfg(test)]
mod tests {
    use super::QuadraticBezier;

    fn close(a: [f64; 2], b: [f64; 2], epsilon: f64) -> bool {
        (a[0] - b[0]).abs() < epsilon && (a[1] - b[1]).abs() < epsilon
    }

    #[test]
    fn evaluation_split_and_thirds_match_the_original_curve() {
        // Catches wrong subdivision weights in `split` or `thirds`, which would leave gaps or kinks when a curve is
        // split for sign correction or edge colouring.
        let curve = QuadraticBezier::new([0.0, 0.0], [1.0, 4.0], [4.0, 0.0]);
        assert!(close(curve.point(0.0), [0.0, 0.0], 1e-12));
        assert!(close(curve.point(0.5), [1.5, 2.0], 1e-12));
        assert!(close(curve.point(1.0), [4.0, 0.0], 1e-12));

        let (left, right) = curve.split(0.25);
        for step in 0..=8 {
            let local = f64::from(step) / 8.0;
            assert!(close(left.point(local), curve.point(0.25 * local), 1e-12));
            assert!(close(right.point(local), curve.point(0.25 + 0.75 * local), 1e-12));
        }

        let thirds = curve.thirds();
        for (part, piece) in thirds.into_iter().enumerate() {
            let start = f64::from(u32::try_from(part).unwrap_or(0)) / 3.0;
            for step in 0..=6 {
                let local = f64::from(step) / 6.0;
                assert!(close(piece.point(local), curve.point(start + local / 3.0), 1e-12));
            }
        }
    }

    #[test]
    fn extrema_bounds_and_nearest_candidates_find_the_apex() {
        // Catches missing interior extrema in `y_extremum`/`bounds`, or wrong cubic coefficients in
        // `nearest_candidates`.
        let arch = QuadraticBezier::new([0.0, 0.0], [2.0, 4.0], [4.0, 0.0]);
        assert_eq!(arch.x_extremum(), None);
        let apex = arch.y_extremum().expect("arch turns in y");
        assert!((apex - 0.5).abs() < 1e-12);

        let (min, max) = arch.bounds();
        assert!(close(min, [0.0, 0.0], 1e-12));
        assert!(close(max, [4.0, 2.0], 1e-12));

        let candidates = arch.nearest_candidates([2.0, 5.0]);
        assert!(candidates.iter().any(|root| (root - 0.5).abs() < 1e-11));

        // Collapsed control point falls back to the chord direction instead of zero.
        let collapsed = QuadraticBezier::new([0.0, 0.0], [0.0, 0.0], [3.0, 4.0]);
        assert!(close(collapsed.tangent(0.0), [3.0, 4.0], 1e-12));
    }
}
