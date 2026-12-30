//! End-to-end tests for Bloomery's offscreen `UiSandbox` integration: sandbox-native `Desk` runtime isolation
//! (read-only `StageBus` clone + zero live `StageBus`/`Journal` mutations), built-in stress fixtures
//! (`fixture-review`), X-ray `/optimize` command expansion, real compiled `desk.wasm` offscreen Vulkan GPU PNG
//! capture, and `open_build_ui_sandbox` locked-blob spawning.

use crate::Desk;
use crate::runtime::release::bundled_views_wasm;
use crate::runtime::{BuildSandboxTool, OpenBuildUiSandbox};
use crate::tests::{Bench, BenchRendererSettings, desk_of, program, run};
use aethereal_acp::Acp;
use aethereal_actor::{Answered, Prepare, Render, Service, ServiceFuture, Services, Spares, Tick};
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
use aethereal_data::{Budget, FilePath, Kind, Str, from_bytes, text, to_bytes};
use aethereal_files::{
    ByteRange, Files, Listing, ListingEntries, Namespace, Read, ReadPart, Reading, ReadingPart, Removing, Stating,
    Storage, Unread, Unremoved, Unwritten, Writing,
};
use aethereal_library::{BytesPublished, Defaults, Library, PublishBytes};
use aethereal_math::Vec2;
use aethereal_mcp::Mcp;
use aethereal_process::Processes;
use aethereal_render::Renderer;
use aethereal_substrate::harness::{Harness, Steps, Unheard};
use aethereal_substrate::{EngineSettings, Host, Inline, InlineBlocking, Jobs};
use aethereal_tools::{CallTool, Called, Caller, ListTools, ToolSpec, Toolbox, Tools};
use aethereal_ui::pixels::Pixels;
use aethereal_ui::{
    CaptureUiSandbox, CloseUiSandbox, DefaultPin, DriveUiSandbox, InspectUiSandbox, OpenUiSandbox, PinName,
    SandboxAction, SandboxInfo, ScreenInspected, UiSandbox, UiSandboxCaptureReply, UiSandboxDriveReply,
    UiSandboxInspectReply, UiSandboxReply,
};
use aethereal_window::Windows;
use std::collections::BTreeMap;
use std::sync::Arc;

#[derive(Default)]
struct EmptyCodeStorage;

impl Storage for EmptyCodeStorage {
    fn read<'a>(&'a self, _: Namespace, _: &'a FilePath, lent: Spares) -> Reading<'a> {
        ServiceFuture::ready(Read { bytes: Err(Unread::Missing), lent })
    }

    fn read_range<'a>(&'a self, _: Namespace, _: &'a FilePath, _: ByteRange, lent: Spares) -> ReadingPart<'a> {
        ServiceFuture::ready(ReadPart { part: Err(Unread::Missing), lent })
    }

    fn stat<'a>(&'a self, _: Namespace, _: &'a FilePath) -> Stating<'a> {
        ServiceFuture::ready(Err(Unread::Missing))
    }

    fn write<'a>(&'a self, _: Namespace, _: &'a FilePath, _: Vec<u8>) -> Writing<'a> {
        ServiceFuture::ready(Err(Unwritten::Unavailable))
    }

    fn append<'a>(&'a self, _: Namespace, _: &'a FilePath, _: Vec<u8>) -> Writing<'a> {
        ServiceFuture::ready(Err(Unwritten::Unavailable))
    }

    fn remove<'a>(&'a self, _: Namespace, _: &'a FilePath) -> Removing<'a> {
        ServiceFuture::ready(Err(Unremoved::Missing))
    }

    fn open_staged<'a>(&'a self, _: u64, _: Namespace, _: &'a FilePath) -> Writing<'a> {
        ServiceFuture::ready(Err(Unwritten::Unavailable))
    }

    fn write_staged(&self, _: u64, _: Vec<u8>) -> Writing<'_> {
        ServiceFuture::ready(Err(Unwritten::Unavailable))
    }

    fn commit_staged(&self, _: u64) -> Writing<'_> {
        ServiceFuture::ready(Err(Unwritten::Unavailable))
    }

    fn discard_staged(&self, _: u64) -> Writing<'_> {
        ServiceFuture::ready(Ok(()))
    }

    fn list(&self, _: Namespace) -> Listing<'_> {
        ServiceFuture::ready(Ok(Vec::new()))
    }

    fn list_entries<'a>(&'a self, _: Namespace, _: Option<&'a FilePath>) -> ListingEntries<'a> {
        ServiceFuture::ready(Ok(Vec::new()))
    }
}

fn boot_sandbox_bench(real_gpu: bool) -> Result<Harness<Bench>, Unheard> {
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
        .root::<UiSandbox>()
        .root::<Toolbox<(BuildSandboxTool,), Tools>>()
        .draws::<()>();
    let built = program.build().map_err(|error| Unheard::Program(error.to_string()))?;
    let mut harness = Harness::over(built)?;
    let services = Service::<dyn Storage>::of(Arc::new(EmptyCodeStorage))
        .added_to(Services::none().with::<dyn Vault>(Arc::new(Memory::default())));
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

fn has_text(snapshot: &ScreenInspected, needle: &str) -> bool {
    snapshot.nodes.iter().any(|node| node.text.as_str().contains(needle))
}

#[test]
#[allow(clippy::too_many_lines, reason = "end-to-end sandboxed Desk isolation verification")]
fn sandboxed_desk_clones_live_stage_bus_and_never_mutates_live_state_or_journal() -> Result<(), Unheard> {
    // Catches a sandboxed Desk (`Frame::Texture`) subscribing to or mutating live StageBus or appending to live
    // Journal when a UX spider interacts with its controls or submits prompts.
    let mut harness = boot_sandbox_bench(false)?;
    let bus = harness.root::<StageBus>();
    let journal = harness.root::<Journal>();
    let sandbox = harness.root::<UiSandbox>();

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
                summary: Str::from_static("Do not discard from sandbox"),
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

    // Open real compiled `bloomery.desk` inside an offscreen `UiSandbox`.
    let open = harness.ask(
        sandbox,
        &OpenUiSandbox {
            kind: Desk::NAME,
            width: Some(1280),
            height: Some(720),
            scale: Some(1.0),
            name: Some(PinName::new("isolated-desk")),
        },
    )?;
    let Answered::Yes(UiSandboxReply::Opened(info)) = harness.answer(open)? else {
        panic!("opening real compiled desk.wasm in offscreen UiSandbox succeeded");
    };
    run(&mut harness, 6);

    // Inspect sandboxed Desk and verify it cloned live StageBus state (`Live Pong`).
    let inspect_before = harness.ask(
        sandbox,
        &InspectUiSandbox { sandbox_id: info.sandbox_id, focus_path: None, include_non_interactive: Some(true) },
    )?;
    let Answered::Yes(UiSandboxInspectReply::Inspected(snap_before)) = harness.answer(inspect_before)? else {
        panic!("inspecting sandboxed Desk succeeded");
    };
    assert!(!snap_before.nodes.is_empty(), "sandboxed Desk laid out real widget tree");
    assert!(has_text(&snap_before, "Live Pong"), "sandboxed Desk cloned live StageBus stage");

    // Type and submit a prompt inside the sandboxed Desk (line is already focused on open): should echo locally
    // without touching live Journal!
    let typed = harness.ask(
        sandbox,
        &DriveUiSandbox {
            sandbox_id: info.sandbox_id,
            action: SandboxAction::TypeText { text: Str::from_static("hello offscreen sandbox") },
        },
    )?;
    let _ = harness.answer(typed)?;
    run(&mut harness, 2);
    let entered = harness.ask(
        sandbox,
        &DriveUiSandbox {
            sandbox_id: info.sandbox_id,
            action: SandboxAction::Key { code: Str::from_static("Enter"), key: Str::from_static("Enter") },
        },
    )?;
    let Answered::Yes(UiSandboxDriveReply::Applied(applied)) = harness.answer(entered)? else {
        panic!("Enter key applied to sandboxed Desk");
    };
    assert!(applied.applied);
    run(&mut harness, 4);

    let inspect_after = harness.ask(
        sandbox,
        &InspectUiSandbox { sandbox_id: info.sandbox_id, focus_path: None, include_non_interactive: Some(true) },
    )?;
    let Answered::Yes(UiSandboxInspectReply::Inspected(snap_after)) = harness.answer(inspect_after)? else {
        panic!("inspect after prompt succeeded");
    };
    assert!(
        has_text(&snap_after, "Sandbox echo (isolated, zero live mutations)"),
        "sandboxed Desk rendered isolated local echo"
    );

    // Live StageBus and live Journal must be 100% untouched!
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
    assert_eq!(head, Seq::new(0), "sandboxed Desk prompt must NEVER append to live Journal");

    let close = harness.ask(sandbox, &CloseUiSandbox { sandbox_id: info.sandbox_id })?;
    let Answered::Yes(UiSandboxReply::Closed) = harness.answer(close)? else {
        panic!("closing sandboxed Desk succeeded");
    };

    Ok(())
}

#[test]
fn sandboxed_desk_fixture_review_renders_sabi_cost_and_attention_on_gpu() -> Result<(), Unheard> {
    // Catches `fixture-review` failing to populate dense Sabi Cost + Attention review state or failing real offscreen
    // Vulkan GPU PNG capture of compiled `desk.wasm`.
    let mut harness = boot_sandbox_bench(true)?;
    let has_real_gpu = harness.host().kept().has_real_gpu();
    let sandbox = harness.root::<UiSandbox>();

    let open = harness.ask(
        sandbox,
        &OpenUiSandbox {
            kind: Desk::NAME,
            width: Some(1280),
            height: Some(720),
            scale: Some(1.0),
            name: Some(PinName::new("fixture-review")),
        },
    )?;
    let Answered::Yes(UiSandboxReply::Opened(info)) = harness.answer(open)? else {
        panic!("opening fixture-review sandboxed Desk succeeded");
    };
    run(&mut harness, 8);

    let inspect = harness.ask(
        sandbox,
        &InspectUiSandbox { sandbox_id: info.sandbox_id, focus_path: None, include_non_interactive: Some(true) },
    )?;
    let Answered::Yes(UiSandboxInspectReply::Inspected(snap)) = harness.answer(inspect)? else {
        panic!("inspecting fixture-review Desk succeeded");
    };
    assert!(has_text(&snap, "Polish Review drawer header spacing"), "fixture-review shows queued patch");
    assert!(has_text(&snap, "Cost"), "fixture-review shows Sabi Cost pill");
    assert!(has_text(&snap, "Attention"), "fixture-review shows Sabi Attention pill");

    // Capture offscreen PNG when a real GPU adapter is available.
    if has_real_gpu {
        let cap =
            harness.ask(sandbox, &CaptureUiSandbox { sandbox_id: info.sandbox_id, crop: None, longest: Some(640) })?;
        run(&mut harness, 3);
        let Answered::Yes(UiSandboxCaptureReply::Image { png, text }) = harness.answer(cap)? else {
            panic!("real-GPU capture of sandboxed Desk returned PNG");
        };
        let bytes = harness.read(&png).expect("PNG readable").to_vec();
        let decoded = Pixels::decode(&bytes).expect("valid PNG decoded");
        assert_eq!(decoded.size(), (640, 360), "caption: {text}");
        let non_black = decoded.rgba().chunks_exact(4).filter(|px| px[0] > 8 || px[1] > 8 || px[2] > 8).count();
        assert!(non_black > 10_000, "expected real rendered Desk UI pixels on GPU, got only {non_black} lit pixels");
    }

    Ok(())
}

#[test]
fn desk_optimize_slash_command_expands_xray_pin_into_sandbox_workflow() -> Result<(), Unheard> {
    // Catches `/optimize` dropping attached X-ray UI target metadata or omitting the offscreen sandbox instructions.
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
#[allow(clippy::too_many_lines, reason = "full BuildView + Journal + UiSandbox locked-blob flow")]
fn open_build_ui_sandbox_opens_compiled_sabi_build_locked_without_moving_live_head() -> Result<(), Unheard> {
    // Catches `open_build_ui_sandbox` failing to query BuildView, failing to read the linked `.wasm` from Journal,
    // or failing to spawn it locked via `UiSandbox::OpenUiSandboxBlob`.
    let mut harness = boot_sandbox_bench(false)?;
    let journal = harness.root::<Journal>();
    let tools = harness.root::<Tools>();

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

    // Call `open_build_ui_sandbox` via `Tools`!
    let listed = harness.ask(tools, &ListTools)?;
    let Answered::Yes(sheets) = harness.answer(listed)? else {
        panic!("Tools answers ListTools");
    };
    let req = OpenBuildUiSandbox {
        build: build_seq.value(),
        kind: Desk::NAME,
        width: Some(800),
        height: Some(600),
        scale: Some(1.0),
        name: Some(PinName::new("fixture-queue")),
    };
    let input = harness.put(to_bytes(&req)?)?;
    let called = harness.ask(
        tools,
        &CallTool {
            tool: Str::copy_str(<OpenBuildUiSandbox as ToolSpec>::NAME),
            revision: sheets.revision,
            input,
            caller: Caller::Owner,
        },
    )?;
    let out = match harness.answer(called)? {
        Answered::Yes(Called::Output(out)) => out,
        other => panic!("open_build_ui_sandbox failed: {other:?}"),
    };
    let data = harness.read(&out).expect("output bytes").to_vec();
    let info: SandboxInfo = from_bytes(&data, &mut Budget::new(1 << 16))?;
    assert!(info.locked_blob, "build sandbox must run locked to the build's candidate blob");
    assert_eq!((info.width, info.height), (800, 600));

    Ok(())
}

#[test]
#[allow(clippy::too_many_lines, reason = "end-to-end Vulkan GPU modal capture + interaction check")]
fn sandboxed_desk_fixture_bloom_renders_trust_review_modal_on_gpu() -> Result<(), Unheard> {
    // Catches `fixture-bloom` failing to render the Capability & Trust Review modal, failing click-to-dismiss,
    // full-viewport scrim coverage, `Import .bloom...` or `Export .bloom...` modal opening, or real Vulkan GPU PNG
    // capture of compiled `desk.wasm`.
    let mut harness = boot_sandbox_bench(true)?;
    let has_real_gpu = harness.host().kept().has_real_gpu();
    let sandbox = harness.root::<UiSandbox>();

    let open = harness.ask(
        sandbox,
        &OpenUiSandbox {
            kind: Desk::NAME,
            width: Some(1280),
            height: Some(720),
            scale: Some(1.0),
            name: Some(PinName::new("fixture-bloom")),
        },
    )?;
    let Answered::Yes(UiSandboxReply::Opened(info)) = harness.answer(open)? else {
        panic!("opening fixture-bloom sandboxed Desk succeeded");
    };
    run(&mut harness, 8);

    let inspect = harness.ask(
        sandbox,
        &InspectUiSandbox { sandbox_id: info.sandbox_id, focus_path: None, include_non_interactive: Some(true) },
    )?;
    let Answered::Yes(UiSandboxInspectReply::Inspected(snap)) = harness.answer(inspect)? else {
        panic!("inspecting fixture-bloom Desk succeeded");
    };
    assert!(has_text(&snap, "Modular Synth Pad"), "fixture-bloom shows bundle title");
    assert!(has_text(&snap, "ELEVATED"), "fixture-bloom shows ELEVATED capability badge");
    assert!(has_text(&snap, "STANDARD"), "fixture-bloom shows STANDARD capability badge");
    assert!(has_text(&snap, "Open & Run"), "fixture-bloom shows Open & Run confirmation button");

    if has_real_gpu {
        let cap =
            harness.ask(sandbox, &CaptureUiSandbox { sandbox_id: info.sandbox_id, crop: None, longest: Some(640) })?;
        run(&mut harness, 3);
        let Answered::Yes(UiSandboxCaptureReply::Image { png, text }) = harness.answer(cap)? else {
            panic!("real-GPU capture of fixture-bloom returned PNG");
        };
        let bytes = harness.read(&png).expect("PNG readable").to_vec();
        let decoded = Pixels::decode(&bytes).expect("valid PNG decoded");
        assert_eq!(decoded.size(), (640, 360), "caption: {text}");
    }

    // Dismiss Trust Review via Cancel button, then open Projects Sidebar -> Import .bloom...
    let cancel_at = snap
        .nodes
        .iter()
        .find(|n| n.name.as_deref() == Some("bloom_trust_cancel_btn"))
        .expect("bloom_trust_cancel_btn present")
        .rect
        .center();
    let click_cancel = harness.ask(
        sandbox,
        &DriveUiSandbox { sandbox_id: info.sandbox_id, action: SandboxAction::ClickAt { at: cancel_at } },
    )?;
    let _ = harness.answer(click_cancel)?;
    run(&mut harness, 4);

    let after_cancel = harness.ask(
        sandbox,
        &InspectUiSandbox { sandbox_id: info.sandbox_id, focus_path: None, include_non_interactive: Some(true) },
    )?;
    let Answered::Yes(UiSandboxInspectReply::Inspected(mut current_snap)) = harness.answer(after_cancel)? else {
        panic!("inspecting after cancel succeeded");
    };
    assert!(!has_text(&current_snap, "Open & Run"), "Cancel dismissed Trust Review modal");

    // Open Projects Sidebar (if closed), click `+ New Project` popout, then click `Import .bloom...`.
    if !current_snap.nodes.iter().any(|n| n.name.as_deref() == Some("projects_new_btn")) {
        let proj_at = current_snap
            .nodes
            .iter()
            .find(|n| n.name.as_deref() == Some("projects_sidebar_btn"))
            .expect("projects_sidebar_btn present")
            .rect
            .center();
        let click_proj = harness.ask(
            sandbox,
            &DriveUiSandbox { sandbox_id: info.sandbox_id, action: SandboxAction::ClickAt { at: proj_at } },
        )?;
        let _ = harness.answer(click_proj)?;
        run(&mut harness, 4);
        let re_inspect = harness.ask(
            sandbox,
            &InspectUiSandbox { sandbox_id: info.sandbox_id, focus_path: None, include_non_interactive: Some(true) },
        )?;
        let Answered::Yes(UiSandboxInspectReply::Inspected(s)) = harness.answer(re_inspect)? else {
            panic!("inspecting after opening Projects sidebar succeeded");
        };
        current_snap = s;
    }

    let new_proj_at = current_snap
        .nodes
        .iter()
        .find(|n| n.name.as_deref() == Some("projects_new_btn"))
        .expect("projects_new_btn present in Projects sidebar")
        .rect
        .center();
    let click_new = harness.ask(
        sandbox,
        &DriveUiSandbox { sandbox_id: info.sandbox_id, action: SandboxAction::ClickAt { at: new_proj_at } },
    )?;
    let _ = harness.answer(click_new)?;
    run(&mut harness, 4);
    let after_popout = harness.ask(
        sandbox,
        &InspectUiSandbox { sandbox_id: info.sandbox_id, focus_path: None, include_non_interactive: Some(true) },
    )?;
    let Answered::Yes(UiSandboxInspectReply::Inspected(pop_snap)) = harness.answer(after_popout)? else {
        panic!("inspecting + New Project popout succeeded");
    };
    let import_at = pop_snap
        .nodes
        .iter()
        .find(|n| n.name.as_deref() == Some("projects_import_bloom_btn"))
        .expect("projects_import_bloom_btn present inside + New Project popout")
        .rect
        .center();
    let click_import = harness.ask(
        sandbox,
        &DriveUiSandbox { sandbox_id: info.sandbox_id, action: SandboxAction::ClickAt { at: import_at } },
    )?;
    let _ = harness.answer(click_import)?;
    run(&mut harness, 4);

    let after_import = harness.ask(
        sandbox,
        &InspectUiSandbox { sandbox_id: info.sandbox_id, focus_path: None, include_non_interactive: Some(true) },
    )?;
    let Answered::Yes(UiSandboxInspectReply::Inspected(snap3)) = harness.answer(after_import)? else {
        panic!("inspecting Import modal succeeded");
    };
    assert!(has_text(&snap3, "Import .bloom Project"), "Import .bloom modal opened from + New Project popout");
    assert!(
        snap3.nodes.iter().any(|n| n.name.as_deref() == Some("bloom_import_browse_btn")),
        "Import modal renders native Browse... button"
    );
    assert!(
        !snap3.nodes.iter().any(|n| n.name.as_deref() == Some("bloom_modal_scrim")),
        "Import modal must use native Modal scrim rather than a fake Button scrim",
    );
    let card_rect = snap3
        .nodes
        .iter()
        .find(|n| n.name.as_deref() == Some("bloom_import_card"))
        .expect("bloom_import_card present")
        .rect;
    assert!(
        card_rect.min.x > 100.0 && card_rect.max.x < 1180.0 && card_rect.min.y > 40.0 && card_rect.max.y < 680.0,
        "Import modal card must be centered inside 1280x720 viewport, got {card_rect:?}",
    );

    // Click outside on the full-viewport scrim to dismiss Import modal, then switch right panel to `Export` tab.
    let click_scrim = harness.ask(
        sandbox,
        &DriveUiSandbox { sandbox_id: info.sandbox_id, action: SandboxAction::ClickAt { at: Vec2::new(40.0, 680.0) } },
    )?;
    let _ = harness.answer(click_scrim)?;
    run(&mut harness, 4);
    let after_scrim = harness.ask(
        sandbox,
        &InspectUiSandbox { sandbox_id: info.sandbox_id, focus_path: None, include_non_interactive: Some(true) },
    )?;
    let Answered::Yes(UiSandboxInspectReply::Inspected(snap4)) = harness.answer(after_scrim)? else {
        panic!("inspecting after scrim click succeeded");
    };
    assert!(!has_text(&snap4, "Import .bloom Project"), "clicking full-viewport scrim dismissed Import modal");

    let export_tab_at = snap4
        .nodes
        .iter()
        .find(|n| n.name.as_deref() == Some("panel_tab_export"))
        .expect("panel_tab_export present in right Project Panel")
        .rect
        .center();
    let click_export = harness.ask(
        sandbox,
        &DriveUiSandbox { sandbox_id: info.sandbox_id, action: SandboxAction::ClickAt { at: export_tab_at } },
    )?;
    let _ = harness.answer(click_export)?;
    run(&mut harness, 4);
    let after_export = harness.ask(
        sandbox,
        &InspectUiSandbox { sandbox_id: info.sandbox_id, focus_path: None, include_non_interactive: Some(true) },
    )?;
    let Answered::Yes(UiSandboxInspectReply::Inspected(snap5)) = harness.answer(after_export)? else {
        panic!("inspecting Export tab succeeded");
    };
    assert!(has_text(&snap5, ".bloom Bundle"), "Export tab shows .bloom Bundle target");
    assert!(has_text(&snap5, "Desktop App"), "Export tab shows Desktop App target");
    assert!(has_text(&snap5, "Web App"), "Export tab shows Web App target");
    assert!(
        snap5.nodes.iter().any(|n| n.name.as_deref() == Some("bloom_export_output_browse_btn")),
        "Export tab renders Output File Browse... button"
    );

    Ok(())
}

#[test]
fn desk_instantiates_and_renders_offscreen_frame_under_guest_engine_without_stack_overflow() -> Result<(), Unheard> {
    // Regression test for `Desk` trapping with stack exhaustion inside `UiSandbox` under `OptLevel::None + SinglePass`
    // before `guest_engine` raised `max_wasm_stack` above Wasmtime's 512 KiB default.
    let mut harness = boot_sandbox_bench(false)?;
    let sandbox = harness.root::<UiSandbox>();

    let open = harness.ask(
        sandbox,
        &OpenUiSandbox {
            kind: aethereal_data::KindName::new("bloomery.desk"),
            width: Some(1440),
            height: Some(900),
            scale: Some(1.0),
            name: Some(PinName::new("fixture-review")),
        },
    )?;
    let Answered::Yes(UiSandboxReply::Opened(info)) = harness.answer(open)? else {
        panic!("opening bloomery.desk fixture-review in UiSandbox succeeded");
    };
    run(&mut harness, 6);

    let inspect = harness.ask(
        sandbox,
        &InspectUiSandbox { sandbox_id: info.sandbox_id, focus_path: None, include_non_interactive: Some(true) },
    )?;
    let Answered::Yes(UiSandboxInspectReply::Inspected(snapshot)) = harness.answer(inspect)? else {
        panic!("Desk prepared and rendered offscreen frame without trapping");
    };
    assert!(snapshot.node_count > 10, "Desk laid out real UI tree: {}", snapshot.node_count);

    let close = harness.ask(sandbox, &CloseUiSandbox { sandbox_id: info.sandbox_id })?;
    assert_eq!(harness.answer(close)?, Answered::Yes(UiSandboxReply::Closed));

    Ok(())
}
