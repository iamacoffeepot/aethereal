//! `Text`: the box it measures is the box the renderer lays it out in, as it is made to be drawn.

use super::Text;
use crate::fonts::{Fonts, Texts};
use crate::layout::Layouts;
use crate::style::{Alignment, Length, Style};
use crate::tree::{Node, Segment, Shape, Tree};
use crate::widget::{Draws, Focused, Laid, Lit, Piece, Span, Stateless, TextDraw, Widget};
use crate::widgets::{Column, Flow};
use aethereal_data::Str;
use aethereal_math::{Rect2, Vec2};
use aethereal_render::font::{Font as FontFile, Metrics};
use aethereal_render::text::{Colour, Face, Font, Measured, Outline, Wrap, measure};

/// The renderer's own proportional font.
const SANS: &[u8] = include_bytes!("../../../../aethereal-render/fonts/IBMPlexSans-Regular.ttf");

/// The proportional font's metrics, as the renderer hands them.
fn sans() -> Metrics {
    let Ok(font) = FontFile::read(SANS) else {
        panic!("the renderer's proportional font reads");
    };

    font.metrics().clone()
}

/// What a column `column` styled holds of one text of `text` styled `style`, the column the child of a screen 400 by
/// 300 at a UI scale of 1: the text's border box, and what it draws.
fn drawn(column: Style, text: &str, style: &Style) -> (Rect2, TextDraw) {
    let text = Node::new(Segment::Place(0), Text::new(Str::copy_str(text)), style.clone(), Vec::new());
    let column = Node::new(Segment::Place(0), Column, column, vec![text]);
    let tree = Tree::new(Node::new(Segment::Place(0), Column, Style::default(), vec![column]));
    let mut shape = Shape::default();
    let Ok(flattened) = tree.flat(&mut shape) else {
        panic!("the tree lays out");
    };
    let mut known = Fonts::default();
    known.read(Face::regular(Font::Sans), sans(), Vec::new());
    let mut texts = Texts::default();
    let mut measuring = known.measuring(&mut texts, 1.0);
    let mut layouts = Layouts::default();
    let boxes = layouts.lay_out(&flattened, &[], &mut measuring, (Vec2::new(400.0, 300.0), 1.0), (1, 1)).boxes.clone();

    let laid_box = boxes[2];
    let screen = Rect2::from_origin_size(Vec2::ZERO, Vec2::new(400.0, 300.0));
    let laid = Laid {
        rect: laid_box.rect,
        content: laid_box.content,
        clip: screen,
        extent: laid_box.extent,
        bar: Span::WHOLE,
        scale: 1.0,
    };
    let mut pieces = Vec::new();
    let mut into = Draws::new(&mut pieces, &mut measuring, Focused::No, Lit::No);
    let Some(text) = flattened.nodes[2].node.widget().as_any().downcast_ref::<Text>() else {
        panic!("the third node is the text");
    };
    Widget::draw(text, &Stateless, style, &laid, &mut into);
    let [Piece::Text(drawn)] = pieces.as_slice() else {
        panic!("a text draws one text: {pieces:?}");
    };

    (laid_box.rect, drawn.clone())
}

/// The box the renderer lays `drawn` out in.
fn laid_out(drawn: &TextDraw) -> Measured {
    let mut known = Fonts::default();
    known.read(Face::regular(Font::Sans), sans(), Vec::new());
    let Ok(measured) = measure(&known, drawn.font, drawn.size, &drawn.runs, drawn.wrap) else {
        panic!("Sans's metrics are held");
    };

    measured
}

/// A column `width` logical pixels wide that sets its children at its start, so each is as wide as it measures.
fn column(width: f32) -> Style {
    Style { width: Length::Pixels(width), align_items: Alignment::Start, ..Style::default() }
}

const SENTENCE: &str = "The quick brown fox jumps over the lazy dog";

#[test]
fn a_wrapped_text_is_drawn_in_exactly_the_box_it_measured() {
    // Catches a text made with the wrap width it was offered rather than the width it measured, or unwrapped, so its
    // lines break elsewhere than they were measured to, and it spills out of its box or leaves it half empty.
    let (rect, drawn) = drawn(column(120.0), SENTENCE, &Style::default());

    let laid = laid_out(&drawn);

    assert!(laid.lines > 1, "the sentence wraps at 120 pixels: {laid:?}");
    assert!(matches!(drawn.wrap, Wrap::At { width } if width <= 120.0), "{:?}", drawn.wrap);
    assert_eq!((laid.width.ceil(), laid.height.ceil()), (rect.width(), rect.height()), "drawn as {laid:?} in {rect:?}");
    assert_eq!(drawn.at, rect.min);
}

#[test]
fn a_word_too_long_to_break_draws_at_the_width_offered_and_is_cut_by_its_box() {
    // Catches a text that wraps at the width it measured past its offer, which sets together lines the offer broke
    // apart; and one drawn uncut, so the word spills over what lies beside it.
    let style = Style { width: Length::Pixels(30.0), ..Style::default() };

    let (rect, drawn) = drawn(column(200.0), "Incomprehensibilities", &style);

    assert_eq!(drawn.wrap, Wrap::At { width: 30.0 });
    assert_eq!(rect.width(), 30.0);
    assert_eq!(drawn.clip, rect);
    assert!(laid_out(&drawn).width > 30.0, "the word measures wider than its box");
}

#[test]
fn a_text_with_a_rim_is_padded_by_the_rim_on_every_side() {
    // Catches a rim left out of a text's box, so the rim of its first and last glyphs is drawn over its neighbours and
    // cut by its own clip.
    let outline = Outline::Of { width: 2.0, colour: Colour::BLACK };
    let style = Style { outline, ..Style::default() };

    let (rect, drawn) = drawn(column(400.0), "Gold", &style);

    let laid = laid_out(&drawn);
    assert_eq!((rect.width(), rect.height()), ((laid.width + 4.0).ceil(), (laid.height + 4.0).ceil()));
    assert_eq!(drawn.at, rect.min + Vec2::new(2.0, 2.0));
}

#[test]
fn an_unbroken_text_does_not_wrap_even_when_offered_less_than_its_width() {
    // Catches a single-line label or chip styled with `Flow::Unbroken` breaking at whitespace when subpixel rounding
    // or a narrow container offers slightly less than its natural width.
    let style = Style { text_flow: Flow::Unbroken, ..Style::default() };

    let (rect, drawn) = drawn(column(120.0), SENTENCE, &style);

    let laid = laid_out(&drawn);
    assert_eq!(laid.lines, 1, "unbroken text stays on one line: {laid:?}");
    assert_eq!(drawn.wrap, Wrap::None);
    assert!(rect.width() > 120.0, "unbroken text measures its full single-line width: {rect:?}");
}

#[test]
fn break_word_text_breaks_long_unbroken_token_inside_its_column() {
    // Catches a long unbroken token such as a 64-character hash overflowing a `Flow::BreakWord` text or Markdown bubble.
    let style = Style { text_flow: Flow::BreakWord, ..Style::default() };
    let digest = "(3cc64fc708cf7bca7c115ae64bda61d09173d538f8c9810f592182b5866b2f80)";

    let (rect, drawn) = drawn(column(140.0), digest, &style);

    let laid = laid_out(&drawn);
    assert!(laid.lines > 1, "expected long digest to break across multiple lines: {laid:?}");
    assert!(matches!(drawn.wrap, Wrap::BreakWord { width } if width <= 140.0), "{:?}", drawn.wrap);
    assert!(rect.width() <= 140.0, "text box must stay inside offered column: {rect:?}");
    assert!(laid.width <= 140.0, "laid glyphs must stay inside offered column: {laid:?}");
}

#[test]
fn ellipsis_and_middle_ellipsis_text_stay_single_line_within_narrow_column() {
    let path = "Read workspace/example/src/panels/inspector/mod.rs";
    for (flow, expect_middle) in [(Flow::Ellipsis, false), (Flow::MiddleEllipsis, true)] {
        let style = Style { text_flow: flow, ..Style::default() };
        let (rect, narrow) = drawn(column(140.0), path, &style);
        let laid = laid_out(&narrow);
        assert_eq!(laid.lines, 1, "{flow:?} must stay single-line");
        assert!(rect.width() <= 140.0, "{flow:?} box must stay within 140px: {rect:?}");
        assert!(laid.width <= 140.0, "{flow:?} glyphs must stay within 140px: {}", laid.width);
        if expect_middle {
            assert!(matches!(narrow.wrap, Wrap::MiddleEllipsis { width } if width <= 140.0), "{:?}", narrow.wrap);
        } else {
            assert!(matches!(narrow.wrap, Wrap::Ellipsis { width } if width <= 140.0), "{:?}", narrow.wrap);
        }

        let (_, wide_drawn) = drawn(column(1000.0), path, &style);
        assert_eq!(wide_drawn.wrap, Wrap::None, "{flow:?} uses Wrap::None when text already fits");
    }
}
