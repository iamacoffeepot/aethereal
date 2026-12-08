//! Tests for LaTeX math parsing, inline formatting, 2D box layout geometry, and Markdown integration.

use super::{MathNode, MathOp, format_inline, layout, parse};
use crate::fonts::{Fonts, Texts};
use crate::markdown::{Body, Document};
use aethereal_render::font::{Font as FontFile, Metrics as FontMetrics};
use aethereal_render::text::{Face, Font, Slant, Weight};

const SANS_REGULAR: &[u8] = include_bytes!("../../../aethereal-render/fonts/IBMPlexSans-Regular.ttf");
const SANS_ITALIC: &[u8] = include_bytes!("../../../aethereal-render/fonts/IBMPlexSans-Italic.ttf");
const SANS_BOLD: &[u8] = include_bytes!("../../../aethereal-render/fonts/IBMPlexSans-Bold.ttf");
const SANS_BOLD_ITALIC: &[u8] = include_bytes!("../../../aethereal-render/fonts/IBMPlexSans-BoldItalic.ttf");

fn font_metrics(bytes: &[u8]) -> FontMetrics {
    FontFile::read(bytes).expect("bundled font metrics").metrics().clone()
}

fn test_fonts() -> Fonts {
    let mut fonts = Fonts::default();
    fonts.read(
        Face { font: Font::Sans, weight: Weight::Regular, slant: Slant::Upright },
        font_metrics(SANS_REGULAR),
        Vec::new(),
    );
    fonts.read(
        Face { font: Font::Sans, weight: Weight::Regular, slant: Slant::Italic },
        font_metrics(SANS_ITALIC),
        Vec::new(),
    );
    fonts.read(
        Face { font: Font::Sans, weight: Weight::Bold, slant: Slant::Upright },
        font_metrics(SANS_BOLD),
        Vec::new(),
    );
    fonts.read(
        Face { font: Font::Sans, weight: Weight::Bold, slant: Slant::Italic },
        font_metrics(SANS_BOLD_ITALIC),
        Vec::new(),
    );
    fonts
}

#[test]
fn parses_quadratic_formula_gaussian_integral_and_matrices() {
    // Catches regressions in fractions, radicals, scripts, big operators, and matrix environments.
    let quad = parse(r"x = \frac{-b \pm \sqrt{b^2 - 4ac}}{2a}");
    assert!(matches!(quad, MathNode::Row(_)));

    let gauss = parse(r"\int_0^\infty e^{-x^2}\,dx = \frac{\sqrt{\pi}}{2}");
    let MathNode::Row(items) = gauss else {
        panic!("expected row for Gaussian integral, got {gauss:?}");
    };
    assert!(matches!(items.first(), Some(MathNode::BigOp { sub: Some(_), sup: Some(_), .. })));

    let matrix = parse(r"\begin{pmatrix} a & b \\ c & d \end{pmatrix}");
    let MathNode::Matrix { rows, .. } = matrix else {
        panic!("expected matrix node, got {matrix:?}");
    };
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].len(), 2);
    assert_eq!(rows[1].len(), 2);
}

#[test]
fn malformed_or_partially_streamed_tex_never_panics() {
    // Catches stack overflow or panics on untrusted or mid-stream incomplete LaTeX inputs.
    for sample in [
        r"\frac{1",
        r"\sqrt[3]{x + ",
        r"\begin{pmatrix} a & b \\ c",
        r"\left( x + y",
        r"{{{^{^{^{^{^{^{^{^{^{^{^{^{^{^{^{^{^{x}}}}}}}}}}}}}}}}}}}}",
        r"\unknowncmd{123} _ ^ \",
    ] {
        let ast = parse(sample);
        let inline = format_inline(sample);
        assert!(!format!("{ast:?}").is_empty());
        let _ = inline;
    }
}

#[test]
fn inline_math_formats_greek_operators_and_scripts_cleanly() {
    assert_eq!(format_inline(r"E = mc^2").as_str(), "E = mc\u{00b2}");
    assert_eq!(
        format_inline(r"\alpha_0 + \beta_1 \leq \infty").as_str(),
        "\u{03b1}\u{2080} + \u{03b2}\u{2081} \u{2264} \u{221e}"
    );
    assert_eq!(format_inline(r"\frac{a}{b}").as_str(), "a/b");
}

#[test]
fn fraction_layout_places_numerator_above_rule_above_denominator() {
    let fonts = test_fonts();
    let mut texts = Texts::default();
    let mut meas = fonts.measuring(&mut texts, 1.0);
    let ast = parse(r"\frac{a + b}{c}");
    let boxed = layout(&ast, Font::Sans, 16.0, true, &mut meas);

    assert!(boxed.width > 10.0);
    assert!(boxed.height() > 20.0);

    let rule_y = boxed
        .ops
        .iter()
        .find_map(|op| match op {
            MathOp::Rule { rect } => Some(rect.min.y),
            MathOp::Text { .. } => None,
        })
        .expect("fraction has horizontal rule");
    let min_text_y = boxed
        .ops
        .iter()
        .filter_map(|op| match op {
            MathOp::Text { at, .. } => Some(at.y),
            MathOp::Rule { .. } => None,
        })
        .fold(f32::INFINITY, f32::min);
    let max_text_y = boxed
        .ops
        .iter()
        .filter_map(|op| match op {
            MathOp::Text { at, .. } => Some(at.y),
            MathOp::Rule { .. } => None,
        })
        .fold(0.0_f32, f32::max);

    assert!(min_text_y < rule_y, "numerator ({min_text_y}) must sit above rule ({rule_y})");
    assert!(max_text_y > rule_y, "denominator ({max_text_y}) must sit below rule ({rule_y})");
}

#[test]
fn scripts_place_superscript_above_subscript_and_sqrt_draws_vinculum() {
    let fonts = test_fonts();
    let mut texts = Texts::default();
    let mut meas = fonts.measuring(&mut texts, 1.0);

    let script = layout(&parse("x_0^2"), Font::Sans, 16.0, true, &mut meas);
    let upper_y = script
        .ops
        .iter()
        .find_map(|op| match op {
            MathOp::Text { at, text, .. } if text.as_str() == "2" => Some(at.y),
            _ => None,
        })
        .expect("superscript 2 placed");
    let lower_y = script
        .ops
        .iter()
        .find_map(|op| match op {
            MathOp::Text { at, text, .. } if text.as_str() == "0" => Some(at.y),
            _ => None,
        })
        .expect("subscript 0 placed");
    assert!(upper_y < lower_y, "superscript ({upper_y}) must sit above subscript ({lower_y})");

    let root = layout(&parse(r"\sqrt[3]{x + 1}"), Font::Sans, 16.0, true, &mut meas);
    let has_bar = root.ops.iter().any(|op| matches!(op, MathOp::Rule { rect } if rect.width() > 8.0));
    assert!(has_bar, "sqrt must draw horizontal vinculum rule");
}

#[test]
fn markdown_document_parses_inline_and_display_latex_math_including_streaming() {
    let md = r"Euler's identity $e^{i\pi} + 1 = 0$ and the Gaussian integral:

$$\int_0^\infty e^{-x^2}\,dx = \frac{\sqrt{\pi}}{2}$$

Done.";
    let doc = Document::new(md);
    let blocks = doc.blocks();
    assert_eq!(blocks.len(), 3, "expected paragraph, display math block, and trailing paragraph: {blocks:?}");
    assert!(matches!(&*blocks[1].body, Body::Math(tex) if tex.contains(r"\frac{\sqrt{\pi}}{2}")));

    // Incremental streaming must converge to the exact same blocks once the closing `$$` arrives.
    let mut streamed = Document::default();
    for chunk in md.as_bytes().chunks(7) {
        let mut s = String::new();
        for &b in chunk {
            s.push(b as char);
        }
        streamed.push_str(&s);
    }
    assert_eq!(streamed.blocks(), blocks);
}

#[test]
fn math_widget_measures_in_physical_pixels_and_exposes_readable_source() {
    use super::Math;
    use crate::style::Style;
    use crate::widget::{Offer, Offered, Reads, Widget};
    use aethereal_data::Str;

    let fonts = test_fonts();
    let style = Style { font_size: 16.0, ..Style::default() };
    let widget = Math::display(Str::from_static(r"\frac{-b \pm \sqrt{b^2 - 4ac}}{2a}"));
    let unbounded = Offer { width: Offered::MaxContent, height: Offered::MaxContent };

    assert_eq!(widget.reads(), Reads::Shown);
    assert_eq!(widget.read(), r"\frac{-b \pm \sqrt{b^2 - 4ac}}{2a}");

    let mut texts_1x = Texts::default();
    let mut meas_1x = fonts.measuring(&mut texts_1x, 1.0);
    let size_1x = widget.measure(&style, &mut meas_1x, unbounded);

    let mut texts_2x = Texts::default();
    let mut meas_2x = fonts.measuring(&mut texts_2x, 2.0);
    let size_2x = widget.measure(&style, &mut meas_2x, unbounded);

    assert!(size_1x.x > 20.0 && size_1x.y > 20.0, "1x size should be non-trivial: {size_1x:?}");
    assert!(
        size_2x.x > size_1x.x * 1.7 && size_2x.y > size_1x.y * 1.7,
        "2x physical measurement ({size_2x:?}) must scale with display scale over 1x ({size_1x:?})"
    );
}

#[test]
fn document_with_math_round_trips_through_plain_codec() {
    use aethereal_data::{Budget, from_bytes, to_bytes};

    let md = "Inline $\\alpha^2 + \\beta^2$ and display:\n\n$$\n\\sum_{i=1}^n i = \\frac{n(n+1)}{2}\n$$";
    let doc = Document::new(md);
    assert!(doc.blocks().iter().any(|b| matches!(&*b.body, Body::Math(_))));

    let bytes = to_bytes(&doc).expect("encode Document with math");
    let decoded: Document = from_bytes(&bytes, &mut Budget::new(64 * 1024)).expect("decode Document with math");
    assert_eq!(decoded.source(), doc.source());
    assert_eq!(decoded.blocks(), doc.blocks());
}
