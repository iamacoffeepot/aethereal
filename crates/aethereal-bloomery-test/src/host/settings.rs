//! Configuration settings and validated execution bounds for [`TestRunner`](crate::TestRunner).

use aethereal_data::{Plain, Str, text};
use alloc::string::String;
use core::error::Error;
use core::fmt;

/// Default per-test wall-clock timeout in milliseconds (`10_000` ms).
pub const DEFAULT_TIMEOUT_MILLIS: u32 = 10_000;

/// Default per-test linear memory limit in bytes (`64 MiB`).
pub const DEFAULT_MEMORY_LIMIT_BYTES: u32 = 64 << 20;

/// Hard maximum per-test timeout in milliseconds (`60_000` ms).
const DEFAULT_MAX_TIMEOUT_MILLIS: u32 = 60_000;

/// Default maximum per-test linear memory limit in bytes (`256 MiB`).
const DEFAULT_MAX_MEMORY_LIMIT_BYTES: u32 = 256 << 20;

/// Default maximum WebAssembly call stack per test in bytes (`2 MiB`).
const DEFAULT_MAX_WASM_STACK_BYTES: u64 = 2 << 20;

/// Default maximum concurrent test workers running across `BlockingCrew`.
const DEFAULT_CONCURRENT_TESTS: u32 = 8;

/// Default maximum compiled test modules retained in the host cache.
const DEFAULT_COMPILED_MODULES: u32 = 16;

/// Configuration section `test_runner` controlling concurrency, memory, timeout, and module caching bounds.
#[derive(Plain, Debug, Clone, PartialEq, Eq)]
#[kind(name = "bloomery.test.settings")]
#[settings]
pub struct TestRunnerSettings {
    /// Maximum number of `TestWorker` instances running concurrently on `BlockingCrew`.
    #[flag]
    pub most_concurrent_tests: u32,
    /// Default per-test wall-clock timeout in milliseconds when a request passes `0`.
    #[flag]
    pub default_timeout_millis: u32,
    /// Maximum per-test wall-clock timeout in milliseconds a request may ask for.
    #[flag]
    pub max_timeout_millis: u32,
    /// Default per-test linear memory limit in bytes when a request passes `0`.
    #[flag]
    pub default_memory_limit_bytes: u32,
    /// Maximum per-test linear memory limit in bytes a request may ask for.
    #[flag]
    pub max_memory_limit_bytes: u32,
    /// Maximum WebAssembly call stack depth in bytes for each test instance.
    #[flag]
    pub max_wasm_stack_bytes: u64,
    /// Maximum compiled test modules cached in memory by the runner and its executor.
    #[flag]
    pub most_compiled_modules: u32,
    /// Optional directory where the native executor persists precompiled `.cwasm` test modules; disabled when empty.
    #[flag]
    pub cache_dir: String,
}

impl Default for TestRunnerSettings {
    fn default() -> Self {
        Self {
            most_concurrent_tests: DEFAULT_CONCURRENT_TESTS,
            default_timeout_millis: DEFAULT_TIMEOUT_MILLIS,
            max_timeout_millis: DEFAULT_MAX_TIMEOUT_MILLIS,
            default_memory_limit_bytes: DEFAULT_MEMORY_LIMIT_BYTES,
            max_memory_limit_bytes: DEFAULT_MAX_MEMORY_LIMIT_BYTES,
            max_wasm_stack_bytes: DEFAULT_MAX_WASM_STACK_BYTES,
            most_compiled_modules: DEFAULT_COMPILED_MODULES,
            cache_dir: String::new(),
        }
    }
}

impl TestRunnerSettings {
    /// Validates these settings into [`TestRunnerBounds`].
    ///
    /// # Errors
    ///
    /// Returns [`Unfit`] when any required bound is zero or a default exceeds its ceiling.
    pub const fn bounds(&self) -> Result<TestRunnerBounds, Unfit> {
        if self.most_concurrent_tests == 0 {
            return Err(Unfit::Zero("most_concurrent_tests"));
        }
        if self.default_timeout_millis == 0 {
            return Err(Unfit::Zero("default_timeout_millis"));
        }
        if self.max_timeout_millis == 0 {
            return Err(Unfit::Zero("max_timeout_millis"));
        }
        if self.default_timeout_millis > self.max_timeout_millis {
            return Err(Unfit::ExceedsCeiling { field: "default_timeout_millis", ceiling: "max_timeout_millis" });
        }
        if self.default_memory_limit_bytes == 0 {
            return Err(Unfit::Zero("default_memory_limit_bytes"));
        }
        if self.max_memory_limit_bytes == 0 {
            return Err(Unfit::Zero("max_memory_limit_bytes"));
        }
        if self.default_memory_limit_bytes > self.max_memory_limit_bytes {
            return Err(Unfit::ExceedsCeiling {
                field: "default_memory_limit_bytes",
                ceiling: "max_memory_limit_bytes",
            });
        }
        if self.max_wasm_stack_bytes == 0 {
            return Err(Unfit::Zero("max_wasm_stack_bytes"));
        }
        if self.most_compiled_modules == 0 {
            return Err(Unfit::Zero("most_compiled_modules"));
        }

        Ok(TestRunnerBounds {
            most_concurrent_tests: self.most_concurrent_tests,
            default_timeout_millis: self.default_timeout_millis,
            max_timeout_millis: self.max_timeout_millis,
            default_memory_limit_bytes: self.default_memory_limit_bytes,
            max_memory_limit_bytes: self.max_memory_limit_bytes,
            most_compiled_modules: self.most_compiled_modules,
        })
    }
}

/// Validated execution bounds carried into [`TestRunner`](crate::TestRunner).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.test.bounds")]
pub struct TestRunnerBounds {
    /// Maximum number of concurrent test workers in flight.
    pub most_concurrent_tests: u32,
    /// Default per-test timeout in milliseconds.
    pub default_timeout_millis: u32,
    /// Maximum allowed per-test timeout in milliseconds.
    pub max_timeout_millis: u32,
    /// Default per-test linear memory limit in bytes.
    pub default_memory_limit_bytes: u32,
    /// Maximum allowed per-test linear memory limit in bytes.
    pub max_memory_limit_bytes: u32,
    /// Maximum compiled modules kept cached by the runner.
    pub most_compiled_modules: u32,
}

impl TestRunnerBounds {
    /// Resolves per-test limits from a request, substituting defaults for `0` and rejecting requests past the ceiling.
    ///
    /// # Errors
    ///
    /// Returns a diagnostic message when either requested limit exceeds its configured ceiling.
    pub fn resolve(&self, timeout_millis: u32, memory_limit_bytes: u32) -> Result<TestLimits, Str> {
        let timeout_millis = if timeout_millis == 0 {
            self.default_timeout_millis
        } else {
            timeout_millis
        };
        if timeout_millis > self.max_timeout_millis {
            return Err(text!(
                "requested timeout_millis {timeout_millis} exceeds max_timeout_millis {}",
                self.max_timeout_millis
            ));
        }
        let memory_limit_bytes = if memory_limit_bytes == 0 {
            self.default_memory_limit_bytes
        } else {
            memory_limit_bytes
        };
        if memory_limit_bytes > self.max_memory_limit_bytes {
            return Err(text!(
                "requested memory_limit_bytes {memory_limit_bytes} exceeds max_memory_limit_bytes {}",
                self.max_memory_limit_bytes
            ));
        }

        Ok(TestLimits { timeout_millis, memory_limit_bytes })
    }

    /// Default limits used when listing tests exported by a module.
    #[must_use]
    pub const fn list_limits(&self) -> TestLimits {
        TestLimits { timeout_millis: self.default_timeout_millis, memory_limit_bytes: self.default_memory_limit_bytes }
    }
}

/// Effective per-test resource limits handed to [`TestWorker`](crate::TestWorker) and [`TestExecutor`](crate::TestExecutor).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.test.limits")]
pub struct TestLimits {
    /// Per-test wall-clock timeout in milliseconds.
    pub timeout_millis: u32,
    /// Per-test linear memory ceiling in bytes.
    pub memory_limit_bytes: u32,
}

/// Why [`TestRunnerSettings::bounds`] rejected a configuration.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unfit {
    /// A positive setting was configured as zero.
    Zero(&'static str),
    /// A default value exceeded its paired maximum ceiling.
    ExceedsCeiling { field: &'static str, ceiling: &'static str },
}

impl fmt::Display for Unfit {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Zero(field) => write!(f, "test_runner.{field} must be greater than zero"),
            Self::ExceedsCeiling { field, ceiling } => {
                write!(f, "test_runner.{field} must not exceed test_runner.{ceiling}")
            }
        }
    }
}

impl Error for Unfit {}
