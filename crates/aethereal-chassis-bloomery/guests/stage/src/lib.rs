//! Generalized multi-stage coordination and worker/patch queue hub for Bloomery.
//!
//! Unlike a hardcoded FSM, every stage advertises its own optional list of [`StageAction`]s (or none at all), while
//! Bloomery provides universal foreground switching, `Area::inherit` viewport framing, transport (`Pause`/`Run`/`+1`),
//! and worker/patch queue visibility routed through the Main orchestrator.

mod agent;
mod sabi;

pub use agent::{
    StageAgentAction, StageAgentPhase, StageAgentRole, StageAgentRoster, StageAgentRuntimeSettings, StageAgentScope,
    StageAgentSummary, StageHibernationPolicy, StageThoughtLevel,
};
pub use sabi::{
    AttentionFrameRole, AttentionItem, AttentionResolution, AttentionSummary, AttentionVerdict, CostEntrySummary,
    CostProofTier, CostSummary, SteeringCadence, TrajectoryPhase,
};

use aethereal_actor::{Beginning, Ended, Fault, Speaks, Subscribers, Turn, actor};
use aethereal_data::{Bound, Plain, Str, text};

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

/// One completed worker patch waiting in the Patch Queue for Main to review, merge, and apply.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.stage.queued_patch")]
pub struct QueuedPatch {
    pub id: u64,
    pub stage: Str,
    pub title: Str,
    pub summary: Str,
    pub branch: Str,
    pub files_touched: Str,
    pub merge_status: MergeStatus,
    pub previewing: bool,
    pub diff_lines: Vec<Str>,
    pub cost: CostSummary,
    pub attention: AttentionSummary,
}

/// Aggregated multi-stage and worker/patch queue snapshot pushed from [`StageBus`] to `Desk`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.stage.hub_snapshot")]
pub struct StageHubSnapshot {
    pub active_stage: Option<Str>,
    pub stages: Vec<StageState>,
    pub agents: Vec<StageAgentSummary>,
    pub workers: Vec<WorkerJob>,
    pub patches: Vec<QueuedPatch>,
    pub steering_cadence: SteeringCadence,
    pub available_profiles: Vec<Str>,
    pub runtime_settings: StageAgentRuntimeSettings,
}

/// Control messages forwarded from [`StageBus`] to subscribed stages.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.stage.control")]
pub enum StageControl {
    /// Selects which stage id is foreground (`None` means the calm Void canvas).
    SetActiveStage(Option<Str>),
    /// Pauses or resumes simulation and game hotkeys on `stage`.
    SetPaused { stage: Str, paused: bool },
    /// Advances `stage` by `count` deterministic 1/60s frames.
    StepFrames { stage: Str, count: u32 },
    /// Fires one project-declared [`StageAction`] on `stage`.
    TriggerAction { stage: Str, action: Str },
    /// Switches themed void/stage surfaces between Sumi Dark (`true`) and Washi Light (`false`).
    SetThemeDark(bool),
}

/// Commands sent from `Desk` to [`StageBus`].
#[derive(Debug, Clone, PartialEq, Plain)]
#[kind(name = "bloomery.stage.bus_command")]
pub enum StageBusCommand {
    SelectStage(Option<Str>),
    /// Overrides the active `Board` pin without changing the selected project (for example, `"scratchpad"`).
    SetLensPin(Option<Str>),
    CreateBlankStage {
        title: Str,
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
    SetThemeDark(bool),
    Agent(StageAgentAction),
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
    Agent(StageAgentAction),
}

/// Authoritative worker and patch queue projection pushed from the host `QueueBridge` into [`StageBus`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.stage.queue_sync")]
pub struct StageQueueSync {
    pub agents: Vec<StageAgentSummary>,
    pub workers: Vec<WorkerJob>,
    pub patches: Vec<QueuedPatch>,
    pub steering_cadence: SteeringCadence,
    pub available_profiles: Vec<Str>,
    pub runtime_settings: StageAgentRuntimeSettings,
}

/// Sent by a stage guest on startup so it receives [`StageControl`] commands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.stage.subscribe_stage")]
pub struct SubscribeStage;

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
type ObserverHearing = (StageHubSnapshot,);
type FrameBridgeHearing = (StageFrameUpdate,);
type QueueBridgeHearing = (StageQueueAction,);

/// Currently selected project stage tracked by [`StageBus`].
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.stage.active_stage")]
enum ActiveStage {
    Void,
    Selected(Str),
}

impl ActiveStage {
    fn from_option(value: Option<Str>) -> Self {
        value.map_or(Self::Void, Self::Selected)
    }

    fn as_option(&self) -> Option<Str> {
        match self {
            Self::Void => None,
            Self::Selected(stage) => Some(stage.clone()),
        }
    }
}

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

/// Root pub-sub coordinator connecting `Desk`, hosted stages, and `CorkBoard` framing.
#[derive(Bound)]
#[kind(name = "bloomery.stage.bus")]
pub struct StageBus {
    stages: Subscribers<StageHearing>,
    observers: Subscribers<ObserverHearing>,
    frame_bridges: Subscribers<FrameBridgeHearing>,
    queue_bridges: Subscribers<QueueBridgeHearing>,
    active_stage: ActiveStage,
    lens_pin: LensPinOverride,
    stage_rect: StageRectState,
    stage_states: Vec<StageState>,
    agents: Vec<StageAgentSummary>,
    workers: Vec<WorkerJob>,
    patches: Vec<QueuedPatch>,
    steering_cadence: SteeringCadence,
    available_profiles: Vec<Str>,
    runtime_settings: StageAgentRuntimeSettings,
    title_overrides: Vec<(Str, Str)>,
    next_blank_stage: u32,
    theme_dark: bool,
}

impl StageBus {
    fn active_board_pin(&self) -> Option<Str> {
        if let LensPinOverride::Pin(pin) = &self.lens_pin {
            return Some(pin.clone());
        }

        let ActiveStage::Selected(active) = &self.active_stage else {
            return None;
        };

        let is_blank = self.stage_states.iter().any(|item| &item.id == active && item.is_blank);
        if is_blank {
            None
        } else {
            Some(active.clone())
        }
    }

    fn effective_stage_target(&self) -> Option<Str> {
        self.lens_pin.as_option().or_else(|| self.active_stage.as_option())
    }

    fn snapshot(&self) -> StageHubSnapshot {
        StageHubSnapshot {
            active_stage: self.active_stage.as_option(),
            stages: self.stage_states.clone(),
            agents: self.agents.clone(),
            workers: self.workers.clone(),
            patches: self.patches.clone(),
            steering_cadence: self.steering_cadence,
            available_profiles: self.available_profiles.clone(),
            runtime_settings: self.runtime_settings,
        }
    }

    fn apply_standalone_agent_action(&mut self, agent_action: StageAgentAction) -> bool {
        match agent_action {
            StageAgentAction::Create { title, scope, profile, model, thought_level, .. } => {
                let next_id = self.agents.iter().map(|item| item.id).max().unwrap_or(0).saturating_add(1);
                let trimmed = title.as_str().trim();
                let label = if trimmed.is_empty() {
                    aethereal_data::text!("Agent {next_id}")
                } else {
                    Str::copy_str(trimmed)
                };
                let eff_profile = if profile.is_empty() {
                    self.available_profiles.first().cloned().unwrap_or_else(|| Str::from_static("agy"))
                } else {
                    profile
                };
                self.agents.push(StageAgentSummary {
                    id: next_id,
                    role: StageAgentRole::Agent,
                    scope,
                    title: label,
                    session: aethereal_data::text!("agent-{next_id}-g1"),
                    generation: 1,
                    branch: aethereal_data::text!("branch/desk-agent-{next_id}"),
                    phase: StageAgentPhase::Idle,
                    roster: StageAgentRoster::Active,
                    pinned: false,
                    sticky: false,
                    behind_main: false,
                    open_patch_count: 0,
                    profile: eff_profile,
                    model,
                    thought_level,
                    detail: Str::from_static("Ready on isolated branch"),
                    recent_steps: Vec::new(),
                    stream_preview: Str::empty(),
                    elapsed_seconds: 0,
                });
                true
            }
            StageAgentAction::Rename { agent_id, title } => {
                let trimmed = title.as_str().trim();
                if trimmed.is_empty() {
                    false
                } else if let Some(agent) = self.agents.iter_mut().find(|item| item.id == agent_id) {
                    agent.title = Str::copy_str(trimmed);
                    true
                } else {
                    false
                }
            }
            StageAgentAction::Rescope { agent_id, scope } => {
                if let Some(agent) = self.agents.iter_mut().find(|item| item.id == agent_id) {
                    agent.scope = scope;
                    true
                } else {
                    false
                }
            }
            StageAgentAction::SetPinned { agent_id, pinned } => {
                if let Some(agent) = self.agents.iter_mut().find(|item| item.id == agent_id) {
                    agent.pinned = pinned;
                    agent.sticky = pinned;
                    true
                } else {
                    false
                }
            }
            StageAgentAction::ConfigureRuntime(settings) => {
                self.runtime_settings = settings;
                true
            }
            StageAgentAction::SetRoster { agent_id, roster } => {
                if let Some(agent) = self.agents.iter_mut().find(|item| item.id == agent_id) {
                    agent.roster = roster;
                    true
                } else {
                    false
                }
            }
            StageAgentAction::SwitchConfig { agent_id, profile, model, thought_level } => {
                if let Some(agent) = self.agents.iter_mut().find(|item| item.id == agent_id) {
                    if !profile.is_empty() {
                        agent.profile = profile;
                    }
                    agent.model = model;
                    agent.thought_level = thought_level;
                    true
                } else {
                    false
                }
            }
            StageAgentAction::Compact { agent_id } => {
                if let Some(agent) = self.agents.iter_mut().find(|item| item.id == agent_id) {
                    agent.generation = agent.generation.saturating_add(1);
                    true
                } else {
                    false
                }
            }
            _ => false,
        }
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
            StageQueueAction::Agent(agent_action) => self.apply_standalone_agent_action(agent_action),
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
        self.active_stage = ActiveStage::Selected(id.clone());
        self.lens_pin = LensPinOverride::None;
        turn.to(&self.frame_bridges).send(&StageFrameUpdate::SetActivePin(None))?;
        turn.to(&self.stages).send(&StageControl::SetActiveStage(Some(id)))?;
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
            observers: Subscribers::new(),
            frame_bridges: Subscribers::new(),
            queue_bridges: Subscribers::new(),
            active_stage: ActiveStage::Selected(Str::from_static("pong")),
            lens_pin: LensPinOverride::None,
            stage_rect: StageRectState::Unlaid,
            stage_states: Vec::new(),
            agents: Vec::new(),
            workers: Vec::new(),
            patches: Vec::new(),
            steering_cadence: SteeringCadence::default(),
            available_profiles: Vec::new(),
            runtime_settings: StageAgentRuntimeSettings::default(),
            title_overrides: Vec::new(),
            next_blank_stage: 1,
            theme_dark: true,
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

    #[request]
    #[allow(clippy::unnecessary_wraps, reason = "actor request handler returns Result<_, Fault>")]
    fn read_snapshot(&mut self, _: ReadStageSnapshot) -> Result<StageHubSnapshot, Fault> {
        Ok(self.snapshot())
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
        if let Some((_, custom_title)) = self.title_overrides.iter().find(|(id, _)| *id == state.id) {
            state.title = custom_title.clone();
        }
        if let Some(existing) = self.stage_states.iter_mut().find(|item| item.id == state.id) {
            *existing = state;
        } else {
            self.stage_states.push(state);
            self.stage_states.sort_by(|left, right| left.id.as_str().cmp(right.id.as_str()));
        }
        self.broadcast_snapshot(turn)
    }

    #[tell]
    fn command(&mut self, command: StageBusCommand, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        match command {
            StageBusCommand::SelectStage(target) => {
                self.active_stage = ActiveStage::from_option(target.clone());
                self.lens_pin = LensPinOverride::None;
                for state in &mut self.stage_states {
                    state.active = target.as_ref().is_some_and(|id| id == &state.id);
                }
                let board_pin = self.active_board_pin();
                turn.to(&self.frame_bridges).send(&StageFrameUpdate::SetActivePin(board_pin))?;
                turn.to(&self.stages).send(&StageControl::SetActiveStage(target))?;
                self.broadcast_snapshot(turn)?;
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
            StageBusCommand::RenameStage { id, title } => {
                self.rename_stage(&id, &title, turn)?;
            }
            StageBusCommand::SetStageRect(rect) => {
                self.stage_rect = StageRectState::from_option(rect);
                turn.to(&self.frame_bridges).send(&StageFrameUpdate::SetRect(rect))?;
            }
            StageBusCommand::SetPaused(paused) => {
                if let ActiveStage::Selected(stage) = self.active_stage.clone() {
                    if let Some(state) = self.stage_states.iter_mut().find(|item| item.id == stage) {
                        state.paused = paused;
                    }
                    turn.to(&self.stages).send(&StageControl::SetPaused { stage, paused })?;
                    self.broadcast_snapshot(turn)?;
                }
            }
            StageBusCommand::StepFrames(count) => {
                let steps = count.clamp(1, 300);
                if let ActiveStage::Selected(stage) = self.active_stage.clone() {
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
            StageBusCommand::SetThemeDark(dark) => {
                self.theme_dark = dark;
                turn.to(&self.stages).send(&StageControl::SetThemeDark(dark))?;
            }
            StageBusCommand::Agent(action) => {
                self.dispatch_queue_action(StageQueueAction::Agent(action), turn)?;
            }
        }
        Ok(())
    }

    #[ended]
    #[allow(clippy::unnecessary_wraps, reason = "actor ended returns Result")]
    fn ended(&mut self, ended: Ended, _: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.stages.ended(&ended);
        self.observers.ended(&ended);
        self.frame_bridges.ended(&ended);
        self.queue_bridges.ended(&ended);
        Ok(())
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
