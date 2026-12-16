//! The reactor executor: reactor modules compiled once on a blocking compiler into a shareable [`ReactorBundleCode`],
//! and each reaction instantiated directly on actor worker threads in an isolated store owned between reads and queries
//! as a [`SuspendedReaction`] (ADR-0065, §6).

use super::bundle::{REACT_RESUME, REACT_START, REACTOR, Reactors, compile_reactors};
use crate::wasm::{
    Allocation, Boundary, DiskCache, EpochCanceller, Halt, HaltReason, Modules, Unstarted, engine, memory_bound,
    wasm_stack_bound,
};
use aethereal_actor::Cancels;
use aethereal_bloomery_reactor::{
    CompiledReactorBundle, ReactionLimits, ReactorBundleCode, ReactorExecutionStep, ReactorExecutor,
    ReactorFaultReason, ReactorResume, ReactorSettings, ReactorStart, ReactorStep, SuspendedReaction, SuspendedReactor,
};
use aethereal_data::{Digest, Plain, Str, text};
use std::num::NonZeroUsize;
use wasmtime::{Engine, TypedFunc};

/// The instances, memories, and tables the pool holds for each reaction the root keeps in flight: a suspended reaction
/// a child actor lets go is dropped as its turn ends, which may overlap briefly with the next reaction starting.
const SLOTS_PER_REACTION: u32 = 2;

/// The native executor of reactors (ADR-0065): a wasmtime engine of its own that burns fuel and takes each reaction's
/// instance from a pool, and the reactor modules it compiled, kept by their bundle's digest with the manifest each
/// declares. Each compiled bundle is handed out as a shareable [`ReactorBundleCode`] resource so reaction child actors
/// instantiate and step their isolated stores directly on worker threads.
pub struct WasmReactorExecutor {
    engine: Engine,
    /// The reactor modules compiled, by their bundle's digest.
    modules: Modules<Reactors>,
    /// The directory modules are kept compiled in across executors and launches, when its settings name one.
    disk: Option<DiskCache>,
    /// The most bytes any reaction's memory grows to: the pool's bound on a memory, which a reaction's limits are held
    /// within.
    most_memory_bytes: usize,
}

impl WasmReactorExecutor {
    /// An executor sized from `settings`: a pool of instances for `most_concurrent_reactions` reactions in flight, the
    /// most the root runs at once, each memory of at most `reactor_memory_limit_bytes`, and room for
    /// `most_compiled_bundles` modules, each also kept compiled in `cache_dir` when it names one, and loaded from there
    /// before it is compiled. Each memory reserves only what it may grow to, so the pool's reservation is its
    /// slots times `reactor_memory_limit_bytes`.
    ///
    /// # Errors
    ///
    /// [`Unstarted`] when wasmtime cannot make the engine, as when the host refuses the pool its memory.
    pub fn new(settings: &ReactorSettings) -> Result<Self, Unstarted> {
        let most_memory_bytes = memory_bound(settings.reactor_memory_limit_bytes);
        let max_wasm_stack_bytes = wasm_stack_bound(settings.max_wasm_stack_bytes);
        let table_elements = usize::try_from(settings.max_table_elements).unwrap_or(usize::MAX);
        let slots = settings.most_concurrent_reactions.saturating_mul(SLOTS_PER_REACTION);
        let engine =
            engine(REACTOR, most_memory_bytes, max_wasm_stack_bytes, Allocation::Pooled { slots, table_elements })?;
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

impl ReactorExecutor for WasmReactorExecutor {
    fn compile(&self, bundle_digest: Digest, bundle_wasm: &[u8]) -> Result<ReactorBundleCode, Str> {
        let reactors = self.modules.compiled(bundle_digest, bundle_wasm, |wasm| {
            compile_reactors(&self.engine, self.disk.as_ref(), wasm).map(|(reactors, _)| reactors)
        })?;

        Ok(ReactorBundleCode::new(WasmReactorBundle {
            engine: self.engine.clone(),
            reactors,
            most_memory_bytes: self.most_memory_bytes,
        }))
    }
}

/// A compiled reactor bundle paired with its engine and memory bound, ready to instantiate reactions on worker threads.
struct WasmReactorBundle {
    engine: Engine,
    reactors: Reactors,
    most_memory_bytes: usize,
}

impl CompiledReactorBundle for WasmReactorBundle {
    fn start(
        &self,
        request: ReactorStart,
        limits: ReactionLimits,
        cancel: Option<&dyn Cancels>,
    ) -> ReactorExecutionStep {
        if !self.reactors.declares(&request.name) {
            let detail = text!("the bundle declares no reactor {}", request.name);
            return ReactorExecutionStep::Fault { reason: ReactorFaultReason::UnknownReactor, detail };
        }

        // The reaction's fuel is given once, for all its steps.
        let most_memory_bytes = limits.memory_limit_bytes.min(self.most_memory_bytes);
        let made =
            Boundary::new(&self.engine, self.reactors.module(), REACTOR, most_memory_bytes, limits.fuel_per_reaction)
                .and_then(|mut boundary| {
                    let start = boundary.export(REACT_START)?;
                    let resume = boundary.export(REACT_RESUME)?;
                    Ok((start, WasmReaction { engine: self.engine.clone(), boundary, resume }))
                });
        match made {
            Ok((start, reaction)) => reaction.advance(&start, &request, cancel),
            Err(halt) => fault(halt),
        }
    }
}

/// A reaction, suspended between its steps or about to take one: its instance, owned while it waits by its child actor
/// as a [`SuspendedReaction`] holding no thread, and dropped immediately on completion or cancellation.
struct WasmReaction {
    engine: Engine,
    boundary: Boundary,
    resume: TypedFunc<u32, u64>,
}

impl WasmReaction {
    /// Takes the reaction's step through `export` on `input`, wiring `cancel` to Wasmtime's epoch interruption so an
    /// interrupt stops the WebAssembly call early, and answers with what it came to: suspended again when it waits,
    /// and dropped when it ended.
    fn advance<T: Plain>(
        mut self,
        export: &TypedFunc<u32, u64>,
        input: &T,
        cancel: Option<&dyn Cancels>,
    ) -> ReactorExecutionStep {
        if let Some(cancel) = cancel {
            let canceller = EpochCanceller::new(&self.engine);
            let stopping = canceller.clone();
            cancel.on_cancel(Box::new(move || stopping.cancel()));
            if let Err(halt) = self.boundary.arm_cancel(&canceller) {
                return fault(halt);
            }
        }

        let exchanged = self.boundary.exchange::<T, ReactorStep>(export, input);
        self.boundary.ride_epochs();

        match exchanged {
            Ok(step) => ReactorExecutionStep::of_guest(step, || SuspendedReaction::new(self)),
            Err(halt) => fault(halt),
        }
    }
}

impl SuspendedReactor for WasmReaction {
    fn resume(self: Box<Self>, input: &ReactorResume, cancel: Option<&dyn Cancels>) -> ReactorExecutionStep {
        let resume = self.resume.clone();

        self.advance(&resume, input, cancel)
    }
}

/// A reaction's fault, for `halt`.
fn fault(Halt { reason, detail }: Halt) -> ReactorExecutionStep {
    let reason = match reason {
        HaltReason::BundleInvalid => ReactorFaultReason::BundleInvalid,
        HaltReason::OutOfFuel => ReactorFaultReason::OutOfFuel,
        HaltReason::OutOfMemory => ReactorFaultReason::OutOfMemory,
        HaltReason::Trapped => ReactorFaultReason::Trapped,
        HaltReason::Cancelled | HaltReason::Failed => ReactorFaultReason::Failed,
    };

    ReactorExecutionStep::Fault { reason, detail }
}
