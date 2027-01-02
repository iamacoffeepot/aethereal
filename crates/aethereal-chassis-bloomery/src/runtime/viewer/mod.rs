//! Host-side actor-routed file viewer runtime: [`ViewerBridge`], [`ViewerRegistry`], studio-local mutable
//! [`ViewerPrefsStore`], and bounded target inspection (Bloomery ADR-0004).
//!
//! [`ViewerBridge`] subscribes to [`StageBus`], `Screens`, and [`Journal`], and reads what it opens from [`Files`]:
//! - Inspects an opened path in its branch's [`BranchMount`]: the first bytes of a file by a [`ReadRange`], or,
//!   where no file is, a directory's binary `ichor.asset.bin` manifest found by a [`ListEntries`].
//! - Resolves opened files and asset bundles against the 4-tier OS-style default cascade.
//! - Keeps one warm `Screens` `PinLayer::Board` viewer actor per [`ViewerSlotKey`] (`(pane, actor_kind)`), reusing
//!   it via [`OpenTarget`] across files of the same type and unpinning it cleanly when the last open tab using that
//!   viewer closes or when switching projects.
//! - Watches `Journal` head moves (`HeadMoved`): `stages/active` loads the [`StageSet`] deployed, and a branch's pushes a
//!   live [`OpenTarget`] hot-reload to each open file of that branch.
//! - Publishes each module of the [`StageSet`] through [`Library`] before the stages it declares are offered, so
//!   `Screens` finds code for every stage it is asked to pin (Bloomery ADR-0003).
//! - Persists studio-local viewer preferences and per-file opaque state in `viewer-prefs.json` outside both Git trees
//!   and the append-only `Journal`.

pub mod inspect;
pub mod prefs;
pub mod registry;
#[cfg(all(test, feature = "bundled"))]
mod tests;
mod watch;

pub use inspect::{InspectedTarget, UTF8_SNIFF_BYTES, inspect_blob_bytes, inspect_directory_manifest};
pub use prefs::{
    FileViewerChoice, MAX_SAVED_STATE_ENTRIES, SavedViewerStateEntry, VIEWER_PREFS_FORMAT_VERSION, ViewerPrefsDocument,
    ViewerPrefsStore,
};
pub use registry::{ViewerRegistry, ViewerResolution};

use super::vfs::BranchMount;
use aethereal_actor::{
    ActorRef, Answered, Beginning, Bytes, Fault, Held, Level, ProtocolRef, Reply, Spawn, Turn, actor, path,
};
use aethereal_bloomery_agent::{
    Colony, ColonyAction, ColonySnapshot, ColonyToolResult, HumanInbox, InboxEntryKind, Patch, SubscribeColony,
    is_human_actor_path,
};
use aethereal_bloomery_journal::{
    Advanced, ArtifactRead, Blob, EntriesRead, Entry, HeadMoved, HeadRef, Journal, JournalSettings, Listen,
    ReadArtifact, ReadEntries, Ref, Seq, StageId, Symbol,
};
use aethereal_bloomery_stage::{
    ACTIVE_STAGES, BuiltinViewer, ColonyDeskDirective, InboxAction, InboxStageActor, LoadInbox, LoadPatch,
    MAX_VIEWER_STATE_BYTES, OpenReason, OpenStageTab, OpenTarget, PROBE_PIN_DEADLINE_MILLIS, PaneId, PatchAction,
    PatchStageActor, PlaybackStage, ProbePin, ProbePinReply, PublishStageState, ResolvedFileViewer, SaveViewerState,
    SetViewerActive, SetViewerRect, StageAction, StageActor, StageBus, StageBusCommand, StageControl, StageInputKind,
    StageManifest, StagePlayback, StageRect, StageSet, StageTabId, StageTabKind, StageViewerAction, StageViewerEvent,
    StageViewerProbeResult, StageViewerSnapshot, StageViewerSync, SubscribeInboxActions, SubscribePatchActions,
    SubscribeViewerBridge, ViewerActiveSlot, ViewerActor, ViewerCandidate, ViewerKind, ViewerMatcher, ViewerOrigin,
    ViewerSlotKey, ViewerSpec, ViewerTargetKind, read_stage_manifest,
};
use aethereal_bloomery_tree::{BranchLink, Commit, LinkTarget, Node, Tree, TreePath};
use aethereal_data::{
    ActorPath, Bound, Boundary, Budget, Decode, DecodeError, Encode, EncodeError, FilePath, FixedStr, Kind, KindName,
    Plain, Reader, Schema, Shape, Str, Writer, from_bytes, text,
};
use aethereal_files::{EntriesListed, Files, ListEntries, Mount, RangeRead, ReadRange};
use aethereal_library::{BytesPublished, Defaulted, Defaults, Library, PublishBytes};
use aethereal_math::Vec2;
use aethereal_substrate::{Bootstrap, Bootstrapping, Host, Unbuilt};
use aethereal_ui::{
    BoardEvent, BoardReply, BoardSubscribe, DefaultPins, PinLayer, PinName, PinScreen, Screens, UnpinScreen,
};
use core::marker::PhantomData;
use core::mem;
use core::time::Duration;
use prefs::{PrefsWriter, PrefsWriterConfig, SavePrefs, set_aside};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use watch::{ReloadPhase, WatchScope, WatchedDigest, node_digest, watch_scope_for};

/// Maximum journal entries fetched per head-scan page.
const HEAD_SCAN_PAGE_ENTRIES: u32 = 128;

/// Maximum decode budget for journal entries and the `StageSet`, and the least one stage bundle is read within.
const JOURNAL_DECODE_BUDGET_BYTES: usize = 2 * 1024 * 1024;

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

/// Ask context for a ranged read from `Files` while inspecting an opened path.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.viewer_bridge.reading_target")]
pub enum ReadingTarget {
    /// Reading the path as a file: its first [`UTF8_SNIFF_BYTES`] bytes.
    Prefix { job_id: u64 },
    /// Reading the `ichor.asset.bin` manifest header of an opened bundle directory.
    Descriptor { job_id: u64 },
}

/// Ask context for the listing of an opened path that is no file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.viewer_bridge.listing_target")]
pub struct ListingTarget {
    job_id: u64,
}

/// Ask context for `Journal::ReadArtifact` requests (deployed stage loading and Merkle branch digest walks).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.viewer_bridge.reading_artifact")]
pub enum ReadingArtifact {
    /// Reading the [`StageSet`] artifact referenced by [`ACTIVE_STAGES`] (Bloomery ADR-0003).
    StageSet { generation: u64 },
    /// Reading one `.wasm` bundle listed inside [`StageSet`] to decode its `bloomery.stages` section.
    StageBundle { generation: u64, key: FixedStr<64>, module: Ref<Blob> },
    /// Reading the branch head [`Commit`] artifact to find its root [`Tree`].
    DigestCommit { walk_id: u64 },
    /// Reading one [`Tree`] artifact along [`WatchScope::Path`] at `segment_index`.
    DigestTree { walk_id: u64, segment_index: u32 },
}

/// Payload for an initial `OpenFile` Merkle digest walk before finishing target inspection.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.viewer_bridge.initial_digest_inspect")]
struct InitialDigestInspect {
    job: InspectJob,
    mount: Mount,
    path: FilePath,
    kind: ViewerTargetKind,
    inspected: InspectedTarget,
    branch: Symbol,
    revision: Seq,
    commit: Ref<Commit>,
}

/// What [`ViewerBridge`] does once a Merkle [`DigestWalk`] resolves a [`WatchedDigest`].
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.viewer_bridge.digest_walk_goal")]
enum DigestWalkGoal {
    /// Computing the initial watched digest for an in-flight `OpenFile` inspection before finishing it.
    InitialInspect(Box<InitialDigestInspect>),
    /// Checking whether an already-open file or bundle changed at `commit` after a `HeadMoved` event.
    BranchReload { key: OpenFileKey, revision: Seq, commit: Ref<Commit> },
}

impl DigestWalkGoal {
    const fn revision(&self) -> Seq {
        match self {
            Self::InitialInspect(initial) => initial.revision,
            Self::BranchReload { revision, .. } => *revision,
        }
    }
}

/// Active asynchronous Merkle tree walk resolving the [`WatchedDigest`] of one open file or bundle.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.viewer_bridge.digest_walk")]
struct DigestWalk {
    scope: WatchScope,
    goal: DigestWalkGoal,
}

/// Ask context for the wait on `Library` to have published `Code`, before which it refuses a [`PublishBytes`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.viewer_bridge.opening_library")]
pub struct OpeningLibrary;

/// Ask context for `Library::PublishBytes` of one module of the [`StageSet`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.viewer_bridge.publishing_stage_module")]
pub struct PublishingStageModule {
    key: FixedStr<64>,
    module: Ref<Blob>,
}

/// Decoded stages collected for one bundle during an in-flight `StageSet` reload.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.viewer_bridge.loaded_stage_bundle")]
struct LoadedStageBundle {
    key: FixedStr<64>,
    stages: Vec<StageManifest>,
}

/// One `.wasm` module of the [`StageSet`] being loaded, read and not yet published.
#[derive(Debug, Clone, Bound)]
#[kind(name = "bloomery.viewer_bridge.unpublished_stage_module")]
struct UnpublishedStageModule {
    key: FixedStr<64>,
    module: Ref<Blob>,
    wasm: Bytes,
}

/// Where the load of a [`StageSet`] stands. No other set is loaded while one's modules are being published, so an older
/// set's module never becomes a kind's head after a newer one's.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.viewer_bridge.stage_loading")]
enum StageLoading {
    Idle,
    Reading,
    Publishing,
}

/// Asks [`ViewerBridge`] to answer once it has published the [`StageSet`] the journal held at `through`, or given up on
/// it: until then a module of the set may still become its kinds' head.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.viewer_bridge.await_stage_set")]
pub struct AwaitStageSet {
    pub through: Seq,
}

/// The answer to [`AwaitStageSet`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.viewer_bridge.stage_set_settled")]
pub struct StageSetSettled;

/// One [`AwaitStageSet`] not answered yet.
#[derive(Debug, Bound)]
#[kind(name = "bloomery.viewer_bridge.stage_set_waiter")]
struct StageSetWaiter {
    held: Held<StageSetSettled>,
    through: Seq,
}

/// Ask context for `Screens` pin/unpin operations.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.viewer_bridge.probing_pin")]
pub struct ProbingViewerPin {
    pub request_id: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.viewer_bridge.board_op")]
pub enum BoardOp {
    Pin(StageTabId),
    Unpin(StageTabId),
    PinStageTab(StageTabId),
    UnpinStageTab(StageTabId),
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
    tab_id: StageTabId,
    head: HeadRef,
    inspected: InspectedTarget,
    selected: ViewerKind,
    candidates: Vec<ViewerCandidate>,
    target: Option<FileTarget>,
    fault_notice: Option<Str>,
    reload_phase: ReloadPhase,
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

/// Currently active file viewer actor tab in one pane.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.viewer_bridge.active_pane_slot")]
struct ActivePaneSlot {
    pane: PaneId,
    tab_id: StageTabId,
    kind: KindName,
}

/// Currently active standalone Stage tab in one pane.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.viewer_bridge.active_pane_stage_tab")]
struct ActivePaneStageTab {
    pane: PaneId,
    tab_id: StageTabId,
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

/// An [`InspectJob`] being read from `Files`.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.viewer_bridge.inspection")]
struct Inspection {
    job: InspectJob,
    branch: Symbol,
    mount: Mount,
    path: FilePath,
    revision: Seq,
}

/// Where an inspected file or bundle is, paired with the Merkle [`WatchedDigest`] last loaded by its viewer.
///
/// Comparing [`FileTarget::watched_digest`] ignores unrelated commits elsewhere on the same branch while catching any
/// edit to a single file or to any file inside an asset bundle's enclosing directory tree.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.viewer_bridge.file_target")]
struct FileTarget {
    mount: Mount,
    path: FilePath,
    kind: ViewerTargetKind,
    /// Merkle digest of the watched file blob or enclosing bundle directory as of the last load.
    watched_digest: WatchedDigest,
}

/// Lifecycle phase of one per-tab `Screens` file viewer actor.
#[derive(Debug, Clone, Bound)]
#[kind(name = "bloomery.viewer_bridge.warm_slot_phase")]
enum WarmSlotPhase {
    Pinning,
    WaitingAttach { actor_path: ActorPath },
    Ready { actor: ProtocolRef<ViewerActor>, actor_path: ActorPath },
}

/// Currently loaded target inside a per-tab file viewer actor.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.viewer_bridge.loaded_target")]
struct LoadedTarget {
    stage: StageId,
    path: TreePath,
    target: FileTarget,
}

/// Per-tab `Screens` file viewer actor instance keyed by [`StageTabId`] (Bloomery ADR-0003: 1 tab = 1 actor).
#[derive(Debug, Clone, Bound)]
#[kind(name = "bloomery.viewer_bridge.warm_slot")]
struct WarmSlot {
    tab_id: StageTabId,
    pane: PaneId,
    kind: KindName,
    pin_name: PinName,
    phase: WarmSlotPhase,
    active: bool,
    loaded: Option<LoadedTarget>,
    desired: Option<LoadedTarget>,
}

/// Lifecycle phase of one standalone `Screens` Stage tab actor (`type Input = ()`).
#[derive(Debug, Clone, Bound)]
#[kind(name = "bloomery.viewer_bridge.standalone_stage_phase")]
enum StandaloneStagePhase {
    Pinning,
    WaitingAttach {
        actor_path: ActorPath,
    },
    Ready {
        actor: ProtocolRef<StageActor>,
        playback: Option<ProtocolRef<PlaybackStage>>,
        patch_stage: Option<ProtocolRef<PatchStageActor>>,
        inbox_stage: Option<ProtocolRef<InboxStageActor>>,
        actor_path: ActorPath,
    },
}

/// One open deployed Stage tab (`Pong`, `Particle Sandbox`, `Patch`, `Inbox`, etc.) owning its own `Screens` actor instance.
#[derive(Debug, Clone, Bound)]
#[kind(name = "bloomery.viewer_bridge.standalone_stage_record")]
struct StandaloneStageRecord {
    tab_id: StageTabId,
    pane: PaneId,
    project: StageId,
    tab_kind: StageTabKind,
    actor_kind: KindName,
    pin_name: PinName,
    phase: StandaloneStagePhase,
    title: Str,
    summary: Str,
    actions: Vec<StageAction>,
    paused: bool,
    tick: u64,
    active: bool,
    supports_playback: bool,
    fault_notice: Option<Str>,
}

/// Attached viewer actor received from `StageBus` before `BoardReply::Pinned` completed (or vice versa).
#[derive(Debug, Clone, Bound)]
#[kind(name = "bloomery.viewer_bridge.pending_attach")]
struct PendingAttach {
    pin_name: PinName,
    actor: ProtocolRef<ViewerActor>,
    path: ActorPath,
}

/// Attached standalone `StageActor` received from `StageBus` before `BoardReply::Pinned` completed.
#[derive(Debug, Clone, Bound)]
#[kind(name = "bloomery.viewer_bridge.pending_stage_attach")]
struct PendingStageAttach {
    actor: ProtocolRef<StageActor>,
    playback: Option<ProtocolRef<PlaybackStage>>,
    patch_stage: Option<ProtocolRef<PatchStageActor>>,
    inbox_stage: Option<ProtocolRef<InboxStageActor>>,
    path: ActorPath,
}

/// Live state report received from an unbound `StageActor` before `BoardReply::Pinned` matched its `ActorPath`.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.viewer_bridge.pending_stage_report")]
struct PendingStageReport {
    path: ActorPath,
    report: PublishStageState,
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

/// Whether the viewer preferences outlast the run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Bound)]
#[kind(name = "bloomery.viewer_bridge.prefs_file")]
enum PrefsFile {
    /// They are kept in memory alone.
    Unkept,
    /// This child saves each change to their file.
    KeptBy(ActorRef<PrefsWriter>),
}

/// All internal state of [`ViewerBridge`], grouped so generic `ViewerBridge<D>` delegates `Schema`/`Encode`/`Decode`
/// cleanly.
#[derive(Bound)]
#[kind(name = "bloomery.viewer_bridge.state")]
struct ViewerBridgeState {
    prefs_file: PrefsFile,
    registry: ViewerRegistry,
    prefs: ViewerPrefsStore,
    revision: u64,
    active_stage: StageId,
    viewport: ViewportState,
    scanned_seq: Seq,
    scanning_heads: bool,
    initial_head_scan_done: bool,
    /// The entry that last moved each head.
    head_moves: BTreeMap<Symbol, Seq>,
    /// The latest [`Commit`] artifact recorded for each branch head.
    head_commits: BTreeMap<Symbol, Ref<Commit>>,
    moved_heads_in_scan: Vec<Symbol>,
    latest_stage_set: Option<Ref<StageSet>>,
    loaded_stage_set: Option<Ref<StageSet>>,
    stage_set_generation: u64,
    pending_stage_bundles_remaining: u32,
    pending_stage_bundles: Vec<LoadedStageBundle>,
    unpublished_stage_modules: Vec<UnpublishedStageModule>,
    stage_loading: StageLoading,
    stage_set_waiters: Vec<StageSetWaiter>,
    /// The module last published for each bundle, so a set that changes one bundle publishes that one alone.
    published_stage_modules: BTreeMap<FixedStr<64>, Ref<Blob>>,
    deployed_stages: Vec<StageManifest>,
    queued_opens: Vec<InspectJob>,
    next_job_id: u64,
    next_walk_id: u64,
    next_tab_id: StageTabId,
    inspections: BTreeMap<u64, Inspection>,
    digest_walks: BTreeMap<u64, DigestWalk>,
    open_files: Vec<OpenFileRecord>,
    active_files: Vec<ActivePaneFile>,
    active_slots: Vec<ActivePaneSlot>,
    warm_slots: Vec<WarmSlot>,
    stage_tabs: Vec<StandaloneStageRecord>,
    active_stage_tabs: Vec<ActivePaneStageTab>,
    pending_attaches: Vec<PendingAttach>,
    pending_stage_attaches: Vec<PendingStageAttach>,
    pending_stage_reports: Vec<PendingStageReport>,
    cached_patches: BTreeMap<u64, LoadPatch>,
    cached_inbox: Option<LoadInbox>,
    cached_colony_inbox: HumanInbox,
    theme_dark: bool,
}

impl ViewerBridgeState {
    fn alloc_tab_id(&mut self) -> StageTabId {
        let id = self.next_tab_id;
        self.next_tab_id = id.next();
        id
    }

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

    fn get_active_slot(&self, pane: PaneId) -> Option<&ActivePaneSlot> {
        self.active_slots.iter().find(|item| item.pane == pane)
    }

    fn set_active_slot(&mut self, pane: PaneId, tab_id: StageTabId, kind: KindName) {
        if let Some(existing) = self.active_slots.iter_mut().find(|item| item.pane == pane) {
            existing.tab_id = tab_id;
            existing.kind = kind;
        } else {
            self.active_slots.push(ActivePaneSlot { pane, tab_id, kind });
        }
    }

    fn remove_active_slot(&mut self, pane: PaneId) -> Option<StageTabId> {
        let idx = self.active_slots.iter().position(|item| item.pane == pane)?;
        Some(self.active_slots.swap_remove(idx).tab_id)
    }

    fn get_warm_slot(&self, tab_id: StageTabId) -> Option<&WarmSlot> {
        self.warm_slots.iter().find(|slot| slot.tab_id == tab_id)
    }

    fn get_warm_slot_mut(&mut self, tab_id: StageTabId) -> Option<&mut WarmSlot> {
        self.warm_slots.iter_mut().find(|slot| slot.tab_id == tab_id)
    }

    fn remove_warm_slot(&mut self, tab_id: StageTabId) -> Option<WarmSlot> {
        let idx = self.warm_slots.iter().position(|slot| slot.tab_id == tab_id)?;
        Some(self.warm_slots.swap_remove(idx))
    }

    fn get_active_stage_tab(&self, pane: PaneId) -> Option<StageTabId> {
        self.active_stage_tabs.iter().find(|item| item.pane == pane).map(|item| item.tab_id)
    }

    fn set_active_stage_tab(&mut self, pane: PaneId, tab_id: StageTabId) {
        if let Some(existing) = self.active_stage_tabs.iter_mut().find(|item| item.pane == pane) {
            existing.tab_id = tab_id;
        } else {
            self.active_stage_tabs.push(ActivePaneStageTab { pane, tab_id });
        }
    }

    fn remove_active_stage_tab(&mut self, pane: PaneId) -> Option<StageTabId> {
        let idx = self.active_stage_tabs.iter().position(|item| item.pane == pane)?;
        Some(self.active_stage_tabs.swap_remove(idx).tab_id)
    }

    fn get_stage_tab(&self, tab_id: StageTabId) -> Option<&StandaloneStageRecord> {
        self.stage_tabs.iter().find(|item| item.tab_id == tab_id)
    }

    fn get_stage_tab_mut(&mut self, tab_id: StageTabId) -> Option<&mut StandaloneStageRecord> {
        self.stage_tabs.iter_mut().find(|item| item.tab_id == tab_id)
    }

    fn remove_stage_tab(&mut self, tab_id: StageTabId) -> Option<StandaloneStageRecord> {
        let idx = self.stage_tabs.iter().position(|item| item.tab_id == tab_id)?;
        Some(self.stage_tabs.remove(idx))
    }
}

/// Host actor coordinating typed file viewer resolution, warm `Screens` viewer slots, studio-local preferences, and
/// live branch-commit hot-reloads (Bloomery ADR-0004).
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
    /// The preferences kept at `path` and who saves them there; none at no path. A file there that does not read is set
    /// aside, as the next save would write over it, and one that cannot be is left alone: nothing is saved this run.
    fn open_prefs(path: Option<Str>, turn: &mut Beginning<'_, Self>) -> (ViewerPrefsStore, PrefsFile) {
        let Some(path) = path else {
            return (ViewerPrefsStore::new(), PrefsFile::Unkept);
        };
        let file = Path::new(path.as_str());
        let prefs = ViewerPrefsStore::load(file).or_else(|unread| {
            let aside = set_aside(file).map_err(|error| text!("{unread}; and it was not set aside: {error}"))?;
            turn.log(
                Level::Warn,
                format_args!(
                    "viewer preferences at {path} begin anew, as the file does not read: {unread}. It is kept as {}",
                    aside.display()
                ),
            );

            Ok::<_, Str>(ViewerPrefsStore::new())
        });
        let prefs = match prefs {
            Ok(prefs) => prefs,
            Err(why) => {
                let left = format_args!("viewer preferences are not saved in this run, as {path} does not read: {why}");
                turn.log(Level::Error, left);
                return (ViewerPrefsStore::new(), PrefsFile::Unkept);
            }
        };

        match turn.spawn::<PrefsWriter>(&(), PrefsWriterConfig { path }) {
            Ok(writer) => (prefs, PrefsFile::KeptBy(writer)),
            Err(refused) => {
                turn.log(Level::Error, format_args!("viewer preferences are not saved in this run: {refused}"));
                (prefs, PrefsFile::Unkept)
            }
        }
    }

    /// Has the preferences saved as they now are, when a file keeps them.
    fn persist_prefs(&self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let PrefsFile::KeptBy(writer) = self.state.prefs_file else {
            return Ok(());
        };
        let Some(json) = self.state.prefs.to_json_string() else {
            turn.log(Level::Warn, "viewer preferences were not saved: they do not write as JSON");
            return Ok(());
        };
        let json = match turn.put(json) {
            Ok(json) => json,
            Err(refused) => {
                turn.log(Level::Warn, format_args!("viewer preferences were not saved: {refused}"));
                return Ok(());
            }
        };
        turn.to(writer).send(&SavePrefs { json })?;

        Ok(())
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

        let Some((branch, mount, file_path)) = placed(&job) else {
            return self.finish_unresolved(job, turn);
        };
        let revision = self.state.head_moves.get(&branch).copied().unwrap_or(Seq::ZERO);

        let read =
            ReadRange { mount: mount.clone(), path: file_path.clone(), offset: 0, bytes: UTF8_SNIFF_BYTES as u64 };
        let job_id = self.state.next_job_id;
        self.state.next_job_id = self.state.next_job_id.saturating_add(1);
        self.state.inspections.insert(job_id, Inspection { job, branch, mount, path: file_path, revision });
        turn.to(path::<Files>(())).ask(&read, &ReadingTarget::Prefix { job_id })?;
        Ok(())
    }

    fn complete_inspection(
        &mut self,
        inspection: Inspection,
        kind: ViewerTargetKind,
        inspected: InspectedTarget,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        if let Some(&commit) = self.state.head_commits.get(&inspection.branch) {
            let scope = watch_scope_for(&inspection.job.path, kind);
            return self.start_digest_walk(
                commit,
                scope,
                DigestWalkGoal::InitialInspect(Box::new(InitialDigestInspect {
                    job: inspection.job,
                    mount: inspection.mount,
                    path: inspection.path,
                    kind,
                    inspected,
                    branch: inspection.branch,
                    revision: inspection.revision,
                    commit,
                })),
                turn,
            );
        }

        let target = FileTarget {
            mount: inspection.mount,
            path: inspection.path,
            kind,
            watched_digest: WatchedDigest::Unresolved(inspection.revision),
        };
        self.finish_inspect(inspection.job, inspected, Some(target), turn)
    }

    fn start_digest_walk(
        &mut self,
        commit: Ref<Commit>,
        scope: WatchScope,
        goal: DigestWalkGoal,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let walk_id = self.state.next_walk_id;
        self.state.next_walk_id = self.state.next_walk_id.saturating_add(1);
        self.state.digest_walks.insert(walk_id, DigestWalk { scope, goal });
        turn.to(path::<Journal>(()))
            .ask(&ReadArtifact { digest: commit.digest() }, &ReadingArtifact::DigestCommit { walk_id })?;
        Ok(())
    }

    fn schedule_branch_reload(
        &mut self,
        key: &OpenFileKey,
        revision: Seq,
        commit: Ref<Commit>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(entry) = self.state.get_open_file_mut(key) else {
            return Ok(());
        };
        match entry.reload_phase {
            ReloadPhase::Idle => {
                entry.reload_phase = ReloadPhase::Checking { revision, commit };
                let kind = entry.target.as_ref().map_or(ViewerTargetKind::File, |target| target.kind);
                let scope = watch_scope_for(&key.path, kind);
                self.start_digest_walk(
                    commit,
                    scope,
                    DigestWalkGoal::BranchReload { key: key.clone(), revision, commit },
                    turn,
                )
            }
            ReloadPhase::Checking { revision: cur_revision, commit: cur_commit }
            | ReloadPhase::CheckingWithPending { revision: cur_revision, commit: cur_commit, .. } => {
                if cur_commit != commit || cur_revision != revision {
                    entry.reload_phase = ReloadPhase::CheckingWithPending {
                        revision: cur_revision,
                        commit: cur_commit,
                        pending_revision: revision,
                        pending_commit: commit,
                    };
                }
                Ok(())
            }
        }
    }

    fn finish_digest_walk(
        &mut self,
        goal: DigestWalkGoal,
        digest: WatchedDigest,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        match goal {
            DigestWalkGoal::InitialInspect(initial) => {
                let InitialDigestInspect { job, mount, path, kind, inspected, branch, commit, .. } = *initial;
                let key = OpenFileKey { pane: job.pane, stage: job.stage, path: job.path.clone() };
                let target = FileTarget { mount, path, kind, watched_digest: digest };
                self.finish_inspect(job, inspected, Some(target), turn)?;
                if let Some(&latest_commit) = self.state.head_commits.get(&branch) {
                    if latest_commit != commit {
                        let latest_revision = self.state.head_moves.get(&branch).copied().unwrap_or(Seq::ZERO);
                        self.schedule_branch_reload(&key, latest_revision, latest_commit, turn)?;
                    }
                }
                Ok(())
            }
            DigestWalkGoal::BranchReload { key, .. } => {
                let Some(entry) = self.state.get_open_file_mut(&key) else {
                    return Ok(());
                };
                if let ReloadPhase::CheckingWithPending { pending_revision, pending_commit, .. } = entry.reload_phase {
                    entry.reload_phase = ReloadPhase::Checking { revision: pending_revision, commit: pending_commit };
                    let kind = entry.target.as_ref().map_or(ViewerTargetKind::File, |target| target.kind);
                    let scope = watch_scope_for(&key.path, kind);
                    return self.start_digest_walk(
                        pending_commit,
                        scope,
                        DigestWalkGoal::BranchReload { key, revision: pending_revision, commit: pending_commit },
                        turn,
                    );
                }

                entry.reload_phase = ReloadPhase::Idle;
                let unchanged = entry.target.as_ref().is_some_and(|target| target.watched_digest == digest);
                if unchanged {
                    return Ok(());
                }

                let is_actor = matches!(entry.selected, ViewerKind::Actor(_));
                if is_actor {
                    if let Some(ref mut target) = entry.target {
                        target.watched_digest = digest;
                        entry.fault_notice = None;
                        if self.state.get_active_file(key.pane) == Some(&key) {
                            self.activate_pane_target(key.pane, turn)?;
                        }
                        return self.publish_snapshot(turn);
                    }
                }

                let head = entry.head.clone();
                self.begin_inspect(
                    InspectJob { pane: key.pane, stage: key.stage, head, path: key.path, activate: false },
                    turn,
                )
            }
        }
    }

    fn finish_inspect(
        &mut self,
        job: InspectJob,
        inspected: InspectedTarget,
        target: Option<FileTarget>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let key = OpenFileKey { pane: job.pane, stage: job.stage, path: job.path.clone() };
        let resolution = self.state.registry.resolve(&self.state.prefs, job.stage, &job.path, &inspected);
        let prev_entry = self.state.get_open_file(&key).cloned();
        let prev_target = prev_entry.as_ref().and_then(|entry| entry.target.clone());
        let prev_selected = prev_entry.as_ref().map(|entry| entry.selected.clone());
        let prev_tab_id = prev_entry.as_ref().map(|entry| entry.tab_id);
        let prev_reload_phase = prev_entry.as_ref().map_or(ReloadPhase::Idle, |entry| entry.reload_phase);
        let fault_notice = if prev_target == target {
            prev_entry.as_ref().and_then(|entry| entry.fault_notice.clone())
        } else {
            None
        };

        let switched_actor_kind = prev_selected.as_ref().is_some_and(|old| *old != resolution.selected);
        let tab_id = match prev_tab_id {
            Some(existing) if !switched_actor_kind => existing,
            _ => self.state.alloc_tab_id(),
        };

        self.state.upsert_open_file(
            key.clone(),
            OpenFileEntry {
                tab_id,
                head: job.head,
                inspected,
                selected: resolution.selected,
                candidates: resolution.candidates,
                target: target.clone(),
                fault_notice,
                reload_phase: prev_reload_phase,
            },
        );

        if switched_actor_kind {
            if let Some(old_tab_id) = prev_tab_id {
                self.force_unpin_slot(old_tab_id, turn)?;
            }
        }

        let is_active_in_pane = self.state.get_active_file(job.pane) == Some(&key);
        if job.activate {
            self.suspend_active_stage_tab(job.pane, turn)?;
            self.state.set_active_file(job.pane, key);
            self.activate_pane_target(job.pane, turn)?;
        } else if is_active_in_pane && prev_target != target {
            self.activate_pane_target(job.pane, turn)?;
        }

        self.publish_snapshot(turn)
    }

    fn activate_pane_target(&mut self, pane: PaneId, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.suspend_active_stage_tab(pane, turn)?;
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

        let tab_id = entry.tab_id;
        if let Some(prev_slot) = self.state.get_active_slot(pane).cloned() {
            if prev_slot.tab_id != tab_id {
                self.set_slot_active(prev_slot.tab_id, false, turn)?;
            }
        }

        let desired =
            entry.target.map(|target| LoadedTarget { stage: active_key.stage, path: active_key.path.clone(), target });

        self.state.set_active_slot(pane, tab_id, actor_kind.clone());

        if let Some(existing) = self.state.get_warm_slot_mut(tab_id) {
            existing.active = true;
            existing.desired = desired;
            self.sync_warm_slot(tab_id, turn)?;
            return Ok(());
        }

        let pin_name = tab_id.pin_name();
        let initial_phase =
            if let Some(idx) = self.state.pending_attaches.iter().position(|item| item.pin_name == pin_name) {
                let pending = self.state.pending_attaches.swap_remove(idx);
                WarmSlotPhase::Ready { actor: pending.actor, actor_path: pending.path }
            } else {
                WarmSlotPhase::Pinning
            };

        let needs_pin = matches!(initial_phase, WarmSlotPhase::Pinning);
        self.state.warm_slots.push(WarmSlot {
            tab_id,
            pane,
            kind: actor_kind.clone(),
            pin_name: pin_name.clone(),
            phase: initial_phase,
            active: true,
            loaded: None,
            desired,
        });

        if needs_pin {
            let request = PinScreen { name: pin_name, kind: actor_kind, layer: Some(PinLayer::Board), at: None };
            turn.to(path::<Screens<D>>(())).ask(&request, &BoardOp::Pin(tab_id))?;
        } else {
            self.sync_warm_slot(tab_id, turn)?;
        }
        Ok(())
    }

    fn suspend_active_slot(&mut self, pane: PaneId, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if let Some(tab_id) = self.state.remove_active_slot(pane) {
            self.set_slot_active(tab_id, false, turn)?;
        }
        Ok(())
    }

    fn set_slot_active(&mut self, tab_id: StageTabId, active: bool, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if let Some(slot) = self.state.get_warm_slot_mut(tab_id) {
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

    fn sync_warm_slot(&mut self, tab_id: StageTabId, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let viewport = self.state.viewport.as_option();
        let Some(slot) = self.state.get_warm_slot(tab_id) else {
            return Ok(());
        };
        let WarmSlotPhase::Ready { actor, .. } = &slot.phase else {
            return Ok(());
        };
        let actor = *actor;
        let active = slot.active;
        let actor_kind = slot.kind.clone();
        let needs_open = slot.desired.is_some() && slot.desired != slot.loaded;
        let desired = slot.desired.clone();

        turn.to(actor).send(&SetViewerRect { rect: viewport })?;
        turn.to(actor).send(&SetViewerActive { active })?;

        if needs_open {
            if let Some(target) = desired {
                let reason = match &slot.loaded {
                    Some(prev) if prev.stage == target.stage && prev.path == target.path => OpenReason::BranchUpdated,
                    _ => OpenReason::Initial,
                };
                let saved_bytes = match reason {
                    OpenReason::Initial => self
                        .state
                        .prefs
                        .saved_state(target.stage, &target.path, &actor_kind)
                        .and_then(|raw| turn.put(raw).ok()),
                    OpenReason::BranchUpdated => None,
                };
                turn.to(actor).send(&OpenTarget {
                    mount: target.target.mount.clone(),
                    path: target.target.path.clone(),
                    kind: target.target.kind,
                    reason,
                    saved_state: saved_bytes,
                })?;
                if let Some(slot_mut) = self.state.get_warm_slot_mut(tab_id) {
                    slot_mut.loaded = Some(target);
                }
            }
        }
        Ok(())
    }

    fn force_unpin_slot(&mut self, tab_id: StageTabId, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.state.active_slots.retain(|item| item.tab_id != tab_id);
        if let Some(removed) = self.state.remove_warm_slot(tab_id) {
            let unpin = UnpinScreen { name: removed.pin_name };
            turn.to(path::<Screens<D>>(())).ask(&unpin, &BoardOp::Unpin(tab_id))?;
        }
        Ok(())
    }

    fn fallback_slot_to_builtin<S: aethereal_actor::Guard<Self>>(
        &mut self,
        tab_id: StageTabId,
        notice: &Str,
        turn: &mut Turn<'_, Self, S>,
    ) -> Result<(), Fault> {
        self.state.remove_warm_slot(tab_id);
        self.state.active_slots.retain(|item| item.tab_id != tab_id);
        for rec in &mut self.state.open_files {
            if rec.entry.tab_id == tab_id {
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

    fn suspend_active_stage_tab(&mut self, pane: PaneId, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if let Some(tab_id) = self.state.remove_active_stage_tab(pane) {
            self.set_stage_tab_active(tab_id, false, turn)?;
        }
        Ok(())
    }

    fn set_stage_tab_active(
        &mut self,
        tab_id: StageTabId,
        active: bool,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        if let Some(record) = self.state.get_stage_tab_mut(tab_id) {
            let changed = record.active != active;
            record.active = active;
            if changed {
                if let StandaloneStagePhase::Ready { actor, .. } = &record.phase {
                    turn.to(*actor).send(&StageControl::SetActive(active))?;
                }
            }
        }
        Ok(())
    }

    fn open_standalone_stage(
        &mut self,
        pane: PaneId,
        project: StageId,
        actor_kind: KindName,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(manifest) = self
            .state
            .deployed_stages
            .iter()
            .find(|stage| stage.actor_kind == actor_kind && stage.is_standalone())
            .cloned()
        else {
            return Ok(());
        };

        self.suspend_active_slot(pane, turn)?;
        self.suspend_active_stage_tab(pane, turn)?;

        let tab_id = self.state.alloc_tab_id();
        let pin_name = tab_id.pin_name();
        self.state.stage_tabs.push(StandaloneStageRecord {
            tab_id,
            pane,
            project,
            tab_kind: StageTabKind::Standalone,
            actor_kind: actor_kind.clone(),
            pin_name: pin_name.clone(),
            phase: StandaloneStagePhase::Pinning,
            title: manifest.label,
            summary: Str::empty(),
            actions: Vec::new(),
            paused: false,
            tick: 0,
            active: true,
            supports_playback: manifest.supports_playback,
            fault_notice: None,
        });
        self.state.set_active_stage_tab(pane, tab_id);

        let request = PinScreen { name: pin_name, kind: actor_kind, layer: Some(PinLayer::Board), at: None };
        turn.to(path::<Screens<D>>(())).ask(&request, &BoardOp::PinStageTab(tab_id))?;
        self.publish_snapshot(turn)
    }

    fn open_typed_stage_tab(
        &mut self,
        pane: PaneId,
        project: StageId,
        tab_kind: StageTabKind,
        input_key: aethereal_data::KindKey,
        title_override: Option<Str>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        if let Some(existing_id) = self
            .state
            .stage_tabs
            .iter()
            .find(|tab| tab.pane == pane && tab.project == project && tab.tab_kind == tab_kind)
            .map(|tab| tab.tab_id)
        {
            self.select_standalone_stage_tab(pane, existing_id, turn)?;
            self.hydrate_stage_tab(existing_id, turn)?;
            return Ok(());
        }

        let Some(manifest) =
            self.state.deployed_stages.iter().find(|stage| stage.input.blob_kind_key() == Some(input_key)).cloned()
        else {
            return Ok(());
        };

        self.suspend_active_slot(pane, turn)?;
        self.suspend_active_stage_tab(pane, turn)?;

        let tab_id = self.state.alloc_tab_id();
        let pin_name = tab_id.pin_name();
        let title = title_override.unwrap_or(manifest.label);
        self.state.stage_tabs.push(StandaloneStageRecord {
            tab_id,
            pane,
            project,
            tab_kind,
            actor_kind: manifest.actor_kind.clone(),
            pin_name: pin_name.clone(),
            phase: StandaloneStagePhase::Pinning,
            title,
            summary: Str::empty(),
            actions: Vec::new(),
            paused: false,
            tick: 0,
            active: true,
            supports_playback: manifest.supports_playback,
            fault_notice: None,
        });
        self.state.set_active_stage_tab(pane, tab_id);

        let request = PinScreen { name: pin_name, kind: manifest.actor_kind, layer: Some(PinLayer::Board), at: None };
        turn.to(path::<Screens<D>>(())).ask(&request, &BoardOp::PinStageTab(tab_id))?;
        self.publish_snapshot(turn)
    }

    fn open_patch_stage(
        &mut self,
        pane: PaneId,
        project: StageId,
        patch_id: u64,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let title = self
            .state
            .cached_patches
            .get(&patch_id)
            .map(|payload| payload.patch.summary.clone())
            .filter(|s| !s.is_empty())
            .or_else(|| Some(aethereal_data::text!("Patch #{patch_id}")));
        self.open_typed_stage_tab(pane, project, StageTabKind::Patch(patch_id), <Patch as Kind>::KEY, title, turn)
    }

    fn open_inbox_stage(&mut self, pane: PaneId, project: StageId, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.open_typed_stage_tab(
            pane,
            project,
            StageTabKind::Inbox,
            <HumanInbox as Kind>::KEY,
            Some(Str::from_static("Inbox")),
            turn,
        )
    }

    fn move_stage_tab(&mut self, tab_id: StageTabId, project: StageId, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Some((pane, prev_project)) = self.state.get_stage_tab_mut(tab_id).map(|record| {
            let prev = record.project;
            record.project = project;
            (record.pane, prev)
        }) else {
            return Ok(());
        };
        if prev_project != project
            && self.state.get_active_stage_tab(pane) == Some(tab_id)
            && project != self.state.active_stage
        {
            self.suspend_active_stage_tab(pane, turn)?;
            if let Some(next_tab) = self
                .state
                .stage_tabs
                .iter()
                .rev()
                .find(|rec| rec.pane == pane && rec.project == self.state.active_stage)
                .map(|rec| rec.tab_id)
            {
                self.state.set_active_stage_tab(pane, next_tab);
                self.set_stage_tab_active(next_tab, true, turn)?;
            }
        }
        self.publish_snapshot(turn)?;
        Ok(())
    }

    fn close_project_stage_tabs(
        &mut self,
        pane: PaneId,
        project: StageId,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let to_close: Vec<StageTabId> = self
            .state
            .stage_tabs
            .iter()
            .filter(|rec| rec.pane == pane && rec.project == project)
            .map(|rec| rec.tab_id)
            .collect();
        for tab_id in to_close {
            self.close_standalone_stage_tab(pane, tab_id, turn)?;
        }
        Ok(())
    }

    fn effective_load_inbox(&self) -> LoadInbox {
        let mut entries = self.state.cached_colony_inbox.entries.clone();
        if let Some(stage_inbox) = self.state.cached_inbox.as_ref() {
            for entry in &stage_inbox.inbox.entries {
                let already_present = entry.attachments.first().is_some_and(|link| {
                    entries.iter().any(|existing| existing.attachments.iter().any(|att| att.blob == link.blob))
                });
                if !already_present {
                    entries.push(entry.clone());
                }
            }
        }
        LoadInbox { inbox: HumanInbox { entries } }
    }

    fn hydrate_stage_tab(&self, tab_id: StageTabId, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Some(record) = self.state.get_stage_tab(tab_id) else {
            return Ok(());
        };
        let StandaloneStagePhase::Ready { patch_stage, inbox_stage, .. } = &record.phase else {
            return Ok(());
        };
        match record.tab_kind {
            StageTabKind::Patch(patch_id) => {
                if let (Some(actor), Some(payload)) = (patch_stage, self.state.cached_patches.get(&patch_id)) {
                    turn.to(*actor).send(&SubscribePatchActions)?;
                    turn.to(*actor).send(payload)?;
                }
            }
            StageTabKind::Inbox => {
                if let Some(actor) = inbox_stage {
                    let payload = self.effective_load_inbox();
                    turn.to(*actor).send(&SubscribeInboxActions)?;
                    turn.to(*actor).send(&payload)?;
                }
            }
            StageTabKind::Standalone => {}
        }
        Ok(())
    }

    fn select_standalone_stage_tab(
        &mut self,
        pane: PaneId,
        tab_id: StageTabId,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        if self.state.get_stage_tab(tab_id).is_none() {
            return Ok(());
        }
        self.suspend_active_slot(pane, turn)?;
        if let Some(prev) = self.state.get_active_stage_tab(pane) {
            if prev != tab_id {
                self.set_stage_tab_active(prev, false, turn)?;
            }
        }
        self.state.set_active_stage_tab(pane, tab_id);
        self.set_stage_tab_active(tab_id, true, turn)?;
        self.publish_snapshot(turn)
    }

    fn close_standalone_stage_tab(
        &mut self,
        pane: PaneId,
        tab_id: StageTabId,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        if self.state.get_active_stage_tab(pane) == Some(tab_id) {
            self.state.remove_active_stage_tab(pane);
        }
        if let Some(removed) = self.state.remove_stage_tab(tab_id) {
            let unpin = UnpinScreen { name: removed.pin_name };
            turn.to(path::<Screens<D>>(())).ask(&unpin, &BoardOp::UnpinStageTab(tab_id))?;
            self.publish_snapshot(turn)?;
        }
        Ok(())
    }

    fn control_standalone_stage_tab(
        &mut self,
        tab_id: StageTabId,
        control: StageControl,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(record) = self.state.get_stage_tab_mut(tab_id) else {
            return Ok(());
        };
        if let StandaloneStagePhase::Ready { actor, .. } = &record.phase {
            turn.to(*actor).send(&control)?;
        }
        self.publish_snapshot(turn)
    }

    fn playback_standalone_stage_tab(
        &mut self,
        tab_id: StageTabId,
        playback: StagePlayback,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(record) = self.state.get_stage_tab_mut(tab_id) else {
            return Ok(());
        };
        if !record.supports_playback {
            return Ok(());
        }
        if let StagePlayback::SetPaused(paused) = playback {
            record.paused = paused;
        }
        if let StandaloneStagePhase::Ready { playback: Some(target), .. } = &record.phase {
            turn.to(*target).send(&playback)?;
        }
        self.publish_snapshot(turn)
    }

    fn apply_stage_report_to_record(record: &mut StandaloneStageRecord, report: &PublishStageState) {
        if !report.title.as_str().trim().is_empty() {
            record.title = report.title.clone();
        }
        record.summary = report.summary.clone();
        record.actions = report.actions.clone();
        record.paused = report.paused;
        record.tick = report.tick;
    }

    fn handle_standalone_stage_attached(
        &mut self,
        actor: ProtocolRef<StageActor>,
        playback: Option<ProtocolRef<PlaybackStage>>,
        patch_stage: Option<ProtocolRef<PatchStageActor>>,
        inbox_stage: Option<ProtocolRef<InboxStageActor>>,
        actor_path: ActorPath,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let matching_tab = self.state.stage_tabs.iter().find_map(|rec| match &rec.phase {
            StandaloneStagePhase::WaitingAttach { actor_path: expected }
            | StandaloneStagePhase::Ready { actor_path: expected, .. }
                if expected == &actor_path =>
            {
                Some(rec.tab_id)
            }
            _ => None,
        });

        if let Some(tab_id) = matching_tab {
            let mut active_now = false;
            let mut paused_now = false;
            let pending_report = self
                .state
                .pending_stage_reports
                .iter()
                .position(|item| item.path == actor_path)
                .map(|idx| self.state.pending_stage_reports.swap_remove(idx).report);
            if let Some(record) = self.state.get_stage_tab_mut(tab_id) {
                record.phase = StandaloneStagePhase::Ready { actor, playback, patch_stage, inbox_stage, actor_path };
                record.supports_playback = playback.is_some();
                active_now = record.active;
                paused_now = record.paused;
                if let Some(report) = pending_report {
                    Self::apply_stage_report_to_record(record, &report);
                }
            }
            turn.to(actor).send(&StageControl::SetThemeDark(self.state.theme_dark))?;
            turn.to(actor).send(&StageControl::SetActive(active_now))?;
            if paused_now {
                if let Some(target) = playback {
                    turn.to(target).send(&StagePlayback::SetPaused(true))?;
                }
            }
            self.hydrate_stage_tab(tab_id, turn)?;
            self.publish_snapshot(turn)?;
        } else {
            self.state.pending_stage_attaches.retain(|item| item.path != actor_path);
            self.state.pending_stage_attaches.push(PendingStageAttach {
                actor,
                playback,
                patch_stage,
                inbox_stage,
                path: actor_path,
            });
        }
        Ok(())
    }

    fn handle_standalone_stage_reported(
        &mut self,
        actor_path: ActorPath,
        report: PublishStageState,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let matching_tab = self.state.stage_tabs.iter().find_map(|rec| match &rec.phase {
            StandaloneStagePhase::WaitingAttach { actor_path: expected }
            | StandaloneStagePhase::Ready { actor_path: expected, .. }
                if expected == &actor_path =>
            {
                Some(rec.tab_id)
            }
            _ => None,
        });

        if let Some(tab_id) = matching_tab {
            if let Some(record) = self.state.get_stage_tab_mut(tab_id) {
                Self::apply_stage_report_to_record(record, &report);
            }
            self.publish_snapshot(turn)?;
        } else {
            self.state.pending_stage_reports.retain(|item| item.path != actor_path);
            self.state.pending_stage_reports.push(PendingStageReport { path: actor_path, report });
        }
        Ok(())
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
                let prev = self.state.get_open_file(&key).map(|entry| (entry.tab_id, entry.selected.clone()));
                self.state.prefs.set_file_choice(stage, path, viewer.clone());
                self.persist_prefs(turn)?;

                let switched = prev.as_ref().is_some_and(|(_, old)| *old != viewer);
                let new_tab_id = if switched {
                    Some(self.state.alloc_tab_id())
                } else {
                    None
                };

                if let Some(entry) = self.state.get_open_file_mut(&key) {
                    if let Some(fresh_id) = new_tab_id {
                        entry.tab_id = fresh_id;
                    }
                    entry.selected = viewer;
                    entry.fault_notice = None;
                }
                if switched {
                    if let Some((old_tab_id, ViewerKind::Actor(_))) = prev {
                        self.force_unpin_slot(old_tab_id, turn)?;
                    }
                }
                if self.state.get_active_file(pane) == Some(&key) {
                    self.activate_pane_target(pane, turn)?;
                }
                self.publish_snapshot(turn)?;
            }
            StageViewerAction::SetDefault { scope, matcher, viewer } => {
                self.state.prefs.set_default(scope, matcher, viewer);
                self.persist_prefs(turn)?;
                self.publish_snapshot(turn)?;
            }
            StageViewerAction::ClearDefault { scope, matcher } => {
                if self.state.prefs.clear_default(scope, &matcher) {
                    self.persist_prefs(turn)?;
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
                    self.force_unpin_slot(entry.tab_id, turn)?;
                }
                self.publish_snapshot(turn)?;
            }
            StageViewerAction::DeactivatePane { pane } => {
                self.suspend_active_slot(pane, turn)?;
                self.suspend_active_stage_tab(pane, turn)?;
                self.publish_snapshot(turn)?;
            }
            StageViewerAction::OpenStage { pane, project, actor_kind } => {
                self.open_standalone_stage(pane, project, actor_kind, turn)?;
            }
            StageViewerAction::OpenPatchStage { pane, project, patch_id } => {
                self.open_patch_stage(pane, project, patch_id, turn)?;
            }
            StageViewerAction::OpenInboxStage { pane, project } => {
                self.open_inbox_stage(pane, project, turn)?;
            }
            StageViewerAction::MoveStageTab { tab_id, project } => {
                self.move_stage_tab(tab_id, project, turn)?;
            }
            StageViewerAction::CloseProjectStageTabs { pane, project } => {
                self.close_project_stage_tabs(pane, project, turn)?;
            }
            StageViewerAction::SelectStageTab { pane, tab_id } => {
                self.select_standalone_stage_tab(pane, tab_id, turn)?;
            }
            StageViewerAction::CloseStageTab { pane, tab_id } => {
                self.close_standalone_stage_tab(pane, tab_id, turn)?;
            }
            StageViewerAction::ControlStageTab { pane: _, tab_id, control } => {
                self.control_standalone_stage_tab(tab_id, control, turn)?;
            }
            StageViewerAction::PlaybackStageTab { pane: _, tab_id, playback } => {
                self.playback_standalone_stage_tab(tab_id, playback, turn)?;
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
        let target_actor = self.state.get_active_slot(pane).cloned().and_then(|active_slot| {
            let spec = self.state.registry.find_visible(self.state.active_stage, &active_slot.kind)?;
            if !spec.supports_probe_pin {
                return None;
            }
            let slot = self.state.get_warm_slot(active_slot.tab_id)?;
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
        let tabs_to_unpin: Vec<StageTabId> = self
            .state
            .warm_slots
            .iter()
            .filter_map(|slot| {
                let owner_stage = slot.loaded.as_ref().or(slot.desired.as_ref()).map(|target| target.stage);
                (owner_stage != Some(next_stage)).then_some(slot.tab_id)
            })
            .collect();
        for tab_id in tabs_to_unpin {
            self.force_unpin_slot(tab_id, turn)?;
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
        let matching_tab = self.state.warm_slots.iter().find(|slot| slot.pin_name == pin_name).map(|slot| slot.tab_id);
        if let Some(tab_id) = matching_tab {
            if let Some(slot) = self.state.get_warm_slot_mut(tab_id) {
                slot.phase = WarmSlotPhase::Ready { actor, actor_path };
            }
            self.sync_warm_slot(tab_id, turn)?;
            self.publish_snapshot(turn)?;
        } else {
            self.state.pending_attaches.retain(|item| item.pin_name != pin_name);
            self.state.pending_attaches.push(PendingAttach { pin_name, actor, path: actor_path });
        }
        Ok(())
    }

    fn handle_save_state(
        &mut self,
        actor_path: &ActorPath,
        save: &SaveViewerState,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let raw_bytes = turn.read(&save.state);
        if raw_bytes.len() > MAX_VIEWER_STATE_BYTES {
            return Ok(());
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
                Some((stage, slot.kind.clone()))
            } else {
                None
            }
        });
        let Some((stage, actor_kind)) = owner else {
            return Ok(());
        };
        let Ok(saved_path) = TreePath::parse(save.path.as_str()) else {
            return Ok(());
        };
        if self.state.prefs.put_saved_state(stage, saved_path, actor_kind, raw_bytes) {
            self.persist_prefs(turn)?;
        }

        Ok(())
    }

    fn build_snapshot(&self) -> StageViewerSnapshot {
        let active_stage_tab = self.state.get_active_stage_tab(PaneId::PRIMARY);
        let open_stages = self
            .state
            .stage_tabs
            .iter()
            .map(|rec| OpenStageTab {
                tab_id: rec.tab_id,
                pane: rec.pane,
                project: rec.project,
                tab_kind: rec.tab_kind,
                actor_kind: rec.actor_kind.clone(),
                pin_name: rec.pin_name.clone(),
                title: rec.title.clone(),
                summary: rec.summary.clone(),
                actions: rec.actions.clone(),
                paused: rec.paused,
                tick: rec.tick,
                active: rec.active,
                supports_playback: rec.supports_playback,
                fault_notice: rec.fault_notice.clone(),
            })
            .collect();

        let active_slot = self.state.get_active_slot(PaneId::PRIMARY).and_then(|active| {
            let slot = self.state.get_warm_slot(active.tab_id)?;
            let active_key = self.state.get_active_file(PaneId::PRIMARY)?;
            let supports_probe_pin = self
                .state
                .registry
                .find_visible(active_key.stage, &active.kind)
                .is_some_and(|spec| spec.supports_probe_pin);
            Some(ViewerActiveSlot {
                tab_id: active.tab_id,
                slot: ViewerSlotKey::new(active.pane, active.kind.clone()),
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

        let mut known_kinds: BTreeSet<KindName> = aethereal_ichor_asset::KNOWN_KIND_NAMES.iter().cloned().collect();
        for stage in &self.state.deployed_stages {
            if let StageInputKind::BlobKind(name) = &stage.input {
                known_kinds.insert(name.clone());
            }
        }

        StageViewerSnapshot {
            revision: self.state.revision,
            stages: self.state.deployed_stages.clone(),
            open_stages,
            active_stage_tab,
            registered: self.state.registry.specs(),
            known_kinds: known_kinds.into_iter().collect(),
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

    /// Finishes `job` with nothing found at its path, routed by its name alone.
    fn finish_unresolved(&mut self, job: InspectJob, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let inspected = fallback_inspected_for_path(&job.path);
        self.finish_inspect(job, inspected, None, turn)
    }

    /// Loads the [`StageSet`] last deployed, unless it is loaded, or another's modules are being published: it is then
    /// loaded once they are.
    fn maybe_load_stage_set(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if self.state.stage_loading == StageLoading::Publishing {
            return Ok(());
        }
        let Some(target) = self.state.latest_stage_set else {
            return Ok(());
        };
        if self.state.loaded_stage_set == Some(target) {
            return Ok(());
        }
        self.state.loaded_stage_set = Some(target);
        self.state.stage_loading = StageLoading::Reading;
        self.state.stage_set_generation = self.state.stage_set_generation.saturating_add(1);
        let generation = self.state.stage_set_generation;
        self.state.pending_stage_bundles_remaining = 0;
        self.state.pending_stage_bundles.clear();
        self.state.unpublished_stage_modules.clear();
        turn.to(path::<Journal>(()))
            .ask(&ReadArtifact { digest: target.digest() }, &ReadingArtifact::StageSet { generation })?;
        Ok(())
    }

    /// Keeps the module `payload` of the bundle `key` holds, with the stages it declares, to be published once every
    /// bundle of the set is read. One already published for the bundle is not published again.
    fn keep_stage_bundle(&mut self, key: FixedStr<64>, module: Ref<Blob>, payload: &Bytes, turn: &mut Turn<'_, Self>) {
        let bytes = turn.read(payload);
        let mut budget = Budget::new(bytes.len().saturating_mul(4).max(JOURNAL_DECODE_BUDGET_BYTES));
        let wasm = match from_bytes::<Blob>(bytes, &mut budget) {
            Ok(Blob(raw)) => raw,
            Err(_) => bytes.to_vec(),
        };
        let Ok(manifest) = read_stage_manifest(&wasm) else {
            return;
        };
        self.state.pending_stage_bundles.push(LoadedStageBundle { key, stages: manifest.stages });

        if self.state.published_stage_modules.get(&key) == Some(&module) {
            return;
        }
        match turn.put(wasm) {
            Ok(wasm) => self.state.unpublished_stage_modules.push(UnpublishedStageModule { key, module, wasm }),
            Err(refused) => {
                turn.log(Level::Warn, format_args!("stage bundle `{key}` was not published: {refused:?}"));
            }
        }
    }

    /// Every bundle of the set is read: publishes the modules not yet published, or finishes at once when there are none.
    ///
    /// `Library` refuses a publish while it is still publishing `Code` as the program starts, which a journal that
    /// already holds a set can outrun. It holds [`Defaults`] until then, so asking for none is answered once it is open.
    fn publish_stage_set(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if self.state.unpublished_stage_modules.is_empty() {
            self.finish_stage_set_load(turn)?;
            return self.settle_stage_set(turn);
        }
        self.state.unpublished_stage_modules.sort_by_key(|unpublished| unpublished.key);
        self.state.stage_loading = StageLoading::Publishing;
        turn.to(path::<Library>(())).ask(&Defaults { modules: Vec::new() }, &OpeningLibrary)?;
        Ok(())
    }

    /// Publishes the next module, or finishes the load once none is left.
    ///
    /// Each is a group of its own, so one `Library` refuses, as a stage built against an older engine, keeps no other
    /// from its code. The last by key goes first, so of two bundles that make one kind the first by key is its head, as
    /// it is the one [`Self::finish_stage_set_load`] offers.
    fn publish_next_stage_module(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Some(UnpublishedStageModule { key, module, wasm }) = self.state.unpublished_stage_modules.pop() else {
            self.finish_stage_set_load(turn)?;
            self.maybe_load_stage_set(turn)?;
            return self.settle_stage_set(turn);
        };
        let publish = PublishBytes { modules: vec![wasm] };
        turn.to(path::<Library>(())).ask(&publish, &PublishingStageModule { key, module })?;
        Ok(())
    }

    /// Answers each [`AwaitStageSet`] once the journal is scanned and no set is loading. One that asked for an entry the
    /// scan has not reached is answered all the same: the scan goes on by itself while it can.
    fn settle_stage_set(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let is_loading = self.state.stage_loading != StageLoading::Idle;
        if self.state.scanning_heads || is_loading {
            return Ok(());
        }
        for waiter in mem::take(&mut self.state.stage_set_waiters) {
            turn.answer(waiter.held, &StageSetSettled)?;
        }

        Ok(())
    }

    fn finish_stage_set_load(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.state.stage_loading = StageLoading::Idle;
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

#[actor(depends(Journal, Files, Library, StageBus, Colony, Screens<D>), spawns(PrefsWriter))]
impl<D: DefaultPins> ViewerBridge<D> {
    fn begin(config: ViewerBridgeConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        let (prefs, prefs_file) = Self::open_prefs(config.prefs_path, turn);
        let mut registry = ViewerRegistry::new();
        registry.register_all(config.initial_specs);

        turn.to(path::<StageBus>(())).send(&SubscribeViewerBridge)?;
        turn.to(path::<Colony>(())).send(&SubscribeColony)?;
        turn.to(path::<Screens<D>>(())).send(&BoardSubscribe)?;
        turn.to(path::<Journal>(())).send(&Listen)?;
        turn.to(path::<Journal>(()))
            .ask(&ReadEntries { since: Seq::ZERO, limit: HEAD_SCAN_PAGE_ENTRIES }, &ScanningHeads)?;

        let bridge = Self {
            state: ViewerBridgeState {
                prefs_file,
                registry,
                prefs,
                revision: 1,
                active_stage: StageId::Void,
                viewport: ViewportState::Unlaid,
                scanned_seq: Seq::ZERO,
                scanning_heads: true,
                initial_head_scan_done: false,
                head_moves: BTreeMap::new(),
                head_commits: BTreeMap::new(),
                moved_heads_in_scan: Vec::new(),
                latest_stage_set: None,
                loaded_stage_set: None,
                stage_set_generation: 0,
                pending_stage_bundles_remaining: 0,
                pending_stage_bundles: Vec::new(),
                unpublished_stage_modules: Vec::new(),
                stage_loading: StageLoading::Idle,
                stage_set_waiters: Vec::new(),
                published_stage_modules: BTreeMap::new(),
                deployed_stages: Vec::new(),
                queued_opens: Vec::new(),
                next_job_id: 1,
                next_walk_id: 1,
                next_tab_id: StageTabId::FIRST,
                inspections: BTreeMap::new(),
                digest_walks: BTreeMap::new(),
                open_files: Vec::new(),
                active_files: Vec::new(),
                active_slots: Vec::new(),
                warm_slots: Vec::new(),
                stage_tabs: Vec::new(),
                active_stage_tabs: Vec::new(),
                pending_attaches: Vec::new(),
                pending_stage_attaches: Vec::new(),
                pending_stage_reports: Vec::new(),
                cached_patches: BTreeMap::new(),
                cached_inbox: None,
                cached_colony_inbox: HumanInbox::default(),
                theme_dark: true,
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
            StageViewerEvent::StageAttached { actor, playback, patch_stage, inbox_stage, path } => {
                self.handle_standalone_stage_attached(actor, playback, patch_stage, inbox_stage, path, turn)
            }
            StageViewerEvent::StageStateReported { path, report } => {
                self.handle_standalone_stage_reported(path, report, turn)
            }
            StageViewerEvent::StageDetached { path } => {
                self.state.pending_stage_attaches.retain(|item| item.path != path);
                self.state.pending_stage_reports.retain(|item| item.path != path);
                Ok(())
            }
            StageViewerEvent::SaveState { actor_path, state } => {
                self.handle_save_state(&actor_path, &state, turn)?;
                Ok(())
            }
            StageViewerEvent::Offered { specs, .. } => {
                self.state.registry.register_all(specs);
                self.publish_snapshot(turn)
            }
            StageViewerEvent::ViewportChanged(rect) => {
                self.state.viewport = ViewportState::from_option(rect);
                let active_tabs: Vec<StageTabId> = self.state.active_slots.iter().map(|item| item.tab_id).collect();
                for tab_id in active_tabs {
                    if let Some(slot) = self.state.get_warm_slot(tab_id) {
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
            StageViewerEvent::HydratePatch { patch_id, payload } => {
                self.state.cached_patches.insert(patch_id, *payload);
                let matching: Vec<StageTabId> = self
                    .state
                    .stage_tabs
                    .iter()
                    .filter(|tab| tab.tab_kind == StageTabKind::Patch(patch_id))
                    .map(|tab| tab.tab_id)
                    .collect();
                for tab_id in matching {
                    self.hydrate_stage_tab(tab_id, turn)?;
                }
                Ok(())
            }
            StageViewerEvent::HydrateInbox { payload } => {
                self.state.cached_inbox = Some(payload);
                let matching: Vec<StageTabId> = self
                    .state
                    .stage_tabs
                    .iter()
                    .filter(|tab| tab.tab_kind == StageTabKind::Inbox)
                    .map(|tab| tab.tab_id)
                    .collect();
                for tab_id in matching {
                    self.hydrate_stage_tab(tab_id, turn)?;
                }
                Ok(())
            }
            StageViewerEvent::ThemeChanged(dark) => {
                self.state.theme_dark = dark;
                Ok(())
            }
        }
    }

    /// Projects live [`ColonySnapshot`] human inbox entries directly into any open `InboxStage` tab.
    #[tell]
    fn on_colony_snapshot(&mut self, snapshot: ColonySnapshot, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.state.cached_colony_inbox = snapshot.inbox;
        let matching: Vec<StageTabId> = self
            .state
            .stage_tabs
            .iter()
            .filter(|tab| tab.tab_kind == StageTabKind::Inbox)
            .map(|tab| tab.tab_id)
            .collect();
        for tab_id in matching {
            self.hydrate_stage_tab(tab_id, turn)?;
        }
        Ok(())
    }

    /// Ignores direct `/` tool invocation replies broadcast to [`Colony`] subscribers (consumed by `Desk`).
    #[tell]
    #[allow(clippy::unnecessary_wraps, reason = "actor tell handler returns Result")]
    fn on_colony_tool_result(&mut self, _: ColonyToolResult) -> Result<(), Fault> {
        Ok(())
    }

    /// Routes typed [`PatchAction`] emissions from a live deployed `PatchStage` to host merge/dismiss/chat/Sabi handlers.
    #[tell]
    #[allow(clippy::unused_self, reason = "actor tell handler takes &mut self")]
    fn on_patch_action(&mut self, action: PatchAction, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        match action {
            PatchAction::Apply(apply) => {
                let raw_id = apply.patch_id.raw();
                turn.to(path::<StageBus>(())).send(&StageBusCommand::CompletePatch(raw_id))?;
                turn.to(path::<Colony>(())).send(&ColonyAction::ResolvePatch { patch_id: apply.patch_id })?;
                self.state.cached_patches.remove(&raw_id);
                let tabs: Vec<(PaneId, StageTabId)> = self
                    .state
                    .stage_tabs
                    .iter()
                    .filter(|tab| tab.tab_kind == StageTabKind::Patch(raw_id))
                    .map(|tab| (tab.pane, tab.tab_id))
                    .collect();
                for (pane, tab_id) in tabs {
                    self.close_standalone_stage_tab(pane, tab_id, turn)?;
                }
            }
            PatchAction::Dismiss(dismiss) => {
                let raw_id = dismiss.patch_id.raw();
                turn.to(path::<StageBus>(())).send(&StageBusCommand::DiscardPatch(raw_id))?;
                turn.to(path::<Colony>(())).send(&ColonyAction::ResolvePatch { patch_id: dismiss.patch_id })?;
                self.state.cached_patches.remove(&raw_id);
                let tabs: Vec<(PaneId, StageTabId)> = self
                    .state
                    .stage_tabs
                    .iter()
                    .filter(|tab| tab.tab_kind == StageTabKind::Patch(raw_id))
                    .map(|tab| (tab.pane, tab.tab_id))
                    .collect();
                for (pane, tab_id) in tabs {
                    self.close_standalone_stage_tab(pane, tab_id, turn)?;
                }
            }
            PatchAction::OpenChat(open_chat) => {
                turn.to(path::<StageBus>(())).send(&StageBusCommand::ColonyDirective(
                    ColonyDeskDirective::FocusAgentChat {
                        agent_id: open_chat.agent,
                        from_label: Str::from_static("Patch"),
                    },
                ))?;
            }
            PatchAction::RecordAttentionVerdict(verdict) => {
                turn.to(path::<StageBus>(())).send(&StageBusCommand::RecordAttentionVerdict {
                    patch_id: verdict.patch_id.raw(),
                    frame_id: verdict.frame_id,
                    fingerprint: verdict.fingerprint,
                    verdict: verdict.verdict,
                })?;
            }
        }
        Ok(())
    }

    /// Routes typed [`InboxAction`] emissions from a live deployed `InboxStage` to `PatchStage`, `Desk`, or `Colony`.
    #[tell]
    fn on_inbox_action(&mut self, action: InboxAction, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        match action {
            InboxAction::OpenEntry(open) => {
                if open.kind == InboxEntryKind::Patch {
                    let matched_patch_id = open
                        .primary_link
                        .as_ref()
                        .and_then(|link| {
                            self.state
                                .cached_patches
                                .iter()
                                .find(|(_, payload)| payload.patch.diff_blob == link.blob)
                                .map(|(id, _)| *id)
                        })
                        .or_else(|| self.state.cached_patches.keys().next().copied());
                    if let Some(patch_id) = matched_patch_id {
                        let project = self.state.active_stage;
                        self.open_patch_stage(PaneId::PRIMARY, project, patch_id, turn)?;
                    }
                } else if open.kind == InboxEntryKind::CompileError {
                    if !is_human_actor_path(&open.sender) {
                        turn.to(path::<StageBus>(())).send(&StageBusCommand::ColonyDirective(
                            ColonyDeskDirective::FocusActorCode { path: open.sender },
                        ))?;
                    }
                } else if !is_human_actor_path(&open.sender) {
                    turn.to(path::<StageBus>(())).send(&StageBusCommand::ColonyDirective(
                        ColonyDeskDirective::FocusActorChat {
                            path: open.sender,
                            from_label: Str::from_static("Inbox"),
                        },
                    ))?;
                }
            }
            InboxAction::ResolveEntry(resolve) => {
                turn.to(path::<Colony>(())).send(&ColonyAction::ResolveInboxEntry { entry_id: resolve.entry_id })?;
            }
            InboxAction::OpenHumanCode(_) => {
                turn.to(path::<StageBus>(()))
                    .send(&StageBusCommand::ColonyDirective(ColonyDeskDirective::OpenHumanCode))?;
            }
        }
        Ok(())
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
        turn: &mut Turn<'_, Self, ActorRef<Screens<D>>>,
    ) -> Result<(), Fault> {
        if let BoardEvent::ScreenEnded { name, faulted, .. } = event {
            if let Some(tab_id) = self.state.warm_slots.iter().find(|slot| slot.pin_name == name).map(|s| s.tab_id) {
                if faulted {
                    self.fallback_slot_to_builtin(
                        tab_id,
                        &Str::from_static("Viewer faulted — fell back to raw view"),
                        turn,
                    )?;
                } else {
                    self.state.remove_warm_slot(tab_id);
                    self.state.active_slots.retain(|item| item.tab_id != tab_id);
                    self.publish_snapshot(turn)?;
                }
                return Ok(());
            }
            if let Some(tab_id) = self.state.stage_tabs.iter().find(|tab| tab.pin_name == name).map(|t| t.tab_id) {
                if faulted {
                    if let Some(record) = self.state.get_stage_tab_mut(tab_id) {
                        record.fault_notice = Some(Str::from_static("Stage faulted and stopped"));
                        record.active = false;
                        record.phase = StandaloneStagePhase::Pinning;
                    }
                } else {
                    self.state.remove_stage_tab(tab_id);
                    self.state.active_stage_tabs.retain(|item| item.tab_id != tab_id);
                }
                self.publish_snapshot(turn)?;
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
            return self.settle_stage_set(turn);
        };

        let mut budget = Budget::new(JOURNAL_DECODE_BUDGET_BYTES);
        let entries: Vec<Entry> = from_bytes(turn.read(&entries_blob), &mut budget).unwrap_or_default();
        let empty = BTreeMap::new();
        for entry in &entries {
            self.state.scanned_seq = entry.seq;
            let _ = entry.dispatch(&empty).on(|moved: HeadMoved| {
                if moved.symbol == ACTIVE_STAGES.symbol() {
                    if let Some(stages_ref) = moved.to.typed::<StageSet>() {
                        self.state.latest_stage_set = Some(stages_ref);
                    }
                } else {
                    self.state.head_moves.insert(moved.symbol, entry.seq);
                    if let Some(commit_ref) = moved.to.typed::<Commit>() {
                        self.state.head_commits.insert(moved.symbol, commit_ref);
                    }
                    if self.state.initial_head_scan_done && !self.state.moved_heads_in_scan.contains(&moved.symbol) {
                        self.state.moved_heads_in_scan.push(moved.symbol);
                    }
                }
            });
        }

        let asked_for = self.state.stage_set_waiters.iter().map(|waiter| waiter.through).fold(head, Seq::max);
        if self.state.scanned_seq < asked_for && !entries.is_empty() {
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
            let affected: Vec<(OpenFileKey, HeadRef, Symbol)> = self
                .state
                .open_files
                .iter()
                .filter_map(|rec| {
                    let sym = rec.entry.head.to_symbol().ok()?;
                    moved_symbols.contains(&sym).then(|| (rec.key.clone(), rec.entry.head.clone(), sym))
                })
                .collect();
            for (key, head, sym) in affected {
                let revision = self.state.head_moves.get(&sym).copied().unwrap_or(Seq::ZERO);
                if let Some(&commit) = self.state.head_commits.get(&sym) {
                    self.schedule_branch_reload(&key, revision, commit, turn)?;
                } else {
                    self.begin_inspect(
                        InspectJob { pane: key.pane, stage: key.stage, head, path: key.path, activate: false },
                        turn,
                    )?;
                }
            }
        }
        self.settle_stage_set(turn)
    }

    /// Holds who asks until the set the journal held at `through` is published, scanning up to it first.
    #[request]
    fn await_stage_set(
        &mut self,
        AwaitStageSet { through }: AwaitStageSet,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Reply<StageSetSettled>, Fault> {
        let (held, later) = turn.hold();
        self.state.stage_set_waiters.push(StageSetWaiter { held, through });
        if self.state.scanned_seq < through {
            self.start_head_scan(turn)?;
        }
        self.settle_stage_set(turn)?;

        Ok(Reply::Later(later))
    }

    /// The first bytes of an opened file, or the descriptor of an opened bundle directory. A path no file is at may be a directory,
    /// which is listed next.
    #[answer]
    fn on_target_read(
        &mut self,
        (answered, context): (Answered<RangeRead>, ReadingTarget),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let (ReadingTarget::Prefix { job_id } | ReadingTarget::Descriptor { job_id }) = context;
        let Some(inspection) = self.state.inspections.remove(&job_id) else {
            return Ok(());
        };
        match (context, answered) {
            (ReadingTarget::Prefix { .. }, Answered::Yes(RangeRead::Read { bytes, .. })) => {
                let known_keys = self.state.registry.registered_kind_keys();
                let inspected = inspect_blob_bytes(&inspection.job.path, turn.read(&bytes), &known_keys);
                self.complete_inspection(inspection, ViewerTargetKind::File, inspected, turn)
            }
            (ReadingTarget::Prefix { .. }, Answered::Yes(RangeRead::Missing)) => {
                let list = ListEntries { mount: inspection.mount.clone(), prefix: Some(inspection.path.clone()) };
                self.state.inspections.insert(job_id, inspection);
                turn.to(path::<Files>(())).ask(&list, &ListingTarget { job_id })?;
                Ok(())
            }
            (ReadingTarget::Prefix { .. }, _) => self.finish_unresolved(inspection.job, turn),
            (ReadingTarget::Descriptor { .. }, answered) => {
                let known_keys = self.state.registry.registered_kind_keys();
                let descriptor = match &answered {
                    Answered::Yes(RangeRead::Read { bytes, .. }) => Some(turn.read(bytes)),
                    _ => None,
                };
                let inspected = inspect_directory_manifest(descriptor, &known_keys);
                self.complete_inspection(inspection, ViewerTargetKind::Directory, inspected, turn)
            }
        }
    }

    /// The files of an opened directory: its descriptor is read next, if it holds one.
    #[answer]
    fn on_target_listed(
        &mut self,
        (answered, ListingTarget { job_id }): (Answered<EntriesListed>, ListingTarget),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(inspection) = self.state.inspections.remove(&job_id) else {
            return Ok(());
        };
        let entries = match answered {
            Answered::Yes(EntriesListed::Listed { entries }) => entries,
            Answered::Yes(_) | Answered::No(_) => Vec::new(),
        };
        if entries.is_empty() {
            return self.finish_unresolved(inspection.job, turn);
        }

        let manifest_path = FilePath::parse(format!("{}/{}", inspection.path, aethereal_ichor_asset::MANIFEST_FILE))
            .ok()
            .filter(|descriptor| entries.iter().any(|entry| entry.path == *descriptor));
        let Some(descriptor) = manifest_path else {
            let known_keys = self.state.registry.registered_kind_keys();
            return self.complete_inspection(
                inspection,
                ViewerTargetKind::Directory,
                inspect_directory_manifest(None, &known_keys),
                turn,
            );
        };
        let mount = inspection.mount.clone();
        let read = ReadRange { mount, path: descriptor, offset: 0, bytes: UTF8_SNIFF_BYTES as u64 };
        self.state.inspections.insert(job_id, inspection);
        turn.to(path::<Files>(())).ask(&read, &ReadingTarget::Descriptor { job_id })?;
        Ok(())
    }

    /// Dispatches `Journal::ReadArtifact` answers for deployed stage loading and Merkle branch digest walks.
    #[answer]
    fn on_artifact_read(
        &mut self,
        (answered, context): (Answered<ArtifactRead>, ReadingArtifact),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        match context {
            ReadingArtifact::StageSet { generation } => {
                if generation != self.state.stage_set_generation {
                    return Ok(());
                }
                let Answered::Yes(ArtifactRead::Found { payload, .. }) = answered else {
                    self.state.stage_loading = StageLoading::Idle;
                    return self.settle_stage_set(turn);
                };
                let mut budget = Budget::new(JOURNAL_DECODE_BUDGET_BYTES);
                let Ok(stage_set) = from_bytes::<StageSet>(turn.read(&payload), &mut budget) else {
                    self.state.stage_loading = StageLoading::Idle;
                    return self.settle_stage_set(turn);
                };
                if stage_set.bundles.is_empty() {
                    self.finish_stage_set_load(turn)?;
                    return self.settle_stage_set(turn);
                }
                self.state.pending_stage_bundles_remaining = u32::try_from(stage_set.bundles.len()).unwrap_or(u32::MAX);
                self.state.pending_stage_bundles.clear();
                for (key, blob_ref) in stage_set.bundles {
                    turn.to(path::<Journal>(())).ask(
                        &ReadArtifact { digest: blob_ref.digest() },
                        &ReadingArtifact::StageBundle { generation, key, module: blob_ref },
                    )?;
                }
                Ok(())
            }
            ReadingArtifact::StageBundle { generation, key, module } => {
                if generation != self.state.stage_set_generation {
                    return Ok(());
                }
                if let Answered::Yes(ArtifactRead::Found { payload, .. }) = answered {
                    self.keep_stage_bundle(key, module, &payload, turn);
                }
                self.state.pending_stage_bundles_remaining =
                    self.state.pending_stage_bundles_remaining.saturating_sub(1);
                if self.state.pending_stage_bundles_remaining == 0 {
                    return self.publish_stage_set(turn);
                }
                Ok(())
            }
            ReadingArtifact::DigestCommit { walk_id } => {
                let Some(walk) = self.state.digest_walks.remove(&walk_id) else {
                    return Ok(());
                };
                let Answered::Yes(ArtifactRead::Found { payload, .. }) = answered else {
                    let revision = walk.goal.revision();
                    return self.finish_digest_walk(walk.goal, WatchedDigest::Unresolved(revision), turn);
                };
                let mut budget = Budget::new(JOURNAL_DECODE_BUDGET_BYTES);
                let Ok(commit) = from_bytes::<Commit>(turn.read(&payload), &mut budget) else {
                    let revision = walk.goal.revision();
                    return self.finish_digest_walk(walk.goal, WatchedDigest::Unresolved(revision), turn);
                };
                match walk.scope {
                    WatchScope::RootTree => {
                        self.finish_digest_walk(walk.goal, WatchedDigest::Tree(commit.tree.digest()), turn)
                    }
                    WatchScope::Path(_) => {
                        self.state.digest_walks.insert(walk_id, walk);
                        turn.to(path::<Journal>(())).ask(
                            &ReadArtifact { digest: commit.tree.digest() },
                            &ReadingArtifact::DigestTree { walk_id, segment_index: 0 },
                        )?;
                        Ok(())
                    }
                }
            }
            ReadingArtifact::DigestTree { walk_id, segment_index } => {
                let Some(walk) = self.state.digest_walks.remove(&walk_id) else {
                    return Ok(());
                };
                let Answered::Yes(ArtifactRead::Found { payload, .. }) = answered else {
                    return self.finish_digest_walk(walk.goal, WatchedDigest::Missing, turn);
                };
                let mut budget = Budget::new(JOURNAL_DECODE_BUDGET_BYTES);
                let Ok(tree) = from_bytes::<Tree>(turn.read(&payload), &mut budget) else {
                    return self.finish_digest_walk(walk.goal, WatchedDigest::Missing, turn);
                };
                let WatchScope::Path(ref target_path) = walk.scope else {
                    return self.finish_digest_walk(walk.goal, WatchedDigest::Missing, turn);
                };
                let index = segment_index as usize;
                let Some(segment) = target_path.segments().nth(index) else {
                    return self.finish_digest_walk(walk.goal, WatchedDigest::Missing, turn);
                };
                let is_last = target_path.segments().nth(index + 1).is_none();
                let Some(node) = tree.get(segment) else {
                    return self.finish_digest_walk(walk.goal, WatchedDigest::Missing, turn);
                };
                if is_last {
                    return self.finish_digest_walk(walk.goal, node_digest(node), turn);
                }
                match node {
                    Node::Directory(sub) | Node::Link(BranchLink { target: LinkTarget::Tree(sub), .. }) => {
                        let next_digest = sub.digest();
                        self.state.digest_walks.insert(walk_id, walk);
                        turn.to(path::<Journal>(())).ask(
                            &ReadArtifact { digest: next_digest },
                            &ReadingArtifact::DigestTree { walk_id, segment_index: segment_index.saturating_add(1) },
                        )?;
                        Ok(())
                    }
                    Node::File(_)
                    | Node::Executable(_)
                    | Node::Symlink(_)
                    | Node::Link(BranchLink { target: LinkTarget::Blob(_), .. }) => {
                        self.finish_digest_walk(walk.goal, WatchedDigest::Missing, turn)
                    }
                }
            }
        }
    }

    /// `Library` has published `Code`, and takes the modules of the set.
    #[answer]
    fn on_library_opened(
        &mut self,
        (answered, OpeningLibrary): (Answered<Defaulted>, OpeningLibrary),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        if !matches!(answered, Answered::Yes(Defaulted::Taken { .. })) {
            turn.log(Level::Error, format_args!("deployed stages were not published: {answered:?}"));
            self.state.unpublished_stage_modules.clear();
        }

        self.publish_next_stage_module(turn)
    }

    /// What became of one module of the set. The stages of one refused are still offered, so opening one says why it has
    /// no code rather than the stage being missing.
    #[answer]
    fn on_stage_module_published(
        &mut self,
        (answered, PublishingStageModule { key, module }): (Answered<BytesPublished>, PublishingStageModule),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        if let Answered::Yes(BytesPublished::Published { .. }) = answered {
            self.state.published_stage_modules.insert(key, module);
        } else {
            turn.log(Level::Warn, format_args!("stage bundle `{key}` was not published: {answered:?}"));
        }

        self.publish_next_stage_module(turn)
    }

    #[answer]
    fn on_board_reply(
        &mut self,
        (answered, op): (Answered<BoardReply>, BoardOp),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        match op {
            BoardOp::Pin(tab_id) => match answered {
                Answered::Yes(BoardReply::Pinned(pinned)) => {
                    if let Some(existing) = self.state.get_warm_slot_mut(tab_id) {
                        if matches!(existing.phase, WarmSlotPhase::Pinning) {
                            existing.phase = WarmSlotPhase::WaitingAttach { actor_path: pinned.actor };
                        }
                    }
                    self.publish_snapshot(turn)
                }
                Answered::Yes(BoardReply::Refused(reason)) => self.fallback_slot_to_builtin(tab_id, &reason, turn),
                Answered::Yes(BoardReply::Done) | Answered::No(_) => {
                    self.fallback_slot_to_builtin(tab_id, &Str::from_static("Failed to pin viewer screen"), turn)
                }
            },
            BoardOp::PinStageTab(tab_id) => match answered {
                Answered::Yes(BoardReply::Pinned(pinned)) => {
                    let actor_path = pinned.actor;
                    let pre_attached = self
                        .state
                        .pending_stage_attaches
                        .iter()
                        .position(|item| item.path == actor_path)
                        .map(|idx| self.state.pending_stage_attaches.swap_remove(idx));
                    let pre_report = self
                        .state
                        .pending_stage_reports
                        .iter()
                        .position(|item| item.path == actor_path)
                        .map(|idx| self.state.pending_stage_reports.swap_remove(idx).report);
                    let mut notify_ready = None;
                    if let Some(record) = self.state.get_stage_tab_mut(tab_id) {
                        if let Some(report) = pre_report {
                            Self::apply_stage_report_to_record(record, &report);
                        }
                        if let Some(attached) = pre_attached {
                            record.supports_playback = attached.playback.is_some();
                            record.phase = StandaloneStagePhase::Ready {
                                actor: attached.actor,
                                playback: attached.playback,
                                patch_stage: attached.patch_stage,
                                inbox_stage: attached.inbox_stage,
                                actor_path,
                            };
                            notify_ready = Some((attached.actor, attached.playback, record.active, record.paused));
                        } else if matches!(record.phase, StandaloneStagePhase::Pinning) {
                            record.phase = StandaloneStagePhase::WaitingAttach { actor_path };
                        }
                    }
                    if let Some((actor, playback, active, paused)) = notify_ready {
                        turn.to(actor).send(&StageControl::SetThemeDark(self.state.theme_dark))?;
                        turn.to(actor).send(&StageControl::SetActive(active))?;
                        if paused {
                            if let Some(target) = playback {
                                turn.to(target).send(&StagePlayback::SetPaused(true))?;
                            }
                        }
                        self.hydrate_stage_tab(tab_id, turn)?;
                    }
                    self.publish_snapshot(turn)
                }
                Answered::Yes(BoardReply::Refused(reason)) => {
                    if let Some(record) = self.state.get_stage_tab_mut(tab_id) {
                        record.fault_notice = Some(reason);
                        record.active = false;
                    }
                    self.state.active_stage_tabs.retain(|item| item.tab_id != tab_id);
                    self.publish_snapshot(turn)
                }
                Answered::Yes(BoardReply::Done) | Answered::No(_) => {
                    if let Some(record) = self.state.get_stage_tab_mut(tab_id) {
                        record.fault_notice = Some(Str::from_static("Failed to pin stage screen"));
                        record.active = false;
                    }
                    self.state.active_stage_tabs.retain(|item| item.tab_id != tab_id);
                    self.publish_snapshot(turn)
                }
            },
            BoardOp::Unpin(_) | BoardOp::UnpinStageTab(_) => Ok(()),
        }
    }
}

/// The branch `job` opens its path in, the branch's mount, and where the path is in it: none when no mount or file of one
/// is so named.
fn placed(job: &InspectJob) -> Option<(Symbol, Mount, FilePath)> {
    let branch = job.head.to_symbol().ok()?;
    let mount = Mount::of(&BranchMount { branch }).ok()?;
    let path = FilePath::parse(job.path.as_str()).ok()?;
    Some((branch, mount, path))
}

fn fallback_inspected_for_path(path: &TreePath) -> InspectedTarget {
    let mut matchers = Vec::new();
    if let Some(ext) = aethereal_bloomery_stage::FileExtension::from_path(path) {
        matchers.push(ViewerMatcher::Extension(ext));
    }
    InspectedTarget { matchers, is_utf8_text: true }
}
