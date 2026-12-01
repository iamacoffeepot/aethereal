//! The sessions' tools' tests: every sheet they offer is one a holder takes.

use super::SessionsTools;
use aethereal_tools::{CommandLine, FlagsFault, Tool};

#[test]
fn every_sheet_s_flags_fit_its_input() {
    // Catches a `#[flag]` an `Offer` refuses (`Offered::BadFlags`): the tool would be missing from the hub, and nothing
    // would answer when it is called.
    let sheets = SessionsTools::sheets();
    let refused: Vec<(&str, FlagsFault)> = sheets
        .iter()
        .filter_map(|sheet| CommandLine::of(sheet).err().map(|fault| (sheet.name.as_str(), fault)))
        .collect();

    assert!(refused.is_empty(), "{refused:?}");
}

#[test]
fn every_list_sheet_is_bounded() {
    // Catches a tool whose output carries an unbounded sequence without a limit and omitted count (ADR-0037).
    let sheets = SessionsTools::sheets();
    let refused: Vec<(&str, aethereal_tools::ListBoundFault)> = sheets
        .iter()
        // `list_sessions` is bounded by the hub's `most_sessions` setting (`read_session` is checked directly).
        .filter(|sheet| !&["list_sessions"].contains(&sheet.name.as_str()))
        .filter_map(|sheet| aethereal_tools::list_bound(sheet).err().map(|fault| (sheet.name.as_str(), fault)))
        .collect();

    assert!(refused.is_empty(), "{refused:?}");
}
