//! Offscreen `Environments` and `Screen::inspect` invariant tests for Desk's compact 1-line Git sync strip and header
//! `Git` trigger button inside `FilesPane` across all 4 `WorkbenchTheme` palettes (`Sumi`, `Obsidian`, `Kuro`,
//! `Washi`), driven end-to-end through `Journal` -> `GitView` (`Watched<GitView>`) and direct `GitBridge` activity.

use super::driving::{
    THEMES, assert_clean_audit, click_desk_node, click_settings_node, close_settings, inspect, press_escape,
    type_into_node, type_into_settings_node, wear,
};
use super::{program, report_demo_stages, run};
use crate::Desk;
use crate::runtime::release::bundled_views_wasm;
use crate::runtime::{ACTIVE_REACTORS, GitBridge};
use crate::tests::{Bench, desk_of, settings_of};
use aethereal_actor::{ActorRef, Answered};
use aethereal_bloomery_desk::{DeskNode, FilesPaneNode, RightPanelNode, SettingsTab};
use aethereal_bloomery_git::{
    GitAction, GitLinkPolicy, GitQuery, GitRemoteConfig, GitRemoteConfigured, GitSyncDirection, GitSynced, SyncedNames,
};
use aethereal_bloomery_journal::{Append, Appended, Batch, Blob, Cause, GetHead, HeadIs, Journal, Symbol};
use aethereal_bloomery_reactor::{QueryView, ReactorSet, Reactors, View as _, ViewQueried, ViewRef, to_bare};
use aethereal_bloomery_settings::SettingsNode;
use aethereal_bloomery_tree::git::GitOid;
use aethereal_bloomery_tree::{Commit, Tree};
use aethereal_bloomery_views::GitView;
use aethereal_data::{Str, to_bytes};
use aethereal_substrate::harness::{Harness, Unheard};
use std::collections::BTreeMap;

/// Commits an atomic `Batch` onto `Bench`'s live `Journal` and settles one cycle.
pub fn commit_bench_batch(harness: &mut Harness<Bench>, batch: &Batch) -> Result<(), Unheard> {
    let journal = harness.root::<Journal>();
    let head_ask = harness.ask(journal, &GetHead)?;
    let Answered::Yes(HeadIs { head }) = harness.answer(head_ask)? else {
        return Err(Unheard::Program(String::from("journal GetHead unanswered")));
    };
    let encoded = harness.put(to_bytes(batch).expect("encode batch"))?;
    let append_ask = harness.ask(journal, &Append { expect_head: head, batch: encoded })?;
    let answer = harness.answer(append_ask)?;
    assert!(matches!(answer, Answered::Yes(Appended::Committed { .. })), "expected Committed, got {answer:?}");
    Ok(())
}

/// Deploys the bundled `GitView` WASM view into `ACTIVE_REACTORS` and waits until `GitView` serves `GitQuery::All`
/// and `Desk`'s `Watched<GitView>` has subscribed.
pub fn deploy_git_view(harness: &mut Harness<Bench>) -> Result<(), Unheard> {
    let reactors_actor = harness.root::<Reactors>();
    let views_bytes = bundled_views_wasm().expect("bundled genesis views wasm");

    let mut setup_batch = Batch::new();
    let bundle = setup_batch.stage(&Blob(views_bytes.to_vec())).expect("stage views wasm blob");
    let mut reactors = ReactorSet::default();
    reactors.views.insert(GitView::NAME, ViewRef { bundle, name: GitView::NAME });
    let reactors_ref = setup_batch.stage(&reactors).expect("stage ReactorSet");
    setup_batch.event(&ACTIVE_REACTORS.move_to(reactors_ref).into_event(), Cause::Seed).expect("stage ACTIVE_REACTORS");
    commit_bench_batch(harness, &setup_batch)?;

    harness.wait_until(|h| {
        h.settle_blocking();
        let query = h.put(to_bare(&GitQuery::All).expect("encode GitQuery"))?;
        let ask = h.ask(reactors_actor, &QueryView { view: GitView::NAME, query })?;
        Ok(matches!(h.answer(ask)?, Answered::Yes(ViewQueried::Answer { .. })).then_some(()))
    })?;
    run(harness, 3);
    Ok(())
}

fn audit_all_four_themes(
    harness: &mut Harness<Bench>,
    desk: ActorRef<Desk>,
    expect_sync_bar: bool,
    state_label: &str,
) -> Result<(), Unheard> {
    for theme in THEMES {
        wear(harness, desk, theme)?;
        press_escape(harness)?;

        let report = inspect(harness, desk)?;
        let configure_path = DeskNode::files(FilesPaneNode::GitConfigureBtn).path().format_str();
        assert!(
            report.nodes.iter().any(|node| node.path == configure_path),
            "{theme:?} ({state_label}): header Git button must remain mounted",
        );
        let section_path = DeskNode::files(FilesPaneNode::GitRemoteSection).path().format_str();
        assert_eq!(
            report.nodes.iter().any(|node| node.path == section_path),
            expect_sync_bar,
            "{theme:?} ({state_label}): git_remote_section visibility mismatch",
        );
        assert_clean_audit(&report, &format!("{theme:?} FilesPane Git strip ({state_label})"));
    }
    Ok(())
}

fn verify_configure_jump_and_validation(harness: &mut Harness<Bench>, desk: ActorRef<Desk>) -> Result<(), Unheard> {
    click_desk_node(harness, desk, DeskNode::files(FilesPaneNode::GitConfigureBtn))?;
    assert!(harness.state(desk)?.settings_modal_open(), "Configure must open centered Settings modal");
    let settings = settings_of(harness, desk)?;
    assert_eq!(harness.state(settings)?.settings_tab(), SettingsTab::GitRemotes);
    assert!(
        harness.state(settings)?.settings_git_editor_open(),
        "Configure must open Git remote editor for active branch"
    );

    type_into_settings_node(
        harness,
        desk,
        SettingsNode::SettingsGitUrlInput,
        "https://user:ghp_bad@github.com/org/repo.git",
    )?;
    type_into_settings_node(harness, desk, SettingsNode::SettingsGitAuthorNameInput, "Ada Lovelace")?;
    type_into_settings_node(harness, desk, SettingsNode::SettingsGitAuthorEmailInput, "ada@example.com")?;
    click_settings_node(harness, desk, SettingsNode::SettingsGitSaveBtn)?;
    assert!(
        harness.state(settings)?.settings_git_has_form_error(),
        "embedded credentials must trigger inline validation alert in Settings modal",
    );
    assert!(!harness.state(desk)?.git_is_configured(), "invalid remote must not be saved");

    click_settings_node(harness, desk, SettingsNode::SettingsGitCancelBtn)?;
    assert!(!harness.state(settings)?.settings_git_editor_open(), "Cancel must return to remotes list");
    close_settings(harness, desk)?;
    assert!(!harness.state(desk)?.settings_modal_open(), "Close button must dismiss Settings modal");
    Ok(())
}

#[test]
fn desk_git_remote_section_audits_cleanly_across_all_themes_and_states() -> Result<(), Unheard> {
    // Catches layout overflow, contrast regressions, noisy form chrome re-entering FilesPane when unconfigured,
    // broken `Git` gear trigger routing, or broken Pull/Push/InlineAlert rendering when configured via `GitView`
    // and direct `GitBridge` activity across all 4 themes.
    let mut harness = program()?;
    deploy_git_view(&mut harness)?;
    report_demo_stages(&mut harness)?;
    let desk = desk_of(&mut harness)?;
    let bridge = harness.root::<GitBridge>();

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

    // 3. Configured & synced state folded by `GitView` -> pushed in 1 hop to Desk's `Watched<GitView>`.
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
    let mut batch = Batch::new();
    let tree = batch.stage(&Tree::new(BTreeMap::new())).expect("stage tree");
    let commit = batch
        .stage(&Commit { tree, parents: Vec::new(), message: Str::from_static("initial\n"), author: None })
        .expect("stage commit");
    batch.event(&GitRemoteConfigured { config }, Cause::Seed).expect("stage config");
    batch
        .event(
            &GitSynced {
                direction: GitSyncDirection::Push,
                head,
                remote_oid: GitOid::parse_hex("19be2e873665155650daef409035f429b945cdfa").expect("valid oid"),
                bloomery_commit: commit,
                updated: true,
                names: SyncedNames::Known,
            },
            Cause::Seed,
        )
        .expect("stage synced");
    commit_bench_batch(&mut harness, &batch)?;
    run(&mut harness, 4);

    assert!(harness.state(desk)?.git_is_configured(), "Desk must reflect configured remote from Watched<GitView>");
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

    // 4. Remote error state: direct `GitAction::Push` on an unseeded head surfaces live `GitActivitySnapshot` error.
    harness.tell(bridge, &GitAction::Push { head, force: false })?;
    run(&mut harness, 4);
    assert!(harness.state(desk)?.git_has_error(), "GitBridge transient error must surface in InlineAlert");
    audit_all_four_themes(&mut harness, desk, true, "remote-error")?;

    Ok(())
}
