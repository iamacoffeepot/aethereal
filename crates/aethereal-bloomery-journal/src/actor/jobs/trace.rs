//! The job that reads what one artifact cites (ADR-0063).

use crate::actor::vault::Found;
use crate::{ArtifactCitationsRead, Vault};
use aethereal_actor::{Fault, Job, Runner, Running};
use aethereal_data::{Digest, Plain, to_bytes};

/// Reads what the artifact `digest` names cites from the host's vault, and puts the citations as a blob. Private to
/// this crate.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.journal.trace")]
pub struct Trace {
    pub digest: Digest,
}

/// What the journal keeps for a read of citations it runs: which request it was run for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.journal.tracing")]
pub struct Tracing {
    pub number: u64,
}

impl Job for Trace {
    type Done = ArtifactCitationsRead;
    const RUNNER: Runner = Runner::Io;

    async fn run(self, job: &mut Running) -> Result<ArtifactCitationsRead, Fault> {
        let Some(vault) = job.service::<dyn Vault>() else {
            return Ok(ArtifactCitationsRead::Failed);
        };
        let citations = match vault.read_artifact_citations(self.digest).await {
            Ok(Found::Found(citations)) => citations,
            Ok(Found::Missing) => return Ok(ArtifactCitationsRead::Missing),
            Err(_) => return Ok(ArtifactCitationsRead::Failed),
        };
        let Ok(bytes) = to_bytes(&citations) else {
            return Ok(ArtifactCitationsRead::Failed);
        };

        Ok(ArtifactCitationsRead::Found { citations: job.put(bytes) })
    }
}
