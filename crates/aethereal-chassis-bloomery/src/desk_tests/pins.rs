//! The desk's pins driven as a person drives them: an element inspected with a click, its token typed into the
//! composer, its highlight following the element as the conversation scrolls, and let go as the token is deleted or
//! the draft is sent.

use super::stress::click_node;
use crate::tests::{Bench, desk_of, desk_path, program_gpu, run, window_of};
use aethereal_acp::protocol::SessionUpdate;
use aethereal_bloomery_acp::{AcpStreamEvent, StreamEvent};
use aethereal_bloomery_desk::pins::{Anchor, shown};
use aethereal_bloomery_desk::{ChatRole, ComposerNode, DeskNode};
use aethereal_bloomery_views::PinTarget;
use aethereal_data::{Str, text};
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

/// Types `request` into the line and sends it, then answers and stops the turn so the next sends immediately.
fn ask_and_answer(harness: &mut Harness<Bench>, request: Str) -> Result<(), Unheard> {
    use aethereal_bloomery_views::{DeskId, DeskSession};

    let desk = desk_of(harness)?;
    if harness.state(desk)?.active_agent().is_none() {
        super::open_desk_chat_on(harness, desk)?;
    }
    key(harness, KeyEvent::KeyDown { code: text!("KeyQ"), key: text!("q"), repeat: false })?;
    key(harness, KeyEvent::Text { text: request })?;
    key(harness, KeyEvent::KeyDown { code: text!("Enter"), key: text!("Enter"), repeat: false })?;
    let session = DeskSession::first(DeskId(text!("desk"))).id().expect("a desk session's id");
    let reply = AcpStreamEvent {
        session,
        event: StreamEvent::Update(SessionUpdate::AgentMessageChunk {
            text: text!("Looked at it."),
            session_id: Str::from_static("pins"),
        }),
    };
    harness.tell(desk, &reply)?;
    harness.settle();
    // Empty Enter settles the active turn cleanly in the viewless Bench so subsequent turns send immediately.
    key(harness, KeyEvent::KeyDown { code: text!("Enter"), key: text!("Enter"), repeat: false })?;

    Ok(())
}

/// Where the X-ray inspector stands, named via `view!` (`name: inspect_overlay`).
fn inspector() -> KeyPath {
    DeskNode::InspectOverlay.path()
}

/// Where the user bubble of `message` stands in the conversation column above the docked bar.
fn bubble(message: u64) -> KeyPath {
    DeskNode::chat_col().path().child(Segment::Item(ItemKey::new(message))).child(Segment::Place(1))
}

/// The part of the bubble of `message` the desk shows as it was last laid out, in the screen's pixels.
fn shown_bubble(harness: &mut Harness<Bench>, message: u64) -> Result<Option<Rect2>, Unheard> {
    let desk = desk_of(harness)?;

    Ok(harness.state(desk)?.ui.laid(&bubble(message)).and_then(shown))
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

/// Turns the X-ray inspector on and clicks the middle of the user bubble of `message`, driving the real GPU
/// `InspectPixel` readback pipeline end-to-end (including `InspectOverlay` self-filtering and `Screen::describe_entry`).
fn inspect_bubble(harness: &mut Harness<Bench>, message: u64) -> Result<Rect2, Unheard> {
    click_node(harness, DeskNode::composer(ComposerNode::InspectBtn))?;
    run(harness, 3);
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
    run(harness, 3);
    let Some(entry) = harness.state(desk)?.ui.hit_entry(&inspector()) else {
        return Err(Unheard::Program(String::from("the inspector takes no pointer after hover")));
    };
    harness.tell(desk, &Pointed { window, entry, event: PointerEvent::PointerDown { x, y, button: Button::Main } })?;
    run(harness, 3);

    Ok(shown)
}

/// The part of the pinned UI node `path` shown as last laid out, in screen pixels.
fn shown_node(harness: &mut Harness<Bench>, path: &KeyPath) -> Result<Option<Rect2>, Unheard> {
    let desk = desk_of(harness)?;

    Ok(harness.state(desk)?.ui.laid(path).and_then(shown))
}

/// How far one notch of the wheel turns in these tests, in pixels: less than a bubble and its gap, so a bubble one
/// notch moves stays in view.
const NOTCH_PIXELS: f32 = 40.0;

/// Scrolls the conversation column by `notches` wheel notches, back up the conversation for positive, and lays out
/// what it moved.
fn wheel(harness: &mut Harness<Bench>, notches: i32) -> Result<(), Unheard> {
    let window = window_of(harness)?;
    let desk = desk_of(harness)?;
    let column = DeskNode::chat_col().path();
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

    Ok(harness.state(desk)?.pin_highlights().into_iter().map(|target| target.rect).collect())
}

#[test]
fn an_inspected_bubble_puts_its_short_token_in_the_draft_and_what_it_is_in_the_pin() -> Result<(), Unheard> {
    // Catches the composer showing the expanded reference rather than the short token, or a pin that keeps only its
    // token: no actor path, screen, key, role, or bounds read from the element as it was picked.
    let Some(mut harness) = program_gpu()? else {
        return Ok(());
    };
    ask_and_answer(&mut harness, text!("the header looks clipped"))?;
    let message = last_request(&mut harness)?;
    let picked = inspect_bubble(&mut harness, message)?;

    let desk = desk_of(&mut harness)?;
    let state = harness.state(desk)?;
    let [held] = state.pins.as_slice() else {
        return Err(Unheard::Program(format!("one pin is held: {:?}", state.pins)));
    };
    let token = held.pin.label.as_str();
    assert!(token.starts_with(':') && token.ends_with(':'), "short chip token: {token}");
    assert_eq!(state.state().draft(), format!("{token} "));
    let Anchor::Node(pinned_path) = &held.anchor else {
        return Err(Unheard::Program(format!("expected Anchor::Node, got {:?}", held.anchor)));
    };
    let bubble_prefix = bubble(message).format_str();
    assert!(
        pinned_path.format_str().as_str().starts_with(bubble_prefix.as_str()),
        "GPU-picked node {} should belong to bubble {}",
        pinned_path.format_str(),
        bubble_prefix
    );
    let scale = state.ui.scale();
    let PinTarget::Element(element) = &held.pin.target else {
        return Err(Unheard::Program(format!("expected Element pin, got {:?}", held.pin.target)));
    };
    assert_eq!(element.screen.actor, desk_path());
    assert_eq!(element.role.as_str(), "PANEL · aether.render.interface");
    assert!(element.detail.as_str().contains("the header looks clipped"), "detail: {}", element.detail);
    assert_eq!(
        element.bounds,
        Rect2 { min: picked.min / scale, max: picked.max / scale },
        "pin captures exact GPU-picked bounds at pick time"
    );
    let Some(laid_pinned) = state.ui.laid(pinned_path).and_then(shown) else {
        return Err(Unheard::Program(String::from("pinned node is not laid out")));
    };
    assert_eq!(
        state.pin_highlights().into_iter().map(|target| target.rect).collect::<Vec<_>>(),
        vec![laid_pinned],
        "live highlight follows the pinned node immediately after the chip bar shifts layout"
    );

    Ok(())
}

#[test]
fn the_highlight_follows_its_element_as_the_column_scrolls_and_hides_while_it_is_scrolled_away() -> Result<(), Unheard>
{
    // Catches a highlight drawn where the element stood when it was picked rather than where it stands now, a stale
    // rectangle left over other content once the element scrolls out of the column, or the pin let go with it.
    let Some(mut harness) = program_gpu()? else {
        return Ok(());
    };
    for at in 0..12 {
        ask_and_answer(&mut harness, text!("request {at}"))?;
    }
    // The request before the last, with a reply and a request beneath it: a notch keeps it in view.
    let asked = requests(&mut harness)?;
    let Some(&message) = asked.iter().rev().nth(1) else {
        return Err(Unheard::Program(format!("twelve requests were sent: {asked:?}")));
    };
    let _ = inspect_bubble(&mut harness, message)?;
    let desk = desk_of(&mut harness)?;
    let Anchor::Node(pinned_path) = harness.state(desk)?.pins[0].anchor.clone() else {
        return Err(Unheard::Program(String::from("expected Anchor::Node pin")));
    };
    // The token typed into the draft settles the docked bar, so the pinned node is read where it stands now.
    let Some(picked) = shown_node(&mut harness, &pinned_path)? else {
        return Err(Unheard::Program(String::from("the picked node is not shown")));
    };
    assert_eq!(highlights(&mut harness)?, vec![picked]);

    wheel(&mut harness, 1)?;
    let Some(moved) = shown_node(&mut harness, &pinned_path)? else {
        return Err(Unheard::Program(String::from("one notch scrolled the pinned node out of view")));
    };
    assert_ne!(moved, picked, "one notch moves the pinned node");
    assert_eq!(highlights(&mut harness)?, vec![moved]);

    wheel(&mut harness, 40)?;
    assert_eq!(shown_node(&mut harness, &pinned_path)?, None, "the pinned node is scrolled away");
    assert_eq!(highlights(&mut harness)?, Vec::new());
    assert_eq!(harness.state(desk)?.pins.len(), 1, "the pin stays in the composer");

    wheel(&mut harness, -41)?;
    let back = shown_node(&mut harness, &pinned_path)?;
    assert!(back.is_some(), "the pinned node is scrolled back");
    assert_eq!(highlights(&mut harness)?, back.into_iter().collect::<Vec<_>>());

    Ok(())
}

#[test]
fn the_highlight_hides_while_the_desk_is_folded_away_and_returns_as_it_opens() -> Result<(), Unheard> {
    // Catches a highlight left floating over the board once its element is no longer laid out at all.
    let Some(mut harness) = program_gpu()? else {
        return Ok(());
    };
    ask_and_answer(&mut harness, text!("fold me"))?;
    let message = last_request(&mut harness)?;
    let _ = inspect_bubble(&mut harness, message)?;
    let desk = desk_of(&mut harness)?;
    let Anchor::Node(pinned_path) = harness.state(desk)?.pins[0].anchor.clone() else {
        return Err(Unheard::Program(String::from("expected Anchor::Node pin")));
    };

    key(&mut harness, KeyEvent::KeyDown { code: text!("F1"), key: text!("F1"), repeat: false })?;
    run(&mut harness, 3);
    assert_eq!(shown_node(&mut harness, &pinned_path)?, None, "the folded desk shows no pinned node");
    assert_eq!(highlights(&mut harness)?, Vec::new());

    key(&mut harness, KeyEvent::KeyDown { code: text!("F1"), key: text!("F1"), repeat: false })?;
    run(&mut harness, 3);
    let Some(opened) = shown_node(&mut harness, &pinned_path)? else {
        return Err(Unheard::Program(String::from("the opened desk shows the pinned node again")));
    };
    assert_eq!(highlights(&mut harness)?, vec![opened]);

    Ok(())
}

#[test]
fn deleting_the_token_lets_the_pin_go_and_takes_its_highlight_down() -> Result<(), Unheard> {
    // Catches a pin kept, highlighted, and sent with the request after the person deleted its token from the draft.
    let Some(mut harness) = program_gpu()? else {
        return Ok(());
    };
    ask_and_answer(&mut harness, text!("never mind"))?;
    let message = last_request(&mut harness)?;
    let _ = inspect_bubble(&mut harness, message)?;
    let desk = desk_of(&mut harness)?;
    let token = harness.state(desk)?.pins[0].pin.label.as_str().to_owned();
    let expected_prefix = token.strip_suffix(':').expect("token ends with colon").to_owned();

    for _ in 0..2 {
        key(&mut harness, KeyEvent::KeyDown { code: text!("Backspace"), key: text!("Backspace"), repeat: false })?;
    }
    run(&mut harness, 2);

    let state = harness.state(desk)?;
    assert_eq!(state.state().draft(), expected_prefix);
    assert!(state.pins.is_empty(), "{:?}", state.pins);
    assert_eq!(state.pin_highlights(), Vec::new());

    Ok(())
}

#[test]
fn sending_the_draft_takes_the_highlight_down_at_once() -> Result<(), Unheard> {
    // Catches a highlight left over the element after the request that named it was sent.
    let Some(mut harness) = program_gpu()? else {
        return Ok(());
    };
    ask_and_answer(&mut harness, text!("send me"))?;
    let message = last_request(&mut harness)?;
    let _ = inspect_bubble(&mut harness, message)?;
    assert_eq!(highlights(&mut harness)?.len(), 1);

    key(&mut harness, KeyEvent::KeyDown { code: text!("Enter"), key: text!("Enter"), repeat: false })?;
    run(&mut harness, 2);

    assert_eq!(highlights(&mut harness)?, Vec::new());

    Ok(())
}

#[test]
fn xray_hover_keeps_inspect_overlay_hit_entry_constant_and_never_self_picks() -> Result<(), Unheard> {
    // Catches `InspectOverlay` changing its draw-layer count across Idle/Hovering/row-count transitions (which shifts
    // `Slot::Hit(inspect_overlay)` and makes `Window` fire spurious `PointerLeft` -> `xray_leave()`), and verifies
    // GPU `InspectPixel` never self-picks `inspect_overlay`, `target_highlight`, or `markup_canvas` draw layers.
    let Some(mut harness) = program_gpu()? else {
        return Ok(());
    };
    ask_and_answer(&mut harness, text!("first bubble to inspect"))?;
    let first_msg = last_request(&mut harness)?;
    ask_and_answer(&mut harness, text!("second bubble to inspect"))?;
    let second_msg = last_request(&mut harness)?;

    click_node(&mut harness, DeskNode::composer(ComposerNode::InspectBtn))?;
    run(&mut harness, 3);

    let window = window_of(&mut harness)?;
    let desk = desk_of(&mut harness)?;
    let own_path = desk_path();
    let initial_entry = harness
        .state(desk)?
        .ui
        .hit_entry(&inspector())
        .ok_or_else(|| Unheard::Program(String::from("inspect overlay has no hit entry")))?;

    let Some(first_box) = shown_bubble(&mut harness, first_msg)? else {
        return Err(Unheard::Program(String::from("first bubble is not shown")));
    };
    let Some(second_box) = shown_bubble(&mut harness, second_msg)? else {
        return Err(Unheard::Program(String::from("second bubble is not shown")));
    };

    // Hover several points inside the first bubble: hit entry index must never shift and highlight rect stays steady.
    let mut first_rect = None;
    for offset in [Vec2::ZERO, Vec2::new(6.0, 2.0), Vec2::new(-5.0, -2.0)] {
        let pt = first_box.center() + offset;
        harness.tell(
            desk,
            &Pointed { window, entry: initial_entry, event: PointerEvent::PointerMoved { x: pt.x, y: pt.y } },
        )?;
        run(&mut harness, 3);
        let state = harness.state(desk)?;
        assert_eq!(
            state.ui.hit_entry(&inspector()),
            Some(initial_entry),
            "InspectOverlay Slot::Hit entry must not shift while hovering"
        );
        let hovered = state
            .hovered_inspect()
            .ok_or_else(|| Unheard::Program(String::from("expected hovered target over first bubble")))?;
        assert_eq!(hovered.actor, own_path);
        assert!(
            !matches!(hovered.title.as_str(), "inspect_overlay" | "target_highlight" | "markup_canvas"),
            "X-ray must never self-pick its own chrome: {hovered:?}"
        );
        assert!(hovered.rect.is_some(), "described UI bubble must carry a highlight rect");
        if let Some(prev_rect) = first_rect {
            assert_eq!(hovered.rect, Some(prev_rect), "highlight rect must stay stationary inside the same widget");
        } else {
            first_rect = hovered.rect;
        }
    }

    // Move to the second bubble: hit entry stays identical and highlight moves cleanly to the second bubble's rect.
    let second_center = second_box.center();
    harness.tell(
        desk,
        &Pointed {
            window,
            entry: initial_entry,
            event: PointerEvent::PointerMoved { x: second_center.x, y: second_center.y },
        },
    )?;
    run(&mut harness, 3);
    let state = harness.state(desk)?;
    assert_eq!(state.ui.hit_entry(&inspector()), Some(initial_entry));
    let second_hovered = state
        .hovered_inspect()
        .ok_or_else(|| Unheard::Program(String::from("expected hovered target over second bubble")))?;
    assert_eq!(second_hovered.actor, own_path);
    assert!(second_hovered.rect.is_some());
    assert_ne!(second_hovered.rect, first_rect);

    // Move into the unobstructed stage area over the remote VoidBackdrop actor: hit entry stays identical and X-ray
    // picks the remote actor rather than `InspectOverlay`'s frame border or callout card.
    harness.tell(
        desk,
        &Pointed { window, entry: initial_entry, event: PointerEvent::PointerMoved { x: 260.0, y: 260.0 } },
    )?;
    run(&mut harness, 3);
    let state = harness.state(desk)?;
    assert_eq!(state.ui.hit_entry(&inspector()), Some(initial_entry));
    let stage_hovered = state
        .hovered_inspect()
        .ok_or_else(|| Unheard::Program(String::from("expected hovered target over remote VoidBackdrop")))?;
    assert_ne!(stage_hovered.actor, own_path, "stage hover must pick remote actor, not Desk chrome: {stage_hovered:?}");

    Ok(())
}
