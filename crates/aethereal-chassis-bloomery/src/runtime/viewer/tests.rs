//! Unit and actor integration tests for ADR-0007 file viewer inspection, studio-local preferences, 4-tier OS-style
//! default resolution, and `Viewers` <-> `StageBus` <-> `Files` <-> `Screens` warm-slot lifecycle.

#![allow(clippy::disallowed_methods, reason = "viewer prefs persistence tests read/write temporary files")]

use super::inspect::{InspectedTarget, UTF8_SNIFF_BYTES, inspect_blob_bytes, inspect_directory_manifest};
use super::prefs::save;
use super::prefs::{MAX_SAVED_STATE_ENTRIES, ViewerPrefsStore};
use super::registry::ViewerRegistry;
use super::*;
use crate::runtime::ACTIVE_REACTORS;
use crate::runtime::release::bundled_views_wasm;
use crate::runtime::tests::booting::BenchFilesSettings;
use crate::runtime::vfs::JournalMount;
use crate::tests::{Bench, run, ticks_of, window_of};
use aethereal_actor::{
    Answered, Beginning, Fault, Held, Prepare, Render, Reply, Services, Tick, Turn, actor, path, path_as,
};
use aethereal_bloomery_journal::harness::commit as commit_batch;
use aethereal_bloomery_journal::memory::Memory;
use aethereal_bloomery_journal::{Batch, Blob, Cause, Head, HeadRef, Journal, ProjectId, StageId, Vault};
use aethereal_bloomery_journal::{Ref, Seq, Symbol};
use aethereal_bloomery_reactor::{QueryView, ReactorSet, Reactors, View as _, ViewQueried, ViewRef};
use aethereal_bloomery_stage::{ACTIVE_STAGES, StageSet};
use aethereal_bloomery_stage::{
    BuiltinViewer, FileExtension, MAX_PIN_CONTEXT_FIELDS, MAX_PIN_CONTEXT_SUMMARY_BYTES, MAX_VIEWER_STATE_BYTES,
    OpenReason, OpenTarget, PROBE_PIN_DEADLINE_MILLIS, PaneId, PinContext, ProbeActiveViewerPin, ProbePin,
    ProbePinReply, ReadViewerSnapshot, SaveViewerState, SetViewerActive, SetViewerRect, StageBus, StageBusCommand,
    StageControl, StageFrameUpdate, StagePlayback, StageRect, StageTabId, SubscribeFrameBridge, SubscribeStage,
    SubscribeViewer, SubscribeViewers, ViewerAction, ViewerDefaultScope, ViewerGuest, ViewerKind, ViewerMatcher,
    ViewerOrigin, ViewerSnapshot, ViewerSpec, ViewerTargetKind, ViewerViewport,
};
use aethereal_bloomery_tree::BranchMount;
use aethereal_bloomery_tree::{Commit, Name, Node, Tree, TreePath};
use aethereal_bloomery_views::{BranchQuery, BranchView, GenesisQuery, GenesisView};
use aethereal_chassis_headless::guest::Runtime;
use aethereal_chassis_headless::scratch::Scratch;
use aethereal_daemons::{Daemons, DaemonsTools};
use aethereal_data::{ActorPath, Bound, Kind, KindName, PathSegment, Plain, Str, to_framed_bytes};
use aethereal_data::{FilePath, FixedStr, to_bytes};
use aethereal_files::{Files, Mount};
use aethereal_library::{BytesPublished, Library, PublishBytes};
use aethereal_math::Vec2;
use aethereal_render::Renderer;
use aethereal_substrate::Host;
use aethereal_substrate::harness::{Harness, Steps, Unheard};
use aethereal_substrate::{EngineSettings, Inline, InlineBlocking};
use aethereal_tools::{Toolbox, Tools};
use aethereal_ui::{
    BoardInspectReply, BoardReply, InspectBoardScreen, PinName, PinScreen, Screens, ScreensTools, Unpin,
};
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
        supports_playback: false,
        origin,
    }
}

fn character_viewer_spec(origin: ViewerOrigin) -> ViewerSpec {
    ViewerSpec {
        actor_kind: KindName::new("ichor.viewer.character"),
        label: Str::from_static("3D Character"),
        matchers: vec![ViewerMatcher::Kind(aethereal_ichor_asset::CharacterManifest::KEY)],
        supports_probe_pin: true,
        supports_playback: false,
        origin,
    }
}

fn alt_sculpt_viewer_spec(origin: ViewerOrigin) -> ViewerSpec {
    ViewerSpec {
        actor_kind: KindName::new("ichor.viewer.wireframe"),
        label: Str::from_static("Wireframe Inspector"),
        matchers: vec![ViewerMatcher::Extension(FileExtension::parse("sculpt").expect("valid ext"))],
        supports_probe_pin: false,
        supports_playback: false,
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
fn inspect_blob_extracts_inner_kind_from_envelopes_and_truncated_prefixes() {
    // Catches persisted `Envelope` files (both complete and truncated to the 4 KiB sniff cap) failing to route by
    // their inner `KindKey`.
    use aethereal_data::to_envelope_bytes;

    #[derive(Debug, Plain)]
    #[kind(name = "bloomery.test.large_envelope")]
    struct LargeEnvelopeBlob {
        payload: Vec<u8>,
    }

    let known = BTreeSet::from([SampleSculptBlob::KEY, LargeEnvelopeBlob::KEY]);

    let small = to_envelope_bytes(&SampleSculptBlob { vertex_count: 1024 }).expect("encode small envelope");
    let inspected_small = inspect_blob_bytes(&TreePath::parse("assets/slot.bin").expect("path"), &small, &known);
    assert_eq!(
        inspected_small.matchers,
        vec![
            ViewerMatcher::Kind(SampleSculptBlob::KEY),
            ViewerMatcher::AnyEnvelope,
            ViewerMatcher::Extension(FileExtension::parse("bin").expect("bin")),
        ]
    );

    let large = to_envelope_bytes(&LargeEnvelopeBlob { payload: vec![7_u8; UTF8_SNIFF_BYTES * 2] })
        .expect("encode large envelope");
    assert!(large.len() > UTF8_SNIFF_BYTES);
    let prefix = &large[..UTF8_SNIFF_BYTES];
    let inspected_large = inspect_blob_bytes(&TreePath::parse("assets/large.bin").expect("path"), prefix, &known);
    assert_eq!(
        inspected_large.matchers,
        vec![
            ViewerMatcher::Kind(LargeEnvelopeBlob::KEY),
            ViewerMatcher::AnyEnvelope,
            ViewerMatcher::Extension(FileExtension::parse("bin").expect("bin")),
        ]
    );

    // An Envelope whose inner KindKey is not registered by any specialized viewer still emits `AnyEnvelope`.
    let empty_known = BTreeSet::new();
    let inspected_generic =
        inspect_blob_bytes(&TreePath::parse("assets/materials.bin").expect("path"), &small, &empty_known);
    assert_eq!(
        inspected_generic.matchers,
        vec![ViewerMatcher::AnyEnvelope, ViewerMatcher::Extension(FileExtension::parse("bin").expect("bin"))]
    );
}

#[test]
fn inspect_blob_and_directory_match_binary_ichor_manifest_by_kind_key() {
    // Catches binary `Envelope<CharacterManifest>` files or directories containing `ichor.asset.bin` failing to
    // dispatch directly through `ViewerMatcher::Kind(CharacterManifest::KEY)`.
    let manifest = aethereal_ichor_asset::AssetManifest {
        id: aethereal_ichor_asset::AssetId(aethereal_data::Digest::of(b"hero")),
        name: Str::from_static("Hero"),
        kind: aethereal_ichor_asset::AssetKind::Character,
        tags: Vec::new(),
        rig_family: aethereal_ichor_asset::RigBinding::Family(aethereal_ichor_asset::RigFamily::Humanoid),
        slots: aethereal_ichor_asset::AssetSlots::default(),
    };
    let bytes = aethereal_ichor_asset::encode_manifest(&manifest).expect("encode binary manifest");
    let known_keys = BTreeSet::from([aethereal_ichor_asset::CharacterManifest::KEY]);
    let bin = ViewerMatcher::Extension(FileExtension::parse("bin").expect("ext"));
    let character = ViewerMatcher::Kind(aethereal_ichor_asset::CharacterManifest::KEY);

    for path in ["wren/ichor.asset.bin", "ichor.asset.bin"] {
        let inspected = inspect_blob_bytes(&TreePath::parse(path).expect("path"), &bytes, &known_keys);
        assert!(!inspected.is_utf8_text);
        assert_eq!(inspected.matchers, vec![character.clone(), ViewerMatcher::AnyEnvelope, bin.clone()], "{path}");
    }

    let dir_inspected = inspect_directory_manifest(Some(&bytes), &known_keys);
    assert_eq!(dir_inspected.matchers, vec![character]);
    assert!(inspect_directory_manifest(None, &known_keys).matchers.is_empty());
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

    let json = store.to_json_string().expect("the preferences write as JSON");
    save(&prefs_path, json.as_bytes()).expect("save viewer-prefs.json");
    let loaded = ViewerPrefsStore::load(&prefs_path).expect("the preferences read back");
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
        matchers: vec![ViewerMatcher::Kind(aethereal_ichor_asset::CharacterManifest::KEY)],
        is_utf8_text: false,
    };
    let bundle_path = TreePath::parse("characters/wren").expect("path");
    assert_eq!(
        registry.resolve(&prefs, stage1, &bundle_path, &bundle_inspected).selected,
        ViewerKind::Actor(KindName::new("ichor.viewer.character"))
    );
    assert_eq!(
        registry.resolve(&prefs, stage2, &bundle_path, &bundle_inspected).selected,
        ViewerKind::Builtin(BuiltinViewer::Hex)
    );
}

#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.viewer.test_frame_probe_config")]
struct FrameProbeConfig;

#[derive(Debug, Default, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.viewer.test_frame_probe_pin")]
enum FrameProbePin {
    #[default]
    None,
    Pinned(PinName),
}

#[derive(Debug, Default, Clone, PartialEq, Plain)]
#[kind(name = "bloomery.viewer.test_frame_probe")]
struct FrameProbe {
    updates: Vec<StageFrameUpdate>,
    stage_pin: StageId,
    viewer_pin: FrameProbePin,
}

impl FrameProbe {
    fn active_viewer_pin(&self) -> Option<&PinName> {
        match &self.viewer_pin {
            FrameProbePin::None => None,
            FrameProbePin::Pinned(pin) => Some(pin),
        }
    }

    fn effective_stage_pin(&self) -> Option<StageId> {
        match &self.viewer_pin {
            FrameProbePin::Pinned(_) => None,
            FrameProbePin::None => Some(self.stage_pin),
        }
    }
}

#[actor(depends(StageBus, Viewers<()>))]
impl FrameProbe {
    fn begin(_: FrameProbeConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        turn.to(path::<StageBus>(())).send(&SubscribeFrameBridge)?;
        turn.to(path::<Viewers<()>>(())).send(&SubscribeViewers)?;
        Ok(Self::default())
    }

    #[tell]
    fn on_update(&mut self, update: StageFrameUpdate) -> Result<(), Fault> {
        if let StageFrameUpdate::SetActivePin(stage) = update {
            self.stage_pin = stage;
        }
        self.updates.push(update);
        Ok(())
    }

    #[tell]
    fn on_viewer_snapshot(&mut self, snapshot: ViewerSnapshot) -> Result<(), Fault> {
        self.viewer_pin = match snapshot.active_pin() {
            Some(pin) => FrameProbePin::Pinned(pin.clone()),
            None => FrameProbePin::None,
        };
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
    path: FilePath,
    tag: u8,
}

#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.viewer.test_recorded_open")]
struct RecordedOpen {
    mount: Mount,
    path: FilePath,
    kind: ViewerTargetKind,
    reason: OpenReason,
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

#[actor(key = u64, depends(Viewers as ViewerGuest))]
impl MockViewer {
    fn begin(config: MockViewerConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        turn.to(path_as::<Viewers, ViewerGuest>(())).send(&SubscribeViewer { pin_name: config.pin_name })?;
        Ok(Self::default())
    }

    #[tell]
    fn on_open(&mut self, open: OpenTarget, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let saved_tag = open.saved_state.as_ref().and_then(|bytes| turn.read(bytes).first().copied());
        self.opens.push(RecordedOpen {
            mount: open.mount,
            path: open.path,
            kind: open.kind,
            reason: open.reason,
            saved_tag,
        });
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
        turn.to(path_as::<Viewers, ViewerGuest>(())).send(&msg)?;
        Ok(())
    }

    #[tell]
    #[allow(clippy::unused_self, reason = "actor handler takes &mut self")]
    fn emit_save(&mut self, req: EmitSaveState, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Ok(blob) = turn.put(vec![req.tag, 0x55]) else {
            return Ok(());
        };
        turn.to(path_as::<Viewers, ViewerGuest>(())).send(&SaveViewerState { path: req.path, state: blob })?;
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

/// Deploys both `GenesisView` and `BranchView` in `ACTIVE_REACTORS` and settles until `Viewers` is subscribed.
fn deploy_views(harness: &mut Harness<Bench>) -> Result<Seq, Unheard> {
    let mut batch = Batch::new();
    let bundle = batch.stage(&Blob(bundled_views_wasm().expect("the views are bundled").to_vec()))?;
    let mut reactors = ReactorSet::default();
    reactors.views.insert(GenesisView::NAME, ViewRef { bundle, name: GenesisView::NAME });
    reactors.views.insert(BranchView::NAME, ViewRef { bundle, name: BranchView::NAME });
    reactors.views.insert(
        aethereal_bloomery_views::ReviewView::NAME,
        ViewRef { bundle, name: aethereal_bloomery_views::ReviewView::NAME },
    );
    let reactors = batch.stage(&reactors)?;
    batch.event(&ACTIVE_REACTORS.move_to(reactors).into_event(), Cause::Seed)?;
    let seq = commit_batch(harness, &batch)?.head;

    harness.wait_until(|harness| {
        harness.settle_blocking();
        let reactors = harness.root::<Reactors>();
        let branch_q = harness.put(to_bytes(&BranchQuery::All)?)?;
        let branch_ask = harness.ask(reactors, &QueryView { view: BranchView::NAME, query: branch_q })?;
        let genesis_q = harness.put(to_bytes(&GenesisQuery::Current)?)?;
        let genesis_ask = harness.ask(reactors, &QueryView { view: GenesisView::NAME, query: genesis_q })?;
        let branch_ok = matches!(harness.answer(branch_ask)?, Answered::Yes(ViewQueried::Answer { .. }));
        let genesis_ok = matches!(harness.answer(genesis_ask)?, Answered::Yes(ViewQueried::Answer { .. }));
        Ok((branch_ok && genesis_ok).then_some(()))
    })?;
    harness.settle_blocking();

    Ok(seq)
}

/// A viewer host over a journal in memory, its branches mounted and `GenesisView` + `BranchView` deployed.
fn bridged() -> Result<Harness<Bench>, Unheard> {
    let mut harness = started(&(Arc::new(Memory::default()) as Arc<dyn Vault>), BenchFilesSettings::default())?;
    run(&mut harness, 1);
    deploy_views(&mut harness)?;

    Ok(harness)
}

/// A program with a viewer bridge started over the journal `vault` keeps, and not yet stepped.
fn started(vault: &Arc<dyn Vault>, files: BenchFilesSettings) -> Result<Harness<Bench>, Unheard> {
    started_with(vault, files, ViewersSettings::default())
}

/// A program as [`started`] starts one, its viewer bridge as `viewer` says.
fn started_with(
    vault: &Arc<dyn Vault>,
    files: BenchFilesSettings,
    viewer: ViewersSettings,
) -> Result<Harness<Bench>, Unheard> {
    let settings = EngineSettings { read_limit: 1 << 24, mail_bytes: 0, blob_bytes: 1 << 28, ..Default::default() };
    let built = Bench::program()
        .with_cycle::<(Tick, Prepare, Render)>()
        .with_guests(Arc::new(Runtime::default()))
        .with_engine(settings)
        .root::<Windows>()
        .root::<Renderer>()
        .root_with::<Files>(files)
        .root::<Library>()
        .root::<Tools>()
        .root::<Daemons>()
        .root::<Journal>()
        .root::<aethereal_bloomery_program::Driver>()
        .root::<Reactors>()
        .root::<aethereal_process::Processes>()
        .root::<aethereal_acp::Acp>()
        .root::<aethereal_mcp::Mcp>()
        .root::<aethereal_bloomery_acp::AcpSessions>()
        .root::<JournalMount>()
        .root::<StageBus>()
        .root::<crate::runtime::ReviewQueue>()
        .root::<Screens>()
        .root::<Toolbox<(DaemonsTools, ScreensTools), Tools>>()
        .root_by::<crate::runtime::StandaloneViewers<()>>(viewer)
        .draws::<(Screens,)>()
        .build()
        .map_err(|error| Unheard::Program(error.to_string()))?;
    let mut harness = Harness::over(built)?;
    let services = Services::none().with::<dyn Vault>(Arc::clone(vault));
    Steps::engine(harness.host()).set_jobs(Arc::new(Inline::new(Arc::new(services))));
    Steps::engine(harness.host()).set_blocking(Arc::new(InlineBlocking));

    Ok(harness)
}

#[test]
fn preferences_that_do_not_read_are_set_aside_before_a_choice_is_saved() -> Result<(), Unheard> {
    // Catches a file that does not read, as a power cut may leave one, taken for no preferences at all, so the next
    // choice made writes over what was left of it.
    let dir = Scratch::new("viewer-prefs-unread");
    let prefs_path = dir.path("viewer-prefs.json");
    fs::write(&prefs_path, "{ cut short").expect("write what does not read");
    let viewer = ViewersSettings { prefs_path: prefs_path.to_string_lossy().into_owned() };
    let vault = Arc::new(Memory::default()) as Arc<dyn Vault>;
    let mut harness = started_with(&vault, BenchFilesSettings::default(), viewer)?;
    run(&mut harness, 1);

    let viewers = harness.root::<Viewers<()>>();
    let scope = ViewerDefaultScope::Studio;
    let matcher = ViewerMatcher::Extension(FileExtension::parse("sculpt").expect("ext"));
    let chosen = ViewerKind::Builtin(BuiltinViewer::Hex);
    let choose = ViewerAction::SetDefault { scope, matcher: matcher.clone(), viewer: chosen.clone() };
    harness.tell(viewers, &choose)?;
    run(&mut harness, 8);

    let aside = fs::read_to_string(dir.path("viewer-prefs.json.unreadable-1"));
    assert_eq!(aside.ok().as_deref(), Some("{ cut short"));
    let kept = ViewerPrefsStore::load(&prefs_path).expect("the choice is saved where the file was");
    assert_eq!(kept.default_for(scope, &matcher), Some(&chosen));

    Ok(())
}

#[test]
fn an_ichor_viewer_ticks_only_while_its_tab_is_shown() -> Result<(), Unheard> {
    // Catches a character or sculpt viewer ticking for as long as its tab is open, behind whatever tab is shown, which
    // builds its whole view every frame; and one that stays still once its tab is shown again.
    use aethereal_bloomery_ichor::{CharacterViewer, SculptViewer};
    use aethereal_library::{BytesPublished, Defaulted, Defaults, PublishBytes};
    use aethereal_render::frame::Frame;
    use aethereal_ui::{PinConfig, PinMode, Viewport as UiViewport};

    let mut harness = bridged()?;
    let library = harness.root::<Library>();
    let frame = Frame::Main(window_of(&mut harness)?);

    // Publishing the viewers' module starts the baker each of them watches.
    let open = harness.ask(library, &Defaults { modules: Vec::new() })?;
    run(&mut harness, 2);
    assert!(matches!(harness.answer(open)?, Answered::Yes(Defaulted::Taken { .. })));
    let module = harness.put(aethereal_bloomery_ichor::wasm().to_vec())?;
    let publish = harness.ask(library, &PublishBytes { modules: vec![module] })?;
    assert!(matches!(harness.answer(publish)?, Answered::Yes(BytesPublished::Published { .. })));

    let pinned = |tab: u64| PinConfig {
        frame,
        viewport: UiViewport::window(960, 640, 1.0),
        name: StageTabId(tab).pin_name(),
        mode: PinMode::Live,
    };
    harness.add_root::<CharacterViewer>(&1, pinned(1))?;
    harness.add_root::<SculptViewer>(&2, pinned(2))?;
    let character = harness.keyed::<CharacterViewer>(&1);
    let sculpt = harness.keyed::<SculptViewer>(&2);

    for (is_shown, when) in [(false, "hidden"), (true, "shown"), (false, "hidden again")] {
        harness.tell(character, &SetViewerActive { active: is_shown })?;
        harness.tell(sculpt, &SetViewerActive { active: is_shown })?;
        run(&mut harness, 2);

        let expected = if is_shown {
            5
        } else {
            0
        };
        assert_eq!(ticks_of(&mut harness, character.id(), 5), expected, "the character viewer, {when}");
        assert_eq!(ticks_of(&mut harness, sculpt.id(), 5), expected, "the sculpt viewer, {when}");
    }

    Ok(())
}

#[test]
#[allow(clippy::too_many_lines, reason = "one viewer bridge followed end to end, each step on the state the last left")]
fn viewer_bridge_isolates_per_tab_actors_preserves_state_hot_reloads_on_commit_and_suspends_stage()
-> Result<(), Unheard> {
    // Catches broken warm ViewerSlotKey reuse across files, lost studio-local saved_state round-trips, missing live
    // OpenTarget hot-reload on branch commits, or failure to suspend/resume the background project Stage.
    let mut harness = bridged()?;

    let bus = harness.root::<StageBus>();
    let viewers = harness.root::<Viewers<()>>();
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
    harness.tell(bus, &StageBusCommand::RegisterRestoredStage { id: p1, title: Str::from_static("Wren Studio") })?;
    harness.tell(bus, &StageBusCommand::SelectStage(stage1))?;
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
    commit_batch(&mut harness, &batch1)?;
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
    let wren_viewer_1 = harness.keyed::<MockViewer>(&1);
    let sparrow_viewer = harness.keyed::<MockViewer>(&2);
    let wren_viewer_2 = harness.keyed::<MockViewer>(&3);
    harness.tell(viewers, &ViewerAction::RegisterSpecs { specs: vec![sculpt_spec] })?;
    harness.tell(
        bus,
        &StageBusCommand::SetStageRect(Some(StageRect { x: 240.0, y: 40.0, width: 760.0, height: 640.0 })),
    )?;
    harness.tell(
        viewers,
        &ViewerAction::SetViewport(ViewerViewport::from_option(Some(StageRect {
            x: 240.0,
            y: 40.0,
            width: 760.0,
            height: 640.0,
        }))),
    )?;
    run(&mut harness, 8);

    // 1. Open wren.sculpt: allocates StageTabId(1), delivers OpenTarget to wren_viewer_1, suspends project Stage, and
    // routes Screens active pin to stage-tab-1.
    let wren_path = TreePath::parse("wren.sculpt").expect("path");
    let sparrow_path = TreePath::parse("sparrow.sculpt").expect("path");
    harness.tell(
        viewers,
        &ViewerAction::OpenFile {
            pane: PaneId::PRIMARY,
            stage: stage1,
            head: head_ref.clone(),
            path: wren_path.clone(),
        },
    )?;
    run(&mut harness, 16);

    let asked = harness.ask(viewers, &ReadViewerSnapshot)?;
    let Answered::Yes(snap1) = harness.answer(asked)? else {
        panic!("ReadViewerSnapshot must answer");
    };
    assert_eq!(snap1.active_pin(), Some(&wren_pin_1));
    assert_eq!(
        snap1.active_target.as_ref().map(|t| &t.selected),
        Some(&ViewerKind::Actor(KindName::new("ichor.viewer.sculpt")))
    );
    assert_eq!(
        harness.state(frame_probe)?.active_viewer_pin(),
        Some(&wren_pin_1),
        "Viewers must direct FrameProbe/StageFrameBridge to display the active per-tab viewer pin"
    );
    assert_eq!(
        harness.state(stage_probe)?.active_events.last(),
        Some(&false),
        "background project Stage must be suspended while viewer actor is active"
    );
    {
        let viewer_state = harness.state(wren_viewer_1)?;
        assert_eq!(viewer_state.opens.len(), 1);
        assert_eq!(viewer_state.opens[0].path.as_str(), wren_path.as_str());
        assert_eq!(viewer_state.opens[0].kind, ViewerTargetKind::File);
        assert_eq!(viewer_state.opens[0].reason, OpenReason::Initial);
        assert_eq!(viewer_state.opens[0].mount, Mount::of(&BranchMount { branch: head_sym })?);
        assert_eq!(viewer_state.opens[0].saved_tag, None);
    }

    // 2. Save studio-local state for wren.sculpt, then open sparrow.sculpt -> gets its OWN independent actor
    // (stage-tab-2) while wren_viewer_1 is suspended with SetViewerActive(false) rather than overwritten!
    harness.tell(wren_viewer_1, &EmitSaveState { path: FilePath::new("wren.sculpt"), tag: 0x42 })?;
    run(&mut harness, 8);

    harness.tell(
        viewers,
        &ViewerAction::OpenFile {
            pane: PaneId::PRIMARY,
            stage: stage1,
            head: head_ref.clone(),
            path: sparrow_path.clone(),
        },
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
        assert_eq!(viewer_state.opens[0].path.as_str(), sparrow_path.as_str());
        assert_eq!(viewer_state.opens[0].kind, ViewerTargetKind::File);
        assert_eq!(viewer_state.active_events.last(), Some(&true));
    }

    // 3. Switch back to wren.sculpt -> resumes wren_viewer_1 cleanly without re-sending OpenTarget, and suspends
    // sparrow_viewer with SetViewerActive(false).
    harness.tell(
        viewers,
        &ViewerAction::OpenFile {
            pane: PaneId::PRIMARY,
            stage: stage1,
            head: head_ref.clone(),
            path: wren_path.clone(),
        },
    )?;
    run(&mut harness, 16);
    assert_eq!(harness.state(sparrow_viewer)?.active_events.last(), Some(&false));
    assert_eq!(harness.state(wren_viewer_1)?.active_events.last(), Some(&true));
    assert_eq!(harness.state(wren_viewer_1)?.opens.len(), 1, "resuming open tab preserves live actor without reopen");

    // 4. Close wren.sculpt and re-open it -> allocates fresh StageTabId(3) and restores studio-local saved_state 0x42.
    harness
        .tell(viewers, &ViewerAction::CloseFile { pane: PaneId::PRIMARY, stage: stage1, path: wren_path.clone() })?;
    run(&mut harness, 12);
    harness.tell(
        viewers,
        &ViewerAction::OpenFile {
            pane: PaneId::PRIMARY,
            stage: stage1,
            head: head_ref.clone(),
            path: wren_path.clone(),
        },
    )?;
    run(&mut harness, 16);
    {
        let viewer_state = harness.state(wren_viewer_2)?;
        assert_eq!(viewer_state.opens.len(), 1);
        assert_eq!(viewer_state.opens[0].path.as_str(), wren_path.as_str());
        assert_eq!(viewer_state.opens[0].saved_tag, Some(0x42), "studio-local saved_state must round-trip on reopen");
    }

    // 5. A commit on another branch reaches no open file, and reopening the tab after it loads nothing anew.
    let mut elsewhere = Batch::new();
    let empty_tree = elsewhere.stage(&Tree::empty())?;
    let elsewhere_commit = elsewhere.stage(&Commit {
        tree: empty_tree,
        parents: Vec::new(),
        message: Str::from_static("elsewhere"),
        author: None,
    })?;
    let elsewhere_head = Head::<Commit>::new(Symbol::new("branch/elsewhere"));
    elsewhere.event(&elsewhere_head.move_to(elsewhere_commit).into_event(), Cause::Seed)?;
    commit_batch(&mut harness, &elsewhere)?;
    run(&mut harness, 20);
    harness.tell(
        viewers,
        &ViewerAction::OpenFile { pane: PaneId::PRIMARY, stage: stage1, head: head_ref, path: wren_path.clone() },
    )?;
    run(&mut harness, 16);
    assert_eq!(harness.state(wren_viewer_2)?.opens.len(), 1, "only a move of the file's own branch reloads it");

    // 6. Commit a fresh revision of wren.sculpt on project/1 -> Viewers hot-reloads wren_viewer_2.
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
    commit_batch(&mut harness, &batch2)?;
    run(&mut harness, 20);
    {
        let viewer_state = harness.state(wren_viewer_2)?;
        assert_eq!(
            viewer_state.opens.len(),
            2,
            "branch commit must hot-reload the active viewer with fresh OpenTarget"
        );
        assert_eq!(viewer_state.opens[1].path.as_str(), wren_path.as_str());
        assert_eq!(viewer_state.opens[1].kind, ViewerTargetKind::File);
        assert_eq!(viewer_state.opens[1].reason, OpenReason::BranchUpdated);
        assert_eq!(viewer_state.opens[1].saved_tag, None, "BranchUpdated must not re-apply saved_state");
    }

    // 7. DeactivatePane (switching back to Stage tab) suspends the viewer and resumes the project Stage.
    harness.tell(viewers, &ViewerAction::DeactivatePane { pane: PaneId::PRIMARY })?;
    run(&mut harness, 12);
    assert_eq!(
        harness.state(wren_viewer_2)?.active_events.last(),
        Some(&false),
        "DeactivatePane must suspend the viewer actor"
    );
    assert_eq!(
        harness.state(frame_probe)?.effective_stage_pin(),
        Some(stage1),
        "DeactivatePane must restore the project stage pin on Screens"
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
    // Catches a binary `ichor.asset.bin` manifest not routed by its Envelope KindKey, leaked warm slots after closing
    // the last file tab, or missing calm fallback to BuiltinViewer when Screens refuses to pin an unavailable viewer kind.
    let mut harness = bridged()?;

    let viewers = harness.root::<Viewers<()>>();
    run(&mut harness, 8);

    let p1 = ProjectId::new(1);
    let stage1 = StageId::Project(p1);
    let head_ref = HeadRef::Project(p1);
    let mut batch = Batch::new();
    // Even when payload exceeds `UTF8_SNIFF_BYTES`, the inner `KindHead` sits right after the compact schema header.
    let manifest = aethereal_ichor_asset::AssetManifest {
        id: aethereal_ichor_asset::AssetId(aethereal_data::Digest::of(b"wren-long")),
        name: Str::copy_str(&"w".repeat(UTF8_SNIFF_BYTES)),
        kind: aethereal_ichor_asset::AssetKind::Character,
        tags: Vec::new(),
        rig_family: aethereal_ichor_asset::RigBinding::Family(aethereal_ichor_asset::RigFamily::Humanoid),
        slots: aethereal_ichor_asset::AssetSlots::default(),
    };
    let manifest_bytes = aethereal_ichor_asset::encode_manifest(&manifest).expect("encode manifest");
    let manifest_ref = batch.stage(&Blob(manifest_bytes))?;
    let mut wren_entries = BTreeMap::new();
    wren_entries.insert(Name::parse(aethereal_ichor_asset::MANIFEST_FILE).expect("name"), Node::File(manifest_ref));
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
    commit_batch(&mut harness, &batch)?;
    run(&mut harness, 8);

    // 1. Register Character viewer without publishing its WASM module in Library -> Screens refuses PinScreen ->
    // Viewers falls back calmly to BuiltinViewer::Hex with a visible fault_notice.
    let char_spec = character_viewer_spec(ViewerOrigin::Studio);
    let bundle_path = TreePath::parse("characters/wren/ichor.asset.bin").expect("path");
    harness.tell(viewers, &ViewerAction::RegisterSpecs { specs: vec![char_spec.clone()] })?;
    run(&mut harness, 6);
    harness.tell(
        viewers,
        &ViewerAction::OpenFile { pane: PaneId::PRIMARY, stage: stage1, head: head_ref, path: bundle_path.clone() },
    )?;
    run(&mut harness, 16);

    let asked = harness.ask(viewers, &ReadViewerSnapshot)?;
    let Answered::Yes(snap_fallback) = harness.answer(asked)? else {
        panic!("ReadViewerSnapshot must answer");
    };
    let target = snap_fallback.active_target.as_ref().expect("active_target populated");
    assert_eq!(
        target.detected_matchers,
        vec![
            ViewerMatcher::Kind(aethereal_ichor_asset::CharacterManifest::KEY),
            ViewerMatcher::AnyEnvelope,
            ViewerMatcher::Extension(FileExtension::parse("bin").expect("ext")),
        ]
    );
    assert_eq!(target.selected, ViewerKind::Builtin(BuiltinViewer::Hex));
    assert!(target.fault_notice.is_some(), "refused PinScreen must surface a calm fault notice");
    assert_eq!(snap_fallback.active_slot, None);

    // 2. Now attach a live MockViewer for the Character viewer slot, select it, verify the descriptor is delivered,
    // and then close the file tab to confirm active_slot and active_target clear cleanly.
    let tab_pin = StageTabId(2).pin_name();
    harness.add_root::<MockViewer>(&2, MockViewerConfig { pin_name: tab_pin })?;
    let mock_viewer = harness.keyed::<MockViewer>(&2);
    run(&mut harness, 6);

    harness.tell(
        viewers,
        &ViewerAction::SelectViewer {
            pane: PaneId::PRIMARY,
            stage: stage1,
            path: bundle_path.clone(),
            viewer: ViewerKind::Actor(char_spec.actor_kind),
        },
    )?;
    run(&mut harness, 12);
    {
        let viewer_state = harness.state(mock_viewer)?;
        assert_eq!(viewer_state.opens.len(), 1);
        assert_eq!(viewer_state.opens[0].path.as_str(), bundle_path.as_str());
        assert_eq!(viewer_state.opens[0].kind, ViewerTargetKind::File);
    }

    harness.tell(viewers, &ViewerAction::CloseFile { pane: PaneId::PRIMARY, stage: stage1, path: bundle_path })?;
    run(&mut harness, 12);
    let asked_closed = harness.ask(viewers, &ReadViewerSnapshot)?;
    let Answered::Yes(snap_closed) = harness.answer(asked_closed)? else {
        panic!("ReadViewerSnapshot must answer");
    };
    assert_eq!(snap_closed.active_slot, None);
    assert_eq!(snap_closed.active_target, None);

    Ok(())
}

#[test]
#[allow(clippy::too_many_lines, reason = "one viewer bridge followed end to end, each step on the state the last left")]
fn viewer_bridge_probes_active_viewer_sanitizes_context_and_falls_back_on_deadline() -> Result<(), Unheard> {
    // Catches broken StageBus -> Viewers -> ViewerActor ProbePin routing, coordinate loss, unsanitized oversized
    // PinContext payloads, or hanging viewers stalling pin drops past the 150ms deadline (ADR-0007 Phase 2).
    let mut harness = bridged()?;

    let bus = harness.root::<StageBus>();
    let viewers = harness.root::<Viewers<()>>();
    run(&mut harness, 8);

    let p1 = ProjectId::new(1);
    let stage1 = StageId::Project(p1);
    let head_ref = HeadRef::Project(p1);
    let mut batch = Batch::new();
    let probe_manifest = aethereal_ichor_asset::AssetManifest {
        id: aethereal_ichor_asset::AssetId(aethereal_data::Digest::of(b"wren-probe")),
        name: Str::from_static("Wren"),
        kind: aethereal_ichor_asset::AssetKind::Character,
        tags: Vec::new(),
        rig_family: aethereal_ichor_asset::RigBinding::Family(aethereal_ichor_asset::RigFamily::Humanoid),
        slots: aethereal_ichor_asset::AssetSlots::default(),
    };
    let manifest_ref =
        batch.stage(&Blob(aethereal_ichor_asset::encode_manifest(&probe_manifest).expect("encode manifest")))?;
    let mut wren_entries = BTreeMap::new();
    wren_entries.insert(Name::parse(aethereal_ichor_asset::MANIFEST_FILE).expect("name"), Node::File(manifest_ref));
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
    commit_batch(&mut harness, &batch)?;
    run(&mut harness, 8);

    let char_spec = character_viewer_spec(ViewerOrigin::Studio);
    let bundle_path = TreePath::parse("wren").expect("path");
    let tab_pin = StageTabId::FIRST.pin_name();
    harness.add_root::<MockViewer>(&1, MockViewerConfig { pin_name: tab_pin })?;
    let mock_viewer = harness.keyed::<MockViewer>(&1);
    run(&mut harness, 6);

    harness.tell(bus, &StageBusCommand::SelectStage(stage1))?;
    harness.tell(viewers, &ViewerAction::RegisterSpecs { specs: vec![char_spec] })?;
    harness.tell(
        viewers,
        &ViewerAction::OpenFile { pane: PaneId::PRIMARY, stage: stage1, head: head_ref, path: bundle_path.clone() },
    )?;
    run(&mut harness, 14);

    // 1. Live viewer answers ProbePin with semantic PinContext at exact viewer-local coordinates.
    let probe_point = Vec2::new(142.0, 88.0);
    let asked = harness.ask(viewers, &ProbeActiveViewerPin { pane: PaneId::PRIMARY, point: probe_point })?;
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
    let asked_big =
        harness.ask(viewers, &ProbeActiveViewerPin { pane: PaneId::PRIMARY, point: Vec2::new(10.0, 20.0) })?;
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
    let asked_empty =
        harness.ask(viewers, &ProbeActiveViewerPin { pane: PaneId::PRIMARY, point: Vec2::new(1.0, 1.0) })?;
    run(&mut harness, 8);
    let Answered::Yes(reply_empty) = harness.answer(asked_empty)? else {
        panic!("Empty ProbeActiveViewerPin must answer");
    };
    assert_eq!(reply_empty.context, None);

    // 4. Hanging viewer misses the 150ms PROBE_PIN_DEADLINE_MILLIS deadline -> clean fallback to context: None.
    harness.tell(mock_viewer, &SetMockProbeMode(MockProbeMode::Hang))?;
    run(&mut harness, 2);
    let asked_hang =
        harness.ask(viewers, &ProbeActiveViewerPin { pane: PaneId::PRIMARY, point: Vec2::new(50.0, 50.0) })?;
    run(&mut harness, 4);
    harness.advance(Duration::from_millis(u64::from(PROBE_PIN_DEADLINE_MILLIS).saturating_add(50)));
    run(&mut harness, 8);
    let Answered::Yes(reply_hang) = harness.answer(asked_hang)? else {
        panic!("Expired ProbeActiveViewerPin must resolve calmly via Viewers fallback");
    };
    assert_eq!(reply_hang.context, None);

    // 5. After closing the file tab, probing returns None immediately without touching the viewer.
    let probes_before_close = harness.state(mock_viewer)?.probe_points.len();
    harness.tell(viewers, &ViewerAction::CloseFile { pane: PaneId::PRIMARY, stage: stage1, path: bundle_path })?;
    run(&mut harness, 8);
    let asked_closed =
        harness.ask(viewers, &ProbeActiveViewerPin { pane: PaneId::PRIMARY, point: Vec2::new(5.0, 5.0) })?;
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
    // Catches regressions reintroducing `bloom.toml` runnable-app overloading (Bloomery ADR-0003): `bloom.toml` files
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

/// An `aethereal.declared` section that declares no actor, so `Library` refuses the module it is in.
const NOTHING_DECLARED: [u8; NOTHING_LEN] = aethereal_actor::section::bytes::<NOTHING_LEN, NOTHING_ROOM>(&[]);
const NOTHING_ROOM: usize = aethereal_actor::section::room(&[]);
const NOTHING_LEN: usize = aethereal_actor::section::len::<NOTHING_ROOM>(&[]);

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
    let stage_bytes = manifest.to_section_bytes().expect("encode stage bundle manifest");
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
    // Catches Viewers failing to watch `stages/active`, decode `bloomery.stages` custom sections from deployed
    // `.wasm` blobs, expose standalone stages in `ViewerSnapshot::stages`, or register file-input stages in
    // `ViewerRegistry` (Bloomery ADR-0003).
    use aethereal_bloomery_stage::{ACTIVE_STAGES, StageBundleManifest, StageInputKind, StageManifest, StageSet};
    use aethereal_data::FixedStr;

    let mut harness = bridged()?;

    let bus = harness.root::<StageBus>();
    let viewers = harness.root::<Viewers<()>>();
    let p1 = ProjectId::new(1);
    let stage = StageId::Project(p1);
    let head_ref = HeadRef::Project(p1);

    let mock_pin = StageTabId::FIRST.pin_name();
    harness.add_root::<MockViewer>(&1, MockViewerConfig { pin_name: mock_pin.clone() })?;
    let mock_actor = harness.keyed::<MockViewer>(&1);
    harness.tell(
        bus,
        &StageBusCommand::SetStageRect(Some(StageRect { x: 240.0, y: 40.0, width: 760.0, height: 640.0 })),
    )?;
    harness.tell(
        viewers,
        &ViewerAction::SetViewport(ViewerViewport::from_option(Some(StageRect {
            x: 240.0,
            y: 40.0,
            width: 760.0,
            height: 640.0,
        }))),
    )?;
    run(&mut harness, 8);

    // Build a synthetic `.wasm` module exporting `MockViewer` as BOTH a BlobKind (`SampleSculptBlob`) stage viewer
    // (tested by opening a framed `.sculpt` file) and a second bundle exporting a standalone stage.
    let sculpt_manifest = StageBundleManifest {
        stages: vec![StageManifest {
            actor_kind: MockViewer::NAME,
            label: Str::from_static("Sculpt Viewer"),
            input: StageInputKind::BlobKind(SampleSculptBlob::NAME),
            supports_probe_pin: true,
            supports_playback: false,
        }],
    };
    const MOCK_DECL: &[&aethereal_actor::Declared] = &[aethereal_actor::Declared::of::<MockViewer>()];
    const MOCK_ROOM: usize = aethereal_actor::section::room(MOCK_DECL);
    const MOCK_LEN: usize = aethereal_actor::section::len::<MOCK_ROOM>(MOCK_DECL);
    const MOCK_BYTES: [u8; MOCK_LEN] = aethereal_actor::section::bytes::<MOCK_LEN, MOCK_ROOM>(MOCK_DECL);
    let sculpt_wasm = minimal_stage_wasm(&MOCK_BYTES, &sculpt_manifest);

    // Also include a standalone stage bundle, the real Pong.
    let (standalone_key, standalone_wasm, expected_standalone_kind) = (
        FixedStr::<64>::try_from(crate::runtime::release::PONG_STAGE_KEY).expect("pong key"),
        <aethereal_bloomery_pong::Pong as aethereal_ui::DefaultPin>::WASM.to_vec(),
        aethereal_bloomery_pong::Pong::NAME,
    );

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

    commit_batch(&mut harness, &batch)?;

    // Trigger Viewers to scan journal heads & load `StageSet` from `ACTIVE_STAGES`.
    harness.tell(
        viewers,
        &ViewerAction::OpenFile {
            pane: PaneId::PRIMARY,
            stage,
            head: head_ref,
            path: TreePath::parse("hero.sculpt").expect("path"),
        },
    )?;
    run(&mut harness, 48);

    let asked_snap = harness.ask(viewers, &ReadViewerSnapshot)?;
    run(&mut harness, 4);
    let Answered::Yes(snap) = harness.answer(asked_snap)? else {
        panic!("ReadViewerSnapshot must answer");
    };

    // 1. Both standalone and file-backed stages are surfaced in `ViewerSnapshot::stages`.
    assert_eq!(snap.stages.len(), 2, "expected both bundles decoded from stages/active");
    let standalone: Vec<_> = snap.standalone_stages().collect();
    assert_eq!(standalone.len(), 1);
    assert_eq!(standalone[0].actor_kind, expected_standalone_kind);

    // 2. The file-backed `Sculpt Viewer` stage was automatically registered in `ViewerRegistry` and matched
    //    `hero.sculpt` by its framed `SampleSculptBlob::KEY`!
    let active = snap.active_target.as_ref().expect("hero.sculpt must be active");
    assert_eq!(active.selected, ViewerKind::Actor(MockViewer::NAME));
    assert_eq!(active.candidates[0].label.as_str(), "Sculpt Viewer");
    assert_eq!(harness.state(mock_actor)?.opens.len(), 1);
    assert_eq!(harness.state(mock_actor)?.opens[0].path, FilePath::new("hero.sculpt"));

    Ok(())
}

#[test]
fn bundled_pong_and_sandbox_wasm_modules_embed_validated_bloomery_stages_section() {
    // Catches `stage!()` failing to subsume `guest!()`, omitting `bloomery.stages` from real compiled `wasm32`
    // binaries, or drifting from `aethereal.declared` (Bloomery ADR-0003).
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
    assert!(pong_manifest.stages[0].supports_playback, "Pong handles StagePlayback in aethereal.declared");

    let sandbox_manifest = read_stage_manifest(<Sandbox as DefaultPin>::WASM)
        .expect("compiled Sandbox wasm embeds valid bloomery.stages and aethereal.declared");
    assert_eq!(sandbox_manifest.stages.len(), 1);
    assert_eq!(sandbox_manifest.stages[0].actor_kind, Sandbox::NAME);
    assert_eq!(sandbox_manifest.stages[0].label.as_str(), "Particle Sandbox");
    assert_eq!(sandbox_manifest.stages[0].input, StageInputKind::Standalone);
    assert!(!sandbox_manifest.stages[0].supports_probe_pin);
    assert!(
        sandbox_manifest.stages[0].supports_playback,
        "Particle Sandbox handles StagePlayback in aethereal.declared"
    );
}

/// Publishes `module` as its own group, and runs the cycles that compile it and move what runs its kinds.
fn publish_module(harness: &mut Harness<Bench>, module: Vec<u8>) -> Result<(), Unheard> {
    let library = harness.root::<Library>();
    let module = harness.put(module)?;
    let asked = harness.ask(library, &PublishBytes { modules: vec![module] })?;
    run(harness, 16);
    let answered = harness.answer(asked)?;
    assert!(matches!(answered, Answered::Yes(BytesPublished::Published { .. })), "{answered:?}");

    Ok(())
}

/// The path and text of each node the last layout of the screen pinned as `name` shows.
fn shown_on(harness: &mut Harness<Bench>, name: PinName) -> Result<Vec<(Str, Str)>, Unheard> {
    let board = harness.root::<Screens>();
    let asked =
        harness.ask(board, &InspectBoardScreen { name, focus_path: None, include_non_interactive: Some(true) })?;
    let answered = harness.answer(asked)?;
    let Answered::Yes(BoardInspectReply::Inspected(inspected)) = answered else {
        panic!("the board inspects a pinned screen: {answered:?}");
    };

    Ok(inspected.nodes.into_iter().map(|node| (node.path, node.text)).collect())
}

#[test]
fn a_screen_nothing_happened_to_shows_on_its_new_code_what_it_showed_on_its_old() -> Result<(), Unheard> {
    // Catches a screen that builds no view with its new code until something else happens to it: a move runs no turn of
    // the screen, and a stage not shown handles no `Tick` (ADR-0054, ADR-0056).
    use aethereal_bloomery_sandbox::Sandbox;
    use aethereal_ui::DefaultPin;

    let mut harness = bridged()?;
    let first = <Sandbox as DefaultPin>::WASM.to_vec();
    // A custom section, named `rev` and holding `2`, makes another module of the same actors.
    let second = [first.as_slice(), &[0x00, 0x05, 0x03, b'r', b'e', b'v', b'2']].concat();
    publish_module(&mut harness, first)?;
    let board = harness.root::<Screens>();
    let pin = PinScreen { name: Sandbox::PIN, kind: Sandbox::NAME, layer: None, at: None };
    let pinning = harness.ask(board, &pin)?;
    run(&mut harness, 16);
    let pinned = harness.answer(pinning)?;
    assert!(matches!(pinned, Answered::Yes(BoardReply::Pinned(_))), "{pinned:?}");
    let before = shown_on(&mut harness, Sandbox::PIN)?;
    assert!(!before.is_empty(), "the screen shows something before it moves");

    publish_module(&mut harness, second)?;

    let moves = Steps::engine(harness.host()).moves();
    assert_eq!(moves.head(&Sandbox::NAME).map(|head| head.moved), Some(1), "the screen moved in place");
    assert_eq!(shown_on(&mut harness, Sandbox::PIN)?, before);

    Ok(())
}

#[test]
#[allow(
    clippy::too_many_lines,
    reason = "end-to-end standalone Stage tabs lifecycle with real Pong and Sandbox actors"
)]
fn viewer_bridge_opens_multiple_independent_standalone_stage_tabs_with_isolated_control_and_unpin()
-> Result<(), Unheard> {
    // Catches broken 1-tab = 1-actor standalone Stage instancing: opening two Pong tabs and one Sandbox tab must
    // spawn three separate Screens actors from the code Viewers itself published from `ACTIVE_STAGES`, suspend background tabs with SetActive(false), isolate ControlStageTab
    // commands to the targeted tab, and unpin only the closed tab on CloseStageTab (Bloomery ADR-0003).
    use aethereal_bloomery_pong::Pong;
    use aethereal_bloomery_sandbox::Sandbox;
    use aethereal_bloomery_stage::{ACTIVE_STAGES, StageSet};
    use aethereal_data::FixedStr;
    use aethereal_ui::DefaultPin;

    let mut harness = bridged()?;

    let bus = harness.root::<StageBus>();
    let viewers = harness.root::<Viewers<()>>();
    let board = harness.root::<Screens>();

    harness.add_root::<FrameProbe>(&(), FrameProbeConfig)?;
    let frame_probe = harness.root::<FrameProbe>();
    harness.tell(
        bus,
        &StageBusCommand::SetStageRect(Some(StageRect { x: 240.0, y: 40.0, width: 760.0, height: 640.0 })),
    )?;
    harness.tell(
        viewers,
        &ViewerAction::SetViewport(ViewerViewport::from_option(Some(StageRect {
            x: 240.0,
            y: 40.0,
            width: 760.0,
            height: 640.0,
        }))),
    )?;

    let pong_wasm = <Pong as DefaultPin>::WASM.to_vec();
    let sandbox_wasm = <Sandbox as DefaultPin>::WASM.to_vec();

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
    commit_batch(&mut harness, &batch)?;
    run(&mut harness, 16);

    for kind in [Pong::NAME, Pong::NAME, Sandbox::NAME] {
        harness.tell(
            viewers,
            &ViewerAction::OpenStage { pane: PaneId::PRIMARY, project: StageId::Void, actor_kind: kind },
        )?;
        run(&mut harness, 16);
    }

    let asked1 = harness.ask(viewers, &ReadViewerSnapshot)?;
    run(&mut harness, 4);
    let Answered::Yes(snap1) = harness.answer(asked1)? else {
        panic!("ReadViewerSnapshot must answer");
    };
    assert_eq!(snap1.open_stages.len(), 3, "three independent standalone stage tabs must be open");
    let tab1 = snap1.open_stages[0].tab_id;
    let tab2 = snap1.open_stages[1].tab_id;
    let tab3 = snap1.open_stages[2].tab_id;
    assert_ne!(tab1, tab2);
    assert_ne!(tab2, tab3);
    assert_eq!(snap1.active_stage_tab, Some(tab3), "open_stages: {:?}", snap1.open_stages);
    assert!(!snap1.open_stages[0].active);
    assert!(!snap1.open_stages[1].active);
    assert!(snap1.open_stages[2].active);
    assert_eq!(snap1.active_pin(), Some(&tab3.pin_name()));
    assert_eq!(harness.state(frame_probe)?.active_viewer_pin(), Some(&tab3.pin_name()));
    let list1 = harness.ask(board, &aethereal_ui::ListScreens)?;
    run(&mut harness, 4);
    let Answered::Yes(listed1) = harness.answer(list1)? else {
        panic!("ListScreens must answer");
    };
    assert_eq!(listed1.screens.len(), 3, "three independent Screens actors must be pinned");

    harness.tell(viewers, &ViewerAction::SelectStageTab { pane: PaneId::PRIMARY, tab_id: tab1 })?;
    run(&mut harness, 10);
    assert!(snap1.open_stages[0].supports_playback, "Pong tab must report supports_playback = true");
    harness.tell(
        viewers,
        &ViewerAction::PlaybackStageTab {
            pane: PaneId::PRIMARY,
            tab_id: tab1,
            playback: StagePlayback::SetPaused(true),
        },
    )?;
    run(&mut harness, 12);

    let asked2 = harness.ask(viewers, &ReadViewerSnapshot)?;
    run(&mut harness, 4);
    let Answered::Yes(snap2) = harness.answer(asked2)? else {
        panic!("ReadViewerSnapshot must answer");
    };
    assert_eq!(snap2.active_stage_tab, Some(tab1));
    assert!(snap2.open_stages.iter().find(|t| t.tab_id == tab1).expect("tab1").paused);
    assert!(!snap2.open_stages.iter().find(|t| t.tab_id == tab2).expect("tab2").paused);

    harness.tell(viewers, &ViewerAction::CloseStageTab { pane: PaneId::PRIMARY, tab_id: tab1 })?;
    run(&mut harness, 12);

    let asked3 = harness.ask(viewers, &ReadViewerSnapshot)?;
    run(&mut harness, 4);
    let Answered::Yes(snap3) = harness.answer(asked3)? else {
        panic!("ReadViewerSnapshot must answer");
    };
    assert_eq!(snap3.open_stages.len(), 2);
    assert!(snap3.open_stages.iter().all(|t| t.tab_id != tab1));
    let list2 = harness.ask(board, &aethereal_ui::ListScreens)?;
    run(&mut harness, 4);
    let Answered::Yes(listed2) = harness.answer(list2)? else {
        panic!("ListScreens must answer");
    };
    assert_eq!(listed2.screens.len(), 2, "closing tab 1 must immediately unpin only its actor");

    Ok(())
}

#[test]
fn viewer_bridge_publishes_deployed_stages_as_a_program_restarts_whatever_library_refuses() -> Result<(), Unheard> {
    // Catches stage modules published before `Library` has opened, and so refused, when the journal a program restarts
    // over already holds a `StageSet`, and one bundle `Library` refuses keeping the others from their code.
    use aethereal_bloomery_pong::Pong;
    use aethereal_bloomery_stage::{ACTIVE_STAGES, StageBundleManifest, StageSet};
    use aethereal_data::FixedStr;
    use aethereal_ui::DefaultPin;

    let vault: Arc<dyn Vault> = Arc::new(Memory::default());
    {
        let mut harness = started(&vault, BenchFilesSettings::default())?;
        run(&mut harness, 1);
        deploy_views(&mut harness)?;

        let mut batch = Batch::new();
        let mut stage_set = StageSet::default();
        let pong_ref = batch.stage(&Blob(<Pong as DefaultPin>::WASM.to_vec()))?;
        let pong_key = FixedStr::<64>::try_from(crate::runtime::release::PONG_STAGE_KEY).expect("pong key");
        stage_set.bundles.insert(pong_key, pong_ref);
        for key in ["a-refused", "z-refused"] {
            let declares_nothing = StageBundleManifest { stages: Vec::new() };
            let refused_ref = batch.stage(&Blob(minimal_stage_wasm(&NOTHING_DECLARED, &declares_nothing)))?;
            stage_set.bundles.insert(FixedStr::<64>::try_from(key).expect("refused key"), refused_ref);
        }
        let set_ref = batch.stage(&stage_set)?;
        batch.event(&ACTIVE_STAGES.move_to(set_ref).into_event(), Cause::Seed)?;
        commit_batch(&mut harness, &batch)?;
    }

    // `Library` compiles what `Code` holds before it opens, which reading a short journal outruns.
    let mut harness = started(&vault, BenchFilesSettings { has_code_module: true })?;
    let viewers = harness.root::<Viewers<()>>();
    let board = harness.root::<Screens>();
    for _ in 0..4 {
        harness.advance(Duration::from_millis(60));
        run(&mut harness, 8);
    }
    let open = ViewerAction::OpenStage { pane: PaneId::PRIMARY, project: StageId::Void, actor_kind: Pong::NAME };
    harness.tell(viewers, &open)?;
    run(&mut harness, 16);

    let asked = harness.ask(viewers, &ReadViewerSnapshot)?;
    run(&mut harness, 4);
    let Answered::Yes(snapshot) = harness.answer(asked)? else {
        panic!("ReadViewerSnapshot must answer");
    };
    assert_eq!(snapshot.open_stages.len(), 1, "the deployed stage is offered, and opens");
    assert_eq!(snapshot.open_stages[0].fault_notice, None);

    let list = harness.ask(board, &aethereal_ui::ListScreens)?;
    run(&mut harness, 4);
    let Answered::Yes(listed) = harness.answer(list)? else {
        panic!("ListScreens must answer");
    };
    assert_eq!(listed.screens.len(), 1, "the stage is pinned from the code published for it");

    Ok(())
}

#[test]
fn who_awaits_the_stage_set_is_answered_once_its_stages_have_code() -> Result<(), Unheard> {
    // Catches `Boot` restoring a deployed screen while the bridge has yet to publish a module that makes its kind, which
    // then takes the kind's head, and `Boot` waiting without end over a journal that holds no set.
    use aethereal_bloomery_pong::Pong;
    use aethereal_ui::DefaultPin;

    let vault: Arc<dyn Vault> = Arc::new(Memory::default());
    let through = {
        let mut harness = started(&vault, BenchFilesSettings::default())?;
        let viewers = harness.root::<Viewers<()>>();
        let asked = harness.ask(viewers, &AwaitStageSet { through: Seq::ZERO })?;
        assert_eq!(harness.answer(asked)?, Answered::Yes(StageSetSettled));
        deploy_views(&mut harness)?;

        let mut batch = Batch::new();
        let pong = batch.stage(&Blob(<Pong as DefaultPin>::WASM.to_vec()))?;
        let key = FixedStr::<64>::try_from(crate::runtime::release::PONG_STAGE_KEY).expect("pong key");
        let stages = batch.stage(&StageSet { bundles: BTreeMap::from([(key, pong)]) })?;
        batch.event(&ACTIVE_STAGES.move_to(stages).into_event(), Cause::Seed)?;
        commit_batch(&mut harness, &batch)?.head
    };

    let mut harness = started(&vault, BenchFilesSettings { has_code_module: true })?;
    let viewers = harness.root::<Viewers<()>>();
    let asked = harness.ask(viewers, &AwaitStageSet { through })?;
    harness.wait_until(|h| {
        h.settle_blocking();
        h.advance(Duration::from_millis(60));
        Ok(h.is_answered(&asked).then_some(()))
    })?;
    assert_eq!(harness.answer(asked)?, Answered::Yes(StageSetSettled));
    assert!(Steps::engine(harness.host()).head(&Pong::NAME).is_some(), "the set's stage has its code");

    Ok(())
}

#[test]
fn bundled_ichor_wasm_embeds_all_six_asset_stages_without_internal_helpers() {
    // Catches multi-stage `stages!(...; helpers: ...)` failing to emit all 6 file-backed Ichor asset stages in
    // `bloomery.stages`, drifting from their manifest/sculpt `KindName`s, or leaking internal helper actors
    // (`Stage`, `Performer`, `Baker`, `BakerDaemon`, `BakeWorker`) into the stage manifest (ADR-0009 Phase 3).
    use aethereal_bloomery_ichor::{
        CharacterViewer, MaterialViewer, PropViewer, SceneViewer, SculptViewer, TerrainViewer,
    };
    use aethereal_bloomery_stage::{StageInputKind, read_stage_manifest};
    use aethereal_ichor_asset::{CharacterManifest, MaterialManifest, PropManifest, SceneManifest, TerrainManifest};
    use aethereal_ichor_mesh::SculptContents;

    let wasm = aethereal_bloomery_ichor::wasm();
    let section_bytes = aethereal_bloomery_program::read_wasm_section(wasm, aethereal_actor::section::NAME)
        .expect("compiled Ichor wasm embeds aethereal.declared")
        .expect("aethereal.declared section present");
    let mut budget = aethereal_data::Budget::new(1 << 20);
    let declared = aethereal_actor::section::read(section_bytes, &mut budget).expect("valid aethereal.declared");
    for helper in [
        "ichor.render.stage",
        "ichor.render.performer",
        "ichor.mesh.baker",
        "ichor.mesh.baker_daemon",
        "ichor.mesh.bake_worker",
    ] {
        assert!(
            declared.iter().any(|entry| entry.name.as_str() == helper),
            "internal helper {helper} must still be declared in aethereal.declared",
        );
    }

    let manifest = read_stage_manifest(wasm)
        .expect("compiled Ichor wasm embeds valid bloomery.stages matching aethereal.declared");
    let expected = [
        (CharacterViewer::NAME, "Character", CharacterManifest::NAME),
        (SculptViewer::NAME, "Sculpt", <SculptContents as Kind>::NAME),
        (PropViewer::NAME, "Prop", PropManifest::NAME),
        (TerrainViewer::NAME, "Terrain", TerrainManifest::NAME),
        (MaterialViewer::NAME, "Material", MaterialManifest::NAME),
        (SceneViewer::NAME, "Scene", SceneManifest::NAME),
    ];
    assert_eq!(manifest.stages.len(), expected.len(), "all 6 Ichor asset viewers belong in bloomery.stages");

    for (entry, (actor_kind, label, input_kind)) in manifest.stages.iter().zip(expected) {
        assert_eq!(entry.actor_kind, actor_kind);
        assert_eq!(entry.label.as_str(), label);
        assert_eq!(entry.input, StageInputKind::BlobKind(input_kind));
        assert!(entry.supports_probe_pin, "{label} must support probe_pin");
        assert!(!entry.supports_playback, "{label} omits StagePlayback in aethereal.declared");
    }
}

#[test]
#[allow(
    clippy::too_many_lines,
    reason = "end-to-end Viewers discovery, pinning, and ProbePin for real compiled Ichor stages"
)]
fn viewer_bridge_discovers_and_pins_real_ichor_character_and_sculpt_stages_from_active_stages() -> Result<(), Unheard> {
    // Catches Viewers failing to discover multi-stage file viewers from `ACTIVE_STAGES` (`bloomery.stages`),
    // failing to publish their module to `Library`, failing to pin real compiled `CharacterViewer` / `SculptViewer` WASM actors on `Screens`, or failing to
    // round-trip `ProbePin` semantic context through `Stage::on_probe_pin` (ADR-0009 Phase 3).
    use aethereal_bloomery_ichor::{CharacterViewer, SculptViewer};
    use aethereal_bloomery_stage::{ACTIVE_STAGES, StageSet};
    use aethereal_data::FixedStr;
    use aethereal_ichor_mesh::Sculpt;

    let mut harness = bridged()?;

    let bus = harness.root::<StageBus>();
    let viewers = harness.root::<Viewers<()>>();
    let board = harness.root::<Screens>();

    harness.tell(
        bus,
        &StageBusCommand::SetStageRect(Some(StageRect { x: 240.0, y: 40.0, width: 760.0, height: 640.0 })),
    )?;
    harness.tell(
        viewers,
        &ViewerAction::SetViewport(ViewerViewport::from_option(Some(StageRect {
            x: 240.0,
            y: 40.0,
            width: 760.0,
            height: 640.0,
        }))),
    )?;

    let ichor_wasm = aethereal_bloomery_ichor::wasm().to_vec();

    // Seed ACTIVE_STAGES with the Ichor bundle AND a project branch containing `wren/ichor.asset.bin`,
    // `head.sculpt`, and a second character whose descriptor is at the root.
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
        rig_family: aethereal_ichor_asset::RigBinding::Family(aethereal_ichor_asset::RigFamily::Humanoid),
        slots: aethereal_ichor_asset::AssetSlots::default(),
    };
    let asset_bin = aethereal_ichor_asset::encode_manifest(&manifest).expect("encode binary manifest");
    let asset_json_ref = batch.stage(&Blob(asset_bin))?;
    let root_manifest = aethereal_ichor_asset::AssetManifest {
        id: aethereal_ichor_asset::AssetId(aethereal_data::Digest::of(b"sparrow")),
        name: Str::from_static("Sparrow"),
        ..manifest
    };
    let root_bin = aethereal_ichor_asset::encode_manifest(&root_manifest).expect("encode root manifest");
    let root_json_ref = batch.stage(&Blob(root_bin))?;
    let sculpt = Sculpt {
        bones: vec![Str::from_static("root")],
        expressions: vec![Str::from_static("smile")],
        pieces: Vec::new(),
    };
    let sculpt_file = sculpt.to_file().expect("encode sculpt file");
    let sculpt_ref = batch.stage(&Blob(sculpt_file))?;

    let mut char_entries = BTreeMap::new();
    char_entries
        .insert(Name::parse(aethereal_ichor_asset::MANIFEST_FILE).expect("manifest name"), Node::File(asset_json_ref));
    // A nested file, so the character loads only once files beneath the bundle's own directories are answered too.
    let note_ref = batch.stage(&Blob(b"first pass".to_vec()))?;
    let notes_tree = Tree::new(BTreeMap::from([(Name::parse("pass.txt").expect("note name"), Node::File(note_ref))]));
    let notes_ref = batch.stage(&notes_tree)?;
    char_entries.insert(Name::parse("notes").expect("notes dir"), Node::Directory(notes_ref));
    let char_tree_ref = batch.stage(&Tree::new(char_entries))?;

    let mut root_entries = BTreeMap::new();
    root_entries.insert(Name::parse("wren").expect("wren dir"), Node::Directory(char_tree_ref));
    root_entries.insert(Name::parse("head.sculpt").expect("sculpt file"), Node::File(sculpt_ref));
    root_entries
        .insert(Name::parse(aethereal_ichor_asset::MANIFEST_FILE).expect("manifest name"), Node::File(root_json_ref));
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

    commit_batch(&mut harness, &batch)?;
    run(&mut harness, 32);

    // Verify Viewers discovered both Ichor viewers from ACTIVE_STAGES (`bloomery.stages`).
    let snap_ask = harness.ask(viewers, &ReadViewerSnapshot)?;
    run(&mut harness, 4);
    let Answered::Yes(snap) = harness.answer(snap_ask)? else {
        panic!("ReadViewerSnapshot must answer");
    };
    assert!(
        snap.registered.iter().any(|spec| spec.actor_kind == CharacterViewer::NAME),
        "CharacterViewer must be discovered from ACTIVE_STAGES: {:?}",
        snap.registered,
    );
    assert!(
        snap.registered.iter().any(|spec| spec.actor_kind == SculptViewer::NAME),
        "SculptViewer must be discovered from ACTIVE_STAGES: {:?}",
        snap.registered,
    );

    // 1. Open the `wren` bundle by its descriptor and verify CharacterViewer pins and answers ProbePin.
    let project = StageId::Project(ProjectId::new(1));
    harness.tell(
        viewers,
        &ViewerAction::OpenFile {
            pane: PaneId::PRIMARY,
            stage: project,
            head: branch_head.clone(),
            path: TreePath::parse("wren/ichor.asset.bin").expect("wren path"),
        },
    )?;
    run(&mut harness, 48);

    let after_char_ask = harness.ask(viewers, &ReadViewerSnapshot)?;
    run(&mut harness, 4);
    let Answered::Yes(after_char) = harness.answer(after_char_ask)? else {
        panic!("ReadViewerSnapshot after char open");
    };
    let char_resolved = after_char.active_target.as_ref().expect("character resolved");
    assert_eq!(char_resolved.selected, ViewerKind::Actor(CharacterViewer::NAME));
    let offered: Vec<&str> = char_resolved.candidates.iter().map(|candidate| candidate.label.as_str()).collect();
    assert_eq!(offered, ["Character", "Text", "Hex"], "the descriptor still opens as text beside its bundle's viewer");

    let probe_char = harness
        .ask(viewers, &ProbeActiveViewerPin { pane: PaneId::PRIMARY, point: aethereal_math::Vec2::new(120.0, 80.0) })?;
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

    // 2. Open the descriptor at the root, whose bundle has no directory to name.
    harness.tell(
        viewers,
        &ViewerAction::OpenFile {
            pane: PaneId::PRIMARY,
            stage: project,
            head: branch_head.clone(),
            path: TreePath::parse("ichor.asset.bin").expect("root descriptor path"),
        },
    )?;
    run(&mut harness, 48);
    let probe_root = harness
        .ask(viewers, &ProbeActiveViewerPin { pane: PaneId::PRIMARY, point: aethereal_math::Vec2::new(120.0, 80.0) })?;
    run(&mut harness, 12);
    let Answered::Yes(root_reply) = harness.answer(probe_root)? else {
        panic!("expected ProbePin reply from the root CharacterViewer");
    };
    let root_ctx = root_reply.context.expect("CharacterViewer returned semantic PinContext");
    assert!(root_ctx.summary.as_str().contains("Sparrow"), "expected Sparrow in summary: {:?}", root_ctx.summary);

    // 3. Open `head.sculpt` alongside `wren` and verify SculptViewer pins as a second independent actor.
    harness.tell(
        viewers,
        &ViewerAction::OpenFile {
            pane: PaneId::PRIMARY,
            stage: project,
            head: branch_head.clone(),
            path: TreePath::parse("head.sculpt").expect("sculpt path"),
        },
    )?;
    run(&mut harness, 48);

    let after_sculpt_ask = harness.ask(viewers, &ReadViewerSnapshot)?;
    run(&mut harness, 4);
    let Answered::Yes(after_sculpt) = harness.answer(after_sculpt_ask)? else {
        panic!("ReadViewerSnapshot after sculpt open");
    };
    let sculpt_resolved = after_sculpt.active_target.as_ref().expect("sculpt resolved");
    assert_eq!(sculpt_resolved.selected, ViewerKind::Actor(SculptViewer::NAME));

    let probe_sculpt = harness
        .ask(viewers, &ProbeActiveViewerPin { pane: PaneId::PRIMARY, point: aethereal_math::Vec2::new(64.0, 64.0) })?;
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
        3,
        "both CharacterViewers and SculptViewer remain pinned as separate per-tab actors"
    );

    Ok(())
}

#[test]
#[allow(
    clippy::too_many_lines,
    reason = "end-to-end bundled wasm PatchStage and InboxStage deployment, hydration, and playback opt-out"
)]
fn viewer_bridge_deploys_bundled_patch_and_inbox_stages_and_hydrates_them() -> Result<(), Unheard> {
    use crate::runtime::release::{PATCH_STAGE_KEY, bundled_patch_wasm};
    use aethereal_bloomery_agent::{
        DEFAULT_AGENT_KIND_NAME, DataLink, HumanInbox, InboxEntry, InboxEntryId, InboxEntryKind, Patch,
        colony_agent_path,
    };
    use aethereal_bloomery_patch::{InboxStage, PatchStage};
    use aethereal_bloomery_stage::{
        ACTIVE_STAGES, AttentionFrameId, AttentionFrameRole, AttentionItem, AttentionResolution, AttentionSummary,
        AttentionVerdict, CostEntrySummary, CostProofTier, CostSummary, DomainReviewCard, MergeStatus, PatchDiffStats,
        ReviewDomain, StageInputKind, StageSet, StageTabKind, SteeringCadence, TrajectoryPhase,
    };
    use aethereal_data::FixedStr;

    let mut harness = bridged()?;
    let _bus = harness.root::<StageBus>();
    let viewers = harness.root::<Viewers<()>>();
    let board = harness.root::<Screens>();

    let patch_wasm = bundled_patch_wasm().expect("aethereal-bloomery-patch bundled wasm").to_vec();
    let mut batch = Batch::new();
    let patch_wasm_ref = batch.stage(&Blob(patch_wasm))?;
    let mut stage_set = StageSet::default();
    stage_set.bundles.insert(FixedStr::<64>::try_from(PATCH_STAGE_KEY).expect("patch key"), patch_wasm_ref);
    let stage_set_ref = batch.stage(&stage_set)?;
    batch.event(&ACTIVE_STAGES.move_to(stage_set_ref).into_event(), Cause::Seed)?;
    commit_batch(&mut harness, &batch)?;
    run(&mut harness, 48);

    // 1. Both PatchStage (Input = Patch) and InboxStage (Input = HumanInbox) are discovered with playback disabled.
    let snap_ask = harness.ask(viewers, &ReadViewerSnapshot)?;
    run(&mut harness, 4);
    let Answered::Yes(snap) = harness.answer(snap_ask)? else {
        panic!("ReadViewerSnapshot after deploying aethereal-bloomery-patch");
    };
    let patch_manifest =
        snap.stages.iter().find(|s| s.actor_kind == PatchStage::NAME).expect("PatchStage discovered in ACTIVE_STAGES");
    assert!(!patch_manifest.supports_playback, "PatchStage must opt out of playback bar (ADR-0006)");
    assert!(matches!(patch_manifest.input, StageInputKind::BlobKind(_)));

    let inbox_manifest =
        snap.stages.iter().find(|s| s.actor_kind == InboxStage::NAME).expect("InboxStage discovered in ACTIVE_STAGES");
    assert!(!inbox_manifest.supports_playback, "InboxStage must opt out of playback bar (ADR-0006)");
    assert!(matches!(inbox_manifest.input, StageInputKind::BlobKind(_)));

    // 2. Sync a patch with Sabi Cost, Sabi Attention, and DomainReviewCard, plus a HumanInbox entry.
    let project = StageId::Project(ProjectId::new(1));
    let diff_blob = aethereal_bloomery_stage::patch_diff_blob_for_id(77);
    let mut patch_batch = Batch::new();
    let tree_ref = patch_batch.stage(&Tree::default())?;
    let commit_ref = patch_batch.stage(&aethereal_bloomery_tree::Commit {
        tree: tree_ref,
        parents: Vec::new(),
        message: Str::from_static("Optimize trail loop"),
        author: Some(Str::from_static("agent")),
    })?;
    patch_batch.event(
        &aethereal_bloomery_views::PatchQueued {
            patch_id: 77,
            stage: project,
            title: Str::from_static("Optimize trail loop"),
            summary: Str::from_static("Avoid per-tick clone"),
            branch: HeadRef::Project(ProjectId::new(1)),
            crate_dir: Str::from_static("crates/trail"),
            commit: commit_ref,
            base_commit: aethereal_bloomery_stage::PatchCommitRef::Absent,
            base_tree: aethereal_bloomery_stage::PatchTreeRef::Absent,
            tree: tree_ref,
            build: Seq::new(1),
            pin: aethereal_bloomery_stage::PatchDeployPin::Absent,
            files_touched: Str::from_static("src/trail.rs"),
            diff_stats: PatchDiffStats { files: 1, added: 2, removed: 1 },
            diff_lines: vec![
                Str::from_static("--- a/src/trail.rs"),
                Str::from_static("+++ b/src/trail.rs"),
                Str::from_static("@@ -1,1 +1,2 @@"),
                Str::from_static("-let v = x.clone();"),
                Str::from_static("+let v = &x;"),
            ],
            merge_status: MergeStatus::Clean,
            cost: CostSummary {
                entries: vec![CostEntrySummary {
                    fn_id: Str::from_static("trail::step"),
                    time_bound: Str::from_static("O(n)"),
                    space_bound: Str::from_static("O(1)"),
                    allocs_bound: Str::from_static("0"),
                    proof_tier: CostProofTier::StaticMir,
                    certificate_prefix: Str::from_static("8f3c2a1b9e40"),
                    assumes_open: false,
                    super_linear: false,
                }],
                proved_closed_count: 1,
                super_linear_count: 0,
                unproved_count: 0,
                budget_breaches: 0,
            },
            attention: AttentionSummary {
                cadence: SteeringCadence::PerCompile,
                phase: TrajectoryPhase::Converging,
                items: vec![AttentionItem {
                    frame_id: AttentionFrameId::from_external("alloc:trail::step"),
                    fingerprint: Str::from_static("fp-1"),
                    axis: Str::from_static("allocation"),
                    role: AttentionFrameRole::Defect,
                    objective_score: 75,
                    taste_score: 60,
                    summary: Str::from_static("Buffer pre-sized"),
                    location: Str::from_static("src/trail.rs:1"),
                    why_trail: Str::from_static("bounded by capacity"),
                    budget_note: Str::empty(),
                    resolution: AttentionResolution::Discharged {
                        reason: Str::from_static("Capacity pre-warmed at init"),
                    },
                    verdict: AttentionVerdict::Unrated,
                }],
                open_defects: 0,
                open_hotspots: 0,
                addressed_count: 0,
                discharged_count: 1,
                balloon_squeeze: false,
                taste_calibrated: false,
            },
            attention_report_json: Str::empty(),
        },
        Cause::Seed,
    )?;
    patch_batch.event(
        &aethereal_bloomery_stage::DomainReviewAttached {
            patch_id: Some(77),
            branch: Str::from_static("project/1"),
            commit: Some(commit_ref.digest()),
            card: DomainReviewCard {
                title: Str::from_static("Trail Ribbon"),
                domain: ReviewDomain::default(),
                summary: Str::from_static("Zero-copy borrow preserves ribbon geometry"),
                comparisons: Vec::new(),
                metrics: Vec::new(),
                critiques: Vec::new(),
                audio_ab: None,
            },
        },
        Cause::Seed,
    )?;
    commit_batch(&mut harness, &patch_batch)?;
    harness.tell(
        viewers,
        &aethereal_bloomery_agent::ColonySnapshot {
            inbox: HumanInbox {
                entries: vec![InboxEntry {
                    id: InboxEntryId::new(1),
                    sender: colony_agent_path(
                        &aethereal_data::ActorPath::new("bloomery.colony"),
                        aethereal_data::KindName::new(DEFAULT_AGENT_KIND_NAME),
                        1,
                    ),
                    kind: InboxEntryKind::Patch,
                    title: Str::from_static("Optimize trail loop"),
                    body: Str::from_static("Avoid per-tick clone"),
                    attachments: vec![DataLink::for_kind::<Patch>(diff_blob, Str::from_static("Patch #77"))],
                    created_at_millis: 1000,
                    read: false,
                    resolved: false,
                }],
            },
            ..Default::default()
        },
    )?;
    run(&mut harness, 8);

    // 3. Open PatchStage and InboxStage via StageBus -> Screens pins both live wasm stages!
    harness
        .tell(viewers, &ViewerAction::OpenPatchStage { pane: PaneId::PRIMARY, project: StageId::Void, patch_id: 77 })?;
    run(&mut harness, 48);
    harness.tell(viewers, &ViewerAction::OpenInboxStage { pane: PaneId::PRIMARY, project: StageId::Void })?;
    run(&mut harness, 48);

    let after_ask = harness.ask(viewers, &ReadViewerSnapshot)?;
    run(&mut harness, 4);
    let Answered::Yes(after_snap) = harness.answer(after_ask)? else {
        panic!("ReadViewerSnapshot after opening PatchStage + InboxStage");
    };
    let patch_tab =
        after_snap.open_stages.iter().find(|t| t.tab_kind == StageTabKind::Patch(77)).expect("PatchStage tab open");
    assert!(!patch_tab.supports_playback);
    assert_eq!(patch_tab.actor_kind, PatchStage::NAME);

    let inbox_tab =
        after_snap.open_stages.iter().find(|t| t.tab_kind == StageTabKind::Inbox).expect("InboxStage tab open");
    assert!(!inbox_tab.supports_playback);
    assert_eq!(inbox_tab.actor_kind, InboxStage::NAME);

    let listed_ask = harness.ask(board, &aethereal_ui::ListScreens)?;
    run(&mut harness, 4);
    let Answered::Yes(listed) = harness.answer(listed_ask)? else {
        panic!("ListScreens reply");
    };
    assert_eq!(listed.screens.len(), 2, "both PatchStage and InboxStage pinned as live wasm screens");

    let reactors = harness.root::<Reactors>();
    let patch_query = harness.put(to_bytes(&aethereal_bloomery_views::ReviewQuery::Patch(77))?)?;
    let patch_ask =
        harness.ask(reactors, &QueryView { view: aethereal_bloomery_views::ReviewView::NAME, query: patch_query })?;
    let Answered::Yes(ViewQueried::Answer { payload, .. }) = harness.answer(patch_ask)? else {
        panic!("ReviewView answers Patch(77)");
    };
    let bytes = harness.read(&payload).expect("ReviewView payload bytes");
    let answer: aethereal_bloomery_views::ReviewAnswer =
        aethereal_data::from_bytes(bytes, &mut aethereal_data::Budget::new(1 << 20))?;
    let detail = match answer {
        aethereal_bloomery_views::ReviewAnswer::Patch(aethereal_bloomery_views::ReviewPatchLookup::Found(detail)) => {
            detail
        }
        other => panic!("expected Found(detail) for patch 77, got {other:?}"),
    };
    assert_eq!(detail.summary.id, 77);
    assert_eq!(aethereal_bloomery_stage::patch_diff_blob_for_id(detail.summary.id), diff_blob);
    assert_eq!(detail.summary.review_cards.len(), 1);
    assert_eq!(detail.summary.cost.proved_closed_count, 1);
    assert_eq!(detail.summary.attention.items.len(), 1);

    Ok(())
}

#[test]
fn viewer_bridge_move_stage_tab_suspends_moved_active_tab_and_switches_or_reveals_void() -> Result<(), Unheard> {
    // Catches `Viewers::move_stage_tab` leaving a moved active Stage tab pinned and active in the old viewed
    // project's center well instead of suspending it and switching to another open tab or revealing Void backdrop.
    use aethereal_bloomery_pong::Pong;
    use aethereal_bloomery_stage::{ACTIVE_STAGES, StageSet};
    use aethereal_data::FixedStr;
    use aethereal_ui::DefaultPin;

    let mut harness = bridged()?;
    let bus = harness.root::<StageBus>();
    let viewers = harness.root::<Viewers<()>>();
    harness.add_root::<FrameProbe>(&(), FrameProbeConfig)?;
    let frame_probe = harness.root::<FrameProbe>();
    harness.tell(
        bus,
        &StageBusCommand::SetStageRect(Some(StageRect { x: 240.0, y: 40.0, width: 760.0, height: 640.0 })),
    )?;
    harness.tell(
        viewers,
        &ViewerAction::SetViewport(ViewerViewport::from_option(Some(StageRect {
            x: 240.0,
            y: 40.0,
            width: 760.0,
            height: 640.0,
        }))),
    )?;

    let pong_wasm = <Pong as DefaultPin>::WASM.to_vec();
    let mut batch = Batch::new();
    let pong_ref = batch.stage(&Blob(pong_wasm))?;
    let mut stage_set = StageSet::default();
    stage_set
        .bundles
        .insert(FixedStr::<64>::try_from(crate::runtime::release::PONG_STAGE_KEY).expect("pong key"), pong_ref);
    let set_ref = batch.stage(&stage_set)?;
    batch.event(&ACTIVE_STAGES.move_to(set_ref).into_event(), Cause::Seed)?;
    commit_batch(&mut harness, &batch)?;
    run(&mut harness, 16);

    for _ in 0..2 {
        harness.tell(
            viewers,
            &ViewerAction::OpenStage { pane: PaneId::PRIMARY, project: StageId::Void, actor_kind: Pong::NAME },
        )?;
        run(&mut harness, 16);
    }

    let ask1 = harness.ask(viewers, &ReadViewerSnapshot)?;
    run(&mut harness, 4);
    let Answered::Yes(snap1) = harness.answer(ask1)? else {
        panic!("ReadViewerSnapshot must answer");
    };
    let tab1 = snap1.open_stages[0].tab_id;
    let tab2 = snap1.open_stages[1].tab_id;
    assert_eq!(snap1.active_stage_tab, Some(tab2));

    // Move active `tab2` out of viewed Void into Project(1) -> suspends `tab2` and activates remaining `tab1`!
    let project_1 = StageId::Project(ProjectId::new(1));
    harness.tell(viewers, &ViewerAction::MoveStageTab { tab_id: tab2, project: project_1 })?;
    run(&mut harness, 12);

    let ask2 = harness.ask(viewers, &ReadViewerSnapshot)?;
    run(&mut harness, 4);
    let Answered::Yes(snap2) = harness.answer(ask2)? else {
        panic!("ReadViewerSnapshot must answer");
    };
    assert_eq!(snap2.active_stage_tab, Some(tab1), "remaining Void tab becomes active");
    assert!(!snap2.open_stages.iter().find(|t| t.tab_id == tab2).expect("tab2").active);
    assert_eq!(snap2.open_stages.iter().find(|t| t.tab_id == tab2).expect("tab2").project, project_1);
    assert!(snap2.open_stages.iter().find(|t| t.tab_id == tab1).expect("tab1").active);
    assert_eq!(harness.state(frame_probe)?.active_viewer_pin(), Some(&tab1.pin_name()));

    // Move last remaining Void tab `tab1` into Project(1) -> suspends `tab1` and clears active_stage_tab to None!
    harness.tell(viewers, &ViewerAction::MoveStageTab { tab_id: tab1, project: project_1 })?;
    run(&mut harness, 12);

    let ask3 = harness.ask(viewers, &ReadViewerSnapshot)?;
    run(&mut harness, 4);
    let Answered::Yes(snap3) = harness.answer(ask3)? else {
        panic!("ReadViewerSnapshot must answer");
    };
    assert_eq!(snap3.active_stage_tab, None, "no active stage tab remains in Void");
    assert_eq!(snap3.active_pin(), None);
    assert!(!snap3.open_stages.iter().find(|t| t.tab_id == tab1).expect("tab1").active);
    assert_eq!(
        harness.state(frame_probe)?.effective_stage_pin(),
        Some(StageId::Void),
        "moving the last active stage tab out reveals the Void backdrop"
    );

    Ok(())
}

/// Request handled by [`DaemonsControlBridge`] to hand tests the capability-gated `DaemonsControl` handle.
#[derive(Debug, Clone, Copy, Plain)]
#[kind(name = "bloomery.test.get_daemons_control")]
struct GetDaemonsControl;

/// Answer carrying `Daemons`'s `ProtocolRef<DaemonsControl>` to integration tests.
#[derive(Debug, Clone, Copy, Bound)]
#[kind(name = "bloomery.test.daemons_control_handle")]
struct DaemonsControlHandle {
    control: aethereal_actor::ErasedActorRef,
}

/// Startup configuration for [`DaemonsControlBridge`].
#[derive(Debug, Clone, Copy, Bound)]
#[kind(name = "bloomery.test.daemons_control_bridge_config")]
struct DaemonsControlBridgeConfig {
    control: aethereal_actor::ProtocolRef<aethereal_daemons::DaemonsControl>,
}

/// Test-only root capturing `ProtocolRef<DaemonsControl>` from `Daemons::bootstrap`.
#[derive(Debug, Bound)]
#[kind(name = "bloomery.test.daemons_control_bridge")]
struct DaemonsControlBridge {
    control: aethereal_actor::ProtocolRef<aethereal_daemons::DaemonsControl>,
}

#[actor]
impl DaemonsControlBridge {
    fn begin(config: DaemonsControlBridgeConfig, _: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        Ok(Self { control: config.control })
    }

    #[request]
    fn get_control(&mut self, _: GetDaemonsControl) -> Result<Reply<DaemonsControlHandle>, Fault> {
        Ok(Reply::Now(DaemonsControlHandle { control: self.control.erase() }))
    }
}

impl<H: aethereal_substrate::Host> aethereal_substrate::Bootstrap<H> for DaemonsControlBridge {
    const SECTION: &'static str = "test_daemons_control_bridge";
    type Settings = ();
    type Needs = (aethereal_actor::ProtocolRef<aethereal_daemons::DaemonsControl>,);
    type Provides = ();

    async fn bootstrap(
        (): Self::Settings,
        (control,): Self::Needs,
        cx: &mut aethereal_substrate::Bootstrapping<'_, H, Self>,
    ) -> Result<Self::Provides, aethereal_substrate::Unbuilt> {
        cx.begin(&(), DaemonsControlBridgeConfig { control })?;

        Ok(())
    }
}

#[test]
#[allow(
    clippy::too_many_lines,
    reason = "end-to-end auto-start publish barrier, shared BakerDaemon holders, and RestartDaemon SetBaker reconnect"
)]
fn ichor_publish_auto_starts_baker_daemon_shared_by_viewers_and_reconnects_on_restart() -> Result<(), Unheard> {
    // Catches `guests/ichor` failing to auto-start `BakerDaemon` during `Library::PublishBytes`, `CharacterViewer` or
    // `SculptViewer` spawning private bakers instead of sharing `BakerDaemon` via `depends(BakerDaemon as Baking)`, or
    // `RestartDaemon` killing viewers or failing to reconnect child `IchorStage`s via `SetBaker`.
    use aethereal_actor::Table;
    use aethereal_bloomery_ichor::{CharacterViewer, SculptViewer};
    use aethereal_bloomery_stage::{ACTIVE_STAGES, StageSet};
    use aethereal_daemons::{DaemonState, ListDaemons, RestartDaemon, RestartRefused, RestartResult, StopMode};
    use aethereal_data::FixedStr;
    use aethereal_ichor_mesh::{BakerDaemon, Sculpt};
    use aethereal_library::{BytesPublished, Defaulted, Defaults, PublishBytes};
    use aethereal_tools::ListTools;

    let vault: Arc<dyn Vault> = Arc::new(Memory::default());
    let settings = EngineSettings { read_limit: 1 << 24, mail_bytes: 0, blob_bytes: 1 << 28, ..Default::default() };
    let built = Bench::program()
        .with_cycle::<(Tick, Prepare, Render)>()
        .with_guests(Arc::new(Runtime::default()))
        .with_engine(settings)
        .root::<Windows>()
        .root::<Renderer>()
        .root_with::<Files>(BenchFilesSettings::default())
        .root::<Library>()
        .root::<Tools>()
        .root::<Daemons>()
        .root::<DaemonsControlBridge>()
        .root::<Journal>()
        .root::<aethereal_bloomery_program::Driver>()
        .root::<Reactors>()
        .root::<aethereal_process::Processes>()
        .root::<aethereal_acp::Acp>()
        .root::<aethereal_mcp::Mcp>()
        .root::<aethereal_bloomery_acp::AcpSessions>()
        .root::<JournalMount>()
        .root::<StageBus>()
        .root::<crate::runtime::ReviewQueue>()
        .root::<Screens>()
        .root::<Toolbox<(DaemonsTools, ScreensTools), Tools>>()
        .root_by::<crate::runtime::StandaloneViewers<()>>(ViewersSettings::default())
        .draws::<(Screens,)>()
        .build()
        .map_err(|error| Unheard::Program(error.to_string()))?;
    let mut harness = Harness::over(built)?;
    let services = Services::none().with::<dyn Vault>(Arc::clone(&vault));
    Steps::engine(harness.host()).set_jobs(Arc::new(Inline::new(Arc::new(services))));
    Steps::engine(harness.host()).set_blocking(Arc::new(InlineBlocking));
    run(&mut harness, 1);
    deploy_views(&mut harness)?;

    let library = harness.root::<Library>();
    let tools = harness.root::<Tools>();
    let daemons = harness.root::<Daemons>();
    let bus = harness.root::<StageBus>();
    let viewers = harness.root::<Viewers<()>>();
    let board = harness.root::<Screens>();
    let control_bridge = harness.root::<DaemonsControlBridge>();

    let control_ask = harness.ask(control_bridge, &GetDaemonsControl)?;
    run(&mut harness, 2);
    let Answered::Yes(DaemonsControlHandle { control }) = harness.answer(control_ask)? else {
        panic!("DaemonsControlBridge must return DaemonsControl");
    };
    let control = aethereal_actor::ProtocolRef::<aethereal_daemons::DaemonsControl>::found(control.seated());

    // Wait for Library to finish its initial Code scan and Daemons to register its PublishHook.
    let open = harness.ask(library, &Defaults { modules: Vec::new() })?;
    run(&mut harness, 2);
    assert!(matches!(harness.answer(open)?, Answered::Yes(Defaulted::Taken { .. })));

    // Verify DaemonsTools registered its 4 management tools in Tools.
    let tools_ask = harness.ask(tools, &ListTools)?;
    run(&mut harness, 2);
    let Answered::Yes(sheets) = harness.answer(tools_ask)? else {
        panic!("ListTools must answer");
    };
    for name in ["list_daemons", "start_daemon", "stop_daemon", "restart_daemon"] {
        assert!(sheets.tools.iter().any(|sheet| sheet.name.as_str() == name), "missing DaemonsTools tool {name}");
    }

    // Before publishing `guests/ichor`, no BakerDaemon is running.
    let before_ask = harness.ask(daemons, &ListDaemons)?;
    run(&mut harness, 2);
    let Answered::Yes(before_list) = harness.answer(before_ask)? else {
        panic!("ListDaemons before publish must answer");
    };
    assert!(
        !before_list.daemons.iter().any(|entry| entry.kind == BakerDaemon::NAME),
        "BakerDaemon must not exist before guests/ichor is published"
    );

    // 1. Publish `aethereal_bloomery_ichor::wasm()` directly into Library with ZERO manual StartDaemon call.
    let ichor_wasm = aethereal_bloomery_ichor::wasm().to_vec();
    let ichor_blob = harness.put(ichor_wasm.clone())?;
    let publish_ask = harness.ask(library, &PublishBytes { modules: vec![ichor_blob] })?;
    let published = harness.answer(publish_ask)?;
    assert!(
        matches!(published, Answered::Yes(BytesPublished::Published { .. })),
        "guests/ichor must publish cleanly: {published:?}"
    );

    // Immediately after PublishBytes returns, BakerDaemon must already be Running via the publish barrier.
    let after_publish_ask = harness.ask(daemons, &ListDaemons)?;
    run(&mut harness, 2);
    let Answered::Yes(after_publish) = harness.answer(after_publish_ask)? else {
        panic!("ListDaemons after publish must answer");
    };
    let baker_entry_0 = after_publish
        .daemons
        .iter()
        .find(|entry| entry.kind == BakerDaemon::NAME)
        .expect("PublishBytes barrier must auto-start BakerDaemon before returning");
    assert_eq!(baker_entry_0.state, DaemonState::Running);
    let baker_path = baker_entry_0.path.clone();
    let baker_gen0 = Table::resolve_binding(Steps::engine(harness.host()).table(), &baker_path)
        .expect("BakerDaemon gen0 bound in engine Table")
        .id;

    // 2. Seed ACTIVE_STAGES + a character bundle and sculpt file, and open BOTH viewers via Viewers.
    harness.tell(
        bus,
        &StageBusCommand::SetStageRect(Some(StageRect { x: 240.0, y: 40.0, width: 760.0, height: 640.0 })),
    )?;
    harness.tell(
        viewers,
        &ViewerAction::SetViewport(ViewerViewport::from_option(Some(StageRect {
            x: 240.0,
            y: 40.0,
            width: 760.0,
            height: 640.0,
        }))),
    )?;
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
        rig_family: aethereal_ichor_asset::RigBinding::Family(aethereal_ichor_asset::RigFamily::Humanoid),
        slots: aethereal_ichor_asset::AssetSlots::default(),
    };
    let asset_json = aethereal_ichor_asset::encode_manifest(&manifest).expect("encode binary manifest");
    let asset_json_ref = batch.stage(&Blob(asset_json))?;
    let sculpt = Sculpt {
        bones: vec![Str::from_static("root")],
        expressions: vec![Str::from_static("smile")],
        pieces: Vec::new(),
    };
    let sculpt_ref = batch.stage(&Blob(sculpt.to_file().expect("encode sculpt file")))?;
    let torso_sculpt = Sculpt {
        bones: vec![Str::from_static("root"), Str::from_static("spine")],
        expressions: vec![Str::from_static("breathe")],
        pieces: Vec::new(),
    };
    let torso_ref = batch.stage(&Blob(torso_sculpt.to_file().expect("encode torso sculpt")))?;

    let mut char_entries = BTreeMap::new();
    char_entries
        .insert(Name::parse(aethereal_ichor_asset::MANIFEST_FILE).expect("manifest name"), Node::File(asset_json_ref));
    let char_dir_ref = batch.stage(&Tree::new(char_entries))?;

    let mut root_entries = BTreeMap::new();
    root_entries.insert(Name::parse("wren").expect("wren dir"), Node::Directory(char_dir_ref));
    root_entries.insert(Name::parse("head.sculpt").expect("sculpt name"), Node::File(sculpt_ref));
    root_entries.insert(Name::parse("torso.sculpt").expect("torso sculpt name"), Node::File(torso_ref));
    let root_tree_ref = batch.stage(&Tree::new(root_entries))?;
    let commit_ref = batch.stage(&Commit {
        tree: root_tree_ref,
        parents: Vec::new(),
        message: Str::from_static("seed ichor assets for shared BakerDaemon test"),
        author: Some(Str::from_static("test")),
    })?;
    let project = StageId::Project(ProjectId::new(1));
    let branch_head = HeadRef::Branch(Str::from_static("main"));
    let journal_head = Head::<Commit>::new(branch_head.to_symbol().expect("valid head"));
    batch.event(&journal_head.move_to(commit_ref).into_event(), Cause::Seed)?;
    commit_batch(&mut harness, &batch)?;
    run(&mut harness, 32);

    harness.tell(
        viewers,
        &ViewerAction::OpenFile {
            pane: PaneId::PRIMARY,
            stage: project,
            head: branch_head.clone(),
            path: TreePath::parse("wren/ichor.asset.bin").expect("wren path"),
        },
    )?;
    run(&mut harness, 48);

    harness.tell(
        viewers,
        &ViewerAction::OpenFile {
            pane: PaneId::PRIMARY,
            stage: project,
            head: branch_head.clone(),
            path: TreePath::parse("head.sculpt").expect("sculpt path"),
        },
    )?;
    run(&mut harness, 48);

    // Verify BOTH CharacterViewer and SculptViewer (and their two child IchorStages) hold the SAME BakerDaemon gen0.
    let shared_ask = harness.ask(daemons, &ListDaemons)?;
    run(&mut harness, 2);
    let Answered::Yes(shared_list) = harness.answer(shared_ask)? else {
        panic!("ListDaemons with viewers must answer");
    };
    let baker_shared = shared_list.daemons.iter().find(|entry| entry.kind == BakerDaemon::NAME).expect("BakerDaemon");
    assert_eq!(baker_shared.state, DaemonState::Running);
    let stage_kind = KindName::new("ichor.render.stage");
    let has_kind = |holders: &[aethereal_daemons::HolderSummary], kind: &KindName| -> usize {
        holders.iter().filter(|holder| holder.path.as_ref().is_some_and(|path| path.last().kind() == kind)).count()
    };
    assert_eq!(
        has_kind(&baker_shared.holders, &CharacterViewer::NAME),
        1,
        "CharacterViewer must hold BakerDaemon: {:?}",
        baker_shared.holders
    );
    assert_eq!(
        has_kind(&baker_shared.holders, &SculptViewer::NAME),
        1,
        "SculptViewer must hold BakerDaemon: {:?}",
        baker_shared.holders
    );
    // Verify both viewers spawned their child IchorStages (each handed BakerSource::At(baker_gen0)).
    let viewer_paths: Vec<ActorPath> = baker_shared.holders.iter().filter_map(|holder| holder.path.clone()).collect();
    assert_eq!(viewer_paths.len(), 2, "expected exactly 2 viewer holders: {viewer_paths:?}");
    for viewer_path in &viewer_paths {
        let stage_path = viewer_path.child(&PathSegment::new(stage_kind.clone(), &())).expect("stage path");
        assert!(
            Table::resolve(Steps::engine(harness.host()).table(), &stage_path).is_some(),
            "viewer {viewer_path} must own a live child IchorStage at {stage_path}"
        );
    }

    // StopMode::Unused must refuse restart while viewers rely on BakerDaemon.
    let refused_ask =
        harness.ask(control, &RestartDaemon { kind: BakerDaemon::NAME, key: None, mode: StopMode::Unused })?;
    run(&mut harness, 4);
    let Answered::Yes(RestartResult::Refused(RestartRefused::InUse { holders })) = harness.answer(refused_ask)? else {
        panic!("StopMode::Unused must refuse RestartDaemon while viewers rely on BakerDaemon");
    };
    assert!(holders.len() >= 2, "InUse must report live viewer holders: {holders:?}");

    // 3. Restart BakerDaemon via DaemonsControl::RestartDaemon(StopMode::Force) -> viewers survive and reconnect
    // their child IchorStages via SetBaker to the fresh BakerDaemon generation!
    let restart_ask =
        harness.ask(control, &RestartDaemon { kind: BakerDaemon::NAME, key: None, mode: StopMode::Force })?;
    let restarted = harness.answer(restart_ask)?;
    assert!(
        matches!(restarted, Answered::Yes(RestartResult::Restarted { .. })),
        "RestartDaemon(Force) must respawn BakerDaemon: {restarted:?}"
    );

    // Advance several cycles so both viewers handle Ended(gen0), re-resolve gen1, watch gen1, and send SetBaker.
    run(&mut harness, 16);

    let baker_gen1 = Table::resolve_binding(Steps::engine(harness.host()).table(), &baker_path)
        .expect("BakerDaemon gen1 bound in engine Table")
        .id;
    assert_ne!(baker_gen0, baker_gen1, "RestartDaemon must spawn a fresh concrete BakerDaemon generation");

    let list_screens_ask = harness.ask(board, &aethereal_ui::ListScreens)?;
    run(&mut harness, 4);
    let Answered::Yes(listed_screens) = harness.answer(list_screens_ask)? else {
        panic!("ListScreens after BakerDaemon restart must answer");
    };
    assert_eq!(listed_screens.screens.len(), 2, "both CharacterViewer and SculptViewer must stay alive across restart");

    let reconnected_ask = harness.ask(daemons, &ListDaemons)?;
    run(&mut harness, 2);
    let Answered::Yes(reconnected_list) = harness.answer(reconnected_ask)? else {
        panic!("ListDaemons after restart must answer");
    };
    let baker_reconnected =
        reconnected_list.daemons.iter().find(|entry| entry.kind == BakerDaemon::NAME).expect("BakerDaemon gen1");
    assert_eq!(baker_reconnected.state, DaemonState::Running);
    let performer_kind = KindName::new("ichor.render.performer");
    assert_eq!(
        has_kind(&baker_reconnected.holders, &stage_kind),
        2,
        "both viewers' child IchorStages must reconnect to BakerDaemon gen1 via SetBaker: {:?}",
        baker_reconnected.holders
    );
    assert!(
        has_kind(&baker_reconnected.holders, &performer_kind) >= 1,
        "active IchorStage Performer must receive forwarded SetBaker for BakerDaemon gen1: {:?}",
        baker_reconnected.holders
    );
    for viewer_path in &viewer_paths {
        let stage_path = viewer_path.child(&PathSegment::new(stage_kind.clone(), &())).expect("stage path");
        assert!(
            Table::resolve(Steps::engine(harness.host()).table(), &stage_path).is_some(),
            "child IchorStage at {stage_path} must stay alive across BakerDaemon restart"
        );
    }

    // Open a second sculpt (`torso.sculpt`, 2 bones) on the existing SculptViewer so its live child IchorStage
    // issues a fresh `Replace` -> `Bake` through the SetBaker-reconnected BakerDaemon gen1 (would fail with an
    // AssetStatus::Error `status` field if Stage were still pointing at the ended BakerDaemon gen0).
    harness.tell(
        viewers,
        &ViewerAction::OpenFile {
            pane: PaneId::PRIMARY,
            stage: project,
            head: branch_head,
            path: TreePath::parse("torso.sculpt").expect("torso sculpt path"),
        },
    )?;
    run(&mut harness, 48);

    let probe_ask = harness
        .ask(viewers, &ProbeActiveViewerPin { pane: PaneId::PRIMARY, point: aethereal_math::Vec2::new(64.0, 64.0) })?;
    run(&mut harness, 12);
    let Answered::Yes(probe_reply) = harness.answer(probe_ask)? else {
        panic!("SculptViewer must remain responsive after BakerDaemon restart");
    };
    let sculpt_ctx = probe_reply.context.expect("SculptViewer returned semantic PinContext after restart");
    assert!(
        sculpt_ctx.fields.iter().any(|(k, v)| k.as_str() == "bones" && v.as_str() == "2"),
        "SculptViewer must load torso.sculpt (bones=2) via SetBaker-reconnected BakerDaemon gen1: {:?}",
        sculpt_ctx.fields
    );
    assert!(
        !sculpt_ctx.fields.iter().any(|(k, _)| k.as_str() == "status"),
        "SculptViewer must finish baking via BakerDaemon gen1 with AssetStatus::Loaded (no status error): {:?}",
        sculpt_ctx.fields
    );

    Ok(())
}

fn build_valid_character_bundle_blobs(
    name: &'static str,
    base_color: aethereal_math::Vec3,
    likeness: aethereal_ichor_render::Likeness,
) -> BTreeMap<&'static str, Vec<u8>> {
    use aethereal_ichor_asset::{
        AssetId, AssetKind, AssetManifest, AssetSlots, MANIFEST_FILE, Materials, RigBinding, RigFamily, SlotFile,
        encode_manifest, encode_slot,
    };
    use aethereal_ichor_render::{Material, Medium};
    use aethereal_ichor_rig::RigSpec;
    use aethereal_ichor_sdf::{
        Bone, BoneId, Form, MaterialId, NodeId, Paint, Parent, RigidPose, SdfNode, Shape, Skeleton, Solid,
    };
    use aethereal_math::Vec3;

    let form = Form {
        skeleton: Skeleton {
            bones: vec![Bone { name: Str::from_static("root"), parent: Parent::Root, rest: RigidPose::IDENTITY }],
        },
        materials: 1,
        nodes: vec![SdfNode::Shape {
            shape: Shape::RoundCone {
                from: Vec3::new(0.0, 0.2, 0.0),
                to: Vec3::new(0.0, 1.4, 0.0),
                from_radius_meters: 0.25,
                to_radius_meters: 0.2,
            },
            paint: Paint { material: MaterialId(0), pigment: [220, 200, 180, 255], ink: 0.0 },
            bone: BoneId(0),
        }],
        solids: vec![Solid::new(NodeId(0))],
        ribbons: Vec::new(),
        expressions: Vec::new(),
        glows: Vec::new(),
    };
    let rig = RigSpec {
        center: BoneId(0),
        mass_kilograms: 6.0,
        legs: Vec::new(),
        gaze: Vec::new(),
        chains: Vec::new(),
        hinges: Vec::new(),
        sways: Vec::new(),
        habits: Vec::new(),
    };
    let materials = Materials(vec![Material {
        medium: Medium::Cloth,
        roughness: 0.75,
        cover: 0.0,
        base: base_color,
        granulation: 0.35,
        emission: Vec3::ZERO,
        rim: 0.15,
        sway_meters: 0.0,
    }]);
    let manifest = AssetManifest {
        id: AssetId(aethereal_data::Digest::of(b"figure-live-reload")),
        name: Str::from_static(name),
        kind: AssetKind::Character,
        tags: Vec::new(),
        rig_family: RigBinding::Family(RigFamily::Humanoid),
        slots: AssetSlots {
            form: SlotFile::File(Str::from_static("form.bin")),
            rig: SlotFile::File(Str::from_static("rig.bin")),
            likeness: SlotFile::File(Str::from_static("likeness.bin")),
            materials: SlotFile::File(Str::from_static("materials.bin")),
            sculpts: Vec::new(),
            ..AssetSlots::default()
        },
    };

    BTreeMap::from([
        (MANIFEST_FILE, encode_manifest(&manifest).expect("encode manifest")),
        ("form.bin", encode_slot(&form).expect("encode form")),
        ("rig.bin", encode_slot(&rig).expect("encode rig")),
        ("likeness.bin", encode_slot(&likeness).expect("encode likeness")),
        ("materials.bin", encode_slot(&materials).expect("encode materials")),
    ])
}

#[test]
#[allow(
    clippy::too_many_lines,
    reason = "verifies bundle Merkle watching, unrelated-commit suppression, and error/recovery reloads"
)]
fn viewer_bridge_reloads_bundle_on_sibling_edit_ignores_unrelated_commits_and_keeps_viewer_pinned()
-> Result<(), Unheard> {
    // Catches Viewers reloading a bundle viewer on unrelated branch edits, failing to detect sibling edits inside
    // the enclosing bundle directory, or unpinning/respawning an open bundle viewer on temporary malformed edits.
    let mut harness = bridged()?;
    let viewers = harness.root::<Viewers<()>>();
    let p1 = ProjectId::new(1);
    let stage1 = StageId::Project(p1);
    let head_ref = HeadRef::Branch(Str::from_static("main"));
    let head_sym = head_ref.to_symbol().expect("valid head symbol");

    let bundle_spec = character_viewer_spec(ViewerOrigin::Studio);
    let pin1 = StageTabId(1).pin_name();
    harness.add_root::<MockViewer>(&1, MockViewerConfig { pin_name: pin1.clone() })?;
    let viewer_actor = harness.keyed::<MockViewer>(&1);
    harness.tell(viewers, &ViewerAction::RegisterSpecs { specs: vec![bundle_spec] })?;
    run(&mut harness, 8);

    // Commit 1: characters/figure/{ichor.asset.bin, materials.bin} and unrelated docs/notes.txt.
    let manifest_v1 = aethereal_ichor_asset::encode_manifest(&aethereal_ichor_asset::AssetManifest {
        id: aethereal_ichor_asset::AssetId(aethereal_data::Digest::of(b"figure-mock-bundle")),
        name: Str::from_static("Lantern Keeper"),
        kind: aethereal_ichor_asset::AssetKind::Character,
        tags: Vec::new(),
        rig_family: aethereal_ichor_asset::RigBinding::Family(aethereal_ichor_asset::RigFamily::Humanoid),
        slots: aethereal_ichor_asset::AssetSlots::default(),
    })
    .expect("encode character manifest");
    let mut batch1 = Batch::new();
    let manifest_ref_v1 = batch1.stage(&Blob(manifest_v1.clone()))?;
    let materials_ref_v1 = batch1.stage(&Blob(b"materials-v1".to_vec()))?;
    let notes_ref_v1 = batch1.stage(&Blob(b"notes-v1".to_vec()))?;
    let figure_dir_v1 = batch1.stage(&Tree::new(BTreeMap::from([
        (Name::parse(aethereal_ichor_asset::MANIFEST_FILE).expect("name"), Node::File(manifest_ref_v1)),
        (Name::parse("materials.bin").expect("name"), Node::File(materials_ref_v1)),
    ])))?;
    let chars_dir_v1 = batch1
        .stage(&Tree::new(BTreeMap::from([(Name::parse("figure").expect("name"), Node::Directory(figure_dir_v1))])))?;
    let docs_dir_v1 = batch1
        .stage(&Tree::new(BTreeMap::from([(Name::parse("notes.txt").expect("name"), Node::File(notes_ref_v1))])))?;
    let root_v1 = batch1.stage(&Tree::new(BTreeMap::from([
        (Name::parse("characters").expect("name"), Node::Directory(chars_dir_v1)),
        (Name::parse("docs").expect("name"), Node::Directory(docs_dir_v1)),
    ])))?;
    let commit_v1 = batch1.stage(&Commit {
        tree: root_v1,
        parents: Vec::new(),
        message: Str::from_static("seed bundle"),
        author: None,
    })?;
    batch1.event(&Head::<Commit>::new(head_sym).move_to(commit_v1).into_event(), Cause::Seed)?;
    commit_batch(&mut harness, &batch1)?;
    run(&mut harness, 16);

    let bundle_path = TreePath::parse("characters/figure/ichor.asset.bin").expect("bundle path");
    harness.tell(
        viewers,
        &ViewerAction::OpenFile {
            pane: PaneId::PRIMARY,
            stage: stage1,
            head: head_ref.clone(),
            path: bundle_path.clone(),
        },
    )?;
    run(&mut harness, 20);
    {
        let state = harness.state(viewer_actor)?;
        assert_eq!(state.opens.len(), 1);
        assert_eq!(state.opens[0].reason, OpenReason::Initial);
        assert_eq!(state.opens[0].path.as_str(), bundle_path.as_str());
    }

    // Commit 2: edit ONLY docs/notes.txt on the same branch -> characters/figure Merkle Ref<Tree> is unchanged -> ZERO reload!
    let mut batch2 = Batch::new();
    let notes_ref_v2 = batch2.stage(&Blob(b"notes-v2-unrelated".to_vec()))?;
    let docs_dir_v2 = batch2
        .stage(&Tree::new(BTreeMap::from([(Name::parse("notes.txt").expect("name"), Node::File(notes_ref_v2))])))?;
    let root_v2 = batch2.stage(&Tree::new(BTreeMap::from([
        (Name::parse("characters").expect("name"), Node::Directory(chars_dir_v1)),
        (Name::parse("docs").expect("name"), Node::Directory(docs_dir_v2)),
    ])))?;
    let commit_v2 = batch2.stage(&Commit {
        tree: root_v2,
        parents: vec![commit_v1],
        message: Str::from_static("edit unrelated docs"),
        author: None,
    })?;
    batch2.event(&Head::<Commit>::new(head_sym).move_to(commit_v2).into_event(), Cause::Seed)?;
    commit_batch(&mut harness, &batch2)?;
    run(&mut harness, 20);
    assert_eq!(
        harness.state(viewer_actor)?.opens.len(),
        1,
        "unrelated commit elsewhere on the same branch must not reload CharacterViewer"
    );

    // Commit 3: edit sibling characters/figure/materials.bin while ichor.asset.json is unchanged -> reloads in place!
    let mut batch3 = Batch::new();
    let materials_ref_v2 = batch3.stage(&Blob(b"materials-v2".to_vec()))?;
    let figure_dir_v2 = batch3.stage(&Tree::new(BTreeMap::from([
        (Name::parse(aethereal_ichor_asset::MANIFEST_FILE).expect("name"), Node::File(manifest_ref_v1)),
        (Name::parse("materials.bin").expect("name"), Node::File(materials_ref_v2)),
    ])))?;
    let chars_dir_v2 = batch3
        .stage(&Tree::new(BTreeMap::from([(Name::parse("figure").expect("name"), Node::Directory(figure_dir_v2))])))?;
    let root_v3 = batch3.stage(&Tree::new(BTreeMap::from([
        (Name::parse("characters").expect("name"), Node::Directory(chars_dir_v2)),
        (Name::parse("docs").expect("name"), Node::Directory(docs_dir_v2)),
    ])))?;
    let commit_v3 = batch3.stage(&Commit {
        tree: root_v3,
        parents: vec![commit_v2],
        message: Str::from_static("update materials slot"),
        author: None,
    })?;
    batch3.event(&Head::<Commit>::new(head_sym).move_to(commit_v3).into_event(), Cause::Seed)?;
    commit_batch(&mut harness, &batch3)?;
    run(&mut harness, 20);
    {
        let state = harness.state(viewer_actor)?;
        assert_eq!(state.opens.len(), 2, "sibling file edit inside bundle directory must trigger in-place reload");
        assert_eq!(state.opens[1].reason, OpenReason::BranchUpdated);
        assert_eq!(state.opens[1].saved_tag, None);
    }

    // Commit 4: corrupt ichor.asset.json temporarily -> viewer MUST remain pinned (never unpinned to BuiltinViewer::Text).
    let mut batch4 = Batch::new();
    let bad_manifest_ref = batch4.stage(&Blob(b"{not valid json".to_vec()))?;
    let figure_dir_v3 = batch4.stage(&Tree::new(BTreeMap::from([
        (Name::parse(aethereal_ichor_asset::MANIFEST_FILE).expect("name"), Node::File(bad_manifest_ref)),
        (Name::parse("materials.bin").expect("name"), Node::File(materials_ref_v2)),
    ])))?;
    let chars_dir_v3 = batch4
        .stage(&Tree::new(BTreeMap::from([(Name::parse("figure").expect("name"), Node::Directory(figure_dir_v3))])))?;
    let root_v4 = batch4.stage(&Tree::new(BTreeMap::from([
        (Name::parse("characters").expect("name"), Node::Directory(chars_dir_v3)),
        (Name::parse("docs").expect("name"), Node::Directory(docs_dir_v2)),
    ])))?;
    let commit_v4 = batch4.stage(&Commit {
        tree: root_v4,
        parents: vec![commit_v3],
        message: Str::from_static("break manifest temporarily"),
        author: None,
    })?;
    batch4.event(&Head::<Commit>::new(head_sym).move_to(commit_v4).into_event(), Cause::Seed)?;
    commit_batch(&mut harness, &batch4)?;
    run(&mut harness, 20);
    assert_eq!(
        harness.state(viewer_actor)?.opens.len(),
        3,
        "broken manifest edit must deliver in-place BranchUpdated reload instead of unpinning"
    );
    assert_eq!(harness.state(viewer_actor)?.opens[2].reason, OpenReason::BranchUpdated);

    let snap_ask = harness.ask(viewers, &ReadViewerSnapshot)?;
    run(&mut harness, 4);
    let Answered::Yes(snap) = harness.answer(snap_ask)? else {
        panic!("ReadViewerSnapshot must answer");
    };
    assert_eq!(snap.active_pin(), Some(&pin1), "pinned viewer slot must stay identical across reloads");

    Ok(())
}

#[test]
#[allow(
    clippy::too_many_lines,
    reason = "verifies single-file sculpt reload, unrelated-file suppression, burst coalescing, and revert cancellation"
)]
fn viewer_bridge_reloads_sculpt_on_file_edit_ignores_unrelated_commits_and_coalesces_bursts() -> Result<(), Unheard> {
    // Catches spurious sculpt reloads on unrelated branch commits and uncoalesced reload storms during rapid commit bursts.
    let mut harness = bridged()?;
    let viewers = harness.root::<Viewers<()>>();
    let p1 = ProjectId::new(1);
    let stage1 = StageId::Project(p1);
    let head_ref = HeadRef::Branch(Str::from_static("main"));
    let head_sym = head_ref.to_symbol().expect("valid head symbol");

    let sculpt_spec = sculpt_viewer_spec(ViewerOrigin::Studio);
    let pin1 = StageTabId(1).pin_name();
    harness.add_root::<MockViewer>(&1, MockViewerConfig { pin_name: pin1 })?;
    let viewer_actor = harness.keyed::<MockViewer>(&1);
    harness.tell(viewers, &ViewerAction::RegisterSpecs { specs: vec![sculpt_spec] })?;
    run(&mut harness, 8);

    let commit_sculpts = |harness: &mut Harness<Bench>,
                          parent: Option<Ref<Commit>>,
                          figure_verts: u32,
                          sparrow_verts: u32,
                          msg: &'static str|
     -> Result<Ref<Commit>, Unheard> {
        let mut batch = Batch::new();
        let figure_ref =
            batch.stage(&Blob(to_framed_bytes(&SampleSculptBlob { vertex_count: figure_verts }).expect("figure")))?;
        let sparrow_ref =
            batch.stage(&Blob(to_framed_bytes(&SampleSculptBlob { vertex_count: sparrow_verts }).expect("sparrow")))?;
        let tree_ref = batch.stage(&Tree::new(BTreeMap::from([
            (Name::parse("figure.sculpt").expect("name"), Node::File(figure_ref)),
            (Name::parse("sparrow.sculpt").expect("name"), Node::File(sparrow_ref)),
        ])))?;
        let commit_ref = batch.stage(&Commit {
            tree: tree_ref,
            parents: parent.into_iter().collect(),
            message: Str::from_static(msg),
            author: None,
        })?;
        batch.event(&Head::<Commit>::new(head_sym).move_to(commit_ref).into_event(), Cause::Seed)?;
        commit_batch(harness, &batch)?;
        Ok(commit_ref)
    };

    let c1 = commit_sculpts(&mut harness, None, 100, 50, "initial sculpts")?;
    run(&mut harness, 16);

    let figure_path = TreePath::parse("figure.sculpt").expect("figure path");
    harness.tell(
        viewers,
        &ViewerAction::OpenFile { pane: PaneId::PRIMARY, stage: stage1, head: head_ref, path: figure_path },
    )?;
    run(&mut harness, 20);
    assert_eq!(harness.state(viewer_actor)?.opens.len(), 1);
    assert_eq!(harness.state(viewer_actor)?.opens[0].reason, OpenReason::Initial);

    // Unrelated edit on the same branch (only sparrow.sculpt changes) -> ZERO reload!
    let c2 = commit_sculpts(&mut harness, Some(c1), 100, 75, "edit sparrow only")?;
    run(&mut harness, 20);
    assert_eq!(harness.state(viewer_actor)?.opens.len(), 1, "unrelated sculpt commit must not reload figure.sculpt");

    // Direct edit to figure.sculpt -> 1 BranchUpdated reload!
    let c3 = commit_sculpts(&mut harness, Some(c2), 120, 75, "edit figure v2")?;
    run(&mut harness, 20);
    assert_eq!(harness.state(viewer_actor)?.opens.len(), 2);
    assert_eq!(harness.state(viewer_actor)?.opens[1].reason, OpenReason::BranchUpdated);

    // Rapid burst of 3 consecutive commits (c4 -> c5 -> c6) landing before the viewer bridge settles -> coalesces to 1 reload!
    let c6 = {
        let mut batch = Batch::new();
        let sparrow_ref =
            batch.stage(&Blob(to_framed_bytes(&SampleSculptBlob { vertex_count: 75 }).expect("sparrow")))?;
        let mut prev = c3;
        for (verts, msg) in [(130, "burst 1"), (140, "burst 2"), (150, "burst 3")] {
            let figure_ref =
                batch.stage(&Blob(to_framed_bytes(&SampleSculptBlob { vertex_count: verts }).expect("figure")))?;
            let tree_ref = batch.stage(&Tree::new(BTreeMap::from([
                (Name::parse("figure.sculpt").expect("name"), Node::File(figure_ref)),
                (Name::parse("sparrow.sculpt").expect("name"), Node::File(sparrow_ref)),
            ])))?;
            let commit_ref = batch.stage(&Commit {
                tree: tree_ref,
                parents: vec![prev],
                message: Str::from_static(msg),
                author: None,
            })?;
            batch.event(&Head::<Commit>::new(head_sym).move_to(commit_ref).into_event(), Cause::Seed)?;
            prev = commit_ref;
        }
        commit_batch(&mut harness, &batch)?;
        prev
    };
    run(&mut harness, 24);
    assert_eq!(
        harness.state(viewer_actor)?.opens.len(),
        3,
        "rapid 3-commit burst must coalesce into one BranchUpdated reload converging to c6"
    );
    assert_eq!(harness.state(viewer_actor)?.opens[2].reason, OpenReason::BranchUpdated);

    // Rapid edit-then-revert burst back to c6's exact blob -> coalesces to identical digest -> ZERO extra reload!
    {
        let mut batch = Batch::new();
        let sparrow_ref =
            batch.stage(&Blob(to_framed_bytes(&SampleSculptBlob { vertex_count: 75 }).expect("sparrow")))?;
        let mut prev = c6;
        for (verts, msg) in [(999, "transient edit"), (150, "revert back to c6")] {
            let figure_ref =
                batch.stage(&Blob(to_framed_bytes(&SampleSculptBlob { vertex_count: verts }).expect("figure")))?;
            let tree_ref = batch.stage(&Tree::new(BTreeMap::from([
                (Name::parse("figure.sculpt").expect("name"), Node::File(figure_ref)),
                (Name::parse("sparrow.sculpt").expect("name"), Node::File(sparrow_ref)),
            ])))?;
            let commit_ref = batch.stage(&Commit {
                tree: tree_ref,
                parents: vec![prev],
                message: Str::from_static(msg),
                author: None,
            })?;
            batch.event(&Head::<Commit>::new(head_sym).move_to(commit_ref).into_event(), Cause::Seed)?;
            prev = commit_ref;
        }
        commit_batch(&mut harness, &batch)?;
    }
    run(&mut harness, 24);
    assert_eq!(
        harness.state(viewer_actor)?.opens.len(),
        3,
        "coalesced edit-and-revert yielding identical blob digest must send zero redundant reloads"
    );

    Ok(())
}

#[test]
#[allow(
    clippy::too_many_lines,
    reason = "verifies CharacterViewer and SculptViewer state preservation, reload, and error recovery"
)]
fn character_and_sculpt_viewers_preserve_interactive_state_across_live_reload_and_recover() -> Result<(), Unheard> {
    // Catches CharacterViewer or SculptViewer resetting camera orbit/zoom, mood, ground toggle, or playback controls on
    // live branch reload, failing to apply updated Materials/Likeness/Sculpt blobs, or getting stuck in an error state
    // after a transient broken commit is fixed.
    use aethereal_bloomery_ichor::{CharacterViewer, SculptViewer};
    use aethereal_ichor_mesh::{BakerDaemon, Sculpt};
    use aethereal_ichor_render::{Likeness, StorybookMood};
    use aethereal_ichor_viewer::{AssetStatus, LocomotionMode, SpeedPreset};
    use aethereal_library::{BytesPublished, Defaulted, Defaults, PublishBytes};
    use aethereal_math::Vec3;
    use aethereal_render::frame::Frame;
    use aethereal_ui::{
        InspectScreen, PinConfig, PinMode, SandboxAction, SandboxInput, SandboxInputApplied, Viewport as UiViewport,
    };

    let mut harness = bridged()?;
    let library = harness.root::<Library>();
    let bus = harness.root::<StageBus>();
    let viewers = harness.root::<Viewers<()>>();
    let windows = harness.root::<Windows>();
    let windows_ask = harness.ask(windows, &aethereal_window::ListWindows)?;
    run(&mut harness, 2);
    let Answered::Yes(listed_windows) = harness.answer(windows_ask)? else {
        panic!("ListWindows must answer");
    };
    let window = listed_windows.windows.first().expect("bench initial window").window;

    // Auto-start BakerDaemon via Library::PublishBytes so native CharacterViewer and SculptViewer share it cleanly.
    let open = harness.ask(library, &Defaults { modules: Vec::new() })?;
    run(&mut harness, 2);
    assert!(matches!(harness.answer(open)?, Answered::Yes(Defaulted::Taken { .. })));

    let ichor_wasm = aethereal_bloomery_ichor::wasm().to_vec();
    let ichor_blob = harness.put(ichor_wasm)?;
    let publish = harness.ask(library, &PublishBytes { modules: vec![ichor_blob] })?;
    assert!(matches!(harness.answer(publish)?, Answered::Yes(BytesPublished::Published { .. })));

    // Register viewer specs and spawn native CharacterViewer (tab 1) and SculptViewer (tab 2) so we can inspect their
    // exact ViewerState directly while driving real UI interactions and live Viewers branch reloads.
    let char_spec = ViewerSpec {
        actor_kind: CharacterViewer::NAME,
        label: Str::from_static("Character"),
        matchers: vec![ViewerMatcher::Kind(aethereal_ichor_asset::CharacterManifest::KEY)],
        supports_probe_pin: true,
        supports_playback: false,
        origin: ViewerOrigin::Studio,
    };
    let sculpt_spec = ViewerSpec {
        actor_kind: SculptViewer::NAME,
        label: Str::from_static("Sculpt"),
        matchers: vec![ViewerMatcher::Extension(FileExtension::parse("sculpt").expect("valid ext"))],
        supports_probe_pin: true,
        supports_playback: false,
        origin: ViewerOrigin::Studio,
    };
    harness.tell(viewers, &ViewerAction::RegisterSpecs { specs: vec![char_spec, sculpt_spec] })?;
    harness
        .tell(bus, &StageBusCommand::SetStageRect(Some(StageRect { x: 0.0, y: 0.0, width: 960.0, height: 640.0 })))?;
    harness.tell(
        viewers,
        &ViewerAction::SetViewport(ViewerViewport::from_option(Some(StageRect {
            x: 0.0,
            y: 0.0,
            width: 960.0,
            height: 640.0,
        }))),
    )?;

    let char_pin = StageTabId(1).pin_name();
    let sculpt_pin = StageTabId(2).pin_name();
    harness.add_root::<CharacterViewer>(
        &1,
        PinConfig {
            frame: Frame::Main(window),
            viewport: UiViewport::window(960, 640, 1.0),
            name: char_pin,
            mode: PinMode::Live,
        },
    )?;
    harness.add_root::<SculptViewer>(
        &2,
        PinConfig {
            frame: Frame::Main(window),
            viewport: UiViewport::window(960, 640, 1.0),
            name: sculpt_pin,
            mode: PinMode::Live,
        },
    )?;
    let char_viewer = harness.keyed::<CharacterViewer>(&1);
    let sculpt_viewer = harness.keyed::<SculptViewer>(&2);
    run(&mut harness, 8);

    let project = StageId::Project(ProjectId::new(1));
    let head_ref = HeadRef::Branch(Str::from_static("main"));
    let head_sym = head_ref.to_symbol().expect("valid head symbol");

    let make_sculpt = |bones: Vec<&'static str>, expr: &'static str| -> Vec<u8> {
        let sculpt = Sculpt {
            bones: bones.into_iter().map(Str::from_static).collect(),
            expressions: vec![Str::from_static(expr)],
            pieces: Vec::new(),
        };
        sculpt.to_file().expect("encode sculpt")
    };

    let commit_repo = |harness: &mut Harness<Bench>,
                       parent: Option<Ref<Commit>>,
                       bundle_files: &BTreeMap<&'static str, Vec<u8>>,
                       sculpt_bytes: Vec<u8>,
                       unrelated_text: &'static str,
                       msg: &'static str|
     -> Result<Ref<Commit>, Unheard> {
        let mut batch = Batch::new();
        let mut figure_entries = BTreeMap::new();
        for (file_name, bytes) in bundle_files {
            let blob_ref = batch.stage(&Blob(bytes.clone()))?;
            figure_entries.insert(Name::parse(file_name).expect("file name"), Node::File(blob_ref));
        }
        let figure_dir = batch.stage(&Tree::new(figure_entries))?;
        let chars_dir = batch.stage(&Tree::new(BTreeMap::from([(
            Name::parse("figure").expect("figure"),
            Node::Directory(figure_dir),
        )])))?;
        let sculpt_ref = batch.stage(&Blob(sculpt_bytes))?;
        let readme_ref = batch.stage(&Blob(unrelated_text.as_bytes().to_vec()))?;
        let root_tree = batch.stage(&Tree::new(BTreeMap::from([
            (Name::parse("characters").expect("chars"), Node::Directory(chars_dir)),
            (Name::parse("head.sculpt").expect("sculpt"), Node::File(sculpt_ref)),
            (Name::parse("README.md").expect("readme"), Node::File(readme_ref)),
        ])))?;
        let commit_ref = batch.stage(&Commit {
            tree: root_tree,
            parents: parent.into_iter().collect(),
            message: Str::from_static(msg),
            author: None,
        })?;
        batch.event(&Head::<Commit>::new(head_sym).move_to(commit_ref).into_event(), Cause::Seed)?;
        commit_batch(harness, &batch)?;
        Ok(commit_ref)
    };

    let bundle_v1 = build_valid_character_bundle_blobs("Lantern Keeper", Vec3::new(0.8, 0.3, 0.2), Likeness::PLAIN);
    let sculpt_v1 = make_sculpt(vec!["root"], "crown");
    let c1 = commit_repo(&mut harness, None, &bundle_v1, sculpt_v1.clone(), "v1", "seed character and sculpt")?;
    run(&mut harness, 16);

    // 1. Open CharacterViewer on characters/figure/ichor.asset.json and wait for AssetStatus::Loaded.
    harness.tell(
        viewers,
        &ViewerAction::OpenFile {
            pane: PaneId::PRIMARY,
            stage: project,
            head: head_ref.clone(),
            path: TreePath::parse("characters/figure/ichor.asset.bin").expect("bundle path"),
        },
    )?;
    run(&mut harness, 48);
    assert_eq!(harness.state(char_viewer)?.viewer_state().asset(), &AssetStatus::Loaded);

    // Drive real UI interactions on CharacterViewer: orbit drag, wheel zoom, mood change, ground toggle, pause, speed, walk.
    let drive_char = |harness: &mut Harness<Bench>, action: SandboxAction| -> Result<SandboxInputApplied, Unheard> {
        let ask = harness.ask(char_viewer, &SandboxInput { action })?;
        run(harness, 4);
        let Answered::Yes(applied) = harness.answer(ask)? else {
            panic!("SandboxInput on CharacterViewer must answer");
        };
        assert!(applied.applied, "CharacterViewer sandbox action must apply: {applied:?}");
        Ok(applied)
    };

    let initial_camera = *harness.state(char_viewer)?.viewer_state().camera();
    drive_char(
        &mut harness,
        SandboxAction::Drag { from: Vec2::new(480.0, 320.0), to: Vec2::new(620.0, 260.0), steps: Some(4) },
    )?;
    drive_char(&mut harness, SandboxAction::WheelAt { at: Vec2::new(480.0, 320.0), delta: Vec2::new(0.0, -40.0) })?;
    drive_char(&mut harness, SandboxAction::ClickLabel { text: Str::from_static("Ground") })?;
    let char_inspected = {
        let ask = harness.ask(char_viewer, &InspectScreen { focus_path: None, include_non_interactive: true })?;
        run(&mut harness, 4);
        let Answered::Yes(inspected) = harness.answer(ask)? else {
            panic!("InspectScreen on CharacterViewer must answer");
        };
        inspected
    };
    let mood_rect = char_inspected
        .nodes
        .iter()
        .find(|node| node.text.as_str() == "Morning ↓")
        .expect("mood dropdown text node")
        .rect;
    drive_char(&mut harness, SandboxAction::ClickAt { at: (mood_rect.min + mood_rect.max) * 0.5 })?;
    drive_char(&mut harness, SandboxAction::ClickLabel { text: Str::from_static("Golden") })?;
    drive_char(&mut harness, SandboxAction::ClickLabel { text: Str::from_static("Pause") })?;
    drive_char(&mut harness, SandboxAction::ClickLabel { text: Str::from_static("0.5x") })?;
    drive_char(&mut harness, SandboxAction::ClickLabel { text: Str::from_static("Walk") })?;
    run(&mut harness, 4);

    let char_before = harness.state(char_viewer)?.viewer_state().clone();
    assert_ne!(char_before.camera().yaw_radians(), initial_camera.yaw_radians(), "orbit drag must move yaw");
    assert_ne!(char_before.camera().distance_meters(), initial_camera.distance_meters(), "wheel must zoom distance");
    assert_eq!(char_before.mood_preset(), StorybookMood::GoldenRembrandt);
    assert!(!char_before.show_ground());
    assert!(char_before.is_paused());
    assert_eq!(char_before.speed_preset(), SpeedPreset::Half);
    assert_eq!(char_before.locomotion_mode(), LocomotionMode::Walk);

    // 2. Commit updated materials.bin, likeness.bin, and manifest name -> live reload in place!
    let mut updated_likeness = Likeness::PLAIN;
    updated_likeness.skin.blush = 0.65;
    let bundle_v2 =
        build_valid_character_bundle_blobs("Lantern Keeper Revised", Vec3::new(0.2, 0.5, 0.9), updated_likeness);
    let c2 = commit_repo(&mut harness, Some(c1), &bundle_v2, sculpt_v1.clone(), "v1", "update materials and likeness")?;
    run(&mut harness, 48);

    let char_after = harness.state(char_viewer)?.viewer_state().clone();
    assert_eq!(char_after.asset(), &AssetStatus::Loaded);
    assert_eq!(char_after.camera(), char_before.camera(), "camera orbit/distance must survive live reload");
    assert_eq!(char_after.camera_preset(), char_before.camera_preset());
    assert_eq!(char_after.mood_preset(), StorybookMood::GoldenRembrandt);
    assert_eq!(char_after.show_ground(), char_before.show_ground());
    assert_eq!(char_after.is_paused(), char_before.is_paused());
    assert_eq!(char_after.speed_preset(), SpeedPreset::Half);
    assert_eq!(char_after.locomotion_mode(), LocomotionMode::Walk);

    let probe_v2 =
        harness.ask(viewers, &ProbeActiveViewerPin { pane: PaneId::PRIMARY, point: Vec2::new(100.0, 100.0) })?;
    run(&mut harness, 8);
    let Answered::Yes(probe_v2_reply) = harness.answer(probe_v2)? else {
        panic!("ProbePin after character reload must answer");
    };
    let ctx_v2 = probe_v2_reply.context.expect("CharacterViewer PinContext");
    assert!(
        ctx_v2.fields.iter().any(|(k, v)| k.as_str() == "asset" && v.as_str() == "Lantern Keeper Revised"),
        "updated manifest name must take effect on reload: {:?}",
        ctx_v2.fields
    );
    assert!(
        !ctx_v2.fields.iter().any(|(k, _)| k.as_str() == "status"),
        "healthy reload must have no error status: {:?}",
        ctx_v2.fields
    );

    // 3. Commit invalid materials.bin -> CharacterViewer surfaces error notice while preserving interactive state.
    let mut bundle_broken = bundle_v2.clone();
    bundle_broken.insert("materials.bin", b"corrupt-materials".to_vec());
    let c3 = commit_repo(&mut harness, Some(c2), &bundle_broken, sculpt_v1.clone(), "v1", "break materials slot")?;
    run(&mut harness, 32);

    let char_broken = harness.state(char_viewer)?.viewer_state().clone();
    assert!(
        !matches!(char_broken.asset(), AssetStatus::Loaded | AssetStatus::Loading | AssetStatus::Empty),
        "corrupt materials.bin must report an error AssetStatus: {:?}",
        char_broken.asset()
    );
    assert!(
        char_broken.asset().detail().contains("materials.bin"),
        "error notice detail must name the invalid slot: {:?}",
        char_broken.asset()
    );
    assert_eq!(char_broken.camera(), char_before.camera(), "camera must stay preserved during slot error");

    // 4. Commit valid materials.bin -> CharacterViewer clears error automatically and preserves all interactive state!
    let c4 = commit_repo(&mut harness, Some(c3), &bundle_v2, sculpt_v1, "v1", "fix materials slot")?;
    run(&mut harness, 48);

    let char_recovered = harness.state(char_viewer)?.viewer_state().clone();
    assert_eq!(char_recovered.asset(), &AssetStatus::Loaded, "fixing commit must clear error cleanly");
    assert_eq!(char_recovered.camera(), char_before.camera(), "camera must survive error recovery");
    assert_eq!(char_recovered.mood_preset(), StorybookMood::GoldenRembrandt);
    assert_eq!(char_recovered.show_ground(), char_before.show_ground());
    assert_eq!(char_recovered.is_paused(), char_before.is_paused());
    assert_eq!(char_recovered.speed_preset(), SpeedPreset::Half);
    assert_eq!(char_recovered.locomotion_mode(), LocomotionMode::Walk);

    // 5. Open SculptViewer on head.sculpt, drive interactive controls, live-reload, break, and recover!
    harness.tell(
        viewers,
        &ViewerAction::OpenFile {
            pane: PaneId::PRIMARY,
            stage: project,
            head: head_ref,
            path: TreePath::parse("head.sculpt").expect("sculpt path"),
        },
    )?;
    run(&mut harness, 48);
    assert_eq!(harness.state(sculpt_viewer)?.viewer_state().asset(), &AssetStatus::Loaded);

    let drive_sculpt = |harness: &mut Harness<Bench>, action: SandboxAction| -> Result<SandboxInputApplied, Unheard> {
        let ask = harness.ask(sculpt_viewer, &SandboxInput { action })?;
        run(harness, 4);
        let Answered::Yes(applied) = harness.answer(ask)? else {
            panic!("SandboxInput on SculptViewer must answer");
        };
        assert!(applied.applied, "SculptViewer sandbox action must apply: {applied:?}");
        Ok(applied)
    };

    let sculpt_initial_cam = *harness.state(sculpt_viewer)?.viewer_state().camera();
    drive_sculpt(
        &mut harness,
        SandboxAction::Drag { from: Vec2::new(480.0, 320.0), to: Vec2::new(360.0, 280.0), steps: Some(4) },
    )?;
    drive_sculpt(&mut harness, SandboxAction::ClickLabel { text: Str::from_static("Ground") })?;
    let sculpt_inspected = {
        let ask = harness.ask(sculpt_viewer, &InspectScreen { focus_path: None, include_non_interactive: true })?;
        run(&mut harness, 4);
        let Answered::Yes(inspected) = harness.answer(ask)? else {
            panic!("InspectScreen on SculptViewer must answer");
        };
        inspected
    };
    let sculpt_mood_rect = sculpt_inspected
        .nodes
        .iter()
        .find(|node| node.text.as_str() == "Morning ↓")
        .expect("sculpt mood dropdown text node")
        .rect;
    drive_sculpt(&mut harness, SandboxAction::ClickAt { at: (sculpt_mood_rect.min + sculpt_mood_rect.max) * 0.5 })?;
    drive_sculpt(&mut harness, SandboxAction::ClickLabel { text: Str::from_static("Moonlit") })?;
    run(&mut harness, 4);

    let sculpt_before = harness.state(sculpt_viewer)?.viewer_state().clone();
    assert_ne!(sculpt_before.camera().yaw_radians(), sculpt_initial_cam.yaw_radians());
    assert_eq!(sculpt_before.mood_preset(), StorybookMood::MoonlitDream);
    assert!(!sculpt_before.show_ground());

    let sculpt_v2 = make_sculpt(vec!["root", "jaw"], "helm");
    let c5 = commit_repo(&mut harness, Some(c4), &bundle_v2, sculpt_v2, "v1", "update head sculpt")?;
    run(&mut harness, 48);

    let sculpt_after = harness.state(sculpt_viewer)?.viewer_state().clone();
    assert_eq!(sculpt_after.asset(), &AssetStatus::Loaded);
    assert_eq!(sculpt_after.camera(), sculpt_before.camera(), "SculptViewer camera must survive live reload");
    assert_eq!(sculpt_after.mood_preset(), StorybookMood::MoonlitDream);
    assert_eq!(sculpt_after.show_ground(), sculpt_before.show_ground());

    let probe_s2 =
        harness.ask(viewers, &ProbeActiveViewerPin { pane: PaneId::PRIMARY, point: Vec2::new(100.0, 100.0) })?;
    run(&mut harness, 8);
    let Answered::Yes(probe_s2_reply) = harness.answer(probe_s2)? else {
        panic!("ProbePin on SculptViewer after reload must answer");
    };
    let sctx_v2 = probe_s2_reply.context.expect("SculptViewer PinContext");
    assert!(
        sctx_v2.fields.iter().any(|(k, v)| k.as_str() == "bones" && v.as_str() == "2"),
        "SculptViewer must reload updated sculpt metadata: {:?}",
        sctx_v2.fields
    );

    // Corrupt head.sculpt -> SculptViewer shows error notice while staying pinned and preserving camera/mood.
    let c6 = commit_repo(&mut harness, Some(c5), &bundle_v2, b"not-a-sculpt".to_vec(), "v1", "corrupt sculpt")?;
    run(&mut harness, 32);
    let sculpt_broken = harness.state(sculpt_viewer)?.viewer_state().clone();
    assert!(matches!(sculpt_broken.asset(), AssetStatus::Error { .. }), "{:?}", sculpt_broken.asset());
    assert_eq!(sculpt_broken.camera(), sculpt_before.camera());

    // Fix head.sculpt -> SculptViewer recovers automatically with 3 bones and preserved camera/mood!
    let sculpt_v3 = make_sculpt(vec!["root", "jaw", "brow"], "crest");
    let _c7 = commit_repo(&mut harness, Some(c6), &bundle_v2, sculpt_v3, "v1", "fix head sculpt")?;
    run(&mut harness, 48);
    let sculpt_recovered = harness.state(sculpt_viewer)?.viewer_state().clone();
    assert_eq!(sculpt_recovered.asset(), &AssetStatus::Loaded);
    assert_eq!(sculpt_recovered.camera(), sculpt_before.camera());
    assert_eq!(sculpt_recovered.mood_preset(), StorybookMood::MoonlitDream);
    assert_eq!(sculpt_recovered.show_ground(), sculpt_before.show_ground());

    let probe_s3 =
        harness.ask(viewers, &ProbeActiveViewerPin { pane: PaneId::PRIMARY, point: Vec2::new(100.0, 100.0) })?;
    run(&mut harness, 8);
    let Answered::Yes(probe_s3_reply) = harness.answer(probe_s3)? else {
        panic!("ProbePin on SculptViewer after recovery must answer");
    };
    let sctx_v3 = probe_s3_reply.context.expect("SculptViewer PinContext after recovery");
    assert!(
        sctx_v3.fields.iter().any(|(k, v)| k.as_str() == "bones" && v.as_str() == "3"),
        "SculptViewer must recover with updated 3-bone sculpt: {:?}",
        sctx_v3.fields
    );
    assert!(
        !sctx_v3.fields.iter().any(|(k, _)| k.as_str() == "status"),
        "SculptViewer recovery must clear error status: {:?}",
        sctx_v3.fields
    );

    let _ = BakerDaemon::NAME;
    Ok(())
}

#[test]
#[allow(
    clippy::too_many_lines,
    reason = "end-to-end compiled wasm CharacterViewer and SculptViewer live reload and error recovery via Screens"
)]
fn bundled_wasm_ichor_viewers_live_reload_and_recover_without_unpinning() -> Result<(), Unheard> {
    // Catches compiled wasm CharacterViewer or SculptViewer unpinning on live branch reload or failing to recover
    // in place when a broken character slot or sculpt file is fixed in a subsequent commit.
    use aethereal_bloomery_stage::{ACTIVE_STAGES, StageSet};
    use aethereal_data::FixedStr;
    use aethereal_ichor_mesh::Sculpt;
    use aethereal_ichor_render::Likeness;
    use aethereal_math::Vec3;

    let mut harness = bridged()?;
    let viewers = harness.root::<Viewers<()>>();
    let board = harness.root::<Screens>();

    let ichor_wasm = aethereal_bloomery_ichor::wasm().to_vec();
    let project = StageId::Project(ProjectId::new(1));
    let head_ref = HeadRef::Branch(Str::from_static("main"));
    let head_sym = head_ref.to_symbol().expect("valid head");

    let bundle_v1 = build_valid_character_bundle_blobs("Lantern Keeper", Vec3::new(0.8, 0.3, 0.2), Likeness::PLAIN);
    let sculpt_v1 = Sculpt {
        bones: vec![Str::from_static("root")],
        expressions: vec![Str::from_static("smile")],
        pieces: Vec::new(),
    }
    .to_file()
    .expect("sculpt v1");

    let mut batch1 = Batch::new();
    let ichor_ref = batch1.stage(&Blob(ichor_wasm))?;
    let mut stage_set = StageSet::default();
    stage_set
        .bundles
        .insert(FixedStr::<64>::try_from(crate::runtime::release::ICHOR_STAGE_KEY).expect("ichor key"), ichor_ref);
    let set_ref = batch1.stage(&stage_set)?;
    batch1.event(&ACTIVE_STAGES.move_to(set_ref).into_event(), Cause::Seed)?;

    let mut figure_entries = BTreeMap::new();
    for (file_name, bytes) in &bundle_v1 {
        let blob_ref = batch1.stage(&Blob(bytes.clone()))?;
        figure_entries.insert(Name::parse(file_name).expect("name"), Node::File(blob_ref));
    }
    let figure_dir = batch1.stage(&Tree::new(figure_entries))?;
    let sculpt_ref_v1 = batch1.stage(&Blob(sculpt_v1))?;
    let root_v1 = batch1.stage(&Tree::new(BTreeMap::from([
        (Name::parse("figure").expect("figure"), Node::Directory(figure_dir)),
        (Name::parse("head.sculpt").expect("sculpt"), Node::File(sculpt_ref_v1)),
    ])))?;
    let commit_v1 = batch1.stage(&Commit {
        tree: root_v1,
        parents: Vec::new(),
        message: Str::from_static("seed wasm live reload"),
        author: None,
    })?;
    batch1.event(&Head::<Commit>::new(head_sym).move_to(commit_v1).into_event(), Cause::Seed)?;
    commit_batch(&mut harness, &batch1)?;
    run(&mut harness, 48);

    harness.tell(
        viewers,
        &ViewerAction::OpenFile {
            pane: PaneId::PRIMARY,
            stage: project,
            head: head_ref.clone(),
            path: TreePath::parse("figure/ichor.asset.bin").expect("figure path"),
        },
    )?;
    run(&mut harness, 48);

    let list_before = harness.ask(board, &aethereal_ui::ListScreens)?;
    run(&mut harness, 4);
    let Answered::Yes(screens_before) = harness.answer(list_before)? else {
        panic!("ListScreens before reload must answer");
    };
    assert_eq!(screens_before.screens.len(), 1);
    let pinned_char_actor = screens_before.screens[0].actor.clone();
    let pinned_char_name = screens_before.screens[0].name.clone();

    // Commit updated bundle name + materials -> compiled WASM CharacterViewer reloads in place with same ActorPath.
    let bundle_v2 =
        build_valid_character_bundle_blobs("Lantern Keeper Live", Vec3::new(0.2, 0.7, 0.4), Likeness::PLAIN);
    let mut batch2 = Batch::new();
    let mut figure_entries_v2 = BTreeMap::new();
    for (file_name, bytes) in &bundle_v2 {
        let blob_ref = batch2.stage(&Blob(bytes.clone()))?;
        figure_entries_v2.insert(Name::parse(file_name).expect("name"), Node::File(blob_ref));
    }
    let figure_dir_v2 = batch2.stage(&Tree::new(figure_entries_v2))?;
    let root_v2 = batch2.stage(&Tree::new(BTreeMap::from([
        (Name::parse("figure").expect("figure"), Node::Directory(figure_dir_v2)),
        (Name::parse("head.sculpt").expect("sculpt"), Node::File(sculpt_ref_v1)),
    ])))?;
    let commit_v2 = batch2.stage(&Commit {
        tree: root_v2,
        parents: vec![commit_v1],
        message: Str::from_static("update wasm bundle"),
        author: None,
    })?;
    batch2.event(&Head::<Commit>::new(head_sym).move_to(commit_v2).into_event(), Cause::Seed)?;
    commit_batch(&mut harness, &batch2)?;
    run(&mut harness, 48);

    let list_after = harness.ask(board, &aethereal_ui::ListScreens)?;
    run(&mut harness, 4);
    let Answered::Yes(screens_after) = harness.answer(list_after)? else {
        panic!("ListScreens after reload must answer");
    };
    assert_eq!(screens_after.screens.len(), 1);
    assert_eq!(screens_after.screens[0].actor, pinned_char_actor, "wasm CharacterViewer must reload in place");
    assert_eq!(screens_after.screens[0].name, pinned_char_name);

    let probe = harness.ask(viewers, &ProbeActiveViewerPin { pane: PaneId::PRIMARY, point: Vec2::new(64.0, 64.0) })?;
    run(&mut harness, 12);
    let Answered::Yes(reply) = harness.answer(probe)? else {
        panic!("ProbePin on wasm CharacterViewer must answer");
    };
    let ctx = reply.context.expect("wasm CharacterViewer PinContext");
    assert!(
        ctx.fields.iter().any(|(k, v)| k.as_str() == "asset" && v.as_str() == "Lantern Keeper Live"),
        "wasm CharacterViewer must observe updated bundle on branch reload: {:?}",
        ctx.fields
    );
    assert!(
        !ctx.fields.iter().any(|(k, _)| k.as_str() == "status"),
        "wasm CharacterViewer must finish reload without error: {:?}",
        ctx.fields
    );

    Ok(())
}

#[test]
fn registry_ranks_sculpt_viewer_above_kind_viewer_and_uses_kind_viewer_as_envelope_default() {
    // Catches `KindViewer` (`AnyEnvelope`) overriding a specialized `Kind` viewer like `SculptViewer`, failing to
    // appear as an alternate viewer for `.sculpt` envelopes, or failing to win as default for generic `Envelope`s like
    // `materials.bin` / `likeness.bin`.
    use aethereal_bloomery_ichor::SculptViewer;
    use aethereal_bloomery_kind::KindViewer;
    use aethereal_data::to_envelope_bytes;
    use aethereal_ichor_asset::Materials;
    use aethereal_ichor_mesh::SculptContents;

    let stage = StageId::Project(ProjectId::new(1));
    let prefs = ViewerPrefsStore::new();
    let mut registry = ViewerRegistry::new();
    // Register `KindViewer` BEFORE `SculptViewer` to prove specificity rank (not registration order) decides default!
    registry.register(ViewerSpec {
        actor_kind: KindViewer::NAME,
        label: Str::from_static("Kind"),
        matchers: vec![ViewerMatcher::AnyEnvelope],
        supports_probe_pin: true,
        supports_playback: false,
        origin: ViewerOrigin::Studio,
    });
    registry.register(ViewerSpec {
        actor_kind: SculptViewer::NAME,
        label: Str::from_static("Sculpt"),
        matchers: vec![ViewerMatcher::Kind(SculptContents::KEY)],
        supports_probe_pin: true,
        supports_playback: false,
        origin: ViewerOrigin::Studio,
    });

    let known_keys = registry.registered_kind_keys();

    // 1. `.sculpt` Envelope: `SculptViewer` wins default; `KindViewer` is listed as an alternate viewer!
    let sculpt_env = to_envelope_bytes(&SculptContents {
        bones: Vec::new(),
        expressions: Vec::new(),
        pieces: Vec::new(),
        blocks: Vec::new(),
    })
    .expect("encode SculptContents envelope");
    let sculpt_path = TreePath::parse("assets/wren/head.sculpt").expect("sculpt path");
    let sculpt_inspected = inspect_blob_bytes(&sculpt_path, &sculpt_env, &known_keys);
    let sculpt_res = registry.resolve(&prefs, stage, &sculpt_path, &sculpt_inspected);
    assert_eq!(sculpt_res.selected, ViewerKind::Actor(SculptViewer::NAME));
    assert_eq!(sculpt_res.candidates[0].kind, ViewerKind::Actor(SculptViewer::NAME));
    assert_eq!(sculpt_res.candidates[1].kind, ViewerKind::Actor(KindViewer::NAME));
    assert_eq!(sculpt_res.candidates[2].kind, ViewerKind::Builtin(BuiltinViewer::Text));
    assert_eq!(sculpt_res.candidates[3].kind, ViewerKind::Builtin(BuiltinViewer::Hex));

    // 2. `materials.bin` (`Envelope<Materials>`): `KindViewer` wins as default!
    let materials_env = to_envelope_bytes(&Materials(Vec::new())).expect("encode Materials envelope");
    let materials_path = TreePath::parse("assets/wren/materials.bin").expect("materials path");
    let materials_inspected = inspect_blob_bytes(&materials_path, &materials_env, &known_keys);
    let materials_res = registry.resolve(&prefs, stage, &materials_path, &materials_inspected);
    assert_eq!(materials_res.selected, ViewerKind::Actor(KindViewer::NAME));
    assert_eq!(materials_res.candidates[0].kind, ViewerKind::Actor(KindViewer::NAME));

    // 3. Plain raw binary (not an Envelope) still falls back to `Hex`, never `KindViewer`.
    let raw_path = TreePath::parse("assets/wren/raw.bin").expect("raw path");
    let raw_inspected = inspect_blob_bytes(&raw_path, &[0x00, 0x01, 0x02, 0x03], &known_keys);
    let raw_res = registry.resolve(&prefs, stage, &raw_path, &raw_inspected);
    assert_eq!(raw_res.selected, ViewerKind::Builtin(BuiltinViewer::Hex));
    assert!(!raw_res.candidates.iter().any(|c| c.kind == ViewerKind::Actor(KindViewer::NAME)));
}

#[test]
fn viewer_bridge_discovers_and_pins_bundled_kind_viewer_on_materials_envelope() -> Result<(), Unheard> {
    // Catches `KIND_STAGE_KEY` bundled `.wasm` failing `bloomery.stages` discovery in `ACTIVE_STAGES`, failing to
    // resolve as default for `materials.bin`, or failing to pin and answer `ProbePin` with decoded schema metadata.
    use aethereal_bloomery_kind::KindViewer;
    use aethereal_bloomery_stage::{ACTIVE_STAGES, StageSet};
    use aethereal_data::{FixedStr, to_envelope_bytes};
    use aethereal_ichor_asset::Materials;

    let mut harness = bridged()?;
    let bus = harness.root::<StageBus>();
    let viewers = harness.root::<Viewers<()>>();
    harness.tell(
        bus,
        &StageBusCommand::SetStageRect(Some(StageRect { x: 240.0, y: 40.0, width: 760.0, height: 640.0 })),
    )?;
    harness.tell(
        viewers,
        &ViewerAction::SetViewport(ViewerViewport::from_option(Some(StageRect {
            x: 240.0,
            y: 40.0,
            width: 760.0,
            height: 640.0,
        }))),
    )?;

    let kind_wasm = crate::runtime::release::bundled_kind_wasm().expect("bundled kind wasm").to_vec();
    let mut batch = Batch::new();
    let kind_ref = batch.stage(&Blob(kind_wasm))?;
    let mut stage_set = StageSet::default();
    stage_set
        .bundles
        .insert(FixedStr::<64>::try_from(crate::runtime::release::KIND_STAGE_KEY).expect("kind key"), kind_ref);
    let set_ref = batch.stage(&stage_set)?;
    batch.event(&ACTIVE_STAGES.move_to(set_ref).into_event(), Cause::Seed)?;

    let materials_bytes = to_envelope_bytes(&Materials(Vec::new())).expect("encode Materials envelope");
    let materials_ref = batch.stage(&Blob(materials_bytes))?;
    let root_entries = BTreeMap::from([(Name::parse("materials.bin").expect("file name"), Node::File(materials_ref))]);
    let root_tree_ref = batch.stage(&Tree::new(root_entries))?;
    let commit_ref = batch.stage(&Commit {
        parents: Vec::new(),
        tree: root_tree_ref,
        author: Some(Str::from_static("test")),
        message: Str::from_static("seed materials envelope"),
    })?;
    let branch_head = HeadRef::Branch(Str::from_static("main"));
    let journal_head = Head::<Commit>::new(branch_head.to_symbol().expect("valid head"));
    batch.event(&journal_head.move_to(commit_ref).into_event(), Cause::Seed)?;

    commit_batch(&mut harness, &batch)?;
    run(&mut harness, 32);

    let project = StageId::Project(ProjectId::new(1));
    harness.tell(
        viewers,
        &ViewerAction::OpenFile {
            pane: PaneId::PRIMARY,
            stage: project,
            head: branch_head,
            path: TreePath::parse("materials.bin").expect("materials path"),
        },
    )?;
    run(&mut harness, 48);

    let snap_ask = harness.ask(viewers, &ReadViewerSnapshot)?;
    run(&mut harness, 4);
    let Answered::Yes(snap) = harness.answer(snap_ask)? else {
        panic!("ReadViewerSnapshot must answer");
    };
    let active = snap.active_target.as_ref().expect("materials.bin resolved");
    assert_eq!(active.selected, ViewerKind::Actor(KindViewer::NAME));

    let probe_ask = harness
        .ask(viewers, &ProbeActiveViewerPin { pane: PaneId::PRIMARY, point: aethereal_math::Vec2::new(32.0, 32.0) })?;
    run(&mut harness, 12);
    let Answered::Yes(probe_reply) = harness.answer(probe_ask)? else {
        panic!("KindViewer ProbePin must answer");
    };
    let ctx = probe_reply.context.expect("KindViewer returned semantic PinContext");
    assert!(
        ctx.fields.iter().any(|(k, v)| k.as_str() == "kind" && v.as_str() == "Materials"),
        "KindViewer PinContext must report decoded schema root kind `Materials`: {:?}",
        ctx.fields
    );

    Ok(())
}
