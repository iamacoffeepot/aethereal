//! The executor: programs' modules compiled once and kept, and each run in a store of its own, parked between its steps
//! under its token (ADR-0064, §6).

use super::bundle::compile;
use super::cache::ModuleCache;
use super::run::{Entry, Halt, SuspendedRun};
use aethereal_data::{Digest, Plain};
use aethereal_program::{
    DriverSettings, ExecutionLimits, ExecutionStep, Executor, FaultReason, ResumeInput, RunToken, StartRequest, Step,
};
use std::collections::HashMap;
use std::error::Error;
use std::fmt;
use std::num::NonZeroUsize;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError, RwLock, RwLockReadGuard, RwLockWriteGuard};
use wasmtime::{Config, Engine, InstanceAllocationStrategy, Module, PoolingAllocationConfig};

/// The bytes of a WebAssembly page: what a linear memory grows by.
const PAGE_BYTES: usize = 1 << 16;

/// The most bytes a 32-bit linear memory holds.
const MOST_MEMORY_BYTES: usize = 1 << 32;

/// The instances, memories, and tables the pool holds for each run the driver keeps in flight: a run the driver let go
/// is dropped by a job of its own, which may not have run before the driver's next run starts.
const SLOTS_PER_RUN: u32 = 2;

/// The native executor (ADR-0064): a wasmtime engine of its own that burns fuel and takes each run's instance from a
/// pool, the modules it compiled kept by their bundle's digest, and the runs suspended between their steps kept by
/// their token.
///
/// No lock is held while a module compiles or a run steps: a hit in the cache clones its module and lets the lock go, a
/// miss compiles outside it and writes the module in after, and a resumed run is taken out of the suspended runs, run,
/// and put back only when it waits again.
pub struct WasmExecutor {
    engine: Engine,
    /// The modules compiled. Locked, as the jobs that start runs run on every compute thread at once, apart from any
    /// mail: read by each start, written by a start that compiled.
    modules: RwLock<ModuleCache>,
    /// The runs suspended, by token. Locked for the same reason, by the jobs that start, resume, and drop runs.
    runs: Mutex<HashMap<RunToken, SuspendedRun>>,
    /// The token of the next run. An atomic, as runs start on every compute thread at once.
    next: AtomicU64,
    /// The most bytes any run's memory grows to: the pool's bound on a memory, which a run's limits are held within.
    most_memory_bytes: usize,
}

impl WasmExecutor {
    /// An executor sized from `settings`: a pool of instances for `most_concurrent_runs` runs, each memory of at most
    /// `memory_limit_bytes`, and room for `most_compiled_bundles` modules.
    ///
    /// # Errors
    ///
    /// [`Unstarted`] when wasmtime cannot make the engine, as when the host refuses the pool its memory.
    pub fn new(settings: &DriverSettings) -> Result<Self, Unstarted> {
        let most_memory_bytes = usize::try_from(settings.memory_limit_bytes)
            .unwrap_or(usize::MAX)
            .clamp(PAGE_BYTES, MOST_MEMORY_BYTES)
            .next_multiple_of(PAGE_BYTES);
        let slots = settings.most_concurrent_runs.saturating_mul(SLOTS_PER_RUN).max(1);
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
            runs: Mutex::new(HashMap::new()),
            next: AtomicU64::new(0),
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

        Ok(Some(self.modules_mut().insert(digest, module)))
    }

    /// Takes `run`'s step through `entry` on `input`, and answers with what it came to: the run kept as `token` when it
    /// waits, and dropped, outside every lock, when it ended.
    fn step<T: Plain>(&self, token: RunToken, mut run: SuspendedRun, entry: Entry, input: &T) -> ExecutionStep {
        match run.step(entry, input) {
            Ok(Step::Read(targets)) => {
                self.runs().insert(token, run);
                ExecutionStep::NeedRead { run: token, targets }
            }
            Ok(Step::Effect(call)) => {
                self.runs().insert(token, run);
                ExecutionStep::NeedEffect { run: token, call }
            }
            Ok(Step::Done { result, batch }) => ExecutionStep::Done { result, batch },
            Ok(Step::Fault(detail)) => ExecutionStep::Fault { reason: FaultReason::Failed, detail },
            Err(Halt { reason, detail }) => ExecutionStep::Fault { reason, detail },
        }
    }

    /// The modules, to read, whatever a thread that panicked holding them left: a module kept is whole.
    fn modules(&self) -> RwLockReadGuard<'_, ModuleCache> {
        self.modules.read().unwrap_or_else(PoisonError::into_inner)
    }

    /// The modules, to write.
    fn modules_mut(&self) -> RwLockWriteGuard<'_, ModuleCache> {
        self.modules.write().unwrap_or_else(PoisonError::into_inner)
    }

    /// The runs suspended, whatever a thread that panicked holding them left: a run kept is whole.
    fn runs(&self) -> MutexGuard<'_, HashMap<RunToken, SuspendedRun>> {
        self.runs.lock().unwrap_or_else(PoisonError::into_inner)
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
        let run = match SuspendedRun::new(&self.engine, &module, limits, self.most_memory_bytes) {
            Ok(run) => run,
            Err(Halt { reason, detail }) => return ExecutionStep::Fault { reason, detail },
        };
        let token = RunToken::new(self.next.fetch_add(1, Ordering::Relaxed));

        self.step(token, run, Entry::Start, &request)
    }

    fn resume(&self, run: RunToken, input: ResumeInput) -> ExecutionStep {
        let suspended = self.runs().remove(&run);
        let Some(suspended) = suspended else {
            return ExecutionStep::Fault {
                reason: FaultReason::Failed,
                detail: format!("the executor holds no run {}", run.value()),
            };
        };

        self.step(run, suspended, Entry::Resume, &input)
    }

    fn drop_run(&self, run: RunToken) {
        let suspended = self.runs().remove(&run);
        drop(suspended);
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
