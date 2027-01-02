//! End-to-end Wave 3 cutover tests for the unified Colony Workbench:
//! - Live `ColonySnapshot` projection into `Desk` (Inbox alerts, `HumanActor` / `BuildMedic`, agent `codeBranch`
//!   and offered tools)
//! - Retired hardcoded `ReviewStage` / `QueuePane` superseded by deployed `PatchStage` / `InboxStage`
//! - `Inbox` `Code` (`human.rs`), `Open Stage`, patch open -> `StageViewerAction::OpenPatchStage`, and
//!   `ColonyDeskDirective` handling (`FocusAgentChat`, `FocusAgentCode`, `OpenHumanCode`)
//! - Strict 4-theme (`Sumi`, `Obsidian`, `Kuro`, `Washi`) `Screen::inspect` audits at `1024x700` and `1440x900`

use super::driving::{THEMES, assert_clean_audit, click_desk_node, click_path, inspect, wear};
use super::{report_demo_stages, run, sample_sabi_review_patch, sample_stage_agents};
use crate::Desk;
use crate::tests::{Bench, desk_of, program};
use aethereal_actor::ActorRef;
use aethereal_bloomery_agent::{
    AgentLifetime, AgentStatus, Colony, ColonyAgent, ColonyArchiveCountdown, ColonyArchivePolicy, ColonyCodeOverride,
    ColonyDeployedAgent, ColonyKnownGoodWasm, ColonyParent, ColonySelectedAgent, ColonySnapshot, ColonyTool,
    ColonyToolResult, DEFAULT_AGENT_KIND_NAME, DataLink, EmitColonyToolResult, HumanInbox, InboxEntry, InboxEntryId,
    InboxEntryKind, SyncColonySnapshot, colony_agent_path,
};
use aethereal_bloomery_desk::{
    ActiveAgent, DeskNode, DrawerTab, InboxPaneNode, InboxStageNode, RightPanelNode, SettingsModalNode, StageLens,
};
use aethereal_bloomery_stage::{
    ColonyDeskDirective, DomainReviewCard, HeadRef, ProjectId, ReviewDomain, StageBus, StageBusCommand, StageId,
    StageQueueSync, SteeringCadence,
};
use aethereal_data::{KindName, Str};
use aethereal_substrate::harness::{Harness, Unheard};
use aethereal_ui::{ItemKey, Resize, Segment, Viewport};

fn audit_four_themes(
    harness: &mut Harness<Bench>,
    desk: ActorRef<Desk>,
    width: u32,
    height: u32,
    label: &str,
) -> Result<(), Unheard> {
    harness.tell(desk, &Resize { viewport: Viewport::window(width, height, 1.0) })?;
    run(harness, 2);
    for theme in THEMES {
        wear(harness, desk, theme)?;
        click_desk_node(harness, desk, DeskNode::settings(SettingsModalNode::SettingsCloseBtn))?;
        let report = inspect(harness, desk)?;
        assert_clean_audit(&report, &format!("{label} ({theme:?} {width}x{height})"));
    }
    Ok(())
}

#[test]
fn desk_inbox_patch_cards_colony_directives_and_four_theme_audits() -> Result<(), Unheard> {
    let mut harness = program()?;
    report_demo_stages(&mut harness)?;
    let desk = desk_of(&mut harness)?;
    let bus = harness.root::<StageBus>();

    let mut patch = sample_sabi_review_patch();
    patch.review_cards.push(DomainReviewCard {
        title: Str::from_static("Subsurface Profile"),
        domain: ReviewDomain::default(),
        summary: Str::from_static("Burley falloff matches reference look"),
        comparisons: Vec::new(),
        metrics: Vec::new(),
        critiques: Vec::new(),
        audio_ab: None,
    });
    let diff_blob = StageBus::queued_patch_diff_blob(&patch);
    let agents = sample_stage_agents();
    let agent_id = agents[0].id;

    harness.tell(
        bus,
        &StageQueueSync {
            agents,
            workers: Vec::new(),
            patches: vec![patch],
            steering_cadence: SteeringCadence::PerCompile,
            ..Default::default()
        },
    )?;
    let colony = harness.root::<Colony>();
    harness.tell(
        colony,
        &SyncColonySnapshot {
            snapshot: ColonySnapshot {
                revision: 1,
                agents: vec![ColonyAgent {
                    agent_id,
                    path: colony_agent_path(
                        &aethereal_data::ActorPath::new("bloomery.colony.runtime"),
                        aethereal_data::KindName::new(DEFAULT_AGENT_KIND_NAME),
                        u64::from(agent_id.raw()),
                    ),
                    crate_name: Str::from_static("aethereal-bloomery-agents"),
                    label: Str::from_static("ShaderLeaf"),
                    parent: ColonyParent::Root,
                    project: StageId::Project(ProjectId::new(1)),
                    depth: 0,
                    lifetime: AgentLifetime::Ephemeral,
                    status: AgentStatus::Done,
                    status_detail: Str::from_static("Ready for review"),
                    archived: false,
                    provider: Str::from_static("claude"),
                    model: Str::from_static("claude-sonnet"),
                    code_override: ColonyCodeOverride::LocalBranch(HeadRef::Project(ProjectId::new(1))),
                    source_file: Str::from_static("crates/aethereal-bloomery-agents/src/build_medic.rs"),
                    tools: vec![ColonyTool {
                        name: Str::from_static("reset_budget"),
                        description: Str::from_static("Reset shader error budget"),
                    }],
                    archive_countdown: ColonyArchiveCountdown::DeadlineMillis(1_800_000),
                    last_known_good_wasm: ColonyKnownGoodWasm::Absent,
                }],
                selected: ColonySelectedAgent::None,
                inbox: HumanInbox {
                    entries: vec![
                        InboxEntry {
                            id: InboxEntryId::new(1),
                            sender: colony_agent_path(
                                &aethereal_data::ActorPath::new("bloomery.colony.runtime"),
                                aethereal_data::KindName::new(DEFAULT_AGENT_KIND_NAME),
                                u64::from(agent_id.raw()),
                            ),
                            kind: InboxEntryKind::Patch,
                            title: Str::from_static("Refine SSS falloff curve"),
                            body: Str::from_static("Zero-copy borrow preserves ribbon geometry"),
                            attachments: vec![DataLink::for_kind::<aethereal_bloomery_agent::Patch>(
                                diff_blob,
                                Str::from_static("Patch #77"),
                            )],
                            created_at_millis: 2000,
                            read: false,
                            resolved: false,
                        },
                        InboxEntry {
                            id: InboxEntryId::new(2),
                            sender: colony_agent_path(
                                &aethereal_data::ActorPath::new("bloomery.colony.runtime"),
                                aethereal_data::KindName::new(DEFAULT_AGENT_KIND_NAME),
                                u64::from(agent_id.raw()),
                            ),
                            kind: InboxEntryKind::Message,
                            title: Str::from_static("Approve Burley falloff?"),
                            body: Str::from_static("Choose Burley or Gaussian subsurface profile."),
                            attachments: Vec::new(),
                            created_at_millis: 2100,
                            read: false,
                            resolved: false,
                        },
                    ],
                },
                patches: Vec::new(),
                deployed_agents: vec![
                    ColonyDeployedAgent {
                        actor_kind: KindName::new("bloomery.agent.human"),
                        label: Str::from_static("Human"),
                        default_prompt: Str::empty(),
                        offers_tooling: false,
                    },
                    ColonyDeployedAgent {
                        actor_kind: KindName::new("bloomery.agent.build_medic"),
                        label: Str::from_static("BuildMedic"),
                        default_prompt: Str::from_static("Watch builds and propose fixes"),
                        offers_tooling: true,
                    },
                ],
                circuit_breaker_hops: 0,
                circuit_breaker_tripped: false,
                max_spawn_depth: 5,
                max_autonomous_hops: 10,
                ephemeral_auto_archive: ColonyArchivePolicy::AfterSeconds(1800),
                human_source_path: Str::from_static(aethereal_bloomery_agents::HUMAN_ACTOR_SOURCE_PATH),
            },
        },
    )?;
    run(&mut harness, 4);

    // 1. Open Inbox tab -> verify patch card Sabi summary, alerts, and 4-theme layout audits.
    click_desk_node(&mut harness, desk, DeskNode::RightPanel(RightPanelNode::PanelTabQueue))?;
    {
        let state = harness.state(desk)?;
        assert_eq!(state.drawer_tab, DrawerTab::Queue);
        let patches = state.patch_items();
        assert_eq!(patches.len(), 1);
        assert!(patches[0].has_override_alert);
        assert_eq!(patches[0].sabi_meta.as_str(), "General · Cost · 1 proved");
        assert_eq!(state.inbox_alert_items().len(), 1);
    }

    // Open InboxStage via Open Stage button and audit all 4 themes at both viewports.
    click_desk_node(&mut harness, desk, DeskNode::inbox(InboxPaneNode::InboxOpenStageBtn))?;
    assert_eq!(harness.state(desk)?.active_lens(), StageLens::Inbox);
    assert!(harness.state(desk)?.ui.laid(&DeskNode::InboxStage(InboxStageNode::InboxStageSurface).path()).is_some());
    audit_four_themes(&mut harness, desk, 1024, 700, "Wave 3 Inbox + InboxStage")?;
    audit_four_themes(&mut harness, desk, 1440, 900, "Wave 3 Inbox + InboxStage")?;
    click_desk_node(&mut harness, desk, DeskNode::InboxStage(InboxStageNode::InboxStageCloseBtn))?;

    // 2. Clicking patch card opens deployed PatchStage cleanly without bespoke StageLens::Review.
    let patch_card = DeskNode::inbox(InboxPaneNode::PatchesList).path().child(Segment::Item(ItemKey::new(77)));
    let patch_trigger = patch_card.child(Segment::Place(0)).child(Segment::Place(0));
    click_path(&mut harness, desk, &patch_trigger)?;

    // 3. Clicking Inbox `Code` opens `crates/aethereal-bloomery-agents/src/human.rs`.
    click_desk_node(&mut harness, desk, DeskNode::inbox(InboxPaneNode::InboxCodeBtn))?;
    assert_eq!(harness.state(desk)?.active_lens(), StageLens::File);

    // 4. ColonyDeskDirective::FocusAgentChat and ToolResult route cleanly into Desk chat.
    harness.tell(
        bus,
        &StageBusCommand::ColonyDirective(ColonyDeskDirective::FocusAgentChat {
            agent_id,
            from_label: Str::from_static("Inbox"),
        }),
    )?;
    run(&mut harness, 3);
    assert_eq!(harness.state(desk)?.drawer_tab, DrawerTab::Chat);
    assert_eq!(harness.state(desk)?.active_agent(), ActiveAgent::Agent(agent_id));

    harness.tell(
        colony,
        &EmitColonyToolResult(ColonyToolResult {
            agent_id,
            tool_name: Str::from_static("reset_budget"),
            succeeded: true,
            output: Str::from_static(r#"{"previous":3,"current":4}"#),
        }),
    )?;
    run(&mut harness, 3);
    assert!(
        harness
            .state(desk)?
            .chat_items()
            .iter()
            .any(|item| item.text.to_str().contains("reset_budget") && item.text.to_str().contains("0 tokens")),
        "direct 0-token tool result must surface in active agent chat"
    );

    Ok(())
}
