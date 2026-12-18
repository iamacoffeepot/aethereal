//! A view version's private blocking worker: owns one [`ViewInstance`] on the host's blocking crew and runs
//! instantiation, snapshot restoration, batch folding, artifact resumption, bounded query batches, and snapshot
//! capture off the step barrier with `EpochCanceller` wired to `turn.cancel_hook()` (ADR-0065, ADR-0072).

use super::ViewRunner;
use crate::host::executor::{LiveFold, LiveQuery, LiveSnapshot, OpenedView, ViewBundleCode, ViewInstance, ViewLimits};
use crate::host::mail::ViewQueried;
use crate::host::{Unput, cut, put_text, unpack};
use crate::{ViewFaultReason, ViewFoldResume, ViewName, ViewQueryReply};
use aethereal_actor::guard::Parent;
use aethereal_actor::{Beginning, BlockingTurn, Bytes, Fault, Given, Handle, Utf8, actor};
use aethereal_bloomery_journal::{Entry, ErasedRef, Seq};
use aethereal_data::{Bound, Plain, Str, text};
use alloc::vec::Vec;
use core::mem;

/// What a [`ViewWorker`] is made from: the view's name, per-call limits, fault detail cap, and compiled bundle code.
#[derive(Bound)]
#[kind(name = "bloomery.reactor.view_worker_config")]
pub struct ViewWorkerConfig {
    /// The view's name in the bundle.
    pub name: ViewName,
    /// Per-call fuel limit applied when opening the instance.
    pub fuel_per_call: u64,
    /// Per-instance linear memory limit in bytes applied when opening the instance.
    pub memory_limit_bytes: u64,
    /// Maximum length in bytes of fault detail messages put into blobs.
    pub most_fault_detail_bytes: u32,
    /// Compiled view bundle code to instantiate in [`OpenView`].
    pub code: Given<ViewBundleCode>,
}

/// Opens the compiled view bundle on the blocking crew, optionally restoring from `snapshot` in the same turn.
#[derive(Debug, Clone, Bound)]
#[kind(name = "bloomery.reactor.open_view")]
pub struct OpenView {
    /// Verified snapshot payload to restore into the freshly opened instance, when present.
    pub snapshot: Option<Bytes>,
}

/// Outcome of [`OpenView`] on a [`ViewWorker`].
#[derive(Debug, Clone, Bound)]
#[kind(name = "bloomery.reactor.worker_opened")]
pub enum WorkerOpened {
    /// Opened fresh at `Seq::ZERO` and ready to serve.
    Ready,
    /// Opened and restored cleanly from the verified snapshot.
    Restored,
    /// Snapshot restoration failed; the tainted instance was dropped and a fresh instance opened at `Seq::ZERO`.
    FreshAfterRestoreFailed { detail: Utf8 },
    /// Opening failed; the worker closed itself.
    Fault { reason: ViewFaultReason, detail: Utf8 },
    /// Interrupted by [`ViewRunner`] before completing; the worker closed itself.
    Cancelled,
}

/// Folds a page of subscribed entries on the blocking crew.
#[derive(Debug, Clone, Bound)]
#[kind(name = "bloomery.reactor.fold_entries")]
pub struct FoldEntries {
    /// Serialized `Vec<Entry>` containing subscribed entries from one log page in sequence order.
    pub entries: Bytes,
}

/// Resumes a suspended fold with the artifact payloads fetched by [`ViewRunner`].
#[derive(Debug, Clone, Bound)]
#[kind(name = "bloomery.reactor.resume_artifacts")]
pub struct ResumeArtifacts {
    /// Artifact payloads in the exact order requested by [`WorkerFold::Read`], `None` when absent or mismatched.
    pub artifacts: Vec<Option<Bytes>>,
}

/// Outcome of [`FoldEntries`] or [`ResumeArtifacts`] on a [`ViewWorker`].
#[derive(Debug, Clone, Bound)]
#[kind(name = "bloomery.reactor.worker_fold")]
pub enum WorkerFold {
    /// The fold finished cleanly and the instance remains live.
    Done,
    /// The fold suspended waiting on the listed artifact references from the journal.
    Read(Vec<ErasedRef>),
    /// The view halted or faulted; the instance was dropped and the worker closed itself.
    Fault { reason: ViewFaultReason, entry: Seq, detail: Utf8 },
    /// Interrupted by [`ViewRunner`] before completing; the instance was dropped and the worker closed itself.
    Cancelled,
}

/// Runs a bounded batch of queued queries against the live view instance in one blocking turn.
#[derive(Debug, Clone, Bound)]
#[kind(name = "bloomery.reactor.query_batch")]
pub struct QueryBatch {
    /// Query payloads in caller arrival order.
    pub queries: Vec<Bytes>,
}

/// Terminal status of a [`QueryBatch`] after the answered prefix `replies`.
#[derive(Debug, Clone, Bound)]
#[kind(name = "bloomery.reactor.worker_query_outcome")]
pub enum WorkerQueryOutcome {
    /// Every query in the batch ran and the instance remains live.
    Complete,
    /// The query at index `replies.len()` halted the module; the instance was dropped and the worker closed itself.
    Fault { reason: ViewFaultReason, detail: Utf8 },
    /// Interrupted by [`ViewRunner`] mid-batch; the instance was dropped and the worker closed itself.
    Cancelled,
}

/// Outcome of [`QueryBatch`] on a [`ViewWorker`].
#[derive(Debug, Clone, Bound)]
#[kind(name = "bloomery.reactor.worker_queried")]
pub struct WorkerQueried {
    /// Answers for the prefix of queries that finished before any halt or cancellation.
    pub replies: Vec<ViewQueried>,
    /// Whether the full batch completed, halted on the next query, or was cancelled.
    pub outcome: WorkerQueryOutcome,
}

/// Captures a snapshot of the live view instance on the blocking crew.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.reactor.take_snapshot")]
pub struct TakeSnapshot {
    /// Maximum allowed snapshot size in bytes.
    pub most_bytes: u64,
}

/// Outcome of [`TakeSnapshot`] on a [`ViewWorker`].
#[derive(Debug, Clone, Bound)]
#[kind(name = "bloomery.reactor.worker_snapshot")]
pub enum WorkerSnapshot {
    /// Snapshot captured and buffered into a blob within `most_bytes`.
    Snapshot { bytes: Bytes },
    /// Snapshot exceeded `most_bytes` and was skipped without allocating a blob.
    Oversized { size_bytes: u64 },
    /// Snapshot fit within `most_bytes` but could not be buffered into a blob.
    Unbuffered,
    /// The view exports no snapshot entry point.
    Unavailable,
    /// Snapshotting halted the module; the instance was dropped and the worker closed itself.
    Fault { reason: ViewFaultReason, detail: Utf8 },
    /// Interrupted by [`ViewRunner`] mid-snapshot; the instance was dropped and the worker closed itself.
    Cancelled,
}

/// Tells a [`ViewWorker`] to drop its resource handles and close cleanly.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.reactor.close_view")]
pub struct CloseView;

/// Resource lifecycle state owned by [`ViewWorker`].
#[derive(Bound)]
enum WorkerState {
    /// Holding compiled bundle code until [`OpenView`] instantiates it off the step barrier.
    Opening { code: Handle<ViewBundleCode> },
    /// Holding the instantiated view across steady-state folds, queries, and snapshots.
    Live { instance: Handle<ViewInstance> },
    /// Released after halt, cancellation, or [`CloseView`].
    Closed,
}

/// Private `#[actor(blocking)]` child of [`ViewRunner`] that owns one view version's [`ViewInstance`] and executes
/// every WebAssembly boundary call off the step barrier (ADR-0065, ADR-0072).
///
/// [`ViewRunner`] keeps at most one request in flight to each `ViewWorker` at any time, so its blocking inbox depth
/// never exceeds 1 and external query bursts can never drop or starve control traffic.
#[derive(Bound)]
#[kind(name = "bloomery.reactor.view_worker")]
pub struct ViewWorker {
    name: ViewName,
    fuel_per_call: u64,
    memory_limit_bytes: u64,
    most_fault_detail_bytes: u32,
    state: WorkerState,
}

#[actor(blocking, parent = ViewRunner, key = u64)]
impl ViewWorker {
    /// Takes ownership of the compiled bundle handle without touching WebAssembly on the spawn step.
    fn begin(config: ViewWorkerConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        let code = turn.take(config.code)?;

        Ok(Self {
            name: config.name,
            fuel_per_call: config.fuel_per_call,
            memory_limit_bytes: config.memory_limit_bytes,
            most_fault_detail_bytes: config.most_fault_detail_bytes,
            state: WorkerState::Opening { code },
        })
    }

    #[request]
    fn open_view(
        &mut self,
        OpenView { snapshot }: OpenView,
        turn: &mut BlockingTurn<'_, Self, Parent>,
    ) -> Result<WorkerOpened, Fault> {
        let WorkerState::Opening { code } = mem::replace(&mut self.state, WorkerState::Closed) else {
            let detail = put_detail(&text!("view worker was already opened"), self.most_fault_detail_bytes, turn)?;
            turn.close();
            return Ok(WorkerOpened::Fault { reason: ViewFaultReason::Failed, detail });
        };

        let Some(snapshot_bytes) = snapshot else {
            return self.open_fresh_code(code, turn);
        };

        let cancel = turn.cancel_hook();
        let opened = turn.resource(&code)?.open(self.name, self.limits(), cancel);
        if turn.is_cancelled() {
            drop_opened(opened, turn)?;
            let _ = turn.give(code)?;
            turn.close();
            return Ok(WorkerOpened::Cancelled);
        }

        let mut instance = match opened {
            OpenedView::Ready(instance) => turn.keep(instance)?,
            OpenedView::Fault { reason, detail } => {
                let _ = turn.give(code)?;
                let detail = put_detail(&detail, self.most_fault_detail_bytes, turn)?;
                turn.close();
                return Ok(WorkerOpened::Fault { reason, detail });
            }
        };

        let restored = {
            let bytes = turn.read(&snapshot_bytes).to_vec();
            let cancel = turn.cancel_hook();
            turn.open(&mut instance)?.restore(&bytes, cancel)
        };
        if turn.is_cancelled() {
            let _ = turn.give(instance)?;
            let _ = turn.give(code)?;
            turn.close();
            return Ok(WorkerOpened::Cancelled);
        }

        match restored {
            Ok(()) => {
                let _ = turn.give(code)?;
                self.state = WorkerState::Live { instance };
                Ok(WorkerOpened::Restored)
            }
            Err(error) => {
                // Drop the tainted instance immediately and open a clean instance from `code` at `Seq::ZERO`.
                let _ = turn.give(instance)?;
                let cancel = turn.cancel_hook();
                let fresh = turn.resource(&code)?.open(self.name, self.limits(), cancel);
                let _ = turn.give(code)?;
                if turn.is_cancelled() {
                    drop_opened(fresh, turn)?;
                    turn.close();
                    return Ok(WorkerOpened::Cancelled);
                }
                match fresh {
                    OpenedView::Ready(clean) => {
                        let clean = turn.keep(clean)?;
                        self.state = WorkerState::Live { instance: clean };
                        let detail = put_detail(&text!("{error}"), self.most_fault_detail_bytes, turn)?;
                        Ok(WorkerOpened::FreshAfterRestoreFailed { detail })
                    }
                    OpenedView::Fault { reason, detail } => {
                        let detail = put_detail(&detail, self.most_fault_detail_bytes, turn)?;
                        turn.close();
                        Ok(WorkerOpened::Fault { reason, detail })
                    }
                }
            }
        }
    }

    #[request]
    fn fold_entries(
        &mut self,
        FoldEntries { entries }: FoldEntries,
        turn: &mut BlockingTurn<'_, Self, Parent>,
    ) -> Result<WorkerFold, Fault> {
        let WorkerState::Live { mut instance } = mem::replace(&mut self.state, WorkerState::Closed) else {
            let detail = put_detail(&text!("view worker is not live"), self.most_fault_detail_bytes, turn)?;
            turn.close();
            return Ok(WorkerFold::Fault { reason: ViewFaultReason::Failed, entry: Seq::ZERO, detail });
        };

        let Ok(entries) = unpack::<Vec<Entry>>(turn.read(&entries)) else {
            let _ = turn.give(instance)?;
            let detail = put_detail(&text!("the log page could not be decoded"), self.most_fault_detail_bytes, turn)?;
            turn.close();
            return Ok(WorkerFold::Fault { reason: ViewFaultReason::Failed, entry: Seq::ZERO, detail });
        };
        let cancel = turn.cancel_hook();
        let folded = turn.open(&mut instance)?.fold_batch(entries, cancel);
        self.finish_fold_step(instance, folded, turn)
    }

    #[request]
    fn resume_artifacts(
        &mut self,
        ResumeArtifacts { artifacts }: ResumeArtifacts,
        turn: &mut BlockingTurn<'_, Self, Parent>,
    ) -> Result<WorkerFold, Fault> {
        let WorkerState::Live { mut instance } = mem::replace(&mut self.state, WorkerState::Closed) else {
            let detail = put_detail(&text!("view worker is not live"), self.most_fault_detail_bytes, turn)?;
            turn.close();
            return Ok(WorkerFold::Fault { reason: ViewFaultReason::Failed, entry: Seq::ZERO, detail });
        };

        let payloads = artifacts.into_iter().map(|slot| slot.map(|bytes| turn.read(&bytes).to_vec())).collect();
        let cancel = turn.cancel_hook();
        let folded = turn.open(&mut instance)?.resume(ViewFoldResume::Artifacts(payloads), cancel);
        self.finish_fold_step(instance, folded, turn)
    }

    #[request]
    fn query_batch(
        &mut self,
        QueryBatch { queries }: QueryBatch,
        turn: &mut BlockingTurn<'_, Self, Parent>,
    ) -> Result<WorkerQueried, Fault> {
        let WorkerState::Live { mut instance } = mem::replace(&mut self.state, WorkerState::Closed) else {
            let detail = put_detail(&text!("view worker is not live"), self.most_fault_detail_bytes, turn)?;
            turn.close();
            return Ok(WorkerQueried {
                replies: Vec::new(),
                outcome: WorkerQueryOutcome::Fault { reason: ViewFaultReason::Failed, detail },
            });
        };

        let most = usize::try_from(self.most_fault_detail_bytes).unwrap_or(usize::MAX);
        let mut replies = Vec::with_capacity(queries.len());
        for query in queries {
            let query_bytes = turn.read(&query).to_vec();
            let cancel = turn.cancel_hook();
            let reply = turn.open(&mut instance)?.query(&query_bytes, cancel);
            if turn.is_cancelled() {
                let _ = turn.give(instance)?;
                turn.close();
                return Ok(WorkerQueried { replies, outcome: WorkerQueryOutcome::Cancelled });
            }
            match reply {
                LiveQuery::Reply(ViewQueryReply::Answer { kind_key, kind_id, payload }) => {
                    let queried = turn.put(payload).map_or(ViewQueried::Faulted, |payload| ViewQueried::Answer {
                        kind_key,
                        kind_id,
                        payload,
                    });
                    replies.push(queried);
                }
                LiveQuery::Reply(ViewQueryReply::Fault(detail)) => {
                    let kept = cut(detail, most);
                    let queried =
                        put_text(&kept, turn).map_or(ViewQueried::Faulted, |detail| ViewQueried::Fault { detail });
                    replies.push(queried);
                }
                LiveQuery::Fault { reason, detail } => {
                    let _ = turn.give(instance)?;
                    let detail = put_detail(&detail, self.most_fault_detail_bytes, turn)?;
                    turn.close();
                    return Ok(WorkerQueried { replies, outcome: WorkerQueryOutcome::Fault { reason, detail } });
                }
            }
        }

        self.state = WorkerState::Live { instance };
        Ok(WorkerQueried { replies, outcome: WorkerQueryOutcome::Complete })
    }

    #[request]
    fn take_snapshot(
        &mut self,
        TakeSnapshot { most_bytes }: TakeSnapshot,
        turn: &mut BlockingTurn<'_, Self, Parent>,
    ) -> Result<WorkerSnapshot, Fault> {
        let WorkerState::Live { mut instance } = mem::replace(&mut self.state, WorkerState::Closed) else {
            let detail = put_detail(&text!("view worker is not live"), self.most_fault_detail_bytes, turn)?;
            turn.close();
            return Ok(WorkerSnapshot::Fault { reason: ViewFaultReason::Failed, detail });
        };

        let cancel = turn.cancel_hook();
        let captured = turn.open(&mut instance)?.snapshot(cancel);
        if turn.is_cancelled() {
            let _ = turn.give(instance)?;
            turn.close();
            return Ok(WorkerSnapshot::Cancelled);
        }

        match captured {
            LiveSnapshot::Snapshot(bytes) => {
                self.state = WorkerState::Live { instance };
                let size_bytes = u64::try_from(bytes.len()).unwrap_or(u64::MAX);
                if size_bytes > most_bytes {
                    return Ok(WorkerSnapshot::Oversized { size_bytes });
                }
                let reply =
                    turn.put(bytes).map_or(WorkerSnapshot::Unbuffered, |bytes| WorkerSnapshot::Snapshot { bytes });
                Ok(reply)
            }
            LiveSnapshot::Unavailable => {
                self.state = WorkerState::Live { instance };
                Ok(WorkerSnapshot::Unavailable)
            }
            LiveSnapshot::Fault { reason, detail } => {
                let _ = turn.give(instance)?;
                let detail = put_detail(&detail, self.most_fault_detail_bytes, turn)?;
                turn.close();
                Ok(WorkerSnapshot::Fault { reason, detail })
            }
        }
    }

    #[tell]
    fn close_view(&mut self, CloseView: CloseView, turn: &mut BlockingTurn<'_, Self, Parent>) -> Result<(), Fault> {
        match mem::replace(&mut self.state, WorkerState::Closed) {
            WorkerState::Opening { code } => {
                let _ = turn.give(code)?;
            }
            WorkerState::Live { instance } => {
                let _ = turn.give(instance)?;
            }
            WorkerState::Closed => {}
        }
        turn.close();

        Ok(())
    }
}

impl ViewWorker {
    /// Builds [`ViewLimits`] from the worker's configured fuel and linear memory bounds.
    fn limits(&self) -> ViewLimits {
        ViewLimits {
            fuel_per_call: self.fuel_per_call,
            memory_limit_bytes: usize::try_from(self.memory_limit_bytes).unwrap_or(usize::MAX),
        }
    }

    /// Opens a fresh instance from `code` without snapshot restoration.
    fn open_fresh_code(
        &mut self,
        code: Handle<ViewBundleCode>,
        turn: &mut BlockingTurn<'_, Self, Parent>,
    ) -> Result<WorkerOpened, Fault> {
        let cancel = turn.cancel_hook();
        let opened = turn.resource(&code)?.open(self.name, self.limits(), cancel);
        let _ = turn.give(code)?;
        if turn.is_cancelled() {
            drop_opened(opened, turn)?;
            turn.close();
            return Ok(WorkerOpened::Cancelled);
        }

        match opened {
            OpenedView::Ready(instance) => {
                let instance = turn.keep(instance)?;
                self.state = WorkerState::Live { instance };
                Ok(WorkerOpened::Ready)
            }
            OpenedView::Fault { reason, detail } => {
                let detail = put_detail(&detail, self.most_fault_detail_bytes, turn)?;
                turn.close();
                Ok(WorkerOpened::Fault { reason, detail })
            }
        }
    }

    /// Resolves a fold or artifact resumption step, continuing inline over any empty read rounds.
    fn finish_fold_step(
        &mut self,
        mut instance: Handle<ViewInstance>,
        mut folded: LiveFold,
        turn: &mut BlockingTurn<'_, Self, Parent>,
    ) -> Result<WorkerFold, Fault> {
        loop {
            if turn.is_cancelled() {
                let _ = turn.give(instance)?;
                turn.close();
                return Ok(WorkerFold::Cancelled);
            }
            match folded {
                LiveFold::Done => {
                    self.state = WorkerState::Live { instance };
                    return Ok(WorkerFold::Done);
                }
                LiveFold::Read(targets) if targets.is_empty() => {
                    let cancel = turn.cancel_hook();
                    folded = turn.open(&mut instance)?.resume(ViewFoldResume::Artifacts(Vec::new()), cancel);
                }
                LiveFold::Read(targets) => {
                    self.state = WorkerState::Live { instance };
                    return Ok(WorkerFold::Read(targets));
                }
                LiveFold::Fault { reason, entry, detail } => {
                    let _ = turn.give(instance)?;
                    let detail = put_detail(&detail, self.most_fault_detail_bytes, turn)?;
                    turn.close();
                    return Ok(WorkerFold::Fault { reason, entry, detail });
                }
            }
        }
    }
}

/// Drops a freshly opened `ViewInstance` when a turn is cancelled before storing it.
fn drop_opened(opened: OpenedView, turn: &mut BlockingTurn<'_, ViewWorker, Parent>) -> Result<(), Fault> {
    if let OpenedView::Ready(instance) = opened {
        let kept = turn.keep(instance)?;
        let _ = turn.give(kept)?;
    }

    Ok(())
}

/// Truncates `detail` to `most_fault_detail_bytes` and stores it in a [`Utf8`] blob.
fn put_detail(
    detail: &Str,
    most_fault_detail_bytes: u32,
    turn: &mut BlockingTurn<'_, ViewWorker, Parent>,
) -> Result<Utf8, Fault> {
    let most = usize::try_from(most_fault_detail_bytes).unwrap_or(usize::MAX);
    let kept = cut(detail.clone(), most);
    put_text(&kept, turn).map_err(|_| Fault::new(&Unput).unwrap_or_else(Into::into))
}
