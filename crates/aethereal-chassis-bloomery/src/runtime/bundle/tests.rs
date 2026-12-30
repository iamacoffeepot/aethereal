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
        viewers: Vec::new(),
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
    assert_eq!(outcome.branch, Some(aethereal_bloomery_journal::HeadRef::Project(outcome.stage)));

    let board = harness.root::<CorkBoard>();
    let screens = harness.state(board)?.screens();
    let expected_pin = outcome.stage.pin_label();
    assert!(
        screens.iter().any(|screen| screen.name.key().as_str() == expected_pin.as_str()),
        "CorkBoard pinned imported Pong screen '{expected_pin}': {screens:?}"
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
    let expected_pin = aethereal_bloomery_journal::ProjectId::new(100).pin_label();
    assert!(
        screens.iter().any(|screen| screen.name.key().as_str() == expected_pin.as_str()),
        "confirming Trust Review pinned dropped Pong bundle '{expected_pin}' on CorkBoard: {screens:?}"
    );
    let _ = StageBusCommand::SelectStage(aethereal_bloomery_journal::StageId::Project(
        aethereal_bloomery_journal::ProjectId::new(100),
    ));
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
    use aethereal_bloomery_stage::{HeadRef, ProjectId, ReadStageSnapshot, StageId};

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
    assert_eq!(initial_snap.active_stage, StageId::Void, "Bloomery must boot cleanly on Void");
    assert_eq!(
        initial_snap.stages.len(),
        1,
        "clean boot must not pre-mount Pong or Sandbox: {:?}",
        initial_snap.stages
    );
    assert_eq!(initial_snap.stages[0].id, StageId::Void);

    let tools = harness.root::<Tools>();
    let listed = harness.ask(tools, &ListTools)?;
    let Answered::Yes(sheets) = harness.answer(listed)? else {
        return Err(Unheard::Program(String::from("ListTools did not answer")));
    };
    let revision = sheets.revision;

    for (file_name, expected_slug, expected_stage) in
        [("pong.bloom", "pong", ProjectId::new(100)), ("sandbox.bloom", "sandbox", ProjectId::new(101))]
    {
        let bundle_path = out_dir.join(file_name);
        let imported: ImportBloomOutcome = call_tool(
            &mut harness,
            tools,
            revision,
            "import_bloom",
            &ImportBloom { path: Str::copy_str(&bundle_path.to_string_lossy()), activate: true },
        )?;
        assert_eq!(imported.id.as_str(), expected_slug);
        assert_eq!(imported.stage, expected_stage);
        assert!(imported.pinned, "on-demand sample {file_name} should pin live on CorkBoard");
        assert!(imported.source_imported, "hybrid sample {file_name} should import its source tree");
        assert_eq!(imported.branch, Some(HeadRef::Project(expected_stage)));

        let expected_pin = expected_stage.pin_label();
        let board = harness.root::<CorkBoard>();
        let screens = harness.state(board)?.screens();
        assert!(
            screens.iter().any(|screen| screen.name.key().as_str() == expected_pin.as_str()),
            "CorkBoard pinned '{expected_pin}': {screens:?}"
        );

        let snap_ask = harness.ask(bus, &ReadStageSnapshot)?;
        let Answered::Yes(snap) = harness.answer(snap_ask)? else {
            return Err(Unheard::Program(String::from("StageBus did not answer ReadStageSnapshot after import")));
        };
        assert_eq!(
            snap.active_stage,
            StageId::Project(expected_stage),
            "importing {file_name} activates stage '{expected_stage}'"
        );
        assert!(
            snap.stages.iter().any(|stage| stage.id == StageId::Project(expected_stage)),
            "StageBus registers '{expected_stage}': {:?}",
            snap.stages
        );
        assert!(
            !snap.stages.iter().any(|stage| stage.id == StageId::Project(ProjectId::new(1))),
            "imported sample must never publish under a hardcoded phantom ProjectId(1): {:?}",
            snap.stages
        );
    }

    Ok(())
}

#[cfg(feature = "bundled")]
#[test]
fn two_imported_pong_instances_run_independently_with_zero_id_collision() -> Result<(), Unheard> {
    // Catches two live instances of the exact same guest module (Pong::WASM) colliding on a hardcoded ProjectId or
    // bleeding targeted SetActive / SetPaused / StepFrames / TriggerAction controls into one another.
    use aethereal_bloomery_journal::{ProjectId, StageId};
    use aethereal_bloomery_stage::ReadStageSnapshot;

    let temp = TempDir::new("multi-pong");
    let bundle_path = temp.0.join("pong.bloom");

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

    let _exported: ExportBloomOutcome = call_tool(
        &mut harness,
        tools,
        revision,
        "export_bloom",
        &ExportBloom {
            project_dir: Str::empty(),
            output_path: Str::copy_str(&bundle_path.to_string_lossy()),
            wasm_path: None,
            builtin_screen: Some(text!("pong")),
            mode: None,
        },
    )?;

    let first: ImportBloomOutcome = call_tool(
        &mut harness,
        tools,
        revision,
        "import_bloom",
        &ImportBloom { path: Str::copy_str(&bundle_path.to_string_lossy()), activate: true },
    )?;
    let second: ImportBloomOutcome = call_tool(
        &mut harness,
        tools,
        revision,
        "import_bloom",
        &ImportBloom { path: Str::copy_str(&bundle_path.to_string_lossy()), activate: false },
    )?;
    assert_ne!(first.stage, second.stage, "host must assign distinct durable ProjectIds");
    assert_eq!(first.stage, ProjectId::new(100));
    assert_eq!(second.stage, ProjectId::new(101));

    let bus = harness.root::<StageBus>();
    harness.tell(bus, &StageBusCommand::SelectStage(StageId::Project(first.stage)))?;
    harness.tell(bus, &StageBusCommand::TriggerAction { stage: first.stage, action: Str::from_static("playing") })?;
    harness.tell(bus, &StageBusCommand::SetPaused(true))?;
    harness.tell(bus, &StageBusCommand::StepFrames(5))?;
    run(&mut harness, 16);

    let snap_ask = harness.ask(bus, &ReadStageSnapshot)?;
    let Answered::Yes(snap) = harness.answer(snap_ask)? else {
        panic!("StageBus answers ReadStageSnapshot");
    };
    assert!(
        !snap.stages.iter().any(|s| s.id == StageId::Project(ProjectId::new(1))),
        "neither Pong instance may publish under phantom ProjectId(1): {:?}",
        snap.stages
    );
    let state_a = snap.stages.iter().find(|s| s.id == StageId::Project(first.stage)).expect("first Pong present");
    let state_b = snap.stages.iter().find(|s| s.id == StageId::Project(second.stage)).expect("second Pong present");
    assert!(state_a.active);
    assert!(state_a.paused);
    assert!(state_a.tick >= 5, "first Pong stepped 5 frames: {state_a:?}");
    assert!(state_a.actions.iter().any(|a| a.id.as_str() == "playing" && a.active));

    assert!(!state_b.active, "second Pong must remain parked");
    assert!(!state_b.paused, "second Pong must not inherit first Pong's pause");
    assert_eq!(state_b.tick, 0, "second Pong must not step when first Pong steps");
    assert!(state_b.actions.iter().any(|a| a.id.as_str() == "title" && a.active));

    Ok(())
}

mod audio_export_e2e {
    use super::*;
    use aethereal_actor::{Fault, Held, Later, Reply, Service, Services, Tick, Turn, actor, path};
    use aethereal_audio::{
        Audio, AudioAssetStore, AudioExportFormat, AudioSettings, AudioSink, BounceAudio, BounceAudioOutcome,
        LoadScore, Mp3Bitrate, Score, ScoreNote, ScoreTrack, TempoPoint, TrackId,
    };
    use aethereal_data::{Bound, Plain, to_bytes};
    use aethereal_substrate::harness::{Harness, Steps, Unheard, desk};
    use aethereal_substrate::{Bootstrap, Bootstrapping, Host, Inline, Serves, Unbuilt};
    use aethereal_window::{FileFilter, FilePicker, FileSaved, SaveFile, SavedFile, ScriptedFilePicker};
    use std::cell::RefCell;
    use std::collections::VecDeque;
    use std::mem;

    #[derive(Default)]
    struct ExportDeskState {
        sink: RefCell<Option<AudioSink>>,
        services: RefCell<Services>,
    }

    desk!(
        /// Headless desk hosting [`Audio`] and [`AudioExportScreen`] with a scripted [`FilePicker`].
        struct ExportDesk(ExportDeskState);
    );

    impl Serves<AudioSink> for ExportDesk {
        #[allow(clippy::mut_mut, reason = "Desk::Hosting is &mut ExportDeskState")]
        fn serve(hosting: &mut &mut ExportDeskState, sink: AudioSink) {
            *hosting.sink.borrow_mut() = Some(sink);
        }
    }

    impl Serves<Service<dyn AudioAssetStore>> for ExportDesk {
        #[allow(clippy::mut_mut, reason = "Desk::Hosting is &mut ExportDeskState")]
        fn serve(hosting: &mut &mut ExportDeskState, service: Service<dyn AudioAssetStore>) {
            let mut guard = hosting.services.borrow_mut();
            let next = service.added_to(mem::take(&mut *guard));
            *guard = next;
        }
    }

    /// Context tag while bouncing audio off the [`Audio`] root.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
    #[kind(name = "bloomery.test.export_bouncing")]
    struct ExportBouncing;

    /// Context tag while saving a bounced audio blob via [`SaveFile`].
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
    #[kind(name = "bloomery.test.export_saving")]
    struct ExportSaving;

    /// Request asking [`AudioExportScreen`] to bounce a score to MP3 and export it via user-consented [`SaveFile`].
    #[derive(Debug, Clone, PartialEq, Eq, Plain)]
    #[kind(name = "bloomery.test.export_mp3")]
    struct ExportMp3 {
        default_name: Str,
    }

    /// Minimal Standard-tier screen actor depending only on [`Audio`] and running [`SaveFile`] without `aether.files`.
    #[derive(Bound)]
    #[kind(name = "bloomery.test.audio_export_screen")]
    struct AudioExportScreen {
        pending: VecDeque<Held<SavedFile>>,
        default_name: Str,
    }

    #[actor(depends(Audio))]
    impl AudioExportScreen {
        fn begin(_: ExportBouncing) -> Result<Self, Fault> {
            Ok(Self { pending: VecDeque::new(), default_name: text!("") })
        }

        #[request]
        fn export_mp3(&mut self, request: ExportMp3, turn: &mut Turn<'_, Self>) -> Result<Reply<SavedFile>, Fault> {
            self.default_name = request.default_name;
            let bounce = BounceAudio {
                start_beat_micros: 0,
                end_beat_micros: 500_000,
                sample_rate_hertz: 48_000,
                tail_millis: 100,
                format: AudioExportFormat::Mp3 { bitrate: Mp3Bitrate::Kilobits320 },
                tracks: Vec::new(),
            };
            turn.to(path::<Audio>(())).ask(&bounce, &ExportBouncing)?;
            let (held, later): (Held<SavedFile>, Later<SavedFile>) = turn.hold();
            self.pending.push_back(held);

            Ok(Reply::Later(later))
        }

        #[answer]
        fn bounced(
            &mut self,
            (answered, _): (Answered<BounceAudioOutcome>, ExportBouncing),
            turn: &mut Turn<'_, Self>,
        ) -> Result<(), Fault> {
            match answered {
                Answered::Yes(BounceAudioOutcome::Bounced(audio)) => {
                    let save = SaveFile {
                        title: text!("Export MP3"),
                        filters: vec![FileFilter { name: text!("MP3 Audio"), extensions: vec![text!("mp3")] }],
                        default_name: self.default_name.clone(),
                        default_directory: text!(""),
                        contents: audio.bytes,
                    };
                    turn.run(&save, &ExportSaving)?;
                }
                Answered::Yes(BounceAudioOutcome::Refused(_)) | Answered::No(_) => {
                    if let Some(held) = self.pending.pop_front() {
                        let failed = SavedFile::Failed { message: text!("audio bounce failed") };
                        turn.answer(held, &failed)?;
                    }
                }
            }

            Ok(())
        }

        #[answer]
        fn saved(
            &mut self,
            (answered, _): (Answered<SavedFile>, ExportSaving),
            turn: &mut Turn<'_, Self>,
        ) -> Result<(), Fault> {
            let (Some(held), Answered::Yes(saved)) = (self.pending.pop_front(), answered) else {
                return Ok(());
            };
            turn.answer(held, &saved)?;

            Ok(())
        }
    }

    impl Bootstrap<ExportDesk> for AudioExportScreen {
        const SECTION: &'static str = "audio_export_screen";
        type Settings = ();
        type Needs = ();
        type Provides = ();

        async fn bootstrap((): (), (): (), cx: &mut Bootstrapping<'_, ExportDesk, Self>) -> Result<(), Unbuilt> {
            cx.begin(&(), ExportBouncing)?;

            Ok(())
        }
    }

    #[test]
    fn bounce_audio_to_save_file_exports_mp3_without_files_capability() -> Result<(), Unheard> {
        // Catches broken BounceAudio -> SaveFile blob handoff when exporting without elevated `aether.files`.
        let picker = Arc::new(ScriptedFilePicker::with_save_answers([FileSaved::Saved {
            path: String::from("/tmp/etude.mp3"),
            bytes_written: 1_024,
        }]));

        let program = ExportDesk::program()
            .with_cycle::<(Tick,)>()
            .root_with::<Audio>(AudioSettings::default())
            .root::<AudioExportScreen>();
        let mut harness = Harness::of(program)?;
        let services = Services::none().with::<dyn FilePicker>(Arc::clone(&picker) as Arc<dyn FilePicker>);
        Steps::engine(harness.host()).set_jobs(Arc::new(Inline::new(Arc::new(services))));

        let audio = harness.root::<Audio>();
        let screen = harness.root::<AudioExportScreen>();
        let score = Score {
            tempo_map: vec![TempoPoint { beat_micros: 0, beats_per_minute: 120.0 }],
            tracks: vec![ScoreTrack {
                track: TrackId::new(1),
                notes: vec![ScoreNote {
                    start_beat_micros: 0,
                    duration_beat_micros: 500_000,
                    pitch_midi: 60,
                    velocity: 0.85,
                }],
                pedals: Vec::new(),
            }],
        };
        let score_blob = harness.put(to_bytes(&score)?)?;
        harness.tell(audio, &LoadScore { score: score_blob })?;
        harness.settle();

        let asked = harness.ask(screen, &ExportMp3 { default_name: text!("etude.mp3") })?;
        let outcome = harness.answer(asked)?;
        assert_eq!(outcome, Answered::Yes(SavedFile::Saved { path: text!("/tmp/etude.mp3"), bytes_written: 1_024 }));

        let saves = picker.recorded_saves();
        assert_eq!(saves.len(), 1);
        assert_eq!(saves[0].metadata.default_name, text!("etude.mp3"));
        assert!(saves[0].contents.len() > 1_024, "exported MP3 bytes must contain valid frames");
        assert_eq!(saves[0].contents[0], 0xFF);
        assert_eq!(saves[0].contents[1] & 0xFE, 0xFA);

        Ok(())
    }
}
