//! Host [`SwarmDirector`] actor coordinating multi-stage [`SwarmGraph`] runs over Bloomery's `Journal`,
//! role-fenced `AcpSessions`, and `Tools` (Bloomery ADR-0006, ADR-0070).
//!
//! `SwarmDirector` folds all 14 `bloomery.swarm.*` journal events through `aethereal_bloomery_swarm::advance`,
//! registers and serves the six role-fenced Swarm MCP tools (`swarm_read_board`, `swarm_post_board`,
//! `swarm_submit_artifact`, `swarm_submit_verdict`, `swarm_propose_suggestion`, `swarm_publish_report`), executes
//! returned [`SwarmEffect`]s while enforcing per-slot [`InfoFence`] allowlists via `PermissionPolicy::OfferedToolsOnly`,
//! and exposes typed control requests ready for Phase 2 Desk UI.

mod effects;
pub mod federation;
pub mod fences;
pub mod images;
mod journal;
pub mod runner;
mod stage;
#[cfg(test)]
mod tests;
mod tools;

pub use federation::{
    FederatedArtifactRecord, FederatedArtifactStatus, PinnedBranchLinkRecord, mount_fulfilled_artifact_link,
    mount_pinned_links_in_tree, pinned_mount_to_branch_link,
};
pub use fences::{
    build_slot_system_prompt, build_swarm_session_opened, expected_session_tool_names, session_stage_for_fence,
    slot_session_configs, swarm_slot_session_id, swarm_worker_branch,
};

use aethereal_actor::{Answered, Beginning, Ending, Fault, Held, Level, Reply, Turn, actor, path};
use aethereal_bloomery_acp::{AcpSessions, HibernateSession, RemoteEndpointTarget, SessionStage};
use aethereal_bloomery_journal::{
    Advanced, Append, Appended, ArtifactRead, Batch, Blob, Cause, EntriesRead, Entry, GetHead, HeadIs, HeadMoved,
    HeadRef, Journal, Listen, ProjectId, Ref, SchemaRead, Seq, StageId as WorkspaceStageId, SwarmRunId, Symbol,
};
use aethereal_bloomery_llm::{AgentProfileName, SessionCancelled, SessionId, UserPrompted};
use aethereal_bloomery_programs::{
    ReadArtifactImage, SwarmPostBoard, SwarmProposeSuggestion, SwarmPublishReport, SwarmReadBoard,
    SwarmRequestArtifact, SwarmSubmitArtifact, SwarmSubmitVerdict,
};
use aethereal_bloomery_stage::{DomainReviewCard, StageBus, StageSwarmAction, SubscribeSwarmBridge};
use aethereal_bloomery_swarm::{
    ArtifactRequestId, InfoFence, NodeId, PauseReason, RunStatus, SlotConfig, StageId, SuggestionCategory,
    SuggestionId, SuggestionResolution, SwarmArtifactRequested, SwarmBlueprint, SwarmBoardPosted, SwarmEffect,
    SwarmGraph, SwarmGraphMutated, SwarmGraphOp, SwarmHeadAdvanced, SwarmNodeTransitioned, SwarmRunCompleted,
    SwarmRunPaused, SwarmRunResumed, SwarmRunStarted, SwarmSlotKey, SwarmState, SwarmSuggestionProposed,
    SwarmSuggestionResolved, SwarmTasteForkAnswered, SwarmTasteForkRaised, SwarmVerdictRecorded, TasteForkId, Verdict,
};
use aethereal_bloomery_tree::{Commit, Tree};
use aethereal_bloomery_views::{MAIN_SOURCE, OwnedBranch, Release};
use aethereal_data::{Bound, Digest, Ephemeral, KindId, Plain, SchemaNodes, Str, text, to_bytes};
use aethereal_substrate::{Bootstrap, Bootstrapping, Host, Unbuilt};
use aethereal_tools::{Call, Called, Offer, Offered, ToolSheet, Tools, Withdraw};
use core::mem;
use std::collections::{BTreeMap, BTreeSet, VecDeque};

/// Maximum input payload bytes accepted for Swarm MCP tool calls.
const INPUT_BYTES: usize = 1 << 20;

/// Maximum journal entries scanned per page while following swarm events.
const SCAN_PAGE_ENTRIES: u32 = 64;

/// Default ACP agent profile name used when a slot transport omits or carries an invalid local profile.
const DEFAULT_ACP_PROFILE: &str = "agy";

/// Maximum recent tool activity lines retained per swarm slot for live Node Inspector updates.
pub const MAX_RECENT_SLOT_ACTIVITY: usize = 8;

/// Ephemeral per-slot live ACP tool activity and output excerpt projected onto `StageSwarmNode`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SlotLiveActivity {
    /// Total settled tool calls observed for this slot.
    pub tool_calls_count: u32,
    /// Currently executing tool name when a wave is in flight.
    pub active_tool: Str,
    /// Most recent concise tool settlement or fault lines (bounded to [`MAX_RECENT_SLOT_ACTIVITY`]).
    pub recent_activity: Vec<Str>,
    /// Bounded excerpt of the slot's latest assistant output or fault detail.
    pub last_output_excerpt: Str,
}

/// Configuration for [`SwarmDirector`].
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.swarm_director.config")]
pub struct SwarmDirectorConfig {
    /// Fallback local ACP agent profile name (defaults to `"agy"`).
    pub default_profile: Str,
}

impl Default for SwarmDirectorConfig {
    fn default() -> Self {
        Self { default_profile: Str::from_static(DEFAULT_ACP_PROFILE) }
    }
}

/// Control request: validate and launch a new isolated project swarm run.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.swarm_director.start_run")]
pub struct StartSwarmRun {
    /// Unique swarm run identifier.
    pub run_id: SwarmRunId,
    /// Owning workspace stage.
    pub stage: WorkspaceStageId,
    /// Human-readable run goal.
    pub goal: Str,
    /// Initial swarm topology graph (validated before appending).
    pub graph: SwarmGraph,
}

/// Control request: apply a live topology mutation to an existing swarm run.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.swarm_director.mutate_graph")]
pub struct MutateSwarmGraph {
    /// Target run identifier.
    pub run_id: SwarmRunId,
    /// Atomic graph mutation operations.
    pub ops: Vec<SwarmGraphOp>,
    /// When true, actively running affected workers receive `CancelSlot` before the mutation applies.
    pub interrupt: bool,
}

/// Control request: promote or dismiss a background `Watcher` suggestion row.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.swarm_director.resolve_suggestion")]
pub struct ResolveSwarmSuggestion {
    /// Target run identifier.
    pub run_id: SwarmRunId,
    /// Suggestion identifier being resolved.
    pub suggestion_id: SuggestionId,
    /// Owner decision (`Promoted` or `Dismissed`).
    pub action: SuggestionResolution,
    /// Optional target worker node receiving the promoted task.
    pub target_worker: Option<NodeId>,
}

/// Control request: answer a waiting `TasteFork` checkpoint.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.swarm_director.answer_taste_fork")]
pub struct AnswerSwarmTasteFork {
    /// Target run identifier.
    pub run_id: SwarmRunId,
    /// Waiting fork identifier.
    pub fork_id: TasteForkId,
    /// Owner choice label or freeform steering note.
    pub choice: Str,
    /// When true, advances past the gate; when false, routes back for rework with `choice`.
    pub approve_advance: bool,
}

/// Control request: pause an active swarm run and hibernate active ACP slots via `HibernateSession`.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.swarm_director.pause_run")]
pub struct PauseSwarmRun {
    /// Target run identifier.
    pub run_id: SwarmRunId,
    /// Pause reason recorded on the durable `SwarmRunPaused` event.
    pub reason: PauseReason,
}

/// Control request: resume a paused swarm run.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.swarm_director.resume_run")]
pub struct ResumeSwarmRun {
    /// Target run identifier.
    pub run_id: SwarmRunId,
}

/// Control request: stop a swarm run permanently and cancel its active ACP sessions.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.swarm_director.stop_run")]
pub struct StopSwarmRun {
    /// Target run identifier.
    pub run_id: SwarmRunId,
    /// Final completion summary.
    pub summary: Str,
}

/// Control request: launch an isolated fulfillment swarm inside the target project for a pending federated request.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.swarm_director.launch_fulfillment_swarm")]
pub struct LaunchFulfillmentSwarm {
    pub request_id: ArtifactRequestId,
    pub blueprint: SwarmBlueprint,
}

/// Control request: fulfill a federated cross-project artifact request with an immutable BLAKE3 digest.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.swarm_director.fulfill_artifact_request")]
pub struct FulfillSwarmArtifactRequest {
    pub request_id: ArtifactRequestId,
    pub digest: Digest,
    pub source_head: Option<HeadRef>,
}

/// Control request: decline a federated cross-project artifact request with a human-readable reason.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.swarm_director.decline_artifact_request")]
pub struct DeclineSwarmArtifactRequest {
    pub request_id: ArtifactRequestId,
    pub reason: Str,
}

/// Reply returned by every [`SwarmDirector`] control request once committed or rejected.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.swarm_director.command_ack")]
pub enum SwarmCommandAck {
    /// The command's durable journal event committed cleanly.
    Accepted {
        /// Target run identifier.
        run_id: SwarmRunId,
    },
    /// The command failed validation or journal append failed.
    Refused {
        /// Human-readable refusal reason.
        reason: Str,
    },
}

/// Read-only query returning [`SwarmDirectorSnapshot`] of runs, slot bindings, and host effect receipts.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.swarm_director.query")]
pub struct QuerySwarmDirector;

/// Active ACP session binding tracked for one swarm graph node.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.swarm_director.slot_binding")]
pub struct SwarmSlotBinding {
    /// Owning swarm run identifier.
    pub run_id: SwarmRunId,
    /// Target node identifier.
    pub node_id: NodeId,
    /// Deterministic ACP session identifier bound to this slot.
    pub session: SessionId,
    /// Enforced tool fence for this slot.
    pub fence: InfoFence,
    /// Isolated feature branch assigned to `Worker` slots, if any.
    pub branch: Option<HeadRef>,
    /// Remote Streamable HTTP/WebSocket ACP endpoint URL when running remotely, `None` for local stdio profiles.
    pub remote_endpoint: Option<Str>,
}

/// Owner notification emitted by `SwarmEffect::NotifyOwner` or slot fault events.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.swarm_director.notification")]
pub struct SwarmNotification {
    /// Originating run identifier.
    pub run_id: SwarmRunId,
    /// Originating workspace stage.
    pub stage: WorkspaceStageId,
    /// Short notification title.
    pub title: Str,
    /// Detailed explanation or checkpoint prompt.
    pub detail: Str,
}

/// Verified stage output queued via `SwarmEffect::EnqueuePatch`.
#[derive(Debug, Clone, PartialEq, Plain)]
#[kind(name = "bloomery.swarm_director.queued_patch")]
pub struct SwarmQueuedPatch {
    /// Originating run identifier.
    pub run_id: SwarmRunId,
    /// Originating workspace stage.
    pub stage: WorkspaceStageId,
    /// Passing stage identifier.
    pub stage_id: StageId,
    /// Isolated worker branch containing verified changes, if any.
    pub branch: Option<HeadRef>,
    /// Concise review summary.
    pub summary: Str,
    /// Optional visual/metric/critique Domain Review Card assembled for `Atelier` / `Crystallize` runs.
    pub review_card: Option<DomainReviewCard>,
}

/// Outbound federated cross-project artifact request emitted via `SwarmEffect::EmitArtifactRequest`.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.swarm_director.outbound_artifact_request")]
pub struct SwarmOutboundArtifactRequest {
    /// Requesting run identifier.
    pub run_id: SwarmRunId,
    /// Requesting workspace stage.
    pub source_stage: WorkspaceStageId,
    /// Unique federated request identifier.
    pub request_id: ArtifactRequestId,
    /// Target isolated project identifier (never mutated directly).
    pub target_project: ProjectId,
    /// Specification and oracle bounds.
    pub specification: Str,
}

/// Compact summary of one folded swarm run inside [`SwarmDirectorSnapshot`].
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.swarm_director.run_view_state")]
pub struct SwarmRunViewState {
    /// Run identifier.
    pub run_id: SwarmRunId,
    /// Owning workspace stage.
    pub stage: WorkspaceStageId,
    /// Run goal.
    pub goal: Str,
    /// Current version of the live graph.
    pub graph_version: u32,
    /// Lifecycle status.
    pub status: RunStatus,
    /// Total turns dispatched.
    pub total_turns: u32,
    /// Total Swarm Board posts recorded.
    pub board_count: u32,
    /// Open background `Watcher` suggestions.
    pub open_suggestions: u32,
    /// Dismissed background `Watcher` suggestions.
    pub dismissed_suggestions: u32,
    /// Waiting `TasteFork` decisions.
    pub waiting_taste_forks: u32,
    /// Queued turn-boundary live graph mutations.
    pub pending_mutations: u32,
}

/// Complete read-only snapshot answered to [`QuerySwarmDirector`].
#[derive(Debug, Clone, Default, PartialEq, Plain)]
#[kind(name = "bloomery.swarm_director.snapshot")]
pub struct SwarmDirectorSnapshot {
    /// Folded swarm run summaries.
    pub runs: Vec<SwarmRunViewState>,
    /// Active ACP slot session bindings.
    pub slots: Vec<SwarmSlotBinding>,
    /// Sessions for which `HibernateSession` was sent to `AcpSessions`.
    pub hibernated_sessions: Vec<SessionId>,
    /// Sessions for which `SessionCancelled` was appended.
    pub cancelled_sessions: Vec<SessionId>,
    /// Recorded owner notifications.
    pub notifications: Vec<SwarmNotification>,
    /// Stage outputs recorded via `SwarmEffect::EnqueuePatch`.
    pub queued_patches: Vec<SwarmQueuedPatch>,
    /// Outbound federated artifact requests emitted via `SwarmEffect::EmitArtifactRequest`.
    pub outbound_artifact_requests: Vec<SwarmOutboundArtifactRequest>,
    /// Durable federated cross-project artifact requests (inbound + outbound status across projects).
    pub federated_requests: Vec<FederatedArtifactRecord>,
    /// Read-only pinned cross-project `BranchLink`s recorded for fulfilled federated requests.
    pub pinned_branch_links: Vec<PinnedBranchLinkRecord>,
}

/// Ask context for offering the six Swarm MCP tools to `Tools`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.swarm_director.offering_tools")]
pub struct OfferingTools;

/// Ask context for reading the journal head (startup catch-up boundary or CAS append).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.swarm_director.head_query")]
pub enum HeadQuery {
    Startup,
    Append,
}

/// Ask context for paginated journal reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.swarm_director.scanning_journal")]
pub struct ScanningJournal;

/// Ask context for committing a queued journal batch.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.swarm_director.append_commit")]
pub struct AppendCommit;

/// Ask context for fetching a prior-layout journal schema.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.swarm_director.reading_schema")]
pub struct ReadingSwarmSchema {
    kind_id: KindId,
}

/// Ask context for reading `RELEASE_HEAD` or `MAIN_SOURCE` artifacts from `Journal`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.swarm_director.artifact_read")]
pub enum ArtifactReadContext {
    Release(Ref<Release>),
    MainCommit(Ref<Commit>),
    ImageTool { read_id: u64, digest: Digest },
}

/// Replay boundary separating historical journal entries from live effect execution.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.swarm_director.startup_phase")]
enum StartupPhase {
    ReadingHead,
    CatchingUp { startup: Seq },
    Live { startup: Seq },
}

/// Paginated journal scan state.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.swarm_director.scan_state")]
enum ScanState {
    Idle,
    Reading,
    Pending,
}

/// Serialized CAS journal append pipeline state.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.swarm_director.append_state")]
enum AppendState {
    Idle,
    ReadingHead,
    Appending,
}

/// Resolution state of the active genesis `Release` programs bundle.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.swarm_director.release_state")]
enum ReleaseState {
    Unseen,
    Reading(Ref<Release>),
    Ready(Ref<Blob>),
}

/// Resolution state of `engine/main`'s commit and Merkle tree.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.swarm_director.main_source_state")]
enum MainSourceState {
    Unseen,
    Reading(Ref<Commit>),
    Ready { commit: Ref<Commit>, tree: Ref<Tree> },
}

/// Deferred effect queued while `Release` or `MAIN_SOURCE` artifact reads are in flight.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.swarm_director.pending_effect")]
struct PendingEffect {
    run_id: SwarmRunId,
    effect: SwarmEffect,
}

/// Payload for staging an isolated worker branch head and role-fenced `SessionOpened` batch.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.swarm_director.spawn_slot_batch")]
struct SpawnSlotBatch {
    workspace_stage: WorkspaceStageId,
    branch: Option<(Symbol, Ref<Commit>)>,
    session: SessionId,
    profile: AgentProfileName,
    slot: SlotConfig,
    system_prompt: Str,
    branch_label: Option<Str>,
}

/// One durable journal event queued by [`SwarmDirector`].
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.swarm_director.pending_event")]
enum PendingEvent {
    RunStarted(Box<SwarmRunStarted>),
    GraphMutated(SwarmGraphMutated),
    NodeTransitioned(SwarmNodeTransitioned),
    BoardPosted(SwarmBoardPosted),
    VerdictRecorded(SwarmVerdictRecorded),
    SuggestionProposed(SwarmSuggestionProposed),
    SuggestionResolved(SwarmSuggestionResolved),
    TasteForkRaised(SwarmTasteForkRaised),
    TasteForkAnswered(SwarmTasteForkAnswered),
    ArtifactRequested(SwarmArtifactRequested),
    RunPaused(SwarmRunPaused),
    RunResumed(SwarmRunResumed),
    RunCompleted(SwarmRunCompleted),
    HeadAdvanced(SwarmHeadAdvanced),
    SpawnSlot(Box<SpawnSlotBatch>),
    UserPrompted(UserPrompted),
    SessionCancelled(SessionCancelled),
}

/// Reply waiting on a queued journal append batch.
#[derive(Debug, Bound)]
#[kind(name = "bloomery.swarm_director.append_ack")]
enum AppendAck {
    None,
    Command { held: Held<SwarmCommandAck>, run_id: SwarmRunId },
    ToolCall { held: Held<Called>, output_bytes: Vec<u8> },
}

/// Atomic batch queued for serialized CAS append into `Journal`.
#[derive(Debug, Bound)]
#[kind(name = "bloomery.swarm_director.pending_append")]
struct PendingAppend {
    events: Vec<PendingEvent>,
    ack: AppendAck,
}

/// Committed append ack waiting for `SwarmDirector`'s journal scan to fold through `commit_head` so callers enjoy
/// read-your-own-writes consistency.
#[derive(Debug, Bound)]
#[kind(name = "bloomery.swarm_director.waiting_ack")]
struct WaitingAck {
    commit_head: Seq,
    ack: AppendAck,
}

/// Pending `read_artifact_image` MCP tool call waiting on `Journal::ReadArtifact`.
#[derive(Debug, Bound)]
#[kind(name = "bloomery.swarm_director.pending_image_read")]
struct PendingImageRead {
    pub held: Held<Called>,
    pub digest: Digest,
}

/// Host actor executing Bloomery's multi-stage swarm graphs over `Journal`, `AcpSessions`, and `Tools`.
#[derive(Bound)]
#[kind(name = "bloomery.swarm_director")]
pub struct SwarmDirector {
    config: SwarmDirectorConfig,
    startup_phase: StartupPhase,
    scan_cursor: Seq,
    scan_state: ScanState,
    append_state: AppendState,
    pending_appends: VecDeque<PendingAppend>,
    waiting_acks: Vec<WaitingAck>,
    release_state: ReleaseState,
    main_source_state: MainSourceState,
    deferred_effects: Vec<PendingEffect>,
    offered_tools: Vec<Withdraw>,
    runs: Ephemeral<BTreeMap<SwarmRunId, SwarmState>>,
    run_titles: BTreeMap<SwarmRunId, Str>,
    archived_runs: BTreeSet<SwarmRunId>,
    next_run_seq: u32,
    next_board_seq: BTreeMap<SwarmRunId, u64>,
    next_suggestion_seq: BTreeMap<SwarmRunId, u64>,
    next_request_seq: BTreeMap<SwarmRunId, u64>,
    pending_panel_verdicts: Ephemeral<BTreeMap<SwarmSlotKey, Vec<Verdict>>>,
    slot_sessions: Ephemeral<BTreeMap<SwarmSlotKey, SwarmSlotBinding>>,
    slot_activity: Ephemeral<BTreeMap<SwarmSlotKey, SlotLiveActivity>>,
    session_to_slot: BTreeMap<SessionId, SwarmSlotKey>,
    bound_session_stages: BTreeMap<SessionId, SessionStage>,
    bound_session_remotes: BTreeMap<SessionId, RemoteEndpointTarget>,
    hibernated_sessions: Vec<SessionId>,
    cancelled_sessions: Vec<SessionId>,
    notifications: Vec<SwarmNotification>,
    queued_patches: Vec<SwarmQueuedPatch>,
    outbound_artifact_requests: Vec<SwarmOutboundArtifactRequest>,
    federated_requests: BTreeMap<ArtifactRequestId, FederatedArtifactRecord>,
    fulfillment_run_to_request: BTreeMap<SwarmRunId, ArtifactRequestId>,
    pinned_branch_links: Vec<PinnedBranchLinkRecord>,
    pending_image_reads: Ephemeral<BTreeMap<u64, PendingImageRead>>,
    next_image_read_id: u64,
    session_captured_digests: BTreeMap<SessionId, Vec<Digest>>,
    schemas: Ephemeral<BTreeMap<KindId, SchemaNodes>>,
    pending_schema_entries: Ephemeral<BTreeMap<KindId, Vec<(Entry, bool)>>>,
}

impl SwarmDirector {
    /// Returns the six role-fenced Swarm MCP [`ToolSheet`]s registered with `Tools`.
    #[must_use]
    pub fn tool_sheets() -> Vec<ToolSheet> {
        vec![
            ToolSheet::json_spec::<SwarmReadBoard>(),
            ToolSheet::json_spec::<SwarmPostBoard>(),
            ToolSheet::json_spec::<SwarmSubmitArtifact>(),
            ToolSheet::json_spec::<SwarmSubmitVerdict>(),
            ToolSheet::json_spec::<SwarmProposeSuggestion>(),
            ToolSheet::json_spec::<SwarmPublishReport>(),
            ToolSheet::json_spec::<SwarmRequestArtifact>(),
            ToolSheet::json_spec::<ReadArtifactImage>(),
        ]
    }

    /// Sends `HibernateSession` for every ACP slot session bound to `run_id` so zero child processes survive stop.
    fn hibernate_run_slot_sessions(&mut self, run_id: SwarmRunId, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let sessions: Vec<SessionId> = self
            .slot_sessions
            .values()
            .filter(|binding| binding.run_id == run_id)
            .map(|binding| binding.session.clone())
            .collect();
        for session in sessions {
            if !self.hibernated_sessions.contains(&session) {
                self.hibernated_sessions.push(session.clone());
            }
            turn.to(path::<AcpSessions>(())).send(&HibernateSession { session })?;
        }
        Ok(())
    }

    /// Sends `HibernateSession` once per replayed slot belonging to a historical `Completed`, `Paused`, or `Failed`
    /// run after startup journal replay settles, ensuring zero idle child ACP processes survive restart.
    fn reap_inactive_replayed_slots(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let inactive_runs: BTreeSet<SwarmRunId> = self
            .runs
            .iter()
            .filter(|(_, state)| matches!(state.status, RunStatus::Completed | RunStatus::Paused(_)))
            .map(|(run_id, _)| *run_id)
            .collect();
        if inactive_runs.is_empty() {
            return Ok(());
        }
        let sessions: Vec<SessionId> = self
            .slot_sessions
            .values()
            .filter(|binding| inactive_runs.contains(&binding.run_id))
            .map(|binding| binding.session.clone())
            .collect();
        for session in sessions {
            if !self.hibernated_sessions.contains(&session) {
                self.hibernated_sessions.push(session.clone());
                turn.to(path::<AcpSessions>(())).send(&HibernateSession { session })?;
            }
        }
        Ok(())
    }

    fn alloc_board_seq(&mut self, run_id: SwarmRunId) -> u64 {
        let entry = self.next_board_seq.entry(run_id).or_insert(1);
        let assigned = *entry;
        *entry = entry.saturating_add(1);
        assigned
    }

    fn alloc_image_read_id(&mut self) -> u64 {
        let id = self.next_image_read_id;
        self.next_image_read_id = self.next_image_read_id.saturating_add(1);
        id
    }

    fn take_session_captured_digests(&mut self, session: &SessionId) -> Vec<Digest> {
        self.session_captured_digests.remove(session).unwrap_or_default()
    }

    fn alloc_suggestion_id(&mut self, run_id: SwarmRunId) -> SuggestionId {
        let entry = self.next_suggestion_seq.entry(run_id).or_insert(1);
        let assigned = *entry;
        *entry = entry.saturating_add(1);
        SuggestionId::new(run_id, assigned)
    }

    pub fn alloc_request_id(&mut self, run_id: SwarmRunId) -> ArtifactRequestId {
        let entry = self.next_request_seq.entry(run_id).or_insert(1);
        let assigned = *entry;
        *entry = entry.saturating_add(1);
        ArtifactRequestId::new(run_id, assigned)
    }

    fn find_pending_suggestion_id(
        &self,
        run_id: SwarmRunId,
        category: SuggestionCategory,
        normalized_key: &str,
    ) -> Option<SuggestionId> {
        for batch in &self.pending_appends {
            for event in &batch.events {
                if let PendingEvent::SuggestionProposed(proposed) = event {
                    let same_run = proposed.run_id == run_id;
                    let same_category = proposed.category == category;
                    let same_key = proposed.dedupe_key.as_str().trim().to_ascii_lowercase() == normalized_key;
                    if same_run && same_category && same_key {
                        return Some(proposed.suggestion_id);
                    }
                }
            }
        }
        None
    }

    fn enqueue_append(&mut self, pending: PendingAppend, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.pending_appends.push_back(pending);
        self.pump_append(turn)
    }

    fn pump_append(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let is_idle = self.append_state == AppendState::Idle;
        if !is_idle || self.pending_appends.is_empty() {
            return Ok(());
        }
        self.append_state = AppendState::ReadingHead;
        turn.to(path::<Journal>(())).ask(&GetHead, &HeadQuery::Append)?;
        Ok(())
    }

    fn send_front_append(&mut self, expect_head: Seq, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Some(front) = self.pending_appends.front() else {
            self.append_state = AppendState::Idle;
            return Ok(());
        };

        let mut batch = Batch::new();
        for event in &front.events {
            if let Err(reason) = stage_pending_event(&mut batch, event, self.release_state, self.main_source_state) {
                return self.drop_front_append(reason, turn);
            }
        }

        let Ok(encoded) = to_bytes(&batch) else {
            return self.drop_front_append(Str::from_static("failed to encode swarm journal batch"), turn);
        };
        let Ok(handle) = turn.put(encoded) else {
            return self.drop_front_append(Str::from_static("engine had no room for swarm journal batch"), turn);
        };

        self.append_state = AppendState::Appending;
        turn.to(path::<Journal>(())).ask(&Append { expect_head, batch: handle }, &AppendCommit)?;
        Ok(())
    }

    fn drop_front_append(&mut self, reason: Str, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if let Some(front) = self.pending_appends.pop_front() {
            answer_failed_ack(front.ack, reason, turn)?;
        }
        self.append_state = AppendState::Idle;
        self.pump_append(turn)
    }

    fn fail_all_pending_appends(&mut self, reason: &'static str, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.append_state = AppendState::Idle;
        while let Some(front) = self.pending_appends.pop_front() {
            answer_failed_ack(front.ack, Str::from_static(reason), turn)?;
        }
        Ok(())
    }

    fn snapshot(&self) -> SwarmDirectorSnapshot {
        let runs = self
            .runs
            .values()
            .map(|state| SwarmRunViewState {
                run_id: state.run_id,
                stage: state.stage,
                goal: state.goal.clone(),
                graph_version: state.graph.version,
                status: state.status.clone(),
                total_turns: state.total_turns,
                board_count: u32::try_from(state.board.len()).unwrap_or(u32::MAX),
                open_suggestions: u32::try_from(state.open_suggestion_count()).unwrap_or(u32::MAX),
                dismissed_suggestions: u32::try_from(state.dismissed_suggestion_count()).unwrap_or(u32::MAX),
                waiting_taste_forks: u32::try_from(state.active_forks.len()).unwrap_or(u32::MAX),
                pending_mutations: u32::try_from(state.pending_mutations.len()).unwrap_or(u32::MAX),
            })
            .collect();

        SwarmDirectorSnapshot {
            runs,
            slots: self.slot_sessions.values().cloned().collect(),
            hibernated_sessions: self.hibernated_sessions.clone(),
            cancelled_sessions: self.cancelled_sessions.clone(),
            notifications: self.notifications.clone(),
            queued_patches: self.queued_patches.clone(),
            outbound_artifact_requests: self.outbound_artifact_requests.clone(),
            federated_requests: self.federated_requests.values().cloned().collect(),
            pinned_branch_links: self.pinned_branch_links.clone(),
        }
    }
}

fn stage_pending_event(
    batch: &mut Batch,
    event: &PendingEvent,
    release_state: ReleaseState,
    main_source_state: MainSourceState,
) -> Result<(), Str> {
    let staged = match event {
        PendingEvent::RunStarted(started) => batch.event(started.as_ref(), Cause::Seed),
        PendingEvent::GraphMutated(mutated) => batch.event(mutated, Cause::Seed),
        PendingEvent::NodeTransitioned(transitioned) => batch.event(transitioned, Cause::Seed),
        PendingEvent::BoardPosted(posted) => batch.event(posted, Cause::Seed),
        PendingEvent::VerdictRecorded(recorded) => batch.event(recorded, Cause::Seed),
        PendingEvent::SuggestionProposed(proposed) => batch.event(proposed, Cause::Seed),
        PendingEvent::SuggestionResolved(resolved) => batch.event(resolved, Cause::Seed),
        PendingEvent::TasteForkRaised(raised) => batch.event(raised, Cause::Seed),
        PendingEvent::TasteForkAnswered(answered) => batch.event(answered, Cause::Seed),
        PendingEvent::ArtifactRequested(requested) => batch.event(requested, Cause::Seed),
        PendingEvent::RunPaused(paused) => batch.event(paused, Cause::Seed),
        PendingEvent::RunResumed(resumed) => batch.event(resumed, Cause::Seed),
        PendingEvent::RunCompleted(completed) => batch.event(completed, Cause::Seed),
        PendingEvent::HeadAdvanced(advanced) => batch.event(advanced, Cause::Seed),
        PendingEvent::UserPrompted(prompted) => batch.event(prompted, Cause::Seed),
        PendingEvent::SessionCancelled(cancelled) => batch.event(cancelled, Cause::Seed),
        PendingEvent::SpawnSlot(spawn) => {
            if let Some((symbol, commit_ref)) = &spawn.branch {
                let moved = HeadMoved { symbol: *symbol, to: commit_ref.erase() };
                batch
                    .event(&moved, Cause::Seed)
                    .map_err(|error| text!("failed to stage swarm branch head: {error}"))?;
            }
            let programs = match release_state {
                ReleaseState::Ready(programs) => programs,
                ReleaseState::Unseen | ReleaseState::Reading(_) => batch
                    .stage(&Blob(Vec::new()))
                    .map_err(|error| text!("failed to stage fallback swarm programs blob: {error}"))?,
            };
            let tree = match main_source_state {
                MainSourceState::Ready { tree, .. } => tree,
                MainSourceState::Unseen | MainSourceState::Reading(_) => batch
                    .stage(&Tree::new(BTreeMap::new()))
                    .map_err(|error| text!("failed to stage fallback swarm tree: {error}"))?,
            };
            let base_branch = match spawn.workspace_stage {
                aethereal_bloomery_journal::StageId::Void => MAIN_SOURCE.symbol(),
                aethereal_bloomery_journal::StageId::Project(project) => {
                    aethereal_bloomery_journal::HeadRef::Project(project).to_symbol().unwrap_or(MAIN_SOURCE.symbol())
                }
            };
            let own_branch = spawn
                .branch
                .map(|(symbol, _)| symbol)
                .or_else(|| spawn.branch_label.as_deref().and_then(|label| Symbol::parse(label).ok()))
                .unwrap_or(base_branch);
            let owned_branch = batch
                .stage(&OwnedBranch::new(own_branch, base_branch))
                .map_err(|error| text!("failed to stage swarm owned branch: {error}"))?;
            let opened = build_swarm_session_opened(
                spawn.session.clone(),
                spawn.profile.clone(),
                &spawn.slot,
                programs,
                tree,
                owned_branch,
                spawn.branch_label.as_deref(),
                spawn.system_prompt.clone(),
            )?;
            batch.event(&opened, Cause::Seed)
        }
    };
    staged.map_err(|error| text!("failed to stage swarm journal event: {error}"))
}

fn answer_committed_ack(ack: AppendAck, turn: &mut Turn<'_, SwarmDirector>) -> Result<(), Fault> {
    match ack {
        AppendAck::None => Ok(()),
        AppendAck::Command { held, run_id } => {
            turn.answer(held, &SwarmCommandAck::Accepted { run_id })?;
            Ok(())
        }
        AppendAck::ToolCall { held, output_bytes } => {
            let called = Called::output(turn, output_bytes);
            turn.answer(held, &called)?;
            Ok(())
        }
    }
}

fn answer_failed_ack(ack: AppendAck, reason: Str, turn: &mut Turn<'_, SwarmDirector>) -> Result<(), Fault> {
    match ack {
        AppendAck::None => Ok(()),
        AppendAck::Command { held, .. } => {
            turn.answer(held, &SwarmCommandAck::Refused { reason })?;
            Ok(())
        }
        AppendAck::ToolCall { held, .. } => {
            turn.answer(held, &Called::Refused(reason))?;
            Ok(())
        }
    }
}

#[actor(depends(AcpSessions, Journal, StageBus, Tools))]
impl SwarmDirector {
    fn begin(config: SwarmDirectorConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        let sheets = Self::tool_sheets();
        let worker = turn.me().protocol();
        let offered_tools: Vec<Withdraw> =
            sheets.iter().map(|sheet| Withdraw { tool: sheet.name.clone(), worker }).collect();
        turn.to(path::<Tools>(())).ask(&Offer { tools: sheets, worker }, &OfferingTools)?;
        turn.to(path::<Journal>(())).send(&Listen)?;
        turn.to(path::<Journal>(())).ask(&GetHead, &HeadQuery::Startup)?;
        turn.to(path::<StageBus>(())).send(&SubscribeSwarmBridge)?;

        Ok(Self {
            config,
            startup_phase: StartupPhase::ReadingHead,
            scan_cursor: Seq::ZERO,
            scan_state: ScanState::Idle,
            append_state: AppendState::Idle,
            pending_appends: VecDeque::new(),
            waiting_acks: Vec::new(),
            release_state: ReleaseState::Unseen,
            main_source_state: MainSourceState::Unseen,
            deferred_effects: Vec::new(),
            offered_tools,
            runs: Ephemeral::default(),
            run_titles: BTreeMap::new(),
            archived_runs: BTreeSet::new(),
            next_run_seq: 1,
            next_board_seq: BTreeMap::new(),
            next_suggestion_seq: BTreeMap::new(),
            next_request_seq: BTreeMap::new(),
            pending_panel_verdicts: Ephemeral::default(),
            slot_sessions: Ephemeral::default(),
            slot_activity: Ephemeral::default(),
            session_to_slot: BTreeMap::new(),
            bound_session_stages: BTreeMap::new(),
            bound_session_remotes: BTreeMap::new(),
            hibernated_sessions: Vec::new(),
            cancelled_sessions: Vec::new(),
            notifications: Vec::new(),
            queued_patches: Vec::new(),
            outbound_artifact_requests: Vec::new(),
            federated_requests: BTreeMap::new(),
            fulfillment_run_to_request: BTreeMap::new(),
            pinned_branch_links: Vec::new(),
            pending_image_reads: Ephemeral::default(),
            next_image_read_id: 1,
            session_captured_digests: BTreeMap::new(),
            schemas: Ephemeral::default(),
            pending_schema_entries: Ephemeral::default(),
        })
    }

    fn end(self, turn: &mut Ending<'_, Self>) -> Result<(), Fault> {
        for withdraw in &self.offered_tools {
            turn.to(path::<Tools>(())).send(withdraw)?;
        }
        Ok(())
    }

    #[request]
    fn call(&mut self, call: Call, turn: &mut Turn<'_, Self>) -> Result<Reply<Called>, Fault> {
        tools::handle_tool_call(self, &call, turn)
    }

    #[request]
    fn start_run(
        &mut self,
        request: StartSwarmRun,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Reply<SwarmCommandAck>, Fault> {
        if request.run_id == SwarmRunId::new(0) {
            return Ok(Reply::Now(SwarmCommandAck::Refused { reason: Str::from_static("run_id must be non-zero") }));
        }
        if self.runs.contains_key(&request.run_id) {
            return Ok(Reply::Now(SwarmCommandAck::Refused {
                reason: text!("swarm run `{}` already exists", request.run_id),
            }));
        }
        if let Err(error) = request.graph.validate() {
            return Ok(Reply::Now(SwarmCommandAck::Refused { reason: text!("invalid swarm graph: {error}") }));
        }

        let run_id = request.run_id;
        let event =
            SwarmRunStarted { run_id: request.run_id, stage: request.stage, goal: request.goal, graph: request.graph };
        let (held, later) = turn.hold();
        self.enqueue_append(
            PendingAppend {
                events: vec![PendingEvent::RunStarted(Box::new(event))],
                ack: AppendAck::Command { held, run_id },
            },
            turn,
        )?;
        Ok(Reply::Later(later))
    }

    #[request]
    fn mutate_graph(
        &mut self,
        request: MutateSwarmGraph,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Reply<SwarmCommandAck>, Fault> {
        if !self.runs.contains_key(&request.run_id) {
            return Ok(Reply::Now(SwarmCommandAck::Refused {
                reason: text!("unknown swarm run `{}`", request.run_id),
            }));
        }
        if request.ops.is_empty() {
            return Ok(Reply::Now(SwarmCommandAck::Refused {
                reason: Str::from_static("graph mutation requires at least one operation"),
            }));
        }

        let run_id = request.run_id;
        let event = SwarmGraphMutated { run_id: request.run_id, ops: request.ops, interrupt: request.interrupt };
        let (held, later) = turn.hold();
        self.enqueue_append(
            PendingAppend { events: vec![PendingEvent::GraphMutated(event)], ack: AppendAck::Command { held, run_id } },
            turn,
        )?;
        Ok(Reply::Later(later))
    }

    #[request]
    fn resolve_suggestion(
        &mut self,
        request: ResolveSwarmSuggestion,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Reply<SwarmCommandAck>, Fault> {
        let Some(state) = self.runs.get(&request.run_id) else {
            return Ok(Reply::Now(SwarmCommandAck::Refused {
                reason: text!("unknown swarm run `{}`", request.run_id),
            }));
        };
        let exists = state.suggestions.iter().any(|item| item.suggestion_id == request.suggestion_id);
        if !exists {
            return Ok(Reply::Now(SwarmCommandAck::Refused {
                reason: text!("unknown suggestion `{}` in run `{}`", request.suggestion_id, request.run_id),
            }));
        }

        let run_id = request.run_id;
        let event = SwarmSuggestionResolved {
            run_id: request.run_id,
            suggestion_id: request.suggestion_id,
            action: request.action,
            target_worker: request.target_worker,
        };
        let (held, later) = turn.hold();
        self.enqueue_append(
            PendingAppend {
                events: vec![PendingEvent::SuggestionResolved(event)],
                ack: AppendAck::Command { held, run_id },
            },
            turn,
        )?;
        Ok(Reply::Later(later))
    }

    #[request]
    fn answer_taste_fork(
        &mut self,
        request: AnswerSwarmTasteFork,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Reply<SwarmCommandAck>, Fault> {
        let Some(state) = self.runs.get(&request.run_id) else {
            return Ok(Reply::Now(SwarmCommandAck::Refused {
                reason: text!("unknown swarm run `{}`", request.run_id),
            }));
        };
        if !state.active_forks.contains_key(&request.fork_id) {
            return Ok(Reply::Now(SwarmCommandAck::Refused {
                reason: text!("unknown taste fork `{}` in run `{}`", request.fork_id, request.run_id),
            }));
        }

        let run_id = request.run_id;
        let event = SwarmTasteForkAnswered {
            run_id: request.run_id,
            fork_id: request.fork_id,
            choice: request.choice,
            approve_advance: request.approve_advance,
        };
        let (held, later) = turn.hold();
        self.enqueue_append(
            PendingAppend {
                events: vec![PendingEvent::TasteForkAnswered(event)],
                ack: AppendAck::Command { held, run_id },
            },
            turn,
        )?;
        Ok(Reply::Later(later))
    }

    #[request]
    fn pause_run(
        &mut self,
        request: PauseSwarmRun,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Reply<SwarmCommandAck>, Fault> {
        if !self.runs.contains_key(&request.run_id) {
            return Ok(Reply::Now(SwarmCommandAck::Refused {
                reason: text!("unknown swarm run `{}`", request.run_id),
            }));
        }

        let run_id = request.run_id;
        let event = SwarmRunPaused { run_id: request.run_id, reason: request.reason };
        let (held, later) = turn.hold();
        self.enqueue_append(
            PendingAppend { events: vec![PendingEvent::RunPaused(event)], ack: AppendAck::Command { held, run_id } },
            turn,
        )?;
        Ok(Reply::Later(later))
    }

    #[request]
    fn resume_run(
        &mut self,
        request: ResumeSwarmRun,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Reply<SwarmCommandAck>, Fault> {
        if !self.runs.contains_key(&request.run_id) {
            return Ok(Reply::Now(SwarmCommandAck::Refused {
                reason: text!("unknown swarm run `{}`", request.run_id),
            }));
        }

        let run_id = request.run_id;
        let event = SwarmRunResumed { run_id: request.run_id };
        let (held, later) = turn.hold();
        self.enqueue_append(
            PendingAppend { events: vec![PendingEvent::RunResumed(event)], ack: AppendAck::Command { held, run_id } },
            turn,
        )?;
        Ok(Reply::Later(later))
    }

    #[request]
    fn stop_run(&mut self, request: StopSwarmRun, turn: &mut Turn<'_, Self>) -> Result<Reply<SwarmCommandAck>, Fault> {
        if !self.runs.contains_key(&request.run_id) {
            return Ok(Reply::Now(SwarmCommandAck::Refused {
                reason: text!("unknown swarm run `{}`", request.run_id),
            }));
        }

        let run_id = request.run_id;
        let mut events = Vec::new();
        let cancel_reason = text!("Swarm run `{run_id}` stopped by owner");
        let sessions_to_cancel: Vec<SessionId> = self
            .slot_sessions
            .values()
            .filter(|binding| binding.run_id == run_id)
            .map(|binding| binding.session.clone())
            .collect();
        for session in sessions_to_cancel {
            if !self.cancelled_sessions.contains(&session) {
                self.cancelled_sessions.push(session.clone());
            }
            events.push(PendingEvent::SessionCancelled(SessionCancelled { session, reason: cancel_reason.clone() }));
        }
        events.push(PendingEvent::RunCompleted(SwarmRunCompleted { run_id: request.run_id, summary: request.summary }));
        self.hibernate_run_slot_sessions(run_id, turn)?;
        let (held, later) = turn.hold();
        self.enqueue_append(PendingAppend { events, ack: AppendAck::Command { held, run_id } }, turn)?;
        Ok(Reply::Later(later))
    }

    #[request]
    fn launch_fulfillment(
        &mut self,
        request: LaunchFulfillmentSwarm,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Reply<SwarmCommandAck>, Fault> {
        let (held, later) = turn.hold();
        let _ = federation::launch_fulfillment_swarm(self, request.request_id, request.blueprint, Some(held), turn)?;
        self.publish_stage_swarm_snapshot(turn)?;
        Ok(Reply::Later(later))
    }

    #[request]
    fn fulfill_artifact(
        &mut self,
        request: FulfillSwarmArtifactRequest,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Reply<SwarmCommandAck>, Fault> {
        let (held, later) = turn.hold();
        federation::fulfill_artifact_request(
            self,
            request.request_id,
            request.digest,
            request.source_head,
            Some(held),
            turn,
        )?;
        self.publish_stage_swarm_snapshot(turn)?;
        Ok(Reply::Later(later))
    }

    #[request]
    fn decline_artifact(
        &mut self,
        request: DeclineSwarmArtifactRequest,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Reply<SwarmCommandAck>, Fault> {
        let (held, later) = turn.hold();
        federation::decline_artifact_request(self, request.request_id, request.reason, Some(held), turn)?;
        self.publish_stage_swarm_snapshot(turn)?;
        Ok(Reply::Later(later))
    }

    #[request]
    #[allow(clippy::unnecessary_wraps, reason = "actor request handler returns Result")]
    fn query_director(
        &mut self,
        _: QuerySwarmDirector,
        _: &mut Turn<'_, Self>,
    ) -> Result<SwarmDirectorSnapshot, Fault> {
        Ok(self.snapshot())
    }

    #[tell]
    fn on_stage_swarm_action(&mut self, action: StageSwarmAction, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.handle_stage_swarm_action(action, turn)
    }

    #[tell]
    fn advanced(&mut self, _: Advanced, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.pump_scan(turn)
    }

    #[answer]
    fn on_tools_offered(
        &mut self,
        (answered, OfferingTools): (Answered<Offered>, OfferingTools),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        if answered != Answered::Yes(Offered::Yes) {
            turn.log(Level::Error, format_args!("SwarmDirector tool offer refused: {answered:?}"));
        }
        Ok(())
    }

    #[answer]
    fn on_head_is(
        &mut self,
        (answered, which): (Answered<HeadIs>, HeadQuery),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        match which {
            HeadQuery::Startup => self.handle_startup_head(&answered, turn),
            HeadQuery::Append => {
                let Answered::Yes(HeadIs { head }) = answered else {
                    return self.fail_all_pending_appends("failed to read journal head for swarm append", turn);
                };
                self.send_front_append(head, turn)
            }
        }
    }

    #[answer]
    fn on_entries_read(
        &mut self,
        (answered, ScanningJournal): (Answered<EntriesRead>, ScanningJournal),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        self.handle_entries_read(answered, turn)
    }

    #[answer]
    fn on_schema_read(
        &mut self,
        answered: (Answered<SchemaRead>, ReadingSwarmSchema),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        self.handle_schema_read(answered, turn)
    }

    #[answer]
    fn on_artifact_read(
        &mut self,
        answered: (Answered<ArtifactRead>, ArtifactReadContext),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        self.handle_artifact_read(answered, turn)
    }

    #[answer]
    fn on_appended(
        &mut self,
        (answered, AppendCommit): (Answered<Appended>, AppendCommit),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        match answered {
            Answered::Yes(Appended::Committed { head, .. }) => {
                if let Some(front) = self.pending_appends.pop_front() {
                    if self.scan_cursor >= head || matches!(front.ack, AppendAck::None) {
                        answer_committed_ack(front.ack, turn)?;
                    } else {
                        self.waiting_acks.push(WaitingAck { commit_head: head, ack: front.ack });
                    }
                }
                self.append_state = AppendState::Idle;
                self.pump_scan(turn)?;
                self.pump_append(turn)
            }
            Answered::Yes(Appended::HeadMoved { actual }) => self.send_front_append(actual, turn),
            _ => self.fail_all_pending_appends("journal refused swarm event append", turn),
        }
    }
}

impl SwarmDirector {
    fn flush_waiting_acks(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if self.waiting_acks.is_empty() {
            return Ok(());
        }
        let cursor = self.scan_cursor;
        let queued = mem::take(&mut self.waiting_acks);
        for item in queued {
            if cursor >= item.commit_head {
                answer_committed_ack(item.ack, turn)?;
            } else {
                self.waiting_acks.push(item);
            }
        }
        Ok(())
    }
}

impl<H: Host> Bootstrap<H> for SwarmDirector {
    const SECTION: &'static str = "swarm_director";
    type Settings = ();
    type Needs = ();
    type Provides = ();

    async fn bootstrap((): (), (): (), cx: &mut Bootstrapping<'_, H, Self>) -> Result<(), Unbuilt> {
        cx.begin(&(), SwarmDirectorConfig::default())?;
        Ok(())
    }
}
