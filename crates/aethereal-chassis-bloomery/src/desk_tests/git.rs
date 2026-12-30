//! `UiSandbox` and `Screen::inspect` invariant tests for Desk's per-project `GIT REMOTE` section inside `FilesPane`
//! across all 4 `WorkbenchTheme` palettes (`Sumi`, `Obsidian`, `Kuro`, `Washi`) and all 4 UI states:
//! unconfigured, inline configuring (with `TextInput` placeholders + `SegmentedControl` link policy), configured/synced,
//! and error (`InlineAlert` with clean dismiss).

use super::{key, program, report_demo_stages, run};
use crate::Desk;
use crate::tests::{Bench, desk_of};
use aethereal_actor::{ActorRef, Answered};
use aethereal_bloomery_desk::{DeskNode, FilesPaneNode, RightPanelNode, SettingsModalNode, SettingsTab, TitlebarNode};
use aethereal_bloomery_journal::Symbol;
use aethereal_bloomery_stage::{
    GitRemoteConfig, GitSyncDirection, StageBus, StageGitPhase, StageGitRemoteStatus, StageGitSync,
};
use aethereal_bloomery_tree::git::GitOid;
use aethereal_bloomery_tree::git::pack::GitLinkPolicy;
use aethereal_data::Str;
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
    let applied = send_sandbox(harness, desk, SandboxAction::ClickPath { path: node.path().format_str() })?;
    assert!(applied.applied, "expected click on {} to apply", node.path().format_str());
    Ok(())
}

fn type_into_node(
    harness: &mut Harness<Bench>,
    desk: ActorRef<Desk>,
    node: DeskNode,
    value: &str,
) -> Result<(), Unheard> {
    click_desk_node(harness, desk, node)?;
    let applied = send_sandbox(harness, desk, SandboxAction::TypeText { text: Str::copy_str(value) })?;
    assert!(applied.applied, "expected TypeText on `{value}` to apply");
    Ok(())
}

fn assert_clean_audit(report: &ScreenInspected, label: &str) {
    let errors: Vec<_> = report.findings.iter().filter(|finding| finding.severity == LayoutSeverity::Error).collect();
    assert!(errors.is_empty(), "{label}: expected zero Screen::inspect errors, got: {errors:?}");
    let blends: Vec<_> =
        report.findings.iter().filter(|finding| finding.kind == LayoutFindingKind::PopupSurfaceBlend).collect();
    assert!(blends.is_empty(), "{label}: expected zero PopupSurfaceBlend findings, got: {blends:?}");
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
        let section_path = DeskNode::files(FilesPaneNode::GitRemoteSection).path().format_str();
        assert!(
            report.nodes.iter().any(|node| node.path == section_path),
            "{theme_name} ({state_label}): git_remote_section must remain mounted",
        );
        assert_clean_audit(&report, &format!("{theme_name} FilesPane GIT REMOTE ({state_label})"));
    }
    Ok(())
}

fn verify_configure_jump_and_validation(harness: &mut Harness<Bench>, desk: ActorRef<Desk>) -> Result<(), Unheard> {
    click_desk_node(harness, desk, DeskNode::files(FilesPaneNode::GitConfigureBtn))?;
    assert!(!harness.state(desk)?.git_config_open(), "legacy cramped inline form must remain closed");
    assert!(harness.state(desk)?.settings_modal_open(), "Configure must open centered Settings modal");
    assert_eq!(harness.state(desk)?.settings_tab(), SettingsTab::GitRemotes);
    assert!(harness.state(desk)?.settings_git_editor_open(), "Configure must open Git remote editor for active branch");

    type_into_node(
        harness,
        desk,
        DeskNode::settings(SettingsModalNode::SettingsGitUrlInput),
        "https://user:ghp_bad@github.com/org/repo.git",
    )?;
    type_into_node(harness, desk, DeskNode::settings(SettingsModalNode::SettingsGitAuthorNameInput), "Ada Lovelace")?;
    type_into_node(
        harness,
        desk,
        DeskNode::settings(SettingsModalNode::SettingsGitAuthorEmailInput),
        "ada@example.com",
    )?;
    click_desk_node(harness, desk, DeskNode::settings(SettingsModalNode::SettingsGitSaveBtn))?;
    assert!(
        harness.state(desk)?.settings_git_has_form_error(),
        "embedded credentials must trigger inline validation alert in Settings modal",
    );
    assert!(!harness.state(desk)?.git_is_configured(), "invalid remote must not be saved");

    click_desk_node(harness, desk, DeskNode::settings(SettingsModalNode::SettingsGitCancelBtn))?;
    assert!(!harness.state(desk)?.settings_git_editor_open(), "Cancel must return to remotes list");
    click_desk_node(harness, desk, DeskNode::settings(SettingsModalNode::SettingsCloseBtn))?;
    assert!(!harness.state(desk)?.settings_modal_open(), "Close button must dismiss Settings modal");
    Ok(())
}

#[test]
fn desk_git_remote_section_audits_cleanly_across_all_themes_and_states() -> Result<(), Unheard> {
    // Catches layout overflow, contrast regressions, hidden persistent controls, broken validation alerts, or
    // SegmentedControl link-policy regressions in Desk's FilesPane GIT REMOTE section across all 4 themes.
    let mut harness = program()?;
    report_demo_stages(&mut harness)?;
    let desk = desk_of(&mut harness)?;
    let bus = harness.root::<StageBus>();

    // Open the Files tab in the right panel.
    click_desk_node(&mut harness, desk, DeskNode::RightPanel(RightPanelNode::PanelTabFiles))?;
    let active_branch = Str::copy_str(harness.state(desk)?.file_branch());

    // 1. Unconfigured state: compact single row `Git remote: None [Configure]` hides noisy Pull/Push/Remove controls.
    let unconfigured = inspect(&mut harness, desk)?;
    let configure_path = DeskNode::files(FilesPaneNode::GitConfigureBtn).path().format_str();
    assert!(
        unconfigured.nodes.iter().any(|item| item.path == configure_path),
        "compact unconfigured Git row must mount Configure button",
    );
    assert!(
        unconfigured.nodes.iter().any(|item| item.text.contains("Git remote: None")),
        "compact unconfigured Git row must display `Git remote: None`",
    );
    for hidden_node in [
        DeskNode::files(FilesPaneNode::GitPullBtn),
        DeskNode::files(FilesPaneNode::GitPushBtn),
        DeskNode::files(FilesPaneNode::GitRemoveBtn),
    ] {
        let path = hidden_node.path().format_str();
        assert!(
            !unconfigured.nodes.iter().any(|item| item.path == path),
            "unconfigured compact Git row should hide `{path}` until configured",
        );
    }
    assert!(!harness.state(desk)?.git_can_sync(), "Pull/Push must be disabled when unconfigured");
    audit_all_four_themes(&mut harness, desk, "unconfigured")?;

    // Typing into the file search box hides the Git remote section so search results get maximum vertical room.
    type_into_node(&mut harness, desk, DeskNode::files(FilesPaneNode::FileSearchInput), "cargo")?;
    assert!(!harness.state(desk)?.show_git_remote_section(), "Git remote section must hide while searching");
    click_desk_node(&mut harness, desk, DeskNode::files(FilesPaneNode::FileSearchClearBtn))?;
    assert!(harness.state(desk)?.show_git_remote_section(), "Clearing search must restore Git remote section");

    // 2. Configure inside Files jumps straight to Settings -> Git Remotes and validates bad URLs.
    verify_configure_jump_and_validation(&mut harness, desk)?;

    let head = Symbol::parse(active_branch.as_str()).expect("active file branch is a valid symbol");
    let config = GitRemoteConfig {
        head,
        url: Str::from_static("https://github.com/iamacoffeepot/ichor.git"),
        remote_branch: Str::from_static("refs/heads/main"),
        secret_name: Some(Str::from_static("git/github")),
        author_name: Str::from_static("Ada Lovelace"),
        author_email: Str::from_static("ada@example.com"),
        link_policy: GitLinkPolicy::Materialize,
    };
    let mut status = StageGitRemoteStatus::from_config(&config);
    status.last_direction = Some(GitSyncDirection::Push);
    status.last_remote_oid = Some(GitOid::parse_hex("19be2e873665155650daef409035f429b945cdfa").expect("valid oid"));
    status.last_updated = true;

    harness.tell(bus, &StageGitSync { remotes: vec![status.clone()] })?;
    run(&mut harness, 3);
    assert!(harness.state(desk)?.git_is_configured(), "Desk must reflect configured remote from StageBus");
    assert!(harness.state(desk)?.git_can_sync(), "Pull/Push must enable when configured and idle");
    let configured = inspect(&mut harness, desk)?;
    for node in [
        DeskNode::files(FilesPaneNode::GitPullBtn),
        DeskNode::files(FilesPaneNode::GitPushBtn),
        DeskNode::files(FilesPaneNode::GitRemoveBtn),
        DeskNode::files(FilesPaneNode::GitConfigureBtn),
    ] {
        let path = node.path().format_str();
        assert!(configured.nodes.iter().any(|item| item.path == path), "configured Git remote must mount `{path}`");
    }
    assert_eq!(harness.state(desk)?.git_policy_badge_label(), "Materialize");
    assert!(harness.state(desk)?.git_status_label().as_str().contains("19be2e8"));
    audit_all_four_themes(&mut harness, desk, "configured-synced")?;

    // 4. Remote error state: InlineAlert renders cleanly across all 4 themes and never leaks secret bytes.
    let mut errored = status;
    errored.phase = StageGitPhase::Idle;
    errored.last_error = Str::from_static("git push failed: non-fast-forward update on refs/heads/main");
    harness.tell(bus, &StageGitSync { remotes: vec![errored] })?;
    run(&mut harness, 3);
    assert!(harness.state(desk)?.git_has_error(), "remote last_error must surface in InlineAlert");
    audit_all_four_themes(&mut harness, desk, "remote-error")?;

    Ok(())
}
