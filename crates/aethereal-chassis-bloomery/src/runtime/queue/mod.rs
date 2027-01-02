//! Host [`QueueBridge`] connecting Bloomery's journal, Sabi builds, and `submit_patch` to [`StageBus`].
//!
//! `QueueBridge` listens to the journal for live desk turns and Sabi build events so the Queue drawer's `Workers`
//! section reflects real editing/compiling/verifying/failed progress, serves the `enqueue_patch` engine tool called
//! by `SubmitPatchProgram` to compute real merge cleanliness against `engine/main` and push verified diffs into
//! `Ready to Review`, and listens to [`StageQueueAction`] commands forwarded from `Desk` through `StageBus`.

mod actions;
mod agents;
mod append;
pub(crate) mod artifacts;
mod diff;
mod fold;
mod journal;
mod merges;
mod review;
pub(crate) mod sabi;

pub use actions::resolve_stage_pin_layer;
pub use fold::truncate_utf8;
#[cfg(test)]
mod review_tests;
#[cfg(test)]
mod stage_tools_tests;
#[cfg(test)]
mod tests;

pub use sabi::AttentionVerdictRecorded;

use actions::{ActionState, ActionStep, ListingTools, PreviewState};
use artifacts::SabiOutputSlot;
use diff::FileDiffLoader;
use merges::{CheckMergesDone, CheckingMerges, MergeChecks};
use review::{REVIEW_CARD_INPUT_BYTES, ReviewCardStore};
use sabi::SabiEvaluator;

use aethereal_acp::{Acp, ListProfiles, ProfileList};
use aethereal_actor::{Answered, Anywhere, Fault, Held, Reply, Turn, actor, path};
use aethereal_bloomery_acp::{AcpSessions, SessionStage, StageToolsWorker, UpdateStageTools};
use aethereal_bloomery_journal::{
    Advanced, Appended, ArtifactRead, Batch, Blob, EntriesRead, Follower, GetHead, HeadIs, HeadRef, Journal, Listen,
    ProjectId, Ref, SchemaRead, Seq,
};
use aethereal_bloomery_llm::{EarlyCancels, SessionCancelled, SessionId};
use aethereal_bloomery_programs::{
    AgentSnapshotList, AgentSpawned, AgentTranscript, CheckSteeringCadence, DeployPin, EvaluateBuildSteering,
    ListAgents, ReadAgentTranscript, SpawnAgent, SteeringCadenceChecked,
};
use aethereal_bloomery_reactor::{Reactors, ViewQueried};
use aethereal_bloomery_stage::{
    AttachReviewCard, DomainReviewAttached, ProjectRosterChanged, QueuedPatch, ReviewCardAttached,
    StageAgentRuntimeSettings, StageBus, StageQueueAction, StageToolWorker, StageToolsChanged, SteeringCadence,
    SubscribeAllStageTools, SubscribeQueueBridge, VerifiedPatchRegistration, WorkerJob,
};
use aethereal_bloomery_tree::{Commit, Tree};
use aethereal_bloomery_views::{
    AgentConfigChanged, AgentCreated, AgentGenerationOpened, AgentId, AgentPatchClosed, AgentPatchLinked, AgentPinned,
    AgentPrompted, AgentRenamed, AgentRescoped, AgentRosterChanged, AgentView, StagePinned,
};
use aethereal_data::{Bound, Digest, Ephemeral, Plain, Str};
use aethereal_tools::{Called, Sheets, Tools, tools};
use std::collections::{BTreeMap, VecDeque};

/// Maximum input payload bytes accepted for `enqueue_patch`.
const INPUT_BYTES: usize = 1 << 20;

/// Maximum recent steps retained on one active worker card.
const MAX_RECENT_STEPS: usize = 12;

/// Configuration for [`QueueBridge`].
#[derive(Debug, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.queue_bridge.config")]
pub struct QueueBridgeConfig;

/// Ask context for `Reactors::QueryView` calls made by [`QueueBridge`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.queue_bridge.view_check")]
pub enum ViewCheck {
    /// Reading `BuildView` deployment baseline before entering Live Preview.
    Baseline,
}

/// Ask context for `Journal::ReadArtifact` calls made by [`QueueBridge`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.queue_bridge.artifact_context")]
pub enum ArtifactContext {
    AnalyseResult { call: u64, result: Ref<Blob> },
    OutputBlob { call: u64, slot: SabiOutputSlot, digest: Digest },
    ReviewAudio { blob: Ref<Blob> },
    PatchDiffBaseCommit { request_id: u64, commit: Ref<Commit> },
    PatchDiffTree { request_id: u64, is_target: bool, tree: Ref<Tree> },
    PatchDiffBlob { request_id: u64, is_target: bool, blob: Ref<Blob> },
}

/// Ask context for reading the journal head: where the log's history ends, or what a queued event is appended at.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.queue_bridge.journal_head")]
pub enum JournalHead {
    Startup,
    Append,
}

/// Ask context for appending a queued journal event to `Journal`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.queue_bridge.journal_append")]
pub struct JournalAppend;

/// Ask context for listing configured ACP provider profiles from `Acp`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.queue_bridge.profiles")]
pub struct ProfilesQuery;

/// Lifecycle phase of durable journal appends initiated by [`QueueBridge`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.queue_bridge.journal_append_state")]
pub enum JournalAppendState {
    #[default]
    Idle,
    ReadingHead,
    Appending,
}

/// One durable journal event queued by [`QueueBridge`] for CAS append.
#[derive(Bound)]
#[kind(name = "bloomery.queue_bridge.pending_journal_event")]
pub enum PendingJournalEvent {
    AttentionVerdict(AttentionVerdictRecorded),
    AgentCreated {
        event: Box<AgentCreated>,
        held: Option<Held<Called>>,
        output: Option<Box<AgentSpawned>>,
    },
    AgentRenamed(AgentRenamed),
    AgentRescoped(AgentRescoped),
    AgentPinned(AgentPinned),
    AgentConfigChanged(Box<AgentConfigChanged>),
    AgentRosterChanged(AgentRosterChanged),
    AgentGenerationOpened(Box<AgentGenerationOpened>),
    AgentPrompted(Box<AgentPrompted>),
    AgentPatchLinked(AgentPatchLinked),
    AgentPatchClosed(AgentPatchClosed),
    SessionCancelled(SessionCancelled),
    StagePinned(StagePinned),
    ProjectRosterChanged(ProjectRosterChanged),
    DomainReviewAttached {
        batch: Box<Batch>,
        attached: Box<DomainReviewAttached>,
        held: Option<Held<Called>>,
        output: Box<ReviewCardAttached>,
    },
}

/// Pending `evaluate_build_steering` tool call held while `QueueBridge` reads `BuildStage::Analyse` artifacts.
#[derive(Bound)]
#[kind(name = "bloomery.queue_bridge.pending_enqueue")]
pub enum PendingSteerCheck {
    LoadingSteerArtifacts { held: Held<Called>, request: EvaluateBuildSteering },
}

impl PendingSteerCheck {
    const fn build_seq(&self) -> Seq {
        match self {
            Self::LoadingSteerArtifacts { request, .. } => request.build,
        }
    }
}

/// Source identity of one tracked worker: a Desk session, an isolated agent, or a standalone Sabi build.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.queue_bridge.worker_origin")]
pub enum WorkerOrigin {
    Session(SessionId),
    SessionBuild { session: SessionId, build: Seq },
    Agent { agent_id: AgentId, session: SessionId, branch: HeadRef },
    AgentBuild { agent_id: AgentId, session: SessionId, branch: HeadRef, build: Seq },
    StandaloneBuild(Seq),
}

impl WorkerOrigin {
    #[must_use]
    pub fn has_session(&self, id: &SessionId) -> bool {
        match self {
            Self::Session(session)
            | Self::SessionBuild { session, .. }
            | Self::Agent { session, .. }
            | Self::AgentBuild { session, .. } => session == id,
            Self::StandaloneBuild(_) => false,
        }
    }

    fn has_build(&self, seq: Seq) -> bool {
        match self {
            Self::SessionBuild { build, .. } | Self::AgentBuild { build, .. } | Self::StandaloneBuild(build) => {
                *build == seq
            }
            Self::Session(_) | Self::Agent { .. } => false,
        }
    }

    fn has_branch(&self, branch: &HeadRef) -> bool {
        match self {
            Self::Agent { branch: ours, .. } | Self::AgentBuild { branch: ours, .. } => ours == branch,
            Self::Session(_) | Self::SessionBuild { .. } | Self::StandaloneBuild(_) => false,
        }
    }

    fn is_background(&self) -> bool {
        matches!(self, Self::Agent { .. } | Self::AgentBuild { .. })
    }

    fn is_session(&self) -> bool {
        matches!(self, Self::Session(_) | Self::SessionBuild { .. } | Self::Agent { .. } | Self::AgentBuild { .. })
    }

    fn background_session(&self) -> Option<SessionId> {
        match self {
            Self::Agent { session, .. } | Self::AgentBuild { session, .. } => Some(session.clone()),
            Self::Session(_) | Self::SessionBuild { .. } | Self::StandaloneBuild(_) => None,
        }
    }

    fn attach_build(&mut self, next: Seq) {
        match self {
            Self::Session(session) => *self = Self::SessionBuild { session: session.clone(), build: next },
            Self::Agent { agent_id, session, branch } => {
                *self = Self::AgentBuild {
                    agent_id: *agent_id,
                    session: session.clone(),
                    branch: branch.clone(),
                    build: next,
                };
            }
            Self::SessionBuild { build, .. } | Self::AgentBuild { build, .. } | Self::StandaloneBuild(build) => {
                *build = next;
            }
        }
    }
}

/// Internal tracking for one live worker projected into [`StageBus`].
#[derive(Debug, Clone, PartialEq, Eq, Bound)]
#[kind(name = "bloomery.queue_bridge.worker_record")]
pub struct WorkerRecord {
    pub id: u64,
    pub origin: WorkerOrigin,
    pub started_at_millis: u64,
    pub job: WorkerJob,
}

/// Last observed `engine/main` commit head tracked from journal `HeadMoved` events.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.queue_bridge.main_commit_head")]
pub enum MainCommitHead {
    #[default]
    Unknown,
    At(Ref<Commit>),
}

impl MainCommitHead {
    #[must_use]
    pub const fn commit(self) -> Option<Ref<Commit>> {
        match self {
            Self::Unknown => None,
            Self::At(commit) => Some(commit),
        }
    }
}

/// Full metadata for one queued patch awaiting review, preview, merge, or discard.
#[derive(Debug, Clone, PartialEq, Bound)]
#[kind(name = "bloomery.queue_bridge.patch_record")]
pub struct PatchRecord {
    pub patch: QueuedPatch,
    pub crate_dir: Str,
    pub commit: Ref<Commit>,
    pub base_commit: Option<Ref<Commit>>,
    pub base_tree: Option<Ref<Tree>>,
    pub tree: Ref<Tree>,
    pub build: Seq,
    pub pin: Option<DeployPin>,
}

/// Host actor bridging journal build/session progress and `enqueue_patch` calls into [`StageBus`].
#[derive(Bound)]
#[kind(name = "bloomery.queue_bridge")]
pub struct QueueBridge {
    follower: Follower,
    next_call: u64,
    next_worker_id: u64,
    next_patch_id: u64,
    calls: BTreeMap<u64, PendingSteerCheck>,
    /// The calls, by their keys in `calls`, that wait for the log to be folded as far as their build's analysis.
    analyses_awaited: Vec<u64>,
    main_commit: MainCommitHead,
    /// The cancels whose prompt may still be recorded behind them.
    early_cancels: EarlyCancels,
    merge_checks: MergeChecks,
    pub workers: Vec<WorkerRecord>,
    patches: Vec<PatchRecord>,
    preview_state: PreviewState,
    action_state: ActionState,
    pending_actions: VecDeque<StageQueueAction>,
    sabi: Ephemeral<SabiEvaluator>,
    pub review_store: Ephemeral<ReviewCardStore>,
    pub file_diffs: Ephemeral<FileDiffLoader>,
    pub agent_view: Ephemeral<AgentView>,
    pub stage_pins: Ephemeral<BTreeMap<ProjectId, StagePinned>>,
    journal_append_state: JournalAppendState,
    pub pending_events: VecDeque<PendingJournalEvent>,
    pub available_profiles: Vec<Str>,
    pub runtime_settings: StageAgentRuntimeSettings,
    pub bound_session_stages: BTreeMap<SessionId, SessionStage>,
}

#[tools(host, async)]
#[actor(parent = Anywhere, depends(Acp, AcpSessions, Journal, Reactors, StageBus, Tools))]
impl QueueBridge {
    fn begin(_: QueueBridgeConfig, turn: &mut aethereal_actor::Beginning<'_, Self>) -> Result<Self, Fault> {
        turn.to(path::<Journal>(())).send(&Listen)?;
        turn.to(path::<Journal>(())).ask(&GetHead, &JournalHead::Startup)?;
        turn.to(path::<StageBus>(())).send(&SubscribeQueueBridge)?;
        turn.to(path::<StageBus>(())).send(&SubscribeAllStageTools)?;
        turn.to(path::<Acp>(())).ask(&ListProfiles, &ProfilesQuery)?;
        Ok(Self {
            follower: Follower::default(),
            next_call: 1,
            next_worker_id: 1,
            next_patch_id: 1,
            calls: BTreeMap::new(),
            analyses_awaited: Vec::new(),
            main_commit: MainCommitHead::Unknown,
            early_cancels: EarlyCancels::default(),
            merge_checks: MergeChecks::Idle,
            workers: Vec::new(),
            patches: Vec::new(),
            preview_state: PreviewState::Inactive,
            action_state: ActionState::Idle,
            pending_actions: VecDeque::new(),
            sabi: Ephemeral::default(),
            review_store: Ephemeral::default(),
            file_diffs: Ephemeral::default(),
            agent_view: Ephemeral::default(),
            stage_pins: Ephemeral::default(),
            journal_append_state: JournalAppendState::Idle,
            pending_events: VecDeque::new(),
            available_profiles: Vec::new(),
            runtime_settings: StageAgentRuntimeSettings::default(),
            bound_session_stages: BTreeMap::new(),
        })
    }

    /// Registers a receiver-verified patch record directly (host/test entry point; not offered as an agent tool).
    #[tell]
    fn register_verified_patch(
        &mut self,
        registration: VerifiedPatchRegistration,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        self.handle_register_verified_patch(registration, turn)
    }

    #[tool(spec, input_bytes = INPUT_BYTES)]
    fn check_steering_cadence(&self, _: CheckSteeringCadence) -> SteeringCadenceChecked {
        let cadence = self.sabi.steering_cadence();
        SteeringCadenceChecked {
            cadence: Str::from_static(cadence.as_str()),
            per_edit: cadence == SteeringCadence::PerEdit,
        }
    }

    #[tool(spec, input_bytes = INPUT_BYTES)]
    fn evaluate_build_steering(
        &mut self,
        request: EvaluateBuildSteering,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Reply<Called>, Fault> {
        let id = self.alloc_call_id();
        let (held, later) = turn.hold();
        let build = request.build;
        self.begin_build_artifact_load(id, build, PendingSteerCheck::LoadingSteerArtifacts { held, request }, turn)?;

        Ok(Reply::Later(later))
    }

    #[tool(spec, input_bytes = INPUT_BYTES)]
    fn spawn_agent(&mut self, request: SpawnAgent, turn: &mut Turn<'_, Self>) -> Result<Reply<Called>, Fault> {
        agents::handle_spawn_agent(self, &request, turn)
    }

    #[tool(spec, input_bytes = INPUT_BYTES)]
    fn list_agents(&self, request: ListAgents) -> AgentSnapshotList {
        agents::handle_list_agents(self, &request)
    }

    #[tool(spec, input_bytes = INPUT_BYTES)]
    fn read_agent_transcript(&self, request: ReadAgentTranscript) -> Result<AgentTranscript, Str> {
        agents::handle_read_agent_transcript(self, &request)
    }

    #[tool(spec, input_bytes = REVIEW_CARD_INPUT_BYTES)]
    fn attach_review_card(
        &mut self,
        request: AttachReviewCard,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Reply<Called>, Fault> {
        review::handle_attach_review_card(self, request, turn)
    }

    #[tell]
    fn advanced(&mut self, Advanced { head }: Advanced, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.follower.advanced(head);
        self.follow(turn)
    }

    #[tell]
    fn queue_action(&mut self, action: StageQueueAction, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        actions::handle_queue_action(self, action, turn)
    }

    #[tell]
    fn stage_tools_changed(&mut self, changed: StageToolsChanged, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let worker = match changed.worker {
            StageToolWorker::Absent => StageToolsWorker::Absent,
            StageToolWorker::Active(endpoint) => StageToolsWorker::Active(endpoint),
        };
        let update =
            UpdateStageTools { project: changed.project, revision: changed.revision, tools: changed.tools, worker };
        turn.to(path::<AcpSessions>(())).send(&update)?;
        Ok(())
    }

    #[answer]
    fn tools_listed(
        &mut self,
        (answered, _): (Answered<Sheets>, ListingTools),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        actions::on_tools_listed(self, &answered, turn)
    }

    #[answer]
    fn action_tool_answered(
        &mut self,
        (answered, step): (Answered<Called>, ActionStep),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        actions::on_action_tool_answered(self, answered, step, turn)
    }

    #[answer]
    fn entries_read(&mut self, answered: Answered<EntriesRead>, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let read = self.follower.entries_read(&answered, |entries| turn.read(entries));
        self.handle_read(read, turn)
    }

    #[answer]
    fn schema_read(&mut self, answered: Answered<SchemaRead>, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let read = self.follower.schema_read(answered);
        self.handle_read(read, turn)
    }

    #[answer]
    fn merges_checked(
        &mut self,
        answered: (Answered<CheckMergesDone>, CheckingMerges),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        self.handle_merges_checked(answered, turn)
    }

    #[answer]
    fn view_queried(
        &mut self,
        answered: (Answered<ViewQueried>, ViewCheck),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        self.handle_view_queried(answered, turn)
    }

    #[answer]
    fn artifact_read(
        &mut self,
        answered: (Answered<ArtifactRead>, ArtifactContext),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        self.handle_artifact_read(answered, turn)
    }

    #[answer]
    fn profiles_listed(
        &mut self,
        answered: (Answered<ProfileList>, ProfilesQuery),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        self.handle_profiles_listed(answered, turn)
    }

    #[answer]
    fn on_journal_head(
        &mut self,
        answered: (Answered<HeadIs>, JournalHead),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        self.handle_journal_head(answered, turn)
    }

    #[answer]
    fn on_journal_appended(
        &mut self,
        answered: (Answered<Appended>, JournalAppend),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        self.handle_journal_appended(answered, turn)
    }

    /// Active-bar non-sticky LRU cap configured from Preferences (bounded to `1..=32`).
    #[must_use]
    pub fn active_lru_cap(&self) -> u32 {
        self.runtime_settings.active_lru_cap.clamp(1, 32)
    }

    fn alloc_call_id(&mut self) -> u64 {
        let id = self.next_call;
        self.next_call = self.next_call.saturating_add(1);
        id
    }

    pub fn alloc_agent_id(&mut self) -> AgentId {
        let next_num = self.next_worker_id.max(u64::from(self.agent_view.next_agent_id().raw()));
        let id = AgentId::new(u32::try_from(next_num).unwrap_or(u32::MAX));
        self.next_worker_id = u64::from(id.next().raw());
        id
    }

    pub fn alloc_worker_id(&mut self) -> u64 {
        let next = self.next_worker_id.max(u64::from(self.agent_view.next_agent_id().raw()));
        self.next_worker_id = next.saturating_add(1);
        next
    }
}
