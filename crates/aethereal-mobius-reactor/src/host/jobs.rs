//! The one-time compilation jobs views' runners and the reactors' root make on the compute runner (ADR-0018, ADR-0065,
//! §6).
//!
//! Each deployed view version opens once via [`OpenView`] into a [`ViewInstance`] resource, and each reactor bundle
//! compiles once via [`CompileReactorBundle`] into a shareable [`ReactorBundleCode`] resource. All steady-state view
//! folds, view queries, and reaction steps execute directly on actor worker threads without compute jobs.

use super::executor::{OpenedView, ReactorBundleCode, ReactorExecutor, ViewExecutor, ViewInstance, ViewLimits};
use crate::{ReactorFaultReason, ViewFaultReason, ViewName};
use aethereal_actor::{Bytes, Fault, Given, Job, Runner, Running};
use aethereal_data::{Bound, Budget, DecodeError, Digest, Plain, from_bytes};
use aethereal_mobius_journal::framing::BYTES_PER_WRITTEN;
use alloc::vec::Vec;

/// Opens the view `name` of the bundle `bundle_wasm`, whose digest is `bundle_digest`, once on the compute runner.
#[derive(Bound)]
#[kind(name = "aether.mobius.reactor.open_view")]
pub struct OpenView {
    pub bundle_digest: Digest,
    pub bundle_wasm: Bytes,
    pub name: ViewName,
    pub fuel_per_call: u64,
    pub memory_limit_bytes: u64,
    /// The most bytes of a fault's detail the job answers with: a longer one is cut on a character's boundary.
    pub most_fault_detail_bytes: u32,
}

/// What opening a view came to, as mail carries it.
#[derive(Bound)]
#[kind(name = "aether.mobius.reactor.view_opened")]
pub enum Opened {
    /// The view, as it begins.
    Ready { view: Given<ViewInstance> },
    /// It was not opened: its detail's UTF-8 bytes as a blob, cut to its bound.
    Fault { reason: ViewFaultReason, detail: Bytes },
}

/// Compiles the reactor bundle `bundle_wasm`, whose digest is `bundle_digest`, once on the compute runner.
#[derive(Bound)]
#[kind(name = "aether.mobius.reactor.compile_reactor_bundle")]
pub struct CompileReactorBundle {
    pub bundle_digest: Digest,
    pub bundle_wasm: Bytes,
    pub most_fault_detail_bytes: u32,
}

/// What compiling a reactor bundle came to, as mail carries it.
#[derive(Bound)]
#[kind(name = "aether.mobius.reactor.reactor_bundle_compiled")]
pub enum ReactorBundleCompiled {
    /// The compiled bundle, shareable across every reaction of this bundle.
    Ready { code: Given<ReactorBundleCode> },
    /// The bundle did not compile, or the host serves no reactor executor: its detail's UTF-8 bytes, cut to its bound.
    Fault { reason: ReactorFaultReason, detail: Bytes },
}

impl Job for OpenView {
    const RUNNER: Runner = Runner::Compute;
    type Done = Opened;

    async fn run(self, job: &mut Running) -> Result<Opened, Fault> {
        let Some(executor) = job.service::<dyn ViewExecutor>() else {
            let detail = cut("the host serves no view executor", self.most_fault_detail_bytes);
            return Ok(Opened::Fault { reason: ViewFaultReason::Failed, detail: job.put(detail) });
        };
        let limits = ViewLimits {
            fuel_per_call: self.fuel_per_call,
            memory_limit_bytes: usize::try_from(self.memory_limit_bytes).unwrap_or(usize::MAX),
        };
        let opened = executor.open(self.bundle_digest, job.read(&self.bundle_wasm), self.name, limits);

        let opened = match opened {
            OpenedView::Ready(view) => Opened::Ready { view: job.hand(view) },
            OpenedView::Fault { reason, detail } => {
                let detail = cut(&detail, self.most_fault_detail_bytes);
                Opened::Fault { reason, detail: job.put(detail) }
            }
        };

        Ok(opened)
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
fn cut(detail: &str, most: u32) -> Vec<u8> {
    let most = usize::try_from(most).unwrap_or(usize::MAX);

    detail.as_bytes()[..detail.floor_char_boundary(most)].to_vec()
}

/// The `T` that the plain bytes `bytes` hold, within the budget a value read back from its bytes is allowed.
pub(super) fn unpack<T: Plain>(bytes: &[u8]) -> Result<T, DecodeError> {
    from_bytes::<T>(bytes, &mut Budget::new(bytes.len().saturating_mul(BYTES_PER_WRITTEN)))
}
