//! The job that reads aggregate storage statistics from the vault (ADR-0063).

use crate::{StatsRead, Vault};
use aethereal_actor::{Fault, Job, Runner, Running};
use aethereal_data::Plain;

/// Reads aggregate storage and content statistics from the host's vault. Private to this crate.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.journal.stats")]
pub struct Stats;

/// What the journal keeps for a storage-stats read it runs: which request it was run for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.journal.reading_stats")]
pub struct ReadingStats {
    pub number: u64,
}

impl Job for Stats {
    type Done = StatsRead;
    const RUNNER: Runner = Runner::Io;

    async fn run(self, job: &mut Running) -> Result<StatsRead, Fault> {
        let Some(vault) = job.service::<dyn Vault>() else {
            return Ok(StatsRead::Failed);
        };
        let read = vault.read_stats().await.map_or(StatsRead::Failed, StatsRead::Read);

        Ok(read)
    }
}
