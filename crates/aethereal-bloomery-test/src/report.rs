//! Structured test execution outcomes and migratable [`TestReport`] evidence artifacts.

use aethereal_bloomery_journal::{Blob, Ref};
use aethereal_data::{Migrate, Plain, Str};
use alloc::vec::Vec;

/// Outcome of executing one test case inside the WASM test runner.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.test.case_outcome")]
pub enum TestCaseOutcome {
    /// The test completed without failing (or panicked matching its `#[should_panic]` expectation).
    Passed,
    /// The test failed an assertion, returned `Err`, or did not satisfy `#[should_panic]`.
    Failed {
        /// Diagnostic failure or panic text captured from the test.
        message: Str,
    },
    /// The test was skipped because it carried `#[ignore]` and `IgnorePolicy::SkipIgnored` was active.
    Ignored {
        /// Optional ignore reason from `#[ignore = "..."]`, or empty when none was given.
        reason: Str,
    },
    /// The test exceeded its per-test wall-clock timeout and was interrupted via epoch cancellation.
    TimedOut,
    /// The test exhausted its per-test linear memory limit.
    OutOfMemory,
    /// The test aborted with a WebAssembly trap without a captured Rust panic message.
    Trapped {
        /// Trap diagnostic detail reported by the WebAssembly runtime.
        message: Str,
    },
}

impl TestCaseOutcome {
    /// Whether this outcome counts as a passing test.
    #[must_use]
    pub const fn is_passed(&self) -> bool {
        matches!(self, Self::Passed)
    }

    /// Whether this outcome counts as an ignored test.
    #[must_use]
    pub const fn is_ignored(&self) -> bool {
        matches!(self, Self::Ignored { .. })
    }
}

/// Result record for one test case executed or skipped by [`TestRunner`](crate::TestRunner).
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.test.case_record")]
pub struct TestCaseRecord {
    /// Module-qualified test name reported by the test harness.
    pub name: Str,
    /// Source file path recorded by `rustc --test`.
    pub source_file: Str,
    /// 1-based start line recorded by `rustc --test`.
    pub source_line: u32,
    /// Observed wall-clock duration of this test case in milliseconds.
    pub duration_millis: u32,
    /// Execution outcome of this test case.
    pub outcome: TestCaseOutcome,
}

/// Compact structured test report suitable for staging as a cited artifact in `ProofEvidence::Artifact`.
#[derive(Debug, Clone, PartialEq, Eq, Plain, Migrate)]
#[kind(name = "bloomery.test.report")]
pub struct TestReport {
    /// Compiled WASM test module blob these results were produced from.
    pub wasm: Ref<Blob>,
    /// Per-test outcomes in the exact order requested by the caller.
    pub cases: Vec<TestCaseRecord>,
    /// Total wall-clock duration of the batch in milliseconds.
    pub total_duration_millis: u32,
}

#[cfg(test)]
mod tests {
    use super::*;
    use aethereal_bloomery_journal::Batch;
    use aethereal_data::{Budget, from_bytes, text, to_bytes};
    use alloc::vec;

    #[test]
    fn test_report_round_trips_every_outcome_variant_through_plain() {
        // Catches broken Plain/Migrate layout or dropped variant fields across all TestCaseOutcome variants.
        let mut batch = Batch::new();
        let wasm = batch.stage(&Blob(vec![0, 97, 115, 109])).expect("stage wasm blob");
        let report = TestReport {
            wasm,
            cases: vec![
                TestCaseRecord {
                    name: text!("math::adds"),
                    source_file: text!("src/lib.rs"),
                    source_line: 10,
                    duration_millis: 2,
                    outcome: TestCaseOutcome::Passed,
                },
                TestCaseRecord {
                    name: text!("math::fails"),
                    source_file: text!("src/lib.rs"),
                    source_line: 20,
                    duration_millis: 4,
                    outcome: TestCaseOutcome::Failed { message: text!("assertion failed") },
                },
                TestCaseRecord {
                    name: text!("math::slow"),
                    source_file: text!("src/lib.rs"),
                    source_line: 30,
                    duration_millis: 0,
                    outcome: TestCaseOutcome::Ignored { reason: text!("too slow") },
                },
                TestCaseRecord {
                    name: text!("math::hangs"),
                    source_file: text!("src/lib.rs"),
                    source_line: 40,
                    duration_millis: 100,
                    outcome: TestCaseOutcome::TimedOut,
                },
                TestCaseRecord {
                    name: text!("math::oom"),
                    source_file: text!("src/lib.rs"),
                    source_line: 50,
                    duration_millis: 15,
                    outcome: TestCaseOutcome::OutOfMemory,
                },
                TestCaseRecord {
                    name: text!("math::trap"),
                    source_file: text!("src/lib.rs"),
                    source_line: 60,
                    duration_millis: 1,
                    outcome: TestCaseOutcome::Trapped { message: text!("unreachable") },
                },
            ],
            total_duration_millis: 122,
        };

        let bytes = to_bytes(&report).expect("encode TestReport");
        let decoded: TestReport = from_bytes(&bytes, &mut Budget::new(16 * 1024)).expect("decode TestReport");
        assert_eq!(decoded, report);
    }
}
