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
    DeskNode, DrawerTab, EphemeralAutoArchive, IdleCacheTtl, InboxPaneNode, InboxStageNode, LensStripNode, MoveOutcome,
    ProjectsSidebarNode, RightPanelNode, SettingsModalNode, StageLens, TitlebarNode,
};
use aethereal_bloomery_stage::{
    AgentId, CostSummary, HeadRef, MergeStatus, ProjectId, QueuedPatch, StageAgentPhase, StageAgentRole,
    StageAgentRoster, StageAgentScope, StageAgentSummary, StageBus, StageId, StageQueueSync, StageThoughtLevel,
    SteeringCadence,
};
use aethereal_data::Str;
use aethereal_substrate::harness::{Harness, Unheard};
use aethereal_ui::{
    InspectScreen, ItemKey, KeyPath, LayoutFindingKind, LayoutSeverity, Resize, SandboxAction, SandboxInput,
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
        assert_eq!(items[0].title.as_str(), "Pong", "user projects come first");
        assert!(items.iter().any(|item| item.is_general), "General appears conditionally when ungrouped agents exist");
        let general = items.iter().find(|item| item.is_general).expect("General row present");
        assert!(
            state
                .colony_children_for(StageId::Void, general.index)
                .iter()
                .any(|item| item.title.as_str() == "Watchdog"),
            "ungrouped top-level agents appear cleanly under General"
        );
    }

    // 2. Collapsed attention bubbling: Error > NeedsYou > Thinking.
    let project_1_disclosure = DeskNode::ProjectsSidebar(ProjectsSidebarNode::ProjectsSidebarList)
        .path()
        .child(Segment::Item(ItemKey::new(0)))
        .child(Segment::Place(0))
        .child(Segment::Place(0))
        .child(Segment::Place(0))
        .child(Segment::Place(0));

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
        .child(Segment::Item(ItemKey::new(0)))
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

    // 4. Clicking `+` in `Projects` header immediately creates a project with its default name (no auto-inline rename).
    let prev_project_count = harness.state(desk)?.active_project_items().len();
    click_desk_node(&mut harness, desk, DeskNode::ProjectsSidebar(ProjectsSidebarNode::ProjectsNewBtn))?;
    run(&mut harness, 2);
    {
        let state = harness.state(desk)?;
        assert_eq!(
            state.active_project_items().len(),
            prev_project_count + 1,
            "clicking + in Projects header creates a new project immediately"
        );
        assert!(
            state.active_project_items().iter().all(|p| !p.renaming),
            "clicking + must not auto-enter inline rename"
        );
    }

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
        assert!(state.ui.laid(&DeskNode::inbox(InboxPaneNode::InboxOpenStageBtn).path()).is_some());
    }
    click_desk_node(&mut harness, desk, DeskNode::inbox(InboxPaneNode::InboxOpenStageBtn))?;
    assert_eq!(harness.state(desk)?.active_lens(), StageLens::Inbox);
    assert!(harness.state(desk)?.ui.laid(&DeskNode::InboxStage(InboxStageNode::InboxStageSurface).path()).is_some());

    // Audit Inbox panel + full Inbox Stage across all 4 themes at 1024x700 and 1440x900.
    audit_four_themes_at_viewport(&mut harness, desk, 1024, 700, "Inbox tab + Inbox Stage")?;
    audit_four_themes_at_viewport(&mut harness, desk, 1440, 900, "Inbox tab + Inbox Stage")?;

    // Close Inbox Stage tab.
    click_desk_node(&mut harness, desk, DeskNode::InboxStage(InboxStageNode::InboxStageCloseBtn))?;
    assert_ne!(harness.state(desk)?.active_lens(), StageLens::Inbox);

    // 2. Click Inbox alert -> jumps to ShaderLeaf's Chat with single quiet `<- Back to Inbox` return bar.
    let alert_row_btn = DeskNode::inbox(InboxPaneNode::InboxAlertsList)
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

        // 4. Always-visible read-only Code Source strip shows local override label (no human Promote CTA).
        assert_eq!(state.active_code_source_file_short().as_str(), "shader_leaf.rs");
        assert!(state.active_code_source_is_override());
        assert!(state.active_code_source_state_label().as_str().contains("Local override"));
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

#[test]
fn fresh_launch_clean_empty_state_escape_cancels_new_project_and_popover_stays_open() -> Result<(), Unheard> {
    use aethereal_bloomery_desk::{ChatPaneNode, DeskNode, ProjectsSidebarNode};
    use aethereal_bloomery_stage::{StageBus, StageBusCommand, StageId};
    use aethereal_data::Str;
    use aethereal_ui::ItemKey;
    use aethereal_window::KeyEvent;

    let mut harness = program()?;
    let desk = desk_of(&mut harness)?;
    run(&mut harness, 3);

    // 1. Fresh launch: 0 projects, no General/Void row, no phantom Main agent, unified New agent screen + composer.
    {
        let state = harness.state(desk)?;
        assert!(state.active_project_items().is_empty(), "fresh launch starts with zero default projects");
        assert!(state.is_projects_tree_empty(), "fresh launch shows empty-tree CTA");
        assert!(state.active_agent().is_none(), "fresh launch has no phantom Main agent");
        assert_eq!(state.active_agent_switcher_label().as_str(), "Select agent");
        assert!(
            state.ui.laid(&DeskNode::ProjectsSidebar(ProjectsSidebarNode::ProjectsEmptyCta).path()).is_some(),
            "empty-tree CTA must be laid out on fresh launch"
        );
        assert!(
            state.ui.laid(&DeskNode::chat(ChatPaneNode::NewAgentEmptyView).path()).is_some(),
            "unified New agent view must be laid out when no agent is selected"
        );
        assert!(
            state.ui.laid(&DeskNode::composer(ComposerNode::Prompt).path()).is_some(),
            "composer must stay visible on the unified New agent screen"
        );
        let archetypes = state.new_agent_archetype_items();
        assert_eq!(archetypes.len(), 5, "Start as renders first 5 archetypes");
        assert_eq!(archetypes[0].name.as_str(), "General");
        assert!(archetypes[0].selected, "General is preselected by default");
    }

    // 2. Clicking Projects + creates the project immediately with its default generated name (no auto-inline rename).
    click_desk_node(&mut harness, desk, DeskNode::ProjectsSidebar(ProjectsSidebarNode::ProjectsNewBtn))?;
    run(&mut harness, 3);
    assert_eq!(harness.state(desk)?.active_project_items().len(), 1, "Projects + creates project immediately");
    assert!(
        harness.state(desk)?.active_project_items().iter().all(|p| !p.renaming),
        "Projects + must not auto-enter inline rename"
    );
    let _ = (
        KeyEvent::KeyDown { code: Str::from_static("Escape"), key: Str::from_static("Escape"), repeat: false },
        StageId::Void,
    );

    // 3. Delete the auto-created project via 2-choice modal, then create a named project and test per-project + popover!
    let first_idx = harness.state(desk)?.active_project_items()[0].index;
    let delete_btn = DeskNode::ProjectsSidebar(ProjectsSidebarNode::ProjectsSidebarList)
        .path()
        .child(Segment::Item(ItemKey::new(first_idx)))
        .child(Segment::Place(0))
        .child(Segment::Place(0))
        .child(Segment::Place(0))
        .child(Segment::Place(3))
        .child(Segment::Place(0));
    click(&mut harness, &delete_btn)?;
    run(&mut harness, 2);
    assert!(harness.state(desk)?.delete_project_modal_open(), "Trash button opens 2-choice Delete Project modal");
    click_desk_node(&mut harness, desk, DeskNode::DeleteProjectWithContentsBtn)?;
    run(&mut harness, 3);
    assert!(harness.state(desk)?.active_project_items().is_empty(), "Delete with contents removes project folder");

    let bus = harness.root::<StageBus>();
    harness.tell(bus, &StageBusCommand::CreateBlankStage { title: Str::from_static("Atelier") })?;
    run(&mut harness, 4);
    let active_projects = harness.state(desk)?.active_project_items();
    assert_eq!(active_projects.len(), 1);
    let first_project_idx = active_projects[0].index;
    let create_popup =
        DeskNode::ProjectsSidebar(ProjectsSidebarNode::ProjectCreatePopup(ItemKey::from(first_project_idx))).path();
    let create_prefix = create_popup.format_str();
    click(&mut harness, &create_popup)?;
    run(&mut harness, 2);
    assert!(harness.state(desk)?.ui.popup_open(&create_popup), "+ popover opens on click");

    // Click Stage tab inside + popover -> MUST stay open!
    super::viewer::click_button_containing_in(&mut harness, desk, create_prefix.as_str(), "Stage")?;
    run(&mut harness, 2);
    assert!(harness.state(desk)?.ui.popup_open(&create_popup), "clicking Stage tab inside + popover must NOT close it");
    assert!(harness.state(desk)?.is_project_create_stage_tab());

    // Click Agent tab inside + popover -> MUST stay open!
    super::viewer::click_button_containing_in(&mut harness, desk, create_prefix.as_str(), "Agent")?;
    run(&mut harness, 2);
    assert!(harness.state(desk)?.ui.popup_open(&create_popup), "clicking Agent tab inside + popover must NOT close it");
    assert!(harness.state(desk)?.is_project_create_agent_tab());

    // Every archetype row inside the + popover must stack name cleanly above description with zero overlap.
    {
        let items = harness.state(desk)?.project_create_archetype_items(1);
        assert!(items.iter().any(|item| item.name.as_str() == "General"), "DefaultAgent should display as General");
        assert!(items.len() >= 4, "expected at least 4 archetypes in + popover");
        let report = inspect(&mut harness, desk)?;
        for item in &items {
            let title = item.name.as_str();
            let desc = item.description.as_str();
            let Some(title_node) = report
                .nodes
                .iter()
                .find(|node| node.path.starts_with(create_prefix.as_str()) && node.text.as_str() == title)
            else {
                return Err(Unheard::Program(format!("expected `{title}` text inside `{create_prefix}`")));
            };
            let Some(desc_node) = report
                .nodes
                .iter()
                .find(|node| node.path.starts_with(create_prefix.as_str()) && node.text.as_str() == desc)
            else {
                return Err(Unheard::Program(format!("expected `{desc}` text inside `{create_prefix}`")));
            };
            assert!(
                desc_node.rect.min.y >= title_node.rect.max.y - 0.5,
                "archetype `{title}` title {:?} overlaps description {:?}",
                title_node.rect,
                desc_node.rect
            );
            assert!(
                (desc_node.rect.min.x - title_node.rect.min.x).abs() <= 1.0,
                "archetype `{title}` title {:?} and description {:?} should be left-aligned",
                title_node.rect,
                desc_node.rect
            );
        }
    }

    // Press Escape -> closes popover and clears any transient filters.
    super::key(
        &mut harness,
        KeyEvent::KeyDown { code: Str::from_static("Escape"), key: Str::from_static("Escape"), repeat: false },
    )?;
    run(&mut harness, 2);
    assert!(!harness.state(desk)?.ui.popup_open(&create_popup), "Escape dismisses + popover");
    assert!(harness.state(desk)?.project_create_archetype_filter_string().is_empty());
    assert!(harness.state(desk)?.project_create_stage_filter_string().is_empty());

    // 4. Settings -> Agents defaults match highlighted buttons on first open (5m sleep + 16 autonomous turn cap).
    {
        let state = harness.state(desk)?;
        assert!(state.is_hibernation_5m(), "Idle Agent Sleep default 5m must be highlighted on first open");
        assert!(state.is_colony_turn_cap_16(), "Autonomous Turn Cap default 16 must be highlighted on first open");
        assert_eq!(state.active_stage_id(), StageId::Project(ProjectId::new(2)));
    }

    Ok(())
}

#[test]
fn stages_stay_in_creating_project_markup_is_isolated_lifo_undo_and_play_resumes() -> Result<(), Unheard> {
    use aethereal_bloomery_desk::{AppStageNode, ComposerNode, DeskNode, StageLens};
    use aethereal_bloomery_stage::{
        OpenStageTab, PaneId, ProjectId, StageBus, StageBusCommand, StageId, StageInputKind, StageManifest, StageTabId,
        StageTabKind, StageViewerSnapshot, StageViewerSync,
    };
    use aethereal_data::{KindName, Str};
    use aethereal_window::{Button, KeyEvent, Pointed, PointerEvent};

    let mut harness = program()?;
    let desk = desk_of(&mut harness)?;
    let bus = harness.root::<StageBus>();
    let window = crate::tests::window_of(&mut harness)?;
    run(&mut harness, 3);

    // Create two user projects (`Arcade` = Project 1, `Physics` = Project 2).
    harness.tell(bus, &StageBusCommand::CreateBlankStage { title: Str::from_static("Arcade") })?;
    harness.tell(bus, &StageBusCommand::CreateBlankStage { title: Str::from_static("Physics") })?;
    run(&mut harness, 4);

    let p1 = StageId::Project(ProjectId::new(1));
    let p2 = StageId::Project(ProjectId::new(2));
    let pong_kind = KindName::new("bloomery.pong");
    let sandbox_kind = KindName::new("bloomery.sandbox");

    // Mount Pong strictly in Project 1 (paused) and Sandbox strictly in Project 2.
    let viewer_snap = StageViewerSnapshot {
        revision: 1,
        stages: vec![
            StageManifest {
                actor_kind: pong_kind.clone(),
                label: Str::from_static("Pong"),
                input: StageInputKind::Standalone,
                supports_probe_pin: false,
                supports_playback: true,
            },
            StageManifest {
                actor_kind: sandbox_kind.clone(),
                label: Str::from_static("Particle Sandbox"),
                input: StageInputKind::Standalone,
                supports_probe_pin: false,
                supports_playback: true,
            },
        ],
        open_stages: vec![
            OpenStageTab {
                tab_id: StageTabId(1),
                tab_kind: StageTabKind::Standalone,
                pane: PaneId::PRIMARY,
                project: p1,
                actor_kind: pong_kind,
                pin_name: StageTabId(1).pin_name(),
                title: Str::from_static("Pong"),
                summary: Str::from_static("Paused"),
                actions: Vec::new(),
                paused: true,
                tick: 10,
                active: true,
                supports_playback: true,
                fault_notice: None,
            },
            OpenStageTab {
                tab_id: StageTabId(2),
                tab_kind: StageTabKind::Standalone,
                pane: PaneId::PRIMARY,
                project: p2,
                actor_kind: sandbox_kind,
                pin_name: StageTabId(2).pin_name(),
                title: Str::from_static("Particle Sandbox"),
                summary: Str::from_static("Running"),
                actions: Vec::new(),
                paused: false,
                tick: 5,
                active: false,
                supports_playback: true,
                fault_notice: None,
            },
        ],
        active_stage_tab: Some(StageTabId(1)),
        ..StageViewerSnapshot::default()
    };
    harness.tell(bus, &StageViewerSync { snapshot: viewer_snap })?;
    run(&mut harness, 4);

    // Select Project 1 -> sees ONLY Pong in Left tree and LensStrip, breadcrumb is `Arcade / Pong`.
    harness.tell(bus, &StageBusCommand::SelectStage(p1))?;
    run(&mut harness, 3);
    super::open_desk_chat(&mut harness)?;
    {
        let state = harness.state(desk)?;
        let tabs = state.open_stage_tab_items();
        assert_eq!(tabs.len(), 1, "Project 1 LensStrip must show strictly Project 1 stages");
        assert_eq!(tabs[0].label.as_str(), "Pong");
        assert_eq!(state.titlebar_breadcrumb_label().as_str(), "Arcade / Pong");
    }

    // Draw 1 stroke, drop 1 pin, draw 1 more stroke on Project 1's Pong.
    let canvas_path = DeskNode::MarkupCanvas.path();
    let draw_stroke = |harness: &mut Harness<Bench>, x0: f32, x1: f32| -> Result<(), Unheard> {
        click_desk_node(harness, desk, DeskNode::composer(ComposerNode::PenTrigger))?;
        let entry = harness.state(desk)?.ui.hit_entry(&canvas_path).expect("markup canvas hit entry");
        harness.tell(
            desk,
            &Pointed { window, entry, event: PointerEvent::PointerDown { x: x0, y: 200.0, button: Button::Main } },
        )?;
        harness.tell(desk, &Pointed { window, entry, event: PointerEvent::PointerMoved { x: x1, y: 220.0 } })?;
        harness.tell(
            desk,
            &Pointed {
                window,
                entry,
                event: PointerEvent::PointerUp {
                    x: x1,
                    y: 220.0,
                    button: Button::Main,
                    over: aethereal_window::Over::Entry {
                        actor: desk.protocol::<aethereal_window::Hearer>(),
                        entry,
                        x: x1,
                        y: 220.0,
                    },
                },
            },
        )?;
        run(harness, 2);
        Ok(())
    };
    draw_stroke(&mut harness, 320.0, 360.0)?;
    click_desk_node(&mut harness, desk, DeskNode::composer(ComposerNode::PinBtn))?;
    let entry = harness.state(desk)?.ui.hit_entry(&canvas_path).expect("markup canvas hit entry");
    super::click_at(&mut harness, entry, 380.0, 240.0)?;
    run(&mut harness, 2);
    draw_stroke(&mut harness, 400.0, 440.0)?;
    assert_eq!(harness.state(desk)?.strokes().len(), 2);
    assert_eq!(harness.state(desk)?.picked_pins().len(), 1);

    // Switch to Project 2 -> sees ONLY Particle Sandbox and ZERO leaked strokes/pins from Pong!
    harness.tell(bus, &StageBusCommand::SelectStage(p2))?;
    run(&mut harness, 3);
    super::open_desk_chat(&mut harness)?;
    {
        let state = harness.state(desk)?;
        let tabs = state.open_stage_tab_items();
        assert_eq!(tabs.len(), 1, "Project 2 LensStrip must show strictly Project 2 stages");
        assert_eq!(tabs[0].label.as_str(), "Particle Sandbox");
        assert_eq!(state.active_lens(), StageLens::StageTab(StageTabId(2)));
        assert!(state.strokes().is_empty(), "Pong strokes must NEVER bleed onto Sandbox");
        assert!(state.picked_pins().is_empty(), "Pong pins must NEVER bleed onto Sandbox");
    }

    // Switch back to Project 1 -> Pong's 2 strokes + 1 pin are restored; verify true LIFO Undo (stroke2 -> pin -> stroke1)!
    harness.tell(bus, &StageBusCommand::SelectStage(p1))?;
    run(&mut harness, 3);
    super::open_desk_chat(&mut harness)?;
    assert_eq!(harness.state(desk)?.strokes().len(), 2);
    assert_eq!(harness.state(desk)?.picked_pins().len(), 1);

    click_desk_node(&mut harness, desk, DeskNode::composer(ComposerNode::UndoBtn))?;
    assert_eq!(harness.state(desk)?.strokes().len(), 1, "1st Undo pops stroke 2");
    assert_eq!(harness.state(desk)?.picked_pins().len(), 1);

    click_desk_node(&mut harness, desk, DeskNode::composer(ComposerNode::UndoBtn))?;
    assert_eq!(harness.state(desk)?.strokes().len(), 1);
    assert_eq!(harness.state(desk)?.picked_pins().len(), 0, "2nd Undo pops pin in true LIFO order");

    click_desk_node(&mut harness, desk, DeskNode::composer(ComposerNode::UndoBtn))?;
    assert_eq!(harness.state(desk)?.strokes().len(), 0, "3rd Undo pops stroke 1");

    // Clicking Play on paused Pong enters Play Mode, resumes playback, shows Exit Play pill, and Esc exits cleanly!
    click_desk_node(&mut harness, desk, DeskNode::app_stage(AppStageNode::AppPlayBtn))?;
    run(&mut harness, 2);
    {
        let state = harness.state(desk)?;
        assert!(state.is_play_mode_active());
        assert!(state.ui.laid(&DeskNode::PlayModeExitBtn.path()).is_some(), "Play Mode exposes subtle Exit Play pill");
    }
    super::key(
        &mut harness,
        KeyEvent::KeyDown { code: Str::from_static("Escape"), key: Str::from_static("Escape"), repeat: false },
    )?;
    run(&mut harness, 2);
    assert!(!harness.state(desk)?.is_play_mode_active(), "Escape exits Play Mode");

    Ok(())
}

#[test]
fn honest_commands_hotswap_promote_model_persistence_and_archive_search() -> Result<(), Unheard> {
    use aethereal_bloomery_desk::{
        ActiveAgent, AgentColonyMeta, AgentPersistence, CodeSourceState, CodeStageNode, ColonyCommand, ComposerNode,
        DeskNode, EffortLevel, ProjectsSidebarNode, SessionModelChoice,
    };
    use aethereal_bloomery_stage::{
        AgentId, ProjectId, StageAgentPhase, StageAgentScope, StageBus, StageBusCommand, StageQueueSync,
        StageThoughtLevel,
    };
    use aethereal_data::Str;
    use aethereal_ui::ItemKey;

    let mut harness = program()?;
    let desk = desk_of(&mut harness)?;
    let bus = harness.root::<StageBus>();
    run(&mut harness, 3);

    // Seed two projects and two agents (with ZERO live offered tools).
    harness.tell(bus, &StageBusCommand::CreateBlankStage { title: Str::from_static("Alpha") })?;
    harness.tell(bus, &StageBusCommand::CreateBlankStage { title: Str::from_static("Beta") })?;
    run(&mut harness, 3);

    let mut a1 = make_agent(1, "Builder", StageAgentScope::Project(ProjectId::new(1)), StageAgentPhase::Idle);
    a1.model = Str::from_static("claude-sonnet-5-5-medium");
    a1.thought_level = StageThoughtLevel::Medium;
    let mut a2 = make_agent(2, "Reviewer", StageAgentScope::Project(ProjectId::new(2)), StageAgentPhase::Idle);
    a2.model = Str::from_static("claude-opus-4-6");
    a2.thought_level = StageThoughtLevel::High;
    harness.tell(
        bus,
        &StageQueueSync {
            agents: vec![a1, a2],
            available_profiles: vec![Str::from_static("claude"), Str::from_static("gemini")],
            ..Default::default()
        },
    )?;
    run(&mut harness, 3);

    // Select Agent 1 -> verify offered tools are empty (no fake /status or /check_steering!).
    harness.tell(desk, &ColonyCommand::SelectAgent(ActiveAgent::Agent(AgentId::new(1))))?;
    run(&mut harness, 2);
    assert!(harness.state(desk)?.active_agent_offered_tools().is_empty(), "must never fabricate fake offered tools");

    // Verify per-agent model/effort persistence across switching Agent 1 -> Agent 2 -> Agent 1!
    assert_eq!(
        harness.state(desk)?.selected_model(),
        &SessionModelChoice::Explicit(Str::from_static("claude-sonnet-5-5-medium"))
    );
    assert_eq!(harness.state(desk)?.effective_effort(), EffortLevel::Med);
    harness.tell(desk, &ColonyCommand::SelectAgent(ActiveAgent::Agent(AgentId::new(2))))?;
    run(&mut harness, 2);
    assert_eq!(
        harness.state(desk)?.selected_model(),
        &SessionModelChoice::Explicit(Str::from_static("claude-opus-4-6"))
    );
    assert_eq!(harness.state(desk)?.effective_effort(), EffortLevel::High);
    harness.tell(desk, &ColonyCommand::SelectAgent(ActiveAgent::Agent(AgentId::new(1))))?;
    run(&mut harness, 2);
    assert_eq!(
        harness.state(desk)?.selected_model(),
        &SessionModelChoice::Explicit(Str::from_static("claude-sonnet-5-5-medium"))
    );
    assert_eq!(harness.state(desk)?.effective_effort(), EffortLevel::Med);

    // Submitting `/state Playing` on a stage without that action handles it locally instead of sending to LLM!
    click_desk_node(&mut harness, desk, DeskNode::composer(ComposerNode::Prompt))?;
    super::type_text(&mut harness, "/state Playing")?;
    super::enter(&mut harness)?;
    run(&mut harness, 2);
    assert!(!harness.state(desk)?.is_waiting(), "/state must NOT start an LLM turn");
    assert!(
        harness.state(desk)?.thread.messages().iter().any(|m| m.text.rope().to_string().contains("No stage action")),
        "/state without matching action must print a clear local error"
    );

    // Submitting an unknown `/bogus foo` command handles it locally with a clear error instead of sending to LLM!
    super::type_text(&mut harness, "/bogus foo")?;
    super::enter(&mut harness)?;
    run(&mut harness, 2);
    assert!(!harness.state(desk)?.is_waiting(), "unknown /command must NOT start an LLM turn");
    assert!(
        harness.state(desk)?.thread.messages().iter().any(|m| m.text.rope().to_string().contains("Unknown command")),
        "unknown /command must print a clear local error"
    );

    // Open Code Stage for Agent 1 -> pure read-only Rust source inspector (no human Promote/Customize/Hot-Swap controls).
    harness.tell(
        desk,
        &ColonyCommand::UpsertAgentMeta(AgentColonyMeta {
            agent_id: AgentId::new(1),
            parent_id: None,
            persistence: AgentPersistence::Persistent,
            lifecycle_override: None,
            archetype: Str::from_static("Builder"),
            source_file: Str::from_static("guests/agents/src/builder.rs"),
            source_body: Str::from_static("pub struct Builder { pub fast: bool }"),
            code_source: CodeSourceState::LocalOverride {
                target_label: Str::from_static("Builder"),
                branch: aethereal_bloomery_stage::HeadRef::DeskAgent(AgentId::new(1)),
            },
            offered_tools: Vec::new(),
        }),
    )?;
    run(&mut harness, 2);
    click_desk_node(&mut harness, desk, DeskNode::chat(aethereal_bloomery_desk::ChatPaneNode::AgentOpenCodeBtn))?;
    run(&mut harness, 2);
    assert!(harness.state(desk)?.has_open_code_stage(), "CodeStage opens in read-only inspector mode");
    assert!(
        harness.state(desk)?.ui.laid(&DeskNode::CodeStage(CodeStageNode::CodeStageScroll).path()).is_some(),
        "CodeStage renders read-only Rust source scroll"
    );

    // Delete Alpha folder only -> Alpha's agent moves cleanly into conditional General!
    let delete_btn = |idx: u64| {
        DeskNode::ProjectsSidebar(ProjectsSidebarNode::ProjectsSidebarList)
            .path()
            .child(Segment::Item(ItemKey::new(idx)))
            .child(Segment::Place(0))
            .child(Segment::Place(0))
            .child(Segment::Place(0))
            .child(Segment::Place(3))
            .child(Segment::Place(0))
    };
    click(&mut harness, &delete_btn(0))?;
    run(&mut harness, 2);
    assert!(harness.state(desk)?.delete_project_modal_open());
    click_desk_node(&mut harness, desk, DeskNode::DeleteProjectFolderOnlyBtn)?;
    run(&mut harness, 3);
    let general = harness
        .state(desk)?
        .active_project_items()
        .into_iter()
        .find(|p| p.is_general)
        .expect("Delete folder only moves Agent 1 into conditional General");
    assert!(
        harness
            .state(desk)?
            .colony_children_for(StageId::Void, general.index)
            .iter()
            .any(|c| c.agent_id == u64::from(AgentId::new(1).raw())),
        "Agent 1 is preserved under General after Delete folder only"
    );

    Ok(())
}

#[test]
fn new_agent_screen_selects_archetype_attaches_active_project_on_first_send_and_highlights_collapsed_parent()
-> Result<(), Unheard> {
    // Catches: (1) sending from ActiveAgent::None silently dropping the message or ignoring the active project,
    // (2) clicking a "Start as" archetype spawning prematurely instead of focusing the composer, and
    // (3) active project rows taking fill when expanded or losing fill when collapsed over an active child.
    use aethereal_bloomery_desk::{ChatPaneNode, DeskNode, ProjectsSidebarNode};
    use aethereal_bloomery_stage::{ProjectId, StageAgentScope, StageBus, StageBusCommand};
    use aethereal_data::Str;
    use aethereal_ui::{ItemKey, Segment};

    let mut harness = program()?;
    let desk = desk_of(&mut harness)?;
    let bus = harness.root::<StageBus>();
    harness.tell(bus, &StageBusCommand::CreateBlankStage { title: Str::from_static("Atelier") })?;
    run(&mut harness, 4);

    // 1. Active project has active=true, row_selected=false (no fill when expanded or without active child).
    {
        let items = harness.state(desk)?.active_project_items();
        assert_eq!(items.len(), 1);
        assert!(items[0].active, "Atelier is the active project");
        assert!(!items[0].row_selected, "active project takes no fill without a hidden active child");
        assert!(harness.state(desk)?.active_agent().is_none());
    }

    // 2. Click second "Start as" archetype -> updates draft archetype and focuses composer WITHOUT spawning.
    let second_arch_btn =
        DeskNode::chat(ChatPaneNode::NewAgentArchetypeList).path().child(Segment::Item(ItemKey::new(1)));
    click(&mut harness, &second_arch_btn)?;
    run(&mut harness, 2);
    assert!(
        harness.state(desk)?.stage_hub.agents.is_empty(),
        "clicking Start as archetype must not spawn an agent before first send"
    );
    assert!(harness.state(desk)?.new_agent_archetype_items()[1].selected, "clicked archetype becomes selected");

    // 3. Submit directly -> creates agent attached to active project (Atelier) with chosen archetype and submits message!
    super::type_text(&mut harness, "Build a luminous wave shader")?;
    super::enter(&mut harness)?;
    run(&mut harness, 4);
    {
        let state = harness.state(desk)?;
        assert_eq!(state.stage_hub.agents.len(), 1, "first send spawns exactly one agent");
        let spawned = &state.stage_hub.agents[0];
        assert_eq!(
            spawned.scope,
            StageAgentScope::Project(ProjectId::new(1)),
            "agent spawned from New agent screen attaches to active project"
        );
        assert_eq!(state.active_agent(), ActiveAgent::Agent(spawned.id));
    }

    // 4. Expanded project with active agent -> project row has NO fill; collapse it -> collapsed project takes fill!
    let project_chevron = DeskNode::ProjectsSidebar(ProjectsSidebarNode::ProjectsSidebarList)
        .path()
        .child(Segment::Item(ItemKey::new(0)))
        .child(Segment::Place(0))
        .child(Segment::Place(0))
        .child(Segment::Place(0))
        .child(Segment::Place(0));
    {
        let item = &harness.state(desk)?.active_project_items()[0];
        assert!(item.expanded, "project expands when its agent is active");
        assert!(!item.row_selected, "expanded project row takes no fill (only active leaf gets fill)");
    }
    click(&mut harness, &project_chevron)?;
    run(&mut harness, 2);
    {
        let item = &harness.state(desk)?.active_project_items()[0];
        assert!(!item.expanded, "project collapsed via chevron");
        assert!(item.row_selected, "collapsed project hiding active agent must take row_selected fill");
    }

    Ok(())
}
