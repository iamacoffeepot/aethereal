//! End-to-end real-Wasmtime tests for Bloomery's ADR-0077 CPU capability providers (`BloomeryTreeOverlay`,
//! `BloomeryJournalOverlay` over `OverlayVault`, capability gate, and fair scheduling).

use super::{
    BLOOMERY_JOURNAL_OVERLAY_KIND, BLOOMERY_SCREENS_KIND, BLOOMERY_TREE_OVERLAY_KIND, CaptureEnvironmentInput,
    CapturedEnvironmentOutput, CloseEnvironmentInput, ClosedEnvironmentOutput, DriveEnvironmentInput, EnvironmentTools,
    JournalOverlayMode, ListEnvironmentsInput, OpenEnvironmentInput, ResetEnvironmentInput, StepEnvironmentInput,
    ToolJournalOverlay, ToolModuleSource, ToolOverlayFile, ToolTreeOverlay, TreeOverlayParams,
    bloomery_child_journal_settings, bloomery_cpu_environment_host, bloomery_gpu_environment_host,
    bloomery_studio_environment_host,
};
use aethereal_actor::{ActorRef, Answered, Fault, Guests, Table, Turn, actor, path};
use aethereal_bloomery_journal::memory::Memory;
use aethereal_bloomery_journal::{Batch, Blob, Cause, Decision, Ref, Seq, Vault};
use aethereal_bloomery_tree::{Name, Node, Tree};
use aethereal_chassis_headless::guest::Runtime;
use aethereal_data::{ActorPath, Bound, FilePath, Kind, KindName, PathSegment, Plain, Str, text, to_bytes};
use aethereal_environments::{
    CapabilityList, ClockMode, EnvironmentHost, EnvironmentOutcome, EnvironmentResult, EnvironmentSpec, Environments,
    EnvironmentsConfig, FilesAccess, ListCapabilities, MAX_ENV_DIMENSION_PIXELS, MissingCapabilityPolicy, ModuleSource,
    OverlayPersistence, RawCapabilitySpec, RawEnvironmentOutcome, RawEnvironmentSpec, RawFilesCapability,
    RawModuleSource, RawOverlayDiff, RawSeededFile, RenderMode, RunEnvironment, StepBudget, StoppedClock,
};
use aethereal_guest_env_scenario::{
    BloomeryTreeAndJournalScenario, ChildNote, IdleScenario, InteractiveCounterSessionScenario, QuickFailScenario,
    QuickPassScenario, ReadOnlyTreeScenario, SpinScenario, UiVerificationScenario,
};
use aethereal_substrate::harness::{Harness, Steps, Unheard, desk};
use aethereal_substrate::{Bootstrap, Bootstrapping, Host, InlineBlocking, Unbuilt};
use std::collections::BTreeMap;
use std::env;
use std::ffi::OsStr;
use std::io::Cursor;
use std::sync::Arc;

/// Compiled Bloomery scenario WASM guest module.
const ENV_SCENARIO_WASM: &[u8] = include_bytes!(env!("AETHEREAL_GUEST_ENV_SCENARIO"));

fn shared_guests() -> Arc<dyn Guests> {
    Arc::new(Runtime::default())
}

/// Seeds a parent in-memory `Vault` with a `Tree` holding `fixture/entry.rs` and one parent journal event at `Seq(1)`.
fn seed_parent_vault() -> (Arc<Memory>, Ref<Tree>) {
    let parent = Arc::new(Memory::default());
    let mut batch = Batch::new();
    let main_blob = batch.stage(&Blob(b"fn main() {}\n".to_vec())).expect("stage main.rs blob");
    let src_tree = Tree::new(BTreeMap::from([(Name::parse("entry.rs").expect("valid name"), Node::File(main_blob))]));
    let src_ref = batch.stage(&src_tree).expect("stage src tree");
    let root_tree =
        Tree::new(BTreeMap::from([(Name::parse("fixture").expect("valid name"), Node::Directory(src_ref))]));
    let root_ref = batch.stage(&root_tree).expect("stage root tree");
    batch.event(&ChildNote { label: text!("parent-seed") }, Cause::Seed).expect("stage parent event");

    let (artifacts, events, schemas) = batch.into_parts();
    let decision = pollster::block_on(parent.append(Seq::ZERO, 1_000, events, artifacts, schemas)).expect("append");
    assert_eq!(decision, Decision::Committed { first: Seq::new(1), head: Seq::new(1) });

    (parent, root_ref)
}

fn bloomery_host(parent: Arc<dyn Vault>) -> EnvironmentHost {
    bloomery_cpu_environment_host(shared_guests(), Arc::new(StoppedClock), parent, bloomery_child_journal_settings())
}

#[test]
fn tree_overlay_and_snapshot_journal_run_isolated_and_return_diff_without_mutating_parent() {
    // Catches broken `BloomeryTreeOverlay` tree walking, broken `OverlayVault` snapshot sequence numbering,
    // missing overlay diff capture, or child writes leaking back into the parent `Vault`.
    let (parent, root_tree) = seed_parent_vault();
    let host = bloomery_host(Arc::clone(&parent) as Arc<dyn Vault>);

    let tree_params = to_bytes(&TreeOverlayParams { tree: root_tree }).expect("encode tree params");
    let journal_cfg = to_bytes(&JournalOverlayMode::ParentSnapshotOverlay).expect("encode journal mode");

    let spec = RawEnvironmentSpec::new(BloomeryTreeAndJournalScenario::NAME)
        .with_module(RawModuleSource::Inline(ENV_SCENARIO_WASM.to_vec()))
        .with_capability(RawCapabilitySpec::Files(RawFilesCapability::HostMount {
            kind: BLOOMERY_TREE_OVERLAY_KIND,
            params: tree_params,
            access: FilesAccess::WritableOverlay,
        }))
        .with_capability(RawCapabilitySpec::Custom { kind: BLOOMERY_JOURNAL_OVERLAY_KIND, config: journal_cfg })
        .with_persistence(OverlayPersistence::ReturnDiff);

    match host.run_sync(&spec) {
        RawEnvironmentOutcome::Passed { summary, diff, .. } => {
            assert_eq!(summary, text!("tree+journal ok at seq 2"));
            assert_eq!(
                diff,
                RawOverlayDiff {
                    written: vec![RawSeededFile {
                        path: FilePath::parse("fixture/entry.rs").expect("valid path"),
                        bytes: b"fn main() { println!(\"sandbox\"); }\n".to_vec(),
                    }],
                    removed: Vec::new(),
                }
            );
        }
        other => panic!("expected Passed with diff and child seq 2, got {other:?}"),
    }

    // Parent vault must remain untouched at head Seq(1).
    let parent_head = pollster::block_on(parent.open()).expect("open parent");
    assert_eq!(parent_head, Seq::new(1));
}

#[test]
fn empty_memory_journal_starts_at_seq_zero_and_read_only_tree_blocks_writes() {
    // Catches `JournalOverlayMode::EmptyMemory` inheriting parent entries or `FilesAccess::ReadOnly` allowing writes.
    let (parent, root_tree) = seed_parent_vault();
    let host = bloomery_host(Arc::clone(&parent) as Arc<dyn Vault>);
    let tree_params = to_bytes(&TreeOverlayParams { tree: root_tree }).expect("encode tree params");
    let empty_journal_cfg = to_bytes(&JournalOverlayMode::EmptyMemory).expect("encode empty mode");

    let empty_spec = RawEnvironmentSpec::new(BloomeryTreeAndJournalScenario::NAME)
        .with_module(RawModuleSource::Inline(ENV_SCENARIO_WASM.to_vec()))
        .with_capability(RawCapabilitySpec::Files(RawFilesCapability::HostMount {
            kind: BLOOMERY_TREE_OVERLAY_KIND,
            params: tree_params.clone(),
            access: FilesAccess::WritableOverlay,
        }))
        .with_capability(RawCapabilitySpec::Custom { kind: BLOOMERY_JOURNAL_OVERLAY_KIND, config: empty_journal_cfg });
    assert!(
        matches!(host.run_sync(&empty_spec), RawEnvironmentOutcome::Passed { ref summary, .. } if summary.as_str() == "tree+journal ok at seq 1"),
        "EmptyMemory child journal should start at Seq(0) and commit child event at Seq(1)"
    );

    let ro_spec = RawEnvironmentSpec::new(ReadOnlyTreeScenario::NAME)
        .with_module(RawModuleSource::Inline(ENV_SCENARIO_WASM.to_vec()))
        .with_capability(RawCapabilitySpec::Files(RawFilesCapability::HostMount {
            kind: BLOOMERY_TREE_OVERLAY_KIND,
            params: tree_params,
            access: FilesAccess::ReadOnly,
        }));
    assert!(
        matches!(host.run_sync(&ro_spec), RawEnvironmentOutcome::Passed { ref summary, .. } if summary.as_str() == "tree read-only enforced")
    );
}

#[test]
fn bloomery_host_enforces_fail_budget_stall_duplicate_and_missing_capability_gates() {
    // Catches regressions in failure verdicts, step budget, stall detection, duplicate checks, or missing policies.
    let (parent, _) = seed_parent_vault();
    let host = bloomery_host(parent);
    let base =
        |kind: KindName| RawEnvironmentSpec::new(kind).with_module(RawModuleSource::Inline(ENV_SCENARIO_WASM.to_vec()));

    assert!(matches!(
        host.run_sync(&base(QuickFailScenario::NAME)),
        RawEnvironmentOutcome::Failed { ref reason, .. } if reason.as_str() == "bloomery failure"
    ));

    let spin = base(SpinScenario::NAME).with_clock(ClockMode::Stepped(StepBudget::Max(16)));
    assert_eq!(host.run_sync(&spin), RawEnvironmentOutcome::StepBudgetExceeded { steps_run: 16 });

    assert!(matches!(host.run_sync(&base(IdleScenario::NAME)), RawEnvironmentOutcome::Stalled { .. }));

    let dup = base(QuickPassScenario::NAME)
        .with_capability(RawCapabilitySpec::Custom { kind: BLOOMERY_JOURNAL_OVERLAY_KIND, config: Vec::new() })
        .with_capability(RawCapabilitySpec::Custom { kind: BLOOMERY_JOURNAL_OVERLAY_KIND, config: Vec::new() });
    assert_eq!(
        host.run_sync(&dup),
        RawEnvironmentOutcome::DuplicateCapability { kind: Str::copy_str(BLOOMERY_JOURNAL_OVERLAY_KIND.as_str()) }
    );

    let missing_fail = base(QuickPassScenario::NAME)
        .with_capability(RawCapabilitySpec::Custom {
            kind: KindName::new("bloomery.env.unregistered"),
            config: Vec::new(),
        })
        .with_missing_capability(MissingCapabilityPolicy::Fail);
    assert!(matches!(host.run_sync(&missing_fail), RawEnvironmentOutcome::Failed { steps_run: 0, .. }));

    let missing_skip = base(QuickPassScenario::NAME)
        .with_capability(RawCapabilitySpec::Custom {
            kind: KindName::new("bloomery.env.unregistered"),
            config: Vec::new(),
        })
        .with_missing_capability(MissingCapabilityPolicy::Skip);
    assert!(matches!(host.run_sync(&missing_skip), RawEnvironmentOutcome::Skipped { .. }));
}

#[derive(Debug, Default, Plain)]
#[kind(name = "bloomery.env.test.fair_caller")]
struct FairCaller {
    tags: Vec<u64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.env.test.fair_caller_config")]
struct FairCallerConfig;

#[derive(Debug, Clone, PartialEq, Eq, Bound)]
#[kind(name = "bloomery.env.test.fair_submit")]
struct FairSubmit {
    tag: u64,
    spec: EnvironmentSpec,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.env.test.fair_read")]
struct FairRead;

#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.env.test.fair_tags")]
struct FairTags(Vec<u64>);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.env.test.fair_ctx")]
struct FairCtx(u64);

#[actor(key = u64, depends(Environments))]
impl FairCaller {
    fn begin(_: FairCallerConfig) -> Result<Self, Fault> {
        Ok(Self::default())
    }

    #[tell]
    fn submit(&mut self, msg: FairSubmit, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        turn.to(path::<Environments>(())).ask(&RunEnvironment { spec: msg.spec }, &FairCtx(msg.tag))?;

        Ok(())
    }

    #[request]
    fn read(&mut self, _: FairRead) -> Result<FairTags, Fault> {
        Ok(FairTags(self.tags.clone()))
    }

    #[answer]
    fn completed(
        &mut self,
        (answered, FairCtx(tag)): (Answered<EnvironmentResult>, FairCtx),
        _: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        if let Answered::Yes(EnvironmentResult { outcome: EnvironmentOutcome::Passed { .. }, .. }) = answered {
            self.tags.push(tag);
        }

        Ok(())
    }
}

desk!(
    struct BloomeryEnvDesk(());
);

impl Bootstrap<BloomeryEnvDesk> for Environments {
    const SECTION: &'static str = "bloomery_environments";
    type Settings = ();
    type Needs = ();
    type Provides = ();

    async fn bootstrap((): (), (): (), cx: &mut Bootstrapping<'_, BloomeryEnvDesk, Self>) -> Result<(), Unbuilt> {
        let (parent, _) = seed_parent_vault();
        let host = bloomery_host(parent);
        let given = cx.hand(host);
        cx.begin(
            &(),
            EnvironmentsConfig {
                host: given,
                max_concurrent_cpu: 2,
                max_concurrent_gpu: 1,
                max_sessions: 4,
                parent_renderer: aethereal_environments::ParentRenderer::None,
            },
        )?;

        Ok(())
    }
}

#[test]
fn bloomery_environments_root_lists_bloomery_providers_and_serves_concurrent_callers() -> Result<(), Unheard> {
    // Catches missing Bloomery provider registration in `ListCapabilities` or broken concurrent caller dispatch.
    let program = BloomeryEnvDesk::program().with_cycle::<()>().root::<Environments>();
    let mut harness = Harness::of(program)?;
    Steps::engine(harness.host()).set_blocking(Arc::new(InlineBlocking));

    let envs = harness.root::<Environments>();
    let asked = harness.ask(envs, &ListCapabilities)?;
    let Answered::Yes(CapabilityList { capabilities }) = harness.answer(asked)? else {
        panic!("ListCapabilities should answer");
    };
    assert!(capabilities.contains(&Str::copy_str(BLOOMERY_TREE_OVERLAY_KIND.as_str())));
    assert!(capabilities.contains(&Str::copy_str(BLOOMERY_JOURNAL_OVERLAY_KIND.as_str())));

    Steps::engine(harness.host()).add_root::<FairCaller>(&1, FairCallerConfig).expect("add caller 1");
    Steps::engine(harness.host()).add_root::<FairCaller>(&2, FairCallerConfig).expect("add caller 2");
    let table = Steps::engine(harness.host()).table();
    let c1 = ActorRef::<FairCaller>::found(
        Table::resolve(table, &ActorPath::new("bloomery.env.test.fair_caller:1")).expect("caller 1"),
    );
    let c2 = ActorRef::<FairCaller>::found(
        Table::resolve(table, &ActorPath::new("bloomery.env.test.fair_caller:2")).expect("caller 2"),
    );

    let wasm = harness.put(ENV_SCENARIO_WASM.to_vec())?;
    let spec = EnvironmentSpec::new(QuickPassScenario::NAME).with_module(ModuleSource::Inline(wasm));
    harness.tell(c1, &FairSubmit { tag: 1, spec: spec.clone() })?;
    harness.tell(c1, &FairSubmit { tag: 2, spec: spec.clone() })?;
    harness.tell(c2, &FairSubmit { tag: 10, spec: spec.clone() })?;
    harness.tell(c2, &FairSubmit { tag: 20, spec })?;
    harness.settle_blocking();

    let a1 = harness.ask(c1, &FairRead)?;
    let Answered::Yes(FairTags(mut t1)) = harness.answer(a1)? else {
        panic!("caller 1 should answer");
    };
    let a2 = harness.ask(c2, &FairRead)?;
    let Answered::Yes(FairTags(mut t2)) = harness.answer(a2)? else {
        panic!("caller 2 should answer");
    };
    t1.sort_unstable();
    t2.sort_unstable();
    assert_eq!(t1, vec![1, 2]);
    assert_eq!(t2, vec![10, 20]);

    Ok(())
}

/// Opens a primary GPU adapter honoring `AETHEREAL_REQUIRE_GPU=1` (matching `aethereal-render::host::test_gpu`).
fn open_bloomery_test_gpu(purpose: &str) -> Option<(wgpu::Device, wgpu::Queue)> {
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

/// Decodes PNG bytes into `(width, height, rgb_bytes)`.
fn decode_png_rgb(bytes: &[u8]) -> (u32, u32, Vec<u8>) {
    let decoder = png::Decoder::new(Cursor::new(bytes));
    let mut reader = decoder.read_info().expect("valid PNG header");
    let mut buf = vec![0u8; reader.output_buffer_size().expect("PNG output size")];
    let info = reader.next_frame(&mut buf).expect("decode PNG pixels");
    buf.truncate(info.buffer_size());

    (info.width, info.height, buf)
}

#[test]
fn bloomery_cpu_host_and_screens_provider_enforce_render_capability_gates() {
    // Catches CPU-only Bloomery host accepting `Render(Offscreen)`, broken `Fail`/`Skip` policy for missing GPU, or
    // `BloomeryScreensProvider` failing silently when `Render` or `Library` was omitted.
    let (parent, _) = seed_parent_vault();
    let cpu_host = bloomery_host(Arc::clone(&parent) as Arc<dyn Vault>);
    assert!(!cpu_host.list_capabilities().contains(&Str::from_static("render")));

    let missing_fail = RawEnvironmentSpec::new(QuickPassScenario::NAME)
        .with_module(RawModuleSource::Inline(ENV_SCENARIO_WASM.to_vec()))
        .with_capability(RawCapabilitySpec::Render(RenderMode::Offscreen { width_pixels: 128, height_pixels: 128 }))
        .with_missing_capability(MissingCapabilityPolicy::Fail);
    assert!(matches!(cpu_host.run_sync(&missing_fail), RawEnvironmentOutcome::Failed { steps_run: 0, .. }));

    let missing_skip = RawEnvironmentSpec::new(QuickPassScenario::NAME)
        .with_module(RawModuleSource::Inline(ENV_SCENARIO_WASM.to_vec()))
        .with_capability(RawCapabilitySpec::Render(RenderMode::Offscreen { width_pixels: 128, height_pixels: 128 }))
        .with_missing_capability(MissingCapabilityPolicy::Skip);
    assert!(matches!(cpu_host.run_sync(&missing_skip), RawEnvironmentOutcome::Skipped { .. }));

    let bad_dims = RawEnvironmentSpec::new(QuickPassScenario::NAME)
        .with_module(RawModuleSource::Inline(ENV_SCENARIO_WASM.to_vec()))
        .with_capability(RawCapabilitySpec::Render(RenderMode::Offscreen {
            width_pixels: MAX_ENV_DIMENSION_PIXELS + 1,
            height_pixels: 64,
        }));
    assert!(matches!(cpu_host.run_sync(&bad_dims), RawEnvironmentOutcome::Failed { steps_run: 0, .. }));

    let (device, queue) = wgpu::Device::noop(&wgpu::DeviceDescriptor::default());
    let gpu_host = bloomery_gpu_environment_host(
        shared_guests(),
        Arc::new(StoppedClock),
        parent,
        bloomery_child_journal_settings(),
        device,
        queue,
    );
    assert!(gpu_host.list_capabilities().contains(&Str::from_static("render")));
    assert!(gpu_host.list_capabilities().contains(&Str::copy_str(BLOOMERY_SCREENS_KIND.as_str())));

    let screens_without_render = RawEnvironmentSpec::new(QuickPassScenario::NAME)
        .with_module(RawModuleSource::Inline(ENV_SCENARIO_WASM.to_vec()))
        .with_capability(RawCapabilitySpec::Library)
        .with_capability(RawCapabilitySpec::Custom { kind: BLOOMERY_SCREENS_KIND, config: Vec::new() });
    assert!(matches!(gpu_host.run_sync(&screens_without_render), RawEnvironmentOutcome::Failed { steps_run: 0, .. }));

    let screens_without_library = RawEnvironmentSpec::new(QuickPassScenario::NAME)
        .with_module(RawModuleSource::Inline(ENV_SCENARIO_WASM.to_vec()))
        .with_capability(RawCapabilitySpec::Render(RenderMode::Offscreen { width_pixels: 64, height_pixels: 64 }))
        .with_capability(RawCapabilitySpec::Custom { kind: BLOOMERY_SCREENS_KIND, config: Vec::new() });
    assert!(matches!(gpu_host.run_sync(&screens_without_library), RawEnvironmentOutcome::Failed { steps_run: 0, .. }));
}

#[test]
fn bloomery_gpu_ui_verification_pins_drives_inspects_and_captures_deterministic_pngs() {
    // Catches broken shared-GPU `Screens` wiring inside a child Engine, missing `Screens` draw-root registration,
    // broken `InspectBoardScreen` / `DriveBoardScreen` from a compiled WASM scenario, blank offscreen PNGs, or
    // non-deterministic `rgba_digest` across repeated isolated child Engine runs.
    let Some((device, queue)) = open_bloomery_test_gpu("bloomery environments UI verification test") else {
        return;
    };
    let (parent, _) = seed_parent_vault();
    let host = bloomery_gpu_environment_host(
        shared_guests(),
        Arc::new(StoppedClock),
        parent,
        bloomery_child_journal_settings(),
        device,
        queue,
    );

    let spec = RawEnvironmentSpec::new(UiVerificationScenario::NAME)
        .with_module(RawModuleSource::Inline(ENV_SCENARIO_WASM.to_vec()))
        .with_capability(RawCapabilitySpec::Library)
        .with_capability(RawCapabilitySpec::Render(RenderMode::Offscreen { width_pixels: 320, height_pixels: 200 }))
        .with_capability(RawCapabilitySpec::Custom { kind: BLOOMERY_SCREENS_KIND, config: Vec::new() });

    let run_once = || match host.run_sync(&spec) {
        RawEnvironmentOutcome::Passed { summary, frames, .. } => {
            assert_eq!(summary, text!("ui screen pinned, driven, inspected, and captured"));
            assert_eq!(frames.len(), 2, "expected before-click and after-click captured PNG frames");
            assert_eq!(frames[0].label, text!("before-click"));
            assert_eq!(frames[1].label, text!("after-click"));
            assert_ne!(
                frames[0].rgba_digest, frames[1].rgba_digest,
                "rendered PNG digest must change after clicking Increment"
            );

            for frame in &frames {
                assert_eq!((frame.width_pixels, frame.height_pixels), (320, 200));
                let (w, h, rgb) = decode_png_rgb(&frame.png);
                assert_eq!((w, h), (320, 200));
                assert!(rgb.iter().any(|&channel| channel > 0), "captured UI PNG `{}` must not be blank", frame.label);
                let first_pixel = &rgb[0..3];
                assert!(
                    rgb.chunks_exact(3).any(|px| px != first_pixel),
                    "captured UI PNG `{}` should render distinct background, button, and text pixels",
                    frame.label
                );
            }

            (frames[0].rgba_digest, frames[1].rgba_digest)
        }
        other => panic!("expected Passed with captured UI frames, got {other:?}"),
    };

    let first_pair = run_once();
    let second_pair = run_once();
    assert_eq!(first_pair, second_pair, "repeated isolated UI verification runs must produce identical rgba_digests");
}

struct ToolsFixture {
    parent: Arc<Memory>,
    root_tree: Ref<Tree>,
}

impl Default for ToolsFixture {
    fn default() -> Self {
        let (parent, root_tree) = seed_parent_vault();
        Self { parent, root_tree }
    }
}

desk!(
    struct BloomeryToolsDesk(ToolsFixture);
);

impl Bootstrap<BloomeryToolsDesk> for Environments {
    const SECTION: &'static str = "bloomery_tools_environments";
    type Settings = ();
    type Needs = ();
    type Provides = ();

    async fn bootstrap((): (), (): (), cx: &mut Bootstrapping<'_, BloomeryToolsDesk, Self>) -> Result<(), Unbuilt> {
        let Some((device, queue)) = open_bloomery_test_gpu("bloomery interactive screens session via tools") else {
            return Err(Unbuilt::Failed(Box::new(std::io::Error::other("no GPU adapter"))));
        };
        let parent = Arc::clone(&cx.host().parent) as Arc<dyn Vault>;
        let host = bloomery_gpu_environment_host(
            cx.guests(),
            Arc::new(StoppedClock),
            parent,
            bloomery_child_journal_settings(),
            device,
            queue,
        );
        let given = cx.hand(host);
        cx.begin(
            &(),
            EnvironmentsConfig {
                host: given,
                max_concurrent_cpu: 2,
                max_concurrent_gpu: 1,
                max_sessions: 4,
                parent_renderer: aethereal_environments::ParentRenderer::None,
            },
        )?;

        Ok(())
    }
}

#[test]
fn interactive_bloomery_screens_session_drives_click_captures_delta_resets_and_returns_overlay_diff_via_tools()
-> Result<(), Unheard> {
    // Catches broken Bloomery `EnvironmentTools` wiring, broken interactive `Screens` + `TreeOverlay` +
    // `JournalOverlay` child session booting, missed pointer click on `CounterTestScreen`, leaked state across
    // `reset_environment`, missing overlay diff on `close_environment`, or writes leaking to the parent `Vault`.
    if open_bloomery_test_gpu("bloomery interactive screens session via tools preflight").is_none() {
        return Ok(());
    }

    let program = BloomeryToolsDesk::program()
        .with_cycle::<()>()
        .with_guests(shared_guests())
        .with_engine(aethereal_substrate::EngineSettings {
            read_limit: 1 << 24,
            mail_bytes: 1 << 25,
            blob_bytes: 1 << 27,
            ..Default::default()
        })
        .root::<Environments>()
        .root::<aethereal_tools::Tools>()
        .root::<aethereal_tools::Toolbox<(EnvironmentTools,), aethereal_tools::Tools>>();
    let mut harness = Harness::of(program)?;
    let parent = Arc::clone(&harness.host().kept().parent);
    let root_tree = harness.host().kept().root_tree;
    Steps::engine(harness.host()).set_blocking(Arc::new(InlineBlocking));

    let tools = harness.root::<aethereal_tools::Tools>();
    let call_env_tool =
        |harness: &mut Harness<BloomeryToolsDesk>, name: &'static str, input_bytes: Vec<u8>| -> Vec<u8> {
            let mut revision = None;
            for _ in 0..64 {
                let _ = Steps::engine(harness.host()).pump_blocking();
                let listed = harness.ask(tools, &aethereal_tools::ListTools).expect("ask ListTools");
                if let Ok(Answered::Yes(aethereal_tools::Sheets { tools: sheets, revision: rev })) =
                    harness.answer(listed)
                {
                    if sheets.iter().any(|sheet| sheet.name.as_str() == name) {
                        revision = Some(rev);
                        break;
                    }
                }
            }
            let revision = revision.expect("EnvironmentTools sheet registered");
            let blob = harness.put(input_bytes).expect("put tool input");
            let asked = harness
                .ask(
                    tools,
                    &aethereal_tools::CallTool {
                        tool: Str::from_static(name),
                        input: blob,
                        caller: aethereal_tools::Caller::Owner,
                        revision,
                    },
                )
                .expect("ask CallTool");
            let _ = Steps::engine(harness.host()).pump_blocking();
            let Answered::Yes(called) = harness.answer(asked).expect("answer CallTool") else {
                panic!("Tools did not answer `{name}`");
            };
            match called {
                aethereal_tools::Called::Output(out) => harness.read(&out).expect("read tool output blob").to_vec(),
                other => panic!("tool `{name}` failed: {other:?}"),
            }
        };

    let decode_budget = || aethereal_data::Budget::new(32 << 20);

    // 1. Open interactive Bloomery GPU + Screens + TreeOverlay + JournalOverlay session via `open_environment`.
    let open_input = OpenEnvironmentInput {
        scenario_kind: InteractiveCounterSessionScenario::NAME,
        modules: vec![ToolModuleSource::InlineBytes(ENV_SCENARIO_WASM.to_vec())],
        width_pixels: 320,
        height_pixels: 200,
        enable_library: true,
        enable_daemons: false,
        enable_screens: true,
        tree_overlay: ToolTreeOverlay::WritableOverlay(root_tree),
        journal_overlay: ToolJournalOverlay::ParentSnapshotOverlay,
        playback: aethereal_environments::SessionPlayback::Paused,
        target_fps: 60,
    };
    let opened_bytes = call_env_tool(&mut harness, "open_environment", to_bytes(&open_input).expect("encode open"));
    let opened: aethereal_environments::SessionOpened =
        aethereal_data::from_bytes(&opened_bytes, &mut decode_budget()).expect("decode SessionOpened");
    let session_id = match opened {
        aethereal_environments::SessionOpened::Opened { info } => {
            assert_eq!((info.width_pixels, info.height_pixels), (320, 200));
            assert_eq!(info.playback, aethereal_environments::SessionPlayback::Paused);
            assert_eq!(info.shared_texture, aethereal_environments::SessionTexture::Unbound);
            info.id
        }
        other @ aethereal_environments::SessionOpened::Refused { .. } => panic!("expected Opened, got {other:?}"),
    };

    // 2. Step 2 frames to ensure CounterTestScreen layout settles, list sessions, and capture baseline PNG + digest.
    let step_bytes = call_env_tool(
        &mut harness,
        "step_environment",
        to_bytes(&StepEnvironmentInput { id: session_id, frames: 2 }).expect("encode step"),
    );
    let stepped: aethereal_environments::SessionStepped =
        aethereal_data::from_bytes(&step_bytes, &mut decode_budget()).expect("decode SessionStepped");
    assert!(matches!(stepped, aethereal_environments::SessionStepped::Stepped { frames_run: 2, .. }));

    let list_bytes =
        call_env_tool(&mut harness, "list_environments", to_bytes(&ListEnvironmentsInput).expect("encode list"));
    let listed: aethereal_environments::SessionList =
        aethereal_data::from_bytes(&list_bytes, &mut decode_budget()).expect("decode SessionList");
    assert_eq!(listed.sessions.len(), 1);

    let cap0_bytes = call_env_tool(
        &mut harness,
        "capture_environment",
        to_bytes(&CaptureEnvironmentInput { id: session_id }).expect("encode cap0"),
    );
    let cap0: CapturedEnvironmentOutput =
        aethereal_data::from_bytes(&cap0_bytes, &mut decode_budget()).expect("decode cap0");
    assert_eq!((cap0.width_pixels, cap0.height_pixels), (320, 200));
    let (w0, h0, rgb0) = decode_png_rgb(&cap0.png_bytes);
    assert_eq!((w0, h0), (320, 200));
    assert!(rgb0.iter().any(|&c| c > 0), "captured CounterTestScreen PNG must not be blank");

    // 3. Drive real pointer click onto CounterTestScreen's `Increment` button (centered near x=60, y=68).
    let click_input = DriveEnvironmentInput {
        id: session_id,
        events: vec![
            aethereal_environments::SessionInput::pointer_moved(60.0, 68.0),
            aethereal_environments::SessionInput::pointer_down(60.0, 68.0, aethereal_window::Button::Main),
            aethereal_environments::SessionInput::pointer_up(60.0, 68.0, aethereal_window::Button::Main),
        ],
    };
    let drive_bytes = call_env_tool(&mut harness, "drive_environment", to_bytes(&click_input).expect("encode drive"));
    let driven: aethereal_environments::SessionInputApplied =
        aethereal_data::from_bytes(&drive_bytes, &mut decode_budget()).expect("decode driven");
    assert!(matches!(driven, aethereal_environments::SessionInputApplied::Applied { applied: 3, .. }));

    let cap1_bytes = call_env_tool(
        &mut harness,
        "capture_environment",
        to_bytes(&CaptureEnvironmentInput { id: session_id }).expect("encode cap1"),
    );
    let cap1: CapturedEnvironmentOutput =
        aethereal_data::from_bytes(&cap1_bytes, &mut decode_budget()).expect("decode cap1");
    assert_ne!(
        cap1.rgba_digest, cap0.rgba_digest,
        "clicking Increment on CounterTestScreen must visibly change the rendered offscreen PNG"
    );

    // 4. Reset session -> step 2 frames -> capture restores exact initial rgba_digest!
    let reset_bytes = call_env_tool(
        &mut harness,
        "reset_environment",
        to_bytes(&ResetEnvironmentInput { id: session_id }).expect("encode reset"),
    );
    let reset_reply: aethereal_environments::SessionReset =
        aethereal_data::from_bytes(&reset_bytes, &mut decode_budget()).expect("decode reset");
    assert!(matches!(reset_reply, aethereal_environments::SessionReset::Reset { .. }));

    let _ = call_env_tool(
        &mut harness,
        "step_environment",
        to_bytes(&StepEnvironmentInput { id: session_id, frames: 2 }).expect("encode post-reset step"),
    );
    let cap_reset_bytes = call_env_tool(
        &mut harness,
        "capture_environment",
        to_bytes(&CaptureEnvironmentInput { id: session_id }).expect("encode cap_reset"),
    );
    let cap_reset: CapturedEnvironmentOutput =
        aethereal_data::from_bytes(&cap_reset_bytes, &mut decode_budget()).expect("decode cap_reset");
    assert_eq!(cap_reset.rgba_digest, cap0.rgba_digest, "reset_environment must restore exact initial pixels");

    // 5. Close with ReturnDiff -> returns written `fixture/entry.rs`, frees GPU texture, and leaves parent Vault untouched!
    let close_bytes = call_env_tool(
        &mut harness,
        "close_environment",
        to_bytes(&CloseEnvironmentInput { id: session_id, persistence: OverlayPersistence::ReturnDiff })
            .expect("encode close"),
    );
    let closed: ClosedEnvironmentOutput =
        aethereal_data::from_bytes(&close_bytes, &mut decode_budget()).expect("decode closed");
    assert_eq!(closed.id, session_id);
    assert_eq!(
        closed.written,
        vec![ToolOverlayFile {
            path: FilePath::parse("fixture/entry.rs").expect("valid path"),
            bytes: b"fn interactive() {}
"
            .to_vec(),
        }]
    );
    assert!(closed.removed.is_empty());

    let parent_head = pollster::block_on(parent.open()).expect("open parent vault");
    assert_eq!(parent_head, Seq::new(1), "parent Vault must remain completely untouched");

    Ok(())
}

#[test]
fn zero_copy_shared_gpu_texture_adopted_by_parent_renderer_matches_child_pixels() {
    // Catches broken zero-copy adoption from child `Environments` into parent `Renderer` via `Given<SharedTexture>`,
    // broken `ViewportTexture`-style sampling of an adopted `TextureId`, or leaked texture after `CloseSession`.
    let Some((device, queue)) = open_bloomery_test_gpu("zero-copy shared GPU texture adoption into parent Renderer")
    else {
        return;
    };
    let (parent, _) = seed_parent_vault();

    // Boot parent Engine with real parent `Renderer` sharing `device`/`queue` + `Environments`.
    let mut engine = aethereal_substrate::Engine::new(core::num::NonZeroUsize::MIN, 1 << 20, 4 << 20, 32 << 20, 16)
        .with_guests(shared_guests())
        .with_cycle::<(aethereal_actor::Tick, aethereal_actor::Prepare, aethereal_actor::Render)>()
        .ready();
    engine.set_blocking(Arc::new(InlineBlocking));

    let parent_gpu = engine.hand(aethereal_render::Gpu::new(device.clone(), queue.clone()));
    let (front, _fronting) = aethereal_render::surface::Front::new(aethereal_render::stats::FrameBudget::UNTOLD);
    let given_front = engine.hand(front);
    let (presenting, presents) = engine.controller();
    let (mapping, mapping_requests) = engine.controller();
    let (mapped, mapped_feed) = engine.source();
    let (surfaced, _surfaced_feed) = engine.source();
    engine
        .add_root::<aethereal_render::Renderer>(
            &(),
            aethereal_render::RendererConfig {
                gpu: parent_gpu,
                front: given_front,
                presenting,
                windows: Vec::new(),
                mapping,
                mapped,
                surfaced,
                roots: Vec::new(),
            },
        )
        .expect("add parent Renderer");
    let renderer_seated =
        Table::resolve(engine.table(), &ActorPath::from_root(&PathSegment::new(aethereal_render::Renderer::NAME, &())))
            .expect("resolve parent Renderer");
    let parent_renderer = ActorRef::<aethereal_render::Renderer>::found(renderer_seated);
    let gpu_handle = aethereal_render::SharedGpuHandle::new(device.clone(), queue.clone());
    let env_host = bloomery_studio_environment_host(
        shared_guests(),
        Arc::new(StoppedClock),
        parent,
        bloomery_child_journal_settings(),
        &gpu_handle,
    );
    let given_host = engine.hand(env_host);
    engine
        .add_root::<Environments>(
            &(),
            EnvironmentsConfig {
                host: given_host,
                max_concurrent_cpu: 2,
                max_concurrent_gpu: 1,
                max_sessions: 4,
                parent_renderer: aethereal_environments::ParentRenderer::Present(parent_renderer),
            },
        )
        .expect("add Environments");

    #[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
    #[kind(name = "bloomery.env.test.sample_adopted_pass")]
    struct SampleAdoptedPass;
    impl aethereal_render::pass::Pass for SampleAdoptedPass {}

    const BLIT_ADOPTED_WGSL: &str = "
@group(1) @binding(0) var child_tex: texture_2d<f32>;
@group(1) @binding(1) var child_sampler: sampler;

@fragment
fn shade(@builtin(position) pos: vec4<f32>) -> @location(0) vec4<f32> {
    let uv = pos.xy / vec2<f32>(320.0, 200.0);
    return textureSample(child_tex, child_sampler, uv);
}
";

    #[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
    #[kind(name = "bloomery.env.test.parent_cmd")]
    enum ParentCmd {
        Open,
        Step(aethereal_environments::EnvironmentId),
        CaptureChild(aethereal_environments::EnvironmentId),
        ReadParent,
        Close(aethereal_environments::EnvironmentId),
    }

    #[derive(Bound)]
    #[kind(name = "bloomery.env.test.parent_driver_cfg")]
    struct ParentDriverCfg {
        commands: aethereal_actor::Given<aethereal_actor::Source<ParentCmd>>,
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
    #[kind(name = "bloomery.env.test.parent_ctx")]
    enum ParentCtx {
        Open,
        Step,
        CaptureChild,
        Effect,
        Frame,
        Read,
        Close,
    }

    #[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
    #[kind(name = "bloomery.env.test.parent_phase")]
    enum ParentPhase {
        #[default]
        Idle,
        MakingEffect {
            session: aethereal_environments::EnvironmentId,
            adopted: aethereal_render::texture::TextureId,
        },
        MakingFrame {
            session: aethereal_environments::EnvironmentId,
            adopted: aethereal_render::texture::TextureId,
        },
        Ready {
            session: aethereal_environments::EnvironmentId,
            adopted: aethereal_render::texture::TextureId,
            end: aethereal_render::texture::TextureId,
        },
        Closed,
    }

    #[derive(Bound)]
    #[kind(name = "bloomery.env.test.parent_driver")]
    struct ParentDriver {
        _commands: aethereal_actor::Handle<aethereal_actor::Source<ParentCmd>>,
        phase: ParentPhase,
        stepped: u32,
        child_png: Vec<u8>,
        parent_pixels: Vec<u8>,
    }

    #[actor(depends(Environments, aethereal_render::Renderer))]
    impl ParentDriver {
        fn begin(cfg: ParentDriverCfg, turn: &mut aethereal_actor::Beginning<'_, Self>) -> Result<Self, Fault> {
            Ok(Self {
                _commands: turn.take(cfg.commands)?,
                phase: ParentPhase::Idle,
                stepped: 0,
                child_png: Vec::new(),
                parent_pixels: Vec::new(),
            })
        }

        #[tell]
        fn cmd(&mut self, cmd: ParentCmd, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
            match cmd {
                ParentCmd::Open => {
                    let Ok(module) = turn.put(ENV_SCENARIO_WASM.to_vec()) else {
                        return Ok(());
                    };
                    let Ok(empty_cfg) = turn.put(Vec::new()) else {
                        return Ok(());
                    };
                    let spec = EnvironmentSpec::new(InteractiveCounterSessionScenario::NAME)
                        .with_module(ModuleSource::Inline(module))
                        .with_capability(aethereal_environments::CapabilitySpec::Library)
                        .with_capability(aethereal_environments::CapabilitySpec::Render(RenderMode::Offscreen {
                            width_pixels: 320,
                            height_pixels: 200,
                        }))
                        .with_capability(aethereal_environments::CapabilitySpec::Custom {
                            kind: BLOOMERY_SCREENS_KIND,
                            config: empty_cfg,
                        });
                    turn.to(path::<Environments>(())).ask(
                        &aethereal_environments::OpenSession {
                            spec,
                            playback: aethereal_environments::SessionPlayback::Paused,
                        },
                        &ParentCtx::Open,
                    )?;
                }
                ParentCmd::Step(id) => {
                    turn.to(path::<Environments>(()))
                        .ask(&aethereal_environments::StepSession { id, frames: 2 }, &ParentCtx::Step)?;
                }
                ParentCmd::CaptureChild(id) => {
                    turn.to(path::<Environments>(()))
                        .ask(&aethereal_environments::CaptureSessionFrame { id }, &ParentCtx::CaptureChild)?;
                }
                ParentCmd::ReadParent => {
                    if let ParentPhase::Ready { end, .. } = self.phase {
                        turn.to(path::<aethereal_render::Renderer>(())).ask(
                            &aethereal_render::readback::ReadBack {
                                of: aethereal_render::readback::Readable::Texture(end),
                            },
                            &ParentCtx::Read,
                        )?;
                    }
                }
                ParentCmd::Close(id) => {
                    turn.to(path::<Environments>(())).ask(
                        &aethereal_environments::CloseSession { id, persistence: OverlayPersistence::Discard },
                        &ParentCtx::Close,
                    )?;
                }
            }

            Ok(())
        }

        #[answer]
        fn on_opened(
            &mut self,
            (answered, _): (Answered<aethereal_environments::SessionOpened>, ParentCtx),
            turn: &mut Turn<'_, Self>,
        ) -> Result<(), Fault> {
            let Answered::Yes(aethereal_environments::SessionOpened::Opened { info }) = answered else {
                return Ok(());
            };
            let aethereal_environments::SessionTexture::Bound(texture) = info.shared_texture else {
                panic!("expected Bound TextureId when parent Renderer is present, got {:?}", info.shared_texture);
            };
            let Ok(wgsl) = turn.put(BLIT_ADOPTED_WGSL.as_bytes().to_vec()) else {
                return Ok(());
            };
            let create = aethereal_render::effect::CreateEffect {
                wgsl,
                fragment: text!("shade"),
                reads: Vec::new(),
                bindings: vec![
                    aethereal_render::program::Binding {
                        group: 1,
                        binding: 0,
                        kind: aethereal_render::program::BindingKind::Texture,
                    },
                    aethereal_render::program::Binding {
                        group: 1,
                        binding: 1,
                        kind: aethereal_render::program::BindingKind::Sampler,
                    },
                ],
                blend: aethereal_render::program::Blend::Opaque,
                shape: aethereal_render::shape::Shape::flat(aethereal_render::shape::ColourFormat::Rgba8),
            };
            self.phase = ParentPhase::MakingEffect { session: info.id, adopted: texture };
            turn.to(path::<aethereal_render::Renderer>(())).ask(&create, &ParentCtx::Effect)?;

            Ok(())
        }

        #[answer]
        fn on_effected(
            &mut self,
            (answered, _): (Answered<aethereal_render::effect::Effected>, ParentCtx),
            turn: &mut Turn<'_, Self>,
        ) -> Result<(), Fault> {
            let Answered::Yes(aethereal_render::effect::Effected::Made(made)) = answered else {
                return Ok(());
            };
            let ParentPhase::MakingEffect { session, adopted } = self.phase else {
                return Ok(());
            };
            let sampling = aethereal_render::placement::Sampling {
                filter: aethereal_render::placement::Filter::Nearest,
                wrap: aethereal_render::placement::Wrap::Clamp,
            };
            let frame = aethereal_render::frame::CreateFrame {
                ends: aethereal_render::frame::Ends::Texture {
                    size: aethereal_render::frame::Size { width: 320, height: 200 },
                    format: aethereal_render::texture::TextureFormat::Rgba8,
                },
                targets: Vec::new(),
                passes: vec![aethereal_render::frame::PassSpec::of::<SampleAdoptedPass>(
                    aethereal_render::frame::Does::Effect {
                        program: made.program(),
                        reads: Vec::new(),
                        into: aethereal_render::frame::Target::End,
                        bindings: vec![
                            aethereal_render::placement::Bind {
                                group: 1,
                                binding: 0,
                                to: aethereal_render::placement::Resource::Texture(adopted),
                            },
                            aethereal_render::placement::Bind {
                                group: 1,
                                binding: 1,
                                to: aethereal_render::placement::Resource::Sampler(sampling),
                            },
                        ],
                    },
                )],
            };
            self.phase = ParentPhase::MakingFrame { session, adopted };
            turn.to(path::<aethereal_render::Renderer>(())).ask(&frame, &ParentCtx::Frame)?;

            Ok(())
        }

        #[answer]
        fn on_framed(
            &mut self,
            (answered, _): (Answered<aethereal_render::frame::Framed>, ParentCtx),
            _: &mut Turn<'_, Self>,
        ) -> Result<(), Fault> {
            let Answered::Yes(aethereal_render::frame::Framed::Texture { texture, .. }) = answered else {
                return Ok(());
            };
            let ParentPhase::MakingFrame { session, adopted } = self.phase else {
                return Ok(());
            };
            self.phase = ParentPhase::Ready { session, adopted, end: texture };

            Ok(())
        }

        #[answer]
        fn on_pixels(
            &mut self,
            (answered, _): (Answered<aethereal_render::readback::Pixels>, ParentCtx),
            turn: &mut Turn<'_, Self>,
        ) -> Result<(), Fault> {
            if let Answered::Yes(aethereal_render::readback::Pixels::Read { pixels, .. }) = answered {
                self.parent_pixels = turn.read(&pixels).to_vec();
            }

            Ok(())
        }

        #[answer]
        fn on_stepped(
            &mut self,
            (answered, _): (Answered<aethereal_environments::SessionStepped>, ParentCtx),
            _: &mut Turn<'_, Self>,
        ) -> Result<(), Fault> {
            if let Answered::Yes(aethereal_environments::SessionStepped::Stepped { frames_run, .. }) = answered {
                self.stepped = self.stepped.saturating_add(frames_run);
            }

            Ok(())
        }

        #[answer]
        fn on_child_captured(
            &mut self,
            (answered, _): (Answered<aethereal_environments::SessionFrameCaptured>, ParentCtx),
            turn: &mut Turn<'_, Self>,
        ) -> Result<(), Fault> {
            if let Answered::Yes(aethereal_environments::SessionFrameCaptured::Captured { frame, .. }) = answered {
                self.child_png = turn.read(&frame.png).to_vec();
            }

            Ok(())
        }

        #[answer]
        fn on_closed(
            &mut self,
            (answered, _): (Answered<aethereal_environments::SessionClosed>, ParentCtx),
            _: &mut Turn<'_, Self>,
        ) -> Result<(), Fault> {
            if matches!(answered, Answered::Yes(aethereal_environments::SessionClosed::Closed { .. })) {
                self.phase = ParentPhase::Closed;
            }

            Ok(())
        }
    }

    let (cmd_source, cmd_feed) = engine.source::<ParentCmd>();
    engine.add_root::<ParentDriver>(&(), ParentDriverCfg { commands: cmd_source }).expect("add ParentDriver");
    let driver = Table::resolve(engine.table(), &ActorPath::from_root(&PathSegment::new(ParentDriver::NAME, &())))
        .expect("resolve ParentDriver");
    engine.start();

    let pump = |engine: &mut aethereal_substrate::Engine| {
        for _ in 0..128 {
            engine.bring();
            let _ = engine.pump_blocking();
            engine.bring();
            if !engine.is_idle() {
                engine.step(aethereal_actor::Time::ZERO, aethereal_actor::WallTime::ZERO, &StoppedClock);
            }
            let reqs = mapping_requests.take();
            if !reqs.is_empty() {
                for m in reqs {
                    let feed = mapped_feed.clone();
                    m.start(move |done| {
                        let _ = feed.push(done);
                    });
                }
                let _ = device.poll(wgpu::PollType::wait_indefinitely());
            }
        }
    };

    cmd_feed.push(ParentCmd::Open).expect("push Open");
    pump(&mut engine);
    let session_id = match engine.state::<ParentDriver>(driver).expect("state").phase {
        ParentPhase::Ready { session, .. } => session,
        other => panic!("expected ParentDriver Ready with adopted child TextureId, got {other:?}"),
    };

    // Step child 2 frames so CounterTestScreen settles and renders into the shared GPU texture, then capture child PNG.
    cmd_feed.push(ParentCmd::Step(session_id)).expect("push Step");
    pump(&mut engine);
    assert_eq!(engine.state::<ParentDriver>(driver).expect("state").stepped, 2);

    cmd_feed.push(ParentCmd::CaptureChild(session_id)).expect("push CaptureChild");
    pump(&mut engine);
    let child_png = engine.state::<ParentDriver>(driver).expect("state").child_png.clone();
    let (cw, ch, child_rgb) = decode_png_rgb(&child_png);
    assert_eq!((cw, ch), (320, 200));
    assert!(child_rgb.iter().any(|&c| c > 0), "child CounterTestScreen PNG must not be blank");

    // Render parent frame sampling child's live offscreen texture ZERO-COPY and read back parent pixels!
    engine.cycle(aethereal_actor::Time::from_nanos(16_666_667));
    pump(&mut engine);
    let _ = presents.take();
    cmd_feed.push(ParentCmd::ReadParent).expect("push ReadParent");
    pump(&mut engine);

    let pixels = &engine.state::<ParentDriver>(driver).expect("state").parent_pixels;
    assert_eq!(pixels.len(), 320 * 200 * 4);
    let parent_rgb: Vec<u8> = pixels.chunks_exact(4).flat_map(|px| [px[0], px[1], px[2]]).collect();
    assert!(parent_rgb.iter().any(|&c| c > 0), "parent quad sampling adopted child TextureId must not be blank");
    assert_eq!(
        parent_rgb, child_rgb,
        "parent zero-copy sampled frame must match child rendered CounterTestScreen pixels exactly"
    );

    // Close session and confirm zero-copy texture is unregistered and released cleanly.
    cmd_feed.push(ParentCmd::Close(session_id)).expect("push Close");
    pump(&mut engine);
    assert_eq!(engine.state::<ParentDriver>(driver).expect("state").phase, ParentPhase::Closed);
}
