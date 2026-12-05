//! The native host's driver: programs' modules compiled and run with wasmtime, each run in a store of its own, served
//! to the driver's jobs as its [`Executor`] (ADR-0034, ADR-0064).

mod bundle;
mod executor;
mod run;
#[cfg(test)]
mod tests;

pub use executor::WasmExecutor;

use crate::Headless;
use crate::wasm::worker_stack;
use aethereal_actor::Service;
use aethereal_mobius_program::{Driver, DriverSettings, Executor};
use aethereal_substrate::{Bootstrap, Bootstrapping, Unbuilt};
use std::sync::Arc;

/// The driver on the native host: its runs executed by a [`WasmExecutor`] made from its settings, served to the host
/// for its runners (ADR-0064).
impl Bootstrap<Headless> for Driver {
    const SECTION: &'static str = "driver";
    type Settings = DriverSettings;
    type Needs = ();
    type Provides = ();

    async fn bootstrap(
        settings: DriverSettings,
        (): (),
        cx: &mut Bootstrapping<'_, Headless, Self>,
    ) -> Result<(), Unbuilt> {
        let config = settings.config().map_err(|unfit| Unbuilt::Failed(Box::new(unfit)))?;
        let executor = WasmExecutor::new(&settings).map_err(|unstarted| Unbuilt::Unopened(Box::new(unstarted)))?;
        cx.serve(worker_stack(settings.max_wasm_stack_bytes));
        cx.serve(Service::<dyn Executor>::of(Arc::new(executor)));
        cx.begin(&(), config)?;

        Ok(())
    }
}
