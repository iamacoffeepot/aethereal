//! Host-side actor-routed file viewer runtime: [`ViewerBridge`], [`ViewerRegistry`], studio-local mutable
//! [`ViewerPrefsStore`], and bounded target inspection (Bloomery ADR-0007).
//!
//! [`ViewerBridge`] subscribes to [`StageBus`], `CorkBoard`, and [`Journal`]:
//! - Resolves opened files and `asset.json` bundles against the 4-tier OS-style default cascade.
//! - Keeps one warm `CorkBoard` `PinLayer::Board` viewer actor per [`ViewerSlotKey`] (`(pane, actor_kind)`), reusing
//!   it via [`OpenTarget`] across files of the same type and unpinning it cleanly when the last open tab using that
//!   viewer closes or when switching projects.
//! - Watches `Journal` branch head moves (`HeadMoved`) and pushes live [`OpenTarget`] hot-reloads whenever an open
//!   file's branch commits an updated blob or bundle tree.
//! - Persists studio-local viewer preferences and per-file opaque state in `viewer-prefs.json` outside both Git trees
//!   and the append-only `Journal`.

pub mod inspect;
pub mod prefs;
pub mod registry;
#[cfg(test)]
mod tests;

pub use inspect::{
    InspectedTarget, MAX_ASSET_JSON_BYTES, UTF8_SNIFF_BYTES, inspect_asset_json, inspect_blob_bytes,
    inspect_tree_bundle, specs_from_manifest,
};
pub use prefs::{
    FileViewerChoice, MAX_SAVED_STATE_ENTRIES, SavedViewerStateEntry, VIEWER_PREFS_FORMAT_VERSION, ViewerPrefsDocument,
    ViewerPrefsStore,
};
pub use registry::{ViewerRegistry, ViewerResolution};

use aethereal_actor::{ActorRef, Answered, Beginning, Fault, ProtocolRef, Turn, actor, path};
use aethereal_bloomery_journal::{
    Advanced, ArtifactRead, Blob, EntriesRead, Entry, HeadMoved, HeadRef, Journal, JournalSettings, Listen,
    ReadArtifact, ReadEntries, Ref, Seq, StageId, Symbol,
};
use aethereal_bloomery_stage::{
    ACTIVE_STAGES, BuiltinViewer, MAX_VIEWER_STATE_BYTES, OpenTarget, PROBE_PIN_DEADLINE_MILLIS, PaneId, ProbePin,
    ProbePinReply, ResolvedFileViewer, SaveViewerState, SetViewerActive, SetViewerRect, StageBus, StageManifest,
    StageRect, StageSet, StageViewerAction, StageViewerEvent, StageViewerProbeResult, StageViewerSnapshot,
    StageViewerSync, SubscribeViewerBridge, ViewerActiveSlot, ViewerActor, ViewerCandidate, ViewerKind, ViewerMatcher,
    ViewerOrigin, ViewerSlotKey, ViewerSpec, ViewerTargetRef, read_stage_manifest,
};
use aethereal_bloomery_tree::{Commit, LinkTarget, Node, Tree, TreePath};
use aethereal_data::{
    ActorPath, Bound, Boundary, Budget, Decode, DecodeError, Encode, EncodeError, FixedStr, Kind, KindName, Plain,
    Reader, Schema, Shape, Str, Writer, from_bytes,
};
use aethereal_math::Vec2;
use aethereal_substrate::{Bootstrap, Bootstrapping, Host, Unbuilt};
use aethereal_ui::{
    BoardEvent, BoardReply, BoardSubscribe, CorkBoard, DefaultPins, PinLayer, PinName, PinScreen, UnpinScreen,
};
use core::marker::PhantomData;
use core::mem;
use core::time::Duration;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

/// Maximum journal entries fetched per head-scan page.
const HEAD_SCAN_PAGE_ENTRIES: u32 = 128;

/// Maximum decode budget for `Commit` / `Tree` / `Blob` artifacts inspected for viewer routing.
const INSPECT_DECODE_BUDGET_BYTES: usize = 2 * 1024 * 1024;

/// Settings for [`ViewerBridge`] (section `viewer`).
#[derive(Debug, Default, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.viewer_bridge.settings")]
#[settings]
pub struct ViewerBridgeSettings {
    /// Path to studio-local mutable `viewer-prefs.json`, or empty `""` for in-memory only.
    pub prefs_path: String,
}

impl ViewerBridgeSettings {
    /// Places `viewer-prefs.json` beside Bloomery's `journal/` directory when a journal root is configured, or runs
    /// purely in memory when `journal.root` is empty.
    #[must_use]
    pub fn from_journal(journal: &JournalSettings) -> Self {
        if journal.root.is_empty() {
            return Self::default();
        }
        let journal_path = Path::new(&journal.root);
        let prefs_path = match journal_path.parent() {
            Some(parent) if !parent.as_os_str().is_empty() => parent.join("viewer-prefs.json"),
            _ => journal_path.join("viewer-prefs.json"),
        };
        Self { prefs_path: prefs_path.to_string_lossy().into_owned() }
    }

    /// Converts settings into [`ViewerBridgeConfig`].
    #[must_use]
    pub fn config(&self) -> ViewerBridgeConfig {
        ViewerBridgeConfig {
            prefs_path: (!self.prefs_path.is_empty()).then(|| Str::copy_str(&self.prefs_path)),
            initial_specs: Vec::new(),
        }
    }
}

/// Startup configuration for [`ViewerBridge`].
#[derive(Debug, Default, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.viewer_bridge.config")]
pub struct ViewerBridgeConfig {
    pub prefs_path: Option<Str>,
    pub initial_specs: Vec<ViewerSpec>,
}

/// Ask context for journal head scanning (`ReadEntries`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.viewer_bridge.scanning_heads")]
pub struct ScanningHeads;

/// Ask context for `Journal::ReadArtifact` while resolving an opened file or bundle target.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.viewer_bridge.reading_target")]
pub enum ReadingTarget {
    Commit {
        job_id: u64,
    },
    TreeStep {
        job_id: u64,
        segment_index: u32,
    },
    Blob {
        job_id: u64,
        blob_ref: Ref<Blob>,
    },
    BundleDir {
        job_id: u64,
        tree_ref: Ref<Tree>,
    },
    AssetJson {
        job_id: u64,
        tree_ref: Ref<Tree>,
    },
    /// Reading the [`StageSet`] artifact referenced by [`ACTIVE_STAGES`] (Bloomery ADR-0009).
    StageSet {
        generation: u64,
    },
    /// Reading one `.wasm` bundle listed inside [`StageSet`] to decode its `bloomery.stages` section.
    StageBundle {
        generation: u64,
        key: FixedStr<64>,
    },
}

/// Decoded stages collected for one bundle during an in-flight `StageSet` reload.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.viewer_bridge.loaded_stage_bundle")]
struct LoadedStageBundle {
    key: FixedStr<64>,
    stages: Vec<StageManifest>,
}

/// Ask context for `CorkBoard` pin/unpin operations.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.viewer_bridge.probing_pin")]
pub struct ProbingViewerPin {
    pub request_id: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.viewer_bridge.board_op")]
pub enum BoardOp {
    Pin(ViewerSlotKey),
    Unpin(ViewerSlotKey),
}

/// Key identifying one open file tab inside a pane.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Plain)]
#[kind(name = "bloomery.viewer_bridge.open_file_key")]
struct OpenFileKey {
    pane: PaneId,
    stage: StageId,
    path: TreePath,
}

/// Bookkeeping for one open file tab in a pane.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.viewer_bridge.open_file_entry")]
struct OpenFileEntry {
    head: HeadRef,
    inspected: InspectedTarget,
    selected: ViewerKind,
    candidates: Vec<ViewerCandidate>,
    target: Option<ViewerTargetRef>,
    fault_notice: Option<Str>,
}

/// One open file record stored in [`ViewerBridgeState`].
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.viewer_bridge.open_file_record")]
struct OpenFileRecord {
    key: OpenFileKey,
    entry: OpenFileEntry,
}

/// Currently active file tab in one pane.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.viewer_bridge.active_pane_file")]
struct ActivePaneFile {
    pane: PaneId,
    key: OpenFileKey,
}

/// Currently active viewer actor slot in one pane.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.viewer_bridge.active_pane_slot")]
struct ActivePaneSlot {
    pane: PaneId,
    slot: ViewerSlotKey,
}

/// Pending asynchronous target-inspection request.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.viewer_bridge.inspect_job")]
struct InspectJob {
    pane: PaneId,
    stage: StageId,
    head: HeadRef,
    path: TreePath,
    activate: bool,
}

/// Lifecycle phase of one warm `CorkBoard` viewer actor slot.
#[derive(Debug, Clone, Bound)]
#[kind(name = "bloomery.viewer_bridge.warm_slot_phase")]
enum WarmSlotPhase {
    Pinning,
    WaitingAttach { actor_path: ActorPath },
    Ready { actor: ProtocolRef<ViewerActor>, actor_path: ActorPath },
}

/// Currently loaded target inside a warm viewer slot.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.viewer_bridge.loaded_target")]
struct LoadedTarget {
    stage: StageId,
    head: HeadRef,
    path: TreePath,
    target: ViewerTargetRef,
}

/// State of one warm `CorkBoard` viewer actor keyed by [`ViewerSlotKey`].
#[derive(Debug, Clone, Bound)]
#[kind(name = "bloomery.viewer_bridge.warm_slot")]
struct WarmSlot {
    key: ViewerSlotKey,
    pin_name: PinName,
    phase: WarmSlotPhase,
    active: bool,
    loaded: Option<LoadedTarget>,
    desired: Option<LoadedTarget>,
}

/// Attached viewer actor received from `StageBus` before `BoardReply::Pinned` completed (or vice versa).
#[derive(Debug, Clone, Bound)]
#[kind(name = "bloomery.viewer_bridge.pending_attach")]
struct PendingAttach {
    pin_name: PinName,
    actor: ProtocolRef<ViewerActor>,
    path: ActorPath,
}

/// Viewport state stored inside [`ViewerBridgeState`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Plain)]
#[kind(name = "bloomery.viewer_bridge.viewport_state")]
enum ViewportState {
    #[default]
    Unlaid,
    Laid(StageRect),
}

impl ViewportState {
    fn from_option(rect: Option<StageRect>) -> Self {
        rect.map_or(Self::Unlaid, Self::Laid)
    }

    fn as_option(self) -> Option<StageRect> {
        match self {
            Self::Unlaid => None,
            Self::Laid(rect) => Some(rect),
        }
    }
}

/// All internal state of [`ViewerBridge`], grouped so generic `ViewerBridge<D>` delegates `Schema`/`Encode`/`Decode`
/// cleanly.
#[derive(Bound)]
#[kind(name = "bloomery.viewer_bridge.state")]
struct ViewerBridgeState {
    prefs_path: Option<Str>,
    registry: ViewerRegistry,
    prefs: ViewerPrefsStore,
    revision: u64,
    active_stage: StageId,
    viewport: ViewportState,
    scanned_seq: Seq,
    scanning_heads: bool,
    initial_head_scan_done: bool,
    head_commits: BTreeMap<Symbol, Ref<Commit>>,
    moved_heads_in_scan: Vec<Symbol>,
    latest_stage_set: Option<Ref<StageSet>>,
    loaded_stage_set: Option<Ref<StageSet>>,
    stage_set_generation: u64,
    pending_stage_bundles_remaining: u32,
    pending_stage_bundles: Vec<LoadedStageBundle>,
    deployed_stages: Vec<StageManifest>,
    queued_opens: Vec<InspectJob>,
    next_job_id: u64,
    inspect_jobs: BTreeMap<u64, InspectJob>,
    open_files: Vec<OpenFileRecord>,
    active_files: Vec<ActivePaneFile>,
    active_slots: Vec<ActivePaneSlot>,
    warm_slots: Vec<WarmSlot>,
    pending_attaches: Vec<PendingAttach>,
}

impl ViewerBridgeState {
    fn get_open_file(&self, key: &OpenFileKey) -> Option<&OpenFileEntry> {
        self.open_files.iter().find(|rec| &rec.key == key).map(|rec| &rec.entry)
    }

    fn get_open_file_mut(&mut self, key: &OpenFileKey) -> Option<&mut OpenFileEntry> {
        self.open_files.iter_mut().find(|rec| &rec.key == key).map(|rec| &mut rec.entry)
    }

    fn upsert_open_file(&mut self, key: OpenFileKey, entry: OpenFileEntry) {
        if let Some(existing) = self.open_files.iter_mut().find(|rec| rec.key == key) {
            existing.entry = entry;
        } else {
            self.open_files.push(OpenFileRecord { key, entry });
        }
    }

    fn remove_open_file(&mut self, key: &OpenFileKey) -> Option<OpenFileEntry> {
        let idx = self.open_files.iter().position(|rec| &rec.key == key)?;
        Some(self.open_files.swap_remove(idx).entry)
    }

    fn get_active_file(&self, pane: PaneId) -> Option<&OpenFileKey> {
        self.active_files.iter().find(|item| item.pane == pane).map(|item| &item.key)
    }

    fn set_active_file(&mut self, pane: PaneId, key: OpenFileKey) {
        if let Some(existing) = self.active_files.iter_mut().find(|item| item.pane == pane) {
            existing.key = key;
        } else {
            self.active_files.push(ActivePaneFile { pane, key });
        }
    }

    fn remove_active_file(&mut self, pane: PaneId) {
        self.active_files.retain(|item| item.pane != pane);
    }

    fn get_active_slot(&self, pane: PaneId) -> Option<&ViewerSlotKey> {
        self.active_slots.iter().find(|item| item.pane == pane).map(|item| &item.slot)
    }

    fn set_active_slot(&mut self, pane: PaneId, slot: ViewerSlotKey) {
        if let Some(existing) = self.active_slots.iter_mut().find(|item| item.pane == pane) {
            existing.slot = slot;
        } else {
            self.active_slots.push(ActivePaneSlot { pane, slot });
        }
    }

    fn remove_active_slot(&mut self, pane: PaneId) -> Option<ViewerSlotKey> {
        let idx = self.active_slots.iter().position(|item| item.pane == pane)?;
        Some(self.active_slots.swap_remove(idx).slot)
    }

    fn get_warm_slot(&self, key: &ViewerSlotKey) -> Option<&WarmSlot> {
        self.warm_slots.iter().find(|slot| &slot.key == key)
    }

    fn get_warm_slot_mut(&mut self, key: &ViewerSlotKey) -> Option<&mut WarmSlot> {
        self.warm_slots.iter_mut().find(|slot| &slot.key == key)
    }

    fn remove_warm_slot(&mut self, key: &ViewerSlotKey) -> Option<WarmSlot> {
        let idx = self.warm_slots.iter().position(|slot| &slot.key == key)?;
        Some(self.warm_slots.swap_remove(idx))
    }
}

/// Host actor coordinating typed file viewer resolution, warm `CorkBoard` viewer slots, studio-local preferences, and
/// live branch-commit hot-reloads (Bloomery ADR-0007).
pub struct ViewerBridge<D = ()> {
    state: ViewerBridgeState,
    board: PhantomData<fn() -> D>,
}

impl<D> Schema for ViewerBridge<D> {
    const SHAPE: Shape = ViewerBridgeState::SHAPE;
}

impl<D> Kind for ViewerBridge<D> {
    const NAME: KindName = KindName::new("bloomery.viewer_bridge");
}

impl<D, B: Boundary> Encode<B> for ViewerBridge<D>
where
    ViewerBridgeState: Encode<B>,
{
    fn encode(&self, out: &mut Writer<'_, B>) -> Result<(), EncodeError> {
        self.state.encode(out)
    }
}

impl<D, B: Boundary> Decode<B> for ViewerBridge<D>
where
    ViewerBridgeState: Decode<B>,
{
    fn decode(input: &mut Reader<'_, B>) -> Result<Self, DecodeError> {
        Ok(Self { state: ViewerBridgeState::decode(input)?, board: PhantomData })
    }
}

impl<H: Host, D: DefaultPins> Bootstrap<H> for ViewerBridge<D> {
    const SECTION: &'static str = "viewer";
    type Settings = ViewerBridgeSettings;
    type Needs = ();
    type Provides = ();

    async fn bootstrap(
        settings: ViewerBridgeSettings,
        (): (),
        cx: &mut Bootstrapping<'_, H, Self>,
    ) -> Result<(), Unbuilt> {
        cx.begin(&(), settings.config())?;
        Ok(())
    }
}

impl<D: DefaultPins> ViewerBridge<D> {
    fn persist_prefs(&self) {
        if let Some(path) = &self.state.prefs_path {
            let _ = self.state.prefs.save_atomic(Path::new(path.as_str()));
        }
    }

    fn start_head_scan(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if self.state.scanning_heads {
            return Ok(());
        }
        self.state.scanning_heads = true;
        turn.to(path::<Journal>(()))
            .ask(&ReadEntries { since: self.state.scanned_seq, limit: HEAD_SCAN_PAGE_ENTRIES }, &ScanningHeads)?;
        Ok(())
    }

    fn begin_inspect(&mut self, job: InspectJob, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if !self.state.initial_head_scan_done {
            self.state.queued_opens.push(job);
            return Ok(());
        }

        let symbol = job.head.to_symbol().ok();
        let commit_ref = symbol.as_ref().and_then(|sym| self.state.head_commits.get(sym).copied());
        let Some(commit_ref) = commit_ref else {
            let inspected = fallback_inspected_for_path(&job.path);
            self.finish_inspect(job, inspected, None, turn)?;
            return Ok(());
        };

        let job_id = self.state.next_job_id;
        self.state.next_job_id = self.state.next_job_id.saturating_add(1);
        self.state.inspect_jobs.insert(job_id, job);
        turn.to(path::<Journal>(()))
            .ask(&ReadArtifact { digest: commit_ref.digest() }, &ReadingTarget::Commit { job_id })?;
        Ok(())
    }

    fn finish_inspect(
        &mut self,
        job: InspectJob,
        inspected: InspectedTarget,
        target: Option<ViewerTargetRef>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let key = OpenFileKey { pane: job.pane, stage: job.stage, path: job.path.clone() };
        let resolution = self.state.registry.resolve(&self.state.prefs, job.stage, &job.path, &inspected);
        let prev_selected = self.state.get_open_file(&key).map(|entry| entry.selected.clone());
        let prev_target = self.state.get_open_file(&key).and_then(|entry| entry.target);
        let fault_notice = if prev_target == target {
            self.state.get_open_file(&key).and_then(|entry| entry.fault_notice.clone())
        } else {
            None
        };

        self.state.upsert_open_file(
            key.clone(),
            OpenFileEntry {
                head: job.head,
                inspected,
                selected: resolution.selected,
                candidates: resolution.candidates,
                target,
                fault_notice,
            },
        );

        let is_active_in_pane = self.state.get_active_file(job.pane) == Some(&key);
        if job.activate {
            self.state.set_active_file(job.pane, key);
            self.activate_pane_target(job.pane, turn)?;
        } else if is_active_in_pane && prev_target != target {
            self.activate_pane_target(job.pane, turn)?;
        }

        if let Some(ViewerKind::Actor(old_kind)) = prev_selected {
            self.unpin_slot_if_unused(ViewerSlotKey::new(job.pane, old_kind), turn)?;
        }

        self.publish_snapshot(turn)
    }

    fn activate_pane_target(&mut self, pane: PaneId, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Some(active_key) = self.state.get_active_file(pane).cloned() else {
            self.suspend_active_slot(pane, turn)?;
            return Ok(());
        };
        let Some(entry) = self.state.get_open_file(&active_key).cloned() else {
            self.suspend_active_slot(pane, turn)?;
            return Ok(());
        };

        let ViewerKind::Actor(actor_kind) = entry.selected else {
            self.suspend_active_slot(pane, turn)?;
            return Ok(());
        };

        let slot_key = ViewerSlotKey::new(pane, actor_kind);
        if let Some(prev_slot) = self.state.get_active_slot(pane).cloned() {
            if prev_slot != slot_key {
                self.set_slot_active(&prev_slot, false, turn)?;
            }
        }

        let desired = entry.target.map(|target| LoadedTarget {
            stage: active_key.stage,
            head: entry.head.clone(),
            path: active_key.path.clone(),
            target,
        });

        self.state.set_active_slot(pane, slot_key.clone());

        if let Some(existing) = self.state.get_warm_slot_mut(&slot_key) {
            existing.active = true;
            existing.desired = desired;
            self.sync_warm_slot(&slot_key, turn)?;
            return Ok(());
        }

        let pin_name = slot_key.pin_name();
        let initial_phase =
            if let Some(idx) = self.state.pending_attaches.iter().position(|item| item.pin_name == pin_name) {
                let pending = self.state.pending_attaches.swap_remove(idx);
                WarmSlotPhase::Ready { actor: pending.actor, actor_path: pending.path }
            } else {
                WarmSlotPhase::Pinning
            };

        let needs_pin = matches!(initial_phase, WarmSlotPhase::Pinning);
        self.state.warm_slots.push(WarmSlot {
            key: slot_key.clone(),
            pin_name: pin_name.clone(),
            phase: initial_phase,
            active: true,
            loaded: None,
            desired,
        });

        if needs_pin {
            let request =
                PinScreen { name: pin_name, kind: slot_key.kind.clone(), layer: Some(PinLayer::Board), at: None };
            turn.to(path::<CorkBoard<D>>(())).ask(&request, &BoardOp::Pin(slot_key))?;
        } else {
            self.sync_warm_slot(&slot_key, turn)?;
        }
        Ok(())
    }

    fn suspend_active_slot(&mut self, pane: PaneId, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if let Some(slot_key) = self.state.remove_active_slot(pane) {
            self.set_slot_active(&slot_key, false, turn)?;
        }
        Ok(())
    }

    fn set_slot_active(
        &mut self,
        slot_key: &ViewerSlotKey,
        active: bool,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        if let Some(slot) = self.state.get_warm_slot_mut(slot_key) {
            let changed = slot.active != active;
            slot.active = active;
            if changed {
                if let WarmSlotPhase::Ready { actor, .. } = &slot.phase {
                    turn.to(*actor).send(&SetViewerActive { active })?;
                }
            }
        }
        Ok(())
    }

    fn sync_warm_slot(&mut self, slot_key: &ViewerSlotKey, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let viewport = self.state.viewport.as_option();
        let Some(slot) = self.state.get_warm_slot(slot_key) else {
            return Ok(());
        };
        let WarmSlotPhase::Ready { actor, .. } = &slot.phase else {
            return Ok(());
        };
        let actor = *actor;
        let active = slot.active;
        let needs_open = slot.desired.is_some() && slot.desired != slot.loaded;
        let desired = slot.desired.clone();

        turn.to(actor).send(&SetViewerRect { rect: viewport })?;
        turn.to(actor).send(&SetViewerActive { active })?;

        if needs_open {
            if let Some(target) = desired {
                let saved_bytes = self
                    .state
                    .prefs
                    .saved_state(target.stage, &target.path, &slot_key.kind)
                    .and_then(|raw| turn.put(raw).ok());
                turn.to(actor).send(&OpenTarget {
                    head: target.head.clone(),
                    path: target.path.clone(),
                    target: target.target,
                    saved_state: saved_bytes,
                })?;
                if let Some(slot_mut) = self.state.get_warm_slot_mut(slot_key) {
                    slot_mut.loaded = Some(target);
                }
            }
        }
        Ok(())
    }

    fn unpin_slot_if_unused(&mut self, slot_key: ViewerSlotKey, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let still_referenced =
            self.state.open_files.iter().any(|rec| {
                rec.key.pane == slot_key.pane && rec.entry.selected == ViewerKind::Actor(slot_key.kind.clone())
            });
        if still_referenced {
            return Ok(());
        }
        self.force_unpin_slot(slot_key, turn)
    }

    fn force_unpin_slot(&mut self, slot_key: ViewerSlotKey, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if self.state.get_active_slot(slot_key.pane) == Some(&slot_key) {
            self.state.remove_active_slot(slot_key.pane);
        }
        if let Some(removed) = self.state.remove_warm_slot(&slot_key) {
            let unpin = UnpinScreen { name: removed.pin_name };
            turn.to(path::<CorkBoard<D>>(())).ask(&unpin, &BoardOp::Unpin(slot_key))?;
        }
        Ok(())
    }

    fn fallback_slot_to_builtin<S: aethereal_actor::Guard<Self>>(
        &mut self,
        slot_key: &ViewerSlotKey,
        notice: &Str,
        turn: &mut Turn<'_, Self, S>,
    ) -> Result<(), Fault> {
        self.state.remove_warm_slot(slot_key);
        if self.state.get_active_slot(slot_key.pane) == Some(slot_key) {
            self.state.remove_active_slot(slot_key.pane);
        }
        for rec in &mut self.state.open_files {
            if rec.key.pane == slot_key.pane && rec.entry.selected == ViewerKind::Actor(slot_key.kind.clone()) {
                rec.entry.selected = if rec.entry.inspected.is_utf8_text {
                    ViewerKind::Builtin(BuiltinViewer::Text)
                } else {
                    ViewerKind::Builtin(BuiltinViewer::Hex)
                };
                rec.entry.fault_notice = Some(notice.clone());
            }
        }
        self.publish_snapshot(turn)
    }

    fn handle_action(&mut self, action: StageViewerAction, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        match action {
            StageViewerAction::OpenFile { pane, stage, head, path } => {
                self.begin_inspect(InspectJob { pane, stage, head, path, activate: true }, turn)?;
            }
            StageViewerAction::SelectViewer { pane, stage, path, viewer } => {
                let key = OpenFileKey { pane, stage, path: path.clone() };
                if !self.state.registry.is_available(stage, &viewer) {
                    return Ok(());
                }
                let prev_kind = self.state.get_open_file(&key).map(|entry| entry.selected.clone());
                self.state.prefs.set_file_choice(stage, path, viewer.clone());
                self.persist_prefs();

                if let Some(entry) = self.state.get_open_file_mut(&key) {
                    entry.selected = viewer;
                    entry.fault_notice = None;
                }
                if self.state.get_active_file(pane) == Some(&key) {
                    self.activate_pane_target(pane, turn)?;
                }
                if let Some(ViewerKind::Actor(old_kind)) = prev_kind {
                    self.unpin_slot_if_unused(ViewerSlotKey::new(pane, old_kind), turn)?;
                }
                self.publish_snapshot(turn)?;
            }
            StageViewerAction::SetDefault { scope, matcher, viewer } => {
                self.state.prefs.set_default(scope, matcher, viewer);
                self.persist_prefs();
                self.publish_snapshot(turn)?;
            }
            StageViewerAction::ClearDefault { scope, matcher } => {
                if self.state.prefs.clear_default(scope, &matcher) {
                    self.persist_prefs();
                    self.publish_snapshot(turn)?;
                }
            }
            StageViewerAction::CloseFile { pane, stage, path } => {
                let key = OpenFileKey { pane, stage, path };
                let removed = self.state.remove_open_file(&key);
                if self.state.get_active_file(pane) == Some(&key) {
                    self.state.remove_active_file(pane);
                    self.suspend_active_slot(pane, turn)?;
                }
                if let Some(entry) = removed {
                    if let ViewerKind::Actor(kind) = entry.selected {
                        self.unpin_slot_if_unused(ViewerSlotKey::new(pane, kind), turn)?;
                    }
                }
                self.publish_snapshot(turn)?;
            }
            StageViewerAction::DeactivatePane { pane } => {
                self.suspend_active_slot(pane, turn)?;
                self.publish_snapshot(turn)?;
            }
            StageViewerAction::RegisterSpecs { specs } => {
                self.state.registry.register_all(specs);
                self.publish_snapshot(turn)?;
            }
        }
        Ok(())
    }

    fn handle_probe_pin(
        &mut self,
        request_id: u64,
        pane: PaneId,
        point: Vec2,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let target_actor = self.state.get_active_slot(pane).cloned().and_then(|slot_key| {
            let spec = self.state.registry.find_visible(self.state.active_stage, &slot_key.kind)?;
            if !spec.supports_probe_pin {
                return None;
            }
            let slot = self.state.get_warm_slot(&slot_key)?;
            if !slot.active {
                return None;
            }
            match slot.phase {
                WarmSlotPhase::Ready { actor, .. } => Some(actor),
                _ => None,
            }
        });
        if let Some(actor) = target_actor {
            let due = turn.now() + Duration::from_millis(u64::from(PROBE_PIN_DEADLINE_MILLIS));
            turn.to(actor).within(due).ask(&ProbePin { point }, &ProbingViewerPin { request_id })?;
        } else {
            turn.to(path::<StageBus>(()))
                .send(&StageViewerProbeResult { request_id, reply: ProbePinReply::empty() })?;
        }
        Ok(())
    }

    fn handle_stage_changed(&mut self, next_stage: StageId, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if self.state.active_stage == next_stage {
            return Ok(());
        }
        self.state.active_stage = next_stage;
        let slots_to_unpin: Vec<ViewerSlotKey> = self
            .state
            .warm_slots
            .iter()
            .filter_map(|slot| {
                let owner_stage = slot.loaded.as_ref().or(slot.desired.as_ref()).map(|target| target.stage);
                (owner_stage != Some(next_stage)).then(|| slot.key.clone())
            })
            .collect();
        for slot_key in slots_to_unpin {
            self.force_unpin_slot(slot_key, turn)?;
        }
        self.publish_snapshot(turn)
    }

    fn handle_viewer_attached(
        &mut self,
        pin_name: PinName,
        actor: ProtocolRef<ViewerActor>,
        actor_path: ActorPath,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let matching_key =
            self.state.warm_slots.iter().find(|slot| slot.pin_name == pin_name).map(|slot| slot.key.clone());
        if let Some(slot_key) = matching_key {
            if let Some(slot) = self.state.get_warm_slot_mut(&slot_key) {
                slot.phase = WarmSlotPhase::Ready { actor, actor_path };
            }
            self.sync_warm_slot(&slot_key, turn)?;
            self.publish_snapshot(turn)?;
        } else {
            self.state.pending_attaches.retain(|item| item.pin_name != pin_name);
            self.state.pending_attaches.push(PendingAttach { pin_name, actor, path: actor_path });
        }
        Ok(())
    }

    fn handle_save_state(&mut self, actor_path: &ActorPath, save: &SaveViewerState, turn: &mut Turn<'_, Self>) {
        let raw_bytes = turn.read(&save.state);
        if raw_bytes.len() > MAX_VIEWER_STATE_BYTES {
            return;
        }
        let owner = self.state.warm_slots.iter().find_map(|slot| {
            let slot_path = match &slot.phase {
                WarmSlotPhase::Ready { actor_path: path, .. } | WarmSlotPhase::WaitingAttach { actor_path: path } => {
                    Some(path)
                }
                WarmSlotPhase::Pinning => None,
            };
            if slot_path == Some(actor_path) {
                let stage = slot
                    .loaded
                    .as_ref()
                    .or(slot.desired.as_ref())
                    .map_or(self.state.active_stage, |target| target.stage);
                Some((stage, slot.key.kind.clone()))
            } else {
                None
            }
        });
        let Some((stage, actor_kind)) = owner else {
            return;
        };
        if self.state.prefs.put_saved_state(stage, save.path.clone(), actor_kind, raw_bytes) {
            self.persist_prefs();
        }
    }

    fn build_snapshot(&self) -> StageViewerSnapshot {
        let active_slot = self.state.get_active_slot(PaneId::PRIMARY).and_then(|slot_key| {
            let slot = self.state.get_warm_slot(slot_key)?;
            let active_key = self.state.get_active_file(PaneId::PRIMARY)?;
            let supports_probe_pin = self
                .state
                .registry
                .find_visible(active_key.stage, &slot_key.kind)
                .is_some_and(|spec| spec.supports_probe_pin);
            Some(ViewerActiveSlot {
                slot: slot_key.clone(),
                pin_name: slot.pin_name.clone(),
                stage: active_key.stage,
                path: active_key.path.clone(),
                supports_probe_pin,
            })
        });

        let active_target = self.state.get_active_file(PaneId::PRIMARY).and_then(|key| {
            let entry = self.state.get_open_file(key)?;
            Some(ResolvedFileViewer {
                pane: key.pane,
                stage: key.stage,
                head: entry.head.clone(),
                path: key.path.clone(),
                detected_matchers: entry.inspected.matchers.clone(),
                selected: entry.selected.clone(),
                candidates: entry.candidates.clone(),
                fault_notice: entry.fault_notice.clone(),
            })
        });

        StageViewerSnapshot {
            revision: self.state.revision,
            stages: self.state.deployed_stages.clone(),
            registered: self.state.registry.specs(),
            defaults: self.state.prefs.defaults().to_vec(),
            active_slot,
            active_target,
        }
    }

    fn publish_snapshot<S: aethereal_actor::Guard<Self>>(&mut self, turn: &mut Turn<'_, Self, S>) -> Result<(), Fault> {
        self.state.revision = self.state.revision.saturating_add(1);
        let snapshot = self.build_snapshot();
        turn.to(path::<StageBus>(())).send(&StageViewerSync { snapshot })?;
        Ok(())
    }

    /// Ends the inspection of a file whose place in its tree was not found, as its path alone tells.
    fn finish_unresolved(&mut self, job_id: u64, job: InspectJob, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.state.inspect_jobs.remove(&job_id);
        let inspected = fallback_inspected_for_path(&job.path);
        self.finish_inspect(job, inspected, None, turn)
    }

    /// Reads what `tree` holds under the job's path segment `segment_index`: the next tree down, or, at the last
    /// segment, the file or bundle itself.
    fn step_into_tree(
        &mut self,
        job_id: u64,
        job: InspectJob,
        segment_index: u32,
        tree: &Tree,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let segments: Vec<&str> = job.path.segments().collect();
        let idx = usize::try_from(segment_index).unwrap_or(usize::MAX);
        let Some(&segment) = segments.get(idx) else {
            return self.finish_unresolved(job_id, job, turn);
        };
        let Some(node) = tree.get(segment) else {
            return self.finish_unresolved(job_id, job, turn);
        };

        let is_last = idx + 1 == segments.len();
        if !is_last {
            if let Some(next_tree) = node.readable_tree() {
                turn.to(path::<Journal>(())).ask(
                    &ReadArtifact { digest: next_tree.digest() },
                    &ReadingTarget::TreeStep { job_id, segment_index: segment_index.saturating_add(1) },
                )?;
            } else {
                self.finish_unresolved(job_id, job, turn)?;
            }
            return Ok(());
        }

        match node {
            Node::File(blob_ref) | Node::Executable(blob_ref) => {
                turn.to(path::<Journal>(())).ask(
                    &ReadArtifact { digest: blob_ref.digest() },
                    &ReadingTarget::Blob { job_id, blob_ref: *blob_ref },
                )?;
            }
            Node::Directory(tree_ref) => {
                turn.to(path::<Journal>(())).ask(
                    &ReadArtifact { digest: tree_ref.digest() },
                    &ReadingTarget::BundleDir { job_id, tree_ref: *tree_ref },
                )?;
            }
            Node::Link(link) => match link.target {
                LinkTarget::Blob(blob_ref) => {
                    turn.to(path::<Journal>(()))
                        .ask(&ReadArtifact { digest: blob_ref.digest() }, &ReadingTarget::Blob { job_id, blob_ref })?;
                }
                LinkTarget::Tree(tree_ref) => {
                    turn.to(path::<Journal>(())).ask(
                        &ReadArtifact { digest: tree_ref.digest() },
                        &ReadingTarget::BundleDir { job_id, tree_ref },
                    )?;
                }
            },
            Node::Symlink(_) => {
                self.finish_unresolved(job_id, job, turn)?;
            }
        }
        Ok(())
    }

    fn on_target_artifact_read(
        &mut self,
        context: ReadingTarget,
        answered: Answered<ArtifactRead>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let job_id = match &context {
            ReadingTarget::Commit { job_id }
            | ReadingTarget::TreeStep { job_id, .. }
            | ReadingTarget::Blob { job_id, .. }
            | ReadingTarget::BundleDir { job_id, .. }
            | ReadingTarget::AssetJson { job_id, .. } => *job_id,
            ReadingTarget::StageSet { .. } | ReadingTarget::StageBundle { .. } => return Ok(()),
        };
        let Some(job) = self.state.inspect_jobs.get(&job_id).cloned() else {
            return Ok(());
        };
        let payload_bytes = match answered {
            Answered::Yes(ArtifactRead::Found { payload, .. }) => turn.read(&payload).to_vec(),
            Answered::Yes(_) | Answered::No(_) => {
                return self.finish_unresolved(job_id, job, turn);
            }
        };

        let mut budget = Budget::new(INSPECT_DECODE_BUDGET_BYTES);
        match context {
            ReadingTarget::Commit { .. } => {
                let Ok(commit) = from_bytes::<Commit>(&payload_bytes, &mut budget) else {
                    return self.finish_unresolved(job_id, job, turn);
                };
                turn.to(path::<Journal>(())).ask(
                    &ReadArtifact { digest: commit.tree.digest() },
                    &ReadingTarget::TreeStep { job_id, segment_index: 0 },
                )?;
            }
            ReadingTarget::TreeStep { segment_index, .. } => {
                let Ok(tree) = from_bytes::<Tree>(&payload_bytes, &mut budget) else {
                    return self.finish_unresolved(job_id, job, turn);
                };
                self.step_into_tree(job_id, job, segment_index, &tree, turn)?;
            }
            ReadingTarget::Blob { blob_ref, .. } => {
                self.state.inspect_jobs.remove(&job_id);
                let raw_bytes = match from_bytes::<Blob>(&payload_bytes, &mut budget) {
                    Ok(Blob(bytes)) => bytes,
                    Err(_) => payload_bytes,
                };
                let known_keys = self.state.registry.registered_kind_keys();
                let inspected = inspect_blob_bytes(&job.path, &raw_bytes, &known_keys);
                self.finish_inspect(job, inspected, Some(ViewerTargetRef::Blob(blob_ref)), turn)?;
            }
            ReadingTarget::BundleDir { tree_ref, .. } => {
                let Ok(tree) = from_bytes::<Tree>(&payload_bytes, &mut budget) else {
                    self.state.inspect_jobs.remove(&job_id);
                    let inspected = inspect_tree_bundle(None);
                    return self.finish_inspect(job, inspected, Some(ViewerTargetRef::Tree(tree_ref)), turn);
                };
                if let Some(asset_blob) = tree.get("asset.json").and_then(Node::blob) {
                    turn.to(path::<Journal>(())).ask(
                        &ReadArtifact { digest: asset_blob.digest() },
                        &ReadingTarget::AssetJson { job_id, tree_ref },
                    )?;
                } else {
                    self.state.inspect_jobs.remove(&job_id);
                    let inspected = inspect_tree_bundle(None);
                    self.finish_inspect(job, inspected, Some(ViewerTargetRef::Tree(tree_ref)), turn)?;
                }
            }
            ReadingTarget::AssetJson { tree_ref, .. } => {
                self.state.inspect_jobs.remove(&job_id);
                let raw_bytes = match from_bytes::<Blob>(&payload_bytes, &mut budget) {
                    Ok(Blob(bytes)) => bytes,
                    Err(_) => payload_bytes,
                };
                let inspected = inspect_tree_bundle(Some(&raw_bytes));
                self.finish_inspect(job, inspected, Some(ViewerTargetRef::Tree(tree_ref)), turn)?;
            }
            ReadingTarget::StageSet { .. } | ReadingTarget::StageBundle { .. } => {}
        }
        Ok(())
    }
    fn maybe_load_stage_set(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Some(target) = self.state.latest_stage_set else {
            return Ok(());
        };
        if self.state.loaded_stage_set == Some(target) {
            return Ok(());
        }
        self.state.loaded_stage_set = Some(target);
        self.state.stage_set_generation = self.state.stage_set_generation.saturating_add(1);
        let generation = self.state.stage_set_generation;
        self.state.pending_stage_bundles_remaining = 0;
        self.state.pending_stage_bundles.clear();
        turn.to(path::<Journal>(()))
            .ask(&ReadArtifact { digest: target.digest() }, &ReadingTarget::StageSet { generation })?;
        Ok(())
    }

    fn finish_stage_set_load(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.state.pending_stage_bundles.sort_by(|a, b| a.key.as_str().cmp(b.key.as_str()));
        let mut deployed_stages = Vec::new();
        let mut viewer_specs = Vec::new();
        let mut seen_kinds = std::collections::BTreeSet::new();
        for bundle in self.state.pending_stage_bundles.drain(..) {
            for stage in bundle.stages {
                if !seen_kinds.insert(stage.actor_kind.clone()) {
                    continue;
                }
                if let Some(spec) = stage.to_viewer_spec(ViewerOrigin::Studio) {
                    viewer_specs.push(spec);
                }
                deployed_stages.push(stage);
            }
        }
        self.state.deployed_stages = deployed_stages;
        self.state.registry.replace_stage_set_specs(viewer_specs);
        self.publish_snapshot(turn)?;
        let active_jobs: Vec<InspectJob> = self
            .state
            .open_files
            .iter()
            .map(|rec| InspectJob {
                pane: rec.key.pane,
                stage: rec.key.stage,
                head: rec.entry.head.clone(),
                path: rec.key.path.clone(),
                activate: self.state.get_active_file(rec.key.pane) == Some(&rec.key),
            })
            .collect();
        for job in active_jobs {
            self.begin_inspect(job, turn)?;
        }
        Ok(())
    }
}

#[actor(depends(Journal, StageBus, CorkBoard<D>))]
impl<D: DefaultPins> ViewerBridge<D> {
    fn begin(config: ViewerBridgeConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        let prefs = config
            .prefs_path
            .as_ref()
            .map_or_else(ViewerPrefsStore::new, |path| ViewerPrefsStore::load_or_default(Path::new(path.as_str())));
        let mut registry = ViewerRegistry::new();
        registry.register_all(config.initial_specs);

        turn.to(path::<StageBus>(())).send(&SubscribeViewerBridge)?;
        turn.to(path::<CorkBoard<D>>(())).send(&BoardSubscribe)?;
        turn.to(path::<Journal>(())).send(&Listen)?;
        turn.to(path::<Journal>(()))
            .ask(&ReadEntries { since: Seq::ZERO, limit: HEAD_SCAN_PAGE_ENTRIES }, &ScanningHeads)?;

        let bridge = Self {
            state: ViewerBridgeState {
                prefs_path: config.prefs_path,
                registry,
                prefs,
                revision: 1,
                active_stage: StageId::Void,
                viewport: ViewportState::Unlaid,
                scanned_seq: Seq::ZERO,
                scanning_heads: true,
                initial_head_scan_done: false,
                head_commits: BTreeMap::new(),
                moved_heads_in_scan: Vec::new(),
                latest_stage_set: None,
                loaded_stage_set: None,
                stage_set_generation: 0,
                pending_stage_bundles_remaining: 0,
                pending_stage_bundles: Vec::new(),
                deployed_stages: Vec::new(),
                queued_opens: Vec::new(),
                next_job_id: 1,
                inspect_jobs: BTreeMap::new(),
                open_files: Vec::new(),
                active_files: Vec::new(),
                active_slots: Vec::new(),
                warm_slots: Vec::new(),
                pending_attaches: Vec::new(),
            },
            board: PhantomData,
        };
        let initial_snapshot = bridge.build_snapshot();
        turn.to(path::<StageBus>(())).send(&StageViewerSync { snapshot: initial_snapshot })?;
        Ok(bridge)
    }

    #[tell]
    fn on_stage_event(&mut self, event: StageViewerEvent, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        match event {
            StageViewerEvent::Action(action) => self.handle_action(action, turn),
            StageViewerEvent::Attached { pin_name, actor, path } => {
                self.handle_viewer_attached(pin_name, actor, path, turn)
            }
            StageViewerEvent::Detached { path } => {
                self.state.pending_attaches.retain(|item| item.path != path);
                Ok(())
            }
            StageViewerEvent::SaveState { actor_path, state } => {
                self.handle_save_state(&actor_path, &state, turn);
                Ok(())
            }
            StageViewerEvent::Offered { specs, .. } => {
                self.state.registry.register_all(specs);
                self.publish_snapshot(turn)
            }
            StageViewerEvent::ViewportChanged(rect) => {
                self.state.viewport = ViewportState::from_option(rect);
                let active_slots: Vec<ViewerSlotKey> =
                    self.state.active_slots.iter().map(|item| item.slot.clone()).collect();
                for slot_key in active_slots {
                    if let Some(slot) = self.state.get_warm_slot(&slot_key) {
                        if let WarmSlotPhase::Ready { actor, .. } = &slot.phase {
                            turn.to(*actor).send(&SetViewerRect { rect })?;
                        }
                    }
                }
                Ok(())
            }
            StageViewerEvent::ActiveStageChanged(stage) => self.handle_stage_changed(stage, turn),
            StageViewerEvent::ProbePin { request_id, pane, point } => {
                self.handle_probe_pin(request_id, pane, point, turn)
            }
        }
    }

    #[answer]
    fn viewer_pin_probed(
        &mut self,
        (answered, ctx): (Answered<ProbePinReply>, ProbingViewerPin),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let reply = match answered {
            Answered::Yes(reply) => reply.sanitized(),
            Answered::No(_) => ProbePinReply::empty(),
        };
        turn.to(path::<StageBus>(())).send(&StageViewerProbeResult { request_id: ctx.request_id, reply })?;
        Ok(())
    }

    #[tell]
    fn on_journal_advanced(&mut self, advanced: Advanced, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if advanced.head > self.state.scanned_seq {
            self.start_head_scan(turn)?;
        }
        Ok(())
    }

    #[tell]
    fn on_board_event(
        &mut self,
        event: BoardEvent,
        turn: &mut Turn<'_, Self, ActorRef<CorkBoard<D>>>,
    ) -> Result<(), Fault> {
        if let BoardEvent::ScreenEnded { name, faulted, .. } = event {
            let ended_slot =
                self.state.warm_slots.iter().find(|slot| slot.pin_name == name).map(|slot| slot.key.clone());
            if let Some(slot_key) = ended_slot {
                if faulted {
                    self.fallback_slot_to_builtin(
                        &slot_key,
                        &Str::from_static("Viewer faulted — fell back to raw view"),
                        turn,
                    )?;
                } else {
                    self.state.remove_warm_slot(&slot_key);
                    if self.state.get_active_slot(slot_key.pane) == Some(&slot_key) {
                        self.state.remove_active_slot(slot_key.pane);
                    }
                    self.publish_snapshot(turn)?;
                }
            }
        }
        Ok(())
    }

    #[answer]
    fn on_heads_scanned(
        &mut self,
        (answered, ScanningHeads): (Answered<EntriesRead>, ScanningHeads),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        self.state.scanning_heads = false;
        let Answered::Yes(EntriesRead::Read { entries: entries_blob, head }) = answered else {
            self.state.initial_head_scan_done = true;
            let queued = mem::take(&mut self.state.queued_opens);
            for job in queued {
                self.begin_inspect(job, turn)?;
            }
            return Ok(());
        };

        let mut budget = Budget::new(INSPECT_DECODE_BUDGET_BYTES);
        let entries: Vec<Entry> = from_bytes(turn.read(&entries_blob), &mut budget).unwrap_or_default();
        let empty = BTreeMap::new();
        for entry in &entries {
            self.state.scanned_seq = entry.seq;
            let _ = entry.dispatch(&empty).on(|moved: HeadMoved| {
                if moved.symbol == ACTIVE_STAGES.symbol() {
                    if let Some(stages_ref) = moved.to.typed::<StageSet>() {
                        self.state.latest_stage_set = Some(stages_ref);
                    }
                } else if let Some(commit_ref) = moved.to.typed::<Commit>() {
                    self.state.head_commits.insert(moved.symbol, commit_ref);
                    if self.state.initial_head_scan_done && !self.state.moved_heads_in_scan.contains(&moved.symbol) {
                        self.state.moved_heads_in_scan.push(moved.symbol);
                    }
                }
            });
        }

        if self.state.scanned_seq < head && !entries.is_empty() {
            return self.start_head_scan(turn);
        }

        self.state.initial_head_scan_done = true;
        self.maybe_load_stage_set(turn)?;
        let queued = mem::take(&mut self.state.queued_opens);
        for job in queued {
            self.begin_inspect(job, turn)?;
        }

        let moved_symbols: BTreeSet<Symbol> = self.state.moved_heads_in_scan.drain(..).collect();
        if !moved_symbols.is_empty() {
            let affected: Vec<InspectJob> = self
                .state
                .open_files
                .iter()
                .filter_map(|rec| {
                    let sym = rec.entry.head.to_symbol().ok()?;
                    moved_symbols.contains(&sym).then(|| InspectJob {
                        pane: rec.key.pane,
                        stage: rec.key.stage,
                        head: rec.entry.head.clone(),
                        path: rec.key.path.clone(),
                        activate: false,
                    })
                })
                .collect();
            for job in affected {
                self.begin_inspect(job, turn)?;
            }
        }
        Ok(())
    }

    #[answer]
    fn on_target_read(
        &mut self,
        (answered, context): (Answered<ArtifactRead>, ReadingTarget),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        match context {
            ReadingTarget::StageSet { generation } => {
                if generation != self.state.stage_set_generation {
                    return Ok(());
                }
                let Answered::Yes(ArtifactRead::Found { payload, .. }) = answered else {
                    return Ok(());
                };
                let mut budget = Budget::new(INSPECT_DECODE_BUDGET_BYTES);
                let Ok(stage_set) = from_bytes::<StageSet>(turn.read(&payload), &mut budget) else {
                    return Ok(());
                };
                if stage_set.bundles.is_empty() {
                    return self.finish_stage_set_load(turn);
                }
                self.state.pending_stage_bundles_remaining = u32::try_from(stage_set.bundles.len()).unwrap_or(u32::MAX);
                self.state.pending_stage_bundles.clear();
                for (key, blob_ref) in stage_set.bundles {
                    turn.to(path::<Journal>(())).ask(
                        &ReadArtifact { digest: blob_ref.digest() },
                        &ReadingTarget::StageBundle { generation, key },
                    )?;
                }
                Ok(())
            }
            ReadingTarget::StageBundle { generation, key } => {
                if generation != self.state.stage_set_generation {
                    return Ok(());
                }
                if let Answered::Yes(ArtifactRead::Found { payload, .. }) = answered {
                    let bytes = turn.read(&payload);
                    let mut budget = Budget::new(bytes.len().saturating_mul(4).max(INSPECT_DECODE_BUDGET_BYTES));
                    let wasm = match from_bytes::<Blob>(bytes, &mut budget) {
                        Ok(Blob(raw)) => raw,
                        Err(_) => bytes.to_vec(),
                    };
                    if let Ok(manifest) = read_stage_manifest(&wasm) {
                        self.state.pending_stage_bundles.push(LoadedStageBundle { key, stages: manifest.stages });
                    }
                }
                self.state.pending_stage_bundles_remaining =
                    self.state.pending_stage_bundles_remaining.saturating_sub(1);
                if self.state.pending_stage_bundles_remaining == 0 {
                    return self.finish_stage_set_load(turn);
                }
                Ok(())
            }
            other => self.on_target_artifact_read(other, answered, turn),
        }
    }

    #[answer]
    fn on_board_reply(
        &mut self,
        (answered, op): (Answered<BoardReply>, BoardOp),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        match op {
            BoardOp::Pin(slot) => match answered {
                Answered::Yes(BoardReply::Pinned(pinned)) => {
                    if let Some(existing) = self.state.get_warm_slot_mut(&slot) {
                        if matches!(existing.phase, WarmSlotPhase::Pinning) {
                            existing.phase = WarmSlotPhase::WaitingAttach { actor_path: pinned.actor };
                        }
                    }
                    self.publish_snapshot(turn)
                }
                Answered::Yes(BoardReply::Refused(reason)) => self.fallback_slot_to_builtin(&slot, &reason, turn),
                Answered::Yes(BoardReply::Done) | Answered::No(_) => {
                    self.fallback_slot_to_builtin(&slot, &Str::from_static("Failed to pin viewer screen"), turn)
                }
            },
            BoardOp::Unpin(_) => Ok(()),
        }
    }
}

fn fallback_inspected_for_path(path: &TreePath) -> InspectedTarget {
    let mut matchers = Vec::new();
    if let Some(ext) = aethereal_bloomery_stage::FileExtension::from_path(path) {
        matchers.push(ViewerMatcher::Extension(ext));
    }
    InspectedTarget { matchers, is_utf8_text: true }
}
