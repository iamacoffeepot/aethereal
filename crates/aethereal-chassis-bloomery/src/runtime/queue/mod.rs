//! Host [`QueueBridge`] connecting Bloomery's journal, Sabi builds, and `submit_patch` to [`StageBus`].
//!
//! `QueueBridge` listens to the journal for live desk turns and Sabi build events so the Queue drawer's `Workers`
//! section reflects real editing/compiling/verifying/failed progress, serves the `enqueue_patch` engine tool called
//! by `SubmitPatchProgram` to compute real merge cleanliness against `engine/main` and push verified diffs into
//! `Ready to Review`, and listens to [`StageQueueAction`] commands forwarded from `Desk` through `StageBus`.

mod actions;
mod agents;
mod append;
mod artifacts;
mod diff;
mod fold;
mod journal;
mod review;
mod sabi;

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
use review::ReviewCardStore;
use sabi::SabiEvaluator;

use aethereal_acp::{Acp, ListProfiles, ProfileList};
use aethereal_actor::{ActorRef, Answered, Anywhere, Fault, Held, ProtocolRef, Reply, Turn, actor, path};
use aethereal_bloomery_acp::{AcpSessions, SessionStage, StageToolsWorker, UpdateStageTools};
use aethereal_bloomery_journal::{
    Advanced, Appended, ArtifactRead, Batch, Blob, EntriesRead, Entry, HeadIs, HeadRef, Journal, Listen, ProjectId,
    ReadEntries, Ref, SchemaRead, Seq,
};
use aethereal_bloomery_llm::{SessionCancelled, SessionId};
use aethereal_bloomery_programs::{
    AgentSpawned, CheckSteeringCadence, DeployPin, EnqueuePatch, EvaluateBuildSteering, ListAgents,
    ReadAgentTranscript, SpawnAgent, SteeringCadenceChecked,
};
use aethereal_bloomery_reactor::{QueryView, Reactors, View, ViewQueried, to_bare};
use aethereal_bloomery_stage::{
    AttachReviewCard, DomainReviewAttached, ProjectRosterChanged, QueuedPatch, ReviewCardAttached,
    StageAgentRuntimeSettings, StageBus, StageQueueAction, StageToolWorker, StageToolsChanged, SteeringCadence,
    SubscribeAllStageTools, SubscribeQueueBridge, WorkerJob,
};
use aethereal_bloomery_tree::{Commit, Tree};
use aethereal_bloomery_views::{
    AgentConfigChanged, AgentCreated, AgentGenerationOpened, AgentId, AgentPatchClosed, AgentPatchLinked, AgentPinned,
    AgentPrompted, AgentRenamed, AgentRescoped, AgentRosterChanged, AgentView, BranchQuery, BranchView, StagePinned,
};
use aethereal_data::{Bound, Budget, Ephemeral, KindId, Plain, SchemaNodes, Str, from_bytes, text, to_bytes};
use aethereal_tools::{Call, Called, Sheets, Tool, ToolSheet, ToolSpec, Tooling, Tools};
use std::collections::{BTreeMap, BTreeSet, VecDeque};

/// Maximum input payload bytes accepted for `enqueue_patch`.
const INPUT_BYTES: usize = 1 << 20;

/// Maximum journal entries scanned per page when following live worker/build events.
const SCAN_PAGE_ENTRIES: u32 = 64;

/// Maximum recent steps retained on one active worker card.
const MAX_RECENT_STEPS: usize = 12;

/// Configuration for [`QueueBridge`].
#[derive(Debug, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.queue_bridge.config")]
pub struct QueueBridgeConfig;

/// Ask context for journal log scanning.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.queue_bridge.scanning")]
pub enum Scanning {
    Live,
    CatchupBuild { call: u64 },
}

/// Ask context for `Reactors::QueryView` calls made by [`QueueBridge`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.queue_bridge.view_check")]
pub enum ViewCheck {
    /// Checking `BranchView` for `engine/main` during `enqueue_patch`.
    Branches { call: u64 },
    /// Reading `BuildView` deployment baseline before entering Live Preview.
    Baseline,
}

/// Ask context for `Journal::ReadArtifact` calls made by [`QueueBridge`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.queue_bridge.artifact_context")]
pub enum ArtifactContext {
    Commit { call: u64 },
    AnalyseResult { call: u64 },
    OutputBlob { call: u64, slot: SabiOutputSlot },
    ReviewAudio { blob: Ref<Blob> },
    PatchDiffBaseCommit { request_id: u64 },
    PatchDiffTree { request_id: u64, is_target: bool },
    PatchDiffBlob { request_id: u64, is_target: bool },
}

/// Ask context for reading the journal head before appending a queued journal event.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.queue_bridge.journal_head")]
pub struct JournalHead;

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

/// Pending `enqueue_patch` tool call held while `QueueBridge` queries `BranchView` and `Journal`.
/// Maximum commit-graph ancestry hops walked when checking whether a queued patch descends from `engine/main`.
const MAX_ANCESTRY_HOPS: u32 = 64;

#[derive(Bound)]
#[kind(name = "bloomery.queue_bridge.pending_enqueue")]
pub enum PendingEnqueue {
    CheckingBranches {
        held: Held<Called>,
        request: EnqueuePatch,
    },
    ReadingCommit {
        held: Held<Called>,
        request: EnqueuePatch,
        main_commit: Option<Ref<Commit>>,
        base_tree: Option<Ref<Tree>>,
        ancestors: Vec<Ref<Commit>>,
        frontier: Vec<Ref<Commit>>,
        hops_left: u32,
    },
    LoadingEnqueueArtifacts {
        held: Held<Called>,
        request: EnqueuePatch,
        parents: Vec<Ref<Commit>>,
        base_tree: Option<Ref<Tree>>,
        clean: bool,
    },
    LoadingSteerArtifacts {
        held: Held<Called>,
        request: EvaluateBuildSteering,
    },
}

impl PendingEnqueue {
    fn build_seq(&self) -> Option<Seq> {
        match self {
            Self::LoadingEnqueueArtifacts { request, .. } => Some(request.build),
            Self::LoadingSteerArtifacts { request, .. } => Some(request.build),
            Self::CheckingBranches { .. } | Self::ReadingCommit { .. } => None,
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
    pub parents: Vec<Ref<Commit>>,
    pub base_commit: Option<Ref<Commit>>,
    pub base_tree: Option<Ref<Tree>>,
    pub tree: Ref<Tree>,
    pub build: Seq,
    pub pin: Option<DeployPin>,
}

/// Ask context for fetching a prior-layout journal schema in [`QueueBridge`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.queue_bridge.reading_schema")]
pub struct ReadingQueueSchema {
    kind_id: KindId,
}

/// Host actor bridging journal build/session progress and `enqueue_patch` calls into [`StageBus`].
#[derive(Bound)]
#[kind(name = "bloomery.queue_bridge")]
pub struct QueueBridge {
    scan_cursor: Seq,
    scanning: bool,
    pending_scan: bool,
    initial_scan_settled: bool,
    next_call: u64,
    next_worker_id: u64,
    next_patch_id: u64,
    calls: BTreeMap<u64, PendingEnqueue>,
    main_commit: MainCommitHead,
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
    pub swarm_sessions: Ephemeral<BTreeSet<SessionId>>,
    schemas: Ephemeral<BTreeMap<KindId, SchemaNodes>>,
    pending_schema_entries: Ephemeral<BTreeMap<KindId, Vec<(Entry, bool)>>>,
    journal_append_state: JournalAppendState,
    pub pending_events: VecDeque<PendingJournalEvent>,
    pub available_profiles: Vec<Str>,
    pub runtime_settings: StageAgentRuntimeSettings,
    pub bound_session_stages: BTreeMap<SessionId, SessionStage>,
}

#[actor(parent = Anywhere, depends(Acp, AcpSessions, Journal, Reactors, StageBus, Tools))]
impl QueueBridge {
    fn begin(_: QueueBridgeConfig, turn: &mut aethereal_actor::Beginning<'_, Self>) -> Result<Self, Fault> {
        turn.to(path::<Journal>(())).send(&Listen)?;
        turn.to(path::<Journal>(()))
            .ask(&ReadEntries { since: Seq::ZERO, limit: SCAN_PAGE_ENTRIES }, &Scanning::Live)?;
        turn.to(path::<StageBus>(())).send(&SubscribeQueueBridge)?;
        turn.to(path::<StageBus>(())).send(&SubscribeAllStageTools)?;
        turn.to(path::<Acp>(())).ask(&ListProfiles, &ProfilesQuery)?;
        Ok(Self {
            scan_cursor: Seq::ZERO,
            scanning: true,
            pending_scan: false,
            initial_scan_settled: false,
            next_call: 1,
            next_worker_id: 1,
            next_patch_id: 1,
            calls: BTreeMap::new(),
            main_commit: MainCommitHead::Unknown,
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
            swarm_sessions: Ephemeral::default(),
            schemas: Ephemeral::default(),
            pending_schema_entries: Ephemeral::default(),
            journal_append_state: JournalAppendState::Idle,
            pending_events: VecDeque::new(),
            available_profiles: Vec::new(),
            runtime_settings: StageAgentRuntimeSettings::default(),
            bound_session_stages: BTreeMap::new(),
        })
    }

    #[request]
    fn call(&mut self, call: Call, turn: &mut Turn<'_, Self>) -> Result<Reply<Called>, Fault> {
        match call.tool.as_str() {
            name if name == <CheckSteeringCadence as ToolSpec>::NAME => {
                let cadence = self.sabi.steering_cadence();
                let checked = SteeringCadenceChecked {
                    cadence: Str::from_static(cadence.as_str()),
                    per_edit: cadence == SteeringCadence::PerEdit,
                };
                let bytes = to_bytes(&checked)?;
                Ok(Reply::Now(Called::output(turn, bytes)))
            }
            name if name == <EvaluateBuildSteering as ToolSpec>::NAME => {
                let input = turn.read(&call.input);
                let request = match from_bytes::<EvaluateBuildSteering>(input, &mut Budget::new(INPUT_BYTES)) {
                    Ok(request) => request,
                    Err(fault) => {
                        return Ok(Reply::Now(Called::Refused(text!(
                            "the input of `evaluate_build_steering`: {fault}"
                        ))));
                    }
                };
                let id = self.next_call;
                self.next_call = self.next_call.saturating_add(1);
                let (held, later) = turn.hold();
                let build = request.build;
                self.begin_build_artifact_load(
                    id,
                    build,
                    PendingEnqueue::LoadingSteerArtifacts { held, request },
                    turn,
                )?;
                Ok(Reply::Later(later))
            }
            name if name == <EnqueuePatch as ToolSpec>::NAME => {
                let input = turn.read(&call.input);
                let request = match from_bytes::<EnqueuePatch>(input, &mut Budget::new(INPUT_BYTES)) {
                    Ok(request) => request,
                    Err(fault) => {
                        return Ok(Reply::Now(Called::Refused(text!("the input of `enqueue_patch`: {fault}"))));
                    }
                };
                let Ok(query) = turn.put(to_bare(&BranchQuery::All)?) else {
                    return Ok(Reply::Now(Called::Refused(text!("the engine had no room to hold the branch query"))));
                };
                let id = self.next_call;
                self.next_call = self.next_call.saturating_add(1);
                turn.to(path::<Reactors>(()))
                    .ask(&QueryView { view: BranchView::NAME, query }, &ViewCheck::Branches { call: id })?;
                let (held, later) = turn.hold();
                self.calls.insert(id, PendingEnqueue::CheckingBranches { held, request });
                Ok(Reply::Later(later))
            }
            name if name == <SpawnAgent as ToolSpec>::NAME => agents::handle_spawn_agent(self, &call, turn),
            name if name == <ListAgents as ToolSpec>::NAME => agents::handle_list_agents(self, &call, turn),
            name if name == <ReadAgentTranscript as ToolSpec>::NAME => {
                agents::handle_read_agent_transcript(self, &call, turn)
            }
            name if name == <AttachReviewCard as ToolSpec>::NAME => {
                review::handle_attach_review_card(self, &call, turn)
            }
            _ => Ok(Reply::Now(Called::Refused(text!("QueueBridge has no tool named `{}`", call.tool)))),
        }
    }

    #[tell]
    fn advanced(&mut self, _: Advanced, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.pump_scan(turn)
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
    fn entries_read(
        &mut self,
        answered: (Answered<EntriesRead>, Scanning),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        self.handle_entries_read(answered, turn)
    }

    #[answer]
    fn schema_read(
        &mut self,
        answered: (Answered<SchemaRead>, ReadingQueueSchema),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        self.handle_schema_read(answered, turn)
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

impl Tool for QueueBridge {
    fn sheets() -> Vec<ToolSheet> {
        vec![
            ToolSheet::json_spec::<EnqueuePatch>(),
            ToolSheet::json_spec::<CheckSteeringCadence>(),
            ToolSheet::json_spec::<EvaluateBuildSteering>(),
            ToolSheet::json_spec::<SpawnAgent>(),
            ToolSheet::json_spec::<ListAgents>(),
            ToolSheet::json_spec::<ReadAgentTranscript>(),
            ToolSheet::json_spec::<AttachReviewCard>(),
        ]
    }

    fn worker(me: ActorRef<Self>) -> ProtocolRef<Tooling> {
        me.protocol()
    }
}
