//! Texts whose runs are set in faces of their own: bold, italic, bold and italic, and another font, each laid out,
//! measured, wrapped, and given its carets by its own face's metrics, as the renderer draws it.

use super::Held;
use crate::font::{self, Metrics};
use crate::host::text::faces::{
    MONO, MONO_BOLD, MONO_BOLD_ITALIC, MONO_ITALIC, SANS, SANS_BOLD, SANS_BOLD_ITALIC, SANS_ITALIC,
};
use crate::text::{
    Align, CaretLine, Colour, Face, Font, FontId, Laid, Run, Slant, Stop, Unheld, Weight, Which, Wrap, carets, lay_out,
    measure,
};
use aethereal_data::Str;

/// A character the renderer's own monospace font draws and its proportional one lacks: a box-drawing line.
const ONLY_MONO: char = '\u{2500}';

/// The size every text here is laid out at, in pixels to the em.
const SIZE: f32 = 24.0;

/// The metrics of the font of `bytes`.
fn metrics(bytes: &[u8]) -> Metrics {
    let Ok(font) = font::Font::read(bytes) else {
        panic!("the font reads");
    };

    font.metrics().clone()
}

/// Every face of the renderer's own two fonts, as the render root holds them, each with no fallbacks but Sans Bold,
/// which falls back to Mono.
fn own_faces() -> Held {
    let faces = [
        (Font::Sans, Weight::Regular, Slant::Upright, SANS),
        (Font::Sans, Weight::Regular, Slant::Italic, SANS_ITALIC),
        (Font::Sans, Weight::Bold, Slant::Italic, SANS_BOLD_ITALIC),
        (Font::Mono, Weight::Regular, Slant::Upright, MONO),
        (Font::Mono, Weight::Bold, Slant::Upright, MONO_BOLD),
        (Font::Mono, Weight::Regular, Slant::Italic, MONO_ITALIC),
        (Font::Mono, Weight::Bold, Slant::Italic, MONO_BOLD_ITALIC),
    ];
    let held = faces.into_iter().fold(Held::new(), |held, (font, weight, slant, bytes)| {
        held.with(Face { font, weight, slant }, &metrics(bytes), &[])
    });

    held.with(
        Face { font: Font::Sans, weight: Weight::Bold, slant: Slant::Upright },
        &metrics(SANS_BOLD),
        &[metrics(MONO)],
    )
}

/// The runs every test here sets: regular, bold, italic, bold and italic, and inline monospace, each its own word.
fn mixed() -> Vec<Run> {
    vec![
        Run::new(Str::from_static("Wave "), Colour::WHITE),
        Run::new(Str::from_static("Wave "), Colour::WHITE).bold(),
        Run::new(Str::from_static("Wave "), Colour::WHITE).italic(),
        Run::new(Str::from_static("Wave "), Colour::WHITE).bold().italic(),
        Run::new(Str::from_static("Wave"), Colour::WHITE).font(Font::Mono),
    ]
}

/// How wide `run` is laid out alone in a text of `font`, its trailing spaces counted by a letter after them.
fn alone(faces: &Held, font: Font, run: &Run) -> f32 {
    let marked = Run { text: Str::from_args(format_args!("{}|", run.text)), ..run.clone() };
    let bar = Run { text: Str::from_static("|"), ..run.clone() };
    let width =
        |runs: &[Run]| lay_out(faces, font, SIZE, runs, (Wrap::None, Align::Left)).map_or(0.0, |laid| laid.width);

    width(&[marked]) - width(&[bar])
}

#[test]
fn each_run_is_set_in_its_own_face_and_the_line_is_as_wide_as_its_runs_set_alone() {
    // Catches a run's weight, slant, or font dropped, so it is laid out in the text's own face and measured narrower
    // than it draws; and a face's fallbacks taken from the text's own font rather than the run's face.
    let faces = own_faces();
    let runs = mixed();

    let Ok(laid) = lay_out(&faces, Font::Sans, SIZE, &runs, (Wrap::None, Align::Left)) else {
        panic!("every face is held");
    };

    let set: Vec<Face> = laid.glyphs.iter().step_by(4).map(|glyph| glyph.face).collect();
    let expected: Vec<Face> = runs.iter().map(|run| run.face(Font::Sans)).collect();
    assert_eq!(set, expected);
    let width: f32 = runs.iter().map(|run| alone(&faces, Font::Sans, run)).sum();
    assert!((laid.width - width).abs() < 0.01, "{} is not {width}", laid.width);
    let regular = alone(&faces, Font::Sans, &runs[0]);
    let bold = alone(&faces, Font::Sans, &runs[1]);
    assert!(bold - regular > 1.0, "the fixture's premise: bold is wider than regular, {bold} and {regular}");

    let fallen = [Run::new(Str::from_args(format_args!("{ONLY_MONO}")), Colour::WHITE).bold()];
    let fallen = lay_out(&faces, Font::Sans, SIZE, &fallen, (Wrap::None, Align::Left)).map(|laid| laid.glyphs);
    assert_eq!(fallen.map(|glyphs| glyphs.iter().map(|glyph| glyph.font).collect()), Ok(vec![Which::Fallback(0)]));
}

#[test]
fn neighbours_in_two_faces_are_not_kerned() {
    // Catches a pair kerned across faces by one face's table: a bold V after a regular A would be drawn into it.
    let faces = own_faces();
    let sans = metrics(SANS);
    let (a, v) = (sans.glyph('A'), sans.glyph('V'));
    assert!(a.zip(v).is_some_and(|(a, v)| sans.kerning(a, v) < 0), "the fixture's premise: A and V are kerned");
    let runs = [Run::new(Str::from_static("A"), Colour::WHITE), Run::new(Str::from_static("V"), Colour::WHITE).bold()];

    let Ok(laid) = lay_out(&faces, Font::Sans, SIZE, &runs, (Wrap::None, Align::Left)) else {
        panic!("every face is held");
    };

    let advance = a.and_then(|a| sans.advance(a)).map_or(0.0, |units| f32::from(units) * sans.pixels_per_unit(SIZE));
    assert!((laid.glyphs[1].origin.x - advance).abs() < 0.001, "V stands at A's whole advance");
}

#[test]
fn a_text_wraps_by_each_run_s_own_advances_and_is_spaced_by_its_own_font() {
    // Catches wrapping that measures every run in the text's own face: a bold line that is wider than the width would
    // be left whole, drawn past its box; and lines spaced by a run's face rather than the text's own font.
    let faces = own_faces();
    let regular: Vec<Run> =
        ["Wave ", "Wave ", "Wave"].iter().map(|text| Run::new(Str::from_static(text), Colour::WHITE)).collect();
    let bold: Vec<Run> = regular.iter().map(|run| run.clone().bold()).collect();
    let Ok(fits) = measure(&faces, Font::Sans, SIZE, &regular, Wrap::None) else {
        panic!("every face is held");
    };
    let wrap = Wrap::At { width: fits.width + 0.5 };

    let measured = (measure(&faces, Font::Sans, SIZE, &regular, wrap), measure(&faces, Font::Sans, SIZE, &bold, wrap));

    let (Ok(regular), Ok(bold)) = measured else {
        panic!("every face is held");
    };
    assert_eq!((regular.lines, bold.lines), (1, 2), "bold is too wide to fit where regular does");
    let sans = metrics(SANS);
    // A line's height is some thousands of font units, which an f32 holds exactly.
    #[allow(clippy::cast_precision_loss)]
    let line = sans.line_metrics().line_height() as f32 * sans.pixels_per_unit(SIZE);
    assert!(line.mul_add(-2.0, bold.height).abs() < 0.01, "two of Sans Regular's lines: {}", bold.height);
}

#[test]
fn each_caret_stands_where_its_glyph_is_drawn_and_runs_meet_at_their_bytes() {
    // Catches carets found by one face while the text is drawn in several, so a caret, a selection, or a press stands
    // off the glyphs past the first bold or italic run; and a run's bytes counted from the wrong run.
    let faces = own_faces();
    let runs = mixed();
    let text: String = runs.iter().map(|run| run.text.as_str()).collect();
    let wrap = Wrap::At { width: 150.0 };

    let (Ok(drawn), Ok(carets)) =
        (lay_out(&faces, Font::Sans, SIZE, &runs, (wrap, Align::Left)), carets(&faces, Font::Sans, SIZE, &runs, wrap))
    else {
        panic!("every face is held");
    };

    let drawn_at = |stop: &&Stop| text[stop.at..].chars().next().is_some_and(|next| !next.is_whitespace());
    let glyphs_of = |line: &CaretLine| line.stops[..line.stops.len() - 1].to_vec();
    let lefts: Vec<f32> =
        carets.lines.iter().flat_map(glyphs_of).filter(|stop| drawn_at(&stop)).map(|stop| stop.x).collect();
    let origins: Vec<f32> = drawn.glyphs.iter().map(|glyph| glyph.origin.x).collect();
    assert!(carets.lines.len() > 1, "the text wraps");
    assert_eq!(lefts, origins);
    let starts: Vec<usize> = carets.lines.iter().map(|line| line.start).collect();
    let words: Vec<usize> = text.match_indices("Wave").map(|(at, _)| at).filter(|at| starts.contains(at)).collect();
    assert_eq!(starts, words, "each line starts at a run's first byte");
}

#[test]
fn a_font_an_actor_made_sets_every_weight_and_slant_in_its_one_face_and_an_unheld_face_is_named() {
    // Catches a bold run in a made font that asks for metrics no one can hand over, so its text never measures; and a
    // run in a face whose metrics were never handed in laid out silently in another.
    let made = Font::Made(FontId { id: 1 });
    let sans = metrics(SANS);
    let faces = Held::new().with(Face::regular(made), &sans, &[]);
    let runs = [Run::new(Str::from_static("Wave"), Colour::WHITE).bold().italic()];

    let laid = lay_out(&faces, made, SIZE, &runs, (Wrap::None, Align::Left));
    let unheld = lay_out(
        &faces,
        made,
        SIZE,
        &[Run::new(Str::from_static("Wave"), Colour::WHITE).font(Font::Mono)],
        (Wrap::None, Align::Left),
    );

    let plain =
        lay_out(&faces, made, SIZE, &[Run::new(Str::from_static("Wave"), Colour::WHITE)], (Wrap::None, Align::Left));
    assert_eq!(laid.as_ref().map(|laid| laid.width).ok(), plain.as_ref().map(|laid| laid.width).ok());
    assert!(laid.is_ok_and(|laid: Laid| laid.glyphs.iter().all(|glyph| glyph.face == Face::regular(made))));
    assert_eq!(unheld.map(|laid| laid.width), Err(Unheld(Face::regular(Font::Mono))));
}
