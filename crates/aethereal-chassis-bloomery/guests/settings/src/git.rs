//! Direct `Watched<GitView>` + `GitBridge` management and multi-remote editor for [`Settings`].

use crate::Settings;
use aethereal_actor::{Answered, Beginning, Fault, Turn};
use aethereal_bloomery_desk_ui::settings::{SettingsGitInitialView, SettingsTab};
use aethereal_bloomery_git::{
    GitAction, GitActivitySnapshot, GitAnswer, GitErrorState, GitLinkPolicy, GitPhase, GitQuery, GitRemoteConfig,
    GitRemoteSummary, GitSecretBinding, GitSyncDirection, GitSyncState, SubscribeGitActivity, validate_remote_config,
};
use aethereal_bloomery_journal::Symbol;
use aethereal_bloomery_reactor::{
    AwaitView, View as _, ViewAvailable, ViewUpdated, ViewWatched, WatchState, WatchTicket, Watched,
};
use aethereal_bloomery_stage::HeadRef;
use aethereal_bloomery_views::GitView;
use aethereal_data::{Plain, Str, text};
use aethereal_lattice::controls::{SegmentItem, SegmentItems};

/// Segment index for [`GitLinkPolicy::Refuse`].
const POLICY_SEGMENT_REFUSE: u32 = 0;

/// Segment index for [`GitLinkPolicy::Materialize`].
const POLICY_SEGMENT_MATERIALIZE: u32 = 1;

/// Segment index for [`GitLinkPolicy::Skip`].
const POLICY_SEGMENT_SKIP: u32 = 2;

/// Maximum extra branch heads surfaced as quick pills before the `Custom head…` choice.
const MAX_QUICK_HEAD_OPTIONS: usize = 6;

/// Ask context for `Watched<GitView>` inside `Settings`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.settings.git_watch_ask")]
pub struct SettingsGitWatchAsk(pub WatchTicket);

/// Ask context for `AwaitView` on `GitView` when `GitView` deploys after `Settings::begin`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.settings.git_await_view")]
pub struct SettingsGitAwaitView;

/// Reactive `GitView` watch + direct `GitBridge` live activity cache owned by [`Settings`].
#[derive(Debug, Default)]
pub struct GitSettingsState {
    pub watch: Watched<GitView>,
    pub activity: GitActivitySnapshot,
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

#[derive(Debug, Clone, PartialEq, Eq)]
struct GitHeadOption {
    selection: GitTargetSelection,
    label: Str,
}

/// Multi-remote editor state owned by [`Settings`].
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
    pub pending_open_head: PendingGitOpenHead,
}

/// Deferred editor open request waiting for initial `GitView` snapshot so we know whether to Edit or Add.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum PendingGitOpenHead {
    #[default]
    None,
    Waiting(Symbol),
}

impl GitRemoteEditor {
    /// Resets the form back to the configured remotes list and clears any local validation error.
    pub fn reset_to_list(&mut self) {
        self.mode = GitEditorMode::List;
        self.local_error = Str::empty();
        self.pending_open_head = PendingGitOpenHead::None;
    }

    /// Seeds form drafts from an existing [`GitRemoteSummary`] when editing it.
    pub fn seed_from_remote(&mut self, remote: &GitRemoteSummary) {
        self.url_draft = String::from(remote.url.as_str());
        self.branch_draft = String::from(remote.short_branch());
        self.secret_name_draft = remote.secret_name().map_or_else(String::new, String::from);
        self.author_name_draft = String::from(remote.author_name.as_str());
        self.author_email_draft = String::from(remote.author_email.as_str());
        self.link_policy = remote.link_policy;
        self.local_error = Str::empty();
    }

    /// Seeds sensible fresh defaults when adding a new Git remote.
    pub fn seed_fresh_defaults(&mut self) {
        self.url_draft.clear();
        self.branch_draft = String::from("main");
        self.secret_name_draft.clear();
        self.author_name_draft.clear();
        self.author_email_draft.clear();
        self.link_policy = GitLinkPolicy::Refuse;
        self.local_error = Str::empty();
    }

    /// Whether `message` for `head` was already dismissed by the user.
    #[must_use]
    pub fn is_error_dismissed(&self, head: Symbol, message: &str) -> bool {
        self.dismissed_errors.iter().any(|(h, dismissed)| *h == head && dismissed.as_str() == message)
    }

    /// Records that the user dismissed `message` for `head`.
    pub fn dismiss_error(&mut self, head: Symbol, message: Str) {
        if let Some((_, existing)) = self.dismissed_errors.iter_mut().find(|(h, _)| *h == head) {
            *existing = message;
        } else {
            self.dismissed_errors.push((head, message));
        }
    }

    /// Clears any dismissed error record for `head` when a new sync or configure begins.
    pub fn clear_dismissed_error(&mut self, head: Symbol) {
        self.dismissed_errors.retain(|(h, _)| *h != head);
    }
}

fn push_unique_head_option(options: &mut Vec<GitHeadOption>, head: Symbol, label: Str) {
    let exists = options
        .iter()
        .any(|existing| matches!(&existing.selection, GitTargetSelection::Known(known) if *known == head));
    if !exists {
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

impl Settings {
    /// Subscribes directly to `Watched<GitView>` (via `Reactors`) and `GitBridge` activity on startup.
    pub fn start_git_subscriptions(&mut self, turn: &mut Beginning<'_, Self>) -> Result<(), Fault> {
        if self.is_sandbox() {
            return Ok(());
        }
        if let Some(reactors) = self.services.reactors.target() {
            let _ = self.git.watch.watch_at(reactors, GitQuery::All, turn, SettingsGitWatchAsk)?;
        }
        if let Some(git_bridge) = self.services.git_bridge.target() {
            turn.to(git_bridge).send(&SubscribeGitActivity)?;
        }

        Ok(())
    }

    /// Applies an initial Git view request (`List`, `OpenForHead`, or `AddDefault`).
    pub fn apply_git_initial_view(&mut self, initial: SettingsGitInitialView) {
        match initial {
            SettingsGitInitialView::List => {
                self.git_editor.reset_to_list();
            }
            SettingsGitInitialView::AddDefault => {
                self.open_add_git_remote();
            }
            SettingsGitInitialView::OpenForHead(head) => {
                if let Some(remote) = self.git.remotes.iter().find(|item| item.head == head).cloned() {
                    self.git_editor.seed_from_remote(&remote);
                    self.git_editor.mode = GitEditorMode::Editing { head: remote.head };
                    self.git_editor.pending_open_head = PendingGitOpenHead::None;
                } else {
                    self.git_editor.seed_fresh_defaults();
                    self.git_editor.mode = GitEditorMode::Adding {
                        target: GitTargetSelection::Known(head),
                        custom_head_draft: String::new(),
                    };
                    self.git_editor.pending_open_head = PendingGitOpenHead::Waiting(head);
                }
            }
        }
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
        let Some(reactors) = self.services.reactors.target() else {
            return Ok(());
        };
        if self.git.watch.on_watched_at(reactors, ticket, answered, turn)? {
            if matches!(self.git.watch.state(), WatchState::NotDeployed | WatchState::Faulted) {
                let _ = turn.to(reactors).ask(&AwaitView { view: GitView::NAME }, &SettingsGitAwaitView);
                return Ok(());
            }
            self.rebuild_git_remotes();
        }
        Ok(())
    }

    /// Retries `Watched<GitView>` once `Reactors` confirms `GitView` has deployed.
    pub fn on_git_view_available(
        &mut self,
        answered: Answered<ViewAvailable>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        if !matches!(answered, Answered::Yes(ViewAvailable::Ready)) {
            return Ok(());
        }
        if let Some(reactors) = self.services.reactors.target() {
            let _ = self.git.watch.watch_at(reactors, GitQuery::All, turn, SettingsGitWatchAsk)?;
        }
        Ok(())
    }

    /// Processes a pushed 1-hop `ViewUpdated` notification for [`GitView`].
    pub fn on_git_view_updated(&mut self, updated: &ViewUpdated, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if self.is_sandbox() {
            return Ok(());
        }
        if self.git.watch.on_updated(updated, turn) {
            self.rebuild_git_remotes();
        }
        Ok(())
    }

    /// Processes a live [`GitActivitySnapshot`] pushed directly from `GitBridge`.
    pub fn on_git_activity(&mut self, snapshot: GitActivitySnapshot) {
        if self.is_sandbox() {
            return;
        }
        self.git.activity = snapshot;
        self.rebuild_git_remotes();
    }

    fn rebuild_git_remotes(&mut self) {
        if self.is_sandbox() {
            return;
        }
        let Some(GitAnswer::All { remotes }) = self.git.watch.value() else {
            self.git.remotes.clear();
            return;
        };
        let activity = &self.git.activity;
        self.git.remotes = remotes
            .iter()
            .map(|record| GitRemoteSummary::from_record(record, activity.get(record.config.head)))
            .collect();

        if let PendingGitOpenHead::Waiting(head) = self.git_editor.pending_open_head {
            self.git_editor.pending_open_head = PendingGitOpenHead::None;
            if let Some(remote) = self.git.remotes.iter().find(|item| item.head == head).cloned() {
                self.git_editor.seed_from_remote(&remote);
                self.git_editor.mode = GitEditorMode::Editing { head: remote.head };
            }
        }
    }

    fn dispatch_git_action(&mut self, action: GitAction, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if self.is_sandbox() {
            apply_sandbox_git_action(&mut self.git.remotes, &action);
            return Ok(());
        }
        if let Some(git_bridge) = self.services.git_bridge.target() {
            turn.to(git_bridge).send(&action)?;
        } else {
            apply_sandbox_git_action(&mut self.git.remotes, &action);
        }
        Ok(())
    }

    fn human_title_for_head(&self, head: Symbol) -> Str {
        let raw = head.as_str();
        let is_studio =
            raw == HeadRef::EngineMain.to_ref_name().as_str() || raw == HeadRef::EngineDeployed.to_ref_name().as_str();
        if is_studio {
            return Str::from_static("Void (Studio)");
        }
        for label in &self.stage_labels {
            if HeadRef::Project(label.project).to_ref_name().as_str() == raw {
                return label.title.clone();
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

        for stage in &self.stage_labels {
            if let Ok(project_sym) = HeadRef::Project(stage.project).to_symbol() {
                let label = text!("{} · {}", stage.title, project_sym.as_str());
                push_unique_head_option(&mut options, project_sym, label);
            }
        }

        if let Ok(active_branch_sym) = Symbol::parse(self.active_branch.as_str()) {
            let label = self.format_head_display_label(active_branch_sym);
            push_unique_head_option(&mut options, active_branch_sym, label);
        }

        if let GitEditorMode::Adding { target: GitTargetSelection::Known(selected_sym), .. } = self.git_editor.mode {
            let label = self.format_head_display_label(selected_sym);
            push_unique_head_option(&mut options, selected_sym, label);
        }

        for branch_sym in &self.known_branches {
            if options.len() >= MAX_QUICK_HEAD_OPTIONS {
                break;
            }
            let label = self.format_head_display_label(*branch_sym);
            push_unique_head_option(&mut options, *branch_sym, label);
        }

        options
            .push(GitHeadOption { selection: GitTargetSelection::Custom, label: Str::from_static("Custom head…") });

        options
    }

    fn default_add_git_target(&self) -> GitTargetSelection {
        let preferred = self
            .active_stage
            .project()
            .map_or_else(|| HeadRef::EngineMain.to_symbol().ok(), |project| HeadRef::Project(project).to_symbol().ok());
        if let Some(head) = preferred {
            let configured = self.git.remotes.iter().any(|remote| remote.head == head);
            if !configured {
                return GitTargetSelection::Known(head);
            }
        }
        for option in self.available_git_head_options() {
            if let GitTargetSelection::Known(head) = option.selection {
                let configured = self.git.remotes.iter().any(|remote| remote.head == head);
                if !configured {
                    return GitTargetSelection::Known(head);
                }
            }
        }
        preferred.map_or(GitTargetSelection::Custom, GitTargetSelection::Known)
    }
}

#[aethereal_ui::events]
impl Settings {
    /// Whether `Settings -> Git Remotes` is the active Settings tab.
    #[must_use]
    pub const fn is_settings_tab_git_remotes(&self) -> bool {
        matches!(self.tab, SettingsTab::GitRemotes)
    }

    /// Switches Settings to the `Git Remotes` tab.
    pub fn select_settings_tab_git_remotes(&mut self) {
        self.tab = SettingsTab::GitRemotes;
    }

    /// Whether any Git remote is configured across all projects and heads.
    #[must_use]
    pub fn has_any_git_remotes(&self) -> bool {
        !self.git.remotes.is_empty()
    }

    /// Quiet trailing count shown beside `Git Remotes` in the Settings navigation rail.
    #[must_use]
    pub fn settings_git_count_label(&self) -> Str {
        let count = self.git.remotes.len();
        if count == 0 {
            Str::empty()
        } else {
            text!("{count}")
        }
    }

    /// Whether the `Settings -> Git Remotes` pane is currently showing the Add/Edit form.
    #[must_use]
    pub fn settings_git_editor_open(&self) -> bool {
        !matches!(self.git_editor.mode, GitEditorMode::List)
    }

    /// Whether the `Settings -> Git Remotes` form is adding a new remote.
    #[must_use]
    pub fn settings_git_editor_is_adding(&self) -> bool {
        matches!(self.git_editor.mode, GitEditorMode::Adding { .. })
    }

    /// Whether the `Settings -> Git Remotes` form is editing an existing remote.
    #[must_use]
    pub fn settings_git_editor_is_editing(&self) -> bool {
        matches!(self.git_editor.mode, GitEditorMode::Editing { .. })
    }

    /// Whether the `Custom head…` target option is active inside the Add Git Remote form.
    #[must_use]
    pub fn settings_git_is_custom_head(&self) -> bool {
        matches!(self.git_editor.mode, GitEditorMode::Adding { target: GitTargetSelection::Custom, .. })
    }

    /// Heading above the Add / Edit Git Remote form.
    #[must_use]
    pub fn settings_git_editor_heading(&self) -> &'static str {
        match self.git_editor.mode {
            GitEditorMode::Editing { .. } => "Edit Git Remote",
            GitEditorMode::List | GitEditorMode::Adding { .. } => "Add Git Remote",
        }
    }

    /// Human-friendly label for the target head currently being edited.
    #[must_use]
    pub fn settings_git_editing_target_label(&self) -> Str {
        let editor: &GitRemoteEditor = &self.git_editor;
        match editor.mode {
            GitEditorMode::Editing { head } => self.format_head_display_label(head),
            GitEditorMode::List | GitEditorMode::Adding { .. } => Str::empty(),
        }
    }

    /// Draft text for the custom target head input when adding a remote for a custom branch head.
    #[must_use]
    pub fn settings_git_custom_head_draft(&self) -> String {
        let editor: &GitRemoteEditor = &self.git_editor;
        match &editor.mode {
            GitEditorMode::Adding { custom_head_draft, .. } => custom_head_draft.clone(),
            GitEditorMode::List | GitEditorMode::Editing { .. } => String::new(),
        }
    }

    /// Whether the Add / Edit Git Remote form currently has a local validation error to show.
    #[must_use]
    pub fn settings_git_has_form_error(&self) -> bool {
        !self.git_editor.local_error.is_empty()
    }

    /// Local validation error message displayed inside the Add / Edit Git Remote form.
    #[must_use]
    pub fn settings_git_form_error(&self) -> Str {
        self.git_editor.local_error.clone()
    }

    /// Plain-English 1-line explanation of the currently selected [`GitLinkPolicy`].
    #[must_use]
    pub fn git_link_policy_hint(&self) -> &'static str {
        match self.git_editor.link_policy {
            GitLinkPolicy::Refuse => "Block pushes when cross-branch links are present (safest default).",
            GitLinkPolicy::Materialize => "Flatten linked files into standalone copies inside the pushed commit.",
            GitLinkPolicy::Skip => "Omit cross-branch link entries when exporting commits to Git.",
        }
    }

    /// All configured Git remotes formatted as display cards for `Settings -> Git Remotes`.
    #[must_use]
    pub fn settings_git_remote_items(&self) -> Vec<GitRemoteCardItem> {
        self.git
            .remotes
            .iter()
            .enumerate()
            .map(|(index, remote)| {
                let raw_error = remote.last_error();
                let has_error = !raw_error.is_empty() && !self.git_editor.is_error_dismissed(remote.head, raw_error);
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
                GitRemoteCardItem {
                    index: u64::try_from(index).unwrap_or(0),
                    title: self.human_title_for_head(remote.head),
                    head_badge: Str::copy_str(remote.head.as_str()),
                    target_line: text!("{} · {}", remote.display_remote(), remote.short_branch()),
                    policy_label: Str::from_static(policy_badge_text(remote.link_policy)),
                    status_line: format_remote_status(remote),
                    pull_label,
                    push_label,
                    can_sync: !remote.is_busy(),
                    has_error,
                    error_detail: if has_error {
                        Str::copy_str(raw_error)
                    } else {
                        Str::empty()
                    },
                }
            })
            .collect()
    }

    /// Selectable target head pills shown when adding a new Git remote.
    #[must_use]
    pub fn settings_git_head_options(&self) -> Vec<GitHeadOptionItem> {
        let current = match &self.git_editor.mode {
            GitEditorMode::Adding { target, .. } => Some(target.clone()),
            GitEditorMode::List | GitEditorMode::Editing { .. } => None,
        };
        self.available_git_head_options()
            .into_iter()
            .enumerate()
            .map(|(index, option)| GitHeadOptionItem {
                index: u64::try_from(index).unwrap_or(0),
                selected: current.as_ref().is_some_and(|active| *active == option.selection),
                label: option.label,
            })
            .collect()
    }

    #[must_use]
    pub fn git_url_draft(&self) -> String {
        self.git_editor.url_draft.clone()
    }

    #[must_use]
    pub fn git_branch_draft(&self) -> String {
        self.git_editor.branch_draft.clone()
    }

    #[must_use]
    pub fn git_secret_draft(&self) -> String {
        self.git_editor.secret_name_draft.clone()
    }

    #[must_use]
    pub fn git_author_name_draft(&self) -> String {
        self.git_editor.author_name_draft.clone()
    }

    #[must_use]
    pub fn git_author_email_draft(&self) -> String {
        self.git_editor.author_email_draft.clone()
    }

    #[must_use]
    pub fn git_link_policy_selected(&self) -> u32 {
        match self.git_editor.link_policy {
            GitLinkPolicy::Refuse => POLICY_SEGMENT_REFUSE,
            GitLinkPolicy::Materialize => POLICY_SEGMENT_MATERIALIZE,
            GitLinkPolicy::Skip => POLICY_SEGMENT_SKIP,
        }
    }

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

    pub fn open_add_git_remote(&mut self) {
        let target = self.default_add_git_target();
        self.git_editor.seed_fresh_defaults();
        self.git_editor.mode = GitEditorMode::Adding { target, custom_head_draft: String::new() };
        self.git_editor.pending_open_head = PendingGitOpenHead::None;
    }

    pub fn edit_git_remote(&mut self, index: u64) {
        let Ok(idx) = usize::try_from(index) else {
            return;
        };
        let Some(remote) = self.git.remotes.get(idx).cloned() else {
            return;
        };
        self.git_editor.seed_from_remote(&remote);
        self.git_editor.mode = GitEditorMode::Editing { head: remote.head };
        self.git_editor.pending_open_head = PendingGitOpenHead::None;
    }

    pub fn select_git_target_head(&mut self, index: u64) {
        let Ok(idx) = usize::try_from(index) else {
            return;
        };
        let options = self.available_git_head_options();
        let Some(chosen) = options.get(idx) else {
            return;
        };
        let selection = chosen.selection.clone();
        let editor: &mut GitRemoteEditor = &mut self.git_editor;
        if let GitEditorMode::Adding { target, .. } = &mut editor.mode {
            *target = selection;
            editor.local_error = Str::empty();
        }
    }

    #[allow(clippy::needless_pass_by_value, reason = "aethereal_ui::events passes owned String payload")]
    pub fn typed_git_custom_head(&mut self, value: String) {
        let editor: &mut GitRemoteEditor = &mut self.git_editor;
        if let GitEditorMode::Adding { custom_head_draft, .. } = &mut editor.mode {
            *custom_head_draft = value;
        }
    }

    #[allow(clippy::needless_pass_by_value, reason = "aethereal_ui::events passes owned String payload")]
    pub fn typed_git_url(&mut self, value: String) {
        self.git_editor.url_draft = value;
    }

    #[allow(clippy::needless_pass_by_value, reason = "aethereal_ui::events passes owned String payload")]
    pub fn typed_git_branch(&mut self, value: String) {
        self.git_editor.branch_draft = value;
    }

    #[allow(clippy::needless_pass_by_value, reason = "aethereal_ui::events passes owned String payload")]
    pub fn typed_git_secret(&mut self, value: String) {
        self.git_editor.secret_name_draft = value;
    }

    #[allow(clippy::needless_pass_by_value, reason = "aethereal_ui::events passes owned String payload")]
    pub fn typed_git_author_name(&mut self, value: String) {
        self.git_editor.author_name_draft = value;
    }

    #[allow(clippy::needless_pass_by_value, reason = "aethereal_ui::events passes owned String payload")]
    pub fn typed_git_author_email(&mut self, value: String) {
        self.git_editor.author_email_draft = value;
    }

    pub fn close_git_config(&mut self) {
        self.git_editor.reset_to_list();
    }

    pub fn dismiss_git_form_error(&mut self) {
        self.git_editor.local_error = Str::empty();
    }

    pub fn dismiss_git_remote_error(&mut self, index: u64) {
        let Ok(idx) = usize::try_from(index) else {
            return;
        };
        if let Some(remote) = self.git.remotes.get(idx) {
            let head = remote.head;
            let message = Str::copy_str(remote.last_error());
            self.git_editor.dismiss_error(head, message);
        }
    }

    pub fn select_git_link_policy(&mut self, id: u32) {
        self.git_editor.link_policy = match id {
            POLICY_SEGMENT_MATERIALIZE => GitLinkPolicy::Materialize,
            POLICY_SEGMENT_SKIP => GitLinkPolicy::Skip,
            _ => GitLinkPolicy::Refuse,
        };
    }

    pub fn save_git_config(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let editor: &GitRemoteEditor = &self.git_editor;
        let head = match &editor.mode {
            GitEditorMode::List => return Ok(()),
            GitEditorMode::Editing { head } => *head,
            GitEditorMode::Adding { target, custom_head_draft } => match target {
                GitTargetSelection::Known(sym) => *sym,
                GitTargetSelection::Custom => {
                    let trimmed = custom_head_draft.trim();
                    match Symbol::parse(trimmed) {
                        Ok(sym) => sym,
                        Err(_) => {
                            self.git_editor.local_error = Str::from_static(
                                "Enter a valid target head symbol (for example `engine/main` or `project/1`).",
                            );
                            return Ok(());
                        }
                    }
                }
            },
        };
        let secret_trimmed = self.git_editor.secret_name_draft.trim();
        let secret_name = (!secret_trimmed.is_empty()).then(|| Str::copy_str(secret_trimmed));
        let candidate = GitRemoteConfig {
            head,
            url: Str::copy_str(self.git_editor.url_draft.as_str()),
            remote_branch: Str::copy_str(self.git_editor.branch_draft.as_str()),
            secret_name,
            author_name: Str::copy_str(self.git_editor.author_name_draft.as_str()),
            author_email: Str::copy_str(self.git_editor.author_email_draft.as_str()),
            link_policy: self.git_editor.link_policy,
        };
        match validate_remote_config(&candidate) {
            Ok(valid) => {
                self.git_editor.clear_dismissed_error(head);
                self.git_editor.reset_to_list();
                self.dispatch_git_action(GitAction::Configure(valid), turn)
            }
            Err(reason) => {
                self.git_editor.local_error = reason;
                Ok(())
            }
        }
    }

    pub fn pull_git_remote(&mut self, turn: &mut Turn<'_, Self>, index: u64) -> Result<(), Fault> {
        let Ok(idx) = usize::try_from(index) else {
            return Ok(());
        };
        let Some(remote) = self.git.remotes.get(idx) else {
            return Ok(());
        };
        if remote.is_busy() {
            return Ok(());
        }
        let head = remote.head;
        self.git_editor.clear_dismissed_error(head);
        self.dispatch_git_action(GitAction::Pull { head, fast_forward_only: false }, turn)
    }

    pub fn push_git_remote(&mut self, turn: &mut Turn<'_, Self>, index: u64) -> Result<(), Fault> {
        let Ok(idx) = usize::try_from(index) else {
            return Ok(());
        };
        let Some(remote) = self.git.remotes.get(idx) else {
            return Ok(());
        };
        if remote.is_busy() {
            return Ok(());
        }
        let head = remote.head;
        self.git_editor.clear_dismissed_error(head);
        self.dispatch_git_action(GitAction::Push { head, force: false }, turn)
    }

    pub fn remove_git_remote(&mut self, turn: &mut Turn<'_, Self>, index: u64) -> Result<(), Fault> {
        let Ok(idx) = usize::try_from(index) else {
            return Ok(());
        };
        let Some(remote) = self.git.remotes.get(idx) else {
            return Ok(());
        };
        if remote.is_busy() {
            return Ok(());
        }
        let head = remote.head;
        self.git_editor.clear_dismissed_error(head);
        if matches!(self.git_editor.mode, GitEditorMode::Editing { head: editing } if editing == head) {
            self.git_editor.reset_to_list();
        }
        self.dispatch_git_action(GitAction::Remove { head }, turn)
    }
}
