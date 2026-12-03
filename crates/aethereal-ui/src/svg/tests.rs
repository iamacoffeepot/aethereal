//! An SVG document's source: named by its text alone, and read back from what a screen kept with the same name.

use super::SvgSource;
use aethereal_data::{Budget, from_bytes, to_bytes};

/// A small document: a square.
const SQUARE: &str = r#"<svg viewBox="0 0 24 24"><path d="M4 4h16v16H4z"/></svg>"#;

#[test]
fn sources_of_one_text_share_a_name_and_another_text_has_its_own() {
    // Catches a name taken of where the text is kept rather than of the text, which would ask the renderer for a mark
    // for every widget showing one icon, and a name that ignores the text, which would draw one icon for another.
    let written = SvgSource::new(SQUARE);
    let again = SvgSource::from(String::from(SQUARE));
    let other = SvgSource::new(SQUARE.replace("16v16", "8v8"));

    assert_eq!(written.id(), again.id());
    assert_eq!(written, again);
    assert_ne!(written.id(), other.id());
}

#[test]
fn a_source_read_back_from_its_bytes_has_its_name() {
    // Catches a source read back without its digest taken again, which would key a kept screen's marks wrongly after
    // a move onto new code.
    let written = SvgSource::new(SQUARE);
    let Ok(bytes) = to_bytes(&written) else {
        panic!("a source is written");
    };

    let read: Result<SvgSource, _> = from_bytes(&bytes, &mut Budget::new(1024));

    assert_eq!(read.map(|source| source.id()), Ok(written.id()));
}
