//! End-to-end offscreen `Environments` and 4-theme strict `Screen::inspect` tests for the centered Studio Settings modal
//! (`Appearance | Agents | Git Remotes`) and multi-remote Git manager across projects and heads.

use super::driving::{
    THEMES, assert_clean_audit, click_desk_node, click_settings_node, click_settings_path, close_settings, inspect,
    inspect_settings, pick_theme, press_escape, send_sandbox, send_sandbox_settings, type_into_settings_node,
};
use super::git::{commit_bench_batch, deploy_git_view};
use super::{program, report_demo_stages, run};
use crate::Desk;
use crate::runtime::GitBridge;
use crate::tests::{
    Bench, desk_of, maybe_settings_of, pin_desk, program_with_audio_host, program_with_guests,
    program_with_guests_read_only_daemons, settings_of,
};
use aethereal_actor::{ActorRef, Answered};
use aethereal_audio::{
    Audio, AudioDeviceSelection, AudioInactiveReason, AudioOutputCommand, AudioOutputDevice, AudioOutputHost,
    AudioOutputNotice, AudioOutputStatus, AudioSettingsSnapshot, sanitize_master_gain,
};
use aethereal_bloomery_desk::{
    AUDIO_PREFS_FORMAT_VERSION, AUDIO_PREFS_PATH, AudioPrefsDocument, DaemonsControlBinding, DeskNode, FilesPaneNode,
    RightPanelNode, SettingsTab, TitlebarNode, decode_audio_prefs,
};
use aethereal_bloomery_git::{
    GitAction, GitLinkPolicy, GitRemoteConfig, GitRemoteConfigured, GitSyncDirection, GitSynced, SyncedNames,
};
use aethereal_bloomery_journal::{Batch, Cause, Symbol};
use aethereal_bloomery_settings::{
    AudioWatchPhase, DaemonsAvailability, DaemonsWatchPhase, SettingsAudioPaneNode, SettingsDaemonsPaneNode,
    SettingsNode, SettingsStoragePaneNode, StorageLocationKind, StorageLocationStatus,
};
use aethereal_bloomery_stage::StageHibernationPolicy;
use aethereal_bloomery_tree::git::GitOid;
use aethereal_bloomery_tree::{Commit, Tree};
use aethereal_daemons::{
    CodeStatus, DaemonEntry, DaemonEvent, DaemonState, Daemons, DependencyRestart, HolderSummary, ListDaemons,
    RestartPolicy,
};
use aethereal_data::FilePath;
use aethereal_data::Str;
use aethereal_data::{ActorId, ActorPath, Digest, KeyName, Kind, KindName};
use aethereal_files::{FileRead, FileWritten, Files, Mount, ReadFile, WriteFile, Writes};
use aethereal_math::Vec2;
use aethereal_substrate::harness::{Harness, Steps, Unheard};
use aethereal_ui::{ItemKey, PinName, Resize, SandboxAction, Segment, Viewport, assert_screen_clean};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, PoisonError};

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

    assert!(maybe_settings_of(&mut harness, desk)?.is_none(), "Settings child must not exist while closed");
    click_desk_node(&mut harness, desk, DeskNode::Titlebar(TitlebarNode::PrefsBtn))?;
    assert!(harness.state(desk)?.settings_modal_open());
    let settings = settings_of(&mut harness, desk)?;
    assert_eq!(harness.state(settings)?.settings_tab(), SettingsTab::Appearance);

    // Close button hit target stays >= 24x24px and modal child slot sits centered inside viewport.
    let slot_rect =
        harness.state(desk)?.ui.laid(&DeskNode::SettingsChildSlot.path()).expect("settings_child_slot laid out").rect;
    let card_rect = harness
        .state(settings)?
        .ui
        .laid(&SettingsNode::SettingsModalCard.path())
        .expect("settings_modal_card laid out")
        .rect;
    let close_rect = harness
        .state(settings)?
        .ui
        .laid(&SettingsNode::SettingsCloseBtn.path())
        .expect("settings_close_btn laid out")
        .rect;
    assert!(
        close_rect.width() >= 24.0 && close_rect.height() >= 24.0,
        "close button must be >= 24x24px: {close_rect:?}"
    );
    assert!(
        slot_rect.min.x > 0.0 && slot_rect.min.y > 0.0,
        "Settings modal slot must be centered with margins: {slot_rect:?}"
    );

    // Clicking empty surface inside the modal card must NOT dismiss it.
    let inside_header = Vec2::new(card_rect.min.x + 120.0, card_rect.min.y + 16.0);
    send_sandbox_settings(&mut harness, desk, SandboxAction::ClickAt { at: inside_header })?;
    assert!(harness.state(desk)?.settings_modal_open(), "clicking inside Settings card must keep modal open");

    // Switch Appearance -> Agents -> Git Remotes -> Agents cleanly.
    click_settings_node(&mut harness, desk, SettingsNode::SettingsTabAgentsBtn)?;
    assert_eq!(harness.state(settings)?.settings_tab(), SettingsTab::Agents);

    click_settings_node(&mut harness, desk, SettingsNode::Hibernate15mBtn)?;
    run(&mut harness, 2);
    assert_eq!(harness.state(desk)?.runtime_settings().idle_hibernation, StageHibernationPolicy::AfterSeconds(900));
    click_settings_node(&mut harness, desk, SettingsNode::Hibernate30mBtn)?;
    run(&mut harness, 2);
    assert_eq!(harness.state(desk)?.runtime_settings().idle_hibernation, StageHibernationPolicy::AfterSeconds(1800));
    click_settings_node(&mut harness, desk, SettingsNode::Hibernate1hBtn)?;
    run(&mut harness, 2);
    assert_eq!(harness.state(desk)?.runtime_settings().idle_hibernation, StageHibernationPolicy::AfterSeconds(3600));
    click_settings_node(&mut harness, desk, SettingsNode::HibernateOffBtn)?;
    run(&mut harness, 2);
    assert_eq!(harness.state(desk)?.runtime_settings().idle_hibernation, StageHibernationPolicy::Off);

    let before_compact = harness.state(desk)?.is_auto_compact_enabled();
    click_settings_node(&mut harness, desk, SettingsNode::AutoCompactBtn)?;
    run(&mut harness, 2);
    assert_ne!(harness.state(desk)?.is_auto_compact_enabled(), before_compact);

    click_settings_node(&mut harness, desk, SettingsNode::LruCap4Btn)?;
    run(&mut harness, 2);
    assert_eq!(harness.state(desk)?.runtime_settings().active_lru_cap, 4);
    click_settings_node(&mut harness, desk, SettingsNode::LruCap12Btn)?;
    run(&mut harness, 2);
    assert_eq!(harness.state(desk)?.runtime_settings().active_lru_cap, 12);

    click_settings_node(&mut harness, desk, SettingsNode::SettingsTabGitBtn)?;
    assert_eq!(harness.state(settings)?.settings_tab(), SettingsTab::GitRemotes);

    // Dismiss via Close button (terminates Settings child), reopen and dismiss via Escape, reopen and dismiss via scrim.
    close_settings(&mut harness, desk)?;
    assert!(!harness.state(desk)?.settings_modal_open());
    assert!(maybe_settings_of(&mut harness, desk)?.is_none(), "closing Settings must terminate child actor");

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
    let settings = settings_of(harness, desk)?;
    let options = harness.state(settings)?.settings_git_head_options();
    let opt = options
        .iter()
        .find(|item| item.label.as_str().contains(contains))
        .unwrap_or_else(|| panic!("expected target head pill containing `{contains}`"));
    let path = SettingsNode::SettingsGitHeadPicker.path().child(Segment::Item(ItemKey::new(opt.index)));
    click_settings_path(harness, desk, &path)
}

fn fill_and_save_git_remote(
    harness: &mut Harness<Bench>,
    desk: ActorRef<Desk>,
    url: &str,
    secret: Option<&str>,
    author: &str,
    email: &str,
) -> Result<(), Unheard> {
    type_into_settings_node(harness, desk, SettingsNode::SettingsGitUrlInput, url)?;
    if let Some(key_name) = secret {
        type_into_settings_node(harness, desk, SettingsNode::SettingsGitSecretInput, key_name)?;
    }
    type_into_settings_node(harness, desk, SettingsNode::SettingsGitAuthorNameInput, author)?;
    type_into_settings_node(harness, desk, SettingsNode::SettingsGitAuthorEmailInput, email)?;
    click_settings_node(harness, desk, SettingsNode::SettingsGitSaveBtn)?;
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
    let settings = settings_of(&mut harness, desk)?;
    assert_eq!(harness.state(settings)?.settings_tab(), SettingsTab::GitRemotes);
    assert!(harness.state(settings)?.settings_git_editor_is_adding());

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
    assert!(!harness.state(settings)?.settings_git_editor_open(), "saving valid remote returns to list");
    let remotes_after_first = harness.state(settings)?.settings_git_remote_items();
    assert_eq!(remotes_after_first.len(), 1);
    assert_eq!(remotes_after_first[0].head_badge.as_str(), "project/1");
    assert_eq!(remotes_after_first[0].title.as_str(), "Pong");

    // 2. Add a second remote for `Void (Studio) · engine/main` via `+ Add Remote`.
    click_settings_node(&mut harness, desk, SettingsNode::SettingsGitAddBtn)?;
    select_head_pill(&mut harness, desk, "engine/main")?;
    fill_and_save_git_remote(
        &mut harness,
        desk,
        "https://github.com/org/studio.git",
        None,
        "Grace Hopper",
        "grace@example.com",
    )?;

    let remotes = harness.state(settings)?.settings_git_remote_items();
    assert_eq!(remotes.len(), 2, "multi-remote manager must list remotes across multiple projects/heads");
    assert!(remotes.iter().any(|item| item.head_badge.as_str() == "project/1" && item.title.as_str() == "Pong"));
    assert!(
        remotes.iter().any(|item| item.head_badge.as_str() == "engine/main" && item.title.as_str() == "Void (Studio)")
    );

    let pong_idx = remotes.iter().find(|item| item.head_badge.as_str() == "project/1").expect("pong card").index;
    let studio_idx = remotes.iter().find(|item| item.head_badge.as_str() == "engine/main").expect("studio card").index;

    // 3. Edit the Pong remote (`project/1`) directly from its card (`Place(3)` = action row, `Place(2)` = Edit).
    let list_root = SettingsNode::SettingsGitRemoteList.path();
    let card_btn = |card: u64, action: u32| {
        list_root.child(Segment::Item(ItemKey::new(card))).child(Segment::Place(3)).child(Segment::Place(action))
    };
    click_settings_path(&mut harness, desk, &card_btn(pong_idx, 2))?;
    assert!(harness.state(settings)?.settings_git_editor_is_editing());
    assert!(harness.state(settings)?.settings_git_editing_target_label().as_str().contains("project/1"));
    assert_eq!(harness.state(settings)?.git_url_draft(), "https://github.com/org/pong.git");
    click_settings_node(&mut harness, desk, SettingsNode::SettingsGitCancelBtn)?;

    // 4. Trigger Pull, Push, and Remove on the Studio remote (`engine/main`) while leaving `project/1` intact.
    click_settings_path(&mut harness, desk, &card_btn(studio_idx, 0))?;
    click_settings_path(&mut harness, desk, &card_btn(studio_idx, 1))?;
    click_settings_path(&mut harness, desk, &card_btn(studio_idx, 3))?;
    run(&mut harness, 3);

    let remaining = harness.state(settings)?.settings_git_remote_items();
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
            let settings = settings_of(&mut harness, desk)?;
            click_settings_node(&mut harness, desk, SettingsNode::SettingsTabAppearanceBtn)?;
            pick_theme(&mut harness, desk, theme)?;
            assert_clean_audit(&inspect(&mut harness, desk)?, &format!("{viewport_label} {theme:?} Desk"));
            assert_clean_audit(
                &inspect_settings(&mut harness, desk)?,
                &format!("{viewport_label} {theme:?} Settings Appearance"),
            );

            click_settings_node(&mut harness, desk, SettingsNode::SettingsTabAgentsBtn)?;
            assert_clean_audit(
                &inspect_settings(&mut harness, desk)?,
                &format!("{viewport_label} {theme:?} Settings Agents"),
            );

            // Empty Git Remotes state (ensure both remotes are removed through `GitBridge` -> `GitView`).
            harness.tell(bridge, &GitAction::Remove { head: main_head })?;
            harness.tell(bridge, &GitAction::Remove { head: pong_head })?;
            run(&mut harness, 4);
            click_settings_node(&mut harness, desk, SettingsNode::SettingsTabGitBtn)?;
            assert_clean_audit(
                &inspect_settings(&mut harness, desk)?,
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
                &inspect_settings(&mut harness, desk)?,
                &format!("{viewport_label} {theme:?} Settings Git Remotes (multi-remote)"),
            );

            // Add Remote form with Custom head input + validation error.
            click_settings_node(&mut harness, desk, SettingsNode::SettingsGitAddBtn)?;
            assert_clean_audit(
                &inspect_settings(&mut harness, desk)?,
                &format!("{viewport_label} {theme:?} Settings Git Remotes (add form)"),
            );
            click_settings_node(&mut harness, desk, SettingsNode::SettingsGitCancelBtn)?;

            // Storage tab: direct live query with uncreated cache prefixes.
            click_settings_node(&mut harness, desk, SettingsNode::SettingsTabStorageBtn)?;
            assert_clean_audit(
                &inspect_settings(&mut harness, desk)?,
                &format!("{viewport_label} {theme:?} Settings Storage (empty caches)"),
            );

            // Daemons tab: live connected empty state via direct DaemonsQuery subscription.
            click_settings_node(&mut harness, desk, SettingsNode::SettingsTabDaemonsBtn)?;
            harness.tell(settings, &DaemonEvent::Snapshot { daemons: Vec::new() })?;
            run(&mut harness, 2);
            assert_clean_audit(
                &inspect_settings(&mut harness, desk)?,
                &format!("{viewport_label} {theme:?} Settings Daemons (empty)"),
            );

            // Daemons tab: populated multi-state list with stale code, holders, and long unbroken fault text.
            harness.tell(settings, &DaemonEvent::Snapshot { daemons: sample_daemon_entries() })?;
            run(&mut harness, 2);
            assert_clean_audit(
                &inspect_settings(&mut harness, desk)?,
                &format!("{viewport_label} {theme:?} Settings Daemons (populated)"),
            );

            // Audio tab: inactive (no hardware output device) state.
            click_settings_node(&mut harness, desk, SettingsNode::SettingsTabAudioBtn)?;
            harness.tell(
                settings,
                &AudioSettingsSnapshot {
                    revision: 1,
                    status: AudioOutputStatus::Inactive { reason: AudioInactiveReason::NoOutputDevice },
                    selection: AudioDeviceSelection::SystemDefault,
                    devices: Vec::new(),
                    master_gain: 1.0,
                    muted: false,
                    notice: AudioOutputNotice::None,
                },
            )?;
            run(&mut harness, 2);
            assert_clean_audit(
                &inspect_settings(&mut harness, desk)?,
                &format!("{viewport_label} {theme:?} Settings Audio (inactive)"),
            );

            // Audio tab: active stream with multiple devices, fallback notice, and partial master gain.
            harness.tell(settings, &sample_audio_snapshot(2))?;
            run(&mut harness, 2);
            assert_clean_audit(
                &inspect_settings(&mut harness, desk)?,
                &format!("{viewport_label} {theme:?} Settings Audio (active)"),
            );

            // Storage tab: populated live Files::StatUsage + Journal::ReadStats across all locations.
            write_bench_file(&mut harness, Mount::save(), "journal/journal.sqlite", &vec![1_u8; 4_096])?;
            write_bench_file(&mut harness, Mount::cache(), "wasi/compiler.cwasm", &vec![2_u8; 12_288])?;
            write_bench_file(&mut harness, Mount::cache(), "reactors/views.cwasm", &vec![3_u8; 6_144])?;
            write_bench_file(&mut harness, Mount::cache(), "sabi/sysroot.bundle.gz", &vec![4_u8; 8_192])?;
            click_settings_node(&mut harness, desk, SettingsNode::SettingsTabStorageBtn)?;
            assert_clean_audit(
                &inspect_settings(&mut harness, desk)?,
                &format!("{viewport_label} {theme:?} Settings Storage (populated)"),
            );
        }
    }

    Ok(())
}

fn write_bench_file(
    harness: &mut Harness<Bench>,
    mount: Mount,
    path: &'static str,
    bytes: &[u8],
) -> Result<(), Unheard> {
    let files = harness.root::<Files>();
    let blob = harness.put(bytes.to_vec())?;
    let asked = harness.ask(files, &WriteFile { mount, path: FilePath::new(path), bytes: blob, how: Writes::Whole })?;
    harness.settle();
    assert_eq!(harness.answer(asked)?, Answered::Yes(FileWritten::Written));
    Ok(())
}

#[test]
fn settings_storage_tab_queries_files_and_journal_directly() -> Result<(), Unheard> {
    // Catches Desk failing to query Files::StatUsage and Journal::ReadStats directly on Settings -> Storage open or
    // Refresh, doing storage work while closed, mishandling missing vs populated prefixes, or failing to render clean
    // storage cards across revisions.
    let mut harness = program()?;
    report_demo_stages(&mut harness)?;
    let desk = desk_of(&mut harness)?;

    // Zero Settings child or storage work exists while Settings is closed.
    assert!(maybe_settings_of(&mut harness, desk)?.is_none());

    // Populate WASI cache + Journal save prefix + real Journal tree/commit blobs; leave Reactors and Sabi missing.
    write_bench_file(&mut harness, Mount::save(), "journal/journal.sqlite", &vec![1_u8; 4_096])?;
    write_bench_file(&mut harness, Mount::cache(), "wasi/analyse.cwasm", &vec![2_u8; 8_192])?;
    write_bench_file(&mut harness, Mount::cache(), "wasi/emit.cwasm", &vec![3_u8; 2_048])?;

    let mut batch = Batch::new();
    let tree = batch.stage(&Tree::new(BTreeMap::new())).expect("stage tree");
    let commit = batch
        .stage(&Commit { tree, parents: Vec::new(), message: Str::from_static("storage test\n"), author: None })
        .expect("stage commit");
    batch
        .event(
            &aethereal_bloomery_journal::HeadMoved { symbol: Symbol::new("source/main"), to: commit.erase() },
            Cause::Seed,
        )
        .expect("stage head move");
    commit_bench_batch(&mut harness, &batch)?;

    // Open Settings -> Storage: Settings child directly asks Journal::ReadStats + Files::StatUsage and settles.
    click_desk_node(&mut harness, desk, DeskNode::Titlebar(TitlebarNode::PrefsBtn))?;
    let settings = settings_of(&mut harness, desk)?;
    click_settings_node(&mut harness, desk, SettingsNode::SettingsTabStorageBtn)?;
    {
        let state = harness.state(settings)?;
        assert_eq!(state.settings_tab(), SettingsTab::Storage);
        assert!(state.has_storage_stats());
        assert!(!state.is_storage_refreshing());
        assert_eq!(state.storage_refresh_button_label(), "Refresh");

        let snap = state.storage_snapshot().expect("loaded storage snapshot");
        assert_eq!(snap.revision, 1);
        assert_eq!(snap.total_bytes, 4_096 + 8_192 + 2_048);
        assert!(snap.journal.entry_count >= 1);
        assert!(snap.journal.blob_count >= 2);
        assert!(!snap.journal.blob_categories.is_empty());

        assert_eq!(snap.locations.len(), 4);
        assert_eq!(snap.locations[0].kind, StorageLocationKind::JournalRoot);
        assert_eq!(snap.locations[0].status, StorageLocationStatus::Present);
        assert_eq!(snap.locations[0].path.as_str(), "save/journal");
        assert_eq!(snap.locations[0].bytes, 4_096);

        assert_eq!(snap.locations[1].kind, StorageLocationKind::WasiCache);
        assert_eq!(snap.locations[1].status, StorageLocationStatus::Present);
        assert_eq!(snap.locations[1].path.as_str(), "cache/wasi");
        assert_eq!(snap.locations[1].file_count, 2);
        assert_eq!(snap.locations[1].bytes, 10_240);

        assert_eq!(snap.locations[2].kind, StorageLocationKind::ReactorsCache);
        assert_eq!(snap.locations[2].status, StorageLocationStatus::NotYetCreated);
        assert_eq!(snap.locations[2].path.as_str(), "cache/reactors");

        assert_eq!(snap.locations[3].kind, StorageLocationKind::SabiAssets);
        assert_eq!(snap.locations[3].status, StorageLocationStatus::NotYetCreated);
        assert_eq!(snap.locations[3].path.as_str(), "cache/sabi");

        let folders = state.storage_folder_items();
        assert_eq!(folders[2].stats_line.as_str(), "0 files · 0 B (not yet created)");
        assert_eq!(state.storage_bar_segments().len(), 2);
    }
    let _ = assert_screen_clean(&harness.state(settings)?.ui);

    // Populate Reactors and Sabi cache prefixes and click Refresh -> revision increments and new totals land.
    write_bench_file(&mut harness, Mount::cache(), "reactors/views.cwasm", &vec![4_u8; 6_144])?;
    write_bench_file(&mut harness, Mount::cache(), "sabi/sysroot.bundle.gz", &vec![5_u8; 16_384])?;
    click_settings_node(
        &mut harness,
        desk,
        SettingsNode::SettingsStoragePane(SettingsStoragePaneNode::SettingsStorageRefreshBtn),
    )?;
    {
        let state = harness.state(settings)?;
        assert!(!state.is_storage_refreshing());
        let snap = state.storage_snapshot().expect("refreshed storage snapshot");
        assert_eq!(snap.revision, 2);
        assert_eq!(snap.total_bytes, 4_096 + 10_240 + 6_144 + 16_384);
        assert_eq!(snap.locations[2].status, StorageLocationStatus::Present);
        assert_eq!(snap.locations[2].bytes, 6_144);
        assert_eq!(snap.locations[3].status, StorageLocationStatus::Present);
        assert_eq!(snap.locations[3].bytes, 16_384);
        assert_eq!(state.storage_bar_segments().len(), 4);
    }
    let _ = assert_screen_clean(&harness.state(settings)?.ui);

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

    // While Settings is closed: zero child actor, zero subscription, zero ListDaemons traffic.
    assert_eq!(harness.state(daemons)?.subscriber_count(), 0, "Desk must not subscribe to Daemons while closed");
    assert!(maybe_settings_of(&mut harness, desk)?.is_none());
    assert!(
        matches!(harness.state(desk)?.daemons_control_binding(), DaemonsControlBinding::Control(_)),
        "TestHost grants ProtocolRef<DaemonsControl>"
    );

    // Opening Settings spawns Settings child which subscribes directly to Daemons and resolves the empty snapshot.
    click_desk_node(&mut harness, desk, DeskNode::Titlebar(TitlebarNode::PrefsBtn))?;
    let settings = settings_of(&mut harness, desk)?;
    assert_eq!(harness.state(daemons)?.subscriber_count(), 1, "opening Settings subscribes directly to Daemons");
    assert_eq!(harness.state(settings)?.daemons_watch_phase(), DaemonsWatchPhase::Subscribed);
    assert_eq!(harness.state(settings)?.daemons_availability(), DaemonsAvailability::Connected);

    click_settings_node(&mut harness, desk, SettingsNode::SettingsTabDaemonsBtn)?;
    assert_eq!(harness.state(settings)?.settings_tab(), SettingsTab::Daemons);
    assert!(!harness.state(settings)?.has_any_daemons());
    let empty_report = assert_screen_clean(&harness.state(settings)?.ui);
    assert_clean_audit(&empty_report, "Settings -> Daemons (connected empty)");

    // Feed a multi-state DaemonEvent::Snapshot directly into Settings to audit all 5 lifecycle badges & long error wrap.
    harness.tell(settings, &DaemonEvent::Snapshot { daemons: sample_daemon_entries() })?;
    run(&mut harness, 3);
    assert!(harness.state(settings)?.has_any_daemons());
    assert_eq!(harness.state(settings)?.settings_daemon_count_label().as_str(), "1/5");

    let rows = harness.state(settings)?.daemon_rows();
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

    let report = assert_screen_clean(&harness.state(settings)?.ui);
    assert_clean_audit(&report, "Settings -> Daemons (multi-state + long errors)");

    let modal_path = SettingsNode::SettingsModalCard.path().format_str();
    let modal_rect = report
        .nodes
        .iter()
        .find(|node| node.path.as_str() == modal_path.as_str())
        .expect("settings modal node in inspected screen")
        .rect;
    let list_prefix =
        SettingsNode::SettingsDaemonsPane(SettingsDaemonsPaneNode::SettingsDaemonsList).path().format_str();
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
    let clicked = send_sandbox_settings(&mut harness, desk, SandboxAction::ClickPath { path: solver_restart_path })?;
    assert!(clicked.applied);
    run(&mut harness, 3);
    assert!(
        harness.state(settings)?.settings_daemons_has_global_notice(),
        "NotRunning refusal from live Daemons must surface on global_notice"
    );
    assert!(
        harness.state(settings)?.settings_daemons_global_notice().as_str().contains("bloomery.physics.solver"),
        "refusal notice must name the missing daemon: {}",
        harness.state(settings)?.settings_daemons_global_notice()
    );

    // Dismissing the global refusal alert clears it locally immediately and stays layout-clean.
    let alert_report = assert_screen_clean(&harness.state(settings)?.ui);
    let alert_prefix =
        SettingsNode::SettingsDaemonsPane(SettingsDaemonsPaneNode::SettingsDaemonsGlobalAlert).path().format_str();
    let dismiss_path = alert_report
        .nodes
        .iter()
        .find(|node| node.path.as_str().starts_with(alert_prefix.as_str()) && node.text.as_str() == "Dismiss")
        .map(|node| node.path.clone())
        .expect("Dismiss button on global daemon alert");
    let dismissed = send_sandbox_settings(&mut harness, desk, SandboxAction::ClickPath { path: dismiss_path })?;
    assert!(dismissed.applied);
    assert!(!harness.state(settings)?.settings_daemons_has_global_notice());

    // Refresh button triggers direct ListDaemons cleanly.
    click_settings_node(
        &mut harness,
        desk,
        SettingsNode::SettingsDaemonsPane(SettingsDaemonsPaneNode::SettingsDaemonsRefreshBtn),
    )?;
    let _ = assert_screen_clean(&harness.state(settings)?.ui);

    // Closing Settings terminates the Settings child and drops Daemons subscriber_count back to zero.
    close_settings(&mut harness, desk)?;
    assert!(!harness.state(desk)?.settings_modal_open());
    assert!(maybe_settings_of(&mut harness, desk)?.is_none());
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

    // Even after BakerDaemon auto-starts, Desk has zero subscription and zero Settings child while closed.
    assert_eq!(harness.state(daemons)?.subscriber_count(), 0);
    assert!(maybe_settings_of(&mut harness, desk)?.is_none());

    // Open Settings -> Settings child subscribes immediately and populates the left-rail Daemons count badge ("1").
    click_desk_node(&mut harness, desk, DeskNode::Titlebar(TitlebarNode::PrefsBtn))?;
    let settings = settings_of(&mut harness, desk)?;
    assert_eq!(harness.state(daemons)?.subscriber_count(), 1);
    assert_eq!(harness.state(settings)?.settings_daemon_count_label().as_str(), "1");

    click_settings_node(&mut harness, desk, SettingsNode::SettingsTabDaemonsBtn)?;
    let initial_rows = harness.state(settings)?.daemon_rows();
    assert_eq!(initial_rows.len(), 1);
    assert_eq!(initial_rows[0].kind_label.as_str(), BakerDaemon::NAME.as_str());
    assert_eq!(initial_rows[0].state_label.as_str(), "Running");
    assert!(initial_rows[0].meta_line.as_str().contains("Gen 0"), "meta={}", initial_rows[0].meta_line);
    assert!(initial_rows[0].restart_enabled);
    assert!(initial_rows[0].stop_enabled);

    // Click Restart directly in Settings -> Daemons: BakerDaemon restarts live from Gen 0 to Gen 1.
    let report = assert_screen_clean(&harness.state(settings)?.ui);
    let list_prefix =
        SettingsNode::SettingsDaemonsPane(SettingsDaemonsPaneNode::SettingsDaemonsList).path().format_str();
    let restart_path = report
        .nodes
        .iter()
        .find(|node| node.path.as_str().starts_with(&format!("{list_prefix}/#0/")) && node.text.as_str() == "Restart")
        .map(|node| node.path.clone())
        .expect("Restart button on live BakerDaemon row");
    assert!(send_sandbox_settings(&mut harness, desk, SandboxAction::ClickPath { path: restart_path })?.applied);
    run(&mut harness, 6);

    let after_restart = harness.state(settings)?.daemon_rows();
    assert_eq!(after_restart.len(), 1);
    assert_eq!(after_restart[0].state_label.as_str(), "Running");
    assert!(
        after_restart[0].meta_line.as_str().contains("Gen 1"),
        "live RestartDaemon via ProtocolRef<DaemonsControl> must advance generation: {}",
        after_restart[0].meta_line
    );

    // Click Stop directly in Settings -> Daemons: BakerDaemon stops live and disappears from the list.
    let report = assert_screen_clean(&harness.state(settings)?.ui);
    let stop_path = report
        .nodes
        .iter()
        .find(|node| node.path.as_str().starts_with(&format!("{list_prefix}/#0/")) && node.text.as_str() == "Stop")
        .map(|node| node.path.clone())
        .expect("Stop button on live BakerDaemon row");
    assert!(send_sandbox_settings(&mut harness, desk, SandboxAction::ClickPath { path: stop_path })?.applied);
    run(&mut harness, 6);
    assert!(!harness.state(settings)?.has_any_daemons(), "live StopDaemon must remove BakerDaemon");

    let list_ask = harness.ask(daemons, &ListDaemons)?;
    let Answered::Yes(live_list) = harness.answer(list_ask)? else {
        panic!("ListDaemons must answer");
    };
    assert!(live_list.daemons.is_empty(), "live Daemons must have zero daemons after Stop");

    // Closing Settings via Escape terminates the child and drops subscriber_count to 0.
    press_escape(&mut harness)?;
    assert!(!harness.state(desk)?.settings_modal_open());
    assert!(maybe_settings_of(&mut harness, desk)?.is_none());
    assert_eq!(harness.state(daemons)?.subscriber_count(), 0);

    // Part B: Graceful ReadOnly mode when GrantDaemonsControl is NOT granted.
    let mut ro_harness = program_with_guests_read_only_daemons()?;
    let ro_desk = desk_of(&mut ro_harness)?;
    let ro_daemons = ro_harness.root::<Daemons>();
    let ro_library = ro_harness.root::<Library>();
    assert_eq!(ro_harness.state(ro_desk)?.daemons_control_binding(), DaemonsControlBinding::ReadOnly);

    let ichor_blob = ro_harness.put(aethereal_bloomery_ichor::wasm().to_vec())?;
    let publish_ask = ro_harness.ask(ro_library, &PublishBytes { modules: vec![ichor_blob] })?;
    assert!(matches!(ro_harness.answer(publish_ask)?, Answered::Yes(BytesPublished::Published { .. })));
    run(&mut ro_harness, 3);

    click_desk_node(&mut ro_harness, ro_desk, DeskNode::Titlebar(TitlebarNode::PrefsBtn))?;
    let ro_settings = settings_of(&mut ro_harness, ro_desk)?;
    assert!(!ro_harness.state(ro_settings)?.can_control_daemons());
    click_settings_node(&mut ro_harness, ro_desk, SettingsNode::SettingsTabDaemonsBtn)?;
    assert_eq!(ro_harness.state(ro_daemons)?.subscriber_count(), 1, "ReadOnly Settings still reads live DaemonsQuery");
    assert!(ro_harness.state(ro_settings)?.settings_daemons_helper_copy().contains("read-only"));

    let ro_rows = ro_harness.state(ro_settings)?.daemon_rows();
    assert_eq!(ro_rows.len(), 1);
    assert_eq!(ro_rows[0].kind_label.as_str(), BakerDaemon::NAME.as_str());
    assert!(!ro_rows[0].restart_enabled, "ReadOnly mode must disable Restart");
    assert!(!ro_rows[0].stop_enabled, "ReadOnly mode must disable Stop");

    // Clicking disabled Stop button in ReadOnly mode leaves BakerDaemon running and layout clean.
    let ro_report = assert_screen_clean(&ro_harness.state(ro_settings)?.ui);
    assert_clean_audit(&ro_report, "Settings -> Daemons (ReadOnly populated)");
    let ro_stop_path = ro_report
        .nodes
        .iter()
        .find(|node| node.path.as_str().starts_with(&format!("{list_prefix}/#0/")) && node.text.as_str() == "Stop")
        .map(|node| node.path.clone())
        .expect("disabled Stop button in ReadOnly mode");
    let _ = send_sandbox_settings(&mut ro_harness, ro_desk, SandboxAction::ClickPath { path: ro_stop_path })?;
    run(&mut ro_harness, 4);
    assert_eq!(ro_harness.state(ro_settings)?.daemon_rows().len(), 1, "ReadOnly click must not stop live daemon");

    close_settings(&mut ro_harness, ro_desk)?;
    assert!(maybe_settings_of(&mut ro_harness, ro_desk)?.is_none());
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

struct FakeBenchAudioHost {
    state: Mutex<FakeBenchAudioState>,
}

struct FakeBenchAudioState {
    snapshot: AudioSettingsSnapshot,
    listener: Option<Arc<dyn Fn(AudioSettingsSnapshot) + Send + Sync>>,
    applied: Vec<AudioOutputCommand>,
}

impl FakeBenchAudioHost {
    fn new() -> Self {
        Self {
            state: Mutex::new(FakeBenchAudioState {
                snapshot: sample_audio_snapshot(1),
                listener: None,
                applied: Vec::new(),
            }),
        }
    }

    fn simulate_os_device_switch(&self, device_name: &str, sample_rate_hertz: u32) {
        let (listener, snap) = {
            let mut guard = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            guard.snapshot.revision += 1;
            guard.snapshot.status = AudioOutputStatus::Active {
                device_name: Str::copy_str(device_name),
                sample_rate_hertz,
                channel_count: 2,
            };
            (guard.listener.clone(), guard.snapshot.clone())
        };
        if let Some(cb) = listener {
            cb(snap);
        }
    }

    fn reset_to_defaults_for_relaunch(&self) {
        let mut guard = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        guard.applied.clear();
        guard.snapshot.revision += 1;
        guard.snapshot.selection = AudioDeviceSelection::SystemDefault;
        guard.snapshot.master_gain = 1.0;
        guard.snapshot.muted = false;
        guard.snapshot.status = AudioOutputStatus::Active {
            device_name: Str::from_static("MacBook Pro Speakers"),
            sample_rate_hertz: 48_000,
            channel_count: 2,
        };
    }

    fn applied_commands(&self) -> Vec<AudioOutputCommand> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner).applied.clone()
    }
}

impl AudioOutputHost for FakeBenchAudioHost {
    fn snapshot(&self) -> AudioSettingsSnapshot {
        self.state.lock().unwrap_or_else(PoisonError::into_inner).snapshot.clone()
    }

    fn apply(&self, command: AudioOutputCommand) -> AudioSettingsSnapshot {
        let (listener, snap) = {
            let mut guard = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            guard.applied.push(command.clone());
            guard.snapshot.revision += 1;
            match command {
                AudioOutputCommand::RefreshDevices | AudioOutputCommand::Reconnect => {}
                AudioOutputCommand::SelectDevice(selection) => {
                    guard.snapshot.selection = selection.clone();
                    let active_name = match selection {
                        AudioDeviceSelection::SystemDefault => Str::from_static("MacBook Pro Speakers"),
                        AudioDeviceSelection::Named(name) => name,
                    };
                    guard.snapshot.status = AudioOutputStatus::Active {
                        device_name: active_name,
                        sample_rate_hertz: 48_000,
                        channel_count: 2,
                    };
                }
                AudioOutputCommand::SetMasterGain(gain) => {
                    guard.snapshot.master_gain = sanitize_master_gain(gain);
                }
                AudioOutputCommand::SetMuted(muted) => {
                    guard.snapshot.muted = muted;
                }
                AudioOutputCommand::DismissNotice => {
                    guard.snapshot.notice = AudioOutputNotice::None;
                }
            }
            (guard.listener.clone(), guard.snapshot.clone())
        };
        if let Some(cb) = listener {
            cb(snap.clone());
        }

        snap
    }

    fn set_change_listener(&self, listener: Arc<dyn Fn(AudioSettingsSnapshot) + Send + Sync>) {
        self.state.lock().unwrap_or_else(PoisonError::into_inner).listener = Some(listener);
    }
}

fn read_bench_audio_prefs(harness: &mut Harness<Bench>) -> Result<Option<AudioPrefsDocument>, Unheard> {
    let files = harness.root::<Files>();
    let asked = harness.ask(files, &ReadFile { mount: Mount::save(), path: FilePath::new(AUDIO_PREFS_PATH) })?;
    harness.settle();
    match harness.answer(asked)? {
        Answered::Yes(FileRead::Read { bytes }) => {
            let raw = harness.read(&bytes).expect("audio-prefs.json blob readable");
            Ok(decode_audio_prefs(raw))
        }
        Answered::Yes(FileRead::Missing) => Ok(None),
        _ => panic!("unexpected ReadFile answer for audio-prefs.json"),
    }
}

#[test]
fn settings_audio_tab_controls_audio_directly_and_persists_prefs_via_files() -> Result<(), Unheard> {
    // Catches broken direct Desk <-> Audio subscription/control wiring, idle push traffic while Settings is closed,
    // broken Files (Mount::save()) audio-prefs.json persistence or startup restore, missing reactive OS route-change
    // pushes, or broken inactive fallback when Service<dyn AudioOutputHost> is absent.

    // 1. Graceful inactive fallback when no Service<dyn AudioOutputHost> is installed (headless/browser hosts).
    {
        let mut no_host = program()?;
        report_demo_stages(&mut no_host)?;
        let desk = desk_of(&mut no_host)?;
        let audio = no_host.root::<Audio>();
        resize_window(&mut no_host, desk, 1280, 820)?;

        assert_eq!(no_host.state(audio)?.output_subscriber_count(), 0, "zero audio subscription while Settings closed");
        click_desk_node(&mut no_host, desk, DeskNode::Titlebar(TitlebarNode::PrefsBtn))?;
        let no_host_settings = settings_of(&mut no_host, desk)?;
        click_settings_node(&mut no_host, desk, SettingsNode::SettingsTabAudioBtn)?;
        Steps::engine(no_host.host()).bring();
        run(&mut no_host, 2);

        assert_eq!(no_host.state(audio)?.output_subscriber_count(), 1);
        assert_eq!(no_host.state(no_host_settings)?.settings_tab(), SettingsTab::Audio);
        assert!(!no_host.state(no_host_settings)?.audio_can_control(), "unconfigured audio disables controls cleanly");
        assert_eq!(no_host.state(no_host_settings)?.audio_status_badge_label(), "Inactive");
        let _ = assert_screen_clean(&no_host.state(no_host_settings)?.ui);

        close_settings(&mut no_host, desk)?;
        run(&mut no_host, 2);
        assert!(maybe_settings_of(&mut no_host, desk)?.is_none());
        assert_eq!(no_host.state(audio)?.output_subscriber_count(), 0, "closing Settings unsubscribes from Audio");
    }

    // 2. End-to-end live Settings <-> Audio <-> Service<dyn AudioOutputHost> + Files (Mount::save()) prefs persistence.
    let fake_host = Arc::new(FakeBenchAudioHost::new());
    let mut harness = program_with_audio_host(Arc::clone(&fake_host) as Arc<dyn AudioOutputHost>)?;
    report_demo_stages(&mut harness)?;
    let desk = desk_of(&mut harness)?;
    let audio = harness.root::<Audio>();
    resize_window(&mut harness, desk, 1280, 820)?;

    // Zero audio output subscription and zero Settings child while Settings is closed.
    assert_eq!(harness.state(audio)?.output_subscriber_count(), 0);
    assert!(maybe_settings_of(&mut harness, desk)?.is_none());

    // Opening Settings -> Audio subscribes directly to Audio and populates active snapshot.
    click_desk_node(&mut harness, desk, DeskNode::Titlebar(TitlebarNode::PrefsBtn))?;
    let settings = settings_of(&mut harness, desk)?;
    assert_eq!(harness.state(audio)?.output_subscriber_count(), 0, "Appearance tab does not subscribe to Audio");
    click_settings_node(&mut harness, desk, SettingsNode::SettingsTabAudioBtn)?;
    Steps::engine(harness.host()).bring();
    run(&mut harness, 3);

    assert_eq!(harness.state(audio)?.output_subscriber_count(), 1);
    assert_eq!(harness.state(settings)?.audio.watch, AudioWatchPhase::Subscribed);
    assert!(harness.state(settings)?.audio_can_control());
    assert_eq!(harness.state(settings)?.audio_status_badge_label(), "Active");
    assert_eq!(harness.state(settings)?.audio_status_device_label().as_str(), "MacBook Pro Speakers");
    assert_eq!(harness.state(settings)?.audio_status_meta_label().as_str(), "48 kHz · 2 ch");
    assert_eq!(harness.state(settings)?.audio_master_volume_label().as_str(), "75%");
    assert!(harness.state(settings)?.audio_is_system_default_selected());
    assert_eq!(harness.state(settings)?.audio_device_rows().len(), 3);
    assert!(harness.state(settings)?.audio_has_notice());

    let report = assert_screen_clean(&harness.state(settings)?.ui);
    assert_clean_audit(&report, "Settings -> Audio (direct live active populated)");

    // Dismissing the fallback notice clears it cleanly via AudioOutputCommand::DismissNotice.
    let alert_prefix =
        SettingsNode::SettingsAudioPane(SettingsAudioPaneNode::SettingsAudioNoticeAlert).path().format_str();
    let dismiss_path = report
        .nodes
        .iter()
        .find(|node| node.path.as_str().starts_with(alert_prefix.as_str()) && node.text.as_str() == "Dismiss")
        .map(|node| node.path.clone())
        .expect("dismiss button on audio notice alert");
    let dismissed = send_sandbox_settings(&mut harness, desk, SandboxAction::ClickPath { path: dismiss_path })?;
    assert!(dismissed.applied);
    Steps::engine(harness.host()).bring();
    run(&mut harness, 2);
    assert!(!harness.state(settings)?.audio_has_notice());

    // Selecting the second enumerated device routes directly to Audio and persists audio-prefs.json to Files.
    let list_prefix =
        SettingsNode::SettingsAudioPane(SettingsAudioPaneNode::SettingsAudioDeviceList).path().format_str();
    let device_row_path = Str::copy_str(&format!("{list_prefix}/#1"));
    let selected_row = send_sandbox_settings(&mut harness, desk, SandboxAction::ClickPath { path: device_row_path })?;
    assert!(selected_row.applied);
    Steps::engine(harness.host()).bring();
    run(&mut harness, 2);
    assert!(!harness.state(settings)?.audio_is_system_default_selected());
    assert!(harness.state(settings)?.audio_device_rows()[1].selected);
    assert_eq!(harness.state(settings)?.audio_status_device_label().as_str(), "Studio Headphones (USB-C DAC)");

    // Clicking Mute toggles muted state and persists it.
    assert_eq!(harness.state(settings)?.audio_mute_button_label(), "Mute");
    click_settings_node(
        &mut harness,
        desk,
        SettingsNode::SettingsAudioPane(SettingsAudioPaneNode::SettingsAudioMuteBtn),
    )?;
    Steps::engine(harness.host()).bring();
    run(&mut harness, 2);
    assert!(harness.state(settings)?.audio_is_muted());
    assert_eq!(harness.state(settings)?.audio_mute_button_label(), "Unmute");

    // Clicking the center of the master volume slider sets master volume to 50% and persists it.
    click_settings_node(
        &mut harness,
        desk,
        SettingsNode::SettingsAudioPane(SettingsAudioPaneNode::SettingsAudioVolumeSlider),
    )?;
    Steps::engine(harness.host()).bring();
    run(&mut harness, 2);
    assert_eq!(harness.state(settings)?.audio_master_volume_label().as_str(), "50%");

    // Verify audio-prefs.json landed in Files (Mount::save()) with exact persisted preferences.
    let persisted = read_bench_audio_prefs(&mut harness)?.expect("audio-prefs.json persisted on Mount::save()");
    assert_eq!(persisted.format_version, AUDIO_PREFS_FORMAT_VERSION);
    assert_eq!(persisted.selection, AudioDeviceSelection::Named(Str::from_static("Studio Headphones (USB-C DAC)")));
    assert!((persisted.master_gain - 0.5).abs() <= 1e-2);
    assert!(persisted.muted);

    // Refresh and Reconnect buttons dispatch directly and keep layout clean.
    click_settings_node(
        &mut harness,
        desk,
        SettingsNode::SettingsAudioPane(SettingsAudioPaneNode::SettingsAudioRefreshBtn),
    )?;
    click_settings_node(
        &mut harness,
        desk,
        SettingsNode::SettingsAudioPane(SettingsAudioPaneNode::SettingsAudioReconnectBtn),
    )?;
    Steps::engine(harness.host()).bring();
    run(&mut harness, 2);
    let _ = assert_screen_clean(&harness.state(settings)?.ui);

    // Reactive OS device-switch event pushes from AudioOutputHost -> Feed -> Audio -> Settings with zero polling.
    fake_host.simulate_os_device_switch("External USB DAC", 44_100);
    Steps::engine(harness.host()).bring();
    run(&mut harness, 2);
    assert_eq!(harness.state(settings)?.audio_status_device_label().as_str(), "External USB DAC");
    assert_eq!(harness.state(settings)?.audio_status_meta_label().as_str(), "44.1 kHz · 2 ch");

    // Closing Settings terminates the child so subsequent OS route changes send zero push mail.
    close_settings(&mut harness, desk)?;
    run(&mut harness, 2);
    assert_eq!(harness.state(audio)?.output_subscriber_count(), 0);
    assert!(maybe_settings_of(&mut harness, desk)?.is_none(), "closing Settings terminates child actor");

    fake_host.simulate_os_device_switch("Quiet HDMI Output", 96_000);
    Steps::engine(harness.host()).bring();
    run(&mut harness, 2);
    assert_eq!(harness.state(audio)?.output_subscriber_count(), 0);

    // 3. Startup prefs restore: reset AudioOutputHost to defaults and launch a fresh Desk; Desk::begin reads
    //    audio-prefs.json from Files (Mount::save()) and sends SetMasterGain, SetMuted, and SelectDevice directly
    //    to Audio before Settings is ever opened.
    fake_host.reset_to_defaults_for_relaunch();
    let _relaunched_desk = pin_desk(&mut harness, PinName::new("relaunch"))?;
    Steps::engine(harness.host()).bring();
    run(&mut harness, 4);

    let restored = fake_host.snapshot();
    assert_eq!(restored.selection, AudioDeviceSelection::Named(Str::from_static("Studio Headphones (USB-C DAC)")));
    assert!((restored.master_gain - 0.5).abs() <= 1e-2);
    assert!(restored.muted);
    let applied = fake_host.applied_commands();
    assert!(applied.iter().any(|cmd| matches!(cmd, AudioOutputCommand::SetMasterGain(_))));
    assert!(applied.contains(&AudioOutputCommand::SetMuted(true)));
    assert!(applied.contains(&AudioOutputCommand::SelectDevice(AudioDeviceSelection::Named(Str::from_static(
        "Studio Headphones (USB-C DAC)"
    ),))));

    Ok(())
}
