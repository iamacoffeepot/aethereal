//! A mark's transforms (ADR-0061): the affine maps an SVG's `transform` attributes write, read from their lists of
//! `translate`, `scale`, `rotate`, `skewX`, `skewY`, and `matrix`, and composed down the elements that hold them.
//!
//! The arithmetic is `f64`, as the path's is: a point passes through every transform above it before it is a texel.

// A fused multiply-add is a library call on a target without the instruction, as wasm32 and baseline x86-64 are.
#![allow(clippy::suboptimal_flops)]

use super::path::Scanner;
use crate::mark::MarkRefused;

/// An affine map of the plane, as SVG writes `matrix(a b c d e f)`: a point `(x, y)` goes to
/// `(a x + c y + e, b x + d y + f)`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Affine {
    pub a: f64,
    pub b: f64,
    pub c: f64,
    pub d: f64,
    pub e: f64,
    pub f: f64,
}

impl Affine {
    /// The map that moves nothing.
    pub const IDENTITY: Self = Self { a: 1.0, b: 0.0, c: 0.0, d: 1.0, e: 0.0, f: 0.0 };

    /// The map that moves every point by `x` across and `y` down.
    #[must_use]
    pub const fn translate(x: f64, y: f64) -> Self {
        Self { e: x, f: y, ..Self::IDENTITY }
    }

    /// The map that scales by `x` across and `y` down, about the origin.
    #[must_use]
    pub const fn scale(x: f64, y: f64) -> Self {
        Self { a: x, d: y, ..Self::IDENTITY }
    }

    /// The map that turns by `degrees` about the origin, from `x` towards `y`: clockwise on a screen, as SVG turns.
    #[must_use]
    pub fn rotate(degrees: f64) -> Self {
        let (sin, cos) = degrees.to_radians().sin_cos();
        Self { a: cos, b: sin, c: -sin, d: cos, e: 0.0, f: 0.0 }
    }

    /// The map that slants along `x` by `degrees`.
    #[must_use]
    pub fn skew_x(degrees: f64) -> Self {
        Self { c: degrees.to_radians().tan(), ..Self::IDENTITY }
    }

    /// The map that slants along `y` by `degrees`.
    #[must_use]
    pub fn skew_y(degrees: f64) -> Self {
        Self { b: degrees.to_radians().tan(), ..Self::IDENTITY }
    }

    /// This map after `first`: a point is mapped by `first`, then by this, as SVG composes a parent's transform with
    /// its child's, and a list's functions from the last.
    #[must_use]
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

    /// Where it maps the point `(x, y)`.
    #[must_use]
    pub fn apply(self, [x, y]: [f64; 2]) -> [f64; 2] {
        [self.a * x + self.c * y + self.e, self.b * x + self.d * y + self.f]
    }
}

/// The map a `transform` attribute's `value` writes: its functions composed in order, so the last is applied first. An
/// empty list moves nothing.
///
/// # Errors
///
/// [`MarkRefused::InvalidAttribute`] naming the attribute and its value, for a function it does not know, a count of
/// numbers its function does not take, or anything that does not read as a transform list.
#[allow(clippy::many_single_char_names, reason = "a matrix's six numbers are named as SVG names them")]
pub fn parse(value: &str) -> Result<Affine, MarkRefused> {
    let invalid = || MarkRefused::InvalidAttribute(format!("transform={value}"));
    let mut scanner = Scanner::new(value);
    let mut map = Affine::IDENTITY;
    scanner.skip_whitespace();
    while !scanner.at_end() {
        let name = scanner.word();
        scanner.skip_whitespace();
        if !scanner.eat(b'(') {
            return Err(invalid());
        }
        let mut numbers = Vec::new();
        scanner.skip_whitespace();
        while !scanner.eat(b')') {
            let Some(number) = scanner.number() else {
                return Err(invalid());
            };
            numbers.push(number);
            scanner.skip_comma_whitespace();
            if numbers.len() > 6 {
                return Err(invalid());
            }
        }
        let function = match (name, numbers.as_slice()) {
            ("translate", &[x]) => Affine::translate(x, 0.0),
            ("translate", &[x, y]) => Affine::translate(x, y),
            ("scale", &[both]) => Affine::scale(both, both),
            ("scale", &[x, y]) => Affine::scale(x, y),
            ("rotate", &[degrees]) => Affine::rotate(degrees),
            ("rotate", &[degrees, x, y]) => {
                Affine::translate(x, y).after(Affine::rotate(degrees)).after(Affine::translate(-x, -y))
            }
            ("skewX", &[degrees]) => Affine::skew_x(degrees),
            ("skewY", &[degrees]) => Affine::skew_y(degrees),
            ("matrix", &[a, b, c, d, e, f]) => Affine { a, b, c, d, e, f },
            _ => return Err(invalid()),
        };
        map = map.after(function);
        scanner.skip_comma_whitespace();
    }

    Ok(map)
}
