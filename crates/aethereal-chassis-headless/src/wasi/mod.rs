//! The native host's WASI executor: `wasi_snapshot_preview1` modules compiled once with Wasmtime and run with every
//! call answered in memory by `sabi-wasi`, served to the WASI root's jobs as its [`WasiExecutor`] (ADR-0034,
//! ADR-0071).

mod cache;
mod engine;
mod module;
mod run;

pub use cache::{MOST_CACHED_MODULES, default_wasi_cache_dir};

use crate::wasm::{Modules, Unstarted, memory_bound, wasm_stack_bound, worker_stack};
use crate::{Headless, WorkerStack};
use aethereal_actor::Service;
use aethereal_data::text;
use aethereal_substrate::{Bootstrap, Bootstrapping, Serves, Unbuilt};
use aethereal_wasi::{Wasi, WasiExecutor, WasiFaultReason, WasiOutcome, WasiRun, WasiSettings, begin_wasi};
use cache::DiskCache;
use engine::{WHAT, wasi_engine};
use run::World;
use std::num::NonZeroUsize;
use std::path::PathBuf;
use std::sync::Arc;
use std::thread;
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
/// and the root begun (ADR-0029, ADR-0071). Each run takes a thread
/// of its own, deep enough for the WebAssembly stack the settings allow, so the host's workers and job threads keep
/// their own stacks. The headless host's bootstrap is this, and the desktop's.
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
/// runs each request in a store of its own, on a thread of its own deep enough for its WebAssembly stack.
pub struct WasmWasiExecutor {
    engine: Engine,
    linker: Linker<World>,
    modules: Modules<InstancePre<World>>,
    /// The directory modules are kept compiled in across executors, when it was given one.
    disk: Option<DiskCache>,
    most_memory_bytes: usize,
    /// The stack of the thread each run takes: the job's own when it is deep enough.
    run_stack: WorkerStack,
}

impl WasmWasiExecutor {
    /// An executor sized from `settings`: each memory of at most `memory_limit_bytes`, each run's WebAssembly stack
    /// `max_wasm_stack_bytes` deep, room for `most_compiled_modules` modules, and fuel compiled into each module only
    /// when `most_fuel` is not 0, on an engine of its own (`wasi_engine`).
    ///
    /// # Errors
    ///
    /// [`Unstarted`] when Wasmtime cannot make the engine, or its linker.
    pub fn new(settings: &WasiSettings) -> Result<Self, Unstarted> {
        let most_memory_bytes = memory_bound(settings.memory_limit_bytes);
        let engine =
            wasi_engine(settings.most_fuel > 0, most_memory_bytes, wasm_stack_bound(settings.max_wasm_stack_bytes))?;
        let mut linker = Linker::new(&engine);
        sabi_wasi::link(&mut linker).map_err(|error| Unstarted::new(WHAT, format!("{error:#}")))?;
        let most_modules = usize::try_from(settings.most_compiled_modules).ok().and_then(NonZeroUsize::new);

        Ok(Self {
            engine,
            linker,
            modules: Modules::new(most_modules.unwrap_or(NonZeroUsize::MIN)),
            disk: None,
            most_memory_bytes,
            run_stack: worker_stack(settings.max_wasm_stack_bytes),
        })
    }

    /// An executor as [`new`](Self::new) makes it, which also keeps each module it compiles in `dir`, at most
    /// [`MOST_CACHED_MODULES`] of them, and loads one from there before it compiles it, so another executor, or the
    /// next process, compiles none it already did. Nothing the cache fails to read or write fails a run, and the
    /// directory is made as the first module is written to it.
    ///
    /// # Errors
    ///
    /// [`Unstarted`] when Wasmtime cannot make the engine, or its linker.
    pub fn with_cache_dir(settings: &WasiSettings, dir: PathBuf) -> Result<Self, Unstarted> {
        let executor = Self::new(settings)?;
        let disk = DiskCache::new(&executor.engine, dir);

        Ok(Self { disk: Some(disk), ..executor })
    }

    /// Runs `run` on the linked `module` on this thread.
    fn run_here(&self, module: &InstancePre<World>, run: &WasiRun<'_>) -> WasiOutcome {
        run::run(&self.engine, module, run, self.most_memory_bytes)
    }
}

impl WasiExecutor for WasmWasiExecutor {
    fn run(&self, run: WasiRun<'_>) -> WasiOutcome {
        let compiled = self.modules.compiled(run.module_digest, run.module, |wasm| {
            module::compile(&self.engine, &self.linker, self.disk.as_ref(), wasm)
        });
        let module = match compiled {
            Ok(module) => module,
            Err(detail) => return WasiOutcome::Fault { reason: WasiFaultReason::InvalidModule, detail },
        };
        let WorkerStack::Sized(stack_bytes) = self.run_stack else {
            return self.run_here(&module, &run);
        };

        // A WebAssembly stack deeper than the job thread's own would run into its guard page before Wasmtime traps,
        // so the run takes a thread of its own, sized for it, which the job waits on: a scoped thread, so the run
        // borrows what the job holds.
        thread::scope(|scope| {
            let spawned = thread::Builder::new()
                .name(String::from("aethereal-wasi-run"))
                .stack_size(stack_bytes)
                .spawn_scoped(scope, || self.run_here(&module, &run));
            let ran = match spawned {
                Ok(running) => running.join().map_err(|_| text!("the run panicked")),
                Err(error) => Err(text!("the run's thread did not start: {error}")),
            };

            ran.unwrap_or_else(|detail| WasiOutcome::Fault { reason: WasiFaultReason::ExecutionFailed, detail })
        })
    }
}
