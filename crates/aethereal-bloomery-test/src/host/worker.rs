//! One-shot blocking [`TestWorker`] child spawned by [`TestRunner`](crate::TestRunner) on `BlockingCrew`.

use crate::{
    SharedBytes, TestCaseRecord, TestHost, TestItemMeta, TestLimits, TestListRequest, TestRunRequest, TestRunner,
    descriptor_from_item_meta, item_meta_from_descriptor,
};
use aethereal_actor::{Beginning, BlockingTurn, Bytes, Fault, Given, Handle, actor};
use aethereal_data::{Bound, Plain, Str};
use alloc::vec::Vec;

/// Configuration handed to a spawned [`TestWorker`].
#[derive(Bound)]
#[kind(name = "bloomery.test.worker_config")]
pub struct TestWorkerConfig {
    /// Share of the host's test executor resource.
    pub host: Given<TestHost>,
}

/// Request sent by [`TestRunner`] to a blocking [`TestWorker`] to discover tests in `wasm`.
#[derive(Debug, Clone, PartialEq, Eq, Bound)]
#[kind(name = "bloomery.test.execute_list")]
pub struct ExecuteList {
    /// Engine blob holding the compiled `.wasm` bytes.
    pub wasm: Bytes,
    /// Memory and timeout limits for invoking `aethereal_test_list`.
    pub limits: TestLimits,
}

/// Answer from [`TestWorker`] to [`ExecuteList`].
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.test.worker_list_outcome")]
pub enum WorkerListOutcome {
    /// Successfully discovered the module's tests.
    Listed(Vec<TestItemMeta>),
    /// Listing failed with diagnostic detail.
    Fault { detail: Str },
}

/// Request sent by [`TestRunner`] to a blocking [`TestWorker`] to run one single test case.
#[derive(Debug, Clone, PartialEq, Eq, Bound)]
#[kind(name = "bloomery.test.execute_test")]
pub struct ExecuteTest {
    /// Engine blob holding the compiled `.wasm` bytes.
    pub wasm: Bytes,
    /// Metadata for the single test case to execute.
    pub item: TestItemMeta,
    /// Effective per-test memory and timeout limits.
    pub limits: TestLimits,
}

/// One-shot blocking child of [`TestRunner`] keyed by monotonic item ID `u64`.
///
/// Runs either one `list_tests` discovery call or one single test execution on `BlockingCrew` and immediately closes.
#[derive(Bound)]
#[kind(name = "bloomery.test.worker")]
pub struct TestWorker {
    host: Handle<TestHost>,
}

#[actor(blocking, parent = TestRunner, key = u64)]
impl TestWorker {
    fn begin(config: TestWorkerConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        Ok(Self { host: turn.take(config.host)? })
    }

    /// Compiles/loads `request.wasm` and discovers its exported test manifest on this blocking thread.
    #[request]
    fn list(&mut self, request: ExecuteList, turn: &mut BlockingTurn<'_, Self>) -> Result<WorkerListOutcome, Fault> {
        turn.close();
        let module_digest = turn.hash(&request.wasm);
        let module = shared(&request.wasm, turn);
        let list_request = TestListRequest { module_digest, module, limits: request.limits };
        let outcome = match turn.resource(&self.host)?.list_tests(list_request, turn.cancel_hook()) {
            Ok(manifest) => {
                let items = manifest
                    .tests
                    .iter()
                    .enumerate()
                    .map(|(idx, descriptor)| {
                        let index = u32::try_from(idx).unwrap_or(u32::MAX);
                        item_meta_from_descriptor(index, descriptor)
                    })
                    .collect();
                WorkerListOutcome::Listed(items)
            }
            Err(detail) => WorkerListOutcome::Fault { detail },
        };

        Ok(outcome)
    }

    /// Runs one single test on `BlockingCrew` and answers with its [`TestCaseRecord`].
    #[request]
    fn execute(&mut self, request: ExecuteTest, turn: &mut BlockingTurn<'_, Self>) -> Result<TestCaseRecord, Fault> {
        turn.close();
        let module_digest = turn.hash(&request.wasm);
        let module = shared(&request.wasm, turn);
        let descriptor = descriptor_from_item_meta(&request.item);
        let run_request =
            TestRunRequest { module_digest, module, index: request.item.index, descriptor, limits: request.limits };
        let outcome = turn.resource(&self.host)?.run_test(run_request, turn.cancel_hook());

        Ok(TestCaseRecord {
            name: request.item.name,
            source_file: request.item.source_file,
            source_line: request.item.source_line,
            duration_millis: 0,
            outcome,
        })
    }
}

/// Shares `blob`'s backing bytes without copying when the engine keeps a shared buffer, falling back to a copy else.
fn shared(blob: &Bytes, turn: &BlockingTurn<'_, TestWorker>) -> SharedBytes {
    turn.read_shared(blob).map_or_else(|| SharedBytes::from(turn.read(blob)), SharedBytes::from)
}
