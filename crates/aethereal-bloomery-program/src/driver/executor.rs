//! The host's executor, where programs' modules are compiled into [`ProgramBundleCode`] that each
//! [`ProgramRun`](crate::ProgramRun) actor instantiates and steps directly on its own worker thread (ADR-0064).

use crate::{EffectCall, FaultReason, ResumeInput, StartRequest, Step};
use aethereal_actor::{Cancels, Resource};
use aethereal_bloomery_journal::{Batch, ErasedRef};
use aethereal_data::{Digest, Str, text};
use alloc::boxed::Box;
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::{fmt, mem};

/// A run suspended between its steps, as its executor left it: resumed once, with the answer to the step it yielded,
/// it answers with its next (ADR-0064).
pub trait Suspended: Send + 'static {
    /// Resumes the run with `input`, the answer to the step it yielded last, and answers with its next step.
    fn resume(self: Box<Self>, input: ResumeInput, cancel: &dyn Cancels) -> ExecutionStep;
}

/// Whether a [`SuspendedRun`] still holds a live suspended store or has already ended.
enum Stored {
    Live(Box<dyn Suspended>),
    Finished,
}

/// A run suspended between its steps, owned as an actor resource (ADR-0010): its [`ProgramRun`](crate::ProgramRun)
/// actor opens it directly in its own turn to step it in place on its worker thread, and drops its inner store
/// immediately when the run ends or the actor closes.
pub struct SuspendedRun(Stored);

impl SuspendedRun {
    /// The run `inner` is.
    pub fn new(inner: impl Suspended) -> Self {
        Self(Stored::Live(Box::new(inner)))
    }

    /// Resumes the run by value with `input`, returning its next [`ExecutionStep`].
    #[must_use]
    pub fn resume(mut self, input: ResumeInput, cancel: &dyn Cancels) -> ExecutionStep {
        let Stored::Live(inner) = mem::replace(&mut self.0, Stored::Finished) else {
            return ExecutionStep::Fault {
                reason: FaultReason::Failed,
                detail: text!("a finished run cannot be resumed"),
            };
        };

        inner.resume(input, cancel)
    }

    /// Resumes the run in place with `input`: if it yields again, its suspended store stays inside `self`; if it
    /// finishes or faults, its inner store is dropped immediately so its allocator slot is freed right away.
    #[must_use]
    pub fn resume_in_place(&mut self, input: ResumeInput, cancel: &dyn Cancels) -> InPlaceStep {
        let Stored::Live(inner) = mem::replace(&mut self.0, Stored::Finished) else {
            return InPlaceStep::Fault {
                reason: FaultReason::Failed,
                detail: text!("a finished run cannot be resumed"),
            };
        };
        match inner.resume(input, cancel) {
            ExecutionStep::NeedRead { run, targets } => {
                self.0 = run.0;
                InPlaceStep::NeedRead { targets }
            }
            ExecutionStep::NeedEffect { run, call } => {
                self.0 = run.0;
                InPlaceStep::NeedEffect { call }
            }
            ExecutionStep::Done { result, batch } => InPlaceStep::Done { result, batch },
            ExecutionStep::Fault { reason, detail } => InPlaceStep::Fault { reason, detail },
            ExecutionStep::NeedBundle => InPlaceStep::Fault {
                reason: FaultReason::Failed,
                detail: text!("a resumed run never needs its bundle"),
            },
        }
    }
}

impl Resource for SuspendedRun {}

impl fmt::Debug for SuspendedRun {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SuspendedRun")
    }
}

/// What one run may use: the fuel it burns, and the memory its module may grow to (ADR-0064).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ExecutionLimits {
    /// The fuel the run is given, across all its steps.
    pub fuel_per_run: u64,
    /// The most bytes the run's linear memory grows to.
    pub memory_limit_bytes: usize,
}

/// What a step of a run came to when started or resumed by value (ADR-0064).
#[derive(Debug)]
pub enum ExecutionStep {
    /// The executor holds no compiled module of the bundle: compile it first.
    NeedBundle,
    /// The run waits for these artifacts, read in one round: resume it with their plain bytes, in this order.
    NeedRead {
        /// The run, suspended.
        run: SuspendedRun,
        /// The artifacts it reads.
        targets: Vec<ErasedRef>,
    },
    /// The run waits for an effect its host mediates: answered by the actor's clock or a capability's handler, or
    /// refused.
    NeedEffect {
        /// The run, suspended.
        run: SuspendedRun,
        /// The effect it asks for.
        call: EffectCall,
    },
    /// The run finished, its result staged last in `batch`: it is over.
    Done {
        /// The reference to its result.
        result: ErasedRef,
        /// What it staged.
        batch: Batch,
    },
    /// The run failed: it is over.
    Fault {
        /// Why.
        reason: FaultReason,
        /// What failed.
        detail: Str,
    },
}

impl ExecutionStep {
    /// The step a run's guest yielded, `step`, its run suspended as `run` when it waits: what an executor that runs a
    /// module built with this crate answers with once it has read the step back. A program's own failure, as its
    /// [`FaultError`](crate::FaultError) says it, is [`FaultReason::Failed`].
    pub fn of_guest(step: Step, run: impl FnOnce() -> SuspendedRun) -> Self {
        match step {
            Step::Read(targets) => Self::NeedRead { run: run(), targets },
            Step::Effect(call) => Self::NeedEffect { run: run(), call },
            Step::Done { result, batch } => Self::Done { result, batch },
            Step::Fault(detail) => Self::Fault { reason: FaultReason::Failed, detail },
        }
    }
}

/// What an in-place resumption of a [`SuspendedRun`] came to: its store stays in place when it yields again.
#[derive(Debug)]
pub enum InPlaceStep {
    /// The run waits for these artifacts, read in one round.
    NeedRead {
        /// The artifacts it reads.
        targets: Vec<ErasedRef>,
    },
    /// The run waits for an effect.
    NeedEffect {
        /// The effect it asks for.
        call: EffectCall,
    },
    /// The run finished, its result staged last in `batch`.
    Done {
        /// The reference to its result.
        result: ErasedRef,
        /// What it staged.
        batch: Batch,
    },
    /// The run failed.
    Fault {
        /// Why.
        reason: FaultReason,
        /// What failed.
        detail: Str,
    },
}

/// A compiled bundle of programs, safe to share across actor worker threads and instantiate on demand.
pub trait CompiledProgramBundle: Send + Sync + 'static {
    /// Instantiates a fresh isolated run of the program named by `request` within `limits`, and executes its first step.
    fn start(&self, request: StartRequest, limits: ExecutionLimits, cancel: &dyn Cancels) -> ExecutionStep;
}

/// Shared handle to a compiled program bundle, carried as an actor [`Resource`] into each
/// [`ProgramRun`](crate::ProgramRun).
#[derive(Clone)]
pub struct ProgramBundleCode(Arc<dyn CompiledProgramBundle>);

impl ProgramBundleCode {
    /// Wraps `compiled` as a shareable [`ProgramBundleCode`] resource.
    pub fn new(compiled: impl CompiledProgramBundle) -> Self {
        Self(Arc::new(compiled))
    }

    /// Instantiates a fresh isolated run and executes its first step on the caller's thread.
    #[must_use]
    pub fn start(&self, request: StartRequest, limits: ExecutionLimits, cancel: &dyn Cancels) -> ExecutionStep {
        self.0.start(request, limits, cancel)
    }
}

impl Resource for ProgramBundleCode {}

impl fmt::Debug for ProgramBundleCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ProgramBundleCode")
    }
}

/// The host's compiler for program bundles, which its bootstrap hands the driver as a [`ProgramCompiler`]: each bundle
/// is compiled once, on a [`ProgramBundleCompiler`](crate::ProgramBundleCompiler) apart from the steps (ADR-0064,
/// ADR-0072).
pub trait Executor: Send + Sync + 'static {
    /// Compiles `bundle_wasm` (whose digest is `bundle_digest`), reusing any cached compiled module for the same
    /// digest, and returns a [`ProgramBundleCode`] that [`ProgramRun`](crate::ProgramRun) actors instantiate directly.
    ///
    /// # Errors
    ///
    /// A human-readable detail when the bundle is invalid or fails compilation.
    fn compile(&self, bundle_digest: Digest, bundle_wasm: &[u8]) -> Result<ProgramBundleCode, Str>;
}

/// The host's [`Executor`], as a resource the chassis hands the driver in its config: the driver keeps it, and gives
/// each of its compilers a share of it, so a bundle is compiled where the compiler's blocking turn runs (ADR-0010,
/// ADR-0064, ADR-0072).
pub struct ProgramCompiler(Arc<dyn Executor>);

impl ProgramCompiler {
    /// `executor`, as a resource to hand the driver.
    #[must_use]
    pub fn new(executor: Arc<dyn Executor>) -> Self {
        Self(executor)
    }

    /// Another resource over the same executor, for a compiler to keep while it compiles.
    #[must_use]
    pub fn share(&self) -> Self {
        Self(Arc::clone(&self.0))
    }

    /// Compiles `bundle_wasm`, whose digest is `bundle_digest`, as [`Executor::compile`] does.
    ///
    /// # Errors
    ///
    /// A detail of why the bundle did not compile.
    pub fn compile(&self, bundle_digest: Digest, bundle_wasm: &[u8]) -> Result<ProgramBundleCode, Str> {
        self.0.compile(bundle_digest, bundle_wasm)
    }
}

impl Resource for ProgramCompiler {}
