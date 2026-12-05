//! The jobs only views' runners and the reactors' root make: each an executor's work, run on the compute runner, so no
//! step waits on a view or a reaction (ADR-0018, ADR-0065, §6).
//!
//! A view's instance, a fold suspended at its read, and a suspended reaction travel as resources: a job hands each to
//! its actor in its answer, and the actor gives it to the job that steps it next (ADR-0010). A fault's detail travels
//! as a blob, cut to its bound inside the job, so no detail is too long for the mail that carries it.

use super::executor::{
    LiveQuery, OpenedView, ReactionLimits, ReactorExecutionStep, ReactorExecutor, ReactorNeed, SuspendedReaction,
    SuspendedViewFold, ViewExecutor, ViewFolded, ViewInstance, ViewLimits,
};
use crate::ViewQueryReply;
use crate::{ReactorFaultReason, ReactorResume, ReactorStart, ViewFaultReason, ViewFoldResume, ViewName};
use aethereal_actor::{Bytes, Fault, Given, Job, Runner, Running};
use aethereal_data::{Bound, Budget, DecodeError, Digest, KindId, KindKey, Plain, from_bytes, to_bytes};
use aethereal_journal::framing::BYTES_PER_WRITTEN;
use aethereal_journal::{Entry, ErasedRef, Seq};
use alloc::format;
use alloc::string::String;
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

/// Starts a reaction of the reactor `start` names, plain bytes of a [`ReactorStart`], of the bundle `bundle_wasm`.
#[derive(Bound)]
#[kind(name = "aether.reactor.start_reaction")]
pub struct StartReaction {
    pub bundle_digest: Digest,
    pub bundle_wasm: Bytes,
    pub start: Bytes,
    pub fuel_per_reaction: u64,
    pub memory_limit_bytes: u64,
    pub most_fault_detail_bytes: u32,
}

/// Resumes the suspended reaction `run` with the answer to the step it yielded last.
#[derive(Bound)]
#[kind(name = "aether.reactor.resume_reaction")]
pub struct ResumeReaction {
    pub run: Given<SuspendedReaction>,
    pub input: ReactionResumed,
    pub most_fault_detail_bytes: u32,
}

/// What a suspended reaction is resumed with, as mail carries it: a [`ReactorResume`] whose bytes travel as blobs.
#[derive(Bound)]
#[kind(name = "aether.reactor.reaction_resumed")]
pub enum ReactionResumed {
    /// The plain bytes of each artifact it read, in its order: none for one the journal lacks.
    Artifacts(Vec<Option<Bytes>>),
    /// Each view's answer to its queries, in its order.
    Answers(Vec<Replied>),
}

/// What a step of a reaction came to, as mail carries it.
#[derive(Bound)]
#[kind(name = "aether.reactor.reacted")]
pub enum Reacted {
    /// The reaction finished: its [`Batch`](aethereal_journal::Batch) packed as plain data.
    Done { batch: Bytes },
    /// The reaction waits for these artifacts.
    NeedRead { run: Given<SuspendedReaction>, targets: Vec<ErasedRef> },
    /// The reaction waits for the answers to its queries: a `Vec<ViewQueryCall>` packed as plain data.
    NeedQuery { run: Given<SuspendedReaction>, calls: Bytes },
    /// The reaction failed: its detail's UTF-8 bytes as a blob, cut to its bound.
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

impl Job for StartReaction {
    const RUNNER: Runner = Runner::Compute;
    type Done = Reacted;

    async fn run(self, job: &mut Running) -> Result<Reacted, Fault> {
        let most = self.most_fault_detail_bytes;
        let Some(executor) = job.service::<dyn ReactorExecutor>() else {
            return Ok(failed(ReactorFaultReason::Failed, "the host serves no reactor executor", most, job));
        };
        let request = match unpack::<ReactorStart>(job.read(&self.start)) {
            Ok(request) => request,
            Err(error) => {
                let detail = format!("the reaction's start does not read: {error}");
                return Ok(failed(ReactorFaultReason::Failed, &detail, most, job));
            }
        };
        let limits = ReactionLimits {
            fuel_per_reaction: self.fuel_per_reaction,
            memory_limit_bytes: usize::try_from(self.memory_limit_bytes).unwrap_or(usize::MAX),
        };
        let step = executor.start(self.bundle_digest, job.read(&self.bundle_wasm), request, limits);

        Ok(reacted(step, most, job))
    }
}

/// It resumes the reaction it was given directly: the reaction is what its executor left, and needs nothing else of it.
impl Job for ResumeReaction {
    const RUNNER: Runner = Runner::Compute;
    type Done = Reacted;

    async fn run(self, job: &mut Running) -> Result<Reacted, Fault> {
        let suspended = job.take(self.run)?;
        let input = match &self.input {
            ReactionResumed::Artifacts(artifacts) => ReactorResume::Artifacts(
                artifacts.iter().map(|artifact| artifact.as_ref().map(|bytes| job.read(bytes).to_vec())).collect(),
            ),
            ReactionResumed::Answers(answers) => ReactorResume::Answers(
                answers
                    .iter()
                    .map(|answer| match answer {
                        Replied::Answer { kind_key, kind_id, payload } => ViewQueryReply::Answer {
                            kind_key: *kind_key,
                            kind_id: *kind_id,
                            payload: job.read(payload).to_vec(),
                        },
                        Replied::Fault { detail } => {
                            ViewQueryReply::Fault(String::from_utf8_lossy(job.read(detail)).into_owned())
                        }
                    })
                    .collect(),
            ),
        };
        let step = suspended.resume(&input);

        Ok(reacted(step, self.most_fault_detail_bytes, job))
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

/// `step` as mail carries it, its bytes put as blobs, its suspended reaction handed, and a fault's detail cut to
/// `most` bytes.
fn reacted(step: ReactorExecutionStep, most: u32, job: &mut Running) -> Reacted {
    let written = match step {
        ReactorExecutionStep::Suspended { need: ReactorNeed::Read(targets), run } => {
            return Reacted::NeedRead { run: job.hand(run), targets };
        }
        ReactorExecutionStep::Suspended { need: ReactorNeed::Query(calls), run } => {
            // A reaction whose queries do not encode is dropped here, with the job.
            to_bytes(&calls).map(|calls| Reacted::NeedQuery { run: job.hand(run), calls: job.put(calls) })
        }
        ReactorExecutionStep::Done { batch } => to_bytes(&batch).map(|batch| Reacted::Done { batch: job.put(batch) }),
        ReactorExecutionStep::Fault { reason, detail } => return failed(reason, &detail, most, job),
    };

    written.unwrap_or_else(|error| {
        let detail = format!("the reaction's output does not encode: {error}");
        failed(ReactorFaultReason::Failed, &detail, most, job)
    })
}

/// The step of a reaction that failed for `reason`, its `detail` cut to `most` bytes and put as a blob.
fn failed(reason: ReactorFaultReason, detail: &str, most: u32, job: &mut Running) -> Reacted {
    Reacted::Fault { reason, detail: job.put(cut(detail, most)) }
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
