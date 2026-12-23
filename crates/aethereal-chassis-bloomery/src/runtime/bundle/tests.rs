//! End-to-end tests for `.bloom` CLI routing, real compiled guest inspection (`Pong::WASM`), and live runtime
//! `inspect_bloom` / `import_bloom` / `export_bloom` execution against `Library`, `CorkBoard`, `Journal`, and `StageBus`.

#![allow(clippy::disallowed_methods, reason = "bundle tests write temporary .bloom files outside actor turns")]

use super::cli::{CliAction, dispatch};
use super::{BundleTools, ExportBloom, ExportBloomOutcome, ImportBloom, ImportBloomOutcome, InspectBloom};
use crate::runtime::tests::booting::MemoryCode;
use crate::tests::{Bench, TestHost, desk_of, push_window_event, run, window_of};
use crate::{Desk, StageBus};
use aethereal_acp::Acp;
use aethereal_actor::{ActorRef, Answered, Prepare, Render, Services, Tick};
use aethereal_bloomery_acp::AcpSessions;
use aethereal_bloomery_bundle::fs::{BLOOM_TOML_NAME, render_bloom_toml};
use aethereal_bloomery_bundle::{
    BloomBundle, BloomEntry, BloomInspection, BloomLayer, BloomManifest, BloomVersion, BundleMode,
    CURRENT_FORMAT_VERSION, inspect_bloom,
};
use aethereal_bloomery_desk::{
    BloomModalNode, DeskNode, ExportPaneNode, ProjectsSidebarNode, RightPanelNode, TitlebarNode,
};
use aethereal_bloomery_journal::memory::Memory;
use aethereal_bloomery_journal::{Journal, Vault};
use aethereal_bloomery_program::Driver;
use aethereal_bloomery_reactor::Reactors;
use aethereal_bloomery_stage::StageBusCommand;
use aethereal_bloomery_tree::TreePath;
use aethereal_bloomery_tree::archive::{ArchiveEntry, TreeArchive};
use aethereal_chassis_headless::guest::Runtime;
use aethereal_data::{Budget, KindName, Plain, Str, from_bytes, text, to_bytes};
use aethereal_files::{Files, Storage};
use aethereal_library::Library;
use aethereal_mcp::Mcp;
use aethereal_process::Processes;
use aethereal_render::Renderer;
use aethereal_substrate::harness::{Harness, Steps, Unheard};
use aethereal_substrate::{EngineSettings, Host, Inline, InlineBlocking};
use aethereal_tools::{CallTool, Called, Caller, ListTools, Toolbox, Tools};
use aethereal_ui::CorkBoard;
use aethereal_window::{Button, Event as WindowEvent, Hearer, Over, Pointed, PointerEvent, Windows};
use std::env;
use std::fs;
use std::path::PathBuf;
use std::process;
use std::sync::Arc;

struct TempDir(PathBuf);

impl TempDir {
    fn new(label: &str) -> Self {
        let dir = env::temp_dir().join(format!("bloom-runtime-test-{label}-{}", process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create temp dir");
        Self(dir)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn pong_manifest(id: &'static str, mode: BundleMode) -> BloomManifest {
    BloomManifest {
        format_version: CURRENT_FORMAT_VERSION,
        id: Str::from_static(id),
        title: Str::from_static("Shared Pong"),
        description: Str::from_static("Portable Pong bundle test."),
        author: Str::from_static("iamacoffeepot"),
        version: BloomVersion::new(1, 0, 0),
        min_bloomery_version: BloomVersion::new(0, 1, 0),
        mode,
        entry: BloomEntry {
            pin_name: Str::from_static(id),
            actor_kind: KindName::new("bloomery.pong"),
            layer: BloomLayer::Board,
        },
        crate_dir: Str::from_static("."),
        thumbnail_svg: None,
    }
}

#[test]
fn cli_routes_open_direct_bloom_and_passthrough_flags() {
    let plain = dispatch(&[String::from("--size"), String::from("1280x720")]).expect("plain launch");
    assert_eq!(
        plain,
        CliAction::Launch { open_bloom: None, remaining_args: vec![String::from("--size"), String::from("1280x720")] }
    );

    let open = dispatch(&[
        String::from("open"),
        String::from("arcade.bloom"),
        String::from("--mode"),
        String::from("windowed"),
    ])
    .expect("open subcommand");
    assert_eq!(
        open,
        CliAction::Launch {
            open_bloom: Some(String::from("arcade.bloom")),
            remaining_args: vec![String::from("--mode"), String::from("windowed")],
        }
    );

    let direct = dispatch(&[String::from("/tmp/shared.bloom"), String::from("--title"), String::from("Demo")])
        .expect("direct .bloom launch");
    assert_eq!(
        direct,
        CliAction::Launch {
            open_bloom: Some(String::from("/tmp/shared.bloom")),
            remaining_args: vec![String::from("--title"), String::from("Demo")],
        }
    );
}

#[cfg(feature = "bundled")]
#[test]
fn real_pong_wasm_passes_static_inspection_and_cli_pack_inspect_unpack_round_trip() {
    use aethereal_ui::DefaultPin;

    let temp = TempDir::new("cli-pong");
    let src_dir = temp.0.join("pong-proj");
    fs::create_dir_all(src_dir.join("src")).expect("create src");
    let manifest = pong_manifest("pong-cli", BundleMode::Hybrid);
    fs::write(src_dir.join(BLOOM_TOML_NAME), render_bloom_toml(&manifest)).expect("write bloom.toml");
    fs::write(src_dir.join("Cargo.toml"), "[package]\nname = \"pong-cli\"\n").expect("write Cargo.toml");
    fs::write(src_dir.join("src/lib.rs"), "// pong source\n").expect("write lib.rs");

    let bundle_path = temp.0.join("pong-cli.bloom");
    let packed = dispatch(&[
        String::from("pack"),
        src_dir.to_string_lossy().into_owned(),
        String::from("--builtin"),
        String::from("pong"),
        String::from("-o"),
        bundle_path.to_string_lossy().into_owned(),
    ])
    .expect("cli pack");
    let CliAction::Handled(pack_summary) = packed else {
        panic!("pack must return CliAction::Handled");
    };
    assert!(pack_summary.contains("pong-cli"), "summary: {pack_summary}");

    let inspected =
        dispatch(&[String::from("inspect"), bundle_path.to_string_lossy().into_owned()]).expect("cli inspect");
    let CliAction::Handled(report) = inspected else {
        panic!("inspect must return CliAction::Handled");
    };
    assert!(report.contains("bloomery.pong"), "report: {report}");
    assert!(report.contains("aether.render"), "report: {report}");

    let mut source = TreeArchive::new();
    source.entries.insert(TreePath::parse("Cargo.toml").expect("path"), ArchiveEntry::File(b"[package]\n".to_vec()));
    let direct_bundle = BloomBundle::hybrid(manifest, crate::Pong::WASM.to_vec(), source);
    let direct_report = inspect_bloom(&direct_bundle).expect("inspect real Pong::WASM");
    assert!(
        !direct_report.has_elevated_capabilities,
        "Pong should require only standard capabilities: {direct_report:?}"
    );

    let unpacked_dir = temp.0.join("unpacked");
    let unpacked = dispatch(&[
        String::from("unpack"),
        bundle_path.to_string_lossy().into_owned(),
        unpacked_dir.to_string_lossy().into_owned(),
    ])
    .expect("cli unpack");
    assert!(matches!(unpacked, CliAction::Handled(_)));
    assert!(unpacked_dir.join("src/lib.rs").exists());
    assert!(unpacked_dir.join(BLOOM_TOML_NAME).exists());
}

#[cfg(feature = "bundled")]
fn call_tool<I: Plain, O: Plain>(
    harness: &mut Harness<Bench>,
    tools: ActorRef<Tools>,
    revision: u64,
    tool: &str,
    input: &I,
) -> Result<O, Unheard> {
    let input_blob = harness.put(to_bytes(input).expect("encode tool input"))?;
    let asked = harness
        .ask(tools, &CallTool { tool: Str::copy_str(tool), revision, input: input_blob, caller: Caller::Owner })?;
    let answered = harness.answer(asked)?;
    let Answered::Yes(Called::Output(output_blob)) = answered else {
        panic!("tool `{tool}` refused or did not answer: {answered:?}");
    };
    Ok(from_bytes(harness.read(&output_blob).expect("output blob"), &mut Budget::new(1 << 20))
        .expect("decode tool output"))
}

#[cfg(feature = "bundled")]
#[test]
fn bundle_tools_export_inspect_and_import_pins_real_pong_and_creates_project_branch() -> Result<(), Unheard> {
    let temp = TempDir::new("live-import");
    let src_dir = temp.0.join("pong-src");
    fs::create_dir_all(src_dir.join("src")).expect("create src");
    let manifest = pong_manifest("pong-shared", BundleMode::Hybrid);
    fs::write(src_dir.join(BLOOM_TOML_NAME), render_bloom_toml(&manifest)).expect("write bloom.toml");
    fs::write(src_dir.join("Cargo.toml"), "[package]\nname = \"pong-shared\"\n").expect("write Cargo.toml");
    fs::write(src_dir.join("src/lib.rs"), "pub fn tick() {}\n").expect("write lib.rs");
    let bundle_path = temp.0.join("pong-shared.bloom");

    let vault: Arc<dyn Vault> = Arc::new(Memory::default());
    let settings = EngineSettings { read_limit: 1 << 24, mail_bytes: 0, blob_bytes: 1 << 28, ..Default::default() };
    let built = Bench::program()
        .with_cycle::<(Tick, Prepare, Render)>()
        .with_guests(Arc::new(Runtime::default()))
        .with_engine(settings)
        .root::<Windows>()
        .root::<Renderer>()
        .root::<Files>()
        .root::<Library>()
        .root::<Tools>()
        .root::<Journal>()
        .root::<StageBus>()
        .root::<CorkBoard>()
        .root::<Toolbox<(BundleTools,), Tools>>()
        .draws::<(CorkBoard,)>()
        .build()
        .map_err(|error| Unheard::Program(error.to_string()))?;
    let mut harness = Harness::over(built)?;
    let services =
        Services::none().with::<dyn Storage>(Arc::new(MemoryCode::default())).with::<dyn Vault>(Arc::clone(&vault));
    Steps::engine(harness.host()).set_jobs(Arc::new(Inline::new(Arc::new(services))));
    Steps::engine(harness.host()).set_blocking(Arc::new(InlineBlocking));
    run(&mut harness, 16);

    let tools = harness.root::<Tools>();
    let listed = harness.ask(tools, &ListTools)?;
    let Answered::Yes(sheets) = harness.answer(listed)? else {
        panic!("ListTools did not answer");
    };
    let revision = sheets.revision;

    // 1. Export real Pong bundle via export_bloom tool.
    let export_out: ExportBloomOutcome = call_tool(
        &mut harness,
        tools,
        revision,
        "export_bloom",
        &ExportBloom {
            project_dir: Str::copy_str(&src_dir.to_string_lossy()),
            output_path: Str::copy_str(&bundle_path.to_string_lossy()),
            wasm_path: None,
            builtin_screen: Some(text!("pong")),
            mode: None,
        },
    )?;
    assert_eq!(export_out.mode, BundleMode::Hybrid);
    assert!(export_out.wasm_bytes > 0);
    assert_eq!(export_out.source_file_count, 3);

    // 2. Inspect via inspect_bloom tool.
    let report: BloomInspection = call_tool(
        &mut harness,
        tools,
        revision,
        "inspect_bloom",
        &InspectBloom { path: Str::copy_str(&bundle_path.to_string_lossy()) },
    )?;
    assert_eq!(report.manifest.id.as_str(), "pong-shared");
    assert!(!report.has_elevated_capabilities);

    // 3. Import via import_bloom tool — publishes real Pong WASM, pins on CorkBoard, and commits project/pong-shared.
    let outcome: ImportBloomOutcome = call_tool(
        &mut harness,
        tools,
        revision,
        "import_bloom",
        &ImportBloom { path: Str::copy_str(&bundle_path.to_string_lossy()), activate: true },
    )?;
    assert!(outcome.pinned);
    assert!(outcome.source_imported);
    assert_eq!(outcome.branch.as_str(), "project/pong-shared");

    let board = harness.root::<CorkBoard>();
    let screens = harness.state(board)?.screens();
    assert!(
        screens.iter().any(|screen| screen.name.key().as_str() == "pong-shared"),
        "CorkBoard pinned imported Pong screen: {screens:?}"
    );

    Ok(())
}

#[cfg(feature = "bundled")]
#[test]
fn export_bloom_synthesizes_play_only_bundle_for_builtin_screen_without_project_dir() -> Result<(), Unheard> {
    let temp = TempDir::new("play-only-builtin");
    let bundle_path = temp.0.join("pong-play-only.bloom");

    let vault: Arc<dyn Vault> = Arc::new(Memory::default());
    let settings = EngineSettings { read_limit: 1 << 24, mail_bytes: 0, blob_bytes: 1 << 28, ..Default::default() };
    let built = Bench::program()
        .with_cycle::<(Tick, Prepare, Render)>()
        .with_guests(Arc::new(Runtime::default()))
        .with_engine(settings)
        .root::<Windows>()
        .root::<Renderer>()
        .root::<Files>()
        .root::<Library>()
        .root::<Tools>()
        .root::<Journal>()
        .root::<StageBus>()
        .root::<CorkBoard>()
        .root::<Toolbox<(BundleTools,), Tools>>()
        .draws::<(CorkBoard,)>()
        .build()
        .map_err(|error| Unheard::Program(error.to_string()))?;
    let mut harness = Harness::over(built)?;
    let services =
        Services::none().with::<dyn Storage>(Arc::new(MemoryCode::default())).with::<dyn Vault>(Arc::clone(&vault));
    Steps::engine(harness.host()).set_jobs(Arc::new(Inline::new(Arc::new(services))));
    Steps::engine(harness.host()).set_blocking(Arc::new(InlineBlocking));
    run(&mut harness, 16);

    let tools = harness.root::<Tools>();
    let listed = harness.ask(tools, &ListTools)?;
    let Answered::Yes(sheets) = harness.answer(listed)? else {
        panic!("ListTools did not answer");
    };

    let exported: ExportBloomOutcome = call_tool(
        &mut harness,
        tools,
        sheets.revision,
        "export_bloom",
        &ExportBloom {
            project_dir: Str::empty(),
            output_path: Str::copy_str(&bundle_path.to_string_lossy()),
            wasm_path: None,
            builtin_screen: Some(text!("pong")),
            mode: Some(text!("play-only")),
        },
    )?;
    assert_eq!(exported.mode, BundleMode::PlayOnly);
    assert!(exported.wasm_bytes > 0);
    assert_eq!(exported.source_file_count, 0);

    let report: BloomInspection =
        call_tool(&mut harness, tools, sheets.revision, "inspect_bloom", &InspectBloom { path: exported.path })?;
    assert_eq!(report.manifest.id.as_str(), "pong");
    assert_eq!(report.manifest.mode, BundleMode::PlayOnly);
    assert!(!report.has_elevated_capabilities);

    Ok(())
}

#[cfg(feature = "bundled")]
#[test]
#[allow(clippy::too_many_lines, reason = "full live Desk + Windows FileDropped + BundleTools + CorkBoard E2E test")]
fn desk_file_drop_opens_trust_review_and_confirm_imports_real_pong() -> Result<(), Unheard> {
    let temp = TempDir::new("desk-file-drop");
    let src_dir = temp.0.join("pong-src");
    fs::create_dir_all(src_dir.join("src")).expect("create src");
    let manifest = pong_manifest("pong-dropped", BundleMode::Hybrid);
    fs::write(src_dir.join(BLOOM_TOML_NAME), render_bloom_toml(&manifest)).expect("write bloom.toml");
    fs::write(src_dir.join("Cargo.toml"), "[package]\nname = \"pong-dropped\"\n").expect("write Cargo.toml");
    fs::write(src_dir.join("src/lib.rs"), "pub fn tick() {}\n").expect("write lib.rs");
    let bundle_path = temp.0.join("pong-dropped.bloom");

    let vault: Arc<dyn Vault> = Arc::new(Memory::default());
    let settings = EngineSettings { read_limit: 1 << 24, mail_bytes: 0, blob_bytes: 1 << 28, ..Default::default() };
    let built = Bench::program()
        .with_cycle::<(Tick, Prepare, Render)>()
        .with_guests(Arc::new(Runtime::default()))
        .with_engine(settings)
        .root::<Windows>()
        .root::<Renderer>()
        .root::<Files>()
        .root::<Library>()
        .root::<Tools>()
        .root::<Journal>()
        .root::<Driver>()
        .root::<Reactors>()
        .root::<Processes>()
        .root::<Acp>()
        .root::<Mcp>()
        .root::<AcpSessions>()
        .root::<StageBus>()
        .root::<CorkBoard>()
        .root::<Toolbox<(BundleTools,), Tools>>()
        .root::<TestHost>()
        .draws::<(TestHost,)>()
        .build()
        .map_err(|error| Unheard::Program(error.to_string()))?;
    let mut harness = Harness::over(built)?;
    let services =
        Services::none().with::<dyn Storage>(Arc::new(MemoryCode::default())).with::<dyn Vault>(Arc::clone(&vault));
    Steps::engine(harness.host()).set_jobs(Arc::new(Inline::new(Arc::new(services))));
    Steps::engine(harness.host()).set_blocking(Arc::new(InlineBlocking));
    run(&mut harness, 16);

    let tools = harness.root::<Tools>();
    let listed = harness.ask(tools, &ListTools)?;
    let Answered::Yes(sheets) = harness.answer(listed)? else {
        panic!("ListTools did not answer");
    };
    let _: ExportBloomOutcome = call_tool(
        &mut harness,
        tools,
        sheets.revision,
        "export_bloom",
        &ExportBloom {
            project_dir: Str::copy_str(&src_dir.to_string_lossy()),
            output_path: Str::copy_str(&bundle_path.to_string_lossy()),
            wasm_path: None,
            builtin_screen: Some(text!("pong")),
            mode: None,
        },
    )?;

    // Push a real OS FileDropped event into the live Desk window.
    let dropped_str = Str::copy_str(&bundle_path.to_string_lossy());
    let desk: ActorRef<Desk> = desk_of(&mut harness)?;
    push_window_event(&mut harness, WindowEvent::FileDropped { path: dropped_str })?;
    run(&mut harness, 16);

    let state = harness.state(desk)?;
    assert!(state.bloom_modal_is_trust_review(), "dropping a .bloom file opens Trust Review modal");
    assert_eq!(state.bloom_trust_title(), "Shared Pong");
    assert!(!state.bloom_trust_has_elevated());

    // Click the live `Open & Run` button in Desk via real Pointed events to approve and run the dropped bundle.
    let btn_path = DeskNode::BloomModal(BloomModalNode::BloomTrustConfirmBtn).path();
    let btn_rect = state.ui.laid(&btn_path).expect("bloom_trust_confirm_btn laid out in Desk").rect;
    let entry = state.ui.hit_entry(&btn_path).expect("bloom_trust_confirm_btn hit entry");
    let window = window_of(&mut harness)?;
    let center = btn_rect.center();
    let (cx, cy) = (center.x, center.y);
    harness.tell(desk, &Pointed { window, entry, event: PointerEvent::PointerMoved { x: cx, y: cy } })?;
    harness.tell(
        desk,
        &Pointed { window, entry, event: PointerEvent::PointerDown { x: cx, y: cy, button: Button::Main } },
    )?;
    harness.tell(
        desk,
        &Pointed {
            window,
            entry,
            event: PointerEvent::PointerUp {
                x: cx,
                y: cy,
                button: Button::Main,
                over: Over::Entry { actor: desk.protocol::<Hearer>(), entry, x: cx, y: cy },
            },
        },
    )?;
    run(&mut harness, 24);

    let after_confirm = harness.state(desk)?;
    assert!(
        !after_confirm.bloom_modal_open(),
        "confirming Open & Run closes Trust Review modal (error={:?}, btn={btn_rect:?})",
        after_confirm.bloom_trust_error()
    );

    let board = harness.root::<CorkBoard>();
    let screens = harness.state(board)?.screens();
    assert!(
        screens.iter().any(|screen| screen.name.key().as_str() == "pong-dropped"),
        "confirming Trust Review pinned dropped Pong bundle on CorkBoard: {screens:?}"
    );
    let _ = StageBusCommand::SelectStage(text!("pong-dropped"));
    Ok(())
}

#[cfg(feature = "bundled")]
#[test]
#[allow(clippy::too_many_lines, reason = "full live Desk + FilePicker + BundleTools integration test")]
fn desk_browse_buttons_dispatch_pick_file_and_wire_import_and_export() -> Result<(), Unheard> {
    use aethereal_window::{FilePicked, FilePicker, FilePickerMode, ScriptedFilePicker};

    fn click_node(
        harness: &mut Harness<Bench>,
        desk: ActorRef<Desk>,
        window: aethereal_window::WindowId,
        node: DeskNode,
    ) -> Result<(), Unheard> {
        let state = harness.state(desk)?;
        let path = node.path();
        let rect = state.ui.laid(&path).unwrap_or_else(|| panic!("{node:?} laid out in Desk")).rect;
        let entry = state.ui.hit_entry(&path).unwrap_or_else(|| panic!("{node:?} hit entry in Desk"));
        let center = rect.center();
        let (cx, cy) = (center.x, center.y);
        harness.tell(desk, &Pointed { window, entry, event: PointerEvent::PointerMoved { x: cx, y: cy } })?;
        harness.tell(
            desk,
            &Pointed { window, entry, event: PointerEvent::PointerDown { x: cx, y: cy, button: Button::Main } },
        )?;
        harness.tell(
            desk,
            &Pointed {
                window,
                entry,
                event: PointerEvent::PointerUp {
                    x: cx,
                    y: cy,
                    button: Button::Main,
                    over: Over::Entry { actor: desk.protocol::<Hearer>(), entry, x: cx, y: cy },
                },
            },
        )?;
        Ok(())
    }

    let temp = TempDir::new("desk-browse-picker");
    let src_dir = temp.0.join("src-proj");
    fs::create_dir_all(src_dir.join("src")).expect("create src dir");
    let manifest = pong_manifest("pong-picked", BundleMode::Hybrid);
    fs::write(src_dir.join(BLOOM_TOML_NAME), render_bloom_toml(&manifest)).expect("write bloom.toml");
    fs::write(src_dir.join("Cargo.toml"), "[package]\nname = \"pong-picked\"\n").expect("write Cargo.toml");
    fs::write(src_dir.join("src/lib.rs"), "pub fn tick() {}\n").expect("write lib.rs");
    let bundle_path = temp.0.join("pong-picked.bloom");
    let save_target = temp.0.join("custom-export");

    let picker = Arc::new(ScriptedFilePicker::with_answers([
        FilePicked::Chosen(bundle_path.to_string_lossy().into_owned()),
        FilePicked::Chosen(save_target.to_string_lossy().into_owned()),
    ]));

    let vault: Arc<dyn Vault> = Arc::new(Memory::default());
    let settings = EngineSettings { read_limit: 1 << 24, mail_bytes: 0, blob_bytes: 1 << 28, ..Default::default() };
    let built = Bench::program()
        .with_cycle::<(Tick, Prepare, Render)>()
        .with_guests(Arc::new(Runtime::default()))
        .with_engine(settings)
        .root::<Windows>()
        .root::<Renderer>()
        .root::<Files>()
        .root::<Library>()
        .root::<Tools>()
        .root::<Journal>()
        .root::<Driver>()
        .root::<Reactors>()
        .root::<Processes>()
        .root::<Acp>()
        .root::<Mcp>()
        .root::<AcpSessions>()
        .root::<StageBus>()
        .root::<CorkBoard>()
        .root::<Toolbox<(BundleTools,), Tools>>()
        .root::<TestHost>()
        .draws::<(TestHost,)>()
        .build()
        .map_err(|error| Unheard::Program(error.to_string()))?;
    let mut harness = Harness::over(built)?;
    let services = Services::none()
        .with::<dyn Storage>(Arc::new(MemoryCode::default()))
        .with::<dyn Vault>(Arc::clone(&vault))
        .with::<dyn FilePicker>(Arc::clone(&picker) as Arc<dyn FilePicker>);
    Steps::engine(harness.host()).set_jobs(Arc::new(Inline::new(Arc::new(services))));
    Steps::engine(harness.host()).set_blocking(Arc::new(InlineBlocking));
    run(&mut harness, 16);

    let tools = harness.root::<Tools>();
    let listed = harness.ask(tools, &ListTools)?;
    let Answered::Yes(sheets) = harness.answer(listed)? else {
        panic!("ListTools did not answer");
    };
    let _: ExportBloomOutcome = call_tool(
        &mut harness,
        tools,
        sheets.revision,
        "export_bloom",
        &ExportBloom {
            project_dir: Str::copy_str(&src_dir.to_string_lossy()),
            output_path: Str::copy_str(&bundle_path.to_string_lossy()),
            wasm_path: None,
            builtin_screen: Some(text!("pong")),
            mode: None,
        },
    )?;

    let desk: ActorRef<Desk> = desk_of(&mut harness)?;
    let window = window_of(&mut harness)?;
    if !harness.state(desk)?.projects_sidebar_open() {
        click_node(&mut harness, desk, window, DeskNode::Titlebar(TitlebarNode::ProjectsSidebarBtn))?;
        run(&mut harness, 4);
    }
    click_node(&mut harness, desk, window, DeskNode::ProjectsSidebar(ProjectsSidebarNode::ProjectsNewBtn))?;
    run(&mut harness, 4);
    click_node(&mut harness, desk, window, DeskNode::ProjectsSidebar(ProjectsSidebarNode::ProjectsImportBloomBtn))?;
    run(&mut harness, 4);
    click_node(&mut harness, desk, window, DeskNode::BloomModal(BloomModalNode::BloomImportBrowseBtn))?;
    run(&mut harness, 16);

    let state = harness.state(desk)?;
    assert!(
        state.bloom_modal_is_trust_review(),
        "picking a .bloom file via native Browse... auto-inspects and opens Trust Review (status={:?})",
        state.bloom_import_status()
    );
    assert_eq!(state.bloom_trust_title(), "Shared Pong");

    click_node(&mut harness, desk, window, DeskNode::BloomModal(BloomModalNode::BloomTrustCancelBtn))?;
    run(&mut harness, 4);
    click_node(&mut harness, desk, window, DeskNode::RightPanel(RightPanelNode::PanelTabExport))?;
    run(&mut harness, 4);
    click_node(&mut harness, desk, window, DeskNode::export(ExportPaneNode::BloomExportOutputBrowseBtn))?;
    run(&mut harness, 8);

    let after_save_pick = harness.state(desk)?;
    let expected_save = format!("{}.bloom", save_target.to_string_lossy());
    assert_eq!(after_save_pick.bloom_export_output_draft(), expected_save);
    assert_eq!(after_save_pick.bloom_export_submit_label(), "Export custom-export.bloom");

    let recorded = picker.recorded();
    assert_eq!(recorded.len(), 2);
    assert_eq!(recorded[0].mode, FilePickerMode::OpenFile);
    assert_eq!(recorded[0].filters.len(), 1);
    assert_eq!(recorded[0].filters[0].extensions, vec![text!("bloom")]);
    assert_eq!(recorded[1].mode, FilePickerMode::SaveFile);
    assert_eq!(recorded[1].filters.len(), 1);
    assert_eq!(recorded[1].filters[0].extensions, vec![text!("bloom")]);
    Ok(())
}

#[cfg(feature = "bundled")]
#[test]
fn pack_samples_cli_produces_valid_hybrid_pong_and_sandbox_bundles() {
    use aethereal_bloomery_bundle::CapabilityTier;
    use aethereal_bloomery_bundle::fs::read_bloom_file;

    let tmp = TempDir::new("pack-samples");
    let out_dir = tmp.0.join("samples");
    let out_arg = out_dir.to_string_lossy().into_owned();
    let result = dispatch(&[String::from("pack-samples"), out_arg]).expect("pack-samples succeeds");
    let CliAction::Handled(summary) = result else {
        panic!("expected CliAction::Handled from pack-samples");
    };
    assert!(summary.contains("pong.bloom"), "summary mentions pong.bloom: {summary}");
    assert!(summary.contains("sandbox.bloom"), "summary mentions sandbox.bloom: {summary}");

    for (file_name, expected_id, expected_title, expected_kind) in [
        ("pong.bloom", "pong", "Pong", "bloomery.pong"),
        ("sandbox.bloom", "sandbox", "Particle Sandbox", "bloomery.sandbox"),
    ] {
        let path = out_dir.join(file_name);
        assert!(path.is_file(), "sample bundle written at {}", path.display());
        let bundle = read_bloom_file(&path).expect("read packed sample bundle");
        let report = inspect_bloom(&bundle).expect("inspect packed sample bundle");
        assert_eq!(report.manifest.id.as_str(), expected_id);
        assert_eq!(report.manifest.title.as_str(), expected_title);
        assert_eq!(report.manifest.entry.actor_kind.as_str(), expected_kind);
        assert_eq!(report.manifest.mode, BundleMode::Hybrid);
        assert!(report.wasm_bytes > 0, "{file_name} must embed compiled .wasm");
        assert!(report.source_file_count >= 2, "{file_name} must embed Rust source files");
        assert!(
            report.capabilities.iter().all(|cap| cap.tier == CapabilityTier::Standard),
            "sample {file_name} should only require standard capabilities: {:?}",
            report.capabilities
        );
    }
}

#[cfg(feature = "bundled")]
#[test]
fn clean_void_boot_and_on_demand_sample_bloom_import() -> Result<(), Unheard> {
    use aethereal_bloomery_stage::{ReadStageSnapshot, VOID_STAGE_ID};

    let tmp = TempDir::new("void-boot-import-samples");
    let out_dir = tmp.0.join("samples");
    let _ = dispatch(&[String::from("pack-samples"), out_dir.to_string_lossy().into_owned()])
        .expect("pack standalone sample bundles");

    let vault: Arc<dyn Vault> = Arc::new(Memory::default());
    let settings = EngineSettings { read_limit: 1 << 24, mail_bytes: 0, blob_bytes: 1 << 28, ..Default::default() };
    let built = Bench::program()
        .with_cycle::<(Tick, Prepare, Render)>()
        .with_guests(Arc::new(Runtime::default()))
        .with_engine(settings)
        .root::<Windows>()
        .root::<Renderer>()
        .root::<Files>()
        .root::<Library>()
        .root::<Tools>()
        .root::<Journal>()
        .root::<StageBus>()
        .root::<CorkBoard>()
        .root::<Toolbox<(BundleTools,), Tools>>()
        .draws::<(CorkBoard,)>()
        .build()
        .map_err(|error| Unheard::Program(error.to_string()))?;
    let mut harness = Harness::over(built)?;
    let services =
        Services::none().with::<dyn Storage>(Arc::new(MemoryCode::default())).with::<dyn Vault>(Arc::clone(&vault));
    Steps::engine(harness.host()).set_jobs(Arc::new(Inline::new(Arc::new(services))));
    Steps::engine(harness.host()).set_blocking(Arc::new(InlineBlocking));
    run(&mut harness, 16);

    let bus = harness.root::<StageBus>();
    let initial_ask = harness.ask(bus, &ReadStageSnapshot)?;
    let Answered::Yes(initial_snap) = harness.answer(initial_ask)? else {
        return Err(Unheard::Program(String::from("StageBus did not answer initial ReadStageSnapshot")));
    };
    assert_eq!(initial_snap.active_stage.as_str(), VOID_STAGE_ID, "Bloomery must boot cleanly on Void");
    assert_eq!(
        initial_snap.stages.len(),
        1,
        "clean boot must not pre-mount Pong or Sandbox: {:?}",
        initial_snap.stages
    );
    assert_eq!(initial_snap.stages[0].id.as_str(), VOID_STAGE_ID);

    let tools = harness.root::<Tools>();
    let listed = harness.ask(tools, &ListTools)?;
    let Answered::Yes(sheets) = harness.answer(listed)? else {
        return Err(Unheard::Program(String::from("ListTools did not answer")));
    };
    let revision = sheets.revision;

    for (file_name, expected_id, expected_branch) in
        [("pong.bloom", "pong", "project/pong"), ("sandbox.bloom", "sandbox", "project/sandbox")]
    {
        let bundle_path = out_dir.join(file_name);
        let imported: ImportBloomOutcome = call_tool(
            &mut harness,
            tools,
            revision,
            "import_bloom",
            &ImportBloom { path: Str::copy_str(&bundle_path.to_string_lossy()), activate: true },
        )?;
        assert_eq!(imported.id.as_str(), expected_id);
        assert!(imported.pinned, "on-demand sample {file_name} should pin live on CorkBoard");
        assert!(imported.source_imported, "hybrid sample {file_name} should import its source tree");
        assert_eq!(imported.branch.as_str(), expected_branch);

        let board = harness.root::<CorkBoard>();
        let screens = harness.state(board)?.screens();
        assert!(
            screens.iter().any(|screen| screen.name.key().as_str() == expected_id),
            "CorkBoard pinned '{expected_id}': {screens:?}"
        );

        let snap_ask = harness.ask(bus, &ReadStageSnapshot)?;
        let Answered::Yes(snap) = harness.answer(snap_ask)? else {
            return Err(Unheard::Program(String::from("StageBus did not answer ReadStageSnapshot after import")));
        };
        assert_eq!(snap.active_stage.as_str(), expected_id, "importing {file_name} activates stage '{expected_id}'");
        assert!(
            snap.stages.iter().any(|stage| stage.id.as_str() == expected_id),
            "StageBus registers '{expected_id}': {:?}",
            snap.stages
        );
    }

    Ok(())
}
