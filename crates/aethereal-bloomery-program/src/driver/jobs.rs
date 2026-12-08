//! One-time bundle compilation job for [`Driver`](crate::Driver): compilation runs once per bundle digest on
//! `Runner::Compute`, returning a shareable [`ProgramBundleCode`] resource that every [`ProgramRun`](crate::ProgramRun) actor
//! instantiates and steps directly on its own actor worker thread.

use super::executor::{Executor, ProgramBundleCode};
use crate::FaultReason;
use aethereal_actor::{Bytes, Fault, Given, Job, Runner, Running};
use aethereal_data::{Bound, Digest, Plain};

/// Compiles `bundle_wasm` (whose digest is `bundle_digest`) once on the compute runner.
#[derive(Bound)]
#[kind(name = "bloomery.program.compile_program_bundle")]
pub struct CompileProgramBundle {
    pub bundle_digest: Digest,
    pub bundle_wasm: Bytes,
    pub most_fault_detail_bytes: u32,
}

/// What compiling a bundle came to, as mail carries it.
#[derive(Bound)]
#[kind(name = "bloomery.program.program_bundle_compiled")]
pub enum ProgramBundleCompiled {
    /// Compiled and ready to share into [`ProgramRun`](crate::ProgramRun) children.
    Ready { code: Given<ProgramBundleCode> },
    /// Failed to compile or the host serves no executor.
    Fault { reason: FaultReason, detail: Bytes },
}

/// What the driver keeps while a bundle compiles.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.program.compiling")]
pub struct Compiling {
    pub digest: Digest,
}

impl Job for CompileProgramBundle {
    type Done = ProgramBundleCompiled;
    const RUNNER: Runner = Runner::Compute;

    async fn run(self, job: &mut Running) -> Result<ProgramBundleCompiled, Fault> {
        let Some(executor) = job.service::<dyn Executor>() else {
            return Ok(fault(FaultReason::Failed, "the host serves no executor", self.most_fault_detail_bytes, job));
        };
        match executor.compile(self.bundle_digest, job.read(&self.bundle_wasm)) {
            Ok(code) => Ok(ProgramBundleCompiled::Ready { code: job.hand(code) }),
            Err(detail) => Ok(fault(FaultReason::BundleInvalid, &detail, self.most_fault_detail_bytes, job)),
        }
    }
}

fn fault(reason: FaultReason, detail: &str, most_bytes: u32, job: &mut Running) -> ProgramBundleCompiled {
    let limit = usize::try_from(most_bytes).unwrap_or(usize::MAX);
    let cut = &detail[..detail.floor_char_boundary(limit)];
    ProgramBundleCompiled::Fault { reason, detail: job.put(cut.as_bytes()) }
}
