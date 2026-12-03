//! A screen's fonts: a text asks for the metrics of every face its runs are set in, all in one pass, and measures as
//! the renderer lays it out once they come.

use super::{Fonts, Texts, Unmeasured};
use aethereal_data::Str;
use aethereal_render::font::{Font as FontFile, Metrics};
use aethereal_render::text::{Colour, Face, Font, Run, Slant, Weight, Wrap, measure};

/// The renderer's own proportional font, regular.
const SANS: &[u8] = include_bytes!("../../../aethereal-render/fonts/IBMPlexSans-Regular.ttf");

/// The renderer's own proportional font, bold and italic.
const SANS_BOLD_ITALIC: &[u8] = include_bytes!("../../../aethereal-render/fonts/IBMPlexSans-BoldItalic.ttf");

/// The renderer's own monospace font, regular.
const MONO: &[u8] = include_bytes!("../../../aethereal-render/fonts/IBMPlexMono-Regular.ttf");

/// The metrics of the font of `bytes`, as the renderer hands them.
fn metrics(bytes: &[u8]) -> Metrics {
    let Ok(font) = FontFile::read(bytes) else {
        panic!("the renderer's font reads");
    };

    font.metrics().clone()
}

#[test]
fn a_text_asks_for_every_face_its_runs_are_set_in_at_once_and_measures_by_them_once_they_come() {
    // Catches a text that asks only for its own font, so a bold or monospace run is measured in the regular face and
    // drawn wider than its box; and faces asked for one pass at a time, a screen left blank for a pass per face.
    let bold_italic = Face { font: Font::Sans, weight: Weight::Bold, slant: Slant::Italic };
    let runs = [
        Run::new(Str::from_static("plain "), Colour::WHITE),
        Run::new(Str::from_static("both "), Colour::WHITE).bold().italic(),
        Run::new(Str::from_static("code"), Colour::WHITE).font(Font::Mono),
    ];
    let mut fonts = Fonts::default();
    fonts.read(Face::regular(Font::Sans), metrics(SANS), Vec::new());
    let mut texts = Texts::default();

    let mut measuring = fonts.measuring(&mut texts, 1.0);
    let waiting = measuring.text(Font::Sans, 16.0, &runs, Wrap::None);
    let waited = measuring.waited();
    let unmet = measuring.into_unmet();

    assert_eq!((waiting, waited), (Err(Unmeasured::Waiting), true));
    assert_eq!(unmet, vec![bold_italic, Face::regular(Font::Mono)]);
    fonts.read(bold_italic, metrics(SANS_BOLD_ITALIC), Vec::new());
    fonts.read(Face::regular(Font::Mono), metrics(MONO), Vec::new());
    let mut measuring = fonts.measuring(&mut texts, 1.0);
    let measured = measuring.text(Font::Sans, 16.0, &runs, Wrap::None);
    assert_eq!(measured, measure(&fonts, Font::Sans, 16.0, &runs, Wrap::None).map_err(Unmeasured::from));
    let regular = [Run::new(Str::from_static("plain both code"), Colour::WHITE)];
    let flat = measure(&fonts, Font::Sans, 16.0, &regular, Wrap::None).map(|measured| measured.width);
    assert!(
        measured.is_ok_and(|measured| flat.is_ok_and(|flat| measured.width > flat + 1.0)),
        "set in its faces, wider"
    );
}
