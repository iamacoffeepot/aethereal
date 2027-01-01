//! Host-accelerated `search_tree` tool spec and forwarding program.
//!
//! Forwards [`SearchTreeInput`] directly to the host `SourceTools` actor, which scans the Merkle tree natively over
//! `Vault` in one batched I/O job with identical semantics to [`aethereal_bloomery_tree::programs::SearchTree`].

use aethereal_bloomery_effects::tools::{CallToolEnv as _, CallToolRequest};
use aethereal_bloomery_program::{Program, program};
use aethereal_bloomery_tree::programs::{SearchTree, SearchTreeInput, SearchTreeOutput};
use aethereal_data::Plain;
use aethereal_tools::ToolSpec;

/// Host `Tools` spec for native `Vault`-backed Merkle tree search.
#[derive(Debug, Clone, PartialEq, Eq, Plain, ToolSpec)]
#[kind(name = "bloomery.source_tools.native_search_tree")]
#[tool(name = "search_tree", output = SearchTreeOutput, doc = SearchTree::DOC)]
pub struct NativeSearchTree {
    /// Search request forwarded to `search_tree_in_vault`.
    pub input: SearchTreeInput,
}

/// Forwarding program bundling `bloomery.tree.search_tree` over [`NativeSearchTree`].
#[program(name = SearchTree::NAME, effects = CallToolRequest, doc = SearchTree::DOC, as = SearchTreeProgram)]
pub async fn search_tree(input: &SearchTreeInput, env: &mut Env<_>) -> Result<SearchTreeOutput, FaultError> {
    let request = NativeSearchTree { input: input.clone() };
    Ok(env.call_typed(&request).await?)
}
