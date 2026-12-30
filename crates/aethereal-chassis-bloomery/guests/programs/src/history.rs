//! Unified Merkle git history program (`read_history`) replacing `commit_log`, `show_commit`, and `read_file_at`
//! (ADR-0068 §6).

use crate::branch::ListBranches;
use aethereal_bloomery_effects::tools::{CallToolEnv as _, CallToolRequest};
use aethereal_bloomery_journal::{HeadRef, Ref};
use aethereal_bloomery_program::{Env, FaultError, Program, ProgramName, Sampled};
use aethereal_bloomery_tree::programs::{
    CommitLogOutput, ReadFileOutput, ShowCommitOutput, commit_log_from, commit_ref_from_digest, read_commit_file,
    show_commit_in,
};
use aethereal_bloomery_tree::{Commit, TreePath};
use aethereal_data::{Digest, Plain, Str, text};
use alloc::string::String;
use core::fmt::Write as _;

/// Default source head walked by [`HistoryQuery::Log`] when `revision` is omitted.
const DEFAULT_REVISION: &str = "engine/main";

/// Which Merkle history operation `read_history` performs.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.history.query")]
pub enum HistoryQuery {
    /// Walk commit history backwards from `revision` (defaults to `engine/main`).
    Log {
        /// Branch head (`engine/main`, `engine/deployed`, `branch/<name>`) or 64-char hex commit digest.
        revision: Option<Str>,
        /// Maximum commits to return (`20` by default, capped at `100`).
        limit: Option<u32>,
        /// Optional file or directory path filter.
        path: Option<TreePath>,
    },
    /// Inspect one historical commit's metadata and unified line diff against its first parent.
    ShowCommit {
        /// Branch head name or 64-char hex commit digest.
        revision: Str,
        /// Optional file or directory path to scope the diff to.
        path: Option<TreePath>,
        /// Whether to include unified line patches (`true` by default).
        include_patch: Option<bool>,
        /// Unchanged context lines around each hunk (`3` by default, capped at `10`).
        context_lines: Option<u32>,
        /// Maximum total bytes of unified patches returned (`32768` by default, capped at `49152`).
        max_patch_bytes: Option<u32>,
    },
    /// Read a file from a historical commit or branch head as bounded 1-indexed line-numbered UTF-8 text.
    ReadFileAt {
        /// Branch head name or 64-char hex commit digest.
        revision: Str,
        /// Path from the tree's root.
        path: TreePath,
        /// First 1-indexed line to return (defaults to `1`).
        start_line: Option<u32>,
        /// Last 1-indexed line to return, inclusive.
        end_line: Option<u32>,
    },
}

/// Input of `read_history`.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.history.input")]
pub struct ReadHistoryInput {
    /// History query to execute (`Log`, `ShowCommit`, or `ReadFileAt`).
    pub query: HistoryQuery,
}

/// Output of `read_history`.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.history.output")]
pub enum HistoryOutput {
    /// Result of `HistoryQuery::Log`.
    Log(CommitLogOutput),
    /// Result of `HistoryQuery::ShowCommit`.
    Commit(ShowCommitOutput),
    /// Result of `HistoryQuery::ReadFileAt`.
    File(ReadFileOutput),
}

/// Unified Merkle history program (`read_history`): commit log, commit diff inspection, and historical file reads.
#[derive(Debug, Clone, Copy, Default)]
pub struct ReadHistoryProgram;

impl Program for ReadHistoryProgram {
    const NAME: ProgramName = ProgramName::new("bloomery.history.read_history");
    const DOC: &'static str = "Inspect Merkle commit history. Read only. `query` is a JSON object of one member: \
                               `Log` (`revision`, `limit`, `path`), `ShowCommit` (`revision`, `path`, \
                               `include_patch`, `context_lines`, `max_patch_bytes`), or `ReadFileAt` (`revision`, \
                               `path`, `start_line`, `end_line`). `revision` is a branch head (`engine/main`, \
                               `engine/deployed`, `branch/<name>`) or a 64-character hex commit digest, and only \
                               `Log` may omit it. Examples: \
                               `{\"query\":{\"Log\":{\"limit\":5}}}`; \
                               `{\"query\":{\"ShowCommit\":{\"revision\":\"engine/main\"}}}`; \
                               `{\"query\":{\"ReadFileAt\":{\"revision\":\"engine/main\",\"path\":\"src/lib.rs\",\"start_line\":1,\"end_line\":80}}}`.";

    type Mode = Sampled<(CallToolRequest,)>;
    type Input = ReadHistoryInput;
    type Result = HistoryOutput;

    async fn run(&self, input: &ReadHistoryInput, env: &mut Env<Self::Mode>) -> Result<HistoryOutput, FaultError> {
        let output = match &input.query {
            HistoryQuery::Log { revision, limit, path } => {
                let rev = revision.as_deref().unwrap_or(DEFAULT_REVISION);
                let start = resolve_revision(rev, env).await?;
                HistoryOutput::Log(commit_log_from(env, start, *limit, path.as_ref()).await?)
            }
            HistoryQuery::ShowCommit { revision, path, include_patch, context_lines, max_patch_bytes } => {
                let target = resolve_revision(revision.as_str(), env).await?;
                let shown =
                    show_commit_in(env, target, path.as_ref(), *include_patch, *context_lines, *max_patch_bytes)
                        .await?;
                HistoryOutput::Commit(shown)
            }
            HistoryQuery::ReadFileAt { revision, path, start_line, end_line } => {
                let target = resolve_revision(revision.as_str(), env).await?;
                let file = read_commit_file(env, target, path, *start_line, *end_line).await?;
                HistoryOutput::File(file)
            }
        };

        Ok(output)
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
