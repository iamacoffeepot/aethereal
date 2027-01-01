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
    super::open_desk_chat(&mut harness)?;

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
    super::open_desk_chat(&mut harness)?;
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
fn detached_notice_banner_passes_four_theme_audit_without_clipping_continue() -> Result<(), Unheard> {
    let mut harness = program()?;
    super::open_desk_chat(&mut harness)?;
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

#[test]
fn idle_visible_chat_refreshes_timestamps_via_coalesced_sleep_without_ticking() -> Result<(), Unheard> {
    // Catches idle chat timestamps freezing at `"just now"` once `Desk` unsubscribes from `Tick`, or leaking timers
    // after the chat drawer is hidden.
    use aethereal_actor::{JobId, JobType, Services, Sleep, Time, Timer, WallTime};
    use aethereal_bloomery_desk::{ColonyCommand, RightPanelNode};
    use aethereal_data::{KindId, from_bytes};
    use aethereal_substrate::harness::Steps;
    use aethereal_substrate::{Inline, Jobs, Taken};
    use core::task::{Context, Poll, Waker};
    use core::time::Duration;
    use std::sync::{Arc, Mutex, PoisonError};

    struct ReadyTimer;
    impl Timer for ReadyTimer {
        fn now(&self) -> Time {
            Time::from_nanos(u64::MAX)
        }

        fn wake_at(&self, _: Time, _: Waker) {}
    }

    struct PendingSleep {
        id: JobId,
        until: Time,
        of: JobType,
        job: Taken,
    }

    struct HeldSleeps {
        inline: Inline,
        services: Arc<Services>,
        pending: Mutex<Vec<PendingSleep>>,
    }

    impl HeldSleeps {
        fn new() -> Self {
            let services = Arc::new(Services::default());
            Self { inline: Inline::new(Arc::clone(&services)), services, pending: Mutex::default() }
        }

        fn pending_count(&self) -> usize {
            self.pending.lock().unwrap_or_else(PoisonError::into_inner).len()
        }

        fn ring_due(&self, now: Time) -> usize {
            let mut due = Vec::new();
            {
                let mut guard = self.pending.lock().unwrap_or_else(PoisonError::into_inner);
                let mut remaining = Vec::with_capacity(guard.len());
                for item in guard.drain(..) {
                    if item.until <= now {
                        due.push(item);
                    } else {
                        remaining.push(item);
                    }
                }
                *guard = remaining;
            }
            let fired = due.len();
            for item in due {
                let Taken { bytes, lent, limit, finish } = item.job;
                let mut future = item.of.drive(bytes, lent, limit, Arc::new(ReadyTimer), Arc::clone(&self.services));
                let Poll::Ready(outcome) = future.as_mut().poll(&mut Context::from_waker(Waker::noop())) else {
                    panic!("due Sleep job must complete immediately");
                };
                finish.done(outcome);
            }
            fired
        }
    }

    impl Jobs for HeldSleeps {
        fn start(&self, id: JobId, of: JobType, job: Taken) {
            if of.kind() != KindId::of::<Sleep>() {
                self.inline.start(id, of, job);
                return;
            }
            let until =
                from_bytes::<Sleep>(&job.bytes, &mut Budget::new(job.limit)).map_or(Time::ZERO, |sleep| sleep.until);
            self.pending.lock().unwrap_or_else(PoisonError::into_inner).push(PendingSleep { id, until, of, job });
        }

        fn stop(&self, id: JobId) {
            self.pending.lock().unwrap_or_else(PoisonError::into_inner).retain(|item| item.id != id);
        }

        fn most(&self) -> usize {
            usize::MAX
        }
    }

    let mut harness = program()?;
    let desk = desk_of(&mut harness)?;
    let sleeps = Arc::new(HeldSleeps::new());
    Steps::engine(harness.host()).set_jobs(Arc::clone(&sleeps) as Arc<dyn Jobs>);

    let base_seconds = 1_750_000_000_u64;
    harness.set_wall_time(WallTime::from_millis(base_seconds * 1000));
    harness.tell(
        desk,
        &ColonyCommand::PushPeerMessage {
            sender: Str::from_static("Reviewer"),
            body: Str::from_static("Idle timestamp verification message"),
            patch_refs: Vec::new(),
            now_seconds: base_seconds,
        },
    )?;
    run(&mut harness, 2);

    let initial = harness.state(desk)?;
    assert!(!initial.needs_tick(), "idle visible chat must NOT stay subscribed to per-frame Tick");
    assert!(initial.chat_timestamps_visible(), "chat timestamps must be visible");
    assert_eq!(initial.chat_items().len(), 1);
    assert_eq!(initial.chat_items()[0].time_ago.as_str(), "just now");
    assert_eq!(sleeps.pending_count(), 1, "exactly one coalesced idle clock Sleep timer must be armed");

    // Advance 10 seconds while completely idle: Sleep timer fires, updates wall_now_secs, and re-arms once.
    harness.set_wall_time(WallTime::from_millis((base_seconds + 10) * 1000));
    harness.advance(Duration::from_secs(10));
    let mut virtual_nanos = 10_000_000_000_u64 + 1_000_000_000;
    assert_eq!(sleeps.ring_due(Time::from_nanos(virtual_nanos)), 1);
    harness.settle();
    run(&mut harness, 1);

    let after_ten_seconds = harness.state(desk)?;
    assert!(!after_ten_seconds.needs_tick(), "needs_tick must remain false after 10s clock refresh");
    assert_eq!(after_ten_seconds.wall_now_seconds(), base_seconds + 10);
    assert_eq!(after_ten_seconds.chat_items()[0].time_ago.as_str(), "10s ago");
    assert_eq!(sleeps.pending_count(), 1, "re-armed timer must stay coalesced at one pending Sleep");

    let report_ten_seconds = inspect(&mut harness, desk)?;
    assert!(
        report_ten_seconds.nodes.iter().any(|node| node.text == "10s ago"),
        "rendered UI tree must reflect updated `10s ago` label while idle"
    );

    // Advance another 50 seconds in 10s steps -> `"1m ago"` with zero per-frame ticking.
    for step in 2_u64..=6 {
        harness.set_wall_time(WallTime::from_millis((base_seconds + step * 10) * 1000));
        harness.advance(Duration::from_secs(10));
        virtual_nanos += 10_000_000_000;
        assert_eq!(sleeps.ring_due(Time::from_nanos(virtual_nanos)), 1);
        harness.settle();
    }
    let after_one_minute = harness.state(desk)?;
    assert!(!after_one_minute.needs_tick(), "needs_tick must remain false after 60s idle");
    assert_eq!(after_one_minute.chat_items()[0].time_ago.as_str(), "1m ago");
    assert_eq!(sleeps.pending_count(), 1);

    // Switching away from Chat to Inbox cancels the armed timer and stops re-arming.
    click_desk_node(&mut harness, desk, DeskNode::RightPanel(RightPanelNode::PanelTabQueue))?;
    assert!(!harness.state(desk)?.chat_timestamps_visible());
    assert_eq!(sleeps.pending_count(), 0, "hiding chat must cancel pending idle clock timer");

    // Reopening Chat after 2 more minutes immediately refreshes wall_now_secs and re-arms one timer.
    harness.set_wall_time(WallTime::from_millis((base_seconds + 180) * 1000));
    click_desk_node(&mut harness, desk, DeskNode::RightPanel(RightPanelNode::PanelTabChat))?;
    let reopened = harness.state(desk)?;
    assert_eq!(reopened.wall_now_seconds(), base_seconds + 180);
    assert_eq!(reopened.chat_items()[0].time_ago.as_str(), "3m ago");
    assert_eq!(sleeps.pending_count(), 1, "reopening visible chat must re-arm one coalesced clock timer");

    Ok(())
}

#[cfg(feature = "bundled")]
#[test]
fn restoring_agent_timeline_preserves_recorded_timestamps_and_utc_hover_labels() -> Result<(), Unheard> {
    // Catches `AgentView` dropping `recorded_at_millis` or `Desk::apply_agent_detail` stamping every restored message
    // with the current wall time so older turns falsely read `"just now"` and show the wrong UTC hover timestamp.
    use crate::runtime::ACTIVE_REACTORS;
    use crate::runtime::release::bundled_views_wasm;
    use crate::tests::program_with_guests;
    use aethereal_actor::WallTime;
    use aethereal_bloomery_desk::{ActiveAgent, ColonyCommand};
    use aethereal_bloomery_journal::{Append, Appended, Batch, Blob, Cause, GetHead, HeadIs, HeadRef, Journal};
    use aethereal_bloomery_llm::{AgentProfileName, SessionView, TurnCompleted, TurnStopReason, UserPrompted};
    use aethereal_bloomery_reactor::{QueryView, ReactorSet, Reactors, View as _, ViewQueried, ViewRef};
    use aethereal_bloomery_views::{
        AgentAnswer, AgentConfig, AgentCreated, AgentId, AgentModelChoice, AgentQuery, AgentRole, AgentScope,
        AgentThoughtLevel, AgentView, GenesisView, agent_wire_session_id,
    };
    use aethereal_data::{from_bytes, to_bytes};
    use std::collections::BTreeMap;

    let mut harness = program_with_guests()?;
    let journal = harness.root::<Journal>();
    let reactors_actor = harness.root::<Reactors>();
    let desk = desk_of(&mut harness)?;

    let append_one = |harness: &mut Harness<Bench>, batch: Batch, wall_millis: u64| -> Result<(), Unheard> {
        harness.set_wall_time(WallTime::from_millis(wall_millis));
        let head_ask = harness.ask(journal, &GetHead)?;
        let Answered::Yes(HeadIs { head }) = harness.answer(head_ask)? else {
            return Err(Unheard::Program(String::from("journal did not return head")));
        };
        let handle = harness.put(to_bytes(&batch).expect("encode batch"))?;
        let ask = harness.ask(journal, &Append { expect_head: head, batch: handle })?;
        assert!(matches!(harness.answer(ask)?, Answered::Yes(Appended::Committed { .. })));
        Ok(())
    };

    // Deploy bundled views including `AgentView`.
    let views_bytes = bundled_views_wasm().expect("bundled views wasm");
    let mut setup_batch = Batch::new();
    let bundle = setup_batch.stage(&Blob(views_bytes.to_vec())).expect("stage views wasm");
    let mut reactors = ReactorSet::default();
    for name in [GenesisView::NAME, SessionView::NAME, AgentView::NAME] {
        reactors.views.insert(name, ViewRef { bundle, name });
    }
    let reactors_ref = setup_batch.stage(&reactors).expect("stage ReactorSet");
    setup_batch.event(&ACTIVE_REACTORS.move_to(reactors_ref).into_event(), Cause::Seed).expect("stage ACTIVE_REACTORS");
    append_one(&mut harness, setup_batch, 1_750_000_000_000)?;

    let agent_id = AgentId::new(5);
    let session = agent_wire_session_id(agent_id.session(1)).expect("agent session");

    let mut create_batch = Batch::new();
    create_batch
        .event(
            &AgentCreated {
                agent_id,
                session: session.clone(),
                generation: 1,
                branch: HeadRef::DeskAgent(agent_id),
                role: AgentRole::Agent,
                scope: AgentScope::General,
                title: Str::from_static("History Check"),
                config: AgentConfig {
                    profile: AgentProfileName::parse("agy").expect("profile"),
                    model: AgentModelChoice::ProviderDefault,
                    thought_level: AgentThoughtLevel::ProviderDefault,
                },
                initial_prompt: None,
                initial_media: Vec::new(),
                system_prompt: Str::empty(),
            },
            Cause::Seed,
        )
        .expect("stage AgentCreated");
    append_one(&mut harness, create_batch, 1_750_000_050_000)?;

    let first_prompt_seconds = 1_750_000_100_u64;
    let first_reply_seconds = 1_750_000_280_u64;
    let second_prompt_seconds = 1_750_000_375_u64;
    let second_reply_seconds = 1_750_000_395_u64;
    let restore_now_seconds = 1_750_000_400_u64;

    let mut b1 = Batch::new();
    b1.event(
        &UserPrompted { session: session.clone(), content: Str::from_static("Older prompt"), attachments: Vec::new() },
        Cause::Seed,
    )
    .expect("stage first prompt");
    append_one(&mut harness, b1, first_prompt_seconds * 1000)?;

    let mut b2 = Batch::new();
    b2.event(
        &TurnCompleted {
            session: session.clone(),
            stop_reason: TurnStopReason::EndTurn,
            assistant_text: Str::from_static("Older reply"),
            slots: BTreeMap::new(),
        },
        Cause::Seed,
    )
    .expect("stage first reply");
    append_one(&mut harness, b2, first_reply_seconds * 1000)?;

    let mut b3 = Batch::new();
    b3.event(
        &UserPrompted { session: session.clone(), content: Str::from_static("Recent prompt"), attachments: Vec::new() },
        Cause::Seed,
    )
    .expect("stage second prompt");
    append_one(&mut harness, b3, second_prompt_seconds * 1000)?;

    let mut b4 = Batch::new();
    b4.event(
        &TurnCompleted {
            session,
            stop_reason: TurnStopReason::EndTurn,
            assistant_text: Str::from_static("Recent reply"),
            slots: BTreeMap::new(),
        },
        Cause::Seed,
    )
    .expect("stage second reply");
    append_one(&mut harness, b4, second_reply_seconds * 1000)?;

    // Wait for real WASM `AgentView` to fold all 4 timeline items.
    harness.wait_until(|h| {
        h.settle_blocking();
        let query = h.put(to_bytes(&AgentQuery::ById { agent_id, max_timeline: 16 }).expect("encode query"))?;
        let ask = h.ask(reactors_actor, &QueryView { view: AgentView::NAME, query })?;
        let Answered::Yes(ViewQueried::Answer { payload, .. }) = h.answer(ask)? else {
            return Ok(None);
        };
        let bytes = h.read(&payload).map(<[u8]>::to_vec).unwrap_or_default();
        let Ok(AgentAnswer::Detail(Some(detail))) = from_bytes::<AgentAnswer>(&bytes, &mut Budget::new(1 << 22)) else {
            return Ok(None);
        };
        Ok((detail.timeline.len() == 4).then_some(()))
    })?;

    // Switch Desk to the agent at `restore_now_seconds` so Desk queries `AgentView` and restores the thread.
    harness.set_wall_time(WallTime::from_millis(restore_now_seconds * 1000));
    harness.tell(desk, &ColonyCommand::SelectAgent(ActiveAgent::Agent(agent_id)))?;
    harness.wait_until(|h| {
        h.settle_blocking();
        run(h, 1);
        Ok((h.state(desk)?.thread.len() == 4).then_some(()))
    })?;
    run(&mut harness, 2);

    let state = harness.state(desk)?;
    let stamps: Vec<u64> = state.thread.messages().iter().map(|msg| msg.sent_wall_secs).collect();
    assert_eq!(stamps, vec![first_prompt_seconds, first_reply_seconds, second_prompt_seconds, second_reply_seconds]);

    let items = state.chat_items();
    let ages: Vec<&str> = items.iter().map(|item| item.time_ago.as_str()).collect();
    assert_eq!(ages, vec!["5m ago", "2m ago", "25s ago", "just now"]);

    assert_ne!(
        items[0].exact_time, items[1].exact_time,
        "restored hover UTC timestamps must reflect each entry's recorded journal time"
    );
    assert_ne!(
        items[0].exact_time, items[3].exact_time,
        "older restored message must not carry the latest message's UTC hover timestamp"
    );
    assert!(!state.needs_tick(), "restoring an idle agent timeline must not leave Desk ticking");

    let report = inspect(&mut harness, desk)?;
    assert_zero_findings(&report, "restored agent timeline with distinct timestamps");
    assert!(report.nodes.iter().any(|node| node.text == "5m ago"));
    assert!(report.nodes.iter().any(|node| node.text == "2m ago"));
    assert!(report.nodes.iter().any(|node| node.text == "25s ago"));

    Ok(())
}

#[cfg(feature = "bundled")]
#[test]
fn switching_chats_mid_reply_restores_completed_reply_by_journal_seq() -> Result<(), Unheard> {
    // Catches switching away from an agent mid-sentence leaving truncated streamed prose permanently after the
    // background turn completes, because `apply_agent_detail` compared bubble counts instead of journal `Seq`.
    use crate::runtime::ACTIVE_REACTORS;
    use crate::runtime::release::bundled_views_wasm;
    use crate::tests::program_with_guests;
    use aethereal_actor::WallTime;
    use aethereal_bloomery_desk::{ActiveAgent, ChatRole, ColonyCommand};
    use aethereal_bloomery_journal::{Append, Appended, Batch, Blob, Cause, GetHead, HeadIs, HeadRef, Journal};
    use aethereal_bloomery_llm::{AgentProfileName, SessionView, TurnCompleted, TurnStopReason, UserPrompted};
    use aethereal_bloomery_reactor::{QueryView, ReactorSet, Reactors, View as _, ViewQueried, ViewRef};
    use aethereal_bloomery_views::{
        AgentAnswer, AgentConfig, AgentCreated, AgentId, AgentModelChoice, AgentPhase, AgentQuery, AgentRole,
        AgentScope, AgentThoughtLevel, AgentView, GenesisView, agent_wire_session_id,
    };
    use aethereal_data::{from_bytes, to_bytes};
    use std::collections::BTreeMap;

    let mut harness = program_with_guests()?;
    let journal = harness.root::<Journal>();
    let reactors_actor = harness.root::<Reactors>();
    let desk = desk_of(&mut harness)?;

    let append_one = |harness: &mut Harness<Bench>, batch: Batch, wall_millis: u64| -> Result<(), Unheard> {
        harness.set_wall_time(WallTime::from_millis(wall_millis));
        let head_ask = harness.ask(journal, &GetHead)?;
        let Answered::Yes(HeadIs { head }) = harness.answer(head_ask)? else {
            return Err(Unheard::Program(String::from("journal did not return head")));
        };
        let handle = harness.put(to_bytes(&batch).expect("encode batch"))?;
        let ask = harness.ask(journal, &Append { expect_head: head, batch: handle })?;
        assert!(matches!(harness.answer(ask)?, Answered::Yes(Appended::Committed { .. })));
        Ok(())
    };

    let wait_for_agent_timeline = |harness: &mut Harness<Bench>,
                                   agent_id: AgentId,
                                   expected_len: usize,
                                   expected_phase: AgentPhase|
     -> Result<(), Unheard> {
        harness.wait_until(|h| {
            h.settle_blocking();
            let query = h.put(to_bytes(&AgentQuery::ById { agent_id, max_timeline: 16 }).expect("encode query"))?;
            let ask = h.ask(reactors_actor, &QueryView { view: AgentView::NAME, query })?;
            let Answered::Yes(ViewQueried::Answer { payload, .. }) = h.answer(ask)? else {
                return Ok(None);
            };
            let bytes = h.read(&payload).map(<[u8]>::to_vec).unwrap_or_default();
            let Ok(AgentAnswer::Detail(Some(detail))) = from_bytes::<AgentAnswer>(&bytes, &mut Budget::new(1 << 22))
            else {
                return Ok(None);
            };
            Ok((detail.timeline.len() == expected_len && detail.summary.phase == expected_phase).then_some(()))
        })
    };

    let views_bytes = bundled_views_wasm().expect("bundled views wasm");
    let mut setup_batch = Batch::new();
    let bundle = setup_batch.stage(&Blob(views_bytes.to_vec())).expect("stage views wasm");
    let mut reactors = ReactorSet::default();
    for name in [GenesisView::NAME, SessionView::NAME, AgentView::NAME] {
        reactors.views.insert(name, ViewRef { bundle, name });
    }
    let reactors_ref = setup_batch.stage(&reactors).expect("stage ReactorSet");
    setup_batch.event(&ACTIVE_REACTORS.move_to(reactors_ref).into_event(), Cause::Seed).expect("stage ACTIVE_REACTORS");
    append_one(&mut harness, setup_batch, 1_750_000_000_000)?;

    let agent_a = AgentId::new(11);
    let agent_b = AgentId::new(12);
    let session_a = agent_wire_session_id(agent_a.session(1)).expect("agent A session");
    let session_b = agent_wire_session_id(agent_b.session(1)).expect("agent B session");

    let mut create_batch = Batch::new();
    for (agent_id, session, title) in [(agent_a, &session_a, "Agent Alpha"), (agent_b, &session_b, "Agent Beta")] {
        create_batch
            .event(
                &AgentCreated {
                    agent_id,
                    session: session.clone(),
                    generation: 1,
                    branch: HeadRef::DeskAgent(agent_id),
                    role: AgentRole::Agent,
                    scope: AgentScope::General,
                    title: Str::from_static(title),
                    config: AgentConfig {
                        profile: AgentProfileName::parse("agy").expect("profile"),
                        model: AgentModelChoice::ProviderDefault,
                        thought_level: AgentThoughtLevel::ProviderDefault,
                    },
                    initial_prompt: None,
                    initial_media: Vec::new(),
                    system_prompt: Str::empty(),
                },
                Cause::Seed,
            )
            .expect("stage AgentCreated");
    }
    append_one(&mut harness, create_batch, 1_750_000_010_000)?;

    let t1_prompt_seconds = 1_750_000_060_u64;
    let t1_reply_seconds = 1_750_000_090_u64;
    let t2_prompt_seconds = 1_750_000_120_u64;
    let t2_reply_seconds = 1_750_000_180_u64;

    let mut b1 = Batch::new();
    b1.event(
        &UserPrompted {
            session: session_a.clone(),
            content: Str::from_static("First question"),
            attachments: Vec::new(),
        },
        Cause::Seed,
    )
    .expect("stage turn 1 prompt");
    append_one(&mut harness, b1, t1_prompt_seconds * 1000)?;

    let mut b2 = Batch::new();
    b2.event(
        &TurnCompleted {
            session: session_a.clone(),
            stop_reason: TurnStopReason::EndTurn,
            assistant_text: Str::from_static("First complete reply"),
            slots: BTreeMap::new(),
        },
        Cause::Seed,
    )
    .expect("stage turn 1 reply");
    append_one(&mut harness, b2, t1_reply_seconds * 1000)?;
    wait_for_agent_timeline(&mut harness, agent_a, 2, AgentPhase::Idle)?;

    // Open Agent A so Desk syncs turn 1 and subscribes to Agent A's ACP stream.
    harness.set_wall_time(WallTime::from_millis((t1_reply_seconds + 5) * 1000));
    harness.tell(desk, &ColonyCommand::SelectAgent(ActiveAgent::Agent(agent_a)))?;
    harness.wait_until(|h| {
        h.settle_blocking();
        run(h, 1);
        Ok((h.state(desk)?.thread.len() == 2).then_some(()))
    })?;

    // Start turn 2 on Agent A: record UserPrompted and stream partial prose mid-sentence.
    let mut b3 = Batch::new();
    b3.event(
        &UserPrompted {
            session: session_a.clone(),
            content: Str::from_static("Explain the full architecture"),
            attachments: Vec::new(),
        },
        Cause::Seed,
    )
    .expect("stage turn 2 prompt");
    append_one(&mut harness, b3, t2_prompt_seconds * 1000)?;
    wait_for_agent_timeline(&mut harness, agent_a, 3, AgentPhase::Running)?;

    submit_prompt(&mut harness, desk, "Explain the full architecture")?;
    send_agent_text(&mut harness, &session_a, "Hello, here is")?;
    run(&mut harness, 2);

    {
        let mid_state = harness.state(desk)?;
        assert_eq!(
            mid_state.thread.len(),
            4,
            "Agent A must show user prompt + partial streamed reply before switching"
        );
        assert_eq!(mid_state.thread.messages()[3].role, ChatRole::Partner);
        assert_eq!(mid_state.thread.messages()[3].text.rope().to_string(), "Hello, here is");
    }

    // Switch to Agent B mid-reply; Desk stashes Agent A's truncated thread and unsubscribes from Agent A's stream.
    harness.tell(desk, &ColonyCommand::SelectAgent(ActiveAgent::Agent(agent_b)))?;
    run(&mut harness, 3);
    assert_eq!(harness.state(desk)?.active_agent, ActiveAgent::Agent(agent_b));

    // Agent A finishes turn 2 in the background while Desk is viewing Agent B.
    let full_reply = "Hello, here is the complete explanation with every detail.";
    let mut b4 = Batch::new();
    b4.event(
        &TurnCompleted {
            session: session_a,
            stop_reason: TurnStopReason::EndTurn,
            assistant_text: Str::from_static(full_reply),
            slots: BTreeMap::new(),
        },
        Cause::Seed,
    )
    .expect("stage turn 2 reply");
    append_one(&mut harness, b4, t2_reply_seconds * 1000)?;
    wait_for_agent_timeline(&mut harness, agent_a, 4, AgentPhase::Idle)?;

    // Switch back to Agent A: `apply_agent_detail` must replace the truncated partial prose with the full reply.
    harness.set_wall_time(WallTime::from_millis((t2_reply_seconds + 10) * 1000));
    harness.tell(desk, &ColonyCommand::SelectAgent(ActiveAgent::Agent(agent_a)))?;
    harness.wait_until(|h| {
        h.settle_blocking();
        run(h, 1);
        let state = h.state(desk)?;
        let last_text = state.thread.messages().last().map(|msg| msg.text.rope().to_string()).unwrap_or_default();
        Ok((last_text == full_reply).then_some(()))
    })?;

    let restored = harness.state(desk)?;
    assert_eq!(restored.thread.len(), 4);
    assert_eq!(restored.thread.messages()[3].text.rope().to_string(), full_reply);
    let stamps: Vec<u64> = restored.thread.messages().iter().map(|msg| msg.sent_wall_secs).collect();
    assert_eq!(stamps, vec![t1_prompt_seconds, t1_reply_seconds, t2_prompt_seconds, t2_reply_seconds]);

    Ok(())
}

#[test]
fn composer_slash_paths_send_normally_and_unknown_commands_preserve_draft() -> Result<(), Unheard> {
    // Catches: (1) file paths starting with `/` being rejected and deleted as unknown slash commands,
    // (2) unknown `/command` typos wiping the user's composer draft instead of leaving it editable, and
    // (3) the unknown-command notice omitting built-in slash commands.
    use aethereal_bloomery_desk::{ActiveAgent, BUILTIN_SLASH_COMMANDS, ChatRole, ColonyCommand};

    let mut harness = program()?;
    let desk = desk_of(&mut harness)?;
    harness.tell(desk, &ColonyCommand::SelectAgent(ActiveAgent::Main))?;
    run(&mut harness, 2);

    // 1. Valid built-in slash command executes locally and clears the composer draft.
    click_desk_node(&mut harness, desk, DeskNode::composer(ComposerNode::Prompt))?;
    type_text(&mut harness, "/deleted-projects")?;
    enter(&mut harness)?;
    run(&mut harness, 2);
    {
        let state = harness.state(desk)?;
        assert!(!state.is_waiting(), "valid local slash command must not open an LLM turn");
        assert!(state.state().draft().is_empty(), "valid local slash command must clear the composer draft");
        assert!(
            state.thread.messages().iter().any(|msg| msg.text.rope().to_string().contains("No soft-deleted projects")),
            "valid /deleted-projects command must post its local notice"
        );
    }

    // 2. Unknown single-segment `/bogus` command lists every built-in command and preserves the draft.
    type_text(&mut harness, "/bogus")?;
    enter(&mut harness)?;
    run(&mut harness, 2);
    {
        let state = harness.state(desk)?;
        assert!(!state.is_waiting(), "unknown slash command must not start an LLM turn");
        assert_eq!(state.state().draft(), "/bogus", "unknown slash command must preserve the composer draft");
        let notice = state.thread.messages().last().expect("unknown command notice").text.rope().to_string();
        assert!(notice.contains("Unknown command `/bogus`"), "notice must name the unknown command, got: {notice}");
        for command in BUILTIN_SLASH_COMMANDS {
            assert!(
                notice.contains(command),
                "unknown command notice must list built-in command `{command}`, got: {notice}"
            );
        }
    }

    // 3. Message beginning with a path like `/Users/me/file.rs is broken` submits as a normal chat message.
    harness.tell(desk, &ColonyCommand::SelectAgent(ActiveAgent::None))?;
    run(&mut harness, 2);
    click_desk_node(&mut harness, desk, DeskNode::composer(ComposerNode::Prompt))?;
    type_text(&mut harness, "/Users/me/file.rs is broken")?;
    enter(&mut harness)?;
    run(&mut harness, 2);
    {
        let state = harness.state(desk)?;
        assert!(state.state().draft().is_empty(), "submitted path message must clear the composer draft");
        let user_messages: Vec<String> = state
            .thread
            .messages()
            .iter()
            .filter(|msg| msg.role == ChatRole::User)
            .map(|msg| msg.text.rope().to_string())
            .collect();
        assert_eq!(
            user_messages,
            vec![String::from("/Users/me/file.rs is broken")],
            "path-prefixed message must submit as a normal User message"
        );
        assert!(
            !state.thread.messages().iter().any(|msg| msg.text.rope().to_string().contains("Unknown command")),
            "path-prefixed message must not trigger an unknown command notice"
        );
    }

    Ok(())
}
