//! Tests for LaTeX math parsing, inline formatting, 2D box layout geometry, and Markdown integration.

use super::{Alphabet, AtomStyle, FracStyle, MOST_MATH_DEPTH, MathBox, MathNode, MathOp, format_inline, layout, parse};
use crate::fonts::{Fonts, Texts};
use crate::markdown::{Body, Document};
use aethereal_render::font::{Font as FontFile, Metrics as FontMetrics};
use aethereal_render::text::{Face, Font};

const MATH: &[u8] = include_bytes!("../../../aethereal-render/fonts/LibertinusMath-Regular.ttf");
const SANS_REGULAR: &[u8] = include_bytes!("../../../aethereal-render/fonts/IBMPlexSans-Regular.ttf");

/// The size every equation here is laid out at, in pixels to the em.
const SIZE: f32 = 16.0;

/// The equations of the live shakedown that fell back to their source, and one holding every other command it named.
const SHAKEDOWN: [(&str, &str); 7] = [
    (
        "Riemann zeta",
        r"\zeta(s) = \sum_{n=1}^{\infty} \frac{1}{n^s} = \prod_{p \text{ prime}} \frac{1}{1 - p^{-s}}, \quad \operatorname{Re}(s) > 1",
    ),
    (
        "Einstein field equations",
        r"S = \int_{\mathcal{M}} \mathcal{L} \sqrt{-g}\,\mathrm{d}^4x \implies R_{\mu\nu} - \frac{1}{2} R g_{\mu\nu} + \Lambda g_{\mu\nu} = \frac{8\pi G}{c^4} T_{\mu\nu}",
    ),
    (
        "Navier-Stokes and Maxwell",
        r"\begin{aligned}
\rho\left(\frac{\partial \mathbf{u}}{\partial t} + (\mathbf{u} \cdot \nabla)\mathbf{u}\right) &= -\nabla p + \mu \nabla^2 \mathbf{u} + \mathbf{f} \\
\nabla \cdot \mathbf{E} &= \frac{\rho}{\varepsilon_0} \\
\nabla \times \mathbf{B} &= \mu_0 \mathbf{J} + \mu_0 \varepsilon_0 \frac{\partial \mathbf{E}}{\partial t}
\end{aligned}",
    ),
    (
        "path integral",
        r"\langle q_f \mid e^{-i\hat{H}T/\hbar} \mid q_i \rangle = \int \mathcal{D}[q(t)]\, \exp\!\left(\frac{i}{\hbar}\int_{0}^{T} L(q, \dot{q})\,\mathrm{d}t\right)",
    ),
    ("continued fraction", r"\pi = 3 + \cfrac{1^2}{6 + \cfrac{3^2}{6 + \cfrac{5^2}{6 + \cfrac{7^2}{6 + \cdots}}}}"),
    (
        "sizes of fraction and named operators",
        r"\dfrac{a}{b} + \tfrac{c}{d} = \operatorname{Im}(z) \iff z \in \mathbb{C} \setminus \mathbb{R}, \; f \colon \mathbb{N} \to \mathbb{Z}, \: n \mapsto (-1)^n n",
    ),
    (
        "every other command named",
        r"\forall x \in \mathbb{R}\; \exists\, y \notin A \cap B : \left\lfloor x \right\rfloor \le \lceil y \rceil, A \subset B \subseteq C \cup D, \mathfrak{g} \otimes \mathfrak{h} \oplus V, u \perp v \parallel w, a \equiv b \approx c \neq d, \iint_D \mathrm{d}A + \iiint_V \rho + \oint_{\partial S} \mathbf{F} \cdot \mathrm{d}\mathbf{r}, \left\lceil \frac{n}{2} \right\rceil + \lfloor m \rfloor + \mathscr{H} + \boldsymbol{\nabla}",
    ),
];

fn font_metrics(bytes: &[u8]) -> FontMetrics {
    FontFile::read(bytes).expect("bundled font metrics").metrics().clone()
}

/// The fonts a screen knows once the renderer answers for `Font::Math`: its one face, falling back to Sans, as the
/// renderer's own does.
fn test_fonts() -> Fonts {
    let mut fonts = Fonts::default();
    fonts.read(Face::regular(Font::Math), font_metrics(MATH), vec![font_metrics(SANS_REGULAR)]);
    fonts
}

/// `source` laid out in display style at [`SIZE`].
fn laid(source: &str, display: bool) -> MathBox {
    let fonts = test_fonts();
    let mut texts = Texts::default();
    let mut measuring = fonts.measuring(&mut texts, 1.0);

    layout(&parse(source), SIZE, display, &mut measuring)
}

/// The nodes `node` holds, left to right.
fn children(node: &MathNode) -> Vec<&MathNode> {
    match node {
        MathNode::Atom { .. } | MathNode::Space(_) => Vec::new(),
        MathNode::Row(items) => items.iter().collect(),
        MathNode::Frac { numerator, denominator, .. } => vec![numerator, denominator],
        MathNode::Sqrt { index, radicand } => index.iter().map(AsRef::as_ref).chain([radicand.as_ref()]).collect(),
        MathNode::Script { base, sub, sup } => {
            [Some(base), sub.as_ref(), sup.as_ref()].into_iter().flatten().map(AsRef::as_ref).collect()
        }
        MathNode::BigOp { sub, sup, .. } => {
            [sub.as_ref(), sup.as_ref()].into_iter().flatten().map(AsRef::as_ref).collect()
        }
        MathNode::Delimited { inner, .. } | MathNode::Accent { base: inner, .. } => vec![inner],
        MathNode::Matrix { rows, .. } => rows.iter().flatten().collect(),
    }
}

/// Every atom of `node`, left to right.
fn atoms(node: &MathNode) -> Vec<(String, AtomStyle)> {
    let mut found = Vec::new();
    let mut stack = vec![node];
    while let Some(node) = stack.pop() {
        match node {
            MathNode::Atom { text, style } => found.push((String::from(text.as_str()), *style)),
            MathNode::BigOp { symbol, .. } => found.push((String::from(symbol.as_str()), AtomStyle::Operator)),
            _ => {}
        }
        stack.extend(children(node).into_iter().rev());
    }

    found
}

/// How many nodes lie on the longest way from `root` to a leaf.
fn deepest(root: &MathNode) -> usize {
    let mut deepest = 0;
    let mut stack = vec![(root, 1)];
    while let Some((node, deep)) = stack.pop() {
        deepest = deepest.max(deep);
        stack.extend(children(node).into_iter().map(|child| (child, deep + 1)));
    }

    deepest
}

/// The text `source`'s atoms hold, left to right.
fn written(source: &str) -> String {
    atoms(&parse(source)).into_iter().map(|(text, _)| text).collect()
}

/// Every text `boxed` draws, with its size.
fn drawn(boxed: &MathBox) -> Vec<(&str, f32)> {
    boxed
        .ops
        .iter()
        .filter_map(|op| match op {
            MathOp::Text { text, size, .. } => Some((text.as_str(), *size)),
            MathOp::Rule { .. } => None,
        })
        .collect()
}

#[test]
fn every_shakedown_equation_parses_and_draws_without_falling_back_to_its_source() {
    // Catches a command the parser does not know (`\cfrac`, `\implies`, `\mathcal` before this) drawn as its name, a
    // font command's argument read raw so `\mathbf{\nabla}` shows a backslash, and a symbol mapped to a character
    // Libertinus Math lacks, which would draw as a box.
    let math = font_metrics(MATH);
    for (name, source) in SHAKEDOWN {
        let ast = parse(source);
        let fallen: Vec<_> = atoms(&ast)
            .into_iter()
            .filter(|(text, style)| *style == AtomStyle::Unrecognised || text.contains('\\'))
            .collect();
        assert_eq!(fallen, [], "{name} fell back to its source");

        let boxed = laid(source, true);
        assert!(boxed.width > SIZE && boxed.height() > SIZE, "{name} is laid out: {boxed:?}");
        let missing: Vec<char> = drawn(&boxed)
            .into_iter()
            .flat_map(|(text, _)| text.chars())
            .filter(|&character| character != ' ' && math.glyph(character).is_none())
            .collect();
        assert_eq!(missing, [], "{name} draws characters Libertinus Math lacks");
    }
}

#[test]
fn letters_take_the_style_their_font_command_sets_and_variables_are_math_italic() {
    // Catches a variable left as an ASCII letter, which draws upright, as prose; the italic h missed at its reserved
    // place (U+1D455, which no font draws) where U+210E stands; a font command's letters left plain; and a named
    // function or an upright Greek capital italicised.
    let cases = [
        (r"x + h", "\u{1d465}+\u{210e}"),
        (r"\mathbb{R} \mathbb{C} \mathbb{A} \mathbb{1}", "\u{211d}\u{2102}\u{1d538}\u{1d7d9}"),
        (r"\mathcal{M} \mathcal{L} \mathcal{D} \mathscr{O}", "\u{2133}\u{2112}\u{1d49f}\u{1d4aa}"),
        (r"\mathbf{u} \mathbf{B} \mathbf{2}", "\u{1d42e}\u{1d401}\u{1d7d0}"),
        (r"\boldsymbol{\alpha} \boldsymbol{x} \bm{\Gamma}", "\u{1d736}\u{1d499}\u{1d6aa}"),
        (r"\mathfrak{g} \mathfrak{C}", "\u{1d524}\u{212d}"),
        (r"\mathrm{d}x \mathit{\Gamma}", "d\u{1d465}\u{1d6e4}"),
        (r"\alpha \Gamma \sin 2", "\u{1d6fc}\u{0393}sin2"),
        (r"\text{if } h", "if \u{210e}"),
    ];

    let parsed: Vec<String> = cases.iter().map(|(source, _)| written(source)).collect();

    let expected: Vec<String> = cases.iter().map(|(_, styled)| String::from(*styled)).collect();
    assert_eq!(parsed, expected);
}

#[test]
fn every_alphabet_maps_each_letter_and_digit_to_its_own_character_libertinus_math_draws() {
    // Catches a run's start off by one, which draws every letter as its neighbour; a hole in a run left unmapped, a
    // reserved code point no font draws; and two letters mapped to one character.
    let math = font_metrics(MATH);
    let alphabets = [
        Alphabet::Math,
        Alphabet::Roman,
        Alphabet::Italic,
        Alphabet::Bold,
        Alphabet::BoldItalic,
        Alphabet::Script,
        Alphabet::Fraktur,
        Alphabet::DoubleStruck,
        Alphabet::SansSerif,
        Alphabet::Monospace,
    ];
    let greek = ('\u{03b1}'..='\u{03c9}').chain('\u{0391}'..='\u{03a1}').chain('\u{03a3}'..='\u{03a9}');
    let plain: Vec<char> = ('A'..='Z').chain('a'..='z').chain('0'..='9').chain(greek).collect();

    for alphabet in alphabets {
        let styled: Vec<char> = plain.iter().map(|&character| alphabet.styled(character)).collect();

        let missing: Vec<char> = styled.iter().copied().filter(|&character| math.glyph(character).is_none()).collect();
        assert_eq!(missing, [], "{alphabet:?} maps to characters Libertinus Math lacks");
        let mut distinct = styled.clone();
        distinct.sort_unstable();
        distinct.dedup();
        assert_eq!(distinct.len(), styled.len(), "{alphabet:?} maps two characters to one");
    }
}

#[test]
fn a_continued_fraction_keeps_its_size_at_every_level_and_dfrac_and_tfrac_size_their_terms() {
    // Catches `\cfrac` sized as `\frac`, so each level of a continued fraction shrinks until its last terms are
    // unreadable, and `\dfrac` or `\tfrac` sized by the equation's style instead of their own.
    let continued = laid(r"\cfrac{1}{6 + \cfrac{1}{6 + \cfrac{1}{6 + x}}}", true);
    let nested = laid(r"\frac{1}{6 + \frac{1}{6 + \frac{1}{6 + x}}}", true);
    let sizes = |boxed: &MathBox| -> Vec<f32> {
        drawn(boxed).into_iter().filter(|(text, _)| *text == "6").map(|(_, size)| size).collect()
    };
    let parsed = parse(r"\cfrac{a}{b}");

    assert!(matches!(parsed, MathNode::Frac { style: FracStyle::Continued, .. }), "{parsed:?}");
    assert_eq!(sizes(&continued), [SIZE; 3]);
    let shrunk = sizes(&nested);
    assert!(shrunk.windows(2).all(|pair| pair[1] < pair[0]), "a plain fraction shrinks as it nests: {shrunk:?}");
    let term = |source: &str, display: bool| drawn(&laid(source, display)).first().map(|(_, size)| *size);
    assert_eq!(term(r"\dfrac{a}{b}", false), term(r"\frac{a}{b}", true));
    assert_eq!(term(r"\tfrac{a}{b}", true), term(r"\frac{a}{b}", false));
    assert!(term(r"\dfrac{a}{b}", false) > term(r"\tfrac{a}{b}", false));
}

#[test]
fn negative_thin_space_pulls_its_neighbours_together_and_thin_space_parts_them() {
    // Catches `\!` clamped to nothing, as it was, so `\exp\!\left(` stands as far from its bracket as without it.
    let widths = [r"a\!b", "ab", r"a\,b"].map(|source| laid(source, false).width);

    assert!(widths[0] < widths[1] && widths[1] < widths[2], "{widths:?}");
}

#[test]
fn ceiling_and_floor_draw_only_their_own_cap() {
    // Catches a ceiling or a floor drawn as a bracket, both caps, so the reader cannot tell them apart.
    let rules = |source: &str| laid(source, true).ops.iter().filter(|op| matches!(op, MathOp::Rule { .. })).count();

    let counted =
        [rules(r"\left\lceil x \right\rceil"), rules(r"\left\lfloor x \right\rfloor"), rules(r"\left[ x \right]")];

    assert_eq!(counted, [4, 4, 6]);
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
fn nesting_past_the_cap_goes_no_deeper_however_it_is_written() {
    // Catches a way of nesting the cap does not see, a command's argument with no braces, a font command's, which
    // leaves no node of its own, or a run of primes each wrapping those before it, so a reply of some thousands
    // overflows the stack of what parses it, lays it out, writes it inline, copies, compares, or drops it.
    const RUN: usize = 4_000;
    // A level of nesting makes at most a row, a script in it, and the delimiters and fraction of `\binom`.
    const MOST_DEEP: usize = 4 * MOST_MATH_DEPTH + 1;
    let nests = [
        (r"\sqrt", ""),
        (r"\frac", ""),
        (r"\frac1", ""),
        (r"\binom", ""),
        (r"\hat", ""),
        (r"\mathbf", ""),
        (r"\pmod", ""),
        (r"^\vec", ""),
        ("'", ""),
        ("{", "}"),
        ("x^{", "}"),
        (r"\binom{", "}"),
        (r"\sqrt[", "]x"),
        (r"\left(", r"\right)"),
        (r"\begin{cases}", r"\end{cases}"),
    ];
    let fonts = test_fonts();
    let mut texts = Texts::default();
    let mut measuring = fonts.measuring(&mut texts, 1.0);

    for (open, close) in nests {
        let source = format!("x{} x{}", open.repeat(RUN), close.repeat(RUN));
        let parsed = parse(&source);
        let deep = deepest(&parsed);
        assert!(deep <= MOST_DEEP, "{RUN} of {open} nest {deep} deep");

        assert_eq!(parsed.clone(), parsed);
        assert!(layout(&parsed, SIZE, true, &mut measuring).width > 0.0, "{open} is laid out");
        assert!(!format_inline(&source).is_empty(), "{open} is written inline");
    }
}

#[test]
fn a_command_past_the_cap_shows_its_name_and_loses_nothing_after_it() {
    // Catches the command at the cap dropped, or taken with the rest of the equation as its argument.
    let source = r"\sqrt".repeat(MOST_MATH_DEPTH + 1) + " 42";

    assert_eq!(written(&source), r"\sqrt42");
}

#[test]
fn inline_math_formats_greek_operators_and_scripts_cleanly() {
    assert_eq!(format_inline(r"E = mc^2").as_str(), "\u{1d438} = \u{1d45a}\u{1d450}\u{00b2}");
    assert_eq!(
        format_inline(r"\alpha_0 + \beta_1 \leq \infty").as_str(),
        "\u{1d6fc}\u{2080} + \u{1d6fd}\u{2081} \u{2264} \u{221e}"
    );
    assert_eq!(format_inline(r"\frac{a}{b}").as_str(), "\u{1d44e}/\u{1d44f}");
}

#[test]
fn fraction_layout_places_numerator_above_rule_above_denominator() {
    let fonts = test_fonts();
    let mut texts = Texts::default();
    let mut meas = fonts.measuring(&mut texts, 1.0);
    let ast = parse(r"\frac{a + b}{c}");
    let boxed = layout(&ast, 16.0, true, &mut meas);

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

    let script = layout(&parse("x_0^2"), 16.0, true, &mut meas);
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

    let root = layout(&parse(r"\sqrt[3]{x + 1}"), 16.0, true, &mut meas);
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
