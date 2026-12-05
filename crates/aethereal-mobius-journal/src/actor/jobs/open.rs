//! The job that opens the vault, as the journal begins (ADR-0063).

use crate::{Seq, Vault};
use aethereal_actor::{Fault, Job, Runner, Running};
use aethereal_data::Plain;

/// Opens the host's vault and reads the log's head. Private to this crate.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.mobius.journal.open")]
pub struct Open;

/// What the journal keeps for the opening it runs: nothing, as it runs one, as it begins.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.mobius.journal.opening")]
pub struct Opening;

/// What became of an [`Open`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.mobius.journal.opened")]
pub enum Opened {
    /// The vault is open, and its log's head is `head`.
    Open {
        /// The log's head.
        head: Seq,
    },
    /// The host serves no vault, or could not open it.
    Failed,
}

impl Job for Open {
    type Done = Opened;
    const RUNNER: Runner = Runner::Io;

    async fn run(self, job: &mut Running) -> Result<Opened, Fault> {
        let Some(vault) = job.service::<dyn Vault>() else {
            return Ok(Opened::Failed);
        };
        Ok(vault.open().await.map_or(Opened::Failed, |head| Opened::Open { head }))
    }
}
