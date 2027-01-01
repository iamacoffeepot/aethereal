//! Real-Wasmtime integration tests for `aethereal-environments` (ADR-0077).

#![cfg(all(not(target_arch = "wasm32"), feature = "test-guest"))]

use aethereal_actor::{ActorRef, Answered, Fault, Guests, Table, Turn, actor, path};
use aethereal_chassis_headless::guest::Runtime;
use aethereal_data::{ActorPath, Bound, Digest, FilePath, Kind, KindName, Plain, Str, text};
use aethereal_environments::{
    CapabilityList, CapabilitySpec, ClockMode, EnvironmentHost, EnvironmentOutcome, EnvironmentResult, EnvironmentSpec,
    Environments, EnvironmentsConfig, FilesAccess, ListCapabilities, MAX_ENV_DIMENSION_PIXELS, MissingCapabilityPolicy,
    ModuleResolver, ModuleSource, OverlayPersistence, ProviderError, RawCapabilitySpec, RawEnvironmentOutcome,
    RawEnvironmentSpec, RawEvidenceItem, RawFilesCapability, RawModuleSource, RawOverlayDiff, RawSeededFile,
    RenderMode, RunEnvironment, StepBudget,
};
use aethereal_guest_environments_sample::{
    DaemonsScenario, FailScenario, FilesOverlayScenario, OffscreenRenderScenario, PassScenario, PingPongScenario,
    ReadFrameWithoutRenderScenario, ReadOnlyFilesScenario, SleepScenario, StallScenario, TrapScenario,
};
use aethereal_substrate::harness::{Harness, Steps, Unheard, desk};
use aethereal_substrate::{
    BlockingRunner, BlockingWork, Bootstrap, Bootstrapping, Clock, Host, InlineBlocking, Unbuilt,
};
use core::sync::atomic::{AtomicU64, Ordering};
use std::collections::{BTreeMap, VecDeque};
use std::env;
use std::ffi::OsStr;
use std::io::Cursor;
use std::sync::Arc;
use std::sync::Mutex;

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
        cx.begin(&(), EnvironmentsConfig { host: given, max_concurrent_cpu: 1, max_concurrent_gpu: 1 })?;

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

/// Opens a primary GPU adapter honoring `AETHEREAL_REQUIRE_GPU=1` (matching `aethereal-render::host::test_gpu`).
fn open_test_gpu(purpose: &str) -> Option<(wgpu::Device, wgpu::Queue)> {
    let required =
        env::var_os("AETHEREAL_REQUIRE_GPU").as_deref().is_some_and(|raw| !raw.is_empty() && raw != OsStr::new("0"));
    let mut described = wgpu::InstanceDescriptor::new_without_display_handle_from_env();
    described.backends &= wgpu::Backends::PRIMARY;
    let instance = wgpu::Instance::new(described);
    let adapter = match pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default())) {
        Ok(adapter) => adapter,
        Err(why) => {
            assert!(!required, "AETHEREAL_REQUIRE_GPU is set, but no GPU adapter opened ({purpose}): {why}");
            return None;
        }
    };
    let limits = aethereal_render::Gpu::limits(&adapter.limits());
    let descriptor = wgpu::DeviceDescriptor { required_limits: limits, ..wgpu::DeviceDescriptor::default() };
    match pollster::block_on(adapter.request_device(&descriptor)) {
        Ok(pair) => Some(pair),
        Err(why) => {
            assert!(!required, "AETHEREAL_REQUIRE_GPU is set, but device request failed ({purpose}): {why}");
            None
        }
    }
}

/// Decodes a PNG image into `(width, height, rgb_bytes)` verifying valid PNG structure.
fn decode_png_rgb(bytes: &[u8]) -> (u32, u32, Vec<u8>) {
    let decoder = png::Decoder::new(Cursor::new(bytes));
    let mut reader = decoder.read_info().expect("valid PNG");
    let mut buf = vec![0u8; reader.output_buffer_size().expect("PNG output size")];
    let info = reader.next_frame(&mut buf).expect("decode PNG frame");
    buf.truncate(info.buffer_size());

    (info.width, info.height, buf)
}

#[test]
fn read_frame_without_render_capability_reports_failed_capture() {
    // Catches `TestControl::read_frame` hanging or panicking when `CapabilitySpec::Render` was not requested.
    let host = default_host();
    let outcome = host.run_sync(&sample_spec::<ReadFrameWithoutRenderScenario>());

    assert!(
        matches!(outcome, RawEnvironmentOutcome::Passed { ref summary, .. } if summary.as_str() == "read_frame rejected without render"),
        "expected ReadFrameWithoutRenderScenario to pass cleanly, got {outcome:?}"
    );
}

#[test]
fn render_capability_gate_rejects_invalid_dimensions_duplicates_and_missing_gpu() {
    // Catches missing upfront validation of invalid `RenderMode` dimensions, duplicate `Render` specs, or missing GPU
    // `Fail` vs `Skip` policy handling on a CPU-only `EnvironmentHost`.
    let cpu_host = default_host();
    assert!(!cpu_host.list_capabilities().contains(&Str::from_static("render")));

    let zero_width = sample_spec::<PassScenario>()
        .with_capability(RawCapabilitySpec::Render(RenderMode::Offscreen { width_pixels: 0, height_pixels: 64 }));
    assert!(matches!(cpu_host.run_sync(&zero_width), RawEnvironmentOutcome::Failed { steps_run: 0, .. }));

    let oversized = sample_spec::<PassScenario>().with_capability(RawCapabilitySpec::Render(RenderMode::Offscreen {
        width_pixels: MAX_ENV_DIMENSION_PIXELS + 1,
        height_pixels: 64,
    }));
    assert!(matches!(cpu_host.run_sync(&oversized), RawEnvironmentOutcome::Failed { steps_run: 0, .. }));

    let duplicate_render = sample_spec::<PassScenario>()
        .with_capability(RawCapabilitySpec::Render(RenderMode::Offscreen { width_pixels: 64, height_pixels: 64 }))
        .with_capability(RawCapabilitySpec::Render(RenderMode::Offscreen { width_pixels: 128, height_pixels: 128 }));
    assert_eq!(
        cpu_host.run_sync(&duplicate_render),
        RawEnvironmentOutcome::DuplicateCapability { kind: text!("render") }
    );

    let missing_fail = sample_spec::<PassScenario>()
        .with_capability(RawCapabilitySpec::Render(RenderMode::Offscreen { width_pixels: 64, height_pixels: 64 }))
        .with_missing_capability(MissingCapabilityPolicy::Fail);
    assert!(matches!(cpu_host.run_sync(&missing_fail), RawEnvironmentOutcome::Failed { steps_run: 0, .. }));

    let missing_skip = sample_spec::<PassScenario>()
        .with_capability(RawCapabilitySpec::Render(RenderMode::Offscreen { width_pixels: 64, height_pixels: 64 }))
        .with_missing_capability(MissingCapabilityPolicy::Skip);
    assert!(matches!(cpu_host.run_sync(&missing_skip), RawEnvironmentOutcome::Skipped { .. }));
}

#[test]
fn offscreen_render_captures_non_blank_png_and_deterministic_rgba_digest() {
    // Catches broken shared-GPU `OffscreenRenderRig`, missing `TestControl` draw-list wiring, broken `ReadFrame`
    // readback/PNG encoding, or non-deterministic `rgba_digest` across repeated isolated child Engine runs.
    let Some((device, queue)) = open_test_gpu("aethereal-environments offscreen render test") else {
        return;
    };
    let host = EnvironmentHost::builder().with_guests(shared_guests()).with_shared_gpu(device, queue).build();
    assert!(host.list_capabilities().contains(&Str::from_static("render")));

    let spec = sample_spec::<OffscreenRenderScenario>()
        .with_capability(RawCapabilitySpec::Render(RenderMode::Offscreen { width_pixels: 64, height_pixels: 48 }));

    let run_once = || match host.run_sync(&spec) {
        RawEnvironmentOutcome::Passed { summary, frames, .. } => {
            assert_eq!(summary, text!("captured 64x48"));
            assert_eq!(frames.len(), 1);
            let frame = &frames[0];
            assert_eq!(frame.label, text!("offscreen-quad"));
            assert_eq!((frame.width_pixels, frame.height_pixels), (64, 48));
            let (w, h, rgb) = decode_png_rgb(&frame.png);
            assert_eq!((w, h), (64, 48));
            assert!(rgb.iter().any(|&channel| channel > 0), "captured offscreen PNG must not be blank");
            // Solid coral shader writes high red and lower green/blue channels across the quad.
            assert!(rgb[0] > 180 && rgb[0] > rgb[1] && rgb[0] > rgb[2], "expected coral pixel, got {:?}", &rgb[..3]);
            frame.rgba_digest
        }
        other => panic!("expected Passed with captured offscreen frame, got {other:?}"),
    };

    let digest_first = run_once();
    let digest_second = run_once();
    assert_eq!(digest_first, digest_second, "identical offscreen renders must yield deterministic rgba_digest");
}

/// Deterministic blocking runner that queues `EnvRunner` turns so tests inspect exact concurrent permit counts and
/// completion order across split CPU and 1-slot GPU lanes.
#[derive(Default)]
struct ManualBlocking {
    queue: Mutex<VecDeque<BlockingWork>>,
}

impl ManualBlocking {
    fn queued(&self) -> usize {
        self.queue.lock().expect("manual blocking lock").len()
    }

    fn run_at(&self, index: usize) -> bool {
        let work = self.queue.lock().expect("manual blocking lock").remove(index);
        match work {
            Some(work) => {
                work.run(0);
                true
            }
            None => false,
        }
    }

    fn run_front(&self) -> bool {
        self.run_at(0)
    }
}

impl BlockingRunner for ManualBlocking {
    fn run(&self, work: BlockingWork, _: usize) {
        self.queue.lock().expect("manual blocking lock").push_back(work);
    }
}

desk!(
    struct GpuFairDesk(());
);

impl Bootstrap<GpuFairDesk> for Environments {
    const SECTION: &'static str = "gpu_fair_environments";
    type Settings = ();
    type Needs = ();
    type Provides = ();

    async fn bootstrap((): (), (): (), cx: &mut Bootstrapping<'_, GpuFairDesk, Self>) -> Result<(), Unbuilt> {
        let (device, queue) = wgpu::Device::noop(&wgpu::DeviceDescriptor::default());
        let host = EnvironmentHost::builder().with_guests(shared_guests()).with_shared_gpu(device, queue).build();
        let given = cx.hand(host);
        cx.begin(&(), EnvironmentsConfig { host: given, max_concurrent_cpu: 2, max_concurrent_gpu: 1 })?;

        Ok(())
    }
}

#[test]
fn environments_root_enforces_one_slot_gpu_fairness_while_cpu_runs_concurrently() -> Result<(), Unheard> {
    // Catches GPU runs exceeding the 1-slot GPU semaphore, GPU queues blocking concurrent CPU-only runs, or a burst
    // GPU caller starving a second GPU caller instead of interleaving round-robin.
    let program = GpuFairDesk::program().with_cycle::<()>().root::<Environments>();
    let mut harness = Harness::of(program)?;
    let manual = Arc::new(ManualBlocking::default());
    Steps::engine(harness.host()).set_blocking(Arc::clone(&manual) as Arc<dyn BlockingRunner>);

    let envs = harness.root::<Environments>();
    let asked_caps = harness.ask(envs, &ListCapabilities)?;
    let Answered::Yes(CapabilityList { capabilities }) = harness.answer(asked_caps)? else {
        panic!("ListCapabilities should answer");
    };
    assert!(capabilities.contains(&Str::from_static("render")));

    Steps::engine(harness.host()).add_root::<TestCaller>(&1, TestCallerConfig).expect("caller 1");
    Steps::engine(harness.host()).add_root::<TestCaller>(&2, TestCallerConfig).expect("caller 2");
    Steps::engine(harness.host()).add_root::<TestCaller>(&3, TestCallerConfig).expect("caller 3");
    let table = Steps::engine(harness.host()).table();
    let caller_a = ActorRef::<TestCaller>::found(
        Table::resolve(table, &ActorPath::new("aether.env.test.caller:1")).expect("caller 1 live"),
    );
    let caller_b = ActorRef::<TestCaller>::found(
        Table::resolve(table, &ActorPath::new("aether.env.test.caller:2")).expect("caller 2 live"),
    );
    let caller_c = ActorRef::<TestCaller>::found(
        Table::resolve(table, &ActorPath::new("aether.env.test.caller:3")).expect("caller 3 live"),
    );

    let wasm_blob = harness.put(SAMPLE_WASM.to_vec())?;
    let gpu_spec = EnvironmentSpec::new(PassScenario::NAME)
        .with_module(ModuleSource::Inline(wasm_blob.clone()))
        .with_capability(CapabilitySpec::Render(RenderMode::Offscreen { width_pixels: 32, height_pixels: 32 }));
    let cpu_spec = EnvironmentSpec::new(PassScenario::NAME).with_module(ModuleSource::Inline(wasm_blob));

    // Caller A submits a burst of 3 GPU runs: A1 occupies the single GPU slot while A2 and A3 wait in A's queue.
    harness.tell(caller_a, &SubmitSpec { tag: 101, spec: gpu_spec.clone() })?;
    harness.tell(caller_a, &SubmitSpec { tag: 102, spec: gpu_spec.clone() })?;
    harness.tell(caller_a, &SubmitSpec { tag: 103, spec: gpu_spec.clone() })?;
    harness.settle();
    assert_eq!(manual.queued(), 1, "only 1 GPU run may start while A2/A3 wait for the single GPU slot");

    // While A1 holds the GPU slot, Caller B queues 2 GPU runs and Caller C queues 2 CPU runs.
    harness.tell(caller_b, &SubmitSpec { tag: 201, spec: gpu_spec.clone() })?;
    harness.tell(caller_b, &SubmitSpec { tag: 202, spec: gpu_spec })?;
    harness.tell(caller_c, &SubmitSpec { tag: 301, spec: cpu_spec.clone() })?;
    harness.tell(caller_c, &SubmitSpec { tag: 302, spec: cpu_spec })?;
    harness.settle();

    // Queue order: [GPU A1, CPU C1, CPU C2] -> strictly 1 GPU slot active while BOTH CPU runs dispatch concurrently!
    assert_eq!(manual.queued(), 3, "expected exactly 1 GPU + 2 CPU workers active concurrently");

    // Finish both CPU runs (indices 1 and 1 after pop) while GPU A1 is still pending in slot 0.
    assert!(manual.run_at(1));
    assert!(manual.run_at(1));
    harness.settle();

    let ask_c = harness.ask(caller_c, &GetCompleted)?;
    let Answered::Yes(CompletedList(mut done_c)) = harness.answer(ask_c)? else {
        panic!("caller C should answer");
    };
    done_c.sort_unstable();
    assert_eq!(done_c, vec![301, 302], "CPU runs must finish while GPU slot is occupied");
    assert_eq!(manual.queued(), 1, "only 1 GPU run must be in flight");

    // Drain the 5 GPU runs one at a time, asserting strictly 1 in-flight GPU run and round-robin interleaving
    // (101 -> 102 -> 201 -> 103 -> 202) so Caller B's 201 is never starved behind Caller A's burst!
    let read_done = |harness: &mut Harness<GpuFairDesk>, caller: ActorRef<TestCaller>| -> Result<Vec<u64>, Unheard> {
        let ask = harness.ask(caller, &GetCompleted)?;
        let Answered::Yes(CompletedList(done)) = harness.answer(ask)? else {
            panic!("caller should answer");
        };
        Ok(done)
    };

    assert!(manual.run_front());
    harness.settle();
    assert_eq!(read_done(&mut harness, caller_a)?, vec![101]);
    assert_eq!(read_done(&mut harness, caller_b)?, Vec::<u64>::new());
    assert_eq!(manual.queued(), 1, "next GPU run (102) dispatches strictly 1 at a time");

    assert!(manual.run_front());
    harness.settle();
    assert_eq!(read_done(&mut harness, caller_a)?, vec![101, 102]);
    assert_eq!(read_done(&mut harness, caller_b)?, Vec::<u64>::new());
    assert_eq!(manual.queued(), 1, "Caller B's 201 dispatches next in round-robin order");

    assert!(manual.run_front());
    harness.settle();
    assert_eq!(read_done(&mut harness, caller_a)?, vec![101, 102]);
    assert_eq!(read_done(&mut harness, caller_b)?, vec![201]);
    assert_eq!(manual.queued(), 1, "Caller A's 103 dispatches next in round-robin order");

    assert!(manual.run_front());
    harness.settle();
    assert_eq!(read_done(&mut harness, caller_a)?, vec![101, 102, 103]);
    assert_eq!(read_done(&mut harness, caller_b)?, vec![201]);
    assert_eq!(manual.queued(), 1, "Caller B's 202 dispatches last");

    assert!(manual.run_front());
    harness.settle();
    assert_eq!(read_done(&mut harness, caller_a)?, vec![101, 102, 103]);
    assert_eq!(read_done(&mut harness, caller_b)?, vec![201, 202]);
    assert_eq!(manual.queued(), 0);

    Ok(())
}
