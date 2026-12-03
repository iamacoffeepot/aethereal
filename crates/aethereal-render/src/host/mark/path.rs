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

use super::transform::Affine;
use crate::font::outline::{Contour, Outline, Segment};
use crate::mark::MarkRefused;
use aethereal_math::Vec2;
use core::f64::consts::{FRAC_PI_2, TAU};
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
    map: Affine,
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
            map: Affine::IDENTITY,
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
    pub fn shape(&mut self, map: Affine) -> Result<(), MarkRefused> {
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
        let points = [self.pen, first, second, to].map(|point| self.map.apply(point));
        self.pen = to;
        let [start, one, two, end] = points;
        if start == one && one == two && two == end {
            return Ok(());
        }

        // A cubic differs from the nearest quadratic by at most √3/36 of |P3 − 3P2 + 3P1 − P0|, and a piece of it
        // 1/n of its length by 1/n³ of that.
        let third = [0, 1].map(|axis| end[axis] - 3.0 * two[axis] + 3.0 * one[axis] - start[axis]);
        let error = 3.0_f64.sqrt() / 36.0 * third[0].hypot(third[1]);
        let pieces = pieces(error / self.tolerance);
        let mut from = start;
        for piece in 1..=pieces {
            let (low, high) = (f64::from(piece - 1) / f64::from(pieces), f64::from(piece) / f64::from(pieces));
            let next = if piece == pieces {
                end
            } else {
                cubic(points, high)
            };
            let step = (high - low) / 3.0;
            let (leaving, arriving) = (tangent(points, low), tangent(points, high));
            let near = [0, 1].map(|axis| from[axis] + step * leaving[axis]);
            let far = [0, 1].map(|axis| next[axis] - step * arriving[axis]);
            let control = [0, 1].map(|axis| (3.0 * (near[axis] + far[axis]) - from[axis] - next[axis]) / 4.0);
            let segment = Segment::Quadratic { from: vector(from)?, control: vector(control)?, to: vector(next)? };
            self.push(segment)?;
            from = next;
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
        let (mut rx, mut ry) = (radii[0].abs(), radii[1].abs());
        if rx == 0.0 || ry == 0.0 {
            return self.line_to(to);
        }

        // The endpoints to the centre, as SVG's implementation notes, F.6.5 and F.6.6, find it.
        let (sin, cos) = rotation.to_radians().sin_cos();
        let (half_x, half_y) = ((from[0] - to[0]) / 2.0, (from[1] - to[1]) / 2.0);
        let x1 = cos * half_x + sin * half_y;
        let y1 = -sin * half_x + cos * half_y;
        let reach = (x1 * x1) / (rx * rx) + (y1 * y1) / (ry * ry);
        if reach > 1.0 {
            let grow = reach.sqrt();
            rx *= grow;
            ry *= grow;
        }
        let over = (rx * rx).mul_add(ry * ry, -(rx * rx * y1 * y1) - ry * ry * x1 * x1);
        let under = (rx * rx).mul_add(y1 * y1, ry * ry * x1 * x1);
        let root = (over / under).max(0.0).sqrt();
        let root = if large == sweep {
            -root
        } else {
            root
        };
        let turned = [root * rx * y1 / ry, -root * ry * x1 / rx];
        let centre = [
            cos * turned[0] - sin * turned[1] + f64::midpoint(from[0], to[0]),
            sin * turned[0] + cos * turned[1] + f64::midpoint(from[1], to[1]),
        ];
        let start = [(x1 - turned[0]) / rx, (y1 - turned[1]) / ry];
        let end = [(-x1 - turned[0]) / rx, (-y1 - turned[1]) / ry];
        let first = start[1].atan2(start[0]);
        let mut sweep_angle =
            (start[0] * end[1] - start[1] * end[0]).atan2(start[0].mul_add(end[0], start[1] * end[1]));
        if !sweep && sweep_angle > 0.0 {
            sweep_angle -= TAU;
        }
        if sweep && sweep_angle < 0.0 {
            sweep_angle += TAU;
        }

        let ellipse = Ellipse { centre, radii: [rx, ry], sin, cos };
        let pieces = quarters(sweep_angle);
        let step = sweep_angle / f64::from(pieces);
        let handle = 4.0 / 3.0 * (step / 4.0).tan();
        for piece in 0..pieces {
            let low = first + step * f64::from(piece);
            let high = low + step;
            let next = if piece + 1 == pieces {
                to
            } else {
                ellipse.point(high)
            };
            let here = self.pen;
            let (leaving, arriving) = (ellipse.tangent(low), ellipse.tangent(high));
            let near = [0, 1].map(|axis| here[axis] + handle * leaving[axis]);
            let far = [0, 1].map(|axis| next[axis] - handle * arriving[axis]);
            self.cubic_to(near, far, next)?;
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

/// An ellipse: its centre, its radii, and the sine and cosine of the turn of its axes.
#[derive(Debug, Clone, Copy)]
struct Ellipse {
    centre: Point,
    radii: Point,
    sin: f64,
    cos: f64,
}

impl Ellipse {
    /// Its point at `angle`, from its turned `x` axis.
    fn point(self, angle: f64) -> Point {
        let (sin, cos) = angle.sin_cos();
        let [rx, ry] = self.radii;
        [
            self.centre[0] + rx * cos * self.cos - ry * sin * self.sin,
            self.centre[1] + rx * cos * self.sin + ry * sin * self.cos,
        ]
    }

    /// How its point moves as `angle` grows, at `angle`.
    fn tangent(self, angle: f64) -> Point {
        let (sin, cos) = angle.sin_cos();
        let [rx, ry] = self.radii;
        [-rx * sin * self.cos - ry * cos * self.sin, -rx * sin * self.sin + ry * cos * self.cos]
    }
}

/// How many quadratic pieces a cubic needs, its error from one quadratic `ratio` times the tolerance: the cube root,
/// as a piece's error falls with the cube of its share, from one to [`MOST_PIECES`].
#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss, reason = "clamped from one to a few pieces before")]
fn pieces(ratio: f64) -> u32 {
    if ratio.is_nan() {
        return MOST_PIECES;
    }

    ratio.cbrt().ceil().clamp(1.0, f64::from(MOST_PIECES)) as u32
}

/// How many arcs of a quarter turn or less an arc of `angle` radians is made of: one to four.
#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "an arc's sweep is at most a turn, clamped to four quarters"
)]
fn quarters(angle: f64) -> u32 {
    (angle.abs() / FRAC_PI_2 - 1e-9).ceil().clamp(1.0, 4.0) as u32
}

/// The point at `along` the cubic curve through `points`.
fn cubic(points: [Point; 4], along: f64) -> Point {
    let rest = 1.0 - along;
    let weights = [rest * rest * rest, 3.0 * rest * rest * along, 3.0 * rest * along * along, along * along * along];
    [0, 1].map(|axis| points.iter().zip(weights).map(|(point, weight)| point[axis] * weight).sum())
}

/// How the cubic curve through `points` moves at `along`: its derivative.
fn tangent(points: [Point; 4], along: f64) -> Point {
    let rest = 1.0 - along;
    let [p0, p1, p2, p3] = points;
    [0, 1].map(|axis| {
        3.0 * rest * rest * (p1[axis] - p0[axis])
            + 6.0 * rest * along * (p2[axis] - p1[axis])
            + 3.0 * along * along * (p3[axis] - p2[axis])
    })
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
        return Err(MarkRefused::InvalidPath(String::from("a point lies past what a field can hold")));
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
        MarkRefused::InvalidPath(format!("at byte {}: {why}", self.at))
    }
}
