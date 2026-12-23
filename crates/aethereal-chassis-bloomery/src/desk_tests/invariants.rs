//! Multi-state, multi-theme headless `Screen::inspect` and popup-dismissal invariant suite for Bloomery's `Desk`.
//!
//! Catches layout regressions, surface-blending popups (`PopupSurfaceBlend`), unreadable low-contrast text
//! (`LowContrastText`), viewport overflow, zero-size interactive targets, overlapping interactive controls, and
//! broken outside-click / `Escape` popup dismissal across both dark (`Sumi`) and light (`Washi`) themes.

use super::{key, program, run};
use crate::Desk;
use crate::tests::{Bench, desk_of};
use aethereal_actor::{ActorRef, Answered};
use aethereal_bloomery_desk::{
    BloomModalNode, ChatPaneNode, ComposerNode, DeskNode, ProjectsSidebarNode, RightPanelNode, TitlebarNode,
};
use aethereal_bloomery_stage::{StageHubSnapshot, StageState, void_stage_state};
use aethereal_data::Str;
use aethereal_math::Vec2;
use aethereal_substrate::harness::{Harness, Unheard};
use aethereal_ui::{InspectScreen, LayoutFindingKind, LayoutSeverity, SandboxAction, SandboxInput, ScreenInspected};
use aethereal_window::KeyEvent;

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

fn assert_clean_audit(report: &ScreenInspected, label: &str) {
    let errors: Vec<_> = report.findings.iter().filter(|finding| finding.severity == LayoutSeverity::Error).collect();
    assert!(errors.is_empty(), "{label}: expected zero Screen::inspect errors, got: {errors:?}");
    let blends: Vec<_> =
        report.findings.iter().filter(|finding| finding.kind == LayoutFindingKind::PopupSurfaceBlend).collect();
    assert!(blends.is_empty(), "{label}: expected zero PopupSurfaceBlend findings, got: {blends:?}");
}

fn docked_snapshot() -> StageHubSnapshot {
    StageHubSnapshot {
        active_stage: Str::from_static("pong"),
        stages: vec![
            void_stage_state(false),
            StageState {
                id: Str::from_static("pong"),
                title: Str::from_static("Pong"),
                summary: Str::from_static("Live pong"),
                actions: Vec::new(),
                paused: false,
                active: true,
                tick: 1,
                is_blank: false,
            },
        ],
        ..StageHubSnapshot::default()
    }
}

fn verify_popovers_and_tabs_for_theme(
    harness: &mut Harness<Bench>,
    desk: ActorRef<Desk>,
    theme_label: &str,
) -> Result<(), Unheard> {
    // 1. Docked Chat + Projects Sidebar open.
    assert_clean_audit(&inspect(harness, desk)?, &format!("{theme_label} docked chat"));

    // 2. Preferences popover: opens with clean elevation/contrast, dismisses on stage click AND on Escape.
    click_desk_node(harness, desk, DeskNode::Titlebar(TitlebarNode::PrefsBtn))?;
    assert!(
        harness.state(desk)?.ui.popup_open(&DeskNode::Titlebar(TitlebarNode::PrefsBtn).path()),
        "{theme_label}: prefs popover must open"
    );
    assert_clean_audit(&inspect(harness, desk)?, &format!("{theme_label} prefs popover open"));

    // Transparent stage click dismisses popover via Slot::Dismiss.
    let stage = harness.state(desk)?.computed_stage_rect().expect("stage rect");
    let stage_center = Vec2::new(stage.width.mul_add(0.5, stage.x), stage.height.mul_add(0.5, stage.y));
    send_sandbox(harness, desk, SandboxAction::ClickAt { at: stage_center })?;
    assert!(
        !harness.state(desk)?.ui.popup_open(&DeskNode::Titlebar(TitlebarNode::PrefsBtn).path()),
        "{theme_label}: clicking open stage must dismiss prefs popover",
    );

    // Re-open prefs popover and dismiss via Escape.
    click_desk_node(harness, desk, DeskNode::Titlebar(TitlebarNode::PrefsBtn))?;
    assert!(harness.state(desk)?.ui.popup_open(&DeskNode::Titlebar(TitlebarNode::PrefsBtn).path()));
    key(
        harness,
        KeyEvent::KeyDown { code: Str::from_static("Escape"), key: Str::from_static("Escape"), repeat: false },
    )?;
    run(harness, 2);
    assert!(
        !harness.state(desk)?.ui.popup_open(&DeskNode::Titlebar(TitlebarNode::PrefsBtn).path()),
        "{theme_label}: Escape must dismiss prefs popover",
    );

    // 3. `+ New Project` popover inside Projects Sidebar opens cleanly and dismisses on Escape.
    click_desk_node(harness, desk, DeskNode::ProjectsSidebar(ProjectsSidebarNode::ProjectsNewBtn))?;
    assert!(
        harness.state(desk)?.ui.popup_open(&DeskNode::ProjectsSidebar(ProjectsSidebarNode::ProjectsNewBtn).path()),
        "{theme_label}: new project popover must open",
    );
    assert_clean_audit(&inspect(harness, desk)?, &format!("{theme_label} new project popover open"));
    key(
        harness,
        KeyEvent::KeyDown { code: Str::from_static("Escape"), key: Str::from_static("Escape"), repeat: false },
    )?;
    run(harness, 2);
    assert!(
        !harness.state(desk)?.ui.popup_open(&DeskNode::ProjectsSidebar(ProjectsSidebarNode::ProjectsNewBtn).path())
    );

    // 4. Queue, Files, and Export tabs in right panel all audit cleanly.
    for (tab_label, tab_node) in [
        ("queue", DeskNode::RightPanel(RightPanelNode::PanelTabQueue)),
        ("files", DeskNode::RightPanel(RightPanelNode::PanelTabFiles)),
        ("export", DeskNode::RightPanel(RightPanelNode::PanelTabExport)),
        ("chat", DeskNode::RightPanel(RightPanelNode::PanelTabChat)),
    ] {
        click_desk_node(harness, desk, tab_node)?;
        assert_clean_audit(&inspect(harness, desk)?, &format!("{theme_label} {tab_label} tab"));
    }

    Ok(())
}

#[test]
fn desk_passes_universal_audit_and_popup_dismissal_invariants_across_dark_and_light_themes() -> Result<(), Unheard> {
    let mut harness = program()?;
    let desk = desk_of(&mut harness)?;

    // Void idle state passes full audit cleanly.
    assert_clean_audit(&inspect(&mut harness, desk)?, "Sumi void idle");

    // Dock onto Pong and open Projects Sidebar so all persistent chrome is visible.
    harness.tell(desk, &docked_snapshot())?;
    run(&mut harness, 2);
    click_desk_node(&mut harness, desk, DeskNode::Titlebar(TitlebarNode::ProjectsSidebarBtn))?;

    verify_popovers_and_tabs_for_theme(&mut harness, desk, "Sumi")?;

    // Switch live to Washi light theme via Preferences popover and re-verify every invariant.
    click_desk_node(&mut harness, desk, DeskNode::Titlebar(TitlebarNode::PrefsBtn))?;
    click_desk_node(&mut harness, desk, DeskNode::Titlebar(TitlebarNode::ThemeWashiBtn))?;
    send_sandbox(
        &mut harness,
        desk,
        SandboxAction::Key { code: Str::from_static("Escape"), key: Str::from_static("Escape") },
    )?;

    verify_popovers_and_tabs_for_theme(&mut harness, desk, "Washi")?;
    Ok(())
}

#[test]
fn desk_composer_popovers_history_popover_and_import_modal_pass_universal_audit() -> Result<(), Unheard> {
    let mut harness = program()?;
    let desk = desk_of(&mut harness)?;

    let mut snap = docked_snapshot();
    snap.available_profiles = vec![Str::from_static("agy")];
    harness.tell(desk, &snap)?;
    run(&mut harness, 2);
    click_desk_node(&mut harness, desk, DeskNode::Titlebar(TitlebarNode::ProjectsSidebarBtn))?;

    for (label, node) in [
        ("agent history popover", DeskNode::chat(ChatPaneNode::AgentHistoryBtn)),
        ("provider popover", DeskNode::composer(ComposerNode::ProviderBtn)),
        ("effort popover", DeskNode::composer(ComposerNode::EffortBtn)),
    ] {
        click_desk_node(&mut harness, desk, node)?;
        assert!(harness.state(desk)?.ui.popup_open(&node.path()), "{label} must open");
        assert_clean_audit(&inspect(&mut harness, desk)?, label);
        key(
            &mut harness,
            KeyEvent::KeyDown { code: Str::from_static("Escape"), key: Str::from_static("Escape"), repeat: false },
        )?;
        run(&mut harness, 2);
        assert!(!harness.state(desk)?.ui.popup_open(&node.path()), "Escape must close {label}");
    }

    // Open `+ New Project` -> `Import .bloom` modal, verify clean audit, then cancel cleanly.
    click_desk_node(&mut harness, desk, DeskNode::ProjectsSidebar(ProjectsSidebarNode::ProjectsNewBtn))?;
    click_desk_node(&mut harness, desk, DeskNode::ProjectsSidebar(ProjectsSidebarNode::ProjectsImportBloomBtn))?;
    let modal_report = inspect(&mut harness, desk)?;
    assert!(
        modal_report
            .nodes
            .iter()
            .any(|n| n.path == DeskNode::BloomModal(BloomModalNode::BloomImportCard).path().format_str()),
        "Import .bloom modal card must be visible",
    );
    assert_clean_audit(&modal_report, "Import .bloom modal");
    let modal_scope = DeskNode::BloomModal(BloomModalNode::BloomModalOverlay).path();
    assert_eq!(
        harness.state(desk)?.ui.focus_trap(),
        Some(&modal_scope),
        "Import .bloom modal must activate Screen::trap_focus_within"
    );
    for _ in 0..6 {
        send_sandbox(
            &mut harness,
            desk,
            SandboxAction::Key { code: Str::from_static("Tab"), key: Str::from_static("Tab") },
        )?;
        let focus = harness.state(desk)?.ui.table().focus().clone();
        assert!(
            matches!(focus, aethereal_ui::Focus::On(ref path) if modal_scope.holds(path)),
            "Tab inside Import .bloom modal must stay trapped within BloomModalOverlay, got {focus:?}"
        );
    }
    send_sandbox(
        &mut harness,
        desk,
        SandboxAction::Key { code: Str::from_static("Escape"), key: Str::from_static("Escape") },
    )?;
    assert!(
        !inspect(&mut harness, desk)?
            .nodes
            .iter()
            .any(|n| n.path == DeskNode::BloomModal(BloomModalNode::BloomImportCard).path().format_str()),
        "Escape must close Import .bloom modal",
    );
    assert_eq!(harness.state(desk)?.ui.focus_trap(), None, "closing modal must clear focus trap");

    // Re-open and verify Cancel button also closes it cleanly.
    click_desk_node(&mut harness, desk, DeskNode::ProjectsSidebar(ProjectsSidebarNode::ProjectsNewBtn))?;
    click_desk_node(&mut harness, desk, DeskNode::ProjectsSidebar(ProjectsSidebarNode::ProjectsImportBloomBtn))?;
    click_desk_node(&mut harness, desk, DeskNode::BloomModal(BloomModalNode::BloomImportCancelBtn))?;
    assert!(
        !inspect(&mut harness, desk)?
            .nodes
            .iter()
            .any(|n| n.path == DeskNode::BloomModal(BloomModalNode::BloomImportCard).path().format_str()),
        "Cancel must close Import .bloom modal",
    );
    Ok(())
}
