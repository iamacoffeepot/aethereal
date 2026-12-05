//! The job that reads one kind's schema (ADR-0063).

use crate::actor::vault::Found;
use crate::{SchemaRead, Vault};
use aethereal_actor::{Fault, Job, Runner, Running};
use aethereal_data::{KindId, Plain};

/// Reads the schema of the kind `kind_id` from the host's vault. Private to this crate.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.mobius.journal.describe")]
pub struct Describe {
    pub kind_id: KindId,
}

/// What the journal keeps for a read of a schema it runs: which request it was run for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.mobius.journal.describing")]
pub struct Describing {
    pub number: u64,
}

impl Job for Describe {
    type Done = SchemaRead;
    const RUNNER: Runner = Runner::Io;

    async fn run(self, job: &mut Running) -> Result<SchemaRead, Fault> {
        let Some(vault) = job.service::<dyn Vault>() else {
            return Ok(SchemaRead::Failed);
        };
        let read = match vault.read_schema(self.kind_id).await {
            Ok(Found::Found(schema)) => SchemaRead::Found(schema),
            Ok(Found::Missing) => SchemaRead::Missing,
            Err(_) => SchemaRead::Failed,
        };

        Ok(read)
    }
}
