//! The view executor: view modules compiled once and kept, and each view opened in an instance of its own, which its
//! runner owns as a [`ViewInstance`] between its folds and queries (ADR-0065, §6).

use super::bundle::{VIEW, VIEW_FOLD, VIEW_INIT, VIEW_QUERY, VIEW_RESUME, Views, compile_views};
use crate::wasm::{Allocation, Boundary, Halt, HaltReason, Modules, Unstarted, engine, memory_bound};
use aethereal_data::Digest;
use aethereal_journal::{Entry, Seq};
use aethereal_program::FaultError;
use aethereal_reactor::{
    LiveFold, LiveView, OpenedView, ReactorSettings, ViewExecutor, ViewFaultReason, ViewFoldResume, ViewFoldStep,
    ViewInstance, ViewLimits, ViewName, ViewOpened, ViewQueryReply,
};
use std::num::NonZeroUsize;
use wasmtime::{Engine, TypedFunc};

/// The native executor of views (ADR-0065): a wasmtime engine of its own that burns fuel, and the view modules it
/// compiled, kept by their bundle's digest with the manifest each declares. A view it opens it hands back as a
/// [`ViewInstance`], its store with it, which the view's runner owns: the executor keeps no view.
///
/// Each view's instance is its own, mapped as it opens, not taken from a pool: a view is kept for as long as it is
/// deployed, and nothing bounds how many are, so a pool would refuse a deployment for a count fixed ahead.
pub struct WasmViewExecutor {
    engine: Engine,
    /// The view modules compiled, by their bundle's digest.
    modules: Modules<Views>,
    /// The most bytes any view's memory grows to, which a view's limits are held within.
    most_memory_bytes: usize,
}

impl WasmViewExecutor {
    /// An executor sized from `settings`: each view's memory of at most `view_memory_limit_bytes`, reserving only that,
    /// and room for `most_compiled_bundles` modules.
    ///
    /// # Errors
    ///
    /// [`Unstarted`] when wasmtime cannot make the engine.
    pub fn new(settings: &ReactorSettings) -> Result<Self, Unstarted> {
        let most_memory_bytes = memory_bound(settings.view_memory_limit_bytes);
        let engine = engine(VIEW, most_memory_bytes, Allocation::OnDemand)?;
        let most_bundles = usize::try_from(settings.most_compiled_bundles).ok().and_then(NonZeroUsize::new);

        Ok(Self { engine, modules: Modules::new(most_bundles.unwrap_or(NonZeroUsize::MIN)), most_memory_bytes })
    }
}

impl ViewExecutor for WasmViewExecutor {
    fn open(&self, bundle_digest: Digest, bundle_wasm: &[u8], name: ViewName, limits: ViewLimits) -> OpenedView {
        let views = match self.modules.compiled(bundle_digest, bundle_wasm, |wasm| compile_views(&self.engine, wasm)) {
            Ok(views) => views,
            Err(detail) => return OpenedView::Fault { reason: ViewFaultReason::BundleInvalid, detail },
        };
        if !views.declares(&name) {
            let detail = format!("the bundle declares no view {name}");
            return OpenedView::Fault { reason: ViewFaultReason::UnknownView, detail };
        }

        let most_memory_bytes = limits.memory_limit_bytes.min(self.most_memory_bytes);
        match WasmView::open(&self.engine, &views, name, limits.fuel_per_call, most_memory_bytes) {
            Ok(view) => OpenedView::Ready(ViewInstance::new(view)),
            Err((reason, detail)) => OpenedView::Fault { reason, detail },
        }
    }
}

/// A view in its instance: kept by its runner between its calls, each given the fuel a call is.
struct WasmView {
    boundary: Boundary,
    fold: TypedFunc<u32, u64>,
    resume: TypedFunc<u32, u64>,
    query: TypedFunc<u32, u64>,
    fuel_per_call: u64,
    /// The first entry of the batch it folds last: where a fold that halts is said to have failed, as the module cannot
    /// say which of its entries it halted on.
    folding: Seq,
    health: Health,
}

/// Whether a view's instance may be called again.
enum Health {
    /// It may.
    Sound,
    /// A query of it halted: its state may be half-changed, so it folds and answers nothing more.
    Halted { reason: ViewFaultReason, detail: String },
}

impl WasmView {
    /// The view `name` of `views`, opened in an instance of its own compiled by `engine`, given `fuel_per_call` for
    /// each call, its memory at most `most_memory_bytes`.
    fn open(
        engine: &Engine,
        views: &Views,
        name: ViewName,
        fuel_per_call: u64,
        most_memory_bytes: usize,
    ) -> Result<Self, (ViewFaultReason, String)> {
        let opened =
            Boundary::new(engine, views.module(), VIEW, most_memory_bytes, fuel_per_call).and_then(|mut boundary| {
                let init = boundary.export(VIEW_INIT)?;
                let opened = boundary.exchange::<ViewName, ViewOpened>(&init, &name)?;
                let fold = boundary.export(VIEW_FOLD)?;
                let resume = boundary.export(VIEW_RESUME)?;
                let query = boundary.export(VIEW_QUERY)?;
                Ok((
                    opened,
                    Self { boundary, fold, resume, query, fuel_per_call, folding: Seq::ZERO, health: Health::Sound },
                ))
            });

        match opened {
            Ok((ViewOpened::Ready, view)) => Ok(view),
            // The module's own refusal: the manifest says it holds the view, so its init failed it.
            Ok((ViewOpened::Fault(detail), _)) => Err((ViewFaultReason::Failed, detail)),
            Err(halt) => Err(reason(halt)),
        }
    }

    /// What the step the module answered, or its halt, makes of the fold of the batch from `self.folding`.
    fn folded(&self, step: Result<ViewFoldStep, Halt>) -> LiveFold {
        match step {
            Ok(ViewFoldStep::Read(targets)) => LiveFold::Read(targets),
            Ok(ViewFoldStep::Done) => LiveFold::Done,
            // The view's own failure, as its `FaultError` says it.
            Ok(ViewFoldStep::Fault { entry, detail }) => {
                LiveFold::Fault { reason: ViewFaultReason::Failed, entry, detail }
            }
            Err(halt) => {
                let (reason, detail) = reason(halt);
                LiveFold::Fault { reason, entry: self.folding, detail }
            }
        }
    }
}

impl LiveView for WasmView {
    fn fold_batch(&mut self, entries: Vec<Entry>) -> LiveFold {
        self.folding = entries.first().map_or(Seq::ZERO, |entry| entry.seq);
        if let Health::Halted { reason, detail } = &self.health {
            return LiveFold::Fault { reason: *reason, entry: self.folding, detail: detail.clone() };
        }

        let fold = self.fold.clone();
        let step = self.boundary.refuel(self.fuel_per_call).and_then(|()| self.boundary.exchange(&fold, &entries));

        self.folded(step)
    }

    fn resume(&mut self, input: ViewFoldResume) -> LiveFold {
        // A fold's resumptions burn what is left of the fuel its batch was given.
        let resume = self.resume.clone();
        let step = self.boundary.exchange(&resume, &input);

        self.folded(step)
    }

    fn query(&mut self, query: &[u8]) -> ViewQueryReply {
        if let Health::Halted { detail, .. } = &self.health {
            return ViewQueryReply::Fault(detail.clone());
        }

        let export = self.query.clone();
        let reply =
            self.boundary.refuel(self.fuel_per_call).and_then(|()| self.boundary.exchange_bytes(&export, query));
        match reply {
            Ok(reply) => reply,
            Err(halt) => {
                let (reason, detail) = reason(halt);
                self.health = Health::Halted { reason, detail: detail.clone() };
                ViewQueryReply::Fault(detail)
            }
        }
    }

    fn snapshot(&mut self) -> Option<Vec<u8>> {
        // The view boundary has no export for a snapshot: a view's module is folded again from the log's start.
        None
    }

    fn restore(&mut self, _: &[u8]) -> Result<(), FaultError> {
        Err(FaultError::new("a view module keeps no snapshot to restore from"))
    }
}

/// A view's fault, for `halt`.
fn reason(Halt { reason, detail }: Halt) -> (ViewFaultReason, String) {
    let reason = match reason {
        HaltReason::BundleInvalid => ViewFaultReason::BundleInvalid,
        HaltReason::OutOfFuel => ViewFaultReason::OutOfFuel,
        HaltReason::OutOfMemory => ViewFaultReason::OutOfMemory,
        HaltReason::Trapped => ViewFaultReason::Trapped,
        HaltReason::Failed => ViewFaultReason::Failed,
    };

    (reason, detail)
}
