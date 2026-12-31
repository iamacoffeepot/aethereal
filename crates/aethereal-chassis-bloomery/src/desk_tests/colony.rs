//! Unified Colony Workbench & Studio Desk UX test suite (Bloomery ADR-0007 & ADR-0006 §2.4).
//!
//! Verifies:
//! - Aligned 34px top horizon across Left Sidebar `Projects`, Center `LensStrip`, and Right Panel `Chat | Inbox | Files`.
//! - Unified tree (`General` + user Projects), `+` instant project creation with inline rename focus, per-project `+`
//!   (`Agent | Stage`) popover, collapsed attention bubbling (`Error > NeedsYou > Thinking`), strict project-only move
//!   invariant (root agent subtree move + rejection of child agent & non-project targets), and searchable `Archive` footer
//!   with read-only transcript inspection and `Restore (Persistent)`.
//! - Right Panel `Inbox` tab + `Open Stage`, single quiet `<- Back to Inbox` return bar round-trip, searchable `<Agent> ▾`
//!   colony switcher, collapsible `Root › … › Parent › Current` hierarchy trail + `[ N children ▾ ]`, always-visible Code
//!   Source strip, `Code` Stage override/promote/reset, peer/trigger message headers + clickable Patch chips, `/` direct
//!   0-token tool autocomplete & dispatch, and per-chat markup isolation.
//! - Settings -> Agents colony controls (Ephemeral auto-archive, per-(provider, model) compaction & TTL, guardrails).
//! - Zero `ViewportOverflow`, `ClippedContent`, `ZeroSizeInteractive`, `OverlappingInteractive`, `LowContrastText`, or
//!   `PopupSurfaceBlend` findings in `Screen::inspect` across `1024x700` and `1440x900` viewports and all 4 themes.

use super::{click, program, report_demo_stages, run, type_text};
use crate::Desk;
use crate::tests::{Bench, desk_of};
use aethereal_actor::{ActorRef, Answered};
use aethereal_bloomery_desk::styles::STAGE_LENS_STRIP_HEIGHT_PIXELS;
use aethereal_bloomery_desk::{
    ActiveAgent, AgentColonyMeta, AgentLifecycleState, AgentPersistence, AgentToolSpec, AttentionLevel, ChatPaneNode,
    ChatPatchRef, CodeSourceState, CodeStageNode, ColonyCommand, ColonyNodeId, CompactionThreshold, ComposerNode,
    DeskNode, DrawerTab, EphemeralAutoArchive, IdleCacheTtl, InboxStageNode, LensStripNode, MoveOutcome,
    ProjectsSidebarNode, QueuePaneNode, RightPanelNode, SettingsModalNode, StageLens, TitlebarNode,
};
use aethereal_bloomery_stage::{
    AgentId, CostSummary, HeadRef, MergeStatus, ProjectId, QueuedPatch, StageAgentPhase, StageAgentRole,
    StageAgentRoster, StageAgentScope, StageAgentSummary, StageBus, StageId, StageQueueSync, StageThoughtLevel,
    SteeringCadence,
};
use aethereal_data::Str;
use aethereal_substrate::harness::{Harness, Unheard};
use aethereal_ui::{
    Focus, InspectScreen, ItemKey, KeyPath, LayoutFindingKind, LayoutSeverity, Resize, SandboxAction, SandboxInput,
    ScreenInspected, Segment, Viewport,
};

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

fn type_into_node(
    harness: &mut Harness<Bench>,
    desk: ActorRef<Desk>,
    node: DeskNode,
    text: &str,
) -> Result<(), Unheard> {
    click_desk_node(harness, desk, node)?;
    send_sandbox(harness, desk, SandboxAction::TypeText { text: Str::copy_str(text) })
}

fn resize_viewport(harness: &mut Harness<Bench>, desk: ActorRef<Desk>, width: u32, height: u32) -> Result<(), Unheard> {
    harness.tell(desk, &Resize { viewport: Viewport::window(width, height, 1.0) })?;
    run(harness, 3);
    Ok(())
}

fn assert_zero_layout_errors(report: &ScreenInspected, label: &str) {
    let errors: Vec<_> = report.findings.iter().filter(|f| f.severity == LayoutSeverity::Error).collect();
    assert!(errors.is_empty(), "{label}: expected zero Screen::inspect errors, got: {errors:?}");
    let forbidden: Vec<_> = report
        .findings
        .iter()
        .filter(|f| {
            matches!(
                f.kind,
                LayoutFindingKind::ViewportOverflow
                    | LayoutFindingKind::ClippedContent
                    | LayoutFindingKind::ZeroSizeInteractive
                    | LayoutFindingKind::OverlappingInteractive
                    | LayoutFindingKind::PopupSurfaceBlend
                    | LayoutFindingKind::LowContrastText
            )
        })
        .collect();
    assert!(forbidden.is_empty(), "{label}: unexpected layout/contrast findings: {forbidden:?}");
}

fn audit_four_themes_at_viewport(
    harness: &mut Harness<Bench>,
    desk: ActorRef<Desk>,
    width: u32,
    height: u32,
    label: &str,
) -> Result<(), Unheard> {
    resize_viewport(harness, desk, width, height)?;
    for (theme_name, theme_btn) in [
        ("Sumi", SettingsModalNode::ThemeSumiBtn),
        ("Obsidian", SettingsModalNode::ThemeObsidianBtn),
        ("Kuro", SettingsModalNode::ThemeKuroBtn),
        ("Washi", SettingsModalNode::ThemeWashiBtn),
    ] {
        click_desk_node(harness, desk, DeskNode::Titlebar(TitlebarNode::PrefsBtn))?;
        click_desk_node(harness, desk, DeskNode::settings(theme_btn))?;
        click_desk_node(harness, desk, DeskNode::settings(SettingsModalNode::SettingsCloseBtn))?;
        let report = inspect(harness, desk)?;
        assert_zero_layout_errors(&report, &format!("{label} [{theme_name} {width}x{height}]"));
    }
    Ok(())
}

fn make_agent(id: u32, title: &'static str, scope: StageAgentScope, phase: StageAgentPhase) -> StageAgentSummary {
    let agent_id = AgentId::new(id);
    StageAgentSummary {
        id: agent_id,
        role: StageAgentRole::Agent,
        scope,
        title: Str::from_static(title),
        session: agent_id.session(1),
        branch: HeadRef::DeskAgent(agent_id),
        phase,
        roster: StageAgentRoster::Active,
        pinned: false,
        sticky: false,
        behind_main: false,
        open_patch_count: 0,
        profile: Str::from_static("claude"),
        model: Str::from_static("claude-sonnet"),
        thought_level: StageThoughtLevel::High,
        detail: Str::from_static("Ready"),
        recent_steps: Vec::new(),
        stream_preview: Str::empty(),
        elapsed_seconds: 0,
    }
}

fn seed_colony_agents(harness: &mut Harness<Bench>, desk: ActorRef<Desk>) -> Result<(), Unheard> {
    let bus = harness.root::<StageBus>();
    let p1 = StageAgentScope::Project(ProjectId::new(1));
    let mut archived = make_agent(9, "Old Sculptor", StageAgentScope::General, StageAgentPhase::Idle);
    archived.roster = StageAgentRoster::Archived;

    let agents = vec![
        make_agent(1, "Overseer", p1, StageAgentPhase::Idle),
        make_agent(2, "Architect", p1, StageAgentPhase::Idle),
        make_agent(3, "Builder", p1, StageAgentPhase::Running),
        make_agent(4, "ShaderLeaf", p1, StageAgentPhase::Idle),
        make_agent(5, "AudioLeaf", p1, StageAgentPhase::Idle),
        make_agent(6, "Watchdog", StageAgentScope::General, StageAgentPhase::Faulted),
        archived,
    ];
    let patch = QueuedPatch {
        id: 42,
        stage: StageId::Project(ProjectId::new(1)),
        branch: HeadRef::DeskAgent(AgentId::new(4)),
        title: Str::from_static("skin_falloff.patch"),
        summary: Str::from_static("Tighten subsurface skin falloff curve"),
        files_touched: Str::from_static("shaders/skin.wgsl"),
        diff_stats: Default::default(),
        diff_lines: vec![
            Str::from_static("diff --git a/shaders/skin.wgsl b/shaders/skin.wgsl"),
            Str::from_static("+let falloff = 0.42;"),
        ],
        merge_status: MergeStatus::Clean,
        merge_error: Str::empty(),
        previewing: false,
        cost: CostSummary::default(),
        attention: Default::default(),
        review_cards: Vec::new(),
    };
    harness.tell(
        bus,
        &StageQueueSync {
            agents,
            workers: Vec::new(),
            patches: vec![patch],
            steering_cadence: SteeringCadence::PerCompile,
            available_profiles: vec![Str::from_static("claude"), Str::from_static("gemini")],
            ..Default::default()
        },
    )?;
    run(harness, 3);

    // Wire 4-level supervision tree: Overseer (1) -> Architect (2) -> Builder (3) -> {ShaderLeaf (4), AudioLeaf (5)}
    for meta in [
        AgentColonyMeta {
            agent_id: AgentId::new(1),
            parent_id: None,
            persistence: AgentPersistence::Persistent,
            lifecycle_override: Some(AgentLifecycleState::Reflex),
            archetype: Str::from_static("Overseer"),
            source_file: Str::from_static("guests/agents/src/overseer.rs"),
            source_body: Str::from_static("#[agent]\npub struct Overseer;"),
            code_source: CodeSourceState::FollowingMain,
            offered_tools: vec![AgentToolSpec {
                name: Str::from_static("status"),
                description: Str::from_static("Inspect colony status at 0 tokens"),
                args_hint: Str::empty(),
            }],
        },
        AgentColonyMeta {
            agent_id: AgentId::new(2),
            parent_id: Some(AgentId::new(1)),
            persistence: AgentPersistence::Persistent,
            lifecycle_override: Some(AgentLifecycleState::Resting),
            archetype: Str::from_static("Architect"),
            source_file: Str::from_static("guests/agents/src/architect.rs"),
            source_body: Str::from_static("#[agent]\npub struct Architect;"),
            code_source: CodeSourceState::FollowingAncestor {
                ancestor_id: AgentId::new(1),
                ancestor_title: Str::from_static("Overseer"),
            },
            offered_tools: Vec::new(),
        },
        AgentColonyMeta {
            agent_id: AgentId::new(3),
            parent_id: Some(AgentId::new(2)),
            persistence: AgentPersistence::Persistent,
            lifecycle_override: Some(AgentLifecycleState::Thinking),
            archetype: Str::from_static("Builder"),
            source_file: Str::from_static("guests/agents/src/builder.rs"),
            source_body: Str::from_static("#[agent]\npub struct Builder;"),
            code_source: CodeSourceState::LocalOverride {
                target_label: Str::from_static("Architect"),
                branch: HeadRef::DeskAgent(AgentId::new(3)),
            },
            offered_tools: Vec::new(),
        },
        AgentColonyMeta {
            agent_id: AgentId::new(4),
            parent_id: Some(AgentId::new(3)),
            persistence: AgentPersistence::Ephemeral,
            lifecycle_override: Some(AgentLifecycleState::NeedsYou),
            archetype: Str::from_static("ShaderLeaf"),
            source_file: Str::from_static("guests/agents/src/shader_leaf.rs"),
            source_body: Str::from_static("#[agent]\npub struct ShaderLeaf;"),
            code_source: CodeSourceState::LocalOverride {
                target_label: Str::from_static("main"),
                branch: HeadRef::DeskAgent(AgentId::new(4)),
            },
            offered_tools: vec![AgentToolSpec {
                name: Str::from_static("lint_shader"),
                description: Str::from_static("Run WGSL validation at 0 tokens"),
                args_hint: Str::from_static("<file>"),
            }],
        },
        AgentColonyMeta {
            agent_id: AgentId::new(5),
            parent_id: Some(AgentId::new(3)),
            persistence: AgentPersistence::Ephemeral,
            lifecycle_override: Some(AgentLifecycleState::Done { remaining_seconds: 240 }),
            archetype: Str::from_static("AudioLeaf"),
            source_file: Str::from_static("guests/agents/src/audio_leaf.rs"),
            source_body: Str::from_static("#[agent]\npub struct AudioLeaf;"),
            code_source: CodeSourceState::FollowingMain,
            offered_tools: Vec::new(),
        },
        AgentColonyMeta {
            agent_id: AgentId::new(6),
            parent_id: None,
            persistence: AgentPersistence::Persistent,
            lifecycle_override: Some(AgentLifecycleState::Error),
            archetype: Str::from_static("Watchdog"),
            source_file: Str::from_static("guests/agents/src/watchdog.rs"),
            source_body: Str::from_static("#[agent]\npub struct Watchdog;"),
            code_source: CodeSourceState::FollowingMain,
            offered_tools: Vec::new(),
        },
    ] {
        harness.tell(desk, &ColonyCommand::UpsertAgentMeta(meta))?;
    }
    run(harness, 2);
    Ok(())
}

#[test]
fn unified_tree_horizon_general_group_attention_bubbling_archive_and_move_invariants() -> Result<(), Unheard> {
    // Catches regressions in the 34px aligned horizon, General group label, instant `+` project rename,
    // collapsed attention bubbling priority (Error > NeedsYou > Thinking), strict project-only move invariant,
    // and searchable Archive footer inspect + Restore (Persistent).
    let mut harness = program()?;
    report_demo_stages(&mut harness)?;
    let desk = desk_of(&mut harness)?;
    seed_colony_agents(&mut harness, desk)?;

    // 1. Aligned 34px horizon across Left Sidebar header, Center LensStrip, and Right Panel tab bar.
    {
        let state = harness.state(desk)?;
        let lens = state.ui.laid(&DeskNode::LensStrip(LensStripNode::StageLensStrip).path()).expect("lens strip");
        let right_tabs =
            state.ui.laid(&DeskNode::RightPanel(RightPanelNode::RightPanelTabs).path()).expect("right panel tabs");
        let proj_hdr = state
            .ui
            .laid(&DeskNode::ProjectsSidebar(ProjectsSidebarNode::ProjectsHeaderTitle).path())
            .expect("projects header title");
        assert_eq!(STAGE_LENS_STRIP_HEIGHT_PIXELS, 34.0);
        assert_eq!(lens.rect.height(), 34.0, "LensStrip is 34px tall");
        assert!(
            (right_tabs.rect.min.y - lens.rect.min.y).abs() < 0.5,
            "Right Panel tabs align horizontally with LensStrip"
        );
        assert!(
            proj_hdr.rect.min.y >= lens.rect.min.y && proj_hdr.rect.max.y <= lens.rect.max.y,
            "Projects header sits inside the 34px horizon"
        );

        let items = state.active_project_items();
        assert_eq!(items[0].title.as_str(), "General", "Void retired in favor of General group");
        assert!(items[0].is_general);
    }

    // 2. Collapsed attention bubbling: Error > NeedsYou > Thinking.
    let project_1_disclosure = DeskNode::ProjectsSidebar(ProjectsSidebarNode::ProjectsSidebarList)
        .path()
        .child(Segment::Item(ItemKey::new(1)))
        .child(Segment::Place(0))
        .child(Segment::Place(0))
        .child(Segment::Place(0))
        .child(Segment::Place(0));
    let general_disclosure = DeskNode::ProjectsSidebar(ProjectsSidebarNode::ProjectsSidebarList)
        .path()
        .child(Segment::Item(ItemKey::new(0)))
        .child(Segment::Place(0))
        .child(Segment::Place(0))
        .child(Segment::Place(0))
        .child(Segment::Place(0));

    // Collapse General (which contains Watchdog in Error state) -> bubbles Error onto General row!
    click(&mut harness, &general_disclosure)?;
    run(&mut harness, 2);
    assert_eq!(
        harness.state(desk)?.collapsed_project_attention(StageId::Void),
        Some(AttentionLevel::Error),
        "collapsed General bubbles Watchdog's Error"
    );
    click(&mut harness, &general_disclosure)?;
    run(&mut harness, 2);

    // Project 1 starts collapsed -> contains Builder (Thinking) and ShaderLeaf (NeedsYou) -> bubbles NeedsYou!
    assert_eq!(
        harness.state(desk)?.collapsed_project_attention(StageId::Project(ProjectId::new(1))),
        Some(AttentionLevel::NeedsYou),
        "collapsed Project 1 bubbles highest descendant priority (NeedsYou > Thinking)"
    );
    // Expand Project 1 so Overseer row is visible, then collapse Overseer -> bubbles NeedsYou onto Overseer!
    click(&mut harness, &project_1_disclosure)?;
    run(&mut harness, 2);
    let overseer_key = harness
        .state(desk)?
        .colony_children_for(StageId::Project(ProjectId::new(1)), 1)
        .into_iter()
        .find(|c| c.agent_id == 1)
        .expect("Overseer row")
        .key;
    let overseer_disclosure = DeskNode::ProjectsSidebar(ProjectsSidebarNode::ProjectsSidebarList)
        .path()
        .child(Segment::Item(ItemKey::new(1)))
        .child(Segment::Place(2))
        .child(Segment::Item(ItemKey::new(overseer_key)))
        .child(Segment::Place(0))
        .child(Segment::Place(1));
    click(&mut harness, &overseer_disclosure)?;
    run(&mut harness, 2);
    assert_eq!(
        harness.state(desk)?.collapsed_agent_attention(AgentId::new(1)),
        Some(AttentionLevel::NeedsYou),
        "collapsed parent agent bubbles NeedsYou from deep descendant"
    );
    click(&mut harness, &overseer_disclosure)?;
    run(&mut harness, 2);

    // Collapsing the Left Sidebar bubbles highest colony priority (Error from Watchdog) onto the titlebar Projects toggle!
    click_desk_node(&mut harness, desk, DeskNode::Titlebar(TitlebarNode::ProjectsSidebarBtn))?;
    {
        let state = harness.state(desk)?;
        assert!(!state.projects_sidebar_open());
        assert_eq!(state.collapsed_sidebar_attention(), Some(AttentionLevel::Error));
        assert!(
            state.ui.laid(&DeskNode::Titlebar(TitlebarNode::ProjectsAttentionDot).path()).is_some(),
            "collapsed Projects titlebar toggle surfaces attention dot"
        );
    }
    click_desk_node(&mut harness, desk, DeskNode::Titlebar(TitlebarNode::ProjectsSidebarBtn))?;

    // 3. Strict project-only move invariant:
    //    - Dropping onto an Agent or Stage is rejected (`RejectedNonProjectTarget`).
    //    - Moving a child agent out of its parent is rejected (`RejectedChildAgent`).
    //    - Moving a root agent into another Project carries its entire 5-agent subtree (`Moved { moved_agents: 5 }`).
    harness.tell(
        desk,
        &ColonyCommand::MoveNode {
            source: ColonyNodeId::Agent(AgentId::new(1)),
            target: ColonyNodeId::Agent(AgentId::new(6)),
        },
    )?;
    run(&mut harness, 2);
    assert_eq!(harness.state(desk)?.last_move_outcome(), Some(MoveOutcome::RejectedNonProjectTarget));

    harness.tell(
        desk,
        &ColonyCommand::MoveNode {
            source: ColonyNodeId::Agent(AgentId::new(3)),
            target: ColonyNodeId::Project(StageId::Void),
        },
    )?;
    run(&mut harness, 2);
    assert_eq!(harness.state(desk)?.last_move_outcome(), Some(MoveOutcome::RejectedChildAgent));

    harness.tell(
        desk,
        &ColonyCommand::MoveNode {
            source: ColonyNodeId::Agent(AgentId::new(1)),
            target: ColonyNodeId::Project(StageId::Project(ProjectId::new(2))),
        },
    )?;
    run(&mut harness, 2);
    assert_eq!(harness.state(desk)?.last_move_outcome(), Some(MoveOutcome::Moved { moved_agents: 5 }));
    for id in [1_u32, 2, 3, 4, 5] {
        let scope = harness
            .state(desk)?
            .stage_hub
            .agents
            .iter()
            .find(|a| a.id == AgentId::new(id))
            .expect("moved agent present")
            .scope;
        assert_eq!(scope, StageAgentScope::Project(ProjectId::new(2)), "agent {id} moved with root subtree");
    }

    // 4. Clicking `+` in `Projects` header immediately creates a project and focuses inline rename.
    click_desk_node(&mut harness, desk, DeskNode::ProjectsSidebar(ProjectsSidebarNode::ProjectsNewBtn))?;
    run(&mut harness, 2);
    {
        let state = harness.state(desk)?;
        let new_idx = state.active_project_items().iter().find(|p| p.renaming).map(|p| p.index);
        let idx = new_idx.expect("clicking + in Projects header starts inline rename on the new project");
        let expected_focus =
            DeskNode::ProjectsSidebar(ProjectsSidebarNode::ProjectRenameInput(ItemKey::new(idx))).path();
        assert_eq!(
            state.ui.table().focus(),
            &Focus::On(expected_focus),
            "inline rename input is focused automatically"
        );
    }
    send_sandbox(
        &mut harness,
        desk,
        SandboxAction::Key { code: Str::from_static("Escape"), key: Str::from_static("Escape") },
    )?;

    // 5. Searchable Archive footer: search filters archived agents, clicking opens read-only transcript, Restore promotes to Persistent.
    click_desk_node(&mut harness, desk, DeskNode::ProjectsSidebar(ProjectsSidebarNode::ProjectsArchivedToggle))?;
    {
        let state = harness.state(desk)?;
        assert!(state.show_archived_drawer());
        assert_eq!(state.archived_agent_items().len(), 1);
        assert_eq!(state.archived_agent_items()[0].title.as_str(), "Old Sculptor");
    }
    type_into_node(&mut harness, desk, DeskNode::ProjectsSidebar(ProjectsSidebarNode::ArchiveSearchInput), "Sculp")?;
    assert_eq!(harness.state(desk)?.archived_agent_items().len(), 1);
    let inspect_archived_btn = DeskNode::ProjectsSidebar(ProjectsSidebarNode::ArchivedAgentsList)
        .path()
        .child(Segment::Item(ItemKey::new(9)))
        .child(Segment::Place(0));
    click(&mut harness, &inspect_archived_btn)?;
    run(&mut harness, 2);
    assert!(harness.state(desk)?.is_active_agent_readonly(), "inspecting archived agent shows read-only transcript");
    assert!(
        harness.state(desk)?.show_chat_restore_btn(),
        "archived agent surfaces Restore hairline button in Chat header"
    );

    click_desk_node(&mut harness, desk, DeskNode::chat(ChatPaneNode::AgentRestoreBtn))?;
    assert_eq!(
        harness.state(desk)?.agent_persistence(AgentId::new(9)),
        AgentPersistence::Persistent,
        "Restore promotes agent to Persistent"
    );

    Ok(())
}

#[test]
fn right_panel_inbox_back_bar_hierarchy_trail_code_source_slash_tools_and_four_theme_audits() -> Result<(), Unheard> {
    // Catches regressions in Chat | Inbox | Files, Open Stage, single `<- Back to Inbox` return bar,
    // collapsible `Root › … › Parent › Current` hierarchy trail, always-visible Code Source strip,
    // peer/trigger message headers, clickable Patch chips, `/` direct tool invocation, Settings -> Agents
    // colony controls, and 4-theme layout audits at both 1024x700 and 1440x900.
    let mut harness = program()?;
    report_demo_stages(&mut harness)?;
    let desk = desk_of(&mut harness)?;
    seed_colony_agents(&mut harness, desk)?;

    // Push a Needs You escalation into HumanInbox from ShaderLeaf (Agent 4).
    harness.tell(
        desk,
        &ColonyCommand::PushInboxMessage {
            sender_id: Some(AgentId::new(4)),
            sender_name: Str::from_static("ShaderLeaf"),
            project: StageId::Project(ProjectId::new(1)),
            title: Str::from_static("Approve SSS falloff curve?"),
            summary: Str::from_static("Need choice between Burley and Gaussian falloff."),
        },
    )?;
    run(&mut harness, 2);
    let alert_id = harness.state(desk)?.inbox_alert_items()[0].id;

    // 1. Open Inbox tab -> verify unread badge (1 patch + 1 alert = 2), Open Stage button, and Inbox Stage tab.
    click_desk_node(&mut harness, desk, DeskNode::RightPanel(RightPanelNode::PanelTabQueue))?;
    {
        let state = harness.state(desk)?;
        assert_eq!(state.drawer_tab, DrawerTab::Queue);
        assert_eq!(state.inbox_unread_count(), 2);
        assert!(state.ui.laid(&DeskNode::queue(QueuePaneNode::InboxOpenStageBtn).path()).is_some());
    }
    click_desk_node(&mut harness, desk, DeskNode::queue(QueuePaneNode::InboxOpenStageBtn))?;
    assert_eq!(harness.state(desk)?.active_lens(), StageLens::Inbox);
    assert!(harness.state(desk)?.ui.laid(&DeskNode::InboxStage(InboxStageNode::InboxStageSurface).path()).is_some());

    // Audit Inbox panel + full Inbox Stage across all 4 themes at 1024x700 and 1440x900.
    audit_four_themes_at_viewport(&mut harness, desk, 1024, 700, "Inbox tab + Inbox Stage")?;
    audit_four_themes_at_viewport(&mut harness, desk, 1440, 900, "Inbox tab + Inbox Stage")?;

    // Close Inbox Stage tab.
    click_desk_node(&mut harness, desk, DeskNode::InboxStage(InboxStageNode::InboxStageCloseBtn))?;
    assert_ne!(harness.state(desk)?.active_lens(), StageLens::Inbox);

    // 2. Click Inbox alert -> jumps to ShaderLeaf's Chat with single quiet `<- Back to Inbox` return bar.
    let alert_row_btn = DeskNode::queue(QueuePaneNode::InboxAlertsList)
        .path()
        .child(Segment::Item(ItemKey::new(alert_id)))
        .child(Segment::Place(0))
        .child(Segment::Place(0));
    click(&mut harness, &alert_row_btn)?;
    run(&mut harness, 2);
    {
        let state = harness.state(desk)?;
        assert_eq!(state.drawer_tab, DrawerTab::Chat);
        assert_eq!(state.active_agent(), ActiveAgent::Agent(AgentId::new(4)));
        assert!(state.show_back_to_inbox_bar(), "jumping from Inbox into Chat shows <- Back to Inbox bar");
        // Strictly single return button inside back_to_inbox_bar (no redundant "Done & Back").
        let bar_prefix = DeskNode::chat(ChatPaneNode::BackToInboxBar).path().format_str();
        let report = state.ui.inspect(&InspectScreen::default());
        let bar_buttons: Vec<_> =
            report.nodes.iter().filter(|n| n.path.starts_with(bar_prefix.as_str()) && n.interactive).collect();
        assert_eq!(bar_buttons.len(), 1, "Back to Inbox bar must contain strictly ONE back button");

        // 3. Hierarchy trail collapses 4-level chain: Overseer › … › Builder › ShaderLeaf.
        assert!(state.show_agent_hierarchy_trail());
        assert_eq!(state.hierarchy_root_label().as_str(), "Overseer");
        assert!(state.hierarchy_has_collapsed_middle());
        let middle = state.hierarchy_collapsed_middle_items();
        assert_eq!(middle.len(), 1);
        assert_eq!(middle[0].title.as_str(), "Architect");
        assert_eq!(state.hierarchy_parent_label().as_str(), "Builder");
        assert_eq!(state.hierarchy_current_label().as_str(), "ShaderLeaf");
        assert_eq!(state.hierarchy_current_siblings().len(), 2, "ShaderLeaf + AudioLeaf siblings");

        // 4. Always-visible Code Source strip shows local override + Promote CTA.
        assert_eq!(state.active_code_source_file_short().as_str(), "shader_leaf.rs");
        assert!(state.active_code_source_is_override());
        assert_eq!(state.active_code_source_promote_label().as_str(), "Promote → main");
        assert!(state.show_chat_keep_btn(), "ephemeral ShaderLeaf exposes contextual Keep button");
    }

    // 5. Add peer-agent message (`from Overseer`), trigger message (`on BuildFailed`), and clickable Patch chip.
    harness.tell(
        desk,
        &ColonyCommand::PushPeerMessage {
            sender: Str::from_static("Overseer"),
            body: Str::from_static("Review the falloff patch before promoting."),
            patch_refs: vec![ChatPatchRef { patch_id: 42, label: Str::from_static("skin_falloff.patch") }],
            now_seconds: 1_700_000_000,
        },
    )?;
    harness.tell(
        desk,
        &ColonyCommand::PushTriggerMessage {
            event: Str::from_static("BuildFailed"),
            body: Str::from_static("WGSL validation warning on line 18."),
            patch_refs: Vec::new(),
            now_seconds: 1_700_000_005,
        },
    )?;
    run(&mut harness, 2);
    {
        let items = harness.state(desk)?.chat_items();
        assert!(
            items
                .iter()
                .any(|m| m.has_source_header && m.source_label.as_str() == "from Overseer" && m.has_patch_chips)
        );
        assert!(
            items
                .iter()
                .any(|m| m.has_source_header && m.source_is_trigger && m.source_label.as_str() == "on BuildFailed")
        );
    }

    // 6. Type `/` in composer -> slash tool autocomplete appears, submitting `/lint_shader` dispatches at 0 tokens.
    type_text(&mut harness, "/lint")?;
    run(&mut harness, 2);
    assert!(harness.state(desk)?.show_slash_tool_autocomplete(), "typing / shows offered agent tools");
    assert_eq!(harness.state(desk)?.slash_tool_suggestions()[0].slash_name.as_str(), "/lint_shader");

    // Audit rich Chat state (Back to Inbox + Hierarchy Trail + Code Source Strip + Peer/Trigger + Patch Chips + / tray)
    // across all 4 themes at BOTH 1024x700 and 1440x900!
    audit_four_themes_at_viewport(&mut harness, desk, 1024, 700, "Rich Colony Chat + / tray")?;
    audit_four_themes_at_viewport(&mut harness, desk, 1440, 900, "Rich Colony Chat + / tray")?;

    // Clicking the suggestion and submitting runs /lint_shader directly at 0 tokens.
    let first_tool_btn = DeskNode::composer(ComposerNode::SlashToolTray).path().child(Segment::Item(ItemKey::new(0)));
    click(&mut harness, &first_tool_btn)?;
    run(&mut harness, 2);
    send_sandbox(
        &mut harness,
        desk,
        SandboxAction::Key { code: Str::from_static("Enter"), key: Str::from_static("Enter") },
    )?;
    assert!(harness.state(desk)?.state.draft().is_empty(), "direct / tool dispatch clears draft");

    // 7. Click `Code` button -> opens Code Stage tab; audit Code Stage across all 4 themes!
    click_desk_node(&mut harness, desk, DeskNode::chat(ChatPaneNode::AgentOpenCodeBtn))?;
    assert!(matches!(harness.state(desk)?.active_lens(), StageLens::Code { .. }));
    assert!(harness.state(desk)?.ui.laid(&DeskNode::CodeStage(CodeStageNode::CodeStageSurface).path()).is_some());
    audit_four_themes_at_viewport(&mut harness, desk, 1024, 700, "Code Stage")?;
    audit_four_themes_at_viewport(&mut harness, desk, 1440, 900, "Code Stage")?;

    // 8. Click `<- Back to Inbox` -> returns cleanly to Inbox and dismisses return bar!
    click_desk_node(&mut harness, desk, DeskNode::chat(ChatPaneNode::BackToInboxBtn))?;
    assert_eq!(harness.state(desk)?.drawer_tab, DrawerTab::Queue);
    assert!(!harness.state(desk)?.show_back_to_inbox_bar());

    // 9. Verify Settings -> Agents colony controls (Ephemeral auto-archive, per-(provider, model) TTL, guardrails).
    click_desk_node(&mut harness, desk, DeskNode::Titlebar(TitlebarNode::PrefsBtn))?;
    click_desk_node(&mut harness, desk, DeskNode::settings(SettingsModalNode::SettingsTabAgentsBtn))?;
    let scroll_center = harness
        .state(desk)?
        .ui
        .laid(&DeskNode::settings(SettingsModalNode::SettingsContentScroll).path())
        .expect("settings scroll laid out")
        .rect
        .center();
    send_sandbox(
        &mut harness,
        desk,
        SandboxAction::WheelAt { at: scroll_center, delta: aethereal_math::Vec2::new(0.0, 500.0) },
    )?;
    click_desk_node(&mut harness, desk, DeskNode::settings(SettingsModalNode::EphemeralArchive1hBtn))?;
    send_sandbox(
        &mut harness,
        desk,
        SandboxAction::WheelAt { at: scroll_center, delta: aethereal_math::Vec2::new(0.0, 600.0) },
    )?;
    assert_eq!(harness.state(desk)?.colony_settings().ephemeral_auto_archive, EphemeralAutoArchive::Hour1);
    click_desk_node(&mut harness, desk, DeskNode::settings(SettingsModalNode::ColonyDepth6Btn))?;
    assert_eq!(harness.state(desk)?.colony_settings().max_depth, 6);
    click_desk_node(&mut harness, desk, DeskNode::settings(SettingsModalNode::ColonyCap32Btn))?;
    assert_eq!(harness.state(desk)?.colony_settings().autonomous_turn_cap, 32);

    let ttl_row =
        DeskNode::settings(SettingsModalNode::SettingsModelTtlList).path().child(Segment::Item(ItemKey::new(1)));
    let compact_btn: KeyPath = ttl_row.child(Segment::Place(2));
    let idle_btn: KeyPath = ttl_row.child(Segment::Place(3));
    click(&mut harness, &compact_btn)?;
    click(&mut harness, &idle_btn)?;
    run(&mut harness, 2);
    assert_eq!(harness.state(desk)?.colony_settings().model_ttl_rules[0].compaction, CompactionThreshold::Percent85);
    assert_eq!(harness.state(desk)?.colony_settings().model_ttl_rules[0].idle_cache_ttl, IdleCacheTtl::Minutes15);
    click_desk_node(&mut harness, desk, DeskNode::settings(SettingsModalNode::SettingsCloseBtn))?;

    Ok(())
}
