//! `read_file` over the session's workspace or a branch (ADR-0068 §6).
//!
//! Runs [`ReadFile`]'s own read, after asking the engine which tree the branch points at when the call names one: a
//! head moves, so the bundled program is sampled where [`ReadFile`] is pure.

use crate::branch::ListBranches;
use aethereal_bloomery_effects::tools::{CallToolEnv as _, CallToolRequest};
use aethereal_bloomery_journal::Ref;
use aethereal_bloomery_program::{Env, FaultError, Program, ProgramName, Sampled};
use aethereal_bloomery_tree::Tree;
use aethereal_bloomery_tree::programs::{BranchName, ReadFile, ReadFileInput, ReadFileResult, read_files_in};
use aethereal_data::text;
use alloc::string::String;
use core::fmt::Write as _;

/// Program bundling `bloomery.tree.read_file`, reading `branch` when the call names one.
#[derive(Debug, Clone, Copy, Default)]
pub struct ReadFileProgram;

impl Program for ReadFileProgram {
    const NAME: ProgramName = ReadFile::NAME;
    const DOC: &'static str = ReadFile::DOC;

    type Mode = Sampled<(CallToolRequest,)>;
    type Input = ReadFileInput;
    type Result = ReadFileResult;

    async fn run(&self, input: &ReadFileInput, env: &mut Env<Self::Mode>) -> Result<ReadFileResult, FaultError> {
        let tree = source_tree(env, input.tree, input.branch.as_ref()).await?;

        read_files_in(env, tree, input).await
    }
}

/// The tree a call reads: `workspace`, or the tree `branch` points at now when the call names one.
pub async fn source_tree(
    env: &mut Env<Sampled<(CallToolRequest,)>>,
    workspace: Ref<Tree>,
    branch: Option<&BranchName>,
) -> Result<Ref<Tree>, FaultError> {
    let Some(branch) = branch else {
        return Ok(workspace);
    };
    let symbol = branch.head().to_symbol().map_err(|error| FaultError::new(text!("{error}")))?;
    let snapshot = env.call_typed(&ListBranches).await?;
    if let Some(found) = snapshot.get(symbol) {
        return Ok(found.tree);
    }

    let mut set = String::new();
    for (index, head) in snapshot.heads.iter().enumerate() {
        let separator = if index == 0 {
            ""
        } else {
            ", "
        };
        let _ = write!(set, "{separator}`{}`", head.head);
    }

    Err(FaultError::new(text!("no branch `{branch}` is set: the branches are {set}")))
}
