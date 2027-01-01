//! Headless state, layout-audit, and Tier 3 agent-port prompt dispatch tests for Bloomery's stage upgrade UX.

use super::{program, run};
use crate::Desk;
use crate::tests::{Bench, desk_of, program_with_guests};
use aethereal_actor::{ActorRef, Answered};
use aethereal_bloomery_desk::{
    ActiveAgent, AgentConnectionNotice, ChatPaneNode, ChatRole, DeskNode, LensStripNode, ProjectsSidebarNode,
    STAGE_UPGRADE_FAILED_PROMPT, SettingsModalNode, TitlebarNode,
};
use aethereal_bloomery_stage::{
    HeadRef, ProjectId, ProjectRosterChanged, ProjectRosterState, StageAgentScope, StageBus, StageId,
    StageUpgradeNotice, StageUpgradeState, SyncProjectRoster,
};
use aethereal_data::Str;
use aethereal_substrate::harness::{Harness, Unheard};
use aethereal_ui::{
    InspectScreen, ItemKey, LayoutFindingKind, LayoutSeverity, SandboxAction, SandboxInput, ScreenInspected, Segment,
};

fn inspect(harness: &mut Harness<Bench>, desk: ActorRef<Desk>) -> Result<ScreenInspected, Unheard> {
    Ok(harness.state(desk)?.ui.inspect(&InspectScreen::default()))
}

fn send_sandbox(harness: &mut Harness<Bench>, desk: ActorRef<Desk>, action: SandboxAction) -> Result<(), Unheard> {
    let asked = harness.ask(desk, &SandboxInput { action })?;
    let Answered::Yes(_) = harness.answer(asked)? else {
        return Err(Unheard::Program(String::from("SandboxInput unanswered")));
    };
    run(harness, 3);
    Ok(())
}

fn click_desk_node(harness: &mut Harness<Bench>, desk: ActorRef<Desk>, node: DeskNode) -> Result<(), Unheard> {
    send_sandbox(harness, desk, SandboxAction::ClickPath { path: node.path().format_str() })
}

const ARCADE_PROJECT: ProjectId = ProjectId::new(10);
const RUNNER_PROJECT: ProjectId = ProjectId::new(11);

fn rebuilding_notice(stage: ProjectId, kind: &'static str, crate_dir: &'static str) -> StageUpgradeNotice {
    StageUpgradeNotice {
        state: StageUpgradeState::Rebuilding {
            stage,
            kind: Str::from_static(kind),
            branch: HeadRef::EngineMain,
            crate_dir: Str::from_static(crate_dir),
        },
    }
}

fn assert_clean_audit(report: &ScreenInspected, label: &str) {
    let errors: Vec<_> = report.findings.iter().filter(|finding| finding.severity == LayoutSeverity::Error).collect();
    assert!(errors.is_empty(), "{label}: expected zero Screen::inspect errors, got: {errors:?}");
    let blends: Vec<_> =
        report.findings.iter().filter(|finding| finding.kind == LayoutFindingKind::PopupSurfaceBlend).collect();
    assert!(blends.is_empty(), "{label}: expected zero PopupSurfaceBlend findings, got: {blends:?}");
}

fn assert_lens_strip_has_no_upgrade_placeholders(
    report: &ScreenInspected,
    desk_state: &Desk,
    forbidden_stage: &str,
    label: &str,
) {
    let strip_path = DeskNode::LensStrip(LensStripNode::StageLensStrip).path();
    assert!(
        desk_state.ui.laid(&strip_path).is_some(),
        "{label}: StageLensStrip must be laid out so placeholder check is non-vacuous"
    );
    let prefix = strip_path.format_str();
    let strip_texts: Vec<&str> = report
        .nodes
        .iter()
        .filter(|node| node.path.as_str().starts_with(prefix.as_str()) && !node.text.is_empty())
        .map(|node| node.text.as_str())
        .collect();
    for text in &strip_texts {
        assert!(
            !text.contains("Rebuilding") && !text.contains("Out of date") && !text.contains(forbidden_stage),
            "{label}: StageLensStrip must contain only live clickable tabs, found {text:?} in {strip_texts:?}"
        );
    }
}

fn assert_titlebar_rebuild_status_geometry(desk_state: &Desk, report: &ScreenInspected, expected_label: &str) {
    let titlebar =
        desk_state.ui.laid(&DeskNode::Titlebar(TitlebarNode::StudioTitlebar).path()).expect("titlebar laid out");
    let projects_btn = desk_state
        .ui
        .laid(&DeskNode::Titlebar(TitlebarNode::ProjectsSidebarBtn).path())
        .expect("projects_sidebar_btn laid out");
    let status_row = desk_state
        .ui
        .laid(&DeskNode::Titlebar(TitlebarNode::StageRebuildStatus).path())
        .expect("quiet titlebar rebuild status laid out");
    let drag = desk_state.ui.laid(&DeskNode::Titlebar(TitlebarNode::TitlebarDrag).path()).expect("drag slot laid out");
    assert!(status_row.rect.width() > 0.0 && status_row.rect.height() > 0.0);
    assert!(status_row.rect.min.x >= projects_btn.rect.max.x, "rebuild status sits cleanly beside Projects button");
    assert!(status_row.rect.max.x <= drag.rect.min.x, "rebuild status never overlaps the center titlebar drag slot");
    assert!(status_row.rect.max.y <= titlebar.rect.max.y, "rebuild status stays inside the 36px titlebar");

    let status_text_path = DeskNode::Titlebar(TitlebarNode::StageRebuildStatusText).path().format_str();
    let status_node = report
        .nodes
        .iter()
        .find(|node| node.path == status_text_path)
        .expect("StageRebuildStatusText node rendered in titlebar");
    assert_eq!(status_node.text.as_str(), expected_label);
}

#[test]
fn stage_upgrade_rebuilding_stays_out_of_lens_strip_shows_quiet_titlebar_status_and_clears_on_ready()
-> Result<(), Unheard> {
    // Catches background stage rebuilds rendering disabled placeholder tabs in LensStrip, stealing focus from
    // Void/Desk, failing to show or clear the quiet titlebar status label, or breaking layout in Sumi/Washi.
    let mut harness = program_with_guests()?;
    let desk = desk_of(&mut harness)?;
    let bus = harness.root::<StageBus>();
    run(&mut harness, 3);

    assert_eq!(harness.state(desk)?.active_stage_id(), StageId::Void);
    assert!(!harness.state(desk)?.has_rebuilding_stages());
    assert!(
        harness.state(desk)?.ui.laid(&DeskNode::Titlebar(TitlebarNode::StageRebuildStatus).path()).is_none(),
        "titlebar rebuilding status must stay hidden when no stages are rebuilding"
    );

    harness.tell(bus, &rebuilding_notice(ARCADE_PROJECT, "bloomery.arcade", "crates/arcade"))?;
    run(&mut harness, 4);

    let rebuilding = harness.state(desk)?;
    assert_eq!(rebuilding.active_stage_id(), StageId::Void, "Rebuilding notice must never steal focus from Void");
    assert_eq!(
        rebuilding.agent_notice,
        AgentConnectionNotice::Healthy,
        "Rebuilding must never raise a red fault banner"
    );
    assert!(!rebuilding.show_stage_upgrade_card(), "Rebuilding state must not show the failure card");
    assert!(rebuilding.has_rebuilding_stages());
    assert_eq!(rebuilding.rebuilding_stages_count(), 1);
    assert_eq!(rebuilding.upgrade_status_label().as_str(), "Rebuilding 1 stage…");

    if !harness.state(desk)?.projects_sidebar_open() {
        click_desk_node(&mut harness, desk, DeskNode::Titlebar(TitlebarNode::ProjectsSidebarBtn))?;
    }
    let sumi_one_report = inspect(&mut harness, desk)?;
    assert_clean_audit(&sumi_one_report, "Sumi Titlebar + ProjectsSidebar with 1 rebuilding stage");
    assert_titlebar_rebuild_status_geometry(harness.state(desk)?, &sumi_one_report, "Rebuilding 1 stage…");
    assert_lens_strip_has_no_upgrade_placeholders(
        &sumi_one_report,
        harness.state(desk)?,
        ARCADE_PROJECT.codename().as_str(),
        "Sumi 1 rebuilding stage",
    );

    harness.tell(bus, &rebuilding_notice(RUNNER_PROJECT, "bloomery.runner", "crates/runner"))?;
    run(&mut harness, 4);

    assert_eq!(harness.state(desk)?.rebuilding_stages_count(), 2);
    assert_eq!(harness.state(desk)?.upgrade_status_label().as_str(), "Rebuilding 2 stages…");
    let sumi_two_report = inspect(&mut harness, desk)?;
    assert_clean_audit(&sumi_two_report, "Sumi Titlebar + ProjectsSidebar with 2 rebuilding stages");
    assert_titlebar_rebuild_status_geometry(harness.state(desk)?, &sumi_two_report, "Rebuilding 2 stages…");
    assert_lens_strip_has_no_upgrade_placeholders(
        &sumi_two_report,
        harness.state(desk)?,
        RUNNER_PROJECT.codename().as_str(),
        "Sumi 2 rebuilding stages",
    );

    let project_items = harness.state(desk)?.active_project_items();
    for expected in [StageId::Project(ARCADE_PROJECT), StageId::Project(RUNNER_PROJECT)] {
        let row =
            project_items.iter().find(|item| item.id == expected).expect("rebuilding stage appears in ProjectsSidebar");
        assert!(row.disabled);
        assert_eq!(row.meta.as_str(), "Rebuilding…");
    }

    click_desk_node(&mut harness, desk, DeskNode::Titlebar(TitlebarNode::PrefsBtn))?;
    click_desk_node(&mut harness, desk, DeskNode::settings(SettingsModalNode::ThemeWashiBtn))?;
    click_desk_node(&mut harness, desk, DeskNode::Titlebar(TitlebarNode::PrefsBtn))?;
    let washi_report = inspect(&mut harness, desk)?;
    assert_clean_audit(&washi_report, "Washi Titlebar + ProjectsSidebar with 2 rebuilding stages");
    assert_lens_strip_has_no_upgrade_placeholders(
        &washi_report,
        harness.state(desk)?,
        ARCADE_PROJECT.codename().as_str(),
        "Washi 2 rebuilding stages",
    );
    assert_eq!(harness.state(desk)?.active_stage_id(), StageId::Void);

    harness.tell(bus, &StageUpgradeNotice { state: StageUpgradeState::Ready { stage: ARCADE_PROJECT } })?;
    run(&mut harness, 4);
    assert_eq!(harness.state(desk)?.rebuilding_stages_count(), 1);
    assert_eq!(harness.state(desk)?.upgrade_status_label().as_str(), "Rebuilding 1 stage…");

    harness.tell(bus, &StageUpgradeNotice { state: StageUpgradeState::Ready { stage: RUNNER_PROJECT } })?;
    run(&mut harness, 4);

    let ready = harness.state(desk)?;
    assert!(!ready.has_rebuilding_stages(), "Ready notice must clear titlebar rebuilding status cleanly");
    assert!(!ready.has_stage_upgrades(), "Ready notice must clear tracked upgrades cleanly");
    assert!(ready.upgrade_status_label().is_empty());
    assert!(
        ready.ui.laid(&DeskNode::Titlebar(TitlebarNode::StageRebuildStatus).path()).is_none(),
        "titlebar rebuilding status must disappear once all stages are Ready"
    );

    Ok(())
}

#[test]
fn guests_kept_over_an_upgrade_show_in_the_titlebar_of_a_desk_that_comes_after_the_notice() -> Result<(), Unheard> {
    // Catches the notice lost as `Boot` sends it before Desk subscribes, shown as a fault, or outliving the update.
    let mut harness = program_with_guests()?;
    let bus = harness.root::<StageBus>();
    let kept = |guests: &[&'static str]| StageUpgradeNotice {
        state: StageUpgradeState::Kept { guests: guests.iter().copied().map(Str::from_static).collect() },
    };
    harness.tell(bus, &kept(&["pong"]))?;
    let desk = desk_of(&mut harness)?;
    run(&mut harness, 4);

    assert_eq!(harness.state(desk)?.agent_notice, AgentConnectionNotice::Healthy);
    let report = inspect(&mut harness, desk)?;
    assert_clean_audit(&report, "Titlebar with one guest kept");
    assert_titlebar_rebuild_status_geometry(harness.state(desk)?, &report, "Update available: pong");

    harness.tell(bus, &kept(&["pong", "bloomery.sessions", "tree programs"]))?;
    run(&mut harness, 4);
    let report = inspect(&mut harness, desk)?;
    assert_titlebar_rebuild_status_geometry(harness.state(desk)?, &report, "3 updates available");

    harness.tell(bus, &kept(&[]))?;
    run(&mut harness, 4);
    assert!(!harness.state(desk)?.shows_upgrade_status(), "nothing is left to take");

    Ok(())
}

#[test]
fn stage_upgrade_failed_renders_out_of_date_card_without_lens_strip_tab_and_dispatches_seeded_port_prompt()
-> Result<(), Unheard> {
    // Catches failed stage upgrades showing unpinned placeholder tabs in LensStrip, raising a loud red crash banner,
    // failing layout audit with diagnostics expanded, or failing to dispatch the pre-seeded migration prompt.
    let mut harness = program()?;
    let desk = desk_of(&mut harness)?;
    let bus = harness.root::<StageBus>();
    run(&mut harness, 3);

    let failed_notice = StageUpgradeNotice {
        state: StageUpgradeState::Failed {
            stage: ARCADE_PROJECT,
            kind: Str::from_static("bloomery.arcade"),
            branch: HeadRef::Branch(Str::from_static("desk-arcade")),
            crate_dir: Str::from_static("crates/arcade"),
            diagnostics: Str::from_static(
                "error[E0433]: failed to resolve: use of undeclared type `OldBus`\n  --> src/lib.rs:14:9\nerror: aborting due to 1 previous error",
            ),
        },
    };
    harness.tell(bus, &failed_notice)?;
    run(&mut harness, 4);

    let failed = harness.state(desk)?;
    assert_eq!(failed.agent_notice, AgentConnectionNotice::Healthy, "Failed upgrade must not raise a red crash banner");
    assert!(!failed.has_rebuilding_stages(), "Failed stage must not trigger the Rebuilding titlebar label");
    assert!(
        failed.ui.laid(&DeskNode::Titlebar(TitlebarNode::StageRebuildStatus).path()).is_none(),
        "titlebar rebuilding status must stay hidden when only failed upgrades exist"
    );
    assert!(failed.show_stage_upgrade_card(), "Failed upgrade must open the calm inline upgrade card");
    assert_eq!(failed.stage_upgrade_card_title().as_str(), format!("{} · Out of date", ARCADE_PROJECT.codename()));
    assert_eq!(failed.stage_upgrade_card_prompt(), STAGE_UPGRADE_FAILED_PROMPT);
    assert!(!failed.stage_upgrade_diagnostics_open(), "Diagnostics box starts collapsed");

    if !harness.state(desk)?.projects_sidebar_open() {
        click_desk_node(&mut harness, desk, DeskNode::Titlebar(TitlebarNode::ProjectsSidebarBtn))?;
    }
    let project_items = harness.state(desk)?.active_project_items();
    let arcade_row = project_items
        .iter()
        .find(|item| item.id == StageId::Project(ARCADE_PROJECT))
        .expect("failed stage keeps Out of date badge in ProjectsSidebar");
    assert!(!arcade_row.disabled);
    assert_eq!(arcade_row.meta.as_str(), "Out of date");

    let collapsed_report = inspect(&mut harness, desk)?;
    assert_clean_audit(&collapsed_report, "Sumi Failed stage upgrade card (collapsed diagnostics)");
    assert_lens_strip_has_no_upgrade_placeholders(
        &collapsed_report,
        harness.state(desk)?,
        ARCADE_PROJECT.codename().as_str(),
        "Sumi Failed stage upgrade",
    );

    click_desk_node(&mut harness, desk, DeskNode::chat(ChatPaneNode::StageUpgradeDiagToggleBtn))?;
    assert!(harness.state(desk)?.stage_upgrade_diagnostics_open());
    assert_clean_audit(&inspect(&mut harness, desk)?, "Sumi Failed stage upgrade card (expanded diagnostics)");

    click_desk_node(&mut harness, desk, DeskNode::Titlebar(TitlebarNode::PrefsBtn))?;
    click_desk_node(&mut harness, desk, DeskNode::settings(SettingsModalNode::ThemeWashiBtn))?;
    click_desk_node(&mut harness, desk, DeskNode::Titlebar(TitlebarNode::PrefsBtn))?;
    let washi_failed_report = inspect(&mut harness, desk)?;
    assert_clean_audit(&washi_failed_report, "Washi Failed stage upgrade card (expanded diagnostics)");
    assert_lens_strip_has_no_upgrade_placeholders(
        &washi_failed_report,
        harness.state(desk)?,
        ARCADE_PROJECT.codename().as_str(),
        "Washi Failed stage upgrade",
    );

    click_desk_node(&mut harness, desk, DeskNode::chat(ChatPaneNode::StageUpgradeDismissBtn))?;
    assert!(!harness.state(desk)?.show_stage_upgrade_card());
    assert!(!harness.state(desk)?.has_stage_upgrades());

    harness.tell(bus, &failed_notice)?;
    run(&mut harness, 4);
    assert!(harness.state(desk)?.show_stage_upgrade_card());

    click_desk_node(&mut harness, desk, DeskNode::chat(ChatPaneNode::StageUpgradePortBtn))?;

    let after_port = harness.state(desk)?;
    assert_eq!(
        after_port.active_stage_id(),
        StageId::Project(ARCADE_PROJECT),
        "Clicking Port & rebuild must open the errored project instead of staying on Void"
    );
    assert!(!after_port.show_stage_upgrade_card(), "Clicking Port & rebuild clears the notice card");
    assert!(after_port.is_waiting(), "Port & rebuild must submit through Desk's chat prompt submission path");
    assert_ne!(
        after_port.active_agent,
        ActiveAgent::Main,
        "Port & rebuild must dispatch into a project-scoped agent chat rather than Void's Main chat"
    );
    let user_prompt = after_port
        .thread
        .messages()
        .iter()
        .find(|msg| msg.role == ChatRole::User)
        .map(|msg| msg.text.source().chunks().collect::<String>())
        .expect("seeded migration prompt recorded as user message in chat thread");
    assert!(user_prompt.contains(ARCADE_PROJECT.pin_label().as_str()), "prompt must name the stage: {user_prompt}");
    assert!(user_prompt.contains("bloomery.arcade"), "prompt must name the actor kind: {user_prompt}");
    assert!(user_prompt.contains("branch/desk-arcade"), "prompt must name the source branch: {user_prompt}");
    assert!(user_prompt.contains("crates/arcade"), "prompt must name the crate_dir: {user_prompt}");
    assert!(user_prompt.contains("E0433"), "prompt must carry Sabi compiler diagnostics: {user_prompt}");
    assert!(user_prompt.contains("StageGuest"), "prompt must instruct narrow StageGuest migration: {user_prompt}");

    Ok(())
}

#[test]
fn failed_upgrade_project_opens_directly_from_sidebar_and_port_scopes_chat_to_project() -> Result<(), Unheard> {
    // Catches clicking a failed-upgrade project in ProjectsSidebar or clicking Port & rebuild keeping Desk parked
    // on Void and dumping the port prompt into Void's Main chat instead of opening StageId::Project(stage).
    let mut harness = program_with_guests()?;
    let desk = desk_of(&mut harness)?;
    let bus = harness.root::<StageBus>();
    run(&mut harness, 3);

    let failed_notice = StageUpgradeNotice {
        state: StageUpgradeState::Failed {
            stage: ARCADE_PROJECT,
            kind: Str::from_static("bloomery.arcade"),
            branch: HeadRef::Branch(Str::from_static("desk-arcade")),
            crate_dir: Str::from_static("crates/arcade"),
            diagnostics: Str::from_static("error[E0433]: failed to resolve: use of undeclared type `StageBus`"),
        },
    };
    harness.tell(bus, &failed_notice)?;
    run(&mut harness, 4);

    if !harness.state(desk)?.projects_sidebar_open() {
        click_desk_node(&mut harness, desk, DeskNode::Titlebar(TitlebarNode::ProjectsSidebarBtn))?;
    }
    let project_items = harness.state(desk)?.active_project_items();
    assert_eq!(project_items[0].id, StageId::Void, "General sits always-visible at index 0");
    let arcade_index = project_items
        .iter()
        .find(|item| item.id == StageId::Project(ARCADE_PROJECT))
        .expect("failed-upgrade project row rendered in ProjectsSidebar")
        .index;
    let row_button_path = |index: u64| {
        DeskNode::ProjectsSidebar(ProjectsSidebarNode::ProjectsSidebarList)
            .path()
            .child(Segment::Item(ItemKey::new(index)))
            .child(Segment::Place(0))
            .child(Segment::Place(0))
            .child(Segment::Place(0))
            .child(Segment::Place(1))
            .format_str()
    };
    let arcade_row_path = row_button_path(arcade_index);

    send_sandbox(&mut harness, desk, SandboxAction::ClickPath { path: arcade_row_path })?;
    let opened_failed = harness.state(desk)?;
    assert_eq!(opened_failed.active_stage_id(), StageId::Project(ARCADE_PROJECT));
    assert!(opened_failed.show_stage_upgrade_card(), "Failed project keeps its upgrade notice card visible");
    assert!(!opened_failed.has_stage_well_overlay(), "Failed unmounted project reveals live Void backdrop");
    assert!(!opened_failed.is_on_playable_stage(), "Unmounted failed project must not act as a playable stage");
    assert!(opened_failed.stage_upgrade_card_title().as_str().contains("Out of date"));
    assert_ne!(opened_failed.active_agent, ActiveAgent::Main);
    assert_clean_audit(&inspect(&mut harness, desk)?, "Opened failed-upgrade project stage");

    harness.tell(bus, &aethereal_bloomery_stage::StageBusCommand::SelectStage(StageId::Void))?;
    run(&mut harness, 3);
    assert_eq!(harness.state(desk)?.active_stage_id(), StageId::Void);
    assert_eq!(harness.state(desk)?.active_agent, ActiveAgent::None);

    click_desk_node(&mut harness, desk, DeskNode::chat(ChatPaneNode::StageUpgradePortBtn))?;
    let after_port = harness.state(desk)?;
    assert_eq!(after_port.active_stage_id(), StageId::Project(ARCADE_PROJECT));
    assert_ne!(after_port.active_agent, ActiveAgent::Main);
    assert!(
        after_port.stage_hub().agents.iter().any(|agent| agent.scope == StageAgentScope::Project(ARCADE_PROJECT)),
        "Port & rebuild must create a project-scoped agent for the failed stage"
    );
    assert!(
        after_port.active_project_items().iter().any(|item| item.id == StageId::Project(ARCADE_PROJECT) && item.active),
        "Porting project must stay active and visible in ProjectsSidebar"
    );

    harness.tell(bus, &aethereal_bloomery_stage::StageBusCommand::SelectStage(StageId::Void))?;
    run(&mut harness, 3);
    let back_on_void = harness.state(desk)?;
    assert_eq!(back_on_void.active_stage_id(), StageId::Void);
    assert_eq!(back_on_void.active_agent, ActiveAgent::None);
    assert!(
        back_on_void.thread.messages().is_empty(),
        "Void's Main chat must not receive the failed stage's port prompt"
    );

    Ok(())
}

fn assert_no_upgrade_shown(desk: &Desk, label: &str) {
    assert!(!desk.show_stage_upgrade_card(), "{label}: no Out of date card");
    assert!(!desk.has_stage_upgrades(), "{label}: no tracked upgrade");
    let badged = desk.active_project_items().into_iter().any(|item| item.meta.as_str() == "Out of date");
    assert!(!badged, "{label}: no Out of date badge");
}

#[test]
fn archiving_or_deleting_a_project_clears_its_failed_upgrade_for_good() -> Result<(), Unheard> {
    // Catches the Out of date card outliving its project's archiving, a late notice bringing it back, and the archived
    // row vanishing with the upgrade entry that listed it.
    let mut harness = program_with_guests()?;
    let desk = desk_of(&mut harness)?;
    let bus = harness.root::<StageBus>();
    run(&mut harness, 3);

    let failed = StageUpgradeNotice {
        state: StageUpgradeState::Failed {
            stage: ARCADE_PROJECT,
            kind: Str::from_static("bloomery.arcade"),
            branch: HeadRef::EngineMain,
            crate_dir: Str::from_static("crates/arcade"),
            diagnostics: Str::from_static("error[E0433]: failed to resolve"),
        },
    };
    harness.tell(bus, &failed)?;
    run(&mut harness, 4);
    assert!(harness.state(desk)?.show_stage_upgrade_card());

    if !harness.state(desk)?.projects_sidebar_open() {
        click_desk_node(&mut harness, desk, DeskNode::Titlebar(TitlebarNode::ProjectsSidebarBtn))?;
    }
    let items = harness.state(desk)?.active_project_items();
    let row = items.iter().find(|item| item.id == StageId::Project(ARCADE_PROJECT)).expect("failed project is listed");
    assert!(row.can_archive, "a project that will not rebuild can be put away");
    let delete_trigger = DeskNode::ProjectsSidebar(ProjectsSidebarNode::ProjectsSidebarList)
        .path()
        .child(Segment::Item(ItemKey::new(row.index)))
        .child(Segment::Place(0))
        .child(Segment::Place(0))
        .child(Segment::Place(0))
        .child(Segment::Place(3))
        .child(Segment::Place(0));
    send_sandbox(&mut harness, desk, SandboxAction::ClickPath { path: delete_trigger.format_str() })?;
    assert!(
        !harness.state(desk)?.delete_project_modal_open(),
        "empty failed-upgrade project deletes immediately without confirmation modal"
    );
    assert_eq!(harness.state(desk)?.deleted_stages(), &[ARCADE_PROJECT]);
    assert_no_upgrade_shown(harness.state(desk)?, "deleted");

    harness.tell(bus, &failed)?;
    harness.tell(desk, &failed)?;
    run(&mut harness, 4);
    assert_no_upgrade_shown(harness.state(desk)?, "a notice after deleting");

    Ok(())
}

#[test]
fn desk_lists_the_projects_an_earlier_launch_archived() -> Result<(), Unheard> {
    // Catches a project boot leaves unrestored listed nowhere, with no way to bring it back.
    let mut harness = program_with_guests()?;
    let desk = desk_of(&mut harness)?;
    let bus = harness.root::<StageBus>();
    run(&mut harness, 3);

    let archived = ProjectRosterChanged { project: ARCADE_PROJECT, state: ProjectRosterState::Archived };
    let deleted = ProjectRosterChanged { project: RUNNER_PROJECT, state: ProjectRosterState::Deleted };
    harness.tell(bus, &SyncProjectRoster { entries: vec![archived, deleted] })?;
    run(&mut harness, 4);

    let state = harness.state(desk)?;
    let listed: Vec<StageId> = state.archived_project_items().into_iter().map(|item| item.id).collect();
    assert_eq!(listed, vec![StageId::Project(ARCADE_PROJECT)]);
    assert_eq!(state.deleted_stages(), &[RUNNER_PROJECT]);
    let active: Vec<StageId> = state.active_project_items().into_iter().map(|item| item.id).collect();
    assert_eq!(
        active,
        vec![StageId::Void],
        "only General remains active when all user projects are archived or deleted"
    );

    Ok(())
}
