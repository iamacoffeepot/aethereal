//! Bloomery's revision-aware history tools (`commit_log`, `show_commit`, `read_file_at`) for agents (ADR-0068 §6):
//! each accepts either a 64-character hex commit digest (read directly with zero effect calls) or a source head name
//! such as `engine/main`, `engine/deployed`, `engine/upstream`, or `branch/<name>` (resolved through `list_branches`),
//! and delegates to `aethereal-bloomery-tree`'s shared history and diff engines.

use crate::branch::ListBranches;
use aethereal_bloomery_effects::tools::{CallToolEnv as _, CallToolRequest};
use aethereal_bloomery_journal::HeadRef;
use aethereal_bloomery_journal::Ref;
use aethereal_bloomery_program::{Env, FaultError, Program, ProgramName, Sampled};
use aethereal_bloomery_tree::programs::{
    CommitLogOutput, ReadFileOutput, ShowCommitOutput, commit_log_from, commit_ref_from_digest, read_commit_file,
    show_commit_in,
};
use aethereal_bloomery_tree::{Commit, TreePath};
use aethereal_data::{Digest, Plain, Str, text};
use alloc::string::String;
use core::fmt::Write as _;

/// Default source head walked by [`CommitLogProgram`] when `revision` is omitted.
const DEFAULT_REVISION: &str = "engine/main";

/// Input of [`CommitLogProgram`].
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.history.commit_log_input")]
pub struct HistoryCommitLogInput {
    /// Branch head name (`engine/main`, `engine/deployed`, `branch/<name>`, or `<name>`) or 64-character hex commit
    /// digest to walk backwards from (defaults to `engine/main`).
    pub revision: Option<Str>,
    /// Maximum commits to return (`20` by default, capped at `100`).
    pub limit: Option<u32>,
    /// Optional file or directory path: only include commits where that path changed relative to the first parent.
    pub path: Option<TreePath>,
}

/// Walks commit history backwards from a branch head or commit digest.
#[derive(Debug, Clone, Copy, Default)]
pub struct CommitLogProgram;

impl Program for CommitLogProgram {
    const NAME: ProgramName = ProgramName::new("bloomery.history.commit_log");
    const DOC: &'static str = "Walks commit history backwards from `revision` (a branch head such as `engine/main`,                                `engine/deployed`, or `branch/<name>`, or a 64-character hex commit digest; defaults                                to `engine/main`), returning each commit's digest, tree digest, parents, message, and                                author. Pass optional `limit` (default 20, max 100) and optional `path` to include                                only commits touching that file or directory.";

    type Mode = Sampled<(CallToolRequest,)>;
    type Input = HistoryCommitLogInput;
    type Result = CommitLogOutput;

    async fn run(
        &self,
        input: &HistoryCommitLogInput,
        env: &mut Env<Self::Mode>,
    ) -> Result<CommitLogOutput, FaultError> {
        let revision = input.revision.as_deref().unwrap_or(DEFAULT_REVISION);
        let start = resolve_revision(revision, env).await?;

        commit_log_from(env, start, input.limit, input.path.as_ref()).await
    }
}

/// Input of [`ShowCommitProgram`].
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.history.show_commit_input")]
pub struct HistoryShowCommitInput {
    /// Branch head name (`engine/main`, `branch/<name>`, etc.) or 64-character hex commit digest to inspect.
    pub revision: Str,
    /// Optional file or directory path to scope the diff to.
    pub path: Option<TreePath>,
    /// Whether to include unified line patches for changed text files (`true` by default).
    pub include_patch: Option<bool>,
    /// Number of unchanged context lines around each hunk (`3` by default, capped at `10`).
    pub context_lines: Option<u32>,
    /// Maximum total bytes of unified patches returned (`32768` by default, capped at `49152`).
    pub max_patch_bytes: Option<u32>,
}

/// Inspects a commit's metadata and unified diff relative to its first parent (or empty tree for a root commit).
#[derive(Debug, Clone, Copy, Default)]
pub struct ShowCommitProgram;

impl Program for ShowCommitProgram {
    const NAME: ProgramName = ProgramName::new("bloomery.history.show_commit");
    const DOC: &'static str = "Inspects a historical commit named by `revision` (a 64-character hex commit digest                                from `commit_log` or a branch head such as `engine/main` or `branch/<name>`),                                returning its message, author, parents, tree digest, and unified line diff against its                                first parent. Pass optional `path`, `include_patch`, `context_lines`, and                                `max_patch_bytes`.";

    type Mode = Sampled<(CallToolRequest,)>;
    type Input = HistoryShowCommitInput;
    type Result = ShowCommitOutput;

    async fn run(
        &self,
        input: &HistoryShowCommitInput,
        env: &mut Env<Self::Mode>,
    ) -> Result<ShowCommitOutput, FaultError> {
        let target = resolve_revision(input.revision.as_str(), env).await?;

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

/// Input of [`ReadFileAtProgram`].
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.history.read_file_at_input")]
pub struct HistoryReadFileAtInput {
    /// Branch head name (`engine/main`, `engine/deployed`, `branch/<name>`, etc.) or 64-character hex commit digest.
    pub revision: Str,
    /// Path from the tree's root (such as `src/lib.rs`).
    pub path: TreePath,
    /// First 1-indexed line to return (defaults to `1`).
    pub start_line: Option<u32>,
    /// Last 1-indexed line to return, inclusive (defaults to up to 400 lines / 32 KiB from `start_line`).
    pub end_line: Option<u32>,
}

/// Reads a file from a historical commit or branch head as bounded, 1-indexed line-numbered UTF-8 text.
#[derive(Debug, Clone, Copy, Default)]
pub struct ReadFileAtProgram;

impl Program for ReadFileAtProgram {
    const NAME: ProgramName = ProgramName::new("bloomery.history.read_file_at");
    const DOC: &'static str = "Reads a file at `revision` (a 64-character hex commit digest or a branch head such as                                `engine/main`, `engine/deployed`, or `branch/<name>`) as 1-indexed line-numbered UTF-8                                text (`1 | ...`), bounded to 400 lines or 32 KiB per call with optional `start_line`                                and `end_line`. Does not lock or modify your current workspace.";

    type Mode = Sampled<(CallToolRequest,)>;
    type Input = HistoryReadFileAtInput;
    type Result = ReadFileOutput;

    async fn run(
        &self,
        input: &HistoryReadFileAtInput,
        env: &mut Env<Self::Mode>,
    ) -> Result<ReadFileOutput, FaultError> {
        let target = resolve_revision(input.revision.as_str(), env).await?;

        read_commit_file(env, target, &input.path, input.start_line, input.end_line).await
    }
}

/// Resolves `revision` to a [`Ref<Commit>`]: a 64-char hex digest is typed directly (verified on journal read), while
/// a branch head name is looked up via `list_branches`.
async fn resolve_revision(
    revision: &str,
    env: &mut Env<Sampled<(CallToolRequest,)>>,
) -> Result<Ref<Commit>, FaultError> {
    let trimmed = revision.trim();
    if let Some(digest) = Digest::from_hex(trimmed) {
        return Ok(commit_ref_from_digest(digest));
    }

    let snapshot = env.call_typed(&ListBranches).await?;
    if let Some(found) = snapshot.heads.iter().find(|head| head.head.as_str() == trimmed) {
        return Ok(found.commit);
    }
    let prefixed = HeadRef::Branch(Str::copy_str(trimmed)).to_ref_name();
    if let Some(found) = snapshot.heads.iter().find(|head| head.head.as_str() == prefixed) {
        return Ok(found.commit);
    }

    let mut available = String::new();
    for (index, head) in snapshot.heads.iter().enumerate() {
        if index > 0 {
            available.push_str(", ");
        }
        let _ = write!(available, "`{}`", head.head);
    }
    Err(FaultError::new(text!(
        "unknown revision `{trimmed}`: pass a 64-character hex commit digest or one of {available}"
    )))
}
