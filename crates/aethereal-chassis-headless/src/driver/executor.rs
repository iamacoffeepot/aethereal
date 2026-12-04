//! The executor: programs' modules compiled once and kept, and each run in a store of its own, handed to the driver to
//! own between its steps (ADR-0064, §6).

use super::bundle::compile;
use super::cache::ModuleCache;
use super::run::{Entry, Halt, WasmRun};
use aethereal_data::Digest;
use aethereal_program::{DriverSettings, ExecutionLimits, ExecutionStep, Executor, FaultReason, StartRequest};
use std::error::Error;
use std::fmt;
use std::num::NonZeroUsize;
use std::sync::{PoisonError, RwLock, RwLockReadGuard, RwLockWriteGuard};
use wasmtime::{Config, Engine, InstanceAllocationStrategy, Module, PoolingAllocationConfig};

/// The bytes of a WebAssembly page: what a linear memory grows by.
const PAGE_BYTES: usize = 1 << 16;

/// The most bytes a 32-bit linear memory holds.
const MOST_MEMORY_BYTES: usize = 1 << 32;

/// The instances, memories, and tables the pool holds for each run the driver keeps in flight: a suspended run the
/// driver lets go is dropped as its turn ends, or with the answer of a job it no longer waits on, which may come after
/// the driver's next run starts.
const SLOTS_PER_RUN: u32 = 2;

/// The instances, memories, and tables the pool holds for each run the driver holds suspended on an effect: one, as
/// the driver resumes an answered run ahead of any other, so those suspended and those answered and waiting to resume
/// together stay within `most_suspended_runs`.
const SLOTS_PER_SUSPENDED_RUN: u32 = 1;

/// The native executor (ADR-0064): a wasmtime engine of its own that burns fuel and takes each run's instance from a
/// pool, and the modules it compiled, kept by their bundle's digest. A run it suspends it hands back as a
/// [`SuspendedRun`](aethereal_program::SuspendedRun), its store with it, which the driver owns: the executor keeps no
/// run.
///
/// No lock is held while a module compiles or a run steps: a hit in the cache clones its module and lets the lock go,
/// and a miss compiles outside it and writes the module in after, dropping any module it evicts once the lock is let
/// go.
pub struct WasmExecutor {
    engine: Engine,
    /// The modules compiled. Locked, as the jobs that start runs run on every compute thread at once, apart from any
    /// mail: read by each start, written by a start that compiled.
    modules: RwLock<ModuleCache>,
    /// The most bytes any run's memory grows to: the pool's bound on a memory, which a run's limits are held within.
    most_memory_bytes: usize,
}

impl WasmExecutor {
    /// An executor sized from `settings`: a pool of instances for `most_concurrent_runs` runs in flight and
    /// `most_suspended_runs` held suspended on an effect, each memory of at most `memory_limit_bytes`, and room for
    /// `most_compiled_bundles` modules. Each memory reserves only what it may grow to, so the pool's reservation is
    /// its slots times `memory_limit_bytes`.
    ///
    /// # Errors
    ///
    /// [`Unstarted`] when wasmtime cannot make the engine, as when the host refuses the pool its memory.
    pub fn new(settings: &DriverSettings) -> Result<Self, Unstarted> {
        let most_memory_bytes = usize::try_from(settings.memory_limit_bytes)
            .unwrap_or(usize::MAX)
            .clamp(PAGE_BYTES, MOST_MEMORY_BYTES)
            .next_multiple_of(PAGE_BYTES);
        let slots = settings
            .most_concurrent_runs
            .saturating_mul(SLOTS_PER_RUN)
            .saturating_add(settings.most_suspended_runs.saturating_mul(SLOTS_PER_SUSPENDED_RUN))
            .max(1);
        let mut pool = PoolingAllocationConfig::new();
        pool.total_core_instances(slots)
            .total_memories(slots)
            .total_tables(slots)
            .max_memories_per_module(1)
            .max_tables_per_module(1)
            .max_memory_size(most_memory_bytes);
        let mut config = Config::new();
        // Each memory reserves only what it may grow to, so a pool sized for many runs fits a host that bounds its
        // address space; bounds are checked by the code rather than elided by a 4 GiB reservation.
        // A fault's detail is the trap's message alone: it crosses mail, which a wasm backtrace outgrows.
        config
            .consume_fuel(true)
            .wasm_backtrace_max_frames(None)
            .memory_reservation(u64::try_from(most_memory_bytes).unwrap_or(u64::MAX))
            .allocation_strategy(InstanceAllocationStrategy::Pooling(pool));
        let engine = Engine::new(&config).map_err(|error| Unstarted(format!("{error:#}")))?;
        let most_bundles = usize::try_from(settings.most_compiled_bundles).ok().and_then(NonZeroUsize::new);

        Ok(Self {
            engine,
            modules: RwLock::new(ModuleCache::new(most_bundles.unwrap_or(NonZeroUsize::MIN))),
            most_memory_bytes,
        })
    }

    /// The module of the bundle `digest` names: kept, or compiled from `wasm` and kept; none when it is not kept and
    /// `wasm` is not handed, and refused, saying why, when `wasm` is not a program module.
    fn module(&self, digest: Digest, wasm: Option<&[u8]>) -> Result<Option<Module>, String> {
        let kept = self.modules().get(&digest);
        if let Some(module) = kept {
            return Ok(Some(module));
        }
        let Some(wasm) = wasm else {
            return Ok(None);
        };
        let module = compile(&self.engine, wasm)?;
        // The write lock is let go at the end of the statement that takes it, so a module evicted is dropped outside it.
        let (kept, evicted) = self.modules_mut().insert(digest, module);
        drop(evicted);

        Ok(Some(kept))
    }

    /// The modules, to read, whatever a thread that panicked holding them left: a module kept is whole.
    fn modules(&self) -> RwLockReadGuard<'_, ModuleCache> {
        self.modules.read().unwrap_or_else(PoisonError::into_inner)
    }

    /// The modules, to write.
    fn modules_mut(&self) -> RwLockWriteGuard<'_, ModuleCache> {
        self.modules.write().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Executor for WasmExecutor {
    fn start(
        &self,
        bundle_digest: Digest,
        bundle_wasm: Option<&[u8]>,
        request: StartRequest,
        limits: ExecutionLimits,
    ) -> ExecutionStep {
        let module = match self.module(bundle_digest, bundle_wasm) {
            Ok(Some(module)) => module,
            Ok(None) => return ExecutionStep::NeedBundle,
            Err(detail) => return ExecutionStep::Fault { reason: FaultReason::BundleInvalid, detail },
        };
        let run = match WasmRun::new(&self.engine, &module, limits, self.most_memory_bytes) {
            Ok(run) => run,
            Err(Halt { reason, detail }) => return ExecutionStep::Fault { reason, detail },
        };

        run.advance(Entry::Start, &request)
    }
}

/// Why an executor was not made: wasmtime's own words.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unstarted(String);

impl fmt::Display for Unstarted {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "the program executor did not start: {}", self.0)
    }
}

impl Error for Unstarted {}
