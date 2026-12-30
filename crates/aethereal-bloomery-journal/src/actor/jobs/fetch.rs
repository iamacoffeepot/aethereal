//! The jobs that read one or many artifacts, checking their bytes as they do (ADR-0063).

use crate::actor::vault::{Found, Stored};
use crate::{ArtifactRead, ArtifactsRead, Vault};
use aethereal_actor::{Fault, Job, Runner, Running};
use aethereal_data::{Digest, Plain, verify_framed};
use alloc::vec::Vec;

/// Reads the artifact `digest` names from the host's vault, checks its framed bytes against `digest` and the kind the
/// vault recorded, and puts its payload as a blob. Private to this crate, so every artifact read is checked: a vault's
/// disk that rots, or a file changed behind it, is answered corrupt, never read as the artifact.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.journal.fetch")]
pub struct Fetch {
    pub digest: Digest,
}

/// What the journal keeps for a read of an artifact it runs: which request it was run for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.journal.fetching")]
pub struct Fetching {
    pub number: u64,
}

impl Job for Fetch {
    type Done = ArtifactRead;
    const RUNNER: Runner = Runner::Io;

    async fn run(self, job: &mut Running) -> Result<ArtifactRead, Fault> {
        let Some(vault) = job.service::<dyn Vault>() else {
            return Ok(ArtifactRead::Failed);
        };
        let stored = match vault.read_artifact(self.digest).await {
            Ok(Found::Found(stored)) => stored,
            Ok(Found::Missing) => return Ok(ArtifactRead::Missing),
            Err(_) => return Ok(ArtifactRead::Failed),
        };

        Ok(verify_and_put(self.digest, stored, job))
    }
}

/// Reads every artifact in `digests` in one batch from the host's vault, checking each artifact's framed bytes against
/// its digest and kind before putting its payload as a blob.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.journal.fetch_many")]
pub struct FetchMany {
    pub digests: Vec<Digest>,
}

/// What the journal keeps for a batched read of artifacts it runs: which request it was run for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.journal.fetching_many")]
pub struct FetchingMany {
    pub number: u64,
}

impl Job for FetchMany {
    type Done = ArtifactsRead;
    const RUNNER: Runner = Runner::Io;

    async fn run(self, job: &mut Running) -> Result<ArtifactsRead, Fault> {
        if self.digests.is_empty() {
            return Ok(ArtifactsRead::Read { items: Vec::new() });
        }
        let Some(vault) = job.service::<dyn Vault>() else {
            return Ok(ArtifactsRead::Failed);
        };
        let Ok(found) = vault.read_artifacts(self.digests.clone()).await else {
            return Ok(ArtifactsRead::Failed);
        };
        if found.len() != self.digests.len() {
            return Ok(ArtifactsRead::Failed);
        }

        let mut items = Vec::with_capacity(found.len());
        for (digest, entry) in self.digests.into_iter().zip(found) {
            let item = match entry {
                Found::Found(stored) => verify_and_put(digest, stored, job),
                Found::Missing => ArtifactRead::Missing,
            };
            items.push(item);
        }

        Ok(ArtifactsRead::Read { items })
    }
}

/// Verifies `stored` against `digest` and puts its verified payload as a blob.
fn verify_and_put(digest: Digest, Stored { kind_key, kind_id, framed }: Stored, job: &mut Running) -> ArtifactRead {
    let Ok(payload) = verify_framed(&framed, digest, kind_key, kind_id) else {
        return ArtifactRead::Corrupt;
    };

    ArtifactRead::Found { kind_key, kind_id, payload: job.put(payload) }
}
