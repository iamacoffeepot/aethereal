//! Multi-remote Git manager state, `Watched<GitView>` reactive sync, direct `GitBridge` actions/activity, and
//! validation helpers for [`Desk`].

use crate::Desk;
use crate::desk_state::SettingsTab;
use crate::live::DeskWatch;
use aethereal_actor::{Answered, Fault, Turn, path};
use aethereal_bloomery_git::{
    GitAction, GitActivitySnapshot, GitAnswer, GitBridge, GitErrorState, GitLinkPolicy, GitPhase, GitQuery,
    GitRemoteConfig, GitRemoteSummary, GitSecretBinding, GitSyncDirection, GitSyncState, SubscribeGitActivity,
    validate_remote_config,
};
use aethereal_bloomery_journal::Symbol;
use aethereal_bloomery_reactor::{ViewUpdated, ViewWatched, WatchState, WatchTicket, Watched};
use aethereal_bloomery_stage::HeadRef;
use aethereal_bloomery_views::GitView;
use aethereal_data::{Str, text};
use aethereal_lattice::controls::{SegmentItem, SegmentItems};
use aethereal_render::text::Colour;

/// Segment index for [`GitLinkPolicy::Refuse`].
const POLICY_SEGMENT_REFUSE: u32 = 0;

/// Segment index for [`GitLinkPolicy::Materialize`].
const POLICY_SEGMENT_MATERIALIZE: u32 = 1;

/// Segment index for [`GitLinkPolicy::Skip`].
const POLICY_SEGMENT_SKIP: u32 = 2;

/// Maximum extra branch heads surfaced as quick pills before the `Custom head…` choice.
const MAX_QUICK_HEAD_OPTIONS: usize = 6;

/// Ephemeral reactive `GitView` watch + direct `GitBridge` live activity cache owned by [`Desk`].
#[derive(Debug, Default)]
pub struct GitWorkbenchState {
    pub watch: Watched<GitView>,
    pub activity: GitActivitySnapshot,
    pub activity_subscribed: bool,
    pub remotes: Vec<GitRemoteSummary>,
}

/// Typed target selection inside the `Settings -> Git Remotes` add form.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GitTargetSelection {
    /// Concrete known Merkle head (`engine/main`, `project/<id>`, or branch symbol).
    Known(Symbol),
    /// User-entered custom Merkle head symbol, parsed strictly at save ingress.
    Custom,
}

/// Active right-pane mode inside `Settings -> Git Remotes`.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub enum GitEditorMode {
    /// Viewing the configured Git remotes list across all projects and heads.
    #[default]
    List,
    /// Adding a new remote targeting a selected project/head or custom head symbol.
    Adding { target: GitTargetSelection, custom_head_draft: String },
    /// Editing an existing remote bound to `head`.
    Editing { head: Symbol },
}

/// Display row for one configured Git remote card inside `Settings -> Git Remotes`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitRemoteCardItem {
    pub index: u64,
    pub title: Str,
    pub head_badge: Str,
    pub target_line: Str,
    pub policy_label: Str,
    pub status_line: Str,
    pub pull_label: Str,
    pub push_label: Str,
    pub can_sync: bool,
    pub has_error: bool,
    pub error_detail: Str,
}

/// Display pill for one selectable target head inside the Add Git Remote form.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitHeadOptionItem {
    pub index: u64,
    pub label: Str,
    pub selected: bool,
}

/// Internal typed target entry backing [`GitHeadOptionItem`].
#[derive(Debug, Clone, PartialEq, Eq)]
struct GitHeadOption {
    selection: GitTargetSelection,
    label: Str,
}

/// Ephemeral multi-remote editor state owned by [`Desk`].
#[derive(Debug, Default)]
pub struct GitRemoteEditor {
    pub mode: GitEditorMode,
    pub url_draft: String,
    pub branch_draft: String,
    pub secret_name_draft: String,
    pub author_name_draft: String,
    pub author_email_draft: String,
    pub link_policy: GitLinkPolicy,
    pub local_error: Str,
    pub dismissed_errors: Vec<(Symbol, Str)>,
}

impl GitRemoteEditor {
    /// Resets the form back to the configured remotes list and clears any local validation error.
    pub fn reset_to_list(&mut self) {
        self.mode = GitEditorMode::List;
        self.local_error = Str::empty();
    }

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

    fn seed_from_remote(&mut self, remote: &GitRemoteSummary) {
        self.url_draft = String::from(remote.url.as_str());
        self.branch_draft = String::from(remote.short_branch());
        self.secret_name_draft = remote.secret_name().map_or_else(String::new, String::from);
        self.author_name_draft = String::from(remote.author_name.as_str());
        self.author_email_draft = String::from(remote.author_email.as_str());
        self.link_policy = remote.link_policy;
        self.local_error = Str::empty();
    }

    fn seed_fresh_defaults(&mut self) {
        self.url_draft.clear();
        self.branch_draft = String::from("main");
        self.secret_name_draft.clear();
        self.author_name_draft.clear();
        self.author_email_draft.clear();
        self.link_policy = GitLinkPolicy::Refuse;
        self.local_error = Str::empty();
    }
}

fn push_unique_head_option(options: &mut Vec<GitHeadOption>, head: Symbol, label: Str) {
    let already =
        options.iter().any(|item| matches!(item.selection, GitTargetSelection::Known(existing) if existing == head));
    if !already {
        options.push(GitHeadOption { selection: GitTargetSelection::Known(head), label });
    }
}

fn policy_badge_text(policy: GitLinkPolicy) -> &'static str {
    match policy {
        GitLinkPolicy::Refuse => "Refuse",
        GitLinkPolicy::Materialize => "Materialize",
        GitLinkPolicy::Skip => "Skip",
    }
}

fn format_remote_status(remote: &GitRemoteSummary) -> Str {
    let auth_suffix = if remote.has_secret() {
        " · Secret"
    } else {
        ""
    };
    match remote.phase {
        GitPhase::Pulling => text!("Pulling from remote…{auth_suffix}"),
        GitPhase::Pushing => text!("Pushing to remote…{auth_suffix}"),
        GitPhase::Idle => match remote.sync {
            GitSyncState::Synced { direction, remote_oid, .. } => {
                let dir = match direction {
                    GitSyncDirection::Pull => "Pull",
                    GitSyncDirection::Push => "Push",
                };
                let full = format!("{remote_oid}");
                let short = &full[..full.len().min(7)];
                text!("Synced · {dir} · {short}{auth_suffix}")
            }
            GitSyncState::NeverSynced => text!("Configured · Not yet synced{auth_suffix}"),
        },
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
    ///
    /// Handles both startup races (when `Desk::begin` runs before `Boot` deploys `GitView`, yielding
    /// `WatchState::NotDeployed`) and post-upgrade ephemeral cache resets.
    pub fn ensure_git_subscriptions(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if self.is_sandbox() {
            return Ok(());
        }
        if !self.drawer_cache.git_state.activity_subscribed {
            turn.to(path::<GitBridge>(())).send(&SubscribeGitActivity)?;
            self.drawer_cache.git_state.activity_subscribed = true;
        }
        if matches!(self.drawer_cache.git_state.watch.state(), WatchState::Idle | WatchState::NotDeployed) {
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

    /// Label for the `Pull` button in `FilesPane`.
    #[must_use]
    pub fn git_pull_label(&self) -> &'static str {
        if self.active_git_remote().is_some_and(|remote| remote.phase == GitPhase::Pulling) {
            "Pulling…"
        } else {
            "Pull"
        }
    }

    /// Label for the `Push` button in `FilesPane`.
    #[must_use]
    pub fn git_push_label(&self) -> &'static str {
        if self.active_git_remote().is_some_and(|remote| remote.phase == GitPhase::Pushing) {
            "Pushing…"
        } else {
            "Push"
        }
    }

    /// Whether an inline sync error alert should be shown for the active branch's Git remote in `FilesPane`.
    #[must_use]
    pub fn git_has_error(&self) -> bool {
        !self.git_error_detail().is_empty()
    }

    /// Title inside the `FilesPane` Git remote `InlineAlert`.
    #[must_use]
    pub fn git_error_title(&self) -> Str {
        Str::from_static("Git sync failed")
    }

    /// Sync error detail for the active `FilesPane` branch (never contains secret bytes).
    #[must_use]
    pub fn git_error_detail(&self) -> Str {
        let Some(remote) = self.active_git_remote() else {
            return Str::empty();
        };
        let detail = remote.last_error();
        let is_dismissed = self.drawer_cache.git_editor.is_error_dismissed(remote.head, detail);
        if detail.is_empty() || is_dismissed {
            Str::empty()
        } else {
            Str::copy_str(detail)
        }
    }

    /// Whether any Git remote is configured across all projects and heads.
    #[must_use]
    pub fn has_any_git_remotes(&self) -> bool {
        !self.drawer_cache.git_state.remotes.is_empty()
    }

    /// Quiet trailing count shown beside `Git Remotes` in the Settings navigation rail.
    #[must_use]
    pub fn settings_git_count_label(&self) -> Str {
        let count = self.drawer_cache.git_state.remotes.len();
        if count == 0 {
            Str::empty()
        } else {
            text!("{count}")
        }
    }

    /// Whether the `Settings -> Git Remotes` pane is currently showing the Add/Edit form.
    #[must_use]
    pub fn settings_git_editor_open(&self) -> bool {
        !matches!(self.drawer_cache.git_editor.mode, GitEditorMode::List)
    }

    /// Whether the `Settings -> Git Remotes` form is adding a new remote (shows target head selector).
    #[must_use]
    pub fn settings_git_editor_is_adding(&self) -> bool {
        matches!(self.drawer_cache.git_editor.mode, GitEditorMode::Adding { .. })
    }

    /// Whether the `Settings -> Git Remotes` form is editing an existing remote (shows locked head badge).
    #[must_use]
    pub fn settings_git_editor_is_editing(&self) -> bool {
        matches!(self.drawer_cache.git_editor.mode, GitEditorMode::Editing { .. })
    }

    /// Whether the `Custom head…` target option is active inside the Add Git Remote form.
    #[must_use]
    pub fn settings_git_is_custom_head(&self) -> bool {
        matches!(self.drawer_cache.git_editor.mode, GitEditorMode::Adding { target: GitTargetSelection::Custom, .. })
    }

    /// Heading above the Add / Edit Git Remote form inside `Settings -> Git Remotes`.
    #[must_use]
    pub fn settings_git_editor_heading(&self) -> &'static str {
        match self.drawer_cache.git_editor.mode {
            GitEditorMode::Editing { .. } => "Edit Git Remote",
            GitEditorMode::List | GitEditorMode::Adding { .. } => "Add Git Remote",
        }
    }

    /// Human-friendly label for the target head currently being edited (`Pong · project/1`).
    #[must_use]
    pub fn settings_git_editing_target_label(&self) -> Str {
        match &self.drawer_cache.git_editor.mode {
            GitEditorMode::Editing { head } => self.format_head_display_label(*head),
            GitEditorMode::List | GitEditorMode::Adding { .. } => Str::empty(),
        }
    }

    /// Draft text for the custom target head input when adding a remote for a custom branch head.
    #[must_use]
    pub fn settings_git_custom_head_draft(&self) -> String {
        match &self.drawer_cache.git_editor.mode {
            GitEditorMode::Adding { custom_head_draft, .. } => custom_head_draft.clone(),
            GitEditorMode::List | GitEditorMode::Editing { .. } => String::new(),
        }
    }

    /// Whether the Add / Edit Git Remote form currently has a local validation error to show.
    #[must_use]
    pub fn settings_git_has_form_error(&self) -> bool {
        !self.drawer_cache.git_editor.local_error.is_empty()
    }

    /// Local validation error message displayed inside the Add / Edit Git Remote form.
    #[must_use]
    pub fn settings_git_form_error(&self) -> Str {
        self.drawer_cache.git_editor.local_error.clone()
    }

    /// Plain-English 1-line explanation of the currently selected [`GitLinkPolicy`].
    #[must_use]
    pub fn git_link_policy_hint(&self) -> &'static str {
        match self.drawer_cache.git_editor.link_policy {
            GitLinkPolicy::Refuse => "Block pushes when cross-branch links are present (safest default).",
            GitLinkPolicy::Materialize => "Flatten linked files into standalone copies inside the pushed commit.",
            GitLinkPolicy::Skip => "Omit cross-branch link entries when exporting commits to Git.",
        }
    }

    /// All configured Git remotes formatted as display cards for `Settings -> Git Remotes`.
    #[must_use]
    pub fn settings_git_remote_items(&self) -> Vec<GitRemoteCardItem> {
        self.drawer_cache
            .git_state
            .remotes
            .iter()
            .enumerate()
            .map(|(idx, remote)| {
                let title = self.human_title_for_head(remote.head);
                let head_badge = Str::copy_str(remote.head.as_str());
                let target_line = text!("{} · {}", remote.display_remote(), remote.short_branch());
                let policy_label = Str::from_static(policy_badge_text(remote.link_policy));
                let status_line = format_remote_status(remote);
                let pull_label = if remote.phase == GitPhase::Pulling {
                    Str::from_static("Pulling…")
                } else {
                    Str::from_static("Pull")
                };
                let push_label = if remote.phase == GitPhase::Pushing {
                    Str::from_static("Pushing…")
                } else {
                    Str::from_static("Push")
                };
                let raw_error = remote.last_error();
                let dismissed = self.drawer_cache.git_editor.is_error_dismissed(remote.head, raw_error);
                let has_error = !raw_error.is_empty() && !dismissed;
                let error_detail = if has_error {
                    Str::copy_str(raw_error)
                } else {
                    Str::empty()
                };
                GitRemoteCardItem {
                    index: u64::try_from(idx).unwrap_or(0),
                    title,
                    head_badge,
                    target_line,
                    policy_label,
                    status_line,
                    pull_label,
                    push_label,
                    can_sync: !remote.is_busy(),
                    has_error,
                    error_detail,
                }
            })
            .collect()
    }

    /// Selectable target head pills shown inside the Add Git Remote form.
    #[must_use]
    pub fn settings_git_head_options(&self) -> Vec<GitHeadOptionItem> {
        let selected_target = match &self.drawer_cache.git_editor.mode {
            GitEditorMode::Adding { target, .. } => Some(target),
            GitEditorMode::List | GitEditorMode::Editing { .. } => None,
        };
        self.available_git_head_options()
            .into_iter()
            .enumerate()
            .map(|(idx, option)| GitHeadOptionItem {
                index: u64::try_from(idx).unwrap_or(0),
                label: option.label,
                selected: selected_target.is_some_and(|current| *current == option.selection),
            })
            .collect()
    }

    fn human_title_for_head(&self, head: Symbol) -> Str {
        let raw = head.as_str();
        let is_studio =
            raw == HeadRef::EngineMain.to_ref_name().as_str() || raw == HeadRef::EngineDeployed.to_ref_name().as_str();
        if is_studio {
            return Str::from_static("Void (Studio)");
        }
        for stage in &self.stage_hub.stages {
            let Some(project) = stage.id.project() else {
                continue;
            };
            if HeadRef::Project(project).to_ref_name().as_str() == raw {
                return stage.title.clone();
            }
        }
        for agent in &self.drawer_cache.review.agents {
            if HeadRef::DeskAgent(agent.id).to_ref_name().as_str() == raw {
                return agent.title.clone();
            }
        }
        Str::from_static("Branch")
    }

    fn format_head_display_label(&self, head: Symbol) -> Str {
        let title = self.human_title_for_head(head);
        if title.as_str() == "Branch" {
            Str::copy_str(head.as_str())
        } else {
            text!("{title} · {}", head.as_str())
        }
    }

    fn available_git_head_options(&self) -> Vec<GitHeadOption> {
        let mut options: Vec<GitHeadOption> = Vec::new();

        if let Ok(main_sym) = HeadRef::EngineMain.to_symbol() {
            push_unique_head_option(&mut options, main_sym, Str::from_static("Void (Studio) · engine/main"));
        }

        for stage in &self.stage_hub.stages {
            let Some(project) = stage.id.project() else {
                continue;
            };
            if self.deleted_stages.contains(&project) {
                continue;
            }
            if let Ok(project_sym) = HeadRef::Project(project).to_symbol() {
                let label = text!("{} · {}", stage.title, project_sym.as_str());
                push_unique_head_option(&mut options, project_sym, label);
            }
        }

        if let Ok(active_branch_sym) = Symbol::parse(self.file_branch.as_str()) {
            let label = self.format_head_display_label(active_branch_sym);
            push_unique_head_option(&mut options, active_branch_sym, label);
        }

        if let GitEditorMode::Adding { target: GitTargetSelection::Known(selected_sym), .. } =
            &self.drawer_cache.git_editor.mode
        {
            let label = self.format_head_display_label(*selected_sym);
            push_unique_head_option(&mut options, *selected_sym, label);
        }

        for (branch_name, _) in &self.file_branches {
            if options.len() >= MAX_QUICK_HEAD_OPTIONS {
                break;
            }
            if let Ok(branch_sym) = Symbol::parse(branch_name.as_str()) {
                let label = self.format_head_display_label(branch_sym);
                push_unique_head_option(&mut options, branch_sym, label);
            }
        }

        options
            .push(GitHeadOption { selection: GitTargetSelection::Custom, label: Str::from_static("Custom head…") });

        options
    }

    fn default_add_git_target(&self) -> GitTargetSelection {
        let preferred = self
            .stage_hub
            .active_stage
            .project()
            .map_or_else(|| HeadRef::EngineMain.to_symbol().ok(), |project| HeadRef::Project(project).to_symbol().ok());
        if let Some(head) = preferred {
            let configured = self.drawer_cache.git_state.remotes.iter().any(|remote| remote.head == head);
            if !configured {
                return GitTargetSelection::Known(head);
            }
        }
        for option in self.available_git_head_options() {
            if let GitTargetSelection::Known(head) = option.selection {
                let configured = self.drawer_cache.git_state.remotes.iter().any(|remote| remote.head == head);
                if !configured {
                    return GitTargetSelection::Known(head);
                }
            }
        }
        preferred.map_or(GitTargetSelection::Custom, GitTargetSelection::Known)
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

    /// Opens the centered Settings modal directly to `SettingsTab::GitRemotes` pre-targeted to `self.file_branch`.
    pub fn toggle_git_remote_editor(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.close_popovers();
        self.settings_open = true;
        self.settings_tab = SettingsTab::GitRemotes;
        self.open_daemons_subscription(turn)?;

        if let Some(remote) = self.active_git_remote().cloned() {
            let editor = &mut self.drawer_cache.git_editor;
            editor.seed_from_remote(&remote);
            editor.mode = GitEditorMode::Editing { head: remote.head };
        } else if let Ok(head) = Symbol::parse(self.file_branch.as_str()) {
            let editor = &mut self.drawer_cache.git_editor;
            editor.seed_fresh_defaults();
            editor.mode =
                GitEditorMode::Adding { target: GitTargetSelection::Known(head), custom_head_draft: String::new() };
        } else {
            let target = self.default_add_git_target();
            let editor = &mut self.drawer_cache.git_editor;
            editor.seed_fresh_defaults();
            editor.mode = GitEditorMode::Adding { target, custom_head_draft: String::new() };
        }

        self.settle_focus();

        Ok(())
    }

    /// Opens the Add Git Remote form inside `Settings -> Git Remotes` pre-selecting the current project/head.
    pub fn open_add_git_remote(&mut self) {
        let target = self.default_add_git_target();
        let editor = &mut self.drawer_cache.git_editor;
        editor.seed_fresh_defaults();
        editor.mode = GitEditorMode::Adding { target, custom_head_draft: String::new() };
    }

    /// Opens the Edit Git Remote form for the configured remote at `index`.
    pub fn edit_git_remote_by_index(&mut self, index: u64) {
        let Ok(idx) = usize::try_from(index) else {
            return;
        };
        let Some(remote) = self.drawer_cache.git_state.remotes.get(idx).cloned() else {
            return;
        };
        let editor = &mut self.drawer_cache.git_editor;
        editor.seed_from_remote(&remote);
        editor.mode = GitEditorMode::Editing { head: remote.head };
    }

    /// Selects a target head pill by index while adding a new Git remote.
    pub fn select_git_target_head_by_index(&mut self, index: u64) {
        let Ok(idx) = usize::try_from(index) else {
            return;
        };
        let options = self.available_git_head_options();
        let Some(chosen) = options.get(idx) else {
            return;
        };
        let selection = chosen.selection.clone();
        if let GitEditorMode::Adding { target, .. } = &mut self.drawer_cache.git_editor.mode {
            *target = selection;
            self.drawer_cache.git_editor.local_error = Str::empty();
        }
    }

    /// Updates the custom head symbol draft while `GitTargetSelection::Custom` is selected.
    pub fn typed_git_custom_head(&mut self, value: String) {
        if let GitEditorMode::Adding { custom_head_draft, .. } = &mut self.drawer_cache.git_editor.mode {
            *custom_head_draft = value;
        }
    }

    /// Returns from the Add / Edit form back to the Configured Git Remotes list.
    pub fn close_git_config(&mut self) {
        self.drawer_cache.git_editor.reset_to_list();
    }

    /// Dismisses the active `FilesPane` remote sync error.
    pub fn dismiss_git_error(&mut self) {
        if let Some(remote) = self.active_git_remote() {
            let head = remote.head;
            let message = Str::copy_str(remote.last_error());
            self.drawer_cache.git_editor.dismiss_error(head, message);
        }
    }

    /// Dismisses the local form validation error inside `Settings -> Git Remotes`.
    pub fn dismiss_git_form_error(&mut self) {
        self.drawer_cache.git_editor.local_error = Str::empty();
    }

    /// Dismisses a remote sync error on the configured remote card at `index`.
    pub fn dismiss_git_remote_error_by_index(&mut self, index: u64) {
        let Ok(idx) = usize::try_from(index) else {
            return;
        };
        let Some(remote) = self.drawer_cache.git_state.remotes.get(idx) else {
            return;
        };
        let head = remote.head;
        let message = Str::copy_str(remote.last_error());
        self.drawer_cache.git_editor.dismiss_error(head, message);
    }

    pub fn select_git_link_policy(&mut self, id: u32) {
        self.drawer_cache.git_editor.link_policy = match id {
            POLICY_SEGMENT_MATERIALIZE => GitLinkPolicy::Materialize,
            POLICY_SEGMENT_SKIP => GitLinkPolicy::Skip,
            _ => GitLinkPolicy::Refuse,
        };
    }

    fn resolve_editor_target_head(&self) -> Result<Symbol, Str> {
        match &self.drawer_cache.git_editor.mode {
            GitEditorMode::Editing { head } | GitEditorMode::Adding { target: GitTargetSelection::Known(head), .. } => {
                Ok(*head)
            }
            GitEditorMode::Adding { target: GitTargetSelection::Custom, custom_head_draft } => {
                let trimmed = custom_head_draft.trim();
                if trimmed.is_empty() {
                    return Err(Str::from_static(
                        "Enter a target head symbol (for example `project/1` or `branch/main`).",
                    ));
                }
                Symbol::parse(trimmed).map_err(|_| text!("Invalid branch head `{trimmed}`"))
            }
            GitEditorMode::List => Symbol::parse(self.file_branch.as_str())
                .map_err(|_| text!("Invalid branch head `{}`", self.file_branch)),
        }
    }

    /// Validates editor drafts and dispatches [`GitAction::Configure`] directly to [`GitBridge`].
    pub fn save_git_config(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let head = match self.resolve_editor_target_head() {
            Ok(sym) => sym,
            Err(reason) => {
                self.drawer_cache.git_editor.local_error = reason;
                return Ok(());
            }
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
                self.drawer_cache.git_editor.clear_dismissed_error(head);
                self.drawer_cache.git_editor.reset_to_list();
                self.dispatch_git_action(GitAction::Configure(valid), turn)
            }
            Err(reason) => {
                self.drawer_cache.git_editor.local_error = reason;
                Ok(())
            }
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
        self.drawer_cache.git_editor.clear_dismissed_error(head);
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
        self.drawer_cache.git_editor.clear_dismissed_error(head);
        self.dispatch_git_action(GitAction::Push { head, force: false }, turn)
    }

    /// Dispatches [`GitAction::Pull`] directly to [`GitBridge`] for the configured remote card at `index`.
    pub fn pull_git_remote_by_index(&mut self, index: u64, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Ok(idx) = usize::try_from(index) else {
            return Ok(());
        };
        let Some(remote) = self.drawer_cache.git_state.remotes.get(idx) else {
            return Ok(());
        };
        if remote.is_busy() {
            return Ok(());
        }
        let head = remote.head;
        self.drawer_cache.git_editor.clear_dismissed_error(head);
        self.dispatch_git_action(GitAction::Pull { head, fast_forward_only: false }, turn)
    }

    /// Dispatches [`GitAction::Push`] directly to [`GitBridge`] for the configured remote card at `index`.
    pub fn push_git_remote_by_index(&mut self, index: u64, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Ok(idx) = usize::try_from(index) else {
            return Ok(());
        };
        let Some(remote) = self.drawer_cache.git_state.remotes.get(idx) else {
            return Ok(());
        };
        if remote.is_busy() {
            return Ok(());
        }
        let head = remote.head;
        self.drawer_cache.git_editor.clear_dismissed_error(head);
        self.dispatch_git_action(GitAction::Push { head, force: false }, turn)
    }

    /// Dispatches [`GitAction::Remove`] directly to [`GitBridge`] for the configured remote card at `index`.
    pub fn remove_git_remote_by_index(&mut self, index: u64, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Ok(idx) = usize::try_from(index) else {
            return Ok(());
        };
        let Some(remote) = self.drawer_cache.git_state.remotes.get(idx) else {
            return Ok(());
        };
        if remote.is_busy() {
            return Ok(());
        }
        let head = remote.head;
        self.drawer_cache.git_editor.clear_dismissed_error(head);
        if matches!(self.drawer_cache.git_editor.mode, GitEditorMode::Editing { head: editing } if editing == head) {
            self.drawer_cache.git_editor.reset_to_list();
        }
        self.dispatch_git_action(GitAction::Remove { head }, turn)
    }
}

#[cfg(test)]
mod tests {
    use super::{GitEditorMode, GitRemoteEditor, GitTargetSelection};
    use aethereal_bloomery_git::{GitLinkPolicy, GitRemoteConfig, GitRemoteSummary};
    use aethereal_bloomery_journal::Symbol;
    use aethereal_data::Str;

    #[test]
    fn git_remote_editor_tracks_per_head_dismissed_errors_independently() {
        // Catches dismissing a sync error on one remote accidentally suppressing errors on a different head or
        // suppressing a fresh error message on the same head.
        let mut editor = GitRemoteEditor::default();
        let main_head = Symbol::parse("engine/main").expect("valid symbol");
        let project_head = Symbol::parse("project/1").expect("valid symbol");

        editor.dismiss_error(main_head, Str::from_static("auth failed"));
        assert!(editor.is_error_dismissed(main_head, "auth failed"));
        assert!(!editor.is_error_dismissed(main_head, "non-fast-forward"));
        assert!(!editor.is_error_dismissed(project_head, "auth failed"));

        editor.clear_dismissed_error(main_head);
        assert!(!editor.is_error_dismissed(main_head, "auth failed"));
    }

    #[test]
    fn git_remote_editor_seeds_existing_remote_and_resets_cleanly_to_list() {
        // Catches stale draft fields or local validation errors persisting after closing or switching remotes.
        let head = Symbol::parse("project/2").expect("valid symbol");
        let config = GitRemoteConfig {
            head,
            url: Str::from_static("https://github.com/org/repo.git"),
            remote_branch: Str::from_static("refs/heads/release"),
            secret_name: Some(Str::from_static("git/token")),
            author_name: Str::from_static("Ada Lovelace"),
            author_email: Str::from_static("ada@example.com"),
            link_policy: GitLinkPolicy::Materialize,
        };
        let summary = GitRemoteSummary::from_config(&config);
        let mut editor = GitRemoteEditor::default();

        editor.seed_from_remote(&summary);
        editor.mode = GitEditorMode::Editing { head };
        editor.local_error = Str::from_static("bad url");
        assert_eq!(editor.url_draft, "https://github.com/org/repo.git");
        assert_eq!(editor.branch_draft, "release");
        assert_eq!(editor.secret_name_draft, "git/token");
        assert_eq!(editor.link_policy, GitLinkPolicy::Materialize);

        editor.reset_to_list();
        assert_eq!(editor.mode, GitEditorMode::List);
        assert!(editor.local_error.is_empty());

        editor.seed_fresh_defaults();
        editor.mode =
            GitEditorMode::Adding { target: GitTargetSelection::Known(head), custom_head_draft: String::new() };
        assert!(editor.url_draft.is_empty());
        assert_eq!(editor.branch_draft, "main");
        assert_eq!(editor.link_policy, GitLinkPolicy::Refuse);
    }
}
