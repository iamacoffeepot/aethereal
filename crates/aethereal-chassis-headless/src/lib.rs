//! The headless chassis: the native host with nothing but the engine, its workers, and its clock (ADR-0001).
//!
//! It is a program's [`Host`](aethereal_substrate::Host) (ADR-0029): `Headless::program()`, its roots listed, then
//! `run`, or `build` for a test to step. Its command line, environment, and a file are read into a program by
//! [`native`] (ADR-0028), which the desktop host shares.
//!
//! The substrate plans each step and runs a share of it wherever it is
//! asked to; this host owns the threads those shares run on and the clock
//! their turns are timed by. Between steps it wakes or parks workers as the
//! plan says (ADR-0011).

mod blocking;
mod bloomery;
mod clock;
#[cfg(not(target_arch = "wasm32"))]
mod driver;
mod files;
#[cfg(not(target_arch = "wasm32"))]
pub mod guest;
pub mod guide;
mod jobs;
#[cfg(not(target_arch = "wasm32"))]
mod journal;
mod link;
pub mod native;
mod pool;
mod processes;
mod program;
#[cfg(not(target_arch = "wasm32"))]
mod reactors;
mod rehearsal;
mod resident;
mod running;
#[cfg(not(target_arch = "wasm32"))]
mod secrets;
mod sessions;
mod store;
mod tcp;
#[cfg(test)]
mod tests;
#[cfg(not(target_arch = "wasm32"))]
mod tls;
#[cfg(not(target_arch = "wasm32"))]
mod wasi;
#[cfg(not(target_arch = "wasm32"))]
mod wasm;
// A test of this crate, or one that steps it through the harness, waits on the host's threads through it.
#[cfg(any(test, feature = "harness"))]
pub mod waiting;

pub use blocking::{BlockingPool, Deliver, Errand, Lost, Oneshot};
pub use bloomery::bootstrap_acp_sessions;
pub use clock::{Monotonic, WallClock};
#[cfg(not(target_arch = "wasm32"))]
pub use driver::{WasmExecutor, bootstrap_driver};
pub use files::{Directories, FileRoots};
pub use jobs::{BlockingTask, MOST_BESIDE_THREADS, Poller, Runners};
#[cfg(not(target_arch = "wasm32"))]
pub use journal::{JournalDirectory, bootstrap_journal};
pub use link::{NoRandomness, SystemRandomness};
#[cfg(not(target_arch = "wasm32"))]
pub use reactors::{ViewSnapshotDirectory, WasmReactorExecutor, WasmViewExecutor, bootstrap_reactors};
#[cfg(not(target_arch = "wasm32"))]
pub use wasi::{MOST_CACHED_MODULES, WasmWasiExecutor, bootstrap_wasi, default_wasi_cache_dir};
#[cfg(not(target_arch = "wasm32"))]
pub use wasm::{Unstarted, default_wasm_cache_dir};

use aethereal_actor::Time;
use aethereal_audio::AudioSink;
use aethereal_pace::Clockwork;
#[cfg(feature = "harness")]
use aethereal_substrate::harness::{Budget, Steps};
use aethereal_substrate::{Clock, Engine, Split, SplitCost, Workers};
pub use pool::{Measured, WorkerStack};
#[cfg(any(target_os = "linux", target_os = "macos", target_os = "ios"))]
pub use processes::ProcessGroups;
pub use program::{RunningSettings, Serving};
pub use resident::resident;
pub use running::{Exit, Timer};
#[cfg(not(target_arch = "wasm32"))]
pub use secrets::{
    ExternalSecretSettings, MasterKey, NativeSecretStore, SecretTyping, SecretsAdminFailure, SecretsBootSettings,
    SecretsUnopened, bootstrap_secrets, run_secrets_admin,
};
pub use sessions::CredentialFile;
pub use store::StoreDirectory;
pub use tcp::Dialers;
#[cfg(not(target_arch = "wasm32"))]
pub use tls::{RustlsConnector, RustlsStream, TlsBootSettings, Untrusted, bootstrap_tls};

#[cfg(feature = "harness")]
use core::time::Duration;
use pool::Pool;
use std::num::NonZeroUsize;
#[cfg(feature = "harness")]
use std::thread;

/// An engine run on native workers.
pub struct Headless {
    engine: Engine,
    pool: Pool,
    clock: Monotonic,
    /// Where each step's wall time is read from: the system's wall clock unless a test fixed it (ADR-0001).
    wall_clock: WallClock,
    /// What splitting a step among the workers costs, as rehearsed when the host was made: among two first, then
    /// three, and so on, as [`SplitCost::new`] reads it.
    split: Vec<u64>,
    /// The pacer's, which holds the program's clock or lets it run: one that asks nothing unless the program lists a
    /// pacer (ADR-0045).
    clockwork: Clockwork,
    /// The audio root's real-time consumer sink, when the program lists `Audio` (ADR-0073 §6).
    audio: Option<AudioSink>,
}

impl Headless {
    /// `engine` run on at most `workers` workers, the calling thread among them.
    ///
    /// Every worker but the calling thread starts parked. What waking one costs, and what splitting a step among
    /// them does, are measured here. The engine's figures read the program's memory as the operating system reports
    /// it (ADR-0053).
    #[must_use]
    pub fn new(engine: Engine, workers: NonZeroUsize) -> Self {
        Self::with_worker_stack(engine, workers, WorkerStack::Default)
    }

    /// Minimum OS worker stack required to run `engine`'s configured [`Guests`](aethereal_actor::Guests) safely.
    #[must_use]
    pub fn guest_worker_stack(engine: &Engine) -> WorkerStack {
        #[cfg(not(target_arch = "wasm32"))]
        {
            let min_bytes = engine.guest_min_wasm_stack_bytes();
            if min_bytes == 0 {
                WorkerStack::Default
            } else {
                wasm::worker_stack(u64::try_from(min_bytes).unwrap_or(u64::MAX))
            }
        }
        #[cfg(target_arch = "wasm32")]
        {
            let _ = engine;
            WorkerStack::Default
        }
    }

    /// `engine` run on at most `workers` workers configured with `worker_stack`.
    #[must_use]
    pub fn with_worker_stack(mut engine: Engine, workers: NonZeroUsize, worker_stack: WorkerStack) -> Self {
        let worker_stack = worker_stack.max_with(Self::guest_worker_stack(&engine));
        engine.set_process(resident);
        let clock = Monotonic::new();
        let mut pool = Pool::new(workers, &clock, worker_stack);
        let split = rehearsal::split_cost(&engine, &mut pool, clock);

        Self {
            engine,
            pool,
            clock,
            wall_clock: WallClock::System,
            split,
            clockwork: Clockwork::unlisted(),
            audio: None,
        }
    }

    /// The host, its clock held and advanced as the pacer that asks through `clockwork` says (ADR-0045).
    #[must_use]
    pub fn with_clockwork(mut self, clockwork: Clockwork) -> Self {
        self.clockwork = clockwork;

        self
    }

    /// The host, keeping the real-time [`AudioSink`] served when a program lists `Audio` (ADR-0073 §6).
    #[must_use]
    pub fn with_audio_sink(mut self, audio: Option<AudioSink>) -> Self {
        self.audio = audio;

        self
    }

    /// Mutable access to the [`AudioSink`] served by `Audio`, for deterministic on-demand block stepping in tests.
    pub fn audio_sink(&mut self) -> Option<&mut AudioSink> {
        self.audio.as_mut()
    }

    /// Takes ownership of the [`AudioSink`] served by `Audio`, if the program listed it.
    pub fn take_audio_sink(&mut self) -> Option<AudioSink> {
        self.audio.take()
    }

    /// Reads each later step's wall time from `wall_clock`: a test fixes it to state the wall time it reasons about.
    pub const fn set_wall_clock(&mut self, wall_clock: WallClock) {
        self.wall_clock = wall_clock;
    }

    /// The engine, as of the last step.
    #[must_use]
    pub const fn engine(&self) -> &Engine {
        &self.engine
    }

    /// The engine, to add roots to between steps.
    pub const fn engine_mut(&mut self) -> &mut Engine {
        &mut self.engine
    }

    /// What the steps run so far cost.
    #[must_use]
    pub const fn measured(&self) -> Measured {
        self.pool.measured()
    }

    /// Runs one step: plans it for the workers there are, runs its shares on them, and applies what they left, each
    /// part of the views folded on the workers that ran the step. A step planned for one worker runs whole on this
    /// thread, where its parts lie, and the workers the plan keeps spin through it.
    ///
    /// # Panics
    ///
    /// Panics with a turn's panic, and when a turn makes an actor under an id the table already holds (ADR-0008).
    pub fn step(&mut self) {
        let workers = self.pool.workers(SplitCost::new(&self.split));
        step(&mut self.engine, &mut self.pool, self.clock, self.wall_clock, workers);
    }

    /// Runs steps until no actor has anything to run, then parks every worker.
    pub fn run_until_idle(&mut self) {
        while !self.engine.is_idle() {
            self.step();
        }

        self.pool.park();
    }

    /// Parks every worker: for a host that steps the engine itself, as it waits on something else between steps.
    pub fn park(&mut self) {
        self.pool.park();
    }
}

/// A harness steps the host as [`Headless::run`] does, on its own thread, on real time: its sockets and jobs run on
/// threads the test waits on (ADR-0036).
#[cfg(feature = "harness")]
impl Steps for Headless {
    const BUDGET: Budget = Budget::Real(Duration::from_secs(30));

    fn engine(&mut self) -> &mut Engine {
        &mut self.engine
    }

    fn run_step(&mut self) {
        self.engine.cycle(Time::from_nanos(self.clock.nanos()));
        self.engine.bring();
        if self.engine.is_idle() {
            self.pool.park();
        } else {
            self.step();
        }
    }

    fn park_idle(&mut self, remaining: Option<Duration>) {
        // When cycle stages are present, cap each park slice so cycle-driven actors keep ticking promptly.
        const CYCLE_SLICE: Duration = Duration::from_millis(1);

        self.engine.set_wake(running::unpark_current());
        self.engine.bring();
        if !self.engine.is_idle() {
            return;
        }
        let limit = if self.engine.has_stages() {
            Some(remaining.map_or(CYCLE_SLICE, |left| left.min(CYCLE_SLICE)))
        } else {
            remaining
        };
        match limit {
            Some(duration) => thread::park_timeout(duration),
            None => thread::park(),
        }
    }
}

/// How long a step took, in nanoseconds, how long its plan expected its turns to take, and how many workers it was
/// split among: one when it ran whole.
struct Stepped {
    nanos: u64,
    expected_nanos: u64,
    sharing: usize,
}

/// Runs one step of `engine` on `pool`, planned for `workers`, and how long it took, as [`Headless::step`] does: its
/// time read from `clock` and its wall time from `wall_clock`, each once as it begins.
fn step(engine: &mut Engine, pool: &mut Pool, clock: Monotonic, wall_clock: WallClock, workers: Workers) -> Stepped {
    let start = clock.nanos();
    let plan = engine.plan(workers, Time::from_nanos(start), wall_clock.read());
    let (delta, expected_nanos) = (plan.delta(), plan.expected_nanos());
    let split = plan.into_split();
    let planned = clock.nanos();
    let (ran, sharing) = match split {
        Split::Whole(whole) => {
            let left = pool.alone(clock, delta, || engine.run_whole(whole, &clock));
            let ran = clock.nanos();
            engine.apply_whole(left);

            (ran, 1)
        }
        Split::Shares(shares) => {
            let sharing = shares.len();
            let done = pool.lend(&engine.reading(), clock, delta, shares);
            let ran = clock.nanos();
            let folds = engine.gather(done);
            let folded = pool.fold(&engine.folding(), clock, folds);
            engine.settle(folded);

            (ran, sharing)
        }
    };
    let applied = clock.nanos();
    pool.measure_around(planned.saturating_sub(start), applied.saturating_sub(ran));

    Stepped { nanos: applied.saturating_sub(start), expected_nanos, sharing }
}
