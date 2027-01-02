//! Views and reactors run natively, for a test of what runs them with no runtime of guests (ADR-0065): bundles whose
//! every view and reaction is replayed through its guest's own runner, a fresh one at each call. A runner is held on one
//! thread, as a guest's is in its instance, and a view or a suspended reaction travels between threads, so what travels
//! is what it was given.

use crate::{
    CompiledReactorBundle, CompiledViewBundle, DeclaredReactor, DeclaredView, LiveFold, LiveQuery, LiveSnapshot,
    LiveView, OpenedView, ReactionLimits, ReactorExecutionStep, ReactorFaultReason, ReactorResume, ReactorRun,
    ReactorStart, SuspendedReaction, SuspendedReactor, ViewFaultReason, ViewFoldResume, ViewFoldStep, ViewInstance,
    ViewLimits, ViewName, ViewRun,
};
use aethereal_actor::Cancels;
use aethereal_bloomery_journal::Entry;
use aethereal_bloomery_program::FaultError;
use aethereal_data::text;
use alloc::boxed::Box;
use alloc::vec::Vec;

/// A compiled bundle of these views, its limits not kept: what a test's executor compiles a bundle's bytes as.
pub struct ReplayedViews(pub &'static [&'static DeclaredView]);

impl CompiledViewBundle for ReplayedViews {
    fn open(&self, name: ViewName, _: ViewLimits, _: &dyn Cancels) -> OpenedView {
        let Some(&declared) = self.0.iter().find(|view| view.name() == name) else {
            return OpenedView::Fault { reason: ViewFaultReason::UnknownView, detail: text!("no such view") };
        };

        OpenedView::Ready(ViewInstance::new(ReplayedView::new(declared)))
    }
}

/// A compiled bundle of these reactors, its limits not kept: what a test's executor compiles a bundle's bytes as.
pub struct ReplayedReactors(pub &'static [&'static DeclaredReactor]);

impl CompiledReactorBundle for ReplayedReactors {
    fn start(&self, request: ReactorStart, _: ReactionLimits, _: &dyn Cancels) -> ReactorExecutionStep {
        let Some(&declared) = self.0.iter().find(|reactor| reactor.name() == request.name) else {
            return ReactorExecutionStep::Fault {
                reason: ReactorFaultReason::UnknownReactor,
                detail: text!("no such reactor"),
            };
        };

        Replay { declared, entry: request.entry, config: request.config, answers: Vec::new() }.step()
    }
}

/// A view as each call has left it: what it was restored from, folded with, and resumed with, replayed through a fresh
/// runner.
pub struct ReplayedView {
    declared: &'static DeclaredView,
    calls: Vec<Call>,
}

/// One call that changed a view.
enum Call {
    Restore(Vec<u8>),
    Fold(Vec<Entry>),
    Resume(ViewFoldResume),
}

impl ReplayedView {
    /// The view `declared`, as it opens.
    #[must_use]
    pub const fn new(declared: &'static DeclaredView) -> Self {
        Self { declared, calls: Vec::new() }
    }

    /// The view, as its calls so far left it.
    fn rebuilt(&self) -> ViewRun {
        let mut run = self.declared.open();
        for call in &self.calls {
            match call {
                Call::Restore(bytes) => {
                    let _ = run.restore(bytes);
                }
                Call::Fold(entries) => {
                    let _ = run.fold_batch(entries.clone());
                }
                Call::Resume(input) => {
                    let _ = run.resume(input.clone());
                }
            }
        }
        run
    }

    /// The view's step on `call`, which it then keeps.
    fn call(&mut self, call: Call) -> LiveFold {
        let mut run = self.rebuilt();
        let step = match &call {
            Call::Restore(_) => ViewFoldStep::Done,
            Call::Fold(entries) => run.fold_batch(entries.clone()),
            Call::Resume(input) => run.resume(input.clone()),
        };
        self.calls.push(call);

        LiveFold::of_guest(step)
    }
}

impl LiveView for ReplayedView {
    fn fold_batch(&mut self, entries: Vec<Entry>, _: &dyn Cancels) -> LiveFold {
        self.call(Call::Fold(entries))
    }

    fn resume(&mut self, input: ViewFoldResume, _: &dyn Cancels) -> LiveFold {
        self.call(Call::Resume(input))
    }

    fn query(&mut self, query: &[u8], _: &dyn Cancels) -> LiveQuery {
        LiveQuery::Reply(self.rebuilt().query(query))
    }

    fn snapshot(&mut self, _: &dyn Cancels) -> LiveSnapshot {
        self.rebuilt().snapshot().map_or(LiveSnapshot::Unavailable, LiveSnapshot::Snapshot)
    }

    fn restore(&mut self, bytes: &[u8], _: &dyn Cancels) -> Result<(), FaultError> {
        let mut run = self.rebuilt();
        run.restore(bytes)?;
        self.calls.push(Call::Restore(bytes.to_vec()));
        Ok(())
    }
}

/// A suspended reaction: what it was started on, and each answer it was resumed with since.
struct Replay {
    declared: &'static DeclaredReactor,
    entry: Entry,
    config: Option<Vec<u8>>,
    answers: Vec<ReactorResume>,
}

impl Replay {
    /// Replays the reaction, and answers with its step, suspending it again when it waits.
    fn step(self) -> ReactorExecutionStep {
        let mut run = ReactorRun::new();
        let mut step = match self.config.as_deref() {
            None => self.declared.start(&mut run, self.entry.clone()),
            Some(bytes) => self.declared.start_configured(&mut run, self.entry.clone(), bytes),
        };
        for answer in &self.answers {
            step = run.resume(answer.clone());
        }

        ReactorExecutionStep::of_guest(step, move || SuspendedReaction::new(self))
    }
}

impl SuspendedReactor for Replay {
    fn resume(mut self: Box<Self>, input: &ReactorResume, _: &dyn Cancels) -> ReactorExecutionStep {
        self.answers.push(input.clone());
        self.step()
    }
}
