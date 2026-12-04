//! The native host's launcher: each program in a process group of its own, its stdin and stdout closed or on a socket
//! pair, started and waited on by a thread of its own, its stderr's head and tail kept by another (ADR-0040).

use super::head_and_tail::HeadAndTail;
use crate::blocking::{Deliver, Oneshot};
use aethereal_data::Str;
use aethereal_process::{
    Environment, ExitStatus, Exited, Exiting, Invocation, Launcher, PipeEnd, Signal, Starting, Stdio, Unstarted,
    Unwaited,
};
use aethereal_tcp::Socket;
use std::collections::BTreeMap;
use std::collections::btree_map::Entry;
use std::future;
use std::io::{self, ErrorKind};
use std::mem::MaybeUninit;
use std::os::fd::OwnedFd;
use std::os::unix::net::UnixStream;
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::process::{Child, Command, ExitStatus as WaitStatus, Stdio as ChildStdio};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::Duration;

/// How long the stderr of a program that has exited is read on for, at most: what it wrote is in the pipe and read at
/// once, so this is spent only when a program it started holds the pipe open.
const DRAIN_WITHIN: Duration = Duration::from_secs(1);

/// The native host's launcher (ADR-0040): each program started by a thread of its own in a process group of its own,
/// with the environment its invocation states and its stdin and stdout each closed or on one socket pair, the thread
/// then waiting for it to exit while another keeps the head and the tail of its stderr, each bounded. A start and a
/// wait never block the thread that polls them, and are woken once done.
///
/// Dropping it kills the group of every program still running, so no program outlives the engine that started it;
/// each program's threads end once it has exited.
#[derive(Default)]
pub struct ProcessGroups {
    shared: Arc<Shared>,
}

/// What the launcher and its programs' threads share.
#[derive(Default)]
struct Shared {
    /// Each program started whose exit has not been taken, by its number, and whether the launcher has been dropped. A
    /// lock, as the jobs that start, wait on, and signal programs run on whichever runner's thread polls them, and each
    /// program's thread marks it reaped: a signal, a drop, and a reaping each hold it, so a group is never signalled
    /// once its leader is reaped and its id is free to be taken, and a program still starting when the launcher drops
    /// is killed rather than left running.
    state: Mutex<State>,
}

/// The launcher's programs, and whether the launcher has been dropped.
#[derive(Default)]
struct State {
    programs: BTreeMap<u64, Program>,
    dropped: bool,
}

/// A program started, and its exit, which its thread delivers.
struct Program {
    group: Group,
    exit: Oneshot<Result<Exited, Unwaited>>,
}

/// Where a program's process group stands.
#[derive(Clone, Copy)]
enum Group {
    /// Its thread is starting it: there is nothing to signal.
    Starting,
    /// Running: the id of its leader, which is the group's id.
    Running(u32),
    /// Its leader has exited and been reaped: its id may name another process.
    Reaped,
}

impl Launcher for ProcessGroups {
    fn start(&self, process: u64, invocation: Invocation) -> Starting<'_> {
        let Ok((command, kept)) = command(&invocation) else {
            return Box::pin(future::ready(Err(Unstarted)));
        };
        let (deliver_started, started) = Oneshot::pair();
        let (deliver_exit, exit) = Oneshot::pair();
        let is_new = self.shared.admit(process, Program { group: Group::Starting, exit });
        if !is_new {
            return Box::pin(future::ready(Err(Unstarted)));
        }

        let shared = Arc::clone(&self.shared);
        #[allow(clippy::disallowed_methods)] // The native host owns the real threads (ADR-0001).
        let spawned = thread::Builder::new()
            .name(format!("aethereal-process-{process}"))
            .spawn(move || keep(&shared, process, command, deliver_started, deliver_exit));
        if spawned.is_err() {
            self.shared.state().programs.remove(&process);
            return Box::pin(future::ready(Err(Unstarted)));
        }

        Box::pin(async move {
            let started = started.await.unwrap_or(Err(Unstarted));

            started.map(|()| kept)
        })
    }

    fn wait(&self, process: u64) -> Exiting<'_> {
        let found = self.shared.state().programs.get(&process).map(|program| program.exit.clone());
        let Some(exit) = found else {
            return Box::pin(future::ready(Err(Unwaited)));
        };

        Box::pin(async move {
            let exited = exit.await;
            self.shared.state().programs.remove(&process);
            exited.unwrap_or(Err(Unwaited))
        })
    }

    fn signal(&self, process: u64, signal: Signal) {
        let state = self.shared.state();
        if let Some(Program { group: Group::Running(leader), .. }) = state.programs.get(&process) {
            signal_group(*leader, signal);
        }
    }
}

impl Drop for ProcessGroups {
    fn drop(&mut self) {
        let mut state = self.shared.state();
        state.dropped = true;
        for program in state.programs.values() {
            if let Group::Running(leader) = program.group {
                signal_group(leader, Signal::Kill);
            }
        }
    }
}

impl Shared {
    /// The launcher's state, whatever a thread that panicked holding it left.
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Keeps `program` as the program numbered `process`, unless one is kept under that number already: whether it was
    /// kept.
    fn admit(&self, process: u64, program: Program) -> bool {
        match self.state().programs.entry(process) {
            Entry::Vacant(vacant) => {
                vacant.insert(program);
                true
            }
            Entry::Occupied(_) => false,
        }
    }

    /// Removes `process` and answers `true` when the launcher has already dropped before spawning it.
    fn abort_if_dropped(&self, process: u64) -> bool {
        let mut state = self.state();
        let dropped = state.dropped;
        if dropped {
            state.programs.remove(&process);
        }
        drop(state);

        dropped
    }

    /// Marks `process` as running under `leader` when the launcher still stands; removes it and answers `false` once
    /// the launcher has dropped.
    fn admit_running(&self, process: u64, leader: u32) -> bool {
        let mut state = self.state();
        if state.dropped {
            state.programs.remove(&process);
            return false;
        }
        Self::mark(&mut state.programs, process, Group::Running(leader));

        true
    }

    /// Notes where the group of the program numbered `process` stands.
    fn mark(programs: &mut BTreeMap<u64, Program>, process: u64, group: Group) {
        if let Some(program) = programs.get_mut(&process) {
            program.group = group;
        }
    }
}

/// The command that starts the program `invocation` names in a process group of its own, with the environment it
/// states and its stderr piped to the launcher, and the launcher's end of its pipe. A stdin closed is empty and a
/// stdout closed discarded; those connected are both one end of a socket pair, whose other end, set not to block, is
/// the launcher's: refused when the host cannot make the pair.
fn command(invocation: &Invocation) -> Result<(Command, PipeEnd), Unstarted> {
    let mut command = Command::new(invocation.program.as_str());
    command.args(invocation.args.iter().map(Str::as_str)).stderr(ChildStdio::piped()).process_group(0);
    if let Environment::Only(variables) = &invocation.environment {
        command.env_clear().envs(variables.iter().map(|variable| (variable.name.as_str(), variable.value.as_str())));
    }
    let kept = match (invocation.stdin, invocation.stdout) {
        (Stdio::Closed, Stdio::Closed) => {
            command.stdin(ChildStdio::null()).stdout(ChildStdio::null());
            PipeEnd::Closed
        }
        (stdin, stdout) => {
            let (kept, given) = UnixStream::pair().map_err(|_| Unstarted)?;
            kept.set_nonblocking(true).map_err(|_| Unstarted)?;
            command.stdin(wired(stdin, &given)?).stdout(wired(stdout, &given)?);
            PipeEnd::Connected(Socket::Unix(kept))
        }
    };

    Ok((command, kept))
}

/// What a program's stdin or stdout is, as `stdio` asks: nothing, or a descriptor of `given`, the program's end of its
/// socket pair.
fn wired(stdio: Stdio, given: &UnixStream) -> Result<ChildStdio, Unstarted> {
    match stdio {
        Stdio::Closed => Ok(ChildStdio::null()),
        Stdio::Connected => {
            given.try_clone().map(|given| ChildStdio::from(OwnedFd::from(given))).map_err(|_| Unstarted)
        }
    }
}

/// Starts the program numbered `process` with `command`, delivers whether it started, then waits for it to exit,
/// reaping it with the programs locked, and delivers how it did with the head and tail of its stderr: a program's own
/// thread.
fn keep(
    shared: &Shared,
    process: u64,
    mut command: Command,
    started: Deliver<Result<(), Unstarted>>,
    exit: Deliver<Result<Exited, Unwaited>>,
) {
    if shared.abort_if_dropped(process) {
        drop(command);
        started.deliver(Err(Unstarted));
        return;
    }
    let stderr = Arc::new(HeadAndTail::default());
    let spawned = command.spawn();
    // The program's ends of its pipe are its own now: the launcher's copies close, so the pipe reads to its end once
    // the program, and whatever it started, has exited.
    drop(command);
    let running = spawned.map_err(|_| Unstarted).and_then(|child| read_stderr(child, &stderr));
    let mut child = match running {
        Ok(child) => child,
        Err(unstarted) => {
            shared.state().programs.remove(&process);
            started.deliver(Err(unstarted));
            return;
        }
    };
    let leader = child.id();
    if !register_or_kill(shared, process, &mut child) {
        started.deliver(Err(Unstarted));
        return;
    }
    started.deliver(Ok(()));

    let reaped = if has_exited(leader) {
        reap_locked(shared, process, &mut child)
    } else {
        // The wait that leaves the program to be reaped failed: it is reaped first, and marked after.
        let reaped = child.wait();
        Shared::mark(&mut shared.state().programs, process, Group::Reaped);
        reaped
    };
    let exited = reaped.map(status).map_err(|_| Unwaited);
    exit.deliver(exited.map(|status| Exited { status, stderr: Str::from_owned(stderr.text(DRAIN_WITHIN)) }));
}

/// Marks `process` as reaped and reaps `child` while holding the launcher's lock, so no signal can race with the OS
/// freeing the leader's pid.
#[allow(
    clippy::significant_drop_tightening,
    reason = "the lock stays held across wait so no signal races with reaping the leader"
)]
fn reap_locked(shared: &Shared, process: u64, child: &mut Child) -> io::Result<WaitStatus> {
    let mut state = shared.state();
    Shared::mark(&mut state.programs, process, Group::Reaped);
    let reaped = child.wait();
    drop(state);

    reaped
}

/// Records `child` as the running leader of `process`, unless the launcher has dropped, in which case its process group
/// is killed and reaped so no program outlives the launcher.
fn register_or_kill(shared: &Shared, process: u64, child: &mut Child) -> bool {
    let leader = child.id();
    if shared.admit_running(process, leader) {
        return true;
    }
    // `child` has not been reaped yet, so `leader` still names its process group and no other.
    signal_group(leader, Signal::Kill);
    let _ = child.wait();

    false
}

/// `child`, its stderr read into `kept` by a thread of its own: refused, the child killed and reaped, when the host
/// cannot make the thread, as a program whose stderr no one reads would stall on it.
fn read_stderr(mut child: Child, kept: &Arc<HeadAndTail>) -> Result<Child, Unstarted> {
    let Some(stderr) = child.stderr.take() else {
        return Ok(child);
    };
    let reading = Arc::clone(kept);
    #[allow(clippy::disallowed_methods)] // The native host owns the real threads (ADR-0001).
    let spawned =
        thread::Builder::new().name(format!("aethereal-stderr-{}", child.id())).spawn(move || reading.read(stderr));
    if spawned.is_err() {
        // The program never ran as the launcher's: it is ended before anyone could have signalled it.
        let _ = child.kill();
        let _ = child.wait();
        return Err(Unstarted);
    }

    Ok(child)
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::process::ExitStatusExt;

    #[test]
    fn dropping_launcher_before_spawn_never_runs_a_starting_program() {
        // Catches `ProcessGroups::drop` ignoring `Group::Starting`: a start thread that reaches `keep` after the
        // launcher drops would otherwise spawn and orphan its child.
        let launcher = ProcessGroups::default();
        let shared = Arc::clone(&launcher.shared);
        let (deliver_started, started) = Oneshot::pair();
        let (deliver_exit, exit) = Oneshot::pair();
        assert!(shared.admit(1, Program { group: Group::Starting, exit }));
        drop(launcher);

        let mut command = Command::new("/bin/sh");
        command.args(["-c", "exit 0"]);
        keep(&shared, 1, command, deliver_started, deliver_exit);

        assert!(matches!(pollster::block_on(started), Ok(Err(Unstarted))));
        assert!(shared.state().programs.is_empty());
    }

    #[test]
    fn dropping_launcher_mid_start_kills_and_reaps_the_spawned_group() {
        // Catches `ProcessGroups::drop` running between `Command::spawn` and marking `Group::Running`: `Drop` sees
        // `Group::Starting` and signals nothing, so registering the child must see the drop and kill its group.
        let launcher = ProcessGroups::default();
        let shared = Arc::clone(&launcher.shared);
        let (_deliver_exit, exit) = Oneshot::pair();
        assert!(shared.admit(1, Program { group: Group::Starting, exit }));

        let mut command = Command::new("/bin/sh");
        command.args(["-c", "exec sleep 60"]).stdin(ChildStdio::null()).stdout(ChildStdio::null()).process_group(0);
        let Ok(mut child) = command.spawn() else {
            panic!("the test spawns a lingering shell");
        };
        drop(launcher);

        assert!(!register_or_kill(&shared, 1, &mut child));
        assert!(shared.state().programs.is_empty());
        let Ok(Some(waited)) = child.try_wait() else {
            panic!("the killed child is already reaped");
        };
        assert_eq!(waited.signal(), Some(libc::SIGKILL));
    }
}
