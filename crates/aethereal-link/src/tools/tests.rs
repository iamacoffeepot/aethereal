//! Whether the hub's own tools are fit to offer, and what `describe_engine` says of an engine's.

use super::{EngineTools, first_sentence};
use aethereal_tools::{Tool, unfit_sheets};

#[test]
fn every_sheet_is_fit_to_offer() {
    // Catches a flag that fits no field of its input, and a list no limit bounds (ADR-0037).
    // `list_engines` is bounded by active engines plus the exited ring; `mint_token` returns fixed token fields;
    // `place_modules` is 1:1 with the caller's input list.
    assert_eq!(unfit_sheets(&EngineTools::sheets(), &["list_engines", "mint_token", "place_modules"]), []);
}

#[test]
fn a_sentence_ends_at_a_point_that_whitespace_or_the_end_follows() {
    // Catches a cut at a decimal point, a cut that drops its point, and a sentence end at a line break missed.
    assert_eq!(first_sentence("Sets the gain to 0.5 by default. Then waits."), "Sets the gain to 0.5 by default.");
    assert_eq!(first_sentence("Captures a frame.\nThe window is named."), "Captures a frame.");
    assert_eq!(first_sentence("Captures a frame."), "Captures a frame.");
}

#[test]
fn a_text_with_no_sentence_end_is_kept_whole() {
    // Catches a description with no point, or only points inside words, cut short or emptied.
    assert_eq!(first_sentence("Says how long a text is"), "Says how long a text is");
    assert_eq!(first_sentence("Reads `config.toml` and v1.2"), "Reads `config.toml` and v1.2");
    assert_eq!(first_sentence(""), "");
}
