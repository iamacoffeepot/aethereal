//! Stress tests for Bloomery's `Desk` input, virtualized chat `Scroll`, incremental Markdown streaming, and renderer
//! layout under long replies, large code blocks/tables, heavy composer input, and deep conversation history.

use super::{ChatMessage, ChatRole, DeskNode};
use crate::tests::{Bench, desk_of, program, run, window_of};
use aethereal_acp::protocol::SessionUpdate;
use aethereal_bloomery_acp::{AcpStreamEvent, StreamEvent};
use aethereal_bloomery_views::{DeskId, DeskSession};
use aethereal_data::{Str, text};
use aethereal_substrate::harness::{Harness, Unheard};
use aethereal_ui::Segment;
use aethereal_window::{Button, Hearer, KeyEvent, Keyed, Over, Pointed, PointerEvent};
use core::fmt::Write as _;
use std::sync::Arc;

fn key(harness: &mut Harness<Bench>, event: KeyEvent) -> Result<(), Unheard> {
    let window = window_of(harness)?;
    let desk = desk_of(harness)?;
    harness.tell(desk, &Keyed { window, entry: 0, event })?;
    harness.settle();

    Ok(())
}

/// Moves the pointer over `node`'s middle, presses, and releases there, as a person clicks it.
pub(super) fn click_node(harness: &mut Harness<Bench>, node: DeskNode) -> Result<(), Unheard> {
    let window = window_of(harness)?;
    let desk = desk_of(harness)?;
    let actor = desk.protocol::<Hearer>();
    let path = node.path();
    let Some(laid) = harness.state(desk)?.ui.laid(&path) else {
        return Err(Unheard::Program(format!("{node:?} was not laid out")));
    };
    let Some(entry) = harness.state(desk)?.ui.hit_entry(&path) else {
        return Err(Unheard::Program(format!("no hit entry for {node:?}")));
    };
    let center = (laid.rect.min + laid.rect.max) * 0.5;
    harness.tell(desk, &Pointed { window, entry, event: PointerEvent::PointerMoved { x: center.x, y: center.y } })?;
    harness.tell(
        desk,
        &Pointed { window, entry, event: PointerEvent::PointerDown { x: center.x, y: center.y, button: Button::Main } },
    )?;
    harness.tell(
        desk,
        &Pointed {
            window,
            entry,
            event: PointerEvent::PointerUp {
                x: center.x,
                y: center.y,
                button: Button::Main,
                over: Over::Entry { actor, entry, x: center.x, y: center.y },
            },
        },
    )?;
    run(harness, 2);

    Ok(())
}

fn build_large_markdown_reply() -> String {
    let mut out = String::with_capacity(20_000);
    out.push_str(
        "# Architecture Audit Report

",
    );
    out.push_str(
        "Streaming long reply with headings, lists, wide digest tables, and large code fences.

",
    );
    out.push_str(
        "| File | BLAKE3 Digest | Status |
| --- | --- | --- |
",
    );
    for idx in 0..16_u32 {
        let _ = writeln!(out, "| `crates/module_{idx:02}/src/lib.rs` | `{idx:064x}` | updated |");
    }
    out.push_str(
        "
## Detailed Findings

",
    );
    for section in 0..12_u32 {
        let _ = writeln!(
            out,
            "- **Finding {section}:** Verified token wrapping on `{section:064x}` and incremental layout across nested              paragraphs and inline `code_span_{section}` runs."
        );
    }
    out.push_str(
        "
```rust
",
    );
    for line in 0..180_u32 {
        let _ = writeln!(
            out,
            "pub fn stress_step_{line:03}(acc: u64, delta_nanos: u64) -> u64 {{ acc.wrapping_add(delta_nanos + {line}) }}"
        );
    }
    out.push_str(
        "```

> Summary: every invariant held under sustained streaming load.
",
    );

    out
}

#[test]
fn streaming_long_markdown_reply_keeps_finished_blocks_shared_and_bounded() -> Result<(), Unheard> {
    // Catches O(N*M) full Markdown re-parsing per streamed chunk or layout overflow when a ~18 KB rich Markdown reply
    // streams token-by-token into the docked chat scroll.
    let mut harness = program()?;
    let desk = desk_of(&mut harness)?;

    key(&mut harness, KeyEvent::KeyDown { code: text!("KeyA"), key: text!("a"), repeat: false })?;
    key(&mut harness, KeyEvent::Text { text: text!("Run full audit") })?;
    key(&mut harness, KeyEvent::KeyDown { code: text!("Enter"), key: text!("Enter"), repeat: false })?;
    run(&mut harness, 2);

    let full_reply = build_large_markdown_reply();
    assert!(full_reply.len() > 15_000, "stress reply should exceed 15 KB, got {}", full_reply.len());

    let session = DeskSession::first(DeskId(text!("desk"))).id().expect("a desk session's id");
    assert!(harness.state(desk)?.thread.reply().is_none(), "no reply bubble opens before the agent says anything");

    // Stream in 64-byte chunks (~250 chunks), stepping the UI periodically as frames arrive.
    let mut prior_finished_block = None;
    let bytes = full_reply.as_bytes();
    let mut offset = 0;
    let mut chunk_index = 0_u32;
    while offset < bytes.len() {
        let mut end = (offset + 64).min(bytes.len());
        while end < bytes.len() && !full_reply.is_char_boundary(end) {
            end += 1;
        }
        let chunk = Str::copy_str(&full_reply[offset..end]);
        offset = end;
        chunk_index += 1;

        harness.tell(
            desk,
            &AcpStreamEvent {
                session: session.clone(),
                event: StreamEvent::Update(SessionUpdate::AgentMessageChunk {
                    text: chunk,
                    session_id: Str::from_static("stress"),
                }),
            },
        )?;

        if chunk_index.is_multiple_of(25) || offset == bytes.len() {
            run(&mut harness, 1);
            let state = harness.state(desk)?;
            let blocks = state.thread.reply().expect("the streamed reply's bubble").text.blocks();
            if blocks.len() >= 3 {
                if let Some(ref saved) = prior_finished_block {
                    assert!(
                        Arc::ptr_eq(saved, &blocks[0].body),
                        "first finished Markdown block was remade instead of kept shared at chunk {chunk_index}"
                    );
                } else {
                    prior_finished_block = Some(Arc::clone(&blocks[0].body));
                }
            }
        }
    }

    assert!(prior_finished_block.is_some(), "expected multiple Markdown blocks during stream");

    // Verify rendered chat scroll stays within its layout bounds and toggles cleanly to raw Markdown and back.
    let scroll_laid = harness.state(desk)?.ui.laid(&DeskNode::ChatCol.path()).expect("chat scroll laid out");
    assert!(
        scroll_laid.rect.height() <= harness.state(desk)?.chat_max_height() + 1.0,
        "chat scroll exceeded max height: {:?}",
        scroll_laid.rect
    );
    assert!(
        scroll_laid.rect.width() <= harness.state(desk)?.card_width() + 1.0,
        "chat scroll exceeded card width: {:?}",
        scroll_laid.rect
    );

    click_node(&mut harness, DeskNode::ChatMdAbove)?;
    assert!(harness.state(desk)?.chat_is_raw());
    click_node(&mut harness, DeskNode::ChatMdAbove)?;
    assert!(harness.state(desk)?.chat_is_rendered());

    Ok(())
}

#[test]
fn long_history_thread_virtualizes_chat_scroll_and_handles_wheel_navigation() -> Result<(), Unheard> {
    // Catches non-virtualized chat lists that build and lay out every historical message in a long thread instead of
    // letting `Scroll` window only visible items.
    let mut harness = program()?;
    let desk = desk_of(&mut harness)?;
    let window = window_of(&mut harness)?;
    let session = DeskSession::first(DeskId(text!("desk"))).id().expect("a desk session's id");

    // Submit 40 turns (80 total messages: 40 user + 40 multi-paragraph Markdown partner turns).
    for turn_index in 0..40_u32 {
        key(&mut harness, KeyEvent::KeyDown { code: text!("KeyQ"), key: text!("q"), repeat: false })?;
        key(&mut harness, KeyEvent::Text { text: text!("Turn {turn_index}: inspect module_{turn_index:02}") })?;
        key(&mut harness, KeyEvent::KeyDown { code: text!("Enter"), key: text!("Enter"), repeat: false })?;
        harness.settle();
        let reply = text!(
            "### Turn {turn_index}

Checked `module_{turn_index:02}` with digest `{turn_index:064x}`.

- Status: **ok**
- Next: continue"
        );
        harness.tell(
            desk,
            &AcpStreamEvent {
                session: session.clone(),
                event: StreamEvent::Update(SessionUpdate::AgentMessageChunk {
                    text: reply,
                    session_id: Str::from_static("stress"),
                }),
            },
        )?;
        harness.settle();
    }
    run(&mut harness, 4);

    let state = harness.state(desk)?;
    assert_eq!(state.thread.len(), 80);

    // Count how many item keys inside `chat_col` were actually laid out by the virtualized Scroll window.
    let scroll_path = DeskNode::ChatCol.path();
    let laid_items = state
        .thread
        .messages()
        .iter()
        .filter(|msg| state.ui.laid(&scroll_path.child(Segment::Item(msg.id.into()))).is_some())
        .count();
    assert!(laid_items > 0, "virtualized scroll must lay out visible chat rows");
    assert!(
        laid_items < state.thread.len(),
        "virtualized scroll should lay out only a visible window, not all {} messages (laid {laid_items})",
        state.thread.len()
    );

    // Scroll up with wheel events over the chat scroll and verify layout settles cleanly.
    let scroll_laid = state.ui.laid(&scroll_path).expect("chat scroll laid out");
    let Some(scroll_entry) = state.ui.hit_entry(&scroll_path) else {
        return Err(Unheard::Program(String::from("no hit entry for chat scroll")));
    };
    let center = (scroll_laid.rect.min + scroll_laid.rect.max) * 0.5;
    for _ in 0..5 {
        harness.tell(
            desk,
            &Pointed {
                window,
                entry: scroll_entry,
                event: PointerEvent::Wheel { x: center.x, y: center.y, delta_x: 0.0, delta_y: 120.0 },
            },
        )?;
        run(&mut harness, 1);
    }

    let after = harness.state(desk)?.ui.laid(&scroll_path).expect("chat scroll still laid out");
    assert!(after.rect.height() <= harness.state(desk)?.chat_max_height() + 1.0);

    Ok(())
}

#[test]
fn heavy_composer_input_stays_vertically_bounded_and_caches_markdown_preview() -> Result<(), Unheard> {
    // Catches composer layout blowup when pasting a large multi-line prompt or toggling the inline Markdown preview.
    let mut harness = program()?;
    let desk = desk_of(&mut harness)?;

    let mut huge_prompt = String::with_capacity(12_000);
    for line in 0..160_u32 {
        let _ = writeln!(huge_prompt, "- Item {line:03}: verify `{line:064x}` wraps cleanly");
    }

    // Feed chunks via Text events (matching real IME/paste input limits <= 256 bytes per event).
    key(&mut harness, KeyEvent::KeyDown { code: text!("KeyA"), key: text!("a"), repeat: false })?;
    for chunk in huge_prompt.as_bytes().chunks(200) {
        let piece = str::from_utf8(chunk).expect("ascii chunk");
        key(&mut harness, KeyEvent::Text { text: Str::copy_str(piece) })?;
    }
    run(&mut harness, 3);

    let state = harness.state(desk)?;
    assert_eq!(state.state().draft().len(), huge_prompt.len());
    let prompt_laid = state.ui.laid(&DeskNode::Prompt.path()).expect("prompt laid out");
    assert!(
        prompt_laid.rect.height() < 260.0,
        "prompt input with most_lines=6 must stay bounded vertically, got {:?}",
        prompt_laid.rect
    );
    let card_laid = state.ui.laid(&DeskNode::Card.path()).expect("card laid out");
    assert!(card_laid.rect.height() < 360.0, "composer card must stay bounded on screen, got {:?}", card_laid.rect);

    // Raw typing stays lazy: draft_doc isn't parsed until MD preview is opened.
    assert!(state.draft_blocks().is_empty(), "draft_doc should stay empty while editing raw");

    // Toggle inline MD preview on: composer card must stay vertically bounded inside its Scroll!
    click_node(&mut harness, DeskNode::MdBtn)?;
    let preview_state = harness.state(desk)?;
    assert!(preview_state.is_markdown_rendered());
    let preview_card = preview_state.ui.laid(&DeskNode::Card.path()).expect("card laid out in MD preview");
    assert!(
        preview_card.rect.height() < 360.0,
        "rendered MD preview must stay bounded vertically, got {:?}",
        preview_card.rect
    );
    let blocks_before = preview_state.draft_blocks();
    run(&mut harness, 2);
    let blocks_after = harness.state(desk)?.draft_blocks();
    assert!(!blocks_before.is_empty());
    assert!(Arc::ptr_eq(&blocks_before[0].body, &blocks_after[0].body));

    // Toggle back to raw editing cleanly (MdBtn remained on-screen and clickable).
    click_node(&mut harness, DeskNode::MdBtn)?;
    assert!(harness.state(desk)?.is_markdown_raw());

    // Submit clears draft and cached draft_doc cleanly.
    key(&mut harness, KeyEvent::KeyDown { code: text!("Enter"), key: text!("Enter"), repeat: false })?;
    run(&mut harness, 2);
    let after = harness.state(desk)?;
    assert!(after.state().draft().is_empty());
    assert!(after.draft_blocks().is_empty());
    let user_msg: &ChatMessage = after.thread.messages().first().expect("submitted user message");
    assert_eq!(user_msg.role, ChatRole::User);
    assert!(user_msg.text.len() > 10_000);

    Ok(())
}
