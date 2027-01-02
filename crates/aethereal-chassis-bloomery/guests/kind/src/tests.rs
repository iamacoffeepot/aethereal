//! Read-only `[Tree | Code | JSON]` projection, color swatch detection, Rust schema formatting,
//! pretty JSON rendering, 4-theme headless layout invariants, live `OpenReason::BranchUpdated` reload,
//! and `bloomery.stages` custom-section tests for [`KindViewer`].

use crate::KindViewer;
use crate::model::{
    EnvelopeDocument, RowExpansion, SwatchFill, TypeCategory, detect_color_swatch, format_json_lines,
    format_rust_schema, project_rows, tokenize_rust_lines,
};
use crate::viewer::ViewMode;
use aethereal_acp::Acp;
use aethereal_actor::{ActorRef, Answered, Beginning, Fault, Prepare, Render, Services, Tick, actor};
use aethereal_bloomery_acp::{AcpSessions, AcpSessionsSettings};
use aethereal_bloomery_journal::{Journal, JournalSettings, Vault, memory::Memory};
use aethereal_bloomery_program::{Driver, DriverSettings};
use aethereal_bloomery_reactor::{ReactorSettings, Reactors};
use aethereal_bloomery_stage::{
    OpenReason, OpenTarget, ProbePin, ReviewQueue, StageBus, StageControl, StandaloneViewers, ViewerTargetKind,
};
use aethereal_data::{
    Bound, Digest, FilePath, Kind, KindHead, KindId, Migrate, Plain, SchemaNodes, Str, text, to_envelope_bytes,
};
use aethereal_files::{
    Assets, FileWritten, Files, FilesConfig, MemoryFile, MemoryMount, MemoryMountConfig, Mount, MountCapabilities,
    RegisterMount, Save, WriteFile, Writes,
};
use aethereal_ichor_asset::Materials;
use aethereal_ichor_render::{Likeness, Material, Medium};
use aethereal_lattice::palette::{Opacity, Palette, Theme};
use aethereal_library::Library;
use aethereal_math::Vec2;
use aethereal_math::Vec3;
use aethereal_mcp::Mcp;
use aethereal_process::{Processes, ProcessesSettings};
use aethereal_render::frame::Frame;
use aethereal_render::shape::ColourFormat;
use aethereal_render::stats::FrameBudget;
use aethereal_render::surface::{Front, WindowFormat};
use aethereal_render::text::Colour;
use aethereal_render::{Gpu, Renderer, RendererConfig};
use aethereal_substrate::harness::{Harness, Steps, Unheard, desk};
use aethereal_substrate::{Bootstrap, Bootstrapping, EngineSettings, Host, Inline, InlineBlocking, Unbuilt};
use aethereal_tools::Tools;
use aethereal_ui::{
    PinConfig, PinMode, PinName, SandboxAction, SandboxInput, SandboxInputApplied, ScreenInspected, Screens, Viewport,
    assert_no_layout_shift, assert_screen_clean,
};
use aethereal_window::{InitialWindows, Mode, Opening, Surface as WinSurface, WindowFeed, WindowId, Windows};
use core::any::Any;
use core::time::Duration;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

const WIDTH: u32 = 1040;
const HEIGHT: u32 = 760;

fn sample_materials() -> Materials {
    Materials(vec![
        Material {
            medium: Medium::Cloth,
            roughness: 0.75,
            cover: 1.0,
            base: Vec3::new(0.2, 0.5, 0.8),
            granulation: 0.4,
            emission: Vec3::new(0.0, 0.1, 0.2),
            rim: 0.15,
            sway_meters: 0.05,
        },
        Material {
            medium: Medium::Brass,
            roughness: 0.28,
            cover: 1.0,
            base: Vec3::new(0.82, 0.67, 0.35),
            granulation: 0.15,
            emission: Vec3::new(0.0, 0.0, 0.0),
            rim: 0.78,
            sway_meters: 0.0,
        },
    ])
}

#[derive(Debug, Clone, PartialEq, Plain, Migrate)]
#[kind(name = "bloomery.kind.test.rgb_u8")]
struct RgbBytes {
    r: u8,
    g: u8,
    b: u8,
}

#[derive(Debug, Clone, PartialEq, Plain, Migrate)]
#[kind(name = "bloomery.kind.test.rgba_f32")]
struct RgbaFloat {
    r: f32,
    g: f32,
    b: f32,
    a: f32,
}

#[derive(Debug, Clone, PartialEq, Plain, Migrate)]
#[kind(name = "bloomery.kind.test.tuple_pair")]
struct TuplePair(f32, u32);

#[derive(Debug, Clone, PartialEq, Plain, Migrate)]
#[kind(name = "bloomery.kind.test.sample_mode")]
enum SampleMode {
    Idle,
    Linear(f32),
    Range { min: i32, max: i32 },
}

#[derive(Debug, Clone, PartialEq, Plain, Migrate)]
#[kind(name = "bloomery.kind.test.rich_asset")]
struct RichAsset {
    name: Str,
    enabled: bool,
    digest: Digest,
    position: Vec3,
    tint: Colour,
    accent: RgbaFloat,
    swatch_bytes: RgbBytes,
    pair: TuplePair,
    tags: Vec<Str>,
    note: Option<u32>,
    scores: BTreeMap<Str, i32>,
    mode: SampleMode,
}

fn sample_rich_asset() -> RichAsset {
    RichAsset {
        name: text!("atelier"),
        enabled: true,
        digest: Digest::of(b"kind-viewer-sample"),
        position: Vec3::new(1.25, 2.5, 3.75),
        tint: Colour { red: 0.89, green: 0.56, blue: 0.52, alpha: 1.0 },
        accent: RgbaFloat { r: 0.25, g: 0.5, b: 0.75, a: 0.9 },
        swatch_bytes: RgbBytes { r: 64, g: 128, b: 192 },
        pair: TuplePair(0.5, 12),
        tags: vec![text!("warm"), text!("paper")],
        note: Some(42),
        scores: BTreeMap::from([(text!("alpha"), 10), (text!("beta"), 20)]),
        mode: SampleMode::Range { min: -4, max: 16 },
    }
}

#[test]
fn tree_projection_aligns_fields_detects_real_color_structs_and_filters() {
    // Catches false-positive color swatches on plain `Vec3` fields, missed swatches on real color structs (`Colour`,
    // `RgbaFloat`, `RgbBytes`), broken collapse/expand state, or broken case-insensitive filter matching.
    let bytes = to_envelope_bytes(&sample_rich_asset()).expect("encode RichAsset");
    let doc = EnvelopeDocument::from_envelope_bytes(&bytes).expect("decode RichAsset");
    assert_eq!(doc.root_name, text!("RichAsset"));

    let full = project_rows(&doc, &BTreeSet::new(), "");
    assert!(!full.all_collapse_keys.is_empty(), "RichAsset must expose expandable containers");

    let pos_row = full.rows.iter().find(|r| r.name.as_str() == "position").expect("position row");
    assert_eq!(pos_row.swatch, SwatchFill::Empty, "Vec3 (x, y, z) must NEVER receive a color swatch");
    assert_eq!(pos_row.value.as_str(), "(1.25, 2.50, 3.75)");
    assert_eq!(pos_row.type_category, TypeCategory::Container);

    let tint_row = full.rows.iter().find(|r| r.name.as_str() == "tint").expect("tint row");
    assert!(tint_row.has_swatch(), "aethereal_render::text::Colour must display an inline color swatch");
    assert!(
        tint_row.value.as_str().contains("rgba(0.89, 0.56, 0.52, 1.00)"),
        "unexpected tint readout: {}",
        tint_row.value
    );

    let accent_row = full.rows.iter().find(|r| r.name.as_str() == "accent").expect("accent row");
    assert!(accent_row.has_swatch(), "RgbaFloat (r, g, b, a) must display an inline color swatch");
    assert!(accent_row.value.as_str().starts_with("#4080bf"), "unexpected accent hex: {}", accent_row.value);

    let bytes_row = full.rows.iter().find(|r| r.name.as_str() == "swatch_bytes").expect("swatch_bytes row");
    assert!(bytes_row.has_swatch(), "RgbBytes (r, g, b u8) must display an inline color swatch");
    assert_eq!(bytes_row.value.as_str(), "#4080c0  rgb(64, 128, 192)");

    let digest_row = full.rows.iter().find(|r| r.name.as_str() == "digest").expect("digest row");
    assert_eq!(digest_row.type_category, TypeCategory::Primitive);

    let mode_row = full.rows.iter().find(|r| r.name.as_str() == "mode").expect("mode row");
    assert_eq!(mode_row.type_category, TypeCategory::Enum);
    assert!(mode_row.is_expandable(), "enum with named payload must be expandable");
    let mode_key = mode_row.collapse_key().expect("mode collapse key");

    // Collapsing `mode` hides its nested `min` / `max` rows cleanly.
    let collapsed_set = BTreeSet::from([mode_key]);
    let collapsed_proj = project_rows(&doc, &collapsed_set, "");
    assert!(!collapsed_proj.rows.iter().any(|r| r.name.as_str() == "min"));
    assert!(
        collapsed_proj
            .rows
            .iter()
            .any(|r| r.name.as_str() == "mode" && r.expansion == RowExpansion::Collapsed { key: mode_key })
    );

    // Filtering still discovers nested `min` even while `mode` is collapsed!
    let filtered = project_rows(&doc, &collapsed_set, "MIN");
    assert!(filtered.rows.iter().any(|r| r.name.as_str() == "min" && r.value.as_str() == "-4"));

    // Verify `detect_color_swatch` returns None on `Materials` Vec3 base/emission fields.
    let mat_bytes = to_envelope_bytes(&sample_materials()).expect("encode Materials");
    let mat_doc = EnvelopeDocument::from_envelope_bytes(&mat_bytes).expect("decode Materials");
    assert!(detect_color_swatch(&mat_doc.root).is_none());
    let mat_proj = project_rows(&mat_doc, &BTreeSet::new(), "");
    let base_row = mat_proj.rows.iter().find(|r| r.name.as_str() == "base").expect("Material.base row");
    assert!(!base_row.has_swatch(), "Material.base is Vec3 and must not guess a color swatch");
    assert_eq!(base_row.value.as_str(), "(0.20, 0.50, 0.80)");
}

#[test]
fn code_view_formats_structs_tuple_structs_enums_links_and_references() {
    // Catches broken Rust schema generation from embedded `SchemaNodes`, missing nested definitions,
    // or lossy syntax line tokenization.
    let bytes = to_envelope_bytes(&sample_rich_asset()).expect("encode RichAsset");
    let doc = EnvelopeDocument::from_envelope_bytes(&bytes).expect("decode RichAsset");
    let code = doc.rust_code.as_str();

    assert!(code.contains("// kind: RichAsset (key 0x"), "missing kind header comment:\n{code}");
    assert!(code.contains("pub struct RichAsset {"), "missing root struct:\n{code}");
    assert!(code.contains("pub position: Vec3,"), "missing Vec3 field:\n{code}");
    assert!(code.contains("pub tags: Vec<Str>,"), "missing Vec<Str> field:\n{code}");
    assert!(code.contains("pub note: Option<u32>,"), "missing Option<u32> field:\n{code}");
    assert!(code.contains("pub scores: BTreeMap<Str, i32>,"), "missing BTreeMap field:\n{code}");
    assert!(code.contains("pub struct TuplePair(pub f32, pub u32);"), "missing tuple struct:\n{code}");
    assert!(code.contains("pub enum SampleMode {"), "missing enum definition:\n{code}");
    assert!(code.contains("    Idle,"), "missing unit variant:\n{code}");
    assert!(code.contains("    Linear(f32),"), "missing tuple variant:\n{code}");
    assert!(code.contains("    Range {"), "missing named variant:\n{code}");

    // Verify Link and Reference schema nodes also format cleanly without panicking.
    let link_schema = SchemaNodes::of(&aethereal_data::Shape::Struct {
        name: "LinkHolder",
        fields: &[
            aethereal_data::Field {
                name: "target",
                shape: aethereal_data::Shape::Link {
                    written: &aethereal_data::Shape::Integer(aethereal_data::Integer::U64),
                    kind: Some(RichAsset::KEY),
                },
            },
            aethereal_data::Field {
                name: "actor",
                shape: aethereal_data::Shape::Reference { written: &aethereal_data::Shape::String, protocol: &[] },
            },
        ],
    });
    assert!(link_schema.count() >= 3);
    let head = KindHead { key: RichAsset::KEY, id: KindId::of::<RichAsset>() };
    let link_code = format_rust_schema(&link_schema, &text!("LinkHolder"), head);
    assert!(link_code.as_str().contains("Link<u64>"), "expected Link<u64> in:\n{link_code}");
    assert!(link_code.as_str().contains("Reference<Str>"), "expected Reference<Str> in:\n{link_code}");

    // Verify line tokenization preserves exact text across all 4 themes.
    for theme in Theme::ALL {
        let palette = Palette::of(theme, Opacity::Solid);
        let lines = tokenize_rust_lines(code, &palette);
        assert_eq!(lines.len(), code.lines().count());
        for (line, expected) in lines.iter().zip(code.lines()) {
            let rejoined: String = line.runs.iter().map(|r| r.text.as_str()).collect();
            if expected.is_empty() {
                assert_eq!(rejoined, " ");
            } else {
                assert_eq!(rejoined, expected, "Rust tokenizer altered text on theme {:?}", theme);
            }
        }
    }
}

#[test]
fn json_view_renders_pretty_multiline_adr0007_json_losslessly() {
    // Catches single-line unformatted JSON or tokenizers dropping characters from `envelope_to_pretty_json`.
    let bytes = to_envelope_bytes(&sample_materials()).expect("encode Materials");
    let doc = EnvelopeDocument::from_envelope_bytes(&bytes).expect("decode Materials");

    let json_text = doc.pretty_json.as_str();
    assert!(json_text.lines().count() > 10, "pretty JSON must be multi-line indented:\n{json_text}");
    assert!(json_text.contains("\"medium\": \"Cloth\""), "missing enum field in JSON:\n{json_text}");
    assert!(json_text.contains("  "), "pretty JSON must include indentation:\n{json_text}");

    let palette = Palette::of(Theme::Lichen, Opacity::Solid);
    let lines = format_json_lines(json_text, &palette);
    assert_eq!(lines.len(), json_text.lines().count());
    for (line, expected) in lines.iter().zip(json_text.lines()) {
        let rejoined: String = line.runs.iter().map(|r| r.text.as_str()).collect();
        assert_eq!(rejoined, expected, "JSON tokenizer must preserve every character verbatim");
    }
}

desk!(
    struct KindDesk(KindKept);
);

#[derive(Default)]
struct KindKept {
    windows: Vec<WindowFeed>,
    ends: Vec<Box<dyn Any>>,
}

impl Bootstrap<KindDesk> for Windows {
    const SECTION: &'static str = "windows";
    type Settings = ();
    type Needs = ();
    type Provides = (InitialWindows,);

    async fn bootstrap(
        (): (),
        (): (),
        cx: &mut Bootstrapping<'_, KindDesk, Self>,
    ) -> Result<(InitialWindows,), Unbuilt> {
        let mut opening = Opening::new(cx.source(), cx.controller());
        let surface = WinSurface { width: WIDTH, height: HEIGHT, scale: 1.0 };
        let window = opening.open(text!("kind-viewer-test"), surface, Mode::Windowed, true);
        let (config, hosting) = opening.config();
        cx.begin(&(), config)?;
        let windows = InitialWindows::found(cx, window.window(), &[])?;
        cx.host().windows.push(window);
        cx.host().ends.push(Box::new(hosting));
        Ok((windows,))
    }
}

impl Bootstrap<KindDesk> for Renderer {
    const SECTION: &'static str = "renderer";
    type Settings = ();
    type Needs = (InitialWindows,);
    type Provides = ();

    async fn bootstrap(
        (): (),
        (windows,): (InitialWindows,),
        cx: &mut Bootstrapping<'_, KindDesk, Self>,
    ) -> Result<(), Unbuilt> {
        let (device, queue) = wgpu::Device::noop(&wgpu::DeviceDescriptor::default());
        let gpu = cx.hand(Gpu::new(device, queue));
        let (front, fronting) = Front::new(FrameBudget::UNTOLD);
        let front = cx.hand(front);
        let (presenting, presents) = cx.controller();
        let (mapping, mapping_requests) = cx.controller();
        let (mapped, mapped_feed) = cx.source();
        let (surfaced, surfaced_feed) = cx.source();
        let drawn = vec![WindowFormat { window: windows.first().id(), format: ColourFormat::Bgra8 }];
        let renderer =
            RendererConfig { gpu, front, presenting, windows: drawn, mapping, mapped, surfaced, roots: Vec::new() };
        cx.begin(&(), renderer)?;
        let ends: [Box<dyn Any>; 5] = [
            Box::new(fronting),
            Box::new(presents),
            Box::new(mapping_requests),
            Box::new(mapped_feed),
            Box::new(surfaced_feed),
        ];
        cx.host().ends.extend(ends);
        Ok(())
    }
}

#[derive(Clone)]
struct MemoryProvided(ActorRef<MemoryMount>);

impl Bootstrap<KindDesk> for MemoryMount {
    const SECTION: &'static str = "memory_mount";
    type Settings = ();
    type Needs = ();
    type Provides = (MemoryProvided,);

    async fn bootstrap(
        (): (),
        (): (),
        cx: &mut Bootstrapping<'_, KindDesk, Self>,
    ) -> Result<(MemoryProvided,), Unbuilt> {
        let materials_bytes = to_envelope_bytes(&sample_materials()).expect("encode Materials");
        let rich_bytes = to_envelope_bytes(&sample_rich_asset()).expect("encode RichAsset");
        let likeness_bytes = to_envelope_bytes(&Likeness::PLAIN).expect("encode Likeness");
        let mat_blob = cx.put_blob(materials_bytes)?;
        let rich_blob = cx.put_blob(rich_bytes)?;
        let like_blob = cx.put_blob(likeness_bytes.clone())?;
        let long_blob = cx.put_blob(likeness_bytes)?;
        let broken_blob = cx.put_blob(b"not-a-valid-envelope".to_vec())?;

        let cfg = MemoryMountConfig::default()
            .holding(MemoryFile {
                mount: Mount::save(),
                path: FilePath::parse("assets/figure/materials.bin").expect("valid path"),
                bytes: mat_blob,
            })
            .holding(MemoryFile {
                mount: Mount::save(),
                path: FilePath::parse("assets/figure/rich.bin").expect("valid path"),
                bytes: rich_blob,
            })
            .holding(MemoryFile {
                mount: Mount::assets(),
                path: FilePath::parse("assets/figure/likeness.bin").expect("valid path"),
                bytes: like_blob,
            })
            .holding(MemoryFile {
                mount: Mount::save(),
                path: FilePath::parse(
                    "branches/very_long_unbreakable_segment_for_overflow_verification_0123456789abcdef0123456789abcdef/likeness.bin",
                )
                .expect("valid long path"),
                bytes: long_blob,
            })
            .holding(MemoryFile {
                mount: Mount::save(),
                path: FilePath::parse("assets/figure/broken.bin").expect("valid path"),
                bytes: broken_blob,
            });
        let actor_ref = cx.begin(&(), cfg)?;
        Ok((MemoryProvided(actor_ref),))
    }
}

impl Bootstrap<KindDesk> for Files {
    const SECTION: &'static str = "files";
    type Settings = ();
    type Needs = (MemoryProvided,);
    type Provides = ();

    async fn bootstrap(
        (): (),
        (MemoryProvided(mount_ref),): (MemoryProvided,),
        cx: &mut Bootstrapping<'_, KindDesk, Self>,
    ) -> Result<(), Unbuilt> {
        let mount = mount_ref.protocol();
        let cfg = FilesConfig::new(vec![
            RegisterMount::of::<Save>(MountCapabilities::WRITTEN, mount),
            RegisterMount::of::<Assets>(MountCapabilities::READ_ONLY, mount),
        ]);
        cx.begin(&(), cfg)?;
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, Plain)]
#[kind(name = "bloomery.kind.test.host_cfg")]
struct KindHostCfg {
    window: WindowId,
}

#[derive(Debug, Clone, Copy, Plain)]
#[kind(name = "bloomery.kind.test.host_err")]
struct KindHostErr;

#[derive(Bound)]
#[kind(name = "bloomery.kind.test.host")]
struct KindTestHost {
    viewer: ActorRef<KindViewer>,
}

#[actor(spawns(KindViewer))]
impl KindTestHost {
    fn begin(cfg: KindHostCfg, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        let viewport = Viewport::window(WIDTH, HEIGHT, 1.0);
        let viewer = turn
            .spawn::<KindViewer>(
                &1_u64,
                PinConfig {
                    name: PinName::new("kind-viewer-test"),
                    frame: Frame::Main(cfg.window),
                    viewport,
                    mode: PinMode::Live,
                },
            )
            .map_err(|_| Fault::bare::<KindHostErr>())?;
        Ok(Self { viewer })
    }
}

impl Bootstrap<KindDesk> for Processes {
    const SECTION: &'static str = "processes";
    type Settings = ProcessesSettings;
    type Needs = ();
    type Provides = ();

    async fn bootstrap(
        settings: ProcessesSettings,
        (): (),
        cx: &mut Bootstrapping<'_, KindDesk, Self>,
    ) -> Result<(), Unbuilt> {
        cx.begin(&(), settings.config())?;
        Ok(())
    }
}

impl Bootstrap<KindDesk> for Driver {
    const SECTION: &'static str = "driver";
    type Settings = DriverSettings;
    type Needs = ();
    type Provides = ();

    async fn bootstrap(
        settings: DriverSettings,
        (): (),
        cx: &mut Bootstrapping<'_, KindDesk, Self>,
    ) -> Result<(), Unbuilt> {
        let config = settings.config().map_err(|unfit| Unbuilt::Failed(Box::new(unfit)))?;
        cx.begin(&(), config)?;
        Ok(())
    }
}

impl Bootstrap<KindDesk> for AcpSessions {
    const SECTION: &'static str = "bloomery_acp";
    type Settings = AcpSessionsSettings;
    type Needs = ();
    type Provides = ();

    async fn bootstrap(
        settings: AcpSessionsSettings,
        (): (),
        cx: &mut Bootstrapping<'_, KindDesk, Self>,
    ) -> Result<(), Unbuilt> {
        cx.begin(&(), settings)?;
        Ok(())
    }
}

impl Bootstrap<KindDesk> for Journal {
    const SECTION: &'static str = "journal";
    type Settings = JournalSettings;
    type Needs = ();
    type Provides = ();

    async fn bootstrap(
        settings: JournalSettings,
        (): (),
        cx: &mut Bootstrapping<'_, KindDesk, Self>,
    ) -> Result<(), Unbuilt> {
        cx.begin(&(), settings.config())?;
        Ok(())
    }
}

impl Bootstrap<KindDesk> for Reactors {
    const SECTION: &'static str = "reactors";
    type Settings = ReactorSettings;
    type Needs = ();
    type Provides = ();

    async fn bootstrap(
        settings: ReactorSettings,
        (): (),
        cx: &mut Bootstrapping<'_, KindDesk, Self>,
    ) -> Result<(), Unbuilt> {
        let config = settings.config().map_err(|unfit| Unbuilt::Failed(Box::new(unfit)))?;
        cx.begin(&(), config)?;
        Ok(())
    }
}

impl Bootstrap<KindDesk> for KindTestHost {
    const SECTION: &'static str = "kind_test_host";
    type Settings = ();
    type Needs = (InitialWindows,);
    type Provides = ();

    async fn bootstrap(
        (): (),
        (windows,): (InitialWindows,),
        cx: &mut Bootstrapping<'_, KindDesk, Self>,
    ) -> Result<(), Unbuilt> {
        cx.begin(&(), KindHostCfg { window: windows.first().id() })?;
        Ok(())
    }
}

fn build_harness() -> Result<Harness<KindDesk>, Unheard> {
    let settings = EngineSettings { blob_bytes: 1 << 24, ..Default::default() };
    let program = KindDesk::program()
        .with_cycle::<(Tick, Prepare, Render)>()
        .with_engine(settings)
        .root::<Windows>()
        .root::<Renderer>()
        .root::<MemoryMount>()
        .root::<Files>()
        .root::<Library>()
        .root::<Journal>()
        .root::<Driver>()
        .root::<Reactors>()
        .root::<Tools>()
        .root::<Processes>()
        .root::<Acp>()
        .root::<Mcp>()
        .root::<AcpSessions>()
        .root::<StageBus>()
        .root::<ReviewQueue>()
        .root::<Screens<()>>()
        .root_by_default::<StandaloneViewers<()>>()
        .root::<KindTestHost>();
    let built = program.build().map_err(|err| Unheard::Program(err.to_string()))?;
    let mut harness = Harness::over(built)?;
    let services = Services::none().with::<dyn Vault>(Arc::new(Memory::default()));
    Steps::engine(harness.host()).set_jobs(Arc::new(Inline::new(Arc::new(services))));
    Steps::engine(harness.host()).set_blocking(Arc::new(InlineBlocking));
    pump(&mut harness);
    Ok(harness)
}

fn pump(harness: &mut Harness<KindDesk>) {
    harness.settle();
    for _ in 0..4 {
        harness.advance(Duration::from_millis(16));
        harness.settle();
    }
}

fn find_named_center(inspected: &ScreenInspected, name: &str) -> (Str, Vec2) {
    let suffix = format!("/{name}");
    let node = inspected
        .nodes
        .iter()
        .find(|node| {
            node.name.as_ref().is_some_and(|n| n.as_str() == name)
                || node.path.as_str() == name
                || node.path.as_str().ends_with(suffix.as_str())
        })
        .unwrap_or_else(|| panic!("expected named node `{name}` in inspected screen"));
    let center = Vec2::new((node.rect.min.x + node.rect.max.x) * 0.5, (node.rect.min.y + node.rect.max.y) * 0.5);
    (node.path.clone(), center)
}

fn find_text_center(inspected: &ScreenInspected, label: &str) -> Vec2 {
    let node = inspected
        .nodes
        .iter()
        .find(|node| node.text.as_str() == label)
        .unwrap_or_else(|| panic!("expected text node `{label}` in inspected screen"));
    Vec2::new((node.rect.min.x + node.rect.max.x) * 0.5, (node.rect.min.y + node.rect.max.y) * 0.5)
}

fn click_at(
    harness: &mut Harness<KindDesk>,
    viewer: ActorRef<KindViewer>,
    at: Vec2,
) -> Result<SandboxInputApplied, Unheard> {
    let asked = harness.ask(viewer, &SandboxInput { action: SandboxAction::ClickAt { at } })?;
    let Answered::Yes(applied) = harness.answer(asked)? else {
        panic!("SandboxInput did not answer");
    };
    pump(harness);
    Ok(applied)
}

#[test]
fn headless_four_theme_invariants_across_tree_code_json_and_error_states() -> Result<(), Unheard> {
    // Catches layout overflow, clipping, overlap, or button shift across all 4 themes (`Lichen`, `Slate`, `Stone`,
    // `Bloom`) in `Tree`, `Code`, and `JSON` modes, as well as empty, long-path, and corrupt-file states.
    let mut harness = build_harness()?;
    let host = harness.root::<KindTestHost>();
    let viewer = harness.state(host)?.viewer;

    // 0. Empty state is layout-clean.
    let _ = assert_screen_clean(harness.state(viewer)?.screen());

    // 1. Open `rich.bin` containing color swatches, Vec3, collections, and enums.
    harness.tell(
        viewer,
        &OpenTarget {
            mount: Mount::save(),
            path: FilePath::parse("assets/figure/rich.bin").expect("valid path"),
            kind: ViewerTargetKind::File,
            reason: OpenReason::Initial,
            saved_state: None,
        },
    )?;
    pump(&mut harness);

    let initial_screen = assert_screen_clean(harness.state(viewer)?.screen());
    assert!(initial_screen.nodes.iter().any(|n| n.text.as_str() == "FIELD"));
    assert!(initial_screen.nodes.iter().any(|n| n.text.as_str() == "TYPE"));
    assert!(initial_screen.nodes.iter().any(|n| n.text.as_str() == "VALUE"));
    assert!(
        !initial_screen.nodes.iter().any(|n| n.text.as_str() == "Save" || n.text.as_str() == "Revert"),
        "read-only KindViewer must not render editing buttons"
    );

    // Verify TYPE column aligns vertically across depth-0 (`Vec3`) and depth-1 (`i32` inside `mode`) rows!
    let type_header_x =
        initial_screen.nodes.iter().find(|n| n.text.as_str() == "TYPE").expect("TYPE column header").rect.min.x;
    let vec3_badge_x =
        initial_screen.nodes.iter().find(|n| n.text.as_str() == "Vec3").expect("depth-0 Vec3 badge").rect.min.x;
    let nested_i32_x =
        initial_screen.nodes.iter().find(|n| n.text.as_str() == "i32").expect("depth-1 i32 badge").rect.min.x;
    assert!(
        (vec3_badge_x - nested_i32_x).abs() < 1.0,
        "TYPE column must stay vertically aligned regardless of tree depth: depth0={vec3_badge_x}, depth1={nested_i32_x}"
    );
    assert!(
        (vec3_badge_x - type_header_x).abs() <= 10.0,
        "TYPE badges must align with TYPE header column: header={type_header_x}, badge={vec3_badge_x}"
    );

    // 2. Collapse & Expand All must keep buttons fixed with zero layout shift.
    let (expand_path, expand_center) = find_named_center(&initial_screen, "expand_all_btn");
    let (collapse_path, collapse_center) = find_named_center(&initial_screen, "collapse_all_btn");
    let _ = click_at(&mut harness, viewer, collapse_center)?;
    let collapsed_screen = assert_screen_clean(harness.state(viewer)?.screen());
    assert!(harness.state(viewer)?.collapsed_count() > 0, "Collapse button must collapse containers");
    assert_no_layout_shift(&initial_screen, &collapsed_screen, &[expand_path.as_str(), collapse_path.as_str()]);

    let _ = click_at(&mut harness, viewer, expand_center)?;
    let expanded_screen = assert_screen_clean(harness.state(viewer)?.screen());
    assert_eq!(harness.state(viewer)?.collapsed_count(), 0, "Expand All must expand every container");
    assert_no_layout_shift(&collapsed_screen, &expanded_screen, &[expand_path.as_str(), collapse_path.as_str()]);

    // 3. Verify all 4 themes across Tree, Code, and JSON tabs.
    for theme in Theme::ALL {
        harness.tell(viewer, &theme)?;
        pump(&mut harness);

        let tree_screen = assert_screen_clean(harness.state(viewer)?.screen());
        let code_center = find_text_center(&tree_screen, "Code");
        let _ = click_at(&mut harness, viewer, code_center)?;
        assert_eq!(harness.state(viewer)?.view_mode(), ViewMode::Code);
        let code_screen = assert_screen_clean(harness.state(viewer)?.screen());

        let json_center = find_text_center(&code_screen, "JSON");
        let _ = click_at(&mut harness, viewer, json_center)?;
        assert_eq!(harness.state(viewer)?.view_mode(), ViewMode::Json);
        let json_screen = assert_screen_clean(harness.state(viewer)?.screen());

        let tree_center = find_text_center(&json_screen, "Tree");
        let _ = click_at(&mut harness, viewer, tree_center)?;
        assert_eq!(harness.state(viewer)?.view_mode(), ViewMode::Tree);
        let _ = assert_screen_clean(harness.state(viewer)?.screen());
    }

    // 4. Long unbreakable path & StageControl::SetThemeDark toggle remain layout-clean.
    harness.tell(viewer, &StageControl::SetThemeDark(false))?;
    harness.tell(
        viewer,
        &OpenTarget {
            mount: Mount::save(),
            path: FilePath::parse(
                "branches/very_long_unbreakable_segment_for_overflow_verification_0123456789abcdef0123456789abcdef/likeness.bin",
            )
            .expect("valid long path"),
            kind: ViewerTargetKind::File,
            reason: OpenReason::Initial,
            saved_state: None,
        },
    )?;
    pump(&mut harness);
    let _ = assert_screen_clean(harness.state(viewer)?.screen());

    // 5. Corrupt non-Envelope file surfaces calm error card cleanly.
    harness.tell(
        viewer,
        &OpenTarget {
            mount: Mount::save(),
            path: FilePath::parse("assets/figure/broken.bin").expect("valid path"),
            kind: ViewerTargetKind::File,
            reason: OpenReason::Initial,
            saved_state: None,
        },
    )?;
    pump(&mut harness);
    let broken_screen = assert_screen_clean(harness.state(viewer)?.screen());
    assert!(broken_screen.nodes.iter().any(|n| n.text.as_str() == "Cannot inspect Envelope"));

    Ok(())
}

#[test]
fn branch_updated_live_reload_preserves_active_tab_filter_and_collapsed_state() -> Result<(), Unheard> {
    // Catches `OpenReason::BranchUpdated` resetting the user's active `[Tree | Code | JSON]` tab, filter query,
    // or collapsed container paths when a commit updates the viewed file in place.
    let mut harness = build_harness()?;
    let host = harness.root::<KindTestHost>();
    let viewer = harness.state(host)?.viewer;
    let save_mount = harness.root::<Files>();
    let files = save_mount;
    let path = FilePath::parse("assets/figure/materials.bin").expect("valid path");

    harness.tell(
        viewer,
        &OpenTarget {
            mount: Mount::save(),
            path: path.clone(),
            kind: ViewerTargetKind::File,
            reason: OpenReason::Initial,
            saved_state: None,
        },
    )?;
    pump(&mut harness);

    // Collapse containers, switch to Code tab, and type a filter query first.
    let loaded = assert_screen_clean(harness.state(viewer)?.screen());
    let (_, collapse_center) = find_named_center(&loaded, "collapse_all_btn");
    let _ = click_at(&mut harness, viewer, collapse_center)?;
    let collapsed_before = harness.state(viewer)?.collapsed_count();
    assert!(collapsed_before > 0);

    let (_, filter_center) = find_named_center(&assert_screen_clean(harness.state(viewer)?.screen()), "filter_input");
    let _ = click_at(&mut harness, viewer, filter_center)?;
    let type_ask = harness.ask(viewer, &SandboxInput { action: SandboxAction::TypeText { text: text!("rough") } })?;
    let _ = harness.answer(type_ask)?;
    pump(&mut harness);
    assert_eq!(harness.state(viewer)?.filter_query(), "rough");

    let code_center = find_text_center(&assert_screen_clean(harness.state(viewer)?.screen()), "Code");
    let _ = click_at(&mut harness, viewer, code_center)?;
    assert_eq!(harness.state(viewer)?.view_mode(), ViewMode::Code);

    // Replace the file contents on the mount and deliver `OpenReason::BranchUpdated`.
    let updated_materials = Materials(vec![Material {
        medium: Medium::Glass,
        roughness: 0.12,
        cover: 0.9,
        base: Vec3::new(0.9, 0.8, 0.5),
        granulation: 0.05,
        emission: Vec3::new(1.0, 0.5, 0.2),
        rim: 0.6,
        sway_meters: 0.0,
    }]);
    let updated_bytes = to_envelope_bytes(&updated_materials).expect("encode updated Materials");
    let updated_blob = Steps::engine(harness.host()).put_blob(updated_bytes).expect("put updated blob");
    let write_ask = harness
        .ask(files, &WriteFile { mount: Mount::save(), path: path.clone(), bytes: updated_blob, how: Writes::Whole })?;
    pump(&mut harness);
    assert_eq!(harness.answer(write_ask)?, Answered::Yes(FileWritten::Written));
    harness.tell(
        viewer,
        &OpenTarget {
            mount: Mount::save(),
            path,
            kind: ViewerTargetKind::File,
            reason: OpenReason::BranchUpdated,
            saved_state: None,
        },
    )?;
    pump(&mut harness);

    assert_eq!(harness.state(viewer)?.view_mode(), ViewMode::Code, "BranchUpdated must preserve active Code tab");
    assert_eq!(harness.state(viewer)?.filter_query(), "rough", "BranchUpdated must preserve filter query");
    assert_eq!(
        harness.state(viewer)?.collapsed_count(),
        collapsed_before,
        "BranchUpdated must preserve collapsed container paths"
    );
    let reloaded_json = harness.state(viewer)?.document().expect("reloaded doc").pretty_json.as_str();
    assert!(reloaded_json.contains("\"Glass\""), "BranchUpdated must reload updated Envelope bytes");

    // Verify `ProbePin` reports decoded kind metadata accurately.
    let probe_ask = harness.ask(viewer, &ProbePin { point: Vec2::new(20.0, 20.0) })?;
    pump(&mut harness);
    let Answered::Yes(reply) = harness.answer(probe_ask)? else {
        panic!("ProbePin must answer");
    };
    let ctx = reply.context.expect("ProbePin returns semantic PinContext");
    assert!(ctx.fields.iter().any(|(k, v)| k.as_str() == "kind" && v.as_str() == "Materials"));
    assert!(ctx.fields.iter().any(|(k, v)| k.as_str() == "mode" && v.as_str() == "Code"));

    Ok(())
}

#[cfg(feature = "bundled")]
#[test]
fn bundled_kind_wasm_embeds_kind_viewer_with_any_envelope_input() {
    // Catches `KindViewer` missing from `bloomery.stages`, declaring the wrong `StageInputKind`, or leaking playback.
    use aethereal_bloomery_stage::{StageInputKind, read_stage_manifest};

    let wasm = crate::wasm();
    assert!(!wasm.is_empty(), "bundled KindViewer wasm must be non-empty");

    let manifest = read_stage_manifest(wasm).expect("bloomery.stages manifest must decode cleanly");
    assert_eq!(manifest.stages.len(), 1);
    assert_eq!(manifest.stages[0].actor_kind, KindViewer::NAME);
    assert_eq!(manifest.stages[0].label.as_str(), "Kind");
    assert_eq!(manifest.stages[0].input, StageInputKind::AnyEnvelope);
    assert!(manifest.stages[0].supports_probe_pin);
    assert!(!manifest.stages[0].supports_playback);
}
