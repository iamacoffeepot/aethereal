//! The job that prunes entries and writes records (ADR-0039).

use crate::Stockroom;
use crate::record::Recorded;
use crate::stockroom::RecordFile;
use aethereal_actor::{Bytes, Fault, Job, Runner, Running};
use aethereal_data::Digest;
use aethereal_data::{Bound, Plain, to_bytes};

/// Removes the entries `prune` names, then writes each of `records` and the names file. Private to this crate.
///
/// The names file is every name the store keeps, so it grows with the store: it is carried as the blob of its bytes,
/// encoded once by the store and written as they are, which no limit on mail bounds (ADR-0042).
#[derive(Debug, Bound)]
#[kind(name = "aether.store.shelve")]
pub struct Shelve {
    /// The entries to remove, bytes and record.
    pub prune: Vec<Digest>,
    /// The records to write.
    pub records: Vec<Recorded>,
    /// The names file's bytes: every name, and its hash, as [`Names`](crate::record::Names).
    pub names: Bytes,
}

/// What the store keeps for a write it runs: nothing, as it runs one at a time.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.store.shelving")]
pub struct Shelving;

/// What became of a [`Shelve`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.store.shelved")]
pub enum Shelved {
    /// Every entry asked is removed, and every record written.
    Done,
    /// The host serves no stockroom, or could not remove or write all of it.
    Failed,
}

impl Job for Shelve {
    type Done = Shelved;
    const RUNNER: Runner = Runner::Io;

    async fn run(self, job: &mut Running) -> Result<Shelved, Fault> {
        let Some(room) = job.service::<dyn Stockroom>() else {
            return Ok(Shelved::Failed);
        };
        let files: Result<Vec<RecordFile>, _> = self
            .records
            .iter()
            .map(|Recorded { hash, record }| to_bytes(record).map(|bytes| RecordFile { hash: *hash, bytes }))
            .collect();
        let Ok(files) = files else {
            return Ok(Shelved::Failed);
        };
        // The stockroom writes on threads of its own, so it takes a buffer of its own.
        let names = job.read(&self.names).to_vec();
        let pruned = room.prune(self.prune).await;
        let written = room.write(files, names).await;
        let shelved = match (pruned, written) {
            (Ok(()), Ok(())) => Shelved::Done,
            _ => Shelved::Failed,
        };

        Ok(shelved)
    }
}
