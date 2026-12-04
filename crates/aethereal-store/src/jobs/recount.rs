//! The job that reads what the stockroom keeps, as the store begins (ADR-0039).

use crate::Stockroom;
use crate::record::{Names, RECORD_BUDGET_BYTES, Record, Recorded};
use crate::stockroom::{NamesFile, RecordFile, Shelf};
use aethereal_actor::{Bytes, Fault, Job, Runner, Running};
use aethereal_data::Digest;
use aethereal_data::{Bound, Budget, Plain, from_bytes, to_bytes};

/// Reads every record and the names file, and removes each entry whose record does not read. Private to this crate,
/// as each of the store's jobs is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.store.recount")]
pub struct Recount;

/// What the store keeps for its recount: nothing, as it runs one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.store.counting")]
pub struct Counting;

/// What a [`Recount`] found. The entries and the names grow with the store, so each is carried as the blob of its
/// bytes, which no limit on mail bounds (ADR-0042), and the store reads them as it opens.
#[derive(Debug, Bound)]
#[kind(name = "aether.store.counted")]
pub enum Counted {
    /// Every entry whose record reads, and every name.
    Read {
        /// The entries, in no order, as a `Vec<Recorded>`.
        entries: Bytes,
        /// The names file's bytes, as [`Names`], which may point at an entry no longer kept: those of no names when
        /// none was written.
        names: Bytes,
    },
    /// The host serves no stockroom, or could not read it. A names file that does not read is found by the store.
    Failed,
}

impl Job for Recount {
    type Done = Counted;
    const RUNNER: Runner = Runner::Io;

    async fn run(self, job: &mut Running) -> Result<Counted, Fault> {
        let Some(room) = job.service::<dyn Stockroom>() else {
            return Ok(Counted::Failed);
        };
        let Ok(Shelf { records, names }) = room.count().await else {
            return Ok(Counted::Failed);
        };
        let names = match names {
            NamesFile::Absent => to_bytes(&Names::default())?,
            NamesFile::Read(bytes) => bytes,
        };
        let (entries, unread) = read(records);
        let entries = to_bytes(&entries)?;
        // An entry left unread is not indexed, so one whose removal fails is only tried again at the next recount.
        let _ = room.prune(unread).await;

        Ok(Counted::Read { entries: job.put(entries), names: job.put(names) })
    }
}

/// Each entry whose record reads, with its record, and the hash of each whose record does not.
fn read(records: Vec<RecordFile>) -> (Vec<Recorded>, Vec<Digest>) {
    let mut entries = Vec::with_capacity(records.len());
    let mut unread = Vec::new();
    for RecordFile { hash, bytes } in records {
        match from_bytes::<Record>(&bytes, &mut Budget::new(RECORD_BUDGET_BYTES)) {
            Ok(record) => entries.push(Recorded { hash, record }),
            Err(_) => unread.push(hash),
        }
    }

    (entries, unread)
}
