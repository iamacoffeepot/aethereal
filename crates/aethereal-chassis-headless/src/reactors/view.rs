//! The view executor: view modules compiled once and kept, and each view opened in an instance of its own, which its
//! runner owns as a [`ViewInstance`] between its folds and queries (ADR-0065, §6).

use super::arm_boundary_cancel;
use super::bundle::{
    VIEW, VIEW_FOLD, VIEW_INIT, VIEW_QUERY, VIEW_RESTORE, VIEW_RESUME, VIEW_SNAPSHOT, Views, compile_views,
};
use crate::wasm::{
    Allocation, Boundary, DiskCache, Halt, HaltReason, Modules, Unstarted, engine, memory_bound, wasm_stack_bound,
};
use aethereal_actor::Cancels;
use aethereal_bloomery_journal::{Entry, Seq};
use aethereal_bloomery_program::FaultError;
use aethereal_bloomery_reactor::{
    CompiledViewBundle, LiveFold, LiveQuery, LiveSnapshot, LiveView, OpenedView, ReactorSettings, ViewBundleCode,
    ViewExecutor, ViewFaultReason, ViewFoldResume, ViewFoldStep, ViewInstance, ViewLimits, ViewName, ViewOpened,
    ViewRestoreReply, ViewSnapshotReply,
};
use aethereal_data::{Digest, Str, text};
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
    /// The directory modules are kept compiled in across executors and launches, when its settings name one.
    disk: Option<DiskCache>,
    /// The most bytes any view's memory grows to, which a view's limits are held within.
    most_memory_bytes: usize,
}

impl WasmViewExecutor {
    /// An executor sized from `settings`: each view's memory of at most `view_memory_limit_bytes`, reserving only that,
    /// and room for `most_compiled_bundles` modules, each also kept compiled in `cache_dir` when it names one, and
    /// loaded from there before it is compiled.
    ///
    /// # Errors
    ///
    /// [`Unstarted`] when wasmtime cannot make the engine.
    pub fn new(settings: &ReactorSettings) -> Result<Self, Unstarted> {
        let most_memory_bytes = memory_bound(settings.view_memory_limit_bytes);
        let max_wasm_stack_bytes = wasm_stack_bound(settings.max_wasm_stack_bytes);
        let engine = engine(VIEW, most_memory_bytes, max_wasm_stack_bytes, Allocation::OnDemand)?;
        let most_bundles = usize::try_from(settings.most_compiled_bundles).ok().and_then(NonZeroUsize::new);

        Ok(Self {
            engine,
            modules: Modules::new(most_bundles.unwrap_or(NonZeroUsize::MIN)),
            disk: DiskCache::named(&settings.cache_dir),
            most_memory_bytes,
        })
    }

    /// The engine it compiles with, and the directory it keeps what it compiles in, when it was given one: what a test
    /// compiles beside it with, to read where a module came from.
    #[cfg(test)]
    pub(crate) fn compiler(&self) -> (&Engine, Option<&DiskCache>) {
        (&self.engine, self.disk.as_ref())
    }
}

struct CompiledViews {
    engine: Engine,
    views: Views,
    most_memory_bytes: usize,
}

impl CompiledViewBundle for CompiledViews {
    fn open(&self, name: ViewName, limits: ViewLimits, cancel: Option<&dyn Cancels>) -> OpenedView {
        if !self.views.declares(&name) {
            let detail = text!("the bundle declares no view {name}");
            return OpenedView::Fault { reason: ViewFaultReason::UnknownView, detail };
        }

        let most_memory_bytes = limits.memory_limit_bytes.min(self.most_memory_bytes);
        match WasmView::open(&self.engine, &self.views, name, limits.fuel_per_call, most_memory_bytes, cancel) {
            Ok(view) => OpenedView::Ready(ViewInstance::new(view)),
            Err((reason, detail)) => OpenedView::Fault { reason, detail },
        }
    }
}

impl ViewExecutor for WasmViewExecutor {
    fn compile(&self, bundle_digest: Digest, bundle_wasm: &[u8]) -> Result<ViewBundleCode, Str> {
        let views = self.modules.compiled(bundle_digest, bundle_wasm, |wasm| {
            compile_views(&self.engine, self.disk.as_ref(), wasm).map(|(views, _)| views)
        })?;

        Ok(ViewBundleCode::new(CompiledViews {
            engine: self.engine.clone(),
            views,
            most_memory_bytes: self.most_memory_bytes,
        }))
    }
}

/// Optional snapshot/restore exports exposed by a view module.
enum SnapshotExports {
    Absent,
    Present { snapshot: TypedFunc<(), u64>, restore: TypedFunc<u32, u64> },
}

/// A view in its instance: kept by its runner between its calls, each given the fuel a call is.
struct WasmView {
    engine: Engine,
    boundary: Boundary,
    fold: TypedFunc<u32, u64>,
    resume: TypedFunc<u32, u64>,
    query: TypedFunc<u32, u64>,
    snapshots: SnapshotExports,
    fuel_per_call: u64,
    /// The first entry of the batch it folds last: where a fold that halts is said to have failed, as the module cannot
    /// say which of its entries it halted on.
    folding: Seq,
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
        cancel: Option<&dyn Cancels>,
    ) -> Result<Self, (ViewFaultReason, Str)> {
        let opened =
            Boundary::new(engine, views.module(), VIEW, most_memory_bytes, fuel_per_call).and_then(|mut boundary| {
                let init = boundary.export(VIEW_INIT)?;
                arm_boundary_cancel(engine, &mut boundary, cancel)?;
                let opened = boundary.exchange::<ViewName, ViewOpened>(&init, &name);
                boundary.ride_epochs();
                let opened = opened?;
                let fold = boundary.export(VIEW_FOLD)?;
                let resume = boundary.export(VIEW_RESUME)?;
                let query = boundary.export(VIEW_QUERY)?;
                let snapshots = lookup_snapshots(&mut boundary);
                let view = Self {
                    engine: engine.clone(),
                    boundary,
                    fold,
                    resume,
                    query,
                    snapshots,
                    fuel_per_call,
                    folding: Seq::ZERO,
                };
                Ok((opened, view))
            });

        match opened {
            Ok((ViewOpened::Ready, view)) => Ok(view),
            // The module's own refusal: the manifest says it holds the view, so its init failed it.
            Ok((ViewOpened::Fault(detail), _)) => Err((ViewFaultReason::Failed, detail)),
            Err(halt) => Err(reason(halt)),
        }
    }

    /// Runs `call` with `cancel` wired to Wasmtime's epoch interruption, disarming epochs once the call returns.
    fn run_cancellable<T>(
        &mut self,
        cancel: Option<&dyn Cancels>,
        call: impl FnOnce(&mut Boundary) -> Result<T, Halt>,
    ) -> Result<T, Halt> {
        arm_boundary_cancel(&self.engine, &mut self.boundary, cancel)?;
        let out = call(&mut self.boundary);
        self.boundary.ride_epochs();

        out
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
    fn fold_batch(&mut self, entries: Vec<Entry>, cancel: Option<&dyn Cancels>) -> LiveFold {
        self.folding = entries.first().map_or(Seq::ZERO, |entry| entry.seq);

        let fold = self.fold.clone();
        let fuel_per_call = self.fuel_per_call;
        let step = self.run_cancellable(cancel, |boundary| {
            boundary.refuel(fuel_per_call)?;
            boundary.exchange(&fold, &entries)
        });

        self.folded(step)
    }

    fn resume(&mut self, input: ViewFoldResume, cancel: Option<&dyn Cancels>) -> LiveFold {
        // A fold's resumptions burn what is left of the fuel its batch was given.
        let resume = self.resume.clone();
        let step = self.run_cancellable(cancel, |boundary| boundary.exchange(&resume, &input));

        self.folded(step)
    }

    fn query(&mut self, query: &[u8], cancel: Option<&dyn Cancels>) -> LiveQuery {
        let export = self.query.clone();
        let fuel_per_call = self.fuel_per_call;
        let reply = self.run_cancellable(cancel, |boundary| {
            boundary.refuel(fuel_per_call)?;
            boundary.exchange_bytes(&export, query)
        });

        // A halt leaves the store's state possibly half-changed: its runner drops the instance, and never calls it again.
        match reply {
            Ok(reply) => LiveQuery::Reply(reply),
            Err(halt) => {
                let (reason, detail) = reason(halt);
                LiveQuery::Fault { reason, detail }
            }
        }
    }

    fn snapshot(&mut self, cancel: Option<&dyn Cancels>) -> LiveSnapshot {
        let SnapshotExports::Present { snapshot, .. } = &self.snapshots else {
            return LiveSnapshot::Unavailable;
        };
        let export = snapshot.clone();
        let fuel_per_call = self.fuel_per_call;
        let reply = self.run_cancellable(cancel, |boundary| {
            boundary.refuel(fuel_per_call)?;
            boundary.call_unit::<ViewSnapshotReply>(&export)
        });

        match reply {
            Ok(ViewSnapshotReply::Snapshot(bytes)) => LiveSnapshot::Snapshot(bytes),
            Ok(ViewSnapshotReply::Unavailable) => LiveSnapshot::Unavailable,
            Err(halt) => {
                let (reason, detail) = reason(halt);
                LiveSnapshot::Fault { reason, detail }
            }
        }
    }

    fn restore(&mut self, bytes: &[u8], cancel: Option<&dyn Cancels>) -> Result<(), FaultError> {
        let SnapshotExports::Present { restore, .. } = &self.snapshots else {
            return Err(FaultError::new(text!("the view module exports no snapshot restore entry point")));
        };
        let export = restore.clone();
        let fuel_per_call = self.fuel_per_call;
        let reply = self.run_cancellable(cancel, |boundary| {
            boundary.refuel(fuel_per_call)?;
            boundary.exchange_bytes::<ViewRestoreReply>(&export, bytes)
        });

        match reply {
            Ok(ViewRestoreReply::Restored) => Ok(()),
            Ok(ViewRestoreReply::Fault(detail)) => Err(FaultError::new(detail)),
            Err(halt) => Err(FaultError::new(halt.detail)),
        }
    }
}

/// Looks up the optional snapshot and restore exports on `boundary`.
fn lookup_snapshots(boundary: &mut Boundary) -> SnapshotExports {
    let Some(snapshot) = boundary.optional_export_unit(VIEW_SNAPSHOT) else {
        return SnapshotExports::Absent;
    };
    let Some(restore) = boundary.optional_export(VIEW_RESTORE) else {
        return SnapshotExports::Absent;
    };

    SnapshotExports::Present { snapshot, restore }
}

/// A view's fault, for `halt`.
fn reason(Halt { reason, detail }: Halt) -> (ViewFaultReason, Str) {
    let reason = match reason {
        HaltReason::BundleInvalid => ViewFaultReason::BundleInvalid,
        HaltReason::OutOfFuel => ViewFaultReason::OutOfFuel,
        HaltReason::OutOfMemory => ViewFaultReason::OutOfMemory,
        HaltReason::Trapped => ViewFaultReason::Trapped,
        HaltReason::Cancelled | HaltReason::Failed => ViewFaultReason::Failed,
    };

    (reason, detail)
}
