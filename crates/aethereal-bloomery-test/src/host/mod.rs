//! Host-side WASM test execution root, blocking worker, executor seam, settings, bootstrap, and `Toolbox` tools.

mod bootstrap;
mod executor;
mod root;
mod settings;
mod tools;
mod worker;

pub use bootstrap::begin_test_runner;
pub use executor::{
    SharedBytes, TestExecutor, TestHost, TestListRequest, TestRunRequest, descriptor_from_item_meta,
    item_meta_from_descriptor,
};
pub use root::{TestExecution, TestHostBinding, TestRunner, TestRunnerConfig};
pub use settings::{
    DEFAULT_MEMORY_LIMIT_BYTES, DEFAULT_TIMEOUT_MILLIS, TestLimits, TestRunnerBounds, TestRunnerSettings, Unfit,
};
pub use tools::{TestTools, TestToolsConfig};
pub use worker::{ExecuteList, ExecuteTest, TestWorker, TestWorkerConfig, WorkerListOutcome};
