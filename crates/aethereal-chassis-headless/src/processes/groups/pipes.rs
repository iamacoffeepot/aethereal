//! The launcher's ends of a program's pipes on the native host: each a descriptor of its own, set not to block, waited
//! on in the host's poller, and written so that a program that closed its stdin never ends the engine with `SIGPIPE`
//! (ADR-0040).

use aethereal_process::{PipeRead, PipeWrite, ReadEnd, WriteEnd};
use std::fs::File;
use std::io::{self, IoSlice, Read as _, Write as _};
use std::os::fd::{AsRawFd, OwnedFd};

/// The read end of a program's stdout or stderr.
struct Output(File);

/// The write end of a program's stdin.
struct Input(File);

impl PipeRead for Output {
    fn token(&self) -> u64 {
        token(&self.0)
    }

    fn read(&self, bytes: &mut [u8]) -> io::Result<usize> {
        // A pipe is read through `&`, as a file is.
        (&self.0).read(bytes)
    }
}

impl PipeWrite for Input {
    fn token(&self) -> u64 {
        token(&self.0)
    }

    fn write(&self, slices: &[IoSlice<'_>]) -> io::Result<usize> {
        without_sigpipe(|| (&self.0).write_vectored(slices))
    }
}

/// The read end `pipe` is, set not to block.
pub fn read_end(pipe: OwnedFd) -> io::Result<ReadEnd> {
    set_nonblocking(&pipe)?;

    Ok(ReadEnd::new(Box::new(Output(File::from(pipe)))))
}

/// The write end `pipe` is, set not to block, and on Apple's systems set to fail a write rather than raise `SIGPIPE`.
pub fn write_end(pipe: OwnedFd) -> io::Result<WriteEnd> {
    set_nonblocking(&pipe)?;
    #[cfg(any(target_os = "macos", target_os = "ios"))]
    set_no_sigpipe(&pipe)?;

    Ok(WriteEnd::new(Box::new(Input(File::from(pipe)))))
}

/// The descriptor of `pipe`, which names it to the host's poller.
fn token(pipe: &File) -> u64 {
    // A descriptor is never negative; one that were would name nothing, and be waited on as nothing.
    u64::try_from(pipe.as_raw_fd()).unwrap_or(u64::MAX)
}

/// Sets `pipe` not to block: the launcher's end alone, as the program's end is another open file.
fn set_nonblocking(pipe: &OwnedFd) -> io::Result<()> {
    // SAFETY: `fcntl` reads the flags of a descriptor `pipe` owns, and touches no memory of this process.
    let flags = unsafe { libc::fcntl(pipe.as_raw_fd(), libc::F_GETFL) };
    if flags < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: as above, setting the flags read with `O_NONBLOCK` added.
    let set = unsafe { libc::fcntl(pipe.as_raw_fd(), libc::F_SETFL, flags | libc::O_NONBLOCK) };
    if set < 0 {
        return Err(io::Error::last_os_error());
    }

    Ok(())
}

/// Sets `pipe` to fail a write once its reader has closed, with `EPIPE`, rather than raise `SIGPIPE`.
#[cfg(any(target_os = "macos", target_os = "ios"))]
fn set_no_sigpipe(pipe: &OwnedFd) -> io::Result<()> {
    // From Apple's `<sys/fcntl.h>` (`#define F_SETNOSIGPIPE 73`), not yet exported by `libc`.
    const F_SETNOSIGPIPE: libc::c_int = 73;

    // SAFETY: `fcntl` sets a flag of a descriptor `pipe` owns, and touches no memory of this process.
    let set = unsafe { libc::fcntl(pipe.as_raw_fd(), F_SETNOSIGPIPE, 1) };
    if set < 0 {
        return Err(io::Error::last_os_error());
    }

    Ok(())
}

/// Apple's systems set each write end not to raise `SIGPIPE`, so a write is made as it is.
#[cfg(any(target_os = "macos", target_os = "ios"))]
fn without_sigpipe(write: impl FnOnce() -> io::Result<usize>) -> io::Result<usize> {
    write()
}

/// Makes `write` with `SIGPIPE` blocked on this thread, so a write to a pipe whose reader has closed fails with `EPIPE`
/// and never ends the engine, whatever the program's disposition of `SIGPIPE`: Linux has no flag on a pipe that keeps
/// the signal back. A `SIGPIPE` the write raised is taken while it is blocked, unless one was pending before, which is
/// left as it was; then the thread's mask is put back.
#[cfg(target_os = "linux")]
fn without_sigpipe(write: impl FnOnce() -> io::Result<usize>) -> io::Result<usize> {
    use std::mem::MaybeUninit;
    use std::ptr;

    let mut sigpipe = MaybeUninit::<libc::sigset_t>::uninit();
    // SAFETY: `sigemptyset` initialises the set this frame owns, and `sigaddset` adds to it once it is initialised.
    let sigpipe = unsafe {
        libc::sigemptyset(sigpipe.as_mut_ptr());
        libc::sigaddset(sigpipe.as_mut_ptr(), libc::SIGPIPE);
        sigpipe.assume_init()
    };
    let mut pending = MaybeUninit::<libc::sigset_t>::uninit();
    // SAFETY: `sigemptyset` initialises the set, and `sigpending` writes the signals pending into it.
    let pending = unsafe {
        libc::sigemptyset(pending.as_mut_ptr());
        libc::sigpending(pending.as_mut_ptr());
        pending.assume_init()
    };
    // SAFETY: `pending` is an initialised set.
    let was_pending = unsafe { libc::sigismember(&raw const pending, libc::SIGPIPE) } == 1;
    let mut previous = MaybeUninit::<libc::sigset_t>::uninit();
    // SAFETY: `pthread_sigmask` reads the set to block and writes the thread's mask before into `previous`.
    let blocked = unsafe { libc::pthread_sigmask(libc::SIG_BLOCK, &raw const sigpipe, previous.as_mut_ptr()) };
    if blocked != 0 {
        return Err(io::Error::from_raw_os_error(blocked));
    }
    let written = write();

    let broke = written.as_ref().is_err_and(|error| error.kind() == io::ErrorKind::BrokenPipe);
    if broke && !was_pending {
        let now = libc::timespec { tv_sec: 0, tv_nsec: 0 };
        loop {
            // SAFETY: the set and the timeout outlive the call, and no information is asked for.
            let taken = unsafe { libc::sigtimedwait(&raw const sigpipe, ptr::null_mut(), &raw const now) };
            let is_interrupted = taken < 0 && io::Error::last_os_error().kind() == io::ErrorKind::Interrupted;
            if !is_interrupted {
                break;
            }
        }
    }
    // SAFETY: `previous` was written by the call that blocked `SIGPIPE`, and is put back whole.
    let _ = unsafe { libc::pthread_sigmask(libc::SIG_SETMASK, previous.as_ptr(), ptr::null_mut()) };

    written
}
