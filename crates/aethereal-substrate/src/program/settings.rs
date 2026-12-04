//! The engine's section of the configuration, which every host reads (ADR-0028, ADR-0029).

use crate::engine::{MOST_FLUSH_STEPS, MOST_KEPT_BYTES};
use crate::{Engine, MOST_LOGGED, MOST_RECENT, Setup};
use aethereal_actor::ARENA_BYTES;
use aethereal_data::Plain;
use core::num::{NonZeroU32, NonZeroUsize};

/// The name of the engine's section.
pub const ENGINE: &str = "engine";

/// The name of the host's own section: how the program is run.
pub const RUNNING: &str = "running";

/// The engine's settings: its sizes, and the threads that run its steps (ADR-0028).
#[derive(Plain, Debug, Clone, PartialEq, Eq)]
#[kind(name = "aether.engine.settings")]
#[settings]
pub struct EngineSettings {
    /// The threads that run a step, the host's own among them.
    #[flag(long = "workers", short = 'w')]
    pub workers: NonZeroU32,
    /// The parts the engine's views are kept in, rounded up to a power of two.
    #[flag]
    pub parts: NonZeroU32,
    /// The most bytes a turn reads into any one piece of mail: by default [`ARENA_BYTES`], what one arena holds. Bytes
    /// and text cross as blobs (ADR-0042, ADR-0062), which no limit on mail bounds, so mail is records and lists.
    pub read_limit: u32,
    /// The bytes of arenas mail in flight is written to, shared equally among the writers.
    pub mail_bytes: u64,
    /// The most bytes the engine's blobs hold (ADR-0014): every byte that crosses between actors, as bytes are a blob
    /// (ADR-0042). A cap on what may be held, not memory set aside.
    pub blob_bytes: u64,
    /// The most bytes of buffers each actor keeps, freed from the blobs it put, to put in again (ADR-0042).
    pub most_kept_bytes: u64,
    /// The most entries the log keeps for each actor, the oldest leaving first (ADR-0044).
    pub most_logged: u32,
    /// The most of every actor's most recent entries the log keeps between its parts, for a read that names no actor,
    /// the oldest leaving first (ADR-0053).
    pub most_recent: u32,
    /// The most steps a publish's group waits on mail or an ask its guests sent one another that its new code would
    /// drop, before it is parked (ADR-0054). A step held only by what came from outside the group does not count.
    pub most_flush_steps: NonZeroU32,
    /// The fused hops each part runs in a step (ADR-0013): with none, every piece of mail is handled in a later step.
    #[flag]
    pub hops: u32,
}

impl Default for EngineSettings {
    fn default() -> Self {
        Self {
            workers: NonZeroU32::MIN,
            parts: NonZeroU32::MIN,
            read_limit: u32::try_from(ARENA_BYTES).unwrap_or(u32::MAX),
            mail_bytes: 1 << 20,
            blob_bytes: 1 << 26,
            most_kept_bytes: MOST_KEPT_BYTES as u64,
            most_logged: u32::try_from(MOST_LOGGED).unwrap_or(u32::MAX),
            most_recent: u32::try_from(MOST_RECENT).unwrap_or(u32::MAX),
            most_flush_steps: MOST_FLUSH_STEPS,
            hops: 0,
        }
    }
}

impl EngineSettings {
    /// The threads that run a step, as the host counts them: the most a `usize` holds, when it holds fewer.
    #[must_use]
    pub fn worker_threads(&self) -> NonZeroUsize {
        NonZeroUsize::try_from(self.workers).unwrap_or(NonZeroUsize::MAX)
    }

    /// The setup of an engine of these sizes, each the most a `usize` holds when it holds less.
    pub(super) fn setup(&self) -> Setup<()> {
        let parts = NonZeroUsize::try_from(self.parts).unwrap_or(NonZeroUsize::MAX);
        Engine::new(parts, size(self.read_limit), size(self.mail_bytes), size(self.blob_bytes), size(self.hops))
            .with_most_kept_bytes(size(self.most_kept_bytes))
            .with_most_logged(size(self.most_logged))
            .with_most_recent(size(self.most_recent))
            .with_most_flush_steps(self.most_flush_steps)
    }
}

/// `value` as a `usize`, or the most one holds.
fn size(value: impl TryInto<usize>) -> usize {
    value.try_into().unwrap_or(usize::MAX)
}
