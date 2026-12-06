//! The launcher's ends of a program's pipes: resources a [`Pipe`](crate::Pipe) owns, read and written without blocking
//! through what the host's launcher made, and waited on through the launcher (ADR-0010, ADR-0040).

use aethereal_actor::Resource;
use std::io::{self, IoSlice};

/// What the host's launcher makes of the read end of one of a program's pipes, its stdout or its stderr: read without
/// blocking, a read that would wait answering `WouldBlock`, and the end of the pipe answering 0. It closes as it drops.
pub trait PipeRead: Send {
    /// What names it to the launcher's [`ready`](crate::Launcher::ready): on a host whose pipes are descriptors, its
    /// own.
    fn token(&self) -> u64;

    /// Reads what the pipe holds into `bytes`.
    ///
    /// # Errors
    ///
    /// `WouldBlock` when nothing has arrived, `Interrupted` to be read again, and any other the pipe failed with.
    fn read(&self, bytes: &mut [u8]) -> io::Result<usize>;
}

/// What the host's launcher makes of the write end of a program's stdin: written without blocking, a write that would
/// wait answering `WouldBlock`, and a write once the program has closed its end failing, never ending the engine's own
/// process (no `SIGPIPE`). It closes as it drops, and the program reads to its end.
pub trait PipeWrite: Send {
    /// What names it to the launcher's [`ready`](crate::Launcher::ready).
    fn token(&self) -> u64;

    /// Writes as much of `slices`, in order, as the pipe takes now, with one gathered write.
    ///
    /// # Errors
    ///
    /// `WouldBlock` when the pipe is full, `Interrupted` to be written again, and any other the pipe failed with,
    /// `BrokenPipe` once the program has closed its end.
    fn write(&self, slices: &[IoSlice<'_>]) -> io::Result<usize>;
}

/// The read end of a program's stdout or its stderr, as a pipe owns it.
pub struct ReadEnd {
    end: Box<dyn PipeRead>,
}

impl Resource for ReadEnd {}

impl ReadEnd {
    /// The read end `end` is.
    #[must_use]
    pub fn new(end: Box<dyn PipeRead>) -> Self {
        Self { end }
    }

    /// What names it to the launcher.
    #[must_use]
    pub fn token(&self) -> u64 {
        self.end.token()
    }

    /// Reads what the pipe holds into `bytes`, as [`PipeRead::read`] does.
    ///
    /// # Errors
    ///
    /// As [`PipeRead::read`].
    pub fn read(&self, bytes: &mut [u8]) -> io::Result<usize> {
        self.end.read(bytes)
    }
}

/// The write end of a program's stdin, as a pipe owns it: open, or closed by its owner, so the program reads to its
/// end while the pipe reads on.
pub struct WriteEnd {
    end: Writable,
}

/// Whether a write end is open.
enum Writable {
    Open(Box<dyn PipeWrite>),
    /// Closed: the program's stdin has reached its end.
    Closed,
}

impl Resource for WriteEnd {}

impl WriteEnd {
    /// The write end `end` is, open.
    #[must_use]
    pub fn new(end: Box<dyn PipeWrite>) -> Self {
        Self { end: Writable::Open(end) }
    }

    /// What names it to the launcher, while it is open.
    #[must_use]
    pub fn token(&self) -> Option<u64> {
        match &self.end {
            Writable::Open(end) => Some(end.token()),
            Writable::Closed => None,
        }
    }

    /// Writes as much of `slices` as the pipe takes now, as [`PipeWrite::write`] does.
    ///
    /// # Errors
    ///
    /// As [`PipeWrite::write`], and `BrokenPipe` once it is closed.
    pub fn write(&self, slices: &[IoSlice<'_>]) -> io::Result<usize> {
        match &self.end {
            Writable::Open(end) => end.write(slices),
            Writable::Closed => Err(io::Error::from(io::ErrorKind::BrokenPipe)),
        }
    }

    /// Closes it: the program reads its stdin to its end. Closing again changes nothing.
    pub fn close(&mut self) {
        self.end = Writable::Closed;
    }
}

/// The launcher's ends of a program's pipes, as its start connected them: each `None` that its start left closed, or
/// whose stderr the launcher keeps.
pub struct Ends {
    pub stdin: Option<WriteEnd>,
    pub stdout: Option<ReadEnd>,
    pub stderr: Option<ReadEnd>,
}
