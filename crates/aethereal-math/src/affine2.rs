//! Planar affine transforms in `f64` (ADR-0005).

use core::ops::Mul;

/// An affine map of the plane in `f64`: maps `(x, y)` to `(a * x + c * y + e, b * x + d * y + f)`.
///
/// Angles are in radians, turning from the first axis towards the second, and composition follows [`crate::Mat4`]:
/// `second.after(first)` and `second * first` apply `first` and then `second`.
#[derive(Debug, Clone, Copy, PartialEq)]
#[must_use]
pub struct Affine2 {
    /// First column, `x` component.
    pub a: f64,
    /// First column, `y` component.
    pub b: f64,
    /// Second column, `x` component.
    pub c: f64,
    /// Second column, `y` component.
    pub d: f64,
    /// Translation along `x`.
    pub e: f64,
    /// Translation along `y`.
    pub f: f64,
}

impl Affine2 {
    /// The map that leaves every point unchanged.
    pub const IDENTITY: Self = Self { a: 1.0, b: 0.0, c: 0.0, d: 1.0, e: 0.0, f: 0.0 };

    /// Builds a map from its six matrix entries.
    #[inline]
    #[allow(clippy::many_single_char_names, reason = "planar affine entries are named a..f by convention")]
    pub const fn new(a: f64, b: f64, c: f64, d: f64, e: f64, f: f64) -> Self {
        Self { a, b, c, d, e, f }
    }

    /// Moves every point by `(x, y)`.
    #[inline]
    pub const fn translate(x: f64, y: f64) -> Self {
        Self { e: x, f: y, ..Self::IDENTITY }
    }

    /// Scales every point by `x` along the first axis and `y` along the second about the origin.
    #[inline]
    pub const fn scale(x: f64, y: f64) -> Self {
        Self { a: x, d: y, ..Self::IDENTITY }
    }

    /// Turns every point by `radians` about the origin, from the first axis towards the second.
    #[inline]
    pub fn rotate(radians: f64) -> Self {
        let (sin, cos) = libm::sincos(radians);
        Self { a: cos, b: sin, c: -sin, d: cos, e: 0.0, f: 0.0 }
    }

    /// Slants along the first axis by `radians`.
    #[inline]
    pub fn skew_x(radians: f64) -> Self {
        Self { c: libm::tan(radians), ..Self::IDENTITY }
    }

    /// Slants along the second axis by `radians`.
    #[inline]
    pub fn skew_y(radians: f64) -> Self {
        Self { b: libm::tan(radians), ..Self::IDENTITY }
    }

    /// Composes `self` after `first`: a point is mapped by `first`, then by `self`.
    #[inline]
    #[allow(clippy::suspicious_operation_groupings, reason = "a product of two matrices pairs rows with columns")]
    pub fn after(self, first: Self) -> Self {
        Self {
            a: self.a * first.a + self.c * first.b,
            b: self.b * first.a + self.d * first.b,
            c: self.a * first.c + self.c * first.d,
            d: self.b * first.c + self.d * first.d,
            e: self.a * first.e + self.c * first.f + self.e,
            f: self.b * first.e + self.d * first.f + self.f,
        }
    }

    /// Maps the point `(x, y)`.
    #[inline]
    #[must_use]
    pub fn apply(self, [x, y]: [f64; 2]) -> [f64; 2] {
        [self.a * x + self.c * y + self.e, self.b * x + self.d * y + self.f]
    }
}

impl Mul for Affine2 {
    type Output = Self;

    #[inline]
    fn mul(self, rhs: Self) -> Self {
        self.after(rhs)
    }
}

#[cfg(test)]
mod tests {
    use super::Affine2;
    use core::f64::consts::{FRAC_PI_2, FRAC_PI_4};

    fn close(a: [f64; 2], b: [f64; 2], epsilon: f64) -> bool {
        (a[0] - b[0]).abs() < epsilon && (a[1] - b[1]).abs() < epsilon
    }

    #[test]
    fn identity_translation_scale_and_composition_apply_right_to_left() {
        let point = [2.0, 3.0];
        assert_eq!(Affine2::IDENTITY.apply(point), point);

        let composed = Affine2::translate(10.0, -5.0).after(Affine2::scale(2.0, 3.0));
        assert_eq!(composed, Affine2::translate(10.0, -5.0) * Affine2::scale(2.0, 3.0));
        assert!(close(composed.apply(point), [14.0, 4.0], 1e-12));
    }

    #[test]
    fn quarter_turn_takes_x_to_y_and_skew_shears_by_tangent() {
        let turned = Affine2::rotate(FRAC_PI_2).apply([1.0, 0.0]);
        assert!(close(turned, [0.0, 1.0], 1e-12));

        let skewed_x = Affine2::skew_x(FRAC_PI_4).apply([0.0, 2.0]);
        assert!(close(skewed_x, [2.0, 2.0], 1e-12));

        let skewed_y = Affine2::skew_y(FRAC_PI_4).apply([3.0, 0.0]);
        assert!(close(skewed_y, [3.0, 3.0], 1e-12));
    }
}
