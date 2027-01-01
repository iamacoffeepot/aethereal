//! Native pooled Wasmtime test executor and [`Boot`] adapter for [`TestRunner`](aethereal_bloomery_test::TestRunner).

mod executor;
#[cfg(test)]
mod tests;

pub use executor::WasmTestExecutor;

use aethereal_actor::ProtocolRef;
use aethereal_bloomery_test::{TestExecution, TestRunner, TestRunnerSettings, begin_test_runner};
use aethereal_chassis_headless::WorkerStack;
use aethereal_chassis_headless::wasm::{DiskCache, worker_stack};
use aethereal_substrate::{Boot, Bootstrapping, Serves, Unbuilt};
use std::sync::Arc;

/// Native bootstrapper for [`TestRunner`] on any host serving [`WorkerStack`] (both `Headless` and `Desktop`).
pub struct NativeTestRunner;

impl<H> Boot<H> for NativeTestRunner
where
    H: Serves<WorkerStack>,
{
    type Root = TestRunner;
    const SECTION: &'static str = "test_runner";
    type Settings = TestRunnerSettings;
    type Needs = ();
    type Provides = (ProtocolRef<TestExecution>,);

    async fn bootstrap(
        settings: TestRunnerSettings,
        (): (),
        cx: &mut Bootstrapping<'_, H, TestRunner>,
    ) -> Result<Self::Provides, Unbuilt> {
        bootstrap_test_runner(&settings, cx)
    }
}

/// Bootstraps [`TestRunner`] backed by a pooled [`WasmTestExecutor`] sized from `settings`, returning its
/// [`ProtocolRef<TestExecution>`] capability for [`TestTools`](aethereal_bloomery_test::TestTools).
///
/// # Errors
///
/// Returns [`Unbuilt::Failed`] when `settings` are invalid, [`Unbuilt::Unopened`] when Wasmtime cannot start the
/// pooled engine, or [`Unbuilt::Refused`] when the root is refused.
pub fn bootstrap_test_runner<H>(
    settings: &TestRunnerSettings,
    cx: &mut Bootstrapping<'_, H, TestRunner>,
) -> Result<(ProtocolRef<TestExecution>,), Unbuilt>
where
    H: Serves<WorkerStack>,
{
    let executor = WasmTestExecutor::with_disk_cache(settings, DiskCache::named(&settings.cache_dir))
        .map_err(|unstarted| Unbuilt::Unopened(Box::new(unstarted)))?;
    cx.serve(worker_stack(settings.max_wasm_stack_bytes));

    begin_test_runner(settings, Arc::new(executor), cx)
}
