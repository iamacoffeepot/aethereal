//! Schema-driven Envelope editing, real Ichor asset round-trips, headless `Screen::inspect` layout verification,
//! live `Files::WriteFile` persistence, and `bloomery.stages` custom-section tests for [`KindViewer`].

use crate::KindViewer;
use crate::model::{EnvelopeDocument, NodePath, PathStep, RowKind, project_rows};
use aethereal_actor::{ActorRef, Answered, Beginning, Fault, Prepare, Render, Services, Tick, actor};
use aethereal_bloomery_stage::{OpenReason, OpenTarget, StageBus, StageControl, ViewerTargetKind};
use aethereal_data::{
    Bound, Budget, Digest, FilePath, Migrate, Plain, Str, from_envelope_bytes, text, to_envelope_bytes,
};
use aethereal_files::{
    Assets, FileRead, Files, FilesConfig, MemoryFile, MemoryMount, MemoryMountConfig, Mount, MountCapabilities,
    ReadFile, RegisterMount, Save,
};
use aethereal_ichor_asset::Materials;
use aethereal_ichor_render::{Likeness, Material, Medium};
use aethereal_ichor_sdf::{
    Bone, BoneId, Form, MaterialId, NodeId, Paint, Parent, RigidPose, SdfNode, Shape, Skeleton, Solid,
};
use aethereal_math::{Vec2, Vec3};
use aethereal_render::frame::Frame;
use aethereal_render::shape::ColourFormat;
use aethereal_render::stats::FrameBudget;
use aethereal_render::surface::{Front, WindowFormat};
use aethereal_render::{Gpu, Renderer, RendererConfig};
use aethereal_substrate::harness::{Harness, Steps, Unheard, desk};
use aethereal_substrate::{Bootstrap, Bootstrapping, EngineSettings, Host, Inline, InlineBlocking, Unbuilt};
use aethereal_ui::{
    PinConfig, PinName, SandboxAction, SandboxInput, SandboxInputApplied, ScreenInspected, Viewport,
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
    Materials(vec![Material {
        medium: Medium::Cloth,
        roughness: 0.75,
        cover: 0.25,
        base: Vec3::new(0.2, 0.5, 0.8),
        granulation: 0.4,
        emission: Vec3::new(0.0, 0.1, 0.2),
        rim: 0.15,
        sway_meters: 0.05,
    }])
}

fn sample_form() -> Form {
    let shape = Shape::RoundCone {
        from: Vec3::new(0.0, 0.1, 0.0),
        to: Vec3::new(0.0, 0.6, 0.0),
        from_radius_meters: 0.25,
        to_radius_meters: 0.2,
    };
    let paint = Paint { material: MaterialId(0), pigment: [12, 34, 56, 255], ink: 0.5 };
    Form {
        skeleton: Skeleton {
            bones: vec![Bone { name: text!("root"), parent: Parent::Root, rest: RigidPose::IDENTITY }],
        },
        materials: 1,
        nodes: vec![SdfNode::Shape { shape, paint, bone: BoneId(0) }],
        solids: vec![Solid::new(NodeId(0))],
        ribbons: Vec::new(),
        expressions: Vec::new(),
        glows: Vec::new(),
    }
}

#[derive(Debug, Clone, PartialEq, Plain, Migrate)]
#[kind(name = "bloomery.kind.test.custom_mode")]
enum CustomMode {
    Off,
    Linear(f32),
    Range { min: i32, max: i32 },
}

#[derive(Debug, Clone, PartialEq, Plain, Migrate)]
#[kind(name = "bloomery.kind.test.custom_asset")]
struct CustomAsset {
    enabled: bool,
    level: u8,
    timestamp: i64,
    label: Str,
    digest: Digest,
    weights: [f32; 3],
    tags: Vec<Str>,
    note: Option<u32>,
    scores: BTreeMap<Str, i32>,
    mode: CustomMode,
}

fn sample_custom() -> CustomAsset {
    CustomAsset {
        enabled: true,
        level: 4,
        timestamp: 9_007_199_254_740_995,
        label: text!("atelier"),
        digest: Digest::of(b"kind-viewer-sample"),
        weights: [0.25, 0.5, 0.75],
        tags: vec![text!("warm"), text!("paper")],
        note: None,
        scores: BTreeMap::from([(text!("alpha"), 10), (text!("beta"), 20)]),
        mode: CustomMode::Off,
    }
}

#[test]
fn round_trip_real_ichor_materials_likeness_and_form_envelopes() {
    // Catches schema decoding, compact vector editing, enum switching, Vec push/remove, or canonical Envelope
    // re-encoding drifting from real `Materials`, `Likeness`, and `Form` binary layouts.
    let materials_bytes = to_envelope_bytes(&sample_materials()).expect("encode Materials envelope");
    let mut mat_doc = EnvelopeDocument::from_envelope_bytes(&materials_bytes).expect("decode Materials");
    assert_eq!(mat_doc.root_name, text!("Materials"));
    assert!(!mat_doc.is_dirty());

    let mat0_path = NodePath(vec![PathStep::Field(0), PathStep::Index(0)]);
    assert!(mat_doc.set_text(&mat0_path.child(PathStep::Field(1)), String::from("0.35")));
    assert!(mat_doc.set_compact_component(&mat0_path.child(PathStep::Field(3)), 2, String::from("0.9")));
    assert!(mat_doc.select_enum_variant(&mat0_path.child(PathStep::Field(0)), 1));
    assert!(mat_doc.push_item(&NodePath(vec![PathStep::Field(0)])));
    assert!(mat_doc.is_dirty());

    let updated_materials_bytes = mat_doc.reencode_envelope().expect("reencode Materials");
    let mut budget = Budget::new(1 << 20);
    let decoded_materials: Materials =
        from_envelope_bytes(&updated_materials_bytes, &mut budget).expect("decode edited Materials");
    assert_eq!(decoded_materials.0.len(), 2);
    assert!((decoded_materials.0[0].roughness - 0.35).abs() < 1e-6);
    assert!((decoded_materials.0[0].base.z - 0.9).abs() < 1e-6);
    assert_ne!(decoded_materials.0[0].medium, Medium::Cloth);

    let likeness_bytes = to_envelope_bytes(&Likeness::PLAIN).expect("encode Likeness envelope");
    let likeness_doc = EnvelopeDocument::from_envelope_bytes(&likeness_bytes).expect("decode Likeness");
    assert_eq!(likeness_doc.root_name, text!("Likeness"));
    let (rows, _) = project_rows(&likeness_doc, &BTreeSet::new());
    assert!(
        rows.iter().any(|row| row.kind == RowKind::CompactVector),
        "Likeness should project Vec3 color fields onto compact vector rows"
    );
    let reencoded_likeness = likeness_doc.reencode_envelope().expect("reencode Likeness");
    let decoded_likeness: Likeness =
        from_envelope_bytes(&reencoded_likeness, &mut Budget::new(1 << 20)).expect("decode Likeness");
    assert_eq!(decoded_likeness, Likeness::PLAIN);

    let form_bytes = to_envelope_bytes(&sample_form()).expect("encode Form envelope");
    let mut form_doc = EnvelopeDocument::from_envelope_bytes(&form_bytes).expect("decode Form");
    assert_eq!(form_doc.root_name, text!("Form"));
    let pigment_path =
        NodePath(vec![PathStep::Field(2), PathStep::Index(0), PathStep::EnumNamed(1), PathStep::Field(1)]);
    assert!(form_doc.set_compact_component(&pigment_path, 0, String::from("200")));
    let updated_form_bytes = form_doc.reencode_envelope().expect("reencode Form");
    let decoded_form: Form = from_envelope_bytes(&updated_form_bytes, &mut Budget::new(1 << 20)).expect("decode Form");
    let SdfNode::Shape { paint, .. } = &decoded_form.nodes[0] else {
        panic!("expected SdfNode::Shape");
    };
    assert_eq!(paint.pigment, [200, 34, 56, 255]);
}

#[test]
fn custom_schema_edits_validation_enum_switch_vec_map_option_and_json_sync() {
    // Catches out-of-range integer acceptance, invalid float/hex acceptance, fixed-array mutation, broken enum default
    // synthesis, broken Option/Map/Vec edits, or broken JSON-to-Schema sync.
    let original = sample_custom();
    let original_bytes = to_envelope_bytes(&original).expect("encode CustomAsset");
    let mut doc = EnvelopeDocument::from_envelope_bytes(&original_bytes).expect("decode CustomAsset");

    let level_path = NodePath(vec![PathStep::Field(1)]);
    assert!(doc.set_text(&level_path, String::from("999")));
    assert_eq!(doc.validation_error_count(), 1);
    assert!(doc.reencode_envelope().is_err(), "invalid u8 must refuse Envelope re-encode");
    assert!(doc.set_text(&level_path, String::from("42")));
    assert_eq!(doc.validation_error_count(), 0);

    let weights_path = NodePath(vec![PathStep::Field(5)]);
    assert!(!doc.remove_item(&weights_path, 0), "fixed-length array must lock length and reject remove");
    assert!(doc.set_compact_component(&weights_path, 1, String::from("not-a-float")));
    assert!(doc.has_validation_errors());
    assert!(doc.reencode_envelope().is_err());
    assert!(doc.set_compact_component(&weights_path, 1, String::from("1.5")));
    assert!(!doc.has_validation_errors());

    let digest_path = NodePath(vec![PathStep::Field(4), PathStep::Field(0)]);
    assert!(doc.set_text(&digest_path, String::from("abc")));
    assert!(doc.has_validation_errors());
    assert!(doc.set_text(&digest_path, "aa".repeat(32)));
    assert!(!doc.has_validation_errors());

    assert!(doc.toggle_bool(&NodePath(vec![PathStep::Field(0)])));
    assert!(doc.set_text(&NodePath(vec![PathStep::Field(2)]), String::from("-9007199254740999")));
    assert!(doc.set_text(&NodePath(vec![PathStep::Field(3)]), String::from("bloomery")));

    let tags_path = NodePath(vec![PathStep::Field(6)]);
    assert!(doc.push_item(&tags_path));
    assert!(doc.set_text(&tags_path.child(PathStep::Index(2)), String::from("edited")));
    assert!(doc.remove_item(&tags_path, 0));

    let note_path = NodePath(vec![PathStep::Field(7)]);
    assert!(doc.toggle_option(&note_path));
    assert!(doc.set_text(&note_path.child(PathStep::OptionInner), String::from("77")));

    let scores_path = NodePath(vec![PathStep::Field(8)]);
    assert!(doc.push_item(&scores_path));
    assert!(doc.set_map_key(&scores_path, 2, String::from("gamma")));
    assert!(doc.set_text(&scores_path.child(PathStep::MapValue(2)), String::from("30")));

    let mode_path = NodePath(vec![PathStep::Field(9)]);
    assert!(doc.select_enum_variant(&mode_path, 2));
    assert!(doc.set_text(&mode_path.child(PathStep::EnumNamed(1)), String::from("120")));

    let reencoded = doc.reencode_envelope().expect("reencode edited CustomAsset");
    let decoded: CustomAsset =
        from_envelope_bytes(&reencoded, &mut Budget::new(1 << 20)).expect("decode edited CustomAsset");
    assert!(!decoded.enabled);
    assert_eq!(decoded.level, 42);
    assert_eq!(decoded.timestamp, -9_007_199_254_740_999);
    assert_eq!(decoded.label, text!("bloomery"));
    assert_eq!(decoded.digest, Digest::from_bytes([0xaa_u8; 32]));
    assert_eq!(decoded.weights, [0.25, 1.5, 0.75]);
    assert_eq!(decoded.tags, vec![text!("paper"), text!("edited")]);
    assert_eq!(decoded.note, Some(77));
    assert_eq!(decoded.scores.get(&text!("gamma")), Some(&30));
    assert_eq!(decoded.mode, CustomMode::Range { min: 0, max: 120 });

    let before_json_err = doc.root.clone();
    assert!(doc.apply_json_text("{ not valid json").is_err());
    assert_eq!(doc.root, before_json_err);

    let pretty = doc.to_pretty_json().expect("pretty JSON");
    let edited_json = pretty.replace("\"bloomery\"", "\"synced\"");
    doc.apply_json_text(&edited_json).expect("apply edited JSON");
    let synced_bytes = doc.reencode_envelope().expect("reencode after JSON sync");
    let synced: CustomAsset =
        from_envelope_bytes(&synced_bytes, &mut Budget::new(1 << 20)).expect("decode synced CustomAsset");
    assert_eq!(synced.label, text!("synced"));

    assert!(doc.is_dirty());
    doc.revert();
    assert!(!doc.is_dirty());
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

#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.kind.test.refusing_mount")]
struct RefusingWriteMount;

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
        let likeness_bytes = to_envelope_bytes(&Likeness::PLAIN).expect("encode Likeness");
        let mat_blob = cx.put_blob(materials_bytes.clone())?;
        let like_blob = cx.put_blob(likeness_bytes)?;
        let refuse_blob = cx.put_blob(materials_bytes)?;
        let broken_blob = cx.put_blob(b"not-a-valid-envelope".to_vec())?;

        let cfg = MemoryMountConfig::default()
            .serving::<RefusingWriteMount>(MountCapabilities::READ_ONLY)
            .holding(MemoryFile {
                mount: Mount::save(),
                path: FilePath::parse("assets/wren/materials.bin").expect("valid path"),
                bytes: mat_blob,
            })
            .holding(MemoryFile {
                mount: Mount::assets(),
                path: FilePath::parse("assets/wren/likeness.bin").expect("valid path"),
                bytes: like_blob,
            })
            .holding(MemoryFile {
                mount: Mount::unit::<RefusingWriteMount>(),
                path: FilePath::parse(
                    "branches/very_long_unbreakable_segment_for_overflow_verification_0123456789abcdef0123456789abcdef/materials.bin",
                )
                .expect("valid long path"),
                bytes: refuse_blob,
            })
            .holding(MemoryFile {
                mount: Mount::save(),
                path: FilePath::parse("assets/wren/broken.bin").expect("valid path"),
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
            // Register `RefusingWriteMount` with `WRITTEN` on `Files` while `MemoryMount` enforces `READ_ONLY` so
            // `KindViewer` attempts `WriteFile` and exercises the live `FileWritten::ReadOnly` alert path!
            RegisterMount::of::<RefusingWriteMount>(MountCapabilities::WRITTEN, mount),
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
                PinConfig { name: PinName::new("kind-viewer-test"), frame: Frame::Main(cfg.window), viewport },
            )
            .map_err(|_| Fault::bare::<KindHostErr>())?;
        Ok(Self { viewer })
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
        .root::<StageBus>()
        .root::<KindTestHost>();
    let built = program.build().map_err(|err| Unheard::Program(err.to_string()))?;
    let mut harness = Harness::over(built)?;
    Steps::engine(harness.host()).set_jobs(Arc::new(Inline::new(Arc::new(Services::none()))));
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
fn headless_layout_clean_across_materials_likeness_save_readonly_and_long_errors() -> Result<(), Unheard> {
    // Catches layout overflow/clip/overlap on `KindViewer` across clean/dirty Save/Revert button transitions,
    // real `Materials` and `Likeness` envelopes, live `Files::WriteFile` persistence, read-only mounts, raw JSON mode,
    // and long unbreakable paths/alerts.
    let mut harness = build_harness()?;
    let host = harness.root::<KindTestHost>();
    let viewer = harness.state(host)?.viewer;
    let files = harness.root::<Files>();
    let materials_path = FilePath::parse("assets/wren/materials.bin").expect("valid path");

    // 0. Empty state is layout-clean.
    let _ = assert_screen_clean(harness.state(viewer)?.screen());

    // 1. Open `materials.bin` via real `OpenTarget` -> `Files::ReadFile`.
    harness.tell(
        viewer,
        &OpenTarget {
            mount: Mount::save(),
            path: materials_path.clone(),
            kind: ViewerTargetKind::File,
            reason: OpenReason::Initial,
            saved_state: None,
        },
    )?;
    pump(&mut harness);

    let clean_screen = assert_screen_clean(harness.state(viewer)?.screen());
    assert!(
        clean_screen.nodes.iter().any(|n| n.text.as_str().contains("Materials")),
        "header must display loaded Envelope schema kind name"
    );
    let (save_path, save_center) = find_named_center(&clean_screen, "save_btn");
    let (revert_path, _) = find_named_center(&clean_screen, "revert_btn");

    // Clicking disabled Save when clean raises zero events.
    let inert_save = click_at(&mut harness, viewer, save_center)?;
    assert_eq!(inert_save.raised_events, 0, "disabled Save button must raise zero events when clean");

    // 2. Click real `+ Add` button to append a Material, transitioning Clean -> Modified without shifting Save/Revert!
    let add_center = find_text_center(&clean_screen, "+ Add");
    let _ = click_at(&mut harness, viewer, add_center)?;
    let dirty_screen = assert_screen_clean(harness.state(viewer)?.screen());
    assert!(
        dirty_screen.nodes.iter().any(|n| n.text.as_str() == "Modified"),
        "adding an item must mark document Modified"
    );
    assert_no_layout_shift(&clean_screen, &dirty_screen, &[save_path.as_str(), revert_path.as_str()]);

    // 3. Click real `Save` button and verify canonical Envelope bytes persist through `Files::WriteFile`!
    let _ = click_at(&mut harness, viewer, save_center)?;
    let after_save_screen = assert_screen_clean(harness.state(viewer)?.screen());
    assert!(
        after_save_screen.nodes.iter().any(|n| n.text.as_str() == "Saved Envelope"),
        "successful Save must show Saved Envelope alert"
    );

    let read_back_ask = harness.ask(files, &ReadFile { mount: Mount::save(), path: materials_path })?;
    pump(&mut harness);
    let Answered::Yes(FileRead::Read { bytes }) = harness.answer(read_back_ask)? else {
        panic!("expected saved materials.bin bytes from Files::ReadFile");
    };
    let saved_bytes = Steps::engine(harness.host()).blob(&bytes).expect("blob bytes").to_vec();
    let decoded: Materials =
        from_envelope_bytes(&saved_bytes, &mut Budget::new(1 << 20)).expect("saved bytes must be valid Envelope");
    assert_eq!(decoded.0.len(), 2, "persisted Materials envelope must contain the newly added Material");

    // 4. Switch to Raw JSON mode and back in Light theme, checking layout cleanliness on both.
    let json_tab_center = find_text_center(&after_save_screen, "JSON");
    let _ = click_at(&mut harness, viewer, json_tab_center)?;
    let _ = assert_screen_clean(harness.state(viewer)?.screen());

    harness.tell(viewer, &StageControl::SetThemeDark(false))?;
    pump(&mut harness);
    let light_json_screen = assert_screen_clean(harness.state(viewer)?.screen());
    let schema_tab_center = find_text_center(&light_json_screen, "Schema");
    let _ = click_at(&mut harness, viewer, schema_tab_center)?;
    let _ = assert_screen_clean(harness.state(viewer)?.screen());

    // 5. Open real `Likeness` Envelope on read-only `Mount::assets()` and verify Read-only badge + clean layout.
    harness.tell(
        viewer,
        &OpenTarget {
            mount: Mount::assets(),
            path: FilePath::parse("assets/wren/likeness.bin").expect("valid path"),
            kind: ViewerTargetKind::File,
            reason: OpenReason::Initial,
            saved_state: None,
        },
    )?;
    pump(&mut harness);
    let readonly_screen = assert_screen_clean(harness.state(viewer)?.screen());
    assert!(
        readonly_screen.nodes.iter().any(|n| n.text.as_str() == "Read-only"),
        "read-only Assets mount must display Read-only badge"
    );

    // 6. Open long unbreakable path on `RefusingWriteMount`, add item, click Save -> live `FileWritten::ReadOnly`
    //    wrapped InlineAlert must render with zero horizontal overflow!
    harness.tell(
        viewer,
        &OpenTarget {
            mount: Mount::unit::<RefusingWriteMount>(),
            path: FilePath::parse(
                "branches/very_long_unbreakable_segment_for_overflow_verification_0123456789abcdef0123456789abcdef/materials.bin",
            )
            .expect("valid long path"),
            kind: ViewerTargetKind::File,
            reason: OpenReason::Initial,
            saved_state: None,
        },
    )?;
    pump(&mut harness);
    let refuse_loaded = assert_screen_clean(harness.state(viewer)?.screen());
    let add_refuse = find_text_center(&refuse_loaded, "+ Add");
    let _ = click_at(&mut harness, viewer, add_refuse)?;
    let (_, save_refuse) = find_named_center(&assert_screen_clean(harness.state(viewer)?.screen()), "save_btn");
    let _ = click_at(&mut harness, viewer, save_refuse)?;
    let refuse_alert_screen = assert_screen_clean(harness.state(viewer)?.screen());
    assert!(
        refuse_alert_screen.nodes.iter().any(|n| n.text.as_str() == "Read-only mount"),
        "refused WriteFile must surface wrapped Read-only mount InlineAlert"
    );

    // 7. Open a malformed non-Envelope file and verify error card renders cleanly without overflow.
    harness.tell(
        viewer,
        &OpenTarget {
            mount: Mount::save(),
            path: FilePath::parse("assets/wren/broken.bin").expect("valid path"),
            kind: ViewerTargetKind::File,
            reason: OpenReason::Initial,
            saved_state: None,
        },
    )?;
    pump(&mut harness);
    let broken_screen = assert_screen_clean(harness.state(viewer)?.screen());
    assert!(
        broken_screen.nodes.iter().any(|n| n.text.as_str() == "Cannot inspect Envelope"),
        "corrupt non-Envelope file must surface error card"
    );

    Ok(())
}

#[cfg(feature = "bundled")]
#[test]
fn bundled_kind_wasm_embeds_kind_viewer_with_any_envelope_input() {
    // Catches `KindViewer` missing from `bloomery.stages`, declaring the wrong `StageInputKind`, or leaking playback.
    use aethereal_bloomery_stage::{StageInputKind, read_stage_manifest};
    use aethereal_data::Kind;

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
