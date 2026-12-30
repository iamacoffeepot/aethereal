//! `list_tree` over the session's workspace or a branch (ADR-0068 §6).

use crate::read::source_tree;
use aethereal_bloomery_effects::tools::CallToolRequest;
use aethereal_bloomery_program::{Env, FaultError, Program, ProgramName, Sampled};
use aethereal_bloomery_tree::programs::{ListTree, ListTreeInput, ListTreeOutput, list_tree_in};

/// Program bundling `bloomery.tree.list_tree`, listing `branch` when the call names one.
#[derive(Debug, Clone, Copy, Default)]
pub struct ListTreeProgram;

impl Program for ListTreeProgram {
    const NAME: ProgramName = ListTree::NAME;
    const DOC: &'static str = ListTree::DOC;

    type Mode = Sampled<(CallToolRequest,)>;
    type Input = ListTreeInput;
    type Result = ListTreeOutput;

    async fn run(&self, input: &ListTreeInput, env: &mut Env<Self::Mode>) -> Result<ListTreeOutput, FaultError> {
        let tree = source_tree(env, input.tree, input.branch.as_ref()).await?;

        list_tree_in(env, tree, input).await
    }
}
