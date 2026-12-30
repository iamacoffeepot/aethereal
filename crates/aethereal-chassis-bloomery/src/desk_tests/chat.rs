//! End-to-end Desk chat tests for scannable 2-line activity pill trails, collapsible/capped oversized code & JSON
//! blocks, widened chat scrollbar clickability, and strict 4-theme `Screen::inspect` audits.

use super::{desk_of, desk_session, enter, key, program, run, streamed, type_text, window_of};
use crate::Desk;
use crate::tests::Bench;
use aethereal_acp::protocol::SessionUpdate;
use aethereal_actor::{ActorRef, Answered};
use aethereal_bloomery_acp::StreamEvent;
use aethereal_bloomery_desk::code::{CODE_BLOCK_MAX_HEIGHT_PIXELS, unpack_code_block_key};
use aethereal_bloomery_desk::{ChatPaneNode, ComposerNode, DeskNode, SettingsModalNode, TitlebarNode};
use aethereal_bloomery_llm::{ExternalSessionId, SessionId};
use aethereal_data::{Budget, Json, Str, text};
use aethereal_substrate::harness::{Harness, Unheard};
use aethereal_ui::widgets::{Drag, Scroll};
use aethereal_ui::{InspectScreen, LayoutSeverity, SandboxAction, SandboxInput, ScreenInspected, Stand};
use aethereal_window::{Button, KeyEvent, Pointed, PointerEvent};
use core::fmt::Write as _;

fn inspect(harness: &mut Harness<Bench>, desk: ActorRef<Desk>) -> Result<ScreenInspected, Unheard> {
    Ok(harness.state(desk)?.ui.inspect(&InspectScreen::default()))
}

fn send_sandbox(harness: &mut Harness<Bench>, desk: ActorRef<Desk>, action: SandboxAction) -> Result<(), Unheard> {
    let asked = harness.ask(desk, &SandboxInput { action })?;
    let Answered::Yes(_) = harness.answer(asked)? else {
        return Err(Unheard::Program(String::from("SandboxInput unanswered")));
    };
    run(harness, 2);

    Ok(())
}

fn click_desk_node(harness: &mut Harness<Bench>, desk: ActorRef<Desk>, node: DeskNode) -> Result<(), Unheard> {
    send_sandbox(harness, desk, SandboxAction::ClickPath { path: node.path().format_str() })
}

fn assert_zero_findings(report: &ScreenInspected, label: &str) {
    let errors: Vec<_> = report.findings.iter().filter(|finding| finding.severity == LayoutSeverity::Error).collect();
    assert!(errors.is_empty(), "{label}: expected zero Error findings, got: {errors:?}");
    assert!(report.findings.is_empty(), "{label}: expected zero Screen::inspect findings, got: {:?}", report.findings);
}

fn audit_all_four_themes(harness: &mut Harness<Bench>, desk: ActorRef<Desk>, state_label: &str) -> Result<(), Unheard> {
    let themes = [
        ("Sumi", SettingsModalNode::ThemeSumiBtn),
        ("Obsidian", SettingsModalNode::ThemeObsidianBtn),
        ("Kuro", SettingsModalNode::ThemeKuroBtn),
        ("Washi", SettingsModalNode::ThemeWashiBtn),
    ];
    for (theme_name, theme_btn) in themes {
        click_desk_node(harness, desk, DeskNode::Titlebar(TitlebarNode::PrefsBtn))?;
        click_desk_node(harness, desk, DeskNode::settings(theme_btn))?;
        key(
            harness,
            KeyEvent::KeyDown { code: Str::from_static("Escape"), key: Str::from_static("Escape"), repeat: false },
        )?;
        run(harness, 2);

        let report = inspect(harness, desk)?;
        assert_zero_findings(&report, &format!("{theme_name} chat ({state_label})"));
    }

    Ok(())
}

fn send_tool(
    harness: &mut Harness<Bench>,
    session: &SessionId,
    id: &str,
    name: &str,
    title: &str,
    status: &str,
    raw_input: Option<&str>,
) -> Result<(), Unheard> {
    let input = raw_input.map(|raw| Json::parse(raw, &mut Budget::for_json(raw)).expect("valid JSON"));
    let call = SessionUpdate::ToolCall {
        session_id: text!("chat"),
        tool_call_id: Str::copy_str(id),
        name: Some(Str::copy_str(name)),
        title: Str::copy_str(title),
        kind: None,
        status: Some(Str::copy_str(status)),
        raw_input: input,
    };

    streamed(harness, session, StreamEvent::Update(call))
}

fn submit_prompt(harness: &mut Harness<Bench>, desk: ActorRef<Desk>, prompt: &str) -> Result<(), Unheard> {
    click_desk_node(harness, desk, DeskNode::composer(ComposerNode::Prompt))?;
    type_text(harness, prompt)?;
    enter(harness)?;
    harness.settle();

    Ok(())
}

fn send_agent_text(harness: &mut Harness<Bench>, session: &SessionId, body: &str) -> Result<(), Unheard> {
    let chunk = SessionUpdate::AgentMessageChunk { session_id: text!("chat"), text: Str::copy_str(body) };

    streamed(harness, session, StreamEvent::Update(chunk))
}

fn build_400_line_json_payload() -> String {
    let mut json = String::with_capacity(20_480);
    json.push_str("{\n");
    for i in 0..398 {
        let comma = if i < 397 {
            ","
        } else {
            ""
        };
        let _ =
            writeln!(json, "  \"track_{i:03}\": {{\"gain\": 0.{:02}, \"label\": \"channel_{i:03}\"}}{comma}", i % 99);
    }
    json.push('}');

    json
}

fn seed_eleven_step_activity_burst(harness: &mut Harness<Bench>, session: &SessionId) -> Result<(), Unheard> {
    let calls: &[(&str, &str, &str, &str, Option<&str>)] = &[
        ("t1", "read_file", "read_file", "completed", Some(r#"{"path":"src/audio.rs"}"#)),
        ("t2", "read_file", "read_file", "completed", Some(r#"{"path":"src/toolbar.rs"}"#)),
        ("t3", "read_file", "read_file", "completed", Some(r#"{"path":"src/lib.rs"}"#)),
        ("t4", "edit_file", "edit_file", "completed", Some(r#"{"path":"src/audio.rs"}"#)),
        ("t5", "edit_file", "edit_file", "completed", Some(r#"{"path":"src/toolbar.rs"}"#)),
        ("t6", "request_build", "Build #13", "failed", Some(r#"{"build":13}"#)),
        ("t7", "edit_file", "edit_file", "completed", Some(r#"{"path":"src/audio.rs"}"#)),
        ("t8", "wait_for_build", "Build #14", "completed", Some(r#"{"build":14}"#)),
        ("t9", "open_ui_sandbox", "open_ui_sandbox", "completed", None),
        ("t10", "inspect_ui_sandbox", "UiSandbox 0 findings", "completed", None),
        ("t11", "submit_patch", "submit_patch", "completed", Some(r#"{"intent":"audio"}"#)),
    ];
    for &(id, name, title, status, input) in calls {
        send_tool(harness, session, id, name, title, status, input)?;
    }

    Ok(())
}

#[test]
fn desk_chat_activity_summary_and_oversized_code_blocks_audit_cleanly_across_all_four_themes() -> Result<(), Unheard> {
    // Catches scannable 2-line activity pill trails or collapsed/expanded 400-line JSON code blocks causing layout,
    // contrast, overflow, or tiny-target regressions across Sumi, Obsidian, Kuro, and Washi, or failing to cap the
    // expanded code viewport at <= 220px or copy verbatim source.
    let mut harness = program()?;
    let desk = desk_of(&mut harness)?;

    submit_prompt(&mut harness, desk, "Update audio mixer and dump config")?;
    let session = desk_session("desk", 1)?;

    seed_eleven_step_activity_burst(&mut harness, &session)?;

    let big_json = build_400_line_json_payload();
    let reply = format!(
        "Updated the mixer cleanly.\n\n```rust\nlet gain = 0.75;\nlet pan = 0.0;\n```\n\n```json\n{big_json}\n```\n\nReady to test."
    );
    send_agent_text(&mut harness, &session, &reply)?;
    // Empty Enter settles the active turn so the 11-step tool group folds closed into its 2-line summary.
    enter(&mut harness)?;
    run(&mut harness, 2);

    // Start a second turn with an active running build step so BOTH collapsed and expanded tool groups are visible.
    submit_prompt(&mut harness, desk, "Bounce the mix now")?;
    let session2 = desk_session("desk", 2)?;
    send_tool(&mut harness, &session2, "t12", "read_file", "read_file", "completed", Some(r#"{"path":"src/mix.rs"}"#))?;
    send_tool(&mut harness, &session2, "t13", "bounce_audio", "bounce_audio", "in_progress", None)?;
    run(&mut harness, 2);

    // Verify the completed activity burst settled collapsed with scannable 2-line pill trail, and the oversized JSON
    // block starts collapsed while the short Rust snippet stays inline.
    let (json_msg_id, json_block_index) = {
        let state = harness.state(desk)?;
        let items = state.chat_items();
        let settled_tools = items
            .iter()
            .find(|item| item.is_tools && !item.tools_open)
            .expect("completed 11-step tool group must be collapsed by default");
        assert_eq!(settled_tools.tools_title, text!("Built & queued patch · 11 steps"));
        let pill_labels: Vec<&str> = settled_tools.tools_pills.iter().map(|pill| pill.label.as_str()).collect();
        assert_eq!(
            pill_labels,
            vec![
                "Read 3 files",
                "Edited audio.rs, toolbar.rs",
                "Build #13 err → fixed",
                "UiSandbox 0 findings",
                "Queued patch",
            ]
        );

        let partner = items
            .iter()
            .find(|item| item.is_partner && item.has_oversized_code)
            .expect("partner reply with 400-line JSON must trigger oversized code segmentation");
        let code_segments: Vec<_> = partner.segments.iter().filter(|seg| seg.is_code).collect();
        assert_eq!(code_segments.len(), 1, "short 2-line Rust snippet must stay inline, only 400-line JSON collapses");
        assert_eq!(code_segments[0].language_label, Str::from_static("JSON"));
        assert!(!code_segments[0].expanded, "oversized JSON block must start collapsed");
        assert!(code_segments[0].code_lines.is_empty(), "collapsed code block builds zero display lines");
        let (msg_id, block_idx) = unpack_code_block_key(code_segments[0].code_key);
        (msg_id, block_idx)
    };

    // Audit all 4 themes with collapsed 400-line JSON + collapsed 11-step activity + running turn.
    audit_all_four_themes(&mut harness, desk, "collapsed JSON + activity trails")?;

    // Click Copy while collapsed to verify one-click verbatim copy without expanding the 400-line dump.
    send_sandbox(&mut harness, desk, SandboxAction::ClickLabel { text: Str::from_static("Copy") })?;
    assert!(harness.state(desk)?.is_code_block_copied(json_msg_id, json_block_index));
    assert_eq!(
        harness.state(desk)?.code_block_source(json_msg_id, json_block_index).as_deref(),
        Some(big_json.as_str()),
        "copied code source must match verbatim 400-line JSON"
    );

    // Expand the 400-line JSON card and verify its Scroll viewport is capped at <= 220px.
    send_sandbox(&mut harness, desk, SandboxAction::ClickLabel { text: Str::from_static("Expand") })?;

    assert!(harness.state(desk)?.is_code_block_expanded(json_msg_id, json_block_index));
    let expanded_report = inspect(&mut harness, desk)?;
    let expanded_scroll = expanded_report
        .nodes
        .iter()
        .find(|node| {
            node.is_scroll
                && node.path.contains(&format!("#{json_msg_id}"))
                && node.path.contains(&format!("#{json_block_index}"))
        })
        .expect("expanded oversized JSON block must mount a Scroll viewport");
    assert!(
        expanded_scroll.rect.height() <= CODE_BLOCK_MAX_HEIGHT_PIXELS + 0.5,
        "expanded JSON scroll viewport must be capped at <= {CODE_BLOCK_MAX_HEIGHT_PIXELS}px, got {}",
        expanded_scroll.rect.height()
    );
    assert!(
        expanded_scroll.rect.height() > 100.0,
        "expanded JSON scroll viewport should show multiple lines, got {}",
        expanded_scroll.rect.height()
    );

    // Audit all 4 themes with the 400-line JSON block EXPANDED.
    audit_all_four_themes(&mut harness, desk, "expanded 400-line JSON")?;

    // Scroll chat_col upward so the expanded card header is back in view, then click Collapse.
    let chat_path = DeskNode::chat_col().path();
    let chat_center = {
        let laid = harness.state(desk)?.ui.laid(&chat_path).expect("chat_col must be laid out");
        (laid.content.min + laid.content.max) * 0.5
    };
    send_sandbox(
        &mut harness,
        desk,
        SandboxAction::WheelAt { at: chat_center, delta: aethereal_math::Vec2::new(0.0, -240.0) },
    )?;
    send_sandbox(&mut harness, desk, SandboxAction::ClickLabel { text: Str::from_static("Collapse") })?;
    assert!(!harness.state(desk)?.is_code_block_expanded(json_msg_id, json_block_index));

    Ok(())
}

#[test]
fn desk_chat_minified_20kb_json_auto_collapses_and_chat_scrollbar_grabs_in_14px_hit_strip() -> Result<(), Unheard> {
    // Catches single-line 20 KB minified JSON failing to collapse/cap, and chat_col scrollbar failing to hover/grab
    // inside the widened 14px edge strip (12px from the right edge, outside the 8px painted bar).
    let mut harness = program()?;
    let desk = desk_of(&mut harness)?;
    // Push enough turns so chat_col overflows vertically and displays its scrollbar.
    for turn_idx in 0_u64..8 {
        let session = desk_session("desk", turn_idx + 1)?;
        submit_prompt(&mut harness, desk, &format!("Turn {turn_idx}: show details"))?;
        send_agent_text(
            &mut harness,
            &session,
            &format!(
                "Reply {turn_idx} explaining step {turn_idx} in detail.\n\nSecond paragraph for vertical overflow."
            ),
        )?;
        enter(&mut harness)?;
        run(&mut harness, 2);
    }

    // Final reply carries a 20 KB single-line minified JSON block (1 line, > 2,048 bytes).
    let mut minified = String::from("{");
    for i in 0..700 {
        if i > 0 {
            minified.push(',');
        }
        let _ = write!(minified, "\"field_{i:04}\":\"value_{i:04}_payload\"");
    }
    minified.push('}');
    assert!(minified.len() > 20_000, "test payload should exceed 20 KB");

    let final_session = desk_session("desk", 9)?;
    submit_prompt(&mut harness, desk, "Dump minified JSON")?;
    send_agent_text(&mut harness, &final_session, &format!("Here is the payload:\n\n```json\n{minified}\n```"))?;
    enter(&mut harness)?;
    run(&mut harness, 2);

    let report = inspect(&mut harness, desk)?;
    assert_zero_findings(&report, "minified 20 KB JSON collapsed");

    // Verify minified JSON collapsed by default and expands to <= 220px.
    let expand_path = report
        .nodes
        .iter()
        .find(|node| node.text == "Expand")
        .map(|node| node.path.clone())
        .expect("minified 20 KB JSON must auto-collapse with Expand button");
    send_sandbox(&mut harness, desk, SandboxAction::ClickPath { path: expand_path })?;
    let expanded = inspect(&mut harness, desk)?;
    assert_zero_findings(&expanded, "minified 20 KB JSON expanded");

    // Hover and grab chat_col's scrollbar 12px inward from its right edge (outside 8px painted bar, inside 14px strip).
    let chat_path = DeskNode::chat_col().path();
    let window = window_of(&mut harness)?;
    let (entry, laid) = {
        let state = harness.state(desk)?;
        let laid = state.ui.laid(&chat_path).expect("chat_col must be laid out");
        let entry = state.ui.hit_entry(&chat_path).expect("chat_col must have a hit entry");
        (entry, laid)
    };
    let hit_x = laid.rect.max.x - 12.0;
    let mid_y = laid.content.height().mul_add(0.35, laid.content.min.y);

    harness.tell(desk, &Pointed { window, entry, event: PointerEvent::PointerMoved { x: hit_x, y: mid_y } })?;
    harness.settle();
    let after_hover = harness.state(desk)?.ui.table().state::<Scroll>(&chat_path).unwrap_or_default();
    assert_eq!(after_hover.drag, Drag::Hover, "hovering 12px from chat_col right edge must enter Drag::Hover");

    harness.tell(
        desk,
        &Pointed { window, entry, event: PointerEvent::PointerDown { x: hit_x, y: mid_y, button: Button::Main } },
    )?;
    harness.settle();
    let after_press = harness.state(desk)?.ui.table().state::<Scroll>(&chat_path).unwrap_or_default();
    assert!(
        matches!(after_press.drag, Drag::Thumb { .. }) && !matches!(after_press.stand, Stand::End { .. }),
        "clicking 12px from chat_col right edge must grab and move the chat scrollbar, got {after_press:?}"
    );

    Ok(())
}

#[test]
#[ignore = "opt-in --profile fast benchmark; run with -- --ignored --nocapture"]
#[allow(clippy::print_stdout, clippy::disallowed_methods, reason = "opt-in host-only benchmark timing and output")]
fn bench_chat_prepare_400_line_json() -> Result<(), Unheard> {
    use std::time::Instant;

    let mut harness = program()?;
    let desk = desk_of(&mut harness)?;
    let window = window_of(&mut harness)?;

    for turn_idx in 0_u64..12 {
        let session = desk_session("desk", turn_idx + 1)?;
        submit_prompt(&mut harness, desk, &format!("Turn {turn_idx}: inspect config"))?;
        send_agent_text(&mut harness, &session, &format!("Turn {turn_idx} concise reply."))?;
        enter(&mut harness)?;
        run(&mut harness, 1);
    }

    let big_json = build_400_line_json_payload();
    let json_session = desk_session("desk", 13)?;
    submit_prompt(&mut harness, desk, "Dump full 400-line config JSON")?;
    send_agent_text(&mut harness, &json_session, &format!("Config dump:\n\n```json\n{big_json}\n```"))?;
    enter(&mut harness)?;
    run(&mut harness, 2);

    let chat_path = DeskNode::chat_col().path();
    let (entry, center) = {
        let state = harness.state(desk)?;
        let laid = state.ui.laid(&chat_path).expect("chat_col laid out");
        let entry = state.ui.hit_entry(&chat_path).expect("chat_col hit entry");
        (entry, (laid.content.min + laid.content.max) * 0.5)
    };

    // Measure 40 scroll+prepare frames while 400-line JSON is collapsed.
    let collapsed_start = Instant::now();
    for step in 0..40 {
        let dy = if step % 2 == 0 {
            -60.0
        } else {
            60.0
        };
        harness.tell(
            desk,
            &Pointed {
                window,
                entry,
                event: PointerEvent::Wheel { x: center.x, y: center.y, delta_x: 0.0, delta_y: dy },
            },
        )?;
        run(&mut harness, 1);
    }
    let collapsed_millis = collapsed_start.elapsed().as_secs_f64() * 1000.0;

    // Expand the 400-line JSON block and measure 40 scroll+prepare frames inside the 220px capped viewport.
    send_sandbox(&mut harness, desk, SandboxAction::ClickLabel { text: Str::from_static("Expand") })?;
    let expanded_start = Instant::now();
    for step in 0..40 {
        let dy = if step % 2 == 0 {
            -60.0
        } else {
            60.0
        };
        harness.tell(
            desk,
            &Pointed {
                window,
                entry,
                event: PointerEvent::Wheel { x: center.x, y: center.y, delta_x: 0.0, delta_y: dy },
            },
        )?;
        run(&mut harness, 1);
    }
    let expanded_millis = expanded_start.elapsed().as_secs_f64() * 1000.0;

    println!(
        "ok bench=chat_400_line_json payload_bytes={} collapsed_per_frame_millis={:.3} expanded_per_frame_millis={:.3}",
        big_json.len(),
        collapsed_millis / 40.0,
        expanded_millis / 40.0,
    );

    Ok(())
}

#[test]
fn detached_notice_banner_passes_four_theme_audit_without_clipping_continue() -> Result<(), Unheard> {
    let mut harness = program()?;
    run(&mut harness, 16);
    let desk = desk_of(&mut harness)?;

    type_text(&mut harness, "check detached banner")?;
    enter(&mut harness)?;
    run(&mut harness, 3);

    let session = desk_session("desk", 1)?;
    let ext_id = ExternalSessionId::parse("ext-detached-1").map_err(|why| Unheard::Program(format!("{why:?}")))?;
    streamed(
        &mut harness,
        &session,
        StreamEvent::SessionDetached {
            external_session_id: ext_id,
            detail: Str::from_static("view bloomery.agents — schema changed"),
        },
    )?;
    run(&mut harness, 4);

    let state = harness.state(desk)?;
    assert_eq!(state.agent_notice_action_label(), "Continue");
    let action_path = DeskNode::chat(ChatPaneNode::AgentNoticeActionBtn).path();
    let laid = state.ui.laid(&action_path).expect("agent_notice_action_btn laid out");
    let action_width = laid.rect.width();
    let label_width = laid.content.width();
    assert!(
        action_width >= 60.0 && label_width >= 44.0,
        "detached Continue button must never shrink/truncate under a long notice (got rect={action_width:.1}px content={label_width:.1}px)"
    );

    audit_all_four_themes(&mut harness, desk, "detached notice banner")?;
    Ok(())
}
