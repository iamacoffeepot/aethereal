//! How the native host runs jobs (ADR-0005, ADR-0034): a crew of threads for computing, on the caches the engine's
//! workers leave free, so a long computation never holds up another or a turn, and one thread for waiting, sleeping in a poller over the jobs that wait, so one
//! waiting never occupies a core.

mod io;
mod poller;
#[cfg(test)]
mod tests;

use crate::Monotonic;
use crate::pool::{BlockingCrew, Cores, GroupHint, WorkerStack};
use aethereal_actor::{JobId, JobType, Runner, Services};
use aethereal_substrate::{BlockingRunner, BlockingWork, Engine, Inline, Jobs, Taken};
use io::Io;
pub use poller::Poller;
use std::num::NonZeroUsize;
use std::sync::Arc;
use std::thread::JoinHandle;

/// A piece of blocking work the compute crew runs: a job's computation, or a blocking actor's turn (ADR-0018,
/// ADR-0072).
#[allow(
    clippy::large_enum_variant,
    reason = "jobs are handed out far more often than blocking turns, so a job goes unboxed and a turn boxed; the \
              lint fires only where pointers are wide"
)]
pub enum BlockingTask {
    /// A job, run with [`Inline`].
    Job(JobId, JobType, Taken),
    /// A blocking actor's turn.
    Actor(Box<BlockingWork>),
}

impl BlockingTask {
    /// Runs it with `inline`, on a thread of the crew's group `ran_on`.
    fn run(self, inline: &Inline, ran_on: GroupHint) {
        match self {
            Self::Job(id, of, job) => inline.start(id, of, job),
            Self::Actor(work) => work.run_with_clock(ran_on.group(), &Monotonic::new()),
        }
    }
}

/// What hands a blocking actor's turn to the compute crew, near the cache its last turn ran in (ADR-0011, ADR-0072).
struct CrewTurns {
    crew: Arc<BlockingCrew<BlockingTask>>,
}

impl BlockingRunner for CrewTurns {
    fn run(&self, work: BlockingWork, near: usize) {
        self.crew.submit_near(GroupHint::new(near), BlockingTask::Actor(Box::new(work)));
    }

    fn concurrency(&self) -> Option<usize> {
        Some(self.crew.worker_count())
    }

    fn run_overflow(&self, work: BlockingWork, near: usize) {
        self.crew.submit_overflow(GroupHint::new(near), BlockingTask::Actor(Box::new(work)));
    }
}

/// Minimum stack size for compute job threads so Cranelift compilation on large WebAssembly modules does not
/// overflow Rust's 2 MiB default thread stack.
pub const MIN_JOB_STACK_BYTES: usize = 8 << 20;

/// The most compute threads [`Runners::beside`] makes by default, however many cores the engine leaves free.
///
/// Sized for 16- to 32-core workstations so multi-core `#[actor(blocking)]` workers fill spare L3 cache groups
/// cleanly without standing up unbounded allocator arenas on larger servers; callers can override the exact count
/// via [`Runners::beside_configured`] or `--running.blocking-workers`.
pub const MOST_BESIDE_THREADS: usize = 32;

/// The native host's job runners: threads for computing, each taking the next computation handed out and running it
/// with [`Inline`], and one thread for waiting, sleeping in a poller over every job that waits for a clock
/// or a socket, so a job that waits never sits on a computing thread where it could only keep a computation waiting
/// behind a sleep. Dropping it stops its threads once each has finished what it was running, and drops the jobs not
/// finished: they go unanswered.
pub struct Runners {
    /// The compute crew, shared with the engine's blocking actors, whose turns it runs beside its jobs (ADR-0072).
    crew: Arc<BlockingCrew<BlockingTask>>,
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
            BlockingCrew::unpinned("aethereal-job", job_stack(stack_size_bytes), threads, move |task, ran_on| {
                BlockingTask::run(task, &inline, ran_on);
            });

        Self::with_crew(crew, services, poller)
    }

    /// Runners computing on `crew`, their jobs reaching the host's `services`, the thread for waiting sleeping in
    /// `poller`.
    fn with_crew(crew: BlockingCrew<BlockingTask>, services: Arc<Services>, poller: Arc<Poller>) -> Self {
        let (io, waiting) = Io::new(Monotonic::new(), services, poller);

        Self { crew: Arc::new(crew), io, io_threads: vec![waiting] }
    }

    /// How many compute and blocking-actor worker threads this crew runs.
    #[must_use]
    pub fn worker_count(&self) -> usize {
        self.crew.worker_count()
    }

    /// What runs blocking actors' turns on its compute crew, beside its jobs, each handed first to the cache group its
    /// actor's last turn ran on (ADR-0011, ADR-0072).
    #[must_use]
    pub fn blocking_runner(&self) -> Arc<dyn BlockingRunner> {
        Arc::new(CrewTurns { crew: Arc::clone(&self.crew) })
    }

    /// Runs `engine`'s jobs and its blocking actors' turns from now on, on these runners' one crew (ADR-0018, ADR-0072).
    pub fn run_for(self, engine: &mut Engine) {
        engine.set_blocking(self.blocking_runner());
        engine.set_jobs(Arc::new(self));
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
    /// jobs and blocking turns that compute, and each takes its own allocator arenas and caches. Past the cap, the
    /// blocking turns that would fill more threads, WASI runs and module compiles among them, wait for one of these.
    /// [`Self::new`] and [`Self::polling_with_stack`] make as many threads as their caller asks.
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
        Self::beside_configured(workers, None, services, poller, stack_size_bytes)
    }

    /// Runners beside an engine of `workers` step workers with an optional explicit `blocking_workers` count and at
    /// least `stack_size_bytes` bytes of OS stack per compute thread.
    ///
    /// When `blocking_workers` is `None`, takes the spare physical cores across spare cache groups up to
    /// [`MOST_BESIDE_THREADS`]. When `Some(count)`, spawns exactly `count` compute threads distributed across those
    /// spare cache groups so step workers' cache stays isolated.
    ///
    /// # Panics
    ///
    /// Panics when the host cannot make a thread.
    #[must_use]
    pub fn beside_configured(
        workers: NonZeroUsize,
        blocking_workers: Option<NonZeroUsize>,
        services: Arc<Services>,
        poller: Arc<Poller>,
        stack_size_bytes: usize,
    ) -> Self {
        let inline = Inline::new(Arc::clone(&services));
        let stack = job_stack(stack_size_bytes);
        let cores = Cores::of_host();
        let crew = match blocking_workers {
            Some(count) => {
                BlockingCrew::beside_sized("aethereal-job", stack, &cores, workers, count, move |task, ran_on| {
                    BlockingTask::run(task, &inline, ran_on);
                })
            }
            None => BlockingCrew::beside(
                "aethereal-job",
                stack,
                &cores,
                workers,
                MOST_BESIDE_THREADS,
                move |task, ran_on| {
                    BlockingTask::run(task, &inline, ran_on);
                },
            ),
        };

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
        self.crew.submit(BlockingTask::Job(id, of, job));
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
