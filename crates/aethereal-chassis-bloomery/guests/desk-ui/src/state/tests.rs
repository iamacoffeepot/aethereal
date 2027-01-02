use super::{Activity, DeskState, Placement, Visibility};
use aethereal_data::text;

/// A desk that waits on `request`.
fn waiting(request: &'static str) -> DeskState {
    let mut state = DeskState::default();
    state.begin_waiting(text!("{request}"));

    state
}

#[test]
fn inert_desk_starts_centered_and_a_request_docks_it_and_keeps_the_line() {
    let mut state = DeskState::default();
    assert_eq!(state.placement(), Placement::Centered);
    state.type_line(String::from("and a la"));

    state.begin_waiting(text!("lay out a reading room"));
    assert_eq!(state.placement(), Placement::Docked);
    assert_eq!(state.activity(), &Activity::Waiting { request: text!("lay out a reading room") });
    assert_eq!(state.draft(), "and a la");
    assert!(state.waits());
}

#[test]
fn a_blank_line_is_no_draft() {
    for blank in ["", "   ", "\t\n"] {
        let mut state = DeskState::default();
        state.type_line(String::from(blank));

        assert!(!state.has_draft(), "{blank:?}");
    }
}

#[test]
fn a_later_request_takes_the_place_of_the_one_waited_on() {
    let mut state = waiting("a reading room");

    state.begin_waiting(text!("with a window seat"));

    assert_eq!(state.activity(), &Activity::Waiting { request: text!("with a window seat") });
}

#[test]
fn folding_to_the_pill_and_back_keeps_the_line_and_the_wait() {
    let mut state = waiting("a reading room");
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
