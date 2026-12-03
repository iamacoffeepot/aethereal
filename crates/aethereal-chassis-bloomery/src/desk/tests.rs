//! The desk driven as a person drives it from the keyboard: its line typed into and entered, each key delivered
//! through the first keys its screen declares, its own, as the window delivers a key that reaches them.

use super::{Activity, DeskNode, Placement, Visibility};
use crate::tests::{Bench, desk_of, program, run, window_of};
use aethereal_substrate::harness::{Harness, Unheard};
use aethereal_ui::Focus;
use aethereal_window::{KeyEvent, Keyed};

/// Sends the desk `event` through the first keys its screen declares, and settles what it set going.
fn key(harness: &mut Harness<Bench>, event: KeyEvent) -> Result<(), Unheard> {
    let window = window_of(harness)?;
    let desk = desk_of(harness)?;
    harness.tell(desk, &Keyed { window, entry: 0, event })?;
    harness.settle();

    Ok(())
}

/// Types `text` into what has the desk's focus, as the window sends the key that types it and then its text, and runs
/// the cycles that lay out what it changed.
fn type_text(harness: &mut Harness<Bench>, text: &str) -> Result<(), Unheard> {
    key(harness, KeyEvent::KeyDown { code: String::from("KeyA"), key: String::from("a"), repeat: false })?;
    key(harness, KeyEvent::Text { text: String::from(text) })?;
    run(harness, 3);

    Ok(())
}

/// Presses Enter, and runs the cycles that lay out what it changed.
fn enter(harness: &mut Harness<Bench>) -> Result<(), Unheard> {
    key(harness, KeyEvent::KeyDown { code: String::from("Enter"), key: String::from("Enter"), repeat: false })?;
    run(harness, 3);

    Ok(())
}

#[test]
fn the_desk_opens_centered_and_idle_with_its_line_focused() -> Result<(), Unheard> {
    let mut harness = program()?;
    let desk = desk_of(&mut harness)?;
    let state = harness.state(desk)?;

    assert_eq!(state.state().placement(), Placement::Centered);
    assert_eq!(state.state().visibility(), Visibility::Open);
    assert_eq!(state.state().activity(), &Activity::Idle);
    assert_eq!(state.ui.table().focus(), &Focus::On(DeskNode::Prompt.path()));

    Ok(())
}

#[test]
fn a_request_typed_and_entered_docks_waits_and_pulses_with_time() -> Result<(), Unheard> {
    let mut harness = program()?;
    let desk = desk_of(&mut harness)?;
    enter(&mut harness)?;
    assert_eq!(harness.state(desk)?.state().activity(), &Activity::Idle, "a blank line asks nothing");
    assert_eq!(harness.state(desk)?.state().placement(), Placement::Centered, "blank enter stays centered");

    type_text(&mut harness, " a quiet reading room ")?;
    assert_eq!(harness.state(desk)?.state().draft(), " a quiet reading room ");
    enter(&mut harness)?;
    let waited = harness.state(desk)?.now_nanos;
    run(&mut harness, 3);

    let state = harness.state(desk)?;
    assert_eq!(state.state().placement(), Placement::Docked);
    assert_eq!(state.state().activity(), &Activity::Waiting { request: String::from("a quiet reading room") });
    assert_eq!(state.state().draft(), "");
    assert!(state.now_nanos > waited, "the pulse follows the time: {waited} then {}", state.now_nanos);

    let Some(line) = state.ui.laid(&DeskNode::Prompt.path()) else {
        return Err(Unheard::Program(String::from("the docked line was not laid out")));
    };
    assert!((600.0..720.0).contains(&line.rect.max.y), "docked along the foot: {:?}", line.rect);

    Ok(())
}

#[test]
fn escape_folds_the_desk_to_the_stamp_and_restores_it() -> Result<(), Unheard> {
    let mut harness = program()?;
    let desk = desk_of(&mut harness)?;

    key(&mut harness, KeyEvent::KeyDown { code: String::from("Escape"), key: String::from("Escape"), repeat: false })?;
    run(&mut harness, 3);
    assert_eq!(harness.state(desk)?.state().visibility(), Visibility::Minimized);

    key(&mut harness, KeyEvent::KeyDown { code: String::from("Escape"), key: String::from("Escape"), repeat: false })?;
    run(&mut harness, 3);
    assert_eq!(harness.state(desk)?.state().visibility(), Visibility::Open);

    Ok(())
}
