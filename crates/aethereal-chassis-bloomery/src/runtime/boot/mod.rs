//! Bloomery's last root: seeds a fresh journal from a genesis [`Release`](super::Release), refreshes stale bundled
//! guest `.wasm` blobs (`RELEASE_HEAD`, `ACTIVE_REACTORS`, and open-session tool bundles) when an upgraded host boots
//! against an existing journal, records [`Booted`], and restores deployed user stages onto `Library` and `Screens`
//! (ADR-0064, ADR-0071).

mod deploys;
mod rebuild;
mod restore;
mod scan;
mod trial;

pub use self::deploys::{DeployedScreenTried, DeploysKept, TrialOutcome};
use self::rebuild::{
    ActiveRebuild, CheckingBuildView, PendingStageRebuild, RebuildToolStep, WaitingSabiSeed, has_sabi_build_tools,
};
use self::restore::ActiveRestore;
use self::scan::{JournalScanState, ReleaseHead, RestoredStageGroup};
use self::trial::{LookingAtScreen, ScreenTrials};
use super::asked::Asked as _;
use super::build::{CheckBaseFreshness, FreshnessSource, SabiSeed, SabiSeedReady, SeedOutcome, WaitSabiSeed};
use super::release::{
    BundledRefreshPrepared, GenesisPrepared, GenesisPreparer, GenesisPreparerConfig, GenesisSource,
    PrepareBundledRefresh, PrepareGenesis, Release, ReleaseVersion, embedded_source_pack,
};
use super::source::made_kinds;
use super::viewer::{AwaitStageSet, StageSetSettled, ViewerBridge};
use crate::splash::{self, BootError, UpdateBootSplash};
use aethereal_actor::{ActorRef, Answered, Beginning, Bytes, Fault, Level, Slept, Spawn, Turn, actor, path};
use aethereal_bloomery_agent::AgentSet;
use aethereal_bloomery_effects::https::HttpsEffects;
use aethereal_bloomery_effects::library::LibraryEffects;
use aethereal_bloomery_effects::lifecycle::Booted;
use aethereal_bloomery_effects::tools::ToolsEffects;
use aethereal_bloomery_journal::{
    Advanced, Append, Appended, ArtifactRead, Batch, Cause, EntriesRead, Entry, Journal, ReadArtifact, ReadEntries,
    Ref, Seq, Stage as StageArtifact, StagePayload, Staged,
};
use aethereal_bloomery_program::Driver;
use aethereal_bloomery_reactor::{Reactors, ViewQueried};
use aethereal_bloomery_stage::{
    ProjectId, ProjectRosterChanged, ProjectRosterState, StageBus, StageRuntimeFault, StageSet, SubscribeProjectRoster,
    SyncProjectRoster,
};
use aethereal_bloomery_views::{DeskId, DeskPrewarm, DeskSession};
use aethereal_data::text;
use aethereal_data::{
    Bound, Boundary, Budget, Decode, DecodeError, Encode, EncodeError, Field, Kind, KindName, Plain, Reader, Schema,
    Shape, Str, Writer, from_bytes, to_bytes,
};
use aethereal_library::{BytesPublished, Library};
use aethereal_substrate::{Bootstrap, Bootstrapping, Host, Unbuilt};
use aethereal_tools::{Called, ListTools, Sheets, Tools};
use aethereal_ui::{
    BoardEvent, BoardInspectReply, BoardReply, BoardSubscribe, DefaultPins, PinLayer, PinnedScreen, Screens,
};
use core::marker::PhantomData;
use std::collections::{BTreeMap, BTreeSet};

/// How many entries each `ReadEntries` page checks while scanning the journal at boot.
const SCAN_PAGE_ENTRIES: u32 = 128;

/// Maximum number of `Journal::Stage` blob requests kept in flight concurrently during genesis seeding or refresh.
const MOST_STAGING_IN_FLIGHT: u32 = 16;

/// Settings for [`Boot`] (section `boot`).
#[derive(Debug, Default, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.boot.settings")]
#[settings]
pub struct BootSettings {
    /// Optional path to a packed `TreeArchive` file used to seed a fresh journal.
    #[flag]
    pub source_pack: String,
    /// Optional path to a workspace source directory snapshotted live in dev mode to seed a fresh journal.
    #[flag]
    pub source_dir: String,
    /// When true, seeds a fresh journal with an empty workspace tree plus Bloomery's bundled genesis `.wasm` modules
    /// even when no `source_pack`, `source_dir`, or embedded source pack is configured.
    pub seed_empty_genesis: bool,
    /// Starts this launch with the screens Bloomery ships, such as the desk, whatever was deployed in their place: the way
    /// back from a deployed desk that leaves nothing to work with. What was deployed is restored by the next launch
    /// without it.
    #[flag]
    pub shipped_guests: bool,
    /// When true, emits [`DeskPrewarm`] after boot so the default desk ACP session initializes in the background.
    pub prewarm_desk: bool,
}

impl BootSettings {
    /// Resolves which [`GenesisSource`] to use, preferring `--boot.source-pack`, then `--boot.source-dir`, then any
    /// compile-time embedded source pack, and finally an empty tree when `seed_empty_genesis` is enabled.
    #[must_use]
    pub fn genesis_source(&self) -> Option<GenesisSource> {
        if !self.source_pack.is_empty() {
            Some(GenesisSource::PackFile(Str::copy_str(&self.source_pack)))
        } else if !self.source_dir.is_empty() {
            Some(GenesisSource::Directory(Str::copy_str(&self.source_dir)))
        } else if embedded_source_pack().is_some() {
            Some(GenesisSource::Embedded)
        } else if self.seed_empty_genesis {
            Some(GenesisSource::Empty)
        } else {
            None
        }
    }
}

/// What [`Boot`] begins with: optional genesis source to seed a fresh journal.
#[derive(Debug, Default, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.boot_config")]
pub struct BootConfig {
    /// Where to load the genesis source ball from when the journal has no [`RELEASE_HEAD`](super::RELEASE_HEAD) yet.
    pub genesis: Option<GenesisSource>,
    /// Whether the board's default screens run the release's code alone.
    pub shipped_guests: bool,
    pub prewarm_desk: bool,
}

/// Context kept for [`Boot`]'s ask of the engine's tools.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.boot.listing")]
pub struct Listing;

/// Context kept for [`Boot`]'s page reads of the journal.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.boot.reading")]
pub enum Reading {
    /// At boot, for heads and deployed stages.
    Scan,
    /// Of what was appended since, for the deploys of this session.
    SessionDeploys,
}

/// Context kept while reading an artifact from `Journal` (either the active [`Release`] or a deployed stage `.wasm`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.boot.reading_artifact")]
pub enum ReadingArtifact {
    Release,
    StageSet,
    AgentSet,
    RestoreModule { generation: u32, index: u32 },
    RebuildGraph { generation: u32 },
    RebuildModule { generation: u32, index: u32 },
}

/// Context kept while [`PrepareGenesis`] runs on the host CPU runner.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.boot.preparing")]
pub struct Preparing;

/// Context kept while preparing a bundled guest refresh batch (`RELEASE_HEAD`, `ACTIVE_REACTORS`, open sessions).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.boot.preparing_refresh")]
pub struct PreparingRefresh;

/// Context kept for each blob staged in the journal during genesis seeding or bundled-guest refresh.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.boot.staging")]
pub struct Staging;

/// Context kept for [`Boot`]'s journal appends (boot lifecycle or refreshed [`StagePinned`](aethereal_bloomery_views::StagePinned)).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.boot.appending")]
pub enum Appending {
    Boot,
    StagePin {
        generation: u32,
    },
    /// The outcome of a deployed screen's trial.
    Trial {
        id: u32,
    },
}

/// Context kept for [`Boot`]'s `Tools::CallTool` asks (background stage rebuilds).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.boot.calling_tool")]
pub enum CallingTool {
    Rebuilding { generation: u32, step: RebuildToolStep },
}

/// Context kept while publishing restored or rebuilt user-stage modules into `Library`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.boot.publishing_stage")]
pub enum PublishingStage {
    Restore { generation: u32 },
    Rebuild { generation: u32 },
}

/// Context kept while pinning restored or rebuilt user stages onto `Screens`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.boot.pinning_stage")]
pub enum PinningStage {
    Restore { generation: u32 },
    Rebuild { generation: u32 },
}

/// Context kept for [`Boot`]'s short timers.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.boot.timer")]
pub enum BootTimer {
    /// Before `BuildView` is asked again, while `SabiSeed`'s committed heads finish folding.
    Rebuild { attempt: u32 },
    /// Before the next look at a screen on trial.
    LookAtScreen { kind: KindName },
}

/// Fault raised when the engine's blob store refuses a batch or payload.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.boot.unput")]
struct Unput;

/// Context kept while [`ViewerBridge`] publishes the stages of `stages/active`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.boot.awaiting_stage_set")]
pub struct AwaitingStageSet;

/// Where [`Boot`] stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.boot.stage")]
pub enum Stage {
    /// Subscribed to the board, waiting for its defaults to be pinned.
    WaitingBoard,
    /// Asked the engine's tools for their list, waiting for it.
    SyncingTools,
    /// Scanning the journal for [`RELEASE_HEAD`](super::RELEASE_HEAD), `ACTIVE_REACTORS`, `DEPLOYED_SOURCE`, and persisted stage pins.
    ScanningJournal { started_millis: u64, since: Seq },
    /// Reading the current [`Release`] artifact from `Journal` to compare bundled guest hashes.
    ReadingRelease { started_millis: u64, head: Seq, release: Ref<Release> },
    /// Reading the current [`StageSet`] artifact from `Journal` ahead of bundled guest refresh.
    ReadingStageSet { started_millis: u64, head: Seq, stages_digest: aethereal_data::Digest },
    /// Reading the current [`AgentSet`] artifact from `Journal` ahead of bundled guest refresh.
    ReadingAgentSet { started_millis: u64, head: Seq, agents_digest: aethereal_data::Digest },
    /// Preparing the genesis source tree, commit, release, and batch on the host CPU runner.
    PreparingGenesis { started_millis: u64, head: Seq },
    /// Staging genesis file and `.wasm` blobs in the journal ahead of the atomic genesis append.
    StagingGenesis { started_millis: u64, head: Seq, in_flight: u32 },
    /// Appending the atomic genesis batch (including [`Booted`]).
    AppendingGenesis { started_millis: u64 },
    /// Hashing the running binary's bundled views, reactors, programs, and screens off the step thread.
    PreparingBundledRefresh { started_millis: u64, head: Seq },
    /// Staging refreshed bundled `.wasm` blobs ahead of moving stale heads + [`Booted`].
    StagingBundledRefresh { started_millis: u64, head: Seq, in_flight: u32 },
    /// Appending the atomic bundled-guest refresh + [`Booted`] batch.
    AppendingBundledRefresh { started_millis: u64 },
    /// Appending [`Booted`] of `started_millis` alone.
    Appending { started_millis: u64 },
    /// Appending [`DeskPrewarm`] so the default desk ACP session warms in the background.
    Prewarming,
    /// Waiting for [`ViewerBridge`] to have published the stages of `stages/active`. Both make kinds' heads, and the
    /// module a deploy last left live is to be published last.
    AwaitingStageSet,
    /// Re-publishing and re-pinning deployed user stages onto `Library` and `Screens`.
    RestoringStages,
    /// Rebuilding incompatible restored user stages in the background against the current `BASE_LAYER`.
    RebuildingStages,
    /// Boot finished (or gave up, logging why): nothing more is done this launch unless a project put away before it is
    /// brought back.
    Done,
}

/// Startup Sabi base-bundle gate tracked by [`Boot`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.boot.startup_sabi_gate")]
enum StartupSabiGate {
    /// Waiting for [`SabiSeed`] to settle before dismissing [`BootSplash`](crate::splash::BootSplash).
    Pending,
    /// Foreground boot finished while [`SabiSeed`] is still settling; dismiss once it passes.
    WaitingDismiss,
    /// [`SabiSeed`] settled without error (unconfigured, in place, or seeded).
    Passed,
    /// [`SabiSeed`] failed (for example, a guest ABI mismatch); boot halted on a fatal splash screen.
    Failed,
}

/// Configured genesis seed state held by [`Boot`].
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.boot.genesis_plan")]
enum GenesisPlan {
    Disabled,
    Configured(GenesisSource),
}

/// Prepared atomic genesis or bundled-refresh batch waiting to be appended by [`Boot`].
#[derive(Debug, Clone, Bound)]
#[kind(name = "bloomery.boot.genesis_batch")]
enum GenesisBatch {
    Empty,
    Prepared(Bytes),
}

/// Seeds a fresh journal with Bloomery's genesis [`Release`] (when configured), refreshes stale bundled guest `.wasm`
/// sets when an upgraded binary boots against an existing journal, appends [`Booted`], and restores deployed user
/// stages onto `Library` and `Screens`.
///
/// A program has one, as `Boot<D>` shares one kind name whatever `D` is.
pub struct Boot<D = ()> {
    stage: Stage,
    sabi_gate: StartupSabiGate,
    genesis: GenesisPlan,
    shipped_guests: bool,
    prewarm_desk: bool,
    trials: ScreenTrials,
    sabi_tools_available: bool,
    default_screens: Vec<PinnedScreen>,
    scan: JournalScanState,
    pending_blobs: Vec<Bytes>,
    genesis_batch: GenesisBatch,
    pending_refresh_release: Option<Release>,
    pending_refresh_stages: Option<StageSet>,
    pending_restores: Vec<RestoredStageGroup>,
    /// The stages of projects put away before this launch, each restored once its project is brought back.
    shelved_restores: BTreeMap<ProjectId, RestoredStageGroup>,
    /// Every kind made by the module group last restored or rebuilt.
    published_kinds: BTreeSet<KindName>,
    active_restore: ActiveRestore,
    restore_generation: u32,
    pending_rebuilds: Vec<PendingStageRebuild>,
    attempted_rebuilds: BTreeSet<Str>,
    active_rebuild: ActiveRebuild,
    rebuild_generation: u32,
    board: PhantomData<fn() -> D>,
}

impl<D> Boot<D> {
    /// Where it stands.
    #[must_use]
    pub const fn stage(&self) -> Stage {
        self.stage
    }
}

impl<D> Schema for Boot<D> {
    const SHAPE: Shape = Shape::Struct {
        name: "Boot",
        fields: &[
            Field { name: "stage", shape: Stage::SHAPE },
            Field { name: "sabi_gate", shape: StartupSabiGate::SHAPE },
            Field { name: "genesis", shape: GenesisPlan::SHAPE },
            Field { name: "shipped_guests", shape: bool::SHAPE },
            Field { name: "prewarm_desk", shape: bool::SHAPE },
            Field { name: "trials", shape: ScreenTrials::SHAPE },
            Field { name: "sabi_tools_available", shape: bool::SHAPE },
            Field { name: "default_screens", shape: Vec::<PinnedScreen>::SHAPE },
            Field { name: "scan", shape: JournalScanState::SHAPE },
            Field { name: "pending_blobs", shape: Vec::<Bytes>::SHAPE },
            Field { name: "genesis_batch", shape: GenesisBatch::SHAPE },
            Field { name: "pending_refresh_release", shape: Option::<Release>::SHAPE },
            Field { name: "pending_refresh_stages", shape: Option::<StageSet>::SHAPE },
            Field { name: "pending_restores", shape: Vec::<RestoredStageGroup>::SHAPE },
            Field { name: "shelved_restores", shape: BTreeMap::<ProjectId, RestoredStageGroup>::SHAPE },
            Field { name: "published_kinds", shape: BTreeSet::<KindName>::SHAPE },
            Field { name: "active_restore", shape: ActiveRestore::SHAPE },
            Field { name: "restore_generation", shape: u32::SHAPE },
            Field { name: "pending_rebuilds", shape: Vec::<PendingStageRebuild>::SHAPE },
            Field { name: "attempted_rebuilds", shape: BTreeSet::<Str>::SHAPE },
            Field { name: "active_rebuild", shape: ActiveRebuild::SHAPE },
            Field { name: "rebuild_generation", shape: u32::SHAPE },
        ],
    };
}

/// Named as one, whatever its board's defaults.
impl<D> Kind for Boot<D> {
    const NAME: KindName = KindName::new("bloomery.boot");
}

impl<D, B: Boundary> Encode<B> for Boot<D>
where
    Stage: Encode<B>,
    StartupSabiGate: Encode<B>,
    GenesisPlan: Encode<B>,
    ScreenTrials: Encode<B>,
    Vec<PinnedScreen>: Encode<B>,
    JournalScanState: Encode<B>,
    Vec<Bytes>: Encode<B>,
    GenesisBatch: Encode<B>,
    Option<Release>: Encode<B>,
    Option<StageSet>: Encode<B>,
    Vec<RestoredStageGroup>: Encode<B>,
    BTreeMap<ProjectId, RestoredStageGroup>: Encode<B>,
    BTreeSet<KindName>: Encode<B>,
    ActiveRestore: Encode<B>,
    Vec<PendingStageRebuild>: Encode<B>,
    BTreeSet<Str>: Encode<B>,
    ActiveRebuild: Encode<B>,
{
    fn encode(&self, out: &mut Writer<'_, B>) -> Result<(), EncodeError> {
        self.stage.encode(out)?;
        self.sabi_gate.encode(out)?;
        self.genesis.encode(out)?;
        self.shipped_guests.encode(out)?;
        self.prewarm_desk.encode(out)?;
        self.trials.encode(out)?;
        self.sabi_tools_available.encode(out)?;
        self.default_screens.encode(out)?;
        self.scan.encode(out)?;
        self.pending_blobs.encode(out)?;
        self.genesis_batch.encode(out)?;
        self.pending_refresh_release.encode(out)?;
        self.pending_refresh_stages.encode(out)?;
        self.pending_restores.encode(out)?;
        self.shelved_restores.encode(out)?;
        self.published_kinds.encode(out)?;
        self.active_restore.encode(out)?;
        self.restore_generation.encode(out)?;
        self.pending_rebuilds.encode(out)?;
        self.attempted_rebuilds.encode(out)?;
        self.active_rebuild.encode(out)?;
        self.rebuild_generation.encode(out)
    }
}

impl<D, B: Boundary> Decode<B> for Boot<D>
where
    Stage: Decode<B>,
    StartupSabiGate: Decode<B>,
    GenesisPlan: Decode<B>,
    ScreenTrials: Decode<B>,
    Vec<PinnedScreen>: Decode<B>,
    JournalScanState: Decode<B>,
    Vec<Bytes>: Decode<B>,
    GenesisBatch: Decode<B>,
    Option<Release>: Decode<B>,
    Option<StageSet>: Decode<B>,
    Vec<RestoredStageGroup>: Decode<B>,
    BTreeMap<ProjectId, RestoredStageGroup>: Decode<B>,
    BTreeSet<KindName>: Decode<B>,
    ActiveRestore: Decode<B>,
    Vec<PendingStageRebuild>: Decode<B>,
    BTreeSet<Str>: Decode<B>,
    ActiveRebuild: Decode<B>,
{
    fn decode(input: &mut Reader<'_, B>) -> Result<Self, DecodeError> {
        Ok(Self {
            stage: Stage::decode(input)?,
            sabi_gate: StartupSabiGate::decode(input)?,
            genesis: GenesisPlan::decode(input)?,
            shipped_guests: bool::decode(input)?,
            prewarm_desk: bool::decode(input)?,
            trials: ScreenTrials::decode(input)?,
            sabi_tools_available: bool::decode(input)?,
            default_screens: Vec::<PinnedScreen>::decode(input)?,
            scan: JournalScanState::decode(input)?,
            pending_blobs: Vec::<Bytes>::decode(input)?,
            genesis_batch: GenesisBatch::decode(input)?,
            pending_refresh_release: Option::<Release>::decode(input)?,
            pending_refresh_stages: Option::<StageSet>::decode(input)?,
            pending_restores: Vec::<RestoredStageGroup>::decode(input)?,
            shelved_restores: BTreeMap::<ProjectId, RestoredStageGroup>::decode(input)?,
            published_kinds: BTreeSet::<KindName>::decode(input)?,
            active_restore: ActiveRestore::decode(input)?,
            restore_generation: u32::decode(input)?,
            pending_rebuilds: Vec::<PendingStageRebuild>::decode(input)?,
            attempted_rebuilds: BTreeSet::<Str>::decode(input)?,
            active_rebuild: ActiveRebuild::decode(input)?,
            rebuild_generation: u32::decode(input)?,
            board: PhantomData,
        })
    }
}

/// It stands up on every host that lists the board and the runtime's roots before it.
impl<H: Host, D: DefaultPins> Bootstrap<H> for Boot<D> {
    const SECTION: &'static str = "boot";
    type Settings = BootSettings;
    type Needs = ();
    type Provides = ();

    async fn bootstrap(settings: BootSettings, (): (), cx: &mut Bootstrapping<'_, H, Self>) -> Result<(), Unbuilt> {
        cx.begin(
            &(),
            BootConfig {
                genesis: settings.genesis_source(),
                shipped_guests: settings.shipped_guests,
                prewarm_desk: settings.prewarm_desk,
            },
        )?;

        Ok(())
    }
}

#[actor(
    depends(
        Journal,
        Tools,
        Screens<D>,
        Driver,
        Reactors,
        Library,
        HttpsEffects,
        ToolsEffects,
        LibraryEffects,
        StageBus,
        SabiSeed,
        ViewerBridge<D>
    ),
    spawns(GenesisPreparer)
)]
impl<D: DefaultPins> Boot<D> {
    /// Asks the board to say where it stands.
    fn begin(config: BootConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        turn.to(path::<Screens<D>>(())).send(&BoardSubscribe)?;
        turn.to(path::<StageBus>(())).send(&SubscribeProjectRoster)?;
        let source = match &config.genesis {
            Some(GenesisSource::Directory(source_dir)) => FreshnessSource::Directory(source_dir.clone()),
            _ => FreshnessSource::Standalone,
        };
        turn.to(path::<SabiSeed>(())).send(&CheckBaseFreshness { source })?;
        turn.to(path::<SabiSeed>(())).ask(&WaitSabiSeed, &WaitingSabiSeed::Startup)?;

        Ok(Self {
            stage: Stage::WaitingBoard,
            sabi_gate: StartupSabiGate::Pending,
            genesis: config.genesis.map_or(GenesisPlan::Disabled, GenesisPlan::Configured),
            shipped_guests: config.shipped_guests,
            prewarm_desk: config.prewarm_desk,
            trials: ScreenTrials::default(),
            sabi_tools_available: false,
            default_screens: Vec::new(),
            scan: JournalScanState::default(),
            pending_blobs: Vec::new(),
            genesis_batch: GenesisBatch::Empty,
            pending_refresh_release: None,
            pending_refresh_stages: None,
            pending_restores: Vec::new(),
            shelved_restores: BTreeMap::new(),
            published_kinds: BTreeSet::new(),
            active_restore: ActiveRestore::Idle,
            restore_generation: 0,
            pending_rebuilds: Vec::new(),
            attempted_rebuilds: BTreeSet::new(),
            active_rebuild: ActiveRebuild::Idle,
            rebuild_generation: 0,
            board: PhantomData,
        })
    }

    /// The board's word: once it is ready, records its default screens and asks the engine's tools for their list;
    /// once running, forwards faulted pinned board screens to [`StageBus`] as visible [`StageRuntimeFault`] notices.
    #[tell]
    fn board_event(&mut self, event: BoardEvent, turn: &mut Turn<'_, Self, ActorRef<Screens<D>>>) -> Result<(), Fault> {
        if let BoardEvent::ScreenEnded { kind, faulted, .. } = &event {
            if self.default_screens.iter().any(|screen| screen.kind == *kind) {
                return self.default_screen_ended(kind.clone(), *faulted, turn);
            }
        }
        if let Some(fault) = board_screen_fault_notice(&event) {
            let _ = turn.to(path::<StageBus>(())).send(&fault);
            return Ok(());
        }
        if self.stage != Stage::WaitingBoard {
            return Ok(());
        }
        let screens = match event {
            BoardEvent::Loading => {
                splash::notify(turn, &UpdateBootSplash::compiling_runtime())?;
                return Ok(());
            }
            BoardEvent::DefaultsFailed { detail } => {
                turn.log(Level::Error, format_args!("boot stopped: default screens failed to load: {detail}"));
                splash::fail(turn, &BootError::defaults_rejected(detail))?;
                self.stage = Stage::Done;
                return Ok(());
            }
            BoardEvent::Ready { screens } => screens,
            _ => return Ok(()),
        };
        splash::notify(
            turn,
            &UpdateBootSplash::opening_workspace(Str::from_static("Checking workspace history and tools"), 0.65),
        )?;
        self.default_screens = screens;
        turn.to(path::<Tools>(())).ask(&ListTools, &Listing)?;
        self.stage = Stage::SyncingTools;

        Ok(())
    }

    /// A project moved on the roster: restores the stage of one put away before this launch once it is brought back.
    #[tell]
    fn project_roster_changed(
        &mut self,
        changed: ProjectRosterChanged,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        if self.sabi_gate == StartupSabiGate::Failed || changed.state != ProjectRosterState::Active {
            return Ok(());
        }
        let Some(group) = self.shelved_restores.remove(&changed.project) else {
            return Ok(());
        };

        self.pending_restores.push(group);
        if self.stage == Stage::Done {
            return self.start_restore_or_finish(turn);
        }

        Ok(())
    }

    /// The tools' list, answered after every offer asked before it: scans the journal for existing release, bundled
    /// guest heads, and deployed user stages.
    #[answer]
    fn listed(
        &mut self,
        (answered, Listing): (Answered<Sheets>, Listing),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        match self.stage {
            Stage::SyncingTools => {
                let Answered::Yes(sheets) = answered else {
                    turn.log(
                        Level::Error,
                        format_args!("booted was not appended: the tools did not list: {answered:?}"),
                    );
                    splash::dismiss(turn)?;
                    self.stage = Stage::Done;
                    return Ok(());
                };
                self.sabi_tools_available = has_sabi_build_tools(&sheets);
                let started_millis = turn.wall_time().millis();
                self.scan = JournalScanState::default();
                self.start_journal_scan(started_millis, Seq::ZERO, turn)
            }
            Stage::RebuildingStages => self.handle_rebuild_tools_listed(answered, turn),
            _ => Ok(()),
        }
    }

    /// One page of entries while scanning the journal at boot, or of those appended since.
    #[answer]
    fn read_page(
        &mut self,
        (answered, which): (Answered<EntriesRead>, Reading),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        if which == Reading::SessionDeploys {
            return self.handle_deploys_read(answered, turn);
        }
        let Stage::ScanningJournal { started_millis, since } = self.stage else {
            return Ok(());
        };
        let (entries, head) = match answered {
            Answered::Yes(EntriesRead::Read { entries, head }) => (entries, head),
            Answered::Yes(EntriesRead::Failed) => {
                turn.log(
                    Level::Error,
                    format_args!("boot journal scan failed to read journal; falling back to booted"),
                );
                return self.append_booted(started_millis, Seq::ZERO, turn);
            }
            Answered::No(why) => {
                turn.log(Level::Error, format_args!("boot journal scan unanswered ({why:?}); falling back to booted"));
                return self.append_booted(started_millis, Seq::ZERO, turn);
            }
        };
        let bytes = turn.read(&entries);
        let mut budget = Budget::new(bytes.len().saturating_mul(4).max(65_536));
        let Ok(page) = from_bytes::<Vec<Entry>>(bytes, &mut budget) else {
            turn.log(Level::Error, format_args!("boot journal scan failed to decode journal page"));
            return self.append_booted(started_millis, head, turn);
        };

        self.scan.apply_page(&page);

        if let Some(last) = page.last() {
            if last.seq < head {
                return self.start_journal_scan(started_millis, last.seq, turn);
            }
        }

        let _ = since;
        let plan = self.scan.build_restore_plan(&self.default_screens);
        self.pending_restores = plan.groups;
        if self.shipped_guests {
            self.pending_restores.retain(|group| !group.pins.is_empty());
        }
        self.shelved_restores = plan.shelved;

        let put_away = self.scan.put_away_projects();
        if !put_away.is_empty() {
            turn.to(path::<StageBus>(())).send(&SyncProjectRoster { entries: put_away })?;
        }

        if let ReleaseHead::At(release_ref) = self.scan.release_head {
            self.pending_blobs.clear();
            self.genesis_batch = GenesisBatch::Empty;
            if cfg!(feature = "bundled") {
                turn.to(path::<Journal>(()))
                    .ask(&ReadArtifact { digest: release_ref.digest() }, &ReadingArtifact::Release)?;
                self.stage = Stage::ReadingRelease { started_millis, head, release: release_ref };
                return Ok(());
            }
            return self.append_booted(started_millis, head, turn);
        }

        if let GenesisBatch::Prepared(batch) = self.genesis_batch.clone() {
            return self.append_genesis_batch(started_millis, head, batch, turn);
        }

        let GenesisPlan::Configured(source) = self.genesis.clone() else {
            return self.append_booted(started_millis, head, turn);
        };
        let req = PrepareGenesis {
            source,
            version: ReleaseVersion::current(),
            started_millis,
            include_bundled_shell: cfg!(feature = "bundled"),
        };
        let Ok(preparer) = turn.spawn::<GenesisPreparer>(&(), GenesisPreparerConfig) else {
            turn.log(Level::Error, format_args!("genesis preparer could not start; falling back to booted"));
            return self.append_booted(started_millis, head, turn);
        };
        splash::notify(turn, &UpdateBootSplash::preparing_workspace())?;
        turn.to(preparer).ask(&req, &Preparing)?;
        self.stage = Stage::PreparingGenesis { started_millis, head };

        Ok(())
    }

    /// Result of reading an artifact from `Journal`: either the active [`Release`] or one deployed stage `.wasm` blob.
    #[answer]
    fn artifact_read(
        &mut self,
        (answered, which): (Answered<ArtifactRead>, ReadingArtifact),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        match which {
            ReadingArtifact::Release => {
                let Stage::ReadingRelease { started_millis, head, release } = self.stage else {
                    return Ok(());
                };
                let current_release = match turn.artifact::<Release>(release.digest(), answered) {
                    Ok(release_value) => Some(release_value),
                    Err(why) => {
                        turn.log(
                            Level::Warn,
                            format_args!("could not read active Release artifact for refresh check: {why}"),
                        );
                        None
                    }
                };
                if let Some(stages_digest) = self.scan.active_stages.digest() {
                    turn.to(path::<Journal>(()))
                        .ask(&ReadArtifact { digest: stages_digest }, &ReadingArtifact::StageSet)?;
                    self.pending_refresh_release = current_release;
                    self.stage = Stage::ReadingStageSet { started_millis, head, stages_digest };
                    return Ok(());
                }
                if let Some(agents_digest) = self.scan.active_agents.digest() {
                    turn.to(path::<Journal>(()))
                        .ask(&ReadArtifact { digest: agents_digest }, &ReadingArtifact::AgentSet)?;
                    self.pending_refresh_release = current_release;
                    self.pending_refresh_stages = None;
                    self.stage = Stage::ReadingAgentSet { started_millis, head, agents_digest };
                    return Ok(());
                }
                self.spawn_bundled_refresh(started_millis, head, current_release, None, None, turn)
            }
            ReadingArtifact::StageSet => {
                let Stage::ReadingStageSet { started_millis, head, stages_digest } = self.stage else {
                    return Ok(());
                };
                let current_stages = match turn.artifact::<StageSet>(stages_digest, answered) {
                    Ok(stages_value) => Some(stages_value),
                    Err(why) => {
                        turn.log(
                            Level::Warn,
                            format_args!("could not read active StageSet artifact for refresh check: {why}"),
                        );
                        None
                    }
                };
                if let Some(agents_digest) = self.scan.active_agents.digest() {
                    turn.to(path::<Journal>(()))
                        .ask(&ReadArtifact { digest: agents_digest }, &ReadingArtifact::AgentSet)?;
                    self.pending_refresh_stages = current_stages;
                    self.stage = Stage::ReadingAgentSet { started_millis, head, agents_digest };
                    return Ok(());
                }
                let release = self.pending_refresh_release.take();
                self.spawn_bundled_refresh(started_millis, head, release, current_stages, None, turn)
            }
            ReadingArtifact::AgentSet => {
                let Stage::ReadingAgentSet { started_millis, head, agents_digest } = self.stage else {
                    return Ok(());
                };
                let release = self.pending_refresh_release.take();
                let current_stages = self.pending_refresh_stages.take();
                let current_agents = match turn.artifact::<AgentSet>(agents_digest, answered) {
                    Ok(agents_value) => Some(agents_value),
                    Err(why) => {
                        turn.log(
                            Level::Warn,
                            format_args!("could not read active AgentSet artifact for refresh check: {why}"),
                        );
                        None
                    }
                };
                self.spawn_bundled_refresh(started_millis, head, release, current_stages, current_agents, turn)
            }
            ReadingArtifact::RestoreModule { generation, index } => {
                self.handle_restore_module_read(generation, index, answered, turn)
            }
            ReadingArtifact::RebuildGraph { generation } => self.handle_rebuild_graph_read(generation, answered, turn),
            ReadingArtifact::RebuildModule { generation, index } => {
                self.handle_rebuild_module_read(generation, index, answered, turn)
            }
        }
    }

    /// Result of [`PrepareGenesis`]: begins windowed staging of blobs into the journal.
    #[answer]
    fn prepared(
        &mut self,
        (answered, Preparing): (Answered<GenesisPrepared>, Preparing),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Stage::PreparingGenesis { started_millis, head } = self.stage else {
            return Ok(());
        };
        let Answered::Yes(GenesisPrepared::Ready { blobs, batch }) = answered else {
            turn.log(Level::Error, format_args!("genesis preparation failed: {answered:?}; falling back to booted"));
            return self.append_booted(started_millis, head, turn);
        };
        self.pending_blobs = blobs;
        self.genesis_batch = GenesisBatch::Prepared(batch);
        self.stage = Stage::StagingGenesis { started_millis, head, in_flight: 0 };
        self.pump_staging(turn)
    }

    /// Result of [`PrepareBundledRefresh`]: stages refreshed `.wasm` blobs if stale, or appends `Booted` directly.
    #[answer]
    fn refresh_prepared(
        &mut self,
        (answered, PreparingRefresh): (Answered<BundledRefreshPrepared>, PreparingRefresh),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Stage::PreparingBundledRefresh { started_millis, head } = self.stage else {
            return Ok(());
        };
        match answered {
            Answered::Yes(BundledRefreshPrepared::UpToDate) => self.append_booted(started_millis, head, turn),
            Answered::Yes(BundledRefreshPrepared::Refresh {
                blobs,
                batch,
                refreshed_release,
                refreshed_reactors,
                refreshed_stages,
                refreshed_agents,
                upgraded_programs,
            }) => {
                turn.log(
                    Level::Info,
                    format_args!(
                        "refreshing stale bundled guests (release={refreshed_release}, reactors={refreshed_reactors}, stages={refreshed_stages}, agents={refreshed_agents}, upgraded_programs={upgraded_programs}) with {} wasm blob(s)",
                        blobs.len()
                    ),
                );
                let blob_count = blobs.len();
                splash::notify(turn, &UpdateBootSplash::refreshing_modules(blob_count))?;
                self.pending_blobs = blobs;
                self.genesis_batch = GenesisBatch::Prepared(batch);
                self.stage = Stage::StagingBundledRefresh { started_millis, head, in_flight: 0 };
                self.pump_staging(turn)
            }
            other => {
                turn.log(Level::Warn, format_args!("bundled guest refresh preparation failed ({other:?}); skipping"));
                self.append_booted(started_millis, head, turn)
            }
        }
    }

    /// Result of staging one genesis or refresh blob: continues the sliding window until all blobs are staged, then
    /// appends the atomic batch.
    #[answer]
    fn staged(
        &mut self,
        (answered, Staging): (Answered<Staged>, Staging),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let (is_refresh, started_millis, head, in_flight) = match self.stage {
            Stage::StagingGenesis { started_millis, head, in_flight } => (false, started_millis, head, in_flight),
            Stage::StagingBundledRefresh { started_millis, head, in_flight } => (true, started_millis, head, in_flight),
            _ => return Ok(()),
        };
        let next_in_flight = in_flight.saturating_sub(1);
        match answered {
            Answered::Yes(Staged::Stored { .. }) => {
                self.stage = if is_refresh {
                    Stage::StagingBundledRefresh { started_millis, head, in_flight: next_in_flight }
                } else {
                    Stage::StagingGenesis { started_millis, head, in_flight: next_in_flight }
                };
                self.pump_staging(turn)
            }
            other => {
                turn.log(Level::Error, format_args!("boot blob staging failed: {other:?}; falling back to booted"));
                self.pending_blobs.clear();
                self.genesis_batch = GenesisBatch::Empty;
                self.append_booted(started_millis, head, turn)
            }
        }
    }

    /// What became of the append: restores deployed user stages once committed, retries when the journal's head moved,
    /// and logs when refused or unanswered.
    #[answer]
    fn appended(
        &mut self,
        (answered, which): (Answered<Appended>, Appending),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        match which {
            Appending::StagePin { generation } => return self.handle_stage_pin_persisted(generation, answered, turn),
            Appending::Trial { id } => return self.handle_trial_appended(id, answered, turn),
            Appending::Boot => {}
        }
        match self.stage {
            Stage::Appending { started_millis } => match answered {
                Answered::Yes(Appended::Committed { first, head }) => {
                    turn.log(Level::Info, format_args!("booted appended seq={first:?}"));
                    if self.prewarm_desk {
                        self.append_prewarm(head, turn)?;
                    } else {
                        self.begin_restore_or_finish(head, turn)?;
                    }
                }
                Answered::Yes(Appended::HeadMoved { actual }) => self.append_booted(started_millis, actual, turn)?,
                refused => {
                    turn.log(Level::Error, format_args!("booted was not appended: {refused:?}"));
                    self.begin_restore_or_finish(Seq::ZERO, turn)?;
                }
            },
            Stage::AppendingGenesis { started_millis } => match answered {
                Answered::Yes(Appended::Committed { first, head }) => {
                    turn.log(
                        Level::Info,
                        format_args!("genesis release and booted committed seq={first:?}..={head:?}"),
                    );
                    self.genesis_batch = GenesisBatch::Empty;
                    if self.prewarm_desk {
                        self.append_prewarm(head, turn)?;
                    } else {
                        self.begin_restore_or_finish(head, turn)?;
                    }
                }
                Answered::Yes(Appended::HeadMoved { .. }) => {
                    self.scan = JournalScanState::default();
                    self.start_journal_scan(started_millis, Seq::ZERO, turn)?;
                }
                refused => {
                    turn.log(
                        Level::Error,
                        format_args!("genesis batch was not appended: {refused:?}; falling back to booted"),
                    );
                    self.genesis_batch = GenesisBatch::Empty;
                    self.append_booted(started_millis, Seq::ZERO, turn)?;
                }
            },
            Stage::AppendingBundledRefresh { started_millis } => match answered {
                Answered::Yes(Appended::Committed { first, head }) => {
                    turn.log(
                        Level::Info,
                        format_args!("bundled guests refreshed and booted committed seq={first:?}..={head:?}"),
                    );
                    self.genesis_batch = GenesisBatch::Empty;
                    self.begin_restore_or_finish(head, turn)?;
                }
                Answered::Yes(Appended::HeadMoved { actual }) => {
                    if let GenesisBatch::Prepared(batch) = self.genesis_batch.clone() {
                        self.append_bundled_refresh_batch(started_millis, actual, batch, turn)?;
                    } else {
                        self.append_booted(started_millis, actual, turn)?;
                    }
                }
                refused => {
                    turn.log(
                        Level::Warn,
                        format_args!("bundled refresh batch was not appended: {refused:?}; falling back to booted"),
                    );
                    self.genesis_batch = GenesisBatch::Empty;
                    self.append_booted(started_millis, Seq::ZERO, turn)?;
                }
            },
            Stage::Prewarming => match answered {
                Answered::Yes(Appended::Committed { first, head }) => {
                    turn.log(Level::Info, format_args!("desk prewarm appended seq={first:?}"));
                    self.begin_restore_or_finish(head, turn)?;
                }
                Answered::Yes(Appended::HeadMoved { actual }) => self.append_prewarm(actual, turn)?,
                refused => {
                    turn.log(Level::Warn, format_args!("desk prewarm was not appended: {refused:?}"));
                    self.begin_restore_or_finish(Seq::ZERO, turn)?;
                }
            },
            _ => {}
        }

        Ok(())
    }

    /// Result of publishing one restored or rebuilt stage module group into `Library`.
    #[answer]
    fn stage_published(
        &mut self,
        (answered, which): (Answered<BytesPublished>, PublishingStage),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        self.judge_published(&answered, turn)?;

        self.handle_stage_published(answered, which, turn)
    }

    /// The log moved on, and may hold a deploy of this session.
    #[tell]
    fn journal_advanced(&mut self, Advanced { head }: Advanced, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.read_deploys(head, turn)
    }

    /// What the board found a screen on trial to show.
    #[answer]
    fn screen_looked_at(
        &mut self,
        (answered, LookingAtScreen { kind }): (Answered<BoardInspectReply>, LookingAtScreen),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        self.handle_screen_looked_at(kind, &answered, turn)
    }

    /// Result of pinning one restored or rebuilt stage onto `Screens`.
    #[answer]
    fn stage_pinned(
        &mut self,
        (answered, which): (Answered<BoardReply>, PinningStage),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        match which {
            PinningStage::Restore { generation } => self.handle_restore_pinned(generation, answered, turn),
            PinningStage::Rebuild { generation } => self.handle_rebuild_pinned(generation, answered, turn),
        }
    }

    /// [`ViewerBridge`] has published the stages of `stages/active`, or did not answer: what was deployed is restored.
    #[answer]
    fn stage_set_settled(
        &mut self,
        (_, AwaitingStageSet): (Answered<StageSetSettled>, AwaitingStageSet),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        if self.stage != Stage::AwaitingStageSet {
            return Ok(());
        }

        self.start_restore_or_finish(turn)
    }

    /// Handles `Tools::CallTool` answers for startup `.bloom` imports and background stage rebuilds.
    #[answer]
    fn tool_called(
        &mut self,
        (answered, which): (Answered<Called>, CallingTool),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        match which {
            CallingTool::Rebuilding { generation, step } => {
                self.handle_rebuild_tool_answered(generation, step, answered, turn)
            }
        }
    }

    /// Handles [`SabiSeed`] settling at startup (halting boot on ABI mismatch or seed failure) or before running
    /// background upgrade rebuilds.
    #[answer]
    fn sabi_seed_ready(
        &mut self,
        (answered, which): (Answered<SabiSeedReady>, WaitingSabiSeed),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        match which {
            WaitingSabiSeed::Startup => self.handle_startup_sabi_seed_ready(answered, turn),
            WaitingSabiSeed::Rebuild => self.handle_sabi_seed_ready(answered, turn),
        }
    }

    /// Handles `BuildView` readiness checks before queuing Sabi upgrade rebuilds.
    #[answer]
    fn build_view_checked(
        &mut self,
        (answered, CheckingBuildView { attempt }): (Answered<ViewQueried>, CheckingBuildView),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        self.handle_build_view_checked(attempt, answered, turn)
    }

    /// A short timer ran out: `BuildView` is asked again whether it folded `SabiSeed`'s committed heads, or a screen on
    /// trial has had its time to stand on its new code.
    #[answer]
    fn timer_ran_out(
        &mut self,
        (answered, timer): (Answered<Slept>, BootTimer),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        match timer {
            BootTimer::Rebuild { attempt } => self.handle_rebuild_timer(attempt, &answered, turn),
            BootTimer::LookAtScreen { kind } => self.handle_look_due(kind, turn),
        }
    }
}

impl<D: DefaultPins> Boot<D> {
    /// Handles [`SabiSeed`] settling at startup so an ABI-mismatched or broken base bundle halts boot cleanly.
    fn handle_startup_sabi_seed_ready(
        &mut self,
        answered: Answered<SabiSeedReady>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        if self.stage == Stage::Done && self.sabi_gate != StartupSabiGate::WaitingDismiss {
            return Ok(());
        }
        match answered {
            Answered::Yes(SabiSeedReady { outcome: SeedOutcome::Failed { detail }, .. }) => {
                turn.log(Level::Error, format_args!("boot stopped: Sabi base seed failed: {detail}"));
                splash::fail(turn, &BootError::sabi_seed_failed(detail))?;
                self.sabi_gate = StartupSabiGate::Failed;
                self.stage = Stage::Done;
                Ok(())
            }
            Answered::No(why) => {
                let detail = text!("SabiSeed did not answer at startup ({why:?})");
                turn.log(Level::Error, format_args!("boot stopped: {detail}"));
                splash::fail(turn, &BootError::sabi_seed_failed(detail))?;

                self.sabi_gate = StartupSabiGate::Failed;
                self.stage = Stage::Done;
                Ok(())
            }
            Answered::Yes(_) => {
                let waiting_dismiss = self.sabi_gate == StartupSabiGate::WaitingDismiss;
                self.sabi_gate = StartupSabiGate::Passed;
                if waiting_dismiss {
                    return self.finish_foreground_boot(turn);
                }

                Ok(())
            }
        }
    }

    /// Dismisses the native boot splash once Desk, Sabi startup checks, and foreground startup are ready, then hands
    /// off to any background Sabi stage rebuilds.
    fn finish_foreground_boot(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        match self.sabi_gate {
            StartupSabiGate::Failed => {
                self.stage = Stage::Done;
                return Ok(());
            }
            StartupSabiGate::Pending | StartupSabiGate::WaitingDismiss => {
                self.sabi_gate = StartupSabiGate::WaitingDismiss;
                return Ok(());
            }
            StartupSabiGate::Passed => {}
        }
        splash::dismiss(turn)?;

        self.start_rebuilds_or_finish(turn)
    }

    /// Restores any stage brought back while others rebuilt, or marks boot complete.
    pub fn restore_brought_back_or_finish(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.active_rebuild = ActiveRebuild::Idle;
        if !self.pending_restores.is_empty() {
            return self.start_restore_or_finish(turn);
        }
        self.stage = Stage::Done;

        Ok(())
    }

    /// Goes on with the restore or the rebuild whose modules the library answered.
    pub fn handle_stage_published(
        &mut self,
        answered: Answered<BytesPublished>,
        which: PublishingStage,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        match which {
            PublishingStage::Restore { generation } => self.handle_restore_published(generation, answered, turn),
            PublishingStage::Rebuild { generation } => self.handle_rebuild_published(generation, answered, turn),
        }
    }

    /// Tells each screen whose deploy did not last, and so is not restored from this launch on.
    fn tell_failed_screens(&self, turn: &mut Turn<'_, Self>) {
        for kind in self.scan.deploys.newly_left() {
            let detail = text!(
                "the `{kind}` you deployed faulted or did not come up when it last ran, so this Bloomery's own runs in its place: deploy a new build of it"
            );
            Self::report_restore_warning(detail, turn);
        }
    }

    /// Keeps which kinds the module group just published makes, so a refused pin can be told from a helper actor.
    pub fn note_published_kinds(&mut self, made: &Bytes, turn: &Turn<'_, Self>) {
        self.published_kinds = made_kinds(made, turn).unwrap_or_default().into_iter().collect();
    }

    /// Whether the board refused `kind` for being no screen while the bundle that makes it also makes a pinned one: a
    /// helper actor an old journal recorded as a project, not an out-of-date stage.
    #[must_use]
    pub fn is_helper_refusal(&self, kind: &KindName, why: &str) -> bool {
        let no_screen =
            why.contains("does not stand beneath `Screens`") || why.contains("does not handle the `Pinned` protocol");

        no_screen && self.scan.pins_another_of(&self.published_kinds, kind)
    }

    /// Announces stage restoration on the boot splash when persisted stages are queued, and restores them once the
    /// stages the journal offered at `through` are published.
    fn begin_restore_or_finish(&mut self, through: Seq, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.follow_deploys(through, turn)?;
        self.tell_failed_screens(turn);
        if self.pending_restores.is_empty() {
            return self.start_restore_or_finish(turn);
        }
        splash::notify(
            turn,
            &UpdateBootSplash::opening_workspace(Str::from_static("Restoring open Studio stages"), 0.9),
        )?;
        turn.to(path::<ViewerBridge<D>>(())).ask(&AwaitStageSet { through }, &AwaitingStageSet)?;
        self.stage = Stage::AwaitingStageSet;

        Ok(())
    }

    /// Requests the next page of entries from `Journal` during boot scan.
    fn start_journal_scan(&mut self, started_millis: u64, since: Seq, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        turn.to(path::<Journal>(())).ask(&ReadEntries { since, limit: SCAN_PAGE_ENTRIES }, &Reading::Scan)?;
        self.stage = Stage::ScanningJournal { started_millis, since };

        Ok(())
    }

    /// Sends up to [`MOST_STAGING_IN_FLIGHT`] blob stage asks, or appends the atomic batch once all blobs have been
    /// staged.
    fn pump_staging(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let (is_refresh, started_millis, head, mut in_flight) = match self.stage {
            Stage::StagingGenesis { started_millis, head, in_flight } => (false, started_millis, head, in_flight),
            Stage::StagingBundledRefresh { started_millis, head, in_flight } => (true, started_millis, head, in_flight),
            _ => return Ok(()),
        };
        while in_flight < MOST_STAGING_IN_FLIGHT {
            let Some(blob) = self.pending_blobs.pop() else {
                break;
            };
            turn.to(path::<Journal>(())).ask(&StageArtifact { payload: StagePayload::Bytes(blob) }, &Staging)?;
            in_flight += 1;
        }
        if in_flight == 0 && self.pending_blobs.is_empty() {
            let GenesisBatch::Prepared(batch) = self.genesis_batch.clone() else {
                return self.append_booted(started_millis, head, turn);
            };
            if is_refresh {
                return self.append_bundled_refresh_batch(started_millis, head, batch, turn);
            }
            return self.append_genesis_batch(started_millis, head, batch, turn);
        }
        self.stage = if is_refresh {
            Stage::StagingBundledRefresh { started_millis, head, in_flight }
        } else {
            Stage::StagingGenesis { started_millis, head, in_flight }
        };

        Ok(())
    }

    /// Asks the journal to append the prepared bundled-guest refresh + `Booted` batch at `expect_head`.
    fn append_bundled_refresh_batch(
        &mut self,
        started_millis: u64,
        expect_head: Seq,
        batch: Bytes,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        turn.to(path::<Journal>(())).ask(&Append { expect_head, batch }, &Appending::Boot)?;
        self.stage = Stage::AppendingBundledRefresh { started_millis };

        Ok(())
    }

    /// Asks the journal to append the prepared genesis batch (including [`Booted`]) at `expect_head`.
    fn append_genesis_batch(
        &mut self,
        started_millis: u64,
        expect_head: Seq,
        batch: Bytes,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        turn.to(path::<Journal>(())).ask(&Append { expect_head, batch }, &Appending::Boot)?;
        self.stage = Stage::AppendingGenesis { started_millis };

        Ok(())
    }

    /// Asks the journal to append [`Booted`] of `started_millis` at `expect_head`.
    fn spawn_bundled_refresh(
        &mut self,
        started_millis: u64,
        head: Seq,
        current_release: Option<Release>,
        current_stages: Option<StageSet>,
        current_agents: Option<AgentSet>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Ok(preparer) = turn.spawn::<GenesisPreparer>(&(), GenesisPreparerConfig) else {
            return self.append_booted(started_millis, head, turn);
        };
        turn.to(preparer).ask(
            &PrepareBundledRefresh {
                current_release,
                current_active: self.scan.active_reactors.digest(),
                current_stages,
                current_active_stages: self.scan.active_stages.digest(),
                current_agents,
                current_active_agents: self.scan.active_agents.digest(),
                keeps_deploys: self.scan.deploys.is_keeping(),
                version: ReleaseVersion::current(),
                started_millis,
            },
            &PreparingRefresh,
        )?;
        self.stage = Stage::PreparingBundledRefresh { started_millis, head };
        Ok(())
    }

    fn append_booted(&mut self, started_millis: u64, expect_head: Seq, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let mut batch = Batch::new();
        if !self.scan.deploys.is_keeping() {
            batch.event(&DeploysKept, Cause::Seed)?;
        }
        batch.event(&Booted { started_millis }, Cause::Seed)?;
        let Ok(batch) = turn.put(to_bytes(&batch)?) else {
            return Err(Fault::new(&Unput)?);
        };
        turn.to(path::<Journal>(())).ask(&Append { expect_head, batch }, &Appending::Boot)?;
        self.stage = Stage::Appending { started_millis };

        Ok(())
    }

    /// Appends [`DeskPrewarm`] for the default `desk` session so its ACP agent initializes in the background.
    fn append_prewarm(&mut self, expect_head: Seq, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let mut batch = Batch::new();
        let prewarm = DeskPrewarm { session: DeskSession::first(DeskId(Str::from_static("desk"))) };
        batch.event(&prewarm, Cause::Seed)?;
        let Ok(batch) = turn.put(to_bytes(&batch)?) else {
            return self.begin_restore_or_finish(Seq::ZERO, turn);
        };
        turn.to(path::<Journal>(())).ask(&Append { expect_head, batch }, &Appending::Boot)?;
        self.stage = Stage::Prewarming;

        Ok(())
    }
}

/// Converts a faulted [`BoardEvent::ScreenEnded`] on [`PinLayer::Board`] into a visible [`StageRuntimeFault`] notice.
fn board_screen_fault_notice(event: &BoardEvent) -> Option<StageRuntimeFault> {
    let BoardEvent::ScreenEnded { name, kind, layer: PinLayer::Board, faulted: true } = event else {
        return None;
    };
    let detail = text!(
        "Pinned stage `{}` ({}) crashed and exited (`ScreenEnded {{ faulted: true }}`). Inspect `read_diagnostics` for the guest wasm trap or actor log.",
        name.key().as_str(),
        kind.as_str(),
    );
    Some(StageRuntimeFault { seq: 0, source: text!("stage {}", name.key().as_str()), detail })
}

#[cfg(test)]
mod board_event_tests {
    use super::board_screen_fault_notice;
    use aethereal_data::KindName;
    use aethereal_ui::{BoardEvent, PinLayer, PinName};

    #[test]
    fn faulted_board_screen_ended_emits_stage_runtime_fault() {
        // Catches `Boot::board_event` ignoring `BoardEvent::ScreenEnded { faulted: true }`, which allowed trapped
        // project stages to disappear silently into Void with no error banner.
        let event = BoardEvent::ScreenEnded {
            name: PinName::new("stage-1"),
            kind: KindName::new("bloomery.llm_deck"),
            layer: PinLayer::Board,
            faulted: true,
        };
        let fault = board_screen_fault_notice(&event).expect("faulted board stage must produce StageRuntimeFault");
        assert_eq!(fault.source.as_str(), "stage stage-1");
        assert!(fault.detail.as_str().contains("stage-1"));
        assert!(fault.detail.as_str().contains("bloomery.llm_deck"));

        let clean_exit = BoardEvent::ScreenEnded {
            name: PinName::new("stage-1"),
            kind: KindName::new("bloomery.llm_deck"),
            layer: PinLayer::Board,
            faulted: false,
        };
        assert!(board_screen_fault_notice(&clean_exit).is_none(), "clean exit must not emit runtime fault");

        let top_layer = BoardEvent::ScreenEnded {
            name: PinName::new("desk"),
            kind: KindName::new("bloomery.desk"),
            layer: PinLayer::Top,
            faulted: true,
        };
        assert!(board_screen_fault_notice(&top_layer).is_none(), "non-Board layers are handled separately");
    }
}
