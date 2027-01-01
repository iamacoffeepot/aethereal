//! Zero-dependency drop-in replacement for Rust's `libtest` (`--crate-name test`) used when Bloomery builds and runs
//! `wasm32-unknown-unknown` unit and integration tests inside Wasmtime.
//!
//! This crate intentionally depends only on `std` / `core` / `alloc`: because it is linked as `test` into every crate
//! compiled with `rustc --test` (including foundational crates such as `aethereal-data` and `aethereal-actor`), any
//! workspace dependency would form a dependency cycle.
//!
//! The [`wire`] module compiles identically on both `wasm32` and host targets so the host test runner decodes manifests
//! and outcomes with the exact same codec.

#[cfg(target_arch = "wasm32")]
mod exports;
pub mod wire;

use std::process::Termination;
use std::sync::Mutex;
use wire::{IgnoreSpec, ShouldPanicSpec, TestDescriptor, TestManifest};

pub use TestFn::*;
pub use TestName::*;
pub use std::process::ExitCode;

/// Registration state of the compiler-synthesized static test table.
#[derive(Clone, Copy)]
enum Registration {
    Uninitialized,
    Registered(&'static [&'static TestDescAndFn]),
}

/// Registered static test descriptors handed to [`test_main_env_args`] or [`test_main_env_args_abort`].
static REGISTERED_TESTS: Mutex<Registration> = Mutex::new(Registration::Uninitialized);

/// Kind of test recorded by `rustc --test`.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum TestType {
    /// A unit test inside a library or binary crate.
    UnitTest,
    /// An integration test under `tests/`.
    IntegrationTest,
    /// A documentation test.
    DocTest,
    /// A test whose origin was not classified.
    Unknown,
}

/// Panic expectation recorded by `#[should_panic]`.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum ShouldPanic {
    /// The test must complete without panicking.
    No,
    /// The test must panic with any payload.
    Yes,
    /// The test must panic with a message containing this substring.
    YesWithMessage(&'static str),
}

/// Name of a registered test.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TestName {
    /// Static test name emitted by `rustc --test`.
    StaticTestName(&'static str),
    /// Dynamically constructed test name.
    DynTestName(String),
}

impl TestName {
    /// Borrows the test name as a string slice.
    #[must_use]
    pub fn as_slice(&self) -> &str {
        match self {
            Self::StaticTestName(name) => name,
            Self::DynTestName(name) => name.as_str(),
        }
    }
}

/// Stub benchmark harness type required by the `rustc --test` surface.
#[derive(Debug)]
pub struct Bencher;

/// Entrypoint function for a test or benchmark emitted by `rustc --test`.
#[derive(Clone)]
pub enum TestFn {
    /// Plain unit or integration test function.
    StaticTestFn(fn() -> Result<(), String>),
    /// Benchmark function.
    StaticBenchFn(fn(&mut Bencher) -> Result<(), String>),
}

/// Metadata emitted by `rustc --test` for one test item.
///
/// Field names and types match `rustc_builtin_macros::test` for Rust 1.100.1 verbatim.
#[derive(Clone, Debug)]
pub struct TestDesc {
    /// Module-qualified test name.
    pub name: TestName,
    /// Whether the test carries `#[ignore]`.
    pub ignore: bool,
    /// Optional reason string from `#[ignore = "..."]` (required verbatim by `rustc_builtin_macros::test`).
    pub ignore_message: Option<&'static str>,
    /// Source file path.
    pub source_file: &'static str,
    /// 1-based start line.
    pub start_line: usize,
    /// 1-based start column.
    pub start_col: usize,
    /// 1-based end line.
    pub end_line: usize,
    /// 1-based end column.
    pub end_col: usize,
    /// Whether the test expects compilation failure (doctests only).
    pub compile_fail: bool,
    /// Whether the test is marked `no_run` (doctests only).
    pub no_run: bool,
    /// Whether the test is expected to panic.
    pub should_panic: ShouldPanic,
    /// Category of the test.
    pub test_type: TestType,
}

/// Pair of test metadata and executable function emitted in `rustc --test`'s static test table.
pub struct TestDescAndFn {
    /// Test metadata.
    pub desc: TestDesc,
    /// Executable test or benchmark function.
    pub testfn: TestFn,
}

/// Converts a test's [`Termination`] return value into the `Result<(), String>` expected by [`TestFn::StaticTestFn`].
pub fn assert_test_result<T: Termination>(result: T) -> Result<(), String> {
    let code = result.report();
    if code == ExitCode::SUCCESS {
        Ok(())
    } else {
        Err(format!(
            "the test returned a termination value with a non-zero status code ({code:?}) which indicates a failure"
        ))
    }
}

/// Registers `tests` for later inspection and execution by the WASM exports.
#[must_use]
pub fn test_main_env_args(tests: &[&'static TestDescAndFn]) -> ExitCode {
    let leaked: &'static [&'static TestDescAndFn] = Box::leak(tests.to_vec().into_boxed_slice());
    let mut guard = REGISTERED_TESTS.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    *guard = Registration::Registered(leaked);

    ExitCode::SUCCESS
}

/// `panic = "abort"` entrypoint emitted by `rustc --test` on `wasm32-unknown-unknown`.
#[must_use]
pub fn test_main_env_args_abort(tests: &[&'static TestDescAndFn]) -> ExitCode {
    test_main_env_args(tests)
}

/// Static entrypoint emitted by `rustc 1.97` `--test` when building tests without `env::args`.
pub fn test_main_static(tests: &[&'static TestDescAndFn]) {
    let _ = test_main_env_args(tests);
}

/// `panic = "abort"` static entrypoint emitted by `rustc 1.97` `--test` on `wasm32-unknown-unknown`.
pub fn test_main_static_abort(tests: &[&'static TestDescAndFn]) {
    let _ = test_main_env_args(tests);
}

/// Returns the currently registered static test slice, if [`test_main_env_args`] has run.
#[must_use]
pub fn registered_tests() -> Option<&'static [&'static TestDescAndFn]> {
    match *REGISTERED_TESTS.lock().unwrap_or_else(std::sync::PoisonError::into_inner) {
        Registration::Uninitialized => None,
        Registration::Registered(tests) => Some(tests),
    }
}

/// Converts a registered `rustc --test` slice into the serializable [`TestManifest`].
#[must_use]
pub fn manifest_from_tests(tests: &[&'static TestDescAndFn]) -> TestManifest {
    let entries = tests
        .iter()
        .map(|entry| {
            let desc = &entry.desc;
            let ignore = match (desc.ignore, desc.ignore_message) {
                (false, _) => IgnoreSpec::Run,
                (true, None) => IgnoreSpec::Ignored,
                (true, Some(reason)) => IgnoreSpec::IgnoredWithMessage(String::from(reason)),
            };
            let should_panic = match desc.should_panic {
                ShouldPanic::No => ShouldPanicSpec::No,
                ShouldPanic::Yes => ShouldPanicSpec::Yes,
                ShouldPanic::YesWithMessage(expected) => ShouldPanicSpec::YesWithMessage(String::from(expected)),
            };

            TestDescriptor {
                name: String::from(desc.name.as_slice()),
                source_file: String::from(desc.source_file),
                start_line: u32::try_from(desc.start_line).unwrap_or(u32::MAX),
                start_col: u32::try_from(desc.start_col).unwrap_or(u32::MAX),
                end_line: u32::try_from(desc.end_line).unwrap_or(u32::MAX),
                end_col: u32::try_from(desc.end_col).unwrap_or(u32::MAX),
                ignore,
                should_panic,
                test_type: desc.test_type,
                is_bench: matches!(entry.testfn, TestFn::StaticBenchFn(_)),
            }
        })
        .collect();

    TestManifest { tests: entries }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wire::{TestRunResult, WireError, pack_ptr_len, unpack_ptr_len};

    fn ok_test() -> Result<(), String> {
        Ok(())
    }

    fn dummy_bench(_: &mut Bencher) -> Result<(), String> {
        Ok(())
    }

    #[test]
    fn ptr_len_packing_round_trips_extremes_and_typical_values() {
        // Catches bit-shift or masking errors between guest pointer packing and host unpacking.
        let cases = [(0u32, 0u32), (1, 2), (0x0010_4000, 4096), (u32::MAX, 0), (0, u32::MAX), (u32::MAX, u32::MAX)];
        for (ptr, len) in cases {
            let packed = pack_ptr_len(ptr, len);
            assert_eq!(unpack_ptr_len(packed), (ptr, len));
        }
    }

    #[test]
    fn assert_test_result_distinguishes_success_and_failure_terminations() {
        // Catches inverted exit code checks in `assert_test_result` for `()` and `Result` tests.
        assert_eq!(assert_test_result(()), Ok(()));
        assert_eq!(assert_test_result(Ok::<(), &str>(())), Ok(()));
        assert_eq!(assert_test_result(ExitCode::SUCCESS), Ok(()));
        assert!(assert_test_result(ExitCode::FAILURE).is_err());
        assert!(assert_test_result(Err::<(), &str>("boom")).is_err());
    }

    #[test]
    fn manifest_from_tests_and_wire_codec_round_trip_every_variant() {
        // Catches mismatched tags, truncated UTF-8 strings, or dropped ignore/should_panic metadata across wire
        // encoding and decoding.
        static PASS_TEST: TestDescAndFn = TestDescAndFn {
            desc: TestDesc {
                name: StaticTestName("math::adds_safely"),
                ignore: false,
                ignore_message: None,
                source_file: "src/math.rs",
                start_line: 10,
                start_col: 1,
                end_line: 15,
                end_col: 2,
                compile_fail: false,
                no_run: false,
                should_panic: ShouldPanic::No,
                test_type: TestType::UnitTest,
            },
            testfn: StaticTestFn(ok_test),
        };
        static PANIC_TEST: TestDescAndFn = TestDescAndFn {
            desc: TestDesc {
                name: StaticTestName("utf8::rejects_invalid_日本語"),
                ignore: true,
                ignore_message: Some("slow on wasm"),
                source_file: "tests/integration.rs",
                start_line: 42,
                start_col: 5,
                end_line: 50,
                end_col: 6,
                compile_fail: false,
                no_run: false,
                should_panic: ShouldPanic::YesWithMessage("expected boom"),
                test_type: TestType::IntegrationTest,
            },
            testfn: StaticTestFn(ok_test),
        };
        static BENCH_TEST: TestDescAndFn = TestDescAndFn {
            desc: TestDesc {
                name: StaticTestName("bench::hot_loop"),
                ignore: true,
                ignore_message: None,
                source_file: "benches/hot.rs",
                start_line: 1,
                start_col: 1,
                end_line: 3,
                end_col: 1,
                compile_fail: false,
                no_run: false,
                should_panic: ShouldPanic::Yes,
                test_type: TestType::Unknown,
            },
            testfn: StaticBenchFn(dummy_bench),
        };

        let table: &[&'static TestDescAndFn] = &[&PASS_TEST, &PANIC_TEST, &BENCH_TEST];
        assert_eq!(test_main_env_args_abort(table), ExitCode::SUCCESS);
        let registered = registered_tests().unwrap_or_else(|| panic!("tests should be registered"));
        assert_eq!(registered.len(), 3);

        let manifest = manifest_from_tests(registered);
        let encoded = manifest.encode();
        let decoded = TestManifest::decode(&encoded).unwrap_or_else(|error| panic!("manifest decodes: {error}"));
        assert_eq!(decoded, manifest);
        assert_eq!(decoded.tests[0].ignore, IgnoreSpec::Run);
        assert_eq!(decoded.tests[1].ignore, IgnoreSpec::IgnoredWithMessage(String::from("slow on wasm")));
        assert_eq!(decoded.tests[1].should_panic, ShouldPanicSpec::YesWithMessage(String::from("expected boom")));
        assert!(decoded.tests[2].is_bench);
        assert_eq!(decoded.tests[2].ignore, IgnoreSpec::Ignored);
        assert_eq!(decoded.tests[2].should_panic, ShouldPanicSpec::Yes);

        let mut with_trailing = encoded.clone();
        with_trailing.push(0xAA);
        assert_eq!(TestManifest::decode(&with_trailing), Err(WireError::TrailingBytes(1)));

        assert_eq!(TestManifest::decode(&encoded[..encoded.len() - 1]), Err(WireError::Truncated));
    }

    #[test]
    fn test_run_result_round_trips_and_rejects_malformed_bytes() {
        // Catches run-result discriminant mismatches or unchecked trailing/invalid bytes.
        let cases = [
            TestRunResult::Passed,
            TestRunResult::ReturnedErr(String::from("assertion failed: café")),
            TestRunResult::OutOfBounds,
        ];
        for expected in cases {
            let bytes = expected.encode();
            let decoded = TestRunResult::decode(&bytes).unwrap_or_else(|error| panic!("result decodes: {error}"));
            assert_eq!(decoded, expected);
        }

        assert_eq!(TestRunResult::decode(&[]), Err(WireError::Truncated));
        assert_eq!(TestRunResult::decode(&[99]), Err(WireError::InvalidTag(99)));
        assert_eq!(TestRunResult::decode(&[0, 1]), Err(WireError::TrailingBytes(1)));
        assert_eq!(TestRunResult::decode(&[1, 2, 0, 0, 0, 0xFF, 0xFE]), Err(WireError::InvalidUtf8));
    }
}
