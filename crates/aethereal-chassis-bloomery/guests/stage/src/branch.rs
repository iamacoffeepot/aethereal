//! Read-only branch diff tool protocol shared between `SourceTools` and `Desk`'s `Files` tab (Bloomery ADR-0001).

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
    /// Total added lines in this file, those of `omitted_lines` among them: 0 when no line diff is made of it.
    pub added_lines: u32,
    /// Total removed lines in this file, those of `omitted_lines` among them: 0 when no line diff is made of it.
    pub removed_lines: u32,
    /// Unified diff lines (`diff --git ...`, `@@ ... @@`, `+...`, `-...`, context). A side no line diff is made of (a
    /// binary file, one too large, a link, a directory) is told in a line of its own, `base is ...` or `branch is ...`.
    pub diff_lines: Vec<Str>,
    /// How many further lines of the patch were left out of `diff_lines`: ask again with `path` for the whole of it.
    pub omitted_lines: u32,
}

/// Read-only diff snapshot between `branch` and `base` returned by `diff_branch`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.stage.branch_diff")]
pub struct BranchDiff {
    /// Inspected branch head (for example, `branch/swarm-1-worker`).
    pub branch: Str,
    /// Base comparison head (for example, `engine/main`).
    pub base: Str,
    /// How many files changed in all, listed in `files` or not.
    pub changed: u32,
    /// How many changed files past the last of `files` were left out: ask again with that one's path as `after`.
    /// Always 0 for a call that names a `path`.
    pub omitted: u32,
    /// Added lines across `files` alone, not the files left out.
    pub listed_added: u32,
    /// Removed lines across `files` alone, not the files left out.
    pub listed_removed: u32,
    /// Changed files in canonical path order, a directory just before what it holds. It is told last, so an answer a
    /// client cuts short still holds how much was left out.
    pub files: Vec<BranchDiffFile>,
}

/// Read-only engine tool request: compute a branch diff against `base` (defaults to `engine/main`) without mutating
/// any workspace head or appending to the journal.
#[derive(Debug, Clone, Default, PartialEq, Eq, Plain, ToolSpec)]
#[kind(name = "bloomery.stage.diff_branch")]
#[tool(
    output = BranchDiff,
    doc = "Computes a read-only unified diff of a branch head against engine/main (or an explicit base head) without \
           mutating any branch. The answer is bounded: at most 64 changed files, and the first 400 patch lines of \
           each. `changed` is how many files changed in all and `omitted` how many are left past the last one listed: \
           while it is not 0, call again with `after` set to the last listed file's path. A file's `omitted_lines` is \
           how many of its patch lines are left out: when it is not 0, call again with `path` set to that file for \
           its whole patch. `listed_added` and `listed_removed` count the listed files alone. A binary file, or one \
           past 512 KiB, is listed and named as such with no line diff."
)]
pub struct DiffBranch {
    /// Branch head to inspect read-only.
    pub branch: Str,
    /// Optional base head; defaults to `engine/main` when omitted.
    pub base: Option<Str>,
    /// The most changed files listed: 64 when omitted, and at most.
    #[flag(short = 'n')]
    pub limit: Option<u32>,
    /// Lists only the changed files past this path: the last one of the answer before, to go on from it.
    pub after: Option<Str>,
    /// Answers this one changed file with its whole patch, in place of a list: not given with `limit` or `after`.
    pub path: Option<Str>,
}
