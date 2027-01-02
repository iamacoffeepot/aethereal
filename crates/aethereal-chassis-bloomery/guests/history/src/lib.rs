//! Standalone hot-reloadable History Timeline, Commit Diff Inspector, and Agent History `child { ... }` UI actor
//! for Bloomery (ADR-0054, ADR-0056, ADR-0059).
//!
//! Watches `BranchView`, `BuildView`, and `AgentView` directly via `Reactors` and reads commits, Merkle trees, and
//! file blobs directly from `Journal::ReadArtifact` with zero shadow state in `Desk`.

#![forbid(unsafe_code)]

mod diff;
mod state;
mod styles;
#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests;
mod view;

pub use diff::{
    BlobSlot, CommitFileChange, DiffLineRow, FileChangeKind, MAX_DIFF_PREVIEW_LINES, TreeDiffWalk, TreeSlot,
    compute_text_diff, short_digest, walk_tree_diff,
};
pub use state::{
    AgentHistoryFilter, BranchTabItem, CachedBlobText, ChangedFileRow, CommitTimelineRow, HistoryAgentRow,
    HistoryArtifactRead, HistoryAwaitView, HistoryMode, HistoryPanelCache, HistoryWatch, SelectedCommitState,
    SelectedFileState, TreeBuildBadge, build_history_agent_rows,
};
pub use view::HistoryPanelNode;

use aethereal_actor::{Answered, Anywhere, Beginning, Fault, Portability, ProtocolRef, Turn, Upgrades, actor, path};
use aethereal_bloomery_agent::AgentId;
use aethereal_bloomery_desk_ui::review::DiffLineKind;
use aethereal_bloomery_desk_ui::styles::WorkbenchTheme;
use aethereal_bloomery_journal::{ArtifactRead, Blob, Journal, ReadArtifact};
use aethereal_bloomery_reactor::{AwaitView, Reactors, View as _, ViewAvailable, ViewUpdated, ViewWatched, WatchState};
use aethereal_bloomery_stage::{
    HistoryPanelCommand, HistoryPanelConfig, HistoryPanelEvent, HistoryPanelHost, PanelTheme,
};
use aethereal_bloomery_tree::{Commit, Tree};
use aethereal_bloomery_views::{
    AgentAnswer, AgentQuery, AgentRosterSnapshot, AgentView, BranchHead, BranchQuery, BranchSnapshot, BranchView,
    BuildQuery, BuildSnapshot, BuildView,
};
use aethereal_data::{Bound, Budget, Digest, Ephemeral, Str, from_bytes, text};
use aethereal_render::pass::Interface;
use aethereal_ui::prelude::*;
use state::{
    commit_meta, commit_subject, file_change_colour, parent_tree_slot, short_commit_ref, summarize_builds,
    workbench_theme,
};

/// Maximum number of commits walked along a branch's first-parent chain in one pass.
const MAX_WALKED_COMMITS: usize = 64;

/// Maximum UTF-8 blob size rendered inline inside the commit diff inspector (`512 KiB`).
const MAX_INLINE_DIFF_BLOB_BYTES: usize = 512 * 1024;

/// Standalone History Stage UI actor embedded by `Desk` via `child { ... }`.
#[derive(Bound, Portability, Upgrades)]
#[kind(name = "bloomery.history.panel")]
pub struct HistoryPanel {
    #[upgrade(required)]
    pub ui: Screen,
    pub theme: PanelTheme,
    pub mode: HistoryMode,
    pub selected_branch: Str,
    pub agent_filter: AgentHistoryFilter,
    pub agent_search: Str,
    #[upgrade(required)]
    pub host: ProtocolRef<HistoryPanelHost>,
    pub cache: Ephemeral<HistoryPanelCache>,
}

/// Pre-compiled `wasm32-unknown-unknown` guest module containing [`HistoryPanel`].
#[cfg(all(feature = "bundled", not(target_arch = "wasm32")))]
#[must_use]
pub const fn wasm() -> &'static [u8] {
    include_bytes!(env!("AETHEREAL_BLOOMERY_HISTORY_WASM"))
}

impl Controls for HistoryPanel {}

impl HistoryPanel {
    /// Active [`WorkbenchTheme`] palette derived from the panel's synced [`PanelTheme`].
    #[must_use]
    pub const fn theme(&self) -> WorkbenchTheme {
        workbench_theme(self.theme)
    }

    /// Whether the Commit Timeline & Diff Inspector tab is active.
    #[must_use]
    pub const fn is_commits_mode(&self) -> bool {
        matches!(self.mode, HistoryMode::Commits)
    }

    /// Whether the Agent History Browser tab is active.
    #[must_use]
    pub const fn is_agents_mode(&self) -> bool {
        matches!(self.mode, HistoryMode::Agents)
    }

    /// Subtitle displayed beneath the History title.
    #[must_use]
    pub const fn header_subtitle(&self) -> &'static str {
        match self.mode {
            HistoryMode::Commits => "Branch commit timeline and Merkle tree diffs read directly from Journal",
            HistoryMode::Agents => "Past and archived agents · transcripts are read-only",
        }
    }

    /// Concise build summary from `BuildView` shown in the header.
    #[must_use]
    pub fn build_status_label(&self) -> Str {
        if self.cache.build_status_label.is_empty() {
            Str::from_static("Builds idle")
        } else {
            self.cache.build_status_label.clone()
        }
    }

    /// Branch pills populated directly from `BranchView`.
    #[must_use]
    pub fn branch_tab_items(&self) -> Vec<BranchTabItem> {
        self.cache
            .branches
            .iter()
            .enumerate()
            .map(|(index, head)| {
                let label = Str::copy_str(head.head.as_str());
                BranchTabItem {
                    id: u64::try_from(index).unwrap_or(0),
                    active: self.selected_branch.as_str() == head.head.as_str(),
                    label,
                }
            })
            .collect()
    }

    /// Commit count label shown at the right edge of the branch toolbar.
    #[must_use]
    pub fn commit_count_label(&self) -> Str {
        let count = self.cache.commit_chain.len();
        if count == 1 {
            Str::from_static("1 commit")
        } else {
            text!("{count} commits")
        }
    }

    /// Commit rows walked along the active branch head.
    #[must_use]
    pub fn commit_timeline_rows(&self) -> Vec<CommitTimelineRow> {
        let selected_digest = match self.cache.selected_commit {
            SelectedCommitState::None => None,
            SelectedCommitState::Commit(digest) => Some(digest),
        };
        self.cache
            .commit_chain
            .iter()
            .enumerate()
            .filter_map(|(index, digest)| {
                let commit = self.cache.commits.get(digest)?;
                let build_badge = self
                    .cache
                    .builds_by_tree
                    .get(&commit.tree.digest())
                    .map_or_else(Str::empty, |badge| badge.label.clone());
                Some(CommitTimelineRow {
                    id: u64::try_from(index).unwrap_or(0),
                    digest: *digest,
                    short_hash: short_digest(*digest),
                    subject: commit_subject(commit),
                    meta: commit_meta(commit),
                    build_badge,
                    selected: selected_digest == Some(*digest),
                })
            })
            .collect()
    }

    /// Whether no commits have loaded yet for the active branch.
    #[must_use]
    pub fn commit_rows_empty(&self) -> bool {
        self.commit_timeline_rows().is_empty()
    }

    /// Currently inspected [`Commit`] when decoded.
    #[must_use]
    pub fn selected_commit(&self) -> Option<(Digest, &Commit)> {
        let SelectedCommitState::Commit(digest) = self.cache.selected_commit else {
            return None;
        };
        self.cache.commits.get(&digest).map(|commit| (digest, commit))
    }

    /// Subject heading for the selected commit in the diff pane.
    #[must_use]
    pub fn selected_commit_subject(&self) -> Str {
        self.selected_commit().map_or_else(|| Str::from_static("Select a commit"), |(_, commit)| commit_subject(commit))
    }

    /// Metadata subtitle for the selected commit (`hash · author · parent · N files changed`).
    #[must_use]
    pub fn selected_commit_meta(&self) -> Str {
        let Some((digest, commit)) = self.selected_commit() else {
            return Str::from_static("Choose a branch commit on the left to inspect its tree diff.");
        };
        let hash = short_digest(digest);
        let parent_bit = commit
            .parents
            .first()
            .map_or_else(|| Str::from_static("root"), |parent| text!("parent {}", short_commit_ref(*parent)));
        let files = self.cache.commit_changes.len();
        text!("{hash} · {} · {parent_bit} · {files} files changed", commit_meta(commit).as_str())
    }

    /// Changed files discovered by diffing the selected commit's Merkle tree against its parent.
    #[must_use]
    pub fn changed_file_rows(&self) -> Vec<ChangedFileRow> {
        let selected_path = match &self.cache.selected_file {
            SelectedFileState::None => "",
            SelectedFileState::Path(path) => path.as_str(),
        };
        let theme = self.theme();
        self.cache
            .commit_changes
            .iter()
            .enumerate()
            .map(|(index, change)| ChangedFileRow {
                id: u64::try_from(index).unwrap_or(0),
                path: change.path.clone(),
                badge: Str::from_static(change.kind.badge()),
                badge_colour: file_change_colour(change.kind, theme),
                selected: selected_path == change.path.as_str(),
            })
            .collect()
    }

    /// Whether the selected commit has any changed files.
    #[must_use]
    pub fn has_changed_files(&self) -> bool {
        !self.cache.commit_changes.is_empty()
    }

    /// Rendered diff lines for the currently selected changed file.
    #[must_use]
    pub fn diff_line_rows(&self) -> Vec<DiffLineRow> {
        self.cache.diff_lines.clone()
    }

    /// Whether no diff lines are currently available to render.
    #[must_use]
    pub fn diff_lines_empty(&self) -> bool {
        self.cache.diff_lines.is_empty()
    }

    /// Empty-state text shown inside the commit diff viewport.
    #[must_use]
    pub fn diff_empty_label(&self) -> &'static str {
        if self.selected_commit().is_none() {
            "Select a commit to inspect its changed files and unified diff."
        } else if self.cache.commit_changes.is_empty() {
            "Loading Merkle tree diff from Journal (or commit has no tree changes)…"
        } else {
            "Loading file diff from Journal…"
        }
    }

    /// Whether agent history filter `All` is active.
    #[must_use]
    pub const fn agent_filter_is_all(&self) -> bool {
        matches!(self.agent_filter, AgentHistoryFilter::All)
    }

    /// Whether agent history filter `Recent` is active.
    #[must_use]
    pub const fn agent_filter_is_recent(&self) -> bool {
        matches!(self.agent_filter, AgentHistoryFilter::Recent)
    }

    /// Whether agent history filter `Archived` is active.
    #[must_use]
    pub const fn agent_filter_is_archived(&self) -> bool {
        matches!(self.agent_filter, AgentHistoryFilter::Archived)
    }

    /// Current agent search text for `TextInput`.
    #[must_use]
    pub fn agent_search_string(&self) -> String {
        String::from(self.agent_search.as_str())
    }

    /// Whether the agent search input is empty.
    #[must_use]
    pub fn agent_search_is_empty(&self) -> bool {
        self.agent_search.is_empty()
    }

    /// Filtered `Recent` and `Archived` agents from `AgentView`.
    #[must_use]
    pub fn history_agent_rows(&self) -> Vec<HistoryAgentRow> {
        build_history_agent_rows(&self.cache.agents, self.agent_filter, self.agent_search.as_str(), self.theme())
    }

    /// Whether no agent history rows match the active filter and search query.
    #[must_use]
    pub fn agent_rows_empty(&self) -> bool {
        self.history_agent_rows().is_empty()
    }

    /// Empty-state text shown in the Agent History browser.
    #[must_use]
    pub fn agent_empty_label(&self) -> &'static str {
        if self.agent_search.as_str().trim().is_empty() {
            match self.agent_filter {
                AgentHistoryFilter::All => "No recent or archived agents yet.",
                AgentHistoryFilter::Recent => "No recent inactive agents.",
                AgentHistoryFilter::Archived => "No archived agents.",
            }
        } else {
            "No agents match this search."
        }
    }

    /// Active [`BranchHead`] matching `self.selected_branch`.
    #[must_use]
    pub fn active_branch_head(&self) -> Option<BranchHead> {
        self.cache.branches.iter().find(|head| head.head.as_str() == self.selected_branch.as_str()).copied()
    }

    /// Applies a [`BranchSnapshot`] from `BranchView` and starts walking its commit chain directly via `Journal`.
    pub fn apply_branch_snapshot(&mut self, snapshot: &BranchSnapshot, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.cache.branches.clone_from(&snapshot.heads);
        let has_current = self.cache.branches.iter().any(|head| head.head.as_str() == self.selected_branch.as_str());
        if !has_current {
            if let Some(main) = self.cache.branches.iter().find(|head| head.head.as_str() == "engine/main") {
                self.selected_branch = Str::copy_str(main.head.as_str());
            } else if let Some(first) = self.cache.branches.first() {
                self.selected_branch = Str::copy_str(first.head.as_str());
            }
        }
        self.refresh_commit_chain(turn)
    }

    /// Applies a [`BuildSnapshot`] from `BuildView` into the commit badge lookup table.
    pub fn apply_build_snapshot(&mut self, snapshot: &BuildSnapshot) {
        let (map, label) = summarize_builds(snapshot);
        self.cache.builds_by_tree = map;
        self.cache.build_status_label = label;
    }

    /// Requests one uncached commit artifact from `Journal::ReadArtifact`.
    fn request_commit_read(&mut self, digest: Digest, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if self.cache.commits.contains_key(&digest) || !self.cache.in_flight_reads.insert(digest) {
            return Ok(());
        }
        turn.to(path::<Journal>(())).ask(&ReadArtifact { digest }, &HistoryArtifactRead::Commit { digest })?;
        Ok(())
    }

    /// Requests one uncached Merkle tree artifact from `Journal::ReadArtifact`.
    fn request_tree_read(&mut self, digest: Digest, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if self.cache.trees.contains_key(&digest) || !self.cache.in_flight_reads.insert(digest) {
            return Ok(());
        }
        turn.to(path::<Journal>(())).ask(&ReadArtifact { digest }, &HistoryArtifactRead::Tree { digest })?;
        Ok(())
    }

    /// Requests one uncached file blob artifact from `Journal::ReadArtifact`.
    fn request_blob_read(&mut self, digest: Digest, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if self.cache.blobs.contains_key(&digest) || !self.cache.in_flight_reads.insert(digest) {
            return Ok(());
        }
        turn.to(path::<Journal>(())).ask(&ReadArtifact { digest }, &HistoryArtifactRead::Blob { digest })?;
        Ok(())
    }

    /// Rebuilds the walked commit chain from `active_branch_head()` and fetches the next uncached parent commit.
    fn refresh_commit_chain(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.cache.commit_chain.clear();
        let Some(head) = self.active_branch_head() else {
            return Ok(());
        };
        let mut cursor = head.commit.digest();
        for _ in 0..MAX_WALKED_COMMITS {
            if self.cache.commit_chain.contains(&cursor) {
                break;
            }
            let Some(commit) = self.cache.commits.get(&cursor).cloned() else {
                self.request_commit_read(cursor, turn)?;
                break;
            };
            self.cache.commit_chain.push(cursor);
            let Some(parent) = commit.parents.first() else {
                break;
            };
            cursor = parent.digest();
        }

        let selection_valid = match self.cache.selected_commit {
            SelectedCommitState::None => false,
            SelectedCommitState::Commit(digest) => self.cache.commit_chain.contains(&digest),
        };
        if !selection_valid {
            if let Some(first) = self.cache.commit_chain.first().copied() {
                self.cache.selected_commit = SelectedCommitState::Commit(first);
                self.cache.selected_file = SelectedFileState::None;
            } else {
                self.cache.selected_commit = SelectedCommitState::None;
                self.cache.selected_file = SelectedFileState::None;
                self.cache.commit_changes.clear();
                self.cache.diff_lines.clear();
            }
        }
        self.refresh_selected_commit_diff(turn)
    }

    /// Walks the selected commit's tree against its first parent tree, fetching any missing trees or blobs from `Journal`.
    fn refresh_selected_commit_diff(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let SelectedCommitState::Commit(digest) = self.cache.selected_commit else {
            self.cache.commit_changes.clear();
            self.cache.diff_lines.clear();
            return Ok(());
        };
        let Some(commit) = self.cache.commits.get(&digest).cloned() else {
            self.request_commit_read(digest, turn)?;
            return Ok(());
        };
        let (parent_tree, missing_parent_commit) = parent_tree_slot(&commit, &self.cache.commits);
        if let Some(parent_digest) = missing_parent_commit {
            self.request_commit_read(parent_digest, turn)?;
            return Ok(());
        }
        let walk = walk_tree_diff(&self.cache.trees, parent_tree, TreeSlot::Ref(commit.tree));
        for missing_tree in walk.missing_trees {
            self.request_tree_read(missing_tree, turn)?;
        }
        self.cache.commit_changes = walk.changes;
        let selected_exists = match &self.cache.selected_file {
            SelectedFileState::None => false,
            SelectedFileState::Path(path) => self.cache.commit_changes.iter().any(|change| change.path == *path),
        };
        if !selected_exists {
            if let Some(first) = self.cache.commit_changes.first() {
                self.cache.selected_file = SelectedFileState::Path(first.path.clone());
            } else {
                self.cache.selected_file = SelectedFileState::None;
                self.cache.diff_lines.clear();
                return Ok(());
            }
        }
        self.refresh_selected_file_diff(turn)
    }

    /// Computes unified diff lines for the selected changed file, requesting missing blobs from `Journal` if needed.
    fn refresh_selected_file_diff(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let SelectedFileState::Path(selected_path) = &self.cache.selected_file else {
            self.cache.diff_lines.clear();
            return Ok(());
        };
        let Some(change) = self.cache.commit_changes.iter().find(|item| item.path == *selected_path).cloned() else {
            self.cache.diff_lines.clear();
            return Ok(());
        };

        let mut waiting = false;
        let before_text = match change.before {
            BlobSlot::Absent => Some(CachedBlobText::Utf8(Str::empty())),
            BlobSlot::Ref(blob_ref) => match self.cache.blobs.get(&blob_ref.digest()).cloned() {
                Some(cached) => Some(cached),
                None => {
                    self.request_blob_read(blob_ref.digest(), turn)?;
                    waiting = true;
                    None
                }
            },
        };
        let after_text = match change.after {
            BlobSlot::Absent => Some(CachedBlobText::Utf8(Str::empty())),
            BlobSlot::Ref(blob_ref) => match self.cache.blobs.get(&blob_ref.digest()).cloned() {
                Some(cached) => Some(cached),
                None => {
                    self.request_blob_read(blob_ref.digest(), turn)?;
                    waiting = true;
                    None
                }
            },
        };
        if waiting {
            self.cache.diff_lines.clear();
            return Ok(());
        }

        match (before_text, after_text) {
            (Some(CachedBlobText::Utf8(before)), Some(CachedBlobText::Utf8(after))) => {
                self.cache.diff_lines = compute_text_diff(before.as_str(), after.as_str(), MAX_DIFF_PREVIEW_LINES);
            }
            (Some(CachedBlobText::Binary { byte_count }), _) | (_, Some(CachedBlobText::Binary { byte_count })) => {
                self.cache.diff_lines = vec![DiffLineRow {
                    id: 1,
                    kind: DiffLineKind::Hunk,
                    gutter: Str::from_static(" binary "),
                    body: text!("Binary or oversized file ({byte_count} bytes)"),
                }];
            }
            _ => {
                self.cache.diff_lines.clear();
            }
        }
        Ok(())
    }

    /// Applies the latest `Watched<BranchView>` snapshot.
    fn apply_branch_watch(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if let Some(snapshot) = self.cache.branch_watch.value().cloned() {
            self.apply_branch_snapshot(&snapshot, turn)?;
        }
        Ok(())
    }

    /// Applies the latest `Watched<BuildView>` snapshot.
    fn apply_build_watch(&mut self) {
        if let Some(snapshot) = self.cache.build_watch.value().cloned() {
            self.apply_build_snapshot(&snapshot);
        }
    }

    /// Applies the latest `Watched<AgentView>` snapshot.
    fn apply_agent_watch(&mut self) {
        let cache = &mut *self.cache;
        if let Some(AgentAnswer::Roster(roster)) = cache.agent_watch.value() {
            cache.agents.clone_from(&roster.agents);
        }
    }
}

#[aethereal_ui::events]
impl HistoryPanel {
    pub fn set_mode_commits(&mut self) {
        self.mode = HistoryMode::Commits;
    }

    pub fn set_mode_agents(&mut self) {
        self.mode = HistoryMode::Agents;
    }

    pub fn select_branch_index(&mut self, turn: &mut Turn<'_, Self>, index: u64) -> Result<(), Fault> {
        let idx = usize::try_from(index).unwrap_or(usize::MAX);
        let Some(head) = self.cache.branches.get(idx).copied() else {
            return Ok(());
        };
        self.selected_branch = Str::copy_str(head.head.as_str());
        self.cache.selected_commit = SelectedCommitState::None;
        self.cache.selected_file = SelectedFileState::None;
        self.refresh_commit_chain(turn)
    }

    pub fn select_commit_index(&mut self, turn: &mut Turn<'_, Self>, index: u64) -> Result<(), Fault> {
        let idx = usize::try_from(index).unwrap_or(usize::MAX);
        let Some(digest) = self.cache.commit_chain.get(idx).copied() else {
            return Ok(());
        };
        self.cache.selected_commit = SelectedCommitState::Commit(digest);
        self.cache.selected_file = SelectedFileState::None;
        self.refresh_selected_commit_diff(turn)
    }

    pub fn select_changed_file_index(&mut self, turn: &mut Turn<'_, Self>, index: u64) -> Result<(), Fault> {
        let idx = usize::try_from(index).unwrap_or(usize::MAX);
        let Some(change) = self.cache.commit_changes.get(idx) else {
            return Ok(());
        };
        self.cache.selected_file = SelectedFileState::Path(change.path.clone());
        self.refresh_selected_file_diff(turn)
    }

    pub fn set_agent_filter_all(&mut self) {
        self.agent_filter = AgentHistoryFilter::All;
    }

    pub fn set_agent_filter_recent(&mut self) {
        self.agent_filter = AgentHistoryFilter::Recent;
    }

    pub fn set_agent_filter_archived(&mut self) {
        self.agent_filter = AgentHistoryFilter::Archived;
    }

    #[allow(clippy::needless_pass_by_value, reason = "aethereal_ui::events passes owned String payload")]
    pub fn typed_agent_search(&mut self, value: String) {
        self.agent_search = Str::from_owned(value);
    }

    pub fn open_history_agent(&mut self, turn: &mut Turn<'_, Self>, raw_agent_id: u64) -> Result<(), Fault> {
        let agent_id = AgentId::new(u32::try_from(raw_agent_id).unwrap_or(0));
        turn.to(self.host).send(&HistoryPanelEvent::OpenAgentInDock { agent_id })?;
        Ok(())
    }

    pub fn archive_history_agent(&mut self, turn: &mut Turn<'_, Self>, raw_agent_id: u64) -> Result<(), Fault> {
        let agent_id = AgentId::new(u32::try_from(raw_agent_id).unwrap_or(0));
        turn.to(self.host).send(&HistoryPanelEvent::ArchiveAgent { agent_id })?;
        Ok(())
    }

    pub fn delete_history_agent(&mut self, turn: &mut Turn<'_, Self>, raw_agent_id: u64) -> Result<(), Fault> {
        let agent_id = AgentId::new(u32::try_from(raw_agent_id).unwrap_or(0));
        turn.to(self.host).send(&HistoryPanelEvent::DeleteAgent { agent_id })?;
        Ok(())
    }
}

#[actor(
    parent = Anywhere,
    key = u64,
    depends(Journal, Reactors),
    with(aethereal_ui::screen)
)]
impl HistoryPanel {
    fn begin(config: HistoryPanelConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        let target = Target::of::<Interface>(config.pin.frame);
        let ui = Screen::begin(target, config.pin.viewport, turn)?;
        let mut cache = Ephemeral::new(HistoryPanelCache::default());
        let _ = cache.branch_watch.watch(BranchQuery::All, turn, HistoryWatch::Branches)?;
        let _ = cache.build_watch.watch(BuildQuery::Overview { recent: 16 }, turn, HistoryWatch::Builds)?;
        let _ = cache.agent_watch.watch(
            AgentQuery::Roster { active_lru_cap: 16, include_deleted: false },
            turn,
            HistoryWatch::Agents,
        )?;
        let selected_branch = if config.initial_branch.is_empty() {
            Str::from_static("engine/main")
        } else {
            config.initial_branch
        };

        Ok(Self {
            ui,
            theme: config.theme,
            mode: HistoryMode::Commits,
            selected_branch,
            agent_filter: AgentHistoryFilter::All,
            agent_search: Str::empty(),
            host: config.host,
            cache,
        })
    }

    #[tell]
    fn command(&mut self, command: HistoryPanelCommand, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        match command {
            HistoryPanelCommand::SetTheme { theme } => {
                self.theme = theme;
            }
            HistoryPanelCommand::SetUiScale { scale } => {
                self.ui.set_ui_scale(scale);
            }
            HistoryPanelCommand::FocusBranch { branch } => {
                if !branch.is_empty() {
                    self.selected_branch = branch;
                    self.mode = HistoryMode::Commits;
                    self.cache.selected_commit = SelectedCommitState::None;
                    self.cache.selected_file = SelectedFileState::None;
                    self.refresh_commit_chain(turn)?;
                }
            }
            HistoryPanelCommand::Close => {
                turn.close();
            }
        }
        Ok(())
    }

    #[answer]
    fn view_watched(
        &mut self,
        (answered, watch): (Answered<ViewWatched>, HistoryWatch),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        match watch {
            HistoryWatch::Branches(ticket) => {
                if self.cache.branch_watch.on_watched(ticket, answered, turn)? {
                    if matches!(self.cache.branch_watch.state(), WatchState::NotDeployed | WatchState::Faulted) {
                        let _ = turn
                            .to(path::<Reactors>(()))
                            .ask(&AwaitView { view: BranchView::NAME }, &HistoryAwaitView::Branches);
                    } else {
                        self.apply_branch_watch(turn)?;
                    }
                }
            }
            HistoryWatch::Builds(ticket) => {
                if self.cache.build_watch.on_watched(ticket, answered, turn)? {
                    if matches!(self.cache.build_watch.state(), WatchState::NotDeployed | WatchState::Faulted) {
                        let _ = turn
                            .to(path::<Reactors>(()))
                            .ask(&AwaitView { view: BuildView::NAME }, &HistoryAwaitView::Builds);
                    } else {
                        self.apply_build_watch();
                    }
                }
            }
            HistoryWatch::Agents(ticket) => {
                if self.cache.agent_watch.on_watched(ticket, answered, turn)? {
                    if matches!(self.cache.agent_watch.state(), WatchState::NotDeployed | WatchState::Faulted) {
                        let _ = turn
                            .to(path::<Reactors>(()))
                            .ask(&AwaitView { view: AgentView::NAME }, &HistoryAwaitView::Agents);
                    } else {
                        self.apply_agent_watch();
                    }
                }
            }
        }
        Ok(())
    }

    #[answer]
    fn view_available(
        &mut self,
        (answered, which): (Answered<ViewAvailable>, HistoryAwaitView),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        if !matches!(answered, Answered::Yes(ViewAvailable::Ready)) {
            return Ok(());
        }
        match which {
            HistoryAwaitView::Branches => {
                let _ = self.cache.branch_watch.watch(BranchQuery::All, turn, HistoryWatch::Branches)?;
            }
            HistoryAwaitView::Builds => {
                let _ =
                    self.cache.build_watch.watch(BuildQuery::Overview { recent: 16 }, turn, HistoryWatch::Builds)?;
            }
            HistoryAwaitView::Agents => {
                let _ = self.cache.agent_watch.watch(
                    AgentQuery::Roster { active_lru_cap: 16, include_deleted: false },
                    turn,
                    HistoryWatch::Agents,
                )?;
            }
        }
        Ok(())
    }

    #[tell]
    fn branches_pushed(&mut self, snapshot: BranchSnapshot, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.apply_branch_snapshot(&snapshot, turn)
    }

    #[tell]
    fn agents_pushed(&mut self, roster: AgentRosterSnapshot) {
        self.cache.agents = roster.agents;
    }

    #[tell]
    fn view_updated(&mut self, update: ViewUpdated, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if self.cache.branch_watch.on_updated(&update, turn) {
            self.apply_branch_watch(turn)?;
            return Ok(());
        }
        if self.cache.build_watch.on_updated(&update, turn) {
            self.apply_build_watch();
            return Ok(());
        }
        if self.cache.agent_watch.on_updated(&update, turn) {
            self.apply_agent_watch();
        }
        Ok(())
    }

    #[answer]
    fn artifact_read(
        &mut self,
        (answered, reading): (Answered<ArtifactRead>, HistoryArtifactRead),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let digest = match reading {
            HistoryArtifactRead::Commit { digest }
            | HistoryArtifactRead::Tree { digest }
            | HistoryArtifactRead::Blob { digest } => digest,
        };
        self.cache.in_flight_reads.remove(&digest);
        let Answered::Yes(ArtifactRead::Found { payload, .. }) = answered else {
            return Ok(());
        };
        let raw = turn.read(&payload);
        let mut budget = Budget::new(raw.len().saturating_mul(8).max(1 << 20));
        match reading {
            HistoryArtifactRead::Commit { digest } => {
                if let Ok(commit) = from_bytes::<Commit>(raw, &mut budget) {
                    self.cache.commits.insert(digest, commit);
                    self.refresh_commit_chain(turn)?;
                }
            }
            HistoryArtifactRead::Tree { digest } => {
                if let Ok(tree) = from_bytes::<Tree>(raw, &mut budget) {
                    self.cache.trees.insert(digest, tree);
                    self.refresh_selected_commit_diff(turn)?;
                }
            }
            HistoryArtifactRead::Blob { digest } => {
                if let Ok(Blob(bytes)) = from_bytes::<Blob>(raw, &mut budget) {
                    let cached = if bytes.len() <= MAX_INLINE_DIFF_BLOB_BYTES {
                        match core::str::from_utf8(&bytes) {
                            Ok(utf8) => CachedBlobText::Utf8(Str::copy_str(utf8)),
                            Err(_) => CachedBlobText::Binary { byte_count: bytes.len() },
                        }
                    } else {
                        CachedBlobText::Binary { byte_count: bytes.len() }
                    };
                    self.cache.blobs.insert(digest, cached);
                    self.refresh_selected_file_diff(turn)?;
                }
            }
        }
        Ok(())
    }
}

#[cfg(aethereal_guest)]
aethereal_actor::guest!(HistoryPanel);
