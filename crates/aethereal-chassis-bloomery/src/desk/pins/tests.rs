//! The desk's pins driven as a person drives them: an element inspected with a click, its token typed into the
//! composer, its highlight following the element as the conversation scrolls, and let go as the token is deleted or
//! the draft is sent.

use super::Anchor;
use crate::Desk;
use crate::desk::stress_tests::click_node;
use crate::desk::{ChatRole, DeskNode};
use crate::tests::{Bench, desk_of, desk_path, program, run, window_of};
use aethereal_acp::protocol::SessionUpdate;
use aethereal_bloomery_acp::{AcpStreamEvent, StreamEvent};
use aethereal_bloomery_llm::SessionId;
use aethereal_bloomery_views::{InspectedElement, PinTarget, ScreenOf};
use aethereal_data::{Kind, Str, text};
use aethereal_math::{Rect2, Vec2};
use aethereal_substrate::harness::{Harness, Unheard};
use aethereal_ui::{ItemKey, KeyPath, Segment};
use aethereal_window::{Button, KeyEvent, Keyed, Pointed, PointerEvent};

/// Sends the desk `event` through the first keys its screen declares, and settles what it set going.
fn key(harness: &mut Harness<Bench>, event: KeyEvent) -> Result<(), Unheard> {
    let window = window_of(harness)?;
    let desk = desk_of(harness)?;
    harness.tell(desk, &Keyed { window, entry: 0, event })?;
    harness.settle();

    Ok(())
}

/// Types `request` into the line and sends it, then answers it with a partner's reply, so the next can be sent.
fn ask_and_answer(harness: &mut Harness<Bench>, request: Str) -> Result<(), Unheard> {
    let desk = desk_of(harness)?;
    key(harness, KeyEvent::KeyDown { code: text!("KeyQ"), key: text!("q"), repeat: false })?;
    key(harness, KeyEvent::Text { text: request })?;
    key(harness, KeyEvent::KeyDown { code: text!("Enter"), key: text!("Enter"), repeat: false })?;
    let session = SessionId::parse("bloomery-pins-1").expect("a session's identifier");
    let reply = AcpStreamEvent {
        session,
        event: StreamEvent::Update(SessionUpdate::AgentMessageChunk {
            text: text!("Looked at it."),
            session_id: Str::from_static("pins"),
        }),
    };
    harness.tell(desk, &reply)?;
    harness.settle();

    Ok(())
}

/// Where the X-ray inspector stands: the last of the six layers of the desk's whole-window stack, over the brush,
/// the canvas, the bar, the folded stamp, and the pins' highlights.
fn inspector() -> KeyPath {
    KeyPath::of(&[Segment::Place(0), Segment::Place(5)])
}

/// Where the user bubble of `message` stands in the conversation column above the docked bar.
fn bubble(message: u64) -> KeyPath {
    DeskNode::ChatCol.path().child(Segment::Item(ItemKey::new(message))).child(Segment::Place(1))
}

/// The part of the bubble of `message` the desk shows as it was last laid out, in the screen's pixels.
fn shown_bubble(harness: &mut Harness<Bench>, message: u64) -> Result<Option<Rect2>, Unheard> {
    let desk = desk_of(harness)?;

    Ok(harness.state(desk)?.ui.laid(&bubble(message)).and_then(super::shown))
}

/// The user messages' numbers, oldest first.
fn requests(harness: &mut Harness<Bench>) -> Result<Vec<u64>, Unheard> {
    let desk = desk_of(harness)?;
    let state = harness.state(desk)?;

    Ok(state.thread.messages().iter().filter(|msg| msg.role == ChatRole::User).map(|msg| msg.id).collect())
}

/// The last user message's number.
fn last_request(harness: &mut Harness<Bench>) -> Result<u64, Unheard> {
    let asked = requests(harness)?.last().copied();

    asked.ok_or_else(|| Unheard::Program(String::from("no request was sent")))
}

/// Turns the X-ray inspector on and clicks the middle of the user bubble of `message`, as a person picks it.
fn inspect_bubble(harness: &mut Harness<Bench>, message: u64) -> Result<Rect2, Unheard> {
    click_node(harness, DeskNode::InspectBtn)?;
    run(harness, 2);
    let Some(shown) = shown_bubble(harness, message)? else {
        return Err(Unheard::Program(format!("the bubble of message {message} is not shown")));
    };
    let window = window_of(harness)?;
    let desk = desk_of(harness)?;
    let Some(entry) = harness.state(desk)?.ui.hit_entry(&inspector()) else {
        return Err(Unheard::Program(String::from("the inspector takes no pointer")));
    };
    let Vec2 { x, y } = shown.center();
    harness.tell(desk, &Pointed { window, entry, event: PointerEvent::PointerMoved { x, y } })?;
    harness.tell(desk, &Pointed { window, entry, event: PointerEvent::PointerDown { x, y, button: Button::Main } })?;
    run(harness, 2);

    Ok(shown)
}

/// How far one notch of the wheel turns in these tests, in pixels: less than a bubble and its gap, so a bubble one
/// notch moves stays in view.
const NOTCH_PIXELS: f32 = 40.0;

/// Scrolls the conversation column by `notches` wheel notches, back up the conversation for positive, and lays out
/// what it moved.
fn wheel(harness: &mut Harness<Bench>, notches: i32) -> Result<(), Unheard> {
    let window = window_of(harness)?;
    let desk = desk_of(harness)?;
    let column = DeskNode::ChatCol.path();
    let state = harness.state(desk)?;
    let (Some(laid), Some(entry)) = (state.ui.laid(&column), state.ui.hit_entry(&column)) else {
        return Err(Unheard::Program(String::from("the conversation column takes no wheel")));
    };
    let Vec2 { x, y } = laid.rect.center();
    // A wheel turned down, a positive delta, scrolls on down the conversation.
    let delta_y = if notches > 0 {
        -NOTCH_PIXELS
    } else {
        NOTCH_PIXELS
    };
    for _ in 0..notches.unsigned_abs() {
        harness.tell(desk, &Pointed { window, entry, event: PointerEvent::Wheel { x, y, delta_x: 0.0, delta_y } })?;
        run(harness, 1);
    }
    run(harness, 2);

    Ok(())
}

/// The desk's highlights as its view draws them now.
fn highlights(harness: &mut Harness<Bench>) -> Result<Vec<Rect2>, Unheard> {
    let desk = desk_of(harness)?;

    Ok(harness.state(desk)?.pin_highlights())
}

#[test]
fn an_inspected_bubble_puts_its_short_token_in_the_draft_and_what_it_is_in_the_pin() -> Result<(), Unheard> {
    // Catches the composer showing the expanded reference rather than the short token, or a pin that keeps only its
    // token: no actor path, screen, key, role, or bounds read from the element as it was picked.
    let mut harness = program()?;
    ask_and_answer(&mut harness, text!("the header looks clipped"))?;
    let message = last_request(&mut harness)?;
    let picked = inspect_bubble(&mut harness, message)?;

    let desk = desk_of(&mut harness)?;
    let state = harness.state(desk)?;
    let token = format!(":desk/msg_{message}:");
    assert_eq!(state.state().draft(), format!("{token} "));
    let [held] = state.pins.as_slice() else {
        return Err(Unheard::Program(format!("one pin is held: {:?}", state.pins)));
    };
    assert_eq!(held.pin.label.as_str(), token);
    assert_eq!(held.anchor, Anchor::Bubble { message });
    let scale = state.ui.scale();
    let expected = InspectedElement {
        screen: ScreenOf { name: Some(text!("desk")), kind: Desk::NAME, actor: desk_path() },
        key: text!("desk/msg_{message}"),
        role: text!("UserBubble"),
        detail: text!("User #{message}: the header looks clipped"),
        bounds: Rect2 { min: picked.min / scale, max: picked.max / scale },
    };
    assert_eq!(held.pin.target, PinTarget::Element(expected));

    Ok(())
}

#[test]
fn the_highlight_follows_its_element_as_the_column_scrolls_and_hides_while_it_is_scrolled_away() -> Result<(), Unheard>
{
    // Catches a highlight drawn where the element stood when it was picked rather than where it stands now, a stale
    // rectangle left over other content once the element scrolls out of the column, or the pin let go with it.
    let mut harness = program()?;
    for at in 0..12 {
        ask_and_answer(&mut harness, text!("request {at}"))?;
    }
    // The request before the last, with a reply and a request beneath it: a notch keeps it in view.
    let asked = requests(&mut harness)?;
    let Some(&message) = asked.iter().rev().nth(1) else {
        return Err(Unheard::Program(format!("twelve requests were sent: {asked:?}")));
    };
    let _ = inspect_bubble(&mut harness, message)?;
    // The token typed into the draft settles the docked bar, so the bubble is read where it stands now.
    let Some(picked) = shown_bubble(&mut harness, message)? else {
        return Err(Unheard::Program(String::from("the picked bubble is not shown")));
    };
    assert_eq!(highlights(&mut harness)?, vec![picked]);

    wheel(&mut harness, 1)?;
    let Some(moved) = shown_bubble(&mut harness, message)? else {
        return Err(Unheard::Program(String::from("one notch scrolled the bubble out of view")));
    };
    assert_ne!(moved, picked, "one notch moves the bubble");
    assert_eq!(highlights(&mut harness)?, vec![moved]);

    wheel(&mut harness, 40)?;
    assert_eq!(shown_bubble(&mut harness, message)?, None, "the bubble is scrolled away");
    assert_eq!(highlights(&mut harness)?, Vec::new());
    let desk = desk_of(&mut harness)?;
    assert_eq!(harness.state(desk)?.pins.len(), 1, "the pin stays in the composer");

    wheel(&mut harness, -41)?;
    let back = shown_bubble(&mut harness, message)?;
    assert!(back.is_some(), "the bubble is scrolled back");
    assert_eq!(highlights(&mut harness)?, back.into_iter().collect::<Vec<_>>());

    Ok(())
}

#[test]
fn the_highlight_hides_while_the_desk_is_folded_away_and_returns_as_it_opens() -> Result<(), Unheard> {
    // Catches a highlight left floating over the board once its element is no longer laid out at all.
    let mut harness = program()?;
    ask_and_answer(&mut harness, text!("fold me"))?;
    let message = last_request(&mut harness)?;
    let _ = inspect_bubble(&mut harness, message)?;

    key(&mut harness, KeyEvent::KeyDown { code: text!("Escape"), key: text!("Escape"), repeat: false })?;
    run(&mut harness, 3);
    assert_eq!(shown_bubble(&mut harness, message)?, None, "the folded desk shows no bubble");
    assert_eq!(highlights(&mut harness)?, Vec::new());

    key(&mut harness, KeyEvent::KeyDown { code: text!("Escape"), key: text!("Escape"), repeat: false })?;
    run(&mut harness, 3);
    let Some(opened) = shown_bubble(&mut harness, message)? else {
        return Err(Unheard::Program(String::from("the opened desk shows the bubble again")));
    };
    assert_eq!(highlights(&mut harness)?, vec![opened]);

    Ok(())
}

#[test]
fn deleting_the_token_lets_the_pin_go_and_takes_its_highlight_down() -> Result<(), Unheard> {
    // Catches a pin kept, highlighted, and sent with the request after the person deleted its token from the draft.
    let mut harness = program()?;
    ask_and_answer(&mut harness, text!("never mind"))?;
    let message = last_request(&mut harness)?;
    let _ = inspect_bubble(&mut harness, message)?;

    for _ in 0..2 {
        key(&mut harness, KeyEvent::KeyDown { code: text!("Backspace"), key: text!("Backspace"), repeat: false })?;
    }
    run(&mut harness, 2);

    let desk = desk_of(&mut harness)?;
    let state = harness.state(desk)?;
    assert_eq!(state.state().draft(), format!(":desk/msg_{message}"));
    assert!(state.pins.is_empty(), "{:?}", state.pins);
    assert_eq!(state.pin_highlights(), Vec::new());

    Ok(())
}

#[test]
fn sending_the_draft_takes_the_highlight_down_at_once() -> Result<(), Unheard> {
    // Catches a highlight left over the element after the request that named it was sent.
    let mut harness = program()?;
    ask_and_answer(&mut harness, text!("send me"))?;
    let message = last_request(&mut harness)?;
    let _ = inspect_bubble(&mut harness, message)?;
    assert_eq!(highlights(&mut harness)?.len(), 1);

    key(&mut harness, KeyEvent::KeyDown { code: text!("Enter"), key: text!("Enter"), repeat: false })?;
    run(&mut harness, 2);

    assert_eq!(highlights(&mut harness)?, Vec::new());

    Ok(())
}
