//! End-to-end offscreen `Environments` and 4-theme strict `Screen::inspect` tests for the centered Studio Settings modal
//! (`Appearance | Agents | Git Remotes`) and multi-remote Git manager across projects and heads.

use super::driving::{
    THEMES, assert_clean_audit, click_desk_node, click_path, inspect, pick_theme, press_escape, send_sandbox,
    type_into_node,
};
use super::git::{commit_bench_batch, deploy_git_view};
use super::{program, report_demo_stages, run};
use crate::Desk;
use crate::runtime::GitBridge;
use crate::tests::{Bench, desk_of, program_with_guests, program_with_guests_read_only_daemons};
use aethereal_actor::{ActorRef, Answered};
use aethereal_bloomery_desk::{
    DaemonsAvailability, DaemonsControlBinding, DaemonsWatchPhase, DeskNode, FilesPaneNode, RightPanelNode,
    SettingsAudioPaneNode, SettingsDaemonsPaneNode, SettingsModalNode, SettingsStoragePaneNode, SettingsTab,
    TitlebarNode,
};
use aethereal_bloomery_git::{
    GitAction, GitLinkPolicy, GitRemoteConfig, GitRemoteConfigured, GitSyncDirection, GitSynced, SyncedNames,
};
use aethereal_bloomery_journal::{Batch, Cause, Symbol};
use aethereal_bloomery_stage::{
    AudioDeviceSelection, AudioInactiveReason, AudioOutputDevice, AudioOutputNotice, AudioOutputStatus,
    AudioSettingsSnapshot, BlobCategory, BlobCategoryStat, JournalStorageStats, StageAudioAction, StageAudioSync,
    StageBus, StageHibernationPolicy, StageStorageAction, StageStorageSnapshot, StageStorageSync, StorageLocationKind,
    StorageLocationStat, StorageLocationStatus, SubscribeAudioBridge, SubscribeStorageBridge,
};
use aethereal_bloomery_tree::git::GitOid;
use aethereal_bloomery_tree::{Commit, Tree};
use aethereal_daemons::{
    CodeStatus, DaemonEntry, DaemonEvent, DaemonState, Daemons, DependencyRestart, HolderSummary, ListDaemons,
    RestartPolicy,
};
use aethereal_data::Str;
use aethereal_data::{ActorId, ActorPath, Digest, KeyName, Kind, KindName};
use aethereal_math::Vec2;
use aethereal_substrate::harness::{Harness, Unheard};
use aethereal_ui::{ItemKey, Resize, SandboxAction, Segment, Viewport, assert_screen_clean};
use std::collections::BTreeMap;

fn resize_window(harness: &mut Harness<Bench>, desk: ActorRef<Desk>, width: u32, height: u32) -> Result<(), Unheard> {
    harness.tell(desk, &Resize { viewport: Viewport::window(width, height, 1.0) })?;
    run(harness, 3);
    Ok(())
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
    deploy_git_view(&mut harness)?;
    report_demo_stages(&mut harness)?;
    let desk = desk_of(&mut harness)?;

    // 1. Open Files tab and click Configure -> jumps straight into Settings -> Git Remotes Add form for active branch.
    click_desk_node(&mut harness, desk, DeskNode::RightPanel(RightPanelNode::PanelTabFiles))?;
    click_desk_node(&mut harness, desk, DeskNode::files(FilesPaneNode::GitConfigureBtn))?;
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
    deploy_git_view(&mut harness)?;
    report_demo_stages(&mut harness)?;
    let desk = desk_of(&mut harness)?;
    let bus = harness.root::<StageBus>();
    let bridge = harness.root::<GitBridge>();

    let main_head = Symbol::parse("engine/main").expect("valid symbol");
    let main_cfg = GitRemoteConfig {
        head: main_head,
        url: Str::from_static("https://github.com/iamacoffeepot/studio.git"),
        remote_branch: Str::from_static("refs/heads/main"),
        secret_name: Some(Str::from_static("git/github")),
        author_name: Str::from_static("Ada Lovelace"),
        author_email: Str::from_static("ada@example.com"),
        link_policy: GitLinkPolicy::Refuse,
    };

    let pong_head = Symbol::parse("project/1").expect("valid symbol");
    let pong_cfg = GitRemoteConfig {
        head: pong_head,
        url: Str::from_static("https://github.com/iamacoffeepot/pong.git"),
        remote_branch: Str::from_static("refs/heads/main"),
        secret_name: None,
        author_name: Str::from_static("Grace Hopper"),
        author_email: Str::from_static("grace@example.com"),
        link_policy: GitLinkPolicy::Materialize,
    };

    for (viewport_label, width, height) in [("1024x700", 1024, 700), ("1440x900", 1440, 900)] {
        resize_window(&mut harness, desk, width, height)?;

        for theme in THEMES {
            if !harness.state(desk)?.settings_modal_open() {
                click_desk_node(&mut harness, desk, DeskNode::Titlebar(TitlebarNode::PrefsBtn))?;
            }
            click_desk_node(&mut harness, desk, DeskNode::settings(SettingsModalNode::SettingsTabAppearanceBtn))?;
            pick_theme(&mut harness, desk, theme)?;
            assert_clean_audit(
                &inspect(&mut harness, desk)?,
                &format!("{viewport_label} {theme:?} Settings Appearance"),
            );

            click_desk_node(&mut harness, desk, DeskNode::settings(SettingsModalNode::SettingsTabAgentsBtn))?;
            assert_clean_audit(&inspect(&mut harness, desk)?, &format!("{viewport_label} {theme:?} Settings Agents"));

            // Empty Git Remotes state (ensure both remotes are removed through `GitBridge` -> `GitView`).
            harness.tell(bridge, &GitAction::Remove { head: main_head })?;
            harness.tell(bridge, &GitAction::Remove { head: pong_head })?;
            run(&mut harness, 4);
            click_desk_node(&mut harness, desk, DeskNode::settings(SettingsModalNode::SettingsTabGitBtn))?;
            assert_clean_audit(
                &inspect(&mut harness, desk)?,
                &format!("{viewport_label} {theme:?} Settings Git Remotes (empty)"),
            );

            // Multi-remote list folded by `GitView` + live error alert pushed directly from `GitBridge`.
            let mut batch = Batch::new();
            let tree = batch.stage(&Tree::new(BTreeMap::new())).expect("stage tree");
            let commit = batch
                .stage(&Commit { tree, parents: Vec::new(), message: Str::from_static("sync\n"), author: None })
                .expect("stage commit");
            batch.event(&GitRemoteConfigured { config: main_cfg.clone() }, Cause::Seed).expect("stage main");
            batch
                .event(
                    &GitSynced {
                        direction: GitSyncDirection::Push,
                        head: main_head,
                        remote_oid: GitOid::parse_hex("19be2e873665155650daef409035f429b945cdfa").expect("valid oid"),
                        bloomery_commit: commit,
                        updated: true,
                        names: SyncedNames::Known,
                    },
                    Cause::Seed,
                )
                .expect("stage synced");
            batch.event(&GitRemoteConfigured { config: pong_cfg.clone() }, Cause::Seed).expect("stage pong");
            commit_bench_batch(&mut harness, &batch)?;
            harness.tell(bridge, &GitAction::Push { head: pong_head, force: false })?;
            run(&mut harness, 4);
            assert_clean_audit(
                &inspect(&mut harness, desk)?,
                &format!("{viewport_label} {theme:?} Settings Git Remotes (multi-remote)"),
            );

            // Add Remote form with Custom head input + validation error.
            click_desk_node(&mut harness, desk, DeskNode::settings(SettingsModalNode::SettingsGitAddBtn))?;
            assert_clean_audit(
                &inspect(&mut harness, desk)?,
                &format!("{viewport_label} {theme:?} Settings Git Remotes (add form)"),
            );
            click_desk_node(&mut harness, desk, DeskNode::settings(SettingsModalNode::SettingsGitCancelBtn))?;

            // Storage tab: initial loading state.
            harness.tell(bus, &StageStorageSync { snapshot: StageStorageSnapshot::default() })?;
            run(&mut harness, 2);
            click_desk_node(&mut harness, desk, DeskNode::settings(SettingsModalNode::SettingsTabStorageBtn))?;
            assert_clean_audit(
                &inspect(&mut harness, desk)?,
                &format!("{viewport_label} {theme:?} Settings Storage (loading)"),
            );

            // Daemons tab: live connected empty state via direct DaemonsQuery subscription.
            click_desk_node(&mut harness, desk, DeskNode::settings(SettingsModalNode::SettingsTabDaemonsBtn))?;
            harness.tell(desk, &DaemonEvent::Snapshot { daemons: Vec::new() })?;
            run(&mut harness, 2);
            assert_clean_audit(
                &inspect(&mut harness, desk)?,
                &format!("{viewport_label} {theme:?} Settings Daemons (empty)"),
            );

            // Daemons tab: populated multi-state list with stale code, holders, and long unbroken fault text.
            harness.tell(desk, &DaemonEvent::Snapshot { daemons: sample_daemon_entries() })?;
            run(&mut harness, 2);
            assert_clean_audit(
                &inspect(&mut harness, desk)?,
                &format!("{viewport_label} {theme:?} Settings Daemons (populated)"),
            );

            // Audio tab: inactive (no hardware output device) state.
            harness.tell(
                bus,
                &StageAudioSync {
                    snapshot: AudioSettingsSnapshot {
                        revision: 1,
                        status: AudioOutputStatus::Inactive { reason: AudioInactiveReason::NoOutputDevice },
                        selection: AudioDeviceSelection::SystemDefault,
                        devices: Vec::new(),
                        master_gain: 1.0,
                        muted: false,
                        notice: AudioOutputNotice::None,
                    },
                },
            )?;
            run(&mut harness, 2);
            click_desk_node(&mut harness, desk, DeskNode::settings(SettingsModalNode::SettingsTabAudioBtn))?;
            assert_clean_audit(
                &inspect(&mut harness, desk)?,
                &format!("{viewport_label} {theme:?} Settings Audio (inactive)"),
            );

            // Audio tab: active stream with multiple devices, fallback notice, and partial master gain.
            harness.tell(bus, &StageAudioSync { snapshot: sample_audio_snapshot(2) })?;
            run(&mut harness, 2);
            assert_clean_audit(
                &inspect(&mut harness, desk)?,
                &format!("{viewport_label} {theme:?} Settings Audio (active)"),
            );

            // Storage tab: populated stats + proportional breakdown bar + blob categories + folders.
            harness.tell(bus, &StageStorageSync { snapshot: sample_storage_snapshot(1) })?;
            run(&mut harness, 2);
            click_desk_node(&mut harness, desk, DeskNode::settings(SettingsModalNode::SettingsTabStorageBtn))?;
            assert_clean_audit(
                &inspect(&mut harness, desk)?,
                &format!("{viewport_label} {theme:?} Settings Storage (populated)"),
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

fn sample_daemon_entries() -> Vec<DaemonEntry> {
    let running_baker = DaemonEntry {
        kind: KindName::new("ichor.mesh.baker"),
        key: None,
        path: ActorPath::new("aether.daemons/ichor.mesh.baker"),
        state: DaemonState::Running,
        generation: 2,
        crashes: 0,
        restart: RestartPolicy::Permanent,
        on_dependency_restart: DependencyRestart::OneForOne,
        dependencies: vec![KindName::new("aether.assets.cache")],
        code_status: CodeStatus::OutOfDate {
            running: Digest::of(b"baker-v1"),
            head: Digest::of(b"baker-v2"),
            pinned_by: vec![HolderSummary {
                actor: ActorId::new(11),
                path: Some(ActorPath::new("screens/ichor.viewer:1")),
            }],
        },
        holders: vec![HolderSummary { actor: ActorId::new(11), path: Some(ActorPath::new("screens/ichor.viewer:1")) }],
    };
    let starting_worker = DaemonEntry {
        kind: KindName::new("bloomery.indexer.worker"),
        key: Some(KeyName::new("shard-7")),
        path: ActorPath::new("aether.daemons/bloomery.indexer.worker:shard-7"),
        state: DaemonState::Starting,
        generation: 0,
        crashes: 0,
        restart: RestartPolicy::Transient,
        on_dependency_restart: DependencyRestart::Cascade,
        dependencies: Vec::new(),
        code_status: CodeStatus::UpToDate,
        holders: Vec::new(),
    };
    let backoff_sync = DaemonEntry {
        kind: KindName::new("bloomery.sync.relay"),
        key: Some(KeyName::new("primary")),
        path: ActorPath::new("aether.daemons/bloomery.sync.relay:primary"),
        state: DaemonState::Backoff { attempt: 2, next_at_nanos: 12_000_000_000 },
        generation: 3,
        crashes: 2,
        restart: RestartPolicy::Permanent,
        on_dependency_restart: DependencyRestart::OneForOne,
        dependencies: Vec::new(),
        code_status: CodeStatus::UpToDate,
        holders: Vec::new(),
    };
    let unresponsive_probe = DaemonEntry {
        kind: KindName::new("bloomery.physics.solver"),
        key: None,
        path: ActorPath::new("aether.daemons/bloomery.physics.solver"),
        state: DaemonState::Unresponsive,
        generation: 1,
        crashes: 1,
        restart: RestartPolicy::Temporary,
        on_dependency_restart: DependencyRestart::OneForOne,
        dependencies: Vec::new(),
        code_status: CodeStatus::UpToDate,
        holders: Vec::new(),
    };
    let faulted_daemon = DaemonEntry {
        kind: KindName::new("bloomery.shader.compiler"),
        key: None,
        path: ActorPath::new("aether.daemons/bloomery.shader.compiler"),
        state: DaemonState::Faulted {
            crashes: 5,
            reason: Str::from_static(
                "wasm trap: unreachable at /modules/bloomery_shader_compiler_v4_pipeline_stage_entry_point_without_spaces_exceeding_modal_width_easily:0x0041f8a2",
            ),
        },
        generation: 5,
        crashes: 5,
        restart: RestartPolicy::Permanent,
        on_dependency_restart: DependencyRestart::OneForOne,
        dependencies: Vec::new(),
        code_status: CodeStatus::UpToDate,
        holders: Vec::new(),
    };

    vec![running_baker, starting_worker, backoff_sync, unresponsive_probe, faulted_daemon]
}

#[test]
fn settings_daemons_tab_subscribes_on_open_unsubscribes_on_close_and_renders_states() -> Result<(), Unheard> {
    // Catches idle `Daemons` subscription while Settings is closed, broken direct `SubscribeDaemons`/`UnsubscribeDaemons`,
    // enabled/disabled button invariants across daemon states, long unbroken error overflow, or dropped direct
    // `DaemonsControl` refusal alerts.
    let mut harness = program()?;
    report_demo_stages(&mut harness)?;
    let desk = desk_of(&mut harness)?;
    let daemons = harness.root::<Daemons>();

    // While Settings is closed: zero subscription, zero ListDaemons traffic.
    assert_eq!(harness.state(daemons)?.subscriber_count(), 0, "Desk must not subscribe to Daemons while closed");
    assert_eq!(harness.state(desk)?.daemons_watch_phase(), DaemonsWatchPhase::Unsubscribed);
    assert!(harness.state(desk)?.can_control_daemons(), "TestHost grants ProtocolRef<DaemonsControl>");

    // Opening Settings subscribes directly to Daemons and resolves the initial connected empty snapshot.
    click_desk_node(&mut harness, desk, DeskNode::Titlebar(TitlebarNode::PrefsBtn))?;
    assert_eq!(harness.state(daemons)?.subscriber_count(), 1, "opening Settings subscribes directly to Daemons");
    assert_eq!(harness.state(desk)?.daemons_watch_phase(), DaemonsWatchPhase::Subscribed);
    assert_eq!(harness.state(desk)?.daemons_availability(), DaemonsAvailability::Connected);

    click_desk_node(&mut harness, desk, DeskNode::settings(SettingsModalNode::SettingsTabDaemonsBtn))?;
    assert_eq!(harness.state(desk)?.settings_tab(), SettingsTab::Daemons);
    assert!(!harness.state(desk)?.has_any_daemons());
    let empty_report = assert_screen_clean(&harness.state(desk)?.ui);
    assert_clean_audit(&empty_report, "Settings -> Daemons (connected empty)");

    // Feed a multi-state DaemonEvent::Snapshot directly into Desk to audit all 5 lifecycle badges & long error wrap.
    harness.tell(desk, &DaemonEvent::Snapshot { daemons: sample_daemon_entries() })?;
    run(&mut harness, 3);
    assert!(harness.state(desk)?.has_any_daemons());
    assert_eq!(harness.state(desk)?.settings_daemon_count_label().as_str(), "1/5");

    let rows = harness.state(desk)?.daemon_rows();
    assert_eq!(rows.len(), 5);
    assert_eq!(rows[0].kind_label.as_str(), "bloomery.indexer.worker");
    assert_eq!(rows[0].key_label.as_str(), ":shard-7");
    assert_eq!(rows[0].state_label.as_str(), "Starting");
    assert!(!rows[0].restart_enabled, "Starting daemon controls must stay disabled");
    assert!(!rows[0].stop_enabled, "Starting daemon controls must stay disabled");

    assert_eq!(rows[1].kind_label.as_str(), "bloomery.physics.solver");
    assert_eq!(rows[1].state_label.as_str(), "Unresponsive");
    assert_eq!(rows[1].restart_label.as_str(), "Force Restart");
    assert_eq!(rows[1].stop_label.as_str(), "Force Stop");
    assert!(rows[1].restart_enabled);
    assert!(rows[1].stop_enabled);

    assert_eq!(rows[2].kind_label.as_str(), "bloomery.shader.compiler");
    assert_eq!(rows[2].state_label.as_str(), "Faulted");
    assert!(rows[2].has_fault);
    assert!(rows[2].restart_enabled);
    assert!(rows[2].stop_enabled);

    assert_eq!(rows[3].kind_label.as_str(), "bloomery.sync.relay");
    assert_eq!(rows[3].state_label.as_str(), "Backing Off (#2)");
    assert!(rows[3].restart_enabled);
    assert!(rows[3].stop_enabled);

    assert_eq!(rows[4].kind_label.as_str(), "ichor.mesh.baker");
    assert_eq!(rows[4].key_label.as_str(), "(singleton)");
    assert_eq!(rows[4].state_label.as_str(), "Running");
    assert_eq!(rows[4].code_label.as_str(), "Stale Code");
    assert!(rows[4].restart_enabled);
    assert!(rows[4].stop_enabled);
    assert!(rows[4].has_detail_line);

    let report = assert_screen_clean(&harness.state(desk)?.ui);
    assert_clean_audit(&report, "Settings -> Daemons (multi-state + long errors)");

    let modal_path = DeskNode::settings(SettingsModalNode::SettingsModalCard).path().format_str();
    let modal_rect = report
        .nodes
        .iter()
        .find(|node| node.path.as_str() == modal_path.as_str())
        .expect("settings modal node in inspected screen")
        .rect;
    let list_prefix = DeskNode::settings_daemons(SettingsDaemonsPaneNode::SettingsDaemonsList).path().format_str();
    for node in report.nodes.iter().filter(|node| node.path.as_str().starts_with(list_prefix.as_str())) {
        assert!(
            node.rect.min.x >= modal_rect.min.x - 0.5 && node.rect.max.x <= modal_rect.max.x + 0.5,
            "daemon list node {} ({:?}) overflowed settings modal horizontally ({:?})",
            node.path,
            node.rect,
            modal_rect
        );
    }

    // Clicking Force Restart on visible synthetic row 1 (`bloomery.physics.solver`, absent in live Daemons) dispatches
    // directly over ProtocolRef<DaemonsControl> -> live Daemons answers NotRunning -> global refusal alert surfaces cleanly.
    let solver_restart_path = report
        .nodes
        .iter()
        .find(|node| {
            node.path.as_str().starts_with(&format!("{list_prefix}/#1/")) && node.text.as_str() == "Force Restart"
        })
        .map(|node| node.path.clone())
        .expect("Force Restart button on bloomery.physics.solver row");
    let clicked = send_sandbox(&mut harness, desk, SandboxAction::ClickPath { path: solver_restart_path })?;
    assert!(clicked.applied);
    run(&mut harness, 3);
    assert!(
        harness.state(desk)?.settings_daemons_has_global_notice(),
        "NotRunning refusal from live Daemons must surface on global_notice"
    );
    assert!(
        harness.state(desk)?.settings_daemons_global_notice().as_str().contains("bloomery.physics.solver"),
        "refusal notice must name the missing daemon: {}",
        harness.state(desk)?.settings_daemons_global_notice()
    );

    // Dismissing the global refusal alert clears it locally immediately and stays layout-clean.
    let alert_report = assert_screen_clean(&harness.state(desk)?.ui);
    let alert_prefix =
        DeskNode::settings_daemons(SettingsDaemonsPaneNode::SettingsDaemonsGlobalAlert).path().format_str();
    let dismiss_path = alert_report
        .nodes
        .iter()
        .find(|node| node.path.as_str().starts_with(alert_prefix.as_str()) && node.text.as_str() == "Dismiss")
        .map(|node| node.path.clone())
        .expect("Dismiss button on global daemon alert");
    let dismissed = send_sandbox(&mut harness, desk, SandboxAction::ClickPath { path: dismiss_path })?;
    assert!(dismissed.applied);
    assert!(!harness.state(desk)?.settings_daemons_has_global_notice());

    // Refresh button triggers direct ListDaemons cleanly.
    click_desk_node(
        &mut harness,
        desk,
        DeskNode::settings_daemons(SettingsDaemonsPaneNode::SettingsDaemonsRefreshBtn),
    )?;
    let _ = assert_screen_clean(&harness.state(desk)?.ui);

    // Closing Settings sends UnsubscribeDaemons directly to Daemons and drops subscriber_count back to zero.
    click_desk_node(&mut harness, desk, DeskNode::settings(SettingsModalNode::SettingsCloseBtn))?;
    assert!(!harness.state(desk)?.settings_modal_open());
    assert_eq!(harness.state(desk)?.daemons_watch_phase(), DaemonsWatchPhase::Unsubscribed);
    assert_eq!(harness.state(daemons)?.subscriber_count(), 0, "closing Settings must unsubscribe from Daemons");

    Ok(())
}

#[cfg(feature = "bundled")]
#[test]
fn settings_daemons_direct_control_restarts_stops_live_daemon_and_respects_read_only_mode() -> Result<(), Unheard> {
    // Catches broken direct `DaemonsQuery` live updates, broken `ProtocolRef<DaemonsControl>` Restart/Stop dispatch
    // against a real WASM daemon (`BakerDaemon`), stale subscriptions after Escape close, or controls staying active
    // when `GrantDaemonsControl` is withheld (`ReadOnly` mode).
    use aethereal_ichor_mesh::BakerDaemon;
    use aethereal_library::{BytesPublished, Library, PublishBytes};

    // Part A: Live granted Control mode with real WASM BakerDaemon.
    let mut harness = program_with_guests()?;
    let desk = desk_of(&mut harness)?;
    let daemons = harness.root::<Daemons>();
    let library = harness.root::<Library>();

    assert_eq!(harness.state(daemons)?.subscriber_count(), 0, "no subscriber while Settings is closed");
    let ichor_blob = harness.put(aethereal_bloomery_ichor::wasm().to_vec())?;
    let publish_ask = harness.ask(library, &PublishBytes { modules: vec![ichor_blob] })?;
    let published = harness.answer(publish_ask)?;
    assert!(matches!(published, Answered::Yes(BytesPublished::Published { .. })), "{published:?}");
    run(&mut harness, 3);

    // Even after BakerDaemon auto-starts, Desk has zero subscription and zero daemon state while Settings is closed.
    assert_eq!(harness.state(daemons)?.subscriber_count(), 0);
    assert_eq!(harness.state(desk)?.daemons_watch_phase(), DaemonsWatchPhase::Unsubscribed);
    assert!(!harness.state(desk)?.has_any_daemons());

    // Open Settings -> Desk subscribes immediately and populates the left-rail Daemons count badge ("1").
    click_desk_node(&mut harness, desk, DeskNode::Titlebar(TitlebarNode::PrefsBtn))?;
    assert_eq!(harness.state(daemons)?.subscriber_count(), 1);
    assert_eq!(harness.state(desk)?.settings_daemon_count_label().as_str(), "1");

    click_desk_node(&mut harness, desk, DeskNode::settings(SettingsModalNode::SettingsTabDaemonsBtn))?;
    let initial_rows = harness.state(desk)?.daemon_rows();
    assert_eq!(initial_rows.len(), 1);
    assert_eq!(initial_rows[0].kind_label.as_str(), BakerDaemon::NAME.as_str());
    assert_eq!(initial_rows[0].state_label.as_str(), "Running");
    assert!(initial_rows[0].meta_line.as_str().contains("Gen 0"), "meta={}", initial_rows[0].meta_line);
    assert!(initial_rows[0].restart_enabled);
    assert!(initial_rows[0].stop_enabled);

    // Click Restart directly in Settings -> Daemons: BakerDaemon restarts live from Gen 0 to Gen 1.
    let report = assert_screen_clean(&harness.state(desk)?.ui);
    let list_prefix = DeskNode::settings_daemons(SettingsDaemonsPaneNode::SettingsDaemonsList).path().format_str();
    let restart_path = report
        .nodes
        .iter()
        .find(|node| node.path.as_str().starts_with(&format!("{list_prefix}/#0/")) && node.text.as_str() == "Restart")
        .map(|node| node.path.clone())
        .expect("Restart button on live BakerDaemon row");
    assert!(send_sandbox(&mut harness, desk, SandboxAction::ClickPath { path: restart_path })?.applied);
    run(&mut harness, 6);

    let after_restart = harness.state(desk)?.daemon_rows();
    assert_eq!(after_restart.len(), 1);
    assert_eq!(after_restart[0].state_label.as_str(), "Running");
    assert!(
        after_restart[0].meta_line.as_str().contains("Gen 1"),
        "live RestartDaemon via ProtocolRef<DaemonsControl> must advance generation: {}",
        after_restart[0].meta_line
    );

    // Click Stop directly in Settings -> Daemons: BakerDaemon stops live and disappears from the list.
    let report = assert_screen_clean(&harness.state(desk)?.ui);
    let stop_path = report
        .nodes
        .iter()
        .find(|node| node.path.as_str().starts_with(&format!("{list_prefix}/#0/")) && node.text.as_str() == "Stop")
        .map(|node| node.path.clone())
        .expect("Stop button on live BakerDaemon row");
    assert!(send_sandbox(&mut harness, desk, SandboxAction::ClickPath { path: stop_path })?.applied);
    run(&mut harness, 6);
    assert!(!harness.state(desk)?.has_any_daemons(), "live StopDaemon must remove BakerDaemon");

    let list_ask = harness.ask(daemons, &ListDaemons)?;
    let Answered::Yes(live_list) = harness.answer(list_ask)? else {
        panic!("ListDaemons must answer");
    };
    assert!(live_list.daemons.is_empty(), "live Daemons must have zero daemons after Stop");

    // Closing Settings via Escape sends UnsubscribeDaemons and drops subscriber_count to 0.
    press_escape(&mut harness)?;
    assert!(!harness.state(desk)?.settings_modal_open());
    assert_eq!(harness.state(daemons)?.subscriber_count(), 0);
    assert_eq!(harness.state(desk)?.daemons_watch_phase(), DaemonsWatchPhase::Unsubscribed);

    // Part B: Graceful ReadOnly mode when GrantDaemonsControl is NOT granted.
    let mut ro_harness = program_with_guests_read_only_daemons()?;
    let ro_desk = desk_of(&mut ro_harness)?;
    let ro_daemons = ro_harness.root::<Daemons>();
    let ro_library = ro_harness.root::<Library>();
    assert_eq!(ro_harness.state(ro_desk)?.daemons_control_binding(), DaemonsControlBinding::ReadOnly);
    assert!(!ro_harness.state(ro_desk)?.can_control_daemons());

    let ichor_blob = ro_harness.put(aethereal_bloomery_ichor::wasm().to_vec())?;
    let publish_ask = ro_harness.ask(ro_library, &PublishBytes { modules: vec![ichor_blob] })?;
    assert!(matches!(ro_harness.answer(publish_ask)?, Answered::Yes(BytesPublished::Published { .. })));
    run(&mut ro_harness, 3);

    click_desk_node(&mut ro_harness, ro_desk, DeskNode::Titlebar(TitlebarNode::PrefsBtn))?;
    click_desk_node(&mut ro_harness, ro_desk, DeskNode::settings(SettingsModalNode::SettingsTabDaemonsBtn))?;
    assert_eq!(ro_harness.state(ro_daemons)?.subscriber_count(), 1, "ReadOnly Desk still reads live DaemonsQuery");
    assert!(ro_harness.state(ro_desk)?.settings_daemons_helper_copy().contains("read-only"));

    let ro_rows = ro_harness.state(ro_desk)?.daemon_rows();
    assert_eq!(ro_rows.len(), 1);
    assert_eq!(ro_rows[0].kind_label.as_str(), BakerDaemon::NAME.as_str());
    assert!(!ro_rows[0].restart_enabled, "ReadOnly mode must disable Restart");
    assert!(!ro_rows[0].stop_enabled, "ReadOnly mode must disable Stop");

    // Clicking disabled Stop button in ReadOnly mode leaves BakerDaemon running and layout clean.
    let ro_report = assert_screen_clean(&ro_harness.state(ro_desk)?.ui);
    assert_clean_audit(&ro_report, "Settings -> Daemons (ReadOnly populated)");
    let ro_stop_path = ro_report
        .nodes
        .iter()
        .find(|node| node.path.as_str().starts_with(&format!("{list_prefix}/#0/")) && node.text.as_str() == "Stop")
        .map(|node| node.path.clone())
        .expect("disabled Stop button in ReadOnly mode");
    let _ = send_sandbox(&mut ro_harness, ro_desk, SandboxAction::ClickPath { path: ro_stop_path })?;
    run(&mut ro_harness, 4);
    assert_eq!(ro_harness.state(ro_desk)?.daemon_rows().len(), 1, "ReadOnly click must not stop live daemon");

    click_desk_node(&mut ro_harness, ro_desk, DeskNode::settings(SettingsModalNode::SettingsCloseBtn))?;
    assert_eq!(ro_harness.state(ro_daemons)?.subscriber_count(), 0);

    Ok(())
}

fn sample_audio_snapshot(revision: u64) -> AudioSettingsSnapshot {
    AudioSettingsSnapshot {
        revision,
        status: AudioOutputStatus::Active {
            device_name: Str::from_static("MacBook Pro Speakers"),
            sample_rate_hertz: 48_000,
            channel_count: 2,
        },
        selection: AudioDeviceSelection::SystemDefault,
        devices: vec![
            AudioOutputDevice { name: Str::from_static("MacBook Pro Speakers"), is_default: true },
            AudioOutputDevice { name: Str::from_static("Studio Headphones (USB-C DAC)"), is_default: false },
            AudioOutputDevice { name: Str::from_static("External Display Audio Output"), is_default: false },
        ],
        master_gain: 0.75,
        muted: false,
        notice: AudioOutputNotice::Message(Str::from_static(
            "Output device 'Bluetooth Headset' is unavailable; switched to System Default.",
        )),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, aethereal_data::Plain)]
#[kind(name = "bloomery.test.audio_probe_config")]
struct AudioProbeConfig;

#[derive(aethereal_data::Bound)]
#[kind(name = "bloomery.test.audio_probe")]
struct AudioProbe {
    actions: Vec<StageAudioAction>,
}

#[aethereal_actor::actor(depends(StageBus))]
impl AudioProbe {
    fn begin(
        _: AudioProbeConfig,
        turn: &mut aethereal_actor::Beginning<'_, Self>,
    ) -> Result<Self, aethereal_actor::Fault> {
        turn.to(aethereal_actor::path::<StageBus>(())).send(&SubscribeAudioBridge)?;
        Ok(Self { actions: Vec::new() })
    }

    #[tell]
    #[allow(clippy::unnecessary_wraps, reason = "actor tell handler returns Result")]
    fn on_action(&mut self, action: StageAudioAction) -> Result<(), aethereal_actor::Fault> {
        self.actions.push(action);
        Ok(())
    }
}

#[test]
fn settings_audio_tab_controls_status_devices_volume_mute_and_bus_bridge() -> Result<(), Unheard> {
    // Catches broken Settings -> Audio tab rendering, device switching, mute/volume controls, notice dismissal, or
    // StageBus -> AudioOutputBridge action routing.
    use aethereal_bloomery_stage::{StageBusCommand, StageBusConfig};
    use aethereal_substrate::Engine;
    use aethereal_substrate::harness::Bench as BareBench;
    use std::num::NonZeroUsize;

    let mut harness = program()?;
    report_demo_stages(&mut harness)?;
    let desk = desk_of(&mut harness)?;
    let bus = harness.root::<StageBus>();
    resize_window(&mut harness, desk, 1280, 820)?;

    click_desk_node(&mut harness, desk, DeskNode::Titlebar(TitlebarNode::PrefsBtn))?;
    click_desk_node(&mut harness, desk, DeskNode::settings(SettingsModalNode::SettingsTabAudioBtn))?;
    assert_eq!(harness.state(desk)?.settings_tab(), SettingsTab::Audio);
    assert!(!harness.state(desk)?.audio_can_control(), "unconfigured audio disables controls cleanly");
    assert_eq!(harness.state(desk)?.audio_status_badge_label(), "Inactive");
    let _ = assert_screen_clean(&harness.state(desk)?.ui);

    // Push an active audio snapshot with multiple devices and a fallback notice.
    harness.tell(bus, &StageAudioSync { snapshot: sample_audio_snapshot(1) })?;
    run(&mut harness, 2);

    assert!(harness.state(desk)?.audio_can_control());
    assert_eq!(harness.state(desk)?.audio_status_badge_label(), "Active");
    assert_eq!(harness.state(desk)?.audio_status_device_label().as_str(), "MacBook Pro Speakers");
    assert_eq!(harness.state(desk)?.audio_status_meta_label().as_str(), "48 kHz · 2 ch");
    assert_eq!(harness.state(desk)?.audio_master_volume_label().as_str(), "75%");
    assert!(harness.state(desk)?.audio_is_system_default_selected());
    assert_eq!(harness.state(desk)?.audio_device_rows().len(), 3);
    assert!(harness.state(desk)?.audio_has_notice());

    let report = assert_screen_clean(&harness.state(desk)?.ui);
    assert_clean_audit(&report, "Settings -> Audio (active populated)");

    // Dismissing the fallback notice clears it cleanly.
    let alert_prefix = DeskNode::settings_audio(SettingsAudioPaneNode::SettingsAudioNoticeAlert).path().format_str();
    let dismiss_path = report
        .nodes
        .iter()
        .find(|node| node.path.as_str().starts_with(alert_prefix.as_str()) && node.text.as_str() == "Dismiss")
        .map(|node| node.path.clone())
        .expect("dismiss button on audio notice alert");
    let dismissed = send_sandbox(&mut harness, desk, SandboxAction::ClickPath { path: dismiss_path })?;
    assert!(dismissed.applied);
    assert!(!harness.state(desk)?.audio_has_notice());

    // Selecting the second enumerated device marks it selected and deselects System Default.
    let list_prefix = DeskNode::settings_audio(SettingsAudioPaneNode::SettingsAudioDeviceList).path().format_str();
    let device_row_path = Str::copy_str(&format!("{list_prefix}/#1"));
    let selected_row = send_sandbox(&mut harness, desk, SandboxAction::ClickPath { path: device_row_path })?;
    assert!(selected_row.applied);
    assert!(!harness.state(desk)?.audio_is_system_default_selected());
    assert!(harness.state(desk)?.audio_device_rows()[1].selected);

    // Clicking System Default restores automatic OS routing.
    click_desk_node(
        &mut harness,
        desk,
        DeskNode::settings_audio(SettingsAudioPaneNode::SettingsAudioDefaultDeviceBtn),
    )?;
    assert!(harness.state(desk)?.audio_is_system_default_selected());

    // Clicking Mute toggles muted state and button label cleanly.
    assert_eq!(harness.state(desk)?.audio_mute_button_label(), "Mute");
    click_desk_node(&mut harness, desk, DeskNode::settings_audio(SettingsAudioPaneNode::SettingsAudioMuteBtn))?;
    assert!(harness.state(desk)?.audio_is_muted());
    assert_eq!(harness.state(desk)?.audio_mute_button_label(), "Unmute");
    click_desk_node(&mut harness, desk, DeskNode::settings_audio(SettingsAudioPaneNode::SettingsAudioMuteBtn))?;
    assert!(!harness.state(desk)?.audio_is_muted());

    // Clicking the center of the master volume slider sets master volume to 50%.
    click_desk_node(&mut harness, desk, DeskNode::settings_audio(SettingsAudioPaneNode::SettingsAudioVolumeSlider))?;
    assert_eq!(harness.state(desk)?.audio_master_volume_label().as_str(), "50%");

    // Refresh and Reconnect buttons remain clickable and layout-clean.
    click_desk_node(&mut harness, desk, DeskNode::settings_audio(SettingsAudioPaneNode::SettingsAudioRefreshBtn))?;
    click_desk_node(&mut harness, desk, DeskNode::settings_audio(SettingsAudioPaneNode::SettingsAudioReconnectBtn))?;
    let _ = assert_screen_clean(&harness.state(desk)?.ui);

    // Verify end-to-end StageBusCommand::Audio delivery to a subscribed host AudioProbe.
    let probe_engine = Engine::new(NonZeroUsize::MIN, 1 << 16, 0, 1 << 20, 0)
        .with_cycle::<()>()
        .add_root::<StageBus>(&(), StageBusConfig)?
        .add_root::<AudioProbe>(&(), AudioProbeConfig)?
        .ready();
    let mut probe_harness = Harness::<BareBench>::bare(probe_engine)?;
    let probe_bus = probe_harness.root::<StageBus>();
    let probe = probe_harness.root::<AudioProbe>();
    probe_harness.settle();

    let expected = vec![
        StageAudioAction::RefreshDevices,
        StageAudioAction::Reconnect,
        StageAudioAction::SelectDevice(AudioDeviceSelection::Named(Str::from_static("Studio Headphones"))),
        StageAudioAction::PreviewMasterGain(0.6),
        StageAudioAction::SetMasterGain(0.6),
        StageAudioAction::SetMuted(true),
        StageAudioAction::DismissNotice,
    ];
    for action in &expected {
        probe_harness.tell(probe_bus, &StageBusCommand::Audio(action.clone()))?;
    }
    probe_harness.settle();
    assert_eq!(probe_harness.state(probe)?.actions, expected);

    Ok(())
}
