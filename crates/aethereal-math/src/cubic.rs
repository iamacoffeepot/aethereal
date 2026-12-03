//! Planar cubic Bézier curves in `f64` (ADR-0005).

use crate::QuadraticBezier;

/// A planar cubic Bézier curve from `start` to `end` shaped by `first` and `second`, stored in `f64` to match
/// [`QuadraticBezier`].
#[derive(Debug, Clone, Copy, PartialEq)]
#[must_use]
pub struct CubicBezier {
    /// Start point of the curve.
    pub start: [f64; 2],
    /// First control point.
    pub first: [f64; 2],
    /// Second control point.
    pub second: [f64; 2],
    /// End point of the curve.
    pub end: [f64; 2],
}

impl CubicBezier {
    /// Builds the curve from `start` to `end` with control points `first` and `second`.
    #[inline]
    pub const fn new(start: [f64; 2], first: [f64; 2], second: [f64; 2], end: [f64; 2]) -> Self {
        Self { start, first, second, end }
    }

    /// Whether every control point coincides, so the curve has zero length.
    #[inline]
    #[must_use]
    pub fn is_degenerate(self) -> bool {
        self.start == self.first && self.first == self.second && self.second == self.end
    }

    /// The point `along` the curve, from `0.0` at `start` to `1.0` at `end`.
    #[inline]
    #[must_use]
    pub fn point(self, along: f64) -> [f64; 2] {
        let rest = 1.0 - along;
        let w0 = rest * rest * rest;
        let w1 = 3.0 * rest * rest * along;
        let w2 = 3.0 * rest * along * along;
        let w3 = along * along * along;
        [
            self.start[0] * w0 + self.first[0] * w1 + self.second[0] * w2 + self.end[0] * w3,
            self.start[1] * w0 + self.first[1] * w1 + self.second[1] * w2 + self.end[1] * w3,
        ]
    }

    /// The curve's derivative (unnormalized tangent) `along` it.
    #[inline]
    #[must_use]
    pub fn tangent(self, along: f64) -> [f64; 2] {
        let rest = 1.0 - along;
        let w0 = 3.0 * rest * rest;
        let w1 = 6.0 * rest * along;
        let w2 = 3.0 * along * along;
        [
            w0 * (self.first[0] - self.start[0])
                + w1 * (self.second[0] - self.first[0])
                + w2 * (self.end[0] - self.second[0]),
            w0 * (self.first[1] - self.start[1])
                + w1 * (self.second[1] - self.first[1])
                + w2 * (self.end[1] - self.second[1]),
        ]
    }

    /// Approximates the curve as [`QuadraticBezier`] pieces, each within `tolerance` of the cubic, capped at
    /// `max_pieces`. Yields nothing for a degenerate curve or `max_pieces == 0`.
    ///
    /// A cubic differs from its midpoint quadratic approximation by at most `sqrt(3) / 36 * |P3 - 3*P2 + 3*P1 - P0|`,
    /// and splitting into `n` uniform parameter pieces reduces that bound by `1 / n^3`.
    #[inline]
    pub fn quadratics(self, tolerance: f64, max_pieces: u32) -> CubicQuadratics {
        if self.is_degenerate() || max_pieces == 0 {
            return CubicQuadratics { curve: self, pieces: 0, next_piece: 1, from: self.start };
        }
        let third_x = self.end[0] - 3.0 * self.second[0] + 3.0 * self.first[0] - self.start[0];
        let third_y = self.end[1] - 3.0 * self.second[1] + 3.0 * self.first[1] - self.start[1];
        let error = libm::sqrt(3.0) / 36.0 * libm::hypot(third_x, third_y);
        let pieces = piece_count(error / tolerance, max_pieces);
        CubicQuadratics { curve: self, pieces, next_piece: 1, from: self.start }
    }
}

/// Iterator of [`QuadraticBezier`] pieces approximating a [`CubicBezier`].
#[derive(Debug, Clone)]
#[must_use]
pub struct CubicQuadratics {
    curve: CubicBezier,
    pieces: u32,
    next_piece: u32,
    from: [f64; 2],
}

impl Iterator for CubicQuadratics {
    type Item = QuadraticBezier;

    fn next(&mut self) -> Option<Self::Item> {
        if self.next_piece > self.pieces {
            return None;
        }
        let piece = self.next_piece;
        self.next_piece += 1;

        let total = f64::from(self.pieces);
        let low = f64::from(piece - 1) / total;
        let high = f64::from(piece) / total;
        let from = self.from;
        let next = if piece == self.pieces {
            self.curve.end
        } else {
            self.curve.point(high)
        };
        let step = (high - low) / 3.0;
        let leaving = self.curve.tangent(low);
        let arriving = self.curve.tangent(high);
        let near = [from[0] + step * leaving[0], from[1] + step * leaving[1]];
        let far = [next[0] - step * arriving[0], next[1] - step * arriving[1]];
        let control = [
            (3.0 * (near[0] + far[0]) - from[0] - next[0]) / 4.0,
            (3.0 * (near[1] + far[1]) - from[1] - next[1]) / 4.0,
        ];
        self.from = next;
        Some(QuadraticBezier::new(from, control, next))
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        let remaining = usize::try_from(self.pieces.saturating_sub(self.next_piece - 1)).unwrap_or(usize::MAX);
        (remaining, Some(remaining))
    }
}

#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss, reason = "clamped to [1, max_pieces]")]
fn piece_count(ratio: f64, max_pieces: u32) -> u32 {
    if ratio.is_nan() {
        return max_pieces;
    }
    libm::ceil(libm::cbrt(ratio)).clamp(1.0, f64::from(max_pieces)) as u32
}

#[cfg(test)]
mod tests {
    use super::CubicBezier;
    use core::array;

    fn close(a: [f64; 2], b: [f64; 2], epsilon: f64) -> bool {
        (a[0] - b[0]).abs() < epsilon && (a[1] - b[1]).abs() < epsilon
    }

    #[test]
    fn point_and_tangent_match_endpoints_and_midpoint() {
        let curve = CubicBezier::new([0.0, 0.0], [0.0, 4.0], [4.0, 4.0], [4.0, 0.0]);
        assert!(!curve.is_degenerate());
        assert!(close(curve.point(0.0), [0.0, 0.0], 1e-12));
        assert!(close(curve.point(0.5), [2.0, 3.0], 1e-12));
        assert!(close(curve.point(1.0), [4.0, 0.0], 1e-12));
        assert!(close(curve.tangent(0.0), [0.0, 12.0], 1e-12));
        assert!(close(curve.tangent(0.5), [6.0, 0.0], 1e-12));
        assert!(close(curve.tangent(1.0), [0.0, -12.0], 1e-12));
    }

    #[test]
    fn quadratic_approximation_connects_endpoints_within_tolerance() {
        let curve = CubicBezier::new([0.0, 0.0], [0.0, 20.0], [20.0, -20.0], [20.0, 0.0]);
        let tolerance = 0.05;
        let mut collected = array::from_fn::<_, 16, _>(|_| None);
        let mut count = 0usize;
        for quad in curve.quadratics(tolerance, 16) {
            collected[count] = Some(quad);
            count += 1;
        }
        assert!(count >= 2);
        let first = collected[0].expect("first piece");
        let last = collected[count - 1].expect("last piece");
        assert!(close(first.start, curve.start, 1e-12));
        assert!(close(last.end, curve.end, 1e-12));
        let total = f64::from(u32::try_from(count).unwrap_or(1));
        for index in 0..count {
            let quad = collected[index].expect("piece");
            if index + 1 < count {
                let next = collected[index + 1].expect("next piece");
                assert!(close(quad.end, next.start, 1e-12));
            }
            let along = (f64::from(u32::try_from(index).unwrap_or(0)) + 0.5) / total;
            let approx = quad.point(0.5);
            let exact = curve.point(along);
            assert!(libm::hypot(approx[0] - exact[0], approx[1] - exact[1]) <= tolerance + 1e-9);
        }
    }

    #[test]
    fn degenerate_cubic_yields_no_quadratics() {
        let collapsed = CubicBezier::new([1.0, 2.0], [1.0, 2.0], [1.0, 2.0], [1.0, 2.0]);
        assert!(collapsed.is_degenerate());
        assert_eq!(collapsed.quadratics(0.01, 16).count(), 0);
    }
}
