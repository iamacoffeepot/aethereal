//! The job that copies an entry to a launch copy, a file to run, and makes the launch's empty `Code` (ADR-0040).

use crate::{LaunchCopy, Stockroom};
use aethereal_actor::{Fault, Job, Runner, Running};
use aethereal_data::Digest;
use aethereal_data::{Plain, Str};

/// Copies the entry `hash` to the launch copy `copy`, marked executable, and makes the `Code` of the launch numbered
/// `launch`, empty. Private to this crate, so no actor but [`Store`](crate::Store) makes one.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.store.issue")]
pub struct Issue {
    /// The entry.
    pub hash: Digest,
    /// The launch copy's file name, unique among those the store has not removed.
    pub copy: LaunchCopy,
    /// The launch's number, which names its `Code`.
    pub launch: u64,
}

/// What the store keeps for a launch copy it makes: nothing, as it runs one job at a time and keeps the launch it is
/// for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.store.issuing")]
pub struct Issuing;

/// What became of an [`Issue`].
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.store.issued")]
pub enum Issued {
    /// The launch copy and its `Code` are made.
    Ready {
        /// The launch copy's absolute path on the host's machine.
        program: Str,
        /// The absolute path of the launch's `Code`.
        code: Str,
    },
    /// The host serves no stockroom, or could not make the copy or its `Code`.
    Failed,
}

impl Job for Issue {
    type Done = Issued;
    const RUNNER: Runner = Runner::Io;

    async fn run(self, job: &mut Running) -> Result<Issued, Fault> {
        let Some(room) = job.service::<dyn Stockroom>() else {
            return Ok(Issued::Failed);
        };
        let Ok(program) = room.launch(self.hash, self.copy).await else {
            return Ok(Issued::Failed);
        };
        // The paths are made on the host's machine as `String`s: each is taken as it is, copied once when it is longer
        // than a `Str` holds inline.
        let issued = room.open_code(self.launch).await.map_or(Issued::Failed, |code| Issued::Ready {
            program: Str::from_owned(program),
            code: Str::from_owned(code),
        });

        Ok(issued)
    }
}
