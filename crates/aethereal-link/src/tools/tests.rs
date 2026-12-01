//! Whether the hub's own tools can be typed at a console.

use super::EngineTools;
use aethereal_tools::{CommandLine, FlagsFault, Tool};

#[test]
fn every_sheet_s_flags_fit_its_input() {
    // Catches a `#[flag]` an `Offer` refuses (`Offered::BadFlags`): the tool would be missing from a running engine,
    // and nothing would answer when it is called.
    let sheets = EngineTools::sheets();
    let refused: Vec<(&str, FlagsFault)> = sheets
        .iter()
        .filter_map(|sheet| CommandLine::of(sheet).err().map(|fault| (sheet.name.as_str(), fault)))
        .collect();

    assert!(refused.is_empty(), "{refused:?}");
}

#[test]
fn every_list_sheet_is_bounded() {
    // Catches a tool whose output carries an unbounded sequence without a limit and omitted count (ADR-0037).
    let sheets = EngineTools::sheets();
    let refused: Vec<(&str, aethereal_tools::ListBoundFault)> = sheets
        .iter()
        // `list_engines` is bounded by active engines plus the exited ring; `mint_token` returns fixed token fields; `place_modules` is 1:1 with the caller's input list.
        .filter(|sheet| !&["list_engines", "mint_token", "place_modules"].contains(&sheet.name.as_str()))
        .filter_map(|sheet| aethereal_tools::list_bound(sheet).err().map(|fault| (sheet.name.as_str(), fault)))
        .collect();

    assert!(refused.is_empty(), "{refused:?}");
}
