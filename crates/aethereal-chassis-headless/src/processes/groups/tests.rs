use super::*;
use crate::Poller;
use crate::waiting::{self, BUDGET};
use std::io::IoSlice;
use std::os::fd::FromRawFd;
use std::os::unix::process::ExitStatusExt;

/// A launcher whose pipes wait in a poller of its own.
fn launcher() -> ProcessGroups {
    ProcessGroups::new(Arc::new(Poller::new()))
}

/// A program kept as starting under the number 1 of `shared`, its exit never taken.
fn starting(shared: &Shared) -> Deliver<Result<Exited, Unwaited>> {
    let (deliver_exit, exit) = Oneshot::pair();
    assert!(shared.admit(1, Program { group: Group::Starting(Asked::Nothing), claim: Claim::Kept, exit }));

    deliver_exit
}

/// A shell that lingers, in a process group of its own, as a launcher would start it.
fn lingering() -> Child {
    let mut command = Command::new("/bin/sh");
    command.args(["-c", "exec sleep 60"]).stdin(ChildStdio::null()).stdout(ChildStdio::null()).process_group(0);
    let Ok(child) = command.spawn() else {
        panic!("the test spawns a lingering shell");
    };

    child
}

/// What `program` is started with when it runs `script` in `sh`, its stdin, stdout, and stderr closed or kept.
fn shell(script: &'static str) -> Invocation {
    Invocation {
        program: text!("/bin/sh"),
        args: vec![text!("-c"), Str::from_static(script)],
        working_dir: None,
        environment: Environment::Inherited,
        stdin: Stdio::Closed,
        stdout: Stdio::Closed,
        stderr: Stderr::Captured,
    }
}

/// Whether the process `pid` has ended: gone, or a zombie its new parent has not reaped yet, as an orphan's parent in a
/// container may never.
fn is_gone(pid: libc::pid_t) -> bool {
    #[cfg(target_os = "linux")]
    {
        use std::fs;

        #[allow(clippy::disallowed_methods)] // The test reads the kernel's word on a process, outside the engine.
        let Ok(stat) = fs::read_to_string(format!("/proc/{pid}/stat")) else {
            return true;
        };
        // The state follows the command's name, which is in parentheses and may hold spaces.
        let state = stat.rsplit_once(") ").and_then(|(_, rest)| rest.chars().next());
        state == Some('Z')
    }
    #[cfg(not(target_os = "linux"))]
    {
        // SAFETY: `kill` with signal 0 checks the process exists, and touches no memory.
        unsafe { libc::kill(pid, 0) != 0 }
    }
}

#[test]
fn dropping_launcher_before_spawn_never_runs_a_starting_program() {
    // Catches `ProcessGroups::drop` ignoring `Group::Starting`: a start thread that reaches `keep` after the launcher
    // drops would otherwise spawn and orphan its child.
    let launcher = launcher();
    let shared = Arc::clone(&launcher.shared);
    let (deliver_started, started) = Oneshot::pair();
    let deliver_exit = starting(&shared);
    shared.kept();
    drop(launcher);
    shared.state().keeping += 1;

    keep(&shared, 1, &shell("exit 0"), deliver_started, deliver_exit);

    assert!(matches!(pollster::block_on(started), Ok(Err(StartError::Failed { .. }))));
    assert!(shared.state().programs.is_empty());
    assert_eq!(shared.state().keeping, 0, "the thread counted itself done");
}

#[test]
fn dropping_launcher_mid_start_kills_and_reaps_the_spawned_group() {
    // Catches `ProcessGroups::drop` running between `Command::spawn` and marking `Group::Running`: `Drop` sees
    // `Group::Starting` and signals nothing, so registering the child must see the drop and kill its group.
    let launcher = launcher();
    let shared = Arc::clone(&launcher.shared);
    let _deliver_exit = starting(&shared);
    shared.kept();
    let mut child = lingering();
    drop(launcher);

    assert!(!register_or_kill(&shared, 1, &mut child));
    assert!(shared.state().programs.is_empty());
    let Ok(Some(waited)) = child.try_wait() else {
        panic!("the killed child is already reaped");
    };
    assert_eq!(waited.signal(), Some(libc::SIGKILL));
}

#[test]
fn a_signal_asked_while_starting_is_sent_once_the_program_runs() {
    // Catches `signal` passing over `Group::Starting` as there being nothing to signal: a stop asked as the program
    // starts would be lost, and it would run on.
    let launcher = launcher();
    let shared = Arc::clone(&launcher.shared);
    let _deliver_exit = starting(&shared);
    launcher.signal(1, Signal::Terminate);
    let mut child = lingering();

    assert!(register_or_kill(&shared, 1, &mut child));
    let waited = child.wait();

    assert_eq!(waited.ok().and_then(|waited| waited.signal()), Some(libc::SIGTERM));
    shared.kept();
}

#[test]
fn abandoning_a_starting_program_kills_it_once_it_runs_and_forgets_it_once_reaped() {
    // Catches `abandon` that drops a program still starting, which its thread then runs with no one to own it, and one
    // that kills it but leaves its entry for good, as no wait will ever take its exit.
    let launcher = launcher();
    let shared = Arc::clone(&launcher.shared);
    let _deliver_exit = starting(&shared);
    launcher.abandon(1);
    let mut child = lingering();

    assert!(register_or_kill(&shared, 1, &mut child));
    assert!(has_exited(child.id()));
    let reaped = reap_locked(&shared, 1, &mut child);

    assert_eq!(reaped.ok().and_then(|reaped| reaped.signal()), Some(libc::SIGKILL));
    assert!(shared.state().programs.is_empty(), "the abandoned program is forgotten once reaped");
    shared.kept();
}

#[test]
fn a_start_dropped_before_it_is_polled_abandons_its_program() {
    // Catches a start whose future, cancelled with its job, leaves the program it was starting running and kept: no
    // actor would own it, and nothing would ever reap it or forget it.
    let launcher = launcher();
    let shared = Arc::clone(&launcher.shared);

    drop(launcher.start(7, shell("exec sleep 60")));
    let forgotten = || {
        let state = shared.state();
        state.programs.is_empty() && state.keeping == 0
    };
    waiting::until(BUDGET, forgotten);

    assert!(forgotten(), "the program was killed, reaped, and forgotten");
}

#[test]
fn dropping_the_launcher_kills_and_reaps_every_running_program() {
    // Catches a drop that signals its groups and returns at once, leaving each program a zombie until its thread gets
    // to it, or one that never kills a running program, which would then outlive the launcher.
    let launcher = launcher();
    let shared = Arc::clone(&launcher.shared);
    let started = pollster::block_on(launcher.start(3, shell("exec sleep 60")));
    assert!(started.is_ok(), "the program starts");

    drop(launcher);

    let (keeping, reaped) = {
        let state = shared.state();
        (state.keeping, state.programs.values().all(|program| program.group == Group::Reaped))
    };
    assert_eq!(keeping, 0, "every program was reaped before the drop returned");
    assert!(reaped, "every program's group is reaped");
}

#[test]
fn a_program_whose_leader_exits_takes_its_group_with_it() {
    // Catches a launcher that reaps the leader alone, leaving what it started in the background to linger as an
    // orphan holding its stderr open: the exit would then wait out the drain, and the straggler would run for good.
    let launcher = launcher();
    let invocation = shell("sleep 60 & echo $! >&2; exit 0");
    let exited = pollster::block_on(async {
        let started = launcher.start(5, invocation).await;
        assert!(started.is_ok(), "the program starts");
        launcher.wait(5).await
    });
    let Ok(Exited { status, stderr }) = exited else {
        panic!("the exit is told");
    };
    let Ok(straggler) = stderr.trim().parse::<libc::pid_t>() else {
        panic!("the program says what it left behind: {stderr}");
    };

    // The straggler was the launcher's own grandchild, reaped by no one here: once killed it is gone, or a zombie.
    waiting::until(BUDGET, || is_gone(straggler));

    assert_eq!(status, ExitStatus::Code(0));
    assert!(is_gone(straggler), "the straggler {straggler} was killed with its group");
}

#[test]
fn writing_to_a_stdin_whose_program_closed_it_fails_without_sigpipe() {
    // Catches a write end that raises `SIGPIPE` on a closed reader: under the default disposition, which an embedding
    // program may keep, the engine itself would die. The disposition is set to its default for the write.
    let mut ends = [0; 2];
    // SAFETY: `pipe` writes two descriptors into `ends`, which this frame owns.
    assert_eq!(unsafe { libc::pipe(ends.as_mut_ptr()) }, 0);
    // SAFETY: each descriptor was just made, and is owned by nothing else.
    let (reader, writer) = unsafe { (OwnedFd::from_raw_fd(ends[0]), OwnedFd::from_raw_fd(ends[1])) };
    drop(reader);
    let Ok(stdin) = pipes::write_end(writer) else {
        panic!("the write end is set up");
    };

    // SAFETY: the disposition is a default one, which installs no handler.
    let previous = unsafe { libc::signal(libc::SIGPIPE, libc::SIG_DFL) };
    let written = stdin.write(&[IoSlice::new(b"lost")]);
    // SAFETY: as above, putting back what was there.
    unsafe { libc::signal(libc::SIGPIPE, previous) };

    assert_eq!(written.map_err(|error| error.kind()), Err(ErrorKind::BrokenPipe));
}
