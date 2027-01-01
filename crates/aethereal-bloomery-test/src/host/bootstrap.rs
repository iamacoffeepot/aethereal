//! Bootstrapping [`TestRunner`] on any host with a supplied [`TestExecutor`].

use crate::{TestExecution, TestExecutor, TestHost, TestHostBinding, TestRunner, TestRunnerConfig, TestRunnerSettings};
use aethereal_actor::ProtocolRef;
use aethereal_substrate::{Bootstrapping, Host, Unbuilt};
use alloc::boxed::Box;
use alloc::sync::Arc;

/// Hands `executor` to [`TestRunner`] as a [`TestHost`], begins the singleton root from `settings`, and returns its
/// [`ProtocolRef<TestExecution>`] capability for injection into [`TestTools`](crate::TestTools).
///
/// # Errors
///
/// Returns [`Unbuilt::Failed`] when `settings` are invalid, or [`Unbuilt::Refused`] when the root was refused.
pub fn begin_test_runner<H: Host>(
    settings: &TestRunnerSettings,
    executor: Arc<dyn TestExecutor>,
    cx: &mut Bootstrapping<'_, H, TestRunner>,
) -> Result<(ProtocolRef<TestExecution>,), Unbuilt> {
    let bounds = settings.bounds().map_err(|unfit| Unbuilt::Failed(Box::new(unfit)))?;
    let host = cx.hand(TestHost::new(executor));
    let runner = cx.begin(&(), TestRunnerConfig { bounds, host: TestHostBinding::Bound(host) })?;

    Ok((runner.protocol::<TestExecution>(),))
}
