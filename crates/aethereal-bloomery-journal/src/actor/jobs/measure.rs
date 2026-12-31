//! The jobs that read what the vault recorded of one or many artifacts, and none of their bytes (ADR-0063).

use crate::actor::vault::{Found, StoredStat};
use crate::{ArtifactStat, ArtifactsStat, Vault};
use aethereal_actor::{Fault, Job, Runner, Running};
use aethereal_data::{Digest, KIND_PREFIX_BYTES, Plain};
use alloc::vec::Vec;

/// Reads what the host's vault recorded of the artifact `digest` names.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.journal.measure")]
pub struct Measure {
    pub digest: Digest,
}

/// What the journal keeps for a stat of an artifact it runs: which request it was run for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.journal.measuring")]
pub struct Measuring {
    pub number: u64,
}

impl Job for Measure {
    type Done = ArtifactStat;
    const RUNNER: Runner = Runner::Io;

    async fn run(self, job: &mut Running) -> Result<ArtifactStat, Fault> {
        let Some(vault) = job.service::<dyn Vault>() else {
            return Ok(ArtifactStat::Failed);
        };

        Ok(vault.stat_artifact(self.digest).await.map_or(ArtifactStat::Failed, stated))
    }
}

/// Reads what the host's vault recorded of every artifact in `digests`, in one batch.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.journal.measure_many")]
pub struct MeasureMany {
    pub digests: Vec<Digest>,
}

/// What the journal keeps for a batched stat of artifacts it runs: which request it was run for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.journal.measuring_many")]
pub struct MeasuringMany {
    pub number: u64,
}

impl Job for MeasureMany {
    type Done = ArtifactsStat;
    const RUNNER: Runner = Runner::Io;

    async fn run(self, job: &mut Running) -> Result<ArtifactsStat, Fault> {
        let Some(vault) = job.service::<dyn Vault>() else {
            return Ok(ArtifactsStat::Failed);
        };
        let asked = self.digests.len();
        let Ok(found) = vault.stat_artifacts(self.digests).await else {
            return Ok(ArtifactsStat::Failed);
        };
        if found.len() != asked {
            return Ok(ArtifactsStat::Failed);
        }

        Ok(ArtifactsStat::Read { items: found.into_iter().map(stated).collect() })
    }
}

/// What `found` answers a stat: failed when the vault recorded fewer bytes than the kind every artifact is framed with.
fn stated(found: Found<StoredStat>) -> ArtifactStat {
    let Found::Found(StoredStat { kind_key, kind_id, framed_bytes, recorded_at_millis }) = found else {
        return ArtifactStat::Missing;
    };
    let Some(payload_bytes) = framed_bytes.checked_sub(KIND_PREFIX_BYTES as u64) else {
        return ArtifactStat::Failed;
    };

    ArtifactStat::Found { kind_key, kind_id, payload_bytes, recorded_at_millis }
}
