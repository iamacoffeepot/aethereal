//! The job that starts a program (ADR-0040).

use crate::{Invocation, Launcher, ReadEnd, StartError, WriteEnd};
use aethereal_actor::{Fault, Given, Job, Runner, Running};
use aethereal_data::{Bound, Plain};

/// Starts the program `invocation` names through the host's launcher, as the program numbered `process`, and answers
/// with the launcher's ends of its pipes (ADR-0018: `Running::hand`). Private to this crate, so no actor but
/// [`Processes`](crate::Processes) starts a program, and each has its process.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.process.launch")]
pub struct Launch {
    /// The number of the process it is started for, which names it to the launcher.
    pub process: u64,
    pub invocation: Invocation,
}

/// What the root keeps for a launch it runs: the number of the process it is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.process.launching")]
pub struct Launching {
    pub process: u64,
}

/// What became of a [`Launch`].
#[derive(Bound)]
#[kind(name = "aether.process.launched")]
pub enum Launched {
    /// The program is running, with the launcher's end of each pipe its start connected, on its way to the root.
    Running { stdin: Option<Given<WriteEnd>>, stdout: Option<Given<ReadEnd>>, stderr: Option<Given<ReadEnd>> },
    /// The host would not start it, or serves no launcher.
    Refused(StartError),
}

impl Job for Launch {
    type Done = Launched;
    const RUNNER: Runner = Runner::Io;

    async fn run(self, job: &mut Running) -> Result<Launched, Fault> {
        let Some(host) = job.service::<dyn Launcher>() else {
            return Ok(Launched::Refused(StartError::Unsupported));
        };
        let ends = match host.start(self.process, self.invocation).await {
            Ok(ends) => ends,
            Err(refused) => return Ok(Launched::Refused(refused)),
        };

        Ok(Launched::Running {
            stdin: ends.stdin.map(|end| job.hand(end)),
            stdout: ends.stdout.map(|end| job.hand(end)),
            stderr: ends.stderr.map(|end| job.hand(end)),
        })
    }
}
