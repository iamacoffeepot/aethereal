//! The job that reads a range of a file: made by the file capability alone (ADR-0032).

use crate::{ByteRange, Namespace, Part, RangeRead, ReadPart, Storage, Unread};
use aethereal_actor::{Fault, Fills, Job, Runner, Running};
use aethereal_data::{FilePath, Plain};

/// Reads the bytes of `range` of the file at `path` in `namespace` from the host's storage, and puts them as a blob,
/// with how many bytes the whole file holds. It is private to this crate, as `Load` is, so what an
/// actor reads goes through the one actor that checks it, and it fills buffers as `Load` does (ADR-0042).
#[derive(Plain)]
#[kind(name = "aether.files.load_range")]
pub struct LoadRange {
    namespace: Namespace,
    path: FilePath,
    offset: u64,
    bytes: u64,
}

impl LoadRange {
    pub const fn new(namespace: Namespace, path: FilePath, range: ByteRange) -> Self {
        Self { namespace, path, offset: range.offset, bytes: range.bytes }
    }
}

/// It waits on the host's storage as `Load` does, so it runs where waiting is polled. Only the storage learns how many
/// bytes of the range the file holds, so it is handed the buffer the job was lent to take from, and gives back what it
/// does not take.
impl Job for LoadRange {
    type Done = RangeRead;
    const RUNNER: Runner = Runner::Io;
    const FILLS: Fills = Fills::Buffers;

    async fn run(self, job: &mut Running) -> Result<RangeRead, Fault> {
        let lent = job.lent();
        let Some(storage) = job.service::<dyn Storage>() else {
            job.give_back(lent);
            return Ok(RangeRead::Unavailable);
        };
        let range = ByteRange { offset: self.offset, bytes: self.bytes };
        let ReadPart { part, lent } = storage.read_range(self.namespace, &self.path, range, lent).await;
        job.give_back(lent);
        let done = match part {
            Ok(Part { bytes, total_bytes }) => RangeRead::Read { bytes: job.put(bytes), total_bytes },
            Err(Unread::Missing) => RangeRead::Missing,
            Err(Unread::Unavailable) => RangeRead::Unavailable,
            Err(Unread::Failed) => RangeRead::Failed,
        };

        Ok(done)
    }
}
