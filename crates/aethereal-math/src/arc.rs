//! Planar elliptical arcs in `f64` (ADR-0005).

use crate::CubicBezier;
use core::f64::consts::{FRAC_PI_2, TAU};

/// A planar elliptical arc parameterized by its centre, radii, axis rotation in radians, and angular span, stored in
/// `f64` to match [`crate::QuadraticBezier`] and [`CubicBezier`].
#[derive(Debug, Clone, Copy, PartialEq)]
#[must_use]
pub struct EllipticalArc {
    /// Centre of the supporting ellipse.
    pub centre: [f64; 2],
    /// Semi-axes `(rx, ry)` after scaling up if needed to connect the endpoints.
    pub radii: [f64; 2],
    /// Rotation of the ellipse's local `x` axis in radians.
    pub rotation: f64,
    /// Angle in radians of `start` in the ellipse's local frame.
    pub start_angle: f64,
    /// Signed angular sweep in radians from `start` to `end`.
    pub sweep_angle: f64,
    /// Exact start point.
    pub start: [f64; 2],
    /// Exact end point.
    pub end: [f64; 2],
}

impl EllipticalArc {
    /// Builds an elliptical arc from endpoint parameterization (as SVG 1.1 F.6.5/F.6.6 specifies): from `start` to
    /// `end`, with semi-axes `radii`, axis `rotation` in radians, choosing the larger arc when `large` is true and
    /// sweeping in the positive angle direction when `sweep` is true.
    ///
    /// Radii too short to span `start` and `end` are scaled up uniformly until they meet. Returns `None` when `start`
    /// equals `end` or either radius is zero.
    #[must_use]
    pub fn from_endpoints(
        start: [f64; 2],
        end: [f64; 2],
        radii: [f64; 2],
        rotation: f64,
        large: bool,
        sweep: bool,
    ) -> Option<Self> {
        if start == end {
            return None;
        }
        let (mut rx, mut ry) = (radii[0].abs(), radii[1].abs());
        if rx == 0.0 || ry == 0.0 {
            return None;
        }

        let (sin, cos) = libm::sincos(rotation);
        let (half_x, half_y) = ((start[0] - end[0]) / 2.0, (start[1] - end[1]) / 2.0);
        let x1 = cos * half_x + sin * half_y;
        let y1 = -sin * half_x + cos * half_y;
        let reach = (x1 * x1) / (rx * rx) + (y1 * y1) / (ry * ry);
        if reach > 1.0 {
            let grow = libm::sqrt(reach);
            rx *= grow;
            ry *= grow;
        }
        let over = (rx * rx) * (ry * ry) - (rx * rx) * (y1 * y1) - (ry * ry) * (x1 * x1);
        let under = (rx * rx) * (y1 * y1) + (ry * ry) * (x1 * x1);
        let root = libm::sqrt((over / under).max(0.0));
        let root = if large == sweep {
            -root
        } else {
            root
        };
        let turned = [root * rx * y1 / ry, -root * ry * x1 / rx];
        let centre = [
            cos * turned[0] - sin * turned[1] + f64::midpoint(start[0], end[0]),
            sin * turned[0] + cos * turned[1] + f64::midpoint(start[1], end[1]),
        ];
        let start_unit = [(x1 - turned[0]) / rx, (y1 - turned[1]) / ry];
        let end_unit = [(-x1 - turned[0]) / rx, (-y1 - turned[1]) / ry];
        let start_angle = libm::atan2(start_unit[1], start_unit[0]);
        let mut sweep_angle = libm::atan2(
            start_unit[0] * end_unit[1] - start_unit[1] * end_unit[0],
            start_unit[0] * end_unit[0] + start_unit[1] * end_unit[1],
        );
        if !sweep && sweep_angle > 0.0 {
            sweep_angle -= TAU;
        }
        if sweep && sweep_angle < 0.0 {
            sweep_angle += TAU;
        }

        Some(Self { centre, radii: [rx, ry], rotation, start_angle, sweep_angle, start, end })
    }

    /// The point on the supporting ellipse at `angle` radians from its turned `x` axis.
    #[inline]
    #[must_use]
    pub fn point(self, angle: f64) -> [f64; 2] {
        let (axis_sin, axis_cos) = libm::sincos(self.rotation);
        let (sin, cos) = libm::sincos(angle);
        let [rx, ry] = self.radii;
        [
            self.centre[0] + rx * cos * axis_cos - ry * sin * axis_sin,
            self.centre[1] + rx * cos * axis_sin + ry * sin * axis_cos,
        ]
    }

    /// The derivative of [`Self::point`] with respect to `angle`.
    #[inline]
    #[must_use]
    pub fn tangent(self, angle: f64) -> [f64; 2] {
        let (axis_sin, axis_cos) = libm::sincos(self.rotation);
        let (sin, cos) = libm::sincos(angle);
        let [rx, ry] = self.radii;
        [-rx * sin * axis_cos - ry * cos * axis_sin, -rx * sin * axis_sin + ry * cos * axis_cos]
    }

    /// Approximates the arc as one to four [`CubicBezier`] pieces, each spanning at most a quarter turn.
    #[inline]
    pub fn cubics(self) -> ArcCubics {
        let pieces = quarter_count(self.sweep_angle);
        let step = self.sweep_angle / f64::from(pieces);
        let handle = 4.0 / 3.0 * libm::tan(step / 4.0);
        ArcCubics { arc: self, pieces, next_piece: 0, step, handle, here: self.start }
    }
}

/// Iterator of [`CubicBezier`] pieces approximating an [`EllipticalArc`].
#[derive(Debug, Clone)]
#[must_use]
pub struct ArcCubics {
    arc: EllipticalArc,
    pieces: u32,
    next_piece: u32,
    step: f64,
    handle: f64,
    here: [f64; 2],
}

impl Iterator for ArcCubics {
    type Item = CubicBezier;

    fn next(&mut self) -> Option<Self::Item> {
        if self.next_piece >= self.pieces {
            return None;
        }
        let piece = self.next_piece;
        self.next_piece += 1;

        let low = self.arc.start_angle + self.step * f64::from(piece);
        let high = low + self.step;
        let here = self.here;
        let next = if piece + 1 == self.pieces {
            self.arc.end
        } else {
            self.arc.point(high)
        };
        let leaving = self.arc.tangent(low);
        let arriving = self.arc.tangent(high);
        let near = [here[0] + self.handle * leaving[0], here[1] + self.handle * leaving[1]];
        let far = [next[0] - self.handle * arriving[0], next[1] - self.handle * arriving[1]];
        self.here = next;
        Some(CubicBezier::new(here, near, far, next))
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        let remaining = usize::try_from(self.pieces.saturating_sub(self.next_piece)).unwrap_or(usize::MAX);
        (remaining, Some(remaining))
    }
}

#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "an arc sweep is at most a full turn, clamped to [1, 4]"
)]
fn quarter_count(angle: f64) -> u32 {
    libm::ceil(angle.abs() / FRAC_PI_2 - 1e-9).clamp(1.0, 4.0) as u32
}

#[cfg(test)]
mod tests {
    use super::EllipticalArc;
    use core::f64::consts::PI;

    fn close(a: [f64; 2], b: [f64; 2], epsilon: f64) -> bool {
        (a[0] - b[0]).abs() < epsilon && (a[1] - b[1]).abs() < epsilon
    }

    #[test]
    fn semicircle_splits_into_two_cubics_lying_on_circle() {
        let arc = EllipticalArc::from_endpoints([10.0, 0.0], [-10.0, 0.0], [10.0, 10.0], 0.0, false, true)
            .expect("valid semicircle");
        assert!(close(arc.centre, [0.0, 0.0], 1e-12));
        assert!((arc.sweep_angle - PI).abs() < 1e-12);

        let mut count = 0;
        for cubic in arc.cubics() {
            let mid = cubic.point(0.5);
            let radius = libm::hypot(mid[0], mid[1]);
            assert!((radius - 10.0).abs() < 0.01);
            count += 1;
        }
        assert_eq!(count, 2);
    }

    #[test]
    fn undersized_radii_scale_up_and_zero_radii_return_none() {
        let scaled = EllipticalArc::from_endpoints([0.0, 0.0], [10.0, 0.0], [2.0, 2.0], 0.0, false, true)
            .expect("radii scale up");
        assert!(close(scaled.radii, [5.0, 5.0], 1e-12));
        assert!(EllipticalArc::from_endpoints([0.0, 0.0], [10.0, 0.0], [0.0, 5.0], 0.0, false, true).is_none());
        assert!(EllipticalArc::from_endpoints([3.0, 3.0], [3.0, 3.0], [5.0, 5.0], 0.0, false, true).is_none());
    }
}
