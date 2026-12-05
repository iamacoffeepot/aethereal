//! The host's executors, where views' and reactors' modules are compiled and run: services the host serves their jobs
//! (ADR-0034, ADR-0065, §6).
//!
//! A view's instance and a fold suspended between its steps are owned as resources by the view's runner and stepped on
//! the compute runner. A reactor bundle is compiled once on the compute runner into a shareable [`ReactorBundleCode`]
//! resource, and each reaction runs as its own child actor directly on the engine's worker threads, owning its
//! isolated store as a [`SuspendedReaction`] resource between reads and queries.

use crate::{
    ReactorFaultReason, ReactorResume, ReactorStart, ReactorStep, ViewFaultReason, ViewFoldResume, ViewName,
    ViewQueryCall, ViewQueryReply,
};
use aethereal_actor::Resource;
use aethereal_data::Digest;
use aethereal_journal::{Batch, Entry, ErasedRef, Seq};
use aethereal_program::FaultError;
use alloc::boxed::Box;
use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::{fmt, mem};

/// What a view's fold of a batch, or its resumption, came to, as its executor's instance answers it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LiveFold {
    /// The fold waits for these artifacts, read in one round: resume it with their plain bytes, in this order.
    Read(Vec<ErasedRef>),
    /// Every entry of the batch is folded.
    Done,
    /// The fold failed at the entry `entry`: the view folds and answers nothing more.
    Fault {
        /// Why.
        reason: ViewFaultReason,
        /// The entry it failed at.
        entry: Seq,
        /// What failed.
        detail: String,
    },
}

/// What a view's query came to, as its executor's instance answers it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LiveQuery {
    /// The view's reply: its answer, or its own refusal of the query, after which it is as sound as before.
    Reply(ViewQueryReply),
    /// The call halted in its module: trapped, out of fuel, or out of memory. Its state may be half-changed, so the
    /// view folds and answers nothing more.
    Fault {
        /// Why.
        reason: ViewFaultReason,
        /// What failed.
        detail: String,
    },
}

/// A view's state as its executor keeps it, in a store of its own: the one value behind both [`ViewInstance`] and
/// [`SuspendedViewFold`], which say which of its calls may be made (ADR-0065).
pub trait LiveView: Send + 'static {
    /// Folds the entries `entries`, those of the kinds the view subscribes to, in order.
    fn fold_batch(&mut self, entries: Vec<Entry>) -> LiveFold;

    /// Resumes the fold suspended at its read with `input`, the read's answer.
    fn resume(&mut self, input: ViewFoldResume) -> LiveFold;

    /// Answers the query whose bare bytes are `query`.
    fn query(&mut self, query: &[u8]) -> LiveQuery;

    /// The view's state as bytes it restores from, when it keeps snapshots.
    fn snapshot(&mut self) -> Option<Vec<u8>>;

    /// Restores the view's state from `bytes`, a snapshot it made.
    ///
    /// # Errors
    ///
    /// Why it was not restored.
    fn restore(&mut self, bytes: &[u8]) -> Result<(), FaultError>;
}

/// A view's instance, owned as a resource, between its folds: it folds a batch, answers queries, and snapshots and
/// restores its state (ADR-0065). Let go anywhere, by its runner or with a job that does not hand it back, it is
/// dropped, and with it its store.
pub struct ViewInstance(Box<dyn LiveView>);

impl ViewInstance {
    /// The instance `view` is.
    pub fn new(view: impl LiveView) -> Self {
        Self(Box::new(view))
    }

    /// Folds the entries `entries`, and answers with what that came to: the instance again once it is done, or the
    /// fold suspended at its read, which owns the view until it is resumed.
    #[must_use]
    pub fn fold_batch(mut self, entries: Vec<Entry>) -> ViewFolded {
        let fold = self.0.fold_batch(entries);

        ViewFolded::of(self.0, fold)
    }

    /// Answers the query whose bare bytes are `query`: a [`LiveQuery::Fault`] leaves the instance unfit to call again,
    /// so it is dropped rather than queried or folded on.
    pub fn query(&mut self, query: &[u8]) -> LiveQuery {
        self.0.query(query)
    }

    /// The view's state as bytes it restores from, when it keeps snapshots.
    pub fn snapshot(&mut self) -> Option<Vec<u8>> {
        self.0.snapshot()
    }

    /// Restores the view's state from `bytes`, a snapshot it made.
    ///
    /// # Errors
    ///
    /// Why it was not restored.
    pub fn restore(&mut self, bytes: &[u8]) -> Result<(), FaultError> {
        self.0.restore(bytes)
    }
}

impl Resource for ViewInstance {}

impl fmt::Debug for ViewInstance {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ViewInstance")
    }
}

/// A view's fold suspended at a read, owned as a resource: it owns the view, part-way through its batch, until it is
/// resumed with the read's answer, so nothing queries state no fold finished (ADR-0010, ADR-0065).
pub struct SuspendedViewFold(Box<dyn LiveView>);

impl SuspendedViewFold {
    /// Resumes the fold with `input`, the answer to its read, and answers with what that came to.
    #[must_use]
    pub fn resume(mut self, input: ViewFoldResume) -> ViewFolded {
        let fold = self.0.resume(input);

        ViewFolded::of(self.0, fold)
    }
}

impl Resource for SuspendedViewFold {}

impl fmt::Debug for SuspendedViewFold {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SuspendedViewFold")
    }
}

/// What a fold of a batch, or its resumption, came to (ADR-0065).
#[derive(Debug)]
pub enum ViewFolded {
    /// Every entry of the batch is folded: the instance, to fold or query again.
    Done(ViewInstance),
    /// The fold waits for these artifacts.
    NeedRead {
        /// The fold, suspended, owning the view.
        fold: SuspendedViewFold,
        /// The artifacts it reads.
        targets: Vec<ErasedRef>,
    },
    /// The fold failed at `entry`. The view, whose state is no longer the fold of its entries, is dropped with it.
    Fault {
        /// Why.
        reason: ViewFaultReason,
        /// The entry it failed at.
        entry: Seq,
        /// What failed.
        detail: String,
    },
}

impl ViewFolded {
    /// What `fold` makes of the view `view` it came from.
    fn of(view: Box<dyn LiveView>, fold: LiveFold) -> Self {
        match fold {
            LiveFold::Read(targets) => Self::NeedRead { fold: SuspendedViewFold(view), targets },
            LiveFold::Done => Self::Done(ViewInstance(view)),
            LiveFold::Fault { reason, entry, detail } => Self::Fault { reason, entry, detail },
        }
    }
}

/// What a view may use: the fuel each call burns, and the memory its module may grow to (ADR-0065).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ViewLimits {
    /// The fuel each call is given: a fold of a batch with its resumptions, or a round of queries.
    pub fuel_per_call: u64,
    /// The most bytes the view's linear memory grows to.
    pub memory_limit_bytes: usize,
}

/// What opening a view came to (ADR-0065).
#[derive(Debug)]
pub enum OpenedView {
    /// The view, as it begins, folded through nothing.
    Ready(ViewInstance),
    /// It was not opened.
    Fault {
        /// Why.
        reason: ViewFaultReason,
        /// What failed.
        detail: String,
    },
}

/// The host's executor of views, where a view bundle's `.wasm` is compiled and each view opened in a store of its own,
/// with no import, within its [`ViewLimits`] (ADR-0065): natively, a WebAssembly runtime. A host serves it into the
/// services its runners hand every job (ADR-0034); one that serves none opens no view.
///
/// It is called from jobs on the compute runner, never from a step. A view it opens it answers as a [`ViewInstance`],
/// which the view's runner owns from then on.
pub trait ViewExecutor: Send + Sync + 'static {
    /// Opens the view `name` of the bundle `bundle_wasm`, whose digest is `bundle_digest`, within `limits`. The
    /// executor may keep what it compiles of the bundle by its digest.
    fn open(&self, bundle_digest: Digest, bundle_wasm: &[u8], name: ViewName, limits: ViewLimits) -> OpenedView;
}

/// A reaction suspended between its steps, as its executor left it: resumed once, with the answer to the step it
/// yielded, it answers with its next (ADR-0065).
pub trait SuspendedReactor: Send + 'static {
    /// Resumes the reaction with `input`, the answer to the step it yielded last, and answers with its next step.
    fn resume(self: Box<Self>, input: &ReactorResume) -> ReactorExecutionStep;
}

/// What an in-place resumption of a [`SuspendedReaction`] came to.
#[derive(Debug)]
pub enum InPlaceReactionStep {
    /// The reaction finished with what it staged and emitted in `batch`: it is over, its store dropped.
    Done {
        /// What it staged and emitted.
        batch: Batch,
    },
    /// The reaction failed: it is over, its store dropped.
    Fault {
        /// Why.
        reason: ReactorFaultReason,
        /// What failed.
        detail: String,
    },
    /// The reaction waits: its store stays inside the [`SuspendedReaction`] until resumed or dropped.
    Suspended {
        /// What for.
        need: ReactorNeed,
    },
}

/// Whether a [`SuspendedReaction`] still holds its live store or has already finished.
enum Stored {
    Live(Box<dyn SuspendedReactor>),
    Finished,
}

/// A reaction suspended between its steps, owned as a resource (ADR-0010, ADR-0065): its child actor holds it, with no
/// thread held, between reads and queries, and resumes it directly in place on its worker thread. Let go anywhere, it
/// is dropped, and with it all the reaction holds.
pub struct SuspendedReaction(Stored);

impl SuspendedReaction {
    /// The reaction `inner` is.
    pub fn new(inner: impl SuspendedReactor) -> Self {
        Self(Stored::Live(Box::new(inner)))
    }

    /// Resumes the reaction with `input`, the answer to the step it yielded last, and answers with its next step.
    #[must_use]
    pub fn resume(self, input: &ReactorResume) -> ReactorExecutionStep {
        match self.0 {
            Stored::Live(inner) => inner.resume(input),
            Stored::Finished => ReactorExecutionStep::Fault {
                reason: ReactorFaultReason::Failed,
                detail: String::from("the reaction was resumed after it finished"),
            },
        }
    }

    /// Resumes the reaction in place with `input`: when it yields again, its updated store stays inside `self`; when it
    /// finishes or fails, the inner store is dropped immediately before returning.
    #[must_use]
    pub fn resume_in_place(&mut self, input: &ReactorResume) -> InPlaceReactionStep {
        let Stored::Live(inner) = mem::replace(&mut self.0, Stored::Finished) else {
            return InPlaceReactionStep::Fault {
                reason: ReactorFaultReason::Failed,
                detail: String::from("the reaction was resumed after it finished"),
            };
        };
        match inner.resume(input) {
            ReactorExecutionStep::Done { batch } => InPlaceReactionStep::Done { batch },
            ReactorExecutionStep::Fault { reason, detail } => InPlaceReactionStep::Fault { reason, detail },
            ReactorExecutionStep::Suspended { need, run } => {
                self.0 = run.0;
                InPlaceReactionStep::Suspended { need }
            }
        }
    }
}

impl Resource for SuspendedReaction {}

impl fmt::Debug for SuspendedReaction {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SuspendedReaction")
    }
}

/// What a suspended reaction waits for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReactorNeed {
    /// These artifacts, read in one round: resumed with their plain bytes, in this order.
    Read(Vec<ErasedRef>),
    /// The answers to these queries of views, asked in one round: resumed with each answer, in this order.
    Query(Vec<ViewQueryCall>),
}

/// What a step of a reaction came to (ADR-0065).
#[derive(Debug)]
pub enum ReactorExecutionStep {
    /// The reaction finished with what it staged and emitted in `batch`: it is over.
    Done {
        /// What it staged and emitted.
        batch: Batch,
    },
    /// The reaction failed: it is over.
    Fault {
        /// Why.
        reason: ReactorFaultReason,
        /// What failed.
        detail: String,
    },
    /// The reaction waits.
    Suspended {
        /// What for.
        need: ReactorNeed,
        /// The reaction, suspended.
        run: SuspendedReaction,
    },
}

impl ReactorExecutionStep {
    /// The step a reaction's guest yielded, `step`, its reaction suspended as `run` when it waits: what an executor
    /// that runs a module built with this crate answers with once it has read the step back.
    pub fn of_guest(step: ReactorStep, run: impl FnOnce() -> SuspendedReaction) -> Self {
        match step {
            ReactorStep::Read(targets) => Self::Suspended { need: ReactorNeed::Read(targets), run: run() },
            ReactorStep::Query(calls) => Self::Suspended { need: ReactorNeed::Query(calls), run: run() },
            ReactorStep::Done { batch } => Self::Done { batch },
            ReactorStep::Fault(detail) => Self::Fault { reason: ReactorFaultReason::Failed, detail },
        }
    }
}

/// What one reaction may use: the fuel it burns, and the memory its module may grow to (ADR-0065).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReactionLimits {
    /// The fuel the reaction is given, across all its steps.
    pub fuel_per_reaction: u64,
    /// The most bytes the reaction's linear memory grows to.
    pub memory_limit_bytes: usize,
}

/// A compiled reactor bundle, ready to instantiate isolated reactions directly on actor worker threads (ADR-0065).
pub trait CompiledReactorBundle: Send + Sync + 'static {
    /// Starts the reaction `request` asks for in an isolated store within `limits`, and answers with its first step.
    fn start(&self, request: ReactorStart, limits: ReactionLimits) -> ReactorExecutionStep;
}

/// A shareable handle to a compiled reactor bundle, owned as an actor [`Resource`] (ADR-0010, ADR-0065): compiled once
/// on the compute runner, cached by the root, and shared cheaply into each spawned reaction child actor.
#[derive(Clone)]
pub struct ReactorBundleCode(Arc<dyn CompiledReactorBundle>);

impl ReactorBundleCode {
    /// Wraps `bundle` as a shareable resource.
    pub fn new(bundle: impl CompiledReactorBundle) -> Self {
        Self(Arc::new(bundle))
    }

    /// Starts the reaction `request` asks for in an isolated store within `limits`, and answers with its first step.
    #[must_use]
    pub fn start(&self, request: ReactorStart, limits: ReactionLimits) -> ReactorExecutionStep {
        self.0.start(request, limits)
    }
}

impl Resource for ReactorBundleCode {}

impl fmt::Debug for ReactorBundleCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ReactorBundleCode")
    }
}

/// The host's executor of reactors, where a reactor bundle's `.wasm` is compiled once on the compute runner into a
/// shareable [`ReactorBundleCode`], which each reaction actor instantiates in a store of its own within its
/// [`ReactionLimits`] (ADR-0065): natively, a WebAssembly runtime. A host serves it into the services its runners hand
/// every job (ADR-0034); one that serves none compiles no reactor bundle.
pub trait ReactorExecutor: Send + Sync + 'static {
    /// Compiles the reactor bundle `bundle_wasm`, whose digest is `bundle_digest`, returning a shareable
    /// [`ReactorBundleCode`]. The executor may keep what it compiles of the bundle by its digest.
    ///
    /// # Errors
    ///
    /// Why the bundle could not be compiled.
    fn compile(&self, bundle_digest: Digest, bundle_wasm: &[u8]) -> Result<ReactorBundleCode, String>;
}
