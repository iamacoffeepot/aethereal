//! The jobs only the driver makes: each the executor's work, run on the compute runner, so no step waits on a program
//! (ADR-0018, ADR-0064, §6).
//!
//! A run suspended between its steps travels as a resource: a job hands it to the driver in its answer, and the driver
//! gives it to the job that resumes it (ADR-0010).

use super::executor::{ExecutionLimits, ExecutionStep, Executor, SuspendedRun};
use super::root::unpack;
use crate::{EffectResult, FaultReason, ProgramName, ResumeInput, StartRequest};
use aethereal_actor::{Bytes, Fault, Given, Job, Runner, Running};
use aethereal_data::{Bound, Digest, Plain, to_bytes};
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
    /// The most bytes of a fault's detail the job answers with: a longer one is cut on a character's boundary.
    pub most_fault_detail_bytes: u32,
}

/// Resumes the suspended run `run` with the answer to the step it yielded last.
#[derive(Bound)]
#[kind(name = "aether.program.resume_run")]
pub struct ResumeRun {
    pub run: Given<SuspendedRun>,
    pub input: Resumed,
    /// The most bytes of a fault's detail the job answers with.
    pub most_fault_detail_bytes: u32,
}

/// What a suspended run is resumed with, as mail carries it: a [`ResumeInput`] whose bytes travel as blobs.
#[derive(Bound)]
#[kind(name = "aether.program.resumed")]
pub enum Resumed {
    /// The plain bytes of each artifact it read, in its order: none for one the journal lacks.
    Artifacts(Vec<Option<Bytes>>),
    /// The answer to its effect: its [`EffectResult`](crate::EffectResult) packed as plain data.
    EffectReply(Bytes),
}

/// What a step of a run came to, as mail carries it: an [`ExecutionStep`] whose bytes travel as blobs, and whose
/// suspended run travels as a resource.
#[derive(Bound)]
#[kind(name = "aether.program.stepped")]
pub enum Stepped {
    /// The executor holds no compiled module of the bundle.
    NeedBundle,
    /// The run waits for these artifacts.
    NeedRead { run: Given<SuspendedRun>, targets: Vec<ErasedRef> },
    /// The run waits for an effect: its [`EffectCall`](crate::EffectCall) packed as plain data.
    NeedEffect { run: Given<SuspendedRun>, call: Bytes },
    /// The run finished: its result, and its [`Batch`](aethereal_journal::Batch) packed as plain data.
    Done { result: ErasedRef, batch: Bytes },
    /// The run failed: its detail's UTF-8 bytes as a blob, which crosses mail at any length, cut to its bound.
    Fault { reason: FaultReason, detail: Bytes },
}

/// What the driver keeps for a step of a run it asked: the run's number, its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.program.stepping")]
pub struct Stepping {
    pub number: u64,
}

impl Job for StartRun {
    type Done = Stepped;
    const RUNNER: Runner = Runner::Compute;

    async fn run(self, job: &mut Running) -> Result<Stepped, Fault> {
        let Some(executor) = job.service::<dyn Executor>() else {
            return Ok(unserved(job));
        };
        let request =
            StartRequest { name: self.name, input_ref: self.input_ref, input_bytes: job.read(&self.input).to_vec() };
        let limits = ExecutionLimits {
            fuel_per_run: self.fuel_per_run,
            memory_limit_bytes: usize::try_from(self.memory_limit_bytes).unwrap_or(usize::MAX),
        };
        let wasm = self.bundle_wasm.as_ref().map(|wasm| job.read(wasm));
        let step = executor.start(self.bundle_digest, wasm, request, limits);

        Ok(stepped(step, self.most_fault_detail_bytes, job))
    }
}

/// It resumes the run it was given directly: the run is what its executor left, and needs nothing else of it.
impl Job for ResumeRun {
    type Done = Stepped;
    const RUNNER: Runner = Runner::Compute;

    async fn run(self, job: &mut Running) -> Result<Stepped, Fault> {
        let suspended = job.take(self.run)?;
        let input = match &self.input {
            Resumed::Artifacts(artifacts) => ResumeInput::Artifacts(
                artifacts.iter().map(|artifact| artifact.as_ref().map(|bytes| job.read(bytes).to_vec())).collect(),
            ),
            // A reply that does not read drops the run here, with the job.
            Resumed::EffectReply(reply) => match unpack::<EffectResult>(job.read(reply)) {
                Ok(reply) => ResumeInput::EffectReply(reply),
                Err(error) => {
                    let detail = format!("the effect's reply does not read: {error}");
                    return Ok(failed(FaultReason::Failed, &detail, self.most_fault_detail_bytes, job));
                }
            },
        };
        let step = suspended.resume(input);

        Ok(stepped(step, self.most_fault_detail_bytes, job))
    }
}

/// The step of a host that serves no executor.
fn unserved(job: &mut Running) -> Stepped {
    failed(FaultReason::Failed, "the host serves no executor", u32::MAX, job)
}

/// `step` as mail carries it, its bytes put as blobs, its suspended run handed, and a fault's detail cut to
/// `most_fault_detail_bytes`.
fn stepped(step: ExecutionStep, most_fault_detail_bytes: u32, job: &mut Running) -> Stepped {
    match step {
        ExecutionStep::NeedBundle => Stepped::NeedBundle,
        ExecutionStep::NeedRead { run, targets } => Stepped::NeedRead { run: job.hand(run), targets },
        // A run whose effect does not encode is dropped here, with the job.
        ExecutionStep::NeedEffect { run, call } => match to_bytes(&call) {
            Ok(call) => Stepped::NeedEffect { run: job.hand(run), call: job.put(call) },
            Err(error) => unwritten(&error, job),
        },
        ExecutionStep::Done { result, batch } => match to_bytes(&batch) {
            Ok(batch) => Stepped::Done { result, batch: job.put(batch) },
            Err(error) => unwritten(&error, job),
        },
        ExecutionStep::Fault { reason, detail } => failed(reason, &detail, most_fault_detail_bytes, job),
    }
}

/// The step of a run whose output does not encode.
fn unwritten(error: &aethereal_data::EncodeError, job: &mut Running) -> Stepped {
    let detail = format!("the run's output does not encode: {error}");
    failed(FaultReason::Failed, &detail, u32::MAX, job)
}

/// The step of a run that failed for `reason`, its `detail` cut to `most` bytes on a character's boundary and put as
/// a blob, so no detail is too long for the mail that carries it, nor larger than its bound in the engine's store.
fn failed(reason: FaultReason, detail: &str, most: u32, job: &mut Running) -> Stepped {
    let most = usize::try_from(most).unwrap_or(usize::MAX);
    let cut = &detail[..detail.floor_char_boundary(most)];

    Stepped::Fault { reason, detail: job.put(cut.as_bytes()) }
}
