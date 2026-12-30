//! `render_stats`'s sheet, and which calls what is heard answers.

use super::*;
use crate::stats::FrameDrawn;
use aethereal_tools::{Tool, unfit_sheets};

#[test]
fn every_sheet_is_fit_to_offer() {
    // Catches a flag that fits no field of its input, and a list no limit bounds (ADR-0037).
    assert_eq!(unfit_sheets(&StatsTool::sheets(), &[]), []);
}

#[test]
fn a_call_that_asked_for_pass_times_waits_for_them_and_one_that_did_not_is_answered_without() {
    // Catches a call answered before the pass times it asked for are heard, as if the device had none, and a call that
    // asked for none held until they come.
    let took = GpuTimes::Took { elapsed_nanos: 5, passes: Vec::new() };
    let drawn = FrameDrawing::Drawn(FrameDrawn::default());

    assert_eq!(answered(true, drawn, &TimesHeard::Awaited), None);
    assert_eq!(answered(false, drawn, &TimesHeard::Awaited), Some(PassTimes::Unasked));
    assert_eq!(answered(true, drawn, &TimesHeard::Heard(GpuTimes::Unsupported)), Some(PassTimes::Unsupported));
    assert_eq!(
        answered(true, drawn, &TimesHeard::Heard(took)),
        Some(PassTimes::Took { elapsed_nanos: 5, passes: Vec::new() })
    );
}

#[test]
fn a_call_that_read_an_undrawn_cycle_is_answered_without_waiting_for_pass_times() {
    // Catches `render_stats` held while no window is drawn, as when the compositor asks for no covered window's frame:
    // no pass runs, so no time would ever come to answer it with.
    assert_eq!(answered(true, FrameDrawing::Undrawn, &TimesHeard::Awaited), Some(PassTimes::Undrawn));
    assert_eq!(answered(false, FrameDrawing::Undrawn, &TimesHeard::Awaited), Some(PassTimes::Unasked));
}
