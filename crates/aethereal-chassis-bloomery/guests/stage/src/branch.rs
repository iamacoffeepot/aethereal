//! Read-only branch diff tool protocol shared between `SourceTools` and `Desk`'s `Files` tab (Bloomery ADR-0006).

use aethereal_data::{Plain, Str};
use aethereal_tools::ToolSpec;

/// Status of one changed file between a target branch and its base head (default `engine/main`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.stage.branch_diff_status")]
pub enum BranchDiffStatus {
    Added,
    #[default]
    Modified,
    Removed,
    TypeChanged,
}

impl BranchDiffStatus {
    /// Short single-letter badge shown beside each changed file row in Desk's Files tab.
    #[must_use]
    pub const fn badge(self) -> &'static str {
        match self {
            Self::Added => "A",
            Self::Modified => "M",
            Self::Removed => "D",
            Self::TypeChanged => "T",
        }
    }
}

/// One changed file returned by `diff_branch` with bounded unified diff lines.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.stage.branch_diff_file")]
pub struct BranchDiffFile {
    /// Workspace-relative file path.
    pub path: Str,
    /// Kind of change relative to the base branch.
    pub status: BranchDiffStatus,
    /// Total added lines in this file.
    pub added_lines: u32,
    /// Total removed lines in this file.
    pub removed_lines: u32,
    /// Unified diff lines (`diff --git ...`, `@@ ... @@`, `+...`, `-...`, context).
    pub diff_lines: Vec<Str>,
}

/// Read-only diff snapshot between `branch` and `base` returned by `diff_branch`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.stage.branch_diff")]
pub struct BranchDiff {
    /// Inspected branch head (for example, `branch/swarm-1-worker`).
    pub branch: Str,
    /// Base comparison head (for example, `engine/main`).
    pub base: Str,
    /// Changed files in canonical path order.
    pub files: Vec<BranchDiffFile>,
    /// Total added lines across all changed files.
    pub total_added: u32,
    /// Total removed lines across all changed files.
    pub total_removed: u32,
}

/// Read-only engine tool request: compute a branch diff against `base` (defaults to `engine/main`) without mutating
/// any workspace head or appending to the journal.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.stage.diff_branch")]
pub struct DiffBranch {
    /// Branch head to inspect read-only.
    pub branch: Str,
    /// Optional base head; defaults to `engine/main` when omitted.
    pub base: Option<Str>,
}

impl ToolSpec for DiffBranch {
    const NAME: &'static str = "diff_branch";
    const DOC: &'static str = "Computes a read-only unified diff of a branch head against engine/main (or an explicit base head) without mutating any branch.";
    type Input = Self;
    type Output = BranchDiff;
}
