//! `UiSandbox` integration and 4-theme strict layout/contrast/overflow audit tests for Bloomery Desk's
//! Swarm Phase 2B surfaces: Center Swarm Topology Map, Right Swarm Tab (strict 2-row chrome), lazy
//! `DraftSwarmTab`, unified `#1161` `Lightbox` thumbnails, focused node inspectors, Advisor Suggestion Table,
//! and `Inspect Branch in Files` + `Diff vs. main` switcher (Bloomery ADR-0006 Phase 2B).

use super::{key, report_demo_stages};
use crate::tests::{Bench, desk_of, program, run};
use aethereal_actor::{ActorRef, Answered};
use aethereal_bloomery_desk::{
    Desk, DeskNode, DrawerTab, FilesPaneNode, RightPanelNode, SettingsModalNode, StageLens, SwarmPaneNode,
    SwarmStageNode, TitlebarNode,
};
use aethereal_bloomery_journal::{Append, Appended, Batch, Blob, Cause, GetHead, HeadIs, Journal, Ref};
use aethereal_bloomery_stage::{
    ReadStageSnapshot, StageBus, StageSwarmBoardPost, StageSwarmEdge, StageSwarmFork, StageSwarmNode,
    StageSwarmNodeKind, StageSwarmSnapshot, StageSwarmStage, StageSwarmStatus, StageSwarmSummary, StageSwarmSync,
    fence_summary,
};
use aethereal_bloomery_swarm::{
    EdgeCondition, EdgeId, InfoFence, NodeId, NodePhase, StageId, SuggestionCategory, SuggestionRecord,
    SuggestionStatus, SwarmBlueprint,
};
use aethereal_data::{Str, to_bytes};
use aethereal_substrate::harness::{Harness, Unheard};
use aethereal_ui::{InspectScreen, LayoutFindingKind, LayoutSeverity, SandboxAction, SandboxInput, ScreenInspected};
use aethereal_window::KeyEvent;

fn inspect(harness: &mut Harness<Bench>, desk: ActorRef<Desk>) -> Result<ScreenInspected, Unheard> {
    Ok(harness.state(desk)?.ui.inspect(&InspectScreen::default()))
}

fn send_sandbox(
    harness: &mut Harness<Bench>,
    desk: ActorRef<Desk>,
    action: SandboxAction,
) -> Result<aethereal_ui::SandboxInputApplied, Unheard> {
    let asked = harness.ask(desk, &SandboxInput { action })?;
    let Answered::Yes(applied) = harness.answer(asked)? else {
        return Err(Unheard::Program(String::from("SandboxInput unanswered")));
    };
    run(harness, 2);
    Ok(applied)
}

fn click_desk_node(harness: &mut Harness<Bench>, desk: ActorRef<Desk>, node: DeskNode) -> Result<(), Unheard> {
    let _ = send_sandbox(harness, desk, SandboxAction::ClickPath { path: node.path().format_str() })?;
    Ok(())
}

fn open_first_swarm_tab(harness: &mut Harness<Bench>, desk: ActorRef<Desk>) -> Result<(), Unheard> {
    click_desk_node(harness, desk, DeskNode::RightPanel(RightPanelNode::PanelTabSwarm))?;
    harness.settle();
    run(harness, 2);
    let report = inspect(harness, desk)?;
    let list_prefix = DeskNode::swarm(SwarmPaneNode::SwarmTabList).path().format_str();
    let tab_path = report
        .nodes
        .iter()
        .find(|node| node.interactive && !node.is_scroll && node.path.starts_with(list_prefix.as_str()))
        .expect("expected at least one Swarm run tab in SwarmTabList")
        .path
        .clone();
    let _ = send_sandbox(harness, desk, SandboxAction::ClickPath { path: tab_path })?;
    Ok(())
}

fn click_button_containing(
    harness: &mut Harness<Bench>,
    desk: ActorRef<Desk>,
    needle: &str,
) -> Result<aethereal_ui::SandboxInputApplied, Unheard> {
    let report = inspect(harness, desk)?;
    let button_path = report
        .nodes
        .iter()
        .filter(|node| node.interactive && !node.is_scroll && node.text.contains(needle))
        .max_by_key(|node| node.path.len())
        .unwrap_or_else(|| panic!("expected interactive button containing `{needle}`"))
        .path
        .clone();
    send_sandbox(harness, desk, SandboxAction::ClickPath { path: button_path })
}

fn assert_clean_audit(report: &ScreenInspected, label: &str) {
    let errors: Vec<_> = report.findings.iter().filter(|finding| finding.severity == LayoutSeverity::Error).collect();
    assert!(errors.is_empty(), "{label}: expected zero Screen::inspect errors, got: {errors:?}");
    let blends: Vec<_> =
        report.findings.iter().filter(|finding| finding.kind == LayoutFindingKind::PopupSurfaceBlend).collect();
    assert!(blends.is_empty(), "{label}: expected zero PopupSurfaceBlend findings, got: {blends:?}");
}

fn audit_all_four_themes(harness: &mut Harness<Bench>, desk: ActorRef<Desk>, label: &str) -> Result<(), Unheard> {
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
        assert_clean_audit(&report, &format!("{label} ({theme_name})"));
    }
    click_desk_node(harness, desk, DeskNode::Titlebar(TitlebarNode::PrefsBtn))?;
    click_desk_node(harness, desk, DeskNode::settings(SettingsModalNode::ThemeSumiBtn))?;
    key(
        harness,
        KeyEvent::KeyDown { code: Str::from_static("Escape"), key: Str::from_static("Escape"), repeat: false },
    )?;
    run(harness, 2);
    Ok(())
}

fn encode_test_png(width: u32, height: u32, rgba: [u8; 4]) -> Vec<u8> {
    fn crc32(data: &[u8]) -> u32 {
        let mut crc: u32 = 0xffff_ffff;
        for &byte in data {
            crc ^= u32::from(byte);
            for _ in 0..8 {
                if (crc & 1) != 0 {
                    crc = (crc >> 1) ^ 0xedb8_8320;
                } else {
                    crc >>= 1;
                }
            }
        }
        !crc
    }

    fn adler32(data: &[u8]) -> u32 {
        let mut s1: u32 = 1;
        let mut s2: u32 = 0;
        for &byte in data {
            s1 = (s1 + u32::from(byte)) % 65_521;
            s2 = (s2 + s1) % 65_521;
        }
        (s2 << 16) | s1
    }

    fn push_chunk(out: &mut Vec<u8>, kind: [u8; 4], data: &[u8]) {
        out.extend_from_slice(&(u32::try_from(data.len()).unwrap_or(0)).to_be_bytes());
        let start = out.len();
        out.extend_from_slice(&kind);
        out.extend_from_slice(data);
        let crc = crc32(&out[start..]);
        out.extend_from_slice(&crc.to_be_bytes());
    }

    let mut row = Vec::with_capacity(1 + usize::try_from(width).unwrap_or(0) * 4);
    row.push(0);
    for _ in 0..width {
        row.extend_from_slice(&rgba);
    }
    let mut raw = Vec::with_capacity(row.len() * usize::try_from(height).unwrap_or(0));
    for _ in 0..height {
        raw.extend_from_slice(&row);
    }
    let len16 = u16::try_from(raw.len()).unwrap_or(0);
    let mut zlib = Vec::new();
    zlib.push(0x78);
    zlib.push(0x01);
    zlib.push(0x01);
    zlib.extend_from_slice(&len16.to_le_bytes());
    zlib.extend_from_slice(&(!len16).to_le_bytes());
    zlib.extend_from_slice(&raw);
    zlib.extend_from_slice(&adler32(&raw).to_be_bytes());

    let mut ihdr = Vec::with_capacity(13);
    ihdr.extend_from_slice(&width.to_be_bytes());
    ihdr.extend_from_slice(&height.to_be_bytes());
    ihdr.push(8);
    ihdr.push(6);
    ihdr.push(0);
    ihdr.push(0);
    ihdr.push(0);

    let mut png = Vec::new();
    png.extend_from_slice(b"\x89PNG\r\n\x1a\n");
    push_chunk(&mut png, *b"IHDR", &ihdr);
    push_chunk(&mut png, *b"IDAT", &zlib);
    push_chunk(&mut png, *b"IEND", &[]);
    png
}

fn stage_swarm_png(harness: &mut Harness<Bench>, rgba: [u8; 4]) -> Result<Ref<Blob>, Unheard> {
    let journal = harness.root::<Journal>();
    let head_ask = harness.ask(journal, &GetHead)?;
    harness.settle();
    let Answered::Yes(HeadIs { head }) = harness.answer(head_ask)? else {
        return Err(Unheard::Program(String::from("GetHead unanswered")));
    };
    let mut batch = Batch::new();
    let blob = batch.stage(&Blob(encode_test_png(32, 24, rgba)))?;
    let post = StageSwarmBoardPost {
        seq: 1,
        author: Str::from_static("worker-render"),
        kind: Str::from_static("artifact"),
        body: Str::from_static("staged preview png"),
        image_blob: Some(blob),
        artifact_digests: vec![blob.digest()],
    };
    batch.event(&post, Cause::Seed).map_err(|why| Unheard::Program(format!("{why}")))?;
    let bytes = harness.put(to_bytes(&batch)?)?;
    let append_ask = harness.ask(journal, &Append { expect_head: head, batch: bytes })?;
    harness.settle();
    let Answered::Yes(Appended::Committed { .. }) = harness.answer(append_ask)? else {
        return Err(Unheard::Program(String::from("PNG batch did not commit")));
    };
    Ok(blob)
}

#[allow(clippy::too_many_lines, reason = "fixture builds 4 sample StageSwarmNode cards")]
fn sample_swarm_nodes(stage_png: Ref<Blob>) -> Vec<StageSwarmNode> {
    let s1 = StageId::from_static("stage-authoring");
    let s2 = StageId::from_static("stage-gate");
    let s3 = StageId::from_static("stage-watch");

    vec![
        StageSwarmNode {
            id: NodeId::from_static("oracle"),
            stage_id: s1.clone(),
            title: Str::from_static("Locked Oracle"),
            kind: StageSwarmNodeKind::Oracle,
            phase: NodePhase::Done,
            branch: None,
            target_slice: Str::empty(),
            provider: Str::empty(),
            model: Str::empty(),
            effort: Str::empty(),
            fence_label: Str::empty(),
            critique_title: Str::empty(),
            critique_checklist: Vec::new(),
            last_verdict: Str::empty(),
            last_summary: Str::from_static("Budgets pinned"),
            oracles: vec![
                Str::from_static("frame_budget_millis = 1.0"),
                Str::from_static("Zero Screen::inspect findings across 4 themes"),
            ],
            turns_run: 0,
            rework_count: 0,
            artifact_digests: Vec::new(),
            visual_rounds: Vec::new(),
            transport_label: Str::from_static("Local · agy"),
            is_remote_transport: false,
            tool_calls_count: 0,
            active_tool: Str::empty(),
            recent_activity: Vec::new(),
        },
        StageSwarmNode {
            id: NodeId::from_static("worker-render"),
            stage_id: s1,
            title: Str::from_static("Render Worker"),
            kind: StageSwarmNodeKind::Worker,
            phase: NodePhase::Working,
            branch: Some(aethereal_bloomery_journal::HeadRef::SwarmWorker {
                run: aethereal_bloomery_journal::SwarmRunId::new(1),
                lane: Str::from_static("worker"),
            }),
            target_slice: Str::from_static("src/renderer"),
            provider: Str::from_static("agy"),
            model: Str::from_static("pro"),
            effort: Str::from_static("high"),
            fence_label: fence_summary(InfoFence::ScopedWorker),
            critique_title: Str::empty(),
            critique_checklist: Vec::new(),
            last_verdict: Str::empty(),
            last_summary: Str::from_static("Committed branch/swarm-1-worker"),
            oracles: Vec::new(),
            turns_run: 4,
            rework_count: 1,
            artifact_digests: vec![stage_png.digest()],
            visual_rounds: Vec::new(),
            transport_label: Str::from_static("Local · agy"),
            is_remote_transport: false,
            tool_calls_count: 0,
            active_tool: Str::empty(),
            recent_activity: Vec::new(),
        },
        StageSwarmNode {
            id: NodeId::from_static("gate-code"),
            stage_id: s2,
            title: Str::from_static("Adversarial Code Reviewer"),
            kind: StageSwarmNodeKind::ExpertGate,
            phase: NodePhase::Done,
            branch: None,
            target_slice: Str::empty(),
            provider: Str::from_static("agy"),
            model: Str::from_static("default"),
            effort: Str::from_static("high"),
            fence_label: fence_summary(InfoFence::CodeReadOnly),
            critique_title: Str::from_static("Adversarial Code & Build Reviewer"),
            critique_checklist: vec![
                Str::from_static("Reproduce tests independently via read-only tools."),
                Str::from_static("Confirm zero wasm32 regressions."),
            ],
            last_verdict: Str::from_static("Rework"),
            last_summary: Str::from_static("Rework: tighten shader clamp"),
            oracles: Vec::new(),
            turns_run: 2,
            rework_count: 0,
            artifact_digests: Vec::new(),
            visual_rounds: Vec::new(),
            transport_label: Str::from_static("Local · agy"),
            is_remote_transport: false,
            tool_calls_count: 0,
            active_tool: Str::empty(),
            recent_activity: Vec::new(),
        },
        StageSwarmNode {
            id: NodeId::from_static("watcher-advisor"),
            stage_id: s3,
            title: Str::from_static("Code Advisor Watcher"),
            kind: StageSwarmNodeKind::Watcher,
            phase: NodePhase::Idle,
            branch: None,
            target_slice: Str::empty(),
            provider: Str::from_static("agy"),
            model: Str::from_static("flash"),
            effort: Str::from_static("low"),
            fence_label: fence_summary(InfoFence::ReadOnlyWatcher),
            critique_title: Str::from_static("Code Advisor Watchers"),
            critique_checklist: vec![Str::from_static("Flag allocations in hot paths.")],
            last_verdict: Str::empty(),
            last_summary: Str::from_static("2 open hygiene suggestions"),
            oracles: Vec::new(),
            turns_run: 1,
            rework_count: 0,
            artifact_digests: Vec::new(),
            visual_rounds: Vec::new(),
            transport_label: Str::from_static("Local · agy"),
            is_remote_transport: false,
            tool_calls_count: 0,
            active_tool: Str::empty(),
            recent_activity: Vec::new(),
        },
    ]
}

fn sample_swarm_suggestions() -> Vec<SuggestionRecord> {
    let run = aethereal_bloomery_journal::SwarmRunId::new(1);
    vec![
        SuggestionRecord {
            suggestion_id: aethereal_bloomery_swarm::SuggestionId::new(run, 1),
            category: SuggestionCategory::Perf,
            dedupe_key: Str::from_static("cache-atlas"),
            title: Str::from_static("Reuse glyph atlas scratch buffer"),
            location: Str::from_static("src/atlas.rs:88"),
            rationale: Str::from_static("Avoids per-upload temporary Vec"),
            status: SuggestionStatus::Open,
        },
        SuggestionRecord {
            suggestion_id: aethereal_bloomery_swarm::SuggestionId::new(run, 2),
            category: SuggestionCategory::Simplify,
            dedupe_key: Str::from_static("merge-branches"),
            title: Str::from_static("Collapse duplicate clamp helper"),
            location: Str::from_static("src/color.rs:41"),
            rationale: Str::from_static("Reduces branch duplication"),
            status: SuggestionStatus::Open,
        },
    ]
}

fn sample_active_swarm(
    project: aethereal_bloomery_journal::ProjectId,
    stage_png: Ref<Blob>,
    board_png: Ref<Blob>,
) -> StageSwarmSummary {
    let n_oracle = NodeId::from_static("oracle");
    let n_worker = NodeId::from_static("worker-render");
    let n_gate = NodeId::from_static("gate-code");

    StageSwarmSummary {
        run_id: aethereal_bloomery_journal::SwarmRunId::new(1),
        stage: aethereal_bloomery_journal::StageId::Project(project),
        title: Str::from_static("Swarm 1"),
        goal: Str::from_static("Optimize studio renderer and enforce zero regressions"),
        blueprint: SwarmBlueprint::Foundry,
        graph_version: 2,
        status: StageSwarmStatus::Running,
        pause_reason: Str::empty(),
        archived: false,
        total_turns: 6,
        rework_rounds: 1,
        max_rework_rounds: 4,
        stages: vec![
            StageSwarmStage {
                id: StageId::from_static("stage-authoring"),
                title: Str::from_static("Authoring"),
                order: 0,
                status: Str::from_static("working"),
                branch: Some(aethereal_bloomery_journal::HeadRef::SwarmWorker {
                    run: aethereal_bloomery_journal::SwarmRunId::new(1),
                    lane: Str::from_static("worker"),
                }),
                summary: Str::from_static("Produced branch/swarm-1-worker with 2 updated shaders."),
                rework_rounds: 1,
                artifact_digests: vec![stage_png.digest()],
                review_card: None,
            },
            StageSwarmStage {
                id: StageId::from_static("stage-gate"),
                title: Str::from_static("Expert Gates"),
                order: 1,
                status: Str::from_static("rework"),
                branch: None,
                summary: Str::from_static("Adversarial reviewer flagged one clippy warning."),
                rework_rounds: 1,
                artifact_digests: Vec::new(),
                review_card: None,
            },
            StageSwarmStage {
                id: StageId::from_static("stage-watch"),
                title: Str::from_static("Watchers"),
                order: 2,
                status: Str::from_static("idle"),
                branch: None,
                summary: Str::from_static("Background read-only hygiene advisor active."),
                rework_rounds: 0,
                artifact_digests: Vec::new(),
                review_card: None,
            },
        ],
        nodes: sample_swarm_nodes(stage_png),
        edges: vec![
            StageSwarmEdge {
                id: EdgeId::from_static("e1"),
                from: n_oracle,
                to: n_worker.clone(),
                condition: EdgeCondition::Always,
            },
            StageSwarmEdge {
                id: EdgeId::from_static("e2"),
                from: n_worker,
                to: n_gate,
                condition: EdgeCondition::Always,
            },
        ],
        board: vec![StageSwarmBoardPost {
            seq: 1,
            author: Str::from_static("worker-render"),
            kind: Str::from_static("handoff"),
            body: Str::from_static("Uploaded round 1 wireframe capture for blind gate inspection."),
            image_blob: Some(board_png),
            artifact_digests: vec![board_png.digest()],
        }],
        suggestions: sample_swarm_suggestions(),
        active_forks: vec![StageSwarmFork {
            fork_id: aethereal_bloomery_swarm::TasteForkId::new(NodeId::from_static("gate-code"), 1),
            gate_id: NodeId::from_static("gate-code"),
            prompt: Str::from_static("Prefer crisp pixel outline or soft anti-aliased edge?"),
            options: vec![Str::from_static("Crisp Outline"), Str::from_static("Soft Edge")],
            artifact_digests: Vec::new(),
            review_card: None,
        }],
        visual_rounds: Vec::new(),
        review_card: None,
        pinned_mounts: Vec::new(),
    }
}

#[test]
fn desk_swarm_lazy_draft_previews_blueprints_with_zero_sessions_until_launch() -> Result<(), Unheard> {
    // Catches lazy DraftSwarmTab prematurely allocating runs on `+`, failing to update Center Topology Map preview
    // across starter blueprints, or producing layout/contrast findings across any of the 4 workbench themes.
    let mut harness = program()?;
    report_demo_stages(&mut harness)?;
    let desk = desk_of(&mut harness)?;
    let bus = harness.root::<StageBus>();

    // Open Right Swarm tab -> Archived (0) stays visible disabled, click `+` to open lazy DraftSwarmTab.
    click_desk_node(&mut harness, desk, DeskNode::RightPanel(RightPanelNode::PanelTabSwarm))?;
    assert_eq!(harness.state(desk)?.drawer_tab, DrawerTab::Swarm);
    let empty_report = inspect(&mut harness, desk)?;
    assert!(
        empty_report.nodes.iter().any(|n| n.text.contains("Archived (0)")),
        "Persistent Archived (0) control must remain visible when count is 0",
    );

    click_desk_node(&mut harness, desk, DeskNode::swarm(SwarmPaneNode::SwarmNewDraftBtn))?;
    assert!(harness.state(desk)?.is_swarm_draft_selected(), "Clicking + must open lazy DraftSwarmTab");
    assert_eq!(harness.state(desk)?.active_lens, StageLens::Swarm, "Clicking + must show Center Swarm preview");

    // Verify StageBus still has ZERO runs/sessions before clicking Launch.
    let ask = harness.ask(bus, &ReadStageSnapshot)?;
    harness.settle();
    let Answered::Yes(snap) = harness.answer(ask)? else {
        return Err(Unheard::Program(String::from("ReadStageSnapshot unanswered")));
    };
    assert!(snap.swarm.runs.is_empty(), "DraftSwarmTab must allocate zero runs/sessions until Launch");

    // Switch blueprint segment from Foundry -> Council and verify Center Topology Map updates cleanly across 4 themes.
    let _ = click_button_containing(&mut harness, desk, "Council")?;
    let council_report = inspect(&mut harness, desk)?;
    assert!(
        council_report.nodes.iter().any(|n| n.text.contains("Council Preview")),
        "Center Swarm control pill must live-preview selected Council blueprint",
    );
    audit_all_four_themes(&mut harness, desk, "Swarm DraftSwarmTab Council preview")?;

    // Click Launch -> creates a real run in StageBus!
    click_desk_node(&mut harness, desk, DeskNode::swarm(SwarmPaneNode::SwarmLaunchBtn))?;
    harness.settle();
    run(&mut harness, 3);
    let ask_after = harness.ask(bus, &ReadStageSnapshot)?;
    harness.settle();
    let Answered::Yes(snap_after) = harness.answer(ask_after)? else {
        return Err(Unheard::Program(String::from("ReadStageSnapshot unanswered")));
    };
    assert_eq!(snap_after.swarm.runs.len(), 1, "Clicking Launch must start a real swarm run on StageBus");
    assert!(harness.state(desk)?.has_active_real_swarm(), "Desk must focus the launched swarm run");
    audit_all_four_themes(&mut harness, desk, "Swarm after Launch")
}

#[test]
fn desk_swarm_topology_board_lightbox_inspectors_and_files_branch_jump_audit_cleanly() -> Result<(), Unheard> {
    // Catches regressions in Center Swarm Topology Map, unified Lightbox thumbnail zoom, focused Worker/ExpertGate/
    // Watcher inspectors, Advisor Suggestion Table, `<- Board` crumb, Projects sidebar badge, and `Inspect Branch in
    // Files` + `Diff vs. main` across all 4 workbench themes (`Sumi`, `Obsidian`, `Kuro`, `Washi`).
    let mut harness = program()?;
    report_demo_stages(&mut harness)?;
    let desk = desk_of(&mut harness)?;
    let bus = harness.root::<StageBus>();

    let stage_png = stage_swarm_png(&mut harness, [90, 180, 140, 255])?;
    let board_png = stage_swarm_png(&mut harness, [210, 120, 90, 255])?;
    let active_project =
        harness.state(desk)?.active_stage_id().project().unwrap_or(aethereal_bloomery_journal::ProjectId::new(1));
    let run_summary = sample_active_swarm(active_project, stage_png, board_png);
    harness.tell(
        bus,
        &StageSwarmSync { snapshot: StageSwarmSnapshot { runs: vec![run_summary], artifact_requests: Vec::new() } },
    )?;
    run(&mut harness, 3);

    // 1. Open Center Swarm lens & Right Swarm tab -> verify Projects Sidebar badge + default Board feed + thumbnails.
    if !harness.state(desk)?.projects_sidebar_open {
        click_desk_node(&mut harness, desk, DeskNode::Titlebar(TitlebarNode::ProjectsSidebarBtn))?;
    }
    open_first_swarm_tab(&mut harness, desk)?;
    harness.settle();
    run(&mut harness, 3);

    assert_eq!(harness.state(desk)?.active_lens, StageLens::Swarm);
    assert_eq!(harness.state(desk)?.drawer_tab, DrawerTab::Swarm);
    assert!(harness.state(desk)?.is_swarm_board_view(), "Swarm tab must default to Stage Outcomes + Board feed");

    let board_report = inspect(&mut harness, desk)?;
    assert!(
        board_report.nodes.iter().any(|n| n.text.contains("● 1")),
        "Left Projects Sidebar must display quiet active-swarm badge",
    );
    assert!(
        board_report.nodes.iter().any(|n| n.text.contains("Uploaded round 1 wireframe capture")),
        "Swarm Board feed must render chronological board posts",
    );
    audit_all_four_themes(&mut harness, desk, "Swarm Center Topology + Board feed")?;

    // 2. Click Board PNG thumbnail -> opens Desk's unified `#1161` Lightbox across all 4 themes, then Escape closes.
    let stage_cards = harness.state(desk)?.swarm_stage_cards();
    assert!(stage_cards[0].thumb_ready, "Stage outcome PNG must load on demand from Journal");
    let stage_list_prefix = DeskNode::swarm(SwarmPaneNode::SwarmStageOutcomesList).path().format_str();
    let board_list_prefix = DeskNode::swarm(SwarmPaneNode::SwarmBoardList).path().format_str();
    let thumb_path = board_report
        .nodes
        .iter()
        .find(|n| n.interactive && n.path.starts_with(stage_list_prefix.as_str()) && n.text.is_empty())
        .or_else(|| board_report.nodes.iter().find(|n| n.interactive && n.path.starts_with(board_list_prefix.as_str())))
        .expect("expected clickable Swarm thumbnail button")
        .path
        .clone();
    let _ = send_sandbox(&mut harness, desk, SandboxAction::ClickPath { path: thumb_path })?;
    assert!(harness.state(desk)?.review_lightbox.is_open(), "Clicking Swarm thumbnail must open unified Lightbox");
    assert_clean_audit(&inspect(&mut harness, desk)?, "Swarm unified Lightbox open");
    key(
        &mut harness,
        KeyEvent::KeyDown { code: Str::from_static("Escape"), key: Str::from_static("Escape"), repeat: false },
    )?;
    run(&mut harness, 2);
    assert!(!harness.state(desk)?.review_lightbox.is_open(), "Escape must close unified Lightbox");

    verify_focused_inspectors_and_files_jump(&mut harness, desk)
}

fn verify_focused_inspectors_and_files_jump(harness: &mut Harness<Bench>, desk: ActorRef<Desk>) -> Result<(), Unheard> {
    // 3. Click Worker node -> focused Worker inspector (branch + MCP fence + Provider/Model/Effort + `<- Board`).
    let _ = click_button_containing(harness, desk, "Render Worker")?;
    assert!(harness.state(desk)?.is_swarm_focused_view(), "Clicking Worker node must open focused inspector");
    let worker_report = inspect(harness, desk)?;
    assert!(
        worker_report.nodes.iter().any(|n| n.text.contains("ScopedWorker")),
        "Focused Worker inspector must show MCP role fence summary",
    );
    audit_all_four_themes(harness, desk, "Swarm focused Worker inspector")?;

    // 4. Click ExpertGate node -> CritiqueCard verdict + checklist.
    let _ = click_button_containing(harness, desk, "Adversarial Code Reviewer")?;
    let gate_report = inspect(harness, desk)?;
    assert!(
        gate_report.nodes.iter().any(|n| n.text.contains("CRITIQUE CARD")),
        "Focused ExpertGate inspector must show CritiqueCard section",
    );
    audit_all_four_themes(harness, desk, "Swarm focused ExpertGate inspector")?;

    // 5. Click Watcher node -> Advisor Suggestion Table (`Dismissed (0)` -> Dismiss -> `Dismissed (1)`), then `<- Board`.
    let _ = click_button_containing(harness, desk, "Code Advisor Watcher")?;
    let watcher_report = inspect(harness, desk)?;
    assert!(
        watcher_report.nodes.iter().any(|n| n.text.contains("Dismissed (0)")),
        "Watcher Advisor Table must show Dismissed (0) segment",
    );
    let _ = click_button_containing(harness, desk, "Dismiss")?;
    harness.settle();
    run(harness, 3);
    let after_dismiss = inspect(harness, desk)?;
    assert!(
        after_dismiss.nodes.iter().any(|n| n.text.contains("Dismissed (1)")),
        "Dismissing suggestion must update counter to Dismissed (1)",
    );
    audit_all_four_themes(harness, desk, "Swarm focused Watcher Advisor table")?;

    click_desk_node(harness, desk, DeskNode::swarm(SwarmPaneNode::SwarmBackToBoardBtn))?;
    assert!(harness.state(desk)?.is_swarm_board_view(), "<- Board crumb must return to Board feed");

    // 6. Click `Inspect Branch in Files` -> jumps directly to Files tab pinned to `branch/swarm-1-worker` with
    //    `Diff vs. main` active!
    let _ = click_button_containing(harness, desk, "Inspect Branch in Files")?;
    assert_eq!(harness.state(desk)?.drawer_tab, DrawerTab::Files, "Inspect Branch must jump to Files tab");
    assert_eq!(
        harness.state(desk)?.file_branch_label().as_str(),
        "branch/swarm-1-worker",
        "Files tab must pin to the isolated swarm branch",
    );
    assert!(harness.state(desk)?.file_diff_vs_main_active(), "Diff vs. main must activate for isolated swarm branch");
    let files_report = inspect(harness, desk)?;
    assert!(
        files_report
            .nodes
            .iter()
            .any(|n| n.path == DeskNode::files(FilesPaneNode::FilesModeSegment).path().format_str()),
        "Files header must render Tree | Search | Changed segmented control",
    );
    audit_all_four_themes(harness, desk, "Files tab pinned to swarm branch with Diff vs. main")?;

    // 7. Also verify Center Swarm pause/stop pill stays interactive and audits cleanly.
    click_desk_node(harness, desk, DeskNode::swarm_stage(SwarmStageNode::SwarmPauseBtn))?;
    harness.settle();
    run(harness, 2);
    assert_eq!(harness.state(desk)?.swarm_pause_btn_label(), "Resume", "Pause must flip pill button to Resume");
    Ok(())
}

fn submit_desk_atelier_round(
    state: &mut aethereal_bloomery_swarm::SwarmState,
    label: &str,
    tris: &'static str,
    millis: &'static str,
    digest: aethereal_data::Digest,
) {
    use aethereal_bloomery_journal::{HeadRef, SwarmRunId};
    use aethereal_bloomery_swarm::{MetricReadout, SwarmEvent, SwarmNodeTransitioned, advance};
    let run = SwarmRunId::new(77);
    let _ = advance(
        state,
        &SwarmEvent::NodeTransitioned(SwarmNodeTransitioned {
            run_id: run,
            node_id: NodeId::from_static("lookdev-lane"),
            phase: NodePhase::Done,
            branch: Some(HeadRef::SwarmWorker { run, lane: Str::from_static("lookdev") }),
            summary: Str::copy_str(label),
            metrics: vec![
                MetricReadout::lower_is_better(
                    Str::from_static("triangles"),
                    Str::from_static("tris"),
                    Str::from_static(tris),
                ),
                MetricReadout::lower_is_better(
                    Str::from_static("frame_millis"),
                    Str::from_static("millis"),
                    Str::from_static(millis),
                ),
            ],
            artifact_digests: vec![digest],
        }),
    );
}

fn build_visual_gatekeeping_atelier_summary(
    harness: &mut Harness<Bench>,
    active_project: aethereal_bloomery_journal::ProjectId,
) -> Result<StageSwarmSummary, Unheard> {
    use aethereal_bloomery_stage::project_swarm_state;
    use aethereal_bloomery_swarm::{
        MustFixItem, OracleRef, PanelVerdict, SwarmEvent, SwarmRunStarted, SwarmState, SwarmTasteForkRaised,
        SwarmVerdictRecorded, VerdictKind, advance, atelier,
    };

    let oracle_png = stage_swarm_png(harness, [82, 118, 210, 255])?;
    let r1_png = stage_swarm_png(harness, [205, 88, 72, 255])?;
    let r2_png = stage_swarm_png(harness, [72, 188, 126, 255])?;
    let graph = atelier(
        Str::from_static("assets/hero"),
        vec![
            OracleRef::pinned(
                Str::from_static("refs/hero_canon.png"),
                aethereal_bloomery_journal::ProjectId::new(90),
                oracle_png.digest(),
            ),
            OracleRef::with_threshold(
                Str::from_static("Triangles <= 260000"),
                aethereal_bloomery_swarm::OracleThreshold::max(
                    Str::from_static("triangles"),
                    Str::from_static("Triangles"),
                    Str::from_static("tris"),
                    260_000_000_000,
                    Str::from_static("260000"),
                ),
            ),
            OracleRef::with_threshold(
                Str::from_static("Frame Time <= 1.0 millis"),
                aethereal_bloomery_swarm::OracleThreshold::max(
                    Str::from_static("frame_millis"),
                    Str::from_static("Frame Time"),
                    Str::from_static("millis"),
                    1_000_000,
                    Str::from_static("1.0"),
                ),
            ),
        ],
    );
    let mut state = SwarmState::new(graph.clone());
    let _ = advance(
        &mut state,
        &SwarmEvent::RunStarted(SwarmRunStarted {
            run_id: aethereal_bloomery_journal::SwarmRunId::new(77),
            stage: aethereal_bloomery_journal::StageId::Project(active_project),
            goal: Str::from_static("Hero portrait visual gatekeeping"),
            graph,
        }),
    );
    submit_desk_atelier_round(&mut state, "Round 1 render", "274000", "1.15", r1_png.digest());
    let record_verdict = |state: &mut SwarmState, verdict: PanelVerdict| {
        let _ = advance(
            state,
            &SwarmEvent::VerdictRecorded(SwarmVerdictRecorded {
                run_id: aethereal_bloomery_journal::SwarmRunId::new(77),
                gate_id: NodeId::from_static("blind-visual-panel"),
                verdict,
            }),
        );
    };
    record_verdict(
        &mut state,
        PanelVerdict {
            kind: VerdictKind::Rework,
            pass_votes: 0,
            rework_votes: 3,
            taste_fork_votes: 0,
            must_fix: vec![MustFixItem {
                location: Str::from_static("view:three-quarter"),
                observable_defect: Str::from_static("Jawline cast shadow too faint"),
                concrete_fix_target: Str::from_static("Deepen chin AO by 15%"),
            }],
            do_not_regress: vec![Str::from_static("Eye binocular convergence")],
        },
    );
    submit_desk_atelier_round(&mut state, "Round 2 render", "248000", "0.82", r2_png.digest());
    record_verdict(
        &mut state,
        PanelVerdict {
            kind: VerdictKind::TasteFork,
            pass_votes: 2,
            rework_votes: 0,
            taste_fork_votes: 1,
            must_fix: Vec::new(),
            do_not_regress: vec![Str::from_static("Eye binocular convergence")],
        },
    );
    let _ = advance(
        &mut state,
        &SwarmEvent::TasteForkRaised(SwarmTasteForkRaised {
            run_id: aethereal_bloomery_journal::SwarmRunId::new(77),
            fork_id: aethereal_bloomery_swarm::TasteForkId::new(NodeId::from_static("blind-visual-panel"), 1),
            gate_id: NodeId::from_static("blind-visual-panel"),
            prompt: Str::from_static("Warm sunset rim light vs. neutral studio key?"),
            options: vec![Str::from_static("Approve Warm Rim"), Str::from_static("Request Cool Pass")],
            artifact_digests: vec![r2_png.digest()],
        }),
    );
    Ok(project_swarm_state(&state, Str::from_static("Atelier Lookdev"), false))
}

#[test]
fn desk_swarm_visual_gatekeeping_node_thumbnails_lightbox_rounds_and_center_visual_review_across_four_themes()
-> Result<(), Unheard> {
    // Catches missing inline node thumbnails on Oracle/Worker/VisualGate Topology Map nodes, broken multi-round
    // Lightbox stepping (Oracle -> R1 -> R2) when clicking a node thumbnail, broken `Open Visual Review` handoff to
    // Desk's Center Review surface (`DomainReviewCard` with Before/After sheets, Oracle metric deltas, blind panel
    // CritiqueCard verdicts, and Approve & Advance -> SwarmDirector), or any layout/contrast error across all 4
    // WorkbenchThemes (`Sumi`, `Obsidian`, `Kuro`, `Washi`).
    use aethereal_bloomery_desk::ReviewStageNode;

    let mut harness = program()?;
    report_demo_stages(&mut harness)?;
    let desk = desk_of(&mut harness)?;
    let bus = harness.root::<StageBus>();
    let active_project =
        harness.state(desk)?.active_stage_id().project().unwrap_or(aethereal_bloomery_journal::ProjectId::new(1));
    let summary = build_visual_gatekeeping_atelier_summary(&mut harness, active_project)?;
    harness.tell(
        bus,
        &StageSwarmSync { snapshot: StageSwarmSnapshot { runs: vec![summary], artifact_requests: Vec::new() } },
    )?;
    harness.settle();
    run(&mut harness, 2);

    open_first_swarm_tab(&mut harness, desk)?;
    harness.settle();
    run(&mut harness, 4);

    // 1. Verify inline node thumbnails appear on Topology Map (Oracle, Worker, VisualGate) and audit all 4 themes.
    let map_report = inspect(&mut harness, desk)?;
    let topo_prefix = DeskNode::swarm_stage(SwarmStageNode::SwarmTopologyFlow).path().format_str();
    let inline_thumb_buttons: Vec<_> = map_report
        .nodes
        .iter()
        .filter(|n| n.interactive && n.path.starts_with(topo_prefix.as_str()) && n.text.contains("Inspect"))
        .collect();
    assert!(
        inline_thumb_buttons.len() >= 3,
        "expected inline node thumbnails on Oracle, Worker, and VisualGate nodes, found {}",
        inline_thumb_buttons.len()
    );
    audit_all_four_themes(&mut harness, desk, "Swarm Topology Map with inline node thumbnails")?;

    // 2. Click an inline node thumbnail on the Topology Map -> opens unified #1161 Lightbox with multi-round deck.
    let thumb_path = inline_thumb_buttons[1].path.clone();
    let _ = send_sandbox(&mut harness, desk, SandboxAction::ClickPath { path: thumb_path })?;
    let lb_state = harness.state(desk)?.review_lightbox_state();
    assert!(lb_state.open, "Clicking Topology Map inline node thumbnail must open unified Lightbox");
    assert!(lb_state.items.len() >= 3, "Lightbox must load Oracle + R1 + R2 rounds for scrubbing");
    let start_idx = lb_state.active_index;
    key(
        &mut harness,
        KeyEvent::KeyDown { code: Str::from_static("ArrowLeft"), key: Str::from_static("ArrowLeft"), repeat: false },
    )?;
    run(&mut harness, 2);
    assert_ne!(
        harness.state(desk)?.review_lightbox_state().active_index,
        start_idx,
        "ArrowLeft must step to prior round"
    );
    key(
        &mut harness,
        KeyEvent::KeyDown { code: Str::from_static("Escape"), key: Str::from_static("Escape"), repeat: false },
    )?;
    run(&mut harness, 2);
    assert!(!harness.state(desk)?.review_lightbox_state().open, "Escape must close Lightbox");

    // 3. Click `Open Visual Review` on the waiting TasteFork card -> opens Desk Center Review (`StageLens::SwarmReview`)
    //    showing #1163 DomainReviewCard (Before/After sheets, Oracle metrics, blind panel CritiqueCard verdict).
    let fork_prefix = DeskNode::swarm(SwarmPaneNode::SwarmForksSection).path().format_str();
    let fork_review_path = map_report
        .nodes
        .iter()
        .find(|n| n.interactive && n.path.starts_with(fork_prefix.as_str()) && n.text.contains("Open Visual Review"))
        .expect("waiting TasteFork card must render Open Visual Review button")
        .path
        .clone();
    let _ = send_sandbox(&mut harness, desk, SandboxAction::ClickPath { path: fork_review_path })?;
    assert_eq!(harness.state(desk)?.active_lens(), StageLens::SwarmReview);
    let rev_report = inspect(&mut harness, desk)?;
    assert!(
        rev_report.nodes.iter().any(|n| n.text.contains("Reference vs. R2")),
        "Center Review shows Before/After comparison"
    );
    assert!(rev_report.nodes.iter().any(|n| n.text.contains("Triangles")), "Center Review shows Triangles metric");
    assert!(rev_report.nodes.iter().any(|n| n.text.contains("Frame Time")), "Center Review shows Frame Time metric");
    assert!(
        rev_report.nodes.iter().any(|n| n.text.contains("Portrait Autopsy Panel")),
        "Center Review shows blind panel CritiqueCard verdict"
    );
    audit_all_four_themes(&mut harness, desk, "Center Visual Review DomainReviewCard for Atelier TasteFork")?;

    // 4. Click a visual sheet inside Center Review -> opens unified #1161 Lightbox, then close with Escape.
    let _ = click_button_containing(&mut harness, desk, "Before")?;
    assert!(harness.state(desk)?.review_lightbox_state().open, "Clicking Before sheet must open unified Lightbox");
    key(
        &mut harness,
        KeyEvent::KeyDown { code: Str::from_static("Escape"), key: Str::from_static("Escape"), repeat: false },
    )?;
    run(&mut harness, 2);

    assert!(
        !harness.state(desk)?.review_lightbox_state().open,
        "Escape must close Review Lightbox before clicking Approve"
    );
    // 5. Click `Approve Warm Rim` inside Center Review -> answers TasteFork and returns to Swarm Topology Map.
    let approve_applied = send_sandbox(
        &mut harness,
        desk,
        SandboxAction::ClickPath {
            path: DeskNode::ReviewStage(ReviewStageNode::ReviewSwarmApproveBtn).path().format_str(),
        },
    )?;
    assert!(approve_applied.applied, "Approve button click must hit: {approve_applied:?}");
    harness.settle();
    run(&mut harness, 2);
    assert_eq!(harness.state(desk)?.active_lens(), StageLens::Swarm, "Approving TasteFork must return to Swarm lens");
    assert!(!harness.state(desk)?.has_swarm_forks(), "Approved TasteFork must clear from active forks");
    Ok(())
}

fn sample_federated_requests(
    active_project: aethereal_bloomery_journal::ProjectId,
    run_id: aethereal_bloomery_journal::SwarmRunId,
) -> Vec<aethereal_bloomery_stage::StageArtifactRequest> {
    use aethereal_bloomery_journal::{ProjectId, SwarmRunId};
    use aethereal_bloomery_stage::{StageArtifactRequest, StageArtifactRequestStatus};
    use aethereal_bloomery_swarm::ArtifactRequestId;

    let world_run = SwarmRunId::new(7);
    vec![
        StageArtifactRequest {
            request_id: ArtifactRequestId::new(world_run, 1),
            source_run_id: world_run,
            source_stage: aethereal_bloomery_journal::StageId::Project(ProjectId::new(50)),
            requesting_node: NodeId::from_static("builder"),
            target_project: active_project,
            specification: Str::from_static("Stone bell tower kit"),
            oracle_constraints: vec![Str::from_static("max_triangles = 120000")],
            mount_path: Some(Str::from_static("mounts/bell-tower")),
            status: StageArtifactRequestStatus::Pending,
            fulfillment_run_id: None,
            fulfilled_digest: None,
            source_head: None,
            decline_reason: None,
        },
        StageArtifactRequest {
            request_id: ArtifactRequestId::new(run_id, 2),
            source_run_id: run_id,
            source_stage: aethereal_bloomery_journal::StageId::Project(active_project),
            requesting_node: NodeId::from_static("builder"),
            target_project: ProjectId::new(51),
            specification: Str::from_static("Bell chime impulse pack"),
            oracle_constraints: Vec::new(),
            mount_path: Some(Str::from_static("mounts/bell-chime")),
            status: StageArtifactRequestStatus::Pending,
            fulfillment_run_id: None,
            fulfilled_digest: None,
            source_head: None,
            decline_reason: None,
        },
    ]
}

#[test]
fn desk_swarm_federated_artifact_requests_sidebar_badge_and_remote_acp_inspector_audit_all_four_themes()
-> Result<(), Unheard> {
    // Catches layout defects, 2-row chrome regressions, missing Projects sidebar inbound request badges, broken
    // Fulfill/Decline actions, or missing Remote ACP endpoint indicator across Sumi, Obsidian, Kuro, and Washi.
    use aethereal_bloomery_swarm::PinnedMount;

    let mut harness = program()?;
    report_demo_stages(&mut harness)?;
    let desk = desk_of(&mut harness)?;
    let bus = harness.root::<StageBus>();
    let active_project =
        harness.state(desk)?.active_stage_id().project().unwrap_or(aethereal_bloomery_journal::ProjectId::new(1));
    let stage_png = stage_swarm_png(&mut harness, [95, 165, 195, 255])?;
    let board_png = stage_swarm_png(&mut harness, [185, 130, 95, 255])?;

    let mut run_summary = sample_active_swarm(active_project, stage_png, board_png);
    if let Some(worker) = run_summary.nodes.iter_mut().find(|n| n.kind == StageSwarmNodeKind::Worker) {
        worker.is_remote_transport = true;
        worker.provider = Str::from_static("https://acp.example.invalid/v1/rpc");
        worker.transport_label =
            Str::from_static("Remote HTTP · https://acp.example.invalid/v1/rpc (secret: acp_token)");
    }
    run_summary.pinned_mounts.push(PinnedMount::tree(
        Str::from_static("mounts/wren"),
        aethereal_bloomery_journal::ProjectId::new(52),
        Some(Str::from_static("exports/wren")),
        aethereal_data::Digest::of(b"wren-sculpt-pinned"),
    ));
    let artifact_requests = sample_federated_requests(active_project, run_summary.run_id);

    harness
        .tell(bus, &StageSwarmSync { snapshot: StageSwarmSnapshot { runs: vec![run_summary], artifact_requests } })?;
    harness.settle();
    run(&mut harness, 2);

    if !harness.state(desk)?.projects_sidebar_open {
        click_desk_node(&mut harness, desk, DeskNode::Titlebar(TitlebarNode::ProjectsSidebarBtn))?;
    }
    open_first_swarm_tab(&mut harness, desk)?;
    harness.settle();
    run(&mut harness, 3);

    let badge = harness.state(desk)?.project_swarm_badge(aethereal_bloomery_journal::StageId::Project(active_project));
    assert!(badge.as_str().contains("● 1") && badge.as_str().contains("1 req"), "sidebar badge: {badge}");
    let report = inspect(&mut harness, desk)?;
    assert!(report.nodes.iter().any(|n| n.text.contains("ARTIFACT REQUESTS")));
    assert!(report.nodes.iter().any(|n| n.text.contains("Stone bell tower kit")));
    assert!(report.nodes.iter().any(|n| n.text.contains("Bell chime impulse pack")));
    audit_all_four_themes(&mut harness, desk, "Right Swarm Tab with inbound & outbound ArtifactRequests")?;

    let _ = click_button_containing(&mut harness, desk, "Fulfill")?;
    harness.settle();
    run(&mut harness, 2);
    assert!(
        !harness
            .state(desk)?
            .project_swarm_badge(aethereal_bloomery_journal::StageId::Project(active_project))
            .as_str()
            .contains("req")
    );

    let _ = click_button_containing(&mut harness, desk, "Render Worker")?;
    harness.settle();
    run(&mut harness, 2);
    assert!(harness.state(desk)?.swarm_focus_is_remote_transport());
    let focus_report = inspect(&mut harness, desk)?;
    assert!(focus_report.nodes.iter().any(|n| n.text.contains("REMOTE ACP")));
    assert!(focus_report.nodes.iter().any(|n| n.text.contains("acp.example.invalid")));
    audit_all_four_themes(&mut harness, desk, "Focused Node Inspector with REMOTE ACP endpoint badge")?;
    Ok(())
}

fn assert_draft_blueprints_and_horizontal_stages(draft_report: &ScreenInspected) {
    use aethereal_ui::NodeVisibility;

    for label in ["Foundry", "Council", "Atelier", "Crystallize"] {
        let btn = draft_report
            .nodes
            .iter()
            .filter(|node| node.interactive && node.text.as_str() == label)
            .max_by_key(|node| node.path.len())
            .unwrap_or_else(|| panic!("expected Draft blueprint button `{label}`"));
        assert_eq!(
            btn.visibility,
            NodeVisibility::Full,
            "Draft blueprint button `{label}` must not clip at 1440x900: rect={:?} visible={:?}",
            btn.rect,
            btn.visible
        );
        assert!(
            btn.rect.max.x <= btn.visible.max.x + 0.5,
            "Draft blueprint button `{label}` overflowed right edge: rect={:?} visible={:?}",
            btn.rect,
            btn.visible
        );
    }

    let stage1 = draft_report
        .nodes
        .iter()
        .find(|node| node.text.as_str() == "Stage 1: Architecture")
        .expect("Stage 1 heading in Foundry preview");
    let stage2 = draft_report
        .nodes
        .iter()
        .find(|node| node.text.as_str() == "Stage 2: Implementation")
        .expect("Stage 2 heading in Foundry preview");
    assert!(
        stage2.rect.min.x > stage1.rect.max.x,
        "Stage 2 must sit to the right of Stage 1 in horizontal pipeline: s1={:?} s2={:?}",
        stage1.rect,
        stage2.rect
    );
    assert!(
        (stage2.rect.min.y - stage1.rect.min.y).abs() < 1.0,
        "Stage 1 and Stage 2 must share the same horizontal row: s1={:?} s2={:?}",
        stage1.rect,
        stage2.rect
    );
}

#[test]
fn desk_swarm_horizontal_pipeline_unclipped_draft_blueprints_and_live_activity_audit_four_themes() -> Result<(), Unheard>
{
    // Catches vertical stage stacking in Center Topology Map, right-edge clipping on the Draft `Crystallize` blueprint
    // button at 1440x900, idle stage pills on running/failed nodes, and missing LIVE ACTIVITY & OUTPUT inspector rows.
    use aethereal_ui::{Resize, Viewport};

    let mut harness = program()?;
    report_demo_stages(&mut harness)?;
    let desk = desk_of(&mut harness)?;
    let bus = harness.root::<StageBus>();

    harness.tell(desk, &Resize { viewport: Viewport::window(1440, 900, 1.0) })?;
    harness.settle();
    run(&mut harness, 3);

    click_desk_node(&mut harness, desk, DeskNode::RightPanel(RightPanelNode::PanelTabSwarm))?;
    click_desk_node(&mut harness, desk, DeskNode::swarm(SwarmPaneNode::SwarmNewDraftBtn))?;
    harness.settle();
    run(&mut harness, 3);

    let draft_report = inspect(&mut harness, desk)?;
    assert_draft_blueprints_and_horizontal_stages(&draft_report);
    audit_all_four_themes(&mut harness, desk, "Swarm Draft blueprint bar & horizontal pipeline")?;

    let active_project =
        harness.state(desk)?.active_stage_id().project().unwrap_or(aethereal_bloomery_journal::ProjectId::new(1));
    let png_ref = stage_swarm_png(&mut harness, [64, 180, 120, 255])?;
    let mut run_summary = sample_active_swarm(active_project, png_ref, png_ref);
    run_summary.stages[0].status = Str::from_static("running");
    run_summary.stages[1].status = Str::from_static("failed");
    run_summary.nodes[1].phase = NodePhase::Working;
    run_summary.nodes[1].tool_calls_count = 5;
    run_summary.nodes[1].active_tool = Str::from_static("search_tree");
    run_summary.nodes[1].recent_activity =
        vec![Str::from_static("read_file · ok"), Str::from_static("search_tree · ok")];
    run_summary.nodes[1].last_summary = Str::from_static("Found 2 rendering seams.");
    run_summary.nodes[2].phase = NodePhase::Failed;
    run_summary.nodes[2].last_summary = Str::from_static("ACP child exited with code 1");

    harness.tell(
        bus,
        &StageSwarmSync { snapshot: StageSwarmSnapshot { runs: vec![run_summary], artifact_requests: Vec::new() } },
    )?;
    harness.settle();
    run(&mut harness, 3);
    click_desk_node(&mut harness, desk, DeskNode::swarm(SwarmPaneNode::SwarmDiscardDraftBtn))?;
    harness.settle();
    run(&mut harness, 3);

    let live_report = inspect(&mut harness, desk)?;
    assert!(
        live_report.nodes.iter().any(|n| n.text.contains("5 tools · search_tree")),
        "Running topology node must show live tool count and active tool",
    );
    assert!(
        live_report.nodes.iter().any(|n| n.text.as_str() == "failed"),
        "Faulted node and stage must display failed status",
    );

    let _ = click_button_containing(&mut harness, desk, "Render Worker")?;
    harness.settle();
    run(&mut harness, 3);
    let focus_report = inspect(&mut harness, desk)?;
    assert!(
        focus_report.nodes.iter().any(|n| n.text.contains("LIVE ACTIVITY & OUTPUT")),
        "Focused node inspector must render LIVE ACTIVITY & OUTPUT card",
    );
    assert!(
        focus_report.nodes.iter().any(|n| n.text.contains("read_file · ok")),
        "Focused node inspector must show recent settled tool steps",
    );
    assert!(
        focus_report.nodes.iter().any(|n| n.text.contains("Found 2 rendering seams.")),
        "Focused node inspector must show node output summary",
    );
    audit_all_four_themes(&mut harness, desk, "Swarm live activity card and failed stage rendering")?;
    Ok(())
}

fn build_council_analysis_state(
    active_project: aethereal_bloomery_journal::ProjectId,
) -> aethereal_bloomery_swarm::SwarmState {
    use aethereal_bloomery_swarm::{
        MustFixItem, NodeId, OracleRef, QuorumRule, SwarmEvent, SwarmRunStarted, SwarmState, SwarmVerdictRecorded,
        Verdict, VerdictKind, advance, aggregate_panel_verdicts, council,
    };

    let graph = council(vec![OracleRef::labeled(Str::from_static("ADR-0006"))]);
    let mut state = SwarmState::new(graph.clone());
    let _ = advance(
        &mut state,
        &SwarmEvent::RunStarted(SwarmRunStarted {
            run_id: aethereal_bloomery_journal::SwarmRunId::new(20),
            stage: aethereal_bloomery_journal::StageId::Project(active_project),
            goal: Str::from_static("Audit Round 2"),
            graph,
        }),
    );
    let analysis_panel = aggregate_panel_verdicts(
        QuorumRule::DiagnosticAnalysisOnly,
        &[Verdict {
            judge_id: Str::from_static("lens-1"),
            kind: VerdictKind::Analysis,
            summary: Str::from_static("Identified two seams"),
            must_fix: vec![MustFixItem {
                location: Str::from_static("review.rs"),
                observable_defect: Str::from_static("Analysis labeled as Needs Work"),
                concrete_fix_target: Str::from_static("Use CritiqueVerdict::Analysis"),
            }],
            do_not_regress: vec![Str::from_static("Visual cards keep Open Visual Review")],
        }],
    );
    let _ = advance(
        &mut state,
        &SwarmEvent::VerdictRecorded(SwarmVerdictRecorded {
            run_id: aethereal_bloomery_journal::SwarmRunId::new(20),
            gate_id: NodeId::from_static("read-only-lenses"),
            verdict: analysis_panel,
        }),
    );
    state
}

fn verify_projects_dot_tracks_only_active_other_stage_swarms(
    harness: &mut Harness<Bench>,
    desk: ActorRef<Desk>,
    state: &mut aethereal_bloomery_swarm::SwarmState,
    active_project: aethereal_bloomery_journal::ProjectId,
    other_project: aethereal_bloomery_journal::ProjectId,
) -> Result<(), Unheard> {
    use aethereal_bloomery_stage::{
        StageArtifactRequest, StageArtifactRequestStatus, StageSwarmStatus, project_swarm_state,
    };
    use aethereal_bloomery_swarm::{NodeId, SwarmEvent, SwarmRunCompleted, advance};

    let bus = harness.root::<StageBus>();
    let council_running = project_swarm_state(state, Str::from_static("Council · Round 2"), false);
    let mut other_running = council_running.clone();
    other_running.run_id = aethereal_bloomery_journal::SwarmRunId::new(21);
    other_running.stage = aethereal_bloomery_journal::StageId::Project(other_project);
    other_running.status = StageSwarmStatus::Running;

    harness.tell(
        bus,
        &StageSwarmSync {
            snapshot: StageSwarmSnapshot {
                runs: vec![council_running.clone(), other_running.clone()],
                artifact_requests: Vec::new(),
            },
        },
    )?;
    harness.settle();
    run(harness, 3);
    assert!(
        harness.state(desk)?.other_stage_has_activity(),
        "Projects activity dot must light up while another project has a Running swarm"
    );

    let _ = advance(
        state,
        &SwarmEvent::RunCompleted(SwarmRunCompleted {
            run_id: aethereal_bloomery_journal::SwarmRunId::new(20),
            summary: Str::from_static("Completed"),
        }),
    );
    let council_completed = project_swarm_state(state, Str::from_static("Council · Round 2"), false);
    let mut other_completed = other_running;
    other_completed.status = StageSwarmStatus::Completed;
    let mut other_archived = council_running;
    other_archived.run_id = aethereal_bloomery_journal::SwarmRunId::new(22);
    other_archived.stage = aethereal_bloomery_journal::StageId::Project(other_project);
    other_archived.archived = true;

    harness.tell(
        bus,
        &StageSwarmSync {
            snapshot: StageSwarmSnapshot {
                runs: vec![council_completed, other_completed.clone(), other_archived],
                artifact_requests: Vec::new(),
            },
        },
    )?;
    harness.settle();
    run(harness, 3);
    assert!(
        !harness.state(desk)?.other_stage_has_activity(),
        "Projects activity dot must clear once all swarms are Completed or Archived"
    );

    let pending_req = StageArtifactRequest {
        request_id: aethereal_bloomery_swarm::ArtifactRequestId::new(
            aethereal_bloomery_journal::SwarmRunId::new(20),
            1,
        ),
        source_run_id: aethereal_bloomery_journal::SwarmRunId::new(20),
        source_stage: aethereal_bloomery_journal::StageId::Project(active_project),
        requesting_node: NodeId::from_static("read-only-lenses"),
        target_project: other_project,
        specification: Str::from_static("Verify shader"),
        oracle_constraints: Vec::new(),
        mount_path: None,
        status: StageArtifactRequestStatus::Pending,
        fulfillment_run_id: None,
        fulfilled_digest: None,
        source_head: None,
        decline_reason: None,
    };
    harness.tell(
        bus,
        &StageSwarmSync {
            snapshot: StageSwarmSnapshot { runs: vec![other_completed], artifact_requests: vec![pending_req] },
        },
    )?;
    harness.settle();
    run(harness, 3);
    assert!(
        harness.state(desk)?.other_stage_has_activity(),
        "Projects activity dot must light up for a pending inbound ArtifactRequest in another project"
    );
    Ok(())
}

#[test]
fn desk_swarm_analysis_critique_labels_projects_dot_and_hairline_buttons_audit_four_themes() -> Result<(), Unheard> {
    // Catches text-only Council Analysis cards showing "Open Visual Review" / "Needs Work", catches the Projects
    // titlebar activity dot staying lit after all swarms complete or archive, and audits the quiet hairline button
    // outlines across all four workbench themes.
    use aethereal_bloomery_stage::{
        CritiqueVerdict, DomainReviewCard, ReviewCritique, ReviewDomain, project_swarm_state,
    };
    use aethereal_ui::{Resize, Viewport};

    let mut harness = program()?;
    report_demo_stages(&mut harness)?;
    let desk = desk_of(&mut harness)?;
    let bus = harness.root::<StageBus>();

    harness.tell(desk, &Resize { viewport: Viewport::window(1440, 900, 1.0) })?;
    harness.settle();
    run(&mut harness, 3);

    let active_project =
        harness.state(desk)?.active_stage_id().project().unwrap_or(aethereal_bloomery_journal::ProjectId::new(1));
    let other_project = harness
        .state(desk)?
        .all_project_entries()
        .into_iter()
        .filter_map(|(id, _, _)| id.project())
        .find(|id| *id != active_project)
        .unwrap_or(aethereal_bloomery_journal::ProjectId::new(2));

    let mut state = build_council_analysis_state(active_project);
    verify_projects_dot_tracks_only_active_other_stage_swarms(
        &mut harness,
        desk,
        &mut state,
        active_project,
        other_project,
    )?;

    let mut active_council_done = project_swarm_state(&state, Str::from_static("Council · Round 2"), false);
    active_council_done.stages[0].review_card = Some(DomainReviewCard {
        title: Str::from_static("Stage 1: Read-Only Lenses · Critique Review"),
        domain: ReviewDomain::General,
        summary: Str::from_static("Diagnostic review"),
        comparisons: Vec::new(),
        metrics: Vec::new(),
        critiques: vec![ReviewCritique {
            card_id: Str::from_static("council-lenses"),
            reviewer_role: Str::from_static("Orthogonal Lenses"),
            verdict: CritiqueVerdict::Analysis,
            score_percent: None,
            summary: Str::from_static("Diagnostic panel analysis (1 findings)"),
            findings: vec![Str::from_static(
                "[review.rs] Analysis labeled as Needs Work -> Use CritiqueVerdict::Analysis",
            )],
        }],
        audio_ab: None,
    });
    harness.tell(
        bus,
        &StageSwarmSync {
            snapshot: StageSwarmSnapshot { runs: vec![active_council_done], artifact_requests: Vec::new() },
        },
    )?;
    harness.settle();
    run(&mut harness, 3);

    click_desk_node(&mut harness, desk, DeskNode::RightPanel(RightPanelNode::PanelTabSwarm))?;
    harness.settle();
    run(&mut harness, 3);

    let board_report = inspect(&mut harness, desk)?;
    assert!(
        board_report.nodes.iter().any(|n| n.text.as_str() == "Open Critique Review"),
        "Text-only Stage Outcome must show 'Open Critique Review' instead of 'Open Visual Review'"
    );
    assert!(
        !board_report.nodes.iter().any(|n| n.text.as_str() == "Open Visual Review"),
        "Text-only Stage Outcome must not display 'Open Visual Review'"
    );
    audit_all_four_themes(&mut harness, desk, "Swarm Board text-only Critique Review & hairline buttons")?;

    let _ = click_button_containing(&mut harness, desk, "Open Critique Review")?;
    harness.settle();
    run(&mut harness, 3);
    let review_report = inspect(&mut harness, desk)?;
    assert!(
        review_report.nodes.iter().any(|n| n.text.contains("Critique Review")),
        "Opening text-only stage review must title as Critique Review"
    );
    assert!(
        review_report.nodes.iter().any(|n| n.text.contains("Orthogonal Lenses · Analysis")),
        "Analysis verdict must display 'Orthogonal Lenses · Analysis', never 'Needs Work'"
    );
    assert!(
        !review_report.nodes.iter().any(|n| n.text.contains("Needs Work")),
        "Diagnostic Analysis critique card must never display 'Needs Work'"
    );
    audit_all_four_themes(&mut harness, desk, "Swarm Critique Review surface with Analysis badge")?;
    Ok(())
}

fn rect_overlaps(a: aethereal_math::Rect2, b: aethereal_math::Rect2) -> bool {
    let overlap_x = a.min.x.max(b.min.x) < a.max.x.min(b.max.x) - 0.5;
    let overlap_y = a.min.y.max(b.min.y) < a.max.y.min(b.max.y) - 0.5;
    overlap_x && overlap_y
}

fn make_council_tab_run(
    project: aethereal_bloomery_journal::ProjectId,
    run_id: aethereal_bloomery_journal::SwarmRunId,
    title: &str,
    status: StageSwarmStatus,
) -> StageSwarmSummary {
    use aethereal_bloomery_stage::project_swarm_state;

    let mut state = build_council_analysis_state(project);
    state.run_id = run_id;
    let mut summary = project_swarm_state(&state, Str::copy_str(title), false);
    summary.run_id = run_id;
    summary.status = status;
    summary
}

fn assert_swarm_tab_strip_disjoint(report: &ScreenInspected, expected_tab_count: usize, label: &str) {
    let tab_list_path = DeskNode::swarm(SwarmPaneNode::SwarmTabList).path().format_str();
    let new_btn_path = DeskNode::swarm(SwarmPaneNode::SwarmNewDraftBtn).path().format_str();
    let archived_disabled_path = DeskNode::swarm(SwarmPaneNode::SwarmArchivedDisabledBtn).path().format_str();
    let archived_btn_path = DeskNode::swarm(SwarmPaneNode::SwarmArchivedBtn).path().format_str();

    let tab_list_prefix = format!("{tab_list_path}/");
    let mut controls: Vec<(&str, aethereal_math::Rect2)> = Vec::new();
    let mut tab_count = 0usize;
    for node in &report.nodes {
        if node.interactive && node.path.starts_with(&tab_list_prefix) {
            let tail = &node.path[tab_list_prefix.len()..];
            if !tail.contains('/') {
                tab_count += 1;
                controls.push((node.path.as_str(), node.rect));
            }
        }
    }
    assert_eq!(tab_count, expected_tab_count, "{label}: expected {expected_tab_count} swarm tabs");

    let new_btn = report
        .nodes
        .iter()
        .find(|n| n.path == new_btn_path)
        .unwrap_or_else(|| panic!("{label}: missing swarm_new_draft_btn"));
    controls.push((new_btn.path.as_str(), new_btn.rect));

    let archived_btn = report
        .nodes
        .iter()
        .find(|n| n.path == archived_disabled_path || n.path == archived_btn_path)
        .unwrap_or_else(|| panic!("{label}: missing archived button"));
    controls.push((archived_btn.path.as_str(), archived_btn.rect));

    for (path, rect) in &controls {
        assert!(rect.max.x > rect.min.x, "{label}: zero width for {path}");
        assert!(rect.max.y > rect.min.y, "{label}: zero height for {path}");
        assert!(
            rect.min.x >= 0.0 && rect.max.x <= 1440.0 && rect.min.y >= 0.0 && rect.max.y <= 900.0,
            "{label}: control {path} overflowed viewport: {rect:?}"
        );
    }

    for i in 0..controls.len() {
        for j in (i + 1)..controls.len() {
            assert!(
                !rect_overlaps(controls[i].1, controls[j].1),
                "{label}: overlapping controls {} ({:?}) and {} ({:?})",
                controls[i].0,
                controls[i].1,
                controls[j].0,
                controls[j].1,
            );
        }
    }
}

#[test]
fn desk_swarm_tab_strip_four_tabs_zero_findings_and_disjoint_rects_across_four_themes() -> Result<(), Unheard> {
    // Catches Row 2 Swarm Tab Strip buttons overflowing over `+` / `Archived (0)` or past the right viewport edge
    // when 2..6 active Swarm tabs are open inside the Right Panel.
    use aethereal_ui::{Resize, Viewport};

    let mut harness = program()?;
    report_demo_stages(&mut harness)?;
    let desk = desk_of(&mut harness)?;
    let bus = harness.root::<StageBus>();

    harness.tell(desk, &Resize { viewport: Viewport::window(1440, 900, 1.0) })?;
    harness.settle();
    run(&mut harness, 3);

    let active_project =
        harness.state(desk)?.active_stage_id().project().unwrap_or(aethereal_bloomery_journal::ProjectId::new(1));
    let runs: Vec<StageSwarmSummary> = (1_u32..=4)
        .map(|idx| {
            make_council_tab_run(
                active_project,
                aethereal_bloomery_journal::SwarmRunId::new(idx),
                &format!("Council · #{idx}"),
                if idx == 4 {
                    StageSwarmStatus::Running
                } else {
                    StageSwarmStatus::Completed
                },
            )
        })
        .collect();

    harness.tell(bus, &StageSwarmSync { snapshot: StageSwarmSnapshot { runs, artifact_requests: Vec::new() } })?;
    harness.settle();
    run(&mut harness, 3);

    click_desk_node(&mut harness, desk, DeskNode::RightPanel(RightPanelNode::PanelTabSwarm))?;
    harness.settle();
    run(&mut harness, 3);

    let themes = [
        ("Sumi", SettingsModalNode::ThemeSumiBtn),
        ("Obsidian", SettingsModalNode::ThemeObsidianBtn),
        ("Kuro", SettingsModalNode::ThemeKuroBtn),
        ("Washi", SettingsModalNode::ThemeWashiBtn),
    ];
    for (theme_name, theme_btn) in themes {
        click_desk_node(&mut harness, desk, DeskNode::Titlebar(TitlebarNode::PrefsBtn))?;
        click_desk_node(&mut harness, desk, DeskNode::settings(theme_btn))?;
        key(
            &mut harness,
            KeyEvent::KeyDown { code: Str::from_static("Escape"), key: Str::from_static("Escape"), repeat: false },
        )?;
        let report = inspect(&mut harness, desk)?;
        assert!(
            report.findings.is_empty(),
            "Swarm 4-tab strip ({theme_name}): expected 0 Screen::inspect findings, got: {:?}",
            report.findings
        );
        assert_swarm_tab_strip_disjoint(&report, 4, &format!("Swarm 4-tab strip ({theme_name})"));
    }

    let six_runs: Vec<StageSwarmSummary> = (1_u32..=6)
        .map(|idx| {
            make_council_tab_run(
                active_project,
                aethereal_bloomery_journal::SwarmRunId::new(idx),
                &format!("Council · #{idx}"),
                StageSwarmStatus::Completed,
            )
        })
        .collect();
    harness.tell(
        bus,
        &StageSwarmSync { snapshot: StageSwarmSnapshot { runs: six_runs, artifact_requests: Vec::new() } },
    )?;
    harness.settle();
    run(&mut harness, 3);
    let six_report = inspect(&mut harness, desk)?;
    assert!(
        six_report.findings.is_empty(),
        "Swarm 6-tab strip: expected 0 Screen::inspect findings, got: {:?}",
        six_report.findings
    );
    assert_swarm_tab_strip_disjoint(&six_report, 6, "Swarm 6-tab strip");
    Ok(())
}

#[test]
fn desk_swarm_launch_auto_selects_newly_created_run_instead_of_older_run() -> Result<(), Unheard> {
    // Catches launching a 3rd swarm from a DraftSwarmTab prematurely clearing the pending-launch marker onto
    // an older existing run (`swarm-2`) instead of switching to the newly created `swarm-3` once it arrives.
    use aethereal_ui::{Resize, Viewport};

    let mut harness = program()?;
    report_demo_stages(&mut harness)?;
    let desk = desk_of(&mut harness)?;
    let bus = harness.root::<StageBus>();

    harness.tell(desk, &Resize { viewport: Viewport::window(1440, 900, 1.0) })?;
    harness.settle();
    run(&mut harness, 3);

    let active_project =
        harness.state(desk)?.active_stage_id().project().unwrap_or(aethereal_bloomery_journal::ProjectId::new(1));
    let run_one = make_council_tab_run(
        active_project,
        aethereal_bloomery_journal::SwarmRunId::new(1),
        "Council · #1",
        StageSwarmStatus::Completed,
    );
    let run_two = make_council_tab_run(
        active_project,
        aethereal_bloomery_journal::SwarmRunId::new(2),
        "Council · #2",
        StageSwarmStatus::Completed,
    );

    harness.tell(
        bus,
        &StageSwarmSync {
            snapshot: StageSwarmSnapshot { runs: vec![run_one, run_two], artifact_requests: Vec::new() },
        },
    )?;
    harness.settle();
    run(&mut harness, 3);

    click_desk_node(&mut harness, desk, DeskNode::RightPanel(RightPanelNode::PanelTabSwarm))?;
    harness.settle();
    run(&mut harness, 3);

    click_desk_node(&mut harness, desk, DeskNode::swarm(SwarmPaneNode::SwarmNewDraftBtn))?;
    harness.settle();
    run(&mut harness, 3);
    assert!(harness.state(desk)?.is_swarm_draft_selected(), "clicking + must open and select a DraftSwarmTab");

    click_desk_node(&mut harness, desk, DeskNode::swarm(SwarmPaneNode::SwarmLaunchBtn))?;
    harness.settle();
    run(&mut harness, 3);
    assert!(!harness.state(desk)?.is_swarm_draft_selected(), "Launch must close the DraftSwarmTab");

    let active_summary =
        harness.state(desk)?.displayed_swarm_summary().expect("Desk must select the newly launched swarm run");
    assert_eq!(
        active_summary.run_id,
        aethereal_bloomery_journal::SwarmRunId::new(3),
        "Desk must auto-select the newly launched swarm #3 instead of falling back to #2"
    );
    let active_tab =
        harness.state(desk)?.swarm_tab_items().into_iter().find(|tab| tab.active).expect("active swarm tab item");
    assert_eq!(active_tab.title.as_str(), "Foundry #3");
    Ok(())
}
