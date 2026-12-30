//! The store's tools' tests: every sheet they offer is one a holder takes.

use super::StoreTools;
use aethereal_tools::{Tool, unfit_sheets};

#[test]
fn every_sheet_is_fit_to_offer() {
    // Catches a flag that fits no field of its input, and a list no limit bounds (ADR-0037).
    assert_eq!(unfit_sheets(&StoreTools::sheets(), &[]), []);
}
