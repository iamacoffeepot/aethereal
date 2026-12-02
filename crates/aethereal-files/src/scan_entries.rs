//! The job that lists the files written in a namespace: made by the file capability alone (ADR-0032).

use crate::{EntriesListed, Namespace, Storage, Unlisted};
use aethereal_actor::{Fault, Job, Runner, Running};
use aethereal_data::{FilePath, Plain};

/// Lists every file written in `namespace` beneath `prefix`, or the whole namespace with none, through the host's
/// storage. It is private to this crate, as `Scan` is, so no actor but [`Files`](crate::Files) makes one, and what an
/// actor lists goes through the one actor that checks it.
#[derive(Plain)]
#[kind(name = "aether.files.scan_entries")]
pub struct ScanEntries {
    namespace: Namespace,
    prefix: Option<FilePath>,
}

impl ScanEntries {
    pub const fn new(namespace: Namespace, prefix: Option<FilePath>) -> Self {
        Self { namespace, prefix }
    }
}

/// It waits on the host's storage as `Scan` does, so it runs where waiting is polled: a native storage walks the
/// directory on threads of its own and wakes it, and a browser's walk of the origin private file system is promises.
impl Job for ScanEntries {
    type Done = EntriesListed;
    const RUNNER: Runner = Runner::Io;

    async fn run(self, job: &mut Running) -> Result<EntriesListed, Fault> {
        let Some(storage) = job.service::<dyn Storage>() else {
            return Ok(EntriesListed::Unavailable);
        };
        let listed = storage.list_entries(self.namespace, self.prefix.as_ref()).await;
        let done = match listed {
            Ok(entries) => EntriesListed::Listed { entries },
            Err(Unlisted::NotListed) => EntriesListed::NotListed,
            Err(Unlisted::Missing) => EntriesListed::Missing,
            Err(Unlisted::Unavailable) => EntriesListed::Unavailable,
            Err(Unlisted::Failed) => EntriesListed::Failed,
        };

        Ok(done)
    }
}
