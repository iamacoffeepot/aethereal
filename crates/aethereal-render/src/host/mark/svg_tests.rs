//! A mark's SVG: its shapes drawn where SVG draws them, `y` turned up from the `viewBox`'s top, through every transform
//! above them in order; the size it asks for; fills inherited; what is never drawn passed over; and everything a
//! silhouette cannot show refused, named, as is what does not read, on any bytes, without a panic.

use super::Document;
use super::path::MOST_SEGMENTS;
use super::svg::{MOST_DEPTH, read};
use crate::font::outline::{Outline, Segment};
use crate::mark::{MARK_FIELD_SIZE, MarkRefused};
use aethereal_math::{Rect2, Vec2};
use core::str;

/// `body` in an `svg` of a `viewBox` 24 across and down from the origin.
fn document(body: &str) -> String {
    format!(r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24">{body}</svg>"#)
}

/// What `svg` reads as.
fn read_mark(svg: &str) -> Result<Document, MarkRefused> {
    read(svg, MARK_FIELD_SIZE)
}

/// The outline `body` draws, in a 24 by 24 `viewBox`.
fn drawn(body: &str) -> Outline {
    match read_mark(&document(body)) {
        Ok(document) => document.outline,
        Err(why) => panic!("{body:?} draws: {why:?}"),
    }
}

/// What `body`, in a 24 by 24 `viewBox`, is refused as.
fn refused(body: &str) -> MarkRefused {
    match read_mark(&document(body)) {
        Ok(document) => panic!("{body:?} is drawn: {document:?}"),
        Err(why) => why,
    }
}

/// The box around what `body` draws.
fn bounds(body: &str) -> Rect2 {
    let outline = drawn(body);
    let Some(bounds) = outline.bounds() else {
        panic!("{body:?} draws something");
    };

    bounds
}

/// Whether `a` and `b` are the same box, to within a curve's tolerance.
fn near(a: Rect2, b: Rect2) -> bool {
    let close = |a: Vec2, b: Vec2| (a - b).length() < 1e-3;

    close(a.min, b.min) && close(a.max, b.max)
}

/// The box from `min` to `max`.
const fn rect(min: [f32; 2], max: [f32; 2]) -> Rect2 {
    Rect2 { min: Vec2::new(min[0], min[1]), max: Vec2::new(max[0], max[1]) }
}

/// Points spread along every segment of `outline`, ends included.
fn sampled(outline: &Outline) -> Vec<Vec2> {
    let point = |segment: Segment, along: f32| match segment {
        Segment::Line { from, to } => from.lerp(to, along),
        Segment::Quadratic { from, control, to } => {
            let rest = 1.0 - along;
            from * (rest * rest) + control * (2.0 * rest * along) + to * (along * along)
        }
    };

    outline
        .contours
        .iter()
        .flat_map(|contour| &contour.segments)
        .flat_map(|&segment| (0_u8..=16).map(move |step| point(segment, f32::from(step) / 16.0)))
        .collect()
}

#[test]
fn y_is_turned_up_from_the_view_boxs_top_left() {
    // Catches `y` left down, which draws every mark upside down, and a `viewBox`'s origin added rather than taken
    // away.
    let top = bounds(r#"<rect x="2" y="0" width="4" height="2"/>"#);
    let bottom = bounds(r#"<rect x="2" y="22" width="4" height="2"/>"#);
    let Ok(moved) = read_mark(r#"<svg viewBox="10 20 24 24"><rect x="12" y="20" width="4" height="2"/></svg>"#)
        .map(|document| document.outline.bounds())
    else {
        panic!("the moved mark reads");
    };

    assert!(near(top, rect([2.0, -2.0], [6.0, 0.0])), "{top:?}");
    assert!(near(bottom, rect([2.0, -24.0], [6.0, -22.0])), "{bottom:?}");
    assert_eq!(moved, Some(top));
}

#[test]
fn a_mark_asks_for_its_width_and_height_or_its_view_boxs_size() {
    // Catches one given size kept without the other in proportion, and `px` read as a unit refused.
    let size = |attributes: &str| {
        read_mark(&format!(r#"<svg viewBox="0 0 24 12" {attributes}><rect width="1" height="1"/></svg>"#))
            .map(|document| (document.size, document.view_box))
    };

    assert_eq!(size(""), Ok((Vec2::new(24.0, 12.0), Vec2::new(24.0, 12.0))));
    assert_eq!(size(r#"width="48""#), Ok((Vec2::new(48.0, 24.0), Vec2::new(24.0, 12.0))));
    assert_eq!(size(r#"height="6px""#), Ok((Vec2::new(12.0, 6.0), Vec2::new(24.0, 12.0))));
    assert_eq!(size(r#"width="10" height="30""#), Ok((Vec2::new(10.0, 30.0), Vec2::new(24.0, 12.0))));
    assert_eq!(size(r#"width="50%""#), Err(MarkRefused::UnsupportedAttribute(String::from("width=50%"))));
    assert_eq!(size(r#"width="2em""#), Err(MarkRefused::UnsupportedAttribute(String::from("width=2em"))));
}

#[test]
fn a_rect_is_square_or_rounded_one_radius_standing_for_both_each_at_most_half_its_side() {
    // Catches a rounded rect's corners drawn square, `rx` alone left without `ry`, and a radius past half the side
    // drawing a rect that bulges past its box.
    let square = drawn(r#"<rect x="2" y="2" width="20" height="10"/>"#);
    let rounded = drawn(r#"<rect x="2" y="2" width="20" height="10" rx="3" ry="3"/>"#);

    assert_eq!(square.contours[0].segments.len(), 4);
    assert!(square.contours[0].segments.iter().all(|segment| matches!(segment, Segment::Line { .. })));
    assert!(rounded.contours[0].segments.iter().any(|segment| matches!(segment, Segment::Quadratic { .. })));
    assert_eq!(drawn(r#"<rect x="2" y="2" width="20" height="10" rx="3"/>"#), rounded);
    assert_eq!(drawn(r#"<rect x="2" y="2" width="20" height="10" ry="3"/>"#), rounded);
    assert_eq!(
        drawn(r#"<rect x="2" y="2" width="20" height="10" rx="100" ry="100"/>"#),
        drawn(r#"<rect x="2" y="2" width="20" height="10" rx="10" ry="5"/>"#),
    );
    let rounded_bounds = bounds(r#"<rect x="2" y="2" width="20" height="10" rx="3" ry="3"/>"#);
    assert!(near(rounded_bounds, rect([2.0, -12.0], [22.0, -2.0])), "{rounded_bounds:?}");
}

#[test]
fn circles_and_ellipses_lie_on_their_curves_within_the_fields_tolerance() {
    // Catches a circle's centre or radius misread, and an ellipse's radii swapped.
    let circle = drawn(r#"<circle cx="12" cy="10" r="8"/>"#);
    let ellipse = drawn(r#"<ellipse cx="12" cy="12" rx="10" ry="4"/>"#);

    for point in sampled(&circle) {
        let distance = (point - Vec2::new(12.0, -10.0)).length();
        assert!((distance - 8.0).abs() < 0.03, "{point:?} is {distance} from the centre");
    }
    for point in sampled(&ellipse) {
        let on = Vec2::new((point.x - 12.0) / 10.0, (point.y + 12.0) / 4.0).length();
        assert!((on - 1.0).abs() < 0.01, "{point:?}");
    }
}

#[test]
fn a_polygon_is_its_points_closed() {
    // Catches a polygon left open, and its points paired wrongly.
    let triangle = drawn(r#"<polygon points="2,2 22,2 12 20"/>"#);

    let ends: Vec<Vec2> = triangle.contours[0].segments.iter().map(|segment| segment.from()).collect();
    assert_eq!(ends, vec![Vec2::new(2.0, -2.0), Vec2::new(22.0, -2.0), Vec2::new(12.0, -20.0)]);
    assert_eq!(refused(r#"<polygon points="2 2 22"/>"#), MarkRefused::InvalidAttribute(String::from("points=2 2 22")));
}

#[test]
fn transforms_apply_from_the_innermost_out_and_a_list_from_its_last() {
    // Catches a parent's transform applied before its child's, and a list's functions applied in written order.
    let translated_then_scaled =
        bounds(r#"<g transform="translate(10 0)"><g transform="scale(2)"><rect width="1" height="1"/></g></g>"#);
    let scaled_then_translated =
        bounds(r#"<g transform="scale(2)"><g transform="translate(10 0)"><rect width="1" height="1"/></g></g>"#);
    let listed = bounds(r#"<rect width="1" height="1" transform="translate(10 0) scale(2)"/>"#);

    assert!(near(translated_then_scaled, rect([10.0, -2.0], [12.0, 0.0])), "{translated_then_scaled:?}");
    assert!(near(scaled_then_translated, rect([20.0, -2.0], [22.0, 0.0])), "{scaled_then_translated:?}");
    assert!(near(listed, translated_then_scaled), "{listed:?}");
}

#[test]
fn a_rotation_turns_about_its_point_and_a_matrix_maps_as_its_numbers_say() {
    // Catches a rotation's point ignored, which turns a shape about the origin, and a matrix's numbers read in the
    // wrong order.
    let turned = bounds(r#"<rect x="10" y="10" width="2" height="2" transform="rotate(180 12 12)"/>"#);
    let matrix = bounds(r#"<rect width="2" height="1" transform="matrix(1 0 0 1 5 6)"/>"#);
    let skewed = bounds(r#"<rect width="2" height="2" transform="matrix(1 0 1 1 0 0)"/>"#);

    assert!(near(turned, rect([12.0, -14.0], [14.0, -12.0])), "{turned:?}");
    assert!(near(matrix, bounds(r#"<rect width="2" height="1" transform="translate(5,6)"/>"#)), "{matrix:?}");
    assert!(near(skewed, rect([0.0, -2.0], [4.0, 0.0])), "{skewed:?}");
}

#[test]
fn a_fill_is_inherited_until_an_element_says_otherwise() {
    // Catches a group's `fill="none"` ignored, which draws what it hides, and a child's own fill ignored under it.
    let square = r#"<rect width="4" height="4"/>"#;

    assert_eq!(refused(&format!(r#"<g fill="none">{square}</g>"#)), MarkRefused::EmptyMark);
    assert_eq!(refused(r#"<rect width="4" height="4" fill="transparent"/>"#), MarkRefused::EmptyMark);
    for fill in [
        "red",
        "RED",
        "#fff",
        "#ffff",
        "#a1b2c3",
        "#a1b2c3d4",
        "currentColor",
        "rgb(1, 2, 3)",
        "hsl(120deg 50% 50% / 0.5)",
    ] {
        assert_eq!(
            drawn(&format!(r#"<g fill="none"><rect width="4" height="4" fill="{fill}"/></g>"#)),
            drawn(square),
            "{fill}"
        );
    }
}

#[test]
fn what_no_renderer_draws_is_passed_over() {
    // Catches a title, an editor's element or attribute, a comment, or a declaration refused, which would refuse most
    // icons as exported, and a shape shown with `display="none"` drawn.
    let svg = r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE svg PUBLIC "-//W3C//DTD SVG 1.1//EN" "http://www.w3.org/Graphics/SVG/1.1/DTD/svg11.dtd">
<!-- an icon -->
<svg xmlns="http://www.w3.org/2000/svg" xmlns:sodipodi="x" xmlns:inkscape="y" viewBox="0 0 24 24" width="24px"
     version="1.1" aria-hidden="true" data-name="icon" preserveAspectRatio="xMidYMid meet">
  <title>An icon &amp; more</title>
  <desc><b>bold</b> words</desc>
  <metadata><rdf:RDF xmlns:rdf="z"><rdf:Description/></rdf:RDF></metadata>
  <sodipodi:namedview inkscape:zoom="2"><inkscape:grid/></sodipodi:namedview>
  <g id="layer" inkscape:label="Layer" stroke="none" stroke-width="2" fill-rule="nonzero" opacity="1">
    <rect width="4" height="4" fill-opacity="100%"/>
    <rect width="40" height="40" display="none"/>
    <g display="none"><rect width="40" height="40"/></g>
  </g>
</svg>
"#;

    assert_eq!(read_mark(svg).map(|document| document.outline), Ok(drawn(r#"<rect width="4" height="4"/>"#)));
}

#[test]
fn every_element_a_silhouette_cannot_draw_is_refused_by_name() {
    // Catches an element left out without a word: a gradient's shape drawn flat, a mask or clip ignored, a stroke's
    // line or polyline not drawn, text not drawn.
    let elements = [
        "filter",
        "mask",
        "clipPath",
        "style",
        "text",
        "use",
        "defs",
        "linearGradient",
        "radialGradient",
        "animate",
        "script",
        "line",
        "polyline",
        "image",
        "symbol",
        "pattern",
        "marker",
        "switch",
        "foreignObject",
        "a",
        "svg:rect",
    ];

    for element in elements {
        assert_eq!(refused(&format!("<{element}/>")), MarkRefused::UnsupportedElement(String::from(element)));
    }
    let animated = refused(r#"<path d="M0 0 L4 0 L4 4Z"><animate attributeName="d"/></path>"#);
    let nested = refused(r#"<svg viewBox="0 0 1 1"/>"#);
    let rooted = read_mark(r#"<g viewBox="0 0 1 1"/>"#);
    assert_eq!(animated, MarkRefused::UnsupportedElement(String::from("animate")));
    assert_eq!(nested, MarkRefused::UnsupportedElement(String::from("svg")));
    assert_eq!(rooted, Err(MarkRefused::UnsupportedElement(String::from("g"))));
}

#[test]
fn every_attribute_a_silhouette_cannot_draw_is_refused_with_its_value() {
    // Catches a stroke, a paint server, a style sheet's class, an even-odd rule, or an opacity left out without a
    // word, which draws a mark other than the one asked for.
    let attributes = [
        r##"stroke="#000""##,
        r#"stroke="currentColor""#,
        r#"fill="url(#g)""#,
        r#"class="a""#,
        r#"style="fill:red""#,
        r#"clip-path="url(#c)""#,
        r#"mask="url(#m)""#,
        r#"filter="url(#f)""#,
        r#"onclick="go()""#,
        r##"xlink:href="#a""##,
        r#"fill-rule="evenodd""#,
        r#"opacity="0.5""#,
        r#"fill-opacity="50%""#,
        r#"visibility="hidden""#,
        r#"marker-start="url(#m)""#,
        r#"unknown="1""#,
    ];

    for attribute in attributes {
        let (key, value) = attribute.split_once('=').unwrap_or_default();
        let named = format!("{key}={}", value.trim_matches('"'));
        let why = refused(&format!(r#"<rect width="4" height="4" {attribute}/>"#));
        assert_eq!(why, MarkRefused::UnsupportedAttribute(named), "{attribute}");
    }
    let rooted = read_mark(r#"<svg viewBox="0 0 1 1" transform="scale(2)"><rect width="1" height="1"/></svg>"#);
    let aspect = read_mark(r#"<svg viewBox="0 0 1 1" preserveAspectRatio="none"><rect width="1" height="1"/></svg>"#);
    assert_eq!(rooted, Err(MarkRefused::UnsupportedAttribute(String::from("transform=scale(2)"))));
    assert_eq!(aspect, Err(MarkRefused::UnsupportedAttribute(String::from("preserveAspectRatio=none"))));
}

#[test]
fn values_that_do_not_read_are_refused_as_invalid() {
    // Catches a fill, a transform, or a length that is no value drawn as a default, as a browser draws it.
    let invalid = |attribute: &str| refused(&format!(r#"<rect width="4" height="4" {attribute}/>"#));

    assert_eq!(invalid(r#"fill="bogus""#), MarkRefused::InvalidAttribute(String::from("fill=bogus")));
    assert_eq!(invalid(r#"transform="spin(3)""#), MarkRefused::InvalidAttribute(String::from("transform=spin(3)")));
    assert_eq!(
        invalid(r#"transform="scale(1 2 3)""#),
        MarkRefused::InvalidAttribute(String::from("transform=scale(1 2 3)"))
    );
    assert_eq!(invalid(r#"x="left""#), MarkRefused::InvalidAttribute(String::from("x=left")));
    assert_eq!(refused(r#"<rect width="-4" height="4"/>"#), MarkRefused::InvalidAttribute(String::from("width=-4")));
    assert_eq!(refused(r#"<circle r="-1"/>"#), MarkRefused::InvalidAttribute(String::from("r=-1")));
    assert!(matches!(refused(r#"<path d="M0 0 L4"/>"#), MarkRefused::InvalidPath(_)));
}

#[test]
fn text_and_instructions_are_refused_as_what_a_mark_does_not_draw() {
    // Catches text between elements passed over, which a browser would draw nowhere but which says the document is
    // not what it looks like, and a style sheet brought in by an instruction.
    let text = MarkRefused::UnsupportedElement(String::from("text content"));
    let instruction = MarkRefused::UnsupportedElement(String::from("processing instruction"));

    assert_eq!(refused("<g>hi</g>"), text);
    assert_eq!(refused("<g><![CDATA[x]]></g>"), text);
    assert_eq!(refused("<g>&amp;</g>"), text);
    assert_eq!(read_mark(r#"<?xml-stylesheet href="a.css"?><svg viewBox="0 0 1 1"/>"#), Err(instruction));
}

#[test]
fn malformed_xml_is_refused() {
    // Catches a reader that takes what it can of a broken document, and a second root read as more of the first.
    let documents = [
        "",
        "   ",
        r#"<svg viewBox="0 0 1 1"><rect></svg>"#,
        r#"<svg viewBox="0 0 1 1">"#,
        r#"<svg viewBox="0 0 1 1" viewBox="0 0 2 2"/>"#,
        r#"<svg viewBox="0 0 1 1"><rect width="1" height="1"/></svg><svg viewBox="0 0 1 1"/>"#,
        r#"<svg viewBox="0 0 1 1"><rect width="1" height="1" fill="&bogus;"/></svg>"#,
        r#"<svg viewBox="0 0 1 1"></g></svg>"#,
    ];

    for svg in documents {
        assert!(matches!(read_mark(svg), Err(MarkRefused::MalformedXml(_))), "{svg:?}: {:?}", read_mark(svg));
    }
}

#[test]
fn a_view_box_is_required_and_must_be_four_numbers_of_some_size() {
    // Catches a mark with no `viewBox` read in units of nothing, and one of no width dividing by zero.
    let square = |view_box: &str| read_mark(&format!(r#"<svg {view_box}><rect width="1" height="1"/></svg>"#));

    assert_eq!(square(""), Err(MarkRefused::MissingViewBox));
    for value in ["0 0 0 24", "0 0 24", "a b c d", "0 0 -1 1", "0 0 1 1 1"] {
        let view_box = format!(r#"viewBox="{value}""#);
        assert_eq!(square(&view_box), Err(MarkRefused::InvalidViewBox(String::from(value))));
    }
    assert!(square(r#"viewBox="0,0,24,24""#).is_ok());
}

#[test]
fn a_mark_that_fills_nothing_is_refused_as_empty() {
    // Catches a mark of no outline handed to the field, which makes a texture of nothing and says nothing.
    for body in
        ["", r#"<path d=""/>"#, r#"<rect width="0" height="4"/>"#, r#"<circle r="0"/>"#, "<g><title>t</title></g>"]
    {
        assert_eq!(refused(body), MarkRefused::EmptyMark, "{body}");
    }
    assert_eq!(read_mark(r#"<svg viewBox="0 0 1 1"/>"#), Err(MarkRefused::EmptyMark));
}

#[test]
fn groups_past_the_most_depth_are_refused() {
    // Catches nesting kept without a bound, whose stack grows with what the document says.
    let nested = |depth: u32| {
        let open = "<g>".repeat(depth as usize);
        let close = "</g>".repeat(depth as usize);
        read_mark(&document(&format!(r#"{open}<rect width="1" height="1"/>{close}"#)))
    };

    assert!(nested(MOST_DEPTH - 1).is_ok());
    assert_eq!(nested(MOST_DEPTH), Err(MarkRefused::TooDeep { most: MOST_DEPTH }));
}

#[test]
fn shapes_past_the_most_segments_together_are_refused() {
    // Catches a bound counted for each shape alone, which many shapes together pass.
    let squares = MOST_SEGMENTS / 4 + 1;
    let body = r#"<rect width="1" height="1"/>"#.repeat(squares as usize);

    assert_eq!(refused(&body), MarkRefused::TooComplex { most: MOST_SEGMENTS });
}

#[test]
fn no_bytes_panic_the_reader() {
    // Catches an index, a slice, or an unwrap on what the document says: a mark's SVG is untrusted.
    let valid = r##"<?xml version="1.0"?><svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" width="48">
<g transform="translate(1,2) rotate(30 12 12) scale(1.5) skewX(10) matrix(1 0 0 1 0 0)" fill="#123">
<path d="M3 3h5v-2l4 4-4 4V7H3zm10 0q2-3 4 0t4 0c1 2 2 3-1 4s-2 2-3 0a3 2 20 1 1 -4 -1Z"/>
<rect x="1" y="2" width="5" height="6" rx="1"/><circle cx="12" cy="12" r="3"/>
<ellipse cx="5" cy="19" rx="3" ry="1.5e0"/><polygon points="20,20 23,23 20,23"/></g></svg>"##;
    assert!(read_mark(valid).is_ok(), "{:?}", read_mark(valid));

    for end in 0..valid.len() {
        let _ = read_mark(&valid[..end]);
    }
    let alphabet = b"<>/=\"' azMmLlQqCcSsAaTtHhVvZz0123456789.-e,#()gx";
    let mut state: u64 = 0x2545_f491_4f6c_dd1d;
    let mut next = |below: usize| {
        state = state.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        usize::try_from(state >> 33).unwrap_or(0) % below
    };
    for _ in 0..3000 {
        let mut bytes = valid.as_bytes().to_vec();
        for _ in 0..=next(4) {
            let at = next(bytes.len());
            bytes[at] = alphabet[next(alphabet.len())];
        }
        if let Ok(text) = str::from_utf8(&bytes) {
            let _ = read_mark(text);
        }
    }
}
