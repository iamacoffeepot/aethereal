//! One run of a program: its own store, its instance of the module, and the boundary its steps cross, its inputs
//! written into the module's inbox and its steps read back from where the module answers they lie (ADR-0064, §5).

use super::bundle::{RESUME, START, WHAT};
use crate::wasm::{Boundary, EpochCanceller, Halt, HaltReason};
use aethereal_actor::Cancels;
use aethereal_bloomery_program::{
    ExecutionLimits, ExecutionStep, FaultReason, ResumeInput, Step, Suspended, SuspendedRun,
};
use aethereal_data::{Plain, Str};
use wasmtime::{Engine, Module, TypedFunc};

/// Which export a step calls.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Entry {
    /// `aethereal_start`, with a `StartRequest`.
    Start,
    /// `aethereal_resume`, with a `ResumeInput`.
    Resume,
}

/// A run, suspended between its steps or about to take one: its instance, owned while it waits by its
/// [`ProgramRun`](aethereal_bloomery_program::ProgramRun) blocking actor as a [`SuspendedRun`] holding no thread, and
/// dropped with it when the run ends.
pub struct WasmRun {
    engine: Engine,
    boundary: Boundary,
    start: TypedFunc<u32, u64>,
    resume: TypedFunc<u32, u64>,
}

impl WasmRun {
    /// A run of `module`, compiled by `engine`, in a store of its own within `limits`, its memory at most
    /// `most_memory_bytes` whatever `limits` allows, as the pool holds none larger.
    pub fn new(
        engine: &Engine,
        module: &Module,
        limits: ExecutionLimits,
        most_memory_bytes: usize,
    ) -> Result<Self, (FaultReason, Str)> {
        let most_memory_bytes = limits.memory_limit_bytes.min(most_memory_bytes);
        let made =
            Boundary::new(engine, module, WHAT, most_memory_bytes, limits.fuel_per_run).and_then(|mut boundary| {
                let start = boundary.export(START)?;
                let resume = boundary.export(RESUME)?;
                Ok(Self { engine: engine.clone(), boundary, start, resume })
            });

        made.map_err(fault)
    }

    /// Takes the run's step through `entry` on `input`, wiring `cancel` to Wasmtime's epoch interruption so an
    /// interrupt stops the WebAssembly call early, and answers with what it came to: suspended again when it waits,
    /// and dropped when it ended.
    pub fn advance<T: Plain>(mut self, entry: Entry, input: &T, cancel: Option<&dyn Cancels>) -> ExecutionStep {
        if let Some(cancel) = cancel {
            let canceller = EpochCanceller::new(&self.engine);
            let stopping = canceller.clone();
            cancel.on_cancel(Box::new(move || stopping.cancel()));
            if let Err(halt) = self.boundary.arm_cancel(&canceller) {
                let (reason, detail) = fault(halt);
                return ExecutionStep::Fault { reason, detail };
            }
        }

        let export = match entry {
            Entry::Start => &self.start,
            Entry::Resume => &self.resume,
        };
        let exchanged = self.boundary.exchange::<T, Step>(export, input);
        self.boundary.ride_epochs();

        match exchanged {
            Ok(Step::Read(targets)) => ExecutionStep::NeedRead { run: SuspendedRun::new(self), targets },
            Ok(Step::Effect(call)) => ExecutionStep::NeedEffect { run: SuspendedRun::new(self), call },
            Ok(Step::Done { result, batch }) => ExecutionStep::Done { result, batch },
            // The program's own failure, as its `FaultError` says it.
            Ok(Step::Fault(detail)) => ExecutionStep::Fault { reason: FaultReason::Failed, detail },
            Err(halt) => {
                let (reason, detail) = fault(halt);
                ExecutionStep::Fault { reason, detail }
            }
        }
    }
}

impl Suspended for WasmRun {
    fn resume(self: Box<Self>, input: ResumeInput, cancel: Option<&dyn Cancels>) -> ExecutionStep {
        self.advance(Entry::Resume, &input, cancel)
    }
}

/// A run's fault, for `halt`.
fn fault(Halt { reason, detail }: Halt) -> (FaultReason, Str) {
    let reason = match reason {
        HaltReason::BundleInvalid => FaultReason::BundleInvalid,
        HaltReason::OutOfFuel => FaultReason::OutOfFuel,
        HaltReason::OutOfMemory => FaultReason::OutOfMemory,
        HaltReason::Trapped => FaultReason::Trapped,
        HaltReason::Cancelled | HaltReason::Failed => FaultReason::Failed,
    };

    (reason, detail)
}
