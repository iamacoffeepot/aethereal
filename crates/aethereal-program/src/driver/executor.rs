//! The host's executor, where programs' modules are compiled and run: a service the host serves its jobs (ADR-0034,
//! ADR-0064, §6).

use crate::{EffectCall, FaultReason, ResumeInput, StartRequest};
use aethereal_actor::Resource;
use aethereal_data::Digest;
use aethereal_journal::{Batch, ErasedRef};
use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec::Vec;
use core::fmt;

/// A run suspended between its steps, as its executor left it: resumed once, with the answer to the step it yielded,
/// it answers with its next (ADR-0064).
pub trait Suspended: Send + 'static {
    /// Resumes the run with `input`, the answer to the step it yielded last, and answers with its next step.
    fn resume(self: Box<Self>, input: ResumeInput) -> ExecutionStep;
}

/// A run suspended between its steps, owned as a resource (ADR-0010, ADR-0018): a job that steps it hands it to the
/// driver, which holds it, with no thread held, until it gives it to the job that resumes it. Let go anywhere, by the
/// driver or with a job that does not hand it back, it is dropped, and with it all the run holds.
pub struct SuspendedRun(Box<dyn Suspended>);

impl SuspendedRun {
    /// The run `inner` is.
    pub fn new(inner: impl Suspended) -> Self {
        Self(Box::new(inner))
    }

    /// Resumes the run with `input`, the answer to the step it yielded last, and answers with its next step.
    #[must_use]
    pub fn resume(self, input: ResumeInput) -> ExecutionStep {
        self.0.resume(input)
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

/// What a step of a run came to (ADR-0064).
#[derive(Debug)]
pub enum ExecutionStep {
    /// The executor holds no compiled module of the bundle: start the run again, handing it the bundle's bytes.
    NeedBundle,
    /// The run waits for these artifacts, read in one round: resume it with their plain bytes, in this order.
    NeedRead {
        /// The run, suspended.
        run: SuspendedRun,
        /// The artifacts it reads.
        targets: Vec<ErasedRef>,
    },
    /// The run waits for an effect its host mediates: answered by the driver's clock or a capability's handler, or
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
        detail: String,
    },
}

/// The host's executor, where a bundle's `.wasm` is compiled and its programs run, each in a store of its own, with no
/// import, within its [`ExecutionLimits`] (ADR-0064): natively, a WebAssembly runtime. A host serves it into the
/// services its runners hand every job (ADR-0034); one that serves none runs no program.
///
/// It is called from jobs on the compute runner, never from a step, so a step never waits on a program. A run it
/// suspends at a read or an effect it answers as a [`SuspendedRun`], which the driver owns from then on: the executor
/// keeps no run, only what it compiled.
pub trait Executor: Send + Sync + 'static {
    /// Starts the run `request` asks for, of a program in the bundle whose `.wasm` has the digest `bundle_digest`,
    /// within `limits`, and answers with its first step: [`ExecutionStep::NeedBundle`] when the executor holds no
    /// compiled module of the bundle and `bundle_wasm` hands it none.
    fn start(
        &self,
        bundle_digest: Digest,
        bundle_wasm: Option<&[u8]>,
        request: StartRequest,
        limits: ExecutionLimits,
    ) -> ExecutionStep;
}
