//! The executor: programs' modules compiled once and kept, and each run in a store of its own, handed to the driver to
//! own between its steps (ADR-0064, §6).

use super::bundle::compile;
use super::run::{Entry, WasmRun};
use crate::wasm::{Allocation, Modules, Unstarted, engine, memory_bound};
use aethereal_data::Digest;
use aethereal_program::{DriverSettings, ExecutionLimits, ExecutionStep, Executor, FaultReason, StartRequest};
use std::num::NonZeroUsize;
use wasmtime::{Engine, Module};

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
pub struct WasmExecutor {
    engine: Engine,
    /// The modules compiled, by their bundle's digest.
    modules: Modules<Module>,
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
        let most_memory_bytes = memory_bound(settings.memory_limit_bytes);
        let slots = settings
            .most_concurrent_runs
            .saturating_mul(SLOTS_PER_RUN)
            .saturating_add(settings.most_suspended_runs.saturating_mul(SLOTS_PER_SUSPENDED_RUN));
        let engine = engine("program", most_memory_bytes, Allocation::Pooled { slots })?;
        let most_bundles = usize::try_from(settings.most_compiled_bundles).ok().and_then(NonZeroUsize::new);

        Ok(Self { engine, modules: Modules::new(most_bundles.unwrap_or(NonZeroUsize::MIN)), most_memory_bytes })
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
        let compiled = match (self.modules.kept(&bundle_digest), bundle_wasm) {
            (Some(module), _) => Ok(module),
            (None, Some(wasm)) => self.modules.compiled(bundle_digest, wasm, |wasm| compile(&self.engine, wasm)),
            (None, None) => return ExecutionStep::NeedBundle,
        };
        let module = match compiled {
            Ok(module) => module,
            Err(detail) => return ExecutionStep::Fault { reason: FaultReason::BundleInvalid, detail },
        };
        let run = match WasmRun::new(&self.engine, &module, limits, self.most_memory_bytes) {
            Ok(run) => run,
            Err((reason, detail)) => return ExecutionStep::Fault { reason, detail },
        };

        run.advance(Entry::Start, &request)
    }
}
