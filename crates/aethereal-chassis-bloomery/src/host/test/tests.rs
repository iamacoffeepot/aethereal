//! End-to-end integration tests for [`WasmTestExecutor`], [`NativeTestRunner`], [`TestTools`], and [`RunTestsProgram`]
//! against a real `rustc --target wasm32-unknown-unknown --test` module linked with `aethereal-bloomery-test-harness`.

#![allow(
    clippy::disallowed_methods,
    reason = "integration tests compile a temporary wasm32 test fixture via rustc and spin up isolated Scratch dirs"
)]

use crate::host::{NativeJournal, NativeReactors, NativeTestRunner};
use crate::runtime::proof::{ProofQueryOutput, ProofTarget, ProofTools, QueryProofs, RecordProof};
use crate::runtime::release::{ACTIVE_REACTORS, bundled_views_wasm};
use aethereal_actor::Answered;
use aethereal_bloomery_build::{
    BaseLayer, BuildGraph, BuildRecord, BuildRequested, BuildStatus as SabiBuildStatus, SabiToolchain, TestHarness,
};
use aethereal_bloomery_effects::tools::{CallToolRequest, ToolOutcome};
use aethereal_bloomery_journal::{
    Append, Appended, Batch, Blob, Cause, GetHead, HeadIs, Journal, JournalSettings, Ref, Seq, Symbol,
};
use aethereal_bloomery_program::{EffectResult, ResumeInput, Run, Step};
use aethereal_bloomery_programs::{
    BuildCrateTarget, BuildStatus, BuildTimeout, PlanCrateGraph, PlanMode, ProofSeq, RunPolicy, RunTestsInput,
    RunTestsOutcome, RunTestsOutput, RunTestsProgram, TestBranch, TestFilter, TestSuiteTarget, TestTimeout,
};
use aethereal_bloomery_proof::{CrateRoot, ProofHealth, ProofKey, ProofKind, ProofScope, ProverKind};
use aethereal_bloomery_reactor::{
    InspectReactors, ReactorRootPhase, ReactorSet, ReactorSettings, Reactors, ReactorsSnapshot, View, ViewName, ViewRef,
};
use aethereal_bloomery_test::{
    IgnorePolicy, ListTests, RunTests, TestCaseOutcome, TestList, TestReport, TestRunnerSettings, TestTools,
};
use aethereal_bloomery_tree::{Tree, TreePath};
use aethereal_bloomery_views::{BuildEntry, BuildQuery, BuildSnapshot, OwnedBranch, ProofView};
use aethereal_chassis_headless::Headless;
use aethereal_chassis_headless::guest::Runtime;
use aethereal_chassis_headless::scratch::Scratch;
use aethereal_data::{Budget, Kind, KindId, Str, from_bytes, text, to_bytes};
use aethereal_substrate::harness::{Harness, Steps as _, Unheard};
use aethereal_substrate::{EngineSettings, Host as _};
use aethereal_tools::{CallTool, Called, Caller, ListTools, Sheets, ToolOutput, ToolSpec, Toolbox, Tools};
use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

/// Fixture crate source exercising every test outcome supported by [`WasmTestExecutor`].
const FIXTURE_SOURCE: &str = r#"
#[test]
fn passes() {
    assert_eq!(2 + 2, 4);
}

#[test]
fn fails_assertion() {
    assert_eq!(2 + 2, 5, "math broke");
}

#[test]
#[ignore = "slow fixture"]
fn ignored_with_reason() {
    assert_eq!(1 + 1, 2);
}

#[test]
#[should_panic]
fn should_panic_any() {
    panic!("any boom");
}

#[test]
#[should_panic]
fn should_panic_missing() {
    let _ = 1 + 1;
}

#[test]
#[should_panic(expected = "needle")]
fn should_panic_expected_match() {
    panic!("found needle in payload");
}

#[test]
#[should_panic(expected = "needle")]
fn should_panic_expected_mismatch() {
    panic!("haystack only");
}

#[test]
fn returns_ok_result() -> Result<(), String> {
    Ok(())
}

#[test]
fn returns_err_result() -> Result<(), String> {
    Err(String::from("bad result"))
}

#[test]
fn infinite_loop_timeout() {
    let mut counter = 0u64;
    loop {
        counter = counter.wrapping_add(1);
        core::hint::black_box(counter);
    }
}

#[test]
fn exceeds_memory_limit() {
    let mut data = Vec::<u8>::with_capacity(16 << 20);
    data.resize(16 << 20, 7);
    core::hint::black_box(data.len());
}

#[test]
fn raw_wasm_trap() {
    core::arch::wasm32::unreachable();
}
"#;

/// Compiles [`FIXTURE_SOURCE`] once per test binary for `wasm32-unknown-unknown` against
/// `aethereal-bloomery-test-harness` as `--crate-name test`.
fn compiled_fixture_wasm() -> &'static [u8] {
    static BYTES: OnceLock<Vec<u8>> = OnceLock::new();
    BYTES
        .get_or_init(|| {
            let scratch = Scratch::new("wasm-test-fixture");
            let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
            let harness_src = root.join("../aethereal-bloomery-test-harness/src/lib.rs");
            let libtest_rlib = scratch.path("libtest.rlib");
            let fixture_rs = scratch.path("fixture.rs");
            let fixture_wasm = scratch.path("fixture.wasm");

            fs::write(&fixture_rs, FIXTURE_SOURCE).expect("write fixture source");

            let rustc = std::env::var_os("RUSTC").unwrap_or_else(|| std::ffi::OsString::from("rustc"));
            let build_harness = Command::new(&rustc)
                .args([
                    "--edition",
                    "2024",
                    "--target",
                    "wasm32-unknown-unknown",
                    "--crate-name",
                    "test",
                    "--crate-type",
                    "rlib",
                ])
                .arg(&harness_src)
                .arg("-o")
                .arg(&libtest_rlib)
                .output()
                .expect("run rustc for test harness");
            assert!(
                build_harness.status.success(),
                "compiling test harness failed:\n{}",
                String::from_utf8_lossy(&build_harness.stderr)
            );

            let build_fixture = Command::new(&rustc)
                .args(["--edition", "2024", "--target", "wasm32-unknown-unknown", "--test"])
                .arg(&fixture_rs)
                .arg(format!("--extern=test={}", libtest_rlib.display()))
                .args([
                    "-C",
                    "link-arg=--export=aethereal_test_list",
                    "-C",
                    "link-arg=--export=aethereal_test_run",
                    "-C",
                    "link-arg=--export=aethereal_alloc",
                ])
                .arg("-o")
                .arg(&fixture_wasm)
                .output()
                .expect("run rustc for test fixture");
            assert!(
                build_fixture.status.success(),
                "compiling fixture.wasm failed:\n{}",
                String::from_utf8_lossy(&build_fixture.stderr)
            );

            fs::read(&fixture_wasm).expect("read compiled fixture.wasm")
        })
        .as_slice()
}

fn build_harness(dir: &Scratch) -> Result<Harness<Headless>, Unheard> {
    let journal =
        JournalSettings { root: dir.named("journal"), most_artifact_bytes: 1 << 26, ..JournalSettings::default() };
    let reactors = ReactorSettings { view_snapshot_dir: dir.named("snapshots"), ..ReactorSettings::default() };
    let test_runner = TestRunnerSettings {
        most_concurrent_tests: 4,
        default_timeout_millis: 5_000,
        max_timeout_millis: 30_000,
        default_memory_limit_bytes: 64 << 20,
        max_memory_limit_bytes: 128 << 20,
        ..TestRunnerSettings::default()
    };

    Harness::of(
        Headless::program()
            .with_engine(EngineSettings { read_limit: 1 << 26, blob_bytes: 1 << 28, ..EngineSettings::default() })
            .with_guests(Arc::new(Runtime::default()))
            .root_by::<NativeJournal>(journal)
            .root_by::<NativeTestRunner>(test_runner)
            .root_by::<NativeReactors>(reactors)
            .root::<Tools>()
            .root::<Toolbox<(ProofTools, TestTools), Tools>>(),
    )
}

fn journal_head(harness: &mut Harness<Headless>) -> Result<Seq, Unheard> {
    let journal = harness.root::<Journal>();
    let asked = harness.ask(journal, &GetHead)?;
    let Answered::Yes(HeadIs { head }) = harness.answer(asked)? else {
        panic!("journal answers GetHead");
    };

    Ok(head)
}

fn commit(harness: &mut Harness<Headless>, batch: &Batch) -> Result<Seq, Unheard> {
    let journal = harness.root::<Journal>();
    let expect_head = journal_head(harness)?;
    let bytes = harness.put(to_bytes(batch)?)?;
    let asked = harness.ask(journal, &Append { expect_head, batch: bytes })?;
    let Answered::Yes(Appended::Committed { head, .. }) = harness.answer(asked)? else {
        panic!("batch commits");
    };

    Ok(head)
}

fn call_tool_raw(
    harness: &mut Harness<Headless>,
    tool_name: &str,
    input_bytes: Vec<u8>,
) -> Result<Result<Vec<u8>, Str>, Unheard> {
    let tools = harness.root::<Tools>();
    let revision = harness.wait_until(|harness| {
        let listed = harness.ask(tools, &ListTools)?;
        let Answered::Yes(Sheets { tools: sheets, revision }) = harness.answer(listed)? else {
            panic!("Tools answers ListTools");
        };
        let ready = sheets.iter().any(|sheet| sheet.name.as_str() == tool_name);
        Ok(ready.then_some(revision))
    })?;

    let blob = harness.put(input_bytes)?;
    let request = CallTool { tool: Str::copy_str(tool_name), input: blob, caller: Caller::Owner, revision };
    let asked = harness.ask(tools, &request)?;
    let Answered::Yes(called) = harness.answer(asked)? else {
        panic!("Tools answers {tool_name}");
    };
    match called {
        Called::Output(out) => {
            let Some(bytes) = harness.read(&out) else {
                panic!("output blob is readable");
            };
            Ok(Ok(bytes.to_vec()))
        }
        Called::Refused(why) => Ok(Err(why)),
        Called::Image { .. } => panic!("unexpected image reply"),
    }
}

fn call_tool<S: ToolSpec>(
    harness: &mut Harness<Headless>,
    input: &S::Input,
) -> Result<Result<S::Output, Str>, Unheard> {
    match call_tool_raw(harness, S::NAME, to_bytes(input)?)? {
        Ok(bytes) => {
            let decoded = S::Output::from_value_bytes(&bytes)
                .unwrap_or_else(|error| panic!("decode {} output: {error}", S::NAME));
            Ok(Ok(decoded))
        }
        Err(why) => Ok(Err(why)),
    }
}

fn wait_views_caught_up(
    harness: &mut Harness<Headless>,
    required_views: &[ViewName],
    target_seq: Seq,
) -> Result<(), Unheard> {
    let reactors = harness.root::<Reactors>();
    let deadline = Instant::now() + Duration::from_secs(30);
    let mut last = None;
    loop {
        harness.settle();
        let asked = harness.ask(reactors, &InspectReactors)?;
        if let Answered::Yes(snapshot) = harness.answer(asked)? {
            let ReactorsSnapshot { phase, ref views, .. } = snapshot;
            let ready = phase == ReactorRootPhase::Feeding
                && required_views.iter().all(|name| {
                    views.iter().any(|view| {
                        view.name == *name
                            && view.serving.is_some()
                            && view.reached_seq >= target_seq
                            && view.lag_entries == 0
                    })
                });
            if ready {
                return Ok(());
            }
            last = Some(snapshot);
        }

        if !harness.host().engine().is_idle() {
            continue;
        }
        assert!(Instant::now() < deadline, "views did not catch up to {target_seq:?}: {last:?}");
        harness.host().park_idle(Some(Duration::from_millis(10)));
        harness.host().run_step();
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, aethereal_data::Plain)]
#[kind(name = "bloomery.test.integration.seeded")]
struct Seeded;

fn seed_fixture_and_proof_view(harness: &mut Harness<Headless>) -> Result<(Ref<Tree>, Ref<Blob>), Unheard> {
    let mut batch = Batch::new();
    let wasm = batch.stage(&Blob(compiled_fixture_wasm().to_vec())).expect("stage fixture.wasm");
    let tree = batch.stage(&Tree::empty()).expect("stage empty tree");
    if let Some(views_wasm) = bundled_views_wasm() {
        let views_blob = batch.stage(&Blob(views_wasm.to_vec())).expect("stage bundled views wasm");
        let mut set = ReactorSet::default();
        set.views.insert(ProofView::NAME, ViewRef { bundle: views_blob, name: ProofView::NAME });
        let set_ref = batch.stage(&set).expect("stage ReactorSet");
        batch.event(&ACTIVE_REACTORS.move_to(set_ref).into_event(), Cause::Seed).expect("move ACTIVE_REACTORS");
    } else {
        batch.event(&Seeded, Cause::Seed).expect("append seed event");
    }
    let seq = commit(harness, &batch)?;
    if bundled_views_wasm().is_some() {
        wait_views_caught_up(harness, &[ProofView::NAME], seq)?;
    }

    Ok((tree, wasm))
}

fn completed_build_snapshot(tree: Ref<Tree>, wasm: Ref<Blob>) -> BuildSnapshot {
    let mut batch = Batch::new();
    let empty_blob = batch.stage(&Blob(Vec::new())).expect("stage empty blob");
    let toolchain = batch
        .stage(&SabiToolchain { analyse: empty_blob, emit: empty_blob, link: empty_blob })
        .expect("stage toolchain");
    let base = batch
        .stage(&BaseLayer {
            triple: text!("wasm32-unknown-unknown"),
            sysroot_libraries: Vec::new(),
            libraries: Vec::new(),
            test_harness: TestHarness::Absent,
            artifacts: Vec::new(),
        })
        .expect("stage base");
    let graph = batch.stage(&BuildGraph { target: text!("demo"), crates: Vec::new() }).expect("stage graph");
    let request = BuildRequested { target: text!("demo"), tree, toolchain, base, graph };
    let record = BuildRecord {
        request,
        completed_steps: 1,
        failed_steps: Vec::new(),
        status: SabiBuildStatus::Completed { wasm, cached_steps: 0, ran_steps: 1, diagnostics: Str::empty() },
    };

    BuildSnapshot { ended: vec![BuildEntry { build: Seq::new(1), record }], ..BuildSnapshot::default() }
}

#[test]
fn wasm_test_executor_and_runner_classify_every_outcome_on_real_wasm_module() -> Result<(), Unheard> {
    // Catches wire decoding bugs, panic hook capture failures, ShouldPanicSpec mismatches, epoch timeout leaks,
    // linear-memory limiter classification bugs, or IgnorePolicy regressions on a real compiled wasm32 test module.
    let dir = Scratch::new("wasm-test-outcomes");
    let mut harness = build_harness(&dir)?;
    let (_, wasm) = seed_fixture_and_proof_view(&mut harness)?;

    let listed: TestList = call_tool::<ListTests>(&mut harness, &ListTests { wasm })?.expect("list_tests succeeds");
    assert_eq!(listed.tests.len(), 12, "all 12 fixture tests must be discovered");

    let index_of = |name: &str| -> u32 {
        listed
            .tests
            .iter()
            .find(|item| item.name.as_str() == name)
            .unwrap_or_else(|| panic!("missing test `{name}` in manifest"))
            .index
    };

    // Run every test that ends by itself, except OOM, under SkipIgnored, with time enough on a busy machine.
    let batch_names = [
        "passes",
        "fails_assertion",
        "ignored_with_reason",
        "should_panic_any",
        "should_panic_missing",
        "should_panic_expected_match",
        "should_panic_expected_mismatch",
        "returns_ok_result",
        "returns_err_result",
        "raw_wasm_trap",
    ];
    let indices: Vec<u32> = batch_names.iter().map(|name| index_of(name)).collect();
    let report: TestReport = call_tool::<RunTests>(
        &mut harness,
        &RunTests {
            wasm,
            tests: indices,
            ignore_policy: IgnorePolicy::SkipIgnored,
            timeout_millis: 30_000,
            memory_limit_bytes: 0,
        },
    )?
    .expect("run_test_batch succeeds");

    let outcomes: BTreeMap<&str, &TestCaseOutcome> =
        report.cases.iter().map(|case| (case.name.as_str(), &case.outcome)).collect();

    assert_eq!(outcomes["passes"], &TestCaseOutcome::Passed);
    match outcomes["fails_assertion"] {
        TestCaseOutcome::Failed { message } => {
            assert!(message.contains("math broke"), "assert_eq! panic text must be captured: {message}");
            assert!(message.contains("4") && message.contains("5"), "left/right values must be captured: {message}");
        }
        other => panic!("expected Failed for fails_assertion, got {other:?}"),
    }
    assert_eq!(outcomes["ignored_with_reason"], &TestCaseOutcome::Ignored { reason: text!("slow fixture") });
    assert_eq!(outcomes["should_panic_any"], &TestCaseOutcome::Passed);
    match outcomes["should_panic_missing"] {
        TestCaseOutcome::Failed { message } => {
            assert!(message.contains("did not panic"), "expected missing-panic diagnostic: {message}");
        }
        other => panic!("expected Failed for should_panic_missing, got {other:?}"),
    }
    assert_eq!(outcomes["should_panic_expected_match"], &TestCaseOutcome::Passed);
    match outcomes["should_panic_expected_mismatch"] {
        TestCaseOutcome::Failed { message } => {
            assert!(message.contains("haystack only"), "captured panic text missing: {message}");
            assert!(message.contains("needle"), "expected substring missing: {message}");
        }
        other => panic!("expected Failed for should_panic_expected_mismatch, got {other:?}"),
    }
    assert_eq!(outcomes["returns_ok_result"], &TestCaseOutcome::Passed);
    assert!(
        matches!(outcomes["returns_err_result"], TestCaseOutcome::Failed { message } if message.contains("non-zero status code"))
    );
    assert!(matches!(outcomes["raw_wasm_trap"], TestCaseOutcome::Trapped { .. }));

    // The one that never ends is run alone, as its short time would be too short for the others on a busy machine.
    let endless_report: TestReport = call_tool::<RunTests>(
        &mut harness,
        &RunTests {
            wasm,
            tests: vec![index_of("infinite_loop_timeout")],
            ignore_policy: IgnorePolicy::SkipIgnored,
            timeout_millis: 200,
            memory_limit_bytes: 0,
        },
    )?
    .expect("the endless test is stopped");
    assert_eq!(endless_report.cases[0].outcome, TestCaseOutcome::TimedOut);

    // Verify OOM classification with a 4 MiB linear memory limit.
    let oom_report: TestReport = call_tool::<RunTests>(
        &mut harness,
        &RunTests {
            wasm,
            tests: vec![index_of("exceeds_memory_limit")],
            ignore_policy: IgnorePolicy::SkipIgnored,
            timeout_millis: 5_000,
            memory_limit_bytes: 4 << 20,
        },
    )?
    .expect("OOM batch completes");
    assert_eq!(oom_report.cases[0].outcome, TestCaseOutcome::OutOfMemory);

    // Verify IgnorePolicy::RunIgnored executes the ignored test.
    let ignored_rerun: TestReport = call_tool::<RunTests>(
        &mut harness,
        &RunTests {
            wasm,
            tests: vec![index_of("ignored_with_reason")],
            ignore_policy: IgnorePolicy::RunIgnored,
            timeout_millis: 5_000,
            memory_limit_bytes: 0,
        },
    )?
    .expect("RunIgnored batch completes");
    assert_eq!(ignored_rerun.cases[0].outcome, TestCaseOutcome::Passed);

    Ok(())
}

#[test]
fn run_tests_program_executes_real_wasm_records_proofs_and_honors_cache_and_force_rerun() -> Result<(), Unheard> {
    // Catches RunTestsProgram failing to record fine-grained ProofRecorded claims into ProofView, missing UseCachedPass
    // cache hits on subsequent runs, or failing to re-execute and append a 2nd proof pass under ForceRerun.
    if bundled_views_wasm().is_none() {
        return Ok(());
    }
    let dir = Scratch::new("run-tests-program-e2e");
    let mut harness = build_harness(&dir)?;
    let (tree, wasm) = seed_fixture_and_proof_view(&mut harness)?;

    let mut stage_batch = Batch::new();
    let owned = OwnedBranch::new(Symbol::new("branch/test"), Symbol::new("engine/main"));
    let owned_ref = stage_batch.stage(&owned).expect("stage OwnedBranch");

    let run_program = |harness: &mut Harness<Headless>,
                       run_policy: RunPolicy,
                       filter: TestFilter|
     -> Result<(RunTestsOutput, u32), Unheard> {
        let input = RunTestsInput {
            tree,
            owned_branch: owned_ref,
            branch: TestBranch::TreeOnly,
            crate_dir: BuildCrateTarget::CrateDir(text!("crates/demo")),
            suite: TestSuiteTarget::Unit,
            filter,
            ignore_policy: IgnorePolicy::SkipIgnored,
            run_policy,
            edits: Vec::new(),
            build_timeout: BuildTimeout::Default,
            test_timeout: TestTimeout::Millis(2_000),
        };
        let input_bytes = to_bytes(&input).expect("encode RunTestsInput");
        let input_ref = Batch::new().stage(&input).expect("stage RunTestsInput").erase();
        let mut run = Run::new();
        let mut step = run.start::<RunTestsProgram>(input_ref, &input_bytes);
        let mut batch_calls = 0u32;

        loop {
            match step {
                Step::Read(_) => panic!("TreeOnly + explicit CrateDir should not read owned_branch"),
                Step::Effect(request) => {
                    let req: CallToolRequest =
                        from_bytes(&request.payload, &mut Budget::new(1 << 20)).expect("decode CallToolRequest");
                    let outcome = match req.tool.as_str() {
                        "plan_crate_graph" => {
                            let plan: PlanCrateGraph =
                                from_bytes(&req.input, &mut Budget::new(1 << 20)).expect("decode PlanCrateGraph");
                            assert_eq!(plan.mode, PlanMode::UnitTests);
                            ToolOutcome::Output(
                                to_bytes(&BuildGraph { target: text!("demo"), crates: Vec::new() })
                                    .expect("encode BuildGraph"),
                            )
                        }
                        "build_status" => {
                            let status_req: BuildStatus =
                                from_bytes(&req.input, &mut Budget::new(1 << 20)).expect("decode BuildStatus");
                            assert_eq!(status_req.query, BuildQuery::CompletedForTree { tree, target: text!("demo") });
                            let snapshot = completed_build_snapshot(tree, wasm);
                            ToolOutcome::Output(to_bytes(&snapshot).expect("encode BuildSnapshot"))
                        }
                        "list_tests" | "run_test_batch" | "query_proofs" | "record_proof" => {
                            if req.tool.as_str() == "run_test_batch" {
                                batch_calls += 1;
                            }
                            match call_tool_raw(harness, req.tool.as_str(), req.input)? {
                                Ok(bytes) => ToolOutcome::Output(bytes),
                                Err(why) => ToolOutcome::Refused(why),
                            }
                        }
                        other => panic!("unexpected tool called by RunTestsProgram: {other}"),
                    };
                    let payload = to_bytes(&outcome).expect("encode ToolOutcome");
                    step = run.resume(ResumeInput::EffectReply(EffectResult {
                        kind_key: ToolOutcome::KEY,
                        kind_id: KindId::of::<ToolOutcome>(),
                        payload,
                    }));
                }
                Step::Done { result, batch } => {
                    let bytes = batch
                        .artifacts()
                        .iter()
                        .find(|artifact| artifact.reference().digest() == result.digest())
                        .expect("result artifact staged in batch")
                        .payload();
                    let output: RunTestsOutput =
                        from_bytes(bytes, &mut Budget::new(1 << 20)).expect("decode RunTestsOutput");
                    return Ok((output, batch_calls));
                }
                Step::Fault(fault) => panic!("RunTestsProgram faulted unexpectedly: {fault}"),
            }
        }
    };

    // 1. First run under UseCachedPass executes `passes` and commits a ProofRecorded batch.
    let (first, first_batches) =
        run_program(&mut harness, RunPolicy::UseCachedPass, TestFilter::Exact(text!("passes")))?;
    assert_eq!(first_batches, 1);
    let RunTestsOutcome::Completed { passed, failed, ignored, cached, failures, proof_seq, .. } = first.outcome else {
        panic!("expected Completed outcome");
    };
    assert_eq!((passed, failed, ignored, cached), (1, 0, 0, 0));
    assert!(failures.is_empty());
    let ProofSeq::Committed(seq1) = proof_seq else {
        panic!("expected ProofSeq::Committed on first run");
    };

    wait_views_caught_up(&mut harness, &[ProofView::NAME], seq1)?;
    let key = ProofKey {
        scope: ProofScope::Item {
            crate_root: CrateRoot::Directory(TreePath::parse("crates/demo").expect("valid path")),
            name: text!("passes"),
        },
        kind: ProofKind::Test,
        prover: ProverKind::BloomeryWasm,
    };
    let queried: ProofQueryOutput = call_tool::<QueryProofs>(
        &mut harness,
        &QueryProofs { target: ProofTarget::Tree(tree), required: vec![key.clone()] },
    )?
    .expect("query_proofs succeeds");
    assert_eq!(queried.proofs.health(&key), ProofHealth::Passed { passes: 1, latest: seq1 });

    // 2. Second run under UseCachedPass hits ProofView cache with 0 test worker executions.
    let (second, second_batches) =
        run_program(&mut harness, RunPolicy::UseCachedPass, TestFilter::Exact(text!("passes")))?;
    assert_eq!(second_batches, 0, "cached pass must skip run_test_batch completely");
    let RunTestsOutcome::Completed { passed, failed, ignored, cached, proof_seq, .. } = second.outcome else {
        panic!("expected Completed outcome on cached run");
    };
    assert_eq!((passed, failed, ignored, cached), (0, 0, 0, 1));
    assert_eq!(proof_seq, ProofSeq::None);

    // 3. Third run under ForceRerun re-executes `passes` and commits a 2nd ProofRecorded event.
    let (third, third_batches) = run_program(&mut harness, RunPolicy::ForceRerun, TestFilter::Exact(text!("passes")))?;
    assert_eq!(third_batches, 1, "ForceRerun must execute run_test_batch");
    let RunTestsOutcome::Completed { passed, failed, ignored, cached, proof_seq, .. } = third.outcome else {
        panic!("expected Completed outcome on ForceRerun");
    };
    assert_eq!((passed, failed, ignored, cached), (1, 0, 0, 0));
    let ProofSeq::Committed(seq2) = proof_seq else {
        panic!("expected ProofSeq::Committed on ForceRerun");
    };
    assert!(seq2 > seq1, "ForceRerun must commit a distinct second ProofRecorded seq");

    wait_views_caught_up(&mut harness, &[ProofView::NAME], seq2)?;
    let after_rerun: ProofQueryOutput = call_tool::<QueryProofs>(
        &mut harness,
        &QueryProofs { target: ProofTarget::Tree(tree), required: vec![key.clone()] },
    )?
    .expect("query_proofs after ForceRerun succeeds");
    assert_eq!(after_rerun.proofs.health(&key), ProofHealth::Passed { passes: 2, latest: seq2 });

    let _ = std::any::type_name::<RecordProof>();

    Ok(())
}

#[test]
#[ignore = "parallel wall-clock benchmark; set BLOOMERY_BENCH_WASM_PATHS under --profile fast"]
#[allow(clippy::print_stderr, reason = "explicitly ignored benchmark reports wall-clock timings to stderr")]
fn benchmark_parallel_wasm_test_runner() -> Result<(), Unheard> {
    let raw_paths = std::env::var("BLOOMERY_BENCH_WASM_PATHS").unwrap_or_default();
    let paths: Vec<PathBuf> =
        raw_paths.split(',').map(str::trim).filter(|part| !part.is_empty()).map(PathBuf::from).collect();
    assert!(!paths.is_empty(), "set BLOOMERY_BENCH_WASM_PATHS to comma-separated compiled .wasm test module paths");

    for path in paths {
        let wasm_bytes = fs::read(&path).unwrap_or_else(|error| panic!("read {}: {error}", path.display()));
        let label = path.file_name().and_then(|name| name.to_str()).unwrap_or("module.wasm");
        eprintln!("=== Benchmark {label} ({:.2} MiB) ===", wasm_bytes.len() as f64 / (1024.0 * 1024.0));

        for concurrency in [1u32, 4, 8, 16] {
            let dir = Scratch::new("wasm-test-bench");
            let journal = JournalSettings {
                root: dir.named("journal"),
                most_artifact_bytes: 1 << 27,
                ..JournalSettings::default()
            };
            let test_runner = TestRunnerSettings {
                most_concurrent_tests: concurrency,
                default_timeout_millis: 30_000,
                max_timeout_millis: 60_000,
                default_memory_limit_bytes: 64 << 20,
                max_memory_limit_bytes: 128 << 20,
                ..TestRunnerSettings::default()
            };
            let mut harness = Harness::of(
                Headless::program()
                    .with_engine(EngineSettings {
                        read_limit: 1 << 27,
                        blob_bytes: 1 << 29,
                        ..EngineSettings::default()
                    })
                    .with_guests(Arc::new(Runtime::default()))
                    .root_by::<NativeJournal>(journal)
                    .root_by::<NativeTestRunner>(test_runner)
                    .root::<Tools>()
                    .root::<Toolbox<(TestTools,), Tools>>(),
            )?;

            let mut batch = Batch::new();
            let wasm = batch.stage(&Blob(wasm_bytes.clone())).expect("stage bench wasm");
            batch.event(&Seeded, Cause::Seed).expect("append seed");
            let _ = commit(&mut harness, &batch)?;

            let list_start = Instant::now();
            let listed: TestList = call_tool::<ListTests>(&mut harness, &ListTests { wasm })?.expect("list_tests");
            let list_millis = list_start.elapsed().as_secs_f64() * 1000.0;

            let indices: Vec<u32> = listed.tests.iter().filter(|item| !item.is_bench).map(|item| item.index).collect();
            let run_start = Instant::now();
            let report: TestReport = call_tool::<RunTests>(
                &mut harness,
                &RunTests {
                    wasm,
                    tests: indices.clone(),
                    ignore_policy: IgnorePolicy::SkipIgnored,
                    timeout_millis: 30_000,
                    memory_limit_bytes: 0,
                },
            )?
            .expect("run_test_batch");
            let run_millis = run_start.elapsed().as_secs_f64() * 1000.0;

            let passed = report.cases.iter().filter(|case| case.outcome.is_passed()).count();
            let ignored = report.cases.iter().filter(|case| case.outcome.is_ignored()).count();
            let failed = report.cases.len().saturating_sub(passed + ignored);
            eprintln!(
                "  concurrency={concurrency:2}: compile+list={list_millis:7.1} ms | run={run_millis:7.1} ms | total={} (passed={passed}, ignored={ignored}, failed={failed})",
                report.cases.len()
            );
            assert_eq!(failed, 0, "expected 0 failures in {label}");
        }
    }

    Ok(())
}
