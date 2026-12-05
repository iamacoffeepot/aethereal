//! The job that reads one artifact, checking its bytes as it does (ADR-0063).

use crate::actor::vault::{Found, Stored};
use crate::{ArtifactRead, Vault, framing};
use aethereal_actor::{Fault, Job, Runner, Running};
use aethereal_data::{Digest, Plain};

/// Reads the artifact `digest` names from the host's vault, checks its framed bytes against `digest` and the kind the
/// vault recorded, and puts its payload as a blob. Private to this crate, so every artifact read is checked: a vault's
/// disk that rots, or a file changed behind it, is answered corrupt, never read as the artifact.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.mobius.journal.fetch")]
pub struct Fetch {
    pub digest: Digest,
}

/// What the journal keeps for a read of an artifact it runs: which request it was run for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.mobius.journal.fetching")]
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
        let Stored { kind_key, kind_id, framed } = stored;
        let Ok(payload) = framing::verify(&framed, self.digest, kind_id) else {
            return Ok(ArtifactRead::Corrupt);
        };

        Ok(ArtifactRead::Found { kind_key, kind_id, payload: job.put(payload) })
    }
}
