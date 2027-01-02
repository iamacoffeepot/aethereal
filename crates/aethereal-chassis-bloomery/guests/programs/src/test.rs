//! Compound `run_tests` program: builds a crate's unit or integration WASM test module via Sabi, discovers tests via
//! `list_tests`, skips already-passing proofs under `RunPolicy::UseCachedPass`, executes remaining tests in parallel
//! across `TestRunner`'s pooled blocking workers via `run_test_batch`, and records one compact `ProofRecorded` batch
//! into `Journal` via `record_proof`.

use crate::branch::{CommitWorkspace, WorkspaceCommitted};
use crate::build::{
    ApplyTreeEdits, BuildCrateTarget, BuildQueued, BuildStatus, BuildTimeout, FilePatch, PlanCrateGraph, PlanMode,
    RequestBuild, TreeEditsApplied, WaitForBuild, apply_edits_and_resolve_crate_dir, clean_non_empty, crate_dir_leaf,
};
use crate::deploy::cap_diagnostics;
use aethereal_bloomery_build::{BuildGraph, BuildStatus as SabiBuildStatus};
use aethereal_bloomery_effects::tools::{CallToolEnv as _, CallToolRequest, ToolCallError};
use aethereal_bloomery_journal::{Ref, Seq, Symbol};
use aethereal_bloomery_program::{FaultError, program};
use aethereal_bloomery_proof::{
    CrateRoot, ProofClaim, ProofEvidence, ProofHealth, ProofKey, ProofKind, ProofScope, ProofVerdict, ProverKind,
};
use aethereal_bloomery_test::{IgnorePolicy, ListTests, RunTests, TestCaseOutcome, TestItemMeta, TestList, TestReport};
use aethereal_bloomery_tree::{Name, Tree, TreePath};
use aethereal_bloomery_views::{
    BuildQuery, BuildSnapshot, OwnedBranch, ProofCommitted, ProofQueryOutput, ProofTarget, QueryProofs, RecordProof,
};
use aethereal_data::{Plain, Str, text};
use alloc::vec::Vec;

/// Filter selecting which tests from a compiled module are targeted by [`RunTestsProgram`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.test_program.filter")]
pub enum TestFilter {
    /// Run every discovered non-benchmark test in the module.
    #[default]
    All,
    /// Run tests whose module-qualified name contains this substring.
    Substring(Str),
    /// Run only the test whose module-qualified name equals this exact string.
    Exact(Str),
}

impl TestFilter {
    fn matches(&self, name: &str) -> bool {
        match self {
            Self::All => true,
            Self::Substring(needle) => name.contains(needle.as_str()),
            Self::Exact(exact) => name == exact.as_str(),
        }
    }
}

/// Policy controlling whether tests already proven passing on `tree` in `ProofView` are skipped.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.test_program.run_policy")]
pub enum RunPolicy {
    /// Skip tests that already have `ProofHealth::Passed` for `(tree, item, Test, BloomeryWasm)` in `ProofView`.
    #[default]
    UseCachedPass,
    /// Execute every matching non-ignored test regardless of existing proofs (for verification or flake hunting).
    ForceRerun,
}

/// Which test target of a crate [`RunTestsProgram`] compiles and executes.
#[derive(Debug, Clone, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.test_program.suite_target")]
pub enum TestSuiteTarget {
    /// The crate's library unit tests (`PlanMode::UnitTests`).
    #[default]
    Unit,
    /// One named integration test under `tests/` (`PlanMode::IntegrationTest(name)`).
    Integration(Name),
}

/// Per-test execution timeout selection for [`RunTestsProgram`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.test_program.test_timeout")]
pub enum TestTimeout {
    /// Use `TestRunner`'s default per-test timeout (`10_000` ms).
    #[default]
    Default,
    /// Cap each individual test at this many milliseconds.
    Millis(u32),
}

/// Branch handling for [`RunTestsProgram`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.test_program.branch")]
pub enum TestBranch {
    /// Test directly against `tree` (plus any inline `edits`) without creating a branch commit.
    #[default]
    TreeOnly,
    /// Commit onto this agent's bound branch before compiling and testing.
    Owned,
    /// Commit onto an explicit branch symbol (verified against `owned_branch`) before compiling and testing.
    Named(Str),
}

/// Journal commit sequence recorded for a test batch, if any claims were appended.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.test_program.proof_seq")]
pub enum ProofSeq {
    /// No new `ProofRecorded` event was needed (for example every matching test was a cached pass).
    #[default]
    None,
    /// Journal sequence where the compact `ProofRecorded` batch committed.
    Committed(Seq),
}

/// Input of the compound `run_tests` program.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.test_program.run_tests")]
pub struct RunTestsInput {
    /// Workspace tree to test (bound automatically to the session's workspace slot when offered as a tool).
    pub tree: Ref<Tree>,
    /// Unforgeable actor branch ownership (required when committing onto a branch or auto-detecting `crate_dir`).
    pub owned_branch: Ref<OwnedBranch>,
    /// Whether to test directly against `tree` (`"TreeOnly"`) or commit onto `"Owned"` / `{"Named": "branch/..."}`.
    pub branch: TestBranch,
    /// Crate directory target (`"AutoDetect"` or `{"CrateDir": "crates/..."}`).
    pub crate_dir: BuildCrateTarget,
    /// Unit tests or a named integration test (`"Unit"` or `{"Integration": "name"}`).
    pub suite: TestSuiteTarget,
    /// Name filter selecting which tests to run (`"All"`, `{"Substring": "..."}`, or `{"Exact": "..."}`).
    pub filter: TestFilter,
    /// Whether `#[ignore]` tests are skipped or executed (`"SkipIgnored"` or `"RunIgnored"`).
    pub ignore_policy: IgnorePolicy,
    /// Whether already-passing tests in `ProofView` are reused (`"UseCachedPass"`) or re-executed (`"ForceRerun"`).
    pub run_policy: RunPolicy,
    /// Ordered inline file edits to apply before compiling and testing (pass `[]` for none).
    pub edits: Vec<FilePatch>,
    /// Maximum wait timeout for Sabi compilation (`"Default"` or `{"Millis": 120000}`).
    pub build_timeout: BuildTimeout,
    /// Per-test execution timeout (`"Default"` or `{"Millis": 10000}`).
    pub test_timeout: TestTimeout,
}

/// Diagnostic summary of one failing, timed-out, out-of-memory, or trapped test case.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.test_program.failure_detail")]
pub struct TestFailureDetail {
    /// Module-qualified test name.
    pub name: Str,
    /// Source file path recorded by `rustc --test`.
    pub source_file: Str,
    /// 1-based start line number.
    pub source_line: u32,
    /// Failure, timeout, memory-limit, or trap diagnostic text.
    pub message: Str,
}

/// Execution outcome returned by [`RunTestsProgram`].
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.test_program.outcome")]
pub enum RunTestsOutcome {
    /// Test compilation succeeded and every matching test was resolved (executed, ignored, or cached).
    Completed {
        tree: Ref<Tree>,
        crate_dir: Str,
        passed: u32,
        failed: u32,
        ignored: u32,
        cached: u32,
        total_duration_millis: u32,
        failures: Vec<TestFailureDetail>,
        proof_seq: ProofSeq,
    },
    /// Compiling the WASM test module via Sabi failed before any tests could run.
    BuildFailed { tree: Ref<Tree>, crate_dir: Str, build: Seq, failed_crate: Str, detail: Str, diagnostics: Str },
    /// Planning or queueing the WASM test build was refused before compilation started; any inline edits remain in
    /// `new_tree`.
    BuildRefused { tree: Ref<Tree>, crate_dir: Str, detail: Str },
    /// Waiting for Sabi to compile the test module timed out.
    BuildTimedOut { tree: Ref<Tree>, crate_dir: Str, build: Seq },
}

/// Result of [`RunTestsProgram`]: always returns `new_tree`, `edits_applied`, resolved `crate_dir`, and [`RunTestsOutcome`].
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.test_program.output")]
pub struct RunTestsOutput {
    /// Workspace tree after applying any inline `edits`.
    pub new_tree: Ref<Tree>,
    /// Number of files modified by inline `edits`.
    pub edits_applied: u32,
    /// Resolved crate directory tested.
    pub crate_dir: Str,
    /// Test execution or build failure outcome.
    pub outcome: RunTestsOutcome,
}

/// Compile a crate's unit or integration tests to `wasm32-unknown-unknown` via Sabi, run matching tests in parallel on
/// Bloomery's pooled Wasmtime `TestRunner`, reuse passing proofs from `ProofView` under `UseCachedPass`, and record
/// fine-grained `ProofRecorded` claims into `Journal`.
#[program(name = "bloomery.test.run_tests", effects = CallToolRequest, as = RunTestsProgram)]
pub async fn run_tests(input: &RunTestsInput, env: &mut Env<_>) -> Result<RunTestsOutput, FaultError> {
    let (target_tree, edits_applied, crate_dir) = resolve_target_tree_and_crate_dir(input, env).await?;

    let mode = match &input.suite {
        TestSuiteTarget::Unit => PlanMode::UnitTests,
        TestSuiteTarget::Integration(name) => PlanMode::IntegrationTest(name.clone()),
    };
    let graph: BuildGraph =
        match env.call_typed(&PlanCrateGraph { tree: target_tree, crate_dir: crate_dir.clone(), mode }).await {
            Ok(graph) => graph,
            Err(ToolCallError::Refused(detail)) => {
                return Ok(RunTestsOutput {
                    new_tree: target_tree,
                    edits_applied,
                    crate_dir: crate_dir.clone(),
                    outcome: RunTestsOutcome::BuildRefused { tree: target_tree, crate_dir, detail },
                });
            }
            Err(other) => return Err(other.into()),
        };
    let target = graph.target.clone();

    let wasm = match compile_or_hit_build_cache(target_tree, target, graph, input.build_timeout, env).await? {
        CompiledTestWasm::Ready(wasm) => wasm,
        CompiledTestWasm::Failed { build, failed_crate, detail, diagnostics } => {
            return Ok(RunTestsOutput {
                new_tree: target_tree,
                edits_applied,
                crate_dir: crate_dir.clone(),
                outcome: RunTestsOutcome::BuildFailed {
                    tree: target_tree,
                    crate_dir,
                    build,
                    failed_crate,
                    detail,
                    diagnostics,
                },
            });
        }
        CompiledTestWasm::Refused { detail } => {
            return Ok(RunTestsOutput {
                new_tree: target_tree,
                edits_applied,
                crate_dir: crate_dir.clone(),
                outcome: RunTestsOutcome::BuildRefused { tree: target_tree, crate_dir, detail },
            });
        }
        CompiledTestWasm::TimedOut { build } => {
            return Ok(RunTestsOutput {
                new_tree: target_tree,
                edits_applied,
                crate_dir: crate_dir.clone(),
                outcome: RunTestsOutcome::BuildTimedOut { tree: target_tree, crate_dir, build },
            });
        }
    };

    let manifest: TestList = env.call_typed(&ListTests { wasm }).await?;
    let matching: Vec<&TestItemMeta> =
        manifest.tests.iter().filter(|meta| !meta.is_bench && input.filter.matches(meta.name.as_str())).collect();

    let crate_root = parse_crate_root(crate_dir.as_str())?;
    let existing_proofs = match input.run_policy {
        RunPolicy::UseCachedPass => {
            let query = QueryProofs { target: ProofTarget::Tree(target_tree), required: Vec::new() };
            let output: ProofQueryOutput = env.call_typed(&query).await?;
            ProofCacheState::Loaded(output.proofs)
        }
        RunPolicy::ForceRerun => ProofCacheState::Bypassed,
    };

    let mut cached = 0u32;
    let mut ignored = 0u32;
    let mut to_run_indices = Vec::new();
    let mut to_run_meta: Vec<&TestItemMeta> = Vec::new();
    let mut claims = Vec::new();

    for meta in matching {
        let key = proof_key_for_test(&crate_root, &input.suite, meta.name.as_str());
        let already_passed = match &existing_proofs {
            ProofCacheState::Loaded(proofs) => matches!(proofs.health(&key), ProofHealth::Passed { .. }),
            ProofCacheState::Bypassed => false,
        };
        if already_passed {
            cached = cached.saturating_add(1);
            continue;
        }

        if input.ignore_policy == IgnorePolicy::SkipIgnored && meta.ignore.is_ignored() {
            ignored = ignored.saturating_add(1);
            let reason = if meta.ignore.reason().is_empty() {
                Str::from_static("ignored")
            } else {
                meta.ignore.reason()
            };
            claims.push(ProofClaim { key, verdict: ProofVerdict::Skipped { reason }, duration_millis: 0 });
            continue;
        }

        to_run_indices.push(meta.index);
        to_run_meta.push(meta);
    }

    let mut passed = 0u32;
    let mut failed = 0u32;
    let mut total_duration_millis = 0u32;
    let mut failures = Vec::new();

    if !to_run_indices.is_empty() {
        let timeout_millis = match input.test_timeout {
            TestTimeout::Default => 0,
            TestTimeout::Millis(millis) => millis,
        };
        let batch_req = RunTests {
            wasm,
            tests: to_run_indices,
            ignore_policy: input.ignore_policy,
            timeout_millis,
            memory_limit_bytes: 0,
        };
        let report: TestReport = env.call_typed(&batch_req).await?;
        total_duration_millis = report.total_duration_millis;

        for (meta, case) in to_run_meta.into_iter().zip(report.cases) {
            let key = proof_key_for_test(&crate_root, &input.suite, meta.name.as_str());
            match case.outcome {
                TestCaseOutcome::Passed => {
                    passed = passed.saturating_add(1);
                    claims.push(ProofClaim {
                        key,
                        verdict: ProofVerdict::Passed,
                        duration_millis: case.duration_millis,
                    });
                }
                TestCaseOutcome::Ignored { reason } => {
                    ignored = ignored.saturating_add(1);
                    let reason = if reason.is_empty() {
                        Str::from_static("ignored")
                    } else {
                        reason
                    };
                    claims.push(ProofClaim {
                        key,
                        verdict: ProofVerdict::Skipped { reason },
                        duration_millis: case.duration_millis,
                    });
                }
                TestCaseOutcome::Failed { message } => {
                    failed = failed.saturating_add(1);
                    failures.push(TestFailureDetail {
                        name: case.name,
                        source_file: case.source_file,
                        source_line: case.source_line,
                        message: message.clone(),
                    });
                    claims.push(ProofClaim {
                        key,
                        verdict: ProofVerdict::Failed { detail: message },
                        duration_millis: case.duration_millis,
                    });
                }
                TestCaseOutcome::TimedOut => {
                    failed = failed.saturating_add(1);
                    let message = Str::from_static("test timed out");
                    failures.push(TestFailureDetail {
                        name: case.name,
                        source_file: case.source_file,
                        source_line: case.source_line,
                        message: message.clone(),
                    });
                    claims.push(ProofClaim {
                        key,
                        verdict: ProofVerdict::Failed { detail: message },
                        duration_millis: case.duration_millis,
                    });
                }
                TestCaseOutcome::OutOfMemory => {
                    failed = failed.saturating_add(1);
                    let message = Str::from_static("test exceeded linear memory limit");
                    failures.push(TestFailureDetail {
                        name: case.name,
                        source_file: case.source_file,
                        source_line: case.source_line,
                        message: message.clone(),
                    });
                    claims.push(ProofClaim {
                        key,
                        verdict: ProofVerdict::Failed { detail: message },
                        duration_millis: case.duration_millis,
                    });
                }
                TestCaseOutcome::Trapped { message } => {
                    failed = failed.saturating_add(1);
                    failures.push(TestFailureDetail {
                        name: case.name,
                        source_file: case.source_file,
                        source_line: case.source_line,
                        message: message.clone(),
                    });
                    claims.push(ProofClaim {
                        key,
                        verdict: ProofVerdict::Failed { detail: message },
                        duration_millis: case.duration_millis,
                    });
                }
            }
        }
    }

    let proof_seq = if claims.is_empty() {
        ProofSeq::None
    } else {
        let committed: ProofCommitted =
            env.call_typed(&RecordProof { tree: target_tree, claims, evidence: ProofEvidence::None }).await?;
        ProofSeq::Committed(committed.seq)
    };

    Ok(RunTestsOutput {
        new_tree: target_tree,
        edits_applied,
        crate_dir: crate_dir.clone(),
        outcome: RunTestsOutcome::Completed {
            tree: target_tree,
            crate_dir,
            passed,
            failed,
            ignored,
            cached,
            total_duration_millis,
            failures,
            proof_seq,
        },
    })
}

enum ProofCacheState {
    Loaded(aethereal_bloomery_proof::TreeProofs),
    Bypassed,
}

enum CompiledTestWasm {
    Ready(Ref<aethereal_bloomery_journal::Blob>),
    Failed { build: Seq, failed_crate: Str, detail: Str, diagnostics: Str },
    Refused { detail: Str },
    TimedOut { build: Seq },
}

async fn resolve_target_tree_and_crate_dir(
    input: &RunTestsInput,
    env: &mut aethereal_bloomery_program::Env<aethereal_bloomery_program::Sampled<(CallToolRequest,)>>,
) -> Result<(Ref<Tree>, u32, Str), FaultError> {
    let explicit_crate_dir = match &input.crate_dir {
        BuildCrateTarget::CrateDir(dir) => Some(dir),
        BuildCrateTarget::AutoDetect => None,
    };
    let inline_edits = (!input.edits.is_empty()).then_some(input.edits.as_slice());

    match &input.branch {
        TestBranch::TreeOnly => {
            if let Some(dir) = explicit_crate_dir.and_then(clean_non_empty) {
                if let Some(edits) = inline_edits {
                    let applied: TreeEditsApplied =
                        env.call_typed(&ApplyTreeEdits { tree: input.tree, edits: edits.to_vec() }).await?;
                    return Ok((applied.new_tree, applied.edits_applied, dir));
                }
                return Ok((input.tree, 0, dir));
            }
            let owned = env.read(input.owned_branch).await?;
            apply_edits_and_resolve_crate_dir(input.tree, inline_edits, explicit_crate_dir, owned, env).await
        }
        TestBranch::Owned | TestBranch::Named(_) => {
            let owned = env.read(input.owned_branch).await?;
            let branch_str = match &input.branch {
                TestBranch::Named(explicit) => match clean_non_empty(explicit) {
                    Some(clean) => {
                        let sym = Symbol::parse(clean.as_str())
                            .map_err(|error| FaultError::new(text!("invalid branch `{clean}`: {error}")))?;
                        owned.check_write(sym).map_err(FaultError::new)?;
                        clean
                    }
                    None => Str::copy_str(owned.branch.as_str()),
                },
                TestBranch::Owned | TestBranch::TreeOnly => Str::copy_str(owned.branch.as_str()),
            };
            let (current_tree, edits_applied, crate_dir) =
                apply_edits_and_resolve_crate_dir(input.tree, inline_edits, explicit_crate_dir, owned, env).await?;
            let commit_req = CommitWorkspace {
                branch: branch_str,
                tree: current_tree,
                message: text!("Test {}", crate_dir_leaf(&crate_dir)),
                owned_branch: Some(owned),
            };
            let committed: WorkspaceCommitted = env.call_typed(&commit_req).await?;

            Ok((committed.tree, edits_applied, crate_dir))
        }
    }
}

async fn compile_or_hit_build_cache(
    tree: Ref<Tree>,
    target: Str,
    graph: BuildGraph,
    timeout: BuildTimeout,
    env: &mut aethereal_bloomery_program::Env<aethereal_bloomery_program::Sampled<(CallToolRequest,)>>,
) -> Result<CompiledTestWasm, FaultError> {
    let cache_query = BuildStatus { query: BuildQuery::CompletedForTree { tree, target } };
    let cached_snapshot: BuildSnapshot = match env.call_typed(&cache_query).await {
        Ok(snapshot) => snapshot,
        Err(ToolCallError::Refused(detail)) => return Ok(CompiledTestWasm::Refused { detail }),
        Err(other) => return Err(other.into()),
    };
    if let Some(entry) = cached_snapshot.ended.into_iter().next_back() {
        match entry.record.status {
            SabiBuildStatus::Completed { wasm, .. } => return Ok(CompiledTestWasm::Ready(wasm)),
            SabiBuildStatus::Running | SabiBuildStatus::Failed { .. } => {}
        }
    }

    let queued: BuildQueued = match env.call_typed(&RequestBuild { tree, graph }).await {
        Ok(queued) => queued,
        Err(ToolCallError::Refused(detail)) => return Ok(CompiledTestWasm::Refused { detail }),
        Err(other) => return Err(other.into()),
    };
    let timeout_millis = match timeout {
        BuildTimeout::Default => None,
        BuildTimeout::Millis(millis) => Some(millis),
    };
    let snapshot: BuildSnapshot = match env.call_typed(&WaitForBuild { build: queued.build, timeout_millis }).await {
        Ok(snapshot) => snapshot,
        Err(ToolCallError::Refused(detail)) => return Ok(CompiledTestWasm::Refused { detail }),
        Err(other) => return Err(other.into()),
    };
    let status = snapshot
        .ended
        .into_iter()
        .chain(snapshot.active)
        .chain(snapshot.queued)
        .find(|entry| entry.build == queued.build)
        .map(|entry| entry.record.status);

    match status {
        Some(SabiBuildStatus::Completed { wasm, .. }) => Ok(CompiledTestWasm::Ready(wasm)),
        Some(SabiBuildStatus::Failed { failed_crate, detail, diagnostics }) => Ok(CompiledTestWasm::Failed {
            build: queued.build,
            failed_crate,
            detail,
            diagnostics: cap_diagnostics(diagnostics),
        }),
        Some(SabiBuildStatus::Running) | None => Ok(CompiledTestWasm::TimedOut { build: queued.build }),
    }
}

fn parse_crate_root(crate_dir: &str) -> Result<CrateRoot, FaultError> {
    let trimmed = crate_dir.trim();
    if trimmed.is_empty() || trimmed == "." {
        return Ok(CrateRoot::RepoRoot);
    }
    let path = TreePath::parse(trimmed)
        .map_err(|error| FaultError::new(text!("invalid crate_dir `{trimmed}` for proof scope: {error}")))?;

    Ok(CrateRoot::Directory(path))
}

fn proof_key_for_test(crate_root: &CrateRoot, suite: &TestSuiteTarget, test_name: &str) -> ProofKey {
    let name = match suite {
        TestSuiteTarget::Unit => Str::copy_str(test_name),
        TestSuiteTarget::Integration(suite_name) => text!("{}::{test_name}", suite_name.as_str()),
    };

    ProofKey {
        scope: ProofScope::Item { crate_root: crate_root.clone(), name },
        kind: ProofKind::Test,
        prover: ProverKind::BloomeryWasm,
    }
}
