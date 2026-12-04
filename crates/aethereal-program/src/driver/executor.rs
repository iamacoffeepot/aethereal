//! The host's executor, where programs' modules are compiled and run: a service the host serves its jobs (ADR-0034,
//! ADR-0064, §6).

use crate::{EffectCall, FaultReason, ResumeInput, StartRequest};
use aethereal_data::{Digest, Plain};
use aethereal_journal::{Batch, ErasedRef};
use alloc::string::String;
use alloc::vec::Vec;

/// A run an executor holds suspended between its steps, named by the executor (ADR-0064).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Plain)]
pub struct RunToken(u64);

impl RunToken {
    /// The run `value` names.
    #[must_use]
    pub const fn new(value: u64) -> Self {
        Self(value)
    }

    /// The number that names it.
    #[must_use]
    pub const fn value(self) -> u64 {
        self.0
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
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExecutionStep {
    /// The executor holds no compiled module of the bundle: start the run again, handing it the bundle's bytes.
    NeedBundle,
    /// The run waits for these artifacts, read in one round: resume it with their plain bytes, in this order.
    NeedRead {
        /// The run.
        run: RunToken,
        /// The artifacts it reads.
        targets: Vec<ErasedRef>,
    },
    /// The run waits for an effect its host mediates: answered from Layer 3 on, and refused before.
    NeedEffect {
        /// The run.
        run: RunToken,
        /// The effect it asks for.
        call: EffectCall,
    },
    /// The run finished, its result staged last in `batch`: it is over, and its token names nothing.
    Done {
        /// The reference to its result.
        result: ErasedRef,
        /// What it staged.
        batch: Batch,
    },
    /// The run failed: it is over, and its token names nothing.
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
/// suspends at a read or an effect it holds under a [`RunToken`] until it is resumed or dropped, holding no thread.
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

    /// Resumes the run `run` with `input`, the answer to the step it yielded last, and answers with its next step: a
    /// fault when it holds no such run.
    fn resume(&self, run: RunToken, input: ResumeInput) -> ExecutionStep;

    /// Lets the run `run` go, unfinished: its driver will not resume it.
    fn drop_run(&self, run: RunToken);
}
