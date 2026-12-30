//! The native executor: compiles program bundles once with Wasmtime (sharing compiled modules via singleflight cache)
//! and hands out [`ProgramBundleCode`] handles that each [`ProgramRun`](aethereal_bloomery_program::ProgramRun) actor instantiates
//! directly on its own worker thread from Wasmtime's pooling allocator (ADR-0064).

use super::bundle::compile;
use super::run::{Entry, WasmRun};
use aethereal_actor::Cancels;
use aethereal_bloomery_program::{
    CompiledProgramBundle, DriverSettings, ExecutionLimits, ExecutionStep, Executor, ProgramBundleCode, StartRequest,
};
use aethereal_chassis_headless::wasm::{
    Allocation, DiskCache, Modules, Unstarted, engine, memory_bound, wasm_stack_bound,
};
use aethereal_data::{Digest, Str};
use std::num::NonZeroUsize;
use wasmtime::{Engine, Module};

const SLOTS_PER_RUN: u32 = 2;
const SLOTS_PER_SUSPENDED_RUN: u32 = 1;

/// One compiled Wasmtime program bundle, safe to share across actor worker threads.
struct WasmBundle {
    engine: Engine,
    module: Module,
    most_memory_bytes: usize,
}

impl CompiledProgramBundle for WasmBundle {
    fn start(&self, request: StartRequest, limits: ExecutionLimits, cancel: &dyn Cancels) -> ExecutionStep {
        let run = match WasmRun::new(&self.engine, &self.module, limits, self.most_memory_bytes) {
            Ok(run) => run,
            Err((reason, detail)) => return ExecutionStep::Fault { reason, detail },
        };

        run.advance(Entry::Start, &request, cancel)
    }
}

/// The native executor (ADR-0064): compiles and caches Wasmtime modules once, and sizes the pooling allocator for
/// concurrent and suspended [`ProgramRun`](aethereal_bloomery_program::ProgramRun) actors.
pub struct WasmExecutor {
    engine: Engine,
    modules: Modules<Module>,
    /// The directory modules are kept compiled in across executors and launches, when its settings name one.
    disk: Option<DiskCache>,
    most_memory_bytes: usize,
}

impl WasmExecutor {
    /// An executor sized from `settings`: a pool of instances for `most_concurrent_runs` and `most_suspended_runs`,
    /// each memory of at most `memory_limit_bytes`, and room for `most_compiled_bundles` modules, each also kept
    /// compiled in `cache_dir` when it names one, and loaded from there before it is compiled.
    ///
    /// # Errors
    ///
    /// [`Unstarted`] when Wasmtime cannot make the engine.
    pub fn new(settings: &DriverSettings) -> Result<Self, Unstarted> {
        let most_memory_bytes = memory_bound(settings.memory_limit_bytes);
        let max_wasm_stack_bytes = wasm_stack_bound(settings.max_wasm_stack_bytes);
        let table_elements = usize::try_from(settings.max_table_elements).unwrap_or(usize::MAX);
        let slots = settings
            .most_concurrent_runs
            .saturating_mul(SLOTS_PER_RUN)
            .saturating_add(settings.most_suspended_runs.saturating_mul(SLOTS_PER_SUSPENDED_RUN));
        let engine =
            engine("program", most_memory_bytes, max_wasm_stack_bytes, Allocation::Pooled { slots, table_elements })?;
        let most_bundles = usize::try_from(settings.most_compiled_bundles).ok().and_then(NonZeroUsize::new);

        Ok(Self {
            engine,
            modules: Modules::new(most_bundles.unwrap_or(NonZeroUsize::MIN)),
            disk: DiskCache::named(&settings.cache_dir),
            most_memory_bytes,
        })
    }

    /// The engine it compiles with, and the directory it keeps what it compiles in, when it was given one: what a test
    /// compiles beside it with, to read where a module came from.
    #[cfg(test)]
    pub(crate) fn compiler(&self) -> (&Engine, Option<&DiskCache>) {
        (&self.engine, self.disk.as_ref())
    }
}

impl Executor for WasmExecutor {
    fn compile(&self, bundle_digest: Digest, bundle_wasm: &[u8]) -> Result<ProgramBundleCode, Str> {
        let module = self.modules.compiled(bundle_digest, bundle_wasm, |wasm| {
            compile(&self.engine, self.disk.as_ref(), wasm).map(|(module, _)| module)
        })?;

        Ok(ProgramBundleCode::new(WasmBundle {
            engine: self.engine.clone(),
            module,
            most_memory_bytes: self.most_memory_bytes,
        }))
    }
}
