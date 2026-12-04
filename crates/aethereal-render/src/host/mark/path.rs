//! A mark's paths (ADR-0061): SVG 1.1's path data read into closed contours of lines and quadratic curves, the outline
//! a field is generated from (ADR-0052). Every point passes through the map of the element that draws it before it is
//! a segment's; a quadratic curve mapped by its points is the curve mapped, so only cubic curves and arcs are made
//! quadratic, after they are mapped, each within a tolerance of the field's texels.
//!
//! A subpath is filled as closed whether or not it ends with `Z`, as SVG fills it, and one that never leaves its first
//! point draws nothing. Path data that goes wrong anywhere is refused whole, never drawn up to its error.

// A fused multiply-add is a library call on a target without the instruction, as wasm32 and baseline x86-64 are, and
// the curves here are made for every element of every mark, as the field's distances are (ADR-0052).
#![allow(clippy::suboptimal_flops)]

use crate::font::outline::{Contour, Outline, Segment};
use crate::mark::MarkRefused;
use aethereal_data::text;
use aethereal_math::{Affine2, CubicBezier, EllipticalArc, Vec2};
use core::{mem, str};

/// The most lines and curves a mark's outline may have: thousands past any icon's, and bounding the time its field
/// takes, which grows with each.
pub const MOST_SEGMENTS: u32 = 4096;

/// The most quadratic curves one cubic curve is made of: enough to follow any cubic within a field's tolerance across
/// the field.
const MOST_PIECES: u32 = 16;

/// A point in a document's units, before or after its map.
pub type Point = [f64; 2];

/// What an outline is built from: an element's subpaths, each started, drawn, and closed by a pen, and mapped as
/// they are drawn; every contour closed so far, and the one being drawn.
#[derive(Debug, Clone)]
pub struct Builder {
    map: Affine2,
    tolerance: f64,
    contours: Vec<Contour>,
    current: Vec<Segment>,
    start: Point,
    pen: Point,
    count: u32,
}

impl Builder {
    /// A builder of nothing yet, making each cubic curve and arc quadratic within `tolerance` of it, in the units
    /// points are mapped to.
    #[must_use]
    pub const fn new(tolerance: f64) -> Self {
        Self {
            map: Affine2::IDENTITY,
            tolerance,
            contours: Vec::new(),
            current: Vec::new(),
            start: [0.0; 2],
            pen: [0.0; 2],
            count: 0,
        }
    }

    /// Begins an element's shape, its points mapped by `map`: the subpath being drawn is closed, and the pen is at
    /// the origin, as each path's is.
    ///
    /// # Errors
    ///
    /// As [`Self::close`]'s.
    pub fn shape(&mut self, map: Affine2) -> Result<(), MarkRefused> {
        self.end_subpath()?;
        self.map = map;
        self.start = [0.0; 2];
        self.pen = [0.0; 2];

        Ok(())
    }

    /// Where the pen is, before its map.
    #[must_use]
    pub const fn pen(&self) -> Point {
        self.pen
    }

    /// Starts a subpath at `to`, closing the one being drawn.
    ///
    /// # Errors
    ///
    /// As [`Self::close`]'s.
    pub fn move_to(&mut self, to: Point) -> Result<(), MarkRefused> {
        self.end_subpath()?;
        self.start = to;
        self.pen = to;

        Ok(())
    }

    /// Draws a line from the pen to `to`.
    ///
    /// # Errors
    ///
    /// [`MarkRefused::TooComplex`] past [`MOST_SEGMENTS`], and [`MarkRefused::InvalidPath`] for a point mapped past
    /// what a field holds.
    pub fn line_to(&mut self, to: Point) -> Result<(), MarkRefused> {
        let from = vector(self.map.apply(self.pen))?;
        let end = vector(self.map.apply(to))?;
        self.pen = to;
        if from == end {
            return Ok(());
        }

        self.push(Segment::Line { from, to: end })
    }

    /// Draws a quadratic curve from the pen towards `control` to `to`.
    ///
    /// # Errors
    ///
    /// As [`Self::line_to`]'s.
    pub fn quad_to(&mut self, control: Point, to: Point) -> Result<(), MarkRefused> {
        let from = vector(self.map.apply(self.pen))?;
        let control = vector(self.map.apply(control))?;
        let end = vector(self.map.apply(to))?;
        self.pen = to;
        if from == control && control == end {
            return Ok(());
        }

        self.push(Segment::Quadratic { from, control, to: end })
    }

    /// Draws a cubic curve from the pen towards `first` and `second` to `to`, as quadratic curves each within the
    /// tolerance of it once mapped: as few as the curve's third derivative, how far it is from a quadratic, allows.
    ///
    /// # Errors
    ///
    /// As [`Self::line_to`]'s.
    pub fn cubic_to(&mut self, first: Point, second: Point, to: Point) -> Result<(), MarkRefused> {
        let curve = CubicBezier::new(
            self.map.apply(self.pen),
            self.map.apply(first),
            self.map.apply(second),
            self.map.apply(to),
        );
        self.pen = to;
        for quad in curve.quadratics(self.tolerance, MOST_PIECES) {
            let segment =
                Segment::Quadratic { from: vector(quad.start)?, control: vector(quad.control)?, to: vector(quad.end)? };
            self.push(segment)?;
        }

        Ok(())
    }

    /// Draws an elliptical arc from the pen to `to`, as SVG's `A` draws it: of `radii`, its axes turned by
    /// `rotation` degrees, the larger or smaller of the two arcs as `large` says, going the positive way round as
    /// `sweep` says. Radii too short to reach are scaled up until they do; a radius of zero draws a line, and an arc
    /// to where it starts draws nothing. Each quarter turn or less is a cubic curve.
    ///
    /// # Errors
    ///
    /// As [`Self::line_to`]'s.
    pub fn arc_to(
        &mut self,
        radii: Point,
        rotation: f64,
        (large, sweep): (bool, bool),
        to: Point,
    ) -> Result<(), MarkRefused> {
        let from = self.pen;
        if from == to {
            return Ok(());
        }
        let Some(arc) = EllipticalArc::from_endpoints(from, to, radii, rotation.to_radians(), large, sweep) else {
            return self.line_to(to);
        };
        for piece in arc.cubics() {
            self.cubic_to(piece.first, piece.second, piece.end)?;
        }

        Ok(())
    }

    /// Closes the subpath being drawn with a line back to where it started, if it is not there, and moves the pen
    /// there: what is drawn next without a move starts a subpath there.
    ///
    /// # Errors
    ///
    /// As [`Self::line_to`]'s.
    pub fn close(&mut self) -> Result<(), MarkRefused> {
        self.end_subpath()?;
        self.pen = self.start;

        Ok(())
    }

    /// The outline drawn, every subpath closed.
    ///
    /// # Errors
    ///
    /// As [`Self::close`]'s.
    pub fn finish(mut self) -> Result<Outline, MarkRefused> {
        self.end_subpath()?;

        Ok(Outline { contours: self.contours })
    }

    /// Closes the subpath being drawn, if it drew anything, with a line from its last point to its first when they
    /// differ, and keeps it.
    fn end_subpath(&mut self) -> Result<(), MarkRefused> {
        let (Some(first), Some(last)) = (self.current.first(), self.current.last()) else {
            return Ok(());
        };
        let (from, to) = (last.to(), first.from());
        if from != to {
            self.push(Segment::Line { from, to })?;
        }
        let segments = mem::take(&mut self.current);
        self.contours.push(Contour { segments });

        Ok(())
    }

    /// Keeps `segment` in the subpath being drawn.
    fn push(&mut self, segment: Segment) -> Result<(), MarkRefused> {
        if self.count >= MOST_SEGMENTS {
            return Err(MarkRefused::TooComplex { most: MOST_SEGMENTS });
        }
        self.count += 1;
        self.current.push(segment);

        Ok(())
    }
}

/// `point` as an outline's point.
///
/// # Errors
///
/// [`MarkRefused::InvalidPath`] for a point past what an `f32` holds, or not a number.
#[allow(clippy::cast_possible_truncation, reason = "checked finite as an f32 after")]
fn vector(point: Point) -> Result<Vec2, MarkRefused> {
    let vector = Vec2::new(point[0] as f32, point[1] as f32);
    if !vector.x.is_finite() || !vector.y.is_finite() {
        return Err(MarkRefused::InvalidPath(text!("a point lies past what a field can hold")));
    }

    Ok(vector)
}

/// What the command before drew, as a smooth curve reflects its last control point.
#[derive(Debug, Clone, Copy)]
enum Before {
    /// A cubic curve, whose second control point was this.
    Cubic(Point),
    /// A quadratic curve, whose control point was this.
    Quadratic(Point),
    /// Anything else.
    Other,
}

/// Draws the path data `d` with `builder`, from a pen at the origin.
///
/// # Errors
///
/// [`MarkRefused::InvalidPath`], saying where, for data that does not begin with a move, a command it does not know,
/// numbers missing or left over, or a number that does not read; and as [`Builder::line_to`]'s.
pub fn parse(d: &str, builder: &mut Builder) -> Result<(), MarkRefused> {
    let mut scanner = Scanner::new(d);
    let mut command: Option<u8> = None;
    let mut before = Before::Other;
    loop {
        scanner.skip_whitespace();
        let Some(next) = scanner.peek() else {
            break;
        };
        let letter = if next.is_ascii_alphabetic() {
            scanner.advance();
            next
        } else {
            match command {
                Some(b'M') => b'L',
                Some(b'm') => b'l',
                Some(b'Z' | b'z') | None => return Err(scanner.invalid("a number where a command belongs")),
                Some(repeated) => repeated,
            }
        };
        let starts = matches!(letter, b'M' | b'm');
        if command.is_none() && !starts {
            return Err(scanner.invalid("path data that does not begin with a move"));
        }
        before = draw(letter, &mut scanner, builder, before)?;
        command = Some(letter);
        let separated = scanner.skip_comma_whitespace();
        let dangling = separated && !scanner.peek().is_some_and(starts_number);
        if dangling {
            return Err(scanner.invalid("a comma before no number"));
        }
    }

    Ok(())
}

/// Draws one command `letter`'s numbers, read from `scanner`, with `builder`, the command before having drawn
/// `before`: what this one drew.
fn draw(letter: u8, scanner: &mut Scanner<'_>, builder: &mut Builder, before: Before) -> Result<Before, MarkRefused> {
    let pen = builder.pen();
    let relative = letter.is_ascii_lowercase();
    let at = |point: Point| {
        if relative {
            [pen[0] + point[0], pen[1] + point[1]]
        } else {
            point
        }
    };
    let drew = match letter.to_ascii_uppercase() {
        b'M' => {
            builder.move_to(at(scanner.pair()?))?;
            Before::Other
        }
        b'L' => {
            builder.line_to(at(scanner.pair()?))?;
            Before::Other
        }
        b'H' => {
            let x = scanner.coordinate()?;
            let x = if relative {
                pen[0] + x
            } else {
                x
            };
            builder.line_to([x, pen[1]])?;
            Before::Other
        }
        b'V' => {
            let y = scanner.coordinate()?;
            let y = if relative {
                pen[1] + y
            } else {
                y
            };
            builder.line_to([pen[0], y])?;
            Before::Other
        }
        b'Q' => {
            let control = at(scanner.pair()?);
            builder.quad_to(control, at(scanner.pair()?))?;
            Before::Quadratic(control)
        }
        b'T' => {
            let control = match before {
                Before::Quadratic(last) => reflected(last, pen),
                Before::Cubic(_) | Before::Other => pen,
            };
            builder.quad_to(control, at(scanner.pair()?))?;
            Before::Quadratic(control)
        }
        b'C' => {
            let first = at(scanner.pair()?);
            let second = at(scanner.pair()?);
            builder.cubic_to(first, second, at(scanner.pair()?))?;
            Before::Cubic(second)
        }
        b'S' => {
            let first = match before {
                Before::Cubic(last) => reflected(last, pen),
                Before::Quadratic(_) | Before::Other => pen,
            };
            let second = at(scanner.pair()?);
            builder.cubic_to(first, second, at(scanner.pair()?))?;
            Before::Cubic(second)
        }
        b'A' => {
            let radii = scanner.pair()?;
            let rotation = scanner.coordinate()?;
            let large = scanner.flag()?;
            let sweep = scanner.flag()?;
            builder.arc_to(radii, rotation, (large, sweep), at(scanner.pair()?))?;
            Before::Other
        }
        b'Z' => {
            builder.close()?;
            Before::Other
        }
        _ => return Err(scanner.invalid(&format!("the unknown command {:?}", char::from(letter)))),
    };

    Ok(drew)
}

/// `point` reflected about `about`.
fn reflected(point: Point, about: Point) -> Point {
    [2.0 * about[0] - point[0], 2.0 * about[1] - point[1]]
}

/// Whether `byte` can start a number.
const fn starts_number(byte: u8) -> bool {
    matches!(byte, b'0'..=b'9' | b'+' | b'-' | b'.')
}

/// A reader of the numbers SVG's attributes write, byte by byte: path data, a `viewBox`, a polygon's points, and a
/// transform list.
#[derive(Debug, Clone)]
pub struct Scanner<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl<'a> Scanner<'a> {
    /// A reader of `text`, from its start.
    #[must_use]
    pub const fn new(text: &'a str) -> Self {
        Self { bytes: text.as_bytes(), at: 0 }
    }

    /// Whether every byte is read.
    #[must_use]
    pub const fn at_end(&self) -> bool {
        self.at >= self.bytes.len()
    }

    /// The next byte, unread.
    #[must_use]
    pub fn peek(&self) -> Option<u8> {
        self.bytes.get(self.at).copied()
    }

    /// Reads past the next byte.
    pub const fn advance(&mut self) {
        self.at += 1;
    }

    /// Reads past `byte`, if it is next: whether it was.
    pub fn eat(&mut self, byte: u8) -> bool {
        let next = self.peek() == Some(byte);
        if next {
            self.advance();
        }

        next
    }

    /// Reads past any whitespace.
    pub fn skip_whitespace(&mut self) {
        while self.peek().is_some_and(|byte| matches!(byte, b' ' | b'\t' | b'\n' | b'\r' | b'\x0c')) {
            self.advance();
        }
    }

    /// Reads past whitespace, at most one comma, and whitespace: whether there was a comma.
    pub fn skip_comma_whitespace(&mut self) -> bool {
        self.skip_whitespace();
        let comma = self.eat(b',');
        self.skip_whitespace();

        comma
    }

    /// Reads the ASCII letters next: none when a letter is not next.
    pub fn word(&mut self) -> &'a str {
        let start = self.at;
        while self.peek().is_some_and(|byte| byte.is_ascii_alphabetic()) {
            self.advance();
        }

        self.bytes.get(start..self.at).and_then(|word| str::from_utf8(word).ok()).unwrap_or_default()
    }

    /// Reads a number as SVG writes one: a sign, digits with or without a point and digits after it, and an exponent,
    /// as `-.5`, `1.`, and `1e-3`; a point after the fraction starts the next number, as `0.5.5` is two. None, reading
    /// nothing, when no number is next or the number is past what an `f64` holds.
    pub fn number(&mut self) -> Option<f64> {
        let start = self.at;
        let mut at = start;
        if matches!(self.bytes.get(at), Some(b'+' | b'-')) {
            at += 1;
        }
        let whole = self.digits(at);
        at += whole;
        let mut fraction = 0;
        if self.bytes.get(at) == Some(&b'.') {
            fraction = self.digits(at + 1);
            if whole > 0 || fraction > 0 {
                at += 1 + fraction;
            }
        }
        if whole == 0 && fraction == 0 {
            return None;
        }
        if matches!(self.bytes.get(at), Some(b'e' | b'E')) {
            let mut exponent = at + 1;
            if matches!(self.bytes.get(exponent), Some(b'+' | b'-')) {
                exponent += 1;
            }
            let digits = self.digits(exponent);
            if digits > 0 {
                at = exponent + digits;
            }
        }
        let number = self
            .bytes
            .get(start..at)
            .and_then(|text| str::from_utf8(text).ok())
            .and_then(|text| text.parse::<f64>().ok())
            .filter(|number| number.is_finite())?;
        self.at = at;

        Some(number)
    }

    /// How many digits follow `at`.
    fn digits(&self, at: usize) -> usize {
        self.bytes.get(at..).map_or(0, |rest| rest.iter().take_while(|byte| byte.is_ascii_digit()).count())
    }

    /// Reads a number, after any whitespace and a comma before it.
    ///
    /// # Errors
    ///
    /// [`MarkRefused::InvalidPath`], saying where, when no number is there.
    pub fn coordinate(&mut self) -> Result<f64, MarkRefused> {
        self.skip_comma_whitespace();
        self.number().ok_or_else(|| self.invalid("a number missing"))
    }

    /// Reads two numbers, as a point.
    ///
    /// # Errors
    ///
    /// As [`Self::coordinate`]'s.
    pub fn pair(&mut self) -> Result<Point, MarkRefused> {
        Ok([self.coordinate()?, self.coordinate()?])
    }

    /// Reads an arc's flag, a lone `0` or `1`, which needs nothing after it before the next number.
    ///
    /// # Errors
    ///
    /// [`MarkRefused::InvalidPath`], saying where, when neither is there.
    pub fn flag(&mut self) -> Result<bool, MarkRefused> {
        self.skip_comma_whitespace();
        let flag = match self.peek() {
            Some(b'0') => false,
            Some(b'1') => true,
            _ => return Err(self.invalid("an arc's flag that is not 0 or 1")),
        };
        self.advance();

        Ok(flag)
    }

    /// Every number left, each after whitespace and a comma, until the end: none when anything but numbers is left.
    pub fn numbers(&mut self) -> Option<Vec<f64>> {
        let mut numbers = Vec::new();
        self.skip_whitespace();
        while !self.at_end() {
            if !numbers.is_empty() {
                self.skip_comma_whitespace();
            }
            numbers.push(self.number()?);
            self.skip_whitespace();
        }

        Some(numbers)
    }

    /// The refusal of path data that went wrong here, as `why` says.
    #[must_use]
    pub fn invalid(&self, why: &str) -> MarkRefused {
        MarkRefused::InvalidPath(text!("at byte {}: {why}", self.at))
    }
}
