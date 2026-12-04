//! The reactor executor: reactor modules compiled once and kept, and each reaction run in an instance of its own,
//! handed to the root to own between its steps as a [`SuspendedReaction`] (ADR-0065, §6).

use super::bundle::{REACT_RESUME, REACT_START, REACTOR, Reactors, compile_reactors};
use crate::wasm::{Allocation, Boundary, Halt, HaltReason, Modules, Unstarted, engine, memory_bound};
use aethereal_data::{Digest, Plain};
use aethereal_reactor::{
    ReactionLimits, ReactorExecutionStep, ReactorExecutor, ReactorFaultReason, ReactorResume, ReactorSettings,
    ReactorStart, ReactorStep, SuspendedReaction, SuspendedReactor,
};
use std::num::NonZeroUsize;
use wasmtime::{Engine, TypedFunc};

/// The instances, memories, and tables the pool holds for each reaction the root keeps in flight: a suspended reaction
/// the root lets go is dropped as its turn ends, or with the answer of a job it no longer waits on, which may come
/// after the root's next reaction starts.
const SLOTS_PER_REACTION: u32 = 2;

/// The native executor of reactors (ADR-0065): a wasmtime engine of its own that burns fuel and takes each reaction's
/// instance from a pool, and the reactor modules it compiled, kept by their bundle's digest with the manifest each
/// declares. A reaction it suspends it hands back as a [`SuspendedReaction`], its store with it, which the root owns:
/// the executor keeps no reaction.
pub struct WasmReactorExecutor {
    engine: Engine,
    /// The reactor modules compiled, by their bundle's digest.
    modules: Modules<Reactors>,
    /// The most bytes any reaction's memory grows to: the pool's bound on a memory, which a reaction's limits are held
    /// within.
    most_memory_bytes: usize,
}

impl WasmReactorExecutor {
    /// An executor sized from `settings`: a pool of instances for `most_concurrent_reactions` reactions in flight, the
    /// most the root runs or holds suspended at once, each memory of at most `reactor_memory_limit_bytes`, and room for
    /// `most_compiled_bundles` modules. Each memory reserves only what it may grow to, so the pool's reservation is its
    /// slots times `reactor_memory_limit_bytes`.
    ///
    /// # Errors
    ///
    /// [`Unstarted`] when wasmtime cannot make the engine, as when the host refuses the pool its memory.
    pub fn new(settings: &ReactorSettings) -> Result<Self, Unstarted> {
        let most_memory_bytes = memory_bound(settings.reactor_memory_limit_bytes);
        let slots = settings.most_concurrent_reactions.saturating_mul(SLOTS_PER_REACTION);
        let engine = engine(REACTOR, most_memory_bytes, Allocation::Pooled { slots })?;
        let most_bundles = usize::try_from(settings.most_compiled_bundles).ok().and_then(NonZeroUsize::new);

        Ok(Self { engine, modules: Modules::new(most_bundles.unwrap_or(NonZeroUsize::MIN)), most_memory_bytes })
    }
}

impl ReactorExecutor for WasmReactorExecutor {
    fn start(
        &self,
        bundle_digest: Digest,
        bundle_wasm: &[u8],
        request: ReactorStart,
        limits: ReactionLimits,
    ) -> ReactorExecutionStep {
        let compiled = self.modules.compiled(bundle_digest, bundle_wasm, |wasm| compile_reactors(&self.engine, wasm));
        let reactors = match compiled {
            Ok(reactors) => reactors,
            Err(detail) => return ReactorExecutionStep::Fault { reason: ReactorFaultReason::BundleInvalid, detail },
        };
        if !reactors.declares(&request.name) {
            let detail = format!("the bundle declares no reactor {}", request.name);
            return ReactorExecutionStep::Fault { reason: ReactorFaultReason::UnknownReactor, detail };
        }

        // The reaction's fuel is given once, for all its steps.
        let most_memory_bytes = limits.memory_limit_bytes.min(self.most_memory_bytes);
        let made = Boundary::new(&self.engine, reactors.module(), REACTOR, most_memory_bytes, limits.fuel_per_reaction)
            .and_then(|mut boundary| {
                let start = boundary.export(REACT_START)?;
                let resume = boundary.export(REACT_RESUME)?;
                Ok((start, WasmReaction { boundary, resume }))
            });
        match made {
            Ok((start, reaction)) => reaction.advance(&start, &request),
            Err(halt) => fault(halt),
        }
    }
}

/// A reaction, suspended between its steps or about to take one: its instance, owned while it waits by the root, as a
/// [`SuspendedReaction`] holding no thread, and dropped with it when the root lets it go.
struct WasmReaction {
    boundary: Boundary,
    resume: TypedFunc<u32, u64>,
}

impl WasmReaction {
    /// Takes the reaction's step through `export` on `input`, and answers with what it came to: suspended again when it
    /// waits, and dropped when it ended.
    fn advance<T: Plain>(mut self, export: &TypedFunc<u32, u64>, input: &T) -> ReactorExecutionStep {
        match self.boundary.exchange::<T, ReactorStep>(export, input) {
            Ok(step) => ReactorExecutionStep::of_guest(step, || SuspendedReaction::new(self)),
            Err(halt) => fault(halt),
        }
    }
}

impl SuspendedReactor for WasmReaction {
    fn resume(self: Box<Self>, input: &ReactorResume) -> ReactorExecutionStep {
        let resume = self.resume.clone();

        self.advance(&resume, input)
    }
}

/// A reaction's fault, for `halt`.
fn fault(Halt { reason, detail }: Halt) -> ReactorExecutionStep {
    let reason = match reason {
        HaltReason::BundleInvalid => ReactorFaultReason::BundleInvalid,
        HaltReason::OutOfFuel => ReactorFaultReason::OutOfFuel,
        HaltReason::OutOfMemory => ReactorFaultReason::OutOfMemory,
        HaltReason::Trapped => ReactorFaultReason::Trapped,
        HaltReason::Failed => ReactorFaultReason::Failed,
    };

    ReactorExecutionStep::Fault { reason, detail }
}
