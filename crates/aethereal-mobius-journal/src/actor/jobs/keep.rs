//! The job that keeps one leaf artifact, staged ahead of the append that cites it (ADR-0063).

use crate::actor::vault::Kept;
use crate::{Blob, KindSchema, Ref, StagePayload, Staged, Text, Vault};
use aethereal_actor::{Fault, Job, Runner, Running};
use aethereal_data::{Bound, Kind, Plain, to_bytes};
use alloc::string::String;

/// Keeps `payload` as a [`Blob`] or a [`Text`] in the host's vault. Private to this crate, so the kind an artifact is
/// kept as is always the one its payload is written in.
#[derive(Bound)]
#[kind(name = "aether.mobius.journal.keep")]
pub struct Keep {
    pub payload: StagePayload,
    /// When it is kept, by the host's wall clock.
    pub recorded_at_millis: u64,
    /// The most bytes its plain bytes may hold, as an artifact appended inline is held to.
    pub most_artifact_bytes: u64,
}

/// What the journal keeps for a staging it runs: which request it was run for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.mobius.journal.keeping")]
pub struct Keeping {
    pub number: u64,
}

impl Job for Keep {
    type Done = Staged;
    const RUNNER: Runner = Runner::Io;

    async fn run(self, job: &mut Running) -> Result<Staged, Fault> {
        let Some(vault) = job.service::<dyn Vault>() else {
            return Ok(Staged::Failed);
        };
        // The vault keeps the bytes on threads of its own, so it is handed a buffer of its own.
        let Self { payload, recorded_at_millis, most_artifact_bytes } = self;
        let staged = match &payload {
            StagePayload::Bytes(bytes) => {
                keep(vault, &Blob(job.read(bytes).to_vec()), recorded_at_millis, most_artifact_bytes).await
            }
            StagePayload::Utf8(text) => {
                keep(vault, &Text(String::from(job.read_utf8(text))), recorded_at_millis, most_artifact_bytes).await
            }
        };

        Ok(staged)
    }
}

/// Keeps `value` in `vault`, recorded at `recorded_at_millis`, and answers with the reference to it: too large, and not
/// kept, when its plain bytes hold more than `most_bytes`.
async fn keep<K: Kind + Plain>(vault: &dyn Vault, value: &K, recorded_at_millis: u64, most_bytes: u64) -> Staged {
    let Ok(payload) = to_bytes(value) else {
        return Staged::Failed;
    };

    if u64::try_from(payload.len()).unwrap_or(u64::MAX) > most_bytes {
        return Staged::TooLarge;
    }

    match vault.stage(KindSchema::of::<K>(), payload, recorded_at_millis).await {
        Ok(Kept { digest, fresh }) => Staged::Stored { reference: Ref::<K>::from_digest(digest).erase(), fresh },
        Err(_) => Staged::Failed,
    }
}
