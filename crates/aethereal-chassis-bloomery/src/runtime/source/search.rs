//! Native `Vault`-backed Merkle tree search and batched tree-edit jobs for [`SourceTools`](super::SourceTools).

use aethereal_actor::{Fault, Job, Runner, Running};
use aethereal_bloomery_journal::{KindSchema, Vault};
use aethereal_bloomery_programs::{ApplyTreeEdits, TreeEditsApplied};
use aethereal_bloomery_tree::programs::{SearchTreeInput, SearchTreeOutput, edit_files_in_vault, search_tree_in_vault};
use aethereal_data::{KindId, Plain, Str, text};
use std::collections::BTreeMap;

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

/// I/O job applying batched file edits over the host [`Vault`] and durably staging every new blob and Merkle tree node
/// directly into the vault without emitting a synthetic empty-events `Journal` batch.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.source_tools.apply_tree_edits_job")]
pub struct ApplyTreeEditsJob {
    pub input: ApplyTreeEdits,
    /// Host wall-clock timestamp in milliseconds recorded alongside staged vault artifacts.
    pub recorded_at_millis: u64,
}

/// Context kept by [`SourceTools`](super::SourceTools) for an in-flight [`ApplyTreeEditsJob`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.source_tools.applying_edits")]
pub struct ApplyingEdits {
    pub call: u64,
}

/// Outcome of [`ApplyTreeEditsJob`].
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.source_tools.apply_tree_edits_done")]
pub enum ApplyTreeEditsDone {
    /// Edits applied and all newly created blobs and Merkle tree nodes staged durably in the vault.
    Applied(TreeEditsApplied),
    /// Editing or vault staging failed with a user-visible detail.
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
        let (new_tree, batch, inferred_crate_dir) = match edit_files_in_vault(vault, self.input.tree, &pairs).await {
            Ok(edited) => edited,
            Err(error) => return Ok(ApplyTreeEditsDone::Failed(text!("{error}"))),
        };

        let (artifacts, _, schemas) = batch.into_parts();
        let schema_by_id: BTreeMap<KindId, KindSchema> =
            schemas.into_iter().map(|schema| (schema.kind_id, schema)).collect();
        for artifact in artifacts {
            let reference = artifact.reference();
            let Some(schema) = schema_by_id.get(&reference.kind_id()) else {
                return Ok(ApplyTreeEditsDone::Failed(text!(
                    "missing schema for staged tree artifact `{:?}`",
                    reference.kind_key()
                )));
            };
            let staged = vault.stage(schema.clone(), artifact.payload().to_vec(), self.recorded_at_millis).await;
            let Ok(kept) = staged else {
                return Ok(ApplyTreeEditsDone::Failed(Str::from_static("vault failed to stage edited tree artifact")));
            };
            if kept.digest != reference.digest() {
                return Ok(ApplyTreeEditsDone::Failed(Str::from_static(
                    "vault staged digest mismatch for edited tree artifact",
                )));
            }
        }

        Ok(ApplyTreeEditsDone::Applied(TreeEditsApplied { new_tree, edits_applied, inferred_crate_dir }))
    }
}
