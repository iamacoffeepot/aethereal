//! The host's randomness: bytes no other process can guess, which a host serves its jobs (ADR-0034), as it hands them
//! its timer, and the job that draws from it. `Engines` mints its link's tokens with that job (ADR-0040), and
//! `Sessions` each session's route bearer as it readies the session's container (ADR-0057).

use crate::{Fault, Job, Runner, Running};
use aethereal_data::Plain;
use core::fmt::{self, Debug, Formatter};

/// The bytes a [`Draw`] takes from the host's randomness: 128 bits, past any guess.
pub const DRAWN_BYTES: usize = 16;

/// Why the host's randomness filled nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Unfilled;

/// The host's randomness. A host serves it into the services its runners hand every job (ADR-0034) as it bootstraps a
/// root that draws from it; a host that cannot serve it does not bootstrap that root.
///
/// A fill never blocks the thread that polls it: a host's randomness is ready once its machine has started.
pub trait Randomness: Send + Sync {
    /// Fills `bytes` with the host's randomness.
    ///
    /// # Errors
    ///
    /// The host's randomness could not be read.
    fn fill(&self, bytes: &mut [u8]) -> Result<(), Unfilled>;
}

/// Draws [`DRAWN_BYTES`] bytes from the host's randomness (ADR-0034: `Running::service`), for a token or a bearer
/// that no other process can guess. The bytes are a secret of whoever asked: it keeps them in its own state, and
/// never writes them in a log line or a record.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.actor.draw")]
pub struct Draw;

/// What a [`Draw`] came to.
#[derive(Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.actor.drawn")]
pub enum Drawn {
    /// The bytes, of the host's randomness.
    Bytes([u8; DRAWN_BYTES]),
    /// The host's randomness filled nothing.
    Unfilled,
    /// The host serves no randomness.
    Unavailable,
}

/// Written without the bytes, which are a secret.
impl Debug for Drawn {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> fmt::Result {
        match self {
            Self::Bytes(_) => formatter.write_str("Bytes(..)"),
            Self::Unfilled => formatter.write_str("Unfilled"),
            Self::Unavailable => formatter.write_str("Unavailable"),
        }
    }
}

impl Draw {
    /// Draws from the randomness the host serves the job `job`, where it runs: for a job that draws as one step of
    /// its own, as this job itself does.
    #[must_use]
    pub fn drawn(job: &Running) -> Drawn {
        let Some(randomness) = job.service::<dyn Randomness>() else {
            return Drawn::Unavailable;
        };
        let mut bytes = [0; DRAWN_BYTES];
        let filled = randomness.fill(&mut bytes);

        filled.map_or(Drawn::Unfilled, |()| Drawn::Bytes(bytes))
    }
}

/// It asks the host's randomness, which answers at once.
impl Job for Draw {
    type Done = Drawn;
    const RUNNER: Runner = Runner::Compute;

    async fn run(self, job: &mut Running) -> Result<Drawn, Fault> {
        Ok(Self::drawn(job))
    }
}
