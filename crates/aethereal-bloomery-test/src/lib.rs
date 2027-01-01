//! Bloomery WASM test runner vocabulary, evidence reports, and host execution root.
//!
//! Without the default `host` feature this crate builds `no_std` over `alloc` and exposes only the plain protocol,
//! report, and tool-specification types (`ListTests`, `RunTests`, `TestReport`, `TestProgressEvent`), so WASM programs
//! and guests can import them without linking any actor or substrate runtime (ADR-0001, ADR-0006).
//!
//! With the `host` feature, [`TestRunner`] runs discovered tests on pooled blocking [`TestWorker`] children backed by a
//! chassis-provided [`TestExecutor`] handed in as a [`TestHost`] resource, with per-caller round-robin fair scheduling
//! across active callers, per-test timeouts, cancellation isolation, live in-memory progress streaming, and
//! capability-injected [`TestTools`] for `Toolbox`.

#![no_std]
#![forbid(unsafe_code)]
#![cfg_attr(
    not(feature = "host"),
    allow(
        rustdoc::broken_intra_doc_links,
        reason = "host runner, worker, executor, and tools require the `host` feature"
    )
)]

extern crate alloc;
#[cfg(feature = "host")]
extern crate std;

#[cfg(feature = "host")]
mod host;
mod protocol;
mod report;

#[cfg(feature = "host")]
pub use host::{
    DEFAULT_MEMORY_LIMIT_BYTES, DEFAULT_TIMEOUT_MILLIS, ExecuteList, ExecuteTest, SharedBytes, TestExecution,
    TestExecutor, TestHost, TestHostBinding, TestLimits, TestListRequest, TestRunRequest, TestRunner, TestRunnerBounds,
    TestRunnerConfig, TestRunnerSettings, TestTools, TestToolsConfig, TestWorker, TestWorkerConfig, Unfit,
    WorkerListOutcome, begin_test_runner, descriptor_from_item_meta, item_meta_from_descriptor,
};
pub use protocol::{
    IgnorePolicy, ListTests, ListTestsResult, RunFinishReason, RunTests, RunTestsResult, SubscribeTests, TestIgnore,
    TestItemMeta, TestKind, TestList, TestProgressEvent, TestShouldPanic,
};
pub use report::{TestCaseOutcome, TestCaseRecord, TestReport};
