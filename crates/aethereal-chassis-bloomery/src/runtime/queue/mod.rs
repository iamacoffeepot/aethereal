//! Host [`QueueBridge`] connecting Bloomery's journal, Sabi builds, and `submit_patch` to [`StageBus`].
//!
//! `QueueBridge` listens to the journal for live desk turns and Sabi build events so the Queue drawer's `Workers`
//! section reflects real editing/compiling/verifying/failed progress, serves the `enqueue_patch` engine tool called
//! by `SubmitPatchProgram` to compute real merge cleanliness against `engine/main` and push verified diffs into
//! `Ready to Review`, and listens to [`StageQueueAction`] commands forwarded from `Desk` through `StageBus`.

use core::mem;
mod actions;
mod agents;
mod artifacts;
mod sabi;
#[cfg(test)]
mod tests;

pub use sabi::AttentionVerdictRecorded;

use actions::{ActionState, ActionStep, ListingTools, PreviewState};
use artifacts::{
    BuildAnalyseStep, BuildSabiArtifacts, PendingOutputReads, SabiOutputSlot, decode_sabi_blob_text, plan_output_reads,
};
use sabi::{SabiEvaluation, SabiEvaluator};

use aethereal_acp::{Acp, ListProfiles, ProfileList};
use aethereal_actor::{ActorRef, Answered, Anywhere, Fault, Held, ProtocolRef, Reply, Turn, actor, path};
use aethereal_bloomery_acp::AcpSessions;
use aethereal_bloomery_build::{BuildCompleted, BuildFailed, BuildRequested, BuildStage, StepCompleted, StepFailed};
use aethereal_bloomery_journal::{
    Advanced, Append, Appended, ArtifactRead, Batch, Cause, DispatchOutcome, EntriesRead, Entry, GetHead, HeadIs,
    HeadMoved, Journal, Listen, ReadArtifact, ReadEntries, ReadSchema, Ref, SchemaRead, Seq,
};
use aethereal_bloomery_llm::{
    SessionCancelled, SessionFaulted, SessionId, ToolCallInput, ToolCallSettled, ToolWaveDispatched, TurnCompleted,
    UserPrompted,
};
use aethereal_bloomery_programs::{
    AgentSpawned, CheckSteeringCadence, DeployPin, EnqueuePatch, EvaluateBuildSteering, ListAgents, PatchEnqueued,
    ReadAgentTranscript, SpawnAgent, SteeringCadenceChecked,
};
use aethereal_bloomery_reactor::{QueryView, ReactorFault, Reactors, View, ViewFault, ViewQueried, to_bare};
use aethereal_bloomery_stage::{
    AttentionVerdict, MergeStatus, QueuedPatch, StageAgentRuntimeSettings, StageBus, StageQueueAction, StageQueueSync,
    StageRuntimeFault, SteeringCadence, SubscribeQueueBridge, WorkerJob, WorkerPhase,
};
use aethereal_bloomery_tree::{Commit, Tree};
use aethereal_bloomery_views::{
    AgentConfigChanged, AgentCreated, AgentGenerationOpened, AgentId, AgentPatchClosed, AgentPatchLinked, AgentPinned,
    AgentPrompted, AgentRenamed, AgentRescoped, AgentRosterChanged, AgentView, BranchQuery, BranchSnapshot, BranchView,
    MAIN_SOURCE, is_agent_session,
};
use aethereal_data::{Bound, Budget, Ephemeral, KindId, Plain, SchemaNodes, Str, from_bytes, text, to_bytes};
use aethereal_tools::{Call, Called, Sheets, Tool, ToolSheet, ToolSpec, Tooling, Tools};
use std::collections::{BTreeMap, VecDeque};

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
enum JournalAppendState {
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
    AgentCreated { event: Box<AgentCreated>, held: Option<Held<Called>>, output: Option<Box<AgentSpawned>> },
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
}

/// Pending `enqueue_patch` tool call held while `QueueBridge` queries `BranchView` and `Journal`.
/// Maximum commit-graph ancestry hops walked when checking whether a queued patch descends from `engine/main`.
const MAX_ANCESTRY_HOPS: u32 = 64;

#[derive(Bound)]
#[kind(name = "bloomery.queue_bridge.pending_enqueue")]
enum PendingEnqueue {
    CheckingBranches {
        held: Held<Called>,
        request: EnqueuePatch,
    },
    ReadingCommit {
        held: Held<Called>,
        request: EnqueuePatch,
        main_commit: Option<Ref<Commit>>,
        ancestors: Vec<Ref<Commit>>,
        frontier: Vec<Ref<Commit>>,
        hops_left: u32,
    },
    LoadingEnqueueArtifacts {
        held: Held<Called>,
        request: EnqueuePatch,
        parents: Vec<Ref<Commit>>,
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
    Agent { agent_id: AgentId, session: SessionId, branch: Str },
    AgentBuild { agent_id: AgentId, session: SessionId, branch: Str, build: Seq },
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

    fn has_branch(&self, branch: &Str) -> bool {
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

/// Full metadata for one queued patch awaiting review, preview, merge, or discard.
#[derive(Debug, Clone, PartialEq, Eq, Bound)]
#[kind(name = "bloomery.queue_bridge.patch_record")]
pub struct PatchRecord {
    pub patch: QueuedPatch,
    pub crate_dir: Str,
    pub commit: Ref<Commit>,
    pub parents: Vec<Ref<Commit>>,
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
    pub workers: Vec<WorkerRecord>,
    patches: Vec<PatchRecord>,
    preview_state: PreviewState,
    action_state: ActionState,
    pending_actions: VecDeque<StageQueueAction>,
    sabi: Ephemeral<SabiEvaluator>,
    pub agent_view: Ephemeral<AgentView>,
    schemas: Ephemeral<BTreeMap<KindId, SchemaNodes>>,
    pending_schema_entries: Ephemeral<BTreeMap<KindId, Vec<(Entry, bool)>>>,
    journal_append_state: JournalAppendState,
    pub pending_events: VecDeque<PendingJournalEvent>,
    pub available_profiles: Vec<Str>,
    pub runtime_settings: StageAgentRuntimeSettings,
}

#[actor(parent = Anywhere, depends(Acp, AcpSessions, Journal, Reactors, StageBus, Tools))]
impl QueueBridge {
    fn begin(_: QueueBridgeConfig, turn: &mut aethereal_actor::Beginning<'_, Self>) -> Result<Self, Fault> {
        turn.to(path::<Journal>(())).send(&Listen)?;
        turn.to(path::<Journal>(()))
            .ask(&ReadEntries { since: Seq::ZERO, limit: SCAN_PAGE_ENTRIES }, &Scanning::Live)?;
        turn.to(path::<StageBus>(())).send(&SubscribeQueueBridge)?;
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
            workers: Vec::new(),
            patches: Vec::new(),
            preview_state: PreviewState::Inactive,
            action_state: ActionState::Idle,
            pending_actions: VecDeque::new(),
            sabi: Ephemeral::default(),
            agent_view: Ephemeral::default(),
            schemas: Ephemeral::default(),
            pending_schema_entries: Ephemeral::default(),
            journal_append_state: JournalAppendState::Idle,
            pending_events: VecDeque::new(),
            available_profiles: Vec::new(),
            runtime_settings: StageAgentRuntimeSettings::default(),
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
        (answered, context): (Answered<EntriesRead>, Scanning),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        if let Scanning::CatchupBuild { call } = context {
            return self.on_catchup_build_scan(answered, call, turn);
        }
        self.scanning = false;
        let Answered::Yes(EntriesRead::Read { entries, head }) = answered else {
            return Ok(());
        };
        let bytes = turn.read(&entries);
        let mut budget = Budget::new(bytes.len().saturating_mul(4).max(65_536));
        let Ok(page) = from_bytes::<Vec<Entry>>(bytes, &mut budget) else {
            return Ok(());
        };
        let mut dirty = false;
        let mut live_faults = Vec::new();
        let mut schemas_to_fetch = Vec::new();
        let schemas = mem::take(&mut *self.schemas);
        for entry in &page {
            self.scan_cursor = self.scan_cursor.max(entry.seq);
            let live = self.initial_scan_settled;
            let (changed, missing) = self.apply_entry_with_schemas(entry, &schemas);
            if changed {
                dirty = true;
            }
            let fault_outcome = if live {
                extract_runtime_fault(entry, &schemas)
            } else {
                DispatchOutcome::Unmatched
            };
            let missing = missing.or_else(|| fault_outcome.needs_schema());
            if let DispatchOutcome::Handled(fault) = fault_outcome {
                live_faults.push(fault);
            }
            if let Some(kind_id) = missing {
                let queued = self.pending_schema_entries.entry(kind_id).or_default();
                if queued.is_empty() {
                    schemas_to_fetch.push(kind_id);
                }
                queued.push((entry.clone(), live));
            }
        }
        *self.schemas = schemas;
        for kind_id in schemas_to_fetch {
            turn.to(path::<Journal>(())).ask(&ReadSchema { kind_id }, &ReadingQueueSchema { kind_id })?;
        }
        if self.scan_cursor >= head {
            self.initial_scan_settled = true;
        }
        if dirty {
            self.sync_stage_bus(turn)?;
        }
        for fault in live_faults {
            turn.to(path::<StageBus>(())).send(&fault)?;
        }
        if self.scan_cursor < head || self.pending_scan {
            self.pending_scan = false;
            self.pump_scan(turn)?;
        }
        Ok(())
    }

    #[answer]
    fn schema_read(
        &mut self,
        (answered, ReadingQueueSchema { kind_id }): (Answered<SchemaRead>, ReadingQueueSchema),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(buffered) = self.pending_schema_entries.remove(&kind_id) else {
            return Ok(());
        };
        let Answered::Yes(SchemaRead::Found(found)) = answered else {
            return Ok(());
        };
        self.schemas.insert(kind_id, found.schema);
        let schemas = mem::take(&mut *self.schemas);
        let mut dirty = false;
        let mut live_faults = Vec::new();
        for (entry, live) in &buffered {
            let (changed, _) = self.apply_entry_with_schemas(entry, &schemas);
            if changed {
                dirty = true;
            }
            if *live {
                if let DispatchOutcome::Handled(fault) = extract_runtime_fault(entry, &schemas) {
                    live_faults.push(fault);
                }
            }
        }
        *self.schemas = schemas;
        if dirty {
            self.sync_stage_bus(turn)?;
        }
        for fault in live_faults {
            turn.to(path::<StageBus>(())).send(&fault)?;
        }
        Ok(())
    }

    #[answer]
    fn view_queried(
        &mut self,
        (answered, context): (Answered<ViewQueried>, ViewCheck),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        match context {
            ViewCheck::Baseline => actions::on_baseline_read(self, answered, turn),
            ViewCheck::Branches { call } => {
                let Some(PendingEnqueue::CheckingBranches { held, request }) = self.calls.remove(&call) else {
                    return Ok(());
                };
                let main_commit = match answered {
                    Answered::Yes(ViewQueried::Answer { payload, .. }) => {
                        let bytes = turn.read(&payload);
                        from_bytes::<BranchSnapshot>(bytes, &mut Budget::new(INPUT_BYTES))
                            .ok()
                            .and_then(|snap| snap.heads.into_iter().find(|head| head.head == MAIN_SOURCE.symbol()))
                            .map(|head| head.commit)
                    }
                    _ => None,
                };
                let commit_ref = request.commit;
                turn.to(path::<Journal>(()))
                    .ask(&ReadArtifact { digest: commit_ref.digest() }, &ArtifactContext::Commit { call })?;
                self.calls.insert(
                    call,
                    PendingEnqueue::ReadingCommit {
                        held,
                        request,
                        main_commit,
                        ancestors: Vec::new(),
                        frontier: Vec::new(),
                        hops_left: MAX_ANCESTRY_HOPS,
                    },
                );
                Ok(())
            }
        }
    }

    #[answer]
    fn artifact_read(
        &mut self,
        (answered, context): (Answered<ArtifactRead>, ArtifactContext),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let call = match context {
            ArtifactContext::Commit { call } => call,
            ArtifactContext::AnalyseResult { call } => {
                return self.on_analyse_result_read(answered, call, turn);
            }
            ArtifactContext::OutputBlob { call, slot } => {
                return self.on_output_blob_read(answered, call, slot, turn);
            }
        };
        if let Some(PendingEnqueue::ReadingCommit {
            held,
            request,
            main_commit,
            mut ancestors,
            mut frontier,
            hops_left,
        }) = self.calls.remove(&call)
        {
            let parents = match answered {
                Answered::Yes(ArtifactRead::Found { payload, .. }) => {
                    let bytes = turn.read(&payload);
                    from_bytes::<Commit>(bytes, &mut Budget::new(INPUT_BYTES))
                        .ok()
                        .map(|commit| commit.parents)
                        .unwrap_or_default()
                }
                _ => Vec::new(),
            };
            for parent in parents {
                if !ancestors.contains(&parent) {
                    ancestors.push(parent);
                    frontier.push(parent);
                }
            }
            let clean = match main_commit {
                None => true,
                Some(main) => main == request.commit || ancestors.contains(&main),
            };
            let next_hops = hops_left.saturating_sub(1);
            if !clean && next_hops > 0 {
                if let Some(next_commit) = frontier.pop() {
                    turn.to(path::<Journal>(()))
                        .ask(&ReadArtifact { digest: next_commit.digest() }, &ArtifactContext::Commit { call })?;
                    self.calls.insert(
                        call,
                        PendingEnqueue::ReadingCommit {
                            held,
                            request,
                            main_commit,
                            ancestors,
                            frontier,
                            hops_left: next_hops,
                        },
                    );
                    return Ok(());
                }
            }
            if needs_build_sabi_artifacts(&request) {
                let build = request.build;
                let pending = PendingEnqueue::LoadingEnqueueArtifacts { held, request, parents: ancestors, clean };
                return self.begin_build_artifact_load(call, build, pending, turn);
            }

            return self.finish_enqueue_patch(held, request, ancestors, clean, turn);
        }
        Ok(())
    }

    fn on_catchup_build_scan(
        &mut self,
        answered: Answered<EntriesRead>,
        call: u64,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let head = match answered {
            Answered::Yes(EntriesRead::Read { entries, head }) => {
                let bytes = turn.read(&entries);
                let mut budget = Budget::new(bytes.len().saturating_mul(4).max(65_536));
                let mut dirty = false;
                if let Ok(page) = from_bytes::<Vec<Entry>>(bytes, &mut budget) {
                    for entry in &page {
                        self.scan_cursor = self.scan_cursor.max(entry.seq);
                        if self.apply_entry_with_schemas(entry, &BTreeMap::new()).0 {
                            dirty = true;
                        }
                    }
                }
                if dirty {
                    self.sync_stage_bus(turn)?;
                }
                head
            }
            _ => self.scan_cursor,
        };

        let Some(pending) = self.calls.remove(&call) else {
            return Ok(());
        };
        let Some(build) = pending.build_seq() else {
            return Ok(());
        };

        if let Some(step) = self.sabi.analyse_step(build) {
            self.calls.insert(call, pending);
            let req = ReadArtifact { digest: step.result.digest() };
            turn.to(path::<Journal>(())).ask(&req, &ArtifactContext::AnalyseResult { call })?;
            return Ok(());
        }

        if self.scan_cursor < head {
            self.calls.insert(call, pending);
            let req = ReadEntries { since: self.scan_cursor, limit: SCAN_PAGE_ENTRIES };
            turn.to(path::<Journal>(())).ask(&req, &Scanning::CatchupBuild { call })?;
            return Ok(());
        }

        let empty = BuildSabiArtifacts::default();
        self.sabi.cache_build_artifacts(build, empty.clone());
        self.finish_call_with_artifacts(pending, &empty, turn)
    }

    fn on_analyse_result_read(
        &mut self,
        answered: Answered<ArtifactRead>,
        call: u64,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(pending) = self.calls.remove(&call) else {
            return Ok(());
        };
        let Some(build) = pending.build_seq() else {
            return Ok(());
        };
        let reads = match (answered, self.sabi.analyse_step(build)) {
            (Answered::Yes(ArtifactRead::Found { payload, .. }), Some(step)) => {
                let bytes = turn.read(&payload);
                plan_output_reads(bytes, &step.staged)
            }
            _ => Vec::new(),
        };
        if reads.is_empty() {
            let empty = BuildSabiArtifacts::default();
            self.sabi.cache_build_artifacts(build, empty.clone());
            return self.finish_call_with_artifacts(pending, &empty, turn);
        }
        let mut pending_reads = PendingOutputReads { remaining: reads, collected: BuildSabiArtifacts::default() };
        let (slot, digest) = pending_reads.remaining.remove(0);
        self.sabi.start_output_reads(call, pending_reads);
        self.calls.insert(call, pending);
        turn.to(path::<Journal>(())).ask(&ReadArtifact { digest }, &ArtifactContext::OutputBlob { call, slot })?;
        Ok(())
    }

    fn on_output_blob_read(
        &mut self,
        answered: Answered<ArtifactRead>,
        call: u64,
        slot: SabiOutputSlot,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        if let Answered::Yes(ArtifactRead::Found { payload, .. }) = answered {
            let decoded = decode_sabi_blob_text(turn.read(&payload));
            if let Some(state) = self.sabi.pending_reads_mut(call) {
                match slot {
                    SabiOutputSlot::CostLedger => state.collected.cost_ledger_text = decoded,
                    SabiOutputSlot::CostSurvey => state.collected.cost_survey_text = decoded,
                    SabiOutputSlot::AttentionReport => state.collected.attention_report_json = decoded,
                }
            }
        }
        let next_read = self.sabi.pending_reads_mut(call).and_then(|state| {
            if state.remaining.is_empty() {
                None
            } else {
                Some(state.remaining.remove(0))
            }
        });
        if let Some((next_slot, digest)) = next_read {
            turn.to(path::<Journal>(()))
                .ask(&ReadArtifact { digest }, &ArtifactContext::OutputBlob { call, slot: next_slot })?;
            return Ok(());
        }
        let artifacts = self.sabi.take_pending_reads(call).map(|state| state.collected).unwrap_or_default();
        let Some(pending) = self.calls.remove(&call) else {
            return Ok(());
        };
        if let Some(build) = pending.build_seq() {
            self.sabi.cache_build_artifacts(build, artifacts.clone());
        }
        self.finish_call_with_artifacts(pending, &artifacts, turn)
    }

    fn begin_build_artifact_load(
        &mut self,
        call: u64,
        build: Seq,
        pending: PendingEnqueue,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        if let Some(cached) = self.sabi.cached_build_artifacts(build) {
            return self.finish_call_with_artifacts(pending, &cached, turn);
        }

        if let Some(step) = self.sabi.analyse_step(build) {
            self.calls.insert(call, pending);
            let req = ReadArtifact { digest: step.result.digest() };
            turn.to(path::<Journal>(())).ask(&req, &ArtifactContext::AnalyseResult { call })?;
            return Ok(());
        }

        self.calls.insert(call, pending);
        let req = ReadEntries { since: self.scan_cursor, limit: SCAN_PAGE_ENTRIES };
        turn.to(path::<Journal>(())).ask(&req, &Scanning::CatchupBuild { call })?;
        Ok(())
    }

    fn finish_call_with_artifacts(
        &mut self,
        pending: PendingEnqueue,
        artifacts: &BuildSabiArtifacts,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        match pending {
            PendingEnqueue::LoadingEnqueueArtifacts { held, mut request, parents, clean } => {
                if request.cost_ledger_text.is_none() {
                    request.cost_ledger_text.clone_from(&artifacts.cost_ledger_text);
                }
                if request.cost_survey_text.is_none() {
                    request.cost_survey_text.clone_from(&artifacts.cost_survey_text);
                }
                if request.attention_report_json.is_none() {
                    request.attention_report_json.clone_from(&artifacts.attention_report_json);
                }
                self.finish_enqueue_patch(held, request, parents, clean, turn)
            }
            PendingEnqueue::LoadingSteerArtifacts { held, request } => {
                let outcome = self.sabi.evaluate_build_steering(request.stage.as_str(), artifacts);
                let bytes = to_bytes(&outcome)?;
                let called = Called::output(turn, bytes);
                turn.answer(held, &called)?;
                Ok(())
            }
            PendingEnqueue::CheckingBranches { .. } | PendingEnqueue::ReadingCommit { .. } => Ok(()),
        }
    }

    fn finish_enqueue_patch(
        &mut self,
        held: Held<Called>,
        request: EnqueuePatch,
        parents: Vec<Ref<Commit>>,
        clean: bool,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let merge_status = if clean {
            MergeStatus::Clean
        } else {
            MergeStatus::Overlaps
        };

        let commit_sha = format!("{}", request.commit.digest());
        let evaluation = self.sabi.evaluate_enqueue(&request, &commit_sha);
        let (cost, attention, tracked_frames) = match evaluation {
            SabiEvaluation::Ready { cost, attention, tracked_frames } => (cost, attention, tracked_frames),
            SabiEvaluation::NeedsAttention { open_defects, open_hotspots, findings_card } => {
                let result = PatchEnqueued::NeedsAttention { open_defects, open_hotspots, findings_card };
                let bytes = to_bytes(&result)?;
                let called = Called::output(turn, bytes);
                turn.answer(held, &called)?;
                return Ok(());
            }
        };

        let patch_id = self.next_patch_id;
        self.next_patch_id = self.next_patch_id.saturating_add(1);

        // Graduate the build worker once its verified patch enters Ready to Review.
        self.workers
            .retain(|record| !record.origin.has_build(request.build) && !record.origin.has_branch(&request.branch));
        // Replace any older queued patch on the same branch so re-submissions update in place cleanly.
        for existing in &self.patches {
            if existing.patch.branch == request.branch {
                self.sabi.forget_patch(existing.patch.id);
            }
        }
        self.patches.retain(|existing| existing.patch.branch != request.branch);

        let open_hotspots = attention.open_hotspots;
        let discharged_count = attention.discharged_count;
        let patch = QueuedPatch {
            id: patch_id,
            stage: request.stage.clone(),
            title: request.title,
            summary: request.summary,
            branch: request.branch,
            files_touched: request.files_touched.clone(),
            merge_status,
            merge_error: Str::empty(),
            previewing: false,
            diff_lines: request.diff_lines,
            cost,
            attention,
        };
        self.sabi.register_patch_frames(patch_id, tracked_frames);
        self.sabi.register_patch_attention_report(patch_id, request.stage.clone(), request.attention_report_json);
        let patch_title = patch.title.clone();
        let patch_branch = patch.branch.clone();
        self.patches.push(PatchRecord {
            patch,
            crate_dir: request.crate_dir,
            commit: request.commit,
            parents,
            tree: request.tree,
            build: request.build,
            pin: request.pin,
        });
        agents::link_patch_to_agent(self, patch_id, &patch_title, &patch_branch, turn)?;
        self.sync_stage_bus(turn)?;

        let result = PatchEnqueued::Queued {
            patch_id,
            stage: request.stage,
            files_touched: request.files_touched,
            clean,
            open_hotspots,
            discharged_count,
        };
        let bytes = to_bytes(&result)?;
        let called = Called::output(turn, bytes);
        turn.answer(held, &called)?;
        Ok(())
    }

    fn pump_scan(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if self.scanning {
            self.pending_scan = true;
            return Ok(());
        }
        self.scanning = true;
        turn.to(path::<Journal>(()))
            .ask(&ReadEntries { since: self.scan_cursor, limit: SCAN_PAGE_ENTRIES }, &Scanning::Live)?;
        Ok(())
    }

    #[answer]
    fn profiles_listed(
        &mut self,
        (answered, _): (Answered<ProfileList>, ProfilesQuery),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        if let Answered::Yes(list) = answered {
            self.available_profiles = list.profiles.into_iter().map(|name| Str::copy_str(name.as_str())).collect();
            self.sync_stage_bus(turn)?;
        }
        Ok(())
    }

    #[answer]
    fn on_journal_head(
        &mut self,
        (answered, _): (Answered<HeadIs>, JournalHead),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Answered::Yes(HeadIs { head }) = answered else {
            self.fail_pending_journal_events("failed to read journal head", turn)?;
            return Ok(());
        };
        self.send_front_journal_append(head, turn)
    }

    #[answer]
    fn on_journal_appended(
        &mut self,
        (answered, _): (Answered<Appended>, JournalAppend),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        match answered {
            Answered::Yes(Appended::Committed { .. }) => {
                if let Some(PendingJournalEvent::AgentCreated { held: Some(held), output: Some(output), .. }) =
                    self.pending_events.pop_front()
                {
                    let bytes = to_bytes(output.as_ref())?;
                    let called = Called::output(turn, bytes);
                    turn.answer(held, &called)?;
                }
                self.journal_append_state = JournalAppendState::Idle;
                self.pump_journal_append(turn)
            }
            Answered::Yes(Appended::HeadMoved { actual }) => self.send_front_journal_append(actual, turn),
            _ => self.fail_pending_journal_events("journal refused event append", turn),
        }
    }

    /// Removes one worker card from `Workers` and cancels its ACP session when it is a background worker.
    pub fn cancel_worker(&mut self, id: u64, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Some(pos) = self.workers.iter().position(|record| record.id == id) else {
            return Ok(());
        };
        let removed = self.workers.remove(pos);
        if let Some(session) = removed.origin.background_session() {
            if !matches!(removed.job.phase, WorkerPhase::Done | WorkerPhase::Failed) {
                let cancelled = SessionCancelled { session, reason: Str::from_static("Cancelled from Bloomery Queue") };
                self.pending_events.push_back(PendingJournalEvent::SessionCancelled(cancelled));
                self.pump_journal_append(turn)?;
            }
        }
        self.sync_stage_bus(turn)
    }

    /// Updates Bloomery's active steering cadence and broadcasts it to [`StageBus`].
    pub fn set_steering_cadence(&mut self, cadence: SteeringCadence, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.sabi.set_steering_cadence(cadence);
        self.sync_stage_bus(turn)
    }

    /// Records a human Review verdict (👍 / 👎 / `TasteOnly` / Defer), nudges `TasteHead`, and appends to `Journal`.
    pub fn record_attention_verdict(
        &mut self,
        patch_id: u64,
        frame_id: &Str,
        fingerprint: &Str,
        verdict: AttentionVerdict,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        if let Some(record) = self.patches.iter_mut().find(|record| record.patch.id == patch_id) {
            if let Some(item) = record.patch.attention.items.iter_mut().find(|item| &item.frame_id == frame_id) {
                item.verdict = verdict;
            }
        }

        let now_seconds = turn.wall_time().secs();
        if let Some(recorded) = self.sabi.record_verdict(patch_id, frame_id, fingerprint, verdict, now_seconds) {
            self.pending_events.push_back(PendingJournalEvent::AttentionVerdict(recorded));
            self.pump_journal_append(turn)?;
        }

        self.sync_stage_bus(turn)
    }

    fn fail_pending_journal_events(&mut self, reason: &'static str, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.journal_append_state = JournalAppendState::Idle;
        while let Some(event) = self.pending_events.pop_front() {
            if let PendingJournalEvent::AgentCreated { held: Some(held), .. } = event {
                turn.answer(held, &Called::Refused(Str::from_static(reason)))?;
            }
        }
        Ok(())
    }

    pub fn pump_journal_append(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if self.journal_append_state != JournalAppendState::Idle || self.pending_events.is_empty() {
            return Ok(());
        }
        self.journal_append_state = JournalAppendState::ReadingHead;
        turn.to(path::<Journal>(())).ask(&GetHead, &JournalHead)?;
        Ok(())
    }

    fn send_front_journal_append(&mut self, expect_head: Seq, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Some(front) = self.pending_events.front() else {
            self.journal_append_state = JournalAppendState::Idle;
            return Ok(());
        };

        let mut batch = Batch::new();
        let staged = match front {
            PendingJournalEvent::AttentionVerdict(recorded) => batch.event(recorded, Cause::Seed),
            PendingJournalEvent::AgentCreated { event, .. } => batch.event(event.as_ref(), Cause::Seed),
            PendingJournalEvent::AgentRenamed(event) => batch.event(event, Cause::Seed),
            PendingJournalEvent::AgentRescoped(event) => batch.event(event, Cause::Seed),
            PendingJournalEvent::AgentPinned(event) => batch.event(event, Cause::Seed),
            PendingJournalEvent::AgentConfigChanged(event) => batch.event(event.as_ref(), Cause::Seed),
            PendingJournalEvent::AgentRosterChanged(event) => batch.event(event, Cause::Seed),
            PendingJournalEvent::AgentGenerationOpened(event) => batch.event(event.as_ref(), Cause::Seed),
            PendingJournalEvent::AgentPrompted(event) => batch.event(event.as_ref(), Cause::Seed),
            PendingJournalEvent::AgentPatchLinked(event) => batch.event(event, Cause::Seed),
            PendingJournalEvent::AgentPatchClosed(event) => batch.event(event, Cause::Seed),
            PendingJournalEvent::SessionCancelled(cancelled) => batch.event(cancelled, Cause::Seed),
        };
        if staged.is_err() {
            return self.drop_front_journal_event("failed to stage journal event", turn);
        }

        let Ok(encoded) = to_bytes(&batch) else {
            return self.drop_front_journal_event("failed to encode journal batch", turn);
        };
        let Ok(handle) = turn.put(encoded) else {
            return self.drop_front_journal_event("engine had no room for journal batch", turn);
        };

        self.journal_append_state = JournalAppendState::Appending;
        turn.to(path::<Journal>(())).ask(&Append { expect_head, batch: handle }, &JournalAppend)?;
        Ok(())
    }

    fn drop_front_journal_event(&mut self, reason: &'static str, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if let Some(PendingJournalEvent::AgentCreated { held: Some(held), .. }) = self.pending_events.pop_front() {
            turn.answer(held, &Called::Refused(Str::from_static(reason)))?;
        }
        self.journal_append_state = JournalAppendState::Idle;
        self.pump_journal_append(turn)
    }

    pub fn sync_stage_bus(&self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let sync = StageQueueSync {
            agents: agents::project_stage_agents(self),
            workers: self.workers.iter().map(|record| record.job.clone()).collect(),
            patches: self.patches.iter().map(|record| record.patch.clone()).collect(),
            steering_cadence: self.sabi.steering_cadence(),
            available_profiles: self.available_profiles.clone(),
            runtime_settings: self.runtime_settings,
        };
        turn.to(path::<StageBus>(())).send(&sync)?;
        Ok(())
    }

    /// Active-bar non-sticky LRU cap configured from Preferences (bounded to `1..=32`).
    #[must_use]
    pub fn active_lru_cap(&self) -> u32 {
        self.runtime_settings.active_lru_cap.clamp(1, 32)
    }

    pub fn alloc_agent_id(&mut self) -> u64 {
        let next = self.next_worker_id.max(self.agent_view.next_agent_id());
        self.next_worker_id = next.saturating_add(1);
        next
    }

    fn alloc_worker_id(&mut self) -> u64 {
        self.alloc_agent_id()
    }

    fn apply_entry_with_schemas(
        &mut self,
        entry: &Entry,
        schemas: &BTreeMap<KindId, SchemaNodes>,
    ) -> (bool, Option<KindId>) {
        let agent_outcome = self.agent_view.fold_entry_with_schemas(entry, schemas);
        let agent_missing = agent_outcome.needs_schema();
        let agent_changed = agent_outcome.into_handled().unwrap_or(false);
        let worker_outcome = entry
            .dispatch(schemas)
            .on(|event: AgentCreated| self.on_agent_created(entry, event))
            .on(|event: UserPrompted| self.on_user_prompted(entry, event))
            .on(|event: ToolWaveDispatched| self.on_tool_wave(entry, &event))
            .on(|event: ToolCallSettled| self.on_tool_settled(entry, &event))
            .on(|event: TurnCompleted| self.on_turn_completed(entry, &event))
            .on(|event: SessionFaulted| self.on_session_faulted(entry, &event))
            .on(|event: SessionCancelled| self.on_session_cancelled(&event))
            .on(|event: BuildRequested| self.on_build_requested(entry, &event))
            .on(|event: StepCompleted| self.on_step_completed(entry, &event))
            .on(|event: StepFailed| self.on_step_failed(entry, &event))
            .on(|event: BuildCompleted| self.on_build_completed(entry, &event))
            .on(|event: BuildFailed| self.on_build_failed(entry, &event))
            .on(|event: HeadMoved| self.on_head_moved(&event))
            .finish();
        let missing = agent_missing.or_else(|| worker_outcome.needs_schema());
        let worker_changed = worker_outcome.into_handled().unwrap_or(false);
        (agent_changed || worker_changed, missing)
    }

    fn on_agent_created(&mut self, entry: &Entry, created: AgentCreated) -> bool {
        self.next_worker_id = self.next_worker_id.max(created.agent_id.0.saturating_add(1));
        if created.initial_prompt.is_none() {
            return false;
        }
        if let Some(record) = self.workers.iter_mut().find(|w| w.origin.has_session(&created.session)) {
            record.started_at_millis = entry.recorded_at_millis;
            return false;
        }
        self.workers.push(WorkerRecord {
            id: created.agent_id.0,
            origin: WorkerOrigin::Agent {
                agent_id: created.agent_id,
                session: created.session,
                branch: created.branch.clone(),
            },
            started_at_millis: entry.recorded_at_millis,
            job: WorkerJob {
                id: created.agent_id.0,
                stage: created.scope.label(),
                intent: created.title,
                phase: WorkerPhase::Editing,
                detail: text!("Starting on {}", created.branch),
                recent_steps: vec![text!("Dispatched agent ({})", created.branch)],
                stream_preview: Str::from_static("Opening isolated ACP session"),
                elapsed_seconds: 0,
            },
        });
        true
    }

    fn on_user_prompted(&mut self, entry: &Entry, prompted: UserPrompted) -> bool {
        if is_agent_session(&prompted.session) {
            if let Some(record) = self.workers.iter_mut().find(|w| w.origin.has_session(&prompted.session)) {
                record.started_at_millis = entry.recorded_at_millis;
                record.job.phase = WorkerPhase::Editing;
                record.job.detail = Str::from_static("Running in isolated branch");
                record.job.stream_preview = Str::from_static("Analyzing task and workspace");
                record.job.elapsed_seconds = 0;
                return true;
            }
        }
        let intent = summarize_prompt(prompted.content.as_str());
        if let Some(record) = self.workers.iter_mut().find(|w| w.origin.has_session(&prompted.session)) {
            record.started_at_millis = entry.recorded_at_millis;
            record.job.intent = intent;
            record.job.phase = WorkerPhase::Editing;
            record.job.detail = Str::from_static("Reading workspace and planning edits");
            record.job.recent_steps.clear();
            record.job.stream_preview = Str::empty();
            record.job.elapsed_seconds = 0;
        } else {
            let id = self.alloc_worker_id();
            self.workers.push(WorkerRecord {
                id,
                origin: WorkerOrigin::Session(prompted.session),
                started_at_millis: entry.recorded_at_millis,
                job: WorkerJob {
                    id,
                    stage: Str::from_static("workspace"),
                    intent,
                    phase: WorkerPhase::Editing,
                    detail: Str::from_static("Reading workspace and planning edits"),
                    recent_steps: Vec::new(),
                    stream_preview: Str::empty(),
                    elapsed_seconds: 0,
                },
            });
        }
        true
    }

    fn on_tool_wave(&mut self, entry: &Entry, wave: &ToolWaveDispatched) -> bool {
        let Some(record) = self.workers.iter_mut().find(|w| w.origin.has_session(&wave.session)) else {
            return false;
        };
        for call in &wave.calls {
            push_step(&mut record.job.recent_steps, text!("Call {}", call.tool_name.as_str()));
            if call.tool_name.as_str() == "submit_patch" {
                record.job.phase = WorkerPhase::Compiling;
                record.job.detail = Str::from_static("Building & verifying patch via Sabi");
            }
        }
        record.job.elapsed_seconds = elapsed_seconds(record.started_at_millis, entry.recorded_at_millis);
        true
    }

    fn on_tool_settled(&mut self, entry: &Entry, settled: &ToolCallSettled) -> bool {
        let Some(record) = self.workers.iter_mut().find(|w| w.origin.has_session(&settled.session)) else {
            return false;
        };
        let tool = settled.tool_name.as_str();
        let target = tool_input_hint(&settled.input);
        let label = target.as_deref().map_or_else(|| Str::copy_str(tool), |hint| text!("{tool} {hint}"));
        if settled.is_error {
            push_step(&mut record.job.recent_steps, text!("✗ {label}"));
            record.job.detail = text!("Tool {label} returned an error");
            record.job.stream_preview = first_line_preview(settled.content.as_str());
        } else {
            push_step(&mut record.job.recent_steps, text!("✓ {label}"));
            record.job.detail = text!("Completed {label}");
            record.job.stream_preview = text!("✓ {label}");
            if tool == "submit_patch" {
                record.job.phase = WorkerPhase::Verifying;
            }
        }
        record.job.elapsed_seconds = elapsed_seconds(record.started_at_millis, entry.recorded_at_millis);
        true
    }

    fn on_turn_completed(&mut self, entry: &Entry, done: &TurnCompleted) -> bool {
        if let Some(record) =
            self.workers.iter_mut().find(|w| w.origin.has_session(&done.session) && w.origin.is_background())
        {
            if record.job.phase != WorkerPhase::Failed {
                record.job.phase = WorkerPhase::Done;
                record.job.detail = Str::from_static("Completed — click × to dismiss");
                push_step(&mut record.job.recent_steps, Str::from_static("Completed"));
            }
            if !done.assistant_text.as_str().trim().is_empty() {
                record.job.stream_preview = first_line_preview(done.assistant_text.as_str());
            }
            record.job.elapsed_seconds = elapsed_seconds(record.started_at_millis, entry.recorded_at_millis);
            return true;
        }
        let before = self.workers.len();
        self.workers.retain(|w| !w.origin.has_session(&done.session) || w.job.phase == WorkerPhase::Failed);
        self.workers.len() != before
    }

    fn on_session_faulted(&mut self, entry: &Entry, faulted: &SessionFaulted) -> bool {
        let Some(record) = self.workers.iter_mut().find(|w| w.origin.has_session(&faulted.session)) else {
            return false;
        };
        record.job.phase = WorkerPhase::Failed;
        record.job.detail = Str::from_static("Worker session faulted");
        record.job.stream_preview = first_line_preview(faulted.detail.as_str());
        record.job.elapsed_seconds = elapsed_seconds(record.started_at_millis, entry.recorded_at_millis);
        true
    }

    fn on_session_cancelled(&mut self, cancelled: &SessionCancelled) -> bool {
        let before = self.workers.len();
        self.workers.retain(|w| !w.origin.has_session(&cancelled.session));
        self.workers.len() != before
    }

    fn on_build_requested(&mut self, entry: &Entry, req: &BuildRequested) -> bool {
        self.sabi.record_build_target(entry.seq, req.target.clone());
        let stage = infer_stage_from_target(req.target.as_str());
        let target_idx = self
            .workers
            .iter()
            .position(|w| w.origin.is_background() && w.job.phase != WorkerPhase::Done)
            .or_else(|| self.workers.iter().position(|w| w.origin.is_session()));
        if let Some(record) = target_idx.and_then(|idx| self.workers.get_mut(idx)) {
            record.origin.attach_build(entry.seq);
            record.job.stage = stage;
            record.job.phase = WorkerPhase::Compiling;
            record.job.detail = text!("Compiling {} via Sabi", req.target);
            push_step(&mut record.job.recent_steps, text!("Build {} (#{})", req.target, entry.seq.value()));
            record.job.stream_preview = text!("Compiling {} (wasm32-unknown-unknown)", req.target);
            record.job.elapsed_seconds = elapsed_seconds(record.started_at_millis, entry.recorded_at_millis);
        } else {
            self.workers.retain(|w| {
                !(matches!(w.origin, WorkerOrigin::StandaloneBuild(_))
                    && w.job.stage == stage
                    && w.job.phase == WorkerPhase::Failed)
            });
            let id = self.alloc_worker_id();
            self.workers.push(WorkerRecord {
                id,
                origin: WorkerOrigin::StandaloneBuild(entry.seq),
                started_at_millis: entry.recorded_at_millis,
                job: WorkerJob {
                    id,
                    stage,
                    intent: text!("Build {}", req.target),
                    phase: WorkerPhase::Compiling,
                    detail: text!("Compiling {} via Sabi", req.target),
                    recent_steps: vec![text!("Queued build #{}", entry.seq.value())],
                    stream_preview: text!("Compiling {} (wasm32-unknown-unknown)", req.target),
                    elapsed_seconds: 0,
                },
            });
        }
        true
    }

    fn on_step_completed(&mut self, entry: &Entry, step: &StepCompleted) -> bool {
        if step.stage == BuildStage::Analyse {
            let output = BuildAnalyseStep { result: step.result, staged: step.staged.clone() };
            self.sabi.record_analyse_step(step.build, step.crate_name.as_str(), output);
        }
        let Some(record) = self.workers.iter_mut().find(|w| w.origin.has_build(step.build)) else {
            return false;
        };
        push_step(&mut record.job.recent_steps, text!("{:?} {}", step.stage, step.crate_name));
        record.job.stream_preview = text!("{:?} {} ({})", step.stage, step.crate_name, step.unit_name);
        record.job.elapsed_seconds = elapsed_seconds(record.started_at_millis, entry.recorded_at_millis);
        true
    }

    fn on_step_failed(&mut self, entry: &Entry, step: &StepFailed) -> bool {
        let Some(record) = self.workers.iter_mut().find(|w| w.origin.has_build(step.build)) else {
            return false;
        };
        record.job.stream_preview = first_line_preview(step.detail.as_str());
        record.job.elapsed_seconds = elapsed_seconds(record.started_at_millis, entry.recorded_at_millis);
        true
    }

    fn on_build_completed(&mut self, entry: &Entry, done: &BuildCompleted) -> bool {
        let Some(record) = self.workers.iter_mut().find(|w| w.origin.has_build(done.build)) else {
            return false;
        };
        record.job.phase = WorkerPhase::Verifying;
        record.job.detail = text!("Linked {} ({} ran, {} cached)", done.target, done.ran_steps, done.cached_steps);
        push_step(&mut record.job.recent_steps, text!("Linked {}", done.target));
        record.job.stream_preview = text!("Diffing {} against engine/main", done.target);
        record.job.elapsed_seconds = elapsed_seconds(record.started_at_millis, entry.recorded_at_millis);
        true
    }

    fn on_build_failed(&mut self, entry: &Entry, failed: &BuildFailed) -> bool {
        let Some(record) = self.workers.iter_mut().find(|w| w.origin.has_build(failed.build)) else {
            return false;
        };
        record.job.phase = WorkerPhase::Failed;
        record.job.detail = text!("{} failed: {}", failed.failed_crate, failed.detail);
        let snippet = if failed.diagnostics.is_empty() {
            failed.detail.as_str()
        } else {
            failed.diagnostics.as_str()
        };
        record.job.stream_preview = first_line_preview(snippet);
        record.job.elapsed_seconds = elapsed_seconds(record.started_at_millis, entry.recorded_at_millis);
        true
    }

    fn on_head_moved(&mut self, moved: &HeadMoved) -> bool {
        if moved.symbol != MAIN_SOURCE.symbol() {
            return false;
        }
        let Some(new_main) = moved.to.typed::<Commit>() else {
            return false;
        };
        self.recheck_patches_against_main(new_main)
    }

    fn recheck_patches_against_main(&mut self, main_commit: Ref<Commit>) -> bool {
        let mut changed = false;
        for record in &mut self.patches {
            let next = if record.commit == main_commit || record.parents.contains(&main_commit) {
                MergeStatus::Clean
            } else {
                MergeStatus::Overlaps
            };
            if record.patch.merge_status != next {
                record.patch.merge_status = next;
                changed = true;
            }
        }
        changed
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
        ]
    }

    fn worker(me: ActorRef<Self>) -> ProtocolRef<Tooling> {
        me.protocol()
    }
}

/// Pushes a step onto a bounded worker step list, keeping the latest [`MAX_RECENT_STEPS`] entries.
fn push_step(steps: &mut Vec<Str>, label: Str) {
    if steps.last().is_some_and(|last| last == &label) {
        return;
    }
    if steps.len() >= MAX_RECENT_STEPS {
        steps.remove(0);
    }
    steps.push(label);
}

/// Computes elapsed whole seconds between two journal timestamps.
fn elapsed_seconds(started_at_millis: u64, now_millis: u64) -> u32 {
    let delta_millis = now_millis.saturating_sub(started_at_millis);
    u32::try_from(delta_millis / 1000).unwrap_or(u32::MAX)
}

/// Infers a short stage tag from a compiled guest crate name (for example `aethereal-bloomery-pong` -> `pong`).
fn infer_stage_from_target(target: &str) -> Str {
    let stripped = target.strip_prefix("aethereal-bloomery-").unwrap_or(target);
    if stripped.is_empty() {
        Str::from_static("stage")
    } else {
        Str::copy_str(stripped)
    }
}

/// Extracts a concise single-line title from a user prompt for the active worker card.
fn summarize_prompt(prompt: &str) -> Str {
    let line = prompt.lines().find(|l| !l.trim().is_empty()).unwrap_or("Desk edit").trim();
    truncate_utf8(line, 64)
}

/// Extracts a concise single-line diagnostic/stream preview snippet.
fn first_line_preview(raw: &str) -> Str {
    let line = raw.lines().find(|l| !l.trim().is_empty()).unwrap_or("").trim();
    truncate_utf8(line, 96)
}

/// Truncates `text` to at most `max_bytes` on a UTF-8 boundary, appending an ellipsis when trimmed.
#[must_use]
pub fn truncate_utf8(raw: &str, max_bytes: usize) -> Str {
    if raw.len() <= max_bytes {
        return Str::copy_str(raw);
    }
    let mut cut = max_bytes.saturating_sub(3);
    while cut > 0 && !raw.is_char_boundary(cut) {
        cut -= 1;
    }
    text!("{}...", &raw[..cut])
}

fn needs_build_sabi_artifacts(request: &EnqueuePatch) -> bool {
    request.cost_ledger_text.is_none() || request.cost_survey_text.is_none() || request.attention_report_json.is_none()
}

/// Extracts a concise target hint (`path`, `query`, `branch`, `crate_dir`, `target`, or `name`) from settled tool
/// arguments so live agent step lists and previews show what each tool acted on (works even on truncated previews).
fn tool_input_hint(input: &ToolCallInput) -> Option<String> {
    let raw = match input {
        ToolCallInput::Recorded(json) => json.as_str(),
        ToolCallInput::Truncated { preview, .. } => preview.as_str(),
        ToolCallInput::Omitted => return None,
    };
    for key in ["path", "query", "crate_dir", "branch", "target", "name"] {
        let Some(val) = extract_json_string_field(raw, key) else {
            continue;
        };
        let trimmed = val.trim();
        if trimmed.is_empty() {
            continue;
        }
        let compact = if key == "path" || key == "crate_dir" {
            trimmed.rsplit_once('/').map_or(trimmed, |(_, tail)| tail)
        } else {
            trimmed
        };
        let mut out = String::new();
        for ch in compact.chars().take(40) {
            out.push(ch);
        }
        if compact.chars().count() > 40 {
            out.push('…');
        }
        return Some(out);
    }
    None
}

fn extract_json_string_field<'a>(raw: &'a str, key: &str) -> Option<&'a str> {
    let needle = format!("\"{key}\"");
    let after_key = raw.find(&needle).map(|pos| &raw[pos + needle.len()..])?;
    let after_colon = after_key.trim_start().strip_prefix(':')?.trim_start();
    let rest = after_colon.strip_prefix('"')?;
    let mut escaped = false;
    for (idx, ch) in rest.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        if ch == '\\' {
            escaped = true;
            continue;
        }
        if ch == '"' {
            return Some(&rest[..idx]);
        }
    }
    None
}

fn extract_runtime_fault(entry: &Entry, schemas: &BTreeMap<KindId, SchemaNodes>) -> DispatchOutcome<StageRuntimeFault> {
    entry
        .dispatch(schemas)
        .on(|fault: ReactorFault| {
            let detail = if fault.detail.is_empty() {
                text!("{:?}", fault.reason)
            } else {
                fault.detail
            };
            StageRuntimeFault { seq: entry.seq.value(), source: text!("reactor {}", fault.reactor), detail }
        })
        .on(|fault: ViewFault| {
            let detail = if fault.detail.is_empty() {
                text!("{:?}", fault.reason)
            } else {
                fault.detail
            };
            StageRuntimeFault { seq: entry.seq.value(), source: text!("view {}", fault.view), detail }
        })
        .finish()
}
