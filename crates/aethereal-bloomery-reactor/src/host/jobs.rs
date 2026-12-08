//! One-time bundle compilation jobs for views and reactors: run on `Runner::Compute` (ADR-0065, §6).
//!
//! Each view bundle compiles once via [`CompileViewBundle`] into a shareable [`ViewBundleCode`] resource, and each
//! reactor bundle compiles once via [`CompileReactorBundle`] into a shareable [`ReactorBundleCode`] resource. All
//! view opening, folding, querying, and reaction steps execute directly on actor worker threads without compute jobs.

use super::executor::{ReactorBundleCode, ReactorExecutor, ViewBundleCode, ViewExecutor};
use crate::{ReactorFaultReason, ViewFaultReason};
use aethereal_actor::{Bytes, Fault, Given, Job, Runner, Running};
use aethereal_bloomery_journal::framing::BYTES_PER_WRITTEN;
use aethereal_data::{Bound, Budget, DecodeError, Digest, Plain, from_bytes};
use alloc::vec::Vec;

/// Compiles the view bundle `bundle_wasm`, whose digest is `bundle_digest`, once on the compute runner.
#[derive(Bound)]
#[kind(name = "bloomery.reactor.compile_view_bundle")]
pub struct CompileViewBundle {
    pub bundle_digest: Digest,
    pub bundle_wasm: Bytes,
    /// The most bytes of a fault's detail the job answers with: a longer one is cut on a character's boundary.
    pub most_fault_detail_bytes: u32,
}

/// What compiling a view bundle came to, as mail carries it.
#[derive(Bound)]
#[kind(name = "bloomery.reactor.view_bundle_compiled")]
pub enum ViewBundleCompiled {
    /// The compiled bundle, ready to open views on their runner's worker thread.
    Ready { code: Given<ViewBundleCode> },
    /// The bundle did not compile, or the host serves no view executor: its detail's UTF-8 bytes, cut to its bound.
    Fault { reason: ViewFaultReason, detail: Bytes },
}

/// Compiles the reactor bundle `bundle_wasm`, whose digest is `bundle_digest`, once on the compute runner.
#[derive(Bound)]
#[kind(name = "bloomery.reactor.compile_reactor_bundle")]
pub struct CompileReactorBundle {
    pub bundle_digest: Digest,
    pub bundle_wasm: Bytes,
    pub most_fault_detail_bytes: u32,
}

/// What compiling a reactor bundle came to, as mail carries it.
#[derive(Bound)]
#[kind(name = "bloomery.reactor.reactor_bundle_compiled")]
pub enum ReactorBundleCompiled {
    /// The compiled bundle, shareable across every reaction of this bundle.
    Ready { code: Given<ReactorBundleCode> },
    /// The bundle did not compile, or the host serves no reactor executor: its detail's UTF-8 bytes, cut to its bound.
    Fault { reason: ReactorFaultReason, detail: Bytes },
}

impl Job for CompileViewBundle {
    const RUNNER: Runner = Runner::Compute;
    type Done = ViewBundleCompiled;

    async fn run(self, job: &mut Running) -> Result<ViewBundleCompiled, Fault> {
        let most = self.most_fault_detail_bytes;
        let Some(executor) = job.service::<dyn ViewExecutor>() else {
            let detail = cut("the host serves no view executor", most);
            return Ok(ViewBundleCompiled::Fault { reason: ViewFaultReason::Failed, detail: job.put(detail) });
        };
        let compiled = match executor.compile(self.bundle_digest, job.read(&self.bundle_wasm)) {
            Ok(code) => ViewBundleCompiled::Ready { code: job.hand(code) },
            Err(detail) => ViewBundleCompiled::Fault {
                reason: ViewFaultReason::BundleInvalid,
                detail: job.put(cut(&detail, most)),
            },
        };

        Ok(compiled)
    }
}

impl Job for CompileReactorBundle {
    const RUNNER: Runner = Runner::Compute;
    type Done = ReactorBundleCompiled;

    async fn run(self, job: &mut Running) -> Result<ReactorBundleCompiled, Fault> {
        let most = self.most_fault_detail_bytes;
        let Some(executor) = job.service::<dyn ReactorExecutor>() else {
            let detail = cut("the host serves no reactor executor", most);
            return Ok(ReactorBundleCompiled::Fault { reason: ReactorFaultReason::Failed, detail: job.put(detail) });
        };
        let compiled = match executor.compile(self.bundle_digest, job.read(&self.bundle_wasm)) {
            Ok(code) => ReactorBundleCompiled::Ready { code: job.hand(code) },
            Err(detail) => ReactorBundleCompiled::Fault {
                reason: ReactorFaultReason::BundleInvalid,
                detail: job.put(cut(&detail, most)),
            },
        };

        Ok(compiled)
    }
}

/// `detail`'s UTF-8 bytes, cut to `most` bytes on a character's boundary, so no detail is longer than its bound.
pub(super) fn cut(detail: &str, most: u32) -> Vec<u8> {
    let most = usize::try_from(most).unwrap_or(usize::MAX);

    detail.as_bytes()[..detail.floor_char_boundary(most)].to_vec()
}

/// The `T` that the plain bytes `bytes` hold, within the budget a value read back from its bytes is allowed.
pub(super) fn unpack<T: Plain>(bytes: &[u8]) -> Result<T, DecodeError> {
    from_bytes::<T>(bytes, &mut Budget::new(bytes.len().saturating_mul(BYTES_PER_WRITTEN)))
}
