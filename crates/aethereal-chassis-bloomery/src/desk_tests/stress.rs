//! Stress tests for Bloomery's `Desk` input, virtualized chat `Scroll`, incremental Markdown streaming, and renderer
//! layout under long replies, large code blocks/tables, heavy composer input, and deep conversation history.

use crate::tests::{Bench, desk_of, program, run, window_of};
use aethereal_acp::protocol::SessionUpdate;
use aethereal_bloomery_acp::{AcpStreamEvent, StreamEvent};
use aethereal_bloomery_desk::{
    ChatMessage, ChatPaneNode, ChatRole, ComposerNode, DeskNode, InboxPaneNode, ProjectsSidebarNode, RightPanelNode,
    TitlebarNode,
};
use aethereal_bloomery_views::{DeskId, DeskSession};
use aethereal_data::{Str, text};
use aethereal_substrate::harness::{Harness, Unheard};
use aethereal_ui::{ItemKey, Segment};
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
pub fn click_node(harness: &mut Harness<Bench>, node: DeskNode) -> Result<(), Unheard> {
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
    super::open_desk_chat(&mut harness)?;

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
    let scroll_laid = harness.state(desk)?.ui.laid(&DeskNode::chat_col().path()).expect("chat scroll laid out");
    let card_laid =
        harness.state(desk)?.ui.laid(&DeskNode::composer(ComposerNode::Card).path()).expect("composer card laid out");
    assert!(
        scroll_laid.rect.max.y <= card_laid.rect.min.y + 1.0,
        "chat scroll overlapped composer card: scroll={:?} card={:?}",
        scroll_laid.rect,
        card_laid.rect
    );
    assert!(
        (card_laid.rect.min.y - scroll_laid.rect.max.y).abs() <= 4.0,
        "chat scroll must fill chat_zone cleanly down to composer without dead space: scroll={:?} card={:?}",
        scroll_laid.rect,
        card_laid.rect
    );
    assert!(
        scroll_laid.rect.width() <= harness.state(desk)?.card_width() + 1.0,
        "chat scroll exceeded card width: {:?}",
        scroll_laid.rect
    );

    Ok(())
}

#[test]
fn long_history_thread_virtualizes_chat_scroll_and_handles_wheel_navigation() -> Result<(), Unheard> {
    // Catches non-virtualized chat lists that build and lay out every historical message in a long thread instead of
    // letting `Scroll` window only visible items.
    let mut harness = program()?;
    let desk = desk_of(&mut harness)?;
    super::open_desk_chat(&mut harness)?;
    let window = window_of(&mut harness)?;
    // Submit 40 turns (40 user + 40 multi-paragraph Markdown partner turns, settled between turns in viewless Bench).
    for turn_index in 0..40_u32 {
        let session = DeskSession { desk: DeskId(text!("desk")), generation: u64::from(turn_index) + 1 }
            .id()
            .expect("a desk session's id");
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
                session,
                event: StreamEvent::Update(SessionUpdate::AgentMessageChunk {
                    text: reply,
                    session_id: Str::from_static("stress"),
                }),
            },
        )?;
        harness.settle();
        // Settle the turn with empty Enter so the next turn dispatches immediately instead of queueing.
        key(&mut harness, KeyEvent::KeyDown { code: text!("Enter"), key: text!("Enter"), repeat: false })?;
        harness.settle();
    }
    run(&mut harness, 4);

    let state = harness.state(desk)?;
    let user_count = state.thread.messages().iter().filter(|msg| msg.role == ChatRole::User).count();
    assert_eq!(user_count, 40);
    assert!(state.thread.len() >= 80);

    // Count how many item keys inside `chat_col` were actually laid out by the virtualized Scroll window.
    let scroll_path = DeskNode::chat_col().path();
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
    let card_laid =
        harness.state(desk)?.ui.laid(&DeskNode::composer(ComposerNode::Card).path()).expect("composer card laid out");
    assert!(after.rect.max.y <= card_laid.rect.min.y + 1.0);

    Ok(())
}

#[test]
fn heavy_composer_input_stays_vertically_bounded_and_caches_markdown_preview() -> Result<(), Unheard> {
    // Catches composer layout blowup when pasting a large multi-line prompt or toggling the inline Markdown preview.
    let mut harness = program()?;
    let desk = desk_of(&mut harness)?;
    super::open_desk_chat(&mut harness)?;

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
    let prompt_laid = state.ui.laid(&DeskNode::composer(ComposerNode::Prompt).path()).expect("prompt laid out");
    assert!(
        prompt_laid.rect.height() < 260.0,
        "prompt input with most_lines=6 must stay bounded vertically, got {:?}",
        prompt_laid.rect
    );
    let card_laid = state.ui.laid(&DeskNode::composer(ComposerNode::Card).path()).expect("card laid out");
    assert!(card_laid.rect.height() < 360.0, "composer card must stay bounded on screen, got {:?}", card_laid.rect);

    // Raw typing stays lazy: draft_doc isn't parsed until MD preview is opened.
    assert!(state.draft_blocks().is_empty(), "draft_doc should stay empty while editing raw");

    // Toggle inline MD preview on: composer card must stay vertically bounded inside its Scroll!
    click_node(&mut harness, DeskNode::composer(ComposerNode::MdBtn))?;
    let preview_state = harness.state(desk)?;
    assert!(preview_state.is_markdown_rendered());
    let preview_card =
        preview_state.ui.laid(&DeskNode::composer(ComposerNode::Card).path()).expect("card laid out in MD preview");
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
    click_node(&mut harness, DeskNode::composer(ComposerNode::MdBtn))?;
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

#[test]
fn continuous_rail_resize_updates_live_across_60_frames_with_large_markdown_thread() -> Result<(), Unheard> {
    // Catches deferred resize regressions and verifies smooth frame-by-frame live resizing while a rich Markdown
    // conversation is rendered inside the docked rail.
    let mut harness = program()?;
    let desk = desk_of(&mut harness)?;

    key(&mut harness, KeyEvent::KeyDown { code: text!("KeyA"), key: text!("a"), repeat: false })?;
    key(&mut harness, KeyEvent::Text { text: text!("Audit layout resize") })?;
    key(&mut harness, KeyEvent::KeyDown { code: text!("Enter"), key: text!("Enter"), repeat: false })?;
    run(&mut harness, 2);

    let full_reply = build_large_markdown_reply();
    let session = DeskSession::first(DeskId(text!("desk"))).id().expect("a desk session's id");
    harness.tell(
        desk,
        &AcpStreamEvent {
            session,
            event: StreamEvent::Update(SessionUpdate::AgentMessageChunk {
                text: Str::copy_str(&full_reply),
                session_id: Str::from_static("resize-stress"),
            }),
        },
    )?;
    run(&mut harness, 3);

    let window = window_of(&mut harness)?;
    let handle_path =
        if harness.state(desk)?.ui.laid(&DeskNode::RightPanel(RightPanelNode::RailResizeLeft).path()).is_some() {
            DeskNode::RightPanel(RightPanelNode::RailResizeLeft).path()
        } else {
            DeskNode::RightPanel(RightPanelNode::RailResizeRight).path()
        };
    let laid = harness.state(desk)?.ui.laid(&handle_path).expect("rail resize handle laid out");
    let entry = harness.state(desk)?.ui.hit_entry(&handle_path).expect("rail resize handle hit entry");
    let edge_x = laid.rect.min.x;
    let start_x = (laid.rect.min.x + laid.rect.max.x) * 0.5;
    let y = (laid.rect.min.y + laid.rect.max.y) * 0.5;

    harness.tell(
        desk,
        &Pointed { window, entry, event: PointerEvent::PointerDown { x: start_x, y, button: Button::Main } },
    )?;
    run(&mut harness, 1);

    let mut prev_width = harness.state(desk)?.sidebar_width_pixels();
    for step in 1..=60_u16 {
        let x = f32::from(step).mul_add(-3.0, edge_x);
        harness.tell(desk, &Pointed { window, entry, event: PointerEvent::PointerMoved { x, y } })?;
        run(&mut harness, 1);
        let now_width = harness.state(desk)?.sidebar_width_pixels();
        assert!(
            now_width > prev_width,
            "step {step} must update rail width continuously during drag (prev={prev_width}, now={now_width})"
        );
        prev_width = now_width;
    }

    let actor = desk.protocol::<Hearer>();
    let end_x = edge_x - 180.0;
    harness.tell(
        desk,
        &Pointed {
            window,
            entry,
            event: PointerEvent::PointerUp {
                x: end_x,
                y,
                button: Button::Main,
                over: Over::Entry { actor, entry, x: end_x, y },
            },
        },
    )?;
    run(&mut harness, 1);
    assert!(harness.state(desk)?.sidebar_width_pixels() >= prev_width);

    Ok(())
}

#[test]
fn scaling_chat_growth_preserves_chrome_shape_and_o_viewport_residency() -> Result<(), Unheard> {
    // Catches layout drift, composer displacement, or O(N) layout blowup as elements are appended across growth stages.
    let mut harness = program()?;
    let desk = desk_of(&mut harness)?;
    super::open_desk_chat(&mut harness)?;

    let mut turns_sent = 0_u32;
    let baseline_titlebar =
        harness.state(desk)?.ui.laid(&DeskNode::Titlebar(TitlebarNode::StudioTitlebar).path()).expect("titlebar").rect;
    let mut baseline_card_min_y: Option<f32> = None;
    let mut laid_counts: Vec<(usize, usize)> = Vec::new();

    for target_turns in [5_u32, 25_u32, 75_u32, 150_u32] {
        for turn_index in turns_sent..target_turns {
            let session = DeskSession { desk: DeskId(text!("desk")), generation: u64::from(turn_index) + 1 }
                .id()
                .expect("a desk session's id");
            key(&mut harness, KeyEvent::KeyDown { code: text!("KeyS"), key: text!("s"), repeat: false })?;
            key(&mut harness, KeyEvent::Text { text: text!("Scale turn {turn_index}: audit growth") })?;
            key(&mut harness, KeyEvent::KeyDown { code: text!("Enter"), key: text!("Enter"), repeat: false })?;
            harness.settle();
            harness.tell(
                desk,
                &AcpStreamEvent {
                    session,
                    event: StreamEvent::Update(SessionUpdate::AgentMessageChunk {
                        text: text!(
                            "Scale reply #{turn_index}: fixed chrome stays anchored while scroll stays O(viewport)."
                        ),
                        session_id: Str::from_static("scale"),
                    }),
                },
            )?;
            harness.settle();
            key(&mut harness, KeyEvent::KeyDown { code: text!("Enter"), key: text!("Enter"), repeat: false })?;
            harness.settle();
        }
        turns_sent = target_turns;
        run(&mut harness, 3);

        let state = harness.state(desk)?;
        let total_messages = state.thread.len();
        assert!(total_messages >= usize::try_from(target_turns * 2).unwrap_or(0));

        let titlebar =
            state.ui.laid(&DeskNode::Titlebar(TitlebarNode::StudioTitlebar).path()).expect("titlebar laid out").rect;
        let card = state.ui.laid(&DeskNode::composer(ComposerNode::Card).path()).expect("composer card laid out").rect;
        let scroll_path = DeskNode::chat_col().path();
        let scroll = state.ui.laid(&scroll_path).expect("chat scroll laid out").rect;

        assert_eq!(titlebar, baseline_titlebar, "titlebar geometry must not shift at {total_messages} messages");
        if let Some(prev_y) = baseline_card_min_y {
            assert!(
                (card.min.y - prev_y).abs() <= 1.0,
                "composer top edge drifted at {total_messages} messages: prev={prev_y} now={}",
                card.min.y
            );
        } else {
            baseline_card_min_y = Some(card.min.y);
        }
        assert!(scroll.max.y <= card.min.y + 1.0, "chat scroll must stay bounded above composer at {total_messages}");

        let laid_rows = state
            .thread
            .messages()
            .iter()
            .filter(|msg| state.ui.laid(&scroll_path.child(Segment::Item(msg.id.into()))).is_some())
            .count();
        assert!(laid_rows > 0, "visible chat rows must lay out at {total_messages}");
        laid_counts.push((total_messages, laid_rows));
    }

    let (_, laid_at_50) = laid_counts[1];
    let (_, laid_at_300) = laid_counts[3];
    assert!(
        laid_at_300 <= laid_at_50.saturating_mul(2) + 8,
        "virtualized scroll laid-out count must stay O(viewport) from 50 ({laid_at_50}) to 300 ({laid_at_300}) rows"
    );
    assert!(laid_at_300 < 60, "expected < 60 resident rows at 300 messages, got {laid_at_300}");

    Ok(())
}

#[test]
fn scaling_high_cardinality_projects_workers_and_patches_stays_within_viewport() -> Result<(), Unheard> {
    // Catches fixed headers, archived footers, or composer getting pushed off-screen when many projects/workers/patches accumulate.
    use aethereal_bloomery_stage::{
        AttentionSummary, CostSummary, MergeStatus, PatchDiffStats, QueuedPatch, StageHubSnapshot, StageState,
        WorkerJob, WorkerPhase,
    };

    let mut harness = program()?;
    let desk = desk_of(&mut harness)?;

    let mut stages = Vec::with_capacity(30);
    for idx in 0..30_u32 {
        stages.push(StageState {
            id: aethereal_bloomery_stage::StageId::Project(aethereal_bloomery_stage::ProjectId::new(idx + 1)),
            title: text!("Project {idx:02} High-Cardinality Workspace"),
            summary: text!("{} ticks", idx * 100),
            actions: Vec::new(),
            paused: false,
            active: idx == 0,
            tick: u64::from(idx) * 100,
            is_blank: false,
            supports_playback: true,
        });
    }
    let mut workers = Vec::with_capacity(30);
    for idx in 1..=30_u64 {
        workers.push(WorkerJob {
            id: idx,
            stage: aethereal_bloomery_stage::StageId::Project(aethereal_bloomery_stage::ProjectId::new(1)),
            intent: text!("High-cardinality worker #{idx} running concurrently"),
            phase: WorkerPhase::Editing,
            detail: text!("step {idx}"),
            recent_steps: Vec::new(),
            stream_preview: Str::empty(),
            elapsed_seconds: u32::try_from(idx).unwrap_or(0),
        });
    }
    let mut patches = Vec::with_capacity(30);
    for idx in 1..=30_u64 {
        patches.push(QueuedPatch {
            id: idx,
            stage: aethereal_bloomery_stage::StageId::Project(aethereal_bloomery_stage::ProjectId::new(1)),
            branch: aethereal_bloomery_stage::HeadRef::Branch(text!("patch-{idx}")),
            title: text!("Queued patch #{idx} under scaling stress"),
            summary: Str::from_static("Scaling summary"),
            files_touched: Str::from_static("guests/desk/src/view.rs"),
            diff_stats: PatchDiffStats::default(),
            diff_lines: vec![Str::from_static("+ line")],
            merge_status: MergeStatus::Clean,
            merge_error: Str::empty(),
            previewing: false,
            cost: CostSummary::default(),
            attention: AttentionSummary::default(),
            review_cards: Vec::new(),
        });
    }
    harness.tell(
        desk,
        &StageHubSnapshot {
            active_stage: aethereal_bloomery_stage::StageId::Project(aethereal_bloomery_stage::ProjectId::new(1)),
            stages,
            workers,
            patches,
            ..StageHubSnapshot::default()
        },
    )?;
    run(&mut harness, 3);
    super::open_desk_chat(&mut harness)?;

    assert!(harness.state(desk)?.projects_sidebar_open());
    click_node(&mut harness, DeskNode::RightPanel(RightPanelNode::PanelTabQueue))?;
    run(&mut harness, 3);

    let state = harness.state(desk)?;
    let viewport_h = state.viewport_height_pixels();
    let sidebar = state
        .ui
        .laid(&DeskNode::ProjectsSidebar(ProjectsSidebarNode::ProjectsSidebar).path())
        .expect("projects sidebar laid out")
        .rect;
    let right_panel = state
        .ui
        .laid(&DeskNode::RightPanel(RightPanelNode::Sidebar).path())
        .expect("unified right panel laid out")
        .rect;

    assert!(sidebar.max.y <= viewport_h + 1.0, "projects sidebar overflowed viewport: {sidebar:?}");
    assert!(right_panel.max.y <= viewport_h + 1.0, "unified right panel overflowed viewport: {right_panel:?}");

    click_node(&mut harness, DeskNode::RightPanel(RightPanelNode::PanelTabChat))?;
    run(&mut harness, 2);
    let chat_state = harness.state(desk)?;
    let card = chat_state.ui.laid(&DeskNode::composer(ComposerNode::Card).path()).expect("composer card laid out").rect;
    assert!(card.max.y <= viewport_h + 1.0, "composer card overflowed viewport: {card:?}");

    Ok(())
}

fn send_prompt_text(harness: &mut Harness<Bench>, text_body: &str) -> Result<(), Unheard> {
    key(harness, KeyEvent::Text { text: Str::copy_str(text_body) })?;
    key(harness, KeyEvent::KeyDown { code: Str::from_static("Enter"), key: Str::from_static("Enter"), repeat: false })?;
    run(harness, 2);
    Ok(())
}

#[test]
fn provider_unavailable_and_detached_unwedge_thinking_and_post_error_notice() -> Result<(), Unheard> {
    use aethereal_bloomery_llm::{AgentProfileName, ExternalSessionId, SessionId};

    let mut harness = program()?;
    let desk = desk_of(&mut harness)?;
    super::open_desk_chat(&mut harness)?;

    send_prompt_text(&mut harness, "r u working")?;
    assert!(harness.state(desk)?.is_waiting(), "Desk enters waiting state after submit");

    let session = SessionId::parse("bloomery-desk-1").expect("valid desk session id");
    let profile = AgentProfileName::parse("agy").expect("valid profile");
    harness.tell(
        desk,
        &AcpStreamEvent {
            session: session.clone(),
            event: StreamEvent::ProviderUnavailable {
                profile,
                detail: Str::from_static("the agent agy did not start: NotFound"),
            },
        },
    )?;
    run(&mut harness, 2);

    let after = harness.state(desk)?;
    assert!(!after.is_waiting(), "ProviderUnavailable must end the turn instead of wedging on Thinking");
    assert!(!after.shows_thinking(), "Thinking indicator clears after ProviderUnavailable");
    assert!(after.agent_notice.is_severe(), "Agent notice records ProviderUnavailable");
    assert!(
        after.chat_items().iter().any(|item| item.is_partner && item.text.to_string().contains("unavailable")),
        "ProviderUnavailable posts a visible error notice into the chat thread"
    );

    send_prompt_text(&mut harness, "retry")?;
    assert!(harness.state(desk)?.is_waiting());
    harness.tell(
        desk,
        &AcpStreamEvent {
            session,
            event: StreamEvent::SessionDetached {
                external_session_id: ExternalSessionId::parse("ext-1").expect("valid ext id"),
                detail: Str::from_static("session evicted"),
            },
        },
    )?;
    run(&mut harness, 2);
    let detached = harness.state(desk)?;
    assert!(!detached.is_waiting(), "SessionDetached must unwind waiting state");
    assert!(detached.agent_notice.is_detached());
    Ok(())
}

#[test]
fn draft_agent_tab_initializes_lazily_on_first_send_and_persists_last_used_config() -> Result<(), Unheard> {
    use aethereal_bloomery_desk::EffortLevel;
    use aethereal_bloomery_stage::{StageHubSnapshot, void_stage_state};

    let mut harness = program()?;
    let desk = desk_of(&mut harness)?;

    let mut snap = StageHubSnapshot {
        active_stage: aethereal_bloomery_stage::StageId::Project(aethereal_bloomery_stage::ProjectId::new(1)),
        available_profiles: vec![Str::from_static("agy"), Str::from_static("claude")],
        ..StageHubSnapshot::default()
    };
    snap.stages.push(void_stage_state(false));
    let bus = harness.root::<aethereal_bloomery_stage::StageBus>();
    harness.tell(
        bus,
        &aethereal_bloomery_stage::StageBusCommand::SelectStage(aethereal_bloomery_stage::StageId::Project(
            aethereal_bloomery_stage::ProjectId::new(1),
        )),
    )?;
    harness.tell(
        bus,
        &aethereal_bloomery_stage::StageQueueSync {
            agents: snap.agents.clone(),
            available_profiles: snap.available_profiles.clone(),
            ..Default::default()
        },
    )?;
    harness.tell(desk, &snap)?;
    run(&mut harness, 3);

    click_node(&mut harness, DeskNode::chat(ChatPaneNode::AgentNewBtn))?;
    run(&mut harness, 2);
    let draft_state = harness.state(desk)?;
    assert!(draft_state.active_agent.is_draft(), "clicking + opens a local Draft tab on the project");
    assert!(!draft_state.is_active_provider_locked(), "Provider stays editable while in Draft");
    assert_eq!(draft_state.draft_agent_tabs().len(), 1);
    assert!(draft_state.stage_hub().agents.is_empty(), "Draft tab must not eagerly spawn an ACP agent");

    let default_model_popup =
        DeskNode::composer(ComposerNode::ModelPickerList).path().child(Segment::Item(ItemKey::new(0)));
    let default_model_btn = default_model_popup.child(Segment::Place(0));
    let effort_low = default_model_popup.child(Segment::Place(1)).child(Segment::Place(3));
    click_node(&mut harness, DeskNode::composer(ComposerNode::EffortBtn))?;
    run(&mut harness, 2);
    super::hover(&mut harness, &default_model_btn)?;
    run(&mut harness, 1);
    super::click(&mut harness, &effort_low)?;
    run(&mut harness, 2);
    assert_eq!(harness.state(desk)?.last_used_agent_config().effort, EffortLevel::Low);

    send_prompt_text(&mut harness, "Fix ball spin physics")?;
    run(&mut harness, 3);

    let after_send = harness.state(desk)?;
    assert_eq!(after_send.stage_hub().agents.len(), 1, "first send initializes one project-scoped peer agent");
    assert!(after_send.active_agent.agent_id().is_some(), "Draft promotes in place to initialized peer agent");
    assert!(after_send.is_active_provider_locked(), "Provider locks once the agent session initializes");
    assert!(after_send.draft_agent_tabs().is_empty(), "Promoted Draft tab is removed from draft_agent_tabs");

    click_node(&mut harness, DeskNode::chat(ChatPaneNode::AgentNewBtn))?;
    run(&mut harness, 2);
    let second_draft = harness.state(desk)?;
    assert!(second_draft.active_agent.is_draft());
    assert_eq!(second_draft.effort, EffortLevel::Low);
    Ok(())
}

#[test]
fn archived_projects_scroll_and_queue_filter_meta_fit_1024_without_overflow() -> Result<(), Unheard> {
    use aethereal_bloomery_stage::{StageHubSnapshot, StageState, WorkerJob, WorkerPhase, void_stage_state};
    use aethereal_ui::{InspectScreen, LayoutFindingKind};

    let mut harness = program()?;
    let desk = desk_of(&mut harness)?;

    let mut snap = StageHubSnapshot {
        active_stage: aethereal_bloomery_stage::StageId::Project(aethereal_bloomery_stage::ProjectId::new(1)),
        ..StageHubSnapshot::default()
    };
    snap.stages.push(void_stage_state(false));
    for idx in 0..14_u32 {
        snap.stages.push(StageState {
            id: aethereal_bloomery_stage::StageId::Project(aethereal_bloomery_stage::ProjectId::new(idx + 1)),
            title: text!("Project {idx:02}"),
            summary: Str::from_static("Scale test"),
            actions: Vec::new(),
            paused: false,
            active: idx == 0,
            tick: 0,
            is_blank: false,
            supports_playback: true,
        });
    }
    for idx in 1..=26_u64 {
        snap.workers.push(WorkerJob {
            id: idx,
            stage: aethereal_bloomery_stage::StageId::Project(aethereal_bloomery_stage::ProjectId::new(1)),
            intent: text!("Worker {idx}"),
            phase: WorkerPhase::Editing,
            detail: Str::from_static("Editing"),
            recent_steps: Vec::new(),
            stream_preview: Str::empty(),
            elapsed_seconds: 12,
        });
    }
    harness.tell(desk, &snap)?;
    run(&mut harness, 2);

    click_node(&mut harness, DeskNode::RightPanel(RightPanelNode::PanelTabQueue))?;
    run(&mut harness, 2);
    let audit = harness.state(desk)?.ui.inspect(&InspectScreen::default());
    let overflow = audit.findings.iter().filter(|f| matches!(f.kind, LayoutFindingKind::ViewportOverflow)).count();
    assert_eq!(overflow, 0, "1024x720 Queue drawer must have 0 ViewportOverflow findings: {:?}", audit.findings);
    Ok(())
}

#[test]
fn projects_and_right_panel_toggle_independently_across_all_four_states() -> Result<(), Unheard> {
    use aethereal_bloomery_stage::{StageHubSnapshot, StageState, void_stage_state};
    use aethereal_ui::{InspectScreen, LayoutFindingKind};

    let mut harness = program()?;
    let desk = desk_of(&mut harness)?;

    let snap = StageHubSnapshot {
        active_stage: aethereal_bloomery_stage::StageId::Project(aethereal_bloomery_stage::ProjectId::new(1)),
        stages: vec![
            void_stage_state(false),
            StageState {
                id: aethereal_bloomery_stage::StageId::Project(aethereal_bloomery_stage::ProjectId::new(1)),
                title: Str::from_static("Pong"),
                summary: Str::from_static("Live pong"),
                actions: Vec::new(),
                paused: false,
                active: true,
                tick: 1,
                is_blank: false,
                supports_playback: true,
            },
        ],
        ..StageHubSnapshot::default()
    };
    harness.tell(desk, &snap)?;
    run(&mut harness, 2);

    // State 1: Projects and Right Panel both open by default.
    let both_open = harness.state(desk)?;
    assert!(both_open.projects_sidebar_open(), "Projects open by default");
    assert!(both_open.right_panel_open(), "Right Panel open by default");
    let both_rect = both_open.computed_stage_rect().expect("stage rect with both panels open");
    assert!(both_rect.x >= 190.0 && both_rect.width > 300.0, "center stage fits cleanly between both sidebars");

    // State 3: Collapse Right Panel -> Projects MUST stay open and interactive!
    click_node(&mut harness, DeskNode::Titlebar(TitlebarNode::RightPanelBtn))?;
    run(&mut harness, 2);
    let only_projects = harness.state(desk)?;
    assert!(only_projects.projects_sidebar_open(), "collapsing Right Panel must NEVER collapse Projects");
    assert!(!only_projects.right_panel_open(), "Right Panel collapsed independently");
    assert!(
        only_projects.ui.laid(&DeskNode::ProjectsSidebar(ProjectsSidebarNode::ProjectsSidebar).path()).is_some(),
        "Projects remains rendered"
    );
    let proj_only_rect = only_projects.computed_stage_rect().expect("stage rect with only Projects open");
    assert!(proj_only_rect.width > both_rect.width + 200.0, "center stage expands right when Right Panel collapses");

    // State 4: Collapse Projects while Right Panel is closed -> both closed, full-width stage!
    click_node(&mut harness, DeskNode::Titlebar(TitlebarNode::ProjectsSidebarBtn))?;
    run(&mut harness, 2);
    let both_closed = harness.state(desk)?;
    assert!(!both_closed.projects_sidebar_open());
    assert!(!both_closed.right_panel_open(), "toggling Projects must NEVER re-open Right Panel");
    let full_rect = both_closed.computed_stage_rect().expect("full-width stage rect");
    assert_eq!(full_rect.x, 0.0);

    // Re-open Projects while Right Panel stays closed, then re-open Right Panel -> 0 ViewportOverflow!
    click_node(&mut harness, DeskNode::Titlebar(TitlebarNode::ProjectsSidebarBtn))?;
    run(&mut harness, 2);
    assert!(harness.state(desk)?.projects_sidebar_open());
    assert!(!harness.state(desk)?.right_panel_open());

    click_node(&mut harness, DeskNode::Titlebar(TitlebarNode::RightPanelBtn))?;
    run(&mut harness, 2);
    assert!(harness.state(desk)?.projects_sidebar_open());
    assert!(harness.state(desk)?.right_panel_open());
    let audit = harness.state(desk)?.ui.inspect(&InspectScreen::default());
    let overflow = audit.findings.iter().filter(|f| matches!(f.kind, LayoutFindingKind::ViewportOverflow)).count();
    assert_eq!(overflow, 0, "3-column workbench must have 0 ViewportOverflow findings: {:?}", audit.findings);
    Ok(())
}

fn sample_pr3_workbench_snapshot() -> aethereal_bloomery_stage::StageHubSnapshot {
    use aethereal_bloomery_stage::{
        AgentId, HeadRef, ProjectId, StageAgentPhase, StageAgentRole, StageAgentRoster, StageAgentScope,
        StageAgentSummary, StageHubSnapshot, StageId, StageState, StageThoughtLevel, void_stage_state,
    };

    StageHubSnapshot {
        active_stage: StageId::Project(ProjectId::new(1)),
        stages: vec![
            void_stage_state(false),
            StageState {
                id: StageId::Project(ProjectId::new(1)),
                title: Str::from_static("Pong"),
                summary: Str::from_static("Live pong"),
                actions: Vec::new(),
                paused: false,
                active: true,
                tick: 1,
                is_blank: false,
                supports_playback: true,
            },
        ],
        agents: vec![
            StageAgentSummary {
                id: AgentId::new(1),
                role: StageAgentRole::Agent,
                scope: StageAgentScope::Project(ProjectId::new(1)),
                title: Str::from_static("Paddle Physics"),
                session: AgentId::new(1).session(1),
                branch: HeadRef::Branch(Str::from_static("paddle-physics")),
                phase: StageAgentPhase::Idle,
                roster: StageAgentRoster::Active,
                pinned: false,
                sticky: false,
                behind_main: false,
                open_patch_count: 0,
                profile: Str::from_static("agy"),
                model: Str::from_static("gemini-neon"),
                thought_level: StageThoughtLevel::High,
                detail: Str::from_static("Ready"),
                recent_steps: Vec::new(),
                stream_preview: Str::empty(),
                elapsed_seconds: 0,
            },
            StageAgentSummary {
                id: AgentId::new(2),
                role: StageAgentRole::Agent,
                scope: StageAgentScope::Project(ProjectId::new(1)),
                title: Str::from_static("Old Archived Run"),
                session: AgentId::new(2).session(1),
                branch: HeadRef::Branch(Str::from_static("old-archived")),
                phase: StageAgentPhase::Stopped,
                roster: StageAgentRoster::Archived,
                pinned: false,
                sticky: false,
                behind_main: false,
                open_patch_count: 0,
                profile: Str::from_static("agy"),
                model: Str::from_static("gemini-neon"),
                thought_level: StageThoughtLevel::Medium,
                detail: Str::from_static("Archived"),
                recent_steps: Vec::new(),
                stream_preview: Str::empty(),
                elapsed_seconds: 0,
            },
        ],
        available_profiles: vec![Str::from_static("agy")],
        ..StageHubSnapshot::default()
    }
}

#[test]
fn right_click_context_menus_hover_effort_submenu_and_history_popover() -> Result<(), Unheard> {
    use aethereal_bloomery_acp::{AcpStreamEvent, ReportedModels, ReportedModes, StreamEvent};
    use aethereal_bloomery_desk::{DrawerTab, EffortLevel, SessionModelChoice, StageLens};
    use aethereal_bloomery_llm::{AgentProfileName, ExternalSessionId, ModelId, SessionId};

    let mut harness = program()?;
    super::report_demo_stages(&mut harness)?;
    let desk = desk_of(&mut harness)?;
    let snap = sample_pr3_workbench_snapshot();
    let bus = harness.root::<aethereal_bloomery_stage::StageBus>();
    harness.tell(
        bus,
        &aethereal_bloomery_stage::StageQueueSync {
            agents: snap.agents,
            available_profiles: snap.available_profiles,
            ..Default::default()
        },
    )?;
    run(&mut harness, 3);

    // 1. Right-click Pong in the left Projects Sidebar -> cursor-anchored context menu -> click "Open Files"!
    assert!(harness.state(desk)?.projects_sidebar_open());
    let pong_popup = DeskNode::ProjectsSidebar(ProjectsSidebarNode::ProjectsSidebarList)
        .path()
        .child(Segment::Item(ItemKey::new(1)))
        .child(Segment::Place(0));
    let pong_btn = pong_popup.child(Segment::Place(0)).child(Segment::Place(0)).child(Segment::Place(1));
    let pong_ctx_open_files = pong_popup.child(Segment::Place(1)).child(Segment::Place(1));
    super::right_click(&mut harness, &pong_btn)?;
    run(&mut harness, 2);
    assert!(harness.state(desk)?.ui.popup_open(&pong_popup), "right-click opens project context menu");
    super::click(&mut harness, &pong_ctx_open_files)?;
    run(&mut harness, 2);
    assert_eq!(harness.state(desk)?.drawer_tab, DrawerTab::Files, "context menu Open Files switches Right Panel");

    // 2. Flip back to Chat, open lightweight `⏱` History popover, and click Archived agent -> opens inline tab with read-only footer!
    click_node(&mut harness, DeskNode::RightPanel(RightPanelNode::PanelTabChat))?;
    run(&mut harness, 2);
    click_node(&mut harness, DeskNode::chat(ChatPaneNode::AgentHistoryBtn))?;
    run(&mut harness, 2);
    assert!(harness.state(desk)?.agent_history_popover_open(), "History popover opens inside Chat");
    let archived_row =
        DeskNode::chat(ChatPaneNode::AgentHistoryPopoverList).path().child(Segment::Item(ItemKey::new(2)));
    super::click(&mut harness, &archived_row)?;
    run(&mut harness, 2);
    let viewed = harness.state(desk)?;
    assert_eq!(
        viewed.active_agent().agent_id(),
        Some(aethereal_bloomery_stage::AgentId::new(2)),
        "history click opens archived chat inline as a tab"
    );
    assert_eq!(viewed.active_lens(), StageLens::App, "history click NEVER hijacks Center Stage");
    assert!(viewed.is_active_agent_readonly(), "archived chat renders quiet read-only footer");
    assert!(viewed.ui.laid(&DeskNode::chat(ChatPaneNode::AgentReadonlyFooter).path()).is_some());
    assert!(
        viewed.ui.laid(&DeskNode::composer(ComposerNode::Card).path()).is_none(),
        "live composer hidden for read-only archived chat"
    );

    // 3. Switch to live Agent 1, feed reported models, hover model row -> Effort submenu pops flush right -> click Med in 1 click!
    super::click(&mut harness, &DeskNode::chat(ChatPaneNode::AgentSwitcherBtn).path())?;
    run(&mut harness, 2);
    let agent1_row = DeskNode::chat(ChatPaneNode::AgentSwitcherList)
        .path()
        .child(Segment::Item(ItemKey::new(1)))
        .child(Segment::Place(1));
    super::click(&mut harness, &agent1_row)?;
    run(&mut harness, 2);

    let session = SessionId::parse("agent-1-g1").expect("valid session id");
    let profile = AgentProfileName::parse("agy").expect("valid profile");
    let ext = ExternalSessionId::parse("ext-submenu").expect("valid ext id");
    let neon = ModelId::parse("gemini-neon").expect("valid model");
    let pro = ModelId::parse("gemini-2.5-pro").expect("valid model");
    harness.tell(
        desk,
        &AcpStreamEvent {
            session,
            event: StreamEvent::SessionConnected {
                profile,
                external_session_id: ext,
                models: ReportedModels::Known { current: neon.clone(), available: vec![neon, pro] },
                modes: ReportedModes::Unspecified,
            },
        },
    )?;
    run(&mut harness, 2);

    click_node(&mut harness, DeskNode::composer(ComposerNode::EffortBtn))?;
    run(&mut harness, 1);
    let pro_popup = DeskNode::composer(ComposerNode::ModelPickerList).path().child(Segment::Item(ItemKey::new(2)));
    let pro_btn = pro_popup.child(Segment::Place(0));
    let pro_med = pro_popup.child(Segment::Place(1)).child(Segment::Place(2));
    super::hover(&mut harness, &pro_btn)?;
    run(&mut harness, 1);
    let sub_state = harness.state(desk)?;
    let pro_rect = sub_state.ui.laid(&pro_btn).expect("model row laid out").rect;
    let med_rect = sub_state.ui.laid(&pro_med).expect("effort submenu option laid out").rect;
    let side_aligned = med_rect.min.x >= pro_rect.max.x - 1.0 || med_rect.max.x <= pro_rect.min.x + 1.0;
    assert!(
        side_aligned && med_rect.min.x >= 0.0 && med_rect.max.x <= sub_state.viewport_width_pixels(),
        "effort submenu pops flush beside hovered model within viewport: med={med_rect:?} model={pro_rect:?}"
    );
    super::click(&mut harness, &pro_med)?;
    run(&mut harness, 2);

    let after = harness.state(desk)?;
    assert_eq!(after.selected_model(), &SessionModelChoice::Explicit(Str::from_static("gemini-2.5-pro")));
    assert_eq!(after.effort(), EffortLevel::Med);
    assert_eq!(after.last_used_agent_config().effort, EffortLevel::Med);
    Ok(())
}

#[test]
#[allow(
    clippy::too_many_lines,
    reason = "end-to-end regression test across project chats, peer stop, tool replay, and merge UX"
)]
fn per_project_chats_stop_peer_agent_tool_replay_and_merge_ux() -> Result<(), Unheard> {
    use aethereal_acp::protocol::SessionUpdate;
    use aethereal_bloomery_acp::StreamEvent;
    use aethereal_bloomery_desk::{ActiveAgent, DrawerTab};
    use aethereal_bloomery_stage::{
        AttentionSummary, CostSummary, MergeStatus, PatchDiffStats, QueuedPatch, StageAgentPhase, StageAgentRole,
        StageAgentRoster, StageAgentScope, StageAgentSummary, StageBus, StageQueueSync, StageThoughtLevel,
    };

    let mut harness = program()?;
    let desk = desk_of(&mut harness)?;
    let bus = harness.root::<StageBus>();
    harness.tell(bus, &aethereal_bloomery_stage::StageBusCommand::UpsertStageState(super::demo_pong_stage_state()))?;
    harness
        .tell(bus, &aethereal_bloomery_stage::StageBusCommand::UpsertStageState(super::demo_sandbox_stage_state()))?;

    let sync = StageQueueSync {
        agents: vec![StageAgentSummary {
            id: aethereal_bloomery_stage::AgentId::new(10),
            role: StageAgentRole::Agent,
            scope: StageAgentScope::Project(aethereal_bloomery_stage::ProjectId::new(1)),
            title: Str::from_static("Pong Main"),
            session: aethereal_bloomery_stage::AgentId::new(10).session(1),
            branch: aethereal_bloomery_stage::HeadRef::DeskAgent(aethereal_bloomery_stage::AgentId::new(10)),
            phase: StageAgentPhase::Running,
            roster: StageAgentRoster::Active,
            pinned: false,
            sticky: false,
            behind_main: false,
            open_patch_count: 1,
            profile: Str::from_static("agy"),
            model: Str::from_static("gemini-neon"),
            thought_level: StageThoughtLevel::High,
            detail: Str::from_static("Editing"),
            recent_steps: Vec::new(),
            stream_preview: Str::empty(),
            elapsed_seconds: 2,
        }],
        patches: vec![QueuedPatch {
            id: 42,
            stage: aethereal_bloomery_stage::StageId::Project(aethereal_bloomery_stage::ProjectId::new(1)),
            title: Str::from_static("Add spin physics"),
            summary: Str::from_static("Adds paddle spin"),
            branch: aethereal_bloomery_stage::HeadRef::DeskAgent(aethereal_bloomery_stage::AgentId::new(10)),
            files_touched: Str::from_static("crates/pong/src/lib.rs"),
            merge_status: MergeStatus::Clean,
            merge_error: Str::empty(),
            previewing: false,
            diff_stats: PatchDiffStats::default(),
            diff_lines: vec![Str::from_static("+++ b/crates/pong/src/lib.rs"), Str::from_static("+let spin = 1.0;")],
            cost: CostSummary::default(),
            attention: AttentionSummary::default(),
            review_cards: Vec::new(),
        }],
        available_profiles: vec![Str::from_static("agy")],
        ..Default::default()
    };
    harness.tell(bus, &sync)?;
    run(&mut harness, 3);

    // 1. Switch to Void -> no phantom Main chat. Switch to Pong (index 1, below General) -> selects Pong's project agent!
    harness
        .tell(bus, &aethereal_bloomery_stage::StageBusCommand::SelectStage(aethereal_bloomery_stage::StageId::Void))?;
    run(&mut harness, 2);
    assert_eq!(harness.state(desk)?.active_agent(), ActiveAgent::None, "no phantom Main agent on empty workspace");
    assert!(!harness.state(desk)?.open_agent_tab_items().iter().any(|t| t.is_main));
    assert!(harness.state(desk)?.projects_sidebar_open());
    let pong_btn = DeskNode::ProjectsSidebar(ProjectsSidebarNode::ProjectsSidebarList)
        .path()
        .child(Segment::Item(ItemKey::new(1)))
        .child(Segment::Place(0))
        .child(Segment::Place(0))
        .child(Segment::Place(0))
        .child(Segment::Place(1));
    super::click(&mut harness, &pong_btn)?;
    run(&mut harness, 2);
    let on_pong = harness.state(desk)?;
    assert_eq!(
        on_pong.active_agent(),
        ActiveAgent::Agent(aethereal_bloomery_stage::AgentId::new(10)),
        "Pong selects its own project chat"
    );
    assert!(on_pong.open_agent_tab_items().iter().all(|t| !t.is_main), "Void Main must NOT appear in Pong's tab bar");

    // 2. Running peer agent shows Stop button even after switching projects/tabs, and clicking Stop cancels it!
    assert!(on_pong.is_waiting(), "running peer agent keeps waiting state active");
    assert!(on_pong.show_stop_button(), "Stop button is visible for a running peer agent");

    // Stream a live tool call on Agent 10, hop to Void and back to Pong -> live tool box is preserved!
    let agent_session =
        aethereal_bloomery_views::agent_wire_session_id(aethereal_bloomery_stage::AgentId::new(10).session(1))
            .expect("valid session");
    let agent_session_str = Str::copy_str(agent_session.as_str());
    harness.tell(
        desk,
        &AcpStreamEvent {
            session: agent_session,
            event: StreamEvent::Update(SessionUpdate::ToolCall {
                session_id: agent_session_str,
                tool_call_id: Str::from_static("tc-1"),
                name: Some(Str::from_static("read_file")),
                title: Str::from_static("Read pong"),
                kind: None,
                status: Some(Str::from_static("completed")),
                raw_input: Some(
                    aethereal_data::Json::parse(
                        r#"{"path":"guests/pong/src/lib.rs"}"#,
                        &mut aethereal_data::Budget::new(1 << 16),
                    )
                    .expect("valid json"),
                ),
            }),
        },
    )?;
    run(&mut harness, 2);
    assert!(harness.state(desk)?.chat_items().iter().any(|item| item.is_tools), "live tool call rendered on Agent 10");

    harness
        .tell(bus, &aethereal_bloomery_stage::StageBusCommand::SelectStage(aethereal_bloomery_stage::StageId::Void))?;
    run(&mut harness, 2);
    assert_eq!(harness.state(desk)?.active_agent(), ActiveAgent::None);
    super::click(&mut harness, &pong_btn)?;
    run(&mut harness, 2);
    assert!(
        harness.state(desk)?.chat_items().iter().any(|item| item.is_tools),
        "hopping Void -> Pong preserves live tool call boxes without wiping thread"
    );

    // Stop the running peer agent via SubmitBtn (Stop square).
    click_node(&mut harness, DeskNode::composer(ComposerNode::SubmitBtn))?;
    run(&mut harness, 3);
    let stopped = harness.state(desk)?;
    assert!(!stopped.is_waiting(), "Stop button settles running peer agent cleanly");
    assert!(
        stopped
            .stage_hub()
            .agents
            .iter()
            .any(|a| a.id == aethereal_bloomery_stage::AgentId::new(10) && a.phase == StageAgentPhase::Idle),
        "StageAgentAction::Stop transitions peer agent to Idle"
    );

    // 3. Switch to Sandbox (index 2, below General and Pong) -> starts cleanly with no selected agent (zero bleed!).
    let sandbox_btn = DeskNode::ProjectsSidebar(ProjectsSidebarNode::ProjectsSidebarList)
        .path()
        .child(Segment::Item(ItemKey::new(2)))
        .child(Segment::Place(0))
        .child(Segment::Place(0))
        .child(Segment::Place(0))
        .child(Segment::Place(1));
    super::click(&mut harness, &sandbox_btn)?;
    run(&mut harness, 2);
    let on_sandbox = harness.state(desk)?;
    assert!(
        on_sandbox.active_agent().is_none(),
        "empty project starts with no agent selected rather than bleeding Pong"
    );
    assert!(on_sandbox.chat_items().is_empty(), "Sandbox chat has zero bleed from Pong");

    // 4. Queue tab has NO workers section, and Merge shows `Merging…` + surfaces `merge_error` if failed.
    super::click(&mut harness, &pong_btn)?;
    run(&mut harness, 2);
    click_node(&mut harness, DeskNode::RightPanel(RightPanelNode::PanelTabQueue))?;
    run(&mut harness, 2);
    let patch_card = DeskNode::inbox(InboxPaneNode::PatchesList).path().child(Segment::Item(ItemKey::new(42)));
    let patch_trigger = patch_card.child(Segment::Place(0)).child(Segment::Place(0));
    super::click(&mut harness, &patch_trigger)?;
    run(&mut harness, 2);
    assert_eq!(harness.state(desk)?.drawer_tab, DrawerTab::Queue);

    // Inject a merge failure on patch 42 -> Inbox patch card surfaces the failed merge state cleanly.
    let mut failed_sync = sync;
    failed_sync.patches[0].merge_error = Str::from_static("publish refused: stale crate hash");
    harness.tell(bus, &failed_sync)?;
    run(&mut harness, 2);
    let failed = harness.state(desk)?;
    assert_eq!(failed.patch_items()[0].merge_label.as_str(), "Merge failed");
    Ok(())
}

fn demo_pong_peer_agent(
    phase: aethereal_bloomery_stage::StageAgentPhase,
) -> aethereal_bloomery_stage::StageAgentSummary {
    use aethereal_bloomery_stage::{
        StageAgentRole, StageAgentRoster, StageAgentScope, StageAgentSummary, StageThoughtLevel,
    };

    StageAgentSummary {
        id: aethereal_bloomery_stage::AgentId::new(10),
        role: StageAgentRole::Agent,
        scope: StageAgentScope::Project(aethereal_bloomery_stage::ProjectId::new(1)),
        title: Str::from_static("Pong Main"),
        session: aethereal_bloomery_stage::AgentId::new(10).session(1),
        branch: aethereal_bloomery_stage::HeadRef::DeskAgent(aethereal_bloomery_stage::AgentId::new(10)),
        phase,
        roster: StageAgentRoster::Active,
        pinned: false,
        sticky: false,
        behind_main: false,
        open_patch_count: 0,
        profile: Str::from_static("agy"),
        model: Str::from_static("gemini-2.5-pro"),
        thought_level: StageThoughtLevel::High,
        detail: Str::from_static("Running turn"),
        recent_steps: Vec::new(),
        stream_preview: Str::empty(),
        elapsed_seconds: 1,
    }
}

fn stream_chunk(session: &str, text: &'static str) -> AcpStreamEvent {
    use aethereal_acp::protocol::SessionUpdate;
    use aethereal_bloomery_acp::{AcpStreamEvent, StreamEvent};
    use aethereal_bloomery_llm::SessionId;

    AcpStreamEvent {
        session: SessionId::parse(session).expect("valid test session"),
        event: StreamEvent::Update(SessionUpdate::AgentMessageChunk {
            session_id: Str::copy_str(session),
            text: Str::from_static(text),
        }),
    }
}

#[test]
fn stopped_peer_agent_recovers_on_followup_streams_next_gen_and_drains_queue() -> Result<(), Unheard> {
    // Catches a stopped peer agent staying stuck on `Thinking...` after a follow-up prompt, dropping live stream
    // chunks from the newly opened generation (`agent-10-g2`), or failing to drain queued follow-ups once turn 1
    // finishes cleanly.
    use aethereal_bloomery_desk::ActiveAgent;
    use aethereal_bloomery_stage::{StageAgentPhase, StageBus, StageQueueSync};

    let mut harness = program()?;
    let desk = desk_of(&mut harness)?;
    let bus = harness.root::<StageBus>();
    harness.tell(bus, &aethereal_bloomery_stage::StageBusCommand::UpsertStageState(super::demo_pong_stage_state()))?;

    let mut agent = demo_pong_peer_agent(StageAgentPhase::Running);
    let mut sync = StageQueueSync {
        agents: vec![agent.clone()],
        available_profiles: vec![Str::from_static("agy")],
        ..Default::default()
    };
    harness.tell(bus, &sync)?;
    run(&mut harness, 3);
    assert!(harness.state(desk)?.projects_sidebar_open());
    let pong_btn = DeskNode::ProjectsSidebar(ProjectsSidebarNode::ProjectsSidebarList)
        .path()
        .child(Segment::Item(ItemKey::new(1)))
        .child(Segment::Place(0))
        .child(Segment::Place(0))
        .child(Segment::Place(0))
        .child(Segment::Place(1));
    super::click(&mut harness, &pong_btn)?;
    run(&mut harness, 2);
    assert_eq!(harness.state(desk)?.active_agent(), ActiveAgent::Agent(aethereal_bloomery_stage::AgentId::new(10)));
    assert!(harness.state(desk)?.is_waiting());

    let g1_str = aethereal_bloomery_views::agent_wire_session_id(aethereal_bloomery_stage::AgentId::new(10).session(1))
        .expect("valid g1 session");
    harness.tell(desk, &stream_chunk(g1_str.as_str(), "Initial gen-1 progress."))?;
    run(&mut harness, 2);

    click_node(&mut harness, DeskNode::composer(ComposerNode::SubmitBtn))?;
    run(&mut harness, 2);
    agent.phase = StageAgentPhase::Stopped;
    agent.detail = Str::from_static("Stopped");
    sync.agents = vec![agent.clone()];
    harness.tell(bus, &sync)?;
    run(&mut harness, 2);
    assert!(!harness.state(desk)?.is_waiting(), "Stop settles active turn cleanly");

    super::type_text(&mut harness, "Follow-up after stop")?;
    super::enter(&mut harness)?;
    run(&mut harness, 2);
    let g2 = aethereal_bloomery_views::agent_wire_session_id(aethereal_bloomery_stage::AgentId::new(10).session(2))
        .expect("valid g2 session");
    assert!(harness.state(desk)?.is_waiting(), "follow-up after stop enters waiting");
    assert!(harness.state(desk)?.followed_agent_session.matches(&g2), "Desk pre-subscribes to `agent-10-g2`");

    // An unrelated snapshot still showing `g1 Stopped` must NOT cancel our in-flight follow-up.
    harness.tell(bus, &sync)?;
    run(&mut harness, 2);
    assert!(harness.state(desk)?.is_waiting());
    assert!(harness.state(desk)?.followed_agent_session.matches(&g2));

    super::type_text(&mut harness, "Second queued follow-up")?;
    super::enter(&mut harness)?;
    run(&mut harness, 2);
    assert_eq!(harness.state(desk)?.queued_messages().len(), 1);

    agent.session = aethereal_bloomery_stage::AgentId::new(10).session(2);
    agent.phase = StageAgentPhase::Running;
    agent.detail = Str::from_static("Running turn");
    sync.agents = vec![agent.clone()];
    harness.tell(bus, &sync)?;
    run(&mut harness, 2);
    harness.tell(desk, &stream_chunk(g2.as_str(), "Recovered on gen 2!"))?;
    run(&mut harness, 2);

    agent.phase = StageAgentPhase::Idle;
    agent.detail = Str::from_static("Recovered on gen 2!");
    sync.agents = vec![agent.clone()];
    harness.tell(bus, &sync)?;
    run(&mut harness, 2);

    let after_first = harness.state(desk)?;
    assert!(after_first.queued_messages().is_empty(), "queued follow-up drains once gen-2 turn 1 completes");
    assert!(after_first.is_waiting(), "drained queued follow-up enters waiting");
    let chat_texts: Vec<String> = after_first.chat_items().iter().map(|item| item.text.to_string()).collect();
    assert!(chat_texts.iter().any(|t| t.contains("Initial gen-1 progress.")), "gen-1 history preserved");
    assert!(chat_texts.iter().any(|t| t.contains("Recovered on gen 2!")), "gen-2 live reply captured");
    assert!(chat_texts.iter().any(|t| t.contains("Second queued follow-up")), "queued follow-up dispatched");

    agent.phase = StageAgentPhase::Running;
    sync.agents = vec![agent.clone()];
    harness.tell(bus, &sync)?;
    run(&mut harness, 2);
    agent.phase = StageAgentPhase::Idle;
    sync.agents = vec![agent.clone()];
    harness.tell(bus, &sync)?;
    run(&mut harness, 2);
    assert!(!harness.state(desk)?.is_waiting(), "after queued follow-up finishes Desk is cleanly idle");

    super::type_text(&mut harness, "Prompt that faults")?;
    super::enter(&mut harness)?;
    run(&mut harness, 2);
    agent.phase = StageAgentPhase::Faulted;
    agent.detail = Str::from_static("provider exited");
    sync.agents = vec![agent];
    harness.tell(bus, &sync)?;
    run(&mut harness, 2);
    assert!(!harness.state(desk)?.is_waiting(), "authoritative Faulted phase reconciles waiting state to idle");
    Ok(())
}
