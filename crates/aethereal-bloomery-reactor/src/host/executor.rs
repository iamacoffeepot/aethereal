//! The host's executors, where views' and reactors' modules are compiled and run: resources the host hands the
//! reactors' root as it begins (ADR-0010, ADR-0065, §6, ADR-0072).
//!
//! Each view bundle compiles once on a [`ViewBundleCompiler`](crate::ViewBundleCompiler) into a shareable
//! [`ViewBundleCode`] resource, which its [`ViewRunner`](crate::ViewRunner) opens into a [`ViewInstance`] and steps
//! (folds and queries) directly in place on its worker thread. Each reactor bundle compiles once on a
//! [`ReactorBundleCompiler`](crate::ReactorBundleCompiler) into a shareable [`ReactorBundleCode`] resource, and each
//! reaction runs as its own child actor
//! directly on the engine's worker threads, owning its isolated store as a [`SuspendedReaction`] resource between reads
//! and queries.

use crate::{
    ReactorFaultReason, ReactorResume, ReactorStart, ReactorStep, ViewFaultReason, ViewFoldResume, ViewFoldStep,
    ViewName, ViewQueryCall, ViewQueryReply,
};
use aethereal_actor::{Cancels, Resource};
use aethereal_bloomery_journal::{Batch, Entry, ErasedRef, Seq};
use aethereal_bloomery_program::FaultError;
use aethereal_data::{Digest, KindId, Str, text};
use alloc::boxed::Box;
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::{fmt, mem};

/// What a view's fold of a batch, or its resumption, came to, as its executor's instance answers it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LiveFold {
    /// The fold waits for these artifacts, read in one round: resume it with their plain bytes, in this order.
    Read(Vec<ErasedRef>),
    /// The fold waits for the stored schema of `KindId`: resume it with [`ViewFoldResume::Schema`].
    ReadSchema(KindId),
    /// Every entry of the batch is folded.
    Done,
    /// The fold failed at the entry `entry`: the view folds and answers nothing more.
    Fault {
        /// Why.
        reason: ViewFaultReason,
        /// The entry it failed at.
        entry: Seq,
        /// What failed.
        detail: Str,
    },
}

impl LiveFold {
    /// The step a view's guest yielded, `step`: what an executor that runs a module built with this crate answers with
    /// once it has read the step back. A view's own failure, as its [`FaultError`] says it, is
    /// [`ViewFaultReason::Failed`].
    #[must_use]
    pub fn of_guest(step: ViewFoldStep) -> Self {
        match step {
            ViewFoldStep::Read(targets) => Self::Read(targets),
            ViewFoldStep::ReadSchema(kind_id) => Self::ReadSchema(kind_id),
            ViewFoldStep::Done => Self::Done,
            ViewFoldStep::Fault { entry, detail } => Self::Fault { reason: ViewFaultReason::Failed, entry, detail },
        }
    }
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
        detail: Str,
    },
}

/// What capturing a view's snapshot came to, as its executor's instance answers it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LiveSnapshot {
    /// The view's materialized state as opaque bytes it can restore from later.
    Snapshot(Vec<u8>),
    /// The view does not keep snapshots (or is not at rest): the instance stays healthy.
    Unavailable,
    /// The call halted in its module: trapped, out of fuel, or out of memory. Its state may be half-changed, so the
    /// view folds and answers nothing more.
    Fault {
        /// Why.
        reason: ViewFaultReason,
        /// What failed.
        detail: Str,
    },
}

/// A view's state as its executor keeps it, in a store of its own (ADR-0065).
pub trait LiveView: Send + 'static {
    /// Folds the entries `entries`, those of the kinds the view subscribes to, in order.
    fn fold_batch(&mut self, entries: Vec<Entry>, cancel: &dyn Cancels) -> LiveFold;

    /// Resumes the fold suspended at its read with `input`, the read's answer.
    fn resume(&mut self, input: ViewFoldResume, cancel: &dyn Cancels) -> LiveFold;

    /// Answers the query whose bare bytes are `query`.
    fn query(&mut self, query: &[u8], cancel: &dyn Cancels) -> LiveQuery;

    /// Captures the view's materialized state as bytes it can restore from later, when it keeps snapshots.
    fn snapshot(&mut self, cancel: &dyn Cancels) -> LiveSnapshot;

    /// Restores the view's state from `bytes`, a snapshot it made.
    ///
    /// # Errors
    ///
    /// Why it was not restored.
    fn restore(&mut self, bytes: &[u8], cancel: &dyn Cancels) -> Result<(), FaultError>;
}

/// A view's instance, owned as a resource by its private blocking [`ViewWorker`](crate::ViewWorker): it folds batches,
/// resumes reads, answers queries, and snapshots and restores its state off the step barrier (ADR-0010, ADR-0065,
/// ADR-0072). Let go anywhere, it is dropped, and with it its store.
pub struct ViewInstance(Box<dyn LiveView>);

impl ViewInstance {
    /// The instance `view` is.
    pub fn new(view: impl LiveView) -> Self {
        Self(Box::new(view))
    }

    /// Folds the entries `entries` in place: a [`LiveFold::Fault`] leaves the instance unfit to call again, so its
    /// runner drops it immediately.
    #[must_use]
    pub fn fold_batch(&mut self, entries: Vec<Entry>, cancel: &dyn Cancels) -> LiveFold {
        self.0.fold_batch(entries, cancel)
    }

    /// Resumes a fold suspended at a read in place with `input`: a [`LiveFold::Fault`] leaves the instance unfit to
    /// call again, so its runner drops it immediately.
    #[must_use]
    pub fn resume(&mut self, input: ViewFoldResume, cancel: &dyn Cancels) -> LiveFold {
        self.0.resume(input, cancel)
    }

    /// Answers the query whose bare bytes are `query`: a [`LiveQuery::Fault`] leaves the instance unfit to call again,
    /// so its runner drops it immediately.
    pub fn query(&mut self, query: &[u8], cancel: &dyn Cancels) -> LiveQuery {
        self.0.query(query, cancel)
    }

    /// Captures the view's materialized state as bytes it can restore from later: a [`LiveSnapshot::Fault`] leaves
    /// the instance unfit to call again, so its runner drops it immediately.
    #[must_use]
    pub fn snapshot(&mut self, cancel: &dyn Cancels) -> LiveSnapshot {
        self.0.snapshot(cancel)
    }

    /// Restores the view's state from `bytes`, a snapshot it made.
    ///
    /// # Errors
    ///
    /// Why it was not restored.
    pub fn restore(&mut self, bytes: &[u8], cancel: &dyn Cancels) -> Result<(), FaultError> {
        self.0.restore(bytes, cancel)
    }
}

impl Resource for ViewInstance {}

impl fmt::Debug for ViewInstance {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ViewInstance")
    }
}

/// What a view may use: the fuel each call burns, and the memory its module may grow to (ADR-0065).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ViewLimits {
    /// The fuel each call is given: a fold of a batch with its resumptions, or a query.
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
        detail: Str,
    },
}

/// A compiled view bundle, ready to open view instances directly on [`ViewRunner`](crate::ViewRunner) worker threads
/// (ADR-0065).
pub trait CompiledViewBundle: Send + Sync + 'static {
    /// Opens the view `name` in a store of its own within `limits`.
    fn open(&self, name: ViewName, limits: ViewLimits, cancel: &dyn Cancels) -> OpenedView;
}

/// A shareable handle to a compiled view bundle, owned as an actor [`Resource`] (ADR-0010, ADR-0065): compiled once on
/// a [`ViewBundleCompiler`](crate::ViewBundleCompiler), then opened on the view runner's blocking worker thread into a
/// [`ViewInstance`].
#[derive(Clone)]
pub struct ViewBundleCode(Arc<dyn CompiledViewBundle>);

impl ViewBundleCode {
    /// Wraps `bundle` as a shareable resource.
    pub fn new(bundle: impl CompiledViewBundle) -> Self {
        Self(Arc::new(bundle))
    }

    /// Opens the view `name` in a store of its own within `limits`.
    #[must_use]
    pub fn open(&self, name: ViewName, limits: ViewLimits, cancel: &dyn Cancels) -> OpenedView {
        self.0.open(name, limits, cancel)
    }
}

impl Resource for ViewBundleCode {}

impl fmt::Debug for ViewBundleCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ViewBundleCode")
    }
}

/// The host's executor of views, where a view bundle's `.wasm` is compiled once on a
/// [`ViewBundleCompiler`](crate::ViewBundleCompiler) into a shareable [`ViewBundleCode`], which each
/// [`ViewRunner`](crate::ViewRunner) opens in a store of its own within its [`ViewLimits`] (ADR-0065): natively, a
/// WebAssembly runtime. A host hands it the reactors' root as a [`ViewCompiler`]; one that hands none compiles no view
/// bundle.
pub trait ViewExecutor: Send + Sync + 'static {
    /// Compiles the view bundle `bundle_wasm`, whose digest is `bundle_digest`, returning a shareable
    /// [`ViewBundleCode`]. The executor may keep what it compiles of the bundle by its digest.
    ///
    /// # Errors
    ///
    /// Why the bundle could not be compiled.
    fn compile(&self, bundle_digest: Digest, bundle_wasm: &[u8]) -> Result<ViewBundleCode, Str>;
}

/// The host's [`ViewExecutor`], as a resource the chassis hands the reactors' root in its config: the root keeps it and
/// gives each view's runner a share of it, which gives each of its compilers one, so a bundle is compiled where the
/// compiler's blocking turn runs (ADR-0010, ADR-0065, ADR-0072).
pub struct ViewCompiler(Arc<dyn ViewExecutor>);

impl ViewCompiler {
    /// `executor`, as a resource to hand the reactors' root.
    #[must_use]
    pub fn new(executor: Arc<dyn ViewExecutor>) -> Self {
        Self(executor)
    }

    /// Another resource over the same executor, for a runner or a compiler to keep.
    #[must_use]
    pub fn share(&self) -> Self {
        Self(Arc::clone(&self.0))
    }

    /// Compiles `bundle_wasm`, whose digest is `bundle_digest`, as [`ViewExecutor::compile`] does.
    ///
    /// # Errors
    ///
    /// Why the bundle could not be compiled.
    pub fn compile(&self, bundle_digest: Digest, bundle_wasm: &[u8]) -> Result<ViewBundleCode, Str> {
        self.0.compile(bundle_digest, bundle_wasm)
    }
}

impl Resource for ViewCompiler {}

/// A reaction suspended between its steps, as its executor left it: resumed once, with the answer to the step it
/// yielded, it answers with its next (ADR-0065).
pub trait SuspendedReactor: Send + 'static {
    /// Resumes the reaction with `input`, the answer to the step it yielded last, and answers with its next step.
    fn resume(self: Box<Self>, input: &ReactorResume, cancel: &dyn Cancels) -> ReactorExecutionStep;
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
        detail: Str,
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
    pub fn resume(self, input: &ReactorResume, cancel: &dyn Cancels) -> ReactorExecutionStep {
        match self.0 {
            Stored::Live(inner) => inner.resume(input, cancel),
            Stored::Finished => ReactorExecutionStep::Fault {
                reason: ReactorFaultReason::Failed,
                detail: text!("the reaction was resumed after it finished"),
            },
        }
    }

    /// Resumes the reaction in place with `input`: when it yields again, its updated store stays inside `self`; when it
    /// finishes or fails, the inner store is dropped immediately before returning.
    #[must_use]
    pub fn resume_in_place(&mut self, input: &ReactorResume, cancel: &dyn Cancels) -> InPlaceReactionStep {
        let Stored::Live(inner) = mem::replace(&mut self.0, Stored::Finished) else {
            return InPlaceReactionStep::Fault {
                reason: ReactorFaultReason::Failed,
                detail: text!("the reaction was resumed after it finished"),
            };
        };
        match inner.resume(input, cancel) {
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
    /// The stored schema of `KindId`: resumed with [`ReactorResume::Schema`].
    ReadSchema(KindId),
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
        detail: Str,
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
            ReactorStep::ReadSchema(kind_id) => Self::Suspended { need: ReactorNeed::ReadSchema(kind_id), run: run() },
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
    fn start(&self, request: ReactorStart, limits: ReactionLimits, cancel: &dyn Cancels) -> ReactorExecutionStep;
}

/// A shareable handle to a compiled reactor bundle, owned as an actor [`Resource`] (ADR-0010, ADR-0065): compiled once
/// on a [`ReactorBundleCompiler`](crate::ReactorBundleCompiler), cached by the root, and shared cheaply into each
/// spawned reaction child actor.
#[derive(Clone)]
pub struct ReactorBundleCode(Arc<dyn CompiledReactorBundle>);

impl ReactorBundleCode {
    /// Wraps `bundle` as a shareable resource.
    pub fn new(bundle: impl CompiledReactorBundle) -> Self {
        Self(Arc::new(bundle))
    }

    /// Starts the reaction `request` asks for in an isolated store within `limits`, and answers with its first step.
    #[must_use]
    pub fn start(&self, request: ReactorStart, limits: ReactionLimits, cancel: &dyn Cancels) -> ReactorExecutionStep {
        self.0.start(request, limits, cancel)
    }
}

impl Resource for ReactorBundleCode {}

impl fmt::Debug for ReactorBundleCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ReactorBundleCode")
    }
}

/// The host's executor of reactors, where a reactor bundle's `.wasm` is compiled once on a
/// [`ReactorBundleCompiler`](crate::ReactorBundleCompiler) into a shareable [`ReactorBundleCode`], which each reaction
/// actor instantiates in a store of its own within its [`ReactionLimits`] (ADR-0065): natively, a WebAssembly runtime.
/// A host hands it the reactors' root as a [`ReactorCompiler`]; one that hands none compiles no reactor bundle.
pub trait ReactorExecutor: Send + Sync + 'static {
    /// Compiles the reactor bundle `bundle_wasm`, whose digest is `bundle_digest`, returning a shareable
    /// [`ReactorBundleCode`]. The executor may keep what it compiles of the bundle by its digest.
    ///
    /// # Errors
    ///
    /// Why the bundle could not be compiled.
    fn compile(&self, bundle_digest: Digest, bundle_wasm: &[u8]) -> Result<ReactorBundleCode, Str>;
}

/// The host's [`ReactorExecutor`], as a resource the chassis hands the reactors' root in its config: the root keeps it,
/// and gives each of its compilers a share of it, so a bundle is compiled where the compiler's blocking turn runs
/// (ADR-0010, ADR-0065, ADR-0072).
pub struct ReactorCompiler(Arc<dyn ReactorExecutor>);

impl ReactorCompiler {
    /// `executor`, as a resource to hand the reactors' root.
    #[must_use]
    pub fn new(executor: Arc<dyn ReactorExecutor>) -> Self {
        Self(executor)
    }

    /// Another resource over the same executor, for a compiler to keep while it compiles.
    #[must_use]
    pub fn share(&self) -> Self {
        Self(Arc::clone(&self.0))
    }

    /// Compiles `bundle_wasm`, whose digest is `bundle_digest`, as [`ReactorExecutor::compile`] does.
    ///
    /// # Errors
    ///
    /// Why the bundle could not be compiled.
    pub fn compile(&self, bundle_digest: Digest, bundle_wasm: &[u8]) -> Result<ReactorBundleCode, Str> {
        self.0.compile(bundle_digest, bundle_wasm)
    }
}

impl Resource for ReactorCompiler {}
