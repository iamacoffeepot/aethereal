//! The store's tools' tests: every sheet they offer is one a holder takes.

use super::StoreTools;
use aethereal_tools::{CommandLine, FlagsFault, ListBoundFault, Tool, list_bound};

#[test]
fn every_sheet_s_flags_fit_its_input() {
    // Catches a `#[flag]` an `Offer` refuses (`Offered::BadFlags`): the tool would be missing from a running engine, and
    // nothing would answer when it is called.
    let sheets = StoreTools::sheets();
    let refused: Vec<(&str, FlagsFault)> = sheets
        .iter()
        .filter_map(|sheet| CommandLine::of(sheet).err().map(|fault| (sheet.name.as_str(), fault)))
        .collect();

    assert!(refused.is_empty(), "{refused:?}");
}

#[test]
fn every_list_sheet_is_bounded() {
    // Catches a tool whose output carries an unbounded sequence without a limit and omitted count (ADR-0037).
    let sheets = StoreTools::sheets();
    let refused: Vec<(&str, ListBoundFault)> =
        sheets.iter().filter_map(|sheet| list_bound(sheet).err().map(|fault| (sheet.name.as_str(), fault))).collect();

    assert!(refused.is_empty(), "{refused:?}");
}
