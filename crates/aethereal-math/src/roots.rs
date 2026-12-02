//! Real roots of quadratic and cubic polynomials in `f64`, stored inline without allocating.

use core::array;
use core::f64::consts::PI;
use core::iter::Take;

/// Up to three real roots of a polynomial, kept on the stack without allocating.
#[derive(Debug, Clone, Copy, PartialEq)]
#[must_use]
pub struct Roots {
    values: [f64; 3],
    count: usize,
}

impl Roots {
    /// No roots.
    pub const NONE: Self = Self { values: [0.0; 3], count: 0 };

    /// The roots `values`.
    fn of<const N: usize>(values: [f64; N]) -> Self {
        let mut roots = Self::NONE;
        roots.values[..N].copy_from_slice(&values);
        roots.count = N;
        roots
    }

    /// How many real roots were found, at most three.
    #[inline]
    #[must_use]
    pub const fn len(self) -> usize {
        self.count
    }

    /// Whether no real root was found.
    #[inline]
    #[must_use]
    pub const fn is_empty(self) -> bool {
        self.count == 0
    }

    /// The roots as a slice.
    #[inline]
    #[must_use]
    pub fn as_slice(&self) -> &[f64] {
        &self.values[..self.count]
    }

    /// Each root in the order found.
    #[inline]
    pub fn iter(self) -> impl Iterator<Item = f64> {
        self.values.into_iter().take(self.count)
    }
}

impl IntoIterator for Roots {
    type Item = f64;
    type IntoIter = Take<array::IntoIter<f64, 3>>;

    fn into_iter(self) -> Self::IntoIter {
        self.values.into_iter().take(self.count)
    }
}

/// The real roots of `a x² + b x + c`: none for an equation true of every `x`, or of none.
///
/// An equation whose quadratic coefficient is zero or negligible beside its linear term (`|b| > 1e12 |a|`) is solved
/// as the linear equation `b x + c = 0`.
pub fn quadratic_roots(a: f64, b: f64, c: f64) -> Roots {
    let linear = a == 0.0 || b.abs() > 1e12 * a.abs();
    if linear {
        if b == 0.0 {
            return Roots::NONE;
        }
        return Roots::of([-c / b]);
    }

    let discriminant = b * b - 4.0 * a * c;
    if discriminant > 0.0 {
        let root = libm::sqrt(discriminant);
        return Roots::of([(-b + root) / (2.0 * a), (-b - root) / (2.0 * a)]);
    }
    if discriminant == 0.0 {
        return Roots::of([-b / (2.0 * a)]);
    }
    Roots::NONE
}

/// The real roots of `a x³ + b x² + c x + d`, by Cardano's and Viète's formulas.
///
/// A cubic whose leading coefficient is zero or tiny beside `b` (`|b / a| >= 1e6`) degrades to [`quadratic_roots`] so
/// nearly quadratic curves do not suffer catastrophic cancellation.
pub fn cubic_roots(a: f64, b: f64, c: f64, d: f64) -> Roots {
    let normed = b / a;
    let is_cubic = a != 0.0 && normed.abs() < 1e6;
    if is_cubic {
        return normed_cubic(normed, c / a, d / a);
    }
    quadratic_roots(b, c, d)
}

/// The real roots of `x³ + a2 x² + a1 x + a0`.
fn normed_cubic(a2: f64, a1: f64, a0: f64) -> Roots {
    let a2_squared = a2 * a2;
    let q = (a2_squared - 3.0 * a1) / 9.0;
    let r = (a2 * (2.0 * a2_squared - 9.0 * a1) + 27.0 * a0) / 54.0;
    let r_squared = r * r;
    let q_cubed = q * q * q;
    let shift = a2 / 3.0;
    if r_squared < q_cubed {
        let angle = libm::acos((r / libm::sqrt(q_cubed)).clamp(-1.0, 1.0));
        let scale = -2.0 * libm::sqrt(q);
        return Roots::of([
            scale * libm::cos(angle / 3.0) - shift,
            scale * libm::cos((angle + 2.0 * PI) / 3.0) - shift,
            scale * libm::cos((angle - 2.0 * PI) / 3.0) - shift,
        ]);
    }

    let magnitude = libm::cbrt(r.abs() + libm::sqrt(r_squared - q_cubed));
    let u = if r < 0.0 {
        magnitude
    } else {
        -magnitude
    };
    let v = if u == 0.0 {
        0.0
    } else {
        q / u
    };
    let one = (u + v) - shift;
    let double = u == v || (u - v).abs() < 1e-12 * (u + v).abs();
    if double {
        return Roots::of([one, -0.5 * (u + v) - shift]);
    }
    Roots::of([one])
}

#[cfg(test)]
mod tests {
    use super::{Roots, cubic_roots, quadratic_roots};

    fn sorted(roots: Roots) -> [f64; 3] {
        let mut out = [f64::INFINITY; 3];
        for (slot, root) in out.iter_mut().zip(roots) {
            *slot = root;
        }
        if out[0] > out[1] {
            out.swap(0, 1);
        }
        if out[1] > out[2] {
            out.swap(1, 2);
        }
        if out[0] > out[1] {
            out.swap(0, 1);
        }
        out
    }

    #[test]
    fn quadratic_handles_two_one_zero_and_degenerate_cases() {
        // Catches swapped signs in the quadratic formula, dropped double roots, or divide-by-zero on linear/constant
        // equations.
        let two = quadratic_roots(1.0, -5.0, 6.0);
        assert_eq!(two.len(), 2);
        let vals = sorted(two);
        assert!((vals[0] - 2.0).abs() < 1e-12);
        assert!((vals[1] - 3.0).abs() < 1e-12);

        let one = quadratic_roots(1.0, -4.0, 4.0);
        assert_eq!(one.len(), 1);
        assert!((one.as_slice()[0] - 2.0).abs() < 1e-12);

        assert!(quadratic_roots(1.0, 0.0, 1.0).is_empty());

        let linear = quadratic_roots(0.0, 2.0, -6.0);
        assert_eq!(linear.len(), 1);
        assert!((linear.as_slice()[0] - 3.0).abs() < 1e-12);

        assert!(quadratic_roots(0.0, 0.0, 5.0).is_empty());
        assert!(quadratic_roots(0.0, 0.0, 0.0).is_empty());
    }

    #[test]
    fn cubic_solves_three_real_one_real_double_and_near_quadratic() {
        // Catches wrong Viète angle shifts, sign errors in Cardano's branch, missed double roots, or cancellation when
        // the leading cubic coefficient is negligible.
        // (x - 1)(x - 2)(x - 3) = x³ - 6x² + 11x - 6
        let three = cubic_roots(1.0, -6.0, 11.0, -6.0);
        assert_eq!(three.len(), 3);
        let vals = sorted(three);
        assert!((vals[0] - 1.0).abs() < 1e-11);
        assert!((vals[1] - 2.0).abs() < 1e-11);
        assert!((vals[2] - 3.0).abs() < 1e-11);

        // x³ - 1 = 0 has one real root at 1.
        let single = cubic_roots(1.0, 0.0, 0.0, -1.0);
        assert_eq!(single.len(), 1);
        assert!((single.as_slice()[0] - 1.0).abs() < 1e-11);

        // (x - 1)²(x + 2) = x³ - 3x + 2 has roots -2 and 1 (double).
        let double = cubic_roots(1.0, 0.0, -3.0, 2.0);
        assert_eq!(double.len(), 2);
        let vals = sorted(double);
        assert!((vals[0] + 2.0).abs() < 1e-11);
        assert!((vals[1] - 1.0).abs() < 1e-11);

        // Tiny leading coefficient degrades cleanly to x² - 5x + 6 = 0.
        let near_quad = cubic_roots(1e-10, 1.0, -5.0, 6.0);
        assert_eq!(near_quad.len(), 2);
        let vals = sorted(near_quad);
        assert!((vals[0] - 2.0).abs() < 1e-9);
        assert!((vals[1] - 3.0).abs() < 1e-9);
    }
}
