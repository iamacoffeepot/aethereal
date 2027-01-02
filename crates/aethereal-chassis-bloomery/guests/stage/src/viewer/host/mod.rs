//! Host runtime implementation of [`Viewers`](crate::Viewers) gated behind the single `#[cfg(feature = "host")]`
//! module boundary (Bloomery ADR-0003, ADR-0004).
//!
//! Replaces legacy `Journal::Listen` / `ReadEntries` shadow scanning with reactive [`Watched<GenesisView>`] (for
//! `ACTIVE_STAGES` bundle loading and `Library` publishing) and [`Watched<BranchView>`] (for live Merkle branch-commit
//! hot-reloads on open file tabs).

pub mod inspect;
pub mod prefs;
pub mod registry;
pub mod watch;

use crate::patch::{
    ColonyDeskDirective, InboxAction, InboxStageActor, LoadPatch, PatchAction, PatchStageActor, SubscribeInboxActions,
    SubscribePatchActions, WatchPatch, patch_diff_blob_for_id,
};
use crate::{
    AwaitStageSet, BuiltinViewer, ClaimStageActor, MAX_VIEWER_STATE_BYTES, OfferViewers, OpenReason, OpenStageTab,
    OpenTarget, PROBE_PIN_DEADLINE_MILLIS, PaneId, PlaybackStage, PrefsPath, ProbeActiveViewerPin, ProbePin,
    ProbePinReply, PublishStageState, ResolvedFileViewer, ReviewAction, ReviewQueue, SaveViewerState,
    SeedViewerSnapshot, SetViewerActive, SetViewerRect, StageAction, StageActor, StageActorClaimed, StageBus,
    StageBusCommand, StageControl, StageHubSnapshot, StageInputKind, StageManifest, StagePlayback, StageSet,
    StageSetSettled, StageSubscriber, StageTabId, StageTabKind, SubscribeObserver, SubscribeViewer, UnclaimStageActor,
    ViewerAction, ViewerActiveSlot, ViewerActor, ViewerCandidate, ViewerHearing, ViewerKind, ViewerMatcher,
    ViewerOrigin, ViewerSlotKey, ViewerSnapshot, ViewerTargetKind, ViewerViewport, Viewers, ViewersConfig,
    ViewersOffered, ViewersSettings, read_stage_manifest,
};
use aethereal_actor::{
    ActorRef, Answered, Beginning, Bytes, Ended, Fault, Held, Level, ProtocolRef, Reply, Spawn, Speaks, Subscribers,
    Turn, path,
};
use aethereal_bloomery_agent::{
    ColonyAction, ColonyBinding, ColonyControl, ColonyPatchSummary, ColonySnapshot, GrantColony, HumanInbox,
    InboxEntryKind, Patch, SubscribeColony, is_human_actor_path,
};
use aethereal_bloomery_journal::{ArtifactRead, Blob, HeadRef, Journal, ReadArtifact, Ref, Seq, StageId, Symbol};
use aethereal_bloomery_reactor::{
    AwaitBarrier, AwaitView, BarrierReached, QueryView, Reactors, View, ViewAvailable, ViewQueried, ViewUpdated,
    ViewWatched, WatchState, WatchTicket, Watched, from_bare, to_bare,
};
use aethereal_bloomery_tree::{BranchLink, BranchMount, Commit, LinkTarget, Node, Tree, TreePath};
use aethereal_bloomery_views::{
    ActiveStagesHead, BranchQuery, BranchSnapshot, BranchView, GenesisQuery, GenesisSnapshot, GenesisView,
    ReviewAnswer, ReviewQuery, ReviewView,
};
use aethereal_data::{ActorPath, Budget, Ephemeral, FilePath, FixedStr, Kind, KindName, Plain, Str, from_bytes, text};
use aethereal_files::{EntriesListed, Files, ListEntries, Mount, RangeRead, ReadRange};
use aethereal_library::{BytesPublished, Defaulted, Defaults, Library, PublishBytes};
use aethereal_math::Vec2;
use aethereal_substrate::{Boot, Bootstrap, Bootstrapping, Host, Unbuilt};
use aethereal_ui::{
    BoardEvent, BoardReply, BoardSubscribe, DefaultPins, PinLayer, PinName, PinScreen, Screens, UnpinScreen,
};
use core::marker::PhantomData;
use core::mem;
use core::time::Duration;
use inspect::{InspectedTarget, UTF8_SNIFF_BYTES, inspect_blob_bytes, inspect_directory_manifest};
pub use prefs::PrefsWriter;
use prefs::{PrefsWriterConfig, SavePrefs, ViewerPrefsStore, set_aside};
use registry::ViewerRegistry;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use watch::{ReloadPhase, WatchScope, WatchedDigest, node_digest, watch_scope_for};

/// Maximum decode budget for `StageSet`, `Commit`, `Tree`, and `.wasm` bundle artifacts.
const JOURNAL_DECODE_BUDGET_BYTES: usize = 2 * 1024 * 1024;

/// Ask context identifying which reactive view watch answered [`ViewWatched`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.viewers.watch")]
pub enum ViewersWatch {
    Genesis(WatchTicket),
    Branch(WatchTicket),
    Review(WatchTicket),
}

/// Ask context identifying which view deployment [`Viewers`] is waiting for via `Reactors::AwaitView`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.viewers.awaiting_view")]
pub enum AwaitingView {
    Genesis,
    Branch,
    Review,
}

/// Ask context for `Reactors::AwaitBarrier` while settling [`AwaitStageSet`] waiters.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.viewers.awaiting_barrier")]
pub struct AwaitingBarrier {
    pub through: Seq,
}

/// Ask context for one-shot `Reactors::QueryView` on `GenesisView` once `Reactors` reached `barrier`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.viewers.querying_genesis_for_waiters")]
pub struct QueryingGenesisForWaiters {
    pub barrier: Seq,
}

/// Ask context for `StageBus::ClaimStageActor` while taking exclusive ownership of a standalone stage tab.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.viewers.claiming_stage_tab")]
pub struct ClaimingStageTab {
    pub tab_id: StageTabId,
}

/// Ask context for a ranged read from `Files` while inspecting an opened path.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.viewers.reading_target")]
pub enum ReadingTarget {
    /// Reading the path as a file: its first [`UTF8_SNIFF_BYTES`] bytes.
    Prefix { job_id: u64 },
    /// Reading the `ichor.asset.bin` manifest header of an opened bundle directory.
    Descriptor { job_id: u64 },
}

/// Ask context for the listing of an opened path that is no file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.viewers.listing_target")]
pub struct ListingTarget {
    pub job_id: u64,
}

/// Ask context for `Journal::ReadArtifact` requests (deployed stage loading and Merkle branch digest walks).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.viewers.reading_artifact")]
pub enum ReadingArtifact {
    /// Reading the [`StageSet`] artifact referenced by [`crate::ACTIVE_STAGES`] (Bloomery ADR-0003).
    StageSet { generation: u64 },
    /// Reading one `.wasm` bundle listed inside [`StageSet`] to decode its `bloomery.stages` section.
    StageBundle { generation: u64, key: FixedStr<64>, module: Ref<Blob> },
    /// Reading the branch head [`Commit`] artifact to find its root [`Tree`].
    DigestCommit { walk_id: u64 },
    /// Reading one [`Tree`] artifact along [`WatchScope::Path`] at `segment_index`.
    DigestTree { walk_id: u64, segment_index: u32 },
}

/// Ask context for the wait on `Library` to have published `Code`, before which it refuses a [`PublishBytes`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.viewers.opening_library")]
pub struct OpeningLibrary;

/// Ask context for `Library::PublishBytes` of one module of the [`StageSet`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.viewers.publishing_stage_module")]
pub struct PublishingStageModule {
    pub key: FixedStr<64>,
    pub module: Ref<Blob>,
}

/// Ask context for `ProbePin` asks sent directly to an active viewer actor.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.viewers.probing_pin")]
pub struct ProbingViewerPin {
    pub request_id: u64,
}

/// Ask context for `Screens` pin/unpin operations.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.viewers.board_op")]
pub enum BoardOp {
    Pin(StageTabId),
    Unpin(StageTabId),
    PinStageTab(StageTabId),
    UnpinStageTab(StageTabId),
}

/// Whether `BranchView` has processed its initial historical snapshot yet.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum ViewSyncPhase {
    #[default]
    Initial,
    Live,
}

/// Single-in-flight state for `Reactors::AwaitView` per watched view.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum ViewAwaitPhase {
    #[default]
    Idle,
    Waiting,
}

/// Single-in-flight state for `AwaitBarrier` / `QueryView` waiter probes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum WaiterProbePhase {
    #[default]
    Idle,
    AwaitingBarrier,
    QueryingGenesis,
}

/// Test-seeded snapshot state recorded by [`Viewers`] when overridden via [`SeedViewerSnapshot`].
#[derive(Debug, Clone)]
struct SeededState {
    snapshot: ViewerSnapshot,
    probe_reply: ProbePinReply,
    actions: Vec<ViewerAction>,
    probe_points: Vec<Vec2>,
}

/// Whether [`Viewers`] is serving live computed snapshots or a test-seeded snapshot override.
#[derive(Debug, Clone, Default)]
enum SeededSnapshot {
    #[default]
    Live,
    Seeded(Box<SeededState>),
}

/// Cached `StageBus` inbox hydration payload without `Option<LoadInbox>`.
/// Live reactive [`Watched`] handles held by [`Viewers`].
#[derive(Default)]
struct ViewersWatches {
    genesis: Watched<GenesisView>,
    branch: Watched<BranchView>,
    review: Watched<ReviewView>,
}

/// Payload for an initial `OpenFile` Merkle digest walk before finishing target inspection.
#[derive(Debug, Clone, PartialEq, Eq)]
struct InitialDigestInspect {
    job: InspectJob,
    mount: Mount,
    path: FilePath,
    kind: ViewerTargetKind,
    inspected: InspectedTarget,
    branch: Symbol,
    revision: Seq,
    commit: Ref<Commit>,
    registry_generation: u64,
}

/// What [`Viewers`] does once a Merkle [`DigestWalk`] resolves a [`WatchedDigest`].
#[derive(Debug, Clone, PartialEq, Eq)]
enum DigestWalkGoal {
    /// Computing the initial watched digest for an in-flight `OpenFile` inspection before finishing it.
    InitialInspect(Box<InitialDigestInspect>),
    /// Checking whether an already-open file or bundle changed at `commit` after a `BranchView` update.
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
#[derive(Debug, Clone, PartialEq, Eq)]
struct DigestWalk {
    scope: WatchScope,
    goal: DigestWalkGoal,
}

/// Decoded stages collected for one bundle during an in-flight `StageSet` reload.
#[derive(Debug, Clone, PartialEq, Eq)]
struct LoadedStageBundle {
    key: FixedStr<64>,
    stages: Vec<StageManifest>,
}

/// One `.wasm` module of the [`StageSet`] being loaded, read and not yet published.
#[derive(Debug, Clone)]
struct UnpublishedStageModule {
    key: FixedStr<64>,
    module: Ref<Blob>,
    wasm: Bytes,
}

/// Where the load of a [`StageSet`] stands. No other set is loaded while one's modules are being published, so an older
/// set's module never becomes a kind's head after a newer one's.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum StageLoading {
    #[default]
    Idle,
    Reading,
    Publishing,
}

/// One [`AwaitStageSet`] not answered yet.
#[derive(Debug)]
struct StageSetWaiter {
    held: Held<StageSetSettled>,
    through: Seq,
}

/// One held [`ProbeActiveViewerPin`] waiting on an active viewer actor's [`ProbePinReply`].
#[derive(Debug)]
struct PendingViewerProbe {
    held: Held<ProbePinReply>,
}

/// Key identifying one open file tab inside a pane.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct OpenFileKey {
    pane: PaneId,
    stage: StageId,
    path: TreePath,
}

/// Bookkeeping for one open file tab in a pane.
#[derive(Debug, Clone, PartialEq, Eq)]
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

/// One open file record stored in [`ViewersRuntime`].
#[derive(Debug, Clone, PartialEq, Eq)]
struct OpenFileRecord {
    key: OpenFileKey,
    entry: OpenFileEntry,
}

/// Currently active file tab in one pane.
#[derive(Debug, Clone, PartialEq, Eq)]
struct ActivePaneFile {
    pane: PaneId,
    key: OpenFileKey,
}

/// Currently active file viewer actor tab in one pane.
#[derive(Debug, Clone, PartialEq, Eq)]
struct ActivePaneSlot {
    pane: PaneId,
    tab_id: StageTabId,
    kind: KindName,
}

/// Currently active standalone Stage tab in one pane.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ActivePaneStageTab {
    pane: PaneId,
    tab_id: StageTabId,
}

/// Pending asynchronous target-inspection request.
#[derive(Debug, Clone, PartialEq, Eq)]
struct InspectJob {
    pane: PaneId,
    stage: StageId,
    head: HeadRef,
    path: TreePath,
    activate: bool,
}

/// An [`InspectJob`] being read from `Files`.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Inspection {
    job: InspectJob,
    branch: Symbol,
    mount: Mount,
    path: FilePath,
    revision: Seq,
}

/// Where an inspected file or bundle is, paired with the Merkle [`WatchedDigest`] last loaded by its viewer.
#[derive(Debug, Clone, PartialEq, Eq)]
struct FileTarget {
    mount: Mount,
    path: FilePath,
    kind: ViewerTargetKind,
    watched_digest: WatchedDigest,
}

/// Lifecycle phase of one per-tab `Screens` file viewer actor.
#[derive(Debug, Clone)]
enum WarmSlotPhase {
    Pinning,
    WaitingAttach { actor_path: ActorPath },
    Ready { actor: ProtocolRef<ViewerActor>, actor_path: ActorPath },
}

/// Currently loaded target inside a per-tab file viewer actor.
#[derive(Debug, Clone, PartialEq, Eq)]
struct LoadedTarget {
    stage: StageId,
    path: TreePath,
    target: FileTarget,
}

/// Per-tab `Screens` file viewer actor instance keyed by [`StageTabId`] (Bloomery ADR-0003: 1 tab = 1 actor).
#[derive(Debug, Clone)]
struct WarmSlot {
    tab_id: StageTabId,
    kind: KindName,
    pin_name: PinName,
    phase: WarmSlotPhase,
    active: bool,
    loaded: Option<LoadedTarget>,
    desired: Option<LoadedTarget>,
}

/// Stage actor attachment captured while waiting on `StageBus::ClaimStageActor`.
#[derive(Debug, Clone)]
enum PendingStageAttachment {
    Pending,
    Attached(StageSubscriber),
}

/// Lifecycle phase of one standalone `Screens` Stage tab actor.
#[derive(Debug, Clone)]
enum StandaloneStagePhase {
    Pinning,
    Claiming {
        actor_path: ActorPath,
        attached: PendingStageAttachment,
    },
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

impl StandaloneStagePhase {
    fn actor_path(&self) -> Option<&ActorPath> {
        match self {
            Self::Pinning => None,
            Self::Claiming { actor_path, .. } | Self::WaitingAttach { actor_path } | Self::Ready { actor_path, .. } => {
                Some(actor_path)
            }
        }
    }
}

/// One open deployed Stage tab (`Pong`, `Particle Sandbox`, `Patch`, `Inbox`, etc.) owning its own `Screens` actor instance.
#[derive(Debug, Clone)]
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

/// Attached viewer actor received via `SubscribeViewer` before `BoardReply::Pinned` completed.
#[derive(Debug, Clone)]
struct PendingAttach {
    pin_name: PinName,
    actor: ProtocolRef<ViewerActor>,
    path: ActorPath,
}

/// Attached standalone `StageActor` received via `SubscribeStage` before `BoardReply::Pinned` completed.
#[derive(Debug, Clone)]
struct PendingStageAttach {
    subscriber: StageSubscriber,
    path: ActorPath,
}

/// Live state report received from a standalone `StageActor` before `BoardReply::Pinned` matched its `ActorPath`.
#[derive(Debug, Clone, PartialEq, Eq)]
struct PendingStageReport {
    path: ActorPath,
    report: PublishStageState,
}

/// Whether the viewer preferences outlast the run.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum PrefsFile {
    #[default]
    Unkept,
    KeptBy(ActorRef<PrefsWriter>),
}

/// Host runtime state owned by [`Viewers`] inside [`Ephemeral`].
pub struct ViewersRuntime {
    colony: ColonyBinding,
    prefs_file: PrefsFile,
    registry: ViewerRegistry,
    prefs: ViewerPrefsStore,
    subscribers: Subscribers<ViewerHearing>,
    seeded_snapshot: SeededSnapshot,
    revision: u64,
    active_stage: StageId,
    viewport: ViewerViewport,
    last_covered_sent: bool,
    watches: ViewersWatches,
    branch_view_phase: ViewSyncPhase,
    genesis_await: ViewAwaitPhase,
    branch_await: ViewAwaitPhase,
    review_await: ViewAwaitPhase,
    waiter_probe: WaiterProbePhase,
    genesis_reached_seq: Seq,
    head_moves: BTreeMap<Symbol, Seq>,
    head_commits: BTreeMap<Symbol, Ref<Commit>>,
    latest_stage_set: ActiveStagesHead,
    loaded_stage_set: ActiveStagesHead,
    stage_set_generation: u64,
    registry_generation: u64,
    pending_stage_bundles_remaining: u32,
    pending_stage_bundles: Vec<LoadedStageBundle>,
    unpublished_stage_modules: Vec<UnpublishedStageModule>,
    stage_loading: StageLoading,
    stage_set_waiters: Vec<StageSetWaiter>,
    published_stage_modules: BTreeMap<FixedStr<64>, Ref<Blob>>,
    deployed_stages: Vec<StageManifest>,
    queued_opens: Vec<InspectJob>,
    next_job_id: u64,
    next_walk_id: u64,
    next_probe_id: u64,
    next_tab_id: StageTabId,
    inspections: BTreeMap<u64, Inspection>,
    digest_walks: BTreeMap<u64, DigestWalk>,
    pending_probes: BTreeMap<u64, PendingViewerProbe>,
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
    cached_review_patch_blobs: BTreeMap<u64, Ref<Blob>>,
    cached_colony_patches: BTreeMap<u64, LoadPatch>,
    cached_colony_inbox: HumanInbox,
    theme_dark: bool,
}

impl Default for ViewersRuntime {
    fn default() -> Self {
        Self {
            colony: ColonyBinding::Unbound,
            prefs_file: PrefsFile::Unkept,
            registry: ViewerRegistry::new(),
            prefs: ViewerPrefsStore::new(),
            subscribers: Subscribers::new(),
            seeded_snapshot: SeededSnapshot::Live,
            revision: 1,
            active_stage: StageId::Void,
            viewport: ViewerViewport::Unlaid,
            last_covered_sent: false,
            watches: ViewersWatches::default(),
            branch_view_phase: ViewSyncPhase::Initial,
            genesis_await: ViewAwaitPhase::Idle,
            branch_await: ViewAwaitPhase::Idle,
            review_await: ViewAwaitPhase::Idle,
            waiter_probe: WaiterProbePhase::Idle,
            genesis_reached_seq: Seq::ZERO,
            head_moves: BTreeMap::new(),
            head_commits: BTreeMap::new(),
            latest_stage_set: ActiveStagesHead::Unset,
            loaded_stage_set: ActiveStagesHead::Unset,
            stage_set_generation: 0,
            registry_generation: 0,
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
            next_probe_id: 1,
            next_tab_id: StageTabId::FIRST,
            inspections: BTreeMap::new(),
            digest_walks: BTreeMap::new(),
            pending_probes: BTreeMap::new(),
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
            cached_review_patch_blobs: BTreeMap::new(),
            cached_colony_patches: BTreeMap::new(),
            cached_colony_inbox: HumanInbox::default(),
            theme_dark: true,
        }
    }
}

impl ViewersRuntime {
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

    fn patch_payload(&self, patch_id: u64) -> Option<&LoadPatch> {
        self.cached_patches.get(&patch_id).or_else(|| self.cached_colony_patches.get(&patch_id))
    }
}

impl<H: Host, D: DefaultPins> Bootstrap<H> for Viewers<D> {
    const SECTION: &'static str = "viewer";
    type Settings = ViewersSettings;
    type Needs = (ProtocolRef<ColonyControl>,);
    type Provides = ();

    async fn bootstrap(
        settings: ViewersSettings,
        (colony,): Self::Needs,
        cx: &mut Bootstrapping<'_, H, Self>,
    ) -> Result<(), Unbuilt> {
        let mut config = settings.config();
        config.colony = ColonyBinding::Bound(colony);
        cx.begin(&(), config)?;
        Ok(())
    }
}

/// Standalone [`Boot`] adapter for [`Viewers`] without a live `Colony` root (`ColonyBinding::Unbound`), used by
/// isolated viewer and layout tests.
pub struct StandaloneViewers<D = ()>(PhantomData<fn() -> D>);

impl<H: Host, D: DefaultPins> Boot<H> for StandaloneViewers<D> {
    type Root = Viewers<D>;
    const SECTION: &'static str = "viewer";
    type Settings = ViewersSettings;
    type Needs = ();
    type Provides = ();

    async fn bootstrap(
        settings: ViewersSettings,
        (): (),
        cx: &mut Bootstrapping<'_, H, Self::Root>,
    ) -> Result<(), Unbuilt> {
        cx.begin(&(), settings.config())?;
        Ok(())
    }
}

impl<D: DefaultPins> Viewers<D> {
    /// Returns the current [`ViewerSnapshot`] held by this actor (used by tests and diagnostics).
    #[must_use]
    pub fn snapshot(&self) -> ViewerSnapshot {
        self.handle_read_snapshot()
    }

    fn open_prefs(path: PrefsPath, turn: &mut Beginning<'_, Self>) -> (ViewerPrefsStore, PrefsFile) {
        let PrefsPath::File(path) = path else {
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

    fn persist_prefs(&self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let PrefsFile::KeptBy(writer) = self.runtime.prefs_file else {
            return Ok(());
        };
        let Some(json) = self.runtime.prefs.to_json_string() else {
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

    fn ensure_view_waiters(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if matches!(self.runtime.watches.genesis.state(), WatchState::NotDeployed | WatchState::Faulted)
            && self.runtime.genesis_await == ViewAwaitPhase::Idle
        {
            self.runtime.genesis_await = ViewAwaitPhase::Waiting;
            turn.to(path::<Reactors>(())).ask(&AwaitView { view: GenesisView::NAME }, &AwaitingView::Genesis)?;
        }
        if matches!(self.runtime.watches.branch.state(), WatchState::NotDeployed | WatchState::Faulted)
            && self.runtime.branch_await == ViewAwaitPhase::Idle
        {
            self.runtime.branch_await = ViewAwaitPhase::Waiting;
            turn.to(path::<Reactors>(())).ask(&AwaitView { view: BranchView::NAME }, &AwaitingView::Branch)?;
        }
        if matches!(self.runtime.watches.review.state(), WatchState::NotDeployed | WatchState::Faulted)
            && self.runtime.review_await == ViewAwaitPhase::Idle
        {
            self.runtime.review_await = ViewAwaitPhase::Waiting;
            turn.to(path::<Reactors>(())).ask(&AwaitView { view: ReviewView::NAME }, &AwaitingView::Review)?;
        }

        Ok(())
    }

    fn apply_genesis_snapshot(
        &mut self,
        snapshot: &GenesisSnapshot,
        seq: Seq,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        if seq > self.runtime.genesis_reached_seq {
            self.runtime.genesis_reached_seq = seq;
        }
        if let ActiveStagesHead::At(stages_ref) = snapshot.active_stages {
            self.runtime.latest_stage_set = ActiveStagesHead::At(stages_ref);
            self.maybe_load_stage_set(turn)?;
        }

        self.settle_stage_set(turn)
    }

    fn apply_branch_snapshot(
        &mut self,
        snapshot: &BranchSnapshot,
        seq: Seq,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let mut moved_symbols = BTreeSet::new();
        for head in &snapshot.heads {
            let changed = self.runtime.head_commits.get(&head.head) != Some(&head.commit);
            if changed {
                self.runtime.head_commits.insert(head.head, head.commit);
                self.runtime.head_moves.insert(head.head, seq);
                moved_symbols.insert(head.head);
            }
        }

        let was_initial = self.runtime.branch_view_phase == ViewSyncPhase::Initial;
        self.runtime.branch_view_phase = ViewSyncPhase::Live;

        let queued = mem::take(&mut self.runtime.queued_opens);
        for job in queued {
            self.begin_inspect(job, turn)?;
        }

        if was_initial || moved_symbols.is_empty() {
            return Ok(());
        }

        let affected: Vec<(OpenFileKey, HeadRef, Symbol)> = self
            .runtime
            .open_files
            .iter()
            .filter_map(|rec| {
                let sym = rec.entry.head.to_symbol().ok()?;
                moved_symbols.contains(&sym).then(|| (rec.key.clone(), rec.entry.head.clone(), sym))
            })
            .collect();
        for (key, head, sym) in affected {
            let revision = self.runtime.head_moves.get(&sym).copied().unwrap_or(Seq::ZERO);
            if let Some(&commit) = self.runtime.head_commits.get(&sym) {
                self.schedule_branch_reload(&key, revision, commit, turn)?;
            } else {
                self.begin_inspect(
                    InspectJob { pane: key.pane, stage: key.stage, head, path: key.path, activate: false },
                    turn,
                )?;
            }
        }

        Ok(())
    }

    fn flush_queued_opens(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let queued = mem::take(&mut self.runtime.queued_opens);
        for job in queued {
            self.begin_inspect(job, turn)?;
        }

        Ok(())
    }

    fn begin_inspect(&mut self, job: InspectJob, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let waiting_initial_branch = self.runtime.branch_view_phase == ViewSyncPhase::Initial
            && matches!(self.runtime.watches.branch.state(), WatchState::Pending);
        if waiting_initial_branch {
            self.runtime.queued_opens.push(job);
            return Ok(());
        }

        let Some((branch, mount, file_path)) = placed(&job) else {
            return self.finish_unresolved(job, turn);
        };
        let revision = self.runtime.head_moves.get(&branch).copied().unwrap_or(Seq::ZERO);

        let read =
            ReadRange { mount: mount.clone(), path: file_path.clone(), offset: 0, bytes: UTF8_SNIFF_BYTES as u64 };
        let job_id = self.runtime.next_job_id;
        self.runtime.next_job_id = self.runtime.next_job_id.saturating_add(1);
        self.runtime.inspections.insert(job_id, Inspection { job, branch, mount, path: file_path, revision });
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
        if let Some(&commit) = self.runtime.head_commits.get(&inspection.branch) {
            let scope = watch_scope_for(&inspection.job.path, kind);
            let goal = DigestWalkGoal::InitialInspect(Box::new(InitialDigestInspect {
                job: inspection.job,
                mount: inspection.mount,
                path: inspection.path,
                kind,
                inspected,
                branch: inspection.branch,
                revision: inspection.revision,
                commit,
                registry_generation: self.runtime.registry_generation,
            }));

            return self.start_digest_walk(commit, scope, goal, turn);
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
        let walk_id = self.runtime.next_walk_id;
        self.runtime.next_walk_id = self.runtime.next_walk_id.saturating_add(1);
        self.runtime.digest_walks.insert(walk_id, DigestWalk { scope, goal });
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
        let Some(entry) = self.runtime.get_open_file_mut(key) else {
            return Ok(());
        };
        match entry.reload_phase {
            ReloadPhase::Idle => {
                entry.reload_phase = ReloadPhase::Checking { revision, commit };
                let kind = entry.target.as_ref().map_or(ViewerTargetKind::File, |target| target.kind);
                let scope = watch_scope_for(&key.path, kind);
                let goal = DigestWalkGoal::BranchReload { key: key.clone(), revision, commit };

                self.start_digest_walk(commit, scope, goal, turn)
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
                let InitialDigestInspect {
                    job, mount, path, kind, inspected, branch, commit, registry_generation, ..
                } = *initial;
                let key = OpenFileKey { pane: job.pane, stage: job.stage, path: job.path.clone() };
                let re_job = InspectJob {
                    pane: job.pane,
                    stage: job.stage,
                    head: job.head.clone(),
                    path: job.path.clone(),
                    activate: job.activate,
                };
                let target = FileTarget { mount, path, kind, watched_digest: digest };
                self.finish_inspect(job, inspected, Some(target), turn)?;
                if registry_generation != self.runtime.registry_generation {
                    return self.begin_inspect(re_job, turn);
                }
                if let Some(&latest_commit) = self.runtime.head_commits.get(&branch) {
                    if latest_commit != commit {
                        let latest_revision = self.runtime.head_moves.get(&branch).copied().unwrap_or(Seq::ZERO);
                        self.schedule_branch_reload(&key, latest_revision, latest_commit, turn)?;
                    }
                }

                Ok(())
            }
            DigestWalkGoal::BranchReload { key, .. } => {
                let Some(entry) = self.runtime.get_open_file_mut(&key) else {
                    return Ok(());
                };
                if let ReloadPhase::CheckingWithPending { pending_revision, pending_commit, .. } = entry.reload_phase {
                    entry.reload_phase = ReloadPhase::Checking { revision: pending_revision, commit: pending_commit };
                    let kind = entry.target.as_ref().map_or(ViewerTargetKind::File, |target| target.kind);
                    let scope = watch_scope_for(&key.path, kind);
                    let next_goal =
                        DigestWalkGoal::BranchReload { key, revision: pending_revision, commit: pending_commit };

                    return self.start_digest_walk(pending_commit, scope, next_goal, turn);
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
                        if self.runtime.get_active_file(key.pane) == Some(&key) {
                            self.activate_pane_target(key.pane, turn)?;
                        }
                        return self.publish_snapshot(turn);
                    }
                }

                let head = entry.head.clone();
                let job = InspectJob { pane: key.pane, stage: key.stage, head, path: key.path, activate: false };
                self.begin_inspect(job, turn)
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
        let resolution = self.runtime.registry.resolve(&self.runtime.prefs, job.stage, &job.path, &inspected);
        let prev_entry = self.runtime.get_open_file(&key).cloned();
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
        let had_warm_slot = prev_tab_id.is_some_and(|existing| self.runtime.get_warm_slot(existing).is_some());
        let tab_id = match prev_tab_id {
            Some(existing) if !switched_actor_kind || !had_warm_slot => existing,
            _ => self.runtime.alloc_tab_id(),
        };

        self.runtime.upsert_open_file(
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

        if switched_actor_kind && had_warm_slot {
            if let Some(old_tab_id) = prev_tab_id {
                self.force_unpin_slot(old_tab_id, turn)?;
            }
        }

        let is_active_in_pane = self.runtime.get_active_file(job.pane) == Some(&key);
        if job.activate {
            self.suspend_active_stage_tab(job.pane, turn)?;
            self.runtime.set_active_file(job.pane, key);
            self.activate_pane_target(job.pane, turn)?;
        } else if is_active_in_pane && (prev_target != target || switched_actor_kind) {
            self.activate_pane_target(job.pane, turn)?;
        }

        self.publish_snapshot(turn)
    }

    fn activate_pane_target(&mut self, pane: PaneId, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.suspend_active_stage_tab(pane, turn)?;
        let Some(active_key) = self.runtime.get_active_file(pane).cloned() else {
            self.suspend_active_slot(pane, turn)?;
            return Ok(());
        };
        let Some(entry) = self.runtime.get_open_file(&active_key).cloned() else {
            self.suspend_active_slot(pane, turn)?;
            return Ok(());
        };

        let ViewerKind::Actor(actor_kind) = entry.selected else {
            self.suspend_active_slot(pane, turn)?;
            return Ok(());
        };

        let tab_id = entry.tab_id;
        if let Some(prev_slot) = self.runtime.get_active_slot(pane).cloned() {
            if prev_slot.tab_id != tab_id {
                self.set_slot_active(prev_slot.tab_id, false, turn)?;
            }
        }

        let desired =
            entry.target.map(|target| LoadedTarget { stage: active_key.stage, path: active_key.path.clone(), target });

        self.runtime.set_active_slot(pane, tab_id, actor_kind.clone());

        if let Some(existing) = self.runtime.get_warm_slot_mut(tab_id) {
            existing.active = true;
            existing.desired = desired;
            self.sync_warm_slot(tab_id, turn)?;
            return Ok(());
        }

        let pin_name = tab_id.pin_name();
        let initial_phase =
            if let Some(idx) = self.runtime.pending_attaches.iter().position(|item| item.pin_name == pin_name) {
                let pending = self.runtime.pending_attaches.swap_remove(idx);
                WarmSlotPhase::Ready { actor: pending.actor, actor_path: pending.path }
            } else {
                WarmSlotPhase::Pinning
            };

        let needs_pin = matches!(initial_phase, WarmSlotPhase::Pinning);
        self.runtime.warm_slots.push(WarmSlot {
            tab_id,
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
        if let Some(tab_id) = self.runtime.remove_active_slot(pane) {
            self.set_slot_active(tab_id, false, turn)?;
        }

        Ok(())
    }

    fn set_slot_active(&mut self, tab_id: StageTabId, active: bool, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if let Some(slot) = self.runtime.get_warm_slot_mut(tab_id) {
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
        let viewport = self.runtime.viewport.as_option();
        let Some(slot) = self.runtime.get_warm_slot(tab_id) else {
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
                        .runtime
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
                if let Some(slot_mut) = self.runtime.get_warm_slot_mut(tab_id) {
                    slot_mut.loaded = Some(target);
                }
            }
        }

        Ok(())
    }

    fn force_unpin_slot(&mut self, tab_id: StageTabId, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.runtime.active_slots.retain(|item| item.tab_id != tab_id);
        if let Some(removed) = self.runtime.remove_warm_slot(tab_id) {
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
        self.runtime.remove_warm_slot(tab_id);
        self.runtime.active_slots.retain(|item| item.tab_id != tab_id);
        for rec in &mut self.runtime.open_files {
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
        if let Some(tab_id) = self.runtime.remove_active_stage_tab(pane) {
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
        if let Some(record) = self.runtime.get_stage_tab_mut(tab_id) {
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
        let found = self
            .runtime
            .deployed_stages
            .iter()
            .find(|stage| stage.actor_kind == actor_kind && stage.is_standalone())
            .cloned();
        let Some(manifest) = found else {
            return Ok(());
        };

        self.suspend_active_slot(pane, turn)?;
        self.suspend_active_stage_tab(pane, turn)?;

        let tab_id = self.runtime.alloc_tab_id();
        let pin_name = tab_id.pin_name();
        self.runtime.stage_tabs.push(StandaloneStageRecord {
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
        self.runtime.set_active_stage_tab(pane, tab_id);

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
            .runtime
            .stage_tabs
            .iter()
            .find(|tab| tab.pane == pane && tab.project == project && tab.tab_kind == tab_kind)
            .map(|tab| tab.tab_id)
        {
            self.select_standalone_stage_tab(pane, existing_id, turn)?;
            self.hydrate_stage_tab(existing_id, turn)?;
            return Ok(());
        }

        let found =
            self.runtime.deployed_stages.iter().find(|stage| stage.input.blob_kind_key() == Some(input_key)).cloned();
        let Some(manifest) = found else {
            return Ok(());
        };

        self.suspend_active_slot(pane, turn)?;
        self.suspend_active_stage_tab(pane, turn)?;

        let tab_id = self.runtime.alloc_tab_id();
        let pin_name = tab_id.pin_name();
        let title = title_override.unwrap_or(manifest.label);
        self.runtime.stage_tabs.push(StandaloneStageRecord {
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
        self.runtime.set_active_stage_tab(pane, tab_id);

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
            .runtime
            .patch_payload(patch_id)
            .map(|payload| payload.patch.summary.clone())
            .filter(|summary| !summary.is_empty())
            .or_else(|| Some(text!("Patch #{patch_id}")));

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
        let moved = self.runtime.get_stage_tab_mut(tab_id).map(|record| {
            let prev = record.project;
            record.project = project;
            (record.pane, prev)
        });
        let Some((pane, prev_project)) = moved else {
            return Ok(());
        };
        let moved_active_out = prev_project != project
            && self.runtime.get_active_stage_tab(pane) == Some(tab_id)
            && project != self.runtime.active_stage;
        if moved_active_out {
            self.suspend_active_stage_tab(pane, turn)?;
            if let Some(next_tab) = self
                .runtime
                .stage_tabs
                .iter()
                .rev()
                .find(|rec| rec.pane == pane && rec.project == self.runtime.active_stage)
                .map(|rec| rec.tab_id)
            {
                self.runtime.set_active_stage_tab(pane, next_tab);
                self.set_stage_tab_active(next_tab, true, turn)?;
            }
        }

        self.publish_snapshot(turn)
    }

    fn close_project_stage_tabs(
        &mut self,
        pane: PaneId,
        project: StageId,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let to_close: Vec<StageTabId> = self
            .runtime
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

    fn hydrate_stage_tab(&self, tab_id: StageTabId, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Some(record) = self.runtime.get_stage_tab(tab_id) else {
            return Ok(());
        };
        let StandaloneStagePhase::Ready { patch_stage, inbox_stage, .. } = &record.phase else {
            return Ok(());
        };
        match record.tab_kind {
            StageTabKind::Patch(patch_id) => {
                if let Some(actor) = patch_stage {
                    turn.to(*actor).send(&SubscribePatchActions)?;
                    turn.to(*actor).send(&WatchPatch { patch_id })?;
                    if let Some(payload) = self.runtime.patch_payload(patch_id) {
                        turn.to(*actor).send(payload)?;
                    }
                }
            }
            StageTabKind::Inbox => {
                if let Some(actor) = inbox_stage {
                    turn.to(*actor).send(&SubscribeInboxActions)?;
                    if let ColonyBinding::Bound(colony) = self.runtime.colony {
                        turn.to(*actor).send(&GrantColony { colony })?;
                    }
                }
            }
            StageTabKind::Standalone => {}
        }

        Ok(())
    }

    fn hydrate_open_inbox_tabs(&self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let matching: Vec<StageTabId> = self
            .runtime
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

    fn hydrate_open_patch_tabs(&self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let matching: Vec<StageTabId> = self
            .runtime
            .stage_tabs
            .iter()
            .filter(|tab| matches!(tab.tab_kind, StageTabKind::Patch(_)))
            .map(|tab| tab.tab_id)
            .collect();
        for tab_id in matching {
            self.hydrate_stage_tab(tab_id, turn)?;
        }

        Ok(())
    }

    fn select_standalone_stage_tab(
        &mut self,
        pane: PaneId,
        tab_id: StageTabId,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        if self.runtime.get_stage_tab(tab_id).is_none() {
            return Ok(());
        }
        self.suspend_active_slot(pane, turn)?;
        if let Some(prev) = self.runtime.get_active_stage_tab(pane) {
            if prev != tab_id {
                self.set_stage_tab_active(prev, false, turn)?;
            }
        }
        self.runtime.set_active_stage_tab(pane, tab_id);
        self.set_stage_tab_active(tab_id, true, turn)?;

        self.publish_snapshot(turn)
    }

    fn close_standalone_stage_tab(
        &mut self,
        pane: PaneId,
        tab_id: StageTabId,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        if self.runtime.get_active_stage_tab(pane) == Some(tab_id) {
            self.runtime.remove_active_stage_tab(pane);
        }
        if let Some(removed) = self.runtime.remove_stage_tab(tab_id) {
            if let Some(actor_path) = removed.phase.actor_path() {
                turn.to(path::<StageBus>(())).send(&UnclaimStageActor { actor: actor_path.clone() })?;
            }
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
        let Some(record) = self.runtime.get_stage_tab_mut(tab_id) else {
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
        let Some(record) = self.runtime.get_stage_tab_mut(tab_id) else {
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

    fn finalize_stage_tab_ready(
        &mut self,
        tab_id: StageTabId,
        subscriber: StageSubscriber,
        actor_path: ActorPath,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let pending_report = self
            .runtime
            .pending_stage_reports
            .iter()
            .position(|item| item.path == actor_path)
            .map(|idx| self.runtime.pending_stage_reports.swap_remove(idx).report);

        let mut active_now = false;
        let mut paused_now = false;
        if let Some(record) = self.runtime.get_stage_tab_mut(tab_id) {
            record.phase = StandaloneStagePhase::Ready {
                actor: subscriber.actor,
                playback: subscriber.playback,
                patch_stage: subscriber.patch_stage,
                inbox_stage: subscriber.inbox_stage,
                actor_path,
            };
            record.supports_playback = subscriber.playback.is_some();
            active_now = record.active;
            paused_now = record.paused;
            if let Some(report) = pending_report {
                Self::apply_stage_report_to_record(record, &report);
            }
        }

        turn.to(subscriber.actor).send(&StageControl::SetThemeDark(self.runtime.theme_dark))?;
        turn.to(subscriber.actor).send(&StageControl::SetActive(active_now))?;
        if paused_now {
            if let Some(target) = subscriber.playback {
                turn.to(target).send(&StagePlayback::SetPaused(true))?;
            }
        }
        self.hydrate_stage_tab(tab_id, turn)?;

        self.publish_snapshot(turn)
    }

    fn handle_stage_changed(&mut self, next_stage: StageId, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if self.runtime.active_stage == next_stage {
            return Ok(());
        }
        self.runtime.active_stage = next_stage;
        let tabs_to_unpin: Vec<StageTabId> = self
            .runtime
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

    fn build_snapshot(&self) -> ViewerSnapshot {
        let active_stage_tab = self.runtime.get_active_stage_tab(PaneId::PRIMARY);
        let open_stages = self
            .runtime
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

        let active_slot = self.runtime.get_active_slot(PaneId::PRIMARY).and_then(|active| {
            let slot = self.runtime.get_warm_slot(active.tab_id)?;
            let active_key = self.runtime.get_active_file(PaneId::PRIMARY)?;
            let supports_probe_pin = self
                .runtime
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

        let active_target = self.runtime.get_active_file(PaneId::PRIMARY).and_then(|key| {
            let entry = self.runtime.get_open_file(key)?;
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
        for stage in &self.runtime.deployed_stages {
            if let StageInputKind::BlobKind(name) = &stage.input {
                known_kinds.insert(name.clone());
            }
        }

        ViewerSnapshot {
            revision: self.runtime.revision,
            stages: self.runtime.deployed_stages.clone(),
            open_stages,
            active_stage_tab,
            registered: self.runtime.registry.specs(),
            known_kinds: known_kinds.into_iter().collect(),
            defaults: self.runtime.prefs.defaults().to_vec(),
            active_slot,
            active_target,
        }
    }

    fn sync_stage_covered<S: aethereal_actor::Guard<Self>>(
        &mut self,
        snapshot: &ViewerSnapshot,
        turn: &mut Turn<'_, Self, S>,
    ) -> Result<(), Fault> {
        let covered = snapshot.active_pin().is_some();
        if covered != self.runtime.last_covered_sent {
            self.runtime.last_covered_sent = covered;
            turn.to(path::<StageBus>(())).send(&StageBusCommand::SetStageCovered(covered))?;
        }

        Ok(())
    }

    fn publish_snapshot<S: aethereal_actor::Guard<Self>>(&mut self, turn: &mut Turn<'_, Self, S>) -> Result<(), Fault> {
        if matches!(self.runtime.seeded_snapshot, SeededSnapshot::Seeded(_)) {
            return Ok(());
        }
        self.runtime.revision = self.runtime.revision.saturating_add(1);
        let snapshot = self.build_snapshot();
        self.sync_stage_covered(&snapshot, turn)?;
        turn.to(&self.runtime.subscribers).send(&snapshot)?;

        Ok(())
    }

    fn finish_unresolved(&mut self, job: InspectJob, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let inspected = fallback_inspected_for_path(&job.path);
        self.finish_inspect(job, inspected, None, turn)
    }

    fn maybe_load_stage_set(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if self.runtime.stage_loading == StageLoading::Publishing {
            return Ok(());
        }
        let ActiveStagesHead::At(target) = self.runtime.latest_stage_set else {
            return Ok(());
        };
        if self.runtime.loaded_stage_set == ActiveStagesHead::At(target) {
            return Ok(());
        }
        self.runtime.loaded_stage_set = ActiveStagesHead::At(target);
        self.runtime.stage_loading = StageLoading::Reading;
        self.runtime.stage_set_generation = self.runtime.stage_set_generation.saturating_add(1);
        let generation = self.runtime.stage_set_generation;
        self.runtime.pending_stage_bundles_remaining = 0;
        self.runtime.pending_stage_bundles.clear();
        self.runtime.unpublished_stage_modules.clear();
        turn.to(path::<Journal>(()))
            .ask(&ReadArtifact { digest: target.digest() }, &ReadingArtifact::StageSet { generation })?;

        Ok(())
    }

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
        self.runtime.pending_stage_bundles.push(LoadedStageBundle { key, stages: manifest.stages });

        if self.runtime.published_stage_modules.get(&key) == Some(&module) {
            return;
        }
        match turn.put(wasm) {
            Ok(wasm) => self.runtime.unpublished_stage_modules.push(UnpublishedStageModule { key, module, wasm }),
            Err(refused) => {
                turn.log(Level::Warn, format_args!("stage bundle `{key}` was not published: {refused:?}"));
            }
        }
    }

    fn publish_stage_set(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if self.runtime.unpublished_stage_modules.is_empty() {
            self.finish_stage_set_load(turn)?;
            return self.settle_stage_set(turn);
        }
        self.runtime.unpublished_stage_modules.sort_by_key(|unpublished| unpublished.key);
        self.runtime.stage_loading = StageLoading::Publishing;
        turn.to(path::<Library>(())).ask(&Defaults { modules: Vec::new() }, &OpeningLibrary)?;

        Ok(())
    }

    fn publish_next_stage_module(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Some(UnpublishedStageModule { key, module, wasm }) = self.runtime.unpublished_stage_modules.pop() else {
            self.finish_stage_set_load(turn)?;
            self.maybe_load_stage_set(turn)?;
            return self.settle_stage_set(turn);
        };
        let publish = PublishBytes { modules: vec![wasm] };
        turn.to(path::<Library>(())).ask(&publish, &PublishingStageModule { key, module })?;

        Ok(())
    }

    fn settle_stage_set(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if self.runtime.stage_set_waiters.is_empty() {
            return Ok(());
        }
        let busy = self.runtime.stage_loading != StageLoading::Idle
            || self.runtime.loaded_stage_set != self.runtime.latest_stage_set;
        if busy {
            return Ok(());
        }

        let reached = self.runtime.genesis_reached_seq;
        let waiters = mem::take(&mut self.runtime.stage_set_waiters);
        let mut remaining = Vec::new();
        for waiter in waiters {
            if waiter.through <= reached {
                turn.answer(waiter.held, &StageSetSettled)?;
            } else {
                remaining.push(waiter);
            }
        }
        self.runtime.stage_set_waiters = remaining;

        if !self.runtime.stage_set_waiters.is_empty() && self.runtime.waiter_probe == WaiterProbePhase::Idle {
            let through = self.runtime.stage_set_waiters.iter().map(|waiter| waiter.through).fold(Seq::ZERO, Seq::max);
            self.runtime.waiter_probe = WaiterProbePhase::AwaitingBarrier;
            turn.to(path::<Reactors>(())).ask(&AwaitBarrier { through }, &AwaitingBarrier { through })?;
        }

        Ok(())
    }

    fn finish_stage_set_load(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.runtime.stage_loading = StageLoading::Idle;
        self.runtime.pending_stage_bundles.sort_by(|a, b| a.key.as_str().cmp(b.key.as_str()));
        let mut deployed_stages = Vec::new();
        let mut viewer_specs = Vec::new();
        let mut seen_kinds = BTreeSet::new();
        for bundle in self.runtime.pending_stage_bundles.drain(..) {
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
        self.runtime.deployed_stages = deployed_stages;
        self.runtime.registry.replace_stage_set_specs(viewer_specs);
        self.runtime.registry_generation = self.runtime.registry_generation.saturating_add(1);
        self.publish_snapshot(turn)?;

        let active_jobs: Vec<InspectJob> = self
            .runtime
            .open_files
            .iter()
            .map(|rec| InspectJob {
                pane: rec.key.pane,
                stage: rec.key.stage,
                head: rec.entry.head.clone(),
                path: rec.key.path.clone(),
                activate: self.runtime.get_active_file(rec.key.pane) == Some(&rec.key),
            })
            .collect();
        for job in active_jobs {
            self.begin_inspect(job, turn)?;
        }

        Ok(())
    }

    pub fn handle_begin(config: ViewersConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        let (prefs, prefs_file) = Self::open_prefs(config.prefs_path, turn);
        let mut registry = ViewerRegistry::new();
        registry.register_all(config.initial_specs);

        let mut watches = ViewersWatches::default();
        let _ = watches.genesis.watch(GenesisQuery::Current, turn, ViewersWatch::Genesis)?;
        let _ = watches.branch.watch(BranchQuery::All, turn, ViewersWatch::Branch)?;
        let _ = watches.review.watch(ReviewQuery::Summary, turn, ViewersWatch::Review)?;

        turn.to(path::<StageBus>(())).send(&SubscribeObserver)?;
        if let ColonyBinding::Bound(colony) = config.colony {
            turn.to(colony).send(&SubscribeColony)?;
        }
        turn.to(path::<Screens<D>>(())).send(&BoardSubscribe)?;

        let runtime =
            ViewersRuntime { colony: config.colony, prefs_file, registry, prefs, watches, ..ViewersRuntime::default() };

        Ok(Self { runtime: Ephemeral::new(runtime), board: PhantomData })
    }

    pub fn handle_subscribe_viewers(&mut self, turn: &mut Turn<'_, Self, Speaks<ViewerHearing>>) -> Result<(), Fault> {
        let who = *turn.from();
        if self.runtime.subscribers.subscribe(turn, who) {
            let snapshot = self.handle_read_snapshot();
            turn.to(who).send(&snapshot)?;
        }

        Ok(())
    }

    pub fn handle_unsubscribe_viewers(&mut self, turn: &Turn<'_, Self>) {
        self.runtime.subscribers.unsubscribe(*turn.from());
    }

    /// Actions recorded directly by [`Viewers`] while running under a test [`SeedViewerSnapshot`].
    #[must_use]
    pub fn recorded_actions(&self) -> &[ViewerAction] {
        match &self.runtime.seeded_snapshot {
            SeededSnapshot::Seeded(seeded) => seeded.actions.as_slice(),
            SeededSnapshot::Live => &[],
        }
    }

    /// Pin-probe coordinates recorded directly by [`Viewers`] while running under a test [`SeedViewerSnapshot`].
    pub fn recorded_probe_points(&self) -> &[Vec2] {
        match &self.runtime.seeded_snapshot {
            SeededSnapshot::Seeded(seeded) => seeded.probe_points.as_slice(),
            SeededSnapshot::Live => &[],
        }
    }

    pub fn handle_read_snapshot(&self) -> ViewerSnapshot {
        match &self.runtime.seeded_snapshot {
            SeededSnapshot::Seeded(seeded) => seeded.snapshot.clone(),
            SeededSnapshot::Live => self.build_snapshot(),
        }
    }

    pub fn handle_seed_snapshot(&mut self, seed: SeedViewerSnapshot, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let (actions, probe_points) = match core::mem::take(&mut self.runtime.seeded_snapshot) {
            SeededSnapshot::Seeded(seeded) => (seeded.actions, seeded.probe_points),
            SeededSnapshot::Live => (Vec::new(), Vec::new()),
        };
        let snapshot = seed.snapshot;
        self.runtime.seeded_snapshot = SeededSnapshot::Seeded(Box::new(SeededState {
            snapshot: snapshot.clone(),
            probe_reply: seed.probe_reply,
            actions,
            probe_points,
        }));
        self.sync_stage_covered(&snapshot, turn)?;
        turn.to(&self.runtime.subscribers).send(&snapshot)?;

        Ok(())
    }

    pub fn handle_action(&mut self, action: ViewerAction, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if let SeededSnapshot::Seeded(seeded) = &mut self.runtime.seeded_snapshot {
            seeded.actions.push(action);
            return Ok(());
        }
        match action {
            ViewerAction::OpenFile { pane, stage, head, path } => {
                self.begin_inspect(InspectJob { pane, stage, head, path, activate: true }, turn)?;
            }
            ViewerAction::SelectViewer { pane, stage, path, viewer } => {
                let key = OpenFileKey { pane, stage, path: path.clone() };
                if !self.runtime.registry.is_available(stage, &viewer) {
                    return Ok(());
                }
                let prev = self.runtime.get_open_file(&key).map(|entry| (entry.tab_id, entry.selected.clone()));
                self.runtime.prefs.set_file_choice(stage, path, viewer.clone());
                self.persist_prefs(turn)?;

                let switched = prev.as_ref().is_some_and(|(_, old)| *old != viewer);
                let new_tab_id = if switched {
                    Some(self.runtime.alloc_tab_id())
                } else {
                    None
                };

                if let Some(entry) = self.runtime.get_open_file_mut(&key) {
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
                if self.runtime.get_active_file(pane) == Some(&key) {
                    self.activate_pane_target(pane, turn)?;
                }
                self.publish_snapshot(turn)?;
            }
            ViewerAction::SetDefault { scope, matcher, viewer } => {
                self.runtime.prefs.set_default(scope, matcher, viewer);
                self.persist_prefs(turn)?;
                self.publish_snapshot(turn)?;
            }
            ViewerAction::ClearDefault { scope, matcher } => {
                if self.runtime.prefs.clear_default(scope, &matcher) {
                    self.persist_prefs(turn)?;
                    self.publish_snapshot(turn)?;
                }
            }
            ViewerAction::CloseFile { pane, stage, path } => {
                let key = OpenFileKey { pane, stage, path };
                let removed = self.runtime.remove_open_file(&key);
                if self.runtime.get_active_file(pane) == Some(&key) {
                    self.runtime.remove_active_file(pane);
                    self.suspend_active_slot(pane, turn)?;
                }
                if let Some(entry) = removed {
                    self.force_unpin_slot(entry.tab_id, turn)?;
                }
                self.publish_snapshot(turn)?;
            }
            ViewerAction::DeactivatePane { pane } => {
                self.suspend_active_slot(pane, turn)?;
                self.suspend_active_stage_tab(pane, turn)?;
                self.publish_snapshot(turn)?;
            }
            ViewerAction::OpenStage { pane, project, actor_kind } => {
                self.open_standalone_stage(pane, project, actor_kind, turn)?;
            }
            ViewerAction::OpenPatchStage { pane, project, patch_id } => {
                self.open_patch_stage(pane, project, patch_id, turn)?;
            }
            ViewerAction::OpenInboxStage { pane, project } => {
                self.open_inbox_stage(pane, project, turn)?;
            }
            ViewerAction::MoveStageTab { tab_id, project } => {
                self.move_stage_tab(tab_id, project, turn)?;
            }
            ViewerAction::CloseProjectStageTabs { pane, project } => {
                self.close_project_stage_tabs(pane, project, turn)?;
            }
            ViewerAction::SelectStageTab { pane, tab_id } => {
                self.select_standalone_stage_tab(pane, tab_id, turn)?;
            }
            ViewerAction::CloseStageTab { pane, tab_id } => {
                self.close_standalone_stage_tab(pane, tab_id, turn)?;
            }
            ViewerAction::ControlStageTab { pane: _, tab_id, control } => {
                self.control_standalone_stage_tab(tab_id, control, turn)?;
            }
            ViewerAction::PlaybackStageTab { pane: _, tab_id, playback } => {
                self.playback_standalone_stage_tab(tab_id, playback, turn)?;
            }
            ViewerAction::RegisterSpecs { specs } => {
                self.runtime.registry.register_all(specs);
                self.runtime.registry_generation = self.runtime.registry_generation.saturating_add(1);
                self.publish_snapshot(turn)?;
            }
            ViewerAction::SetViewport(viewport) => {
                self.runtime.viewport = viewport;
                let rect = viewport.as_option();
                let active_tabs: Vec<StageTabId> = self.runtime.active_slots.iter().map(|item| item.tab_id).collect();
                for tab_id in active_tabs {
                    if let Some(slot) = self.runtime.get_warm_slot(tab_id) {
                        if let WarmSlotPhase::Ready { actor, .. } = &slot.phase {
                            turn.to(*actor).send(&SetViewerRect { rect })?;
                        }
                    }
                }
            }
            ViewerAction::SetActiveStage(stage) => {
                self.handle_stage_changed(stage, turn)?;
            }
            ViewerAction::SetThemeDark(dark) => {
                self.runtime.theme_dark = dark;
                let targets: Vec<ProtocolRef<StageActor>> = self
                    .runtime
                    .stage_tabs
                    .iter()
                    .filter_map(|rec| match &rec.phase {
                        StandaloneStagePhase::Ready { actor, .. } => Some(*actor),
                        _ => None,
                    })
                    .collect();
                for actor in targets {
                    turn.to(actor).send(&StageControl::SetThemeDark(dark))?;
                }
            }
        }

        Ok(())
    }

    pub fn handle_probe_active_pin(
        &mut self,
        request: ProbeActiveViewerPin,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Reply<ProbePinReply>, Fault> {
        if let SeededSnapshot::Seeded(seeded) = &mut self.runtime.seeded_snapshot {
            seeded.probe_points.push(request.point);
            return Ok(Reply::Now(seeded.probe_reply.clone()));
        }
        let target_actor = self.runtime.get_active_slot(request.pane).cloned().and_then(|active_slot| {
            let spec = self.runtime.registry.find_visible(self.runtime.active_stage, &active_slot.kind)?;
            if !spec.supports_probe_pin {
                return None;
            }
            let slot = self.runtime.get_warm_slot(active_slot.tab_id)?;
            if !slot.active {
                return None;
            }
            match slot.phase {
                WarmSlotPhase::Ready { actor, .. } => Some(actor),
                _ => None,
            }
        });
        let Some(actor) = target_actor else {
            return Ok(Reply::Now(ProbePinReply::empty()));
        };

        let request_id = self.runtime.next_probe_id;
        self.runtime.next_probe_id = self.runtime.next_probe_id.saturating_add(1);
        let (held, later) = turn.hold();
        self.runtime.pending_probes.insert(request_id, PendingViewerProbe { held });

        let due = turn.now() + Duration::from_millis(u64::from(PROBE_PIN_DEADLINE_MILLIS));
        turn.to(actor).within(due).ask(&ProbePin { point: request.point }, &ProbingViewerPin { request_id })?;

        Ok(Reply::Later(later))
    }

    pub fn handle_viewer_pin_probed(
        &mut self,
        ctx: ProbingViewerPin,
        answered: Answered<ProbePinReply>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(pending) = self.runtime.pending_probes.remove(&ctx.request_id) else {
            return Ok(());
        };
        let reply = match answered {
            Answered::Yes(reply) => reply.sanitized(),
            Answered::No(_) => ProbePinReply::empty(),
        };
        turn.answer(pending.held, &reply)?;

        Ok(())
    }

    pub fn handle_subscribe_viewer(
        &mut self,
        msg: SubscribeViewer,
        turn: &mut Turn<'_, Self, Speaks<ViewerActor>>,
    ) -> Result<(), Fault> {
        let who = *turn.from();
        let Some(actor_path) = turn.path_of(who.into()) else {
            return Ok(());
        };
        turn.watch(who);

        let matching_tab =
            self.runtime.warm_slots.iter().find(|slot| slot.pin_name == msg.pin_name).map(|slot| slot.tab_id);
        if let Some(tab_id) = matching_tab {
            if let Some(slot) = self.runtime.get_warm_slot_mut(tab_id) {
                slot.phase = WarmSlotPhase::Ready { actor: who, actor_path };
            }
            let viewport = self.runtime.viewport.as_option();
            let slot_snapshot = self.runtime.get_warm_slot(tab_id).map(|slot| {
                let needs_open = slot.desired.is_some() && slot.desired != slot.loaded;
                (slot.active, slot.kind.clone(), needs_open, slot.desired.clone(), slot.loaded.clone())
            });
            if let Some((active, actor_kind, needs_open, desired, loaded)) = slot_snapshot {
                turn.to(who).send(&SetViewerRect { rect: viewport })?;
                turn.to(who).send(&SetViewerActive { active })?;
                if needs_open {
                    if let Some(target) = desired {
                        let reason = match &loaded {
                            Some(prev) if prev.stage == target.stage && prev.path == target.path => {
                                OpenReason::BranchUpdated
                            }
                            _ => OpenReason::Initial,
                        };
                        let saved_bytes = match reason {
                            OpenReason::Initial => self
                                .runtime
                                .prefs
                                .saved_state(target.stage, &target.path, &actor_kind)
                                .and_then(|raw| turn.put(raw).ok()),
                            OpenReason::BranchUpdated => None,
                        };
                        turn.to(who).send(&OpenTarget {
                            mount: target.target.mount.clone(),
                            path: target.target.path.clone(),
                            kind: target.target.kind,
                            reason,
                            saved_state: saved_bytes,
                        })?;
                        if let Some(slot_mut) = self.runtime.get_warm_slot_mut(tab_id) {
                            slot_mut.loaded = Some(target);
                        }
                    }
                }
            }
            self.publish_snapshot(turn)?;
        } else {
            self.runtime.pending_attaches.retain(|item| item.pin_name != msg.pin_name && item.path != actor_path);
            self.runtime.pending_attaches.push(PendingAttach { pin_name: msg.pin_name, actor: who, path: actor_path });
        }

        Ok(())
    }

    pub fn handle_save_viewer_state(&mut self, save: &SaveViewerState, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let raw_bytes = turn.read(&save.state);
        if raw_bytes.len() > MAX_VIEWER_STATE_BYTES {
            return Ok(());
        }
        let sender = *turn.from();
        let Some(actor_path) = turn.path_of(sender) else {
            return Ok(());
        };
        let owner = self.runtime.warm_slots.iter().find_map(|slot| {
            let slot_path = match &slot.phase {
                WarmSlotPhase::Ready { actor_path: path, .. } | WarmSlotPhase::WaitingAttach { actor_path: path } => {
                    Some(path)
                }
                WarmSlotPhase::Pinning => None,
            };
            if slot_path == Some(&actor_path) {
                let stage = slot
                    .loaded
                    .as_ref()
                    .or(slot.desired.as_ref())
                    .map_or(self.runtime.active_stage, |target| target.stage);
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
        if self.runtime.prefs.put_saved_state(stage, saved_path, actor_kind, raw_bytes) {
            self.persist_prefs(turn)?;
        }

        Ok(())
    }

    pub fn handle_offer_viewers(
        &mut self,
        offer: OfferViewers,
        turn: &mut Turn<'_, Self>,
    ) -> Result<ViewersOffered, Fault> {
        let sender = *turn.from();
        if turn.path_of(sender).is_none() {
            return Ok(ViewersOffered::Refused(Str::from_static("viewer offer sender identity is unavailable")));
        }
        for spec in &offer.specs {
            if spec.label.as_str().trim().is_empty() {
                return Ok(ViewersOffered::Refused(Str::from_static("viewer spec label must not be empty")));
            }
            if spec.matchers.is_empty() {
                return Ok(ViewersOffered::Refused(Str::from_static("viewer spec must declare at least one matcher")));
            }
        }
        let count = u32::try_from(offer.specs.len()).unwrap_or(u32::MAX);
        self.runtime.registry.register_all(offer.specs);
        self.runtime.registry_generation = self.runtime.registry_generation.saturating_add(1);
        self.publish_snapshot(turn)?;

        Ok(ViewersOffered::Accepted { count })
    }

    pub fn handle_subscribe_stage(&mut self, turn: &mut Turn<'_, Self, crate::SubscribesStage>) -> Result<(), Fault> {
        let subscriber = *turn.from();
        let Some(actor_path) = turn.path_of(subscriber.actor.into()) else {
            return Ok(());
        };

        let matching = self.runtime.stage_tabs.iter().find_map(|rec| match &rec.phase {
            StandaloneStagePhase::Claiming { actor_path: expected, .. } if expected == &actor_path => {
                Some((rec.tab_id, true))
            }
            StandaloneStagePhase::WaitingAttach { actor_path: expected }
            | StandaloneStagePhase::Ready { actor_path: expected, .. }
                if expected == &actor_path =>
            {
                Some((rec.tab_id, false))
            }
            _ => None,
        });

        if let Some((tab_id, is_claiming)) = matching {
            turn.watch(subscriber.actor);
            if is_claiming {
                if let Some(record) = self.runtime.get_stage_tab_mut(tab_id) {
                    record.phase = StandaloneStagePhase::Claiming {
                        actor_path,
                        attached: PendingStageAttachment::Attached(subscriber),
                    };
                }
                return Ok(());
            }

            let pending_report = self
                .runtime
                .pending_stage_reports
                .iter()
                .position(|item| item.path == actor_path)
                .map(|idx| self.runtime.pending_stage_reports.swap_remove(idx).report);
            let mut active_now = false;
            let mut paused_now = false;
            let mut hydrate = None;
            if let Some(record) = self.runtime.get_stage_tab_mut(tab_id) {
                record.phase = StandaloneStagePhase::Ready {
                    actor: subscriber.actor,
                    playback: subscriber.playback,
                    patch_stage: subscriber.patch_stage,
                    inbox_stage: subscriber.inbox_stage,
                    actor_path,
                };
                record.supports_playback = subscriber.playback.is_some();
                active_now = record.active;
                paused_now = record.paused;
                if let Some(report) = pending_report {
                    Self::apply_stage_report_to_record(record, &report);
                }
                hydrate = Some(record.tab_kind);
            }
            turn.to(subscriber.actor).send(&StageControl::SetThemeDark(self.runtime.theme_dark))?;
            turn.to(subscriber.actor).send(&StageControl::SetActive(active_now))?;
            if paused_now {
                if let Some(target) = subscriber.playback {
                    turn.to(target).send(&StagePlayback::SetPaused(true))?;
                }
            }
            if let Some(tab_kind) = hydrate {
                match tab_kind {
                    StageTabKind::Patch(patch_id) => {
                        if let Some(actor) = subscriber.patch_stage {
                            turn.to(actor).send(&SubscribePatchActions)?;
                            turn.to(actor).send(&WatchPatch { patch_id })?;
                            if let Some(payload) = self.runtime.patch_payload(patch_id) {
                                turn.to(actor).send(payload)?;
                            }
                        }
                    }
                    StageTabKind::Inbox => {
                        if let Some(actor) = subscriber.inbox_stage {
                            turn.to(actor).send(&SubscribeInboxActions)?;
                        }
                    }
                    StageTabKind::Standalone => {}
                }
            }

            return self.publish_snapshot(turn);
        }

        let has_pinning_tab =
            self.runtime.stage_tabs.iter().any(|rec| matches!(rec.phase, StandaloneStagePhase::Pinning));
        if has_pinning_tab {
            turn.watch(subscriber.actor);
            self.runtime.pending_stage_attaches.retain(|item| item.path != actor_path);
            self.runtime.pending_stage_attaches.push(PendingStageAttach { subscriber, path: actor_path });
        }

        Ok(())
    }

    pub fn handle_publish_stage_state(
        &mut self,
        report: PublishStageState,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let sender = *turn.from();
        let Some(actor_path) = turn.path_of(sender) else {
            return Ok(());
        };
        let matching_tab = self
            .runtime
            .stage_tabs
            .iter()
            .find(|rec| rec.phase.actor_path() == Some(&actor_path))
            .map(|rec| rec.tab_id);

        if let Some(tab_id) = matching_tab {
            if let Some(record) = self.runtime.get_stage_tab_mut(tab_id) {
                Self::apply_stage_report_to_record(record, &report);
            }
            return self.publish_snapshot(turn);
        }

        let keep_pending = self.runtime.pending_stage_attaches.iter().any(|item| item.path == actor_path)
            || self.runtime.stage_tabs.iter().any(|rec| matches!(rec.phase, StandaloneStagePhase::Pinning));
        if keep_pending {
            self.runtime.pending_stage_reports.retain(|item| item.path != actor_path);
            self.runtime.pending_stage_reports.push(PendingStageReport { path: actor_path, report });
        }

        Ok(())
    }

    pub fn handle_stage_actor_claimed(
        &mut self,
        ctx: ClaimingStageTab,
        _answered: Answered<StageActorClaimed>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let transition = self.runtime.get_stage_tab_mut(ctx.tab_id).and_then(|record| {
            let StandaloneStagePhase::Claiming { actor_path, attached } = &record.phase else {
                return None;
            };
            let actor_path = actor_path.clone();
            match attached.clone() {
                PendingStageAttachment::Attached(subscriber) => Some((actor_path, Some(subscriber))),
                PendingStageAttachment::Pending => {
                    record.phase = StandaloneStagePhase::WaitingAttach { actor_path: actor_path.clone() };
                    Some((actor_path, None))
                }
            }
        });

        let Some((actor_path, attached)) = transition else {
            return Ok(());
        };
        if let Some(subscriber) = attached {
            self.finalize_stage_tab_ready(ctx.tab_id, subscriber, actor_path, turn)?;
        }

        Ok(())
    }

    pub fn handle_await_stage_set(
        &mut self,
        AwaitStageSet { through }: AwaitStageSet,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Reply<StageSetSettled>, Fault> {
        let idle = self.runtime.stage_loading == StageLoading::Idle
            && self.runtime.loaded_stage_set == self.runtime.latest_stage_set;
        if through <= self.runtime.genesis_reached_seq && idle {
            return Ok(Reply::Now(StageSetSettled));
        }

        let (held, later) = turn.hold();
        self.runtime.stage_set_waiters.push(StageSetWaiter { held, through });
        self.settle_stage_set(turn)?;

        Ok(Reply::Later(later))
    }

    pub fn handle_view_watched(
        &mut self,
        which: ViewersWatch,
        answered: Answered<ViewWatched>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        match which {
            ViewersWatch::Genesis(ticket) => {
                let _ = self.runtime.watches.genesis.on_watched(ticket, answered, turn)?;
                if let WatchState::Ready { seq, value } = self.runtime.watches.genesis.state() {
                    let seq = *seq;
                    let snapshot = value.clone();
                    self.apply_genesis_snapshot(&snapshot, seq, turn)?;
                }
            }
            ViewersWatch::Branch(ticket) => {
                let _ = self.runtime.watches.branch.on_watched(ticket, answered, turn)?;
                match self.runtime.watches.branch.state() {
                    WatchState::Ready { seq, value } => {
                        let seq = *seq;
                        let snapshot = value.clone();
                        self.apply_branch_snapshot(&snapshot, seq, turn)?;
                    }
                    WatchState::NotDeployed | WatchState::Faulted => {
                        self.flush_queued_opens(turn)?;
                    }
                    WatchState::Idle | WatchState::Pending => {}
                }
            }
            ViewersWatch::Review(ticket) => {
                let _ = self.runtime.watches.review.on_watched(ticket, answered, turn)?;
                if matches!(self.runtime.watches.review.state(), WatchState::Ready { .. }) {
                    self.on_review_watch_changed();
                }
            }
        }
        self.ensure_view_waiters(turn)
    }

    pub fn handle_view_updated(&mut self, updated: &ViewUpdated, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if self.runtime.watches.genesis.on_updated(updated, turn) {
            if let WatchState::Ready { seq, value } = self.runtime.watches.genesis.state() {
                let seq = *seq;
                let snapshot = value.clone();
                self.apply_genesis_snapshot(&snapshot, seq, turn)?;
            }
        }
        if self.runtime.watches.branch.on_updated(updated, turn) {
            if let WatchState::Ready { seq, value } = self.runtime.watches.branch.state() {
                let seq = *seq;
                let snapshot = value.clone();
                self.apply_branch_snapshot(&snapshot, seq, turn)?;
            }
        }
        if self.runtime.watches.review.on_updated(updated, turn) {
            self.on_review_watch_changed();
        }

        self.ensure_view_waiters(turn)
    }

    pub fn handle_view_available(
        &mut self,
        which: AwaitingView,
        answered: Answered<ViewAvailable>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        match which {
            AwaitingView::Genesis => self.runtime.genesis_await = ViewAwaitPhase::Idle,
            AwaitingView::Branch => self.runtime.branch_await = ViewAwaitPhase::Idle,
            AwaitingView::Review => self.runtime.review_await = ViewAwaitPhase::Idle,
        }
        let Answered::Yes(ViewAvailable::Ready) = answered else {
            return Ok(());
        };
        match which {
            AwaitingView::Genesis => {
                let _ = self.runtime.watches.genesis.watch(GenesisQuery::Current, turn, ViewersWatch::Genesis)?;
            }
            AwaitingView::Branch => {
                let _ = self.runtime.watches.branch.watch(BranchQuery::All, turn, ViewersWatch::Branch)?;
            }
            AwaitingView::Review => {
                let _ = self.runtime.watches.review.watch(ReviewQuery::Summary, turn, ViewersWatch::Review)?;
            }
        }

        Ok(())
    }

    pub fn handle_barrier_reached(
        &mut self,
        ctx: AwaitingBarrier,
        answered: Answered<BarrierReached>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let reached = match answered {
            Answered::Yes(BarrierReached { barrier }) => barrier.max(ctx.through),
            Answered::No(_) => {
                self.runtime.waiter_probe = WaiterProbePhase::Idle;
                self.runtime.genesis_reached_seq = self.runtime.genesis_reached_seq.max(ctx.through);
                return self.settle_stage_set(turn);
            }
        };
        let Ok(query_bytes) = to_bare(&GenesisQuery::Current) else {
            self.runtime.waiter_probe = WaiterProbePhase::Idle;
            self.runtime.genesis_reached_seq = self.runtime.genesis_reached_seq.max(reached);
            return self.settle_stage_set(turn);
        };
        let Ok(query) = turn.put(query_bytes) else {
            self.runtime.waiter_probe = WaiterProbePhase::Idle;
            self.runtime.genesis_reached_seq = self.runtime.genesis_reached_seq.max(reached);
            return self.settle_stage_set(turn);
        };
        self.runtime.waiter_probe = WaiterProbePhase::QueryingGenesis;
        let request = QueryView { view: GenesisView::NAME, query };
        turn.to(path::<Reactors>(())).ask(&request, &QueryingGenesisForWaiters { barrier: reached })?;

        Ok(())
    }

    pub fn handle_genesis_queried(
        &mut self,
        ctx: QueryingGenesisForWaiters,
        answered: Answered<ViewQueried>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        self.runtime.waiter_probe = WaiterProbePhase::Idle;
        if let Answered::Yes(ViewQueried::Answer { payload, .. }) = answered {
            if let Ok(snapshot) = from_bare::<GenesisSnapshot>(turn.read(&payload)) {
                return self.apply_genesis_snapshot(&snapshot, ctx.barrier, turn);
            }
        }
        self.runtime.genesis_reached_seq = self.runtime.genesis_reached_seq.max(ctx.barrier);

        self.settle_stage_set(turn)
    }

    fn on_review_watch_changed(&mut self) {
        let patch_ids: Vec<u64> = match self.runtime.watches.review.state() {
            WatchState::Ready { value: ReviewAnswer::Summary(summary), .. } => {
                summary.patches.iter().map(|patch| patch.id).collect()
            }
            _ => return,
        };
        self.runtime.cached_review_patch_blobs.clear();
        for patch_id in patch_ids {
            self.runtime.cached_review_patch_blobs.insert(patch_id, patch_diff_blob_for_id(patch_id));
        }
    }

    pub fn handle_stage_hub_snapshot(
        &mut self,
        snapshot: StageHubSnapshot,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        if snapshot.active_stage != self.runtime.active_stage {
            self.handle_stage_changed(snapshot.active_stage, turn)?;
        }
        Ok(())
    }

    pub fn handle_colony_snapshot(&mut self, snapshot: ColonySnapshot, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.runtime.cached_colony_inbox = snapshot.inbox;
        let mut next_colony_patches = BTreeMap::new();
        for entry in snapshot.patches {
            next_colony_patches.insert(entry.patch.patch_id.raw(), load_patch_from_colony(entry));
        }
        let patches_changed = next_colony_patches != self.runtime.cached_colony_patches;
        self.runtime.cached_colony_patches = next_colony_patches;
        if patches_changed {
            self.hydrate_open_patch_tabs(turn)?;
        }
        self.hydrate_open_inbox_tabs(turn)
    }

    pub fn handle_patch_action(&mut self, action: PatchAction, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        match action {
            PatchAction::Apply(apply) => {
                let raw_id = apply.patch_id.raw();
                turn.to(path::<ReviewQueue>(())).send(&ReviewAction::CompletePatch(raw_id))?;
                if let ColonyBinding::Bound(colony) = self.runtime.colony {
                    turn.to(colony).send(&ColonyAction::ResolvePatch { patch_id: apply.patch_id })?;
                }
                self.runtime.cached_patches.remove(&raw_id);
                self.runtime.cached_colony_patches.remove(&raw_id);
                let tabs: Vec<(PaneId, StageTabId)> = self
                    .runtime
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
                turn.to(path::<ReviewQueue>(())).send(&ReviewAction::DiscardPatch(raw_id))?;
                if let ColonyBinding::Bound(colony) = self.runtime.colony {
                    turn.to(colony).send(&ColonyAction::ResolvePatch { patch_id: dismiss.patch_id })?;
                }
                self.runtime.cached_patches.remove(&raw_id);
                self.runtime.cached_colony_patches.remove(&raw_id);
                let tabs: Vec<(PaneId, StageTabId)> = self
                    .runtime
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
                turn.to(path::<ReviewQueue>(())).send(&ReviewAction::RecordAttentionVerdict {
                    patch_id: verdict.patch_id.raw(),
                    frame_id: verdict.frame_id,
                    fingerprint: verdict.fingerprint,
                    verdict: verdict.verdict,
                })?;
            }
        }

        Ok(())
    }

    pub fn handle_inbox_action(&mut self, action: InboxAction, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        match action {
            InboxAction::OpenEntry(open) => {
                if open.kind == InboxEntryKind::Patch {
                    let matched_patch_id = open
                        .primary_link
                        .as_ref()
                        .and_then(|link| {
                            self.runtime
                                .cached_review_patch_blobs
                                .iter()
                                .find(|(_, blob)| **blob == link.blob)
                                .map(|(id, _)| *id)
                                .or_else(|| {
                                    self.runtime
                                        .cached_patches
                                        .iter()
                                        .chain(self.runtime.cached_colony_patches.iter())
                                        .find(|(_, payload)| payload.patch.diff_blob == link.blob)
                                        .map(|(id, _)| *id)
                                })
                        })
                        .or_else(|| {
                            self.runtime
                                .cached_review_patch_blobs
                                .keys()
                                .chain(self.runtime.cached_patches.keys())
                                .chain(self.runtime.cached_colony_patches.keys())
                                .next()
                                .copied()
                        });
                    if let Some(patch_id) = matched_patch_id {
                        let project = self.runtime.active_stage;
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
                if let ColonyBinding::Bound(colony) = self.runtime.colony {
                    turn.to(colony).send(&ColonyAction::ResolveInboxEntry { entry_id: resolve.entry_id })?;
                }
            }
            InboxAction::OpenHumanCode(_) => {
                turn.to(path::<StageBus>(()))
                    .send(&StageBusCommand::ColonyDirective(ColonyDeskDirective::OpenHumanCode))?;
            }
        }

        Ok(())
    }

    pub fn handle_board_event(
        &mut self,
        event: BoardEvent,
        turn: &mut Turn<'_, Self, ActorRef<Screens<D>>>,
    ) -> Result<(), Fault> {
        if let BoardEvent::ScreenEnded { name, faulted, .. } = event {
            if let Some(tab_id) = self.runtime.warm_slots.iter().find(|slot| slot.pin_name == name).map(|s| s.tab_id) {
                if faulted {
                    self.fallback_slot_to_builtin(
                        tab_id,
                        &Str::from_static("Viewer faulted — fell back to raw view"),
                        turn,
                    )?;
                } else {
                    self.runtime.remove_warm_slot(tab_id);
                    self.runtime.active_slots.retain(|item| item.tab_id != tab_id);
                    self.publish_snapshot(turn)?;
                }
                return Ok(());
            }
            if let Some(tab_id) = self.runtime.stage_tabs.iter().find(|tab| tab.pin_name == name).map(|t| t.tab_id) {
                let ended_path =
                    self.runtime.get_stage_tab(tab_id).and_then(|record| record.phase.actor_path().cloned());
                if let Some(actor_path) = ended_path {
                    turn.to(path::<StageBus>(())).send(&UnclaimStageActor { actor: actor_path })?;
                }
                if faulted {
                    if let Some(record) = self.runtime.get_stage_tab_mut(tab_id) {
                        record.fault_notice = Some(Str::from_static("Stage faulted and stopped"));
                        record.active = false;
                        record.phase = StandaloneStagePhase::Pinning;
                    }
                } else {
                    self.runtime.remove_stage_tab(tab_id);
                    self.runtime.active_stage_tabs.retain(|item| item.tab_id != tab_id);
                }
                self.publish_snapshot(turn)?;
            }
        }

        Ok(())
    }

    pub fn handle_target_read(
        &mut self,
        context: ReadingTarget,
        answered: Answered<RangeRead>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let (ReadingTarget::Prefix { job_id } | ReadingTarget::Descriptor { job_id }) = context;
        let Some(inspection) = self.runtime.inspections.remove(&job_id) else {
            return Ok(());
        };
        match (context, answered) {
            (ReadingTarget::Prefix { .. }, Answered::Yes(RangeRead::Read { bytes, .. })) => {
                let known_keys = self.runtime.registry.registered_kind_keys();
                let inspected = inspect_blob_bytes(&inspection.job.path, turn.read(&bytes), &known_keys);
                self.complete_inspection(inspection, ViewerTargetKind::File, inspected, turn)
            }
            (ReadingTarget::Prefix { .. }, Answered::Yes(RangeRead::Missing)) => {
                let list = ListEntries { mount: inspection.mount.clone(), prefix: Some(inspection.path.clone()) };
                self.runtime.inspections.insert(job_id, inspection);
                turn.to(path::<Files>(())).ask(&list, &ListingTarget { job_id })?;
                Ok(())
            }
            (ReadingTarget::Prefix { .. }, _) => self.finish_unresolved(inspection.job, turn),
            (ReadingTarget::Descriptor { .. }, answered) => {
                let known_keys = self.runtime.registry.registered_kind_keys();
                let descriptor = match &answered {
                    Answered::Yes(RangeRead::Read { bytes, .. }) => Some(turn.read(bytes)),
                    _ => None,
                };
                let inspected = inspect_directory_manifest(descriptor, &known_keys);
                self.complete_inspection(inspection, ViewerTargetKind::Directory, inspected, turn)
            }
        }
    }

    pub fn handle_target_listed(
        &mut self,
        ListingTarget { job_id }: ListingTarget,
        answered: Answered<EntriesListed>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(inspection) = self.runtime.inspections.remove(&job_id) else {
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
            let known_keys = self.runtime.registry.registered_kind_keys();
            let inspected = inspect_directory_manifest(None, &known_keys);
            return self.complete_inspection(inspection, ViewerTargetKind::Directory, inspected, turn);
        };
        let mount = inspection.mount.clone();
        let read = ReadRange { mount, path: descriptor, offset: 0, bytes: UTF8_SNIFF_BYTES as u64 };
        self.runtime.inspections.insert(job_id, inspection);
        turn.to(path::<Files>(())).ask(&read, &ReadingTarget::Descriptor { job_id })?;

        Ok(())
    }

    pub fn handle_artifact_read(
        &mut self,
        context: ReadingArtifact,
        answered: Answered<ArtifactRead>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        match context {
            ReadingArtifact::StageSet { generation } => {
                if generation != self.runtime.stage_set_generation {
                    return Ok(());
                }
                let Answered::Yes(ArtifactRead::Found { payload, .. }) = answered else {
                    self.runtime.stage_loading = StageLoading::Idle;
                    return self.settle_stage_set(turn);
                };
                let mut budget = Budget::new(JOURNAL_DECODE_BUDGET_BYTES);
                let Ok(stage_set) = from_bytes::<StageSet>(turn.read(&payload), &mut budget) else {
                    self.runtime.stage_loading = StageLoading::Idle;
                    return self.settle_stage_set(turn);
                };
                if stage_set.bundles.is_empty() {
                    self.finish_stage_set_load(turn)?;
                    return self.settle_stage_set(turn);
                }
                self.runtime.pending_stage_bundles_remaining =
                    u32::try_from(stage_set.bundles.len()).unwrap_or(u32::MAX);
                self.runtime.pending_stage_bundles.clear();
                for (key, blob_ref) in stage_set.bundles {
                    turn.to(path::<Journal>(())).ask(
                        &ReadArtifact { digest: blob_ref.digest() },
                        &ReadingArtifact::StageBundle { generation, key, module: blob_ref },
                    )?;
                }

                Ok(())
            }
            ReadingArtifact::StageBundle { generation, key, module } => {
                if generation != self.runtime.stage_set_generation {
                    return Ok(());
                }
                if let Answered::Yes(ArtifactRead::Found { payload, .. }) = answered {
                    self.keep_stage_bundle(key, module, &payload, turn);
                }
                self.runtime.pending_stage_bundles_remaining =
                    self.runtime.pending_stage_bundles_remaining.saturating_sub(1);
                if self.runtime.pending_stage_bundles_remaining == 0 {
                    return self.publish_stage_set(turn);
                }

                Ok(())
            }
            ReadingArtifact::DigestCommit { walk_id } => {
                let Some(walk) = self.runtime.digest_walks.remove(&walk_id) else {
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
                        self.runtime.digest_walks.insert(walk_id, walk);
                        turn.to(path::<Journal>(())).ask(
                            &ReadArtifact { digest: commit.tree.digest() },
                            &ReadingArtifact::DigestTree { walk_id, segment_index: 0 },
                        )?;
                        Ok(())
                    }
                }
            }
            ReadingArtifact::DigestTree { walk_id, segment_index } => {
                let Some(walk) = self.runtime.digest_walks.remove(&walk_id) else {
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
                        self.runtime.digest_walks.insert(walk_id, walk);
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

    pub fn handle_library_opened(
        &mut self,
        answered: Answered<Defaulted>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        if !matches!(answered, Answered::Yes(Defaulted::Taken { .. })) {
            turn.log(Level::Error, format_args!("deployed stages were not published: {answered:?}"));
            self.runtime.unpublished_stage_modules.clear();
        }

        self.publish_next_stage_module(turn)
    }

    pub fn handle_stage_module_published(
        &mut self,
        PublishingStageModule { key, module }: PublishingStageModule,
        answered: Answered<BytesPublished>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        if let Answered::Yes(BytesPublished::Published { .. }) = answered {
            self.runtime.published_stage_modules.insert(key, module);
        } else {
            turn.log(Level::Warn, format_args!("stage bundle `{key}` was not published: {answered:?}"));
        }

        self.publish_next_stage_module(turn)
    }

    pub fn handle_board_reply(
        &mut self,
        op: BoardOp,
        answered: Answered<BoardReply>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        match op {
            BoardOp::Pin(tab_id) => match answered {
                Answered::Yes(BoardReply::Pinned(pinned)) => {
                    if let Some(existing) = self.runtime.get_warm_slot_mut(tab_id) {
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
                        .runtime
                        .pending_stage_attaches
                        .iter()
                        .position(|item| item.path == actor_path)
                        .map(|idx| self.runtime.pending_stage_attaches.swap_remove(idx).subscriber);
                    let pre_report = self
                        .runtime
                        .pending_stage_reports
                        .iter()
                        .position(|item| item.path == actor_path)
                        .map(|idx| self.runtime.pending_stage_reports.swap_remove(idx).report);
                    if let Some(record) = self.runtime.get_stage_tab_mut(tab_id) {
                        if let Some(report) = pre_report {
                            Self::apply_stage_report_to_record(record, &report);
                        }
                        let attached = match pre_attached {
                            Some(subscriber) => PendingStageAttachment::Attached(subscriber),
                            None => PendingStageAttachment::Pending,
                        };
                        record.phase = StandaloneStagePhase::Claiming { actor_path: actor_path.clone(), attached };
                    }
                    turn.to(path::<StageBus>(()))
                        .ask(&ClaimStageActor { actor: actor_path }, &ClaimingStageTab { tab_id })?;
                    self.publish_snapshot(turn)
                }
                Answered::Yes(BoardReply::Refused(reason)) => {
                    if let Some(record) = self.runtime.get_stage_tab_mut(tab_id) {
                        record.fault_notice = Some(reason);
                        record.active = false;
                    }
                    self.runtime.active_stage_tabs.retain(|item| item.tab_id != tab_id);
                    self.publish_snapshot(turn)
                }
                Answered::Yes(BoardReply::Done) | Answered::No(_) => {
                    if let Some(record) = self.runtime.get_stage_tab_mut(tab_id) {
                        record.fault_notice = Some(Str::from_static("Failed to pin stage screen"));
                        record.active = false;
                    }
                    self.runtime.active_stage_tabs.retain(|item| item.tab_id != tab_id);
                    self.publish_snapshot(turn)
                }
            },
            BoardOp::Unpin(_) | BoardOp::UnpinStageTab(_) => Ok(()),
        }
    }

    pub fn handle_ended(&mut self, ended: &Ended, _turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let gone = ended.actor().id();
        self.runtime.subscribers.ended(ended);
        self.runtime.pending_attaches.retain(|item| item.actor.id() != gone);
        let mut removed_paths = Vec::new();
        self.runtime.pending_stage_attaches.retain(|item| {
            if item.subscriber.actor.id() == gone {
                removed_paths.push(item.path.clone());
                false
            } else {
                true
            }
        });
        for removed in removed_paths {
            self.runtime.pending_stage_reports.retain(|item| item.path != removed);
        }

        Ok(())
    }
}

fn load_patch_from_colony(summary: ColonyPatchSummary) -> LoadPatch {
    LoadPatch {
        patch: summary.patch,
        diff_text: summary.diff_text,
        cost: None,
        attention: None,
        review_cards: Vec::new(),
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
    if let Some(ext) = crate::FileExtension::from_path(path) {
        matchers.push(ViewerMatcher::Extension(ext));
    }

    InspectedTarget { matchers, is_utf8_text: true }
}
