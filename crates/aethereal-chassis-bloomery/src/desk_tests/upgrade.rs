//! Headless state, layout-audit, and Tier 3 agent-port prompt dispatch tests for Bloomery's stage upgrade UX.

use super::{program, run};
use crate::Desk;
use crate::tests::{Bench, desk_of, program_with_guests};
use aethereal_actor::{ActorRef, Answered};
use aethereal_bloomery_desk::{
    AgentConnectionNotice, ChatPaneNode, ChatRole, DeskNode, STAGE_UPGRADE_FAILED_PROMPT, TitlebarNode,
};
use aethereal_bloomery_stage::{StageBus, StageUpgradeNotice, StageUpgradeState, VOID_STAGE_ID};
use aethereal_data::Str;
use aethereal_substrate::harness::{Harness, Unheard};
use aethereal_ui::{InspectScreen, LayoutFindingKind, LayoutSeverity, SandboxAction, SandboxInput, ScreenInspected};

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

fn assert_clean_audit(report: &ScreenInspected, label: &str) {
    let errors: Vec<_> = report.findings.iter().filter(|finding| finding.severity == LayoutSeverity::Error).collect();
    assert!(errors.is_empty(), "{label}: expected zero Screen::inspect errors, got: {errors:?}");
    let blends: Vec<_> =
        report.findings.iter().filter(|finding| finding.kind == LayoutFindingKind::PopupSurfaceBlend).collect();
    assert!(blends.is_empty(), "{label}: expected zero PopupSurfaceBlend findings, got: {blends:?}");
}

#[test]
fn stage_upgrade_rebuilding_renders_disabled_tab_without_stealing_focus_and_clears_on_ready() -> Result<(), Unheard> {
    // Catches background stage rebuilds stealing focus from Void/Desk, raising a red fault banner, or failing to
    // lay out cleanly in both Sumi and Washi themes.
    let mut harness = program_with_guests()?;
    let desk = desk_of(&mut harness)?;
    let bus = harness.root::<StageBus>();
    run(&mut harness, 3);

    assert_eq!(harness.state(desk)?.active_stage_id(), VOID_STAGE_ID);

    harness.tell(
        bus,
        &StageUpgradeNotice {
            state: StageUpgradeState::Rebuilding {
                stage_name: Str::from_static("arcade"),
                kind: Str::from_static("bloomery.arcade"),
                branch: Str::from_static("engine/main"),
                crate_dir: Str::from_static("crates/arcade"),
            },
        },
    )?;
    run(&mut harness, 4);

    let rebuilding = harness.state(desk)?;
    assert_eq!(rebuilding.active_stage_id(), VOID_STAGE_ID, "Rebuilding notice must never steal focus from Void");
    assert_eq!(
        rebuilding.agent_notice,
        AgentConnectionNotice::Healthy,
        "Rebuilding must never raise a red fault banner"
    );
    assert!(!rebuilding.show_stage_upgrade_card(), "Rebuilding state must not show the failure card");
    let tabs = rebuilding.stage_upgrade_tab_items();
    assert_eq!(tabs.len(), 1);
    assert_eq!(tabs[0].label.as_str(), "arcade · Rebuilding…");
    assert!(tabs[0].rebuilding);

    assert_clean_audit(&inspect(&mut harness, desk)?, "Sumi LensStrip with Rebuilding tab");
    click_desk_node(&mut harness, desk, DeskNode::Titlebar(TitlebarNode::ProjectsSidebarBtn))?;
    assert_clean_audit(&inspect(&mut harness, desk)?, "Sumi ProjectsSidebar with Rebuilding row");

    let project_items = harness.state(desk)?.active_project_items();
    let arcade_row = project_items
        .iter()
        .find(|item| item.id.as_str() == "arcade")
        .expect("rebuilding stage appears in ProjectsSidebar");
    assert!(arcade_row.disabled);
    assert_eq!(arcade_row.meta.as_str(), "Rebuilding…");

    click_desk_node(&mut harness, desk, DeskNode::Titlebar(TitlebarNode::PrefsBtn))?;
    click_desk_node(&mut harness, desk, DeskNode::Titlebar(TitlebarNode::ThemeWashiBtn))?;
    send_sandbox(
        &mut harness,
        desk,
        SandboxAction::Key { code: Str::from_static("Escape"), key: Str::from_static("Escape") },
    )?;
    assert_clean_audit(&inspect(&mut harness, desk)?, "Washi with Rebuilding tab + ProjectsSidebar");
    assert_eq!(harness.state(desk)?.active_stage_id(), VOID_STAGE_ID);

    harness.tell(
        bus,
        &StageUpgradeNotice { state: StageUpgradeState::Ready { stage_name: Str::from_static("arcade") } },
    )?;
    run(&mut harness, 4);

    let ready = harness.state(desk)?;
    assert!(!ready.has_stage_upgrades(), "Ready notice must clear rebuilding chip cleanly");
    assert!(ready.stage_upgrade_tab_items().is_empty());

    Ok(())
}

#[test]
fn stage_upgrade_failed_renders_out_of_date_card_and_dispatches_seeded_port_prompt() -> Result<(), Unheard> {
    // Catches failed stage upgrades showing a loud red crash banner, failing layout audit with diagnostics expanded,
    // or failing to dispatch the pre-seeded migration prompt through Desk's existing chat submission path.
    let mut harness = program()?;
    let desk = desk_of(&mut harness)?;
    let bus = harness.root::<StageBus>();
    run(&mut harness, 3);

    let failed_notice = StageUpgradeNotice {
        state: StageUpgradeState::Failed {
            stage_name: Str::from_static("arcade"),
            kind: Str::from_static("bloomery.arcade"),
            branch: Str::from_static("branch/desk-arcade"),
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
    assert!(failed.show_stage_upgrade_card(), "Failed upgrade must open the calm inline upgrade card");
    assert_eq!(failed.stage_upgrade_card_title().as_str(), "arcade · Out of date");
    assert_eq!(failed.stage_upgrade_card_prompt(), STAGE_UPGRADE_FAILED_PROMPT);
    assert!(!failed.stage_upgrade_diagnostics_open(), "Diagnostics box starts collapsed");
    let tabs = failed.stage_upgrade_tab_items();
    assert_eq!(tabs.len(), 1);
    assert_eq!(tabs[0].label.as_str(), "arcade · Out of date");
    assert!(!tabs[0].rebuilding);

    assert_clean_audit(&inspect(&mut harness, desk)?, "Sumi Failed stage upgrade card (collapsed diagnostics)");
    click_desk_node(&mut harness, desk, DeskNode::chat(ChatPaneNode::StageUpgradeDiagToggleBtn))?;
    assert!(harness.state(desk)?.stage_upgrade_diagnostics_open());
    assert_clean_audit(&inspect(&mut harness, desk)?, "Sumi Failed stage upgrade card (expanded diagnostics)");

    click_desk_node(&mut harness, desk, DeskNode::chat(ChatPaneNode::StageUpgradeDismissBtn))?;
    assert!(!harness.state(desk)?.show_stage_upgrade_card());
    assert!(!harness.state(desk)?.has_stage_upgrades());

    harness.tell(bus, &failed_notice)?;
    run(&mut harness, 4);
    assert!(harness.state(desk)?.show_stage_upgrade_card());

    click_desk_node(&mut harness, desk, DeskNode::chat(ChatPaneNode::StageUpgradePortBtn))?;

    let after_port = harness.state(desk)?;
    assert!(!after_port.show_stage_upgrade_card(), "Clicking Port & rebuild clears the notice card");
    assert!(after_port.is_waiting(), "Port & rebuild must submit through Desk's chat prompt submission path");
    let user_prompt = after_port
        .thread
        .messages()
        .iter()
        .find(|msg| msg.role == ChatRole::User)
        .map(|msg| msg.text.source().chunks().collect::<String>())
        .expect("seeded migration prompt recorded as user message in chat thread");
    assert!(user_prompt.contains("arcade"), "prompt must name the stage: {user_prompt}");
    assert!(user_prompt.contains("bloomery.arcade"), "prompt must name the actor kind: {user_prompt}");
    assert!(user_prompt.contains("branch/desk-arcade"), "prompt must name the source branch: {user_prompt}");
    assert!(user_prompt.contains("crates/arcade"), "prompt must name the crate_dir: {user_prompt}");
    assert!(user_prompt.contains("E0433"), "prompt must carry Sabi compiler diagnostics: {user_prompt}");
    assert!(user_prompt.contains("StageGuest"), "prompt must instruct narrow StageGuest migration: {user_prompt}");

    Ok(())
}
