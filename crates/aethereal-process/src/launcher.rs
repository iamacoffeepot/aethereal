//! The host's launcher, which starts, waits on, signals, and abandons the capability's programs, and waits on their
//! pipes: a service the host serves its jobs (ADR-0034, ADR-0040).

use crate::{Ends, Exited, Invocation};
use aethereal_data::{Plain, Str};
use aethereal_tcp::{Interest, Readying};
use std::future::Future;
use std::pin::Pin;

/// A signal a process sends its program's group.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Plain)]
#[kind(name = "aether.process.signal")]
pub enum Signal {
    /// Asks the group to end: SIGTERM.
    Terminate,
    /// Ends the group: SIGKILL.
    Kill,
}

/// Why a program was not started.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.process.start_error")]
pub enum StartError {
    /// Nothing is at the program's path, or no program of its name is on the `PATH`.
    NotFound,
    /// The program is there, and the host may not run it.
    PermissionDenied,
    /// The directory it was to run in is not one.
    InvalidWorkingDir,
    /// The host starts no programs, or none as this one asks.
    Unsupported,
    /// The host could not make its process, as `detail` says.
    Failed { detail: Str },
}

/// Why a program's exit cannot be told: the launcher holds no program of that number, its exit was already taken, or
/// the thread that waited on it was lost. A process whose exit is lost fails with it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.process.unwaited")]
pub struct Unwaited;

/// Why a pipe cannot be waited on: the host has no poller to wait in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Unready;

/// A start, as its launcher does it: the program running, with the launcher's ends of its pipes, or why it is not.
/// Dropped before it is done, the program it was starting is abandoned.
pub type Starting<'a> = Pin<Box<dyn Future<Output = Result<Ends, StartError>> + 'a>>;

/// A wait, as its launcher does it: how the program exited, once it has, and the head and tail of its stderr when the
/// launcher kept them. Dropped before it is done, the program is abandoned.
pub type Exiting<'a> = Pin<Box<dyn Future<Output = Result<Exited, Unwaited>> + 'a>>;

/// The host's launcher (ADR-0040): it starts each program in a process group of its own, in the directory and with
/// the environment its invocation states, its stdin, its stdout, and its stderr each on a pipe of its own or closed,
/// keeps the head and the tail of a stderr it is not asked to connect, signals the group, and waits on the launcher's
/// ends of the pipes. A host serves it into the services its runners hand every job (ADR-0034); a host that serves
/// none, as a browser, refuses every start.
///
/// Each program is named by the number the root gave its process. Nothing it does blocks the thread that polls it: a
/// launcher whose waits block does them on threads of its own, and wakes the start or the wait once it is done. No
/// program outlives its launcher, and none is left unreaped: what no one waits on any more it kills and reaps.
pub trait Launcher: Send + Sync {
    /// Starts the program `invocation` names, as the program numbered `process`.
    fn start(&self, process: u64, invocation: Invocation) -> Starting<'_>;

    /// Waits for the program numbered `process` to exit, and answers with how it did and the head and tail of its
    /// stderr. The exit is told once: the launcher then forgets the program.
    fn wait(&self, process: u64) -> Exiting<'_>;

    /// Sends `signal` to the group of the program numbered `process`, while it runs, or as soon as it does when it is
    /// still starting. One that has exited is not signalled, so a signal never reaches a group that has since taken its
    /// number.
    fn signal(&self, process: u64, signal: Signal);

    /// Gives the program numbered `process` up: no actor will wait on it, so its group is killed, as soon as it runs
    /// when it is still starting, and once reaped the launcher forgets it. Abandoning a program forgotten already
    /// changes nothing.
    fn abandon(&self, process: u64);

    /// Ready once the end of a pipe named by `token` is ready for `interest`, or may be: the read or write made then
    /// says which.
    ///
    /// # Errors
    ///
    /// [`Unready`] when the host has nothing to wait in.
    fn ready(&self, token: u64, interest: Interest) -> Result<Readying<'_>, Unready>;
}
