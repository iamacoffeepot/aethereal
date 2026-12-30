//! End-to-end `UiSandbox` and 4-theme strict `Screen::inspect` tests for the centered Studio Settings modal
//! (`Appearance | Agents | Git Remotes`) and multi-remote Git manager across projects and heads.

use super::{key, program, report_demo_stages, run};
use crate::Desk;
use crate::tests::{Bench, desk_of};
use aethereal_actor::{ActorRef, Answered};
use aethereal_bloomery_desk::{
    DeskNode, FilesPaneNode, RightPanelNode, SettingsModalNode, SettingsStoragePaneNode, SettingsTab, TitlebarNode,
};
use aethereal_bloomery_journal::Symbol;
use aethereal_bloomery_stage::{
    BlobCategory, BlobCategoryStat, GitRemoteConfig, GitSyncDirection, JournalStorageStats, StageBus, StageGitPhase,
    StageGitRemoteStatus, StageGitSync, StageHibernationPolicy, StageStorageAction, StageStorageSnapshot,
    StageStorageSync, StorageLocationKind, StorageLocationStat, StorageLocationStatus, SubscribeStorageBridge,
};
use aethereal_bloomery_tree::git::GitOid;
use aethereal_bloomery_tree::git::pack::GitLinkPolicy;
use aethereal_data::Str;
use aethereal_math::Vec2;
use aethereal_substrate::harness::{Harness, Unheard};
use aethereal_ui::{
    InspectScreen, ItemKey, KeyPath, LayoutFindingKind, LayoutSeverity, Resize, SandboxAction, SandboxInput,
    ScreenInspected, Segment, Viewport,
};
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

fn click_path(harness: &mut Harness<Bench>, desk: ActorRef<Desk>, path: &KeyPath) -> Result<(), Unheard> {
    let formatted = path.format_str();
    let applied = send_sandbox(harness, desk, SandboxAction::ClickPath { path: formatted.clone() })?;
    assert!(applied.applied, "expected click on {formatted} to apply");
    Ok(())
}

fn click_desk_node(harness: &mut Harness<Bench>, desk: ActorRef<Desk>, node: DeskNode) -> Result<(), Unheard> {
    click_path(harness, desk, &node.path())
}

fn type_into_node(
    harness: &mut Harness<Bench>,
    desk: ActorRef<Desk>,
    node: DeskNode,
    value: &str,
) -> Result<(), Unheard> {
    click_desk_node(harness, desk, node)?;
    let applied = send_sandbox(harness, desk, SandboxAction::TypeText { text: Str::copy_str(value) })?;
    assert!(applied.applied, "expected TypeText `{value}` to apply");
    Ok(())
}

fn press_escape(harness: &mut Harness<Bench>) -> Result<(), Unheard> {
    key(
        harness,
        KeyEvent::KeyDown { code: Str::from_static("Escape"), key: Str::from_static("Escape"), repeat: false },
    )?;
    run(harness, 2);
    Ok(())
}

fn resize_window(harness: &mut Harness<Bench>, desk: ActorRef<Desk>, width: u32, height: u32) -> Result<(), Unheard> {
    harness.tell(desk, &Resize { viewport: Viewport::window(width, height, 1.0) })?;
    run(harness, 3);
    Ok(())
}

fn assert_clean_settings_audit(report: &ScreenInspected, label: &str) {
    let errors: Vec<_> = report.findings.iter().filter(|finding| finding.severity == LayoutSeverity::Error).collect();
    assert!(errors.is_empty(), "{label}: expected zero Screen::inspect errors, got: {errors:?}");
    let blends: Vec<_> =
        report.findings.iter().filter(|finding| finding.kind == LayoutFindingKind::PopupSurfaceBlend).collect();
    assert!(blends.is_empty(), "{label}: expected zero PopupSurfaceBlend findings, got: {blends:?}");
}

#[test]
fn settings_modal_tabs_dismissal_and_agent_runtime_controls() -> Result<(), Unheard> {
    // Catches broken Settings modal open/close transitions, missing close hit target, accidental dismissal on card
    // click, or broken Idle Agent Sleep (`Off | 15m | 30m | 1h`), Auto-compact, and LRU cap wiring.
    let mut harness = program()?;
    report_demo_stages(&mut harness)?;
    let desk = desk_of(&mut harness)?;

    click_desk_node(&mut harness, desk, DeskNode::Titlebar(TitlebarNode::PrefsBtn))?;
    assert!(harness.state(desk)?.settings_modal_open());
    assert_eq!(harness.state(desk)?.settings_tab(), SettingsTab::Appearance);

    // Close button hit target stays >= 24x24px and modal card sits centered inside viewport.
    let card_rect = harness
        .state(desk)?
        .ui
        .laid(&DeskNode::settings(SettingsModalNode::SettingsModalCard).path())
        .expect("settings_modal_card laid out")
        .rect;
    let close_rect = harness
        .state(desk)?
        .ui
        .laid(&DeskNode::settings(SettingsModalNode::SettingsCloseBtn).path())
        .expect("settings_close_btn laid out")
        .rect;
    assert!(
        close_rect.width() >= 24.0 && close_rect.height() >= 24.0,
        "close button must be >= 24x24px: {close_rect:?}"
    );
    assert!(
        card_rect.min.x > 0.0 && card_rect.min.y > 0.0,
        "Settings modal must be centered with margins: {card_rect:?}"
    );

    // Clicking empty surface inside the modal card must NOT dismiss it.
    let inside_header = Vec2::new(card_rect.min.x + 120.0, card_rect.min.y + 16.0);
    send_sandbox(&mut harness, desk, SandboxAction::ClickAt { at: inside_header })?;
    assert!(harness.state(desk)?.settings_modal_open(), "clicking inside Settings card must keep modal open");

    // Switch Appearance -> Agents -> Git Remotes -> Agents cleanly.
    click_desk_node(&mut harness, desk, DeskNode::settings(SettingsModalNode::SettingsTabAgentsBtn))?;
    assert_eq!(harness.state(desk)?.settings_tab(), SettingsTab::Agents);

    click_desk_node(&mut harness, desk, DeskNode::settings(SettingsModalNode::Hibernate15mBtn))?;
    assert_eq!(harness.state(desk)?.runtime_settings().idle_hibernation, StageHibernationPolicy::AfterSeconds(900));
    click_desk_node(&mut harness, desk, DeskNode::settings(SettingsModalNode::Hibernate30mBtn))?;
    assert_eq!(harness.state(desk)?.runtime_settings().idle_hibernation, StageHibernationPolicy::AfterSeconds(1800));
    click_desk_node(&mut harness, desk, DeskNode::settings(SettingsModalNode::Hibernate1hBtn))?;
    assert_eq!(harness.state(desk)?.runtime_settings().idle_hibernation, StageHibernationPolicy::AfterSeconds(3600));
    click_desk_node(&mut harness, desk, DeskNode::settings(SettingsModalNode::HibernateOffBtn))?;
    assert_eq!(harness.state(desk)?.runtime_settings().idle_hibernation, StageHibernationPolicy::Off);

    let before_compact = harness.state(desk)?.is_auto_compact_enabled();
    click_desk_node(&mut harness, desk, DeskNode::settings(SettingsModalNode::AutoCompactBtn))?;
    assert_ne!(harness.state(desk)?.is_auto_compact_enabled(), before_compact);

    click_desk_node(&mut harness, desk, DeskNode::settings(SettingsModalNode::LruCap4Btn))?;
    assert_eq!(harness.state(desk)?.runtime_settings().active_lru_cap, 4);
    click_desk_node(&mut harness, desk, DeskNode::settings(SettingsModalNode::LruCap12Btn))?;
    assert_eq!(harness.state(desk)?.runtime_settings().active_lru_cap, 12);

    click_desk_node(&mut harness, desk, DeskNode::settings(SettingsModalNode::SettingsTabGitBtn))?;
    assert_eq!(harness.state(desk)?.settings_tab(), SettingsTab::GitRemotes);

    // Dismiss via Close button, reopen and dismiss via Escape, reopen and dismiss via backdrop scrim click.
    click_desk_node(&mut harness, desk, DeskNode::settings(SettingsModalNode::SettingsCloseBtn))?;
    assert!(!harness.state(desk)?.settings_modal_open());

    click_desk_node(&mut harness, desk, DeskNode::Titlebar(TitlebarNode::PrefsBtn))?;
    assert!(harness.state(desk)?.settings_modal_open());
    press_escape(&mut harness)?;
    assert!(!harness.state(desk)?.settings_modal_open(), "Escape must close Settings modal");

    click_desk_node(&mut harness, desk, DeskNode::Titlebar(TitlebarNode::PrefsBtn))?;
    assert!(harness.state(desk)?.settings_modal_open());
    assert!(
        harness.state(desk)?.ui.has_modal_scrim(&DeskNode::SettingsModalLayer.path()),
        "Settings modal must render through native Modal scrim",
    );
    assert!(
        harness.state(desk)?.ui.has_modal_backdrop(&DeskNode::SettingsModalLayer.path()),
        "Settings modal must expose native Modal backdrop",
    );
    send_sandbox(&mut harness, desk, SandboxAction::HoverAt { at: Vec2::new(16.0, 16.0) })?;
    assert!(harness.state(desk)?.settings_modal_open(), "hovering native scrim must leave Settings modal open");
    send_sandbox(&mut harness, desk, SandboxAction::ClickAt { at: Vec2::new(16.0, 16.0) })?;
    assert!(!harness.state(desk)?.settings_modal_open(), "clicking outside on scrim must close Settings modal");
    assert!(!harness.state(desk)?.ui.has_modal_backdrop(&DeskNode::SettingsModalLayer.path()));

    Ok(())
}

fn select_head_pill(harness: &mut Harness<Bench>, desk: ActorRef<Desk>, contains: &str) -> Result<(), Unheard> {
    let options = harness.state(desk)?.settings_git_head_options();
    let opt = options
        .iter()
        .find(|item| item.label.as_str().contains(contains))
        .unwrap_or_else(|| panic!("expected target head pill containing `{contains}`"));
    let path = DeskNode::settings(SettingsModalNode::SettingsGitHeadPicker)
        .path()
        .child(Segment::Item(ItemKey::new(opt.index)));
    click_path(harness, desk, &path)
}

fn fill_and_save_git_remote(
    harness: &mut Harness<Bench>,
    desk: ActorRef<Desk>,
    url: &str,
    secret: Option<&str>,
    author: &str,
    email: &str,
) -> Result<(), Unheard> {
    type_into_node(harness, desk, DeskNode::settings(SettingsModalNode::SettingsGitUrlInput), url)?;
    if let Some(key_name) = secret {
        type_into_node(harness, desk, DeskNode::settings(SettingsModalNode::SettingsGitSecretInput), key_name)?;
    }
    type_into_node(harness, desk, DeskNode::settings(SettingsModalNode::SettingsGitAuthorNameInput), author)?;
    type_into_node(harness, desk, DeskNode::settings(SettingsModalNode::SettingsGitAuthorEmailInput), email)?;
    click_desk_node(harness, desk, DeskNode::settings(SettingsModalNode::SettingsGitSaveBtn))?;
    run(harness, 3);
    Ok(())
}

#[test]
fn settings_multi_remote_git_manager_manages_remotes_across_projects_and_files_jump() -> Result<(), Unheard> {
    // Catches broken multi-remote listing, target head switching, Edit/Pull/Push/Remove dispatch per card, or broken
    // `Files -> Configure` jump into `Settings -> Git Remotes` pre-targeted to the active branch.
    let mut harness = program()?;
    report_demo_stages(&mut harness)?;
    let desk = desk_of(&mut harness)?;

    // 1. Open Files tab and click Configure -> jumps straight into Settings -> Git Remotes Add form for active branch.
    click_desk_node(&mut harness, desk, DeskNode::RightPanel(RightPanelNode::PanelTabFiles))?;
    click_desk_node(&mut harness, desk, DeskNode::files(FilesPaneNode::GitConfigureBtn))?;
    assert!(!harness.state(desk)?.git_config_open(), "legacy inline Files Git form must stay closed");
    assert!(harness.state(desk)?.settings_modal_open());
    assert_eq!(harness.state(desk)?.settings_tab(), SettingsTab::GitRemotes);
    assert!(harness.state(desk)?.settings_git_editor_is_adding());

    // Select Pong (`project/1`) and save a remote.
    select_head_pill(&mut harness, desk, "project/1")?;
    fill_and_save_git_remote(
        &mut harness,
        desk,
        "https://github.com/org/pong.git",
        Some("git/pong"),
        "Ada Lovelace",
        "ada@example.com",
    )?;
    assert!(!harness.state(desk)?.settings_git_editor_open(), "saving valid remote returns to list");
    let remotes_after_first = harness.state(desk)?.settings_git_remote_items();
    assert_eq!(remotes_after_first.len(), 1);
    assert_eq!(remotes_after_first[0].head_badge.as_str(), "project/1");
    assert_eq!(remotes_after_first[0].title.as_str(), "Pong");

    // 2. Add a second remote for `Void (Studio) · engine/main` via `+ Add Remote`.
    click_desk_node(&mut harness, desk, DeskNode::settings(SettingsModalNode::SettingsGitAddBtn))?;
    select_head_pill(&mut harness, desk, "engine/main")?;
    fill_and_save_git_remote(
        &mut harness,
        desk,
        "https://github.com/org/studio.git",
        None,
        "Grace Hopper",
        "grace@example.com",
    )?;

    let remotes = harness.state(desk)?.settings_git_remote_items();
    assert_eq!(remotes.len(), 2, "multi-remote manager must list remotes across multiple projects/heads");
    assert!(remotes.iter().any(|item| item.head_badge.as_str() == "project/1" && item.title.as_str() == "Pong"));
    assert!(
        remotes.iter().any(|item| item.head_badge.as_str() == "engine/main" && item.title.as_str() == "Void (Studio)")
    );

    let pong_idx = remotes.iter().find(|item| item.head_badge.as_str() == "project/1").expect("pong card").index;
    let studio_idx = remotes.iter().find(|item| item.head_badge.as_str() == "engine/main").expect("studio card").index;

    // 3. Edit the Pong remote (`project/1`) directly from its card (`Place(3)` = action row, `Place(2)` = Edit).
    let list_root = DeskNode::settings(SettingsModalNode::SettingsGitRemoteList).path();
    let card_btn = |card: u64, action: u32| {
        list_root.child(Segment::Item(ItemKey::new(card))).child(Segment::Place(3)).child(Segment::Place(action))
    };
    click_path(&mut harness, desk, &card_btn(pong_idx, 2))?;
    assert!(harness.state(desk)?.settings_git_editor_is_editing());
    assert!(harness.state(desk)?.settings_git_editing_target_label().as_str().contains("project/1"));
    assert_eq!(harness.state(desk)?.git_url_draft(), "https://github.com/org/pong.git");
    click_desk_node(&mut harness, desk, DeskNode::settings(SettingsModalNode::SettingsGitCancelBtn))?;

    // 4. Trigger Pull, Push, and Remove on the Studio remote (`engine/main`) while leaving `project/1` intact.
    click_path(&mut harness, desk, &card_btn(studio_idx, 0))?;
    click_path(&mut harness, desk, &card_btn(studio_idx, 1))?;
    click_path(&mut harness, desk, &card_btn(studio_idx, 3))?;
    run(&mut harness, 3);

    let remaining = harness.state(desk)?.settings_git_remote_items();
    assert_eq!(remaining.len(), 1, "removing one remote must keep other projects' remotes untouched");
    assert_eq!(remaining[0].head_badge.as_str(), "project/1");

    Ok(())
}

#[test]
fn settings_modal_passes_strict_four_theme_audits_at_1024x700_and_1440x900() -> Result<(), Unheard> {
    // Catches overflow, text clipping, contrast failures, or PopupSurfaceBlend across all 4 themes (`Sumi`,
    // `Obsidian`, `Kuro`, `Washi`), all 3 Settings tabs, and both `1024x700` and `1440x900` viewports.
    let mut harness = program()?;
    report_demo_stages(&mut harness)?;
    let desk = desk_of(&mut harness)?;
    let bus = harness.root::<StageBus>();

    let main_cfg = GitRemoteConfig {
        head: Symbol::parse("engine/main").expect("valid symbol"),
        url: Str::from_static("https://github.com/iamacoffeepot/studio.git"),
        remote_branch: Str::from_static("refs/heads/main"),
        secret_name: Some(Str::from_static("git/github")),
        author_name: Str::from_static("Ada Lovelace"),
        author_email: Str::from_static("ada@example.com"),
        link_policy: GitLinkPolicy::Refuse,
    };
    let mut main_status = StageGitRemoteStatus::from_config(&main_cfg);
    main_status.last_direction = Some(GitSyncDirection::Push);
    main_status.last_remote_oid =
        Some(GitOid::parse_hex("19be2e873665155650daef409035f429b945cdfa").expect("valid oid"));

    let pong_cfg = GitRemoteConfig {
        head: Symbol::parse("project/1").expect("valid symbol"),
        url: Str::from_static("https://github.com/iamacoffeepot/pong.git"),
        remote_branch: Str::from_static("refs/heads/main"),
        secret_name: None,
        author_name: Str::from_static("Grace Hopper"),
        author_email: Str::from_static("grace@example.com"),
        link_policy: GitLinkPolicy::Materialize,
    };
    let mut pong_status = StageGitRemoteStatus::from_config(&pong_cfg);
    pong_status.phase = StageGitPhase::Idle;
    pong_status.last_error = Str::from_static("git push failed: non-fast-forward update");

    let themes = [
        ("Sumi", SettingsModalNode::ThemeSumiBtn),
        ("Obsidian", SettingsModalNode::ThemeObsidianBtn),
        ("Kuro", SettingsModalNode::ThemeKuroBtn),
        ("Washi", SettingsModalNode::ThemeWashiBtn),
    ];

    for (viewport_label, width, height) in [("1024x700", 1024, 700), ("1440x900", 1440, 900)] {
        resize_window(&mut harness, desk, width, height)?;

        for (theme_name, theme_btn) in themes {
            if !harness.state(desk)?.settings_modal_open() {
                click_desk_node(&mut harness, desk, DeskNode::Titlebar(TitlebarNode::PrefsBtn))?;
            }
            click_desk_node(&mut harness, desk, DeskNode::settings(SettingsModalNode::SettingsTabAppearanceBtn))?;
            click_desk_node(&mut harness, desk, DeskNode::settings(theme_btn))?;
            assert_clean_settings_audit(
                &inspect(&mut harness, desk)?,
                &format!("{viewport_label} {theme_name} Settings Appearance"),
            );

            click_desk_node(&mut harness, desk, DeskNode::settings(SettingsModalNode::SettingsTabAgentsBtn))?;
            assert_clean_settings_audit(
                &inspect(&mut harness, desk)?,
                &format!("{viewport_label} {theme_name} Settings Agents"),
            );

            // Empty Git Remotes state.
            harness.tell(bus, &StageGitSync { remotes: Vec::new() })?;
            run(&mut harness, 2);
            click_desk_node(&mut harness, desk, DeskNode::settings(SettingsModalNode::SettingsTabGitBtn))?;
            assert_clean_settings_audit(
                &inspect(&mut harness, desk)?,
                &format!("{viewport_label} {theme_name} Settings Git Remotes (empty)"),
            );

            // Multi-remote list with sync status + error alert.
            harness.tell(bus, &StageGitSync { remotes: vec![main_status.clone(), pong_status.clone()] })?;
            run(&mut harness, 2);
            assert_clean_settings_audit(
                &inspect(&mut harness, desk)?,
                &format!("{viewport_label} {theme_name} Settings Git Remotes (multi-remote)"),
            );

            // Add Remote form with Custom head input + validation error.
            click_desk_node(&mut harness, desk, DeskNode::settings(SettingsModalNode::SettingsGitAddBtn))?;
            assert_clean_settings_audit(
                &inspect(&mut harness, desk)?,
                &format!("{viewport_label} {theme_name} Settings Git Remotes (add form)"),
            );
            click_desk_node(&mut harness, desk, DeskNode::settings(SettingsModalNode::SettingsGitCancelBtn))?;

            // Storage tab: initial loading state.
            harness.tell(bus, &StageStorageSync { snapshot: StageStorageSnapshot::default() })?;
            run(&mut harness, 2);
            click_desk_node(&mut harness, desk, DeskNode::settings(SettingsModalNode::SettingsTabStorageBtn))?;
            assert_clean_settings_audit(
                &inspect(&mut harness, desk)?,
                &format!("{viewport_label} {theme_name} Settings Storage (loading)"),
            );

            // Storage tab: populated stats + proportional breakdown bar + blob categories + folders.
            harness.tell(bus, &StageStorageSync { snapshot: sample_storage_snapshot(1) })?;
            run(&mut harness, 2);
            assert_clean_settings_audit(
                &inspect(&mut harness, desk)?,
                &format!("{viewport_label} {theme_name} Settings Storage (populated)"),
            );
        }
    }

    Ok(())
}

fn sample_storage_snapshot(revision: u64) -> StageStorageSnapshot {
    StageStorageSnapshot {
        loaded: true,
        revision,
        total_bytes: 432_450_000,
        locations: vec![
            StorageLocationStat {
                kind: StorageLocationKind::JournalRoot,
                status: StorageLocationStatus::Present,
                path: Str::from_static("/var/lib/bloomery/studio/journal"),
                file_count: 324,
                bytes: 214_600_000,
                database_bytes: 19_200_000,
                blob_dir_bytes: 195_400_000,
            },
            StorageLocationStat {
                kind: StorageLocationKind::WasiCache,
                status: StorageLocationStatus::Present,
                path: Str::from_static("/var/cache/bloomery/wasi-cwasm"),
                file_count: 14,
                bytes: 98_400_000,
                database_bytes: 0,
                blob_dir_bytes: 0,
            },
            StorageLocationStat {
                kind: StorageLocationKind::ReactorsCache,
                status: StorageLocationStatus::Present,
                path: Str::from_static("/var/cache/bloomery/reactors"),
                file_count: 9,
                bytes: 34_250_000,
                database_bytes: 0,
                blob_dir_bytes: 0,
            },
            StorageLocationStat {
                kind: StorageLocationKind::SabiAssets,
                status: StorageLocationStatus::Present,
                path: Str::from_static("/opt/bloomery/sabi/toolchain-bundles/sysroot.bundle.gz"),
                file_count: 5,
                bytes: 85_200_000,
                database_bytes: 0,
                blob_dir_bytes: 0,
            },
        ],
        journal: JournalStorageStats {
            entry_count: 1_482,
            head_seq: 1_482,
            head_count: 14,
            schema_count: 42,
            blob_count: 318,
            blob_bytes: 196_800_000,
            inline_blob_bytes: 1_400_000,
            blob_categories: vec![
                BlobCategoryStat { category: BlobCategory::CompiledWasmBuilds, count: 24, bytes: 142_800_000 },
                BlobCategoryStat { category: BlobCategory::VisualArtifacts, count: 48, bytes: 32_500_000 },
                BlobCategoryStat { category: BlobCategory::SourceTreesAndFiles, count: 220, bytes: 14_900_000 },
                BlobCategoryStat { category: BlobCategory::Audio, count: 6, bytes: 5_200_000 },
                BlobCategoryStat { category: BlobCategory::Other, count: 20, bytes: 1_400_000 },
            ],
        },
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, aethereal_data::Plain)]
#[kind(name = "bloomery.desk_tests.storage_probe_config")]
struct StorageProbeConfig;

#[derive(Debug, Default, aethereal_data::Plain)]
#[kind(name = "bloomery.desk_tests.storage_probe")]
struct StorageProbe {
    refresh_count: u32,
}

#[aethereal_actor::actor(depends(StageBus))]
impl StorageProbe {
    fn begin(
        _: StorageProbeConfig,
        turn: &mut aethereal_actor::Beginning<'_, Self>,
    ) -> Result<Self, aethereal_actor::Fault> {
        turn.to(aethereal_actor::path::<StageBus>(())).send(&SubscribeStorageBridge)?;
        Ok(Self { refresh_count: 0 })
    }

    #[tell]
    fn on_action(
        &mut self,
        action: StageStorageAction,
        turn: &mut aethereal_actor::Turn<'_, Self>,
    ) -> Result<(), aethereal_actor::Fault> {
        if matches!(action, StageStorageAction::Refresh) {
            self.refresh_count = self.refresh_count.saturating_add(1);
            let snapshot = sample_storage_snapshot(u64::from(self.refresh_count));
            turn.to(aethereal_actor::path::<StageBus>(())).send(&StageStorageSync { snapshot })?;
        }
        Ok(())
    }
}

#[test]
fn settings_storage_tab_dispatches_refresh_and_renders_live_stats() -> Result<(), Unheard> {
    use aethereal_bloomery_stage::{ReadStageSnapshot, StageBusCommand, StageBusConfig};
    use aethereal_substrate::Engine;
    use aethereal_substrate::harness::Bench as BareBench;
    use core::num::NonZeroUsize;

    // Catches broken Settings -> Storage tab switching, missing RefreshStorageStats dispatch on tab open or Refresh
    // click, stuck Refreshing state, or missing proportional bar / folder / journal readouts.
    let mut harness = program()?;
    report_demo_stages(&mut harness)?;
    let desk = desk_of(&mut harness)?;
    let bus = harness.root::<StageBus>();

    // Open Settings -> Storage without a bridge first: enters loading + Refreshing state cleanly.
    click_desk_node(&mut harness, desk, DeskNode::Titlebar(TitlebarNode::PrefsBtn))?;
    click_desk_node(&mut harness, desk, DeskNode::settings(SettingsModalNode::SettingsTabStorageBtn))?;
    assert_eq!(harness.state(desk)?.settings_tab(), SettingsTab::Storage);
    assert!(!harness.state(desk)?.has_storage_stats());
    assert!(harness.state(desk)?.is_storage_refreshing());
    assert_eq!(harness.state(desk)?.storage_refresh_button_label(), "Refreshing…");

    // Host publishes populated storage stats -> Refreshing settles and visuals render.
    harness.tell(bus, &StageStorageSync { snapshot: sample_storage_snapshot(1) })?;
    run(&mut harness, 3);
    assert!(harness.state(desk)?.has_storage_stats());
    assert!(!harness.state(desk)?.is_storage_refreshing());
    assert_eq!(harness.state(desk)?.storage_refresh_button_label(), "Refresh");
    assert_eq!(harness.state(desk)?.storage_entries_value().as_str(), "1,482");
    assert_eq!(harness.state(desk)?.storage_heads_value().as_str(), "14");
    assert_eq!(harness.state(desk)?.storage_schemas_value().as_str(), "42");
    assert_eq!(harness.state(desk)?.storage_blobs_count_value().as_str(), "318");
    assert_eq!(harness.state(desk)?.storage_bar_segments().len(), 5);
    assert_eq!(harness.state(desk)?.storage_blob_category_items().len(), 5);
    assert_eq!(harness.state(desk)?.storage_folder_items().len(), 4);

    // Clicking Refresh dispatches StageBusCommand::RefreshStorageStats and transitions back to Refreshing… until
    // the next revision arrives.
    click_desk_node(
        &mut harness,
        desk,
        DeskNode::settings_storage(SettingsStoragePaneNode::SettingsStorageRefreshBtn),
    )?;
    assert!(harness.state(desk)?.is_storage_refreshing());

    // Push revision 2 with a disabled Reactors Cache and verify Refresh settles and disabled label displays.
    let mut rev2 = sample_storage_snapshot(2);
    rev2.locations[2].status = StorageLocationStatus::Disabled;
    rev2.locations[2].path = Str::empty();
    rev2.locations[2].bytes = 0;
    harness.tell(bus, &StageStorageSync { snapshot: rev2 })?;
    run(&mut harness, 3);
    assert!(!harness.state(desk)?.is_storage_refreshing());
    let folders = harness.state(desk)?.storage_folder_items();
    assert_eq!(folders[2].stats_line.as_str(), "Disabled / in-memory");

    // Verify end-to-end StageBusCommand::RefreshStorageStats delivery to a subscribed host StorageProbe.
    let probe_engine = Engine::new(NonZeroUsize::MIN, 1 << 16, 0, 1 << 20, 0)
        .with_cycle::<()>()
        .add_root::<StageBus>(&(), StageBusConfig)?
        .add_root::<StorageProbe>(&(), StorageProbeConfig)?
        .ready();
    let mut probe_harness = Harness::<BareBench>::bare(probe_engine)?;
    let probe_bus = probe_harness.root::<StageBus>();
    let probe = probe_harness.root::<StorageProbe>();
    probe_harness.settle();
    probe_harness.tell(probe_bus, &StageBusCommand::RefreshStorageStats)?;
    probe_harness.settle();
    assert_eq!(probe_harness.state(probe)?.refresh_count, 1);
    let asked = probe_harness.ask(probe_bus, &ReadStageSnapshot)?;
    probe_harness.settle();
    let Answered::Yes(snap) = probe_harness.answer(asked)? else {
        panic!("expected StageHubSnapshot answer");
    };
    assert!(snap.storage.loaded);
    assert_eq!(snap.storage.revision, 1);

    Ok(())
}
