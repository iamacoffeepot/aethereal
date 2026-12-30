//! The native host's driver: programs' modules compiled and run with wasmtime, each run in a store of its own, handed
//! the driver as its [`ProgramCompiler`] (ADR-0010, ADR-0064, ADR-0072).

mod bundle;
mod executor;
mod run;
#[cfg(test)]
mod tests;

pub use executor::WasmExecutor;

use aethereal_bloomery_program::{Driver, DriverSettings, ProgramCompiler};
use aethereal_chassis_headless::WorkerStack;
use aethereal_chassis_headless::wasm::worker_stack;
use aethereal_substrate::{Boot, Bootstrapping, Serves, Unbuilt};
use std::sync::Arc;

/// Native bootstrapper for [`Driver`] on any host serving [`WorkerStack`] (ADR-0029, ADR-0064).
pub struct NativeDriver;

impl<H> Boot<H> for NativeDriver
where
    H: Serves<WorkerStack>,
{
    type Root = Driver;
    const SECTION: &'static str = "driver";
    type Settings = DriverSettings;
    type Needs = ();
    type Provides = ();

    async fn bootstrap(settings: DriverSettings, (): (), cx: &mut Bootstrapping<'_, H, Driver>) -> Result<(), Unbuilt> {
        bootstrap_driver(&settings, cx)
    }
}

/// The driver's bootstrap on a native host, whichever it is: its bundles compiled by a [`WasmExecutor`] made from its
/// settings, handed the root as its [`ProgramCompiler`], the host asked for workers' stacks deep enough for the
/// WebAssembly stack its settings allow, and the root begun (ADR-0010, ADR-0029, ADR-0064, ADR-0072). The headless
/// host's bootstrap is this, and the desktop's.
///
/// # Errors
///
/// [`Unbuilt::Failed`] when its settings do not fit, [`Unbuilt::Unopened`] when its executor's engine did not start,
/// and [`Unbuilt::Refused`] when the root was refused as it began.
pub fn bootstrap_driver<H>(settings: &DriverSettings, cx: &mut Bootstrapping<'_, H, Driver>) -> Result<(), Unbuilt>
where
    H: Serves<WorkerStack>,
{
    let config = settings.config().map_err(|unfit| Unbuilt::Failed(Box::new(unfit)))?;
    let executor = WasmExecutor::new(settings).map_err(|unstarted| Unbuilt::Unopened(Box::new(unstarted)))?;
    cx.serve(worker_stack(settings.max_wasm_stack_bytes));
    let compiler = cx.hand(ProgramCompiler::new(Arc::new(executor)));
    cx.begin(&(), config.with_compiler(compiler))?;

    Ok(())
}
