//! Unit and actor integration tests for ADR-0007 file viewer inspection, studio-local preferences, 4-tier OS-style
//! default resolution, and `ViewerBridge` <-> `StageBus` <-> `Journal` <-> `CorkBoard` warm-slot lifecycle.

#![allow(clippy::disallowed_methods, reason = "viewer prefs persistence tests read/write temporary files")]

use super::*;
use crate::tests::{Bench, run};
use aethereal_actor::{Answered, Beginning, Fault, Held, Prepare, Render, Reply, Services, Tick, Turn, actor, path};
use aethereal_bloomery_bundle::{
    BloomEntry, BloomLayer, BloomManifest, BloomVersion, BloomViewerEntry, BloomViewerMatcher, BundleMode,
    CURRENT_FORMAT_VERSION,
};
use aethereal_bloomery_journal::memory::Memory;
use aethereal_bloomery_journal::{Append, Batch, Blob, Cause, Head, HeadRef, Journal, ProjectId, Seq, StageId, Vault};
use aethereal_bloomery_stage::{
    AssetBundleKind, BuiltinViewer, FileExtension, MAX_PIN_CONTEXT_FIELDS, MAX_PIN_CONTEXT_SUMMARY_BYTES,
    MAX_VIEWER_STATE_BYTES, OpenTarget, PROBE_PIN_DEADLINE_MILLIS, PaneId, PinContext, ProbeActiveViewerPin, ProbePin,
    ProbePinReply, ReadStageSnapshot, SaveViewerState, SetViewerActive, SetViewerRect, StageBus, StageBusCommand,
    StageControl, StageFrameUpdate, StageRect, StageTabId, StageViewerAction, SubscribeFrameBridge, SubscribeStage,
    SubscribeViewer, ViewerDefaultScope, ViewerGuest, ViewerKind, ViewerMatcher, ViewerOrigin, ViewerSpec,
    ViewerTargetRef,
};
use aethereal_bloomery_tree::{Commit, Name, Node, Tree, TreePath};
use aethereal_chassis_headless::guest::Runtime;
use aethereal_chassis_headless::scratch::Scratch;
use aethereal_data::{
    ActorPath, Bound, Kind, KindKey, KindName, PathSegment, Plain, Str, text, to_bytes, to_framed_bytes,
};
use aethereal_files::Files;
use aethereal_library::Library;
use aethereal_math::Vec2;
use aethereal_render::Renderer;
use aethereal_substrate::harness::{Harness, Steps, Unheard};
use aethereal_substrate::{EngineSettings, Inline, InlineBlocking};
use aethereal_tools::Tools;
use aethereal_ui::{CorkBoard, Unpin};
use aethereal_window::Windows;
use core::time::Duration;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::sync::Arc;

#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "ichor.test.sculpt_contents")]
struct SampleSculptBlob {
    vertex_count: u32,
}

fn sculpt_viewer_spec(origin: ViewerOrigin) -> ViewerSpec {
    ViewerSpec {
        actor_kind: KindName::new("ichor.viewer.sculpt"),
        label: Str::from_static("3D Sculpt"),
        matchers: vec![
            ViewerMatcher::Kind(SampleSculptBlob::KEY),
            ViewerMatcher::Extension(FileExtension::parse("sculpt").expect("valid ext")),
        ],
        supports_probe_pin: true,
        origin,
    }
}

fn character_viewer_spec(origin: ViewerOrigin) -> ViewerSpec {
    ViewerSpec {
        actor_kind: KindName::new("ichor.viewer.character"),
        label: Str::from_static("3D Character"),
        matchers: vec![ViewerMatcher::AssetBundle(AssetBundleKind::parse("character").expect("valid bundle"))],
        supports_probe_pin: true,
        origin,
    }
}

fn alt_sculpt_viewer_spec(origin: ViewerOrigin) -> ViewerSpec {
    ViewerSpec {
        actor_kind: KindName::new("ichor.viewer.wireframe"),
        label: Str::from_static("Wireframe Inspector"),
        matchers: vec![ViewerMatcher::Extension(FileExtension::parse("sculpt").expect("valid ext"))],
        supports_probe_pin: false,
        origin,
    }
}

#[test]
fn inspect_blob_detects_registered_framed_kind_utf8_text_and_binary() {
    // Catches spurious KindKey matches on plain UTF-8 source files, missed ADR-0063 framed headers, or bad binary sniff.
    let mut known_keys = BTreeSet::new();
    known_keys.insert(SampleSculptBlob::KEY);

    let rs_path = TreePath::parse("src/main.rs").expect("valid path");
    let rs_bytes = b"fn main() {\n    println!(\"hello bloomery\");\n}\n";
    let rs_inspected = inspect_blob_bytes(&rs_path, rs_bytes, &known_keys);
    assert!(rs_inspected.is_utf8_text);
    assert_eq!(rs_inspected.matchers, vec![ViewerMatcher::Extension(FileExtension::parse("rs").expect("ext"))]);

    let sculpt_path = TreePath::parse("assets/wren/head.sculpt").expect("valid path");
    let framed = to_framed_bytes(&SampleSculptBlob { vertex_count: 1024 }).expect("frame sculpt");
    let sculpt_inspected = inspect_blob_bytes(&sculpt_path, &framed, &known_keys);
    assert!(!sculpt_inspected.is_utf8_text);
    assert_eq!(
        sculpt_inspected.matchers,
        vec![
            ViewerMatcher::Kind(SampleSculptBlob::KEY),
            ViewerMatcher::Extension(FileExtension::parse("sculpt").expect("ext")),
        ]
    );

    let bin_path = TreePath::parse("data/blob.bin").expect("valid path");
    let bin_inspected = inspect_blob_bytes(&bin_path, &[0x00, 0x01, 0xff, 0xfe], &known_keys);
    assert!(!bin_inspected.is_utf8_text);
}

#[test]
fn inspect_asset_json_parses_kind_and_asset_kind_and_rejects_oversized() {
    // Catches broken asset.json parsing for directory bundles or missing bounds checks.
    assert_eq!(
        inspect_asset_json(br#"{"kind": "Character", "name": "Wren"}"#).as_ref().map(AssetBundleKind::as_str),
        Some("character")
    );
    assert_eq!(
        inspect_asset_json(br#"{"asset_kind": "audio-patch"}"#).as_ref().map(AssetBundleKind::as_str),
        Some("audio-patch")
    );
    assert_eq!(inspect_asset_json(br#"{"name": "no-kind"}"#), None);
    assert_eq!(inspect_asset_json(b"not-json"), None);
    assert_eq!(inspect_asset_json(&vec![b' '; MAX_ASSET_JSON_BYTES + 1]), None);
}

#[test]
fn specs_from_manifest_converts_bloom_toml_viewers() {
    // Catches drift between `aethereal-bloomery-bundle::BloomViewerEntry` and `aethereal-bloomery-stage::ViewerSpec`.
    let manifest = BloomManifest {
        format_version: CURRENT_FORMAT_VERSION,
        id: text!("ichor-pack"),
        title: text!("Ichor Viewers"),
        description: text!("Reference viewers"),
        author: text!("iamacoffeepot"),
        version: BloomVersion::new(0, 1, 0),
        min_bloomery_version: BloomVersion::new(0, 1, 0),
        mode: BundleMode::Hybrid,
        entry: BloomEntry {
            pin_name: text!("ichor-pack"),
            actor_kind: KindName::new("ichor.viewer.character"),
            layer: BloomLayer::Board,
        },
        crate_dir: text!("."),
        thumbnail_svg: None,
        viewers: vec![BloomViewerEntry {
            actor_kind: KindName::new("ichor.viewer.sculpt"),
            label: text!("3D Sculpt"),
            matchers: vec![
                BloomViewerMatcher::Kind(KindName::new("ichor.test.sculpt_contents")),
                BloomViewerMatcher::AssetBundle(text!("character")),
                BloomViewerMatcher::Extension(text!("sculpt")),
            ],
            supports_probe_pin: true,
            helper_kinds: vec![KindName::new("ichor.render.stage")],
        }],
    };
    let specs = specs_from_manifest(&manifest, ViewerOrigin::Studio);
    assert_eq!(specs.len(), 1);
    assert_eq!(specs[0].actor_kind, KindName::new("ichor.viewer.sculpt"));
    assert_eq!(specs[0].origin, ViewerOrigin::Studio);
    assert_eq!(
        specs[0].matchers,
        vec![
            ViewerMatcher::Kind(KindKey::name(&KindName::new("ichor.test.sculpt_contents"))),
            ViewerMatcher::AssetBundle(AssetBundleKind::parse("character").expect("bundle")),
            ViewerMatcher::Extension(FileExtension::parse("sculpt").expect("ext")),
        ]
    );
}

#[test]
fn prefs_store_round_trips_atomically_enforces_size_cap_and_lru_evicts() {
    // Catches broken studio-local JSON persistence, oversized viewer states, or unbounded saved_states growth.
    let dir = Scratch::new("viewer-prefs");
    let prefs_path = dir.path("viewer-prefs.json");

    let stage = StageId::Project(ProjectId::new(1));
    let path = TreePath::parse("characters/wren/head.sculpt").expect("valid path");
    let kind = KindName::new("ichor.viewer.sculpt");
    let ext_matcher = ViewerMatcher::Extension(FileExtension::parse("sculpt").expect("ext"));

    let mut store = ViewerPrefsStore::new();
    store.set_file_choice(stage, path.clone(), ViewerKind::Builtin(BuiltinViewer::Hex));
    store.set_default(ViewerDefaultScope::Studio, ext_matcher.clone(), ViewerKind::Actor(kind.clone()));
    assert!(store.put_saved_state(stage, path.clone(), kind.clone(), &[0xde, 0xad, 0xbe, 0xef]));
    assert!(!store.put_saved_state(stage, path.clone(), kind.clone(), &vec![7_u8; MAX_VIEWER_STATE_BYTES + 1]));

    store.save_atomic(&prefs_path).expect("save viewer-prefs.json");
    let loaded = ViewerPrefsStore::load_or_default(&prefs_path);
    assert_eq!(loaded.file_choice(stage, &path), Some(&ViewerKind::Builtin(BuiltinViewer::Hex)));
    assert_eq!(loaded.default_for(ViewerDefaultScope::Studio, &ext_matcher), Some(&ViewerKind::Actor(kind.clone())));
    assert_eq!(loaded.saved_state(stage, &path, &kind), Some(vec![0xde, 0xad, 0xbe, 0xef]));

    // Verify LRU eviction at MAX_SAVED_STATE_ENTRIES.
    let mut lru = ViewerPrefsStore::new();
    for idx in 0..=(MAX_SAVED_STATE_ENTRIES + 4) {
        let p = TreePath::parse(&format!("assets/item_{idx}.sculpt")).expect("valid path");
        assert!(lru.put_saved_state(stage, p, kind.clone(), &[u8::try_from(idx % 251).unwrap_or(0)]));
    }
    assert_eq!(lru.saved_state_count(), MAX_SAVED_STATE_ENTRIES);
    let evicted = TreePath::parse("assets/item_0.sculpt").expect("valid path");
    assert_eq!(lru.saved_state(stage, &evicted, &kind), None);
    let newest = TreePath::parse(&format!("assets/item_{}.sculpt", MAX_SAVED_STATE_ENTRIES + 4)).expect("valid path");
    assert!(lru.saved_state(stage, &newest, &kind).is_some());

    // Corrupt file resets calmly.
    fs::write(&prefs_path, "{ not valid json").expect("write corrupt");
    assert_eq!(ViewerPrefsStore::load_or_default(&prefs_path), ViewerPrefsStore::new());
}

#[test]
fn registry_enforces_four_tier_default_cascade_and_project_scoping() {
    // Catches inverted precedence between per-file > per-project > Studio global > registered/fallback or leaking
    // project-scoped viewers across projects.
    let p1 = ProjectId::new(1);
    let p2 = ProjectId::new(2);
    let stage1 = StageId::Project(p1);
    let stage2 = StageId::Project(p2);

    let mut registry = ViewerRegistry::new();
    registry.register(sculpt_viewer_spec(ViewerOrigin::Studio));
    registry.register(alt_sculpt_viewer_spec(ViewerOrigin::Studio));
    registry.register(character_viewer_spec(ViewerOrigin::Project(p1)));

    let mut prefs = ViewerPrefsStore::new();
    let sculpt_ext = ViewerMatcher::Extension(FileExtension::parse("sculpt").expect("ext"));
    let sculpt_path = TreePath::parse("models/wren.sculpt").expect("path");
    let inspected_sculpt = InspectedTarget {
        matchers: vec![ViewerMatcher::Kind(SampleSculptBlob::KEY), sculpt_ext.clone()],
        is_utf8_text: false,
    };

    // Tier 4: Kind matcher beats Extension matcher, both followed by Text & Hex built-ins.
    let tier4 = registry.resolve(&prefs, stage1, &sculpt_path, &inspected_sculpt);
    assert_eq!(tier4.selected, ViewerKind::Actor(KindName::new("ichor.viewer.sculpt")));
    assert_eq!(tier4.candidates.len(), 4);
    assert_eq!(tier4.candidates[0].kind, ViewerKind::Actor(KindName::new("ichor.viewer.sculpt")));
    assert_eq!(tier4.candidates[1].kind, ViewerKind::Actor(KindName::new("ichor.viewer.wireframe")));
    assert_eq!(tier4.candidates[2].kind, ViewerKind::Builtin(BuiltinViewer::Text));
    assert_eq!(tier4.candidates[3].kind, ViewerKind::Builtin(BuiltinViewer::Hex));

    // Tier 4 fallback: unmatched UTF-8 -> Text; unmatched binary -> Hex.
    let txt_res = registry.resolve(
        &prefs,
        stage1,
        &TreePath::parse("README.md").expect("path"),
        &InspectedTarget { matchers: vec![], is_utf8_text: true },
    );
    assert_eq!(txt_res.selected, ViewerKind::Builtin(BuiltinViewer::Text));
    let bin_res = registry.resolve(
        &prefs,
        stage1,
        &TreePath::parse("raw.dat").expect("path"),
        &InspectedTarget { matchers: vec![], is_utf8_text: false },
    );
    assert_eq!(bin_res.selected, ViewerKind::Builtin(BuiltinViewer::Hex));

    // Tier 3: Studio global default overrides Tier 4.
    prefs.set_default(
        ViewerDefaultScope::Studio,
        sculpt_ext.clone(),
        ViewerKind::Actor(KindName::new("ichor.viewer.wireframe")),
    );
    let tier3 = registry.resolve(&prefs, stage2, &sculpt_path, &inspected_sculpt);
    assert_eq!(tier3.selected, ViewerKind::Actor(KindName::new("ichor.viewer.wireframe")));

    // Tier 2: Per-project default overrides Studio global default only for Project 1.
    prefs.set_default(ViewerDefaultScope::Project(p1), sculpt_ext, ViewerKind::Builtin(BuiltinViewer::Hex));
    assert_eq!(
        registry.resolve(&prefs, stage1, &sculpt_path, &inspected_sculpt).selected,
        ViewerKind::Builtin(BuiltinViewer::Hex)
    );
    assert_eq!(
        registry.resolve(&prefs, stage2, &sculpt_path, &inspected_sculpt).selected,
        ViewerKind::Actor(KindName::new("ichor.viewer.wireframe"))
    );

    // Tier 1: Explicit per-file choice overrides per-project default.
    prefs.set_file_choice(stage1, sculpt_path.clone(), ViewerKind::Actor(KindName::new("ichor.viewer.sculpt")));
    assert_eq!(
        registry.resolve(&prefs, stage1, &sculpt_path, &inspected_sculpt).selected,
        ViewerKind::Actor(KindName::new("ichor.viewer.sculpt"))
    );

    // Project-scoped viewer is visible in Project 1 and invisible in Project 2.
    let bundle_inspected = InspectedTarget {
        matchers: vec![ViewerMatcher::AssetBundle(AssetBundleKind::parse("character").expect("bundle"))],
        is_utf8_text: true,
    };
    let bundle_path = TreePath::parse("characters/wren").expect("path");
    assert_eq!(
        registry.resolve(&prefs, stage1, &bundle_path, &bundle_inspected).selected,
        ViewerKind::Actor(KindName::new("ichor.viewer.character"))
    );
    assert_eq!(
        registry.resolve(&prefs, stage2, &bundle_path, &bundle_inspected).selected,
        ViewerKind::Builtin(BuiltinViewer::Text)
    );
}

#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.viewer.test_frame_probe_config")]
struct FrameProbeConfig;

#[derive(Debug, Default, Clone, PartialEq, Plain)]
#[kind(name = "bloomery.viewer.test_frame_probe")]
struct FrameProbe {
    updates: Vec<StageFrameUpdate>,
}

#[actor(depends(StageBus))]
impl FrameProbe {
    fn begin(_: FrameProbeConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        turn.to(path::<StageBus>(())).send(&SubscribeFrameBridge)?;
        Ok(Self::default())
    }

    #[tell]
    fn on_update(&mut self, update: StageFrameUpdate) -> Result<(), Fault> {
        self.updates.push(update);
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.viewer.test_mock_viewer_config")]
struct MockViewerConfig {
    pin_name: PinName,
}

#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.viewer.test_emit_save_state")]
struct EmitSaveState {
    path: TreePath,
    tag: u8,
}

#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.viewer.test_recorded_open")]
struct RecordedOpen {
    path: TreePath,
    target: ViewerTargetRef,
    saved_tag: Option<u8>,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.viewer.test_mock_probe_mode")]
enum MockProbeMode {
    #[default]
    Context,
    Empty,
    Oversized,
    Hang,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.viewer.test_set_probe_mode")]
struct SetMockProbeMode(MockProbeMode);

#[derive(Default, Bound)]
#[kind(name = "bloomery.viewer.test_mock_viewer")]
struct MockViewer {
    opens: Vec<RecordedOpen>,
    active_events: Vec<bool>,
    rects: Vec<Option<StageRect>>,
    probe_points: Vec<Vec2>,
    probe_mode: MockProbeMode,
    held_probes: Vec<Held<ProbePinReply>>,
}

fn keyed_root<T: aethereal_actor::Actor<Key = u64>>(
    harness: &mut Harness<Bench>,
    key: u64,
) -> aethereal_actor::ActorRef<T> {
    use aethereal_actor::Table as _;
    let path = ActorPath::from_root(&PathSegment::new(T::NAME, &key));
    let seated = harness
        .host()
        .engine()
        .table()
        .found(&path, aethereal_actor::Declared::of::<T>().key())
        .expect("keyed root actor must exist");
    aethereal_actor::ActorRef::found(seated)
}

#[actor(key = u64, depends(StageBus: ViewerGuest))]
impl MockViewer {
    fn begin(config: MockViewerConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        turn.to(path::<StageBus>(()).protocol::<ViewerGuest>()).send(&SubscribeViewer { pin_name: config.pin_name })?;
        Ok(Self::default())
    }

    #[tell]
    fn on_open(&mut self, open: OpenTarget, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let saved_tag = open.saved_state.as_ref().and_then(|bytes| turn.read(bytes).first().copied());
        self.opens.push(RecordedOpen { path: open.path, target: open.target, saved_tag });
        Ok(())
    }

    #[tell]
    fn on_set_active(&mut self, msg: SetViewerActive) -> Result<(), Fault> {
        self.active_events.push(msg.active);
        Ok(())
    }

    #[tell]
    fn on_set_rect(&mut self, msg: SetViewerRect) -> Result<(), Fault> {
        self.rects.push(msg.rect);
        Ok(())
    }

    #[tell]
    fn set_probe_mode(&mut self, mode: SetMockProbeMode) -> Result<(), Fault> {
        self.probe_mode = mode.0;
        Ok(())
    }

    #[request]
    fn on_probe(&mut self, probe: ProbePin, turn: &mut Turn<'_, Self>) -> Result<Reply<ProbePinReply>, Fault> {
        self.probe_points.push(probe.point);
        match self.probe_mode {
            MockProbeMode::Context => Ok(Reply::Now(ProbePinReply {
                context: Some(PinContext {
                    summary: Str::from_static("head · Glass"),
                    fields: vec![(Str::from_static("bone"), Str::from_static("head"))],
                }),
            })),
            MockProbeMode::Empty => Ok(Reply::Now(ProbePinReply::empty())),
            MockProbeMode::Oversized => {
                let long_summary = Str::copy_str(&"x".repeat(MAX_PIN_CONTEXT_SUMMARY_BYTES + 64));
                let mut fields = vec![(Str::empty(), Str::from_static("dropped"))];
                for i in 0..(MAX_PIN_CONTEXT_FIELDS + 8) {
                    fields.push((Str::copy_str(&format!("k{i}")), Str::copy_str(&format!("v{i}"))));
                }
                Ok(Reply::Now(ProbePinReply { context: Some(PinContext { summary: long_summary, fields }) }))
            }
            MockProbeMode::Hang => {
                let (held, later) = turn.hold();
                self.held_probes.push(held);
                Ok(Reply::Later(later))
            }
        }
    }

    #[tell]
    #[allow(clippy::unused_self, reason = "actor handler takes &mut self")]
    fn reattach(&mut self, msg: SubscribeViewer, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        turn.to(path::<StageBus>(()).protocol::<ViewerGuest>()).send(&msg)?;
        Ok(())
    }

    #[tell]
    #[allow(clippy::unused_self, reason = "actor handler takes &mut self")]
    fn emit_save(&mut self, req: EmitSaveState, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Ok(blob) = turn.put(vec![req.tag, 0x55]) else {
            return Ok(());
        };
        turn.to(path::<StageBus>(()).protocol::<ViewerGuest>())
            .send(&SaveViewerState { path: req.path, state: blob })?;
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.viewer.test_stage_probe_config")]
struct StageProbeConfig;

#[derive(Debug, Default, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.viewer.test_stage_probe")]
struct StageProbe {
    active_events: Vec<bool>,
}

#[actor(depends(StageBus))]
impl StageProbe {
    fn begin(_: StageProbeConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        turn.to(path::<StageBus>(())).send(&SubscribeStage)?;
        Ok(Self::default())
    }

    #[tell]
    fn on_control(&mut self, control: StageControl) -> Result<(), Fault> {
        if let StageControl::SetActive(active) = control {
            self.active_events.push(active);
        }
        Ok(())
    }

    #[tell]
    #[allow(clippy::unused_self, reason = "actor handler takes &mut self")]
    fn on_unpin(&mut self, _: Unpin) -> Result<(), Fault> {
        Ok(())
    }
}

#[test]
#[allow(clippy::too_many_lines, reason = "one viewer bridge followed end to end, each step on the state the last left")]
fn viewer_bridge_isolates_per_tab_actors_preserves_state_hot_reloads_on_commit_and_suspends_stage()
-> Result<(), Unheard> {
    // Catches broken warm ViewerSlotKey reuse across files, lost studio-local saved_state round-trips, missing live
    // OpenTarget hot-reload on branch commits, or failure to suspend/resume the background project Stage.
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
        .root_with::<ViewerBridge<()>>(ViewerBridgeSettings::default())
        .draws::<(CorkBoard,)>()
        .build()
        .map_err(|error| Unheard::Program(error.to_string()))?;
    let mut harness = Harness::over(built)?;
    let services = Services::none().with::<dyn Vault>(Arc::clone(&vault));
    Steps::engine(harness.host()).set_jobs(Arc::new(Inline::new(Arc::new(services))));
    Steps::engine(harness.host()).set_blocking(Arc::new(InlineBlocking));

    let journal = harness.root::<Journal>();
    let bus = harness.root::<StageBus>();
    harness.add_root::<FrameProbe>(&(), FrameProbeConfig)?;
    harness.add_root::<StageProbe>(&(), StageProbeConfig)?;
    let frame_probe = harness.root::<FrameProbe>();
    let stage_probe = harness.root::<StageProbe>();
    run(&mut harness, 8);

    // Register a live Project 1 stage and bind stage_probe so StageBus routes SetActive to it.
    let p1 = ProjectId::new(1);
    let stage1 = StageId::Project(p1);
    let head_ref = HeadRef::Project(p1);
    let stage_path = ActorPath::from_root(&PathSegment::new(StageProbe::NAME, &()));
    harness.tell(bus, &aethereal_bloomery_stage::BindStageActor { actor: stage_path, stage: p1 })?;
    harness.tell(
        bus,
        &StageBusCommand::RegisterImportedStage {
            id: p1,
            title: Str::from_static("Wren Studio"),
            summary: Str::from_static("Live stage"),
            activate: true,
        },
    )?;
    run(&mut harness, 8);

    // Commit two typed .sculpt files onto project/1 branch in Journal.
    let wren_bytes_v1 = to_framed_bytes(&SampleSculptBlob { vertex_count: 100 }).expect("frame wren v1");
    let sparrow_bytes = to_framed_bytes(&SampleSculptBlob { vertex_count: 200 }).expect("frame sparrow");
    let mut batch1 = Batch::new();
    let wren_ref_v1 = batch1.stage(&Blob(wren_bytes_v1))?;
    let sparrow_ref = batch1.stage(&Blob(sparrow_bytes))?;
    let mut entries = BTreeMap::new();
    entries.insert(Name::parse("wren.sculpt").expect("name"), Node::File(wren_ref_v1));
    entries.insert(Name::parse("sparrow.sculpt").expect("name"), Node::File(sparrow_ref));
    let tree_ref_v1 = batch1.stage(&Tree::new(entries))?;
    let commit_ref_v1 = batch1.stage(&Commit {
        tree: tree_ref_v1,
        parents: Vec::new(),
        message: Str::from_static("add sculpts"),
        author: None,
    })?;
    let head_sym = head_ref.to_symbol().expect("head symbol");
    let moved_v1 = Head::<Commit>::new(head_sym).move_to(commit_ref_v1).into_event();
    batch1.event(&moved_v1, Cause::Seed)?;
    let batch1_blob = harness.put(to_bytes(&batch1).expect("encode batch1"))?;
    let appended1 = harness.ask(journal, &Append { expect_head: Seq::ZERO, batch: batch1_blob })?;
    let _ = harness.answer(appended1)?;
    run(&mut harness, 8);

    // Register the Sculpt viewer spec and pre-attach distinct MockViewer instances for per-tab StageTabIds (ADR-0009:
    // 1 tab = 1 actor, never multiplexing two open files onto one shared viewer actor).
    let sculpt_spec = sculpt_viewer_spec(ViewerOrigin::Studio);
    let wren_pin_1 = StageTabId(1).pin_name();
    let sparrow_pin = StageTabId(2).pin_name();
    let wren_pin_2 = StageTabId(3).pin_name();
    harness.add_root::<MockViewer>(&1, MockViewerConfig { pin_name: wren_pin_1.clone() })?;
    harness.add_root::<MockViewer>(&2, MockViewerConfig { pin_name: sparrow_pin.clone() })?;
    harness.add_root::<MockViewer>(&3, MockViewerConfig { pin_name: wren_pin_2.clone() })?;
    let wren_viewer_1 = keyed_root::<MockViewer>(&mut harness, 1);
    let sparrow_viewer = keyed_root::<MockViewer>(&mut harness, 2);
    let wren_viewer_2 = keyed_root::<MockViewer>(&mut harness, 3);
    harness.tell(bus, &StageBusCommand::Viewer(StageViewerAction::RegisterSpecs { specs: vec![sculpt_spec] }))?;
    harness.tell(
        bus,
        &StageBusCommand::SetStageRect(Some(StageRect { x: 240.0, y: 40.0, width: 760.0, height: 640.0 })),
    )?;
    run(&mut harness, 8);

    // 1. Open wren.sculpt: allocates StageTabId(1), delivers OpenTarget to wren_viewer_1, suspends project Stage, and
    // routes CorkBoard active pin to stage-tab-1.
    let wren_path = TreePath::parse("wren.sculpt").expect("path");
    let sparrow_path = TreePath::parse("sparrow.sculpt").expect("path");
    harness.tell(
        bus,
        &StageBusCommand::Viewer(StageViewerAction::OpenFile {
            pane: PaneId::PRIMARY,
            stage: stage1,
            head: head_ref.clone(),
            path: wren_path.clone(),
        }),
    )?;
    run(&mut harness, 16);

    let asked = harness.ask(bus, &ReadStageSnapshot)?;
    let Answered::Yes(snap1) = harness.answer(asked)? else {
        panic!("ReadStageSnapshot must answer");
    };
    assert_eq!(snap1.viewer.active_pin(), Some(&wren_pin_1));
    assert_eq!(
        snap1.viewer.active_target.as_ref().map(|t| &t.selected),
        Some(&ViewerKind::Actor(KindName::new("ichor.viewer.sculpt")))
    );
    assert_eq!(
        harness.state(frame_probe)?.updates.last(),
        Some(&StageFrameUpdate::SetActiveViewerPin(wren_pin_1.clone())),
        "StageBus must direct CorkBoard to display the active per-tab viewer pin"
    );
    assert_eq!(
        harness.state(stage_probe)?.active_events.last(),
        Some(&false),
        "background project Stage must be suspended while viewer actor is active"
    );
    {
        let viewer_state = harness.state(wren_viewer_1)?;
        assert_eq!(viewer_state.opens.len(), 1);
        assert_eq!(viewer_state.opens[0].path, wren_path);
        assert_eq!(viewer_state.opens[0].target, ViewerTargetRef::Blob(wren_ref_v1));
        assert_eq!(viewer_state.opens[0].saved_tag, None);
    }

    // 2. Save studio-local state for wren.sculpt, then open sparrow.sculpt -> gets its OWN independent actor
    // (stage-tab-2) while wren_viewer_1 is suspended with SetViewerActive(false) rather than overwritten!
    harness.tell(wren_viewer_1, &EmitSaveState { path: wren_path.clone(), tag: 0x42 })?;
    run(&mut harness, 8);

    harness.tell(
        bus,
        &StageBusCommand::Viewer(StageViewerAction::OpenFile {
            pane: PaneId::PRIMARY,
            stage: stage1,
            head: head_ref.clone(),
            path: sparrow_path.clone(),
        }),
    )?;
    run(&mut harness, 16);
    assert_eq!(
        harness.state(wren_viewer_1)?.active_events.last(),
        Some(&false),
        "switching to sparrow.sculpt must suspend wren.sculpt's actor with SetViewerActive(false)"
    );
    assert_eq!(
        harness.state(wren_viewer_1)?.opens.len(),
        1,
        "wren.sculpt's actor must never be overwritten by sparrow.sculpt"
    );
    {
        let viewer_state = harness.state(sparrow_viewer)?;
        assert_eq!(viewer_state.opens.len(), 1, "sparrow.sculpt gets its own dedicated actor instance");
        assert_eq!(viewer_state.opens[0].path, sparrow_path);
        assert_eq!(viewer_state.opens[0].target, ViewerTargetRef::Blob(sparrow_ref));
        assert_eq!(viewer_state.active_events.last(), Some(&true));
    }

    // 3. Switch back to wren.sculpt -> resumes wren_viewer_1 cleanly without re-sending OpenTarget, and suspends
    // sparrow_viewer with SetViewerActive(false).
    harness.tell(
        bus,
        &StageBusCommand::Viewer(StageViewerAction::OpenFile {
            pane: PaneId::PRIMARY,
            stage: stage1,
            head: head_ref.clone(),
            path: wren_path.clone(),
        }),
    )?;
    run(&mut harness, 16);
    assert_eq!(harness.state(sparrow_viewer)?.active_events.last(), Some(&false));
    assert_eq!(harness.state(wren_viewer_1)?.active_events.last(), Some(&true));
    assert_eq!(harness.state(wren_viewer_1)?.opens.len(), 1, "resuming open tab preserves live actor without reopen");

    // 4. Close wren.sculpt and re-open it -> allocates fresh StageTabId(3) and restores studio-local saved_state 0x42.
    harness.tell(
        bus,
        &StageBusCommand::Viewer(StageViewerAction::CloseFile {
            pane: PaneId::PRIMARY,
            stage: stage1,
            path: wren_path.clone(),
        }),
    )?;
    run(&mut harness, 12);
    harness.tell(
        bus,
        &StageBusCommand::Viewer(StageViewerAction::OpenFile {
            pane: PaneId::PRIMARY,
            stage: stage1,
            head: head_ref,
            path: wren_path.clone(),
        }),
    )?;
    run(&mut harness, 16);
    {
        let viewer_state = harness.state(wren_viewer_2)?;
        assert_eq!(viewer_state.opens.len(), 1);
        assert_eq!(viewer_state.opens[0].path, wren_path);
        assert_eq!(viewer_state.opens[0].saved_tag, Some(0x42), "studio-local saved_state must round-trip on reopen");
    }

    // 5. Commit a fresh revision of wren.sculpt on project/1 -> ViewerBridge hot-reloads wren_viewer_2.
    let mut batch2 = Batch::new();
    let wren_ref_v2 = batch2.stage(&Blob(to_framed_bytes(&SampleSculptBlob { vertex_count: 999 }).expect("v2")))?;
    let mut entries2 = BTreeMap::new();
    entries2.insert(Name::parse("wren.sculpt").expect("name"), Node::File(wren_ref_v2));
    entries2.insert(Name::parse("sparrow.sculpt").expect("name"), Node::File(sparrow_ref));
    let tree_ref_v2 = batch2.stage(&Tree::new(entries2))?;
    let commit_ref_v2 = batch2.stage(&Commit {
        tree: tree_ref_v2,
        parents: vec![commit_ref_v1],
        message: Str::from_static("update wren sculpt"),
        author: None,
    })?;
    let moved_v2 = Head::<Commit>::new(head_sym).move_to(commit_ref_v2).into_event();
    batch2.event(&moved_v2, Cause::Seed)?;
    let batch2_blob = harness.put(to_bytes(&batch2).expect("encode batch2"))?;
    let appended2 = harness.ask(journal, &Append { expect_head: Seq::new(1), batch: batch2_blob })?;
    let _ = harness.answer(appended2)?;
    run(&mut harness, 20);
    {
        let viewer_state = harness.state(wren_viewer_2)?;
        assert_eq!(
            viewer_state.opens.len(),
            2,
            "branch commit must hot-reload the active viewer with fresh OpenTarget"
        );
        assert_eq!(viewer_state.opens[1].path, wren_path);
        assert_eq!(viewer_state.opens[1].target, ViewerTargetRef::Blob(wren_ref_v2));
    }

    // 6. DeactivatePane (switching back to Stage tab) suspends the viewer and resumes the project Stage.
    harness.tell(bus, &StageBusCommand::Viewer(StageViewerAction::DeactivatePane { pane: PaneId::PRIMARY }))?;
    run(&mut harness, 12);
    assert_eq!(
        harness.state(wren_viewer_2)?.active_events.last(),
        Some(&false),
        "DeactivatePane must suspend the viewer actor"
    );
    assert_eq!(
        harness.state(frame_probe)?.updates.last(),
        Some(&StageFrameUpdate::SetActivePin(stage1)),
        "DeactivatePane must restore the project stage pin on CorkBoard"
    );
    assert_eq!(
        harness.state(stage_probe)?.active_events.last(),
        Some(&true),
        "DeactivatePane must resume the background project Stage"
    );

    Ok(())
}

#[test]
fn viewer_bridge_opens_asset_bundle_unpins_on_last_close_and_falls_back_on_pin_refusal() -> Result<(), Unheard> {
    // Catches broken asset.json bundle directory routing, leaked warm slots after closing the last file tab, or
    // missing calm fallback to BuiltinViewer when CorkBoard refuses to pin an unavailable viewer kind.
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
        .root_with::<ViewerBridge<()>>(ViewerBridgeSettings::default())
        .draws::<(CorkBoard,)>()
        .build()
        .map_err(|error| Unheard::Program(error.to_string()))?;
    let mut harness = Harness::over(built)?;
    let services = Services::none().with::<dyn Vault>(Arc::clone(&vault));
    Steps::engine(harness.host()).set_jobs(Arc::new(Inline::new(Arc::new(services))));
    Steps::engine(harness.host()).set_blocking(Arc::new(InlineBlocking));

    let journal = harness.root::<Journal>();
    let bus = harness.root::<StageBus>();
    run(&mut harness, 8);

    let p1 = ProjectId::new(1);
    let stage1 = StageId::Project(p1);
    let head_ref = HeadRef::Project(p1);
    let mut batch = Batch::new();
    let asset_json_ref = batch.stage(&Blob(br#"{"kind":"character","name":"Wren"}"#.to_vec()))?;
    let mut wren_entries = BTreeMap::new();
    wren_entries.insert(Name::parse("asset.json").expect("name"), Node::File(asset_json_ref));
    let wren_tree_ref = batch.stage(&Tree::new(wren_entries))?;
    let mut chars_entries = BTreeMap::new();
    chars_entries.insert(Name::parse("wren").expect("name"), Node::Directory(wren_tree_ref));
    let chars_tree_ref = batch.stage(&Tree::new(chars_entries))?;
    let mut root_entries = BTreeMap::new();
    root_entries.insert(Name::parse("characters").expect("name"), Node::Directory(chars_tree_ref));
    let root_tree_ref = batch.stage(&Tree::new(root_entries))?;
    let commit_ref = batch.stage(&Commit {
        tree: root_tree_ref,
        parents: Vec::new(),
        message: Str::from_static("add wren bundle"),
        author: None,
    })?;
    let moved = Head::<Commit>::new(head_ref.to_symbol().expect("sym")).move_to(commit_ref).into_event();
    batch.event(&moved, Cause::Seed)?;
    let batch_blob = harness.put(to_bytes(&batch).expect("encode batch"))?;
    let appended = harness.ask(journal, &Append { expect_head: Seq::ZERO, batch: batch_blob })?;
    let _ = harness.answer(appended)?;
    run(&mut harness, 8);

    // 1. Register Character viewer without publishing its WASM module in Library -> CorkBoard refuses PinScreen ->
    // ViewerBridge falls back calmly to BuiltinViewer::Text with a visible fault_notice.
    let char_spec = character_viewer_spec(ViewerOrigin::Studio);
    let bundle_path = TreePath::parse("characters/wren").expect("path");
    harness.tell(bus, &StageBusCommand::Viewer(StageViewerAction::RegisterSpecs { specs: vec![char_spec.clone()] }))?;
    run(&mut harness, 6);
    harness.tell(
        bus,
        &StageBusCommand::Viewer(StageViewerAction::OpenFile {
            pane: PaneId::PRIMARY,
            stage: stage1,
            head: head_ref,
            path: bundle_path.clone(),
        }),
    )?;
    run(&mut harness, 16);

    let asked = harness.ask(bus, &ReadStageSnapshot)?;
    let Answered::Yes(snap_fallback) = harness.answer(asked)? else {
        panic!("ReadStageSnapshot must answer");
    };
    let target = snap_fallback.viewer.active_target.as_ref().expect("active_target populated");
    assert_eq!(
        target.detected_matchers,
        vec![ViewerMatcher::AssetBundle(AssetBundleKind::parse("character").expect("bundle"))]
    );
    assert_eq!(target.selected, ViewerKind::Builtin(BuiltinViewer::Text));
    assert!(target.fault_notice.is_some(), "refused PinScreen must surface a calm fault notice");
    assert_eq!(snap_fallback.viewer.active_slot, None);

    // 2. Now attach a live MockViewer for the Character viewer slot, select it, verify ViewerTargetRef::Tree delivery,
    // and then close the file tab to confirm active_slot and active_target clear cleanly.
    let tab_pin = StageTabId(2).pin_name();
    harness.add_root::<MockViewer>(&2, MockViewerConfig { pin_name: tab_pin })?;
    let mock_viewer = keyed_root::<MockViewer>(&mut harness, 2);
    run(&mut harness, 6);

    harness.tell(
        bus,
        &StageBusCommand::Viewer(StageViewerAction::SelectViewer {
            pane: PaneId::PRIMARY,
            stage: stage1,
            path: bundle_path.clone(),
            viewer: ViewerKind::Actor(char_spec.actor_kind),
        }),
    )?;
    run(&mut harness, 12);
    {
        let viewer_state = harness.state(mock_viewer)?;
        assert_eq!(viewer_state.opens.len(), 1);
        assert_eq!(viewer_state.opens[0].path, bundle_path);
        assert_eq!(viewer_state.opens[0].target, ViewerTargetRef::Tree(wren_tree_ref));
    }

    harness.tell(
        bus,
        &StageBusCommand::Viewer(StageViewerAction::CloseFile {
            pane: PaneId::PRIMARY,
            stage: stage1,
            path: bundle_path,
        }),
    )?;
    run(&mut harness, 12);
    let asked_closed = harness.ask(bus, &ReadStageSnapshot)?;
    let Answered::Yes(snap_closed) = harness.answer(asked_closed)? else {
        panic!("ReadStageSnapshot must answer");
    };
    assert_eq!(snap_closed.viewer.active_slot, None);
    assert_eq!(snap_closed.viewer.active_target, None);

    Ok(())
}

#[test]
#[allow(clippy::too_many_lines, reason = "one viewer bridge followed end to end, each step on the state the last left")]
fn viewer_bridge_probes_active_viewer_sanitizes_context_and_falls_back_on_deadline() -> Result<(), Unheard> {
    // Catches broken StageBus -> ViewerBridge -> ViewerActor ProbePin routing, coordinate loss, unsanitized oversized
    // PinContext payloads, or hanging viewers stalling pin drops past the 150ms deadline (ADR-0007 Phase 2).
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
        .root_with::<ViewerBridge<()>>(ViewerBridgeSettings::default())
        .draws::<(CorkBoard,)>()
        .build()
        .map_err(|error| Unheard::Program(error.to_string()))?;
    let mut harness = Harness::over(built)?;
    let services = Services::none().with::<dyn Vault>(Arc::clone(&vault));
    Steps::engine(harness.host()).set_jobs(Arc::new(Inline::new(Arc::new(services))));
    Steps::engine(harness.host()).set_blocking(Arc::new(InlineBlocking));

    let journal = harness.root::<Journal>();
    let bus = harness.root::<StageBus>();
    run(&mut harness, 8);

    let p1 = ProjectId::new(1);
    let stage1 = StageId::Project(p1);
    let head_ref = HeadRef::Project(p1);
    let mut batch = Batch::new();
    let asset_json_ref = batch.stage(&Blob(br#"{"kind":"character","name":"Wren"}"#.to_vec()))?;
    let mut wren_entries = BTreeMap::new();
    wren_entries.insert(Name::parse("asset.json").expect("name"), Node::File(asset_json_ref));
    let wren_tree_ref = batch.stage(&Tree::new(wren_entries))?;
    let mut root_entries = BTreeMap::new();
    root_entries.insert(Name::parse("wren").expect("name"), Node::Directory(wren_tree_ref));
    let root_tree_ref = batch.stage(&Tree::new(root_entries))?;
    let commit_ref = batch.stage(&Commit {
        tree: root_tree_ref,
        parents: Vec::new(),
        message: Str::from_static("seed wren"),
        author: None,
    })?;
    let moved = Head::<Commit>::new(head_ref.to_symbol().expect("sym")).move_to(commit_ref).into_event();
    batch.event(&moved, Cause::Seed)?;
    let batch_blob = harness.put(to_bytes(&batch).expect("encode batch"))?;
    let appended = harness.ask(journal, &Append { expect_head: Seq::ZERO, batch: batch_blob })?;
    let _ = harness.answer(appended)?;
    run(&mut harness, 8);

    let char_spec = character_viewer_spec(ViewerOrigin::Studio);
    let bundle_path = TreePath::parse("wren").expect("path");
    let tab_pin = StageTabId::FIRST.pin_name();
    harness.add_root::<MockViewer>(&1, MockViewerConfig { pin_name: tab_pin })?;
    let mock_viewer = keyed_root::<MockViewer>(&mut harness, 1);
    run(&mut harness, 6);

    harness.tell(bus, &StageBusCommand::SelectStage(stage1))?;
    harness.tell(bus, &StageBusCommand::Viewer(StageViewerAction::RegisterSpecs { specs: vec![char_spec] }))?;
    harness.tell(
        bus,
        &StageBusCommand::Viewer(StageViewerAction::OpenFile {
            pane: PaneId::PRIMARY,
            stage: stage1,
            head: head_ref,
            path: bundle_path.clone(),
        }),
    )?;
    run(&mut harness, 14);

    // 1. Live viewer answers ProbePin with semantic PinContext at exact viewer-local coordinates.
    let probe_point = Vec2::new(142.0, 88.0);
    let asked = harness.ask(bus, &ProbeActiveViewerPin { pane: PaneId::PRIMARY, point: probe_point })?;
    run(&mut harness, 8);
    let Answered::Yes(reply) = harness.answer(asked)? else {
        panic!("ProbeActiveViewerPin must answer");
    };
    let ctx = reply.context.expect("expected semantic PinContext");
    assert_eq!(ctx.summary.as_str(), "head · Glass");
    assert_eq!(ctx.fields, vec![(Str::from_static("bone"), Str::from_static("head"))]);
    assert_eq!(harness.state(mock_viewer)?.probe_points, vec![probe_point]);

    // 2. Oversized PinContext is clamped to protocol limits and empty keys are stripped.
    harness.tell(mock_viewer, &SetMockProbeMode(MockProbeMode::Oversized))?;
    run(&mut harness, 2);
    let asked_big = harness.ask(bus, &ProbeActiveViewerPin { pane: PaneId::PRIMARY, point: Vec2::new(10.0, 20.0) })?;
    run(&mut harness, 8);
    let Answered::Yes(reply_big) = harness.answer(asked_big)? else {
        panic!("Oversized ProbeActiveViewerPin must answer");
    };
    let big_ctx = reply_big.context.expect("expected sanitized PinContext");
    assert_eq!(big_ctx.summary.len(), MAX_PIN_CONTEXT_SUMMARY_BYTES);
    assert!(big_ctx.fields.len() <= MAX_PIN_CONTEXT_FIELDS);
    assert!(big_ctx.fields.iter().all(|(k, v)| !k.is_empty() && !v.is_empty()));

    // 3. Empty background hit returns context: None cleanly.
    harness.tell(mock_viewer, &SetMockProbeMode(MockProbeMode::Empty))?;
    run(&mut harness, 2);
    let asked_empty = harness.ask(bus, &ProbeActiveViewerPin { pane: PaneId::PRIMARY, point: Vec2::new(1.0, 1.0) })?;
    run(&mut harness, 8);
    let Answered::Yes(reply_empty) = harness.answer(asked_empty)? else {
        panic!("Empty ProbeActiveViewerPin must answer");
    };
    assert_eq!(reply_empty.context, None);

    // 4. Hanging viewer misses the 150ms PROBE_PIN_DEADLINE_MILLIS deadline -> clean fallback to context: None.
    harness.tell(mock_viewer, &SetMockProbeMode(MockProbeMode::Hang))?;
    run(&mut harness, 2);
    let asked_hang = harness.ask(bus, &ProbeActiveViewerPin { pane: PaneId::PRIMARY, point: Vec2::new(50.0, 50.0) })?;
    run(&mut harness, 4);
    harness.advance(Duration::from_millis(u64::from(PROBE_PIN_DEADLINE_MILLIS).saturating_add(50)));
    run(&mut harness, 8);
    let Answered::Yes(reply_hang) = harness.answer(asked_hang)? else {
        panic!("Expired ProbeActiveViewerPin must resolve calmly via ViewerBridge fallback");
    };
    assert_eq!(reply_hang.context, None);

    // 5. After closing the file tab, probing returns None immediately without touching the viewer.
    let probes_before_close = harness.state(mock_viewer)?.probe_points.len();
    harness.tell(
        bus,
        &StageBusCommand::Viewer(StageViewerAction::CloseFile {
            pane: PaneId::PRIMARY,
            stage: stage1,
            path: bundle_path,
        }),
    )?;
    run(&mut harness, 8);
    let asked_closed = harness.ask(bus, &ProbeActiveViewerPin { pane: PaneId::PRIMARY, point: Vec2::new(5.0, 5.0) })?;
    run(&mut harness, 6);
    let Answered::Yes(reply_closed) = harness.answer(asked_closed)? else {
        panic!("Closed-tab ProbeActiveViewerPin must answer immediately");
    };
    assert_eq!(reply_closed.context, None);
    assert_eq!(harness.state(mock_viewer)?.probe_points.len(), probes_before_close);

    Ok(())
}

#[test]
fn bloom_toml_is_treated_as_plain_utf8_text_without_runnable_app_overloading() {
    // Catches regressions reintroducing `bloom.toml` runnable-app overloading (Bloomery ADR-0009): `bloom.toml` files
    // and directories containing `bloom.toml` must resolve as ordinary text/directory targets, never as a synthetic
    // `App (...)` viewer candidate.
    let pong_toml = concat!(
        "id = \"pong\"\n",
        "title = \"Pong\"\n",
        "description = \"Playable Pong\"\n",
        "author = \"Bloomery\"\n",
        "version = \"0.1.0\"\n",
        "min_bloomery_version = \"0.1.0\"\n",
        "mode = \"hybrid\"\n",
        "crate_dir = \".\"\n\n",
        "[entry]\n",
        "pin_name = \"pong\"\n",
        "actor_kind = \"bloomery.pong\"\n",
        "layer = \"board\"\n",
    );

    let nested_path = TreePath::parse("guests/pong/bloom.toml").expect("path");
    let inspected_file = inspect_blob_bytes(&nested_path, pong_toml.as_bytes(), &BTreeSet::new());
    assert!(inspected_file.is_utf8_text);

    let registry = ViewerRegistry::new();
    let prefs = ViewerPrefsStore::new();
    let resolved = registry.resolve(&prefs, StageId::Void, &nested_path, &inspected_file);
    assert_eq!(resolved.selected, ViewerKind::Builtin(BuiltinViewer::Text));
    assert!(resolved.candidates.iter().all(|c| !matches!(c.kind, ViewerKind::Actor(_))));
    assert!(resolved.candidates.iter().any(|c| c.kind == ViewerKind::Builtin(BuiltinViewer::Text)));
    assert!(resolved.candidates.iter().any(|c| c.kind == ViewerKind::Builtin(BuiltinViewer::Hex)));
}

fn minimal_stage_wasm(declared_bytes: &[u8], manifest: &aethereal_bloomery_stage::StageBundleManifest) -> Vec<u8> {
    fn push_leb(out: &mut Vec<u8>, mut value: usize) {
        loop {
            let mut byte = (value & 0x7f) as u8;
            value >>= 7;
            if value != 0 {
                byte |= 0x80;
            }
            out.push(byte);
            if value == 0 {
                break;
            }
        }
    }

    let mut wasm = vec![0x00, 0x61, 0x73, 0x6d, 0x01, 0x00, 0x00, 0x00];
    let stage_bytes = to_bytes(manifest).expect("encode stage bundle manifest");
    for (name, payload) in [
        (aethereal_actor::section::NAME, declared_bytes),
        (aethereal_bloomery_stage::STAGE_SECTION_NAME, stage_bytes.as_slice()),
    ] {
        wasm.push(0);
        let mut section = Vec::new();
        push_leb(&mut section, name.len());
        section.extend_from_slice(name.as_bytes());
        section.extend_from_slice(payload);
        push_leb(&mut wasm, section.len());
        wasm.extend_from_slice(&section);
    }
    wasm
}

#[test]
#[allow(
    clippy::too_many_lines,
    reason = "one viewer bridge followed end to end loading stages/active and opening a matched file"
)]
fn viewer_bridge_loads_active_stages_from_journal_exposing_standalone_stages_and_file_viewers() -> Result<(), Unheard> {
    // Catches ViewerBridge failing to watch `stages/active`, decode `bloomery.stages` custom sections from deployed
    // `.wasm` blobs, expose standalone stages in `StageViewerSnapshot::stages`, or register file-input stages in
    // `ViewerRegistry` (Bloomery ADR-0009 Phase 2).
    use aethereal_bloomery_stage::{ACTIVE_STAGES, StageBundleManifest, StageInputKind, StageManifest, StageSet};
    use aethereal_data::FixedStr;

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
        .root_with::<ViewerBridge<()>>(ViewerBridgeSettings::default())
        .draws::<(CorkBoard,)>()
        .build()
        .map_err(|error| Unheard::Program(error.to_string()))?;
    let mut harness = Harness::over(built)?;
    let services = Services::none().with::<dyn Vault>(Arc::clone(&vault));
    Steps::engine(harness.host()).set_jobs(Arc::new(Inline::new(Arc::new(services))));
    Steps::engine(harness.host()).set_blocking(Arc::new(InlineBlocking));

    let journal = harness.root::<Journal>();
    let bus = harness.root::<StageBus>();
    let p1 = ProjectId::new(1);
    let stage = StageId::Project(p1);
    let head_ref = HeadRef::Project(p1);

    let mock_pin = StageTabId::FIRST.pin_name();
    harness.add_root::<MockViewer>(&1, MockViewerConfig { pin_name: mock_pin.clone() })?;
    let mock_actor = keyed_root::<MockViewer>(&mut harness, 1);
    harness.tell(
        bus,
        &StageBusCommand::SetStageRect(Some(StageRect { x: 240.0, y: 40.0, width: 760.0, height: 640.0 })),
    )?;
    run(&mut harness, 8);

    // Build a synthetic `.wasm` module exporting `MockViewer` as BOTH a BlobKind (`SampleSculptBlob`) stage viewer
    // (tested by opening a framed `.sculpt` file) and a second bundle exporting a standalone stage.
    let sculpt_manifest = StageBundleManifest {
        stages: vec![StageManifest {
            actor_kind: MockViewer::NAME,
            label: Str::from_static("Sculpt Viewer"),
            input: StageInputKind::BlobKind(SampleSculptBlob::KEY),
            supports_probe_pin: true,
        }],
    };
    const MOCK_DECL: &[&aethereal_actor::Declared] = &[aethereal_actor::Declared::of::<MockViewer>()];
    const MOCK_ROOM: usize = aethereal_actor::section::room(MOCK_DECL);
    const MOCK_LEN: usize = aethereal_actor::section::len::<MOCK_ROOM>(MOCK_DECL);
    const MOCK_BYTES: [u8; MOCK_LEN] = aethereal_actor::section::bytes::<MOCK_LEN, MOCK_ROOM>(MOCK_DECL);
    let sculpt_wasm = minimal_stage_wasm(&MOCK_BYTES, &sculpt_manifest);

    // Also include a standalone stage bundle (real Pong wasm when bundled, or synthetic standalone otherwise).
    #[cfg(feature = "bundled")]
    let (standalone_key, standalone_wasm, expected_standalone_kind) = (
        FixedStr::<64>::try_from(crate::runtime::release::PONG_STAGE_KEY).expect("pong key"),
        <aethereal_bloomery_pong::Pong as aethereal_ui::DefaultPin>::WASM.to_vec(),
        aethereal_bloomery_pong::Pong::NAME,
    );
    #[cfg(not(feature = "bundled"))]
    let (standalone_key, standalone_wasm, expected_standalone_kind) = {
        let standalone_manifest = StageBundleManifest {
            stages: vec![StageManifest {
                actor_kind: FailingViewer::NAME,
                label: Str::from_static("Demo Standalone"),
                input: StageInputKind::Standalone,
                supports_probe_pin: false,
            }],
        };
        (
            FixedStr::<64>::try_from("demo-standalone").expect("demo key"),
            {
                const FAIL_DECL: &[&aethereal_actor::Declared] = &[aethereal_actor::Declared::of::<FailingViewer>()];
                const FAIL_ROOM: usize = aethereal_actor::section::room(FAIL_DECL);
                const FAIL_LEN: usize = aethereal_actor::section::len::<FAIL_ROOM>(FAIL_DECL);
                const FAIL_BYTES: [u8; FAIL_LEN] = aethereal_actor::section::bytes::<FAIL_LEN, FAIL_ROOM>(FAIL_DECL);
                minimal_stage_wasm(&FAIL_BYTES, &standalone_manifest)
            },
            FailingViewer::NAME,
        )
    };

    let mut batch = Batch::new();
    let sculpt_wasm_ref = batch.stage(&Blob(sculpt_wasm))?;
    let standalone_wasm_ref = batch.stage(&Blob(standalone_wasm))?;
    let mut stage_set = StageSet::default();
    stage_set.bundles.insert(FixedStr::<64>::try_from("ichor-sculpt").expect("key"), sculpt_wasm_ref);
    stage_set.bundles.insert(standalone_key, standalone_wasm_ref);
    let stage_set_ref = batch.stage(&stage_set)?;
    batch.event(&ACTIVE_STAGES.move_to(stage_set_ref).into_event(), Cause::Seed)?;

    // Also commit a framed `SampleSculptBlob` file on `project/1`.
    let framed = to_framed_bytes(&SampleSculptBlob { vertex_count: 1024 }).expect("framed sculpt");
    let sculpt_blob = batch.stage(&Blob(framed))?;
    let mut root_entries = BTreeMap::new();
    root_entries.insert(Name::parse("hero.sculpt").expect("name"), Node::File(sculpt_blob));
    let tree_ref = batch.stage(&Tree::new(root_entries))?;
    let commit =
        Commit { parents: Vec::new(), tree: tree_ref, message: Str::from_static("add hero sculpt"), author: None };
    let commit_ref = batch.stage(&commit)?;
    let branch_head: Head<Commit> = Head::new(head_ref.to_symbol().expect("head symbol"));
    batch.event(&branch_head.move_to(commit_ref).into_event(), Cause::Seed)?;

    let batch_bytes = to_bytes(&batch).expect("encode batch");
    let blob_handle = harness.put(batch_bytes)?;
    let asked_append = harness.ask(journal, &Append { expect_head: Seq::ZERO, batch: blob_handle })?;
    run(&mut harness, 16);
    assert!(matches!(harness.answer(asked_append)?, Answered::Yes(_)));

    // Trigger ViewerBridge to scan journal heads & load `StageSet` from `ACTIVE_STAGES`.
    harness.tell(
        bus,
        &StageBusCommand::Viewer(StageViewerAction::OpenFile {
            pane: PaneId::PRIMARY,
            stage,
            head: head_ref,
            path: TreePath::parse("hero.sculpt").expect("path"),
        }),
    )?;
    run(&mut harness, 48);

    let asked_snap = harness.ask(bus, &ReadStageSnapshot)?;
    run(&mut harness, 4);
    let Answered::Yes(snap) = harness.answer(asked_snap)? else {
        panic!("ReadStageSnapshot must answer");
    };

    // 1. Both standalone and file-backed stages are surfaced in `StageViewerSnapshot::stages`.
    assert_eq!(snap.viewer.stages.len(), 2, "expected both bundles decoded from stages/active");
    let standalone: Vec<_> = snap.viewer.standalone_stages().collect();
    assert_eq!(standalone.len(), 1);
    assert_eq!(standalone[0].actor_kind, expected_standalone_kind);

    // 2. The file-backed `Sculpt Viewer` stage was automatically registered in `ViewerRegistry` and matched
    //    `hero.sculpt` by its framed `SampleSculptBlob::KEY`!
    let active = snap.viewer.active_target.as_ref().expect("hero.sculpt must be active");
    assert_eq!(active.selected, ViewerKind::Actor(MockViewer::NAME));
    assert_eq!(active.candidates[0].label.as_str(), "Sculpt Viewer");
    assert_eq!(harness.state(mock_actor)?.opens.len(), 1);
    assert_eq!(harness.state(mock_actor)?.opens[0].path, TreePath::parse("hero.sculpt").expect("path"));

    Ok(())
}

#[cfg(feature = "bundled")]
#[test]
fn bundled_pong_and_sandbox_wasm_modules_embed_validated_bloomery_stages_section() {
    // Catches `stage!()` failing to subsume `guest!()`, omitting `bloomery.stages` from real compiled `wasm32`
    // binaries, or drifting from `aethereal.declared` (Bloomery ADR-0009 Phase 1).
    use aethereal_bloomery_pong::Pong;
    use aethereal_bloomery_sandbox::Sandbox;
    use aethereal_bloomery_stage::{StageInputKind, read_stage_manifest};
    use aethereal_ui::DefaultPin;

    let pong_manifest = read_stage_manifest(<Pong as DefaultPin>::WASM)
        .expect("compiled Pong wasm embeds valid bloomery.stages and aethereal.declared");
    assert_eq!(pong_manifest.stages.len(), 1);
    assert_eq!(pong_manifest.stages[0].actor_kind, Pong::NAME);
    assert_eq!(pong_manifest.stages[0].label.as_str(), "Pong");
    assert_eq!(pong_manifest.stages[0].input, StageInputKind::Standalone);
    assert!(!pong_manifest.stages[0].supports_probe_pin);

    let sandbox_manifest = read_stage_manifest(<Sandbox as DefaultPin>::WASM)
        .expect("compiled Sandbox wasm embeds valid bloomery.stages and aethereal.declared");
    assert_eq!(sandbox_manifest.stages.len(), 1);
    assert_eq!(sandbox_manifest.stages[0].actor_kind, Sandbox::NAME);
    assert_eq!(sandbox_manifest.stages[0].label.as_str(), "Particle Sandbox");
    assert_eq!(sandbox_manifest.stages[0].input, StageInputKind::Standalone);
    assert!(!sandbox_manifest.stages[0].supports_probe_pin);
}

#[cfg(feature = "bundled")]
#[test]
#[allow(
    clippy::too_many_lines,
    reason = "end-to-end standalone Stage tabs lifecycle with real Pong and Sandbox actors"
)]
fn viewer_bridge_opens_multiple_independent_standalone_stage_tabs_with_isolated_control_and_unpin()
-> Result<(), Unheard> {
    // Catches broken 1-tab = 1-actor standalone Stage instancing: opening two Pong tabs and one Sandbox tab must
    // spawn three separate CorkBoard actors, suspend background tabs with SetActive(false), isolate ControlStageTab
    // commands to the targeted tab, and unpin only the closed tab on CloseStageTab (Bloomery ADR-0009 Phase 2B).
    use aethereal_bloomery_pong::Pong;
    use aethereal_bloomery_sandbox::Sandbox;
    use aethereal_bloomery_stage::{ACTIVE_STAGES, StageSet};
    use aethereal_data::FixedStr;
    use aethereal_library::PublishBytes;
    use aethereal_ui::DefaultPin;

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
        .root_with::<ViewerBridge<()>>(ViewerBridgeSettings::default())
        .draws::<(CorkBoard,)>()
        .build()
        .map_err(|error| Unheard::Program(error.to_string()))?;
    let mut harness = Harness::over(built)?;
    let services = Services::none().with::<dyn Vault>(Arc::clone(&vault));
    Steps::engine(harness.host()).set_jobs(Arc::new(Inline::new(Arc::new(services))));
    Steps::engine(harness.host()).set_blocking(Arc::new(InlineBlocking));

    let journal = harness.root::<Journal>();
    let library = harness.root::<Library>();
    let bus = harness.root::<StageBus>();
    let board = harness.root::<CorkBoard>();

    harness.add_root::<FrameProbe>(&(), FrameProbeConfig)?;
    let frame_probe = harness.root::<FrameProbe>();
    harness.tell(
        bus,
        &StageBusCommand::SetStageRect(Some(StageRect { x: 240.0, y: 40.0, width: 760.0, height: 640.0 })),
    )?;

    let open_lib = harness.ask(library, &aethereal_library::Defaults { modules: Vec::new() })?;
    run(&mut harness, 8);
    let _ = harness.answer(open_lib)?;
    harness.settle();

    let pong_wasm = <Pong as DefaultPin>::WASM.to_vec();
    let sandbox_wasm = <Sandbox as DefaultPin>::WASM.to_vec();
    let pong_handle = harness.put(pong_wasm.clone())?;
    let sandbox_handle = harness.put(sandbox_wasm.clone())?;
    let pub_asked = harness.ask(library, &PublishBytes { modules: vec![pong_handle, sandbox_handle] })?;
    run(&mut harness, 12);
    match harness.answer(pub_asked)? {
        Answered::Yes(aethereal_library::BytesPublished::Published { .. }) => {}
        other => panic!("Library must publish Pong & Sandbox, got: {other:?}"),
    }

    let mut batch = Batch::new();
    let pong_ref = batch.stage(&Blob(pong_wasm))?;
    let sandbox_ref = batch.stage(&Blob(sandbox_wasm))?;
    let mut stage_set = StageSet::default();
    stage_set
        .bundles
        .insert(FixedStr::<64>::try_from(crate::runtime::release::PONG_STAGE_KEY).expect("pong key"), pong_ref);
    stage_set.bundles.insert(
        FixedStr::<64>::try_from(crate::runtime::release::SANDBOX_STAGE_KEY).expect("sandbox key"),
        sandbox_ref,
    );
    let set_ref = batch.stage(&stage_set)?;
    batch.event(&ACTIVE_STAGES.move_to(set_ref).into_event(), Cause::Seed)?;
    let batch_blob = harness.put(to_bytes(&batch).expect("encode batch"))?;
    let appended = harness.ask(journal, &Append { expect_head: Seq::ZERO, batch: batch_blob })?;
    run(&mut harness, 16);
    assert!(matches!(harness.answer(appended)?, Answered::Yes(_)));
    run(&mut harness, 16);

    for kind in [Pong::NAME, Pong::NAME, Sandbox::NAME] {
        harness.tell(
            bus,
            &StageBusCommand::Viewer(StageViewerAction::OpenStage { pane: PaneId::PRIMARY, actor_kind: kind }),
        )?;
        run(&mut harness, 16);
    }

    let asked1 = harness.ask(bus, &ReadStageSnapshot)?;
    run(&mut harness, 4);
    let Answered::Yes(snap1) = harness.answer(asked1)? else {
        panic!("ReadStageSnapshot must answer");
    };
    assert_eq!(snap1.viewer.open_stages.len(), 3, "three independent standalone stage tabs must be open");
    let tab1 = snap1.viewer.open_stages[0].tab_id;
    let tab2 = snap1.viewer.open_stages[1].tab_id;
    let tab3 = snap1.viewer.open_stages[2].tab_id;
    assert_ne!(tab1, tab2);
    assert_ne!(tab2, tab3);
    assert_eq!(snap1.viewer.active_stage_tab, Some(tab3), "open_stages: {:?}", snap1.viewer.open_stages);
    assert!(!snap1.viewer.open_stages[0].active);
    assert!(!snap1.viewer.open_stages[1].active);
    assert!(snap1.viewer.open_stages[2].active);
    assert_eq!(snap1.viewer.active_pin(), Some(&tab3.pin_name()));
    assert_eq!(
        harness.state(frame_probe)?.updates.last(),
        Some(&StageFrameUpdate::SetActiveViewerPin(tab3.pin_name())),
    );
    let list1 = harness.ask(board, &aethereal_ui::ListScreens)?;
    run(&mut harness, 4);
    let Answered::Yes(listed1) = harness.answer(list1)? else {
        panic!("ListScreens must answer");
    };
    assert_eq!(listed1.screens.len(), 3, "three independent CorkBoard actors must be pinned");

    harness.tell(
        bus,
        &StageBusCommand::Viewer(StageViewerAction::SelectStageTab { pane: PaneId::PRIMARY, tab_id: tab1 }),
    )?;
    run(&mut harness, 10);
    harness.tell(
        bus,
        &StageBusCommand::Viewer(StageViewerAction::ControlStageTab {
            pane: PaneId::PRIMARY,
            tab_id: tab1,
            control: StageControl::SetPaused(true),
        }),
    )?;
    run(&mut harness, 12);

    let asked2 = harness.ask(bus, &ReadStageSnapshot)?;
    run(&mut harness, 4);
    let Answered::Yes(snap2) = harness.answer(asked2)? else {
        panic!("ReadStageSnapshot must answer");
    };
    assert_eq!(snap2.viewer.active_stage_tab, Some(tab1));
    assert!(snap2.viewer.open_stages.iter().find(|t| t.tab_id == tab1).expect("tab1").paused);
    assert!(!snap2.viewer.open_stages.iter().find(|t| t.tab_id == tab2).expect("tab2").paused);

    harness.tell(
        bus,
        &StageBusCommand::Viewer(StageViewerAction::CloseStageTab { pane: PaneId::PRIMARY, tab_id: tab1 }),
    )?;
    run(&mut harness, 12);

    let asked3 = harness.ask(bus, &ReadStageSnapshot)?;
    run(&mut harness, 4);
    let Answered::Yes(snap3) = harness.answer(asked3)? else {
        panic!("ReadStageSnapshot must answer");
    };
    assert_eq!(snap3.viewer.open_stages.len(), 2);
    assert!(snap3.viewer.open_stages.iter().all(|t| t.tab_id != tab1));
    let list2 = harness.ask(board, &aethereal_ui::ListScreens)?;
    run(&mut harness, 4);
    let Answered::Yes(listed2) = harness.answer(list2)? else {
        panic!("ListScreens must answer");
    };
    assert_eq!(listed2.screens.len(), 2, "closing tab 1 must immediately unpin only its actor");

    Ok(())
}

#[cfg(feature = "bundled")]
#[test]
fn bundled_ichor_wasm_embeds_character_and_sculpt_stages_without_internal_helpers() {
    // Catches multi-stage `stages!(CharacterViewer, SculptViewer; helpers: ...)` failing to emit both file-backed
    // stages in `bloomery.stages`, drifting from `SculptContents::KEY` / `AssetBundle("character")`, or leaking
    // internal helper actors (`Stage`, `Performer`, `Baker`, `BakeWorker`) into the stage manifest (ADR-0009 Phase 3).
    use aethereal_bloomery_ichor::{CharacterViewer, SculptViewer};
    use aethereal_bloomery_stage::{StageInputKind, read_stage_manifest};
    use aethereal_ichor_mesh::SculptContents;

    let wasm = aethereal_bloomery_ichor::wasm();
    let section_bytes = aethereal_bloomery_program::read_wasm_section(wasm, aethereal_actor::section::NAME)
        .expect("compiled Ichor wasm embeds aethereal.declared")
        .expect("aethereal.declared section present");
    let mut budget = aethereal_data::Budget::new(1 << 20);
    let declared = aethereal_actor::section::read(section_bytes, &mut budget).expect("valid aethereal.declared");
    for helper in ["ichor.render.stage", "ichor.render.performer", "ichor.mesh.baker", "ichor.mesh.bake_worker"] {
        assert!(
            declared.iter().any(|entry| entry.name.as_str() == helper),
            "internal helper {helper} must still be declared in aethereal.declared",
        );
    }

    let manifest = read_stage_manifest(wasm)
        .expect("compiled Ichor wasm embeds valid bloomery.stages matching aethereal.declared");
    assert_eq!(manifest.stages.len(), 2, "only CharacterViewer and SculptViewer belong in bloomery.stages");

    assert_eq!(manifest.stages[0].actor_kind, CharacterViewer::NAME);
    assert_eq!(manifest.stages[0].label.as_str(), "Ichor Character Viewer");
    assert_eq!(
        manifest.stages[0].input,
        StageInputKind::AssetBundle(AssetBundleKind::parse("character").expect("character bundle kind")),
    );
    assert!(manifest.stages[0].supports_probe_pin);

    assert_eq!(manifest.stages[1].actor_kind, SculptViewer::NAME);
    assert_eq!(manifest.stages[1].label.as_str(), "Ichor Sculpt Viewer");
    assert_eq!(manifest.stages[1].input, StageInputKind::BlobKind(<SculptContents as Kind>::KEY));
    assert!(manifest.stages[1].supports_probe_pin);
}

#[cfg(feature = "bundled")]
#[test]
#[allow(
    clippy::too_many_lines,
    reason = "end-to-end ViewerBridge discovery, pinning, and ProbePin for real compiled Ichor stages"
)]
fn viewer_bridge_discovers_and_pins_real_ichor_character_and_sculpt_stages_from_active_stages() -> Result<(), Unheard> {
    // Catches ViewerBridge failing to discover multi-stage file viewers from `ACTIVE_STAGES` (`bloomery.stages`),
    // failing to pin real compiled `CharacterViewer` / `SculptViewer` WASM actors on `CorkBoard`, or failing to
    // round-trip `ProbePin` semantic context through `Stage::on_probe_pin` (ADR-0009 Phase 3).
    use aethereal_bloomery_ichor::{CharacterViewer, SculptViewer};
    use aethereal_bloomery_stage::{ACTIVE_STAGES, StageSet};
    use aethereal_data::FixedStr;
    use aethereal_ichor_mesh::SculptContents;
    use aethereal_library::PublishBytes;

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
        .root_with::<ViewerBridge<()>>(ViewerBridgeSettings::default())
        .draws::<(CorkBoard,)>()
        .build()
        .map_err(|error| Unheard::Program(error.to_string()))?;
    let mut harness = Harness::over(built)?;
    let services = Services::none().with::<dyn Vault>(Arc::clone(&vault));
    Steps::engine(harness.host()).set_jobs(Arc::new(Inline::new(Arc::new(services))));
    Steps::engine(harness.host()).set_blocking(Arc::new(InlineBlocking));

    let journal = harness.root::<Journal>();
    let library = harness.root::<Library>();
    let bus = harness.root::<StageBus>();
    let board = harness.root::<CorkBoard>();

    harness.tell(
        bus,
        &StageBusCommand::SetStageRect(Some(StageRect { x: 240.0, y: 40.0, width: 760.0, height: 640.0 })),
    )?;

    let open_lib = harness.ask(library, &aethereal_library::Defaults { modules: Vec::new() })?;
    run(&mut harness, 8);
    let _ = harness.answer(open_lib)?;
    harness.settle();

    // Publish real compiled Ichor multi-stage WASM into Library.
    let ichor_wasm = aethereal_bloomery_ichor::wasm().to_vec();
    let ichor_handle = harness.put(ichor_wasm.clone())?;
    let pub_asked = harness.ask(library, &PublishBytes { modules: vec![ichor_handle] })?;
    run(&mut harness, 12);
    match harness.answer(pub_asked)? {
        Answered::Yes(aethereal_library::BytesPublished::Published { .. }) => {}
        other => panic!("Library must publish Ichor WASM, got: {other:?}"),
    }

    // Seed ACTIVE_STAGES with the Ichor bundle AND a project branch containing `wren/asset.json` and `head.sculpt`.
    let mut batch = Batch::new();
    let ichor_ref = batch.stage(&Blob(ichor_wasm))?;
    let mut stage_set = StageSet::default();
    stage_set
        .bundles
        .insert(FixedStr::<64>::try_from(crate::runtime::release::ICHOR_STAGE_KEY).expect("ichor key"), ichor_ref);
    let set_ref = batch.stage(&stage_set)?;
    batch.event(&ACTIVE_STAGES.move_to(set_ref).into_event(), Cause::Seed)?;

    let manifest = aethereal_ichor_asset::AssetManifest {
        id: aethereal_ichor_asset::AssetId(aethereal_data::Digest::of(b"wren")),
        name: Str::from_static("Wren"),
        kind: aethereal_ichor_asset::AssetKind::Character,
        tags: Vec::new(),
        rig_family: Some(aethereal_ichor_asset::RigFamily::Humanoid),
        slots: aethereal_ichor_asset::AssetSlots::default(),
    };
    let asset_json =
        aethereal_ichor_asset::encode_manifest_json(&manifest).expect("encode AssetManifest JSON").as_bytes().to_vec();
    let asset_json_ref = batch.stage(&Blob(asset_json))?;
    let sculpt_contents = SculptContents {
        bones: vec![Str::from_static("root")],
        expressions: vec![Str::from_static("smile")],
        pieces: Vec::new(),
        blocks: Vec::new(),
    };
    let framed_sculpt = to_framed_bytes(&sculpt_contents).expect("frame SculptContents");
    let sculpt_ref = batch.stage(&Blob(framed_sculpt))?;

    let mut char_entries = BTreeMap::new();
    char_entries
        .insert(Name::parse(aethereal_ichor_asset::MANIFEST_FILE).expect("manifest name"), Node::File(asset_json_ref));
    let char_tree_ref = batch.stage(&Tree::new(char_entries))?;

    let mut root_entries = BTreeMap::new();
    root_entries.insert(Name::parse("wren").expect("wren dir"), Node::Directory(char_tree_ref));
    root_entries.insert(Name::parse("head.sculpt").expect("sculpt file"), Node::File(sculpt_ref));
    let root_tree_ref = batch.stage(&Tree::new(root_entries))?;

    let commit_ref = batch.stage(&Commit {
        parents: Vec::new(),
        tree: root_tree_ref,
        author: Some(Str::from_static("test")),
        message: Str::from_static("seed ichor assets"),
    })?;
    let branch_head = HeadRef::Branch(Str::from_static("main"));
    let journal_head = Head::<Commit>::new(branch_head.to_symbol().expect("valid head"));
    batch.event(&journal_head.move_to(commit_ref).into_event(), Cause::Seed)?;

    let batch_blob = harness.put(to_bytes(&batch).expect("encode batch"))?;
    let appended = harness.ask(journal, &Append { expect_head: Seq::ZERO, batch: batch_blob })?;
    run(&mut harness, 16);
    assert!(matches!(harness.answer(appended)?, Answered::Yes(_)));
    run(&mut harness, 16);

    // Verify ViewerBridge discovered both Ichor viewers from ACTIVE_STAGES (`bloomery.stages`).
    let snap_ask = harness.ask(bus, &ReadStageSnapshot)?;
    run(&mut harness, 4);
    let Answered::Yes(snap) = harness.answer(snap_ask)? else {
        panic!("ReadStageSnapshot must answer");
    };
    assert!(
        snap.viewer.registered.iter().any(|spec| spec.actor_kind == CharacterViewer::NAME),
        "CharacterViewer must be discovered from ACTIVE_STAGES: {:?}",
        snap.viewer.registered,
    );
    assert!(
        snap.viewer.registered.iter().any(|spec| spec.actor_kind == SculptViewer::NAME),
        "SculptViewer must be discovered from ACTIVE_STAGES: {:?}",
        snap.viewer.registered,
    );

    // 1. Open `wren` character bundle and verify CharacterViewer pins and answers ProbePin.
    let project = StageId::Project(ProjectId::new(1));
    harness.tell(
        bus,
        &StageBusCommand::Viewer(StageViewerAction::OpenFile {
            pane: PaneId::PRIMARY,
            stage: project,
            head: branch_head.clone(),
            path: TreePath::parse("wren").expect("wren path"),
        }),
    )?;
    run(&mut harness, 48);

    let after_char_ask = harness.ask(bus, &ReadStageSnapshot)?;
    run(&mut harness, 4);
    let Answered::Yes(after_char) = harness.answer(after_char_ask)? else {
        panic!("ReadStageSnapshot after char open");
    };
    let char_resolved = after_char.viewer.active_target.as_ref().expect("character resolved");
    assert_eq!(char_resolved.selected, ViewerKind::Actor(CharacterViewer::NAME));

    let probe_char = harness
        .ask(bus, &ProbeActiveViewerPin { pane: PaneId::PRIMARY, point: aethereal_math::Vec2::new(120.0, 80.0) })?;
    run(&mut harness, 12);
    let Answered::Yes(char_reply) = harness.answer(probe_char)? else {
        panic!("expected ProbePin reply from CharacterViewer");
    };
    let char_ctx = char_reply.context.expect("CharacterViewer returned semantic PinContext");
    assert!(
        char_ctx.summary.as_str().contains("Wren"),
        "expected Wren in summary: {:?} fields: {:?}",
        char_ctx.summary,
        char_ctx.fields
    );
    assert!(char_ctx.summary.as_str().contains("Humanoid"), "expected Humanoid in summary: {:?}", char_ctx.summary);

    // 2. Open `head.sculpt` alongside `wren` and verify SculptViewer pins as a second independent actor.
    harness.tell(
        bus,
        &StageBusCommand::Viewer(StageViewerAction::OpenFile {
            pane: PaneId::PRIMARY,
            stage: project,
            head: branch_head,
            path: TreePath::parse("head.sculpt").expect("sculpt path"),
        }),
    )?;
    run(&mut harness, 48);

    let after_sculpt_ask = harness.ask(bus, &ReadStageSnapshot)?;
    run(&mut harness, 4);
    let Answered::Yes(after_sculpt) = harness.answer(after_sculpt_ask)? else {
        panic!("ReadStageSnapshot after sculpt open");
    };
    let sculpt_resolved = after_sculpt.viewer.active_target.as_ref().expect("sculpt resolved");
    assert_eq!(sculpt_resolved.selected, ViewerKind::Actor(SculptViewer::NAME));

    let probe_sculpt = harness
        .ask(bus, &ProbeActiveViewerPin { pane: PaneId::PRIMARY, point: aethereal_math::Vec2::new(64.0, 64.0) })?;
    run(&mut harness, 12);
    let Answered::Yes(sculpt_reply) = harness.answer(probe_sculpt)? else {
        panic!("expected ProbePin reply from SculptViewer");
    };
    let sculpt_ctx = sculpt_reply.context.expect("SculptViewer returned semantic PinContext");
    assert!(
        sculpt_ctx.fields.iter().any(|(k, v)| k.as_str() == "bones" && v.as_str() == "1"),
        "SculptViewer PinContext must report decoded bones count: {:?}",
        sculpt_ctx.fields,
    );

    let list_ask = harness.ask(board, &aethereal_ui::ListScreens)?;
    run(&mut harness, 4);
    let Answered::Yes(listed) = harness.answer(list_ask)? else {
        panic!("ListScreens reply");
    };
    assert_eq!(
        listed.screens.len(),
        2,
        "both CharacterViewer and SculptViewer remain pinned as separate per-tab actors"
    );

    Ok(())
}
