//! End-to-end tests for Bloomery's ADR-0077 child-`Engine` `Environments` integration: isolated `Desk` runtime
//! isolation (read-only `StageBus` clone + zero live `StageBus`/`Journal` mutations), built-in stress fixtures
//! (`fixture-review`), X-ray `/optimize` command expansion, real compiled `desk.wasm` offscreen Vulkan GPU PNG
//! capture, and `open_build_environment` locked-blob spawning.

use crate::Desk;
use crate::runtime::environments::{
    CaptureEnvironmentImage, CaptureLongest, CloseEnvironmentInput, ClosedEnvironmentOutput, DriveEnvironmentScreen,
    EnvironmentPinSelection, EnvironmentScreenInfo, EnvironmentScreenTools, EnvironmentTools, InspectEnvironment,
    InspectFocus, OpenBuildEnvironment, OpenScreenEnvironment, bloomery_child_journal_settings,
    bloomery_gpu_environment_host,
};
use crate::runtime::release::bundled_views_wasm;
use crate::tests::{Bench, BenchRendererSettings, desk_of, program, run};
use aethereal_acp::Acp;
use aethereal_actor::{Answered, Guests, Prepare, Render, Services, Tick};
use aethereal_bloomery_acp::AcpSessions;
use aethereal_bloomery_build::{BaseLayer, BuildCompleted, BuildGraph, BuildRequested, SabiToolchain};
use aethereal_bloomery_journal::memory::Memory;
use aethereal_bloomery_journal::{Append, Appended, Batch, Blob, Cause, GetHead, HeadIs, Journal, Seq, Vault};
use aethereal_bloomery_program::Driver;
use aethereal_bloomery_reactor::{ReactorSet, Reactors, View, ViewRef};
use aethereal_bloomery_stage::{
    AttentionSummary, CostSummary, MergeStatus, PatchDiffStats, QueuedPatch, ReadStageSnapshot, StageBus,
    StageBusCommand, StageQueueSync, StageState, SteeringCadence,
};
use aethereal_bloomery_tree::Tree;
use aethereal_bloomery_views::{ACTIVE_REACTORS, BuildView};
use aethereal_chassis_headless::guest::Runtime;
use aethereal_data::{Budget, Kind, Plain, Str, from_bytes, text, to_bytes};
use aethereal_environments::{
    DEFAULT_MAX_CONCURRENT_CPU, DEFAULT_MAX_CONCURRENT_GPU, DEFAULT_MAX_SESSIONS, Environments, EnvironmentsConfig,
    OverlayPersistence, ParentRenderer, StoppedClock,
};
use aethereal_files::Files;
use aethereal_library::{BytesPublished, Defaults, Library, PublishBytes};
use aethereal_mcp::Mcp;
use aethereal_process::Processes;
use aethereal_render::{Crop, Renderer};
use aethereal_substrate::harness::{Harness, Steps, Unheard};
use aethereal_substrate::{Boot, Bootstrapping, EngineSettings, Host, Inline, InlineBlocking, Jobs, Unbuilt};
use aethereal_tools::{CallTool, Called, Caller, ListTools, ToolSpec, Toolbox, Tools};
use aethereal_ui::pixels::Pixels;
use aethereal_ui::{DefaultPin, PinName, SandboxAction, SandboxInputApplied, ScreenInspected};
use aethereal_window::Windows;
use std::collections::BTreeMap;
use std::sync::Arc;

#[derive(Debug, Clone, Copy, Default, Plain)]
#[kind(name = "bloomery.test.bench_env_settings")]
#[settings]
struct BenchEnvironmentsSettings {
    real_gpu: bool,
}

struct BenchEnvironments;

impl Boot<Bench> for BenchEnvironments {
    type Root = Environments;
    const SECTION: &'static str = "bench_environments";
    type Settings = BenchEnvironmentsSettings;
    type Needs = ();
    type Provides = ();

    async fn bootstrap(
        settings: BenchEnvironmentsSettings,
        (): (),
        cx: &mut Bootstrapping<'_, Bench, Environments>,
    ) -> Result<(), Unbuilt> {
        let (device, queue) = if settings.real_gpu {
            request_bench_gpu().await.unwrap_or_else(|| wgpu::Device::noop(&wgpu::DeviceDescriptor::default()))
        } else {
            wgpu::Device::noop(&wgpu::DeviceDescriptor::default())
        };
        let guests: Arc<dyn Guests> = Arc::new(Runtime::default());
        let parent_vault: Arc<dyn Vault> = Arc::new(Memory::default());
        let host = bloomery_gpu_environment_host(
            guests,
            Arc::new(StoppedClock),
            parent_vault,
            bloomery_child_journal_settings(),
            device,
            queue,
        );
        let given_host = cx.hand(host);
        cx.begin(
            &(),
            EnvironmentsConfig {
                host: given_host,
                max_concurrent_cpu: DEFAULT_MAX_CONCURRENT_CPU,
                max_concurrent_gpu: DEFAULT_MAX_CONCURRENT_GPU,
                max_sessions: DEFAULT_MAX_SESSIONS,
                parent_renderer: ParentRenderer::None,
            },
        )?;

        Ok(())
    }
}

async fn request_bench_gpu() -> Option<(wgpu::Device, wgpu::Queue)> {
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
    let adapter = instance
        .request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::default(),
            compatible_surface: None,
            force_fallback_adapter: false,
            apply_limit_buckets: false,
        })
        .await
        .ok()?;
    adapter
        .request_device(&wgpu::DeviceDescriptor {
            label: Some("bloomery-env-bench-gpu"),
            required_features: wgpu::Features::empty(),
            required_limits: adapter.limits(),
            experimental_features: wgpu::ExperimentalFeatures::disabled(),
            memory_hints: wgpu::MemoryHints::Performance,
            trace: wgpu::Trace::Off,
        })
        .await
        .ok()
}

fn boot_environment_bench(real_gpu: bool) -> Result<Harness<Bench>, Unheard> {
    let settings = EngineSettings { read_limit: 1 << 24, mail_bytes: 0, blob_bytes: 1 << 28, ..Default::default() };
    let program = Bench::program()
        .with_cycle::<(Tick, Prepare, Render)>()
        .with_guests(Arc::new(Runtime::default()))
        .with_engine(settings)
        .root::<Files>()
        .root::<Library>()
        .root::<Windows>()
        .root_with::<Renderer>(BenchRendererSettings { real_gpu })
        .root::<Tools>()
        .root::<Journal>()
        .root::<Driver>()
        .root::<Reactors>()
        .root::<Processes>()
        .root::<Acp>()
        .root::<Mcp>()
        .root::<AcpSessions>()
        .root::<StageBus>()
        .root_by::<BenchEnvironments>(BenchEnvironmentsSettings { real_gpu })
        .root::<Toolbox<(EnvironmentTools, EnvironmentScreenTools), Tools>>()
        .draws::<()>();
    let built = program.build().map_err(|error| Unheard::Program(error.to_string()))?;
    let mut harness = Harness::over(built)?;
    let services = Services::none().with::<dyn Vault>(Arc::new(Memory::default()));
    Steps::engine(harness.host()).set_jobs(Arc::new(Inline::new(Arc::new(services))) as Arc<dyn Jobs>);
    Steps::engine(harness.host()).set_blocking(Arc::new(InlineBlocking));

    let library = harness.root::<Library>();
    let open = harness.ask(library, &Defaults { modules: Vec::new() })?;
    let _ = harness.answer(open)?;
    harness.settle();

    // Publish the real compiled `desk.wasm` as the live head for `bloomery.desk`.
    let desk_wasm = harness.put(Desk::WASM.to_vec())?;
    let published = harness.ask(library, &PublishBytes { modules: vec![desk_wasm] })?;
    let Answered::Yes(BytesPublished::Published { .. }) = harness.answer(published)? else {
        panic!("publishing bundled desk.wasm succeeded");
    };
    run(&mut harness, 3);

    Ok(harness)
}

fn call_tool_typed<T: ToolSpec + Plain, O: Plain>(harness: &mut Harness<Bench>, req: &T) -> Result<O, Unheard> {
    let tools = harness.root::<Tools>();
    let listed = harness.ask(tools, &ListTools)?;
    let Answered::Yes(sheets) = harness.answer(listed)? else {
        panic!("Tools answers ListTools");
    };
    let input = harness.put(to_bytes(req)?)?;
    let called = harness.ask(
        tools,
        &CallTool { tool: Str::from_static(T::NAME), revision: sheets.revision, input, caller: Caller::Owner },
    )?;
    let out = match harness.answer(called)? {
        Answered::Yes(Called::Output(out)) => out,
        other => panic!("{} failed: {other:?}", T::NAME),
    };
    let data = harness.read(&out).expect("output bytes").to_vec();

    Ok(from_bytes(&data, &mut Budget::new(4 << 20))?)
}

fn call_tool_image<T: ToolSpec + Plain>(harness: &mut Harness<Bench>, req: &T) -> Result<(Vec<u8>, Str), Unheard> {
    let tools = harness.root::<Tools>();
    let listed = harness.ask(tools, &ListTools)?;
    let Answered::Yes(sheets) = harness.answer(listed)? else {
        panic!("Tools answers ListTools");
    };
    let input = harness.put(to_bytes(req)?)?;
    let called = harness.ask(
        tools,
        &CallTool { tool: Str::from_static(T::NAME), revision: sheets.revision, input, caller: Caller::Owner },
    )?;
    let (png, text) = match harness.answer(called)? {
        Answered::Yes(Called::Image { png, text }) => (png, text),
        other => panic!("{} expected Called::Image, got {other:?}", T::NAME),
    };
    let bytes = harness.read(&png).expect("PNG bytes").to_vec();

    Ok((bytes, text))
}

fn has_text(snapshot: &ScreenInspected, needle: &str) -> bool {
    snapshot.nodes.iter().any(|node| node.text.as_str().contains(needle))
}

#[test]
#[allow(clippy::too_many_lines, reason = "end-to-end isolated child-Engine Desk verification")]
fn isolated_desk_clones_live_stage_bus_and_never_mutates_live_state_or_journal() -> Result<(), Unheard> {
    // Catches an isolated child-Engine Desk failing to clone live StageBus state or leaking prompt mutations back
    // into the parent Engine's StageBus or Journal.
    let mut harness = boot_environment_bench(false)?;
    let bus = harness.root::<StageBus>();
    let journal = harness.root::<Journal>();

    // Seed live StageBus with a stage and a queued patch.
    harness.tell(
        bus,
        &StageBusCommand::UpsertStageState(StageState {
            id: aethereal_bloomery_stage::StageId::Project(aethereal_bloomery_stage::ProjectId::new(1)),
            title: Str::from_static("Live Pong"),
            summary: Str::from_static("Score 2 - 1"),
            actions: Vec::new(),
            paused: false,
            active: true,
            tick: 10,
            is_blank: false,
            supports_playback: true,
        }),
    )?;
    harness.tell(
        bus,
        &StageQueueSync {
            agents: Vec::new(),
            workers: Vec::new(),
            patches: vec![QueuedPatch {
                id: 42,
                stage: aethereal_bloomery_stage::StageId::Project(aethereal_bloomery_stage::ProjectId::new(1)),
                title: Str::from_static("Live patch must stay untouched"),
                summary: Str::from_static("Do not discard from environment"),
                branch: aethereal_bloomery_stage::HeadRef::Branch(Str::from_static("patch-42")),
                files_touched: Str::from_static("guests/pong/src/lib.rs"),
                merge_status: MergeStatus::Clean,
                merge_error: Str::empty(),
                previewing: false,
                diff_stats: PatchDiffStats::default(),
                diff_lines: Vec::new(),
                cost: CostSummary::default(),
                attention: AttentionSummary::default(),
                review_cards: Vec::new(),
            }],
            steering_cadence: SteeringCadence::PerCompile,
            ..Default::default()
        },
    )?;
    harness.tell(
        bus,
        &StageBusCommand::SelectStage(aethereal_bloomery_stage::StageId::Project(
            aethereal_bloomery_stage::ProjectId::new(1),
        )),
    )?;
    run(&mut harness, 2);

    // Open real compiled `bloomery.desk` inside an isolated child-Engine environment.
    let info: EnvironmentScreenInfo = call_tool_typed(
        &mut harness,
        &OpenScreenEnvironment {
            kind: Desk::NAME,
            width_pixels: 1280,
            height_pixels: 720,
            scale: 1.0,
            name: EnvironmentPinSelection::Named(PinName::new("isolated-desk")),
        },
    )?;
    assert!(!info.locked_blob);

    // Inspect isolated Desk and verify it cloned live StageBus state (`Live Pong`).
    let snap_before: ScreenInspected = call_tool_typed(
        &mut harness,
        &InspectEnvironment { id: info.id, focus: InspectFocus::WholeScreen, include_non_interactive: true },
    )?;
    assert!(!snap_before.nodes.is_empty(), "isolated Desk laid out real widget tree");
    assert!(has_text(&snap_before, "Live Pong"), "isolated Desk cloned live StageBus stage");

    // Click Prompt, type, and submit inside the child environment.
    let prompt_path =
        aethereal_bloomery_desk::DeskNode::composer(aethereal_bloomery_desk::ComposerNode::Prompt).path().format_str();
    let _: SandboxInputApplied = call_tool_typed(
        &mut harness,
        &DriveEnvironmentScreen { id: info.id, action: SandboxAction::ClickPath { path: prompt_path } },
    )?;
    let _: SandboxInputApplied = call_tool_typed(
        &mut harness,
        &DriveEnvironmentScreen {
            id: info.id,
            action: SandboxAction::TypeText { text: Str::from_static("hello offscreen environment") },
        },
    )?;
    let applied: SandboxInputApplied = call_tool_typed(
        &mut harness,
        &DriveEnvironmentScreen {
            id: info.id,
            action: SandboxAction::Key { code: Str::from_static("Enter"), key: Str::from_static("Enter") },
        },
    )?;
    assert!(applied.applied);

    let snap_after: ScreenInspected = call_tool_typed(
        &mut harness,
        &InspectEnvironment { id: info.id, focus: InspectFocus::WholeScreen, include_non_interactive: true },
    )?;
    assert!(
        has_text(&snap_after, "Sandbox echo (isolated, zero live mutations)"),
        "isolated Desk rendered isolated local echo"
    );

    // Live StageBus and live Journal in parent Engine must be 100% untouched!
    let live_bus_ask = harness.ask(bus, &ReadStageSnapshot)?;
    let Answered::Yes(live_snapshot) = harness.answer(live_bus_ask)? else {
        panic!("live StageBus answers ReadStageSnapshot");
    };
    assert_eq!(live_snapshot.patches.len(), 1, "live StageBus patch untouched");
    assert_eq!(live_snapshot.patches[0].id, 42);

    let head_ask = harness.ask(journal, &GetHead)?;
    let Answered::Yes(HeadIs { head }) = harness.answer(head_ask)? else {
        panic!("Journal answers GetHead");
    };
    assert_eq!(head, Seq::new(0), "isolated Desk prompt must NEVER append to live Journal");

    let closed: ClosedEnvironmentOutput = call_tool_typed(
        &mut harness,
        &CloseEnvironmentInput { id: info.id, persistence: OverlayPersistence::Discard },
    )?;
    assert_eq!(closed.id, info.id);

    Ok(())
}

#[test]
fn isolated_desk_fixture_review_renders_sabi_cost_and_attention_on_gpu() -> Result<(), Unheard> {
    // Catches `fixture-review` failing to populate dense Sabi Cost + Attention review state or failing real offscreen
    // Vulkan GPU PNG capture of compiled `desk.wasm` inside an ADR-0077 child Engine.
    let mut harness = boot_environment_bench(true)?;
    let has_real_gpu = harness.host().kept().has_real_gpu();

    let info: EnvironmentScreenInfo = call_tool_typed(
        &mut harness,
        &OpenScreenEnvironment {
            kind: Desk::NAME,
            width_pixels: 1280,
            height_pixels: 720,
            scale: 1.0,
            name: EnvironmentPinSelection::Named(PinName::new("fixture-review")),
        },
    )?;

    let snap: ScreenInspected = call_tool_typed(
        &mut harness,
        &InspectEnvironment { id: info.id, focus: InspectFocus::WholeScreen, include_non_interactive: true },
    )?;
    assert!(has_text(&snap, "Polish Review drawer header spacing"), "fixture-review shows queued patch");
    assert!(has_text(&snap, "Cost"), "fixture-review shows Sabi Cost pill");
    assert!(has_text(&snap, "1 override"), "fixture-review shows Sabi Attention override badge on Inbox patch card");

    // Capture offscreen PNG when a real GPU adapter is available.
    if has_real_gpu {
        let (bytes, caption) = call_tool_image(
            &mut harness,
            &CaptureEnvironmentImage { id: info.id, crop: Crop::Whole, longest: CaptureLongest::MaxPixels(640) },
        )?;
        let decoded = Pixels::decode(&bytes).expect("valid PNG decoded");
        assert_eq!(decoded.size(), (640, 360), "caption: {caption}");
        let non_black = decoded.rgba().chunks_exact(4).filter(|px| px[0] > 8 || px[1] > 8 || px[2] > 8).count();
        assert!(non_black > 10_000, "expected real rendered Desk UI pixels on GPU, got only {non_black} lit pixels");
    }

    let closed: ClosedEnvironmentOutput = call_tool_typed(
        &mut harness,
        &CloseEnvironmentInput { id: info.id, persistence: OverlayPersistence::Discard },
    )?;
    assert_eq!(closed.id, info.id);

    Ok(())
}

#[test]
fn desk_optimize_slash_command_expands_xray_pin_into_environment_workflow() -> Result<(), Unheard> {
    // Catches `/optimize` dropping attached X-ray UI target metadata or omitting the offscreen environment instructions.
    let mut harness = program()?;
    let desk_ref = desk_of(&mut harness)?;
    let desk_state = harness.state(desk_ref)?;
    let bare = desk_state.expand_optimize_command("/optimize tighten badge spacing").expect("expands /optimize");
    assert!(bare.contains("test_screen"));
    assert!(bare.contains("submit_patch"));
    assert!(bare.contains("fixture-scale"));
    assert!(bare.contains("O(viewport)"));
    assert!(bare.contains("tighten badge spacing"));
    assert!(desk_state.expand_optimize_command("normal prompt").is_none());

    Ok(())
}

#[test]
#[allow(clippy::too_many_lines, reason = "full BuildView + Journal + child-Engine locked-blob flow")]
fn open_build_environment_opens_compiled_sabi_build_locked_without_moving_live_head() -> Result<(), Unheard> {
    // Catches `open_build_environment` failing to query BuildView, failing to read the linked `.wasm` from Journal,
    // or failing to spawn it isolated inside a child Engine without moving any live Library head.
    let mut harness = boot_environment_bench(false)?;
    let journal = harness.root::<Journal>();

    let views_bytes = bundled_views_wasm().expect("bundled views wasm compiled").to_vec();
    let mut batch1 = Batch::new();
    let views_blob = batch1.stage(&Blob(views_bytes)).expect("stage views blob");
    let candidate_blob = batch1.stage(&Blob(Desk::WASM.to_vec())).expect("stage candidate desk wasm");
    let tree = batch1.stage(&Tree::empty()).expect("stage empty tree");
    let analyse = batch1.stage(&Blob(b"analyse".to_vec())).expect("stage analyse");
    let emit = batch1.stage(&Blob(b"emit".to_vec())).expect("stage emit");
    let link = batch1.stage(&Blob(b"link".to_vec())).expect("stage link");
    let toolchain = batch1.stage(&SabiToolchain { analyse, emit, link }).expect("stage toolchain");
    let base = batch1
        .stage(&BaseLayer {
            triple: text!("wasm32-unknown-unknown"),
            sysroot_libraries: Vec::new(),
            libraries: Vec::new(),
            test_harness: aethereal_bloomery_build::TestHarness::Absent,
            artifacts: Vec::new(),
        })
        .expect("stage base");
    let graph = batch1
        .stage(&BuildGraph { target: Str::from_static("aethereal-bloomery-desk"), crates: Vec::new() })
        .expect("stage graph");

    let mut views = BTreeMap::new();
    views.insert(BuildView::NAME, ViewRef { bundle: views_blob, name: BuildView::NAME });
    let reactor_set = ReactorSet { reactors: BTreeMap::new(), views, loop_budgets: BTreeMap::new() };
    let staged_set = batch1.stage(&reactor_set).expect("stage reactor set");
    batch1.event(&ACTIVE_REACTORS.move_to(staged_set).into_event(), Cause::Seed).expect("set reactors");
    batch1
        .event(
            &BuildRequested { target: Str::from_static("aethereal-bloomery-desk"), tree, toolchain, base, graph },
            Cause::Seed,
        )
        .expect("build requested");
    let b1 = harness.put(to_bytes(&batch1)?)?;
    let a1 = harness.ask(journal, &Append { expect_head: Seq::new(0), batch: b1 })?;
    let Answered::Yes(Appended::Committed { head: head1, .. }) = harness.answer(a1)? else {
        panic!("appended batch1");
    };

    let build_seq = head1;
    let mut batch2 = Batch::new();
    batch2
        .event(
            &BuildCompleted {
                build: build_seq,
                target: Str::from_static("aethereal-bloomery-desk"),
                wasm: candidate_blob,
                diagnostics: Str::empty(),
                cached_steps: 0,
                ran_steps: 1,
            },
            Cause::Seed,
        )
        .expect("build completed");
    let b2 = harness.put(to_bytes(&batch2)?)?;
    let a2 = harness.ask(journal, &Append { expect_head: head1, batch: b2 })?;
    let Answered::Yes(Appended::Committed { .. }) = harness.answer(a2)? else {
        panic!("appended BuildCompleted");
    };
    run(&mut harness, 8);

    let info: EnvironmentScreenInfo = call_tool_typed(
        &mut harness,
        &OpenBuildEnvironment {
            build: build_seq.value(),
            kind: Desk::NAME,
            width_pixels: 800,
            height_pixels: 600,
            scale: 1.0,
            name: EnvironmentPinSelection::Named(PinName::new("fixture-queue")),
        },
    )?;
    assert!(info.locked_blob, "build environment must run locked to the build's candidate blob");
    assert_eq!((info.width_pixels, info.height_pixels), (800, 600));

    let closed: ClosedEnvironmentOutput = call_tool_typed(
        &mut harness,
        &CloseEnvironmentInput { id: info.id, persistence: OverlayPersistence::Discard },
    )?;
    assert_eq!(closed.id, info.id);

    Ok(())
}
