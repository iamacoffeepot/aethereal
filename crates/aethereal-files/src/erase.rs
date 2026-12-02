//! The job that removes a file: made by the file capability alone (ADR-0032).

use crate::{FileRemoved, Namespace, Storage, Unremoved};
use aethereal_actor::{Fault, Job, Runner, Running};
use aethereal_data::{FilePath, Plain};

/// Removes the file at `path` in `namespace` through the host's storage. It is private to this crate, so no actor but
/// [`Files`](crate::Files) makes one, and what an actor removes goes through the one actor that checks it. It is named
/// for what it does, as `Load` and `Save` are; the namespace it removes from is one written, [`Namespace::Save`] or
/// [`Namespace::Cache`].
#[derive(Plain)]
#[kind(name = "aether.files.erase")]
pub struct Erase {
    namespace: Namespace,
    path: FilePath,
}

impl Erase {
    pub const fn new(namespace: Namespace, path: FilePath) -> Self {
        Self { namespace, path }
    }
}

/// It waits on the host's storage, as a write does, so it runs where waiting is polled: a native storage removes on
/// threads of its own and wakes it, and a browser's removal is a promise.
impl Job for Erase {
    type Done = FileRemoved;
    const RUNNER: Runner = Runner::Io;

    async fn run(self, job: &mut Running) -> Result<FileRemoved, Fault> {
        let Some(storage) = job.service::<dyn Storage>() else {
            return Ok(FileRemoved::Unavailable);
        };
        let removed = storage.remove(self.namespace, &self.path).await;
        let done = match removed {
            Ok(()) => FileRemoved::Removed,
            Err(Unremoved::Missing) => FileRemoved::Missing,
            Err(Unremoved::ReadOnly) => FileRemoved::ReadOnly,
            Err(Unremoved::Unavailable) => FileRemoved::Unavailable,
            Err(Unremoved::Failed) => FileRemoved::Failed,
        };

        Ok(done)
    }
}
