//! The job that gives a program up (ADR-0040).

use crate::Launcher;
use aethereal_actor::{Fault, Job, Runner, Running};
use aethereal_data::Plain;

/// Gives up the program numbered `process` through the host's launcher, which kills its group and reaps it: no actor
/// owns it. Private to this crate, so only the root, which started it, abandons a program.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.process.abandon")]
pub struct Abandon {
    pub process: u64,
}

/// What the root keeps for a program it abandons: nothing, as the launcher keeps what follows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.process.abandoning")]
pub struct Abandoning;

/// What an [`Abandon`] answers with, once the program is given up.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.process.abandoned")]
pub struct Abandoned;

impl Job for Abandon {
    type Done = Abandoned;
    const RUNNER: Runner = Runner::Io;

    async fn run(self, job: &mut Running) -> Result<Abandoned, Fault> {
        if let Some(launcher) = job.service::<dyn Launcher>() {
            launcher.abandon(self.process);
        }

        Ok(Abandoned)
    }
}
