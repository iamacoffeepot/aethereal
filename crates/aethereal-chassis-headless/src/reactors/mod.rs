//! The native host's views and reactors: their modules compiled and run with wasmtime, each view and each reaction in
//! a store of its own, served to the reactors' jobs as their [`ViewExecutor`] and [`ReactorExecutor`] (ADR-0034,
//! ADR-0065).

mod bundle;
mod reaction;
mod snapshot;
#[cfg(test)]
mod tests;
mod view;

pub use reaction::WasmReactorExecutor;
pub use snapshot::ViewSnapshotDirectory;
pub use view::WasmViewExecutor;

use crate::Headless;
use crate::wasm::worker_stack;
use aethereal_actor::Service;
use aethereal_mobius_reactor::{ReactorExecutor, ReactorSettings, Reactors, ViewExecutor, ViewSnapshotStore};
use aethereal_substrate::{Bootstrap, Bootstrapping, Unbuilt};
use std::sync::Arc;

/// The reactors on the native host: their views opened by a [`WasmViewExecutor`] and their reactions run by a
/// [`WasmReactorExecutor`], each made from their settings and served to the host for its runners (ADR-0065).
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
        let config = settings.config().map_err(|unfit| Unbuilt::Failed(Box::new(unfit)))?;
        let views = WasmViewExecutor::new(&settings).map_err(|unstarted| Unbuilt::Unopened(Box::new(unstarted)))?;
        let reactors =
            WasmReactorExecutor::new(&settings).map_err(|unstarted| Unbuilt::Unopened(Box::new(unstarted)))?;
        cx.serve(worker_stack(settings.max_wasm_stack_bytes));
        cx.serve(Service::<dyn ViewExecutor>::of(Arc::new(views)));
        cx.serve(Service::<dyn ReactorExecutor>::of(Arc::new(reactors)));
        if !settings.view_snapshot_dir.is_empty() {
            let snapshots = ViewSnapshotDirectory::new(&settings.view_snapshot_dir);
            cx.serve(Service::<dyn ViewSnapshotStore>::of(Arc::new(snapshots)));
        }
        cx.begin(&(), config)?;

        Ok(())
    }
}
