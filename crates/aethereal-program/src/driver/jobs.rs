//! The jobs only the driver makes: each the executor's work, run on the compute runner, so no step waits on a program
//! (ADR-0018, ADR-0064, §6).

use super::executor::{ExecutionLimits, ExecutionStep, Executor, RunToken};
use crate::{FaultReason, ProgramName, ResumeInput, StartRequest};
use aethereal_actor::{Bytes, Fault, Job, Runner, Running};
use aethereal_data::{Bound, Digest, Plain, Str, to_bytes};
use aethereal_journal::ErasedRef;
use alloc::format;
use alloc::vec::Vec;

/// Starts a run of the program `name` of the bundle `bundle_digest` names on the input `input_ref`, whose plain bytes
/// are `input`, handing the executor the bundle's bytes when the driver has them.
#[derive(Bound)]
#[kind(name = "aether.program.start_run")]
pub struct StartRun {
    pub bundle_digest: Digest,
    pub bundle_wasm: Option<Bytes>,
    pub name: ProgramName,
    pub input_ref: ErasedRef,
    pub input: Bytes,
    pub fuel_per_run: u64,
    pub memory_limit_bytes: u64,
}

/// Resumes the run `run` with the plain bytes of each artifact it read, in its order: none for one the journal lacks.
#[derive(Bound)]
#[kind(name = "aether.program.resume_run")]
pub struct ResumeRun {
    pub run: RunToken,
    pub artifacts: Vec<Option<Bytes>>,
}

/// Lets the run `run` go, unfinished.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.program.drop_run")]
pub struct DropRun {
    pub run: RunToken,
}

/// A run let go.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.program.run_dropped")]
pub struct RunDropped;

/// What a step of a run came to, as mail carries it: an [`ExecutionStep`] whose bytes travel as blobs.
#[derive(Bound)]
#[kind(name = "aether.program.stepped")]
pub enum Stepped {
    /// The executor holds no compiled module of the bundle.
    NeedBundle,
    /// The run waits for these artifacts.
    NeedRead { run: RunToken, targets: Vec<ErasedRef> },
    /// The run waits for an effect: its [`EffectCall`](crate::EffectCall) packed as plain data.
    NeedEffect { run: RunToken, call: Bytes },
    /// The run finished: its result, and its [`Batch`](aethereal_journal::Batch) packed as plain data.
    Done { result: ErasedRef, batch: Bytes },
    /// The run failed.
    Fault { reason: FaultReason, detail: Str },
}

/// What the driver keeps for a step of a run it asked: the run's number, its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.program.stepping")]
pub struct Stepping {
    pub number: u64,
}

/// What the driver keeps for a run it let go: nothing, as nothing waits on it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.program.dropping")]
pub struct Dropping;

impl Job for StartRun {
    type Done = Stepped;
    const RUNNER: Runner = Runner::Compute;

    async fn run(self, job: &mut Running) -> Result<Stepped, Fault> {
        let Some(executor) = job.service::<dyn Executor>() else {
            return Ok(unserved());
        };
        let request =
            StartRequest { name: self.name, input_ref: self.input_ref, input_bytes: job.read(&self.input).to_vec() };
        let limits = ExecutionLimits {
            fuel_per_run: self.fuel_per_run,
            memory_limit_bytes: usize::try_from(self.memory_limit_bytes).unwrap_or(usize::MAX),
        };
        let wasm = self.bundle_wasm.as_ref().map(|wasm| job.read(wasm));
        let step = executor.start(self.bundle_digest, wasm, request, limits);

        Ok(stepped(step, job))
    }
}

impl Job for ResumeRun {
    type Done = Stepped;
    const RUNNER: Runner = Runner::Compute;

    async fn run(self, job: &mut Running) -> Result<Stepped, Fault> {
        let Some(executor) = job.service::<dyn Executor>() else {
            return Ok(unserved());
        };
        let artifacts =
            self.artifacts.iter().map(|artifact| artifact.as_ref().map(|bytes| job.read(bytes).to_vec())).collect();
        let step = executor.resume(self.run, ResumeInput::Artifacts(artifacts));

        Ok(stepped(step, job))
    }
}

impl Job for DropRun {
    type Done = RunDropped;
    const RUNNER: Runner = Runner::Compute;

    async fn run(self, job: &mut Running) -> Result<RunDropped, Fault> {
        if let Some(executor) = job.service::<dyn Executor>() {
            executor.drop_run(self.run);
        }

        Ok(RunDropped)
    }
}

/// The step of a host that serves no executor.
fn unserved() -> Stepped {
    Stepped::Fault { reason: FaultReason::Failed, detail: Str::from_static("the host serves no executor") }
}

/// `step` as mail carries it, its bytes put as blobs.
fn stepped(step: ExecutionStep, job: &mut Running) -> Stepped {
    match step {
        ExecutionStep::NeedBundle => Stepped::NeedBundle,
        ExecutionStep::NeedRead { run, targets } => Stepped::NeedRead { run, targets },
        ExecutionStep::NeedEffect { run, call } => match to_bytes(&call) {
            Ok(call) => Stepped::NeedEffect { run, call: job.put(call) },
            Err(error) => unwritten(&error),
        },
        ExecutionStep::Done { result, batch } => match to_bytes(&batch) {
            Ok(batch) => Stepped::Done { result, batch: job.put(batch) },
            Err(error) => unwritten(&error),
        },
        ExecutionStep::Fault { reason, detail } => Stepped::Fault { reason, detail: Str::from_owned(detail) },
    }
}

/// The step of a run whose output does not encode.
fn unwritten(error: &aethereal_data::EncodeError) -> Stepped {
    Stepped::Fault {
        reason: FaultReason::Failed,
        detail: Str::from_owned(format!("the run's output does not encode: {error}")),
    }
}
