//! Deterministic unit tests for [`TestRunner`]: per-caller round-robin fair scheduling, per-test timeouts,
//! run-level deadline cancellation isolation, live [`TestProgressEvent`] streaming, and manifest caching.

use crate::{
    IgnorePolicy, ListTests, ListTestsResult, RunFinishReason, RunTests, RunTestsResult, SubscribeTests,
    TestCaseOutcome, TestExecution, TestExecutor, TestHostBinding, TestListRequest, TestProgressEvent, TestRunRequest,
    TestRunner, TestRunnerConfig, TestRunnerSettings, begin_test_runner,
};
use aethereal_actor::{
    Answered, Beginning, Cancels, Due, Fault, ProtocolRef, Service, Services, Turn, Unanswered, actor, path,
};
use aethereal_bloomery_journal::memory::Memory;
use aethereal_bloomery_journal::{Append, Appended, Batch, Blob, Cause, Journal, JournalSettings, Ref, Seq, Vault};
use aethereal_bloomery_test_harness::TestType;
use aethereal_bloomery_test_harness::wire::{IgnoreSpec, ShouldPanicSpec, TestDescriptor, TestManifest};
use aethereal_data::{Bound, Plain, Str, text, to_bytes};
use aethereal_substrate::harness::{Harness, Steps, Unheard, desk};
use aethereal_substrate::{Bootstrap, Bootstrapping, Host, Inline, Unbuilt};
use alloc::boxed::Box;
use alloc::format;
use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicU32, Ordering};
use core::time::Duration;
use std::sync::Mutex;

/// Recorded execution log shared with [`FakeExecutor`] so tests assert exact dispatch ordering and call counts.
#[derive(Default)]
struct Recorder {
    list_calls: AtomicU32,
    executed_indices: Mutex<Vec<u32>>,
    cancelled_indices: Mutex<Vec<u32>>,
}

/// Deterministic fake [`TestExecutor`] serving a configurable manifest and recording every call.
#[derive(Default)]
struct FakeExecutor {
    manifest: Mutex<TestManifest>,
    recorder: Arc<Recorder>,
}

impl TestExecutor for FakeExecutor {
    fn list_tests(&self, _request: TestListRequest, _cancel: &dyn Cancels) -> Result<TestManifest, Str> {
        self.recorder.list_calls.fetch_add(1, Ordering::SeqCst);

        Ok(self.manifest.lock().unwrap_or_else(std::sync::PoisonError::into_inner).clone())
    }

    fn run_test(&self, request: TestRunRequest, cancel: &dyn Cancels) -> TestCaseOutcome {
        let index = request.index;
        let recorder = Arc::clone(&self.recorder);
        cancel.on_cancel(Box::new(move || {
            recorder.cancelled_indices.lock().unwrap_or_else(std::sync::PoisonError::into_inner).push(index);
        }));
        self.recorder.executed_indices.lock().unwrap_or_else(std::sync::PoisonError::into_inner).push(index);

        TestCaseOutcome::Passed
    }
}

desk!(
    /// Deterministic test host carrying a scripted [`FakeExecutor`].
    struct Desk(Arc<FakeExecutor>);
);

impl Bootstrap<Desk> for Journal {
    const SECTION: &'static str = "journal";
    type Settings = JournalSettings;
    type Needs = ();
    type Provides = ();

    async fn bootstrap(
        settings: JournalSettings,
        (): (),
        cx: &mut Bootstrapping<'_, Desk, Self>,
    ) -> Result<(), Unbuilt> {
        let config = settings.config();
        cx.begin(&(), config)?;

        Ok(())
    }
}

impl Bootstrap<Desk> for TestRunner {
    const SECTION: &'static str = "test_runner";
    type Settings = TestRunnerSettings;
    type Needs = ();
    type Provides = (ProtocolRef<TestExecution>,);

    async fn bootstrap(
        settings: TestRunnerSettings,
        (): (),
        cx: &mut Bootstrapping<'_, Desk, Self>,
    ) -> Result<Self::Provides, Unbuilt> {
        let executor = Arc::clone(cx.host());

        begin_test_runner(&settings, executor, cx)
    }
}

/// Request telling a caller actor to send a [`RunTests`] ask to [`TestRunner`] with an optional deadline.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.test.unit.caller_ask")]
struct CallerAsk {
    request: RunTests,
    deadline_millis: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.test.unit.caller_ctx")]
struct CallerCtx;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.test.unit.unit_config")]
struct UnitConfig;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.test.unit.seeded")]
struct Seeded;

/// First independent caller root sending requests to [`TestRunner`].
#[derive(Bound)]
#[kind(name = "bloomery.test.unit.caller_a")]
struct CallerA {
    results: Vec<RunTestsResult>,
    unanswered: Vec<Unanswered>,
}

#[actor(depends(TestRunner))]
impl CallerA {
    fn begin(_: UnitConfig) -> Result<Self, Fault> {
        Ok(Self { results: Vec::new(), unanswered: Vec::new() })
    }

    #[tell]
    fn send_run(&mut self, ask: CallerAsk, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let due = if ask.deadline_millis == 0 {
            Due::Never
        } else {
            Due::Before(turn.now() + Duration::from_millis(ask.deadline_millis))
        };
        turn.to(path::<TestRunner>(())).within(due).ask(&ask.request, &CallerCtx)?;

        Ok(())
    }

    #[answer]
    fn got_result(
        &mut self,
        (answered, CallerCtx): (Answered<RunTestsResult>, CallerCtx),
        _turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        match answered {
            Answered::Yes(result) => self.results.push(result),
            Answered::No(why) => self.unanswered.push(why),
        }

        Ok(())
    }
}

/// Second independent caller root with a distinct `ErasedActorRef` contending with [`CallerA`].
#[derive(Bound)]
#[kind(name = "bloomery.test.unit.caller_b")]
struct CallerB {
    results: Vec<RunTestsResult>,
    unanswered: Vec<Unanswered>,
}

#[actor(depends(TestRunner))]
impl CallerB {
    fn begin(_: UnitConfig) -> Result<Self, Fault> {
        Ok(Self { results: Vec::new(), unanswered: Vec::new() })
    }

    #[tell]
    fn send_run(&mut self, ask: CallerAsk, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let due = if ask.deadline_millis == 0 {
            Due::Never
        } else {
            Due::Before(turn.now() + Duration::from_millis(ask.deadline_millis))
        };
        turn.to(path::<TestRunner>(())).within(due).ask(&ask.request, &CallerCtx)?;

        Ok(())
    }

    #[answer]
    fn got_result(
        &mut self,
        (answered, CallerCtx): (Answered<RunTestsResult>, CallerCtx),
        _turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        match answered {
            Answered::Yes(result) => self.results.push(result),
            Answered::No(why) => self.unanswered.push(why),
        }

        Ok(())
    }
}

/// Observer actor subscribing to live in-memory [`TestProgressEvent`] updates from [`TestRunner`].
#[derive(Bound)]
#[kind(name = "bloomery.test.unit.observer")]
struct Observer {
    events: Vec<TestProgressEvent>,
}

#[actor(depends(TestRunner))]
impl Observer {
    fn begin(_: UnitConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        turn.to(path::<TestRunner>(())).send(&SubscribeTests)?;

        Ok(Self { events: Vec::new() })
    }

    #[tell]
    fn on_progress(&mut self, event: TestProgressEvent) -> Result<(), Fault> {
        self.events.push(event);

        Ok(())
    }
}

fn descriptor(name: &str, line: u32, ignore: IgnoreSpec) -> TestDescriptor {
    TestDescriptor {
        name: String::from(name),
        source_file: String::from("src/lib.rs"),
        start_line: line,
        start_col: 1,
        end_line: line + 2,
        end_col: 1,
        ignore,
        should_panic: ShouldPanicSpec::No,
        test_type: TestType::UnitTest,
        is_bench: false,
    }
}

fn sample_manifest(count: u32) -> TestManifest {
    let tests = (0..count).map(|idx| descriptor(&format!("suite::t{idx}"), 10 + idx, IgnoreSpec::Run)).collect();

    TestManifest { tests }
}

fn settle_all(harness: &mut Harness<Desk>) {
    loop {
        let turns = harness.settle_turns().len();
        let pumped = Steps::engine(harness.host()).pump_blocking();
        if turns == 0 && pumped == 0 && Steps::engine(harness.host()).blocking_in_flight().is_empty() {
            let extra = harness.settle_turns().len();
            if extra == 0 {
                break;
            }
        }
    }
}

type BuiltHarness = (Harness<Desk>, Arc<Recorder>, Ref<Blob>);

fn build_harness(manifest: TestManifest, settings: TestRunnerSettings) -> Result<BuiltHarness, Unheard> {
    let mut harness = Harness::of(Desk::program().root::<Journal>().root_with::<TestRunner>(settings))?;
    let executor = Arc::clone(harness.host().kept());
    *executor.manifest.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = manifest;
    let recorder = Arc::clone(&executor.recorder);
    let services = Service::<dyn Vault>::of(Arc::new(Memory::default())).added_to(Services::none());
    Steps::engine(harness.host()).set_jobs(Arc::new(Inline::new(Arc::new(services))));
    harness.add_root::<Observer>(&(), UnitConfig)?;
    harness.add_root::<CallerA>(&(), UnitConfig)?;
    harness.add_root::<CallerB>(&(), UnitConfig)?;
    harness.settle();

    let mut batch = Batch::new();
    let wasm = batch.stage(&Blob(b"fake-wasm-module".to_vec())).expect("stage wasm blob");
    batch.event(&Seeded, Cause::Seed).expect("append seed event");
    let batch_blob = harness.put(to_bytes(&batch).expect("encode batch"))?;
    let journal = harness.root::<Journal>();
    let asked = harness.ask(journal, &Append { expect_head: Seq::ZERO, batch: batch_blob })?;
    harness.settle();
    let Answered::Yes(Appended::Committed { .. }) = harness.answer(asked)? else {
        panic!("expected journal seed batch to commit");
    };

    Ok((harness, recorder, wasm))
}

#[test]
fn per_caller_round_robin_fairness_interleaves_short_caller_with_large_batch() -> Result<(), Unheard> {
    // Catches flat FIFO scheduling that would starve Caller B's 2-test batch behind Caller A's 6-test batch.
    let settings = TestRunnerSettings { most_concurrent_tests: 1, ..TestRunnerSettings::default() };
    let (mut harness, recorder, wasm) = build_harness(sample_manifest(8), settings)?;
    let runner = harness.root::<TestRunner>();
    let caller_a = harness.root::<CallerA>();
    let caller_b = harness.root::<CallerB>();

    // Warm manifest cache once so both callers enqueue immediately without interleaving list discovery.
    let warm = harness.ask(runner, &ListTests { wasm })?;
    settle_all(&mut harness);
    let Answered::Yes(ListTestsResult::Listed(listed)) = harness.answer(warm)? else {
        panic!("expected ListTests to succeed");
    };
    assert_eq!(listed.tests.len(), 8);
    assert_eq!(recorder.list_calls.load(Ordering::SeqCst), 1);

    // Caller A submits a 6-test batch; test 0 starts immediately in the single slot.
    harness.tell(
        caller_a,
        &CallerAsk {
            request: RunTests {
                wasm,
                tests: vec![0, 1, 2, 3, 4, 5],
                ignore_policy: IgnorePolicy::SkipIgnored,
                timeout_millis: 5_000,
                memory_limit_bytes: 0,
            },
            deadline_millis: 0,
        },
    )?;
    harness.settle();

    // While Caller A's test 0 is still running, Caller B submits a 2-test batch.
    harness.tell(
        caller_b,
        &CallerAsk {
            request: RunTests {
                wasm,
                tests: vec![6, 7],
                ignore_policy: IgnorePolicy::SkipIgnored,
                timeout_millis: 5_000,
                memory_limit_bytes: 0,
            },
            deadline_millis: 0,
        },
    )?;
    harness.settle();

    let mut caller_b_finished_at_step = None;
    let mut caller_a_finished_at_step = None;
    for step in 1..=10 {
        if !harness.pump_one_blocking() {
            break;
        }
        harness.settle();
        if caller_b_finished_at_step.is_none() && !harness.state(caller_b)?.results.is_empty() {
            caller_b_finished_at_step = Some(step);
        }
        if caller_a_finished_at_step.is_none() && !harness.state(caller_a)?.results.is_empty() {
            caller_a_finished_at_step = Some(step);
        }
    }

    let b_step = caller_b_finished_at_step.expect("Caller B must finish");
    let a_step = caller_a_finished_at_step.expect("Caller A must finish");
    assert!(
        b_step < a_step,
        "Caller B's short run must finish before Caller A's large batch under round-robin (b={b_step}, a={a_step})"
    );

    let executed = recorder.executed_indices.lock().unwrap_or_else(std::sync::PoisonError::into_inner).clone();
    assert_eq!(executed.len(), 8);
    let pos_6 = executed.iter().position(|&idx| idx == 6).expect("test 6 executed");
    let pos_7 = executed.iter().position(|&idx| idx == 7).expect("test 7 executed");
    let pos_5 = executed.iter().position(|&idx| idx == 5).expect("test 5 executed");
    assert!(pos_6 < pos_5 && pos_7 < pos_5, "Caller B tests must interleave ahead of Caller A tail: {executed:?}");

    // Manifest was cached on first ListTests; subsequent RunTests never re-listed.
    assert_eq!(recorder.list_calls.load(Ordering::SeqCst), 1);

    let a_results = harness.state(caller_a)?.results.clone();
    let b_results = harness.state(caller_b)?.results.clone();
    let RunTestsResult::Completed(a_report) = &a_results[0] else {
        panic!("expected Caller A report");
    };
    let RunTestsResult::Completed(b_report) = &b_results[0] else {
        panic!("expected Caller B report");
    };
    let a_names: Vec<&str> = a_report.cases.iter().map(|c| c.name.as_str()).collect();
    let b_names: Vec<&str> = b_report.cases.iter().map(|c| c.name.as_str()).collect();
    assert_eq!(a_names, vec!["suite::t0", "suite::t1", "suite::t2", "suite::t3", "suite::t4", "suite::t5"]);
    assert_eq!(b_names, vec!["suite::t6", "suite::t7"]);

    Ok(())
}

#[test]
fn per_test_timeout_marks_only_timed_out_case_and_continues_batch() -> Result<(), Unheard> {
    // Catches a single per-test timeout cancelling the whole batch instead of recording TimedOut and continuing.
    let settings = TestRunnerSettings { most_concurrent_tests: 1, ..TestRunnerSettings::default() };
    let (mut harness, recorder, wasm) = build_harness(sample_manifest(2), settings)?;
    let runner = harness.root::<TestRunner>();
    let caller = harness.root::<CallerA>();

    let warm = harness.ask(runner, &ListTests { wasm })?;
    settle_all(&mut harness);
    assert!(matches!(harness.answer(warm)?, Answered::Yes(ListTestsResult::Listed(_))));

    // Per-test timeout is 50ms while caller deadline is 5_000ms.
    harness.tell(
        caller,
        &CallerAsk {
            request: RunTests {
                wasm,
                tests: vec![0, 1],
                ignore_policy: IgnorePolicy::SkipIgnored,
                timeout_millis: 50,
                memory_limit_bytes: 0,
            },
            deadline_millis: 5_000,
        },
    )?;
    harness.settle();

    // Advance virtual clock past 50ms without pumping test 0's blocking turn so test 0 expires.
    harness.advance(Duration::from_millis(60));
    harness.settle();

    // Pump unwinding worker 0 (triggers Ended and releases draining slot), then pump worker 1.
    settle_all(&mut harness);

    let state = harness.state(caller)?;
    assert!(state.unanswered.is_empty(), "caller request must still answer cleanly");
    let RunTestsResult::Completed(report) = &state.results[0] else {
        panic!("expected Completed report");
    };
    assert_eq!(report.cases.len(), 2);
    assert_eq!(report.cases[0].outcome, TestCaseOutcome::TimedOut);
    assert_eq!(report.cases[1].outcome, TestCaseOutcome::Passed);
    assert_eq!(recorder.executed_indices.lock().unwrap_or_else(std::sync::PoisonError::into_inner).as_slice(), &[1]);

    Ok(())
}

#[test]
fn run_deadline_cancellation_drops_only_expired_run_without_affecting_other_caller() -> Result<(), Unheard> {
    // Catches run-level deadline expiry failing to drop remaining queued tests or disturbing another caller's run.
    let settings = TestRunnerSettings { most_concurrent_tests: 1, ..TestRunnerSettings::default() };
    let (mut harness, recorder, wasm) = build_harness(sample_manifest(6), settings)?;
    let runner = harness.root::<TestRunner>();
    let caller_a = harness.root::<CallerA>();
    let caller_b = harness.root::<CallerB>();
    let observer = harness.root::<Observer>();

    let warm = harness.ask(runner, &ListTests { wasm })?;
    settle_all(&mut harness);
    assert!(matches!(harness.answer(warm)?, Answered::Yes(ListTestsResult::Listed(_))));

    // Caller A has a short 50ms overall deadline for 4 tests; Caller B has a generous 5_000ms deadline for 2 tests.
    harness.tell(
        caller_a,
        &CallerAsk {
            request: RunTests {
                wasm,
                tests: vec![0, 1, 2, 3],
                ignore_policy: IgnorePolicy::SkipIgnored,
                timeout_millis: 5_000,
                memory_limit_bytes: 0,
            },
            deadline_millis: 50,
        },
    )?;
    harness.settle();
    harness.tell(
        caller_b,
        &CallerAsk {
            request: RunTests {
                wasm,
                tests: vec![4, 5],
                ignore_policy: IgnorePolicy::SkipIgnored,
                timeout_millis: 5_000,
                memory_limit_bytes: 0,
            },
            deadline_millis: 5_000,
        },
    )?;
    harness.settle();

    // Expire Caller A's deadline while test 0 is still in flight; tests 1, 2, 3 must never be dispatched.
    harness.advance(Duration::from_millis(60));
    harness.settle();
    settle_all(&mut harness);

    assert_eq!(harness.state(caller_a)?.unanswered, vec![Unanswered::Expired]);
    assert!(harness.state(caller_a)?.results.is_empty());

    let b_results = &harness.state(caller_b)?.results;
    assert_eq!(b_results.len(), 1);
    let RunTestsResult::Completed(b_report) = &b_results[0] else {
        panic!("Caller B must complete cleanly");
    };
    assert_eq!(b_report.cases.len(), 2);
    assert!(b_report.cases.iter().all(|case| case.outcome == TestCaseOutcome::Passed));

    let executed = recorder.executed_indices.lock().unwrap_or_else(std::sync::PoisonError::into_inner).clone();
    assert!(
        !executed.contains(&1) && !executed.contains(&2) && !executed.contains(&3),
        "expired Caller A queued tests must be dropped without running: {executed:?}"
    );

    let events = &harness.state(observer)?.events;
    assert!(
        events
            .iter()
            .any(|event| matches!(event, TestProgressEvent::Finished { reason: RunFinishReason::Cancelled, .. })),
        "observer must receive Cancelled finish event for expired run: {events:?}"
    );

    Ok(())
}

#[test]
fn subscribe_tests_streams_started_progress_and_finished_and_respects_ignore_policy() -> Result<(), Unheard> {
    // Catches missing SubscribeTests progress events or ignored tests running under SkipIgnored.
    let manifest = TestManifest {
        tests: vec![
            descriptor("suite::fast", 10, IgnoreSpec::Run),
            descriptor("suite::slow", 20, IgnoreSpec::IgnoredWithMessage(String::from("manual only"))),
        ],
    };
    let settings = TestRunnerSettings { most_concurrent_tests: 2, ..TestRunnerSettings::default() };
    let (mut harness, recorder, wasm) = build_harness(manifest, settings)?;
    let runner = harness.root::<TestRunner>();
    let observer = harness.root::<Observer>();

    let asked = harness.ask(
        runner,
        &RunTests {
            wasm,
            tests: vec![0, 1],
            ignore_policy: IgnorePolicy::SkipIgnored,
            timeout_millis: 5_000,
            memory_limit_bytes: 0,
        },
    )?;
    settle_all(&mut harness);

    let Answered::Yes(RunTestsResult::Completed(report)) = harness.answer(asked)? else {
        panic!("expected Completed report");
    };
    assert_eq!(report.cases.len(), 2);
    assert_eq!(report.cases[0].outcome, TestCaseOutcome::Passed);
    assert_eq!(report.cases[1].outcome, TestCaseOutcome::Ignored { reason: text!("manual only") });
    assert_eq!(recorder.executed_indices.lock().unwrap_or_else(std::sync::PoisonError::into_inner).as_slice(), &[0]);

    let events = &harness.state(observer)?.events;
    assert_eq!(events.len(), 4, "expected Started + 2 Progress + Finished: {events:?}");
    assert!(matches!(events[0], TestProgressEvent::Started { total: 2, .. }));
    assert!(matches!(events[1], TestProgressEvent::Progress { completed: 1, total: 2, .. }));
    assert!(matches!(events[2], TestProgressEvent::Progress { completed: 2, total: 2, .. }));
    assert!(matches!(
        events[3],
        TestProgressEvent::Finished { completed: 2, total: 2, reason: RunFinishReason::Completed, .. }
    ));

    // With IgnorePolicy::RunIgnored, test 1 executes on the executor instead of being skipped.
    let rerun = harness.ask(
        runner,
        &RunTests {
            wasm,
            tests: vec![1],
            ignore_policy: IgnorePolicy::RunIgnored,
            timeout_millis: 5_000,
            memory_limit_bytes: 0,
        },
    )?;
    settle_all(&mut harness);
    let Answered::Yes(RunTestsResult::Completed(rerun_report)) = harness.answer(rerun)? else {
        panic!("expected RunIgnored report");
    };
    assert_eq!(rerun_report.cases[0].outcome, TestCaseOutcome::Passed);
    assert_eq!(recorder.executed_indices.lock().unwrap_or_else(std::sync::PoisonError::into_inner).as_slice(), &[0, 1]);

    Ok(())
}

desk!(
    /// Host that bootstraps [`TestRunner`] with [`TestHostBinding::None`].
    struct BareDesk(());
);

impl Bootstrap<BareDesk> for Journal {
    const SECTION: &'static str = "journal";
    type Settings = JournalSettings;
    type Needs = ();
    type Provides = ();

    async fn bootstrap(
        settings: JournalSettings,
        (): (),
        cx: &mut Bootstrapping<'_, BareDesk, Self>,
    ) -> Result<(), Unbuilt> {
        let config = settings.config();
        cx.begin(&(), config)?;

        Ok(())
    }
}

impl Bootstrap<BareDesk> for TestRunner {
    const SECTION: &'static str = "test_runner";
    type Settings = TestRunnerSettings;
    type Needs = ();
    type Provides = ();

    async fn bootstrap(
        settings: TestRunnerSettings,
        (): (),
        cx: &mut Bootstrapping<'_, BareDesk, Self>,
    ) -> Result<(), Unbuilt> {
        let bounds = settings.bounds().map_err(|unfit| Unbuilt::Failed(Box::new(unfit)))?;
        cx.begin(&(), TestRunnerConfig { bounds, host: TestHostBinding::None })?;

        Ok(())
    }
}

#[test]
fn unhosted_runner_refuses_requests_cleanly() -> Result<(), Unheard> {
    // Catches an unhosted TestRunner hanging callers instead of answering Fault immediately.
    let mut harness = Harness::of(BareDesk::program().root::<Journal>().root::<TestRunner>())?;
    let services = Service::<dyn Vault>::of(Arc::new(Memory::default())).added_to(Services::none());
    Steps::engine(harness.host()).set_jobs(Arc::new(Inline::new(Arc::new(services))));
    let runner = harness.root::<TestRunner>();
    let mut batch = Batch::new();
    let wasm = batch.stage(&Blob(b"wasm".to_vec())).expect("stage wasm");

    let list_asked = harness.ask(runner, &ListTests { wasm })?;
    let run_asked = harness.ask(
        runner,
        &RunTests {
            wasm,
            tests: vec![0],
            ignore_policy: IgnorePolicy::SkipIgnored,
            timeout_millis: 0,
            memory_limit_bytes: 0,
        },
    )?;
    harness.settle();

    assert!(matches!(harness.answer(list_asked)?, Answered::Yes(ListTestsResult::Fault { .. })));
    assert!(matches!(harness.answer(run_asked)?, Answered::Yes(RunTestsResult::Fault { .. })));

    Ok(())
}
