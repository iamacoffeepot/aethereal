//! The job that copies entries into a launch's `Code` (ADR-0040).

use aethereal_data::Digest;

use crate::Stockroom;
use aethereal_actor::{Fault, Job, Runner, Running};
use aethereal_data::Plain;

/// Copies each of `hashes`' entries to `<hash>.wasm` in the `Code` of the launch numbered `launch`. Private to this
/// crate, so no actor but [`Store`](crate::Store) writes in a `Code`.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.store.deliver")]
pub struct Deliver {
    /// The launch whose `Code` they go in.
    pub launch: u64,
    /// Each distinct entry to copy.
    pub hashes: Vec<Digest>,
}

/// What the store keeps for a placing it runs: nothing, as it runs one job at a time and keeps the place it is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.store.delivering")]
pub struct Delivering;

/// What became of a [`Deliver`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.store.delivered")]
pub enum Delivered {
    /// Every entry is in place.
    Done,
    /// The host serves no stockroom, or could not place every entry.
    Failed,
}

impl Job for Deliver {
    type Done = Delivered;
    const RUNNER: Runner = Runner::Io;

    async fn run(self, job: &mut Running) -> Result<Delivered, Fault> {
        let Some(room) = job.service::<dyn Stockroom>() else {
            return Ok(Delivered::Failed);
        };
        let delivered = match room.place(self.launch, self.hashes).await {
            Ok(()) => Delivered::Done,
            Err(_) => Delivered::Failed,
        };

        Ok(delivered)
    }
}
