//! `list_tree` over the session's workspace or a branch (ADR-0068 §6).

use crate::read::source_tree;
use aethereal_bloomery_effects::tools::CallToolRequest;
use aethereal_bloomery_program::program;
use aethereal_bloomery_tree::programs::{ListTree, ListTreeInput, ListTreeOutput, list_tree_in};

/// Program bundling `bloomery.tree.list_tree`, listing `branch` when the call names one.
#[program(name = ListTree::NAME, effects = CallToolRequest, doc = ListTree::DOC, as = ListTreeProgram)]
pub async fn list_tree(input: &ListTreeInput, env: &mut Env<_>) -> Result<ListTreeOutput, FaultError> {
    let tree = source_tree(env, input.tree, input.branch.as_ref()).await?;

    list_tree_in(env, tree, input).await
}
