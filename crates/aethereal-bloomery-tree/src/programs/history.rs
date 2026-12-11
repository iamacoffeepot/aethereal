//! Pure history inspection programs and shared helpers over content-addressed commits: [`CommitLog`],
//! [`ShowCommit`], and [`ReadFileAt`] (ADR-0068 §6).

use super::diff::{DiffFile, diff_trees_in};
use super::fault;
use super::fetched::Fetched;
use super::read::{ReadFileOutput, read_file_in_tree};
use crate::{Commit, Tree, TreePath, lookup};
use aethereal_bloomery_journal::{ErasedRef, Ref};
use aethereal_bloomery_program::{Env, FaultError, Program, ProgramMode, ProgramName, Pure};
use aethereal_data::{Digest, Kind, KindId, Plain, Str, text};
use alloc::collections::BTreeSet;
use alloc::vec::Vec;

/// Default number of commits returned by `commit_log`.
const DEFAULT_COMMIT_LIMIT: u32 = 20;
/// Maximum number of commits returned in a single `commit_log` call.
const MAX_COMMIT_LIMIT: u32 = 100;
/// Maximum ancestor commits scanned when filtering `commit_log` by `path`, keeping history walks bounded.
const MAX_WALK_COMMITS: usize = 256;

/// One commit's summary in [`CommitLogOutput`].
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.tree.program.commit_summary")]
pub struct CommitSummary {
    /// Content digest of this commit (64 lowercase hex digits in JSON).
    pub commit: Digest,
    /// Content digest of this commit's root tree.
    pub tree: Digest,
    /// Parent commit digests (empty for a root commit, mainline parent first on merges).
    pub parents: Vec<Digest>,
    /// Commit message.
    pub message: Str,
    /// Commit author, when recorded.
    pub author: Option<Str>,
}

/// Input of [`CommitLog`].
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.tree.program.commit_log_input")]
pub struct CommitLogInput {
    /// Starting commit digest to walk backwards from.
    pub commit: Digest,
    /// Maximum commits to return (`20` by default, capped at `100`).
    pub limit: Option<u32>,
    /// Optional file or directory path: only include commits where that path changed relative to the first parent.
    pub path: Option<TreePath>,
}

/// Output of [`CommitLog`].
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.tree.program.commit_log_output")]
pub struct CommitLogOutput {
    /// Commits in reverse-chronological first-parent order.
    pub commits: Vec<CommitSummary>,
    /// Whether more ancestor commits exist past `limit` or the walk cap.
    pub truncated: bool,
}

/// Walks first-parent commit history from a commit digest, with optional `limit` and `path` filtering (ADR-0068 §6).
#[derive(Debug, Clone, Copy, Default)]
pub struct CommitLog;

impl Program for CommitLog {
    const NAME: ProgramName = ProgramName::new("bloomery.tree.commit_log");
    const DOC: &'static str = "Walks commit history backwards from `commit` (64-character hex digest), returning each                                commit's digest, tree digest, parents, message, and author. Pass optional `limit`                                (default 20, max 100) and optional `path` to include only commits where that file or                                directory changed.";

    type Mode = Pure;
    type Input = CommitLogInput;
    type Result = CommitLogOutput;

    async fn run(&self, input: &CommitLogInput, env: &mut Env) -> Result<CommitLogOutput, FaultError> {
        let start = commit_ref_from_digest(input.commit);
        commit_log_from(env, start, input.limit, input.path.as_ref()).await
    }
}

/// Input of [`ShowCommit`].
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.tree.program.show_commit_input")]
pub struct ShowCommitInput {
    /// Commit digest to inspect.
    pub commit: Digest,
    /// Optional file or directory path to scope the diff to.
    pub path: Option<TreePath>,
    /// Whether to include unified line patches for changed text files (`true` by default).
    pub include_patch: Option<bool>,
    /// Number of unchanged context lines around each hunk (`3` by default, capped at `10`).
    pub context_lines: Option<u32>,
    /// Maximum total bytes of unified patches returned (`32768` by default, capped at `49152`).
    pub max_patch_bytes: Option<u32>,
}

/// Output of [`ShowCommit`]: commit metadata beside its diff against its first parent (or empty tree for a root).
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.tree.program.show_commit_output")]
pub struct ShowCommitOutput {
    /// Content digest of this commit.
    pub commit: Digest,
    /// Content digest of this commit's root tree.
    pub tree: Digest,
    /// Parent commit digests (empty for a root commit).
    pub parents: Vec<Digest>,
    /// Commit message.
    pub message: Str,
    /// Commit author, when recorded.
    pub author: Option<Str>,
    /// Every changed path relative to the first parent (or all paths for a root commit), with optional unified patches.
    pub files: Vec<DiffFile>,
    /// Whether one or more file patches were omitted or trimmed to fit `max_patch_bytes`.
    pub truncated: bool,
}

/// Inspects one commit: its metadata and unified diff relative to its first parent (ADR-0068 §6).
#[derive(Debug, Clone, Copy, Default)]
pub struct ShowCommit;

impl Program for ShowCommit {
    const NAME: ProgramName = ProgramName::new("bloomery.tree.show_commit");
    const DOC: &'static str = "Inspects one commit by its 64-character hex `commit` digest, returning its message,                                author, parents, tree digest, and unified line diff against its first parent (or                                against an empty tree for a root commit). Pass optional `path`, `include_patch`,                                `context_lines`, and `max_patch_bytes`.";

    type Mode = Pure;
    type Input = ShowCommitInput;
    type Result = ShowCommitOutput;

    async fn run(&self, input: &ShowCommitInput, env: &mut Env) -> Result<ShowCommitOutput, FaultError> {
        let target = commit_ref_from_digest(input.commit);
        show_commit_in(
            env,
            target,
            input.path.as_ref(),
            input.include_patch,
            input.context_lines,
            input.max_patch_bytes,
        )
        .await
    }
}

/// Input of [`ReadFileAt`]: read a bounded, line-numbered slice of a file from a historical commit.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.tree.program.read_file_at_input")]
pub struct ReadFileAtInput {
    /// Commit digest whose tree to read from.
    pub commit: Digest,
    /// Path from the tree's root (such as `src/lib.rs`).
    pub path: TreePath,
    /// First 1-indexed line to return (defaults to `1`).
    pub start_line: Option<u32>,
    /// Last 1-indexed line to return, inclusive (defaults to up to 400 lines / 32 KiB from `start_line`).
    pub end_line: Option<u32>,
}

/// Reads a file from a historical commit as bounded, line-numbered UTF-8 text (ADR-0068 §6).
#[derive(Debug, Clone, Copy, Default)]
pub struct ReadFileAt;

impl Program for ReadFileAt {
    const NAME: ProgramName = ProgramName::new("bloomery.tree.read_file_at");
    const DOC: &'static str = "Reads a file from a historical `commit` (64-character hex digest) as 1-indexed                                line-numbered UTF-8 text (`1 | ...`), bounded to 400 lines or 32 KiB per call with                                optional `start_line` and `end_line`.";

    type Mode = Pure;
    type Input = ReadFileAtInput;
    type Result = ReadFileOutput;

    async fn run(&self, input: &ReadFileAtInput, env: &mut Env) -> Result<ReadFileOutput, FaultError> {
        let target = commit_ref_from_digest(input.commit);
        read_commit_file(env, target, &input.path, input.start_line, input.end_line).await
    }
}

/// Types `digest` as a [`Ref<Commit>`] for reading through [`Env::read`], which verifies the artifact exists and holds
/// a [`Commit`].
#[must_use]
pub fn commit_ref_from_digest(digest: Digest) -> Ref<Commit> {
    let erased = ErasedRef::from_parts(Commit::KEY, KindId::of::<Commit>(), digest);
    let Some(typed) = erased.typed::<Commit>() else {
        unreachable!("ErasedRef constructed with Commit::KEY and KindId::of::<Commit>() always types as Ref<Commit>");
    };

    typed
}

/// Walks first-parent history starting at `start`, optionally filtering to commits that modified `path`.
pub async fn commit_log_from<M: ProgramMode>(
    env: &mut Env<M>,
    start: Ref<Commit>,
    limit: Option<u32>,
    path: Option<&TreePath>,
) -> Result<CommitLogOutput, FaultError> {
    let limit = usize::try_from(limit.unwrap_or(DEFAULT_COMMIT_LIMIT).clamp(1, MAX_COMMIT_LIMIT)).unwrap_or(20);
    let mut commits = Vec::with_capacity(limit.min(32));
    let mut visited = BTreeSet::new();
    let mut fetched = Fetched::new();
    let mut next_ref = Some(start);
    let mut walked = 0usize;
    let mut truncated = false;

    while let Some(current_ref) = next_ref {
        if !visited.insert(current_ref) {
            break;
        }
        if commits.len() >= limit || walked >= MAX_WALK_COMMITS {
            truncated = true;
            break;
        }
        walked += 1;

        let commit = read_commit(env, current_ref).await?;
        let first_parent_ref = commit.parents.first().copied();
        let include = match path {
            None => true,
            Some(filter_path) => {
                let current_node = lookup_at(env, &mut fetched, commit.tree, filter_path).await?;
                let parent_node = match first_parent_ref {
                    Some(parent_ref) => {
                        let parent = read_commit(env, parent_ref).await?;
                        lookup_at(env, &mut fetched, parent.tree, filter_path).await?
                    }
                    None => None,
                };
                current_node != parent_node
            }
        };
        if include {
            commits.push(CommitSummary {
                commit: current_ref.digest(),
                tree: commit.tree.digest(),
                parents: commit.parents.iter().map(Ref::digest).collect(),
                message: commit.message,
                author: commit.author,
            });
        }
        next_ref = first_parent_ref;
    }

    Ok(CommitLogOutput { commits, truncated })
}

/// Inspects `commit_ref`: its metadata and unified diff relative to its first parent (or empty tree if a root commit).
pub async fn show_commit_in<M: ProgramMode>(
    env: &mut Env<M>,
    commit_ref: Ref<Commit>,
    path: Option<&TreePath>,
    include_patch: Option<bool>,
    context_lines: Option<u32>,
    max_patch_bytes: Option<u32>,
) -> Result<ShowCommitOutput, FaultError> {
    let commit = read_commit(env, commit_ref).await?;
    let base_tree = match commit.parents.first().copied() {
        Some(parent_ref) => Some(read_commit(env, parent_ref).await?.tree),
        None => None,
    };
    let diff = diff_trees_in(env, base_tree, commit.tree, path, include_patch, context_lines, max_patch_bytes).await?;

    Ok(ShowCommitOutput {
        commit: commit_ref.digest(),
        tree: commit.tree.digest(),
        parents: commit.parents.iter().map(Ref::digest).collect(),
        message: commit.message,
        author: commit.author,
        files: diff.files,
        truncated: diff.truncated,
    })
}

/// Reads `path` from `commit_ref`'s tree as bounded, line-numbered UTF-8 text.
pub async fn read_commit_file<M: ProgramMode>(
    env: &mut Env<M>,
    commit_ref: Ref<Commit>,
    path: &TreePath,
    start_line: Option<u32>,
    end_line: Option<u32>,
) -> Result<ReadFileOutput, FaultError> {
    let commit = read_commit(env, commit_ref).await?;

    read_file_in_tree(env, commit.tree, path, start_line, end_line).await
}

/// Reads `commit_ref` from the journal, turning missing/unreadable commits into a clear [`FaultError`].
async fn read_commit<M: ProgramMode>(env: &mut Env<M>, commit_ref: Ref<Commit>) -> Result<Commit, FaultError> {
    env.read(commit_ref)
        .await
        .map_err(|error| FaultError::new(text!("commit {} could not be read: {error}", commit_ref.digest())))
}

/// Resolves `path` inside `tree` via `fetched` without reading any file blobs.
async fn lookup_at<M: ProgramMode>(
    env: &mut Env<M>,
    fetched: &mut Fetched,
    tree: Ref<Tree>,
    path: &TreePath,
) -> Result<Option<crate::Node>, FaultError> {
    fetched.fetch_path(env, tree, path.parent().as_ref()).await?;

    lookup(fetched, tree, path).map_err(fault)
}
