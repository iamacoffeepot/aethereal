//! Generalized multi-stage coordination and worker/patch queue hub for Bloomery.
//!
//! Unlike a hardcoded FSM, every stage advertises its own optional list of [`StageAction`]s (or none at all), while
//! Bloomery provides universal foreground switching, `Area::inherit` viewport framing, transport (`Pause`/`Run`/`+1`),
//! and worker/patch queue visibility routed through the Main orchestrator.

mod agent;
mod branch;
mod diff;
mod git;
mod review;
mod sabi;
mod swarm;
mod tools;

pub use agent::{
    StageAgentAction, StageAgentApplyOutcome, StageAgentPhase, StageAgentRole, StageAgentRoster,
    StageAgentRuntimeSettings, StageAgentScope, StageAgentSummary, StageHibernationPolicy, StageThoughtLevel,
    apply_stage_agent_action,
};
pub use branch::{BranchDiff, BranchDiffFile, BranchDiffStatus, DiffBranch};
pub use diff::{LoadPatchFileDiff, PatchFileDiffLoaded, StagePatchFileDiffResult};
pub use git::{
    ConfigureGitRemote, GitPullOutcome, GitPushOutcome, GitRemoteConfig, GitRemoteConfigured, GitRemoteRemoved,
    GitRemoteRemovedOutcome, GitRemoteStatus, GitRemoteStatusOutcome, GitSyncDirection, GitSynced, HEADS_REF_PREFIX,
    ParsedGitUrl, PullGitRemote, PushGitRemote, RemoveGitRemote, StageGitAction, StageGitPhase, StageGitRemoteStatus,
    StageGitSync, SubscribeGitBridge, apply_stage_git_action, normalize_remote_branch, parse_remote_url,
    validate_author_identity, validate_remote_config, validate_secret_name,
};
pub use review::{
    AttachReviewCard, AudioComparison, AudioComparisonInput, CritiqueVerdict, DomainReviewAttached, DomainReviewCard,
    MetricStatus, ReviewAudioCommand, ReviewCardAttached, ReviewCritique, ReviewDomain, ReviewMetric, VisualComparison,
    VisualComparisonInput, blob_ref_from_digest, build_swarm_visual_review_card,
};
pub use sabi::{
    AttentionFrameRole, AttentionItem, AttentionResolution, AttentionSummary, AttentionVerdict, CostEntrySummary,
    CostProofTier, CostSummary, SteeringCadence, TrajectoryPhase,
};
pub use swarm::{
    StageArtifactRequest, StageArtifactRequestStatus, StageSwarmAction, StageSwarmBoardPost, StageSwarmEdge,
    StageSwarmFork, StageSwarmNode, StageSwarmNodeKind, StageSwarmSnapshot, StageSwarmStage, StageSwarmStatus,
    StageSwarmSummary, StageSwarmSync, StageSwarmVisualRound, SubscribeSwarmBridge, apply_stage_swarm_action,
    blueprint_display_label, build_blueprint_graph, critique_card_for_role, fence_summary, pause_reason_label,
    project_blueprint_preview, project_swarm_state, suggestion_category_label,
};
pub use tools::{
    MAX_STAGE_TOOLS_PER_STAGE, OfferStageTools, RESERVED_STAGE_TOOL_NAMES, StageToolWorker, StageToolsChanged,
    StageToolsHearing, StageToolsOffered, SubscribeAllStageTools, SubscribeStageTools, UnsubscribeAllStageTools,
    UnsubscribeStageTools, WithdrawStageTools,
};

use aethereal_actor::{Beginning, Ended, Fault, Held, Reply, Speaks, Subscribers, Turn, actor};
use aethereal_data::{Bound, Plain, Str, text};
use core::mem;
use std::collections::BTreeMap;

/// Built-in pinned stage id for the Void home canvas and Bloomery Studio self-modification project.
pub const VOID_STAGE_ID: &str = "void";

/// Whether `stage_id` names the built-in pinned Void project.
#[must_use]
pub fn is_void_stage(stage_id: &str) -> bool {
    stage_id == VOID_STAGE_ID
}

/// Constructs the built-in pinned Void [`StageState`] entry.
#[must_use]
pub fn void_stage_state(active: bool) -> StageState {
    StageState {
        id: Str::from_static(VOID_STAGE_ID),
        title: Str::from_static("Void"),
        summary: Str::from_static("Bloomery Studio · Home canvas & main app"),
        actions: Vec::new(),
        paused: false,
        active,
        tick: 0,
        is_blank: false,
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

/// Live state reported by one hosted game or interactive stage.
#[derive(Debug, Clone, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.stage.state")]
pub struct StageState {
    pub id: Str,
    pub title: Str,
    pub summary: Str,
    pub actions: Vec<StageAction>,
    pub paused: bool,
    pub active: bool,
    pub tick: u64,
    pub is_blank: bool,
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
    pub stage: Str,
    pub intent: Str,
    pub phase: WorkerPhase,
    pub detail: Str,
    pub recent_steps: Vec<Str>,
    pub stream_preview: Str,
    pub elapsed_seconds: u32,
}

/// Merge compatibility indicator for a ready patch in the Patch Queue.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.stage.merge_status")]
pub enum MergeStatus {
    #[default]
    Clean,
    Overlaps,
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
    pub stage: Str,
    pub title: Str,
    pub summary: Str,
    pub branch: Str,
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
    pub active_stage: Str,
    pub stages: Vec<StageState>,
    pub agents: Vec<StageAgentSummary>,
    pub workers: Vec<WorkerJob>,
    pub patches: Vec<QueuedPatch>,
    pub steering_cadence: SteeringCadence,
    pub available_profiles: Vec<Str>,
    pub runtime_settings: StageAgentRuntimeSettings,
    pub git_remotes: Vec<StageGitRemoteStatus>,
    pub swarm: StageSwarmSnapshot,
}

impl Default for StageHubSnapshot {
    fn default() -> Self {
        Self {
            active_stage: Str::from_static(VOID_STAGE_ID),
            stages: Vec::new(),
            agents: Vec::new(),
            workers: Vec::new(),
            patches: Vec::new(),
            steering_cadence: SteeringCadence::default(),
            available_profiles: Vec::new(),
            runtime_settings: StageAgentRuntimeSettings::default(),
            git_remotes: Vec::new(),
            swarm: StageSwarmSnapshot::default(),
        }
    }
}

/// Control messages forwarded from [`StageBus`] to subscribed stages.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.stage.control")]
pub enum StageControl {
    /// Selects which stage id is foreground (`"void"` means the calm Void home project).
    SetActiveStage(Str),
    /// Pauses or resumes simulation and game hotkeys on `stage`.
    SetPaused { stage: Str, paused: bool },
    /// Advances `stage` by `count` deterministic 1/60s frames.
    StepFrames { stage: Str, count: u32 },
    /// Fires one project-declared [`StageAction`] on `stage`.
    TriggerAction { stage: Str, action: Str },
    /// Switches themed void/stage surfaces between Sumi Dark (`true`) and Washi Light (`false`).
    SetThemeDark(bool),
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
    /// Selects which hosted stage is foreground (`"void"` selects the built-in Void project).
    SelectStage(Str),
    /// Overrides the active `Board` pin without changing the selected project (for example, `"scratchpad"`).
    SetLensPin(Option<Str>),
    CreateBlankStage {
        title: Str,
    },
    /// Registers (or updates) an imported `.bloom` project stage so it appears in the Projects sidebar, optionally
    /// activating it in the foreground.
    RegisterImportedStage {
        id: Str,
        title: Str,
        summary: Str,
        activate: bool,
    },
    RenameStage {
        id: Str,
        title: Str,
    },
    SetStageRect(Option<StageRect>),
    SetPaused(bool),
    StepFrames(u32),
    TriggerAction {
        stage: Str,
        action: Str,
    },
    CancelWorker(u64),
    TogglePreviewPatch(u64),
    DiscardPatch(u64),
    CompletePatch(u64),
    SetSteeringCadence(SteeringCadence),
    RecordAttentionVerdict {
        patch_id: u64,
        frame_id: Str,
        fingerprint: Str,
        verdict: AttentionVerdict,
    },
    ReviewAudioPreview(ReviewAudioCommand),
    SetThemeDark(bool),
    SetBackdropVisible(bool),
    Agent(StageAgentAction),
    Git(StageGitAction),
    Swarm(StageSwarmAction),
}

/// Native host layout commands forwarded from [`StageBus`] to `StageFrameBridge` / `CorkBoard`.
#[derive(Debug, Clone, PartialEq, Plain)]
#[kind(name = "bloomery.stage.frame_update")]
pub enum StageFrameUpdate {
    SetRect(Option<StageRect>),
    SetActivePin(Option<Str>),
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
    RecordAttentionVerdict { patch_id: u64, frame_id: Str, fingerprint: Str, verdict: AttentionVerdict },
    ReviewAudioPreview(ReviewAudioCommand),
    LoadPatchFileDiff { request_id: u64, patch_id: u64, path: Str },
    Agent(StageAgentAction),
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

/// Read-only one-shot snapshot ask for sandboxed `Desk` instances: clones the current [`StageHubSnapshot`]
/// without subscribing to future live broadcasts or mutating [`StageBus`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.stage.read_snapshot")]
pub struct ReadStageSnapshot;

/// Sent by `StageFrameBridge` on startup so it forwards layout updates to `CorkBoard`.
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

type StageHearing = (StageControl,);
type BackdropHearing = (BackdropControl,);
type ObserverHearing = (StageHubSnapshot, StageRuntimeFault);
type FrameBridgeHearing = (StageFrameUpdate,);
type QueueBridgeHearing = (StageQueueAction,);
type GitBridgeHearing = (StageGitAction,);
type SwarmBridgeHearing = (StageSwarmAction,);

/// Optional lens pin override tracked by [`StageBus`].
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.stage.lens_pin_override")]
enum LensPinOverride {
    None,
    Pin(Str),
}

impl LensPinOverride {
    fn from_option(value: Option<Str>) -> Self {
        value.map_or(Self::None, Self::Pin)
    }

    fn as_option(&self) -> Option<Str> {
        match self {
            Self::None => None,
            Self::Pin(pin) => Some(pin.clone()),
        }
    }
}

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

/// Root pub-sub coordinator connecting `Desk`, hosted stages, and `CorkBoard` framing.
#[derive(Bound)]
#[kind(name = "bloomery.stage.bus")]
pub struct StageBus {
    stages: Subscribers<StageHearing>,
    backdrops: Subscribers<BackdropHearing>,
    observers: Subscribers<ObserverHearing>,
    frame_bridges: Subscribers<FrameBridgeHearing>,
    queue_bridges: Subscribers<QueueBridgeHearing>,
    git_bridges: Subscribers<GitBridgeHearing>,
    swarm_bridges: Subscribers<SwarmBridgeHearing>,
    stage_tools: tools::StageToolsRegistry,
    active_stage: Str,
    lens_pin: LensPinOverride,
    stage_rect: StageRectState,
    stage_states: Vec<StageState>,
    agents: Vec<StageAgentSummary>,
    workers: Vec<WorkerJob>,
    patches: Vec<QueuedPatch>,
    steering_cadence: SteeringCadence,
    available_profiles: Vec<Str>,
    runtime_settings: StageAgentRuntimeSettings,
    git_remotes: Vec<StageGitRemoteStatus>,
    swarm: StageSwarmSnapshot,
    title_overrides: Vec<(Str, Str)>,
    next_blank_stage: u32,
    theme_dark: bool,
    backdrop_visible: bool,
    next_file_diff_request: u64,
    pending_file_diffs: BTreeMap<u64, PendingFileDiff>,
}

impl StageBus {
    fn active_board_pin(&self) -> Option<Str> {
        if let LensPinOverride::Pin(pin) = &self.lens_pin {
            return Some(pin.clone());
        }

        if is_void_stage(self.active_stage.as_str()) {
            return None;
        }

        let is_blank = self.stage_states.iter().any(|item| item.id == self.active_stage && item.is_blank);
        if is_blank {
            None
        } else {
            Some(self.active_stage.clone())
        }
    }

    fn effective_stage_target(&self) -> Str {
        self.lens_pin.as_option().unwrap_or_else(|| self.active_stage.clone())
    }

    fn snapshot(&self) -> StageHubSnapshot {
        StageHubSnapshot {
            active_stage: self.active_stage.clone(),
            stages: self.stage_states.clone(),
            agents: self.agents.clone(),
            workers: self.workers.clone(),
            patches: self.patches.clone(),
            steering_cadence: self.steering_cadence,
            available_profiles: self.available_profiles.clone(),
            runtime_settings: self.runtime_settings,
            git_remotes: self.git_remotes.clone(),
            swarm: self.swarm.clone(),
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

    fn dispatch_swarm_action(&mut self, action: &StageSwarmAction, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if !self.swarm_bridges.references().is_empty() {
            turn.to(&self.swarm_bridges).send(action)?;
            return Ok(());
        }
        if apply_stage_swarm_action(&mut self.swarm, action) {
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
            StageQueueAction::ReviewAudioPreview(_) | StageQueueAction::LoadPatchFileDiff { .. } => false,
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

    fn create_blank_stage(&mut self, title: &Str, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let number = self.next_blank_stage;
        self.next_blank_stage = self.next_blank_stage.saturating_add(1);
        let id = text!("stage-{number}");
        let trimmed = title.as_str().trim();
        let resolved_title = if trimmed.is_empty() {
            text!("Stage {number}")
        } else {
            Str::copy_str(trimmed)
        };
        for state in &mut self.stage_states {
            state.active = false;
        }
        self.stage_states.push(StageState {
            id: id.clone(),
            title: resolved_title,
            summary: Str::from_static("Blank stage · Ready to build"),
            actions: Vec::new(),
            paused: false,
            active: true,
            tick: 0,
            is_blank: true,
        });
        self.active_stage = id.clone();
        self.lens_pin = LensPinOverride::None;
        turn.to(&self.frame_bridges).send(&StageFrameUpdate::SetActivePin(None))?;
        turn.to(&self.stages).send(&StageControl::SetActiveStage(id))?;
        self.broadcast_snapshot(turn)
    }

    fn register_imported_stage(
        &mut self,
        id: Str,
        title: Str,
        summary: Str,
        activate: bool,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let resolved_title = if title.as_str().trim().is_empty() {
            id.clone()
        } else {
            title
        };
        let resolved_summary = if summary.as_str().trim().is_empty() {
            Str::from_static("Imported .bloom project")
        } else {
            summary
        };
        if let Some(existing) = self.stage_states.iter_mut().find(|state| state.id == id) {
            existing.title = resolved_title;
            existing.summary = resolved_summary;
            existing.is_blank = false;
        } else {
            self.stage_states.push(StageState {
                id: id.clone(),
                title: resolved_title,
                summary: resolved_summary,
                actions: Vec::new(),
                paused: false,
                active: false,
                tick: 0,
                is_blank: false,
            });
        }
        if activate {
            for state in &mut self.stage_states {
                state.active = state.id == id;
            }
            self.active_stage = id.clone();
            self.lens_pin = LensPinOverride::None;
            turn.to(&self.frame_bridges).send(&StageFrameUpdate::SetActivePin(Some(id.clone())))?;
            turn.to(&self.stages).send(&StageControl::SetActiveStage(id))?;
        }
        self.broadcast_snapshot(turn)
    }

    fn select_stage_command(&mut self, target: Str, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let resolved = if target.is_empty() {
            Str::from_static(VOID_STAGE_ID)
        } else {
            target
        };
        self.active_stage = resolved.clone();
        self.lens_pin = LensPinOverride::None;
        for state in &mut self.stage_states {
            state.active = state.id == resolved;
        }
        let board_pin = self.active_board_pin();
        turn.to(&self.frame_bridges).send(&StageFrameUpdate::SetActivePin(board_pin))?;
        turn.to(&self.stages).send(&StageControl::SetActiveStage(resolved))?;
        self.broadcast_snapshot(turn)
    }

    fn rename_stage(&mut self, id: &Str, title: &Str, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let trimmed = title.as_str().trim();
        if trimmed.is_empty() {
            return Ok(());
        }
        let renamed = Str::copy_str(trimmed);
        if let Some((_, existing_override)) = self.title_overrides.iter_mut().find(|(k, _)| k == id) {
            *existing_override = renamed.clone();
        } else {
            self.title_overrides.push((id.clone(), renamed.clone()));
        }
        if let Some(state) = self.stage_states.iter_mut().find(|item| item.id == *id) {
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
            backdrops: Subscribers::new(),
            observers: Subscribers::new(),
            frame_bridges: Subscribers::new(),
            queue_bridges: Subscribers::new(),
            git_bridges: Subscribers::new(),
            swarm_bridges: Subscribers::new(),
            stage_tools: tools::StageToolsRegistry::new(),
            active_stage: Str::from_static(VOID_STAGE_ID),
            lens_pin: LensPinOverride::None,
            stage_rect: StageRectState::Unlaid,
            stage_states: vec![void_stage_state(true)],
            agents: Vec::new(),
            workers: Vec::new(),
            patches: Vec::new(),
            steering_cadence: SteeringCadence::default(),
            available_profiles: Vec::new(),
            runtime_settings: StageAgentRuntimeSettings::default(),
            git_remotes: Vec::new(),
            swarm: StageSwarmSnapshot::default(),
            title_overrides: Vec::new(),
            next_blank_stage: 1,
            theme_dark: true,
            backdrop_visible: true,
            next_file_diff_request: 1,
            pending_file_diffs: BTreeMap::new(),
        })
    }

    #[tell]
    fn subscribe_stage(
        &mut self,
        _: SubscribeStage,
        turn: &mut Turn<'_, Self, Speaks<StageHearing>>,
    ) -> Result<(), Fault> {
        let who = *turn.from();
        if self.stages.subscribe(turn, who) {
            turn.to(who).send(&StageControl::SetActiveStage(self.effective_stage_target()))?;
            turn.to(who).send(&StageControl::SetThemeDark(self.theme_dark))?;
        }
        Ok(())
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
            turn.to(who).send(&StageFrameUpdate::SetActivePin(self.active_board_pin()))?;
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
    fn subscribe_swarm_bridge(
        &mut self,
        _: SubscribeSwarmBridge,
        turn: &mut Turn<'_, Self, Speaks<SwarmBridgeHearing>>,
    ) -> Result<(), Fault> {
        let who = *turn.from();
        let _ = self.swarm_bridges.subscribe(turn, who);
        Ok(())
    }

    #[tell]
    fn sync_swarm(&mut self, sync: StageSwarmSync, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.swarm = sync.snapshot;
        self.broadcast_snapshot(turn)
    }

    #[tell]
    fn report_runtime_fault(&mut self, fault: StageRuntimeFault, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        turn.to(&self.observers).send(&fault)?;
        Ok(())
    }

    #[tell]
    fn sync_queue(&mut self, sync: StageQueueSync, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.agents = sync.agents;
        self.workers = sync.workers;
        self.patches = sync.patches;
        self.steering_cadence = sync.steering_cadence;
        self.available_profiles = sync.available_profiles;
        self.runtime_settings = sync.runtime_settings;
        self.broadcast_snapshot(turn)
    }

    #[tell]
    fn report_state(&mut self, mut state: StageState, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let prev_pin = self.active_board_pin();
        if let Some((_, custom_title)) = self.title_overrides.iter().find(|(id, _)| *id == state.id) {
            state.title = custom_title.clone();
        }
        if let Some(existing) = self.stage_states.iter_mut().find(|item| item.id == state.id) {
            *existing = state;
        } else {
            self.stage_states.push(state);
            self.stage_states.sort_by(|left, right| left.id.as_str().cmp(right.id.as_str()));
        }
        let next_pin = self.active_board_pin();
        if next_pin != prev_pin {
            turn.to(&self.frame_bridges).send(&StageFrameUpdate::SetActivePin(next_pin))?;
        }
        self.broadcast_snapshot(turn)
    }

    #[tell]
    fn command(&mut self, command: StageBusCommand, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        match command {
            StageBusCommand::SelectStage(target) => {
                self.select_stage_command(target, turn)?;
            }
            StageBusCommand::SetLensPin(pin) => {
                let next_pin = LensPinOverride::from_option(pin);
                if self.lens_pin != next_pin {
                    self.lens_pin = next_pin;
                    let board_pin = self.active_board_pin();
                    let target = self.effective_stage_target();
                    turn.to(&self.frame_bridges).send(&StageFrameUpdate::SetActivePin(board_pin))?;
                    turn.to(&self.stages).send(&StageControl::SetActiveStage(target))?;
                }
            }
            StageBusCommand::CreateBlankStage { title } => {
                self.create_blank_stage(&title, turn)?;
            }
            StageBusCommand::RegisterImportedStage { id, title, summary, activate } => {
                self.register_imported_stage(id, title, summary, activate, turn)?;
            }
            StageBusCommand::RenameStage { id, title } => {
                self.rename_stage(&id, &title, turn)?;
            }
            StageBusCommand::SetStageRect(rect) => {
                self.stage_rect = StageRectState::from_option(rect);
                turn.to(&self.frame_bridges).send(&StageFrameUpdate::SetRect(rect))?;
            }
            StageBusCommand::SetPaused(paused) => {
                let stage = self.active_stage.clone();
                if !is_void_stage(stage.as_str()) {
                    if let Some(state) = self.stage_states.iter_mut().find(|item| item.id == stage) {
                        state.paused = paused;
                    }
                    turn.to(&self.stages).send(&StageControl::SetPaused { stage, paused })?;
                    self.broadcast_snapshot(turn)?;
                }
            }
            StageBusCommand::StepFrames(count) => {
                let steps = count.clamp(1, 300);
                let stage = self.active_stage.clone();
                if !is_void_stage(stage.as_str()) {
                    if let Some(state) = self.stage_states.iter_mut().find(|item| item.id == stage) {
                        state.tick = state.tick.saturating_add(u64::from(steps));
                    }
                    turn.to(&self.stages).send(&StageControl::StepFrames { stage, count: steps })?;
                    self.broadcast_snapshot(turn)?;
                }
            }
            StageBusCommand::TriggerAction { stage, action } => {
                turn.to(&self.stages).send(&StageControl::TriggerAction { stage, action })?;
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
            StageBusCommand::Swarm(action) => {
                self.dispatch_swarm_action(&action, turn)?;
            }
        }
        Ok(())
    }

    #[request]
    fn offer_stage_tools(
        &mut self,
        offer: OfferStageTools,
        turn: &mut Turn<'_, Self>,
    ) -> Result<StageToolsOffered, Fault> {
        self.stage_tools.offer(offer, turn)
    }

    #[tell]
    fn withdraw_stage_tools(&mut self, withdraw: WithdrawStageTools, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.stage_tools.withdraw(withdraw.stage_id.as_str(), turn)
    }

    #[tell]
    fn subscribe_stage_tools(
        &mut self,
        subscribe: SubscribeStageTools,
        turn: &mut Turn<'_, Self, Speaks<StageToolsHearing>>,
    ) -> Result<(), Fault> {
        self.stage_tools.subscribe_stage(subscribe.stage_id.as_str(), turn)
    }

    #[tell]
    fn unsubscribe_stage_tools(
        &mut self,
        unsubscribe: UnsubscribeStageTools,
        turn: &mut Turn<'_, Self, Speaks<StageToolsHearing>>,
    ) -> Result<(), Fault> {
        self.stage_tools.unsubscribe_stage(unsubscribe.stage_id.as_str(), turn);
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
        self.stages.ended(&ended);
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
        self.swarm_bridges.ended(&ended);
        self.stage_tools.ended(&ended, turn)
    }
}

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
        BackdropControl, StageBus, StageBusCommand, StageBusConfig, StageControl, SubscribeBackdrop, SubscribeStage,
        VOID_STAGE_ID,
    };
    use aethereal_actor::{Beginning, Fault, Turn, actor, path};
    use aethereal_data::{Bound, Plain, Str};
    use aethereal_substrate::Engine;
    use aethereal_substrate::harness::{Bench, Harness, Unheard};
    use std::num::NonZeroUsize;

    #[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
    #[kind(name = "bloomery.stage.test.stage_probe_config")]
    struct StageProbeConfig;

    #[derive(Bound)]
    #[kind(name = "bloomery.stage.test.stage_probe")]
    struct StageProbe {
        received: Vec<StageControl>,
    }

    #[actor(depends(StageBus))]
    impl StageProbe {
        fn begin(_: StageProbeConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
            turn.to(path::<StageBus>(())).send(&SubscribeStage)?;
            Ok(Self { received: Vec::new() })
        }

        #[tell]
        #[allow(clippy::unnecessary_wraps, reason = "actor tell handler returns Result")]
        fn on_control(&mut self, control: StageControl, _: &mut Turn<'_, Self>) -> Result<(), Fault> {
            self.received.push(control);
            Ok(())
        }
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
            vec![
                StageControl::SetActiveStage(Str::from_static(VOID_STAGE_ID)),
                StageControl::SetThemeDark(true),
                StageControl::SetThemeDark(false),
            ],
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
}
