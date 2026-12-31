//! Multi-state, multi-theme headless `Screen::inspect` and popup-dismissal invariant suite for Bloomery's `Desk`.
//!
//! Catches layout regressions, surface-blending popups (`PopupSurfaceBlend`), unreadable low-contrast text
//! (`LowContrastText`), viewport overflow, zero-size interactive targets, overlapping interactive controls, and
//! broken outside-click / `Escape` popup dismissal across both dark (`Sumi`) and light (`Washi`) themes.

use super::{key, program, run};
use crate::Desk;
use crate::tests::{Bench, desk_of, program_with_controls};
use aethereal_actor::{ActorRef, Answered};
use aethereal_bloomery_desk::{ChatPaneNode, ComposerNode, DeskNode, RightPanelNode, SettingsModalNode, TitlebarNode};
use aethereal_bloomery_stage::{ProjectId, StageHubSnapshot, StageId, StageState, void_stage_state};
use aethereal_data::Str;
use aethereal_math::Vec2;
use aethereal_substrate::harness::{Harness, Unheard};
use aethereal_ui::{InspectScreen, LayoutFindingKind, LayoutSeverity, SandboxAction, SandboxInput, ScreenInspected};
use aethereal_window::{ControlsPlacement, KeyEvent};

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

pub fn assert_clean_audit(report: &ScreenInspected, label: &str) {
    let errors: Vec<_> = report.findings.iter().filter(|finding| finding.severity == LayoutSeverity::Error).collect();
    assert!(errors.is_empty(), "{label}: expected zero Screen::inspect errors, got: {errors:?}");
    let blends: Vec<_> =
        report.findings.iter().filter(|finding| finding.kind == LayoutFindingKind::PopupSurfaceBlend).collect();
    assert!(blends.is_empty(), "{label}: expected zero PopupSurfaceBlend findings, got: {blends:?}");
}

fn docked_snapshot() -> StageHubSnapshot {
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

    // 2. Centered Settings modal: opens with native non-hovering scrim, stays open on card click, dismisses on scrim AND Escape.
    click_desk_node(harness, desk, DeskNode::Titlebar(TitlebarNode::PrefsBtn))?;
    assert!(harness.state(desk)?.settings_modal_open(), "{theme_label}: Settings modal must open");
    assert!(
        harness.state(desk)?.ui.has_modal_scrim(&DeskNode::SettingsModalLayer.path()),
        "{theme_label}: Settings modal must render via native Modal scrim",
    );
    assert!(
        harness.state(desk)?.ui.has_modal_backdrop(&DeskNode::SettingsModalLayer.path()),
        "{theme_label}: Settings modal must expose native Modal backdrop",
    );
    assert_clean_audit(&inspect(harness, desk)?, &format!("{theme_label} Settings modal open"));

    // Clicking outside the centered card on the dimmed backdrop scrim dismisses the Settings modal.
    send_sandbox(harness, desk, SandboxAction::ClickAt { at: Vec2::new(24.0, 24.0) })?;
    assert!(
        !harness.state(desk)?.settings_modal_open(),
        "{theme_label}: clicking outside Settings modal on scrim must dismiss it",
    );

    // Re-open Settings modal and dismiss via Escape.
    click_desk_node(harness, desk, DeskNode::Titlebar(TitlebarNode::PrefsBtn))?;
    assert!(harness.state(desk)?.settings_modal_open());
    key(
        harness,
        KeyEvent::KeyDown { code: Str::from_static("Escape"), key: Str::from_static("Escape"), repeat: false },
    )?;
    run(harness, 2);
    assert!(!harness.state(desk)?.settings_modal_open(), "{theme_label}: Escape must dismiss Settings modal");

    // 3. Queue, Files, and Chat tabs in right panel all audit cleanly.
    for (tab_label, tab_node) in [
        ("queue", DeskNode::RightPanel(RightPanelNode::PanelTabQueue)),
        ("files", DeskNode::RightPanel(RightPanelNode::PanelTabFiles)),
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
    assert!(harness.state(desk)?.projects_sidebar_open(), "ProjectsSidebar open by default");

    verify_popovers_and_tabs_for_theme(&mut harness, desk, "Sumi")?;

    // Switch live to Washi light theme via Preferences popover and re-verify every invariant.
    click_desk_node(&mut harness, desk, DeskNode::Titlebar(TitlebarNode::PrefsBtn))?;
    click_desk_node(&mut harness, desk, DeskNode::settings(SettingsModalNode::ThemeWashiBtn))?;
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
    super::open_desk_chat(&mut harness)?;
    assert!(harness.state(desk)?.projects_sidebar_open(), "ProjectsSidebar open by default");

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

    Ok(())
}

#[test]
fn desk_titlebar_places_window_controls_on_right_in_standard_order_by_default() -> Result<(), Unheard> {
    // Catches regressions moving or reordering default Linux/Windows titlebar controls away from top-right Min/Max/Close.
    let mut harness = program()?;
    let desk = desk_of(&mut harness)?;

    let state = harness.state(desk)?;
    assert_eq!(state.window_controls(), ControlsPlacement::Right);
    assert!(!state.window_controls_on_left());

    let titlebar = state.ui.laid(&DeskNode::Titlebar(TitlebarNode::StudioTitlebar).path()).expect("titlebar laid out");
    let drag = state.ui.laid(&DeskNode::Titlebar(TitlebarNode::TitlebarDrag).path()).expect("titlebar_drag laid out");
    let right_panel =
        state.ui.laid(&DeskNode::Titlebar(TitlebarNode::RightPanelBtn).path()).expect("right_panel_btn laid out");
    let sep = state.ui.laid(&DeskNode::Titlebar(TitlebarNode::TitlebarSep).path()).expect("titlebar_sep laid out");
    let win_min = state.ui.laid(&DeskNode::Titlebar(TitlebarNode::WinMinBtn).path()).expect("win_min_btn laid out");
    let win_max = state.ui.laid(&DeskNode::Titlebar(TitlebarNode::WinMaxBtn).path()).expect("win_max_btn laid out");
    let win_close =
        state.ui.laid(&DeskNode::Titlebar(TitlebarNode::WinCloseBtn).path()).expect("win_close_btn laid out");

    assert!(drag.rect.width() > 200.0, "center drag region stays wide and unobstructed: {:?}", drag.rect);
    assert!(
        drag.rect.max.x <= right_panel.rect.min.x,
        "drag slot ends before right tools: {:?} vs {:?}",
        drag.rect,
        right_panel.rect
    );
    assert!(
        right_panel.rect.max.x <= sep.rect.min.x && sep.rect.max.x <= win_min.rect.min.x,
        "separator sits between right tools and window controls: panel={:?} sep={:?} min={:?}",
        right_panel.rect,
        sep.rect,
        win_min.rect
    );
    assert!(
        win_min.rect.max.x <= win_max.rect.min.x && win_max.rect.max.x <= win_close.rect.min.x,
        "default window controls stay in Min -> Max -> Close order: min={:?} max={:?} close={:?}",
        win_min.rect,
        win_max.rect,
        win_close.rect
    );
    assert!(win_min.rect.min.x > drag.rect.max.x, "window controls sit to the right of titlebar_drag");
    assert!(win_close.rect.max.y <= titlebar.rect.max.y, "window controls stay inside the 36px titlebar");

    let report = inspect(&mut harness, desk)?;
    assert!(
        report.findings.is_empty(),
        "default right-controls titlebar must have zero Screen::inspect findings, got: {:?}",
        report.findings
    );

    Ok(())
}

#[test]
fn desk_titlebar_places_window_controls_on_left_in_macos_order_across_all_themes() -> Result<(), Unheard> {
    // Catches wasm32 Desk failing to move window controls to top-left Close/Min/Max order on macOS hosts or introducing
    // duplicate buttons / layout findings across Sumi, Obsidian, Kuro, and Washi themes.
    let mut harness = program_with_controls(ControlsPlacement::Left)?;
    let desk = desk_of(&mut harness)?;

    let state = harness.state(desk)?;
    assert_eq!(state.window_controls(), ControlsPlacement::Left);
    assert!(state.window_controls_on_left());

    let titlebar = state.ui.laid(&DeskNode::Titlebar(TitlebarNode::StudioTitlebar).path()).expect("titlebar laid out");
    let win_close =
        state.ui.laid(&DeskNode::Titlebar(TitlebarNode::WinCloseBtn).path()).expect("win_close_btn laid out");
    let win_min = state.ui.laid(&DeskNode::Titlebar(TitlebarNode::WinMinBtn).path()).expect("win_min_btn laid out");
    let win_max = state.ui.laid(&DeskNode::Titlebar(TitlebarNode::WinMaxBtn).path()).expect("win_max_btn laid out");
    let sep = state.ui.laid(&DeskNode::Titlebar(TitlebarNode::TitlebarSep).path()).expect("titlebar_sep laid out");
    let brand = state.ui.laid(&DeskNode::Titlebar(TitlebarNode::BrandHomeBtn).path()).expect("brand_home_btn laid out");
    let projects = state
        .ui
        .laid(&DeskNode::Titlebar(TitlebarNode::ProjectsSidebarBtn).path())
        .expect("projects_sidebar_btn laid out");
    let drag = state.ui.laid(&DeskNode::Titlebar(TitlebarNode::TitlebarDrag).path()).expect("titlebar_drag laid out");
    let prefs = state.ui.laid(&DeskNode::Titlebar(TitlebarNode::PrefsBtn).path()).expect("prefs_btn laid out");
    let right_panel =
        state.ui.laid(&DeskNode::Titlebar(TitlebarNode::RightPanelBtn).path()).expect("right_panel_btn laid out");

    assert!(
        win_close.rect.max.x <= win_min.rect.min.x
            && win_min.rect.max.x <= win_max.rect.min.x
            && win_max.rect.max.x <= sep.rect.min.x
            && sep.rect.max.x <= brand.rect.min.x
            && brand.rect.max.x <= projects.rect.min.x
            && projects.rect.max.x <= drag.rect.min.x,
        "macOS titlebar must order Close -> Min -> Max -> Sep -> Brand -> Projects -> Drag:          close={:?} min={:?} max={:?} sep={:?} brand={:?} projects={:?} drag={:?}",
        win_close.rect,
        win_min.rect,
        win_max.rect,
        sep.rect,
        brand.rect,
        projects.rect,
        drag.rect
    );
    assert!(
        drag.rect.width() > 200.0 && drag.rect.max.x <= prefs.rect.min.x && prefs.rect.max.x <= right_panel.rect.min.x,
        "drag region stays wide before right tools: drag={:?} prefs={:?} panel={:?}",
        drag.rect,
        prefs.rect,
        right_panel.rect
    );
    assert!(
        win_close.rect.max.y <= titlebar.rect.max.y
            && win_min.rect.max.y <= titlebar.rect.max.y
            && win_max.rect.max.y <= titlebar.rect.max.y,
        "macOS window controls stay inside the 36px titlebar"
    );

    let close_path = DeskNode::Titlebar(TitlebarNode::WinCloseBtn).path().format_str();
    let min_path = DeskNode::Titlebar(TitlebarNode::WinMinBtn).path().format_str();
    let max_path = DeskNode::Titlebar(TitlebarNode::WinMaxBtn).path().format_str();

    for (theme_label, theme_btn) in [
        ("Sumi", SettingsModalNode::ThemeSumiBtn),
        ("Obsidian", SettingsModalNode::ThemeObsidianBtn),
        ("Kuro", SettingsModalNode::ThemeKuroBtn),
        ("Washi", SettingsModalNode::ThemeWashiBtn),
    ] {
        click_desk_node(&mut harness, desk, DeskNode::Titlebar(TitlebarNode::PrefsBtn))?;
        click_desk_node(&mut harness, desk, DeskNode::settings(theme_btn))?;
        send_sandbox(
            &mut harness,
            desk,
            SandboxAction::Key { code: Str::from_static("Escape"), key: Str::from_static("Escape") },
        )?;

        let report = inspect(&mut harness, desk)?;
        assert!(
            report.findings.is_empty(),
            "macOS left-controls titlebar ({theme_label}) must have zero Screen::inspect findings, got: {:?}",
            report.findings
        );
        assert_eq!(
            report.nodes.iter().filter(|node| node.path == close_path).count(),
            1,
            "{theme_label}: exactly one win_close_btn"
        );
        assert_eq!(
            report.nodes.iter().filter(|node| node.path == min_path).count(),
            1,
            "{theme_label}: exactly one win_min_btn"
        );
        assert_eq!(
            report.nodes.iter().filter(|node| node.path == max_path).count(),
            1,
            "{theme_label}: exactly one win_max_btn"
        );
    }

    Ok(())
}

fn assert_strict_zero_layout_defects(report: &ScreenInspected, label: &str) {
    assert_clean_audit(report, label);
    let defects: Vec<_> = report
        .findings
        .iter()
        .filter(|finding| {
            matches!(
                finding.kind,
                LayoutFindingKind::ViewportOverflow
                    | LayoutFindingKind::ParentOverflow
                    | LayoutFindingKind::CollapsedText
                    | LayoutFindingKind::ClippedContent
                    | LayoutFindingKind::ZeroSizeInteractive
                    | LayoutFindingKind::OverlappingInteractive
                    | LayoutFindingKind::LowContrastText
                    | LayoutFindingKind::PopupSurfaceBlend
            )
        })
        .collect();
    assert!(defects.is_empty(), "{label}: expected zero layout/contrast findings, got: {defects:?}");
}

#[test]
fn four_theme_strict_viewport_and_scale_audit_matrix() -> Result<(), Unheard> {
    use aethereal_bloomery_desk::{AppStageNode, ProjectsSidebarNode, StageLens};
    use aethereal_bloomery_stage::{
        AgentId, AgentSessionId, AttentionSummary, CostSummary, HeadRef, MergeStatus, PatchDiffStats, QueuedPatch,
        StageAction, StageAgentPhase, StageAgentRole, StageAgentRoster, StageAgentScope, StageAgentSummary,
        StageThoughtLevel,
    };
    use aethereal_ui::{Resize, Viewport};

    let mut harness = program()?;
    let desk = desk_of(&mut harness)?;
    let project_stage = StageId::Project(ProjectId::new(1));
    let snapshot = StageHubSnapshot {
        active_stage: project_stage,
        stages: vec![
            void_stage_state(false),
            StageState {
                id: project_stage,
                title: Str::from_static("Pong"),
                summary: Str::from_static("Title · 0 - 0"),
                actions: vec![
                    StageAction { id: Str::from_static("title"), label: Str::from_static("Title"), active: true },
                    StageAction { id: Str::from_static("playing"), label: Str::from_static("Playing"), active: false },
                    StageAction { id: Str::from_static("paused"), label: Str::from_static("Paused"), active: false },
                    StageAction {
                        id: Str::from_static("game_over"),
                        label: Str::from_static("Game Over"),
                        active: false,
                    },
                ],
                paused: false,
                active: true,
                tick: 12,
                is_blank: false,
                supports_playback: true,
            },
        ],
        agents: vec![StageAgentSummary {
            id: AgentId(1),
            role: StageAgentRole::Main,
            scope: StageAgentScope::Project(ProjectId::new(1)),
            title: Str::from_static("DefaultAgent"),
            session: AgentSessionId::new(AgentId(1), 1),
            branch: HeadRef::EngineMain,
            phase: StageAgentPhase::Running,
            roster: StageAgentRoster::Active,
            pinned: true,
            sticky: true,
            behind_main: false,
            open_patch_count: 1,
            profile: Str::from_static("claude"),
            model: Str::from_static("claude-sonnet-4"),
            thought_level: StageThoughtLevel::Medium,
            detail: Str::from_static("Working"),
            recent_steps: Vec::new(),
            stream_preview: Str::empty(),
            elapsed_seconds: 5,
        }],
        patches: vec![QueuedPatch {
            id: 77,
            stage: project_stage,
            title: Str::from_static("Refactor Pong physics collision sweep across very long patch summary title"),
            summary: Str::from_static("Updated collision response"),
            branch: HeadRef::Branch(Str::from_static("desk-agent-1")),
            files_touched: Str::from_static("3 files"),
            merge_status: MergeStatus::Clean,
            merge_error: Str::empty(),
            previewing: false,
            diff_stats: PatchDiffStats { files: 3, added: 42, removed: 12 },
            diff_lines: Vec::new(),
            cost: CostSummary::default(),
            attention: AttentionSummary::default(),
            review_cards: Vec::new(),
        }],
        ..StageHubSnapshot::default()
    };
    harness.tell(desk, &snapshot)?;
    run(&mut harness, 4);

    // Paint open must keep +1/+5/+30 visible and X-Ray HUD must clear the 42px stage toolbar.
    click_desk_node(&mut harness, desk, DeskNode::composer(ComposerNode::PenTrigger))?;
    run(&mut harness, 2);
    assert!(harness.state(desk)?.show_stage_step_buttons(), "+1/+5/+30 must stay visible while Paint is open");
    assert!(
        harness.state(desk)?.xray_stage_top_pixels() >= 76.0,
        "X-Ray HUD top inset must clear both the 34px tab strip and 42px stage toolbar"
    );
    click_desk_node(&mut harness, desk, DeskNode::composer(ComposerNode::PenTrigger))?;
    run(&mut harness, 2);

    // Bounded Inbox filter chip must stay compact ("This stage") instead of overflowing with a long title.
    assert_eq!(harness.state(desk)?.queue_current_project_label(), "This stage");

    let themes = [
        ("Sumi", SettingsModalNode::ThemeSumiBtn),
        ("Obsidian", SettingsModalNode::ThemeObsidianBtn),
        ("Kuro", SettingsModalNode::ThemeKuroBtn),
        ("Washi", SettingsModalNode::ThemeWashiBtn),
    ];
    let viewports = [
        ("1440x900@1.0", 1440_u32, 900_u32, 1.0_f32),
        ("1024x700@1.0", 1024_u32, 700_u32, 1.0_f32),
        ("1024x700@1.3", 1024_u32, 700_u32, 1.3_f32),
    ];

    for (theme_name, theme_btn) in themes {
        harness.tell(desk, &Resize { viewport: Viewport::window(1440, 900, 1.0) })?;
        run(&mut harness, 2);
        click_desk_node(&mut harness, desk, DeskNode::Titlebar(TitlebarNode::PrefsBtn))?;
        click_desk_node(&mut harness, desk, DeskNode::settings(theme_btn))?;
        send_sandbox(
            &mut harness,
            desk,
            SandboxAction::Key { code: Str::from_static("Escape"), key: Str::from_static("Escape") },
        )?;

        for (vp_name, width, height, scale) in viewports {
            harness.tell(desk, &Resize { viewport: Viewport::window(width, height, scale) })?;
            run(&mut harness, 3);
            let report = inspect(&mut harness, desk)?;
            assert_strict_zero_layout_defects(&report, &format!("Pong AppStage ({theme_name} {vp_name})"));

            // At 130% scale in 1024x700 (788px logical width), the left rail auto-collapses cleanly
            // instead of rendering at 0px width and overlapping center tabs.
            if scale > 1.2 {
                assert!(
                    !harness.state(desk)?.projects_sidebar_visible(),
                    "{theme_name} {vp_name}: left sidebar must auto-collapse when scaled viewport is narrow"
                );
                assert!(
                    harness.state(desk)?.right_panel_visible(),
                    "{theme_name} {vp_name}: right panel stays visible when left rail auto-collapses"
                );
                // Toggling the edge handle swaps rails cleanly without overlap.
                click_desk_node(&mut harness, desk, DeskNode::ProjectsEdgeBtn)?;
                run(&mut harness, 3);
                assert!(harness.state(desk)?.projects_sidebar_visible());
                assert!(!harness.state(desk)?.right_panel_visible());
                let swapped = inspect(&mut harness, desk)?;
                assert_strict_zero_layout_defects(&swapped, &format!("Swapped Projects rail ({theme_name} {vp_name})"));
                // Restore right panel before next viewport/theme.
                click_desk_node(&mut harness, desk, DeskNode::Titlebar(TitlebarNode::RightPanelBtn))?;
                run(&mut harness, 3);
            }
        }
    }

    // Verify Inbox tab and CodeStage audit cleanly at 1024x700 in Washi, and CodeStage uses snake_case.
    harness.tell(desk, &Resize { viewport: Viewport::window(1024, 700, 1.0) })?;
    run(&mut harness, 2);
    click_desk_node(&mut harness, desk, DeskNode::RightPanel(RightPanelNode::PanelTabQueue))?;
    run(&mut harness, 3);
    assert_strict_zero_layout_defects(&inspect(&mut harness, desk)?, "Inbox right panel at 1024x700 (Washi)");

    // Open CodeStage for DefaultAgent and verify filename is `default_agent.rs` (never `defaultagent.rs`).
    click_desk_node(&mut harness, desk, DeskNode::RightPanel(RightPanelNode::PanelTabChat))?;
    run(&mut harness, 2);
    click_desk_node(&mut harness, desk, DeskNode::chat(ChatPaneNode::AgentOpenCodeBtn))?;
    run(&mut harness, 3);
    assert_eq!(harness.state(desk)?.active_lens(), StageLens::Code { agent_id: AgentId(1) });
    assert!(
        harness.state(desk)?.code_stage_header_title().as_str().contains("default_agent.rs"),
        "expected snake_case filename `default_agent.rs`, got `{}`",
        harness.state(desk)?.code_stage_header_title()
    );
    assert!(!harness.state(desk)?.code_stage_guidance_label().is_empty());
    assert_strict_zero_layout_defects(&inspect(&mut harness, desk)?, "CodeStage at 1024x700 (Washi)");

    let _ = AppStageNode::AppPlayBtn;
    let _ = ProjectsSidebarNode::ArchiveUndoToast;
    Ok(())
}

#[test]
fn slash_palette_keyboard_navigation_brand_home_and_platform_undo_tooltip() -> Result<(), Unheard> {
    use aethereal_bloomery_desk::StageLens;

    // macOS (left controls) uses Cmd+Z; Linux/Windows (right controls) uses Ctrl+Z.
    let mut mac_harness = program_with_controls(ControlsPlacement::Left)?;
    let mac_desk = desk_of(&mut mac_harness)?;
    assert!(
        mac_harness.state(mac_desk)?.undo_stroke_tooltip().contains("Cmd+Z"),
        "left controls must display Cmd+Z undo tooltip"
    );

    let mut linux_harness = program_with_controls(ControlsPlacement::Right)?;
    let desk = desk_of(&mut linux_harness)?;
    assert!(
        linux_harness.state(desk)?.undo_stroke_tooltip().contains("Ctrl+Z"),
        "right controls must display Ctrl+Z undo tooltip"
    );

    linux_harness.tell(desk, &docked_snapshot())?;
    run(&mut linux_harness, 4);
    assert_eq!(linux_harness.state(desk)?.active_lens(), StageLens::App);

    // Clicking brand_home_btn returns cleanly to Home even while tabs are open.
    click_desk_node(&mut linux_harness, desk, DeskNode::Titlebar(TitlebarNode::BrandHomeBtn))?;
    run(&mut linux_harness, 3);
    assert_eq!(linux_harness.state(desk)?.active_lens(), StageLens::Empty);

    // Slash `/` palette opens on typing `/`, navigates via ArrowDown/ArrowUp, accepts on Enter, and closes on Escape.
    super::open_desk_chat_on(&mut linux_harness, desk)?;
    click_desk_node(&mut linux_harness, desk, DeskNode::composer(ComposerNode::Prompt))?;
    super::type_text(&mut linux_harness, "/")?;
    run(&mut linux_harness, 2);
    assert!(
        linux_harness.state(desk)?.show_slash_tool_autocomplete(),
        "typing `/` must open the slash command palette (draft={:?})",
        linux_harness.state(desk)?.state.draft()
    );
    let initial = linux_harness.state(desk)?.slash_tool_suggestions();
    assert!(initial.len() >= 2, "expected at least 2 slash commands");
    assert!(initial[0].selected, "first slash command starts selected");

    key(
        &mut linux_harness,
        KeyEvent::KeyDown { code: Str::from_static("ArrowDown"), key: Str::from_static("ArrowDown"), repeat: false },
    )?;
    run(&mut linux_harness, 2);
    let moved_down = linux_harness.state(desk)?.slash_tool_suggestions();
    assert!(moved_down[1].selected, "ArrowDown must advance slash palette selection");

    key(
        &mut linux_harness,
        KeyEvent::KeyDown { code: Str::from_static("ArrowUp"), key: Str::from_static("ArrowUp"), repeat: false },
    )?;
    run(&mut linux_harness, 2);
    let moved_up = linux_harness.state(desk)?.slash_tool_suggestions();
    assert!(moved_up[0].selected, "ArrowUp must step slash palette selection back up");

    key(
        &mut linux_harness,
        KeyEvent::KeyDown { code: Str::from_static("Escape"), key: Str::from_static("Escape"), repeat: false },
    )?;
    run(&mut linux_harness, 2);
    assert!(
        !linux_harness.state(desk)?.show_slash_tool_autocomplete(),
        "Escape must dismiss the slash command palette"
    );

    // Re-open with `/c` and accept via Enter -> completes command and dismisses palette immediately.
    super::type_text(&mut linux_harness, "c")?;
    run(&mut linux_harness, 2);
    assert!(linux_harness.state(desk)?.show_slash_tool_autocomplete());
    super::enter(&mut linux_harness)?;
    run(&mut linux_harness, 2);
    assert!(
        !linux_harness.state(desk)?.show_slash_tool_autocomplete(),
        "Enter on slash palette item must close the palette immediately"
    );
    Ok(())
}
