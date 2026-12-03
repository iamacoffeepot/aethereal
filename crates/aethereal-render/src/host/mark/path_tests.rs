//! A mark's path data: each command, absolute and relative, drawn where SVG draws it; numbers packed as SVG packs them;
//! curves and arcs made quadratic within their tolerance; subpaths closed as SVG fills them; and what does not read
//! refused whole.

use super::path::{Builder, MOST_SEGMENTS, Scanner, parse};
use crate::font::outline::{Contour, Outline, Segment};
use crate::mark::MarkRefused;
use aethereal_math::Affine2;
use aethereal_math::Vec2;

/// How far a curve made quadratic may stray, in the units of these paths: fine enough that a shape's points are read
/// to three places.
const FINE: f64 = 1e-3;

/// The outline the path data `d` draws, unmapped, made quadratic within `tolerance`, or why it was refused.
fn drawn_within(d: &str, tolerance: f64) -> Result<Outline, MarkRefused> {
    let mut builder = Builder::new(tolerance);
    parse(d, &mut builder)?;

    builder.finish()
}

/// The outline the path data `d` draws, unmapped.
fn drawn(d: &str) -> Outline {
    match drawn_within(d, FINE) {
        Ok(outline) => outline,
        Err(why) => panic!("{d:?} draws: {why:?}"),
    }
}

/// The point `along` `segment`.
fn point(segment: Segment, along: f32) -> Vec2 {
    match segment {
        Segment::Line { from, to } => from.lerp(to, along),
        Segment::Quadratic { from, control, to } => {
            let rest = 1.0 - along;
            from * (rest * rest) + control * (2.0 * rest * along) + to * (along * along)
        }
    }
}

/// Points spread along every segment of `outline`, ends included.
fn sampled(outline: &Outline) -> Vec<Vec2> {
    outline
        .contours
        .iter()
        .flat_map(|contour| &contour.segments)
        .flat_map(|&segment| (0_u8..=16).map(move |step| point(segment, f32::from(step) / 16.0)))
        .collect()
}

/// Where each segment of `outline` starts, contour by contour.
fn starts(outline: &Outline) -> Vec<Vec<Vec2>> {
    outline.contours.iter().map(|contour| contour.segments.iter().map(|segment| segment.from()).collect()).collect()
}

/// The point midway along a cubic curve through `points`, as the oracle the curves made of it are checked against.
fn cubic(points: [Vec2; 4], along: f32) -> Vec2 {
    let rest = 1.0 - along;
    let [p0, p1, p2, p3] = points;
    p0 * (rest * rest * rest)
        + p1 * (3.0 * rest * rest * along)
        + p2 * (3.0 * rest * along * along)
        + p3 * (along * along * along)
}

#[test]
fn absolute_relative_and_axis_lines_draw_one_square() {
    // Catches a relative command taken from the origin rather than the pen, and `H` or `V` moving the wrong axis.
    let square = drawn("M0 0 L10 0 L10 10 L0 10 Z");

    for d in ["m0 0 l10 0 l0 10 l-10 0 z", "M0 0 H10 V10 H0 Z", "m0 0 h10 v10 h-10 z"] {
        assert_eq!(drawn(d), square, "{d}");
    }
    assert_eq!(
        starts(&square),
        vec![vec![Vec2::ZERO, Vec2::new(10.0, 0.0), Vec2::new(10.0, 10.0), Vec2::new(0.0, 10.0)]]
    );
}

#[test]
fn numbers_after_a_move_are_lines_and_any_command_repeats_for_its_numbers() {
    // Catches the pairs after a move read as more moves, which would draw nothing, and a command read only once.
    let square = drawn("M0 0 L10 0 L10 10 L0 10 Z");

    assert_eq!(drawn("M0 0 10 0 10 10 0 10z"), square);
    assert_eq!(drawn("m0 0 10 0 0 10 -10 0z"), square);
    assert_eq!(drawn("M0 0 L10 0 10 10 0 10 Z"), square);
}

#[test]
fn numbers_are_read_however_svg_packs_them() {
    // Catches a sign or a second point not starting the next number, an exponent misread, and a trailing point.
    let numbers = Scanner::new("-.5.5 1e-3,1E+2 3. -0").numbers();

    assert_eq!(numbers, Some(vec![-0.5, 0.5, 0.001, 100.0, 3.0, -0.0]));
    assert_eq!(drawn("M0-0L1e1 0 10 1E1 0,10z"), drawn("M0 0 L10 0 L10 10 L0 10 Z"));
}

#[test]
fn an_arcs_flags_are_read_with_nothing_between_them() {
    // Catches flags read as one number, `00` as zero, which leaves the arc a number short.
    assert_eq!(drawn("M0 0a5 5 0 00 10 0"), drawn("M0 0 a5 5 0 0 0 10 0"));
    assert_eq!(drawn("M0 0A5,5,0,1,1,10,0"), drawn("M0 0 A5 5 0 1 1 10 0"));
}

#[test]
fn an_arc_sweeps_the_way_its_flag_says_and_ends_exactly_where_it_is_sent() {
    // Catches the sweep flag turned, which mirrors every arc of a mark, and an arc's end left where its pieces' sum of
    // angles falls, a hair from the next command's start.
    let positive = drawn("M0 0 A5 5 0 0 1 10 0");
    let negative = drawn("M0 0 A5 5 0 0 0 10 0");

    let lowest = |outline: &Outline| sampled(outline).iter().map(|point| point.y).fold(f32::MAX, f32::min);
    let highest = |outline: &Outline| sampled(outline).iter().map(|point| point.y).fold(f32::MIN, f32::max);
    assert!((lowest(&positive) + 5.0).abs() < 1e-2, "{positive:?}");
    assert!((highest(&negative) - 5.0).abs() < 1e-2, "{negative:?}");
    let ends = positive.contours[0].segments.iter().rev().nth(1).map(|segment| segment.to());
    assert_eq!(ends, Some(Vec2::new(10.0, 0.0)));
}

#[test]
fn radii_too_short_to_reach_are_scaled_up_until_they_do() {
    // Catches radii kept too short, which leaves no centre: the arc would read as no number, or not reach its end.
    let arc = drawn("M0 0 A1 1 0 0 1 10 0");

    for point in sampled(&arc).iter().filter(|point| point.y < 0.0) {
        let distance = (*point - Vec2::new(5.0, 0.0)).length();
        assert!((distance - 5.0).abs() < 1e-2, "{point:?} is {distance} from the centre");
    }
}

#[test]
fn arcs_follow_their_ellipse_turned_or_not() {
    // Catches a centre found wrongly, or a quarter's handles, which bow a circle into a squircle, or a turn of the
    // axes applied the wrong way.
    let plain = drawn("M-6 0 A6 3 0 1 1 6 0 A6 3 0 1 1 -6 0 Z");
    let turned = drawn("M0 -6 A6 3 90 1 1 0 6 A6 3 90 1 1 0 -6 Z");

    for point in sampled(&plain) {
        let on = Vec2::new(point.x / 6.0, point.y / 3.0).length();
        assert!((on - 1.0).abs() < 1e-3, "{point:?}");
    }
    for point in sampled(&turned) {
        let on = Vec2::new(point.y / 6.0, point.x / 3.0).length();
        assert!((on - 1.0).abs() < 1e-3, "{point:?}");
    }
}

#[test]
fn an_arc_of_no_radius_is_a_line() {
    // Catches a radius of zero dividing by zero, which would put points that are not numbers in the outline.
    let arc = drawn("M0 0 A0 5 0 0 1 10 0 Z");

    assert!(arc.contours[0].segments.iter().all(|segment| matches!(segment, Segment::Line { .. })), "{arc:?}");
}

#[test]
fn a_cubic_is_followed_within_its_tolerance_by_the_quadratics_made_of_it() {
    // Catches a cubic made one quadratic whatever its bend, or pieces joined at the wrong points.
    let tolerance = 0.01;
    let points = [Vec2::ZERO, Vec2::new(0.0, 10.0), Vec2::new(10.0, 10.0), Vec2::new(10.0, 0.0)];
    let Ok(curve) = drawn_within("M0 0 C0 10 10 10 10 0", tolerance) else {
        panic!("the curve is drawn");
    };
    let truth: Vec<Vec2> = (0_u16..=2000).map(|step| cubic(points, f32::from(step) / 2000.0)).collect();

    // The contour is closed by a line back to the curve's start, which is no part of the curve.
    let pieces: Vec<Segment> = curve.contours[0]
        .segments
        .iter()
        .copied()
        .filter(|segment| matches!(segment, Segment::Quadratic { .. }))
        .collect();
    assert!(pieces.len() > 1, "{curve:?}");
    for point in sampled(&Outline { contours: vec![Contour { segments: pieces }] }) {
        let nearest = truth.iter().map(|on| (*on - point).length()).fold(f32::MAX, f32::min);
        assert!(f64::from(nearest) <= tolerance * 2.0, "{point:?} strays {nearest}");
    }
}

#[test]
fn smooth_curves_reflect_the_last_control_point_only_of_their_own_kind() {
    // Catches `S` reflecting a quadratic's control point, or `T` a cubic's, or either reflecting about the wrong point.
    assert_eq!(drawn("M0 0 C0 10 10 10 10 0 S20 -10 20 0"), drawn("M0 0 C0 10 10 10 10 0 C10 -10 20 -10 20 0"));
    assert_eq!(drawn("M0 0 L5 0 S10 10 10 0"), drawn("M0 0 L5 0 C5 0 10 10 10 0"));
    assert_eq!(drawn("M0 0 Q5 10 10 0 S20 0 20 5"), drawn("M0 0 Q5 10 10 0 C10 0 20 0 20 5"));
    assert_eq!(drawn("M0 0 Q5 10 10 0 T20 0"), drawn("M0 0 Q5 10 10 0 Q15 -10 20 0"));
    assert_eq!(drawn("M0 0 L5 0 T10 5"), drawn("M0 0 L5 0 Q5 0 10 5"));
    assert_eq!(drawn("M0 0 C0 10 10 10 10 0 T20 5"), drawn("M0 0 C0 10 10 10 10 0 Q10 0 20 5"));
}

#[test]
fn relative_curves_and_arcs_are_drawn_from_the_pen() {
    // Catches a relative curve's control points taken from the origin while its end is taken from the pen.
    assert_eq!(drawn("M2 3 q5 10 10 0 t10 0"), drawn("M2 3 Q7 13 12 3 T22 3"));
    assert_eq!(drawn("M2 3 c0 10 10 10 10 0 s10 -10 10 0"), drawn("M2 3 C2 13 12 13 12 3 S22 -7 22 3"));
    assert_eq!(drawn("M2 3 a5 5 0 0 1 10 0"), drawn("M2 3 A5 5 0 0 1 12 3"));
}

#[test]
fn a_close_returns_the_pen_to_its_subpaths_start_and_an_open_subpath_is_closed() {
    // Catches a subpath after `Z` started from where the pen last was, and an open subpath left open, which a field
    // cannot tell the inside of.
    let after_close = drawn("M0 0 L10 0 L10 10 Z L0 10 Z");
    let open = drawn("M0 0 L10 0 L10 10 M20 20 L30 20 L30 30");

    assert_eq!(after_close.contours.len(), 2);
    assert_eq!(after_close.contours[1].segments[0].from(), Vec2::ZERO);
    assert_eq!(open.contours.len(), 2);
    for contour in &open.contours {
        let (Some(first), Some(last)) = (contour.segments.first(), contour.segments.last()) else {
            panic!("each contour has segments");
        };
        assert_eq!(last.to(), first.from());
    }
}

#[test]
fn a_subpath_that_never_leaves_its_point_draws_nothing() {
    // Catches a lone move or a zero-length line kept as a contour, which would make a field of nothing but not refuse
    // the mark as empty.
    assert_eq!(drawn("M0 0 M5 5 Z M1 1 L1 1 z M2 2"), Outline::default());
}

#[test]
fn path_data_that_does_not_read_is_refused_whole() {
    // Catches a path drawn up to its error, as a browser draws it, which this reader promises never to do.
    for d in [
        "L0 0",
        "M0",
        "M0 0 L",
        "M0 0 X1 1",
        "M0 0 Z 1 2",
        "M0 0 L1,",
        "M0 0 A1 1 0 2 0 1 1",
        "M1e999 0",
        "M0 0 L1 2,,3 4",
    ] {
        assert!(matches!(drawn_within(d, FINE), Err(MarkRefused::InvalidPath(_))), "{d}");
    }
}

#[test]
fn a_path_past_the_most_segments_is_refused_as_too_complex() {
    // Catches an outline of any size handed to the field, whose time grows with every segment.
    let zigzag = (0..=MOST_SEGMENTS).map(|step| format!(" L{step} {}", step % 2)).collect::<Vec<_>>().concat();

    let refused = drawn_within(&format!("M0 0{zigzag}"), FINE);

    assert_eq!(refused, Err(MarkRefused::TooComplex { most: MOST_SEGMENTS }));
}

#[test]
fn every_point_of_a_shape_passes_through_its_map_control_points_too() {
    // Catches a curve's control point left unmapped while its ends are mapped, which bends a scaled curve wrongly.
    let mut builder = Builder::new(FINE);
    let mapped = builder.shape(Affine2::translate(1.0, 0.0).after(Affine2::scale(2.0, 3.0)));
    let parsed = mapped.and_then(|()| parse("M0 0 Q1 1 2 0", &mut builder));
    let Ok(outline) = parsed.and_then(|()| builder.finish()) else {
        panic!("the curve is drawn");
    };

    let first = outline.contours[0].segments[0];
    let expected =
        Segment::Quadratic { from: Vec2::new(1.0, 0.0), control: Vec2::new(3.0, 3.0), to: Vec2::new(5.0, 0.0) };
    assert_eq!(first, expected);
}
