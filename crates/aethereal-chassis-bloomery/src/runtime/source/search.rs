//! Native `Vault`-backed Merkle tree search job for [`SourceTools`](super::SourceTools).

use aethereal_actor::{Bytes, Fault, Job, Runner, Running};
use aethereal_bloomery_journal::Vault;
use aethereal_bloomery_tree::programs::{SearchTreeInput, SearchTreeOutput, search_tree_in_vault};
use aethereal_data::{Bound, Plain, Str, text};

/// I/O job running [`search_tree_in_vault`] directly against the host [`Vault`] without WASM round-trips.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.source_tools.search_tree_job")]
pub struct SearchTreeJob {
    pub input: SearchTreeInput,
}

/// What [`SourceTools`](super::SourceTools) keeps for an in-flight [`SearchTreeJob`]: which call it answers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.source_tools.searching")]
pub struct Searching {
    pub call: u64,
}

/// Outcome of [`SearchTreeJob`].
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.source_tools.search_tree_done")]
pub enum SearchTreeDone {
    /// Search completed cleanly.
    Found(SearchTreeOutput),
    /// Search failed with a user-visible detail.
    Failed(Str),
}

impl Job for SearchTreeJob {
    type Done = SearchTreeDone;
    const RUNNER: Runner = Runner::Io;

    async fn run(self, job: &mut Running) -> Result<SearchTreeDone, Fault> {
        let Some(vault) = job.service::<dyn Vault>() else {
            return Ok(SearchTreeDone::Failed(Str::from_static("journal vault service is unavailable")));
        };

        let result = match search_tree_in_vault(vault, &self.input).await {
            Ok(output) => SearchTreeDone::Found(output),
            Err(error) => SearchTreeDone::Failed(text!("{error}")),
        };

        Ok(result)
    }
}

use aethereal_bloomery_programs::{ApplyTreeEdits, TreeEditsApplied};
use aethereal_bloomery_tree::programs::edit_files_in_vault;
use aethereal_data::to_bytes;

/// I/O job applying batched file edits over the host [`Vault`] and staging the resulting tree batch for `Journal`.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.source_tools.apply_tree_edits_job")]
pub struct ApplyTreeEditsJob {
    pub input: ApplyTreeEdits,
}

/// Context kept by [`SourceTools`](super::SourceTools) for an in-flight [`ApplyTreeEditsJob`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.source_tools.applying_edits")]
pub struct ApplyingEdits {
    pub call: u64,
}

/// Outcome of [`ApplyTreeEditsJob`].
#[derive(Debug, Clone, Bound)]
#[kind(name = "bloomery.source_tools.apply_tree_edits_done")]
pub enum ApplyTreeEditsDone {
    /// Edits applied cleanly; `batch` holds encoded journal artifacts to append when non-empty.
    Applied { output: TreeEditsApplied, batch: Option<Bytes> },
    /// Editing failed with a user-visible detail.
    Failed(Str),
}

impl Job for ApplyTreeEditsJob {
    type Done = ApplyTreeEditsDone;
    const RUNNER: Runner = Runner::Io;

    async fn run(self, job: &mut Running) -> Result<ApplyTreeEditsDone, Fault> {
        let Some(vault) = job.service::<dyn Vault>() else {
            return Ok(ApplyTreeEditsDone::Failed(Str::from_static("journal vault service is unavailable")));
        };

        let pairs: Vec<_> = self.input.edits.iter().map(|patch| (patch.path.clone(), patch.edit.clone())).collect();
        let edits_applied = u32::try_from(pairs.len()).unwrap_or(u32::MAX);
        let outcome = match edit_files_in_vault(vault, self.input.tree, &pairs).await {
            Ok((new_tree, batch, inferred_crate_dir)) => {
                let output = TreeEditsApplied { new_tree, edits_applied, inferred_crate_dir };
                if batch.artifacts().is_empty() {
                    ApplyTreeEditsDone::Applied { output, batch: None }
                } else {
                    match to_bytes(&batch) {
                        Ok(bytes) => ApplyTreeEditsDone::Applied { output, batch: Some(job.put(bytes)) },
                        Err(error) => ApplyTreeEditsDone::Failed(text!("failed to encode edit batch: {error}")),
                    }
                }
            }
            Err(error) => ApplyTreeEditsDone::Failed(text!("{error}")),
        };

        Ok(outcome)
    }
}
