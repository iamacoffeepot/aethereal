//! `UiSandbox` and `Screen::inspect` invariant tests for Desk's compact 1-line Git sync strip and header `Git`
//! trigger button inside `FilesPane` across all 4 `WorkbenchTheme` palettes (`Sumi`, `Obsidian`, `Kuro`, `Washi`).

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

fn audit_all_four_themes(
    harness: &mut Harness<Bench>,
    desk: ActorRef<Desk>,
    expect_sync_bar: bool,
    state_label: &str,
) -> Result<(), Unheard> {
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
        let configure_path = DeskNode::files(FilesPaneNode::GitConfigureBtn).path().format_str();
        assert!(
            report.nodes.iter().any(|node| node.path == configure_path),
            "{theme_name} ({state_label}): header Git button must remain mounted",
        );
        let section_path = DeskNode::files(FilesPaneNode::GitRemoteSection).path().format_str();
        assert_eq!(
            report.nodes.iter().any(|node| node.path == section_path),
            expect_sync_bar,
            "{theme_name} ({state_label}): git_remote_section visibility mismatch",
        );
        assert_clean_audit(&report, &format!("{theme_name} FilesPane Git strip ({state_label})"));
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
    // Catches layout overflow, contrast regressions, noisy form chrome re-entering FilesPane when unconfigured,
    // broken `Git` gear trigger routing, or broken Pull/Push/InlineAlert rendering when configured across all 4 themes.
    let mut harness = program()?;
    report_demo_stages(&mut harness)?;
    let desk = desk_of(&mut harness)?;
    let bus = harness.root::<StageBus>();

    click_desk_node(&mut harness, desk, DeskNode::RightPanel(RightPanelNode::PanelTabFiles))?;
    let active_branch = Str::copy_str(harness.state(desk)?.file_branch());

    // 1. Unconfigured state: header `Git` button is mounted, noisy form & Pull/Push sync bar remain hidden.
    let unconfigured = inspect(&mut harness, desk)?;
    let configure_path = DeskNode::files(FilesPaneNode::GitConfigureBtn).path().format_str();
    assert!(
        unconfigured.nodes.iter().any(|item| item.path == configure_path),
        "Files header must mount quiet Git configure button",
    );
    for hidden_node in [
        DeskNode::files(FilesPaneNode::GitRemoteSection),
        DeskNode::files(FilesPaneNode::GitPullBtn),
        DeskNode::files(FilesPaneNode::GitPushBtn),
    ] {
        let path = hidden_node.path().format_str();
        assert!(
            !unconfigured.nodes.iter().any(|item| item.path == path),
            "unconfigured branch must hide `{path}` until a remote is configured",
        );
    }
    assert!(!harness.state(desk)?.git_can_sync(), "Pull/Push must be disabled when unconfigured");
    audit_all_four_themes(&mut harness, desk, false, "unconfigured")?;

    // 2. Header `Git` button inside Files jumps straight to Settings -> Git Remotes and validates bad URLs.
    verify_configure_jump_and_validation(&mut harness, desk)?;

    // 2. Configured & synced state pushed from host StageGitSync -> quiet 1-line sync bar (`origin · main [Pull] [Push]`).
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
        DeskNode::files(FilesPaneNode::GitRemoteSection),
        DeskNode::files(FilesPaneNode::GitPullBtn),
        DeskNode::files(FilesPaneNode::GitPushBtn),
        DeskNode::files(FilesPaneNode::GitConfigureBtn),
    ] {
        let path = node.path().format_str();
        assert!(configured.nodes.iter().any(|item| item.path == path), "configured Git remote must mount `{path}`");
    }
    audit_all_four_themes(&mut harness, desk, true, "configured-synced")?;

    // Typing into the Tree filename filter hides the 1-line Git sync strip so matches get full vertical room.
    type_into_node(&mut harness, desk, DeskNode::files(FilesPaneNode::FileSearchInput), "cargo")?;
    assert!(!harness.state(desk)?.show_git_remote_section(), "Git sync strip must hide while filtering filenames");
    click_desk_node(&mut harness, desk, DeskNode::files(FilesPaneNode::FileSearchClearBtn))?;
    assert!(harness.state(desk)?.show_git_remote_section(), "Clearing filename filter must restore Git sync strip");

    // 3. Remote error state: InlineAlert renders cleanly below the 1-line sync bar across all 4 themes.
    let mut errored = status;
    errored.phase = StageGitPhase::Idle;
    errored.last_error = Str::from_static("git push failed: non-fast-forward update on refs/heads/main");
    harness.tell(bus, &StageGitSync { remotes: vec![errored] })?;
    run(&mut harness, 3);
    assert!(harness.state(desk)?.git_has_error(), "remote last_error must surface in InlineAlert");
    audit_all_four_themes(&mut harness, desk, true, "remote-error")?;

    Ok(())
}
