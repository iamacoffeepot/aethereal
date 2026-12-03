//! The desk driven as a person drives it from the keyboard: its line typed into and entered, each key delivered
//! through the first keys its screen declares, its own, as the window delivers a key that reaches them.

use super::styles::HERO_STAMP;
use super::{Activity, DeskNode, Placement, Visibility};
use crate::tests::{Bench, desk_of, program, run, window_of};
use aethereal_substrate::harness::{Harness, Unheard};
use aethereal_ui::{Focus, Segment};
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

#[test]
fn the_hero_stamp_lays_its_three_silhouettes_over_one_another_at_its_size() -> Result<(), Unheard> {
    // Catches a layer measured at its document's own size or at nothing, or laid beside the others rather than over
    // them, which pulls the blossom out of its seal.
    let mut harness = program()?;
    let desk = desk_of(&mut harness)?;
    let state = harness.state(desk)?;
    let stamp = DeskNode::HeroStamp.path();
    let Some(whole) = state.ui.laid(&stamp) else {
        return Err(Unheard::Program(String::from("the hero stamp was not laid out")));
    };

    assert_eq!((whole.rect.width(), whole.rect.height()), (HERO_STAMP, HERO_STAMP));
    for place in 0..3 {
        let Some(layer) = state.ui.laid(&stamp.child(Segment::Place(place))) else {
            return Err(Unheard::Program(format!("the stamp's layer {place} was not laid out")));
        };
        assert_eq!(layer.rect, whole.rect, "layer {place}");
    }

    Ok(())
}

#[test]
fn the_stamp_s_blossom_rests_while_idle_and_swirls_against_its_stamens_while_waiting() -> Result<(), Unheard> {
    // Catches a stamp left turning while nothing is asked, one that stands still while Bloomery works, and stamens
    // turned with the blossom rather than against it.
    let mut harness = program()?;
    let desk = desk_of(&mut harness)?;
    assert_eq!(harness.state(desk)?.bloom_angle(), 0.0);

    type_text(&mut harness, "a lantern")?;
    enter(&mut harness)?;
    run(&mut harness, 6);

    let state = harness.state(desk)?;
    let turn = state.bloom_angle();
    assert!(turn > 0.0, "the blossom turns while waiting: {turn}");
    assert_eq!(state.heart_angle(), -turn);

    Ok(())
}
