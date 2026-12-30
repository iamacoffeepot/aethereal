//! Whether the hub's own tools can be typed at a console.

use super::EngineTools;
use aethereal_tools::{Tool, unfit_sheets};

#[test]
fn every_sheet_is_fit_to_offer() {
    // Catches a flag that fits no field of its input, and a list no limit bounds (ADR-0037).
    // `list_engines` is bounded by active engines plus the exited ring; `mint_token` returns fixed token fields;
    // `place_modules` is 1:1 with the caller's input list.
    assert_eq!(unfit_sheets(&EngineTools::sheets(), &["list_engines", "mint_token", "place_modules"]), []);
}
