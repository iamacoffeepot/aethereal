//! Live `Watched<GitView>` + `GitBridge` state for `Desk`'s `Files` panel sync toolbar.
//!
//! All multi-remote Settings UI (`Settings -> Git Remotes` cards and add/edit form) lives in the standalone
//! `guests/settings` child panel actor.

use crate::Desk;
use crate::live::DeskWatch;
use crate::review::DeskAwaitView;
use aethereal_actor::{Answered, Fault, Turn, path};
use aethereal_bloomery_desk_ui::settings::{SettingsGitInitialView, SettingsTab};
use aethereal_bloomery_git::{
    GitAction, GitActivitySnapshot, GitAnswer, GitBridge, GitErrorState, GitPhase, GitQuery, GitRemoteSummary,
    GitSecretBinding, GitSyncDirection, SubscribeGitActivity, validate_remote_config,
};
use aethereal_bloomery_journal::Symbol;
use aethereal_bloomery_reactor::{
    AwaitView, Reactors, View as _, ViewUpdated, ViewWatched, WatchState, WatchTicket, Watched,
};
use aethereal_bloomery_views::GitView;
use aethereal_data::{Str, text};
use aethereal_render::text::Colour;

/// Ephemeral reactive `GitView` watch + direct `GitBridge` live activity cache owned by [`Desk`].
#[derive(Debug, Default)]
pub struct GitWorkbenchState {
    pub watch: Watched<GitView>,
    pub activity: GitActivitySnapshot,
    pub activity_subscribed: bool,
    pub remotes: Vec<GitRemoteSummary>,
    pub dismissed_errors: Vec<(Symbol, Str)>,
}

impl GitWorkbenchState {
    fn is_error_dismissed(&self, head: Symbol, message: &str) -> bool {
        self.dismissed_errors.iter().any(|(recorded, text_msg)| *recorded == head && text_msg.as_str() == message)
    }

    fn dismiss_error(&mut self, head: Symbol, message: Str) {
        if let Some((_, existing)) = self.dismissed_errors.iter_mut().find(|(recorded, _)| *recorded == head) {
            *existing = message;
        } else {
            self.dismissed_errors.push((head, message));
        }
    }

    fn clear_dismissed_error(&mut self, head: Symbol) {
        self.dismissed_errors.retain(|(recorded, _)| *recorded != head);
    }
}

fn apply_sandbox_git_action(remotes: &mut Vec<GitRemoteSummary>, action: &GitAction) {
    match action {
        GitAction::Configure(config) => match validate_remote_config(config) {
            Ok(valid) => {
                if let Some(existing) = remotes.iter_mut().find(|item| item.head == valid.head) {
                    existing.url = valid.url;
                    existing.remote_branch = valid.remote_branch;
                    existing.secret = GitSecretBinding::from_name(valid.secret_name);
                    existing.author_name = valid.author_name;
                    existing.author_email = valid.author_email;
                    existing.link_policy = valid.link_policy;
                    existing.error = GitErrorState::None;
                } else {
                    remotes.push(GitRemoteSummary::from_config(&valid));
                    remotes.sort_by(|left, right| left.head.as_str().cmp(right.head.as_str()));
                }
            }
            Err(reason) => {
                if let Some(existing) = remotes.iter_mut().find(|item| item.head == config.head) {
                    existing.error = GitErrorState::Failed(reason);
                }
            }
        },
        GitAction::Remove { head } => {
            remotes.retain(|item| item.head != *head);
        }
        GitAction::Pull { head, .. } | GitAction::Push { head, .. } => {
            if let Some(existing) = remotes.iter_mut().find(|item| item.head == *head) {
                existing.error = GitErrorState::Failed(Str::from_static(
                    "Git remote bridge is unavailable in standalone sandbox mode",
                ));
            }
        }
    }
}

impl Desk {
    /// Ensures `Watched<GitView>` and direct `GitBridge` activity subscriptions are active in live mode.
    pub fn ensure_git_subscriptions(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if self.is_sandbox() {
            return Ok(());
        }
        if !self.drawer_cache.git_state.activity_subscribed {
            turn.to(path::<GitBridge>(())).send(&SubscribeGitActivity)?;
            self.drawer_cache.git_state.activity_subscribed = true;
        }
        if matches!(
            self.drawer_cache.git_state.watch.state(),
            WatchState::Idle | WatchState::NotDeployed | WatchState::Faulted
        ) {
            let _ = self.drawer_cache.git_state.watch.watch(GitQuery::All, turn, DeskWatch::Git)?;
        }
        Ok(())
    }

    /// Processes a `ViewWatched` answer for [`GitView`].
    pub fn on_git_view_watched(
        &mut self,
        ticket: WatchTicket,
        answered: Answered<ViewWatched>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        if self.is_sandbox() {
            return Ok(());
        }
        let prev_commit = self.active_git_remote().and_then(GitRemoteSummary::last_bloomery_commit);
        if self.drawer_cache.git_state.watch.on_watched(ticket, answered, turn)? {
            if matches!(self.drawer_cache.git_state.watch.state(), WatchState::NotDeployed | WatchState::Faulted) {
                let _ = turn.to(path::<Reactors>(())).ask(&AwaitView { view: GitView::NAME }, &DeskAwaitView::Git);
                return Ok(());
            }
            self.reconcile_git_remotes_changed(prev_commit, turn)?;
        }
        Ok(())
    }

    /// Processes a pushed 1-hop `ViewUpdated` notification from `ViewRunner` for [`GitView`].
    pub fn on_git_view_updated(&mut self, updated: &ViewUpdated, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if self.is_sandbox() {
            return Ok(());
        }
        let prev_commit = self.active_git_remote().and_then(GitRemoteSummary::last_bloomery_commit);
        if self.drawer_cache.git_state.watch.on_updated(updated, turn) {
            self.reconcile_git_remotes_changed(prev_commit, turn)?;
        }
        Ok(())
    }

    /// Processes a live [`GitActivitySnapshot`] pushed directly from [`GitBridge`].
    pub fn on_git_activity(&mut self, snapshot: GitActivitySnapshot, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if self.is_sandbox() {
            return Ok(());
        }
        self.drawer_cache.git_state.activity = snapshot;
        self.rebuild_git_remotes();
        self.ensure_git_subscriptions(turn)
    }

    fn rebuild_git_remotes(&mut self) {
        if self.is_sandbox() {
            return;
        }
        let Some(GitAnswer::All { remotes }) = self.drawer_cache.git_state.watch.value() else {
            self.drawer_cache.git_state.remotes.clear();
            return;
        };
        let activity = &self.drawer_cache.git_state.activity;
        self.drawer_cache.git_state.remotes = remotes
            .iter()
            .map(|record| GitRemoteSummary::from_record(record, activity.get(record.config.head)))
            .collect();
    }

    fn reconcile_git_remotes_changed(
        &mut self,
        prev_commit: Option<aethereal_bloomery_journal::Ref<aethereal_bloomery_tree::Commit>>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        self.rebuild_git_remotes();
        let next_git_pull = self.active_git_remote().filter(|remote| {
            remote.last_direction() == Some(GitSyncDirection::Pull) && remote.last_bloomery_commit() != prev_commit
        });
        if !self.is_sandbox() && next_git_pull.is_some() {
            self.request_file_browser_root(turn)?;
        }
        Ok(())
    }

    fn dispatch_git_action(&mut self, action: GitAction, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if self.is_sandbox() {
            apply_sandbox_git_action(&mut self.drawer_cache.git_state.remotes, &action);
            return Ok(());
        }
        self.ensure_git_subscriptions(turn)?;
        turn.to(path::<GitBridge>(())).send(&action)?;
        Ok(())
    }
}

#[aethereal_ui::events]
impl Desk {
    /// Returns the configured [`GitRemoteSummary`] for the currently viewed branch in the Files panel, if any.
    #[must_use]
    pub fn active_git_remote(&self) -> Option<&GitRemoteSummary> {
        let head = self.file_branch.as_str();
        self.drawer_cache.git_state.remotes.iter().find(|remote| remote.head.as_str() == head)
    }

    /// Whether the currently viewed branch has a configured Git remote.
    #[must_use]
    pub fn git_is_configured(&self) -> bool {
        self.active_git_remote().is_some()
    }

    /// Primary target summary line (`host/repo · branch` or unconfigured hint).
    #[must_use]
    pub fn git_target_label(&self) -> Str {
        self.active_git_remote().map_or_else(
            || text!("No remote for {}", self.file_branch),
            |remote| text!("{} · {}", remote.display_remote(), remote.short_branch()),
        )
    }

    /// Whether `Pull` and `Push` are currently actionable for the active `Files` branch (configured and idle).
    #[must_use]
    pub fn git_can_sync(&self) -> bool {
        self.active_git_remote().is_some_and(|remote| !remote.is_busy())
    }

    /// Hover fill colour for persistent Git action buttons (`CLEAR` when disabled so disabled buttons stay quiet).
    #[must_use]
    pub fn git_sync_hover_bg(&self) -> Colour {
        if self.git_can_sync() {
            crate::styles::chrome(self.theme).row_hover
        } else {
            Colour::CLEAR
        }
    }

    /// Press fill colour for persistent Git action buttons (`CLEAR` when disabled).
    #[must_use]
    pub fn git_sync_press_bg(&self) -> Colour {
        if self.git_can_sync() {
            crate::styles::chrome(self.theme).row_selected
        } else {
            Colour::CLEAR
        }
    }

    /// Concise label on the persistent `Pull` button.
    #[must_use]
    pub fn git_pull_label(&self) -> &'static str {
        match self.active_git_remote().map(|remote| remote.phase) {
            Some(GitPhase::Pulling) => "Pulling…",
            _ => "Pull",
        }
    }

    /// Concise label on the persistent `Push` button.
    #[must_use]
    pub fn git_push_label(&self) -> &'static str {
        match self.active_git_remote().map(|remote| remote.phase) {
            Some(GitPhase::Pushing) => "Pushing…",
            _ => "Push",
        }
    }

    /// Whether an undismissed sync error should render for the active `Files` branch.
    #[must_use]
    pub fn git_has_error(&self) -> bool {
        let Some(remote) = self.active_git_remote() else {
            return false;
        };
        let detail = remote.last_error();
        !detail.is_empty() && !self.drawer_cache.git_state.is_error_dismissed(remote.head, detail)
    }

    /// Concise heading inside the active `Files` branch Git error alert.
    #[must_use]
    pub fn git_error_title(&self) -> Str {
        Str::from_static("Git sync failed")
    }

    /// Error detail shown inside the active `Files` branch Git error alert.
    #[must_use]
    pub fn git_error_detail(&self) -> Str {
        let Some(remote) = self.active_git_remote() else {
            return Str::empty();
        };
        let detail = remote.last_error();
        if detail.is_empty() || self.drawer_cache.git_state.is_error_dismissed(remote.head, detail) {
            Str::empty()
        } else {
            Str::copy_str(detail)
        }
    }

    /// Opens the standalone `Settings` child modal directly onto `SettingsTab::GitRemotes` targeting `self.file_branch`.
    pub fn toggle_git_remote_editor(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let initial = if let Some(remote) = self.active_git_remote() {
            SettingsGitInitialView::OpenForHead(remote.head)
        } else if let Ok(head) = Symbol::parse(self.file_branch.as_str()) {
            SettingsGitInitialView::OpenForHead(head)
        } else {
            SettingsGitInitialView::AddDefault
        };
        self.open_settings_modal(SettingsTab::GitRemotes, initial, turn)
    }

    /// Dismisses the active `FilesPane` remote sync error.
    pub fn dismiss_git_error(&mut self) {
        if let Some(remote) = self.active_git_remote() {
            let head = remote.head;
            let message = Str::copy_str(remote.last_error());
            self.drawer_cache.git_state.dismiss_error(head, message);
        }
    }

    /// Dispatches [`GitAction::Pull`] directly to [`GitBridge`] for the active `Files` branch.
    pub fn trigger_git_pull(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if !self.git_can_sync() {
            return Ok(());
        }
        let Ok(head) = Symbol::parse(self.file_branch.as_str()) else {
            return Ok(());
        };
        self.drawer_cache.git_state.clear_dismissed_error(head);
        self.dispatch_git_action(GitAction::Pull { head, fast_forward_only: false }, turn)
    }

    /// Dispatches [`GitAction::Push`] directly to [`GitBridge`] for the active `Files` branch.
    pub fn trigger_git_push(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if !self.git_can_sync() {
            return Ok(());
        }
        let Ok(head) = Symbol::parse(self.file_branch.as_str()) else {
            return Ok(());
        };
        self.drawer_cache.git_state.clear_dismissed_error(head);
        self.dispatch_git_action(GitAction::Push { head, force: false }, turn)
    }
}
