//! A mark's transforms (ADR-0061): the affine maps an SVG's `transform` attributes write, read from their lists of
//! `translate`, `scale`, `rotate`, `skewX`, `skewY`, and `matrix`, and composed down the elements that hold them.
//!
//! SVG writes angles in degrees and converts them to radians at this boundary before building [`Affine2`].

use super::path::Scanner;
use crate::mark::MarkRefused;
use aethereal_data::text;
use aethereal_math::Affine2;

/// The map a `transform` attribute's `value` writes: its functions composed in order, so the last is applied first. An
/// empty list moves nothing.
///
/// # Errors
///
/// [`MarkRefused::InvalidAttribute`] naming the attribute and its value, for a function it does not know, a count of
/// numbers its function does not take, or anything that does not read as a transform list.
#[allow(clippy::many_single_char_names, reason = "a matrix's six numbers are named as SVG names them")]
pub fn parse(value: &str) -> Result<Affine2, MarkRefused> {
    let invalid = || MarkRefused::InvalidAttribute(text!("transform={value}"));
    let mut scanner = Scanner::new(value);
    let mut map = Affine2::IDENTITY;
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
            ("translate", &[x]) => Affine2::translate(x, 0.0),
            ("translate", &[x, y]) => Affine2::translate(x, y),
            ("scale", &[both]) => Affine2::scale(both, both),
            ("scale", &[x, y]) => Affine2::scale(x, y),
            ("rotate", &[degrees]) => Affine2::rotate(degrees.to_radians()),
            ("rotate", &[degrees, x, y]) => {
                Affine2::translate(x, y).after(Affine2::rotate(degrees.to_radians())).after(Affine2::translate(-x, -y))
            }
            ("skewX", &[degrees]) => Affine2::skew_x(degrees.to_radians()),
            ("skewY", &[degrees]) => Affine2::skew_y(degrees.to_radians()),
            ("matrix", &[a, b, c, d, e, f]) => Affine2::new(a, b, c, d, e, f),
            _ => return Err(invalid()),
        };
        map = map.after(function);
        scanner.skip_comma_whitespace();
    }

    Ok(map)
}
