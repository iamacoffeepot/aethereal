//! Waiting, in tests, on what the host's own threads do: the one place a test waits on real time.

use std::thread;
use std::time::{Duration, Instant};

/// How long a test waits on the host's threads: far past what a healthy run takes on a loaded machine, so only a run
/// that never gets there spends it.
pub const BUDGET: Duration = Duration::from_secs(30);

/// Asks `done` until it answers `true`, or until `budget` of real time has passed. The test then asserts on what it
/// saw, so a run that never got there fails naming where it stood.
pub fn until(budget: Duration, mut done: impl FnMut() -> bool) {
    #[allow(clippy::disallowed_methods)] // A test waits on the host's real threads, which run on real time.
    let began = Instant::now();
    loop {
        let is_done = done();
        let is_spent = began.elapsed() >= budget;
        if is_done || is_spent {
            return;
        }
        thread::yield_now();
    }
}

/// Asks whether the process `pid` is gone until it is, or until `budget` of real time has passed, and answers what it
/// last saw. A test asserts on this answer rather than asking [`is_gone`] again: a second look can land in the window
/// where the kernel is reaping the process, or after its id has been reused.
#[cfg(any(target_os = "linux", target_os = "macos", target_os = "ios"))]
#[must_use]
pub fn until_gone(budget: Duration, pid: libc::pid_t) -> bool {
    let mut gone = false;
    until(budget, || {
        gone = is_gone(pid);
        gone
    });

    gone
}

/// Whether the process `pid` is gone: it no longer runs, whether or not its parent has reaped it yet.
#[cfg(any(target_os = "linux", target_os = "macos", target_os = "ios"))]
#[must_use]
pub fn is_gone(pid: libc::pid_t) -> bool {
    #[cfg(target_os = "linux")]
    {
        use std::fs;

        #[allow(clippy::disallowed_methods)] // A test reads the kernel's word on a process, outside the engine.
        let Ok(stat) = fs::read_to_string(format!("/proc/{pid}/stat")) else {
            return true;
        };
        // The state follows the command's name, which is in parentheses and may hold spaces. A zombie (`Z`) has ended
        // and waits on its parent: in a container, an orphan's parent may be an init that never reaps it. A dead
        // process (`X`, or `x` on older kernels) has ended and is being reaped right now: the kernel's wait moves it
        // from `Z` to `X` before it removes its entry here, so a look in that window still finds it.
        let state = stat.rsplit_once(") ").and_then(|(_, rest)| rest.chars().next());
        matches!(state, Some('Z' | 'X' | 'x'))
    }
    #[cfg(not(target_os = "linux"))]
    {
        // SAFETY: `kill` with signal 0 checks the process exists, and touches no memory.
        unsafe { libc::kill(pid, 0) != 0 }
    }
}
