//! Mail, manifest metadata, progress stream events, and `Toolbox` tool specifications for Bloomery's WASM test runner.

use crate::TestReport;
use aethereal_bloomery_journal::{Blob, Ref};
use aethereal_data::{Plain, Str};
use aethereal_tools::ToolSpec;
use alloc::vec::Vec;

/// Whether a discovered test carries `#[ignore]`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.test.ignore")]
pub enum TestIgnore {
    /// The test runs under normal execution.
    #[default]
    Run,
    /// The test is ignored without an explicit reason.
    Ignored,
    /// The test is ignored with this reason string.
    IgnoredWithMessage(Str),
}

impl TestIgnore {
    /// Whether this test is marked `#[ignore]`.
    #[must_use]
    pub const fn is_ignored(&self) -> bool {
        !matches!(self, Self::Run)
    }

    /// Ignore reason text, or empty string when none was supplied.
    #[must_use]
    pub fn reason(&self) -> Str {
        match self {
            Self::Run | Self::Ignored => Str::empty(),
            Self::IgnoredWithMessage(reason) => reason.clone(),
        }
    }
}

/// Panic expectation declared by a discovered test via `#[should_panic]`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.test.should_panic")]
pub enum TestShouldPanic {
    /// The test must complete without panicking.
    #[default]
    No,
    /// The test must panic with any payload.
    Yes,
    /// The test must panic with a message containing this substring.
    Expected(Str),
}

/// Category of a test registered by `rustc --test`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.test.kind")]
pub enum TestKind {
    /// A unit test compiled from a crate library or binary target.
    #[default]
    Unit,
    /// An integration test under `tests/`.
    Integration,
    /// A documentation test.
    Doc,
    /// A test whose origin was not classified.
    Unknown,
}

/// Discovered metadata for one test exported by a compiled WASM test module.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.test.item_meta")]
pub struct TestItemMeta {
    /// 0-based index passed to `aethereal_test_run(index)`.
    pub index: u32,
    /// Module-qualified test name.
    pub name: Str,
    /// Source file path recorded by `rustc --test`.
    pub source_file: Str,
    /// 1-based starting line number recorded by `rustc --test`.
    pub source_line: u32,
    /// Whether the test is annotated with `#[ignore]`.
    pub ignore: TestIgnore,
    /// Whether the test is expected to panic.
    pub should_panic: TestShouldPanic,
    /// Category of the test.
    pub kind: TestKind,
    /// Whether this entry is a benchmark function rather than a test function.
    pub is_bench: bool,
}

/// Policy controlling whether `#[ignore]` tests are skipped or executed.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.test.ignore_policy")]
pub enum IgnorePolicy {
    /// Skip `#[ignore]` tests and record them as `Ignored`.
    #[default]
    SkipIgnored,
    /// Execute `#[ignore]` tests alongside normal tests.
    RunIgnored,
}

/// Discovered test manifest returned by `list_tests`.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.test.list")]
pub struct TestList {
    /// Compiled WASM test module blob this manifest came from.
    pub wasm: Ref<Blob>,
    /// Discovered test entries in registration order.
    pub tests: Vec<TestItemMeta>,
}

/// Request to discover all tests exported by `wasm`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain, ToolSpec)]
#[kind(name = "bloomery.test.list_tests")]
#[tool(
    name = "list_tests",
    output = TestList,
    doc = "Discovers and returns the manifest of tests exported by a compiled Bloomery WASM test module in the \
           journal.",
)]
pub struct ListTests {
    /// Content-addressed compiled WASM test module in `Journal`.
    pub wasm: Ref<Blob>,
}

/// Answer from [`TestRunner`](crate::TestRunner) to [`ListTests`].
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.test.list_tests_result")]
pub enum ListTestsResult {
    /// The module compiled and exported its test manifest.
    Listed(TestList),
    /// Reading, compiling, or listing the module failed.
    Fault {
        /// Diagnostic failure detail.
        detail: Str,
    },
}

/// Request to run one or more indexed tests from `wasm` across pooled blocking workers.
#[derive(Debug, Clone, PartialEq, Eq, Plain, ToolSpec)]
#[kind(name = "bloomery.test.run_tests")]
#[tool(
    name = "run_test_batch",
    output = TestReport,
    doc = "Executes one or more indexed tests from a compiled Bloomery WASM test module across pooled blocking workers \
           with per-caller fair scheduling, per-test timeouts, and memory limits.",
)]
pub struct RunTests {
    /// Content-addressed compiled WASM test module in `Journal`.
    pub wasm: Ref<Blob>,
    /// 0-based test indices to execute (works identically for 1 test `[i]` or an entire suite `[0..n]`).
    pub tests: Vec<u32>,
    /// Whether `#[ignore]` tests in `tests` are skipped or executed.
    pub ignore_policy: IgnorePolicy,
    /// Per-test wall-clock timeout in milliseconds (`0` uses the runner's default timeout).
    pub timeout_millis: u32,
    /// Per-test linear memory limit in bytes (`0` uses the runner's default memory limit).
    pub memory_limit_bytes: u32,
}

/// Answer from [`TestRunner`](crate::TestRunner) to [`RunTests`].
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.test.run_tests_result")]
pub enum RunTestsResult {
    /// Every requested test finished (or timed out / trapped / was ignored) and produced a report.
    Completed(TestReport),
    /// The batch could not be started (for example missing blob, invalid WASM module, or out-of-bounds test index).
    Fault {
        /// Diagnostic failure detail.
        detail: Str,
    },
}

/// Tell [`TestRunner`](crate::TestRunner) to subscribe the sender to live in-memory [`TestProgressEvent`] updates.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.test.subscribe_tests")]
pub struct SubscribeTests;

/// How a test run ended when emitting [`TestProgressEvent::Finished`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.test.run_finish_reason")]
pub enum RunFinishReason {
    /// All requested tests in the run completed.
    Completed,
    /// The run's caller deadline expired or was cancelled before every test completed.
    Cancelled,
}

/// Live in-memory progress notification emitted by [`TestRunner`](crate::TestRunner) to [`SubscribeTests`] listeners
/// without writing to `Journal`.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.test.progress_event")]
pub enum TestProgressEvent {
    /// A test batch has been admitted for execution.
    Started {
        /// Runner-assigned monotonic run identifier.
        run_id: u64,
        /// Compiled WASM test module being executed.
        wasm: Ref<Blob>,
        /// Total number of tests in this batch.
        total: u32,
    },
    /// One test case in the batch has finished (or been skipped as ignored).
    Progress {
        /// Runner-assigned monotonic run identifier.
        run_id: u64,
        /// Number of tests completed so far in this batch.
        completed: u32,
        /// Total number of tests in this batch.
        total: u32,
    },
    /// The batch finished or was cancelled.
    Finished {
        /// Runner-assigned monotonic run identifier.
        run_id: u64,
        /// Number of tests completed before the run ended.
        completed: u32,
        /// Total number of tests in this batch.
        total: u32,
        /// Whether the batch ran to completion or was cancelled.
        reason: RunFinishReason,
    },
}
