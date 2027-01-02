//! End-to-end live-reload tests for [`StageHost`](crate::host::StageHost) verifying zero-bake slot reloads across
//! character, prop, and material bundles.

use crate::host::StageHost;
use crate::state::{
    AuthoredGround, DEFAULT_BOUNDS, GroundAsk, ListingBundle, MemAssetSource, ReadingBundleFile, RenderStage,
    StageDispatch, StageEnter,
};
use aethereal_actor::{ActorRef, Answered, Anywhere, Beginning, Ended, Fault, Prepare, Render, Tick, Turn, actor};
use aethereal_bloomery_stage::{OpenReason, OpenTarget, ViewerTargetKind};
use aethereal_data::{Bound, Digest, FilePath, Kind, KindId, Plain, Str, to_bytes};
use aethereal_files::{
    EntriesListed, FileRead, Files, FilesConfig, MemoryFile, MemoryMount, MemoryMountConfig, Mount, RegisterMount,
    WriteFile, Writes,
};
use aethereal_ichor_asset::{
    AssetId, AssetKind, AssetManifest, AssetSlots, MANIFEST_FILE, Materials, RigBinding, SlotFile, encode_manifest,
    encode_slot, load_character, load_materials, load_prop,
};
use aethereal_ichor_mesh::{Bake, Baker, BakerConfig, Pace};
use aethereal_ichor_render::desk::{Easel, Studio};
use aethereal_ichor_render::{
    Entered, Grounded, Likeness, Material, Medium, Output, Prop, Replaced, SetTimeScale, Stage as IchorStage, Subject,
};
use aethereal_ichor_rig::RigSpec;
use aethereal_ichor_sdf::{
    Bone, BoneId, Form, MaterialId, NodeId, Paint, Parent, RigidPose, SdfNode, Shape, Skeleton, Solid,
};
use aethereal_ichor_viewer::{
    AssetStatus, Fitting, StageCommand, ViewerControls, Viewport as IchorViewport, ViewportProps as IchorViewportProps,
    build_lookdev_form, default_lookdev_material,
};
use aethereal_math::{Quat, Vec3};
use aethereal_render::Renderer;
use aethereal_render::bundle::CreateBundle;
use aethereal_render::frame::{Frame, RunFrameOnce};
use aethereal_render::storage::WriteStorage;
use aethereal_substrate::Host;
use aethereal_substrate::harness::{Handed, Harness, Steps, Turned, Unheard};
use aethereal_ui::prelude::*;
use aethereal_window::Windows;
use core::time::Duration;
use std::collections::BTreeMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.ichor.test.bundle_mode")]
enum BundleMode {
    Character,
    Prop,
    Material,
}

#[derive(Bound)]
#[kind(name = "bloomery.ichor.test.host_config")]
struct TestHostConfig {
    pin: PinConfig,
    baker: ActorRef<Baker>,
    mode: BundleMode,
}

#[derive(Bound)]
#[kind(name = "bloomery.ichor.test.host_viewer")]
struct TestHostViewer {
    ui: Screen,
    viewport: IchorViewport,
    host: StageHost,
    mode: BundleMode,
}

aethereal_ui::style! {
    test_root { width: fill, height: fill }
}

aethereal_ui::view! { TestHostViewer, ui,
    Column { style: test_root,
        self.viewport: IchorViewport { palette: self.host.palette, out => self.on_command() }
    }
}

impl Controls for TestHostViewer {}

#[aethereal_ui::events]
impl TestHostViewer {
    fn on_command(&mut self, turn: &mut Turn<'_, Self>, command: StageCommand) -> Result<(), Fault> {
        self.host.dispatch_command(&command, turn)
    }
}

impl TestHostViewer {
    fn load_bundle(
        &mut self,
        files: BTreeMap<Str, Vec<u8>>,
        reason: OpenReason,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let source = MemAssetSource::new(files);
        let detail = self.viewport.state().detail();
        let (subject, bounds) = match self.mode {
            BundleMode::Character => {
                let character = match load_character(&source, detail, |bytes| turn.put(bytes)) {
                    Ok(character) => character,
                    Err(err) => {
                        self.viewport.state_mut().set_asset(AssetStatus::from(&err));
                        return Ok(());
                    }
                };
                (Subject::from(character), DEFAULT_BOUNDS)
            }
            BundleMode::Prop => {
                let loaded = match load_prop(&source, detail, |bytes| turn.put(bytes)) {
                    Ok(loaded) => loaded,
                    Err(err) => {
                        self.viewport.state_mut().set_asset(AssetStatus::from(&err));
                        return Ok(());
                    }
                };
                (Subject::from(loaded.prop), loaded.bounds)
            }
            BundleMode::Material => {
                let loaded = match load_materials(&source) {
                    Ok(loaded) => loaded,
                    Err(err) => {
                        self.viewport.state_mut().set_asset(AssetStatus::from(&err));
                        return Ok(());
                    }
                };
                let raw_materials = loaded.materials.0;
                let showcase = build_lookdev_form(raw_materials.len());
                let materials = if raw_materials.is_empty() {
                    vec![default_lookdev_material()]
                } else {
                    raw_materials
                };
                let form_bytes = to_bytes(&showcase.form).expect("encode lookdev form");
                let form_blob = turn.put(form_bytes).expect("put lookdev form");
                let prop = Prop { form: form_blob, sculpts: Vec::new(), materials, likeness: loaded.likeness, detail };
                (Subject::from(prop), showcase.bounds)
            }
        };

        self.host.bounds = bounds;
        let dispatch = self.host.enter_or_replace(subject, reason, turn)?;
        if dispatch == StageDispatch::Unbound {
            self.host.finish_load(&mut self.viewport, reason, bounds, AuthoredGround::Absent, turn)?;
        }
        Ok(())
    }

    const fn child_stage(&self) -> Option<ActorRef<IchorStage>> {
        match self.host.stage {
            RenderStage::Live(stage) => Some(stage),
            RenderStage::Unbound => None,
        }
    }
}

#[actor(
    parent = Anywhere,
    key = u64,
    with(aethereal_ui::screen),
    depends(Files),
    spawns(IchorStage)
)]
impl TestHostViewer {
    fn begin(config: TestHostConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        let controls = match config.mode {
            BundleMode::Character => ViewerControls::Character,
            BundleMode::Prop => ViewerControls::Static,
            BundleMode::Material => ViewerControls::Material,
        };
        let (ui, viewport, host) = StageHost::begin_with_baker(config.pin, controls, config.baker.protocol(), turn)?;
        Ok(Self { ui, viewport, host, mode: config.mode })
    }

    #[tell]
    fn open(&mut self, open: OpenTarget, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.host.open_bundle(&mut self.viewport, open, AuthoredGround::Absent, turn)
    }

    #[on]
    fn tick(&mut self, tick: Tick, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let laid = self.viewport.laid_out(&self.ui, &crate::state::viewport_key_path());
        let advanced = self.viewport.advance(tick.delta_nanos);
        for command in [laid, advanced].into_iter().flatten() {
            self.host.dispatch_command(&command, turn)?;
        }
        Ok(())
    }

    #[answer]
    fn on_entries_listed(
        &mut self,
        (answered, ctx): (Answered<EntriesListed>, ListingBundle),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        self.host.on_entries_listed(&mut self.viewport, answered, ctx, "list failed", "empty bundle", turn)
    }

    #[answer]
    fn on_file_read(
        &mut self,
        (answered, ctx): (Answered<FileRead>, ReadingBundleFile),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        if let Some((files, reason)) = self.host.collect_bundle_file(answered, ctx, turn) {
            self.load_bundle(files, reason, turn)?;
        }
        Ok(())
    }

    #[answer]
    fn on_entered(
        &mut self,
        (answered, ctx): (Answered<Entered>, StageEnter),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        if self.host.accept_entered(&mut self.viewport, answered, ctx) {
            self.host.finish_load(&mut self.viewport, ctx.reason, self.host.bounds, AuthoredGround::Absent, turn)?;
        }
        Ok(())
    }

    #[answer]
    fn on_replaced(
        &mut self,
        (answered, ctx): (Answered<Replaced>, StageEnter),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        if self.host.accept_replaced(&mut self.viewport, answered, ctx) {
            self.host.finish_load(&mut self.viewport, ctx.reason, self.host.bounds, AuthoredGround::Absent, turn)?;
        }
        Ok(())
    }

    #[answer]
    fn on_fitted(&mut self, (answered, fitting): (Answered<Output>, Fitting)) -> Result<(), Fault> {
        self.viewport.state_mut().fitted(&answered, fitting);
        Ok(())
    }

    #[answer]
    fn on_grounded(&mut self, (answered, ctx): (Answered<Grounded>, GroundAsk)) -> Result<(), Fault> {
        let _ = self.host.accept_grounded(&mut self.viewport, answered, ctx);
        Ok(())
    }

    #[ended]
    fn on_ended(&mut self, _ended: Ended) -> Result<(), Fault> {
        Ok(())
    }
}

fn path(raw: &str) -> FilePath {
    FilePath::parse(raw).expect("valid test file path")
}

fn sample_material(base: Vec3) -> Material {
    Material {
        medium: Medium::Cloth,
        roughness: 0.6,
        cover: 0.0,
        base,
        granulation: 0.4,
        emission: Vec3::ZERO,
        rim: 0.3,
        sway_meters: 0.0,
    }
}

fn sample_form() -> Form {
    let skeleton = Skeleton {
        bones: vec![Bone {
            name: Str::from_static("root"),
            parent: Parent::Root,
            rest: RigidPose { rotation: Quat::IDENTITY, translation: Vec3::ZERO },
        }],
    };
    let shape = Shape::Ellipsoid {
        at: RigidPose { rotation: Quat::IDENTITY, translation: Vec3::ZERO },
        radii_meters: Vec3::splat(0.25),
    };
    let paint = Paint { material: MaterialId(0), pigment: [200, 180, 170, 0], ink: 0.6 };
    Form {
        skeleton,
        materials: 1,
        expressions: Vec::new(),
        nodes: vec![SdfNode::Shape { shape, paint, bone: BoneId(0) }],
        solids: vec![Solid::new(NodeId(0))],
        ribbons: Vec::new(),
        glows: Vec::new(),
    }
}

fn sample_rig() -> RigSpec {
    RigSpec {
        center: BoneId(0),
        mass_kilograms: 60.0,
        legs: Vec::new(),
        gaze: Vec::new(),
        chains: Vec::new(),
        hinges: Vec::new(),
        sways: Vec::new(),
        habits: Vec::new(),
    }
}

fn count_mail<K: Kind>(turns: &[Turned]) -> usize {
    turns
        .iter()
        .filter(|turned| matches!(&turned.handed, Handed::Mail(mail) if mail.kind() == KindId::of::<K>()))
        .count()
}

fn cycle(harness: &mut Harness<Easel>) {
    harness.advance(Duration::from_micros(16_667));
    harness.settle_blocking();
}

fn write_file(harness: &mut Harness<Easel>, file_path: &str, bytes: Vec<u8>) -> Result<(), Unheard> {
    let files = harness.root::<Files>();
    let blob = harness.put(bytes)?;
    let asked = harness
        .ask(files, &WriteFile { mount: Mount::save(), path: path(file_path), bytes: blob, how: Writes::Whole })?;
    for _ in 0..16 {
        if harness.is_answered(&asked) {
            let answer = harness.answer(asked)?;
            assert!(matches!(answer, Answered::Yes(aethereal_files::FileWritten::Written)), "{answer:?}");
            return Ok(());
        }
        cycle(harness);
    }
    panic!("WriteFile was not answered for {file_path}");
}

#[test]
fn live_material_reload_in_character_prop_and_material_viewers_triggers_zero_extra_bakes() -> Result<(), Unheard> {
    // Catches StageHost live reload triggering redundant mesh bakes or failing to redraw a paused stage when only
    // materials.bin changes across Character, Prop, and Material bundles.
    let form_bytes = encode_slot(&sample_form()).expect("encode form");
    let rig_bytes = encode_slot(&sample_rig()).expect("encode rig");
    let likeness_bytes = encode_slot(&Likeness::PLAIN).expect("encode likeness");
    let red_materials =
        encode_slot(&Materials(vec![sample_material(Vec3::new(0.85, 0.15, 0.15))])).expect("encode red");
    let blue_materials =
        encode_slot(&Materials(vec![sample_material(Vec3::new(0.15, 0.25, 0.85))])).expect("encode blue");

    let char_manifest = encode_manifest(&AssetManifest {
        id: AssetId(Digest::of(b"sample-char")),
        name: Str::from_static("Sample Character"),
        kind: AssetKind::Character,
        tags: Vec::new(),
        rig_family: RigBinding::Unrigged,
        slots: AssetSlots {
            form: SlotFile::File(Str::from_static("form.bin")),
            rig: SlotFile::File(Str::from_static("rig.bin")),
            likeness: SlotFile::File(Str::from_static("likeness.bin")),
            materials: SlotFile::File(Str::from_static("materials.bin")),
            ..AssetSlots::default()
        },
    })
    .expect("encode character manifest");

    let prop_manifest = encode_manifest(&AssetManifest {
        id: AssetId(Digest::of(b"sample-prop")),
        name: Str::from_static("Sample Prop"),
        kind: AssetKind::Prop,
        tags: Vec::new(),
        rig_family: RigBinding::Unrigged,
        slots: AssetSlots {
            form: SlotFile::File(Str::from_static("form.bin")),
            likeness: SlotFile::File(Str::from_static("likeness.bin")),
            materials: SlotFile::File(Str::from_static("materials.bin")),
            ..AssetSlots::default()
        },
    })
    .expect("encode prop manifest");

    let mat_manifest = encode_manifest(&AssetManifest {
        id: AssetId(Digest::of(b"sample-palette")),
        name: Str::from_static("Sample Palette"),
        kind: AssetKind::Material,
        tags: Vec::new(),
        rig_family: RigBinding::Unrigged,
        slots: AssetSlots {
            likeness: SlotFile::File(Str::from_static("likeness.bin")),
            materials: SlotFile::File(Str::from_static("materials.bin")),
            ..AssetSlots::default()
        },
    })
    .expect("encode material manifest");

    let initial_files = vec![
        ("char/ichor.asset.bin", char_manifest),
        ("char/form.bin", form_bytes.clone()),
        ("char/rig.bin", rig_bytes),
        ("char/likeness.bin", likeness_bytes.clone()),
        ("char/materials.bin", red_materials.clone()),
        ("prop/ichor.asset.bin", prop_manifest),
        ("prop/form.bin", form_bytes),
        ("prop/likeness.bin", likeness_bytes.clone()),
        ("prop/materials.bin", red_materials.clone()),
        ("mat/ichor.asset.bin", mat_manifest),
        ("mat/likeness.bin", likeness_bytes),
        ("mat/materials.bin", red_materials),
    ];

    let built = Easel::program()
        .with_cycle::<(Tick, Prepare, Render)>()
        .with_engine(Studio::engine())
        .root::<Windows>()
        .root::<Renderer>()
        .root_with::<Baker>(BakerConfig { pace: Pace::EachTick, slab_cells: 1 << 22, cache_bytes: 0 })
        .draws::<()>()
        .build()
        .map_err(|error| Unheard::Program(error.to_string()))?;
    let mut harness = Harness::over(built)?;
    Steps::engine(harness.host()).record_turns();
    harness.settle_blocking();

    let mut mount_config = MemoryMountConfig::default();
    for (file_path, bytes) in initial_files {
        let blob = harness.put(bytes)?;
        mount_config = mount_config.holding(MemoryFile { mount: Mount::save(), path: path(file_path), bytes: blob });
    }
    harness.add_root::<MemoryMount>(&(), mount_config)?;
    let mount = harness.root::<MemoryMount>().protocol();
    harness.add_root::<Files>(&(), FilesConfig::new(RegisterMount::built_in(mount)))?;
    let baker = harness.root::<Baker>();
    let window = harness.host().kept().window();
    let cfg = |name: &'static str, mode: BundleMode| TestHostConfig {
        pin: PinConfig {
            frame: Frame::Main(window),
            viewport: Viewport::window(640, 480, 1.0),
            name: PinName::new(name),
            mode: PinMode::Live,
        },
        baker,
        mode,
    };

    harness.add_root::<TestHostViewer>(&1, cfg("char-1", BundleMode::Character))?;
    harness.add_root::<TestHostViewer>(&2, cfg("prop-2", BundleMode::Prop))?;
    harness.add_root::<TestHostViewer>(&3, cfg("mat-3", BundleMode::Material))?;
    let char_viewer = harness.keyed::<TestHostViewer>(&1);
    let prop_viewer = harness.keyed::<TestHostViewer>(&2);
    let mat_viewer = harness.keyed::<TestHostViewer>(&3);
    cycle(&mut harness);

    // 1. Initial open -> exactly 3 form bakes (one per viewer).
    drop(Steps::engine(harness.host()).take_turned());
    for (viewer, dir) in [(char_viewer, "char"), (prop_viewer, "prop"), (mat_viewer, "mat")] {
        harness.tell(
            viewer,
            &OpenTarget {
                mount: Mount::save(),
                path: path(dir),
                kind: ViewerTargetKind::Directory,
                reason: OpenReason::Initial,
                saved_state: None,
            },
        )?;
    }
    for _ in 0..120 {
        cycle(&mut harness);
        let all_loaded = *harness.state(char_viewer)?.viewport.state().asset() == AssetStatus::Loaded
            && *harness.state(prop_viewer)?.viewport.state().asset() == AssetStatus::Loaded
            && *harness.state(mat_viewer)?.viewport.state().asset() == AssetStatus::Loaded;
        if all_loaded {
            break;
        }
    }
    assert_eq!(harness.state(char_viewer)?.viewport.state().asset(), &AssetStatus::Loaded);
    assert_eq!(harness.state(prop_viewer)?.viewport.state().asset(), &AssetStatus::Loaded);
    assert_eq!(harness.state(mat_viewer)?.viewport.state().asset(), &AssetStatus::Loaded);
    let initial_turns = Steps::engine(harness.host()).take_turned();
    assert_eq!(count_mail::<Bake>(&initial_turns), 3, "each viewer bakes once on initial load");

    // Pause Character viewer's child Stage and settle into Gating::Still so we also verify paused redraw on reload.
    let char_stage = harness.state(char_viewer)?.child_stage().expect("live child stage");
    harness.tell(char_stage, &SetTimeScale { scale: 0.0 })?;
    for _ in 0..6 {
        cycle(&mut harness);
    }

    // 2. Edit ONLY materials.bin for all 3 bundles and reload with OpenReason::BranchUpdated.
    write_file(&mut harness, "char/materials.bin", blue_materials.clone())?;
    write_file(&mut harness, "prop/materials.bin", blue_materials.clone())?;
    write_file(&mut harness, "mat/materials.bin", blue_materials)?;
    drop(Steps::engine(harness.host()).take_turned());

    for (viewer, dir) in [(char_viewer, "char"), (prop_viewer, "prop"), (mat_viewer, "mat")] {
        harness.tell(
            viewer,
            &OpenTarget {
                mount: Mount::save(),
                path: path(dir),
                kind: ViewerTargetKind::Directory,
                reason: OpenReason::BranchUpdated,
                saved_state: None,
            },
        )?;
    }
    for _ in 0..20 {
        cycle(&mut harness);
    }

    let reload_turns = Steps::engine(harness.host()).take_turned();
    assert_eq!(
        count_mail::<Bake>(&reload_turns),
        0,
        "editing only materials.bin across Character, Prop, and Material bundles must trigger 0 bakes"
    );
    assert_eq!(
        count_mail::<CreateBundle>(&reload_turns),
        0,
        "live material reload must update Piece::Rows in place without creating new GPU bundles"
    );
    assert!(count_mail::<WriteStorage>(&reload_turns) >= 3, "all 3 viewers must update material rows storage");
    assert!(
        count_mail::<RunFrameOnce>(&reload_turns) >= 1,
        "paused Character stage must redraw once via RunFrameOnce after live material reload"
    );
    assert_eq!(harness.state(char_viewer)?.viewport.state().asset(), &AssetStatus::Loaded);
    assert_eq!(harness.state(prop_viewer)?.viewport.state().asset(), &AssetStatus::Loaded);
    assert_eq!(harness.state(mat_viewer)?.viewport.state().asset(), &AssetStatus::Loaded);
    assert_eq!(MANIFEST_FILE, "ichor.asset.bin");

    Ok(())
}
