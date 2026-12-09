//! The native host's WASI executor: `wasi_snapshot_preview1` modules compiled once with Wasmtime and run with every
//! call answered in memory by `sabi-wasi`, served to the WASI root's jobs as its [`WasiExecutor`] (ADR-0034,
//! ADR-0071).

mod cache;
mod engine;
mod module;
mod run;

pub use cache::{MOST_CACHED_MODULES, default_wasi_cache_dir};

use crate::Headless;
use crate::blocking::{BlockingPool, Deliver, Lost, Oneshot};
use crate::jobs::MIN_JOB_STACK_BYTES;
use crate::wasm::{Modules, Unstarted, memory_bound, wasm_stack_bound, worker_stack};
use aethereal_actor::Service;
use aethereal_data::text;
use aethereal_substrate::{Bootstrap, Bootstrapping, Serves, Unbuilt};
use aethereal_wasi::{
    Wasi, WasiExecutor, WasiFaultReason, WasiOutcome, WasiRun, WasiRunning, WasiSettings, begin_wasi,
};
use cache::DiskCache;
use engine::{WHAT, wasi_engine};
use run::World;
use std::num::NonZeroUsize;
use std::panic::{self, AssertUnwindSafe};
use std::path::PathBuf;
use std::sync::Arc;
use wasmtime::{Engine, InstancePre, Linker};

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
    let executor = if settings.cache_dir.is_empty() {
        WasmWasiExecutor::new(settings)
    } else {
        WasmWasiExecutor::with_cache_dir(settings, PathBuf::from(&settings.cache_dir))
    };
    let executor = executor.map_err(|unstarted| Unbuilt::Unopened(Box::new(unstarted)))?;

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
pub struct WasmWasiExecutor {
    /// The threads each run is compiled and run on. Dropping the executor joins them once each has finished its run.
    runs: BlockingPool<(WasiRun, Deliver<WasiOutcome>)>,
}

/// What every thread of an executor compiles and runs with: one engine, its linker, and the modules it compiled, shared
/// by the threads that run at once.
struct Shared {
    engine: Engine,
    linker: Linker<World>,
    modules: Modules<InstancePre<World>>,
    /// The directory modules are kept compiled in across executors, when it was given one: fixed as the executor is
    /// made.
    disk: Option<DiskCache>,
    most_memory_bytes: usize,
}

impl Shared {
    /// Runs `run` to its end on this thread: its module compiled, or loaded, first when it is not yet.
    fn run(&self, run: &WasiRun) -> WasiOutcome {
        let compiled = self.modules.compiled(run.module_digest, &run.module, |wasm| {
            module::compile(&self.engine, &self.linker, self.disk.as_ref(), wasm)
        });

        match compiled {
            Ok(module) => run::run(&self.engine, &module, run, self.most_memory_bytes),
            Err(detail) => WasiOutcome::Fault { reason: WasiFaultReason::InvalidModule, detail },
        }
    }
}

impl WasmWasiExecutor {
    /// An executor sized from `settings`: each memory of at most `memory_limit_bytes`, each run's WebAssembly stack
    /// `max_wasm_stack_bytes` deep, room for `most_compiled_modules` modules, `most_concurrent_runs` threads to run
    /// them on, and fuel compiled into each module only when `most_fuel` is not 0, on an engine of its own
    /// (`wasi_engine`), whose pool holds twice `most_concurrent_runs` instances on a 64-bit host.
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
    /// directory is made as the first module is written to it.
    ///
    /// # Errors
    ///
    /// [`Unstarted`] when Wasmtime cannot make the engine, or its linker.
    ///
    /// # Panics
    ///
    /// Panics when the host cannot make a thread.
    pub fn with_cache_dir(settings: &WasiSettings, dir: PathBuf) -> Result<Self, Unstarted> {
        Self::made(settings, Some(dir))
    }

    /// An executor sized from `settings`, keeping what it compiles in `dir` when given one.
    fn made(settings: &WasiSettings, dir: Option<PathBuf>) -> Result<Self, Unstarted> {
        let most_memory_bytes = memory_bound(settings.memory_limit_bytes);
        // A pooled slot for each run in flight, and one more for each, for the instances a run's own calls make.
        let slots = settings.most_concurrent_runs.saturating_mul(2).max(2);
        let max_wasm_stack_bytes = wasm_stack_bound(settings.max_wasm_stack_bytes);
        let engine = wasi_engine(settings.most_fuel > 0, most_memory_bytes, max_wasm_stack_bytes, slots)?;
        let mut linker = Linker::new(&engine);
        sabi_wasi::link(&mut linker).map_err(|error| Unstarted::new(WHAT, format!("{error:#}")))?;
        let most_modules = usize::try_from(settings.most_compiled_modules).ok().and_then(NonZeroUsize::new);
        let disk = dir.map(|dir| DiskCache::new(&engine, dir));
        let shared = Arc::new(Shared {
            engine,
            linker,
            modules: Modules::new(most_modules.unwrap_or(NonZeroUsize::MIN)),
            disk,
            most_memory_bytes,
        });
        let threads = usize::try_from(settings.most_concurrent_runs).ok().and_then(NonZeroUsize::new);
        // Deep enough for the WebAssembly stack the settings allow, as a shallower thread would run into its guard page
        // before Wasmtime traps, and for Cranelift compiling a large module, as a job's compute thread is.
        let stack_bytes = worker_stack(settings.max_wasm_stack_bytes).min_bytes().max(MIN_JOB_STACK_BYTES);
        let runs = BlockingPool::with_stack(
            "aethereal-wasi-run",
            threads.unwrap_or(NonZeroUsize::MIN),
            stack_bytes,
            move |(run, done): (WasiRun, Deliver<WasiOutcome>)| {
                // A run that panics answers its job as failed, and leaves its thread to take the next.
                let ran = panic::catch_unwind(AssertUnwindSafe(|| shared.run(&run)));
                let outcome = ran.unwrap_or_else(|_| WasiOutcome::Fault {
                    reason: WasiFaultReason::ExecutionFailed,
                    detail: text!("the run panicked"),
                });
                done.deliver(outcome);
            },
        );

        Ok(Self { runs })
    }
}

impl WasiExecutor for WasmWasiExecutor {
    fn run(&self, run: WasiRun) -> WasiRunning<'_> {
        let (done, asked) = Oneshot::pair();
        self.runs.submit((run, done));

        Box::pin(async move {
            asked.await.unwrap_or_else(|Lost| WasiOutcome::Fault {
                reason: WasiFaultReason::ExecutionFailed,
                detail: text!("the run's thread stopped before it ended"),
            })
        })
    }
}
