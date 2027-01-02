//! State machines, ask contexts, and view-model rows for [`HistoryPanel`](crate::HistoryPanel).

use crate::diff::{CommitFileChange, DiffLineRow, FileChangeKind, TreeSlot, short_digest};
use aethereal_bloomery_build::BuildStatus;
use aethereal_bloomery_desk_ui::styles::{WorkbenchTheme, chrome};
use aethereal_bloomery_journal::Ref;
use aethereal_bloomery_reactor::{WatchTicket, Watched};
use aethereal_bloomery_stage::PanelTheme;
use aethereal_bloomery_tree::{Commit, Tree};
use aethereal_bloomery_views::{
    AgentPhase, AgentRosterState, AgentScope, AgentSummary, AgentView, BranchHead, BranchView, BuildEntry,
    BuildSnapshot, BuildView,
};
use aethereal_data::{Digest, Plain, Str, text};
use aethereal_render::text::Colour;
use std::collections::{BTreeMap, BTreeSet};

/// Converts a shared [`PanelTheme`] wire value into Desk's [`WorkbenchTheme`] palette selector.
#[must_use]
pub const fn workbench_theme(theme: PanelTheme) -> WorkbenchTheme {
    match theme {
        PanelTheme::Sumi => WorkbenchTheme::Sumi,
        PanelTheme::Obsidian => WorkbenchTheme::Obsidian,
        PanelTheme::Kuro => WorkbenchTheme::Kuro,
        PanelTheme::Washi => WorkbenchTheme::Washi,
    }
}

/// Active sub-view inside the History stage (`Commits` timeline + diff inspector vs `Agents` history browser).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.history.mode")]
pub enum HistoryMode {
    #[default]
    Commits,
    Agents,
}

/// Agent history filter pill (`All`, `Recent`, `Archived`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.history.agent_filter")]
pub enum AgentHistoryFilter {
    #[default]
    All,
    Recent,
    Archived,
}

/// Ask context for initial `Watched<V>` registrations on `Reactors`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.history.watch")]
pub enum HistoryWatch {
    Branches(WatchTicket),
    Builds(WatchTicket),
    Agents(WatchTicket),
}

/// Ask context for awaiting a view deployment before retrying `Watched<V>`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.history.await_view")]
pub enum HistoryAwaitView {
    Branches,
    Builds,
    Agents,
}

/// Ask context for direct `Journal::ReadArtifact` reads performed by [`HistoryPanel`](crate::HistoryPanel).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.history.artifact_read")]
pub enum HistoryArtifactRead {
    Commit { digest: Digest },
    Tree { digest: Digest },
    Blob { digest: Digest },
}

/// Selected commit state without `Option<T>`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum SelectedCommitState {
    #[default]
    None,
    Commit(Digest),
}

/// Selected changed file path inside the active commit diff without `Option<T>`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum SelectedFileState {
    #[default]
    None,
    Path(Str),
}

/// Decoded blob cache entry distinguishing UTF-8 text from binary payloads.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CachedBlobText {
    Utf8(Str),
    Binary { byte_count: usize },
}

/// Build outcome summary indexed by tree digest from `BuildView`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TreeBuildBadge {
    pub label: Str,
    pub is_error: bool,
    pub is_success: bool,
}

/// One branch pill rendered in the History toolbar.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BranchTabItem {
    pub id: u64,
    pub label: Str,
    pub active: bool,
}

/// One commit row rendered in the Commit Timeline rail.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommitTimelineRow {
    pub id: u64,
    pub digest: Digest,
    pub short_hash: Str,
    pub subject: Str,
    pub meta: Str,
    pub build_badge: Str,
    pub selected: bool,
}

/// One changed file row rendered inside the selected commit's file list.
#[derive(Debug, Clone, PartialEq)]
pub struct ChangedFileRow {
    pub id: u64,
    pub path: Str,
    pub badge: Str,
    pub badge_colour: Colour,
    pub selected: bool,
}

/// One agent row rendered in the Agents History sub-view.
#[derive(Debug, Clone, PartialEq)]
pub struct HistoryAgentRow {
    pub id: u64,
    pub title: Str,
    pub meta: Str,
    pub branch: Str,
    pub detail: Str,
    pub bucket_label: Str,
    pub archived: bool,
    pub dot_colour: Colour,
}

/// Ephemeral direct-watch and `Journal::ReadArtifact` caches owned by [`HistoryPanel`](crate::HistoryPanel).
#[derive(Debug, Default)]
pub struct HistoryPanelCache {
    pub branch_watch: Watched<BranchView>,
    pub build_watch: Watched<BuildView>,
    pub agent_watch: Watched<AgentView>,
    pub branches: Vec<BranchHead>,
    pub builds_by_tree: BTreeMap<Digest, TreeBuildBadge>,
    pub build_status_label: Str,
    pub agents: Vec<AgentSummary>,
    pub commits: BTreeMap<Digest, Commit>,
    pub trees: BTreeMap<Digest, Tree>,
    pub blobs: BTreeMap<Digest, CachedBlobText>,
    pub in_flight_reads: BTreeSet<Digest>,
    pub commit_chain: Vec<Digest>,
    pub selected_commit: SelectedCommitState,
    pub selected_file: SelectedFileState,
    pub commit_changes: Vec<CommitFileChange>,
    pub diff_lines: Vec<DiffLineRow>,
}

/// Projects `BuildSnapshot` entries into a tree-digest badge lookup map and concise header label.
#[must_use]
pub fn summarize_builds(snapshot: &BuildSnapshot) -> (BTreeMap<Digest, TreeBuildBadge>, Str) {
    let mut map = BTreeMap::new();
    let record_entry = |map: &mut BTreeMap<Digest, TreeBuildBadge>, entry: &BuildEntry| {
        let badge = match &entry.record.status {
            BuildStatus::Running => TreeBuildBadge {
                label: text!("building {}", entry.record.request.target.as_str()),
                is_error: false,
                is_success: false,
            },
            BuildStatus::Completed { .. } => TreeBuildBadge {
                label: text!("build ok · {}", entry.record.request.target.as_str()),
                is_error: false,
                is_success: true,
            },
            BuildStatus::Failed { .. } => TreeBuildBadge {
                label: text!("build failed · {}", entry.record.request.target.as_str()),
                is_error: true,
                is_success: false,
            },
        };
        map.entry(entry.tree().digest()).or_insert(badge);
    };

    if let Some(active) = &snapshot.active {
        record_entry(&mut map, active);
    }
    for queued in &snapshot.queued {
        record_entry(&mut map, queued);
    }
    for ended in &snapshot.ended {
        record_entry(&mut map, ended);
    }

    let label = if let Some(active) = &snapshot.active {
        text!("Building {} ({} queued)", active.record.request.target.as_str(), snapshot.queued.len())
    } else if let Some(deployed) = &snapshot.deployed {
        text!("Deployed {}", short_digest(deployed.commit.digest()).as_str())
    } else {
        Str::from_static("Builds idle")
    };
    (map, label)
}

/// First line of a commit message, falling back to a concise placeholder when empty.
#[must_use]
pub fn commit_subject(commit: &Commit) -> Str {
    let first = commit.message.as_str().lines().next().unwrap_or("").trim();
    if first.is_empty() {
        Str::from_static("(no commit message)")
    } else {
        Str::copy_str(first)
    }
}

/// Metadata subtitle for a commit row (`author · N parents`).
#[must_use]
pub fn commit_meta(commit: &Commit) -> Str {
    let author = commit.author.as_deref().filter(|value| !value.is_empty()).unwrap_or("Bloomery");
    let parents = commit.parents.len();
    if parents == 0 {
        text!("{author} · root commit")
    } else if parents == 1 {
        text!("{author} · 1 parent")
    } else {
        text!("{author} · merge ({parents} parents)")
    }
}

/// Returns the first parent tree slot of `commit` when the parent commit has been decoded, or `TreeSlot::Absent` for root.
#[must_use]
pub fn parent_tree_slot(commit: &Commit, commits: &BTreeMap<Digest, Commit>) -> (TreeSlot, Option<Digest>) {
    let Some(parent_ref) = commit.parents.first() else {
        return (TreeSlot::Absent, None);
    };
    match commits.get(&parent_ref.digest()) {
        Some(parent) => (TreeSlot::Ref(parent.tree), None),
        None => (TreeSlot::Absent, Some(parent_ref.digest())),
    }
}

/// Maps a [`FileChangeKind`] to its theme-consistent accent colour.
#[must_use]
pub fn file_change_colour(kind: FileChangeKind, theme: WorkbenchTheme) -> Colour {
    let palette = chrome(theme);
    match kind {
        FileChangeKind::Added => palette.dot_ready,
        FileChangeKind::Modified => palette.dot_working,
        FileChangeKind::Removed => palette.dot_danger,
    }
}

/// Maps an [`AgentPhase`] to its theme-consistent status dot colour.
#[must_use]
pub fn agent_phase_colour(phase: AgentPhase, theme: WorkbenchTheme) -> Colour {
    let palette = chrome(theme);
    match phase {
        AgentPhase::Idle => palette.dot_ready,
        AgentPhase::Running => palette.dot_working,
        AgentPhase::Stopped => palette.ink_muted,
        AgentPhase::Faulted => palette.dot_danger,
    }
}

/// Projects filtered `Recent` and `Archived` agents from `AgentView` into History browser rows.
#[must_use]
pub fn build_history_agent_rows(
    agents: &[AgentSummary],
    filter: AgentHistoryFilter,
    search_query: &str,
    theme: WorkbenchTheme,
) -> Vec<HistoryAgentRow> {
    let needle = search_query.trim().to_ascii_lowercase();
    agents
        .iter()
        .filter(|agent| match filter {
            AgentHistoryFilter::All => {
                matches!(agent.effective_bucket, AgentRosterState::Recent | AgentRosterState::Archived)
            }
            AgentHistoryFilter::Recent => agent.effective_bucket == AgentRosterState::Recent,
            AgentHistoryFilter::Archived => agent.effective_bucket == AgentRosterState::Archived,
        })
        .filter(|agent| {
            if needle.is_empty() {
                return true;
            }
            agent.title.as_str().to_ascii_lowercase().contains(&needle)
                || agent.branch.to_ref_name().as_str().to_ascii_lowercase().contains(&needle)
                || agent.detail.as_str().to_ascii_lowercase().contains(&needle)
                || agent.config.profile.as_str().to_ascii_lowercase().contains(&needle)
                || agent.config.model.as_str().is_some_and(|m| m.to_ascii_lowercase().contains(&needle))
        })
        .map(|agent| {
            let scope_label = match agent.scope {
                AgentScope::General => Str::from_static("general"),
                AgentScope::Project(project) => text!("{project}"),
            };
            let model_bit =
                agent.config.model.as_str().filter(|m| !m.is_empty()).unwrap_or(agent.config.profile.as_str());
            let archived = agent.effective_bucket == AgentRosterState::Archived;
            HistoryAgentRow {
                id: u64::from(agent.agent_id.raw()),
                title: agent.title.clone(),
                meta: text!("{scope_label} · gen {} · {model_bit}", agent.generation),
                branch: agent.branch.to_ref_name(),
                detail: agent.detail.clone(),
                bucket_label: Str::from_static(if archived {
                    "Archived"
                } else {
                    "Recent"
                }),
                archived,
                dot_colour: agent_phase_colour(agent.phase, theme),
            }
        })
        .collect()
}

/// Formats a `Ref<Commit>` into a compact short hash string.
#[must_use]
pub fn short_commit_ref(commit: Ref<Commit>) -> Str {
    short_digest(commit.digest())
}
