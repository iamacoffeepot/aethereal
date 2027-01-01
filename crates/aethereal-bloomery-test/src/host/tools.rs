//! Capability-injected [`TestTools`] `Toolbox` worker offering `list_tests` and `run_test_batch`.

use crate::{ListTests, ListTestsResult, RunTests, RunTestsResult, TestExecution};
use aethereal_actor::{ActorRef, Answered, Anywhere, Fault, ProtocolRef, Reply, Turn, actor};
use aethereal_data::{Bound, text};
use aethereal_tools::{Called, ForwardedCall, Tool, ToolSheet, Tooling, tools};
use alloc::vec::Vec;

/// Maximum input bytes decoded for a test runner tool call.
const INPUT_BYTES: usize = 256 * 1024;

/// Configuration injected into [`TestTools`] by `Toolbox` from [`TestRunner`](crate::TestRunner)'s bootstrap capability.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Bound)]
#[kind(name = "bloomery.test.tools_config")]
pub struct TestToolsConfig {
    /// Capability handle granting `list_tests` and `run_test_batch` access to [`TestRunner`](crate::TestRunner).
    pub runner: ProtocolRef<TestExecution>,
}

/// Companion [`Toolbox`](aethereal_tools::Toolbox) worker serving `list_tests` and `run_test_batch` over the
/// [`ProtocolRef<TestExecution>`] provided by [`TestRunner`](crate::TestRunner).
///
/// Listing `TestTools` in a `Toolbox` without listing `TestRunner` (or `NativeTestRunner`) earlier fails to compile:
///
/// ```compile_fail,E0277
/// use aethereal_bloomery_test::TestTools;
/// use aethereal_substrate::{Bootstraps, Host};
/// use aethereal_tools::{Toolbox, Tools};
///
/// fn assert_bootstraps<H: Host, B: Bootstraps<H, I>, I: 'static>() {}
///
/// fn missing_test_runner<H: Host>() {
///     assert_bootstraps::<H, (Toolbox<(TestTools,), Tools>, (Tools, ())), _>();
/// }
/// ```
#[derive(Bound)]
#[kind(name = "bloomery.test.tools")]
pub struct TestTools {
    runner: ProtocolRef<TestExecution>,
}

#[tools(async)]
#[actor(parent = Anywhere)]
impl TestTools {
    fn begin(config: TestToolsConfig) -> Result<Self, Fault> {
        Ok(Self { runner: config.runner })
    }

    #[answer]
    fn listed(
        &mut self,
        (answered, call): (Answered<ListTestsResult>, ForwardedCall),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let output = match answered {
            Answered::Yes(ListTestsResult::Listed(list)) => Ok(list),
            Answered::Yes(ListTestsResult::Fault { detail }) => Err(detail),
            Answered::No(why) => Err(text!("TestRunner did not answer list_tests: {why:?}")),
        };

        call.answer(turn, output)
    }

    #[answer]
    fn ran(
        &mut self,
        (answered, call): (Answered<RunTestsResult>, ForwardedCall),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let output = match answered {
            Answered::Yes(RunTestsResult::Completed(report)) => Ok(report),
            Answered::Yes(RunTestsResult::Fault { detail }) => Err(detail),
            Answered::No(why) => Err(text!("TestRunner did not answer run_test_batch: {why:?}")),
        };

        call.answer(turn, output)
    }

    #[tool(spec, input_bytes = INPUT_BYTES)]
    fn list_tests(&self, request: ListTests, turn: &mut Turn<'_, Self>) -> Result<Reply<Called>, Fault> {
        ForwardedCall::ask(turn, self.runner, &request)
    }

    #[tool(spec, input_bytes = INPUT_BYTES)]
    fn run_test_batch(&self, request: RunTests, turn: &mut Turn<'_, Self>) -> Result<Reply<Called>, Fault> {
        ForwardedCall::ask(turn, self.runner, &request)
    }
}

impl Tool for TestTools {
    type Needs = (ProtocolRef<TestExecution>,);

    fn config((runner,): Self::Needs) -> TestToolsConfig {
        TestToolsConfig { runner }
    }

    fn sheets() -> Vec<ToolSheet> {
        Self::tool_sheets()
    }

    fn worker(me: ActorRef<Self>) -> ProtocolRef<Tooling> {
        me.protocol()
    }
}
