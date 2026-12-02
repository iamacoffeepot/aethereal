//! The job that states a file: made by the file capability alone (ADR-0032).

use crate::{FileStat, Namespace, Stat, Storage, Unread};
use aethereal_actor::{Fault, Job, Runner, Running};
use aethereal_data::{FilePath, Plain};

/// Finds how many bytes the file at `path` in `namespace` holds, and when it last changed, through the host's storage,
/// without reading it. It is private to this crate, so no actor but [`Files`](crate::Files) makes one, and what an
/// actor learns of a file goes through the one actor that checks it. It is named for what it does, as `Load` is.
#[derive(Plain)]
#[kind(name = "aether.files.inspect")]
pub struct Inspect {
    namespace: Namespace,
    path: FilePath,
}

impl Inspect {
    pub const fn new(namespace: Namespace, path: FilePath) -> Self {
        Self { namespace, path }
    }
}

/// It waits on the host's storage, as a read does, so it runs where waiting is polled: a native storage asks the disk
/// on threads of its own and wakes it, and a browser's is a promise. It reads no bytes, so it is lent no buffer.
impl Job for Inspect {
    type Done = FileStat;
    const RUNNER: Runner = Runner::Io;

    async fn run(self, job: &mut Running) -> Result<FileStat, Fault> {
        let Some(storage) = job.service::<dyn Storage>() else {
            return Ok(FileStat::Unavailable);
        };
        let done = match storage.stat(self.namespace, &self.path).await {
            Ok(Stat { bytes, modified }) => FileStat::Found { bytes, modified },
            Err(Unread::Missing) => FileStat::Missing,
            Err(Unread::Unavailable) => FileStat::Unavailable,
            Err(Unread::Failed) => FileStat::Failed,
        };

        Ok(done)
    }
}
