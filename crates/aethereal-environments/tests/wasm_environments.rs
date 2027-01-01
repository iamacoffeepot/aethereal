//! Real-Wasmtime integration tests for `aethereal-environments` (ADR-0077).

#![cfg(all(not(target_arch = "wasm32"), feature = "test-guest"))]

use aethereal_actor::{ActorRef, Answered, Fault, Guests, Table, Turn, actor, path};
use aethereal_chassis_headless::guest::Runtime;
use aethereal_data::{ActorPath, Bound, Digest, FilePath, Kind, KindName, Plain, Str, text};
use aethereal_environments::{
    CapabilityList, ClockMode, EnvironmentHost, EnvironmentOutcome, EnvironmentResult, EnvironmentSpec, Environments,
    EnvironmentsConfig, FilesAccess, ListCapabilities, MissingCapabilityPolicy, ModuleResolver, ModuleSource,
    OverlayPersistence, ProviderError, RawCapabilitySpec, RawEnvironmentOutcome, RawEnvironmentSpec, RawEvidenceItem,
    RawFilesCapability, RawModuleSource, RawOverlayDiff, RawSeededFile, RunEnvironment, StepBudget,
};
use aethereal_guest_environments_sample::{
    DaemonsScenario, FailScenario, FilesOverlayScenario, PassScenario, PingPongScenario, ReadOnlyFilesScenario,
    SleepScenario, StallScenario, TrapScenario,
};
use aethereal_substrate::harness::{Harness, Steps, Unheard, desk};
use aethereal_substrate::{Bootstrap, Bootstrapping, Clock, Host, InlineBlocking, Unbuilt};
use core::sync::atomic::{AtomicU64, Ordering};
use std::collections::BTreeMap;
use std::sync::Arc;

/// Compiled sample WASM module exporting all test scenario actors.
const SAMPLE_WASM: &[u8] = include_bytes!(env!("AETHEREAL_GUEST_ENVIRONMENTS_SAMPLE"));

fn shared_guests() -> Arc<dyn Guests> {
    Arc::new(Runtime::default())
}

fn default_host() -> EnvironmentHost {
    EnvironmentHost::builder().with_guests(shared_guests()).build()
}

fn sample_spec<S: Kind>() -> RawEnvironmentSpec {
    RawEnvironmentSpec::new(S::NAME).with_module(RawModuleSource::Inline(SAMPLE_WASM.to_vec()))
}

#[test]
fn pass_fail_and_trap_scenarios_report_exact_verdicts_and_evidence() {
    // Catches broken `TestControl` verdict capture, evidence dropping, or guest traps leaking out of the child Engine.
    let host = default_host();

    let passed = host.run_sync(&sample_spec::<PassScenario>());
    match passed {
        RawEnvironmentOutcome::Passed { summary, evidence, diff, .. } => {
            assert_eq!(summary, text!("sample passed"));
            assert_eq!(evidence, vec![RawEvidenceItem { label: text!("probe"), bytes: b"ok".to_vec() }]);
            assert!(diff.is_empty());
        }
        other => panic!("expected Passed, got {other:?}"),
    }

    let failed = host.run_sync(&sample_spec::<FailScenario>());
    assert!(
        matches!(failed, RawEnvironmentOutcome::Failed { ref reason, .. } if reason.as_str() == "intentional failure"),
        "expected explicit ReportFail, got {failed:?}"
    );

    let trapped = host.run_sync(&sample_spec::<TrapScenario>());
    assert!(
        matches!(trapped, RawEnvironmentOutcome::Failed { .. }),
        "expected guest trap to report Failed cleanly, got {trapped:?}"
    );
}

#[test]
fn step_budget_stall_and_timeout_guard_against_runaways() {
    // Catches missing step-budget enforcement, stall detection failure, or broken wall-clock timeout checks.
    let host = default_host();

    let ping_pong = sample_spec::<PingPongScenario>().with_clock(ClockMode::Stepped(StepBudget::Max(12)));
    assert_eq!(host.run_sync(&ping_pong), RawEnvironmentOutcome::StepBudgetExceeded { steps_run: 12 });

    let stalled = host.run_sync(&sample_spec::<StallScenario>());
    assert!(matches!(stalled, RawEnvironmentOutcome::Stalled { steps_run } if steps_run > 0), "got {stalled:?}");

    /// Deterministic test clock advancing 10 millis on every read so `timeout_millis = 25` triggers in 0 wall-clock ms.
    struct AdvancingClock(AtomicU64);
    impl Clock for AdvancingClock {
        fn nanos(&self) -> u64 {
            self.0.fetch_add(10_000_000, Ordering::Relaxed)
        }
    }
    let timed_host = EnvironmentHost::builder()
        .with_guests(shared_guests())
        .with_clock(Arc::new(AdvancingClock(AtomicU64::new(0))))
        .build();
    let timed = sample_spec::<PingPongScenario>()
        .with_clock(ClockMode::Stepped(StepBudget::Max(10_000)))
        .with_timeout_millis(25);
    assert!(
        matches!(timed_host.run_sync(&timed), RawEnvironmentOutcome::TimedOut { .. }),
        "expected TimedOut when monotonic clock advances past timeout_millis"
    );
}

#[test]
fn stepped_clock_fast_forwards_virtual_sleep_timers_deterministically() {
    // Catches child Engine stalling on `Sleep` jobs or waiting in real wall-clock time instead of advancing virtual time.
    let host = default_host();
    let outcome = host.run_sync(&sample_spec::<SleepScenario>());
    assert!(
        matches!(outcome, RawEnvironmentOutcome::Passed { ref summary, .. } if summary.as_str() == "slept to 5000 millis"),
        "expected 5000 millis virtual sleep fast-forward, got {outcome:?}"
    );
}

#[test]
fn files_overlay_captures_diff_on_return_diff_and_enforces_read_only() {
    // Catches broken `OverlayMount` copy-on-write diff tracking, missing tombstone recording, or read-only bypass.
    let host = default_host();
    let seed_files = vec![
        RawSeededFile { path: FilePath::parse("hello.txt").expect("valid path"), bytes: b"world".to_vec() },
        RawSeededFile { path: FilePath::parse("remove_me.txt").expect("valid path"), bytes: b"old".to_vec() },
    ];

    let spec_return = sample_spec::<FilesOverlayScenario>()
        .with_capability(RawCapabilitySpec::Files(RawFilesCapability::SeededFiles {
            files: seed_files.clone(),
            access: FilesAccess::WritableOverlay,
        }))
        .with_persistence(OverlayPersistence::ReturnDiff);

    match host.run_sync(&spec_return) {
        RawEnvironmentOutcome::Passed { summary, diff, .. } => {
            assert_eq!(summary, text!("files overlay verified"));
            assert_eq!(
                diff,
                RawOverlayDiff {
                    written: vec![RawSeededFile {
                        path: FilePath::parse("notes/out.txt").expect("valid path"),
                        bytes: b"overlay-data".to_vec(),
                    }],
                    removed: vec![FilePath::parse("remove_me.txt").expect("valid path")],
                }
            );
        }
        other => panic!("expected Passed with diff, got {other:?}"),
    }

    let spec_discard = sample_spec::<FilesOverlayScenario>()
        .with_capability(RawCapabilitySpec::Files(RawFilesCapability::SeededFiles {
            files: seed_files.clone(),
            access: FilesAccess::WritableOverlay,
        }))
        .with_persistence(OverlayPersistence::Discard);
    match host.run_sync(&spec_discard) {
        RawEnvironmentOutcome::Passed { diff, .. } => assert!(diff.is_empty()),
        other => panic!("expected Passed with discarded diff, got {other:?}"),
    }

    let spec_ro = sample_spec::<ReadOnlyFilesScenario>().with_capability(RawCapabilitySpec::Files(
        RawFilesCapability::SeededFiles { files: seed_files, access: FilesAccess::ReadOnly },
    ));
    assert!(
        matches!(host.run_sync(&spec_ro), RawEnvironmentOutcome::Passed { ref summary, .. } if summary.as_str() == "read-only mount enforced")
    );
}

#[test]
fn library_and_daemons_run_unmodified_inside_child_engine() {
    // Catches `Library` startup or `Daemons` wiring failures inside an isolated child Engine.
    let host = default_host();
    let spec = sample_spec::<DaemonsScenario>()
        .with_capability(RawCapabilitySpec::Library)
        .with_capability(RawCapabilitySpec::Daemons);
    let outcome = host.run_sync(&spec);
    assert!(
        matches!(outcome, RawEnvironmentOutcome::Passed { ref summary, .. } if summary.as_str() == "daemons listed: 0"),
        "expected DaemonsScenario to query child Daemons root cleanly, got {outcome:?}"
    );
}

#[test]
fn capability_gate_rejects_duplicates_and_applies_missing_policy() {
    // Catches missing upfront duplicate rejection or wrong `MissingCapabilityPolicy` (`Fail` vs `Skip`) handling.
    let host = EnvironmentHost::builder().with_guests(shared_guests()).with_daemons(false).build();

    let duplicate = sample_spec::<PassScenario>()
        .with_capability(RawCapabilitySpec::Library)
        .with_capability(RawCapabilitySpec::Library);
    assert_eq!(host.run_sync(&duplicate), RawEnvironmentOutcome::DuplicateCapability { kind: text!("library") });

    let missing_fail = sample_spec::<PassScenario>()
        .with_capability(RawCapabilitySpec::Daemons)
        .with_missing_capability(MissingCapabilityPolicy::Fail);
    assert!(matches!(host.run_sync(&missing_fail), RawEnvironmentOutcome::Failed { steps_run: 0, .. }));

    let missing_skip = sample_spec::<PassScenario>()
        .with_capability(RawCapabilitySpec::Custom { kind: KindName::new("example.gpu.offscreen"), config: Vec::new() })
        .with_missing_capability(MissingCapabilityPolicy::Skip);
    assert!(matches!(host.run_sync(&missing_skip), RawEnvironmentOutcome::Skipped { .. }));
}

#[test]
fn module_resolver_loads_guest_bytes_by_digest() {
    // Catches broken `ModuleSource::Digest` resolution via `ModuleResolver`.
    struct MapResolver(BTreeMap<Digest, Vec<u8>>);
    impl ModuleResolver for MapResolver {
        fn resolve(&self, digest: Digest) -> Result<Vec<u8>, ProviderError> {
            self.0.get(&digest).cloned().ok_or_else(|| ProviderError::Failed(text!("digest not found")))
        }
    }

    let digest = Digest::of(SAMPLE_WASM);
    let resolver = Arc::new(MapResolver(BTreeMap::from([(digest, SAMPLE_WASM.to_vec())])));
    let host = EnvironmentHost::builder().with_guests(shared_guests()).with_module_resolver(resolver).build();
    let spec = RawEnvironmentSpec::new(PassScenario::NAME).with_module(RawModuleSource::Digest(digest));
    assert!(matches!(host.run_sync(&spec), RawEnvironmentOutcome::Passed { .. }));
}

/// Caller actor used to verify fair round-robin scheduling across multiple callers through `Environments`.
#[derive(Debug, Default, Plain)]
#[kind(name = "aether.env.test.caller")]
struct TestCaller {
    completed: Vec<u64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.env.test.caller_config")]
struct TestCallerConfig;

#[derive(Debug, Clone, PartialEq, Eq, Bound)]
#[kind(name = "aether.env.test.submit")]
struct SubmitSpec {
    tag: u64,
    spec: EnvironmentSpec,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.env.test.get_completed")]
struct GetCompleted;

#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.env.test.completed_list")]
struct CompletedList(Vec<u64>);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.env.test.run_ctx")]
struct RunCtx(u64);

#[actor(key = u64, depends(Environments))]
impl TestCaller {
    fn begin(_: TestCallerConfig) -> Result<Self, Fault> {
        Ok(Self::default())
    }

    #[tell]
    fn submit(&mut self, msg: SubmitSpec, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        turn.to(path::<Environments>(())).ask(&RunEnvironment { spec: msg.spec }, &RunCtx(msg.tag))?;

        Ok(())
    }

    #[request]
    fn get_completed(&mut self, _: GetCompleted) -> Result<CompletedList, Fault> {
        Ok(CompletedList(self.completed.clone()))
    }

    #[answer]
    fn done(
        &mut self,
        (answered, RunCtx(tag)): (Answered<EnvironmentResult>, RunCtx),
        _: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        if let Answered::Yes(EnvironmentResult { outcome: EnvironmentOutcome::Passed { .. }, .. }) = answered {
            self.completed.push(tag);
        }

        Ok(())
    }
}

desk!(
    struct EnvDesk(());
);

impl Bootstrap<EnvDesk> for Environments {
    const SECTION: &'static str = "environments";
    type Settings = ();
    type Needs = ();
    type Provides = ();

    async fn bootstrap((): (), (): (), cx: &mut Bootstrapping<'_, EnvDesk, Self>) -> Result<(), Unbuilt> {
        let host = default_host();
        let given = cx.hand(host);
        cx.begin(&(), EnvironmentsConfig { host: given, max_concurrent_cpu: 1 })?;

        Ok(())
    }
}

#[test]
fn environments_root_lists_capabilities_and_schedules_blocking_runs_fairly() -> Result<(), Unheard> {
    // Catches broken `Environments` ADR-0072 blocking `EnvRunner` dispatch, permit tracking, or capability listing.
    let program = EnvDesk::program().with_cycle::<()>().root::<Environments>();
    let mut harness = Harness::of(program)?;
    Steps::engine(harness.host()).set_blocking(Arc::new(InlineBlocking));

    let envs = harness.root::<Environments>();
    let asked_caps = harness.ask(envs, &ListCapabilities)?;
    let Answered::Yes(CapabilityList { capabilities }) = harness.answer(asked_caps)? else {
        panic!("ListCapabilities should answer");
    };
    assert!(capabilities.contains(&Str::from_static("files")));
    assert!(capabilities.contains(&Str::from_static("library")));
    assert!(capabilities.contains(&Str::from_static("daemons")));

    Steps::engine(harness.host()).add_root::<TestCaller>(&1, TestCallerConfig).expect("add caller 1");
    Steps::engine(harness.host()).add_root::<TestCaller>(&2, TestCallerConfig).expect("add caller 2");
    let table = Steps::engine(harness.host()).table();
    let caller_a = ActorRef::<TestCaller>::found(
        Table::resolve(table, &ActorPath::new("aether.env.test.caller:1")).expect("caller 1 live"),
    );
    let caller_b = ActorRef::<TestCaller>::found(
        Table::resolve(table, &ActorPath::new("aether.env.test.caller:2")).expect("caller 2 live"),
    );

    let wasm_blob = harness.put(SAMPLE_WASM.to_vec())?;
    let mail_spec = EnvironmentSpec::new(PassScenario::NAME).with_module(ModuleSource::Inline(wasm_blob));

    // Caller A submits 2 runs and Caller B submits 2 runs while `max_concurrent_cpu = 1`.
    harness.tell(caller_a, &SubmitSpec { tag: 101, spec: mail_spec.clone() })?;
    harness.tell(caller_a, &SubmitSpec { tag: 102, spec: mail_spec.clone() })?;
    harness.tell(caller_b, &SubmitSpec { tag: 201, spec: mail_spec.clone() })?;
    harness.tell(caller_b, &SubmitSpec { tag: 202, spec: mail_spec })?;

    harness.settle_blocking();

    let ask_a = harness.ask(caller_a, &GetCompleted)?;
    let Answered::Yes(CompletedList(done_a)) = harness.answer(ask_a)? else {
        panic!("caller A should answer");
    };
    let ask_b = harness.ask(caller_b, &GetCompleted)?;
    let Answered::Yes(CompletedList(done_b)) = harness.answer(ask_b)? else {
        panic!("caller B should answer");
    };
    assert_eq!(done_a, vec![101, 102]);
    assert_eq!(done_b, vec![201, 202]);

    Ok(())
}
