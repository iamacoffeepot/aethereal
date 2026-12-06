//! The process capability's root (ADR-0040).

use crate::jobs::{Abandon, Abandoned, Abandoning, Launch, Launched, Launching};
use crate::{
    Channel, Environment, Exits, Invocation, Pipe, PipeConfig, PipeKey, Process, ProcessConfig, ReadEnd, StartError,
    Stderr, Stdio, WriteEnd,
};
use aethereal_actor::{ActorRef, Answered, Fault, Given, Held, Later, Level, ProtocolRef, Spawn, Turn, actor};
use aethereal_data::{Bound, Plain, Str, text};
use aethereal_tcp::Shut;
use std::collections::BTreeMap;
use std::fmt::Debug;

/// What an actor asks the root to start: a program, a path on the host's machine, its arguments, the directory it runs
/// in, its environment, whether its stdin and its stdout are connected to a pipe, whether its stderr is kept or
/// streamed, and the actor told how it exited, usually the asker itself (`turn.me().protocol()`), whose ending stops it
/// and hangs its pipes up.
#[derive(Debug, Bound)]
#[kind(name = "aether.process.start")]
pub struct Start {
    pub program: Str,
    pub args: Vec<Str>,
    /// The directory the program runs in, or the engine's own when none is named.
    pub working_dir: Option<Str>,
    pub environment: Environment,
    pub stdin: Stdio,
    pub stdout: Stdio,
    pub stderr: Stderr,
    pub starter: ProtocolRef<Exits>,
}

/// What a start came to.
#[derive(Debug, Bound)]
#[kind(name = "aether.process.started")]
pub enum Started {
    /// Running: the process beneath the root that owns it, the pipe of its stdin and stdout, and the pipe of its
    /// stderr, `Closed` unless its start connected it.
    Running { process: ActorRef<Process>, pipe: Piped, stderr: Piped },
    /// The host would not start it, as the error says.
    Refused(StartError),
}

/// A running program's pipe, as its start answers it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Bound)]
#[kind(name = "aether.process.piped")]
pub enum Piped {
    /// Its start connected none of the streams this pipe would serve.
    Closed,
    /// The pipe beneath the root that serves them, as many of them as its start connected.
    Connected(ActorRef<Pipe>),
}

/// What the root is made from: how long a program asked to stop is given (ADR-0040).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.process.config")]
pub struct ProcessesConfig {
    pub kill_after_millis: u32,
}

/// A start the root holds until its launch is answered, and the actor its process is to tell.
#[derive(Bound)]
struct Waiting {
    held: Held<Started>,
    starter: ProtocolRef<Exits>,
}

/// The process capability: starts programs for every other actor (ADR-0040). An actor asks it a [`Start`] at its
/// typed path, `path::<Processes>(())`.
///
/// It starts any program it is asked to: what a program lets be started is the rule of whoever asks. Each program
/// running is a [`Process`] beneath it, keyed by its count, which owns the program from then on, and its pipes are
/// [`Pipe`]s beneath it, keyed by that count and which they serve.
#[derive(Bound)]
#[kind(name = "aether.process")]
pub struct Processes {
    config: ProcessesConfig,
    /// Each start whose launch runs, by the number of the process it is for.
    waiting: BTreeMap<u64, Waiting>,
    next: u64,
}

#[actor(spawns(Pipe, Process))]
impl Processes {
    fn begin(config: ProcessesConfig) -> Result<Self, Fault> {
        Ok(Self { config, waiting: BTreeMap::new(), next: 0 })
    }

    #[request]
    fn start(&mut self, start: Start, turn: &mut Turn<'_, Self>) -> Result<Later<Started>, Fault> {
        let (held, later) = turn.hold();
        let process = self.next;
        self.next += 1;
        let invocation = Invocation {
            program: start.program,
            args: start.args,
            working_dir: start.working_dir,
            environment: start.environment,
            stdin: start.stdin,
            stdout: start.stdout,
            stderr: start.stderr,
        };
        turn.run(&Launch { process, invocation }, &Launching { process })?;
        self.waiting.insert(process, Waiting { held, starter: start.starter });

        Ok(later)
    }

    /// Stands the pipes up over the launcher's ends of a program's pipes, then the process over the program, and
    /// answers its start. A launch that failed may have started its program all the same, so the program is
    /// abandoned: the launcher kills and reaps it, or has nothing to do.
    #[answer]
    fn launched(
        &mut self,
        (answered, Launching { process }): (Answered<Launched>, Launching),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(Waiting { held, starter }) = self.waiting.remove(&process) else {
            return Ok(());
        };
        let started = match answered {
            Answered::Yes(Launched::Running { stdin, stdout, stderr }) => {
                self.stand_up(turn, process, starter, Ends { stdin, stdout, stderr })?
            }
            Answered::Yes(Launched::Refused(refused)) => Started::Refused(refused),
            Answered::No(failed) => {
                turn.log(Level::Error, format_args!("program {process}'s launch failed: {failed:?}"));
                turn.run(&Abandon { process }, &Abandoning)?;
                Started::Refused(StartError::Failed { detail: text!("the launch failed") })
            }
        };
        turn.answer(held, &started)?;

        Ok(())
    }

    /// The launcher has given up a program not stood up: its exit is the launcher's to reap.
    #[answer]
    fn abandoned(&mut self, _: (Answered<Abandoned>, Abandoning)) -> Result<(), Fault> {
        Ok(())
    }
}

/// The launcher's ends of a program's pipes, as the root takes them from its launch.
struct Ends {
    stdin: Option<Given<WriteEnd>>,
    stdout: Option<Given<ReadEnd>>,
    stderr: Option<Given<ReadEnd>>,
}

impl Processes {
    /// Stands up the pipe of the program numbered `process`'s stdin and stdout, the pipe of its stderr, and the process
    /// over it: running, or refused, the program abandoned and every pipe stood up hung up, when any of them cannot be.
    fn stand_up(
        &self,
        turn: &mut Turn<'_, Self>,
        process: u64,
        starter: ProtocolRef<Exits>,
        ends: Ends,
    ) -> Result<Started, Fault> {
        let stdio = match pipe(turn, process, Channel::Stdio, ends.stdin, ends.stdout, starter)? {
            Ok(stdio) => stdio,
            Err(refused) => return abandon(turn, process, "pipe", &refused, &[]),
        };
        let stderr = match pipe(turn, process, Channel::Stderr, None, ends.stderr, starter)? {
            Ok(stderr) => stderr,
            Err(refused) => return abandon(turn, process, "stderr pipe", &refused, &[stdio]),
        };
        let config = ProcessConfig { number: process, starter, kill_after_millis: self.config.kill_after_millis };
        match turn.spawn::<Process>(&process, config) {
            Ok(running) => Ok(Started::Running { process: running, pipe: stdio, stderr }),
            Err(refused) => abandon(turn, process, "process", &refused, &[stdio, stderr]),
        }
    }
}

/// The pipe beneath the root that serves the program numbered `process`'s `stdin` and `output`, keyed by `channel`:
/// `Closed` when its start connected neither, or why it could not be stood up.
fn pipe(
    turn: &mut Turn<'_, Processes>,
    process: u64,
    channel: Channel,
    stdin: Option<Given<WriteEnd>>,
    output: Option<Given<ReadEnd>>,
    starter: ProtocolRef<Exits>,
) -> Result<Result<Piped, Str>, Fault> {
    if stdin.is_none() && output.is_none() {
        return Ok(Ok(Piped::Closed));
    }
    // The ends came with the launch's answer, so they are taken in its turn, and given on to the pipe.
    let stdin = stdin.map(|given| turn.take(given)).transpose()?;
    let output = output.map(|given| turn.take(given)).transpose()?;
    let config = PipeConfig {
        stdin: stdin.map(|handle| turn.give(handle)).transpose()?,
        output: output.map(|handle| turn.give(handle)).transpose()?,
        starter,
    };
    let spawned = turn.spawn::<Pipe>(&PipeKey { process, channel }, config);
    let piped = spawned.map(Piped::Connected).map_err(|refused| text!("{refused:?}"));

    Ok(piped)
}

/// Gives up the program numbered `process`, whose `actor` was not stood up, as `refused` says, and hangs up each of
/// `pipes` stood up for it: no actor owns the program, so the launcher kills and reaps it.
fn abandon(
    turn: &mut Turn<'_, Processes>,
    process: u64,
    actor: &str,
    refused: &dyn Debug,
    pipes: &[Piped],
) -> Result<Started, Fault> {
    turn.log(Level::Error, format_args!("program {process}'s {actor} was not stood up: {refused:?}"));
    turn.run(&Abandon { process }, &Abandoning)?;
    for pipe in pipes {
        if let Piped::Connected(pipe) = pipe {
            turn.to(*pipe).send(&Shut)?;
        }
    }

    Ok(Started::Refused(StartError::Failed { detail: text!("the program's {actor} was not stood up") }))
}
