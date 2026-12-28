//! Durable journal events (`bloomery.swarm.*`) and host effects emitted by the pure [`crate::machine::advance`] state
//! machine (Bloomery ADR-0006).

use crate::critique::{InfoFence, PanelVerdict};
use crate::graph::{
    ArtifactRequestId, NodeId, SlotConfig, StageId, SuggestionId, SwarmGraph, SwarmGraphOp, TasteForkId,
};
use crate::visual::MetricReadout;
use aethereal_bloomery_journal::{HeadRef, ProjectId, StageId as WorkspaceStageId, SwarmRunId};
use aethereal_data::{Digest, Evolve, Plain, Str};
use alloc::vec::Vec;

/// Lifecycle phase of a single node inside a running swarm.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain, Evolve)]
#[kind(name = "bloomery.swarm.node_phase")]
pub enum NodePhase {
    /// Node is idle and waiting for an incoming baton.
    #[default]
    Idle,
    /// Node is queued behind `max_concurrent_sessions`.
    Queued,
    /// Node has an active ACP turn executing.
    Working,
    /// Node's ACP session is parked via `HibernateSession`.
    Hibernated,
    /// Node is waiting on an owner answer or federated artifact digest.
    Waiting,
    /// Node completed its stage work cleanly.
    Done,
    /// Node's ACP session faulted and requires intervention.
    Failed,
}

/// Category column for background `Watcher` suggestions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Plain, Evolve)]
#[kind(name = "bloomery.swarm.suggestion_category")]
pub enum SuggestionCategory {
    /// Performance optimization opportunity.
    Perf,
    /// Duplicated code or boilerplate consolidation.
    Boilerplate,
    /// Structural simplification or readability win.
    Simplify,
    /// Visual, budget, or art-bible consistency note.
    Consistency,
}

/// Current lifecycle state of a suggestion row in the Advisor Table.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain, Evolve)]
#[kind(name = "bloomery.swarm.suggestion_status")]
pub enum SuggestionStatus {
    /// Active suggestion awaiting owner triage.
    #[default]
    Open,
    /// Promoted into a concrete queued swarm task.
    Promoted,
    /// Dismissed by the owner (kept counted under `Dismissed (N)`).
    Dismissed,
}

/// Owner action resolving an open suggestion.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain, Evolve)]
#[kind(name = "bloomery.swarm.suggestion_resolution")]
pub enum SuggestionResolution {
    /// Convert the suggestion into an actionable task on the active swarm.
    Promoted,
    /// Hide the suggestion from active filters and increment `Dismissed`.
    Dismissed,
}

/// Why a swarm run entered `Paused`.
#[derive(Debug, Clone, PartialEq, Eq, Plain, Evolve)]
#[kind(name = "bloomery.swarm.pause_reason")]
pub enum PauseReason {
    /// Owner clicked `Pause`.
    OwnerRequested,
    /// Subjective or panel-split `TasteFork` requires owner choice.
    TasteFork {
        /// Identifier of the waiting taste-fork card.
        fork_id: TasteForkId,
    },
    /// Rework edge hit `SwarmLimits::max_rework_rounds`.
    ReworkLimitReached {
        /// Node whose rework budget was exhausted.
        node_id: NodeId,
    },
    /// Total turns reached `SwarmLimits::max_turns`.
    TurnLimitReached,
    /// `PausePolicy::EveryRound` stopped after completing a critique round.
    RoundCheckpoint {
        /// Gate that just completed.
        gate_id: NodeId,
    },
    /// Run is parked awaiting a federated cross-project artifact digest.
    AwaitingFederatedArtifact {
        /// Request identifier waiting for fulfillment.
        request_id: ArtifactRequestId,
    },
}

/// Journal event 1: a new swarm run was launched inside a single isolated project.
#[derive(Debug, Clone, PartialEq, Eq, Plain, Evolve)]
#[kind(name = "bloomery.swarm.run_started")]
pub struct SwarmRunStarted {
    /// Unique run identifier.
    pub run_id: SwarmRunId,
    /// Project / `StageAgentScope` identifier owning this run.
    pub stage: WorkspaceStageId,
    /// Human-readable run goal.
    pub goal: Str,
    /// Initial validated graph topology.
    #[evolve(nested)]
    pub graph: SwarmGraph,
}

/// Journal event 2: live topology mutation recorded against `run_id`.
#[derive(Debug, Clone, PartialEq, Eq, Plain, Evolve)]
#[kind(name = "bloomery.swarm.graph_mutated")]
pub struct SwarmGraphMutated {
    /// Target run identifier.
    pub run_id: SwarmRunId,
    /// Atomic mutation operations to apply.
    #[evolve(nested)]
    pub ops: Vec<SwarmGraphOp>,
    /// When true, actively running affected workers are cancelled immediately (`CancelSlot`) before applying.
    pub interrupt: bool,
}

/// Journal event 3: a node transitioned lifecycle phase (including ACP turn completion).
#[derive(Debug, Clone, PartialEq, Eq, Plain, Evolve)]
#[kind(name = "bloomery.swarm.node_transitioned")]
pub struct SwarmNodeTransitioned {
    /// Target run identifier.
    pub run_id: SwarmRunId,
    /// Node that changed phase.
    pub node_id: NodeId,
    /// New phase.
    #[evolve(nested)]
    pub phase: NodePhase,
    /// Optional branch ref produced by this node (for Stage Receipts and `Files` jump links).
    pub branch: Option<HeadRef>,
    /// Optional short outcome summary (for example, `"0.58 ms, 274k tris"`).
    pub summary: Str,
    /// Optional visual or build artifact digests emitted during this turn.
    pub artifact_digests: Vec<Digest>,
    /// Structured quantitative metric readouts reported by this turn.
    #[evolve(default)]
    pub metrics: Vec<MetricReadout>,
}

/// Journal event 4: a message, handoff, or owner directive was posted to the shared Swarm Board.
#[derive(Debug, Clone, PartialEq, Eq, Plain, Evolve)]
#[kind(name = "bloomery.swarm.board_posted")]
pub struct SwarmBoardPosted {
    /// Target run identifier.
    pub run_id: SwarmRunId,
    /// Monotonic sequence number assigned on append.
    pub seq: u64,
    /// Author node id (or `"owner"` / `"director"`).
    pub author: Str,
    /// Message kind tag (`"handoff"`, `"owner"`, `"verdict"`, `"mutation"`, `"artifact"`).
    pub kind: Str,
    /// Message body text.
    pub body: Str,
    /// Inline visual or artifact digests attached to the timeline entry.
    pub artifact_digests: Vec<Digest>,
}

/// Journal event 5: an `ExpertGate` recorded an aggregated [`PanelVerdict`].
#[derive(Debug, Clone, PartialEq, Eq, Plain, Evolve)]
#[kind(name = "bloomery.swarm.verdict_recorded")]
pub struct SwarmVerdictRecorded {
    /// Target run identifier.
    pub run_id: SwarmRunId,
    /// Gate node that produced the verdict.
    pub gate_id: NodeId,
    /// Aggregated panel verdict.
    pub verdict: PanelVerdict,
}

/// Journal event 6: a read-only `Watcher` proposed a suggestion row for the Advisor Table.
#[derive(Debug, Clone, PartialEq, Eq, Plain, Evolve)]
#[kind(name = "bloomery.swarm.suggestion_proposed")]
pub struct SwarmSuggestionProposed {
    /// Target run identifier.
    pub run_id: SwarmRunId,
    /// Unique suggestion identifier.
    pub suggestion_id: SuggestionId,
    /// Category filter column.
    pub category: SuggestionCategory,
    /// Normalized deduplication key paired with `category`.
    pub dedupe_key: Str,
    /// Concise suggestion title.
    pub title: Str,
    /// File path or symbol location.
    pub location: Str,
    /// Short rationale explaining the expected win.
    pub rationale: Str,
}

/// Journal event 7: the owner promoted or dismissed an Advisor suggestion.
#[derive(Debug, Clone, PartialEq, Eq, Plain, Evolve)]
#[kind(name = "bloomery.swarm.suggestion_resolved")]
pub struct SwarmSuggestionResolved {
    /// Target run identifier.
    pub run_id: SwarmRunId,
    /// Suggestion being resolved.
    pub suggestion_id: SuggestionId,
    /// Resolution action (`Promoted` or `Dismissed`).
    pub action: SuggestionResolution,
    /// Optional target worker node receiving the promoted task (defaults to the first worker in the graph).
    pub target_worker: Option<NodeId>,
}

/// Journal event 8: a subjective or split decision escalated to the Owner Inbox.
#[derive(Debug, Clone, PartialEq, Eq, Plain, Evolve)]
#[kind(name = "bloomery.swarm.taste_fork_raised")]
pub struct SwarmTasteForkRaised {
    /// Target run identifier.
    pub run_id: SwarmRunId,
    /// Unique fork identifier.
    pub fork_id: TasteForkId,
    /// Originating gate node.
    pub gate_id: NodeId,
    /// Question presented to the owner.
    pub prompt: Str,
    /// Candidate option labels.
    pub options: Vec<Str>,
    /// Visual comparison digests rendered side-by-side in Center `Review`.
    pub artifact_digests: Vec<Digest>,
}

/// Journal event 9: the owner answered a waiting `TasteFork`.
#[derive(Debug, Clone, PartialEq, Eq, Plain, Evolve)]
#[kind(name = "bloomery.swarm.taste_fork_answered")]
pub struct SwarmTasteForkAnswered {
    /// Target run identifier.
    pub run_id: SwarmRunId,
    /// Fork being answered.
    pub fork_id: TasteForkId,
    /// Chosen option or freeform steering note.
    pub choice: Str,
    /// When true, advances past the gate; when false, routes back for rework with `choice` as steering.
    pub approve_advance: bool,
}

/// Journal event 10: a worker requested a read-only pinned artifact from another isolated Bloomery project.
#[derive(Debug, Clone, PartialEq, Eq, Plain, Evolve)]
#[kind(name = "bloomery.swarm.artifact_requested")]
pub struct SwarmArtifactRequested {
    /// Requesting run identifier.
    pub run_id: SwarmRunId,
    /// Unique cross-project request identifier.
    pub request_id: ArtifactRequestId,
    /// Worker node parked on this dependency.
    pub requesting_node: NodeId,
    /// Target isolated project id (never mutated directly by this swarm).
    pub target_project: ProjectId,
    /// Requested artifact label and oracle constraints.
    pub specification: Str,
    /// Optional fulfilled BLAKE3 digest; `None` parks the worker, `Some(digest)` wakes it with the pinned mount.
    pub fulfilled_digest: Option<Digest>,
    /// Optional structured oracle constraints attached to the federated request (budgets, schemas, visual anchors).
    #[evolve(default)]
    pub oracle_constraints: Vec<Str>,
    /// Optional destination mount path inside the requesting swarm's isolated branch (read-only `BranchLink`).
    #[evolve(default)]
    pub mount_path: Option<Str>,
    /// Optional upstream Journal head symbol recorded on fulfillment (for read-only `BranchLink` attribution).
    #[evolve(default)]
    pub source_head: Option<HeadRef>,
}

/// Journal event 11: the swarm paused and hibernated active sessions.
#[derive(Debug, Clone, PartialEq, Eq, Plain, Evolve)]
#[kind(name = "bloomery.swarm.run_paused")]
pub struct SwarmRunPaused {
    /// Target run identifier.
    pub run_id: SwarmRunId,
    /// Why the run paused.
    pub reason: PauseReason,
}

/// Journal event 12: the owner resumed a paused swarm.
#[derive(Debug, Clone, PartialEq, Eq, Plain, Evolve)]
#[kind(name = "bloomery.swarm.run_resumed")]
pub struct SwarmRunResumed {
    /// Target run identifier.
    pub run_id: SwarmRunId,
}

/// Journal event 13: the swarm completed cleanly (or was stopped permanently).
#[derive(Debug, Clone, PartialEq, Eq, Plain, Evolve)]
#[kind(name = "bloomery.swarm.run_completed")]
pub struct SwarmRunCompleted {
    /// Target run identifier.
    pub run_id: SwarmRunId,
    /// Final status summary.
    pub summary: Str,
}

/// Canonical head advancement notification triggering deduplicated read-only `Watcher` waves past cooldown.
#[derive(Debug, Clone, PartialEq, Eq, Plain, Evolve)]
#[kind(name = "bloomery.swarm.head_advanced")]
pub struct SwarmHeadAdvanced {
    /// Target run identifier.
    pub run_id: SwarmRunId,
    /// New canonical head digest or commit label.
    pub head_ref: HeadRef,
    /// Monotonic host clock timestamp in milliseconds (handed in by the chassis; never read via `Instant::now`).
    pub now_millis: u64,
}

/// Input event fed into [`crate::machine::advance`].
#[derive(Debug, Clone, PartialEq, Eq, Plain, Evolve)]
#[kind(name = "bloomery.swarm.event")]
pub enum SwarmEvent {
    /// Launch a new swarm run.
    RunStarted(SwarmRunStarted),
    /// Mutate the live graph topology.
    GraphMutated(SwarmGraphMutated),
    /// A node transitioned phase.
    NodeTransitioned(SwarmNodeTransitioned),
    /// A post landed on the shared Swarm Board.
    BoardPosted(SwarmBoardPosted),
    /// An `ExpertGate` recorded an aggregated verdict.
    VerdictRecorded(SwarmVerdictRecorded),
    /// A `Watcher` proposed a suggestion.
    SuggestionProposed(SwarmSuggestionProposed),
    /// Owner promoted or dismissed a suggestion.
    SuggestionResolved(SwarmSuggestionResolved),
    /// A `TasteFork` was raised for owner review.
    TasteForkRaised(SwarmTasteForkRaised),
    /// Owner answered a waiting `TasteFork`.
    TasteForkAnswered(SwarmTasteForkAnswered),
    /// Cross-project `ArtifactRequest` emitted or fulfilled.
    ArtifactRequested(SwarmArtifactRequested),
    /// Run paused.
    RunPaused(SwarmRunPaused),
    /// Run resumed.
    RunResumed(SwarmRunResumed),
    /// Run completed.
    RunCompleted(SwarmRunCompleted),
    /// Project canonical head advanced; triggers eligible `Watcher` waves past cooldown.
    HeadAdvanced(SwarmHeadAdvanced),
}

/// Host effect emitted by [`crate::machine::advance`] for `SwarmDirector` to execute over ACP, Queue, or `StageBus`.
#[derive(Debug, Clone, PartialEq, Eq, Plain, Evolve)]
#[kind(name = "bloomery.swarm.effect")]
pub enum SwarmEffect {
    /// Ensure an ACP session exists for `node_id` with its host-enforced [`InfoFence`].
    SpawnAcpSlot {
        /// Target node id.
        node_id: NodeId,
        /// Owning stage id.
        stage_id: StageId,
        /// ACP transport, model, effort, and tool fence.
        slot: SlotConfig,
    },
    /// Send a prompt turn to `node_id`'s ACP session.
    PromptSlot {
        /// Target node id.
        node_id: NodeId,
        /// Enforced tool fence for this turn.
        fence: InfoFence,
        /// Concise directive / board slice payload.
        directive: Str,
    },
    /// Send `session/cancel` to an actively running ACP slot.
    CancelSlot {
        /// Target node id.
        node_id: NodeId,
    },
    /// Park an idle or paused ACP slot via `HibernateSession`.
    HibernateSlot {
        /// Target node id.
        node_id: NodeId,
    },
    /// Enqueue a passing stage output into the project's Patch Queue (`Ready to Review`).
    EnqueuePatch {
        /// Originating stage id.
        stage_id: StageId,
        /// Branch ref containing the verified changes.
        branch: Option<HeadRef>,
        /// Short review summary.
        summary: Str,
    },
    /// Surface an escalation or `TasteFork` badge in the project sidebar and Owner Inbox.
    NotifyOwner {
        /// Human-readable notification title.
        title: Str,
        /// Detailed prompt or pause reason.
        detail: Str,
    },
    /// Emit a typed cross-project `ArtifactRequest` into `target_project`'s inbox without mutating its tree.
    EmitArtifactRequest {
        /// Unique request identifier.
        request_id: ArtifactRequestId,
        /// Requesting worker node parked on this dependency.
        requesting_node: NodeId,
        /// Target isolated project id.
        target_project: ProjectId,
        /// Requested artifact specification and oracle bounds.
        specification: Str,
        /// Structured oracle constraints forwarded to the target project's inbox.
        oracle_constraints: Vec<Str>,
        /// Optional local mount path where the fulfilled `BranchLink` will be pinned read-only.
        mount_path: Option<Str>,
    },
}
