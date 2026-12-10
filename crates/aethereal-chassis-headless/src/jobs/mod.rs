//! How the native host runs jobs (ADR-0005, ADR-0034): a crew of threads for computing, on the caches the engine's
//! workers leave free, so a long computation never holds up another or a turn, and one thread for waiting, sleeping in a poller over the jobs that wait, so one
//! waiting never occupies a core.

mod io;
mod poller;
#[cfg(test)]
mod tests;

use crate::Monotonic;
use crate::pool::{BlockingCrew, Cores, WorkerStack};
use aethereal_actor::{JobId, JobType, Runner, Services};
use aethereal_substrate::{Inline, Jobs, Taken};
use io::Io;
pub use poller::Poller;
use std::num::NonZeroUsize;
use std::sync::Arc;
use std::thread::JoinHandle;

/// Minimum stack size for compute job threads so Cranelift compilation on large WebAssembly modules does not
/// overflow Rust's 2 MiB default thread stack.
pub const MIN_JOB_STACK_BYTES: usize = 8 << 20;

/// The most compute threads [`Runners::beside`] makes, however many cores the engine leaves free.
pub const MOST_BESIDE_THREADS: usize = 8;

/// The native host's job runners: threads for computing, each taking the next computation handed out and running it
/// with [`Inline`], and one thread for waiting, sleeping in a poller over every job that waits for a clock
/// or a socket, so a job that waits never sits on a computing thread where it could only keep a computation waiting
/// behind a sleep. Dropping it stops its threads once each has finished what it was running, and drops the jobs not
/// finished: they go unanswered.
pub struct Runners {
    crew: BlockingCrew<(JobId, JobType, Taken)>,
    io: Io,
    /// The waiting thread, held as a list so it can be taken out and joined on drop before the pool drops.
    io_threads: Vec<JoinHandle<()>>,
}

impl Runners {
    /// Runners on `threads` threads of their own, their jobs reaching the host's `services` (ADR-0034), the thread for
    /// waiting sleeping in a poller of its own.
    ///
    /// # Panics
    ///
    /// Panics when the host cannot make a thread, or its poller.
    #[must_use]
    pub fn new(threads: NonZeroUsize, services: Arc<Services>) -> Self {
        Self::polling(threads, services, Arc::new(Poller::new()))
    }

    /// Runners on `threads` threads of their own, their jobs reaching the host's `services` (ADR-0034), the thread for
    /// waiting sleeping in `poller`, which the host serves its jobs as their `Readiness` (ADR-0033).
    ///
    /// # Panics
    ///
    /// Panics when the host cannot make a thread.
    #[must_use]
    pub fn polling(threads: NonZeroUsize, services: Arc<Services>, poller: Arc<Poller>) -> Self {
        Self::polling_with_stack(threads, services, poller, MIN_JOB_STACK_BYTES)
    }

    /// Runners on `threads` threads of their own, each given at least `stack_size_bytes` bytes of OS stack, their jobs
    /// reaching the host's `services` (ADR-0034), the thread for waiting sleeping in `poller`.
    ///
    /// # Panics
    ///
    /// Panics when the host cannot make a thread.
    #[must_use]
    pub fn polling_with_stack(
        threads: NonZeroUsize,
        services: Arc<Services>,
        poller: Arc<Poller>,
        stack_size_bytes: usize,
    ) -> Self {
        let inline = Inline::new(Arc::clone(&services));
        let crew =
            BlockingCrew::unpinned("aethereal-job", job_stack(stack_size_bytes), threads, move |(id, of, job), _| {
                inline.start(id, of, job);
            });

        Self::with_crew(crew, services, poller)
    }

    /// Runners computing on `crew`, their jobs reaching the host's `services`, the thread for waiting sleeping in
    /// `poller`.
    fn with_crew(crew: BlockingCrew<(JobId, JobType, Taken)>, services: Arc<Services>, poller: Arc<Poller>) -> Self {
        let (io, waiting) = Io::new(Monotonic::new(), services, poller);

        Self { crew, io, io_threads: vec![waiting] }
    }

    /// Runners on the cores an engine run on `workers` workers leaves free, one at the least, their jobs reaching the
    /// host's `services`, the thread for waiting sleeping in `poller`.
    ///
    /// # Panics
    ///
    /// Panics when the host cannot make a thread.
    #[must_use]
    pub fn beside(workers: NonZeroUsize, services: Arc<Services>, poller: Arc<Poller>) -> Self {
        Self::beside_with_stack(workers, services, poller, MIN_JOB_STACK_BYTES)
    }

    /// Runners on the cores an engine run on `workers` workers leaves free, one at the least and
    /// [`MOST_BESIDE_THREADS`] at the most, each compute thread given at least `stack_size_bytes` bytes of OS stack.
    ///
    /// Each cache the engine's workers leave whole is a group of the crew's, its threads kept to the first hardware
    /// threads of its cores, and a computation stays in the cache it was handed to while a thread there is free
    /// (ADR-0011).
    ///
    /// The cap keeps a host of many cores from standing up a compute thread for each: every one is idle but for the
    /// jobs that compute, each takes its own allocator arenas and caches, and the jobs that would fill them, WASI runs
    /// among them, run on threads of their capability's own. [`Self::new`] and [`Self::polling_with_stack`] make as
    /// many threads as their caller asks.
    ///
    /// # Panics
    ///
    /// Panics when the host cannot make a thread.
    #[must_use]
    pub fn beside_with_stack(
        workers: NonZeroUsize,
        services: Arc<Services>,
        poller: Arc<Poller>,
        stack_size_bytes: usize,
    ) -> Self {
        let inline = Inline::new(Arc::clone(&services));
        let stack = job_stack(stack_size_bytes);
        let crew = BlockingCrew::beside(
            "aethereal-job",
            stack,
            &Cores::of_host(),
            workers,
            MOST_BESIDE_THREADS,
            move |(id, of, job), _| inline.start(id, of, job),
        );

        Self::with_crew(crew, services, poller)
    }
}

/// The stack of a compute thread asked for `stack_size_bytes` bytes: [`MIN_JOB_STACK_BYTES`] at the least.
fn job_stack(stack_size_bytes: usize) -> WorkerStack {
    WorkerStack::Sized(stack_size_bytes.max(MIN_JOB_STACK_BYTES))
}

impl Jobs for Runners {
    fn start(&self, id: JobId, of: JobType, job: Taken) {
        let waits = of.runner() == Runner::Io;
        if waits {
            self.io.start(id, of, job);
            return;
        }
        self.crew.submit((id, of, job));
    }

    /// A job that waits is dropped. One for computing is polled once, and has finished by the time it is taken.
    fn stop(&self, id: JobId) {
        self.io.stop(id);
    }

    fn most(&self) -> usize {
        usize::MAX
    }
}

impl Drop for Runners {
    fn drop(&mut self) {
        self.io.end();
        for thread in self.io_threads.drain(..) {
            // A thread that panicked has gone already, and its job with it.
            let _ = thread.join();
        }
    }
}
