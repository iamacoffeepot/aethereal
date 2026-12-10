//! The native host's WASI executor: `wasi_snapshot_preview1` modules compiled once with Wasmtime and run with every
//! call answered in memory by `sabi-wasi`, served to the WASI root's jobs as its [`WasiExecutor`] (ADR-0034,
//! ADR-0071).

mod macro_host;
mod module;
mod run;

pub use crate::wasm::{MOST_CACHED_MODULES, default_wasm_cache_dir as default_wasi_cache_dir};

use crate::Headless;
use crate::blocking::{BlockingPool, Deliver, Lost, Oneshot};
use crate::jobs::MIN_JOB_STACK_BYTES;
use crate::wasm::{
    DiskCache, EpochCanceller, Epochs, Modules, Unstarted, memory_bound, throughput_engine, wasm_stack_bound,
    worker_stack,
};
use aethereal_actor::Service;
use aethereal_data::text;
use aethereal_substrate::{Bootstrap, Bootstrapping, Serves, Unbuilt};
use aethereal_wasi::{
    Wasi, WasiExecutor, WasiFaultReason, WasiOutcome, WasiRun, WasiRunning, WasiSettings, begin_wasi,
};
use run::World;
use std::num::NonZeroUsize;
use std::panic::{self, AssertUnwindSafe};
use std::path::PathBuf;
use std::sync::Arc;
use wasmtime::{Engine, InstancePre, Linker, Module};

/// What the WASI executor is called, in what its host says of it.
const WHAT: &str = "wasi";

/// The fewest proc-macro programs an executor keeps compiled: room for every proc-macro of a large build's crate graph,
/// whatever room the settings give the runs' own modules.
const MOST_CACHED_MACRO_MODULES: NonZeroUsize = NonZeroUsize::new(MOST_CACHED_MODULES).unwrap();

/// The WASI root on the headless host, as [`bootstrap_wasi`] stands it up on every native host (ADR-0071).
impl Bootstrap<Headless> for Wasi {
    const SECTION: &'static str = "wasi";
    type Settings = WasiSettings;
    type Needs = ();
    type Provides = ();

    async fn bootstrap(
        settings: WasiSettings,
        (): (),
        cx: &mut Bootstrapping<'_, Headless, Self>,
    ) -> Result<(), Unbuilt> {
        bootstrap_wasi(&settings, cx)
    }
}

/// The WASI root's bootstrap on a native host, whichever it is: its runs executed by a [`WasmWasiExecutor`] made from
/// its settings, keeping what it compiles in their `cache_dir` when they name one, served to the host for its runners,
/// and the root begun (ADR-0029, ADR-0071). Each run is compiled and run on one of the executor's own threads, deep
/// enough for the WebAssembly stack the settings allow, so the host's workers and job threads keep their own stacks.
/// The headless host's bootstrap is this, and the desktop's.
///
/// # Errors
///
/// [`Unbuilt::Failed`] when its settings do not fit, [`Unbuilt::Unopened`] when its executor's engine did not start,
/// and [`Unbuilt::Refused`] when the root was refused as it began.
pub fn bootstrap_wasi<H>(settings: &WasiSettings, cx: &mut Bootstrapping<'_, H, Wasi>) -> Result<(), Unbuilt>
where
    H: Serves<Service<dyn WasiExecutor>>,
{
    let executor = WasmWasiExecutor::made(settings, DiskCache::named(&settings.cache_dir))
        .map_err(|unstarted| Unbuilt::Unopened(Box::new(unstarted)))?;

    begin_wasi(settings, Arc::new(executor), cx)
}

/// The native WASI executor (ADR-0071): compiles each module once with Wasmtime, keeping it linked to preview 1 by its
/// digest, and, when made [`with_cache_dir`](Self::with_cache_dir), kept compiled on disk for the next executor, and
/// runs each request in a store of its own.
///
/// Every module is compiled, loaded, and run on a pool of threads of the executor's own, `aethereal-wasi-run-{n}`, one
/// for each run the settings let be in flight at once, each deep enough for the WebAssembly stack they allow and for
/// Cranelift: the job that asked only awaits the run, so no thread the host computes or waits on is held while it runs,
/// and no thread is made for a run.
///
/// A run whose job lets its future go before it ends, as a stopped job's is, is cancelled: its engine's epoch moves,
/// and the run unwinds at its next loop head or call, handing its thread and its pooled slot to the next; a run not
/// yet begun is never begun. Nothing ticks the epoch otherwise, so a run that is not cancelled is never woken.
pub struct WasmWasiExecutor {
    /// The threads each run is compiled and run on. Dropping the executor joins them once each has finished its run.
    runs: BlockingPool<Running>,
    /// The engine every run's store is made on, whose epoch a cancel moves.
    engine: Engine,
}

/// A run handed to a thread of the executor: what to run, what cancels it, and where its outcome goes.
type Running = (WasiRun, EpochCanceller, Deliver<WasiOutcome>);

/// What every thread of an executor compiles and runs with: the runs' engine, its linker, the modules it compiled, and
/// the proc-macro programs its runs' macro hosts compiled on an engine of their own, shared by the threads that run at
/// once.
struct Shared {
    /// The engine every run's module is compiled with and its store made on: it checks its epoch, so a run can be
    /// cancelled.
    engine: Engine,
    /// The engine every proc-macro program is compiled with and run on, configured as `engine` is but for its epoch,
    /// which it does not check: Sabi's macro host makes each program's store itself and arms no epoch deadline on it,
    /// so on an engine that checks its epoch every program would trap at its first check.
    macro_engine: Engine,
    linker: Linker<World>,
    modules: Modules<InstancePre<World>>,
    /// The proc-macro programs runs' macro hosts compiled, by the digest of their framed bytes: kept apart from
    /// `modules`, so a build's many proc-macros never evict the passes that run them.
    macro_modules: Modules<Module>,
    /// The directory modules are kept compiled in across executors and launches, when it was given one: fixed as the
    /// executor is made, and shared with the host's other executors, each module under its own engine's key.
    disk: Option<DiskCache>,
    most_memory_bytes: usize,
    /// How deep each thread a run or a proc-macro program runs on is.
    stack_bytes: usize,
}

impl Shared {
    /// Runs `run` to its end on this thread, or until `canceller` cancels it: its module compiled, or loaded, first
    /// when it is not yet.
    fn run(self: &Arc<Self>, run: &WasiRun, canceller: &EpochCanceller) -> WasiOutcome {
        let compiled = self.modules.compiled(run.module_digest, &run.module, |wasm| {
            module::compile(&self.engine, &self.linker, self.disk.as_ref(), wasm)
        });

        match compiled {
            Ok(module) => run::run(self, &module, run, canceller),
            Err(detail) => WasiOutcome::Fault { reason: WasiFaultReason::InvalidModule, detail },
        }
    }

    /// The engine every run of the executor runs on.
    const fn engine(&self) -> &Engine {
        &self.engine
    }

    /// The engine every proc-macro program of the executor's runs runs on.
    const fn macro_engine(&self) -> &Engine {
        &self.macro_engine
    }

    /// The most memory a run whose bounds allow `limit_bytes` grows to: at most the executor's bound, whatever its
    /// bounds allow, as the engine reserves none larger.
    fn memory_limit_bytes(&self, limit_bytes: u64) -> usize {
        usize::try_from(limit_bytes).unwrap_or(usize::MAX).min(self.most_memory_bytes)
    }
}

impl WasmWasiExecutor {
    /// An executor sized from `settings`: each memory of at most `memory_limit_bytes`, each run's WebAssembly stack
    /// `max_wasm_stack_bytes` deep, room for `most_compiled_modules` modules, `most_concurrent_runs` threads to run
    /// them on, and fuel compiled into each module only when `most_fuel` is not 0, on a throughput engine of its own
    /// whose pool holds `most_concurrent_runs` instances on a 64-bit host, and as many again on the sibling engine its
    /// runs' proc-macro programs run on.
    ///
    /// # Errors
    ///
    /// [`Unstarted`] when Wasmtime cannot make the engine, or its linker.
    ///
    /// # Panics
    ///
    /// Panics when the host cannot make a thread.
    pub fn new(settings: &WasiSettings) -> Result<Self, Unstarted> {
        Self::made(settings, None)
    }

    /// An executor as [`new`](Self::new) makes it, which also keeps each module it compiles in `dir`, at most
    /// [`MOST_CACHED_MODULES`] of them, and loads one from there before it compiles it, so another executor, or the
    /// next process, compiles none it already did. Nothing the cache fails to read or write fails a run, and the
    /// directory is made as the first module is written to it. The directory may be the one the host's other
    /// executors keep theirs in: each module is kept under its own engine's key.
    ///
    /// # Errors
    ///
    /// [`Unstarted`] when Wasmtime cannot make the engine, or its linker.
    ///
    /// # Panics
    ///
    /// Panics when the host cannot make a thread.
    pub fn with_cache_dir(settings: &WasiSettings, dir: PathBuf) -> Result<Self, Unstarted> {
        Self::made(settings, Some(DiskCache::new(dir)))
    }

    /// An executor sized from `settings`, keeping what it compiles in `disk` when given one.
    fn made(settings: &WasiSettings, disk: Option<DiskCache>) -> Result<Self, Unstarted> {
        let most_memory_bytes = memory_bound(settings.memory_limit_bytes);
        // A pooled slot for each run in flight on the runs' engine, and one more for each on the macro engine, for the
        // proc-macro program a run's own calls run.
        let slots = settings.most_concurrent_runs.max(1);
        let max_wasm_stack_bytes = wasm_stack_bound(settings.max_wasm_stack_bytes);
        let metered = settings.most_fuel > 0;
        let throughput =
            |epochs| throughput_engine(WHAT, epochs, metered, most_memory_bytes, max_wasm_stack_bytes, slots);
        let engine = throughput(Epochs::Interrupt)?;
        let macro_engine = throughput(Epochs::Unchecked)?;
        let mut linker = Linker::new(&engine);
        sabi_wasi::link(&mut linker).map_err(|error| Unstarted::new(WHAT, format!("{error:#}")))?;
        let most_modules = usize::try_from(settings.most_compiled_modules).ok().and_then(NonZeroUsize::new);
        let most_modules = most_modules.unwrap_or(NonZeroUsize::MIN);
        // Deep enough for the WebAssembly stack the settings allow, as a shallower thread would run into its guard page
        // before Wasmtime traps, and for Cranelift compiling a large module, as a job's compute thread is.
        let stack_bytes = worker_stack(settings.max_wasm_stack_bytes).min_bytes().max(MIN_JOB_STACK_BYTES);
        let shared = Arc::new(Shared {
            engine: engine.clone(),
            macro_engine,
            linker,
            modules: Modules::new(most_modules),
            macro_modules: Modules::new(most_modules.max(MOST_CACHED_MACRO_MODULES)),
            disk,
            most_memory_bytes,
            stack_bytes,
        });
        let threads = usize::try_from(settings.most_concurrent_runs).ok().and_then(NonZeroUsize::new);
        let runs = BlockingPool::with_stack(
            "aethereal-wasi-run",
            threads.unwrap_or(NonZeroUsize::MIN),
            stack_bytes,
            move |(run, canceller, done): Running| {
                // A run cancelled while it waited for a thread is never begun: its job no longer awaits it.
                if canceller.is_cancelled() {
                    return done.deliver(run::cancelled());
                }

                // A run that panics answers its job as failed, and leaves its thread to take the next.
                let ran = panic::catch_unwind(AssertUnwindSafe(|| shared.run(&run, &canceller)));
                let outcome = ran.unwrap_or_else(|_| WasiOutcome::Fault {
                    reason: WasiFaultReason::ExecutionFailed,
                    detail: text!("the run panicked"),
                });
                done.deliver(outcome);
            },
        );

        Ok(Self { runs, engine })
    }
}

impl WasiExecutor for WasmWasiExecutor {
    /// Hands `run` to a thread of the executor, and answers its outcome once it ends. Dropping the future before then
    /// cancels the run.
    fn run(&self, run: WasiRun) -> WasiRunning<'_> {
        let (done, asked) = Oneshot::pair();
        let canceller = EpochCanceller::new(&self.engine);
        let awaiting = CancelOnDrop::armed(canceller.clone());
        self.runs.submit((run, canceller, done));

        Box::pin(async move {
            let outcome = asked.await.unwrap_or_else(|Lost| WasiOutcome::Fault {
                reason: WasiFaultReason::ExecutionFailed,
                detail: text!("the run's thread stopped before it ended"),
            });
            awaiting.disarm();
            outcome
        })
    }
}

/// What a run's future holds while it awaits the run: dropped armed, as the future is when its job lets it go before
/// the run ends, it cancels the run; disarmed once the run's outcome is in, it moves no epoch.
struct CancelOnDrop {
    canceller: EpochCanceller,
    guarding: Guarding,
}

/// Whether a [`CancelOnDrop`] cancels its run as it drops.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Guarding {
    /// The run's outcome is not in: dropping cancels the run.
    Armed,
    /// The run's outcome is in: dropping does nothing.
    Disarmed,
}

impl CancelOnDrop {
    /// A guard that cancels `canceller`'s run as it drops, unless disarmed first.
    const fn armed(canceller: EpochCanceller) -> Self {
        Self { canceller, guarding: Guarding::Armed }
    }

    /// Lets the guard go without cancelling its run, whose outcome is in.
    fn disarm(mut self) {
        self.guarding = Guarding::Disarmed;
    }
}

impl Drop for CancelOnDrop {
    fn drop(&mut self) {
        if self.guarding == Guarding::Armed {
            self.canceller.cancel();
        }
    }
}
