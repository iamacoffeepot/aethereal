//! Per-project `GIT REMOTE` UI state, validation, and `StageBus` action helpers for [`Desk`].

use crate::Desk;
use aethereal_actor::{Fault, Turn};
use aethereal_bloomery_journal::Symbol;
use aethereal_bloomery_stage::{
    GitRemoteConfig, GitSyncDirection, StageBusCommand, StageGitAction, StageGitPhase, StageGitRemoteStatus,
    validate_remote_config,
};
use aethereal_bloomery_tree::git::pack::GitLinkPolicy;
use aethereal_data::{Str, text};
use aethereal_lattice::controls::{SegmentItem, SegmentItems};
use aethereal_render::text::Colour;

/// Segment index for [`GitLinkPolicy::Refuse`].
const POLICY_SEGMENT_REFUSE: u32 = 0;
/// Segment index for [`GitLinkPolicy::Materialize`].
const POLICY_SEGMENT_MATERIALIZE: u32 = 1;
/// Segment index for [`GitLinkPolicy::Skip`].
const POLICY_SEGMENT_SKIP: u32 = 2;

/// Ephemeral inline editor state for configuring the active branch's Git remote in the Files panel.
#[derive(Debug, Default)]
pub struct GitRemoteEditor {
    pub open: bool,
    pub url_draft: String,
    pub branch_draft: String,
    pub secret_name_draft: String,
    pub author_name_draft: String,
    pub author_email_draft: String,
    pub link_policy: GitLinkPolicy,
    pub local_error: Str,
    pub dismissed_remote_error: Str,
}

impl Desk {
    /// Returns the configured [`StageGitRemoteStatus`] for the currently viewed branch in the Files panel, if any.
    #[must_use]
    pub fn active_git_remote(&self) -> Option<&StageGitRemoteStatus> {
        let head = self.file_branch.as_str();
        self.stage_hub.git_remotes.iter().find(|remote| remote.head.as_str() == head)
    }

    /// Whether the currently viewed branch has a configured Git remote.
    #[must_use]
    pub fn git_is_configured(&self) -> bool {
        self.active_git_remote().is_some()
    }

    /// Whether the inline Git remote configuration editor is open.
    #[must_use]
    pub fn git_config_open(&self) -> bool {
        self.drawer_cache.git_editor.open
    }

    /// Label for the `Configure` / `Close` toggle button.
    #[must_use]
    pub fn git_configure_toggle_label(&self) -> &'static str {
        if self.drawer_cache.git_editor.open {
            "Close"
        } else {
            "Configure"
        }
    }

    /// Compact link policy label shown in the `GIT REMOTE` header badge when configured.
    #[must_use]
    pub fn git_policy_badge_label(&self) -> &'static str {
        let policy = self.active_git_remote().map_or(GitLinkPolicy::Refuse, |remote| remote.link_policy);
        match policy {
            GitLinkPolicy::Refuse => "Refuse",
            GitLinkPolicy::Materialize => "Materialize",
            GitLinkPolicy::Skip => "Skip",
        }
    }

    /// Primary target summary line (`host/repo · branch` or unconfigured hint).
    #[must_use]
    pub fn git_target_label(&self) -> Str {
        self.active_git_remote().map_or_else(
            || text!("No remote for {}", self.file_branch),
            |remote| text!("{} · {}", remote.display_remote(), remote.short_branch()),
        )
    }

    /// Secondary sync status line shown when a remote is configured.
    #[must_use]
    pub fn git_status_label(&self) -> Str {
        let Some(remote) = self.active_git_remote() else {
            return Str::empty();
        };
        let auth_suffix = if remote.has_secret {
            " · Secret"
        } else {
            ""
        };
        match remote.phase {
            StageGitPhase::Pulling => text!("Pulling from remote…{auth_suffix}"),
            StageGitPhase::Pushing => text!("Pushing to remote…{auth_suffix}"),
            StageGitPhase::Idle => match (remote.last_direction, remote.last_remote_oid) {
                (Some(direction), Some(oid)) => {
                    let dir = match direction {
                        GitSyncDirection::Pull => "Pull",
                        GitSyncDirection::Push => "Push",
                    };
                    let full = format!("{oid}");
                    let short = &full[..full.len().min(7)];
                    text!("Synced · {dir} · {short}{auth_suffix}")
                }
                _ => text!("Configured · Not yet synced{auth_suffix}"),
            },
        }
    }

    /// Whether `Pull` and `Push` are currently actionable (configured and idle).
    #[must_use]
    pub fn git_can_sync(&self) -> bool {
        self.active_git_remote().is_some_and(|remote| !remote.is_busy())
    }

    /// Whether `Remove` is currently actionable (configured and idle).
    #[must_use]
    pub fn git_can_remove(&self) -> bool {
        self.git_can_sync()
    }

    /// Hover fill colour for persistent Git action buttons (`CLEAR` when disabled so disabled buttons stay quiet).
    #[must_use]
    pub fn git_sync_hover_bg(&self) -> Colour {
        if self.git_can_sync() {
            self.sidebar_hover_bg()
        } else {
            Colour::CLEAR
        }
    }

    /// Press fill colour for persistent Git action buttons (`CLEAR` when disabled).
    #[must_use]
    pub fn git_sync_press_bg(&self) -> Colour {
        if self.git_can_sync() {
            self.sidebar_press_bg()
        } else {
            Colour::CLEAR
        }
    }

    /// Label for the `Pull` button.
    #[must_use]
    pub fn git_pull_label(&self) -> &'static str {
        if self.active_git_remote().is_some_and(|remote| remote.phase == StageGitPhase::Pulling) {
            "Pulling…"
        } else {
            "Pull"
        }
    }

    /// Label for the `Push` button.
    #[must_use]
    pub fn git_push_label(&self) -> &'static str {
        if self.active_git_remote().is_some_and(|remote| remote.phase == StageGitPhase::Pushing) {
            "Pushing…"
        } else {
            "Push"
        }
    }

    /// Whether an inline error alert should be shown for the active branch's Git remote.
    #[must_use]
    pub fn git_has_error(&self) -> bool {
        !self.git_error_detail().is_empty()
    }

    /// Title inside the Git remote `InlineAlert`.
    #[must_use]
    pub fn git_error_title(&self) -> Str {
        if self.drawer_cache.git_editor.local_error.is_empty() {
            Str::from_static("Git sync failed")
        } else {
            Str::from_static("Invalid remote configuration")
        }
    }

    /// Detail copy inside the Git remote `InlineAlert` (never contains secret bytes).
    #[must_use]
    pub fn git_error_detail(&self) -> Str {
        if !self.drawer_cache.git_editor.local_error.is_empty() {
            return self.drawer_cache.git_editor.local_error.clone();
        }
        let Some(remote) = self.active_git_remote() else {
            return Str::empty();
        };
        if remote.last_error.is_empty() || remote.last_error == self.drawer_cache.git_editor.dismissed_remote_error {
            Str::empty()
        } else {
            remote.last_error.clone()
        }
    }

    #[must_use]
    pub fn git_url_draft(&self) -> String {
        self.drawer_cache.git_editor.url_draft.clone()
    }

    #[must_use]
    pub fn git_branch_draft(&self) -> String {
        self.drawer_cache.git_editor.branch_draft.clone()
    }

    #[must_use]
    pub fn git_secret_draft(&self) -> String {
        self.drawer_cache.git_editor.secret_name_draft.clone()
    }

    #[must_use]
    pub fn git_author_name_draft(&self) -> String {
        self.drawer_cache.git_editor.author_name_draft.clone()
    }

    #[must_use]
    pub fn git_author_email_draft(&self) -> String {
        self.drawer_cache.git_editor.author_email_draft.clone()
    }

    /// Selected segment id for `SegmentedControl` (`0 = Refuse`, `1 = Materialize`, `2 = Skip`).
    #[must_use]
    pub fn git_link_policy_selected(&self) -> u32 {
        match self.drawer_cache.git_editor.link_policy {
            GitLinkPolicy::Refuse => POLICY_SEGMENT_REFUSE,
            GitLinkPolicy::Materialize => POLICY_SEGMENT_MATERIALIZE,
            GitLinkPolicy::Skip => POLICY_SEGMENT_SKIP,
        }
    }

    /// Segment items for `GitLinkPolicy` (`Refuse` | `Materialize` | `Skip`).
    #[must_use]
    pub fn git_link_policy_items(&self) -> SegmentItems {
        [
            SegmentItem::new(POLICY_SEGMENT_REFUSE, Str::from_static("Refuse")),
            SegmentItem::new(POLICY_SEGMENT_MATERIALIZE, Str::from_static("Materialize")),
            SegmentItem::new(POLICY_SEGMENT_SKIP, Str::from_static("Skip")),
        ]
        .into_iter()
        .collect()
    }

    /// Toggles the inline Git remote configuration editor, seeding drafts from the active branch's existing remote.
    pub fn toggle_git_config_impl(&mut self) {
        let next_open = !self.drawer_cache.git_editor.open;
        if next_open {
            if let Some(remote) = self.active_git_remote().cloned() {
                let editor = &mut self.drawer_cache.git_editor;
                editor.url_draft = String::from(remote.url.as_str());
                editor.branch_draft = String::from(remote.short_branch());
                editor.secret_name_draft = remote.secret_name.as_deref().map_or_else(String::new, String::from);
                editor.author_name_draft = String::from(remote.author_name.as_str());
                editor.author_email_draft = String::from(remote.author_email.as_str());
                editor.link_policy = remote.link_policy;
            } else {
                let editor = &mut self.drawer_cache.git_editor;
                if editor.branch_draft.is_empty() {
                    editor.branch_draft = String::from("main");
                }
            }
            self.drawer_cache.git_editor.local_error = Str::empty();
        }
        self.drawer_cache.git_editor.open = next_open;
    }

    pub fn close_git_config_impl(&mut self) {
        self.drawer_cache.git_editor.open = false;
        self.drawer_cache.git_editor.local_error = Str::empty();
    }

    pub fn dismiss_git_error_impl(&mut self) {
        self.drawer_cache.git_editor.local_error = Str::empty();
        if let Some(remote) = self.active_git_remote() {
            self.drawer_cache.git_editor.dismissed_remote_error = remote.last_error.clone();
        }
    }

    pub fn select_git_link_policy_impl(&mut self, id: u32) {
        self.drawer_cache.git_editor.link_policy = match id {
            POLICY_SEGMENT_MATERIALIZE => GitLinkPolicy::Materialize,
            POLICY_SEGMENT_SKIP => GitLinkPolicy::Skip,
            _ => GitLinkPolicy::Refuse,
        };
    }

    /// Validates editor drafts and dispatches `StageBusCommand::Git(StageGitAction::Configure(..))`.
    pub fn save_git_config_impl(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Ok(head) = Symbol::parse(self.file_branch.as_str()) else {
            self.drawer_cache.git_editor.local_error = text!("Invalid branch head `{}`", self.file_branch);
            return Ok(());
        };
        let secret_trimmed = self.drawer_cache.git_editor.secret_name_draft.trim();
        let secret_name = (!secret_trimmed.is_empty()).then(|| Str::copy_str(secret_trimmed));
        let candidate = GitRemoteConfig {
            head,
            url: Str::copy_str(self.drawer_cache.git_editor.url_draft.as_str()),
            remote_branch: Str::copy_str(self.drawer_cache.git_editor.branch_draft.as_str()),
            secret_name,
            author_name: Str::copy_str(self.drawer_cache.git_editor.author_name_draft.as_str()),
            author_email: Str::copy_str(self.drawer_cache.git_editor.author_email_draft.as_str()),
            link_policy: self.drawer_cache.git_editor.link_policy,
        };
        match validate_remote_config(&candidate) {
            Ok(valid) => {
                self.drawer_cache.git_editor.local_error = Str::empty();
                self.drawer_cache.git_editor.dismissed_remote_error = Str::empty();
                self.drawer_cache.git_editor.open = false;
                self.send_stage_command(&StageBusCommand::Git(StageGitAction::Configure(valid)), turn)
            }
            Err(reason) => {
                self.drawer_cache.git_editor.local_error = reason;
                Ok(())
            }
        }
    }

    /// Dispatches `StageBusCommand::Git(StageGitAction::Pull { .. })` for the active branch.
    pub fn trigger_git_pull_impl(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if !self.git_can_sync() {
            return Ok(());
        }
        let Ok(head) = Symbol::parse(self.file_branch.as_str()) else {
            return Ok(());
        };
        self.drawer_cache.git_editor.dismissed_remote_error = Str::empty();
        self.send_stage_command(&StageBusCommand::Git(StageGitAction::Pull { head, fast_forward_only: false }), turn)
    }

    /// Dispatches `StageBusCommand::Git(StageGitAction::Push { .. })` for the active branch.
    pub fn trigger_git_push_impl(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if !self.git_can_sync() {
            return Ok(());
        }
        let Ok(head) = Symbol::parse(self.file_branch.as_str()) else {
            return Ok(());
        };
        self.drawer_cache.git_editor.dismissed_remote_error = Str::empty();
        self.send_stage_command(&StageBusCommand::Git(StageGitAction::Push { head, force: false }), turn)
    }

    /// Dispatches `StageBusCommand::Git(StageGitAction::Remove { head })` for the active branch.
    pub fn trigger_git_remove_impl(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if !self.git_can_remove() {
            return Ok(());
        }
        let Ok(head) = Symbol::parse(self.file_branch.as_str()) else {
            return Ok(());
        };
        self.drawer_cache.git_editor.dismissed_remote_error = Str::empty();
        self.drawer_cache.git_editor.open = false;
        self.send_stage_command(&StageBusCommand::Git(StageGitAction::Remove { head }), turn)
    }
}
