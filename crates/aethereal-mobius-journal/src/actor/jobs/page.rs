//! The job that reads a page of the log (ADR-0063).

use crate::EntryPage as Read;
use crate::{EntriesRead, Seq, Vault};
use aethereal_actor::{Fault, Job, Runner, Running};
use aethereal_data::{Plain, to_bytes};

/// Reads at most `limit` entries after `since` from the host's vault, and puts them as a blob. Private to this crate,
/// so `limit` is always within the journal's `most_read_entries`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.mobius.journal.page")]
pub struct Page {
    pub since: Seq,
    pub limit: u32,
}

/// What the journal keeps for a read of the log it runs: which request it was run for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.mobius.journal.paging")]
pub struct Paging {
    pub number: u64,
}

impl Job for Page {
    type Done = EntriesRead;
    const RUNNER: Runner = Runner::Io;

    async fn run(self, job: &mut Running) -> Result<EntriesRead, Fault> {
        let Some(vault) = job.service::<dyn Vault>() else {
            return Ok(EntriesRead::Failed);
        };
        let Ok(Read { entries, head }) = vault.read_entries(self.since, self.limit).await else {
            return Ok(EntriesRead::Failed);
        };
        let Ok(bytes) = to_bytes(&entries) else {
            return Ok(EntriesRead::Failed);
        };

        Ok(EntriesRead::Read { entries: job.put(bytes), head })
    }
}
