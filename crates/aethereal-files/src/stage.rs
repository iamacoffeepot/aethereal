//! The job that does one step of a staged write: made by the file capability alone (ADR-0039).

use crate::{FileWritten, Namespace, Storage};
use aethereal_actor::{Bytes, Fault, Job, Runner, Running};
use aethereal_data::{Bound, FilePath};

/// Does one step of the staged write `number` through the host's storage: opens it, writes a part, commits it, or
/// discards it. It is private to this crate, so no actor but [`Files`](crate::Files) and the
/// [`Staged`](crate::Staged) beneath it makes one, and only the number `Files` gave a staged write reaches it.
#[derive(Bound)]
#[kind(name = "aether.files.stage")]
pub struct Stage {
    number: u64,
    step: Step,
}

/// What a [`Stage`] does to its staged write.
#[derive(Bound)]
#[kind(name = "aether.files.stage_step")]
enum Step {
    /// Opens it, for the file at `path` in `namespace`.
    Open { namespace: Namespace, path: FilePath },
    /// Writes `bytes` after what it holds.
    Part { bytes: Bytes },
    /// Lands what it holds as the whole file.
    Commit,
    /// Lets go of what it holds.
    Discard,
}

impl Stage {
    /// Opens the staged write `number` of the file at `path` in `namespace`.
    pub const fn open(number: u64, namespace: Namespace, path: FilePath) -> Self {
        Self { number, step: Step::Open { namespace, path } }
    }

    /// Writes `bytes` after what the staged write `number` holds.
    pub const fn part(number: u64, bytes: Bytes) -> Self {
        Self { number, step: Step::Part { bytes } }
    }

    /// Lands what the staged write `number` holds as the whole file.
    pub const fn commit(number: u64) -> Self {
        Self { number, step: Step::Commit }
    }

    /// Lets go of what the staged write `number` holds.
    pub const fn discard(number: u64) -> Self {
        Self { number, step: Step::Discard }
    }
}

/// It waits on the host's storage, as a write does, so it runs where waiting is polled: a native storage writes on
/// threads of its own and wakes it, and a browser's writes are promises. Once it is done, its part's blob is let go of.
impl Job for Stage {
    type Done = FileWritten;
    const RUNNER: Runner = Runner::Io;

    async fn run(self, job: &mut Running) -> Result<FileWritten, Fault> {
        let Some(storage) = job.service::<dyn Storage>() else {
            return Ok(FileWritten::Unavailable);
        };
        let Self { number, step } = self;
        let written = match step {
            Step::Open { namespace, path } => storage.open_staged(number, namespace, &path).await,
            // The storage writes on threads of its own, or hands the bytes to the page, so it takes a buffer of its own.
            Step::Part { bytes } => storage.write_staged(number, job.read(&bytes).to_vec()).await,
            Step::Commit => storage.commit_staged(number).await,
            Step::Discard => storage.discard_staged(number).await,
        };

        Ok(FileWritten::of(written))
    }
}
