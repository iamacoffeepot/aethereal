use super::{Activity, DeskState, Placement, Submission, Visibility};
use aethereal_data::text;

/// A desk with `line` typed into its bar.
fn typed(line: &str) -> DeskState {
    let mut state = DeskState::default();
    state.type_line(String::from(line));

    state
}

#[test]
fn inert_desk_starts_centered_and_submitting_docks_and_waits() {
    let mut state = typed("  lay out a reading room \n");
    assert_eq!(state.placement(), Placement::Centered);
    assert!(state.has_draft());

    assert_eq!(state.submit(), Submission::Asked);
    assert_eq!(state.placement(), Placement::Docked);
    assert_eq!(state.activity(), &Activity::Waiting { request: text!("lay out a reading room") });
    assert_eq!(state.draft(), "");
    assert!(!state.has_draft());
    assert!(state.waits());
}

#[test]
fn a_blank_line_submits_nothing_and_stays_centered() {
    for blank in ["", "   ", "\t\n"] {
        let mut state = typed(blank);
        assert!(!state.has_draft(), "{blank:?}");

        assert_eq!(state.submit(), Submission::Blank, "{blank:?}");
        assert_eq!(state.placement(), Placement::Centered, "{blank:?}");
        assert_eq!(state.activity(), &Activity::Idle, "{blank:?}");
        assert_eq!(state.draft(), blank);
    }
}

#[test]
fn a_later_request_takes_the_place_of_the_one_waited_on() {
    let mut state = typed("a reading room");
    state.submit();
    state.type_line(String::from("with a window seat"));

    assert_eq!(state.submit(), Submission::Asked);
    assert_eq!(state.activity(), &Activity::Waiting { request: text!("with a window seat") });
}

#[test]
fn folding_to_the_pill_and_back_keeps_the_line_and_the_wait() {
    let mut state = typed("a reading room");
    state.submit();
    state.type_line(String::from("and a la"));

    state.minimize();
    assert_eq!(state.visibility(), Visibility::Minimized);
    assert_eq!(state.placement(), Placement::Docked);
    assert!(state.waits());

    state.restore();
    assert_eq!(state.visibility(), Visibility::Open);
    assert_eq!(state.placement(), Placement::Docked);
    assert_eq!(state.draft(), "and a la");
    assert!(state.waits());
}
