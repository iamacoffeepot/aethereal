//! The native host's views and reactors: their modules compiled and run with wasmtime, each view and each reaction in
//! a store of its own, handed the reactors' root as its [`ViewCompiler`] and [`ReactorCompiler`] (ADR-0010, ADR-0065,
//! ADR-0072).

mod bundle;
mod reaction;
mod snapshot;
#[cfg(test)]
mod tests;
mod view;

pub use reaction::WasmReactorExecutor;
pub use snapshot::ViewSnapshotDirectory;
pub use view::WasmViewExecutor;

use crate::wasm::{Boundary, EpochCanceller, Halt, worker_stack};
use crate::{Headless, WorkerStack};
use aethereal_actor::{Cancels, Service};
use aethereal_bloomery_reactor::{ReactorCompiler, ReactorSettings, Reactors, ViewCompiler, ViewSnapshotStore};
use aethereal_substrate::{Bootstrap, Bootstrapping, Serves, Unbuilt};
use std::sync::Arc;
use wasmtime::Engine;

/// The reactors on the headless host, as [`bootstrap_reactors`] stands them up on every native host (ADR-0065).
impl Bootstrap<Headless> for Reactors {
    const SECTION: &'static str = "reactors";
    type Settings = ReactorSettings;
    type Needs = ();
    type Provides = ();

    async fn bootstrap(
        settings: ReactorSettings,
        (): (),
        cx: &mut Bootstrapping<'_, Headless, Self>,
    ) -> Result<(), Unbuilt> {
        bootstrap_reactors(&settings, cx)
    }
}

/// The reactors' bootstrap on a native host, whichever it is: their views' bundles compiled by a [`WasmViewExecutor`]
/// and their reactors' by a [`WasmReactorExecutor`], each made from their settings and handed the root, the host asked
/// for workers' stacks deep enough for the WebAssembly stack their settings allow; the views' snapshots kept in a
/// [`ViewSnapshotDirectory`] when their settings name one; and the root begun (ADR-0010, ADR-0029, ADR-0065,
/// ADR-0072). The headless
/// host's bootstrap is this, and the desktop's.
///
/// # Errors
///
/// [`Unbuilt::Failed`] when their settings do not fit, [`Unbuilt::Unopened`] when an executor's engine did not start,
/// and [`Unbuilt::Refused`] when the root was refused as it began.
pub fn bootstrap_reactors<H>(settings: &ReactorSettings, cx: &mut Bootstrapping<'_, H, Reactors>) -> Result<(), Unbuilt>
where
    H: Serves<WorkerStack> + Serves<Service<dyn ViewSnapshotStore>>,
{
    let config = settings.config().map_err(|unfit| Unbuilt::Failed(Box::new(unfit)))?;
    let views = WasmViewExecutor::new(settings).map_err(|unstarted| Unbuilt::Unopened(Box::new(unstarted)))?;
    let reactors = WasmReactorExecutor::new(settings).map_err(|unstarted| Unbuilt::Unopened(Box::new(unstarted)))?;
    cx.serve(worker_stack(settings.max_wasm_stack_bytes));
    if !settings.view_snapshot_dir.is_empty() {
        let snapshots = ViewSnapshotDirectory::new(&settings.view_snapshot_dir);
        cx.serve(Service::<dyn ViewSnapshotStore>::of(Arc::new(snapshots)));
    }
    let views = cx.hand(ViewCompiler::new(Arc::new(views)));
    let reactors = cx.hand(ReactorCompiler::new(Arc::new(reactors)));
    cx.begin(&(), config.with_compilers(views, reactors))?;

    Ok(())
}

/// Wires `cancel` to Wasmtime's epoch interruption on `boundary` before a WebAssembly call runs.
fn arm_boundary_cancel(engine: &Engine, boundary: &mut Boundary, cancel: Option<&dyn Cancels>) -> Result<(), Halt> {
    let Some(cancel) = cancel else {
        return Ok(());
    };
    let canceller = EpochCanceller::new(engine);
    let stopping = canceller.clone();
    cancel.on_cancel(Box::new(move || stopping.cancel()));
    boundary.arm_cancel(&canceller)
}
