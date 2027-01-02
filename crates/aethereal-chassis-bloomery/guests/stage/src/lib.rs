//! Generalized multi-stage coordination and worker/patch queue hub for Bloomery.
//!
//! Unlike a hardcoded FSM, every stage advertises its own optional list of [`StageAction`]s (or none at all), while
//! Bloomery provides universal foreground switching, `Area::inherit` viewport framing, transport (`Pause`/`Run`/`+1`),
//! and worker/patch queue visibility routed through the Main orchestrator.

mod agent;
mod audio;
mod branch;
pub mod colony;
mod daemons;
mod diff;
mod git;
pub mod manifest;
mod review;
mod roster;
mod sabi;
pub mod stage;
mod storage;
mod tools;
mod upgrade;
mod viewer;

pub use aethereal_bloomery_agent::{
    AgentControl, AgentLifetime, AgentStatus, AutoTriagePolicy, DEFAULT_AGENT_KIND_NAME, DataLink, DataLinkPatch,
    HumanInbox, InboxEntry, InboxEntryId, InboxEntryKind, MergeStatus, Patch, PatchId, PatchPreviewWasm,
    PatchReviewCard, colony_agent_path, is_human_actor_path,
};
pub use aethereal_bloomery_derive::stage;
pub use aethereal_bloomery_journal::{AgentId, AgentSessionId, HeadRef, ProjectId, Ref, Seq, StageId, SwarmRunId};
use aethereal_bloomery_tree::{Commit, Tree};
pub use agent::{
    StageAgentAction, StageAgentApplyOutcome, StageAgentPhase, StageAgentRole, StageAgentRoster,
    StageAgentRuntimeSettings, StageAgentScope, StageAgentSummary, StageHibernationPolicy, StageThoughtLevel,
    apply_stage_agent_action,
};
pub use audio::{
    AudioDeviceSelection, AudioInactiveReason, AudioOutputCommand, AudioOutputDevice, AudioOutputNotice,
    AudioOutputStatus, AudioSettingsSnapshot, StageAudioAction, StageAudioSync, SubscribeAudioBridge,
    sanitize_master_gain,
};
pub use branch::{BranchDiff, BranchDiffFile, BranchDiffStatus, DiffBranch};
pub use colony::{
    ApplyPatch, ColonyDeskDirective, DismissPatch, InboxAction, InboxActionHearing, InboxStageActor, LoadInbox,
    LoadPatch, OpenAgentChat, OpenHumanCode, OpenInboxEntry, PatchAction, PatchActionHearing, PatchStageActor,
    RecordPatchAttentionVerdict, ResolveInboxEntry, StageColonyAction, StageColonyAgent, StageColonySnapshot,
    StageColonySync, StageColonyTool, StageColonyToolResult, StageDeployedAgent, SubscribeAgentBridge,
    SubscribeColonyDirectives, SubscribeInboxActions, SubscribePatchActions,
};
pub use daemons::{
    StageDaemonAction, StageDaemonControlPhase, StageDaemonNotice, StageDaemonRecord, StageDaemonsAvailability,
    StageDaemonsSnapshot, StageDaemonsSync, SubscribeDaemonsBridge,
};
pub use diff::{LoadPatchFileDiff, PatchFileDiffLoaded, StagePatchFileDiffResult};
pub use git::{
    ConfigureGitRemote, GitPullOutcome, GitPushOutcome, GitRemoteConfig, GitRemoteConfigured, GitRemoteRemoved,
    GitRemoteRemovedOutcome, GitRemoteStatus, GitRemoteStatusOutcome, GitSyncDirection, GitSynced, HEADS_REF_PREFIX,
    ParsedGitUrl, PullGitRemote, PushGitRemote, RemoveGitRemote, StageGitAction, StageGitPhase, StageGitRemoteStatus,
    StageGitSync, SubscribeGitBridge, SyncedNames, apply_stage_git_action, normalize_remote_branch, parse_remote_url,
    validate_author_identity, validate_remote_config, validate_secret_name,
};
pub use manifest::{
    ACTIVE_STAGES, AnyEnvelope, Extension, ExtensionInput, MAX_STAGE_LABEL_BYTES, STAGE_SECTION_NAME,
    StageBundleManifest, StageInputForm, StageInputKind, StageInputSpec, StageManifest, StageManifestError, StageSet,
    read_stage_manifest,
};
pub use review::{
    AttachReviewCard, AudioComparison, AudioComparisonInput, CritiqueVerdict, DomainReviewAttached, DomainReviewCard,
    MetricStatus, ReviewAudioCommand, ReviewCardAttached, ReviewCritique, ReviewDomain, ReviewMetric, VisualComparison,
    VisualComparisonInput, blob_ref_from_digest,
};
pub use roster::{ProjectRosterChanged, ProjectRosterState, SubscribeProjectRoster, SyncProjectRoster};
pub use sabi::{
    AttentionFrameId, AttentionFrameRole, AttentionItem, AttentionResolution, AttentionSummary, AttentionVerdict,
    CostEntrySummary, CostProofTier, CostSummary, SteeringCadence, TrajectoryPhase,
};
pub use stage::{PlaybackStage, Stage, StageActor};
pub use storage::{
    BlobCategory, BlobCategoryStat, JournalStorageStats, StageStorageAction, StageStorageSnapshot, StageStorageSync,
    StorageLocationKind, StorageLocationStat, StorageLocationStatus, SubscribeStorageBridge, classify_blob_category,
    summarize_blob_categories,
};
pub use tools::{
    MAX_STAGE_TOOLS_PER_STAGE, OfferStageTools, RESERVED_STAGE_TOOL_NAMES, StageToolWorker, StageToolsChanged,
    StageToolsHearing, StageToolsOffered, SubscribeAllStageTools, SubscribeStageTools, UnsubscribeAllStageTools,
    UnsubscribeStageTools, WithdrawStageTools,
};
pub use upgrade::{StageUpgradeNotice, StageUpgradeState};
pub use viewer::{
    BinaryKindBadge, BuiltinViewer, FileExtension, MAX_FILE_EXTENSION_BYTES, MAX_PIN_CONTEXT_FIELDS,
    MAX_PIN_CONTEXT_KEY_BYTES, MAX_PIN_CONTEXT_SUMMARY_BYTES, MAX_PIN_CONTEXT_VALUE_BYTES, MAX_VIEWER_STATE_BYTES,
    OfferViewers, OpenReason, OpenStageTab, OpenTarget, PROBE_PIN_DEADLINE_MILLIS, PaneId, PinContext,
    ProbeActiveViewerPin, ProbePin, ProbePinReply, ResolvedFileViewer, SaveViewerState, SetViewerActive, SetViewerRect,
    StageTabId, StageTabKind, StageViewerAction, StageViewerEvent, StageViewerProbeResult, StageViewerSnapshot,
    StageViewerSync, SubscribeViewer, SubscribeViewerBridge, ViewerActiveSlot, ViewerActor, ViewerCandidate,
    ViewerDefaultEntry, ViewerDefaultScope, ViewerGuest, ViewerKind, ViewerMatcher, ViewerOrigin, ViewerSlotKey,
    ViewerSpec, ViewerTargetKind, ViewersOffered, peek_blob_kind_key, peek_envelope_schema_type,
    resolve_binary_kind_badge,
};

use aethereal_actor::{
    Beginning, Checks, Conforms, Ended, Fault, Guard, Held, Kinds, Listed, ProtocolRef, Reply, Sender, SenderTypes,
    Sent, SentBy, Speaks, Subscribers, Turn, actor, protocol,
};
use aethereal_data::{ActorId, ActorPath, Bound, Digest, Kind, KindName, Plain, Str, text};
use aethereal_tools::{ToolSheet, Tooling};
use aethereal_ui::{PinLayer, PinName};
use core::mem;
use std::collections::{BTreeMap, BTreeSet};

/// Items named by [`stages!`] and `#[stage]`, [`stage::handles!`], and [`stage::depends!`] so stage crates need not import them.
#[doc(hidden)]
pub mod __private {
    pub use crate::manifest::section;
    pub use aethereal_actor::{Anyone, Carries, Conforms, Fault, Handles, ProtocolPath, Reply, Takes, Turn, guest};
    pub use aethereal_ui::Unpin;
}

/// A stage's `Handles`: [`StageControl`] and [`aethereal_ui::Unpin`], followed by each of `$own`.
///
/// Re-exported as `aethereal_bloomery_stage::stage::handles!` for `#[actor(..., with(aethereal_bloomery_stage::stage))]`.
#[doc(hidden)]
#[macro_export]
macro_rules! stage_handles {
    ($($own:ty),* $(,)?) => {
        (
            $crate::StageControl,
            $crate::__private::Unpin,
            $crate::OpenTarget,
            $crate::SetViewerActive,
            $crate::SetViewerRect,
            $crate::ProbePin,
            $($own,)*
        )
    };
}

/// A stage's `Depends`: narrowed [`StageBus`]: [`StageGuest`], followed by each of `$own`.
///
/// Re-exported as `aethereal_bloomery_stage::stage::depends!` for `#[actor(..., with(aethereal_bloomery_stage::stage))]`.
#[doc(hidden)]
#[macro_export]
macro_rules! stage_depends {
    ($($own:ty),* $(,)?) => {
        ($crate::__private::ProtocolPath<$crate::StageBus, $crate::StageGuest>, $($own,)*)
    };
}

/// Implements [`StageControl`] and [`aethereal_ui::Unpin`] actor handlers for `$stage`, delegating to its [`Stage`]
/// implementation and proving [`StageActor`] conformance at compile time.
///
/// Pair with `#[actor(..., with(aethereal_ui::screen, aethereal_bloomery_stage::stage))]` (or
/// `#[actor(..., with(aethereal_bloomery_stage::stage))]` for headless stages) and call [`stage::begin`] in `fn begin`.
#[macro_export]
macro_rules! stages {
    ($($stage:ty),+ $(; helpers: $($helper:ty),+)? $(,)?) => {
        $(
            impl $crate::__private::Takes<$crate::StageControl> for $stage {
                type From = $crate::__private::Anyone;
            }

            impl $crate::__private::Carries<$crate::StageControl> for $stage {
                type Answers = ();
            }

            impl $crate::__private::Handles<$crate::StageControl> for $stage {
                type Returns = ();

                fn handle(
                    &mut self,
                    control: $crate::StageControl,
                    turn: &mut $crate::__private::Turn<'_, Self>,
                ) -> ::core::result::Result<(), $crate::__private::Fault> {
                    $crate::stage::__handle_control(self, control, turn)
                }
            }

            impl $crate::__private::Takes<$crate::__private::Unpin> for $stage {
                type From = $crate::__private::Anyone;
            }

            impl $crate::__private::Carries<$crate::__private::Unpin> for $stage {
                type Answers = ();
            }

            impl $crate::__private::Handles<$crate::__private::Unpin> for $stage {
                type Returns = ();

                fn handle(
                    &mut self,
                    _: $crate::__private::Unpin,
                    turn: &mut $crate::__private::Turn<'_, Self>,
                ) -> ::core::result::Result<(), $crate::__private::Fault> {
                    $crate::stage::__handle_unpin(self, turn)
                }
            }

            impl $crate::__private::Takes<$crate::OpenTarget> for $stage {
                type From = $crate::__private::Anyone;
            }

            impl $crate::__private::Carries<$crate::OpenTarget> for $stage {
                type Answers = ();
            }

            impl $crate::__private::Handles<$crate::OpenTarget> for $stage {
                type Returns = ();

                fn handle(
                    &mut self,
                    open: $crate::OpenTarget,
                    turn: &mut $crate::__private::Turn<'_, Self>,
                ) -> ::core::result::Result<(), $crate::__private::Fault> {
                    $crate::stage::__handle_open(self, open, turn)
                }
            }

            impl $crate::__private::Takes<$crate::SetViewerActive> for $stage {
                type From = $crate::__private::Anyone;
            }

            impl $crate::__private::Carries<$crate::SetViewerActive> for $stage {
                type Answers = ();
            }

            impl $crate::__private::Handles<$crate::SetViewerActive> for $stage {
                type Returns = ();

                fn handle(
                    &mut self,
                    active: $crate::SetViewerActive,
                    turn: &mut $crate::__private::Turn<'_, Self>,
                ) -> ::core::result::Result<(), $crate::__private::Fault> {
                    $crate::stage::__handle_viewer_active(self, active, turn)
                }
            }

            impl $crate::__private::Takes<$crate::SetViewerRect> for $stage {
                type From = $crate::__private::Anyone;
            }

            impl $crate::__private::Carries<$crate::SetViewerRect> for $stage {
                type Answers = ();
            }

            impl $crate::__private::Handles<$crate::SetViewerRect> for $stage {
                type Returns = ();

                fn handle(
                    &mut self,
                    rect: $crate::SetViewerRect,
                    _: &mut $crate::__private::Turn<'_, Self>,
                ) -> ::core::result::Result<(), $crate::__private::Fault> {
                    $crate::stage::__handle_viewer_rect(self, rect)
                }
            }

            impl $crate::__private::Takes<$crate::ProbePin> for $stage {
                type From = $crate::__private::Anyone;
            }

            impl $crate::__private::Carries<$crate::ProbePin> for $stage {
                type Answers = ($crate::ProbePinReply,);
            }

            impl $crate::__private::Handles<$crate::ProbePin> for $stage {
                type Returns = $crate::__private::Reply<$crate::ProbePinReply>;

                fn handle(
                    &mut self,
                    probe: $crate::ProbePin,
                    turn: &mut $crate::__private::Turn<'_, Self>,
                ) -> ::core::result::Result<$crate::__private::Reply<$crate::ProbePinReply>, $crate::__private::Fault> {
                    $crate::stage::__handle_probe_pin(self, probe, turn)
                }
            }
        )+

        const _: () = {
            const STAGES: &[&$crate::__private::section::DeclaredStage] = &[
                $(&$crate::__private::section::DeclaredStage::of::<$stage>()),+
            ];
            assert!(
                $crate::__private::section::distinct(STAGES),
                "a stage module's stages must have distinct actor kinds"
            );
            assert!(
                $crate::__private::section::valid(STAGES),
                "a stage module's stages must declare non-empty labels and normalized lowercase inputs"
            );
        };

        #[cfg(aethereal_guest)]
        $crate::__private::guest!($($stage),+ $(, $($helper),+)?);

        #[cfg(all(aethereal_guest, target_family = "wasm"))]
        const _: () = {
            const STAGES: &[&$crate::__private::section::DeclaredStage] = &[
                $(&$crate::__private::section::DeclaredStage::of::<$stage>()),+
            ];
            const LEN: usize = $crate::__private::section::len(STAGES);
            #[unsafe(link_section = "bloomery.stages")]
            #[used]
            static SECTION: [u8; LEN] = $crate::__private::section::bytes::<LEN>(STAGES);
        };
    };
}

/// Constructs the built-in pinned Void [`StageState`] entry.
#[must_use]
pub fn void_stage_state(active: bool) -> StageState {
    StageState {
        id: StageId::Void,
        title: Str::from_static("Void"),
        summary: Str::from_static("Bloomery Studio · Home canvas & main app"),
        actions: Vec::new(),
        paused: false,
        active,
        tick: 0,
        is_blank: false,
        supports_playback: false,
    }
}

/// Logical-pixel bounding rect assigned to the active board stage in Docked mode.
#[derive(Debug, Clone, Copy, PartialEq, Plain)]
#[kind(name = "bloomery.stage.rect")]
pub struct StageRect {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

/// One optional project-declared stage control (for example, a screen jump in Pong or a burst trigger in Sandbox).
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.stage.action")]
pub struct StageAction {
    pub id: Str,
    pub label: Str,
    pub active: bool,
}

/// Live state published by one hosted stage guest to [`StageBus`].
///
/// Guests never choose or supply a [`ProjectId`]; [`StageBus`] stamps the authoritative, host-assigned [`StageId`]
/// bound to the sender actor.
#[derive(Debug, Clone, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.stage.publish_state")]
pub struct PublishStageState {
    pub title: Str,
    pub summary: Str,
    pub actions: Vec<StageAction>,
    pub paused: bool,
    pub active: bool,
    pub tick: u64,
    pub is_blank: bool,
}

impl PublishStageState {
    /// Converts this guest-published report into a host-stamped [`StageState`] for `id`.
    #[must_use]
    pub fn into_stage_state(self, id: StageId) -> StageState {
        StageState {
            id,
            title: self.title,
            summary: self.summary,
            actions: self.actions,
            paused: self.paused,
            active: self.active,
            tick: self.tick,
            is_blank: self.is_blank,
            supports_playback: false,
        }
    }
}

/// Live state reported by one hosted game or interactive stage.
#[derive(Debug, Clone, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.stage.state")]
pub struct StageState {
    pub id: StageId,
    pub title: Str,
    pub summary: Str,
    pub actions: Vec<StageAction>,
    pub paused: bool,
    pub active: bool,
    pub tick: u64,
    pub is_blank: bool,
    /// Whether the bound stage actor declares handling [`StagePlayback`] in `aethereal.declared`.
    pub supports_playback: bool,
}

/// Lifecycle phase of one background worker job dispatched by Main.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.stage.worker_phase")]
pub enum WorkerPhase {
    #[default]
    Editing,
    Compiling,
    Verifying,
    Done,
    Failed,
}

/// One in-flight background worker monitored in the Queue Drawer.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.stage.worker_job")]
pub struct WorkerJob {
    pub id: u64,
    pub stage: StageId,
    pub intent: Str,
    pub phase: WorkerPhase,
    pub detail: Str,
    pub recent_steps: Vec<Str>,
    pub stream_preview: Str,
    pub elapsed_seconds: u32,
}

/// Exact pre-truncation file and line diff totals for one [`QueuedPatch`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.stage.patch_diff_stats")]
pub struct PatchDiffStats {
    pub files: u32,
    pub added: u32,
    pub removed: u32,
}

impl PatchDiffStats {
    /// Whether authoritative diff counts were recorded ahead of display truncation.
    #[must_use]
    pub const fn is_populated(self) -> bool {
        self.files > 0 || self.added > 0 || self.removed > 0
    }
}

/// One completed worker patch waiting in the Patch Queue for Main to review, merge, and apply.
#[derive(Debug, Clone, PartialEq, Plain)]
#[kind(name = "bloomery.stage.queued_patch")]
pub struct QueuedPatch {
    pub id: u64,
    pub stage: StageId,
    pub title: Str,
    pub summary: Str,
    pub branch: HeadRef,
    pub files_touched: Str,
    pub merge_status: MergeStatus,
    pub merge_error: Str,
    pub previewing: bool,
    pub diff_stats: PatchDiffStats,
    pub diff_lines: Vec<Str>,
    pub cost: CostSummary,
    pub attention: AttentionSummary,
    pub review_cards: Vec<DomainReviewCard>,
}

/// Aggregated multi-stage and worker/patch queue snapshot pushed from [`StageBus`] to `Desk`.
#[derive(Debug, Clone, PartialEq, Plain)]
#[kind(name = "bloomery.stage.hub_snapshot")]
pub struct StageHubSnapshot {
    pub active_stage: StageId,
    pub stages: Vec<StageState>,
    pub agents: Vec<StageAgentSummary>,
    pub workers: Vec<WorkerJob>,
    pub patches: Vec<QueuedPatch>,
    pub steering_cadence: SteeringCadence,
    pub available_profiles: Vec<Str>,
    pub runtime_settings: StageAgentRuntimeSettings,
    pub git_remotes: Vec<StageGitRemoteStatus>,
    pub storage: StageStorageSnapshot,
    pub daemons: StageDaemonsSnapshot,
    pub audio: AudioSettingsSnapshot,
    /// Each project moved between active, archived, and deleted, as it stands now.
    pub project_roster: Vec<ProjectRosterChanged>,
    pub viewer: StageViewerSnapshot,
    pub colony: StageColonySnapshot,
}

impl Default for StageHubSnapshot {
    fn default() -> Self {
        Self {
            active_stage: StageId::Void,
            stages: Vec::new(),
            agents: Vec::new(),
            workers: Vec::new(),
            patches: Vec::new(),
            steering_cadence: SteeringCadence::default(),
            available_profiles: Vec::new(),
            runtime_settings: StageAgentRuntimeSettings::default(),
            git_remotes: Vec::new(),
            storage: StageStorageSnapshot::default(),
            daemons: StageDaemonsSnapshot::default(),
            audio: AudioSettingsSnapshot::default(),
            project_roster: Vec::new(),
            viewer: StageViewerSnapshot::default(),
            colony: StageColonySnapshot::default(),
        }
    }
}

/// Universal lifecycle and action control messages routed from [`StageBus`] to every subscribed [`StageActor`].
///
/// Active and action controls are targeted strictly to the stage actor bound to the destination [`ProjectId`];
/// theme changes broadcast to every subscribed stage. Opt-in pause and frame-step controls live on [`StagePlayback`].
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.stage.control")]
pub enum StageControl {
    /// Tells this stage whether it is currently foreground (`true`) or parked in the background (`false`).
    SetActive(bool),
    /// Fires one project-declared [`StageAction`] on this stage.
    TriggerAction(Str),
    /// Switches themed void/stage surfaces between Sumi Dark (`true`) and Washi Light (`false`).
    SetThemeDark(bool),
}

/// Opt-in playback transport messages routed from [`StageBus`] or `ViewerBridge` strictly to stages that declare
/// handling `StagePlayback` in `aethereal.declared` (Bloomery ADR-0003 §2.2, ADR-0007 §2.4).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.stage.playback")]
pub enum StagePlayback {
    /// Pauses (`true`) or resumes (`false`) simulation and game hotkeys on this stage.
    SetPaused(bool),
    /// Advances this stage by `count` deterministic 1/60s frames.
    StepFrames(u32),
}

/// Command dispatched by [`ControlStageActor`] to a subscribed stage actor: either a universal [`StageControl`] or an
/// opt-in [`StagePlayback`] transport command.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.stage.actor_command")]
pub enum StageActorCommand {
    /// Universal stage control delivered to any [`StageActor`].
    Control(StageControl),
    /// Opt-in playback command delivered only to stages declaring [`StagePlayback`].
    Playback(StagePlayback),
}

/// Sends one [`StageActorCommand`] directly to a subscribed stage actor (live or sandboxed) by `ActorPath`.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.stage.control_actor")]
pub struct ControlStageActor {
    /// Exact actor path of the target stage actor (e.g. from `SandboxInfo::actor` or `PinnedScreen::actor`).
    pub actor: ActorPath,
    /// Stage command to deliver (`Control(...)` or `Playback(...)`).
    pub command: StageActorCommand,
}

/// Reply to [`ControlStageActor`].
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.stage.control_actor_reply")]
pub enum ControlStageActorReply {
    /// Command was delivered to the subscribed stage actor.
    Delivered,
    /// No subscribed stage actor matched `actor`.
    NotSubscribed(Str),
    /// Target stage actor is subscribed, but does not declare handling [`StagePlayback`].
    Unsupported(Str),
}

/// Control messages forwarded from [`StageBus`] exclusively to subscribed void backdrop actors.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.stage.backdrop_control")]
pub enum BackdropControl {
    /// Switches the backdrop between Sumi Dark (`true`) and Washi Light (`false`).
    SetThemeDark(bool),
    /// Tells the back-layer void backdrop whether it is visible (`true`) or fully occluded by an opaque stage overlay (`false`).
    SetVisible(bool),
}

/// Commands sent from `Desk` to [`StageBus`].
#[derive(Debug, Clone, PartialEq, Plain)]
#[kind(name = "bloomery.stage.bus_command")]
pub enum StageBusCommand {
    /// Selects which hosted stage is foreground (`StageId::Void` selects the built-in Void project).
    SelectStage(StageId),
    CreateBlankStage {
        title: Str,
    },
    /// Creates a fresh blank stage allocating an ID strictly above `min_project` and every stage ID known to `StageBus`.
    CreateBlankStageAt {
        title: Str,
        min_project: ProjectId,
    },
    /// Registers a cold-restored `Screens` stage pin if it has not yet reported live state to `StageBus`.
    RegisterRestoredStage {
        id: ProjectId,
        title: Str,
    },
    RenameStage {
        id: ProjectId,
        title: Str,
    },
    SetStageRect(Option<StageRect>),
    SetPaused(bool),
    StepFrames(u32),
    TriggerAction {
        stage: ProjectId,
        action: Str,
    },
    CancelWorker(u64),
    TogglePreviewPatch(u64),
    DiscardPatch(u64),
    CompletePatch(u64),
    SetSteeringCadence(SteeringCadence),
    RecordAttentionVerdict {
        patch_id: u64,
        frame_id: AttentionFrameId,
        fingerprint: Str,
        verdict: AttentionVerdict,
    },
    ReviewAudioPreview(ReviewAudioCommand),
    SetThemeDark(bool),
    SetBackdropVisible(bool),
    Agent(StageAgentAction),
    Git(StageGitAction),
    Viewer(StageViewerAction),
    /// Requests a fresh asynchronous storage and journal statistics scan from host `StorageBridge`.
    RefreshStorageStats,
    Daemon(StageDaemonAction),
    Audio(StageAudioAction),
    /// Dismisses a failed stage-upgrade notice for `stage` so it stays hidden across Desk reloads.
    DismissStageUpgrade(ProjectId),
    /// Moves a project between active, archived, and deleted, journaled so it stays there across launches.
    SetProjectRoster(ProjectRosterChanged),
    /// Typed colony runtime command forwarded to host `AgentBridge`.
    Colony(StageColonyAction),
    /// Typed navigation or direct tool feedback directive forwarded to `Desk` observers.
    ColonyDirective(ColonyDeskDirective),
    /// Host/test-only state upsert for synthetic stage snapshots (not part of [`StageGuest`]).
    UpsertStageState(StageState),
}

/// Host-authoritative binding mapping a live pinned screen's [`ActorPath`] to its durable [`ProjectId`].
///
/// Sent by `Boot`, `BundleTools`, and `QueueBridge` whenever a project stage screen is pinned onto
/// `Screens`. Not part of [`StageGuest`], so stage guests cannot forge or reassign project identity.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.stage.bind_actor")]
pub struct BindStageActor {
    pub actor: ActorPath,
    pub stage: ProjectId,
}

/// Host-only request asking [`StageBus`] to reserve the next unused [`ProjectId`] strictly above `min_project` and
/// every stage known to the bus. Answered with [`ProjectId`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.stage.allocate_project_id")]
pub struct AllocateProjectId {
    pub min_project: ProjectId,
}

/// Native host layout commands forwarded from [`StageBus`] to `StageFrameBridge` / `Screens`.
#[derive(Debug, Clone, PartialEq, Plain)]
#[kind(name = "bloomery.stage.frame_update")]
pub enum StageFrameUpdate {
    SetRect(Option<StageRect>),
    SetActivePin(StageId),
    SetActiveViewerPin(PinName),
}

/// User queue/review commands forwarded from [`StageBus`] to the host `QueueBridge`.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.stage.queue_action")]
pub enum StageQueueAction {
    CancelWorker(u64),
    TogglePreviewPatch(u64),
    DiscardPatch(u64),
    CompletePatch(u64),
    SetSteeringCadence(SteeringCadence),
    RecordAttentionVerdict { patch_id: u64, frame_id: AttentionFrameId, fingerprint: Str, verdict: AttentionVerdict },
    ReviewAudioPreview(ReviewAudioCommand),
    LoadPatchFileDiff { request_id: u64, patch_id: u64, path: Str },
    Agent(StageAgentAction),
    SetProjectRoster(ProjectRosterChanged),
    RegisterVerifiedPatch(Box<VerifiedPatchRegistration>),
}

/// Optional commit reference carried on [`VerifiedPatchRegistration`] without `Option<T>`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.stage.patch_commit_ref")]
pub enum PatchCommitRef {
    #[default]
    Absent,
    At(Ref<Commit>),
}

impl PatchCommitRef {
    /// Referenced commit when [`Self::At`].
    #[must_use]
    pub const fn commit(self) -> Option<Ref<Commit>> {
        match self {
            Self::Absent => None,
            Self::At(commit) => Some(commit),
        }
    }
}

/// Optional tree reference carried on [`VerifiedPatchRegistration`] without `Option<T>`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.stage.patch_tree_ref")]
pub enum PatchTreeRef {
    #[default]
    Absent,
    At(Ref<Tree>),
}

impl PatchTreeRef {
    /// Referenced tree when [`Self::At`].
    #[must_use]
    pub const fn tree(self) -> Option<Ref<Tree>> {
        match self {
            Self::Absent => None,
            Self::At(tree) => Some(tree),
        }
    }
}

/// Optional kind override for a [`VerifiedPatchPin`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.stage.patch_pin_kind")]
pub enum PatchPinKind {
    #[default]
    Auto,
    Kind(KindName),
}

/// Optional layer override for a [`VerifiedPatchPin`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.stage.patch_pin_layer")]
pub enum PatchPinLayer {
    #[default]
    Auto,
    Layer(PinLayer),
}

/// Optional board pin specification attached to a [`VerifiedPatchRegistration`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.stage.verified_patch_pin")]
pub enum VerifiedPatchPin {
    #[default]
    Absent,
    Pin {
        name: PinName,
        kind: PatchPinKind,
        layer: PatchPinLayer,
    },
}

/// Host-internal registration handing a receiver-verified [`Patch`] execution record from `AgentBridge` to
/// `QueueBridge` so `PatchStage` actions (`Apply to main`, `Live Preview`, `Dismiss`, `LoadPatchFileDiff`,
/// `RecordAttentionVerdict`) operate without legacy sender-side `enqueue_patch`.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.stage.verified_patch_registration")]
pub struct VerifiedPatchRegistration {
    pub patch_id: u64,
    pub stage: StageId,
    pub title: Str,
    pub summary: Str,
    pub branch: HeadRef,
    pub crate_dir: Str,
    pub commit: PatchCommitRef,
    pub base_commit: PatchCommitRef,
    pub base_tree: PatchTreeRef,
    pub tree: Ref<Tree>,
    pub build: Seq,
    pub pin: VerifiedPatchPin,
    pub files_touched: Str,
    pub files_changed: u32,
    pub added_lines: u32,
    pub removed_lines: u32,
    pub diff_lines: Vec<Str>,
    /// Whether the patch merges into its target, whose commit was `base_commit`.
    pub merge_status: MergeStatus,
    pub cost: CostSummary,
    pub attention: AttentionSummary,
    pub attention_report_json: Str,
}

/// Authoritative worker and patch queue projection pushed from the host `QueueBridge` into [`StageBus`].
#[derive(Debug, Clone, Default, PartialEq, Plain)]
#[kind(name = "bloomery.stage.queue_sync")]
pub struct StageQueueSync {
    pub agents: Vec<StageAgentSummary>,
    pub workers: Vec<WorkerJob>,
    pub patches: Vec<QueuedPatch>,
    pub steering_cadence: SteeringCadence,
    pub available_profiles: Vec<Str>,
    pub runtime_settings: StageAgentRuntimeSettings,
}

/// Live reactor or view fault observed in the journal and broadcast to studio observers (`Desk`) so failures never
/// hide silently behind an endlessly thinking composer.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.stage.runtime_fault")]
pub struct StageRuntimeFault {
    pub seq: u64,
    pub source: Str,
    pub detail: Str,
}

/// Sent by a stage guest on startup so it receives [`StageControl`] commands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.stage.subscribe_stage")]
pub struct SubscribeStage;

/// Sent by the void backdrop guest on startup so it receives [`BackdropControl`] commands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.stage.subscribe_backdrop")]
pub struct SubscribeBackdrop;

/// Sent by `Desk` on startup so it receives [`StageHubSnapshot`] updates.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.stage.subscribe_observer")]
pub struct SubscribeObserver;

/// Read-only one-shot snapshot ask for isolated offscreen `Desk` instances: clones the current [`StageHubSnapshot`]
/// without subscribing to future live broadcasts or mutating [`StageBus`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.stage.read_snapshot")]
pub struct ReadStageSnapshot;

/// Seeds an isolated child-`Engine` [`StageBus`] with a read-only copy of a parent [`StageHubSnapshot`] (ADR-0077).
#[derive(Debug, Clone, PartialEq, Plain)]
#[kind(name = "bloomery.stage.seed_snapshot")]
pub struct SeedStageSnapshot(pub StageHubSnapshot);

/// Sent by `StageFrameBridge` on startup so it forwards layout updates to `Screens`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.stage.subscribe_frame_bridge")]
pub struct SubscribeFrameBridge;

/// Sent by the host `QueueBridge` on startup so it receives [`StageQueueAction`] commands from `Desk`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.stage.subscribe_queue_bridge")]
pub struct SubscribeQueueBridge;

/// Configuration for [`StageBus`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.stage.bus_config")]
pub struct StageBusConfig;

type BackdropHearing = (BackdropControl,);
/// Narrow protocol covering the user-stage-facing messages on [`StageBus`].
///
/// User stage crates declare `#[actor(..., depends(StageBus as StageGuest))]` and address [`StageBus`] through
/// `path_as::<StageBus, StageGuest>(())`. Only `StageGuest`'s reliances are frozen into the guest's declared
/// metadata, so Desk, Queue, Review, Backdrop, Git, and upgrade handlers evolving on [`StageBus`] never break
/// pre-compiled user stage `.wasm` modules.
#[protocol(
    SubscribeStage,
    PublishStageState,
    SubscribeViewer,
    SaveViewerState,
    OfferStageTools(answers = StageToolsOffered),
    WithdrawStageTools,
)]
pub struct StageGuest;

type ObserverHearing = (StageHubSnapshot, StageRuntimeFault, StageUpgradeNotice);
type AgentBridgeHearing = (StageColonyAction,);
type ColonyDirectiveHearing = (ColonyDeskDirective,);
type FrameBridgeHearing = (StageFrameUpdate,);
type QueueBridgeHearing = (StageQueueAction,);
type GitBridgeHearing = (StageGitAction,);
type StorageBridgeHearing = (StageStorageAction,);
type DaemonsBridgeHearing = (StageDaemonAction,);
type AudioBridgeHearing = (StageAudioAction,);
type RosterHearing = (ProjectRosterChanged,);
type ViewerBridgeHearing = (StageViewerEvent,);

/// Current stage viewport rectangle tracked by [`StageBus`].
#[derive(Debug, Clone, Copy, PartialEq, Plain)]
#[kind(name = "bloomery.stage.rect_state")]
enum StageRectState {
    Unlaid,
    Laid(StageRect),
}

impl StageRectState {
    fn from_option(value: Option<StageRect>) -> Self {
        value.map_or(Self::Unlaid, Self::Laid)
    }

    fn as_option(self) -> Option<StageRect> {
        match self {
            Self::Unlaid => None,
            Self::Laid(rect) => Some(rect),
        }
    }
}

/// Held `Desk` request waiting for host `QueueBridge` to finish loading one file's full unified diff.
#[derive(Bound)]
#[kind(name = "bloomery.stage.pending_file_diff")]
struct PendingFileDiff {
    held: Held<PatchFileDiffLoaded>,
    patch_id: u64,
    path: Str,
}

#[derive(Bound)]
#[kind(name = "bloomery.stage.pending_viewer_probe")]
struct PendingViewerProbe {
    held: Held<ProbePinReply>,
}

/// Checked sender handed to [`StageBus::subscribe_stage`]: every stage speaks [`StageActor`], and stages opting
/// into playback controls additionally speak [`PlaybackStage`] as declared in `aethereal.declared`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StageSubscriber {
    pub actor: ProtocolRef<StageActor>,
    pub playback: Option<ProtocolRef<PlaybackStage>>,
    pub patch_stage: Option<ProtocolRef<PatchStageActor>>,
    pub inbox_stage: Option<ProtocolRef<InboxStageActor>>,
}

/// Guard for [`SubscribeStage`]: admits any actor speaking [`StageActor`] and probes whether it also speaks
/// [`PlaybackStage`] via `aethereal.declared` (Bloomery ADR-0003 §2.2).
pub struct SubscribesStage;

impl Guard<StageBus> for SubscribesStage {
    type Sent = StageSubscriber;
}

impl Checks<StageBus, SubscribeStage> for SubscribesStage {
    fn admits(_: &StageBus, _: &SubscribeStage, sender: &Sender<'_>) -> Option<StageSubscriber> {
        StageSubscriber::from_sender(sender)
    }
}

impl Sent for StageSubscriber {
    const TYPES: SenderTypes = SenderTypes::Speaking(<<StageActor as Listed>::Kinds as Kinds>::KINDS);

    fn from_sender(sender: &Sender<'_>) -> Option<Self> {
        let actor = sender.speaking::<StageActor>()?;
        let playback = sender.speaking::<PlaybackStage>();
        let patch_stage = sender.speaking::<PatchStageActor>();
        let inbox_stage = sender.speaking::<InboxStageActor>();
        Some(Self { actor, playback, patch_stage, inbox_stage })
    }
}

impl<Me: Conforms<StageActor>> SentBy<Me, ()> for StageSubscriber {}

/// One subscribed stage actor currently bound to its host-assigned [`ProjectId`].
#[derive(Bound)]
#[kind(name = "bloomery.stage.bound_actor")]
struct BoundStageActor {
    stage: ProjectId,
    actor: ProtocolRef<StageActor>,
    playback: Option<ProtocolRef<PlaybackStage>>,
    path: ActorPath,
    last_active_sent: bool,
}

/// One subscribed stage actor waiting for the host's [`BindStageActor`] message to assign its [`ProjectId`].
#[derive(Bound)]
#[kind(name = "bloomery.stage.unbound_actor")]
struct UnboundStageActor {
    path: ActorPath,
    actor: ProtocolRef<StageActor>,
    playback: Option<ProtocolRef<PlaybackStage>>,
    patch_stage: Option<ProtocolRef<PatchStageActor>>,
    inbox_stage: Option<ProtocolRef<InboxStageActor>>,
}

/// Held [`OfferStageTools`] request buffered until [`BindStageActor`] assigns the caller's [`ProjectId`].
#[derive(Bound)]
#[kind(name = "bloomery.stage.pending_tool_offer")]
struct PendingToolOffer {
    sender_id: ActorId,
    held: Held<StageToolsOffered>,
    tools: Vec<ToolSheet>,
    worker: ProtocolRef<Tooling>,
}

/// One live pinned file viewer actor connected via [`SubscribeViewer`].
#[derive(Bound)]
#[kind(name = "bloomery.stage.attached_viewer")]
struct AttachedViewer {
    pin_name: PinName,
    actor: ProtocolRef<ViewerActor>,
    path: ActorPath,
}

/// Root pub-sub coordinator connecting `Desk`, hosted stages, and `Screens` framing.
#[derive(Bound)]
#[kind(name = "bloomery.stage.bus")]
pub struct StageBus {
    stages: Subscribers<StageActor>,
    actor_bindings: BTreeMap<ActorPath, ProjectId>,
    bound_stages: Vec<BoundStageActor>,
    unbound_stages: Vec<UnboundStageActor>,
    pending_reports: BTreeMap<ActorPath, PublishStageState>,
    pending_tool_offers: BTreeMap<ActorPath, PendingToolOffer>,
    reserved_projects: BTreeSet<ProjectId>,
    backdrops: Subscribers<BackdropHearing>,
    observers: Subscribers<ObserverHearing>,
    frame_bridges: Subscribers<FrameBridgeHearing>,
    queue_bridges: Subscribers<QueueBridgeHearing>,
    git_bridges: Subscribers<GitBridgeHearing>,
    storage_bridges: Subscribers<StorageBridgeHearing>,
    daemons_bridges: Subscribers<DaemonsBridgeHearing>,
    audio_bridges: Subscribers<AudioBridgeHearing>,
    roster_listeners: Subscribers<RosterHearing>,
    viewer_bridges: Subscribers<ViewerBridgeHearing>,
    agent_bridges: Subscribers<AgentBridgeHearing>,
    colony_directive_listeners: Subscribers<ColonyDirectiveHearing>,
    attached_viewers: Vec<AttachedViewer>,
    stage_tools: tools::StageToolsRegistry,
    active_stage: StageId,
    stage_rect: StageRectState,
    stage_states: Vec<StageState>,
    agents: Vec<StageAgentSummary>,
    workers: Vec<WorkerJob>,
    patches: Vec<QueuedPatch>,
    steering_cadence: SteeringCadence,
    available_profiles: Vec<Str>,
    runtime_settings: StageAgentRuntimeSettings,
    git_remotes: Vec<StageGitRemoteStatus>,
    storage: StageStorageSnapshot,
    daemons: StageDaemonsSnapshot,
    audio: AudioSettingsSnapshot,
    viewer: StageViewerSnapshot,
    colony: StageColonySnapshot,
    title_overrides: Vec<(ProjectId, Str)>,
    next_blank_stage: ProjectId,
    theme_dark: bool,
    backdrop_visible: bool,
    next_file_diff_request: u64,
    pending_file_diffs: BTreeMap<u64, PendingFileDiff>,
    next_viewer_probe_request: u64,
    pending_viewer_probes: BTreeMap<u64, PendingViewerProbe>,
    stage_upgrades: BTreeMap<ProjectId, StageUpgradeNotice>,
    /// The last notice of guests kept over an upgrade, told to each observer that comes: none once all are up to date.
    kept_guests: Vec<Str>,
    project_roster: BTreeMap<ProjectId, ProjectRosterState>,
}

impl StageBus {
    fn active_board_pin(&self) -> StageId {
        let StageId::Project(project) = self.active_stage else {
            return StageId::Void;
        };
        let is_live = self.stage_states.iter().any(|item| item.id == self.active_stage && !item.is_blank);
        if is_live {
            StageId::Project(project)
        } else {
            StageId::Void
        }
    }

    fn active_frame_pin_update(&self) -> StageFrameUpdate {
        self.viewer.active_pin().map_or_else(
            || StageFrameUpdate::SetActivePin(self.active_board_pin()),
            |pin| StageFrameUpdate::SetActiveViewerPin(pin.clone()),
        )
    }

    fn snapshot(&self) -> StageHubSnapshot {
        StageHubSnapshot {
            active_stage: self.active_stage,
            stages: self.stage_states.clone(),
            agents: self.agents.clone(),
            workers: self.workers.clone(),
            patches: self.patches.clone(),
            steering_cadence: self.steering_cadence,
            available_profiles: self.available_profiles.clone(),
            runtime_settings: self.runtime_settings,
            git_remotes: self.git_remotes.clone(),
            storage: self.storage.clone(),
            daemons: self.daemons.clone(),
            audio: self.audio.clone(),
            project_roster: self
                .project_roster
                .iter()
                .map(|(&project, &state)| ProjectRosterChanged { project, state })
                .collect(),
            viewer: self.viewer.clone(),
            colony: self.colony.clone(),
        }
    }

    /// Whether `project` was archived or soft-deleted, so nothing about its upgrades is shown.
    fn is_project_put_away(&self, project: ProjectId) -> bool {
        self.project_roster.get(&project).is_some_and(|state| *state != ProjectRosterState::Active)
    }

    /// Moves `changed.project` on the roster, forgetting its upgrade notice once it is put away.
    fn place_on_roster(&mut self, changed: ProjectRosterChanged) {
        self.project_roster.insert(changed.project, changed.state);
        if changed.state != ProjectRosterState::Active {
            self.stage_upgrades.remove(&changed.project);
        }
    }

    fn dispatch_git_action(&mut self, action: &StageGitAction, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if !self.git_bridges.references().is_empty() {
            turn.to(&self.git_bridges).send(action)?;
            return Ok(());
        }
        if apply_stage_git_action(&mut self.git_remotes, action) {
            self.broadcast_snapshot(turn)?;
        }
        Ok(())
    }

    fn apply_standalone_agent_action(&mut self, agent_action: &StageAgentAction) -> bool {
        apply_stage_agent_action(&mut self.agents, &mut self.runtime_settings, &self.available_profiles, agent_action)
            != StageAgentApplyOutcome::Unchanged
    }

    fn dispatch_queue_action(&mut self, action: StageQueueAction, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if !self.queue_bridges.references().is_empty() {
            turn.to(&self.queue_bridges).send(&action)?;
            return Ok(());
        }
        let changed = match action {
            StageQueueAction::CancelWorker(id) => {
                let before = self.workers.len();
                self.workers.retain(|job| job.id != id);
                self.workers.len() != before
            }
            StageQueueAction::TogglePreviewPatch(id) => {
                let found = self.patches.iter().any(|patch| patch.id == id);
                if found {
                    for patch in &mut self.patches {
                        patch.previewing = patch.id == id && !patch.previewing;
                    }
                }
                found
            }
            StageQueueAction::DiscardPatch(id) | StageQueueAction::CompletePatch(id) => {
                let before = self.patches.len();
                self.patches.retain(|patch| patch.id != id);
                self.patches.len() != before
            }
            StageQueueAction::SetSteeringCadence(cadence) => {
                let updated = self.steering_cadence != cadence;
                self.steering_cadence = cadence;
                updated
            }
            StageQueueAction::RecordAttentionVerdict { patch_id, frame_id, verdict, .. } => {
                let mut updated = false;
                if let Some(patch) = self.patches.iter_mut().find(|patch| patch.id == patch_id) {
                    if let Some(item) = patch.attention.items.iter_mut().find(|item| item.frame_id == frame_id) {
                        item.verdict = verdict;
                        updated = true;
                    }
                }
                updated
            }
            StageQueueAction::ReviewAudioPreview(_)
            | StageQueueAction::LoadPatchFileDiff { .. }
            | StageQueueAction::SetProjectRoster(_)
            | StageQueueAction::RegisterVerifiedPatch(_) => false,
            StageQueueAction::Agent(agent_action) => self.apply_standalone_agent_action(&agent_action),
        };
        if changed {
            self.broadcast_snapshot(turn)?;
        }
        Ok(())
    }

    fn broadcast_snapshot(&self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        turn.to(&self.observers).send(&self.snapshot())?;
        Ok(())
    }

    fn next_available_project_id(&self, min_project: ProjectId) -> ProjectId {
        let mut next = self.next_blank_stage.max(min_project).max(ProjectId::new(1));
        let bump = |project: ProjectId, acc: &mut ProjectId| {
            *acc = (*acc).max(project.next());
        };
        for state in &self.stage_states {
            if let Some(project) = state.id.project() {
                bump(project, &mut next);
            }
        }
        for &project in self.stage_upgrades.keys() {
            bump(project, &mut next);
        }
        for agent in &self.agents {
            if let StageAgentScope::Project(project) = agent.scope {
                bump(project, &mut next);
            }
        }
        for worker in &self.workers {
            if let Some(project) = worker.stage.project() {
                bump(project, &mut next);
            }
        }
        for patch in &self.patches {
            if let Some(project) = patch.stage.project() {
                bump(project, &mut next);
            }
        }
        for &(project, _) in &self.title_overrides {
            bump(project, &mut next);
        }
        for &project in self.actor_bindings.values() {
            bump(project, &mut next);
        }
        for &project in &self.reserved_projects {
            bump(project, &mut next);
        }
        for &project in self.project_roster.keys() {
            bump(project, &mut next);
        }
        next
    }

    fn is_project_paused(&self, project: ProjectId) -> bool {
        self.stage_states.iter().any(|item| item.id == StageId::Project(project) && item.paused)
    }

    fn sync_active_stages(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let target = if self.viewer.active_pin().is_some() {
            None
        } else {
            self.active_stage.project()
        };
        for bound in &mut self.bound_stages {
            let should_be_active = target == Some(bound.stage);
            if bound.last_active_sent != should_be_active {
                bound.last_active_sent = should_be_active;
                turn.to(bound.actor).send(&StageControl::SetActive(should_be_active))?;
            }
        }
        Ok(())
    }

    fn project_supports_playback(&self, project: ProjectId) -> bool {
        self.bound_stages.iter().any(|bound| bound.stage == project && bound.playback.is_some())
    }

    fn send_to_project_stage(
        &self,
        project: ProjectId,
        control: &StageControl,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        for bound in &self.bound_stages {
            if bound.stage == project {
                turn.to(bound.actor).send(control)?;
            }
        }
        Ok(())
    }

    fn send_playback_to_project_stage(
        &self,
        project: ProjectId,
        playback: &StagePlayback,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        for bound in &self.bound_stages {
            if bound.stage == project {
                if let Some(target) = bound.playback {
                    turn.to(target).send(playback)?;
                }
            }
        }
        Ok(())
    }

    fn upsert_stage_state(&mut self, mut state: StageState, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let prev_pin = self.active_frame_pin_update();
        if let Some(project) = state.id.project() {
            self.next_blank_stage = self.next_blank_stage.max(project.next());
            self.reserved_projects.remove(&project);
            if let Some((_, custom_title)) = self.title_overrides.iter().find(|(id, _)| *id == project) {
                state.title = custom_title.clone();
            }
        }
        if let Some(existing) = self.stage_states.iter_mut().find(|item| item.id == state.id) {
            *existing = state;
        } else {
            self.stage_states.push(state);
            self.stage_states.sort_by_key(|item| item.id);
        }
        let next_pin = self.active_frame_pin_update();
        if next_pin != prev_pin {
            turn.to(&self.frame_bridges).send(&next_pin)?;
        }
        self.broadcast_snapshot(turn)
    }

    fn apply_guest_report(
        &mut self,
        project: ProjectId,
        report: PublishStageState,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let mut state = report.into_stage_state(StageId::Project(project));
        state.active = self.active_stage == StageId::Project(project);
        state.supports_playback = self.project_supports_playback(project);
        self.upsert_stage_state(state, turn)
    }

    fn create_blank_stage(
        &mut self,
        title: &Str,
        min_project: ProjectId,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let project = self.next_available_project_id(min_project);
        self.next_blank_stage = project.next();
        let id = StageId::Project(project);
        let trimmed = title.as_str().trim();
        let resolved_title = if trimmed.is_empty() {
            project.codename()
        } else {
            Str::copy_str(trimmed)
        };
        for state in &mut self.stage_states {
            state.active = false;
        }
        self.stage_states.push(StageState {
            id,
            title: resolved_title,
            summary: Str::from_static("Blank stage · Ready to build"),
            actions: Vec::new(),
            paused: false,
            active: true,
            tick: 0,
            is_blank: true,
            supports_playback: false,
        });
        self.active_stage = id;
        if !self.viewer_bridges.references().is_empty() {
            turn.to(&self.viewer_bridges).send(&StageViewerEvent::ActiveStageChanged(id))?;
        }
        turn.to(&self.frame_bridges).send(&self.active_frame_pin_update())?;
        self.sync_active_stages(turn)?;
        self.broadcast_snapshot(turn)
    }

    fn register_restored_stage(
        &mut self,
        project: ProjectId,
        title: Str,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        self.next_blank_stage = self.next_blank_stage.max(project.next());
        let id = StageId::Project(project);
        if self.stage_states.iter().any(|state| state.id == id) {
            return Ok(());
        }
        let override_title = self.title_overrides.iter().find(|(k, _)| *k == project).map(|(_, label)| label.clone());
        let resolved_title = override_title.unwrap_or_else(|| {
            if title.as_str().trim().is_empty() {
                project.codename()
            } else {
                title
            }
        });
        let active = self.active_stage == id;
        self.stage_states.push(StageState {
            id,
            title: resolved_title,
            summary: Str::from_static("Restored stage"),
            actions: Vec::new(),
            paused: false,
            active,
            tick: 0,
            is_blank: false,
            supports_playback: false,
        });
        self.stage_states.sort_by_key(|state| state.id);
        self.broadcast_snapshot(turn)
    }

    /// Follows the box the desk gives the stage, and tells whoever draws or views it.
    fn set_stage_rect(&mut self, rect: Option<StageRect>, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.stage_rect = StageRectState::from_option(rect);
        turn.to(&self.frame_bridges).send(&StageFrameUpdate::SetRect(rect))?;
        if !self.viewer_bridges.references().is_empty() {
            turn.to(&self.viewer_bridges).send(&StageViewerEvent::ViewportChanged(rect))?;
        }
        Ok(())
    }

    fn set_active_stage_paused(&mut self, paused: bool, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if let StageId::Project(stage) = self.active_stage {
            let allows_playback = self.project_supports_playback(stage)
                || self.stage_states.iter().any(|item| item.id == self.active_stage && item.supports_playback);
            if !allows_playback {
                return Ok(());
            }
            if let Some(state) = self.stage_states.iter_mut().find(|item| item.id == self.active_stage) {
                state.paused = paused;
            }
            self.send_playback_to_project_stage(stage, &StagePlayback::SetPaused(paused), turn)?;
            self.broadcast_snapshot(turn)?;
        }
        Ok(())
    }

    fn step_active_stage_frames(&mut self, count: u32, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let steps = count.clamp(1, 300);
        if let StageId::Project(stage) = self.active_stage {
            let allows_playback = self.project_supports_playback(stage)
                || self.stage_states.iter().any(|item| item.id == self.active_stage && item.supports_playback);
            if !allows_playback {
                return Ok(());
            }
            if let Some(state) = self.stage_states.iter_mut().find(|item| item.id == self.active_stage) {
                state.tick = state.tick.saturating_add(u64::from(steps));
            }
            self.send_playback_to_project_stage(stage, &StagePlayback::StepFrames(steps), turn)?;
            self.broadcast_snapshot(turn)?;
        }
        Ok(())
    }

    fn select_stage_command(&mut self, target: StageId, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.active_stage = target;
        for state in &mut self.stage_states {
            state.active = state.id == target;
        }
        if !self.viewer_bridges.references().is_empty() {
            turn.to(&self.viewer_bridges).send(&StageViewerEvent::ActiveStageChanged(target))?;
        }
        turn.to(&self.frame_bridges).send(&self.active_frame_pin_update())?;
        self.sync_active_stages(turn)?;
        self.broadcast_snapshot(turn)
    }

    pub fn queued_patch_diff_blob(
        queued: &QueuedPatch,
    ) -> aethereal_bloomery_journal::Ref<aethereal_bloomery_journal::Blob> {
        blob_ref_from_digest(Digest::of(&queued.id.to_le_bytes()))
            .unwrap_or_else(|| unreachable!("Blob Ref from digest is always valid"))
    }

    pub fn build_load_patch(&self, patch_id: u64) -> Option<LoadPatch> {
        if let Some(queued) = self.patches.iter().find(|item| item.id == patch_id) {
            let author = match &queued.branch {
                HeadRef::DeskAgent(agent) => *agent,
                _ => AgentId::new(1),
            };
            let diff_text = if queued.diff_lines.is_empty() {
                Str::empty()
            } else {
                let mut buf = String::new();
                for (index, line) in queued.diff_lines.iter().enumerate() {
                    if index > 0 {
                        buf.push('\n');
                    }
                    buf.push_str(line.as_str());
                }
                Str::from_owned(buf)
            };
            let summary = if queued.summary.is_empty() {
                queued.title.clone()
            } else {
                queued.summary.clone()
            };
            let patch = Patch {
                patch_id: PatchId::new(queued.id),
                author,
                source_branch: queued.branch.clone(),
                target_branch: HeadRef::EngineMain,
                summary,
                diff_blob: Self::queued_patch_diff_blob(queued),
                build_ids: Vec::new(),
                review_card: PatchReviewCard::Absent,
                sabi_evidence: Vec::new(),
                preview_wasm: PatchPreviewWasm::Absent,
            };
            let cost = queued.cost.is_present().then(|| queued.cost.clone());
            let attention =
                (queued.attention.has_findings() || queued.attention.has_overrides()).then(|| queued.attention.clone());
            return Some(LoadPatch { patch, diff_text, cost, attention, review_cards: queued.review_cards.clone() });
        }
        self.colony.patches.iter().find(|item| item.patch.patch_id.raw() == patch_id).cloned()
    }

    pub fn build_load_inbox(&self) -> LoadInbox {
        let mut inbox = self.colony.inbox.clone();
        let mut next_entry_id = inbox.entries.iter().map(|entry| entry.id.raw()).max().unwrap_or(0);
        for queued in &self.patches {
            let already_present = inbox.entries.iter().any(|entry| {
                entry.kind == InboxEntryKind::Patch
                    && entry.attachments.iter().any(|link| {
                        link.kind_key == <Patch as Kind>::KEY && link.blob == Self::queued_patch_diff_blob(queued)
                    })
            });
            if already_present {
                continue;
            }
            next_entry_id = next_entry_id.saturating_add(1);
            let sender_agent = match &queued.branch {
                HeadRef::DeskAgent(agent) => *agent,
                _ => AgentId::new(1),
            };
            let sender = self.colony.agents.iter().find(|entry| entry.agent_id == sender_agent).map_or_else(
                || {
                    colony_agent_path(
                        &ActorPath::new("bloomery.agent_bridge.actor"),
                        aethereal_data::KindName::new(DEFAULT_AGENT_KIND_NAME),
                        u64::from(sender_agent.raw()),
                    )
                },
                |entry| entry.path.clone(),
            );
            let body = if queued.summary.is_empty() {
                queued.files_touched.clone()
            } else {
                queued.summary.clone()
            };
            inbox.push(InboxEntry {
                id: InboxEntryId::new(next_entry_id),
                kind: InboxEntryKind::Patch,
                sender,
                title: queued.title.clone(),
                body,
                attachments: vec![DataLink {
                    kind_key: <Patch as Kind>::KEY,
                    blob: Self::queued_patch_diff_blob(queued),
                    label: text!("Patch #{}", queued.id),
                    patch: DataLinkPatch::None,
                }],
                created_at_millis: 0,
                read: false,
                resolved: false,
            });
        }
        LoadInbox { inbox }
    }

    fn push_hydration_updates(&self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if self.viewer_bridges.references().is_empty() {
            return Ok(());
        }
        let inbox_payload = self.build_load_inbox();
        turn.to(&self.viewer_bridges).send(&StageViewerEvent::HydrateInbox { payload: inbox_payload })?;
        for queued in &self.patches {
            if let Some(payload) = self.build_load_patch(queued.id) {
                turn.to(&self.viewer_bridges)
                    .send(&StageViewerEvent::HydratePatch { patch_id: queued.id, payload: Box::new(payload) })?;
            }
        }
        for payload in &self.colony.patches {
            let patch_id = payload.patch.patch_id.raw();
            turn.to(&self.viewer_bridges)
                .send(&StageViewerEvent::HydratePatch { patch_id, payload: Box::new(payload.clone()) })?;
        }
        Ok(())
    }

    fn rename_stage(&mut self, project: ProjectId, title: &Str, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let trimmed = title.as_str().trim();
        if trimmed.is_empty() {
            return Ok(());
        }
        let renamed = Str::copy_str(trimmed);
        if let Some((_, existing_override)) = self.title_overrides.iter_mut().find(|(k, _)| *k == project) {
            *existing_override = renamed.clone();
        } else {
            self.title_overrides.push((project, renamed.clone()));
        }
        if let Some(state) = self.stage_states.iter_mut().find(|item| item.id == StageId::Project(project)) {
            state.title = renamed;
        }
        self.broadcast_snapshot(turn)
    }
}

#[actor]
impl StageBus {
    #[allow(clippy::unnecessary_wraps, reason = "actor begin returns Result")]
    fn begin(_: StageBusConfig, _: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        Ok(Self {
            stages: Subscribers::new(),
            actor_bindings: BTreeMap::new(),
            bound_stages: Vec::new(),
            unbound_stages: Vec::new(),
            pending_reports: BTreeMap::new(),
            pending_tool_offers: BTreeMap::new(),
            reserved_projects: BTreeSet::new(),
            backdrops: Subscribers::new(),
            observers: Subscribers::new(),
            frame_bridges: Subscribers::new(),
            queue_bridges: Subscribers::new(),
            git_bridges: Subscribers::new(),
            storage_bridges: Subscribers::new(),
            daemons_bridges: Subscribers::new(),
            audio_bridges: Subscribers::new(),
            roster_listeners: Subscribers::new(),
            viewer_bridges: Subscribers::new(),
            agent_bridges: Subscribers::new(),
            colony_directive_listeners: Subscribers::new(),
            attached_viewers: Vec::new(),
            stage_tools: tools::StageToolsRegistry::new(),
            active_stage: StageId::Void,
            stage_rect: StageRectState::Unlaid,
            stage_states: vec![void_stage_state(true)],
            agents: Vec::new(),
            workers: Vec::new(),
            patches: Vec::new(),
            steering_cadence: SteeringCadence::default(),
            available_profiles: Vec::new(),
            runtime_settings: StageAgentRuntimeSettings::default(),
            git_remotes: Vec::new(),
            storage: StageStorageSnapshot::default(),
            daemons: StageDaemonsSnapshot::default(),
            audio: AudioSettingsSnapshot::default(),
            viewer: StageViewerSnapshot::default(),
            colony: StageColonySnapshot::default(),
            title_overrides: Vec::new(),
            next_blank_stage: ProjectId::new(1),
            theme_dark: true,
            backdrop_visible: true,
            next_file_diff_request: 1,
            pending_file_diffs: BTreeMap::new(),
            next_viewer_probe_request: 1,
            pending_viewer_probes: BTreeMap::new(),
            stage_upgrades: BTreeMap::new(),
            kept_guests: Vec::new(),
            project_roster: BTreeMap::new(),
        })
    }

    #[tell]
    fn subscribe_stage(&mut self, _: SubscribeStage, turn: &mut Turn<'_, Self, SubscribesStage>) -> Result<(), Fault> {
        let StageSubscriber { actor: who, playback, patch_stage, inbox_stage } = *turn.from();
        if !self.stages.subscribe(turn, who) {
            return Ok(());
        }
        let path = turn.path_of(who.into());
        if let Some(actor_path) = path {
            if let Some(&project) = self.actor_bindings.get(&actor_path) {
                let is_active = self.active_stage == StageId::Project(project);
                self.bound_stages.retain(|item| item.actor.id() != who.id() && item.path != actor_path);
                self.bound_stages.push(BoundStageActor {
                    stage: project,
                    actor: who,
                    playback,
                    path: actor_path,
                    last_active_sent: is_active,
                });
                let supports_playback = self.project_supports_playback(project);
                if let Some(state) = self.stage_states.iter_mut().find(|item| item.id == StageId::Project(project)) {
                    state.supports_playback = supports_playback;
                }
                turn.to(who).send(&StageControl::SetActive(is_active))?;
                turn.to(who).send(&StageControl::SetThemeDark(self.theme_dark))?;
                if self.is_project_paused(project) {
                    if let Some(target) = playback {
                        turn.to(target).send(&StagePlayback::SetPaused(true))?;
                    }
                }
                return Ok(());
            }
            self.unbound_stages.retain(|item| item.actor.id() != who.id() && item.path != actor_path);
            self.unbound_stages.push(UnboundStageActor {
                path: actor_path.clone(),
                actor: who,
                playback,
                patch_stage,
                inbox_stage,
            });
            if !self.viewer_bridges.references().is_empty() {
                turn.to(&self.viewer_bridges).send(&StageViewerEvent::StageAttached {
                    actor: who,
                    playback,
                    patch_stage,
                    inbox_stage,
                    path: actor_path,
                })?;
            }
        }
        turn.to(who).send(&StageControl::SetActive(false))?;
        turn.to(who).send(&StageControl::SetThemeDark(self.theme_dark))?;
        Ok(())
    }

    #[tell]
    fn bind_stage_actor(&mut self, binding: BindStageActor, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let BindStageActor { actor, stage: project } = binding;
        self.next_blank_stage = self.next_blank_stage.max(project.next());
        self.actor_bindings.insert(actor.clone(), project);

        if let Some(index) = self.unbound_stages.iter().position(|item| item.path == actor) {
            let unbound = self.unbound_stages.remove(index);
            let is_active = self.active_stage == StageId::Project(project);
            self.bound_stages.retain(|item| item.actor.id() != unbound.actor.id() && item.path != unbound.path);
            self.bound_stages.push(BoundStageActor {
                stage: project,
                actor: unbound.actor,
                playback: unbound.playback,
                path: unbound.path,
                last_active_sent: is_active,
            });
            let supports_playback = self.project_supports_playback(project);
            if let Some(state) = self.stage_states.iter_mut().find(|item| item.id == StageId::Project(project)) {
                state.supports_playback = supports_playback;
            }
            if is_active {
                turn.to(unbound.actor).send(&StageControl::SetActive(true))?;
            }
            if self.is_project_paused(project) {
                if let Some(target) = unbound.playback {
                    turn.to(target).send(&StagePlayback::SetPaused(true))?;
                }
            }
        } else if let Some(existing) = self.bound_stages.iter_mut().find(|item| item.path == actor) {
            existing.stage = project;
            let supports_playback = self.project_supports_playback(project);
            if let Some(state) = self.stage_states.iter_mut().find(|item| item.id == StageId::Project(project)) {
                state.supports_playback = supports_playback;
            }
            self.sync_active_stages(turn)?;
        }

        if let Some(report) = self.pending_reports.remove(&actor) {
            self.apply_guest_report(project, report, turn)?;
        }

        if let Some(pending) = self.pending_tool_offers.remove(&actor) {
            let reply = self.stage_tools.offer(project, pending.tools, pending.worker, turn)?;
            turn.answer(pending.held, &reply)?;
        }

        Ok(())
    }

    #[request]
    #[allow(clippy::unnecessary_wraps, reason = "actor request handler returns Result<_, Fault>")]
    fn allocate_project_id(&mut self, req: AllocateProjectId) -> Result<ProjectId, Fault> {
        let project = self.next_available_project_id(req.min_project);
        self.reserved_projects.insert(project);
        Ok(project)
    }

    #[tell]
    fn subscribe_backdrop(
        &mut self,
        _: SubscribeBackdrop,
        turn: &mut Turn<'_, Self, Speaks<BackdropHearing>>,
    ) -> Result<(), Fault> {
        let who = *turn.from();
        if self.backdrops.subscribe(turn, who) {
            turn.to(who).send(&BackdropControl::SetThemeDark(self.theme_dark))?;
            turn.to(who).send(&BackdropControl::SetVisible(self.backdrop_visible))?;
        }
        Ok(())
    }

    #[request]
    #[allow(clippy::unnecessary_wraps, reason = "actor request handler returns Result<_, Fault>")]
    fn read_snapshot(&mut self, _: ReadStageSnapshot) -> Result<StageHubSnapshot, Fault> {
        Ok(self.snapshot())
    }

    #[tell]
    fn seed_snapshot(&mut self, SeedStageSnapshot(snapshot): SeedStageSnapshot) -> Result<(), Fault> {
        self.active_stage = snapshot.active_stage;
        self.stage_states = snapshot.stages;
        self.agents = snapshot.agents;
        self.workers = snapshot.workers;
        self.patches = snapshot.patches;
        self.steering_cadence = snapshot.steering_cadence;
        self.available_profiles = snapshot.available_profiles;
        self.runtime_settings = snapshot.runtime_settings;
        self.git_remotes = snapshot.git_remotes;
        self.storage = snapshot.storage;
        self.daemons = snapshot.daemons;
        self.viewer = snapshot.viewer;
        self.colony = snapshot.colony;
        self.project_roster.clear();
        for changed in snapshot.project_roster {
            self.project_roster.insert(changed.project, changed.state);
        }

        Ok(())
    }

    #[request]
    fn control_actor(
        &mut self,
        request: ControlStageActor,
        turn: &mut Turn<'_, Self>,
    ) -> Result<ControlStageActorReply, Fault> {
        let target = self
            .bound_stages
            .iter()
            .find(|item| item.path == request.actor)
            .map(|item| (item.actor, item.playback))
            .or_else(|| {
                self.unbound_stages
                    .iter()
                    .find(|item| item.path == request.actor)
                    .map(|item| (item.actor, item.playback))
            });
        let Some((who, playback)) = target else {
            return Ok(ControlStageActorReply::NotSubscribed(text!(
                "stage actor `{}` is not subscribed to StageBus",
                request.actor
            )));
        };

        match request.command {
            StageActorCommand::Control(control) => {
                turn.to(who).send(&control)?;
                Ok(ControlStageActorReply::Delivered)
            }
            StageActorCommand::Playback(cmd) => {
                let Some(target) = playback else {
                    return Ok(ControlStageActorReply::Unsupported(text!(
                        "stage actor `{}` does not handle StagePlayback",
                        request.actor
                    )));
                };
                turn.to(target).send(&cmd)?;
                Ok(ControlStageActorReply::Delivered)
            }
        }
    }

    #[request]
    fn load_patch_file_diff(
        &mut self,
        request: LoadPatchFileDiff,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Reply<PatchFileDiffLoaded>, Fault> {
        if self.queue_bridges.references().is_empty() {
            return Ok(Reply::Now(PatchFileDiffLoaded::Unavailable {
                patch_id: request.patch_id,
                path: request.path,
                reason: Str::from_static("Queue diff loader is unavailable"),
            }));
        }
        let request_id = self.next_file_diff_request;
        self.next_file_diff_request = self.next_file_diff_request.saturating_add(1);
        let (held, later) = turn.hold();
        let action =
            StageQueueAction::LoadPatchFileDiff { request_id, patch_id: request.patch_id, path: request.path.clone() };
        self.pending_file_diffs
            .insert(request_id, PendingFileDiff { held, patch_id: request.patch_id, path: request.path });
        turn.to(&self.queue_bridges).send(&action)?;
        Ok(Reply::Later(later))
    }

    #[tell]
    fn patch_file_diff_result(
        &mut self,
        reply: StagePatchFileDiffResult,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        if let Some(pending) = self.pending_file_diffs.remove(&reply.request_id) {
            turn.answer(pending.held, &reply.result)?;
        }
        Ok(())
    }

    #[tell]
    fn subscribe_observer(
        &mut self,
        _: SubscribeObserver,
        turn: &mut Turn<'_, Self, Speaks<ObserverHearing>>,
    ) -> Result<(), Fault> {
        let who = *turn.from();
        if self.observers.subscribe(turn, who) {
            turn.to(who).send(&self.snapshot())?;
            for notice in self.stage_upgrades.values() {
                turn.to(who).send(notice)?;
            }
            if !self.kept_guests.is_empty() {
                let state = StageUpgradeState::Kept { guests: self.kept_guests.clone() };
                turn.to(who).send(&StageUpgradeNotice { state })?;
            }
        }
        Ok(())
    }

    #[tell]
    fn subscribe_frame_bridge(
        &mut self,
        _: SubscribeFrameBridge,
        turn: &mut Turn<'_, Self, Speaks<FrameBridgeHearing>>,
    ) -> Result<(), Fault> {
        let who = *turn.from();
        if self.frame_bridges.subscribe(turn, who) {
            turn.to(who).send(&self.active_frame_pin_update())?;
            turn.to(who).send(&StageFrameUpdate::SetRect(self.stage_rect.as_option()))?;
        }
        Ok(())
    }

    #[tell]
    fn subscribe_queue_bridge(
        &mut self,
        _: SubscribeQueueBridge,
        turn: &mut Turn<'_, Self, Speaks<QueueBridgeHearing>>,
    ) -> Result<(), Fault> {
        let who = *turn.from();
        let _ = self.queue_bridges.subscribe(turn, who);
        Ok(())
    }

    #[tell]
    fn subscribe_git_bridge(
        &mut self,
        _: SubscribeGitBridge,
        turn: &mut Turn<'_, Self, Speaks<GitBridgeHearing>>,
    ) -> Result<(), Fault> {
        let who = *turn.from();
        let _ = self.git_bridges.subscribe(turn, who);
        Ok(())
    }

    #[tell]
    fn sync_git(&mut self, sync: StageGitSync, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.git_remotes = sync.remotes;
        self.broadcast_snapshot(turn)
    }

    #[tell]
    fn subscribe_agent_bridge(
        &mut self,
        _: SubscribeAgentBridge,
        turn: &mut Turn<'_, Self, Speaks<AgentBridgeHearing>>,
    ) -> Result<(), Fault> {
        let who = *turn.from();
        let _ = self.agent_bridges.subscribe(turn, who);
        Ok(())
    }

    #[tell]
    fn subscribe_colony_directives(
        &mut self,
        _: SubscribeColonyDirectives,
        turn: &mut Turn<'_, Self, Speaks<ColonyDirectiveHearing>>,
    ) -> Result<(), Fault> {
        let who = *turn.from();
        let _ = self.colony_directive_listeners.subscribe(turn, who);
        Ok(())
    }

    #[tell]
    fn sync_colony(&mut self, sync: StageColonySync, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.colony = sync.snapshot;
        self.push_hydration_updates(turn)?;
        self.broadcast_snapshot(turn)
    }

    #[tell]
    fn subscribe_storage_bridge(
        &mut self,
        _: SubscribeStorageBridge,
        turn: &mut Turn<'_, Self, Speaks<StorageBridgeHearing>>,
    ) -> Result<(), Fault> {
        let who = *turn.from();
        let _ = self.storage_bridges.subscribe(turn, who);
        Ok(())
    }

    #[tell]
    fn sync_storage(&mut self, sync: StageStorageSync, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.storage = sync.snapshot;
        self.broadcast_snapshot(turn)
    }

    #[tell]
    fn subscribe_daemons_bridge(
        &mut self,
        _: SubscribeDaemonsBridge,
        turn: &mut Turn<'_, Self, Speaks<DaemonsBridgeHearing>>,
    ) -> Result<(), Fault> {
        let who = *turn.from();
        let _ = self.daemons_bridges.subscribe(turn, who);
        Ok(())
    }

    #[tell]
    fn sync_daemons(&mut self, sync: StageDaemonsSync, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.daemons = sync.snapshot;
        self.broadcast_snapshot(turn)
    }

    #[tell]
    fn subscribe_audio_bridge(
        &mut self,
        _: SubscribeAudioBridge,
        turn: &mut Turn<'_, Self, Speaks<AudioBridgeHearing>>,
    ) -> Result<(), Fault> {
        let who = *turn.from();
        let _ = self.audio_bridges.subscribe(turn, who);
        Ok(())
    }

    #[tell]
    fn sync_audio(&mut self, sync: StageAudioSync, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.audio = sync.snapshot;
        self.broadcast_snapshot(turn)
    }

    #[tell]
    fn subscribe_viewer_bridge(
        &mut self,
        _: SubscribeViewerBridge,
        turn: &mut Turn<'_, Self, Speaks<ViewerBridgeHearing>>,
    ) -> Result<(), Fault> {
        let who = *turn.from();
        if self.viewer_bridges.subscribe(turn, who) {
            turn.to(who).send(&StageViewerEvent::ActiveStageChanged(self.active_stage))?;
            turn.to(who).send(&StageViewerEvent::ViewportChanged(self.stage_rect.as_option()))?;
            for attached in &self.attached_viewers {
                turn.to(who).send(&StageViewerEvent::Attached {
                    pin_name: attached.pin_name.clone(),
                    actor: attached.actor,
                    path: attached.path.clone(),
                })?;
            }
            for unbound in &self.unbound_stages {
                turn.to(who).send(&StageViewerEvent::StageAttached {
                    actor: unbound.actor,
                    playback: unbound.playback,
                    patch_stage: unbound.patch_stage,
                    inbox_stage: unbound.inbox_stage,
                    path: unbound.path.clone(),
                })?;
            }
            for (path, report) in &self.pending_reports {
                turn.to(who)
                    .send(&StageViewerEvent::StageStateReported { path: path.clone(), report: report.clone() })?;
            }
            turn.to(who).send(&StageViewerEvent::ThemeChanged(self.theme_dark))?;
            let inbox_payload = self.build_load_inbox();
            turn.to(who).send(&StageViewerEvent::HydrateInbox { payload: inbox_payload })?;
        }
        Ok(())
    }

    #[tell]
    fn sync_viewer(&mut self, sync: StageViewerSync, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let prev_pin = self.active_frame_pin_update();
        self.viewer = sync.snapshot;
        let next_pin = self.active_frame_pin_update();
        if next_pin != prev_pin {
            turn.to(&self.frame_bridges).send(&next_pin)?;
        }
        self.sync_active_stages(turn)?;
        self.broadcast_snapshot(turn)
    }

    #[request]
    fn probe_active_viewer_pin(
        &mut self,
        request: ProbeActiveViewerPin,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Reply<ProbePinReply>, Fault> {
        if self.viewer_bridges.references().is_empty() {
            return Ok(Reply::Now(ProbePinReply::empty()));
        }
        let request_id = self.next_viewer_probe_request;
        self.next_viewer_probe_request = self.next_viewer_probe_request.saturating_add(1);
        let (held, later) = turn.hold();
        self.pending_viewer_probes.insert(request_id, PendingViewerProbe { held });
        turn.to(&self.viewer_bridges).send(&StageViewerEvent::ProbePin {
            request_id,
            pane: request.pane,
            point: request.point,
        })?;
        Ok(Reply::Later(later))
    }

    #[tell]
    fn viewer_probe_result(&mut self, result: StageViewerProbeResult, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if let Some(pending) = self.pending_viewer_probes.remove(&result.request_id) {
            turn.answer(pending.held, &result.reply)?;
        }
        Ok(())
    }

    #[tell]
    fn subscribe_viewer(
        &mut self,
        msg: SubscribeViewer,
        turn: &mut Turn<'_, Self, Speaks<ViewerActor>>,
    ) -> Result<(), Fault> {
        let who = *turn.from();
        let Some(actor_path) = turn.path_of(who.into()) else {
            return Ok(());
        };
        turn.watch(who);
        self.attached_viewers
            .retain(|item| item.actor.id() != who.id() && item.path != actor_path && item.pin_name != msg.pin_name);
        self.attached_viewers.push(AttachedViewer {
            pin_name: msg.pin_name.clone(),
            actor: who,
            path: actor_path.clone(),
        });
        if !self.viewer_bridges.references().is_empty() {
            turn.to(&self.viewer_bridges).send(&StageViewerEvent::Attached {
                pin_name: msg.pin_name,
                actor: who,
                path: actor_path,
            })?;
        }
        Ok(())
    }

    #[tell]
    fn save_viewer_state(&mut self, state: SaveViewerState, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if turn.read(&state.state).len() > MAX_VIEWER_STATE_BYTES {
            return Ok(());
        }
        let sender = *turn.from();
        let Some(actor_path) = turn.path_of(sender) else {
            return Ok(());
        };
        if !self.viewer_bridges.references().is_empty() {
            turn.to(&self.viewer_bridges).send(&StageViewerEvent::SaveState { actor_path, state })?;
        }
        Ok(())
    }

    #[request]
    fn offer_viewers(&mut self, offer: OfferViewers, turn: &mut Turn<'_, Self>) -> Result<ViewersOffered, Fault> {
        let sender = *turn.from();
        let Some(actor_path) = turn.path_of(sender) else {
            return Ok(ViewersOffered::Refused(Str::from_static("viewer offer sender identity is unavailable")));
        };
        for spec in &offer.specs {
            if spec.label.as_str().trim().is_empty() {
                return Ok(ViewersOffered::Refused(Str::from_static("viewer spec label must not be empty")));
            }
            if spec.matchers.is_empty() {
                return Ok(ViewersOffered::Refused(Str::from_static("viewer spec must declare at least one matcher")));
            }
        }
        let count = u32::try_from(offer.specs.len()).unwrap_or(u32::MAX);
        if !self.viewer_bridges.references().is_empty() {
            turn.to(&self.viewer_bridges).send(&StageViewerEvent::Offered { actor_path, specs: offer.specs })?;
        }
        Ok(ViewersOffered::Accepted { count })
    }

    #[tell]
    fn report_runtime_fault(&mut self, fault: StageRuntimeFault, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        turn.to(&self.observers).send(&fault)?;
        Ok(())
    }

    #[tell]
    fn report_stage_upgrade(&mut self, notice: StageUpgradeNotice, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if notice.state.stage().is_some_and(|stage| self.is_project_put_away(stage)) {
            return Ok(());
        }
        match &notice.state {
            StageUpgradeState::Rebuilding { stage, .. } | StageUpgradeState::Failed { stage, .. } => {
                self.stage_upgrades.insert(*stage, notice.clone());
            }
            StageUpgradeState::Ready { stage } => {
                self.stage_upgrades.remove(stage);
            }
            StageUpgradeState::Kept { guests } => self.kept_guests.clone_from(guests),
        }
        turn.to(&self.observers).send(&notice)?;
        Ok(())
    }

    #[tell]
    fn subscribe_project_roster(
        &mut self,
        _: SubscribeProjectRoster,
        turn: &mut Turn<'_, Self, Speaks<RosterHearing>>,
    ) -> Result<(), Fault> {
        let who = *turn.from();
        let _ = self.roster_listeners.subscribe(turn, who);
        Ok(())
    }

    #[tell]
    fn sync_project_roster(&mut self, sync: SyncProjectRoster, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        for entry in sync.entries {
            self.place_on_roster(entry);
        }
        self.broadcast_snapshot(turn)
    }

    #[tell]
    fn sync_queue(&mut self, sync: StageQueueSync, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.agents = sync.agents;
        self.workers = sync.workers;
        self.patches = sync.patches;
        self.steering_cadence = sync.steering_cadence;
        self.available_profiles = sync.available_profiles;
        self.runtime_settings = sync.runtime_settings;
        self.push_hydration_updates(turn)?;
        self.broadcast_snapshot(turn)
    }

    #[tell]
    fn publish_stage_state(&mut self, report: PublishStageState, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let sender = *turn.from();
        if let Some(project) =
            self.bound_stages.iter().find(|item| item.actor.id() == sender.id()).map(|item| item.stage)
        {
            return self.apply_guest_report(project, report, turn);
        }
        let Some(actor_path) = turn.path_of(sender) else {
            return Ok(());
        };
        if let Some(&project) = self.actor_bindings.get(&actor_path) {
            return self.apply_guest_report(project, report, turn);
        }
        self.pending_reports.insert(actor_path.clone(), report.clone());
        if !self.viewer_bridges.references().is_empty() {
            turn.to(&self.viewer_bridges).send(&StageViewerEvent::StageStateReported { path: actor_path, report })?;
        }
        Ok(())
    }

    /// Host-internal registration forwarding a receiver-verified patch from `AgentBridge` to `QueueBridge`.
    #[tell]
    fn register_verified_patch(
        &mut self,
        registration: VerifiedPatchRegistration,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        self.dispatch_queue_action(StageQueueAction::RegisterVerifiedPatch(Box::new(registration)), turn)
    }

    #[tell]
    fn command(&mut self, command: StageBusCommand, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        match command {
            StageBusCommand::SelectStage(target) => {
                self.select_stage_command(target, turn)?;
            }
            StageBusCommand::CreateBlankStage { title } => {
                self.create_blank_stage(&title, ProjectId::new(1), turn)?;
            }
            StageBusCommand::CreateBlankStageAt { title, min_project } => {
                self.create_blank_stage(&title, min_project, turn)?;
            }
            StageBusCommand::RegisterRestoredStage { id, title } => {
                self.register_restored_stage(id, title, turn)?;
            }
            StageBusCommand::RenameStage { id, title } => {
                self.rename_stage(id, &title, turn)?;
            }
            StageBusCommand::SetStageRect(rect) => {
                self.set_stage_rect(rect, turn)?;
            }
            StageBusCommand::SetPaused(paused) => {
                self.set_active_stage_paused(paused, turn)?;
            }
            StageBusCommand::StepFrames(count) => {
                self.step_active_stage_frames(count, turn)?;
            }
            StageBusCommand::TriggerAction { stage, action } => {
                self.send_to_project_stage(stage, &StageControl::TriggerAction(action), turn)?;
            }
            StageBusCommand::CancelWorker(id) => {
                self.dispatch_queue_action(StageQueueAction::CancelWorker(id), turn)?;
            }
            StageBusCommand::TogglePreviewPatch(id) => {
                self.dispatch_queue_action(StageQueueAction::TogglePreviewPatch(id), turn)?;
            }
            StageBusCommand::DiscardPatch(id) => {
                self.dispatch_queue_action(StageQueueAction::DiscardPatch(id), turn)?;
            }
            StageBusCommand::CompletePatch(id) => {
                self.dispatch_queue_action(StageQueueAction::CompletePatch(id), turn)?;
            }
            StageBusCommand::SetSteeringCadence(cadence) => {
                self.dispatch_queue_action(StageQueueAction::SetSteeringCadence(cadence), turn)?;
            }
            StageBusCommand::RecordAttentionVerdict { patch_id, frame_id, fingerprint, verdict } => {
                let action = StageQueueAction::RecordAttentionVerdict { patch_id, frame_id, fingerprint, verdict };
                self.dispatch_queue_action(action, turn)?;
            }
            StageBusCommand::ReviewAudioPreview(audio_command) => {
                self.dispatch_queue_action(StageQueueAction::ReviewAudioPreview(audio_command), turn)?;
            }
            StageBusCommand::SetThemeDark(dark) => {
                self.theme_dark = dark;
                turn.to(&self.stages).send(&StageControl::SetThemeDark(dark))?;
                turn.to(&self.backdrops).send(&BackdropControl::SetThemeDark(dark))?;
                if !self.viewer_bridges.references().is_empty() {
                    turn.to(&self.viewer_bridges).send(&StageViewerEvent::ThemeChanged(dark))?;
                }
            }
            StageBusCommand::SetBackdropVisible(visible) => {
                if self.backdrop_visible != visible {
                    self.backdrop_visible = visible;
                    turn.to(&self.backdrops).send(&BackdropControl::SetVisible(visible))?;
                }
            }
            StageBusCommand::Agent(action) => {
                self.dispatch_queue_action(StageQueueAction::Agent(action), turn)?;
            }
            StageBusCommand::Git(action) => {
                self.dispatch_git_action(&action, turn)?;
            }
            StageBusCommand::Viewer(action) => {
                if !self.viewer_bridges.references().is_empty() {
                    match &action {
                        StageViewerAction::OpenPatchStage { patch_id, .. } => {
                            if let Some(payload) = self.build_load_patch(*patch_id) {
                                turn.to(&self.viewer_bridges).send(&StageViewerEvent::HydratePatch {
                                    patch_id: *patch_id,
                                    payload: Box::new(payload),
                                })?;
                            }
                        }
                        StageViewerAction::OpenInboxStage { .. } => {
                            let payload = self.build_load_inbox();
                            turn.to(&self.viewer_bridges).send(&StageViewerEvent::HydrateInbox { payload })?;
                        }
                        _ => {}
                    }
                    turn.to(&self.viewer_bridges).send(&StageViewerEvent::Action(action))?;
                }
            }
            StageBusCommand::Colony(action) => {
                if !self.agent_bridges.references().is_empty() {
                    turn.to(&self.agent_bridges).send(&action)?;
                }
            }
            StageBusCommand::ColonyDirective(directive) => {
                if !self.colony_directive_listeners.references().is_empty() {
                    turn.to(&self.colony_directive_listeners).send(&directive)?;
                }
            }
            StageBusCommand::RefreshStorageStats => {
                if !self.storage_bridges.references().is_empty() {
                    turn.to(&self.storage_bridges).send(&StageStorageAction::Refresh)?;
                }
            }
            StageBusCommand::Daemon(action) => {
                if !self.daemons_bridges.references().is_empty() {
                    turn.to(&self.daemons_bridges).send(&action)?;
                }
            }
            StageBusCommand::Audio(action) => {
                if !self.audio_bridges.references().is_empty() {
                    turn.to(&self.audio_bridges).send(&action)?;
                }
            }
            StageBusCommand::DismissStageUpgrade(stage) => {
                self.stage_upgrades.remove(&stage);
            }
            StageBusCommand::SetProjectRoster(changed) => {
                self.place_on_roster(changed);
                turn.to(&self.roster_listeners).send(&changed)?;
                self.dispatch_queue_action(StageQueueAction::SetProjectRoster(changed), turn)?;
                self.broadcast_snapshot(turn)?;
            }
            StageBusCommand::UpsertStageState(state) => {
                self.upsert_stage_state(state, turn)?;
            }
        }
        Ok(())
    }

    #[request]
    fn offer_stage_tools(
        &mut self,
        offer: OfferStageTools,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Reply<StageToolsOffered>, Fault> {
        let sender = *turn.from();
        let Some(actor_path) = turn.path_of(sender) else {
            return Ok(Reply::Now(StageToolsOffered::Refused(Str::from_static("stage actor identity is unavailable"))));
        };
        if let Some(&project) = self.actor_bindings.get(&actor_path) {
            let reply = self.stage_tools.offer(project, offer.tools, offer.worker, turn)?;
            return Ok(Reply::Now(reply));
        }
        if let Some(previous) = self.pending_tool_offers.remove(&actor_path) {
            turn.answer(
                previous.held,
                &StageToolsOffered::Refused(Str::from_static("superseded by a newer OfferStageTools request")),
            )?;
        }
        let (held, later) = turn.hold();
        turn.watch(sender);
        turn.watch(offer.worker);
        self.pending_tool_offers.insert(
            actor_path,
            PendingToolOffer { sender_id: sender.id(), held, tools: offer.tools, worker: offer.worker },
        );
        Ok(Reply::Later(later))
    }

    #[tell]
    fn withdraw_stage_tools(&mut self, _: WithdrawStageTools, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let sender = *turn.from();
        let Some(actor_path) = turn.path_of(sender) else {
            return Ok(());
        };
        if let Some(&project) = self.actor_bindings.get(&actor_path) {
            self.stage_tools.withdraw(project, turn)?;
        }
        Ok(())
    }

    #[tell]
    fn subscribe_stage_tools(
        &mut self,
        subscribe: SubscribeStageTools,
        turn: &mut Turn<'_, Self, Speaks<StageToolsHearing>>,
    ) -> Result<(), Fault> {
        self.stage_tools.subscribe_stage(subscribe.project, turn)
    }

    #[tell]
    fn unsubscribe_stage_tools(
        &mut self,
        unsubscribe: UnsubscribeStageTools,
        turn: &mut Turn<'_, Self, Speaks<StageToolsHearing>>,
    ) -> Result<(), Fault> {
        self.stage_tools.unsubscribe_stage(unsubscribe.project, turn);
        Ok(())
    }

    #[tell]
    fn subscribe_all_stage_tools(
        &mut self,
        _: SubscribeAllStageTools,
        turn: &mut Turn<'_, Self, Speaks<StageToolsHearing>>,
    ) -> Result<(), Fault> {
        self.stage_tools.subscribe_all(turn)
    }

    #[tell]
    fn unsubscribe_all_stage_tools(
        &mut self,
        _: UnsubscribeAllStageTools,
        turn: &mut Turn<'_, Self, Speaks<StageToolsHearing>>,
    ) -> Result<(), Fault> {
        self.stage_tools.unsubscribe_all(turn);
        Ok(())
    }

    #[ended]
    fn ended(&mut self, ended: Ended, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let gone = ended.actor().id();
        self.stages.ended(&ended);
        let mut removed_paths = Vec::new();
        self.bound_stages.retain(|item| {
            if item.actor.id() == gone {
                removed_paths.push(item.path.clone());
                false
            } else {
                true
            }
        });
        self.unbound_stages.retain(|item| {
            if item.actor.id() == gone {
                removed_paths.push(item.path.clone());
                false
            } else {
                true
            }
        });
        for removed in removed_paths {
            self.actor_bindings.remove(&removed);
            self.pending_reports.remove(&removed);
            if !self.viewer_bridges.references().is_empty() {
                turn.to(&self.viewer_bridges).send(&StageViewerEvent::StageDetached { path: removed })?;
            }
        }
        let dead_offer_paths: Vec<ActorPath> = self
            .pending_tool_offers
            .iter()
            .filter(|(_, pending)| pending.sender_id == gone || pending.worker.id() == gone)
            .map(|(path, _)| path.clone())
            .collect();
        for dead_path in dead_offer_paths {
            if let Some(pending) = self.pending_tool_offers.remove(&dead_path) {
                turn.answer(
                    pending.held,
                    &StageToolsOffered::Refused(Str::from_static("stage actor ended before host binding")),
                )?;
            }
        }
        self.backdrops.ended(&ended);
        self.observers.ended(&ended);
        self.frame_bridges.ended(&ended);
        self.queue_bridges.ended(&ended);
        if self.queue_bridges.references().is_empty() && !self.pending_file_diffs.is_empty() {
            let pending = mem::take(&mut self.pending_file_diffs);
            for (_, item) in pending {
                let result = PatchFileDiffLoaded::Unavailable {
                    patch_id: item.patch_id,
                    path: item.path,
                    reason: Str::from_static("Queue diff loader disconnected"),
                };
                turn.answer(item.held, &result)?;
            }
        }
        self.git_bridges.ended(&ended);
        self.storage_bridges.ended(&ended);
        self.daemons_bridges.ended(&ended);
        self.audio_bridges.ended(&ended);
        self.roster_listeners.ended(&ended);
        self.agent_bridges.ended(&ended);
        self.colony_directive_listeners.ended(&ended);
        self.viewer_bridges.ended(&ended);
        if self.viewer_bridges.references().is_empty() && !self.pending_viewer_probes.is_empty() {
            let pending = mem::take(&mut self.pending_viewer_probes);
            for (_, item) in pending {
                turn.answer(item.held, &ProbePinReply::empty())?;
            }
        }
        let mut detached_paths = Vec::new();
        self.attached_viewers.retain(|item| {
            if item.actor.id() == gone {
                detached_paths.push(item.path.clone());
                false
            } else {
                true
            }
        });
        if !self.viewer_bridges.references().is_empty() {
            for path in detached_paths {
                turn.to(&self.viewer_bridges).send(&StageViewerEvent::Detached { path })?;
            }
        }
        self.stage_tools.ended(&ended, turn)
    }
}

const _: () = {
    const fn assert_stage_bus_conforms_to_stage_guest<T: Conforms<StageGuest>>() {}
    const fn assert_stage_bus_conforms_to_viewer_guest<T: Conforms<ViewerGuest>>() {}
    assert_stage_bus_conforms_to_stage_guest::<StageBus>();
    assert_stage_bus_conforms_to_viewer_guest::<StageBus>();
};

#[cfg(feature = "host")]
impl<H: aethereal_substrate::Host> aethereal_substrate::Bootstrap<H> for StageBus {
    const SECTION: &'static str = "stage";
    type Settings = ();
    type Needs = ();
    type Provides = ();

    async fn bootstrap(
        (): (),
        (): (),
        cx: &mut aethereal_substrate::Bootstrapping<'_, H, Self>,
    ) -> Result<(), aethereal_substrate::Unbuilt> {
        cx.begin(&(), StageBusConfig)?;
        Ok(())
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::{
        AllocateProjectId, BackdropControl, BindStageActor, ControlStageActor, ControlStageActorReply, HeadRef,
        OfferStageTools, PlaybackStage, ProjectId, PublishStageState, Stage, StageAction, StageActor,
        StageActorCommand, StageBus, StageBusCommand, StageBusConfig, StageControl, StageGuest, StageHubSnapshot,
        StageId, StagePlayback, StageRuntimeFault, StageToolsOffered, StageUpgradeNotice, StageUpgradeState,
        SubscribeBackdrop, SubscribeObserver, SubscribeStage, WithdrawStageTools, stage,
    };
    use aethereal_actor::{
        Actor, Answered, Beginning, Conforms, Ended, Fault, Listed, ProtocolRef, Root, Speaks, Subscribers, Turn,
        actor, path, path_as,
    };
    use aethereal_data::{ActorPath, Bound, Kind, PathSegment, Plain, Schema, SchemaNodes, Str};
    use aethereal_substrate::Engine;
    use aethereal_substrate::harness::{Bench, Harness, Unheard};
    use aethereal_tools::{Call, Called, Output, ToolSheet};
    use std::num::NonZeroUsize;

    #[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
    #[kind(name = "bloomery.stage.test.stage_probe_config")]
    struct StageProbeConfig;

    #[derive(Bound)]
    #[kind(name = "bloomery.stage.test.stage_probe")]
    struct StageProbe {
        received: Vec<StageControl>,
    }

    impl Stage for StageProbe {
        type Input = ();
        const LABEL: &'static str = "Stage Probe";

        fn title(&self) -> Str {
            Str::from_static("Stage Probe")
        }

        fn on_active(&mut self, active: bool) {
            self.received.push(StageControl::SetActive(active));
        }

        fn on_theme(&mut self, dark: bool) {
            self.received.push(StageControl::SetThemeDark(dark));
        }

        fn on_action(&mut self, action: &str, _: &mut Turn<'_, Self>) -> Result<(), Fault> {
            self.received.push(StageControl::TriggerAction(Str::copy_str(action)));
            Ok(())
        }
    }

    crate::stages!(StageProbe);

    #[actor(with(crate::stage))]
    impl StageProbe {
        fn begin(_: StageProbeConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
            let probe = Self { received: Vec::new() };
            stage::begin(&probe, turn)?;
            Ok(probe)
        }
    }

    #[derive(Debug, Clone, PartialEq, Eq, Plain)]
    #[kind(name = "bloomery.stage.test.multi_stage_probe_config")]
    struct MultiStageProbeConfig {
        title: Str,
    }

    #[derive(Bound)]
    #[kind(name = "bloomery.stage.test.multi_stage_probe")]
    struct MultiStageProbe {
        title: Str,
        received: Vec<StageControl>,
        playback: Vec<StagePlayback>,
    }

    impl Stage for MultiStageProbe {
        type Input = ();
        const LABEL: &'static str = "Multi Stage Probe";

        fn title(&self) -> Str {
            self.title.clone()
        }

        fn summary(&self) -> Str {
            Str::from_static("Ready")
        }

        fn on_active(&mut self, active: bool) {
            self.received.push(StageControl::SetActive(active));
        }

        fn on_theme(&mut self, dark: bool) {
            self.received.push(StageControl::SetThemeDark(dark));
        }

        fn on_action(&mut self, action: &str, _: &mut Turn<'_, Self>) -> Result<(), Fault> {
            self.received.push(StageControl::TriggerAction(Str::copy_str(action)));
            Ok(())
        }
    }

    crate::stages!(MultiStageProbe);

    #[actor(key = u64, with(crate::stage))]
    impl MultiStageProbe {
        fn begin(config: MultiStageProbeConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
            let probe = Self { title: config.title, received: Vec::new(), playback: Vec::new() };
            stage::begin(&probe, turn)?;
            Ok(probe)
        }

        #[tell]
        #[allow(clippy::unnecessary_wraps, reason = "actor tell handler returns Result")]
        fn on_playback(&mut self, cmd: StagePlayback) -> Result<(), Fault> {
            self.playback.push(cmd);
            Ok(())
        }
    }

    fn keyed_root_path<T: Actor<Key = u64> + Root>(key: u64) -> ActorPath {
        ActorPath::from_root(&PathSegment::new(T::NAME, &key))
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
    #[kind(name = "bloomery.stage.test.backdrop_probe_config")]
    struct BackdropProbeConfig;

    #[derive(Bound)]
    #[kind(name = "bloomery.stage.test.backdrop_probe")]
    struct BackdropProbe {
        received: Vec<BackdropControl>,
    }

    #[actor(depends(StageBus))]
    impl BackdropProbe {
        fn begin(_: BackdropProbeConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
            turn.to(path::<StageBus>(())).send(&SubscribeBackdrop)?;
            Ok(Self { received: Vec::new() })
        }

        #[tell]
        #[allow(clippy::unnecessary_wraps, reason = "actor tell handler returns Result")]
        fn on_control(&mut self, control: BackdropControl, _: &mut Turn<'_, Self>) -> Result<(), Fault> {
            self.received.push(control);
            Ok(())
        }
    }

    #[test]
    fn backdrop_visibility_routes_exclusively_to_backdrop_subscribers_and_never_to_stages() -> Result<(), Unheard> {
        // Catches Studio-internal VoidBackdrop occlusion signals leaking into StageControl or failing to reach
        // VoidBackdrop subscribers while theme changes still reach both.
        let engine = Engine::new(NonZeroUsize::MIN, 1 << 16, 0, 1 << 20, 0)
            .with_cycle::<()>()
            .add_root::<StageBus>(&(), StageBusConfig)?
            .add_root::<StageProbe>(&(), StageProbeConfig)?
            .add_root::<BackdropProbe>(&(), BackdropProbeConfig)?
            .ready();
        let mut harness = Harness::<Bench>::bare(engine)?;
        harness.settle();
        let bus = harness.root::<StageBus>();
        let stage = harness.root::<StageProbe>();
        let backdrop = harness.root::<BackdropProbe>();

        harness.tell(bus, &StageBusCommand::SetBackdropVisible(false))?;
        harness.tell(bus, &StageBusCommand::SetBackdropVisible(true))?;
        harness.tell(bus, &StageBusCommand::SetThemeDark(false))?;
        harness.settle();

        assert_eq!(
            harness.state(stage)?.received,
            vec![StageControl::SetActive(false), StageControl::SetThemeDark(true), StageControl::SetThemeDark(false),],
            "user stages must never receive backdrop visibility traffic"
        );
        assert_eq!(
            harness.state(backdrop)?.received,
            vec![
                BackdropControl::SetThemeDark(true),
                BackdropControl::SetVisible(true),
                BackdropControl::SetVisible(false),
                BackdropControl::SetVisible(true),
                BackdropControl::SetThemeDark(false),
            ],
            "backdrop subscribers must receive initial state plus visibility and theme transitions"
        );

        Ok(())
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
    #[kind(name = "bloomery.stage.test.observer_probe_config")]
    struct ObserverProbeConfig;

    #[derive(Bound)]
    #[kind(name = "bloomery.stage.test.observer_probe")]
    struct ObserverProbe {
        snapshots: Vec<StageHubSnapshot>,
        faults: Vec<StageRuntimeFault>,
        upgrades: Vec<StageUpgradeNotice>,
    }

    #[actor(depends(StageBus))]
    impl ObserverProbe {
        fn begin(_: ObserverProbeConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
            turn.to(path::<StageBus>(())).send(&SubscribeObserver)?;
            Ok(Self { snapshots: Vec::new(), faults: Vec::new(), upgrades: Vec::new() })
        }

        #[tell]
        #[allow(clippy::unnecessary_wraps, reason = "actor tell handler returns Result")]
        fn on_snapshot(&mut self, snapshot: StageHubSnapshot) -> Result<(), Fault> {
            self.snapshots.push(snapshot);
            Ok(())
        }

        #[tell]
        #[allow(clippy::unnecessary_wraps, reason = "actor tell handler returns Result")]
        fn on_fault(&mut self, fault: StageRuntimeFault) -> Result<(), Fault> {
            self.faults.push(fault);
            Ok(())
        }

        #[tell]
        #[allow(clippy::unnecessary_wraps, reason = "actor tell handler returns Result")]
        fn on_upgrade(&mut self, notice: StageUpgradeNotice) -> Result<(), Fault> {
            self.upgrades.push(notice);
            Ok(())
        }
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
    #[kind(name = "bloomery.stage.test.narrow_stage_config")]
    struct NarrowStageConfig;

    #[derive(Bound)]
    #[kind(name = "bloomery.stage.test.narrow_stage")]
    struct NarrowStage {
        controls: Vec<StageControl>,
        offered: Vec<StageToolsOffered>,
    }

    impl Stage for NarrowStage {
        type Input = ();
        const LABEL: &'static str = "Narrow Demo";

        fn title(&self) -> Str {
            Str::from_static("Narrow Demo")
        }

        fn summary(&self) -> Str {
            Str::from_static("Connected via StageGuest")
        }

        fn tick(&self) -> u64 {
            1
        }

        fn on_active(&mut self, active: bool) {
            self.controls.push(StageControl::SetActive(active));
        }

        fn on_theme(&mut self, dark: bool) {
            self.controls.push(StageControl::SetThemeDark(dark));
        }

        fn on_action(&mut self, action: &str, _: &mut Turn<'_, Self>) -> Result<(), Fault> {
            self.controls.push(StageControl::TriggerAction(Str::copy_str(action)));
            Ok(())
        }
    }

    crate::stages!(NarrowStage);

    #[actor(with(crate::stage))]
    impl NarrowStage {
        fn begin(_: NarrowStageConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
            let narrow = Self { controls: Vec::new(), offered: Vec::new() };
            stage::begin(&narrow, turn)?;
            let bus = path_as::<StageBus, StageGuest>(());
            let offer = OfferStageTools {
                tools: vec![ToolSheet::json::<StageBusConfig>(
                    Str::from_static("ping_stage"),
                    Str::from_static("Ping narrow demo"),
                    Output::Value(SchemaNodes::of(&StageBusConfig::SHAPE)),
                )],
                worker: turn.me().protocol(),
            };
            turn.to(bus).ask_bare(&offer)?;
            Ok(narrow)
        }

        #[request]
        #[allow(clippy::unnecessary_wraps, reason = "actor request handler returns Result")]
        fn on_tool_call(&mut self, _: Call) -> Result<Called, Fault> {
            Ok(Called::Refused(Str::from_static("stub")))
        }

        #[answer]
        fn on_offered(
            &mut self,
            answered: Answered<StageToolsOffered>,
            turn: &mut Turn<'_, Self>,
        ) -> Result<(), Fault> {
            if let Answered::Yes(reply) = answered {
                self.offered.push(reply);
                let bus = path_as::<StageBus, StageGuest>(());
                turn.to(bus).send(&WithdrawStageTools)?;
            }
            Ok(())
        }
    }

    /// Evolved `StageBus` mock carrying the exact same `KindName` (`"bloomery.stage.bus"`) and extra private state,
    /// with every non-`StageGuest` Desk/Queue/Backdrop/Upgrade handler dropped to prove `NarrowStage` survives.
    #[derive(Bound)]
    #[kind(name = "bloomery.stage.bus")]
    struct EvolvedStageBus {
        stages: Subscribers<StageActor>,
        reported: Vec<PublishStageState>,
        withdraw_count: u32,
        extra_v2_generation: u64,
    }

    #[actor]
    impl EvolvedStageBus {
        #[allow(clippy::unnecessary_wraps, reason = "actor begin returns Result")]
        fn begin(_: StageBusConfig) -> Result<Self, Fault> {
            Ok(Self { stages: Subscribers::new(), reported: Vec::new(), withdraw_count: 0, extra_v2_generation: 2 })
        }

        #[tell]
        fn subscribe_stage(
            &mut self,
            _: SubscribeStage,
            turn: &mut Turn<'_, Self, Speaks<StageActor>>,
        ) -> Result<(), Fault> {
            let who = *turn.from();
            if self.stages.subscribe(turn, who) {
                turn.to(who).send(&StageControl::SetActive(true))?;
            }
            Ok(())
        }

        #[tell]
        #[allow(clippy::unnecessary_wraps, reason = "actor tell handler returns Result")]
        fn publish_stage_state(&mut self, report: PublishStageState) -> Result<(), Fault> {
            self.reported.push(report);
            Ok(())
        }

        #[request]
        #[allow(clippy::unnecessary_wraps, reason = "actor request handler returns Result")]
        fn offer_stage_tools(&mut self, _: OfferStageTools) -> Result<StageToolsOffered, Fault> {
            Ok(StageToolsOffered::Accepted { revision: 1 })
        }

        #[tell]
        #[allow(clippy::unnecessary_wraps, reason = "actor tell handler returns Result")]
        fn subscribe_viewer(&mut self, _: crate::SubscribeViewer) -> Result<(), Fault> {
            Ok(())
        }

        #[tell]
        #[allow(clippy::unnecessary_wraps, reason = "actor tell handler returns Result")]
        fn save_viewer_state(&mut self, _: crate::SaveViewerState) -> Result<(), Fault> {
            Ok(())
        }

        #[tell]
        #[allow(clippy::unnecessary_wraps, reason = "actor tell handler returns Result")]
        fn withdraw_stage_tools(&mut self, _: WithdrawStageTools) -> Result<(), Fault> {
            self.withdraw_count = self.withdraw_count.saturating_add(1);
            Ok(())
        }

        #[ended]
        #[allow(clippy::unnecessary_wraps, reason = "actor ended handler returns Result")]
        fn ended(&mut self, ended: Ended) -> Result<(), Fault> {
            self.stages.ended(&ended);
            Ok(())
        }
    }

    #[test]
    fn stage_upgrade_notices_route_only_to_observers_and_replay_for_late_subscribers() -> Result<(), Unheard> {
        // Catches upgrade status notices leaking into user stages or being lost when Desk subscribes after Boot.
        let engine = Engine::new(NonZeroUsize::MIN, 1 << 16, 0, 1 << 20, 0)
            .with_cycle::<()>()
            .add_root::<StageBus>(&(), StageBusConfig)?
            .add_root::<StageProbe>(&(), StageProbeConfig)?
            .add_root::<BackdropProbe>(&(), BackdropProbeConfig)?
            .ready();
        let mut harness = Harness::<Bench>::bare(engine)?;
        harness.settle();
        let bus = harness.root::<StageBus>();
        let stage = harness.root::<StageProbe>();
        let backdrop = harness.root::<BackdropProbe>();

        let rebuilding = StageUpgradeNotice {
            state: StageUpgradeState::Rebuilding {
                stage: ProjectId::new(5),
                kind: Str::from_static("bloomery.my_stage"),
                branch: HeadRef::EngineMain,
                crate_dir: Str::from_static("crates/my-stage"),
            },
        };
        let failed = StageUpgradeNotice {
            state: StageUpgradeState::Failed {
                stage: ProjectId::new(6),
                kind: Str::from_static("bloomery.broken"),
                branch: HeadRef::Branch(Str::from_static("desk-broken")),
                crate_dir: Str::from_static("crates/broken-stage"),
                diagnostics: Str::from_static("error[E0425]: cannot find value"),
            },
        };
        harness.tell(bus, &rebuilding)?;
        harness.tell(bus, &failed)?;
        harness.settle();

        assert_eq!(harness.state(stage)?.received.len(), 2, "user stages receive only initial StageControl messages");
        assert_eq!(
            harness.state(backdrop)?.received.len(),
            2,
            "backdrops receive only initial BackdropControl messages"
        );

        let engine_with_observer = Engine::new(NonZeroUsize::MIN, 1 << 16, 0, 1 << 20, 0)
            .with_cycle::<()>()
            .add_root::<StageBus>(&(), StageBusConfig)?
            .add_root::<ObserverProbe>(&(), ObserverProbeConfig)?
            .ready();
        let mut obs_harness = Harness::<Bench>::bare(engine_with_observer)?;
        obs_harness.settle();
        let obs_bus = obs_harness.root::<StageBus>();
        let obs = obs_harness.root::<ObserverProbe>();

        obs_harness.tell(obs_bus, &rebuilding)?;
        let ready = StageUpgradeNotice { state: StageUpgradeState::Ready { stage: ProjectId::new(5) } };
        obs_harness.tell(obs_bus, &ready)?;
        obs_harness.tell(obs_bus, &failed)?;
        obs_harness.settle();

        assert_eq!(obs_harness.state(obs)?.upgrades, vec![rebuilding, ready, failed]);
        assert!(obs_harness.state(obs)?.faults.is_empty());

        obs_harness.tell(obs_bus, &StageBusCommand::DismissStageUpgrade(ProjectId::new(6)))?;
        obs_harness.settle();
        assert!(obs_harness.state(obs_bus)?.stage_upgrades.is_empty());

        Ok(())
    }

    #[test]
    fn stage_guest_narrow_protocol_addresses_stage_bus_and_survives_unrelated_bus_evolution() -> Result<(), Unheard> {
        // Catches StageGuest drifting out of conformance with StageBus, losing buffered reports/offers before
        // BindStageActor, or freezing non-stage Desk/Queue handlers.
        fn assert_conforms<T: Conforms<StageGuest>>() {}
        assert_conforms::<StageBus>();
        assert_conforms::<EvolvedStageBus>();
        assert_eq!(StageGuest::RELYING.len(), 6, "StageGuest freezes strictly the 6 user-stage messages");

        let engine = Engine::new(NonZeroUsize::MIN, 1 << 16, 0, 1 << 20, 0)
            .with_cycle::<()>()
            .add_root::<StageBus>(&(), StageBusConfig)?
            .add_root::<NarrowStage>(&(), NarrowStageConfig)?
            .ready();
        let mut harness = Harness::<Bench>::bare(engine)?;
        harness.settle();
        let stage = harness.root::<NarrowStage>();
        let bus = harness.root::<StageBus>();

        // NarrowStage subscribed, published state, and offered tools BEFORE host binding arrived; BindStageActor
        // drains all buffered messages cleanly under the host-assigned durable ProjectId(42).
        let narrow_path = ActorPath::from_root(&PathSegment::new(NarrowStage::NAME, &()));
        harness.tell(bus, &BindStageActor { actor: narrow_path, stage: ProjectId::new(42) })?;
        harness.settle();

        assert_eq!(harness.state(stage)?.offered, vec![StageToolsOffered::Accepted { revision: 1 }]);
        assert!(
            harness.state(bus)?.stage_states.iter().any(|item| {
                item.id == StageId::Project(ProjectId::new(42)) && item.title.as_str() == "Narrow Demo"
            })
        );

        // Against an evolved StageBus that dropped every Desk/Queue/Backdrop/Upgrade handler and added private fields,
        // NarrowStage still resolves by KindKey + StageGuest::RELYING and communicates cleanly.
        let mut evolved = Engine::new(NonZeroUsize::MIN, 1 << 16, 0, 1 << 20, 0).ready();
        let Ok(_) = evolved.add_root::<EvolvedStageBus>(&(), StageBusConfig) else {
            panic!("evolved StageBus begins");
        };
        let Ok(_) = evolved.add_root::<NarrowStage>(&(), NarrowStageConfig) else {
            panic!("NarrowStage spawns against evolved StageBus with unrelated handlers dropped");
        };
        let mut evolved_harness = Harness::<Bench>::bare(evolved)?;
        evolved_harness.settle();

        let evolved_bus = evolved_harness.root::<EvolvedStageBus>();
        let evolved_stage = evolved_harness.root::<NarrowStage>();
        let stage_state = evolved_harness.state(evolved_stage)?;
        assert_eq!(stage_state.offered, vec![StageToolsOffered::Accepted { revision: 1 }]);
        assert_eq!(stage_state.controls, vec![StageControl::SetActive(true)]);

        let bus_state = evolved_harness.state(evolved_bus)?;
        assert_eq!(bus_state.reported.len(), 1);
        assert_eq!(bus_state.withdraw_count, 1);
        assert_eq!(bus_state.extra_v2_generation, 2);

        Ok(())
    }

    #[test]
    fn host_assigned_bindings_isolate_two_instances_of_same_stage_actor_without_collision() -> Result<(), Unheard> {
        // Catches two instances of the same guest stage colliding on a hardcoded ProjectId or receiving each other's
        // SetActive / SetPaused / StepFrames / TriggerAction controls.
        let engine = Engine::new(NonZeroUsize::MIN, 1 << 16, 0, 1 << 20, 0)
            .with_cycle::<()>()
            .add_root::<StageBus>(&(), StageBusConfig)?
            .add_root::<MultiStageProbe>(&1, MultiStageProbeConfig { title: Str::from_static("Pong Alpha") })?
            .add_root::<MultiStageProbe>(&2, MultiStageProbeConfig { title: Str::from_static("Pong Beta") })?
            .ready();
        let mut harness = Harness::<Bench>::bare(engine)?;
        harness.settle();

        let bus = harness.root::<StageBus>();
        let probe_a = harness.keyed::<MultiStageProbe>(&1);
        let probe_b = harness.keyed::<MultiStageProbe>(&2);

        let ask_a = harness.ask(bus, &AllocateProjectId { min_project: ProjectId::new(10) })?;
        let id_a = match harness.answer(ask_a)? {
            Answered::Yes(id) => id,
            other @ Answered::No(_) => panic!("AllocateProjectId failed: {other:?}"),
        };
        let ask_b = harness.ask(bus, &AllocateProjectId { min_project: ProjectId::new(10) })?;
        let id_b = match harness.answer(ask_b)? {
            Answered::Yes(id) => id,
            other @ Answered::No(_) => panic!("AllocateProjectId failed: {other:?}"),
        };
        assert_eq!(id_a, ProjectId::new(10));
        assert_eq!(id_b, ProjectId::new(11));

        harness.tell(bus, &BindStageActor { actor: keyed_root_path::<MultiStageProbe>(1), stage: id_a })?;
        harness.tell(bus, &BindStageActor { actor: keyed_root_path::<MultiStageProbe>(2), stage: id_b })?;
        harness.settle();

        let stages = &harness.state(bus)?.stage_states;
        assert!(stages.iter().any(|s| s.id == StageId::Project(id_a) && s.title.as_str() == "Pong Alpha"));
        assert!(stages.iter().any(|s| s.id == StageId::Project(id_b) && s.title.as_str() == "Pong Beta"));

        // Select Alpha, pause, step, and trigger an action: ONLY Alpha receives those targeted controls.
        harness.tell(bus, &StageBusCommand::SelectStage(StageId::Project(id_a)))?;
        harness.tell(bus, &StageBusCommand::SetPaused(true))?;
        harness.tell(bus, &StageBusCommand::StepFrames(3))?;
        harness.tell(bus, &StageBusCommand::TriggerAction { stage: id_a, action: Str::from_static("playing") })?;
        harness.settle();

        assert_eq!(
            harness.state(probe_a)?.received,
            vec![
                StageControl::SetActive(false),
                StageControl::SetThemeDark(true),
                StageControl::SetActive(true),
                StageControl::TriggerAction(Str::from_static("playing")),
            ]
        );
        assert_eq!(
            harness.state(probe_a)?.playback,
            vec![StagePlayback::SetPaused(true), StagePlayback::StepFrames(3)],
            "Alpha must receive opt-in StagePlayback commands"
        );
        assert_eq!(
            harness.state(probe_b)?.received,
            vec![StageControl::SetActive(false), StageControl::SetThemeDark(true)],
            "Beta must remain untouched by Alpha's targeted controls"
        );
        assert!(
            harness.state(probe_b)?.playback.is_empty(),
            "Beta must remain untouched by Alpha's targeted StagePlayback commands"
        );

        // Switching to Beta deactivates Alpha and activates Beta; global theme broadcast reaches both.
        harness.tell(bus, &StageBusCommand::SelectStage(StageId::Project(id_b)))?;
        harness.tell(bus, &StageBusCommand::SetThemeDark(false))?;
        harness.settle();

        assert_eq!(
            harness.state(probe_a)?.received.iter().rev().take(2).cloned().collect::<Vec<_>>(),
            vec![StageControl::SetThemeDark(false), StageControl::SetActive(false)]
        );
        assert_eq!(
            harness.state(probe_b)?.received,
            vec![
                StageControl::SetActive(false),
                StageControl::SetThemeDark(true),
                StageControl::SetActive(true),
                StageControl::SetThemeDark(false),
            ]
        );

        Ok(())
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
    #[kind(name = "bloomery.stage.test.lifecycle_stage_config")]
    struct LifecycleStageConfig;

    #[derive(Bound)]
    #[kind(name = "bloomery.stage.test.lifecycle_stage")]
    struct LifecycleStage {
        active: bool,
        paused: bool,
        theme_dark: bool,
        ticks: u64,
        last_action: Str,
        unpin_calls: u32,
    }

    impl Stage for LifecycleStage {
        type Input = ();
        const LABEL: &'static str = "Lifecycle Demo";

        fn title(&self) -> Str {
            Str::from_static("Lifecycle Demo")
        }

        fn summary(&self) -> Str {
            self.last_action.clone()
        }

        fn actions(&self) -> Vec<StageAction> {
            vec![StageAction {
                id: Str::from_static("boost"),
                label: Str::from_static("Boost"),
                active: self.last_action.as_str() == "boost",
            }]
        }

        fn paused(&self) -> bool {
            self.paused
        }

        fn active(&self) -> bool {
            self.active
        }

        fn tick(&self) -> u64 {
            self.ticks
        }

        fn on_active(&mut self, active: bool) {
            self.active = active;
        }

        fn on_theme(&mut self, dark: bool) {
            self.theme_dark = dark;
        }

        fn on_action(&mut self, action: &str, _: &mut Turn<'_, Self>) -> Result<(), Fault> {
            self.last_action = Str::copy_str(action);
            Ok(())
        }

        fn on_unpin(&mut self, _: &mut Turn<'_, Self>) -> Result<(), Fault> {
            self.unpin_calls += 1;
            Ok(())
        }
    }

    crate::stages!(LifecycleStage);

    #[actor(with(crate::stage))]
    impl LifecycleStage {
        fn begin(_: LifecycleStageConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
            let demo = Self {
                active: false,
                paused: false,
                theme_dark: true,
                ticks: 0,
                last_action: Str::from_static("idle"),
                unpin_calls: 0,
            };
            stage::begin(&demo, turn)?;
            Ok(demo)
        }

        #[tell]
        fn on_playback(&mut self, playback: StagePlayback, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
            match playback {
                StagePlayback::SetPaused(paused) => self.paused = paused,
                StagePlayback::StepFrames(frames) => self.ticks = self.ticks.saturating_add(u64::from(frames)),
            }
            stage::publish(self, turn)
        }
    }

    #[test]
    fn stage_trait_wires_stage_actor_protocol_lifecycle_and_unpin_close() -> Result<(), Unheard> {
        // Catches `trait Stage` + `stage!` drifting from `StageActor`, failing to re-publish updated state after
        // targeted controls, or failing to close the actor on `Unpin`.
        fn assert_stage_actor<T: Conforms<StageActor>>() {}
        assert_stage_actor::<LifecycleStage>();
        assert_eq!(StageActor::RELYING.len(), 2, "StageActor freezes StageControl and Unpin");

        let engine = Engine::new(NonZeroUsize::MIN, 1 << 16, 0, 1 << 20, 0)
            .with_cycle::<()>()
            .add_root::<StageBus>(&(), StageBusConfig)?
            .add_root::<LifecycleStage>(&(), LifecycleStageConfig)?
            .ready();
        let mut harness = Harness::<Bench>::bare(engine)?;
        let bus = harness.root::<StageBus>();
        let demo = harness.root::<LifecycleStage>();
        let demo_path = ActorPath::from_root(&PathSegment::new(LifecycleStage::NAME, &()));
        let project = ProjectId::new(1);
        harness.settle();

        harness.tell(bus, &BindStageActor { actor: demo_path, stage: project })?;
        harness.tell(bus, &StageBusCommand::SelectStage(StageId::Project(project)))?;
        harness.tell(bus, &StageBusCommand::SetPaused(true))?;
        harness.tell(bus, &StageBusCommand::StepFrames(5))?;
        harness.tell(bus, &StageBusCommand::TriggerAction { stage: project, action: Str::from_static("boost") })?;
        harness.tell(bus, &StageBusCommand::SetThemeDark(false))?;
        harness.settle();

        let state = harness.state(demo)?;
        assert!(state.active);
        assert!(state.paused);
        assert!(!state.theme_dark);
        assert_eq!(state.ticks, 5);
        assert_eq!(state.last_action.as_str(), "boost");

        let bus_state = harness
            .state(bus)?
            .stage_states
            .iter()
            .find(|entry| entry.id == StageId::Project(project))
            .cloned()
            .expect("LifecycleStage published state to StageBus");
        assert_eq!(bus_state.title.as_str(), "Lifecycle Demo");
        assert_eq!(bus_state.summary.as_str(), "boost");
        assert!(bus_state.active);
        assert!(bus_state.paused);
        assert!(bus_state.supports_playback);
        assert_eq!(bus_state.tick, 5);

        // Sending Unpin via the StageActor protocol closes the stage actor cleanly.
        let target: ProtocolRef<StageActor> = demo.protocol();
        harness.tell(target, &aethereal_ui::Unpin)?;
        harness.settle();
        assert!(harness.state(demo).is_err(), "Unpin must close the stage actor via stage!");
        Ok(())
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
    #[kind(name = "bloomery.stage.test.incomplete_stage_config")]
    struct IncompleteStageConfig;

    #[derive(Bound)]
    #[kind(name = "bloomery.stage.test.incomplete_stage")]
    struct IncompleteStage {
        received: Vec<StageControl>,
    }

    #[actor(depends(StageBus as StageGuest))]
    impl IncompleteStage {
        fn begin(_: IncompleteStageConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
            // Send through an erased `ProtocolRef<StageGuest>` to exercise StageBus's runtime `Speaks<StageActor>` guard.
            if let Some(bus) = turn.found(&path_as::<StageBus, StageGuest>(())) {
                turn.to(bus).send(&SubscribeStage)?;
            }
            Ok(Self { received: Vec::new() })
        }

        #[tell]
        #[allow(clippy::unnecessary_wraps, reason = "actor tell handler returns Result")]
        fn on_control(&mut self, control: StageControl) -> Result<(), Fault> {
            self.received.push(control);
            Ok(())
        }
    }

    #[test]
    fn stage_bus_refuses_subscribe_stage_from_actor_missing_unpin() -> Result<(), Unheard> {
        // Catches `StageBus::subscribe_stage` reverting to `(StageControl,)` and admitting stages that omit `Unpin`.
        let engine = Engine::new(NonZeroUsize::MIN, 1 << 16, 0, 1 << 20, 0)
            .with_cycle::<()>()
            .add_root::<StageBus>(&(), StageBusConfig)?
            .add_root::<IncompleteStage>(&(), IncompleteStageConfig)?
            .ready();
        let mut harness = Harness::<Bench>::bare(engine)?;
        let bus = harness.root::<StageBus>();
        let incomplete = harness.root::<IncompleteStage>();
        harness.settle();

        harness.tell(bus, &StageBusCommand::SetThemeDark(false))?;
        harness.settle();

        assert!(
            harness.state(incomplete)?.received.is_empty(),
            "StageBus must refuse SubscribeStage from an actor that does not conform to StageActor (missing Unpin)"
        );
        Ok(())
    }

    #[test]
    fn stage_bus_detects_playback_from_declared_protocol_and_refuses_playback_on_static_stages() -> Result<(), Unheard>
    {
        // Catches `StageBus` broadcasting `StagePlayback` to static stages or failing to distinguish playback-capable
        // stages from static stages via `SubscribesStage` / `aethereal.declared` (Bloomery ADR-0003 §2.2).
        fn assert_playback_stage<T: Conforms<PlaybackStage>>() {}
        assert_playback_stage::<LifecycleStage>();

        let engine = Engine::new(NonZeroUsize::MIN, 1 << 16, 0, 1 << 20, 0)
            .with_cycle::<()>()
            .add_root::<StageBus>(&(), StageBusConfig)?
            .add_root::<StageProbe>(&(), StageProbeConfig)?
            .add_root::<LifecycleStage>(&(), LifecycleStageConfig)?
            .ready();
        let mut harness = Harness::<Bench>::bare(engine)?;
        let bus = harness.root::<StageBus>();
        let static_path = ActorPath::from_root(&PathSegment::new(StageProbe::NAME, &()));
        let playable_path = ActorPath::from_root(&PathSegment::new(LifecycleStage::NAME, &()));
        let static_project = ProjectId::new(1);
        let playable_project = ProjectId::new(2);
        harness.settle();

        harness.tell(bus, &BindStageActor { actor: static_path.clone(), stage: static_project })?;
        harness.tell(bus, &BindStageActor { actor: playable_path.clone(), stage: playable_project })?;
        harness.settle();

        let bus_state = harness.state(bus)?;
        let static_state = bus_state
            .stage_states
            .iter()
            .find(|entry| entry.id == StageId::Project(static_project))
            .expect("static stage state");
        assert!(!static_state.supports_playback, "static stage must report supports_playback = false");

        let playable_state = bus_state
            .stage_states
            .iter()
            .find(|entry| entry.id == StageId::Project(playable_project))
            .expect("playable stage state");
        assert!(playable_state.supports_playback, "playback stage must report supports_playback = true");

        // ControlStageActor rejects Playback on static stages and delivers Playback on playback-capable stages.
        let static_ask = harness.ask(
            bus,
            &ControlStageActor {
                actor: static_path,
                command: StageActorCommand::Playback(StagePlayback::StepFrames(2)),
            },
        )?;
        let playable_ask = harness.ask(
            bus,
            &ControlStageActor {
                actor: playable_path,
                command: StageActorCommand::Playback(StagePlayback::StepFrames(4)),
            },
        )?;
        harness.settle();

        assert!(
            matches!(harness.answer(static_ask)?, Answered::Yes(ControlStageActorReply::Unsupported(_))),
            "Playback command on static stage must return Unsupported"
        );
        assert_eq!(harness.answer(playable_ask)?, Answered::Yes(ControlStageActorReply::Delivered));

        let playable = harness.root::<LifecycleStage>();
        assert_eq!(harness.state(playable)?.ticks, 4);
        Ok(())
    }
}
