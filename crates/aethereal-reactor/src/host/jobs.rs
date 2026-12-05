//! The jobs views' runners and the reactors' root make: each an executor's work, run on the compute runner (ADR-0018,
//! ADR-0065, §6).
//!
//! A view's instance and a fold suspended at its read travel as resources between its runner and the compute runner.
//! Reactor bundles compile once on the compute runner into a shareable [`ReactorBundleCode`] resource; individual
//! reactions then execute on actor worker threads without compute jobs. A fault's detail travels as a blob, cut to its
//! bound inside the job, so no detail is too long for the mail that carries it.

use super::executor::{
    LiveQuery, OpenedView, ReactorBundleCode, ReactorExecutor, SuspendedViewFold, ViewExecutor, ViewFolded,
    ViewInstance, ViewLimits,
};
use crate::ViewQueryReply;
use crate::{ReactorFaultReason, ViewFaultReason, ViewFoldResume, ViewName};
use aethereal_actor::{Bytes, Fault, Given, Job, Runner, Running};
use aethereal_data::{Bound, Budget, DecodeError, Digest, KindId, KindKey, Plain, from_bytes};
use aethereal_journal::framing::BYTES_PER_WRITTEN;
use aethereal_journal::{Entry, ErasedRef, Seq};
use alloc::format;
use alloc::vec::Vec;

/// Opens the view `name` of the bundle `bundle_wasm`, whose digest is `bundle_digest`.
#[derive(Bound)]
#[kind(name = "aether.reactor.open_view")]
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
#[kind(name = "aether.reactor.view_opened")]
pub enum Opened {
    /// The view, as it begins.
    Ready { view: Given<ViewInstance> },
    /// It was not opened: its detail's UTF-8 bytes as a blob, cut to its bound.
    Fault { reason: ViewFaultReason, detail: Bytes },
}

/// Folds the entries `entries`, plain bytes of a `Vec<Entry>`, into the view `view`.
#[derive(Bound)]
#[kind(name = "aether.reactor.fold_view")]
pub struct FoldView {
    pub view: Given<ViewInstance>,
    pub entries: Bytes,
    pub most_fault_detail_bytes: u32,
}

/// Resumes the fold `fold` with the plain bytes of each artifact it read, in its order: none for one the journal
/// lacks.
#[derive(Bound)]
#[kind(name = "aether.reactor.resume_view_fold")]
pub struct ResumeViewFold {
    pub fold: Given<SuspendedViewFold>,
    pub artifacts: Vec<Option<Bytes>>,
    pub most_fault_detail_bytes: u32,
}

/// What a fold, or its resumption, came to, as mail carries it.
#[derive(Bound)]
#[kind(name = "aether.reactor.view_folded")]
pub enum Folded {
    /// The batch is folded: the instance, home again.
    Done { view: Given<ViewInstance> },
    /// The fold waits for these artifacts.
    NeedRead { fold: Given<SuspendedViewFold>, targets: Vec<ErasedRef> },
    /// The fold failed at `entry`: its detail's UTF-8 bytes as a blob, cut to its bound.
    Fault { reason: ViewFaultReason, entry: Seq, detail: Bytes },
}

/// Answers each of `queries`, the bare bytes of a query each, in order, from the view `view`.
#[derive(Bound)]
#[kind(name = "aether.reactor.query_instance")]
pub struct QueryInstance {
    pub view: Given<ViewInstance>,
    pub queries: Vec<Bytes>,
    pub most_fault_detail_bytes: u32,
}

/// What a [`QueryInstance`] came to, as mail carries it.
#[derive(Bound)]
#[kind(name = "aether.reactor.instance_queried")]
pub enum InstanceQueried {
    /// Every query is answered, in its order: the instance, home again.
    Done { view: Given<ViewInstance>, replies: Vec<Replied> },
    /// A query halted the view, after those `answered`, in their order: the instance, whose state may be half-changed,
    /// is dropped with the job, and its detail's UTF-8 bytes travel as a blob, cut to its bound.
    Faulted { answered: Vec<Replied>, reason: ViewFaultReason, detail: Bytes },
}

/// A view's answer to one query, as mail carries it: a [`ViewQueryReply`] whose bytes travel as blobs.
#[derive(Debug, Clone, PartialEq, Eq, Bound)]
#[kind(name = "aether.reactor.replied")]
pub enum Replied {
    /// The answer, of this kind, its bare bytes.
    Answer { kind_key: KindKey, kind_id: KindId, payload: Bytes },
    /// The view refused the query: its detail's UTF-8 bytes, cut to its bound.
    Fault { detail: Bytes },
}

/// Compiles the reactor bundle `bundle_wasm`, whose digest is `bundle_digest`, once on the compute runner.
#[derive(Bound)]
#[kind(name = "aether.reactor.compile_reactor_bundle")]
pub struct CompileReactorBundle {
    pub bundle_digest: Digest,
    pub bundle_wasm: Bytes,
    pub most_fault_detail_bytes: u32,
}

/// What compiling a reactor bundle came to, as mail carries it.
#[derive(Bound)]
#[kind(name = "aether.reactor.reactor_bundle_compiled")]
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

impl Job for FoldView {
    const RUNNER: Runner = Runner::Compute;
    type Done = Folded;

    async fn run(self, job: &mut Running) -> Result<Folded, Fault> {
        let view = job.take(self.view)?;
        let folded = match unpack::<Vec<Entry>>(job.read(&self.entries)) {
            Ok(entries) => view.fold_batch(entries),
            // Entries that do not read drop the view here, with the job.
            Err(error) => ViewFolded::Fault {
                reason: ViewFaultReason::Failed,
                entry: Seq::ZERO,
                detail: format!("the batch does not read: {error}"),
            },
        };

        Ok(folded_mail(folded, self.most_fault_detail_bytes, job))
    }
}

/// It resumes the fold it was given directly: the fold is what its executor left, and needs nothing else of it.
impl Job for ResumeViewFold {
    const RUNNER: Runner = Runner::Compute;
    type Done = Folded;

    async fn run(self, job: &mut Running) -> Result<Folded, Fault> {
        let fold = job.take(self.fold)?;
        let artifacts =
            self.artifacts.iter().map(|artifact| artifact.as_ref().map(|bytes| job.read(bytes).to_vec())).collect();
        let folded = fold.resume(ViewFoldResume::Artifacts(artifacts));

        Ok(folded_mail(folded, self.most_fault_detail_bytes, job))
    }
}

impl Job for QueryInstance {
    const RUNNER: Runner = Runner::Compute;
    type Done = InstanceQueried;

    async fn run(self, job: &mut Running) -> Result<InstanceQueried, Fault> {
        let most = self.most_fault_detail_bytes;
        let mut view = job.take(self.view)?;
        let mut replies = Vec::with_capacity(self.queries.len());
        for query in &self.queries {
            match view.query(job.read(query)) {
                LiveQuery::Reply(reply) => replies.push(replied(reply, most, job)),
                // The queries after the one that halted are never put to a view whose state may be half-changed.
                LiveQuery::Fault { reason, detail } => {
                    let detail = job.put(cut(&detail, most));
                    return Ok(InstanceQueried::Faulted { answered: replies, reason, detail });
                }
            }
        }

        Ok(InstanceQueried::Done { view: job.hand(view), replies })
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

/// `folded` as mail carries it, its resources handed and a fault's detail cut to `most` bytes.
fn folded_mail(folded: ViewFolded, most: u32, job: &mut Running) -> Folded {
    match folded {
        ViewFolded::Done(view) => Folded::Done { view: job.hand(view) },
        ViewFolded::NeedRead { fold, targets } => Folded::NeedRead { fold: job.hand(fold), targets },
        ViewFolded::Fault { reason, entry, detail } => {
            Folded::Fault { reason, entry, detail: job.put(cut(&detail, most)) }
        }
    }
}

/// `reply` as mail carries it, a fault's detail cut to `most` bytes.
fn replied(reply: ViewQueryReply, most: u32, job: &mut Running) -> Replied {
    match reply {
        ViewQueryReply::Answer { kind_key, kind_id, payload } => {
            Replied::Answer { kind_key, kind_id, payload: job.put(payload) }
        }
        ViewQueryReply::Fault(detail) => Replied::Fault { detail: job.put(cut(&detail, most)) },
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
