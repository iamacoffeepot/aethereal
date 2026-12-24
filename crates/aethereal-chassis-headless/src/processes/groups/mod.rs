//! The native host's launcher: each program in a process group of its own, its stdin, its stdout, and its stderr each
//! closed or on an OS pipe of its own, started and reaped by a thread of its own, a stderr it keeps read by another
//! (ADR-0040).

mod pipes;
#[cfg(test)]
mod tests;

use super::head_and_tail::HeadAndTail;
use crate::blocking::{Deliver, Oneshot};
use aethereal_actor::ServiceFuture;
use aethereal_data::{Str, text};
use aethereal_process::{
    Ends, Environment, ExitStatus, Exited, Exiting, Invocation, Launcher, Signal, StartError, Starting, Stderr, Stdio,
    Unready, Unwaited,
};
use aethereal_tcp::{Interest, Readiness, Readying};
use std::collections::BTreeMap;
use std::collections::btree_map::Entry;
use std::io::{self, ErrorKind};
use std::mem::MaybeUninit;
use std::os::fd::OwnedFd;
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::path::Path;
use std::process::{Child, Command, ExitStatus as WaitStatus, Stdio as ChildStdio};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::Duration;

/// How long the stderr of a program that has exited is read on for, at most: what it wrote is in the pipe and read at
/// once, and its group is killed as its leader exits, so this is spent only when a program it started left the group
/// and holds the pipe open.
const DRAIN_WITHIN: Duration = Duration::from_secs(1);

/// How long a launcher dropping waits, at most, for the programs it killed to be reaped: a killed program is reaped
/// at once, unless the kernel holds it in a wait it cannot be woken from.
const REAP_WITHIN: Duration = Duration::from_secs(5);

/// The native host's launcher (ADR-0040): each program started by a thread of its own in a process group of its own,
/// in the directory and with the environment its invocation states, its stdin, its stdout, and its stderr each closed
/// or on an OS pipe of its own, the thread then waiting for it to exit, while another keeps the head and the tail of a
/// stderr it is not asked to connect. Its ends of the pipes are set not to block, and waited on in the host's poller,
/// with no thread of their own. A start and a wait never block the thread that polls them, and are woken once done.
///
/// No program outlives it or is left a zombie: a start or a wait dropped before it is done abandons its program, whose
/// group is killed and reaped; a group is killed as its leader exits, so nothing it started holds its pipes open; on
/// Linux each program is killed should the engine die first; and dropping the launcher kills the group of every
/// program still running and waits, a bounded time, until each is reaped.
pub struct ProcessGroups {
    shared: Arc<Shared>,
    poller: Arc<dyn Readiness>,
}

/// What the launcher and its programs' threads share.
#[derive(Default)]
struct Shared {
    /// Each program started that is not forgotten, by its number, whether the launcher has been dropped, and how many
    /// threads keep a program not yet reaped. A lock, as the jobs that start, wait on, signal, and abandon programs run
    /// on whichever runner's thread polls them, and each program's thread marks it reaped: a signal, a drop, and a
    /// reaping each hold it, so a group is never signalled once its leader is reaped and its id is free to be taken,
    /// and a program still starting when the launcher drops is killed rather than left running.
    state: Mutex<State>,
    /// Woken as each program's thread is done with its program, for a launcher dropping to wait on.
    kept: Condvar,
}

/// The launcher's programs, whether it stands, and how many threads keep a program.
#[derive(Default)]
struct State {
    programs: BTreeMap<u64, Program>,
    launcher: Standing,
    keeping: usize,
}

/// Whether the launcher stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum Standing {
    #[default]
    Standing,
    /// It has been dropped: no program is started from now on.
    Dropped,
}

/// A program started, whether anyone is to take its exit, and its exit, which its thread delivers.
struct Program {
    group: Group,
    claim: Claim,
    exit: Oneshot<Result<Exited, Unwaited>>,
}

/// Where a program's process group stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Group {
    /// Its thread is starting it: a signal asked of it now is sent once it runs.
    Starting(Asked),
    /// Running: the id of its leader, which is the group's id.
    Running(u32),
    /// Its leader has exited and been reaped: its id may name another process.
    Reaped,
}

/// The signal a program still starting was asked, to send it once it runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Asked {
    Nothing,
    Signal(Signal),
}

/// Whether anyone is to take a program's exit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Claim {
    /// Its exit is kept until a wait takes it.
    Kept,
    /// It was abandoned: no one waits on it, and it is forgotten once reaped.
    Abandoned,
}

/// What a future the launcher answers does with its program if it is dropped before it is done.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Unfinished {
    /// It abandons it: no one owns it now.
    Abandons,
    /// Nothing: it was done.
    Done,
}

/// A start or a wait under way, which abandons its program if it is dropped before it is done.
struct Pending<'a> {
    launcher: &'a ProcessGroups,
    process: u64,
    unfinished: Unfinished,
}

impl ProcessGroups {
    /// A launcher whose programs' pipes wait in `poller`, the host's.
    #[must_use]
    pub fn new(poller: Arc<dyn Readiness>) -> Self {
        Self { shared: Arc::default(), poller }
    }
}

impl Launcher for ProcessGroups {
    fn start(&self, process: u64, invocation: Invocation) -> Starting<'_> {
        let (deliver_started, started) = Oneshot::pair();
        let (deliver_exit, exit) = Oneshot::pair();
        let program = Program { group: Group::Starting(Asked::Nothing), claim: Claim::Kept, exit };
        if !self.shared.admit(process, program) {
            let refused = StartError::Failed { detail: text!("program {process} is started already") };
            return ServiceFuture::ready(Err(refused));
        }

        let shared = Arc::clone(&self.shared);
        #[allow(clippy::disallowed_methods)] // The native host owns the real threads (ADR-0001).
        let spawned = thread::Builder::new()
            .name(format!("aethereal-process-{process}"))
            .spawn(move || keep(&shared, process, &invocation, deliver_started, deliver_exit));
        if spawned.is_err() {
            self.shared.forget(process);
            self.shared.kept();
            let refused = StartError::Failed { detail: text!("the host made no thread to start the program") };
            return ServiceFuture::ready(Err(refused));
        }

        // Made before the future is first polled, so a start dropped unpolled abandons its program too.
        let pending = Pending { launcher: self, process, unfinished: Unfinished::Abandons };
        ServiceFuture::pending(async move {
            let lost = || StartError::Failed { detail: text!("the thread that started the program was lost") };
            let started = started.await.unwrap_or_else(|_| Err(lost()));
            pending.done();

            started
        })
    }

    fn wait(&self, process: u64) -> Exiting<'_> {
        let found = self.shared.state().programs.get(&process).map(|program| program.exit.clone());
        let Some(exit) = found else {
            return ServiceFuture::ready(Err(Unwaited));
        };

        let pending = Pending { launcher: self, process, unfinished: Unfinished::Abandons };
        ServiceFuture::pending(async move {
            let exited = exit.await;
            self.shared.forget(process);
            pending.done();

            exited.unwrap_or(Err(Unwaited))
        })
    }

    #[allow(
        clippy::significant_drop_tightening,
        reason = "the lock stays held while the group is signalled, so its leader cannot be reaped meanwhile"
    )]
    fn signal(&self, process: u64, signal: Signal) {
        let mut state = self.shared.state();
        let Some(program) = state.programs.get_mut(&process) else {
            return;
        };
        match program.group {
            Group::Starting(asked) => program.group = Group::Starting(asked.and(signal)),
            Group::Running(leader) => signal_group(leader, signal),
            Group::Reaped => {}
        }
    }

    fn abandon(&self, process: u64) {
        let mut state = self.shared.state();
        let Some(program) = state.programs.get_mut(&process) else {
            return;
        };
        program.claim = Claim::Abandoned;
        match program.group {
            Group::Starting(asked) => program.group = Group::Starting(asked.and(Signal::Kill)),
            Group::Running(leader) => signal_group(leader, Signal::Kill),
            Group::Reaped => {
                state.programs.remove(&process);
            }
        }
    }

    fn ready(&self, token: u64, interest: Interest) -> Result<Readying<'_>, Unready> {
        Ok(self.poller.ready(token, interest))
    }
}

impl Drop for ProcessGroups {
    #[allow(
        clippy::significant_drop_tightening,
        reason = "the lock is handed to the wait for the programs to be reaped, which releases it as it waits"
    )]
    fn drop(&mut self) {
        let mut state = self.shared.state();
        state.launcher = Standing::Dropped;
        for program in state.programs.values() {
            if let Group::Running(leader) = program.group {
                signal_group(leader, Signal::Kill);
            }
        }
        // Each program's thread reaps what was killed; one still starting sees the launcher dropped and kills its own.
        let waited = self.shared.kept.wait_timeout_while(state, REAP_WITHIN, |state| state.keeping > 0);
        drop(waited);
    }
}

impl Pending<'_> {
    /// It is done: dropped now, it leaves its program be.
    fn done(mut self) {
        self.unfinished = Unfinished::Done;
    }
}

impl Drop for Pending<'_> {
    fn drop(&mut self) {
        if self.unfinished == Unfinished::Abandons {
            self.launcher.abandon(self.process);
        }
    }
}

impl Asked {
    /// What is asked once `signal` is asked too: the stronger of the two, as a kill outdoes a request to end.
    fn and(self, signal: Signal) -> Self {
        match self {
            Self::Nothing => Self::Signal(signal),
            Self::Signal(asked) => Self::Signal(asked.max(signal)),
        }
    }
}

impl Shared {
    /// The launcher's state, whatever a thread that panicked holding it left.
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Keeps `program` as the program numbered `process`, kept by a thread from now, unless one is kept under that
    /// number already: whether it was kept.
    fn admit(&self, process: u64, program: Program) -> bool {
        let mut state = self.state();
        match state.programs.entry(process) {
            Entry::Vacant(vacant) => {
                vacant.insert(program);
                state.keeping += 1;
                true
            }
            Entry::Occupied(_) => false,
        }
    }

    /// Forgets the program numbered `process`.
    fn forget(&self, process: u64) {
        self.state().programs.remove(&process);
    }

    /// A thread is done with its program: a launcher dropping is woken to count again.
    fn kept(&self) {
        let mut state = self.state();
        state.keeping = state.keeping.saturating_sub(1);
        drop(state);
        self.kept.notify_all();
    }

    /// Whether the launcher has dropped, forgetting `process` when it has, so it is never started.
    fn forgets_if_dropped(&self, process: u64) -> bool {
        let mut state = self.state();
        let dropped = state.launcher == Standing::Dropped;
        if dropped {
            state.programs.remove(&process);
        }

        dropped
    }

    /// Marks `process` running under `leader`, sending it the signal it was asked while it started, when the launcher
    /// still stands; forgets it and answers `false` once the launcher has dropped.
    #[allow(
        clippy::significant_drop_tightening,
        reason = "the lock stays held while the group is signalled, so its leader cannot be reaped meanwhile"
    )]
    fn admit_running(&self, process: u64, leader: u32) -> bool {
        let mut state = self.state();
        if state.launcher == Standing::Dropped {
            state.programs.remove(&process);
            return false;
        }
        let Some(program) = state.programs.get_mut(&process) else {
            return false;
        };
        let asked = match program.group {
            Group::Starting(asked) => asked,
            Group::Running(_) | Group::Reaped => Asked::Nothing,
        };
        program.group = Group::Running(leader);
        if let Asked::Signal(signal) = asked {
            signal_group(leader, signal);
        }

        true
    }
}

/// Counts a program's thread done with it as it drops, however the thread ends.
struct Keeping<'a>(&'a Shared);

impl Drop for Keeping<'_> {
    fn drop(&mut self) {
        self.0.kept();
    }
}

/// Starts the program numbered `process` as `invocation` says, delivers whether it started with the launcher's ends
/// of its pipes, then waits for it to exit, kills what is left of its group, reaps it with the programs locked, and
/// delivers how it exited with the head and tail of its stderr: a program's own thread.
fn keep(
    shared: &Shared,
    process: u64,
    invocation: &Invocation,
    started: Deliver<Result<Ends, StartError>>,
    exit: Deliver<Result<Exited, Unwaited>>,
) {
    let keeping = Keeping(shared);
    if shared.forgets_if_dropped(process) {
        started.deliver(Err(StartError::Failed { detail: text!("the launcher has dropped") }));
        return;
    }
    let running = command(invocation).and_then(|mut command| command.spawn().map_err(|error| refusal(&error)));
    let mut child = match running {
        Ok(child) => child,
        Err(refused) => {
            shared.forget(process);
            started.deliver(Err(refused));
            return;
        }
    };
    let stderr = Arc::new(HeadAndTail::default());
    let ends = match ends(&mut child, invocation.stderr, &stderr) {
        Ok(ends) => ends,
        Err(refused) => {
            end_unowned(&mut child);
            shared.forget(process);
            started.deliver(Err(refused));
            return;
        }
    };
    let leader = child.id();
    if !register_or_kill(shared, process, &mut child) {
        started.deliver(Err(StartError::Failed { detail: text!("the launcher has dropped") }));
        return;
    }
    started.deliver(Ok(ends));

    let reaped = if has_exited(leader) {
        // The leader is a zombie, so its id still names its group and no other: what it started is ended with it.
        signal_group(leader, Signal::Kill);
        reap_locked(shared, process, &mut child)
    } else {
        // The wait that leaves the program to be reaped failed: it is reaped first, and marked after.
        let reaped = child.wait();
        mark_reaped(&mut shared.state(), process);
        reaped
    };
    drop(keeping);
    let stderr = match invocation.stderr {
        Stderr::Captured => Str::from_owned(stderr.text(DRAIN_WITHIN)),
        Stderr::Connected => Str::empty(),
    };
    exit.deliver(reaped.map(|status| Exited { status: self::status(status), stderr }).map_err(|_| Unwaited));
}

/// The command that starts the program `invocation` names in a process group of its own, in the directory and with the
/// environment it states, each of its stdin, stdout, and stderr piped or closed as it states: refused, before anything
/// is started, when the directory is not one.
fn command(invocation: &Invocation) -> Result<Command, StartError> {
    let mut command = Command::new(invocation.program.as_str());
    command.args(invocation.args.iter().map(Str::as_str)).process_group(0);
    if let Some(directory) = &invocation.working_dir {
        if !Path::new(directory.as_str()).is_dir() {
            return Err(StartError::InvalidWorkingDir);
        }
        command.current_dir(directory.as_str());
    }
    match &invocation.environment {
        Environment::Inherited => {}
        Environment::InheritedWith { set, remove } => {
            for name in remove {
                command.env_remove(name.as_str());
            }
            command.envs(set.iter().map(|variable| (variable.name.as_str(), variable.value.as_str())));
        }
        Environment::Only(variables) => {
            command
                .env_clear()
                .envs(variables.iter().map(|variable| (variable.name.as_str(), variable.value.as_str())));
        }
    }
    command.stdin(piped(invocation.stdin)).stdout(piped(invocation.stdout)).stderr(ChildStdio::piped());
    #[cfg(target_os = "linux")]
    dies_with_parent(&mut command);

    Ok(command)
}

/// What a program's stdin or stdout is, as `stdio` asks: a pipe of its own, or nothing.
fn piped(stdio: Stdio) -> ChildStdio {
    match stdio {
        Stdio::Closed => ChildStdio::null(),
        Stdio::Connected => ChildStdio::piped(),
    }
}

/// Has the kernel kill the program, on Linux, should the thread that started it die, as it does with the engine: that
/// thread lives until the program is reaped. Were the engine to die between the fork and the request, the program would
/// never be told: it checks its parent is still the engine once it has asked, and does not run when it is not.
#[cfg(target_os = "linux")]
fn dies_with_parent(command: &mut Command) {
    // SAFETY: `getpid` takes nothing and touches no memory.
    let parent = unsafe { libc::getpid() };
    let asked = move || {
        // SAFETY: `prctl` with `PR_SET_PDEATHSIG` takes integers alone, and is safe between a fork and an exec.
        let asked = unsafe { libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL) };
        if asked != 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: `getppid` takes nothing, and is safe between a fork and an exec.
        let orphaned = unsafe { libc::getppid() } != parent;
        if orphaned {
            return Err(io::Error::from_raw_os_error(libc::ESRCH));
        }

        Ok(())
    };
    // SAFETY: the closure calls only `prctl` and `getppid`, both async-signal-safe, allocates nothing, and takes no
    // lock, as a closure run between a fork and an exec must not.
    unsafe {
        command.pre_exec(asked);
    }
}

/// Why a program was not started, as the error its spawn failed with says.
fn refusal(error: &io::Error) -> StartError {
    match error.kind() {
        ErrorKind::NotFound => StartError::NotFound,
        ErrorKind::PermissionDenied => StartError::PermissionDenied,
        ErrorKind::Unsupported => StartError::Unsupported,
        _ => StartError::Failed { detail: text!("{error}") },
    }
}

/// The launcher's ends of `child`'s pipes, each set not to block, and its stderr read into `kept` by a thread of its
/// own when the launcher keeps it: refused when an end cannot be set, or the host cannot make the thread, as a program
/// whose stderr no one reads would stall on it.
fn ends(child: &mut Child, stderr: Stderr, kept: &Arc<HeadAndTail>) -> Result<Ends, StartError> {
    let unset = |error: io::Error| StartError::Failed { detail: text!("a pipe was not set up: {error}") };
    let stdin = child.stdin.take().map(|stdin| pipes::write_end(OwnedFd::from(stdin))).transpose().map_err(unset)?;
    let stdout = child.stdout.take().map(|stdout| pipes::read_end(OwnedFd::from(stdout))).transpose().map_err(unset)?;
    let error = child.stderr.take();
    let stderr = match (stderr, error) {
        (Stderr::Connected, Some(error)) => Some(pipes::read_end(OwnedFd::from(error)).map_err(unset)?),
        (Stderr::Captured, Some(error)) => {
            let reading = Arc::clone(kept);
            #[allow(clippy::disallowed_methods)] // The native host owns the real threads (ADR-0001).
            let spawned = thread::Builder::new()
                .name(format!("aethereal-stderr-{}", child.id()))
                .spawn(move || reading.read(error));
            if spawned.is_err() {
                return Err(StartError::Failed { detail: text!("the host made no thread to read the stderr") });
            }
            None
        }
        (_, None) => None,
    };

    Ok(Ends { stdin, stdout, stderr })
}

/// Records `child` as the running leader of `process`, unless the launcher has dropped, in which case its process group
/// is killed and reaped so no program outlives the launcher.
fn register_or_kill(shared: &Shared, process: u64, child: &mut Child) -> bool {
    if shared.admit_running(process, child.id()) {
        return true;
    }
    end_unowned(child);

    false
}

/// Kills the group of `child`, which no actor ever owned, and reaps it. `child` has not been reaped yet, so its id
/// still names its group and no other.
fn end_unowned(child: &mut Child) {
    signal_group(child.id(), Signal::Kill);
    let _ = child.wait();
}

/// Marks `process` as reaped and reaps `child` while holding the launcher's lock, so no signal can race with the OS
/// freeing the leader's pid.
#[allow(
    clippy::significant_drop_tightening,
    reason = "the lock stays held across wait so no signal races with reaping the leader"
)]
fn reap_locked(shared: &Shared, process: u64, child: &mut Child) -> io::Result<WaitStatus> {
    let mut state = shared.state();
    mark_reaped(&mut state, process);
    let reaped = child.wait();
    drop(state);

    reaped
}

/// Notes that the leader of `process` is reaped, and forgets it when no one is to take its exit.
fn mark_reaped(state: &mut State, process: u64) {
    let Some(program) = state.programs.get_mut(&process) else {
        return;
    };
    program.group = Group::Reaped;
    if program.claim == Claim::Abandoned {
        state.programs.remove(&process);
    }
}

/// Whether the child `leader` has exited, waiting until it has, and leaving it to be reaped: false when the wait
/// failed.
fn has_exited(leader: u32) -> bool {
    loop {
        let mut info = MaybeUninit::<libc::siginfo_t>::zeroed();
        // SAFETY: `info` is a zeroed `siginfo_t` this frame owns, which `waitid` only writes through the pointer, and
        // which is never read. `WNOWAIT` leaves the child to be reaped, so its `Child` still owns it.
        let waited = unsafe { libc::waitid(libc::P_PID, leader, info.as_mut_ptr(), libc::WEXITED | libc::WNOWAIT) };
        if waited == 0 {
            return true;
        }
        let is_interrupted = io::Error::last_os_error().kind() == ErrorKind::Interrupted;
        if !is_interrupted {
            return false;
        }
    }
}

/// Sends `signal` to the process group `leader` leads.
fn signal_group(leader: u32, signal: Signal) {
    let Ok(group) = libc::pid_t::try_from(leader) else {
        return;
    };
    let number = match signal {
        Signal::Terminate => libc::SIGTERM,
        Signal::Kill => libc::SIGKILL,
    };
    // SAFETY: `kill` takes two integers and touches no memory of this process. The caller holds the programs locked
    // with the leader not yet reaped, so the id names its group and no other; a group already gone is answered with an
    // error, which says nothing the program's exit will not.
    let _ = unsafe { libc::kill(-group, number) };
}

/// How a program exited, as its wait status says.
fn status(status: WaitStatus) -> ExitStatus {
    let raw = status.into_raw();
    if libc::WIFEXITED(raw) {
        ExitStatus::Code(libc::WEXITSTATUS(raw))
    } else {
        ExitStatus::Signal(libc::WTERMSIG(raw))
    }
}
