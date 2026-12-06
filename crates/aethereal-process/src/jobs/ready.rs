//! The job that waits for the end of a program's pipe to be ready (ADR-0040).

use crate::Launcher;
use aethereal_actor::{Fault, Job, JobId, Runner, Running};
use aethereal_data::{Bound, Plain};
use aethereal_tcp::{Interest, Readied};

/// Waits through the host's launcher until the end of a pipe its token names is ready for `interest`, once. The job
/// names the end and does not own it: the pipe that ran it keeps it (ADR-0018). Private to this crate, so no actor but
/// the end's owner names it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.process.ready")]
pub struct Ready {
    pub token: u64,
    pub interest: Interest,
}

/// Whether a pipe waits for one of its ends to be ready.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Bound)]
pub enum Wait {
    /// It does not: no call it would make now waits on the end.
    Not,
    /// The [`Ready`] it ran, not yet answered.
    On(JobId),
}

/// It waits on the host's launcher, which waits in the host's poller.
impl Job for Ready {
    type Done = Readied;
    const RUNNER: Runner = Runner::Io;

    async fn run(self, job: &mut Running) -> Result<Readied, Fault> {
        let Some(launcher) = job.service::<dyn Launcher>() else {
            return Ok(Readied::Unavailable);
        };
        let Ok(readying) = launcher.ready(self.token, self.interest) else {
            return Ok(Readied::Unavailable);
        };
        readying.await;

        Ok(Readied::Ready)
    }
}
