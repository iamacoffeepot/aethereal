//! End-to-end real-Wasmtime tests for Bloomery's ADR-0077 CPU capability providers (`BloomeryTreeOverlay`,
//! `BloomeryJournalOverlay` over `OverlayVault`, capability gate, and fair scheduling).

use super::{
    BLOOMERY_JOURNAL_OVERLAY_KIND, BLOOMERY_SCREENS_KIND, BLOOMERY_TREE_OVERLAY_KIND, JournalOverlayMode,
    TreeOverlayParams, bloomery_child_journal_settings, bloomery_cpu_environment_host, bloomery_gpu_environment_host,
};
use aethereal_actor::{ActorRef, Answered, Fault, Guests, Table, Turn, actor, path};
use aethereal_bloomery_journal::memory::Memory;
use aethereal_bloomery_journal::{Batch, Blob, Cause, Decision, Ref, Seq, Vault};
use aethereal_bloomery_tree::{Name, Node, Tree};
use aethereal_chassis_headless::guest::Runtime;
use aethereal_data::{ActorPath, Bound, FilePath, Kind, KindName, Plain, Str, text, to_bytes};
use aethereal_environments::{
    CapabilityList, ClockMode, EnvironmentHost, EnvironmentOutcome, EnvironmentResult, EnvironmentSpec, Environments,
    EnvironmentsConfig, FilesAccess, ListCapabilities, MAX_ENV_DIMENSION_PIXELS, MissingCapabilityPolicy, ModuleSource,
    OverlayPersistence, RawCapabilitySpec, RawEnvironmentOutcome, RawEnvironmentSpec, RawFilesCapability,
    RawModuleSource, RawOverlayDiff, RawSeededFile, RenderMode, RunEnvironment, StepBudget, StoppedClock,
};
use aethereal_guest_env_scenario::{
    BloomeryTreeAndJournalScenario, ChildNote, IdleScenario, QuickFailScenario, QuickPassScenario,
    ReadOnlyTreeScenario, SpinScenario, UiVerificationScenario,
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
        cx.begin(&(), EnvironmentsConfig { host: given, max_concurrent_cpu: 2, max_concurrent_gpu: 1 })?;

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
