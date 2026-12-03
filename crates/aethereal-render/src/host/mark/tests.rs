//! A mark's field on its canvas: inside where the document fills and outside elsewhere, a hole read as outside, the
//! `viewBox` where the drawing side reckons it, and a document refused when no field is made of it.

use super::*;
use crate::font::outline::{Contour, Segment};
use crate::mark::{MarkMade, MarkRefused};
use crate::texture::TextureId;
use aethereal_math::Vec2;
use core::f32::consts::TAU;

/// A contour through `corners`, in the document's units with `y` down as an SVG writes them, closed.
fn contour(corners: &[(f32, f32)]) -> Contour {
    let points: Vec<Vec2> = corners.iter().map(|&(x, y)| Vec2::new(x, -y)).collect();
    let segments = (0..points.len())
        .map(|index| Segment::Line { from: points[index], to: points[(index + 1) % points.len()] })
        .collect();

    Contour { segments }
}

/// A circle about `centre`, `radius` across, `y` down, of quadratic curves, wound as `clockwise` says on the screen.
fn circle(centre: (f32, f32), radius: f32, clockwise: bool) -> Contour {
    let pieces = 16_u16;
    let step = TAU / f32::from(pieces);
    let turn = if clockwise {
        1.0
    } else {
        -1.0
    };
    let at = |angle: f32, reach: f32| {
        Vec2::new(reach.mul_add(angle.cos(), centre.0), -(turn * reach).mul_add(angle.sin(), centre.1))
    };
    let segments = (0..pieces)
        .map(|piece| {
            let start = f32::from(piece) * step;
            let control = at(start + step / 2.0, radius / (step / 2.0).cos());
            Segment::Quadratic { from: at(start, radius), control, to: at(start + step, radius) }
        })
        .collect();

    Contour { segments }
}

/// A document of `contours` in a `viewBox` `width` by `height`, drawn at its `viewBox`'s size.
fn document(width: f32, height: f32, contours: Vec<Contour>) -> Document {
    let view_box = Vec2::new(width, height);

    Document { outline: Outline { contours }, view_box, size: view_box }
}

/// The field of `document`, at the render root's size and padding.
fn made(document: &Document) -> Field {
    let Ok(field) = field(document, MARK_FIELD_SIZE, MARK_PADDING) else {
        panic!("a field is made of the document");
    };

    field
}

/// The median of `field`'s nearest texel to the point `x` across and `y` down the `viewBox`, in its units: above 0.5
/// inside what the document fills. The test's own reckoning of where the `viewBox` lies on the canvas.
#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss, reason = "a point on a small canvas")]
fn median_at(field: &Field, x: f32, y: f32) -> f32 {
    #[allow(clippy::cast_precision_loss, reason = "a field's size is exact in an f32")]
    let scale = MARK_FIELD_SIZE as f32 / field.view_box.x.max(field.view_box.y);
    #[allow(clippy::cast_precision_loss, reason = "the padding is exact in an f32")]
    let padding = MARK_PADDING as f32;
    let column = x.mul_add(scale, padding).floor() as usize;
    let row = y.mul_add(scale, padding).floor() as usize;
    let at = (row * field.width as usize + column) * 4;
    let [red, green, blue] = [0, 1, 2].map(|channel| f32::from(field.rgba[at + channel]) / 255.0);

    red.min(green).max(red.max(green).min(blue))
}

#[test]
fn a_square_reads_inside_where_it_lies_in_its_view_box_and_outside_around_it() {
    // Catches the field laid on the canvas off by its origin, or with `y` turned: the square in the top left quarter
    // would read where the bottom left or another quarter is.
    let square = document(24.0, 24.0, vec![contour(&[(2.0, 2.0), (10.0, 2.0), (10.0, 10.0), (2.0, 10.0)])]);

    let field = made(&square);

    let read = [(6.0, 6.0), (18.0, 6.0), (6.0, 18.0), (18.0, 18.0)].map(|(x, y)| median_at(&field, x, y) > 0.5);
    assert_eq!(read, [true, false, false, false]);
}

#[test]
fn a_circle_reads_inside_at_its_centre_and_near_half_on_its_edge() {
    // Catches a field whose distances are scaled wrongly against the canvas: its edge would read far from 0.5.
    let round = document(32.0, 32.0, vec![circle((16.0, 16.0), 10.0, true)]);

    let field = made(&round);

    assert!(median_at(&field, 16.0, 16.0) > 0.9);
    assert!(median_at(&field, 2.0, 2.0) < 0.1);
    let edge = median_at(&field, 26.0, 16.0);
    assert!((edge - 0.5).abs() < 0.15, "the edge reads {edge}");
}

#[test]
fn a_ring_reads_outside_in_its_hole_whichever_way_its_outer_contour_winds() {
    // Catches a hole filled, as a field signed by one contour alone fills it, and a field turned whole when the outer
    // contour winds the other way from a font's.
    for clockwise in [true, false] {
        let ring =
            document(40.0, 40.0, vec![circle((20.0, 20.0), 16.0, clockwise), circle((20.0, 20.0), 8.0, !clockwise)]);

        let field = made(&ring);

        let read = [(20.0, 20.0), (20.0, 8.0), (2.0, 2.0)].map(|(x, y)| median_at(&field, x, y) > 0.5);
        assert_eq!(read, [false, true, false], "wound clockwise: {clockwise}");
    }
}

#[test]
fn a_square_s_field_differs_between_its_channels_so_its_corners_stay_sharp() {
    // Catches a field generated in one channel, or its channels copied alike onto the canvas, which rounds every corner.
    let square = document(24.0, 24.0, vec![contour(&[(4.0, 4.0), (20.0, 4.0), (20.0, 20.0), (4.0, 20.0)])]);

    let field = made(&square);

    let differing = field.rgba.chunks_exact(4).filter(|texel| texel[0] != texel[1] || texel[1] != texel[2]).count();
    assert!(differing > 0);
    assert!(field.rgba.chunks_exact(4).all(|texel| texel[3] == u8::MAX), "every texel is opaque");
}

#[test]
fn the_view_box_lies_on_the_canvas_where_a_mark_made_says_it_does() {
    // Catches the canvas sized or padded otherwise than `MarkMade::view_box_uv` reckons, which a drawing side reads to
    // place the field: a wide mark would be drawn stretched or shifted.
    let wide = document(48.0, 24.0, vec![contour(&[(0.0, 0.0), (48.0, 0.0), (48.0, 24.0), (0.0, 24.0)])]);
    let field = made(&wide);
    let mark = MarkMade {
        texture: TextureId { id: 1 },
        view_box: field.view_box,
        size: field.size,
        width: field.width,
        height: field.height,
        field_size: MARK_FIELD_SIZE,
        #[allow(clippy::cast_precision_loss, reason = "the padding is exact in an f32")]
        range: MARK_PADDING as f32,
    };

    let uv = mark.view_box_uv();

    #[allow(clippy::cast_precision_loss, reason = "a canvas's sides are exact in an f32")]
    let (across, down) = (field.width as f32, field.height as f32);
    let texels = |at: Vec2| Vec2::new(at.x * across, at.y * down);
    let (from, to) = (texels(uv.min), texels(uv.max));
    // The square fills the viewBox exactly, so its edges are its edges: 0.5 there, and inside within them.
    let inside = median_at(&field, 24.0, 12.0) > 0.5;
    assert!(inside);
    #[allow(clippy::cast_precision_loss, reason = "the padding and field size are exact in an f32")]
    let expected = (
        Vec2::new(MARK_PADDING as f32, MARK_PADDING as f32),
        Vec2::new(MARK_PADDING as f32 + 64.0, MARK_PADDING as f32 + 32.0),
    );
    assert_eq!((from, to), expected);
    assert_eq!(
        (field.width, field.height),
        (MARK_FIELD_SIZE + 2 * MARK_PADDING, MARK_FIELD_SIZE / 2 + 2 * MARK_PADDING)
    );
}

#[test]
fn a_mark_that_fills_nothing_or_reaches_far_past_its_view_box_is_refused() {
    // Catches a mark of no outline made a texture of no texels, and one whose field the generator gave up on drawn as
    // nothing, unsaid.
    let empty = document(24.0, 24.0, Vec::new());
    let far = document(24.0, 24.0, vec![contour(&[(0.0, 0.0), (5000.0, 0.0), (5000.0, 5000.0), (0.0, 5000.0)])]);

    assert_eq!(field(&empty, MARK_FIELD_SIZE, MARK_PADDING), Err(MarkRefused::EmptyMark));
    assert!(matches!(field(&far, MARK_FIELD_SIZE, MARK_PADDING), Err(MarkRefused::GenerationFailed(_))));
}

#[test]
fn bytes_past_the_most_or_not_utf8_are_refused_before_they_are_read() {
    // Catches a document of any length read, which bounds neither memory nor the field's time, and bytes that are not
    // text read as if they were.
    let long = vec![b' '; usize::try_from(MOST_MARK_BYTES).unwrap_or(0) + 1];

    assert_eq!(make(&long), Err(MarkRefused::TooLarge { bytes: MOST_MARK_BYTES + 1, most: MOST_MARK_BYTES }));
    assert!(matches!(make(&[0xff, 0xfe, b'<']), Err(MarkRefused::MalformedXml(_))));
}

#[test]
fn an_svg_ring_is_made_into_a_field_inside_on_its_band_and_its_corner_and_outside_in_its_hole_and_elsewhere() {
    // Catches the reader and the canvas disagreeing on which way `y` runs or where the viewBox's top is, which would
    // draw the corner's square at the bottom, and a hole wound against its band filled.
    let svg = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24">
        <path d="M2 2H22V22H2Z M8 8V16H16V8Z"/>
        <rect width="1.5" height="1.5"/>
    </svg>"#;

    let Ok(field) = make(svg) else {
        panic!("the ring is made");
    };

    let read = [(5.0, 12.0), (0.75, 0.75), (12.0, 12.0), (0.75, 23.25), (23.25, 0.75)]
        .map(|(x, y)| median_at(&field, x, y) > 0.5);
    assert_eq!(read, [true, true, false, false, false]);
}
