//! `Svg`: it measures as its document asks to be drawn once its mark is made and as nothing before, fits its `viewBox`
//! within its box and its field's quad around it, and turns without being laid out again.

use super::Svg;
use crate::fonts::{Fonts, Texts};
use crate::screen::marks::Marks;
use crate::style::Style;
use crate::svg::SvgSource;
use crate::widget::{Draws, Focused, Laid, Lit, MarkDraw, Offer, Offered, Piece, Span, Stateless, Widget};
use crate::widgets::PictureFit;
use aethereal_data::{Budget, from_bytes};
use aethereal_math::{Rect2, Vec2};
use aethereal_render::mark::MarkMade;
use aethereal_render::texture::TextureId;

/// A document the tests show: a square in a `viewBox` 24 by 12.
fn document() -> SvgSource {
    SvgSource::new(r#"<svg viewBox="0 0 24 12"><path d="M0 0h12v12H0z"/></svg>"#)
}

/// The mark of [`document`] as the renderer would answer it: its `viewBox` 24 by 12, asking to be drawn at that size,
/// its field 64 texels across that and 32 down, 4 past it on every side.
fn made() -> MarkMade {
    let Ok(texture) = from_bytes::<TextureId>(&7_u64.to_le_bytes(), &mut Budget::new(8)) else {
        panic!("a texture's id is its number");
    };

    MarkMade {
        texture,
        view_box: Vec2::new(24.0, 12.0),
        size: Vec2::new(24.0, 12.0),
        width: 72,
        height: 40,
        field_size: 64,
        range: 4.0,
    }
}

/// The size `svg` measures at, offered `width` across, at a UI scale of 1, with its document's mark made or not as
/// `marks` holds.
fn measured(svg: &Svg, marks: &Marks, width: Offered) -> Vec2 {
    let fonts = Fonts::default();
    let mut texts = Texts::default();
    let mut measuring = fonts.measuring(&mut texts, 1.0).marking(marks);
    let offer = Offer { width, height: Offered::MaxContent };

    Widget::measure(svg, &Style::default(), &mut measuring, offer)
}

/// What `svg` draws laid in `rect`, at a UI scale of 1, its document's mark made.
fn drawn(svg: &Svg, rect: Rect2) -> Vec<Piece> {
    let fonts = Fonts::default();
    let mut texts = Texts::default();
    let marks = Marks::of(&[(document().id(), made())]);
    let mut measuring = fonts.measuring(&mut texts, 1.0).marking(&marks);
    let laid = Laid { rect, content: rect, clip: rect, extent: Vec2::ZERO, bar: Span::WHOLE, scale: 1.0 };
    let mut pieces = Vec::new();
    svg.draw(&Stateless, &Style::default(), &laid, &mut Draws::new(&mut pieces, &mut measuring, Focused::No, Lit::No));

    pieces
}

#[test]
fn an_svg_measures_as_its_document_asks_once_its_mark_is_made_and_as_nothing_before() {
    // Catches a size taken before the mark is made, which lays the screen out at a guess and jumps when it comes, and
    // a mark squeezed to a width without the least height a picture keeps, which a list's scroll counts it at.
    let svg = Svg::new(document());
    let marks = Marks::of(&[(document().id(), made())]);

    assert_eq!(measured(&svg, &Marks::default(), Offered::AtMost(100.0)), Vec2::ZERO);
    assert_eq!(measured(&svg, &marks, Offered::AtMost(100.0)), Vec2::new(24.0, 12.0));
    assert_eq!(measured(&svg, &marks, Offered::AtMost(12.0)), Vec2::new(12.0, 12.0));
}

#[test]
fn an_svg_fits_its_view_box_within_its_box_centred_with_its_field_s_quad_reaching_past_it() {
    // Catches the field's quad drawn over the viewBox alone, which squeezes the field's padding into the icon and
    // shrinks it, a quad not centred in its box, and a turn about another point than its middle.
    let svg = Svg::new(document()).fit(PictureFit::Contain).turned(1.0);
    let rect = Rect2::from_origin_size(Vec2::ZERO, Vec2::new(48.0, 48.0));

    let pieces = drawn(&svg, rect);

    let [Piece::Mark(MarkDraw { rect: quad, view_box, pivot, angle, span, .. })] = pieces.as_slice() else {
        panic!("one mark is drawn: {pieces:?}");
    };
    // 48 across, 24 down, centred: 64 texels across the viewBox make 4 texels 3 pixels past it on every side.
    let shown = Rect2 { min: Vec2::new(0.0, 12.0), max: Vec2::new(48.0, 36.0) };
    let expected = Rect2 { min: shown.min - Vec2::new(3.0, 3.0), max: shown.max + Vec2::new(3.0, 3.0) };
    let close = |a: Rect2, b: Rect2| (a.min - b.min).length() < 1e-4 && (a.max - b.max).length() < 1e-4;
    assert!(close(*quad, expected), "{quad:?}");
    assert_eq!(*view_box, made().view_box_uv());
    assert_eq!((*pivot, *angle, *span), (Vec2::new(24.0, 24.0), 1.0, 8.0));
}

#[test]
fn a_turn_alone_does_not_lay_an_svg_out_again() {
    // Catches an icon spinning to show work laying its whole screen out every frame, as its angle is drawing's alone;
    // and a change of document or fit missed, which keeps a box laid out for the last one.
    let still = Svg::new(document());

    assert!(still.same_layout(&Svg::new(document()).turned(2.0)));
    assert!(!still.same_layout(&Svg::new(document()).fit(PictureFit::Contain)));
    assert!(!still.same_layout(&Svg::new("<svg/>")));
}
