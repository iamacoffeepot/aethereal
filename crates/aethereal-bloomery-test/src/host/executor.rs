//! Host executor seam (`TestExecutor` + `TestHost` resource) separating `TestRunner` from any WebAssembly runtime.

use crate::{TestCaseOutcome, TestIgnore, TestItemMeta, TestKind, TestLimits, TestShouldPanic};
use aethereal_actor::{Cancels, Resource, Stored};
use aethereal_bloomery_test_harness::TestType;
use aethereal_bloomery_test_harness::wire::{IgnoreSpec, ShouldPanicSpec, TestDescriptor, TestManifest};
use aethereal_data::{Digest, Str};
use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::fmt;
use core::ops::Deref;

/// Immutable byte slice shared across worker turns without copying module payloads.
#[derive(Debug, Clone)]
pub enum SharedBytes {
    /// A blob buffer shared directly from the engine's store for the duration of the worker turn.
    Stored(Arc<Stored>),
    /// Owned shared slice fallback when no engine buffer is shared.
    Owned(Arc<[u8]>),
}

impl Deref for SharedBytes {
    type Target = [u8];

    fn deref(&self) -> &Self::Target {
        match self {
            Self::Stored(stored) => stored.bytes(),
            Self::Owned(bytes) => bytes,
        }
    }
}

impl AsRef<[u8]> for SharedBytes {
    fn as_ref(&self) -> &[u8] {
        self
    }
}

impl PartialEq for SharedBytes {
    fn eq(&self, other: &Self) -> bool {
        **self == **other
    }
}

impl Eq for SharedBytes {}

impl From<Arc<Stored>> for SharedBytes {
    fn from(stored: Arc<Stored>) -> Self {
        Self::Stored(stored)
    }
}

impl From<Arc<[u8]>> for SharedBytes {
    fn from(bytes: Arc<[u8]>) -> Self {
        Self::Owned(bytes)
    }
}

impl From<&[u8]> for SharedBytes {
    fn from(bytes: &[u8]) -> Self {
        Self::Owned(Arc::from(bytes))
    }
}

impl From<Vec<u8>> for SharedBytes {
    fn from(bytes: Vec<u8>) -> Self {
        Self::Owned(Arc::from(bytes))
    }
}

/// Inputs handed to [`TestExecutor::list_tests`].
#[derive(Debug, Clone)]
pub struct TestListRequest {
    /// Content hash of `module`, used as the compiled-module cache key.
    pub module_digest: Digest,
    /// Raw `.wasm` bytes of the compiled test module.
    pub module: SharedBytes,
    /// Memory and timeout limits for invoking `aethereal_test_list`.
    pub limits: TestLimits,
}

/// Inputs handed to [`TestExecutor::run_test`].
#[derive(Debug, Clone)]
pub struct TestRunRequest {
    /// Content hash of `module`, used as the compiled-module cache key.
    pub module_digest: Digest,
    /// Raw `.wasm` bytes of the compiled test module.
    pub module: SharedBytes,
    /// 0-based index passed to `aethereal_test_run(index)`.
    pub index: u32,
    /// Harness metadata describing this test (including `should_panic` expectations).
    pub descriptor: TestDescriptor,
    /// Memory and timeout limits for this single test instance.
    pub limits: TestLimits,
}

/// Host WebAssembly test executor seam handed to [`TestRunner`](crate::TestRunner) as a [`TestHost`] resource.
///
/// Production native hosts supply a pooled Wasmtime executor; deterministic tests supply a fake executor.
pub trait TestExecutor: Send + Sync + 'static {
    /// Compiles (or hits cache for) `request.module` and invokes `aethereal_test_list` to discover its tests.
    ///
    /// # Errors
    ///
    /// Returns a diagnostic message when the module is invalid, fails to compile, traps, or decodes invalid wire bytes.
    fn list_tests(&self, request: TestListRequest, cancel: &dyn Cancels) -> Result<TestManifest, Str>;

    /// Executes a single indexed test from `request.module` in a fresh isolated instance and evaluates its outcome.
    fn run_test(&self, request: TestRunRequest, cancel: &dyn Cancels) -> TestCaseOutcome;
}

/// Resource wrapper holding the host's [`TestExecutor`] so [`TestRunner`](crate::TestRunner) can share it with each
/// spawned [`TestWorker`](crate::TestWorker).
pub struct TestHost {
    executor: Arc<dyn TestExecutor>,
}

impl Resource for TestHost {}

impl TestHost {
    /// Wraps `executor` as a shareable actor resource.
    #[must_use]
    pub fn new(executor: Arc<dyn TestExecutor>) -> Self {
        Self { executor }
    }

    /// Produces a second [`TestHost`] handle backed by the same executor for a spawned worker.
    #[must_use]
    pub fn share(&self) -> Self {
        Self { executor: Arc::clone(&self.executor) }
    }

    /// Invokes [`TestExecutor::list_tests`] on the underlying executor.
    ///
    /// # Errors
    ///
    /// Propagates any error returned by the underlying executor.
    pub fn list_tests(&self, request: TestListRequest, cancel: &dyn Cancels) -> Result<TestManifest, Str> {
        self.executor.list_tests(request, cancel)
    }

    /// Invokes [`TestExecutor::run_test`] on the underlying executor.
    #[must_use]
    pub fn run_test(&self, request: TestRunRequest, cancel: &dyn Cancels) -> TestCaseOutcome {
        self.executor.run_test(request, cancel)
    }
}

impl fmt::Debug for TestHost {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("TestHost")
    }
}

/// Converts a harness wire [`TestDescriptor`] at `index` into a plain [`TestItemMeta`].
#[must_use]
pub fn item_meta_from_descriptor(index: u32, descriptor: &TestDescriptor) -> TestItemMeta {
    let ignore = match &descriptor.ignore {
        IgnoreSpec::Run => TestIgnore::Run,
        IgnoreSpec::Ignored => TestIgnore::Ignored,
        IgnoreSpec::IgnoredWithMessage(reason) => TestIgnore::IgnoredWithMessage(Str::copy_str(reason)),
    };
    let should_panic = match &descriptor.should_panic {
        ShouldPanicSpec::No => TestShouldPanic::No,
        ShouldPanicSpec::Yes => TestShouldPanic::Yes,
        ShouldPanicSpec::YesWithMessage(expected) => TestShouldPanic::Expected(Str::copy_str(expected)),
    };
    let kind = match descriptor.test_type {
        TestType::UnitTest => TestKind::Unit,
        TestType::IntegrationTest => TestKind::Integration,
        TestType::DocTest => TestKind::Doc,
        TestType::Unknown => TestKind::Unknown,
    };

    TestItemMeta {
        index,
        name: Str::copy_str(&descriptor.name),
        source_file: Str::copy_str(&descriptor.source_file),
        source_line: descriptor.start_line,
        ignore,
        should_panic,
        kind,
        is_bench: descriptor.is_bench,
    }
}

/// Converts a plain [`TestItemMeta`] back into a harness wire [`TestDescriptor`] for [`TestExecutor::run_test`].
#[must_use]
pub fn descriptor_from_item_meta(meta: &TestItemMeta) -> TestDescriptor {
    let ignore = match &meta.ignore {
        TestIgnore::Run => IgnoreSpec::Run,
        TestIgnore::Ignored => IgnoreSpec::Ignored,
        TestIgnore::IgnoredWithMessage(reason) => IgnoreSpec::IgnoredWithMessage(String::from(reason.as_str())),
    };
    let should_panic = match &meta.should_panic {
        TestShouldPanic::No => ShouldPanicSpec::No,
        TestShouldPanic::Yes => ShouldPanicSpec::Yes,
        TestShouldPanic::Expected(expected) => ShouldPanicSpec::YesWithMessage(String::from(expected.as_str())),
    };
    let test_type = match meta.kind {
        TestKind::Unit => TestType::UnitTest,
        TestKind::Integration => TestType::IntegrationTest,
        TestKind::Doc => TestType::DocTest,
        TestKind::Unknown => TestType::Unknown,
    };

    TestDescriptor {
        name: String::from(meta.name.as_str()),
        source_file: String::from(meta.source_file.as_str()),
        start_line: meta.source_line,
        start_col: 0,
        end_line: meta.source_line,
        end_col: 0,
        ignore,
        should_panic,
        test_type,
        is_bench: meta.is_bench,
    }
}
