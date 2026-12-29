//! Host-accelerated `search_tree` tool spec and forwarding program.
//!
//! Forwards [`SearchTreeInput`] directly to the host `SourceTools` actor, which scans the Merkle tree natively over
//! `Vault` in one batched I/O job with identical semantics to [`aethereal_bloomery_tree::programs::SearchTree`].

use aethereal_bloomery_effects::tools::{CallToolEnv as _, CallToolRequest};
use aethereal_bloomery_program::{Env, FaultError, Program, ProgramName, Sampled};
use aethereal_bloomery_tree::programs::{SearchTree, SearchTreeInput, SearchTreeOutput};
use aethereal_data::Plain;
use aethereal_tools::ToolSpec;

/// Host `Tools` spec for native `Vault`-backed Merkle tree search.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.source_tools.native_search_tree")]
pub struct NativeSearchTree {
    /// Search request forwarded to `search_tree_in_vault`.
    pub input: SearchTreeInput,
}

impl ToolSpec for NativeSearchTree {
    const NAME: &'static str = "search_tree";
    const DOC: &'static str = SearchTree::DOC;

    type Input = Self;
    type Output = SearchTreeOutput;
}

/// Forwarding program bundling `bloomery.tree.search_tree` over [`NativeSearchTree`].
#[derive(Debug, Clone, Copy, Default)]
pub struct SearchTreeProgram;

impl Program for SearchTreeProgram {
    const NAME: ProgramName = SearchTree::NAME;
    const DOC: &'static str = SearchTree::DOC;

    type Mode = Sampled<(CallToolRequest,)>;
    type Input = SearchTreeInput;
    type Result = SearchTreeOutput;

    async fn run(&self, input: &SearchTreeInput, env: &mut Env<Self::Mode>) -> Result<SearchTreeOutput, FaultError> {
        let request = NativeSearchTree { input: input.clone() };
        Ok(env.call_typed(&request).await?)
    }
}
