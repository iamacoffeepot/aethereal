//! End-to-end tests for `.bloom` CLI routing, real compiled guest inspection (`Pong::WASM`), and live runtime
//! `inspect_bloom` / `import_bloom` / `export_bloom` execution against `Library`, `CorkBoard`, `Journal`, and `StageBus`.

#![allow(clippy::disallowed_methods, reason = "bundle tests write temporary .bloom files outside actor turns")]

use super::cli::{CliAction, dispatch};
use super::{BundleTools, ExportBloom, ExportBloomOutcome, ImportBloom, ImportBloomOutcome, InspectBloom};
use crate::StageBus;
use crate::runtime::tests::booting::MemoryCode;
use crate::tests::{Bench, run};
use aethereal_actor::{ActorRef, Answered, Prepare, Render, Services, Tick};
use aethereal_bloomery_bundle::fs::{BLOOM_TOML_NAME, render_bloom_toml};
use aethereal_bloomery_bundle::{
    BloomBundle, BloomEntry, BloomInspection, BloomLayer, BloomManifest, BloomVersion, BundleMode,
    CURRENT_FORMAT_VERSION, inspect_bloom,
};
use aethereal_bloomery_journal::memory::Memory;
use aethereal_bloomery_journal::{Journal, Vault};
use aethereal_bloomery_tree::TreePath;
use aethereal_bloomery_tree::archive::{ArchiveEntry, TreeArchive};
use aethereal_chassis_headless::guest::Runtime;
use aethereal_data::{Budget, KindName, Plain, Str, from_bytes, text, to_bytes};
use aethereal_files::{Files, Storage};
use aethereal_library::Library;
use aethereal_render::Renderer;
use aethereal_substrate::harness::{Harness, Steps, Unheard};
use aethereal_substrate::{EngineSettings, Host, Inline, InlineBlocking};
use aethereal_tools::{CallTool, Called, Caller, ListTools, Toolbox, Tools};
use aethereal_ui::CorkBoard;
use aethereal_window::Windows;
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
