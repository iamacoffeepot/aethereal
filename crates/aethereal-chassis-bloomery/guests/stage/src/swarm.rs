//! `StageBus` projection and command vocabulary connecting host `SwarmDirector` and `Desk`'s Swarm Topology Map
//! and Right Swarm Inspector (Bloomery ADR-0006 Phase 2B).

use crate::review::{DomainReviewCard, build_swarm_visual_review_card};
use aethereal_bloomery_journal::{Blob, HeadRef, ProjectId, Ref, StageId as WorkspaceStageId, SwarmRunId};
use aethereal_bloomery_swarm::{
    ArtifactRequestId, CritiqueCard, EdgeCondition, EdgeId, InfoFence, Node, NodeId, NodeKind, NodePhase, OracleRef,
    PauseReason, PinnedMount, QuorumRule, RoundMemoryMode, RunStatus, SlotConfig, SlotTransport, StageId,
    SuggestionCategory, SuggestionId, SuggestionRecord, SuggestionResolution, SuggestionStatus, SwarmBlueprint,
    SwarmGraph, SwarmState, TasteForkId, VerdictKind, adversarial_code_reviewer, atelier, council,
    creature_silhouette_panel, crystallize, foundry, offered_tools, painterly_medium_panel, pixel_parity_gate,
    portrait_autopsy_panel, select_gate_visual_rounds, short_digest_hex,
};
use aethereal_data::{Digest, Plain, Str, text};

/// Cap on visual artifact thumbnails projected per node to keep `StageSwarmSnapshot` lean.
const MAX_NODE_VISUAL_ROUNDS: usize = 6;

/// Cap on visual artifact rounds projected across one swarm run for unified `Lightbox` stepping.
const MAX_RUN_VISUAL_ROUNDS: usize = 16;

/// High-level lifecycle status of one swarm run projected onto [`StageSwarmSummary`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.stage.swarm_status")]
pub enum StageSwarmStatus {
    #[default]
    Running,
    Paused,
    Completed,
    Failed,
}

impl StageSwarmStatus {
    /// Short display label rendered in the Center Overlay Control Pill and Swarm Tab Strip.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Running => "Running",
            Self::Paused => "Paused",
            Self::Completed => "Completed",
            Self::Failed => "Failed",
        }
    }
}

/// Compact node kind tag mirrored from [`NodeKind`] for declarative Desk rendering.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.stage.swarm_node_kind")]
pub enum StageSwarmNodeKind {
    Oracle,
    #[default]
    Worker,
    ExpertGate,
    Watcher,
    OwnerGate,
    Board,
}

impl StageSwarmNodeKind {
    /// Short display badge shown on Topology Map cards and focused inspectors.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Oracle => "Oracle",
            Self::Worker => "Worker",
            Self::ExpertGate => "ExpertGate",
            Self::Watcher => "Watcher",
            Self::OwnerGate => "OwnerGate",
            Self::Board => "Board",
        }
    }
}

/// One visual artifact round projected for inline node thumbnails and multi-round `Lightbox` stepping (`R1 -> R2 -> R3`).
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.stage.swarm_visual_round")]
pub struct StageSwarmVisualRound {
    /// 1-based round number (`0` for locked Oracle reference sheets, `1` -> `R1`, `2` -> `R2`, ...).
    pub round: u16,
    /// Emitting or evaluating node id.
    pub node_id: NodeId,
    /// Owning stage id.
    pub stage_id: StageId,
    /// Content-addressed BLAKE3 image blob digest.
    pub digest: Digest,
    /// Caption displayed inside Desk's unified `Lightbox` (stage/node + round + verdict note).
    pub caption: Str,
    /// Compact verdict or role badge (`"Oracle"`, `"R1"`, `"Rework"`, `"Pass"`, `"TasteFork"`).
    pub badge: Str,
}

/// Projected stage rollup rendered as both a spatial Stage container on the Topology Map and a collapsible Stage
/// Outcome card in the Right Swarm Inspector.
#[derive(Debug, Clone, PartialEq, Plain)]
#[kind(name = "bloomery.stage.swarm_stage")]
pub struct StageSwarmStage {
    pub id: StageId,
    pub title: Str,
    pub order: u16,
    pub status: Str,
    pub branch: Option<HeadRef>,
    pub summary: Str,
    pub rework_rounds: u16,
    pub artifact_digests: Vec<Digest>,
    pub review_card: Option<DomainReviewCard>,
}

/// Projected node state rendered on the Topology Map and inside focused node inspectors.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.stage.swarm_node")]
pub struct StageSwarmNode {
    pub id: NodeId,
    pub stage_id: StageId,
    pub title: Str,
    pub kind: StageSwarmNodeKind,
    pub phase: NodePhase,
    pub branch: Option<HeadRef>,
    pub target_slice: Str,
    pub provider: Str,
    pub model: Str,
    pub effort: Str,
    pub fence_label: Str,
    pub critique_title: Str,
    pub critique_checklist: Vec<Str>,
    pub last_verdict: Str,
    pub last_summary: Str,
    pub oracles: Vec<Str>,
    pub turns_run: u32,
    pub rework_count: u16,
    pub artifact_digests: Vec<Digest>,
    pub visual_rounds: Vec<StageSwarmVisualRound>,
    pub transport_label: Str,
    pub is_remote_transport: bool,
    pub tool_calls_count: u32,
    pub active_tool: Str,
    pub recent_activity: Vec<Str>,
}

/// Directed baton edge between two projected nodes.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.stage.swarm_edge")]
pub struct StageSwarmEdge {
    pub id: EdgeId,
    pub from: NodeId,
    pub to: NodeId,
    pub condition: EdgeCondition,
}

/// One chronological Swarm Board entry with optional visual blob thumbnail reference.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.stage.swarm_board_post")]
pub struct StageSwarmBoardPost {
    pub seq: u64,
    pub author: Str,
    pub kind: Str,
    pub body: Str,
    pub image_blob: Option<Ref<Blob>>,
    pub artifact_digests: Vec<Digest>,
}

impl StageSwarmBoardPost {
    /// Returns the primary image digest attached to this board post, preferring an explicit `image_blob` ref.
    #[must_use]
    pub fn primary_image_digest(&self) -> Option<Digest> {
        self.image_blob.as_ref().map(Ref::digest).or_else(|| self.artifact_digests.first().copied())
    }
}

/// Waiting `TasteFork` owner decision projected for inline Swarm Board buttons and Center Visual Review.
#[derive(Debug, Clone, PartialEq, Plain)]
#[kind(name = "bloomery.stage.swarm_fork")]
pub struct StageSwarmFork {
    pub fork_id: TasteForkId,
    pub gate_id: NodeId,
    pub prompt: Str,
    pub options: Vec<Str>,
    pub artifact_digests: Vec<Digest>,
    pub review_card: Option<DomainReviewCard>,
}

/// Complete projected view of one swarm run carried inside [`StageSwarmSnapshot`].
#[derive(Debug, Clone, PartialEq, Plain)]
#[kind(name = "bloomery.stage.swarm_summary")]
pub struct StageSwarmSummary {
    pub run_id: SwarmRunId,
    pub stage: WorkspaceStageId,
    pub title: Str,
    pub goal: Str,
    pub blueprint: SwarmBlueprint,
    pub graph_version: u32,
    pub status: StageSwarmStatus,
    pub pause_reason: Str,
    pub archived: bool,
    pub total_turns: u32,
    pub rework_rounds: u16,
    pub max_rework_rounds: u16,
    pub stages: Vec<StageSwarmStage>,
    pub nodes: Vec<StageSwarmNode>,
    pub edges: Vec<StageSwarmEdge>,
    pub board: Vec<StageSwarmBoardPost>,
    pub suggestions: Vec<SuggestionRecord>,
    pub active_forks: Vec<StageSwarmFork>,
    pub visual_rounds: Vec<StageSwarmVisualRound>,
    pub review_card: Option<DomainReviewCard>,
    pub pinned_mounts: Vec<PinnedMount>,
}

impl StageSwarmSummary {
    /// Count of suggestions currently in [`SuggestionStatus::Open`].
    #[must_use]
    pub fn open_suggestion_count(&self) -> usize {
        self.suggestions.iter().filter(|item| item.status == SuggestionStatus::Open).count()
    }

    /// Count of suggestions currently in [`SuggestionStatus::Dismissed`].
    #[must_use]
    pub fn dismissed_suggestion_count(&self) -> usize {
        self.suggestions.iter().filter(|item| item.status == SuggestionStatus::Dismissed).count()
    }

    /// Whether this run is actively executing (neither archived nor completed/failed).
    #[must_use]
    pub const fn is_active(&self) -> bool {
        !self.archived && matches!(self.status, StageSwarmStatus::Running | StageSwarmStatus::Paused)
    }
}

/// Lifecycle status of a federated cross-project `ArtifactRequest` projected to `Desk`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.stage.swarm_artifact_request_status")]
pub enum StageArtifactRequestStatus {
    /// Waiting in the target project's inbox for action.
    #[default]
    Pending,
    /// Target project launched an isolated fulfillment swarm.
    InProgress,
    /// Fulfilled with an immutable BLAKE3 digest and mounted read-only into the requester's branch.
    Fulfilled,
    /// Declined by the target project owner.
    Declined,
}

impl StageArtifactRequestStatus {
    /// Short status label rendered in Desk's Artifact Requests pills.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Pending => "Pending",
            Self::InProgress => "In Progress",
            Self::Fulfilled => "Fulfilled",
            Self::Declined => "Declined",
        }
    }
}

/// Federated cross-project `ArtifactRequest` projected for both the requesting swarm (outbound) and target project
/// inbox (inbound) without mixing project workspaces (Bloomery ADR-0006 Phase 4).
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.stage.swarm_artifact_request")]
pub struct StageArtifactRequest {
    pub request_id: ArtifactRequestId,
    pub source_run_id: SwarmRunId,
    pub source_stage: WorkspaceStageId,
    pub requesting_node: NodeId,
    pub target_project: ProjectId,
    pub specification: Str,
    pub oracle_constraints: Vec<Str>,
    pub mount_path: Option<Str>,
    pub status: StageArtifactRequestStatus,
    pub fulfillment_run_id: Option<SwarmRunId>,
    pub fulfilled_digest: Option<Digest>,
    pub source_head: Option<HeadRef>,
    pub decline_reason: Option<Str>,
}

/// All projected swarm runs pushed from `SwarmDirector` into [`StageBus`](crate::StageBus) and observed by `Desk`.
#[derive(Debug, Clone, Default, PartialEq, Plain)]
#[kind(name = "bloomery.stage.swarm_snapshot")]
pub struct StageSwarmSnapshot {
    pub runs: Vec<StageSwarmSummary>,
    pub artifact_requests: Vec<StageArtifactRequest>,
}

impl StageSwarmSnapshot {
    /// Count of non-archived running or paused swarms owned by `stage`.
    #[must_use]
    pub fn active_count_for_stage(&self, stage: WorkspaceStageId) -> usize {
        self.runs.iter().filter(|run| run.stage == stage && run.is_active()).count()
    }

    /// Count of archived swarms owned by `stage`.
    #[must_use]
    pub fn archived_count_for_stage(&self, stage: WorkspaceStageId) -> usize {
        self.runs.iter().filter(|run| run.stage == stage && run.archived).count()
    }

    /// Count of waiting `TasteFork` checkpoints across non-archived runs owned by `stage`.
    #[must_use]
    pub fn waiting_taste_forks_for_stage(&self, stage: WorkspaceStageId) -> usize {
        self.runs.iter().filter(|run| run.stage == stage && !run.archived).map(|run| run.active_forks.len()).sum()
    }

    /// Count of actionable (`Pending` or `InProgress`) inbound `ArtifactRequest`s targeting `stage`.
    #[must_use]
    pub fn inbound_pending_requests_for_stage(&self, stage: WorkspaceStageId) -> usize {
        let Some(project) = stage.project() else {
            return 0;
        };
        self.artifact_requests
            .iter()
            .filter(|req| {
                req.target_project == project
                    && matches!(
                        req.status,
                        StageArtifactRequestStatus::Pending | StageArtifactRequestStatus::InProgress
                    )
            })
            .count()
    }

    /// All inbound `ArtifactRequest`s routed into `stage`'s inbox.
    #[must_use]
    pub fn inbound_requests_for_stage(&self, stage: WorkspaceStageId) -> Vec<&StageArtifactRequest> {
        let Some(project) = stage.project() else {
            return Vec::new();
        };
        self.artifact_requests.iter().filter(|req| req.target_project == project).collect()
    }

    /// All outbound `ArtifactRequest`s emitted by `run_id`.
    #[must_use]
    pub fn outbound_requests_for_run(&self, run_id: SwarmRunId) -> Vec<&StageArtifactRequest> {
        self.artifact_requests.iter().filter(|req| req.source_run_id == run_id).collect()
    }
}

/// Desk-originated swarm control commands routed through [`StageBusCommand::Swarm`](crate::StageBusCommand::Swarm) to
/// `SwarmDirector`.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.stage.swarm_action")]
pub enum StageSwarmAction {
    /// Launches a real swarm run from a lazy `DraftSwarmTab` (allocating zero ACP sessions until invoked).
    Launch { stage: WorkspaceStageId, blueprint: SwarmBlueprint, title: Str, goal: Str, branch: Option<HeadRef> },
    /// Pauses an active run and hibernates running ACP slots.
    Pause { run_id: SwarmRunId },
    /// Resumes a paused run.
    Resume { run_id: SwarmRunId },
    /// Permanently stops a run and cancels its active ACP slots.
    Stop { run_id: SwarmRunId },
    /// Posts an owner steering directive to the Swarm Board or directly to `target_node`.
    PostDirective { run_id: SwarmRunId, target_node: Option<NodeId>, message: Str },
    /// Live-injects a Critique Library `ExpertGate` after `after_node` via `SwarmGraphMutated`.
    InjectExpertGate { run_id: SwarmRunId, stage_id: StageId, after_node: NodeId, role: Str },
    /// Updates a node's provider/profile, model, and reasoning effort via `SwarmGraphMutated`.
    UpdateNodeModel { run_id: SwarmRunId, node_id: NodeId, provider: Str, model: Str, effort: Str },
    /// Promotes or dismisses a background `Watcher` suggestion row.
    ResolveSuggestion { run_id: SwarmRunId, suggestion_id: SuggestionId, resolution: SuggestionResolution },
    /// Answers a waiting `TasteFork` checkpoint.
    AnswerTasteFork { run_id: SwarmRunId, fork_id: TasteForkId, choice: Str, approve_advance: bool },
    /// Moves a run into the project's `Archived (N)` drawer without losing journal history.
    ArchiveRun { run_id: SwarmRunId },
    /// Restores an archived run to the active Swarm tab strip.
    UnarchiveRun { run_id: SwarmRunId },
    /// Launches an isolated fulfillment swarm inside the target project for an inbound `ArtifactRequest`.
    LaunchFulfillmentSwarm { request_id: ArtifactRequestId, blueprint: SwarmBlueprint },
    /// Fulfills an inbound `ArtifactRequest` with an immutable BLAKE3 `digest`, unparking the requester with a
    /// read-only pinned `BranchLink`.
    FulfillArtifactRequest { request_id: ArtifactRequestId, digest: Digest, source_head: Option<HeadRef> },
    /// Declines an inbound `ArtifactRequest` with a human-readable `reason`.
    DeclineArtifactRequest { request_id: ArtifactRequestId, reason: Str },
}

/// Sent by host `SwarmDirector` on startup so [`StageBus`](crate::StageBus) forwards [`StageSwarmAction`] commands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.stage.subscribe_swarm_bridge")]
pub struct SubscribeSwarmBridge;

/// Authoritative swarm snapshot pushed from host `SwarmDirector` into [`StageBus`](crate::StageBus).
#[derive(Debug, Clone, Default, PartialEq, Plain)]
#[kind(name = "bloomery.stage.swarm_sync")]
pub struct StageSwarmSync {
    pub snapshot: StageSwarmSnapshot,
}

/// Human-readable display label for a [`SwarmBlueprint`].
#[must_use]
pub const fn blueprint_display_label(blueprint: SwarmBlueprint) -> &'static str {
    match blueprint {
        SwarmBlueprint::Foundry => "Foundry",
        SwarmBlueprint::Atelier => "Atelier",
        SwarmBlueprint::Crystallize => "Crystallize",
        SwarmBlueprint::Council => "Council",
        SwarmBlueprint::Custom => "Custom",
    }
}

/// Builds a starter [`SwarmGraph`] for `blueprint`, `target_slice`, and `oracles`.
#[must_use]
pub fn build_blueprint_graph(blueprint: SwarmBlueprint, target_slice: Str, oracles: Vec<OracleRef>) -> SwarmGraph {
    let slice = if target_slice.as_str().trim().is_empty() {
        Str::from_static("workspace")
    } else {
        target_slice
    };
    let resolved_oracles = if oracles.is_empty() {
        vec![OracleRef::labeled(Str::from_static("Zero clippy warnings & clean UiSandbox audit"))]
    } else {
        oracles
    };

    match blueprint {
        SwarmBlueprint::Foundry | SwarmBlueprint::Custom => foundry(slice, resolved_oracles),
        SwarmBlueprint::Atelier => atelier(slice, resolved_oracles),
        SwarmBlueprint::Crystallize => crystallize(slice, resolved_oracles),
        SwarmBlueprint::Council => council(resolved_oracles),
    }
}

/// Maps a Critique Library role name into its starter [`CritiqueCard`].
#[must_use]
pub fn critique_card_for_role(role: &str) -> CritiqueCard {
    let lower = role.trim().to_ascii_lowercase();
    if lower.contains("portrait") {
        return portrait_autopsy_panel();
    }
    if lower.contains("silhouette") || lower.contains("creature") {
        return creature_silhouette_panel();
    }
    if lower.contains("painterly") || lower.contains("medium") {
        return painterly_medium_panel();
    }
    if lower.contains("parity") || lower.contains("pixel") {
        return pixel_parity_gate();
    }
    if lower.contains("code") || lower.contains("adversarial") || lower.is_empty() {
        return adversarial_code_reviewer();
    }

    CritiqueCard {
        id: text!("custom-gate-{}", lower.replace(' ', "-")),
        title: Str::copy_str(role.trim()),
        checklist: vec![
            Str::from_static("Verify observable quality and functional invariants against the locked Oracle."),
            Str::from_static("Report only concrete, reproducible defects with file or visual locations."),
        ],
        calibration_anchor: Str::from_static("Pass only when zero blocking defects remain."),
        fence: InfoFence::CodeReadOnly,
        panel_size: 1,
        quorum: QuorumRule::default(),
        round_memory: RoundMemoryMode::ChecklistDelta,
    }
}

/// Concise human-readable MCP tool-fence summary displayed inside focused node inspectors.
#[must_use]
pub fn fence_summary(fence: InfoFence) -> Str {
    let count = offered_tools(fence).len();
    match fence {
        InfoFence::VisualOnly => text!("VisualOnly ({count} tools · blind to source)"),
        InfoFence::CodeReadOnly => text!("CodeReadOnly ({count} tools · read + build + verdict)"),
        InfoFence::ReadOnlyWatcher => text!("ReadOnlyWatcher ({count} tools · strictly read-only)"),
        InfoFence::ScopedWorker => text!("ScopedWorker ({count} tools · isolated branch writes)"),
        InfoFence::CouncilSynthesizer => text!("CouncilSynthesizer ({count} tools · read + report)"),
    }
}

/// Human-readable description of a [`PauseReason`].
#[must_use]
pub fn pause_reason_label(reason: &PauseReason) -> Str {
    match reason {
        PauseReason::OwnerRequested => Str::from_static("Paused by owner"),
        PauseReason::TasteFork { fork_id } => text!("TasteFork awaiting decision ({fork_id})"),
        PauseReason::ReworkLimitReached { node_id } => text!("Rework limit reached on {}", node_id.as_str()),
        PauseReason::TurnLimitReached => Str::from_static("Turn limit reached"),
        PauseReason::RoundCheckpoint { gate_id } => text!("Round checkpoint at {}", gate_id.as_str()),
        PauseReason::AwaitingFederatedArtifact { request_id } => {
            text!("Waiting on artifact {request_id}")
        }
    }
}

/// Projects a [`SwarmGraph`] (for live Draft preview or an active [`SwarmState`]) into [`StageSwarmSummary`].
#[must_use]
pub fn project_blueprint_preview(
    blueprint: SwarmBlueprint,
    stage: WorkspaceStageId,
    title: Str,
    goal: Str,
) -> StageSwarmSummary {
    let graph = build_blueprint_graph(blueprint, goal.clone(), Vec::new());
    let mut swarm_state = SwarmState::new(graph);
    swarm_state.run_id = SwarmRunId::new(0);
    swarm_state.stage = stage;
    swarm_state.goal = goal;
    let resolved_title = if title.as_str().trim().is_empty() {
        text!("{} Draft", blueprint_display_label(blueprint))
    } else {
        title
    };
    project_swarm_state(&swarm_state, resolved_title, false)
}

/// Projects one folded [`SwarmState`] into a `StageBus` [`StageSwarmSummary`].
#[must_use]
pub fn project_swarm_state(state: &SwarmState, title: Str, archived: bool) -> StageSwarmSummary {
    let (status, pause_reason) = match &state.status {
        RunStatus::Idle | RunStatus::Running => (StageSwarmStatus::Running, Str::empty()),
        RunStatus::Paused(reason) => (StageSwarmStatus::Paused, pause_reason_label(reason)),
        RunStatus::Completed => (StageSwarmStatus::Completed, Str::empty()),
    };

    let mut stages: Vec<StageSwarmStage> = state.graph.stages.iter().map(|stage| project_stage(stage, state)).collect();
    stages.sort_by_key(|stage| stage.order);

    let rework_rounds = stages.iter().map(|stage| stage.rework_rounds).max().unwrap_or(0);
    let nodes: Vec<StageSwarmNode> = state.graph.nodes.iter().map(|node| project_node(node, state)).collect();
    let edges: Vec<StageSwarmEdge> = state
        .graph
        .edges
        .iter()
        .map(|edge| StageSwarmEdge {
            id: edge.id.clone(),
            from: edge.from.clone(),
            to: edge.to.clone(),
            condition: edge.condition,
        })
        .collect();
    let board: Vec<StageSwarmBoardPost> = state
        .board
        .iter()
        .map(|post| StageSwarmBoardPost {
            seq: post.seq,
            author: post.author.clone(),
            kind: post.kind.clone(),
            body: post.body.clone(),
            image_blob: None,
            artifact_digests: post.artifact_digests.clone(),
        })
        .collect();
    let active_forks: Vec<StageSwarmFork> = state
        .active_forks
        .values()
        .map(|fork| {
            let fork_title = text!("TasteFork · {}", fork.gate_id.as_str());
            let review_card = build_swarm_visual_review_card(state, Some(&fork_title), None, Some(fork));
            StageSwarmFork {
                fork_id: fork.fork_id.clone(),
                gate_id: fork.gate_id.clone(),
                prompt: fork.prompt.clone(),
                options: fork.options.clone(),
                artifact_digests: fork.artifact_digests.clone(),
                review_card,
            }
        })
        .collect();
    let visual_rounds = project_run_visual_rounds(state);
    let review_card = build_swarm_visual_review_card(state, None, None, None);

    let blueprint = SwarmBlueprint::parse(state.graph.blueprint_name.as_str()).unwrap_or(SwarmBlueprint::Custom);
    let resolved_title = if title.as_str().trim().is_empty() {
        text!("{} · {}", blueprint_display_label(blueprint), state.run_id)
    } else {
        title
    };

    StageSwarmSummary {
        run_id: state.run_id,
        stage: state.stage,
        title: resolved_title,
        goal: state.goal.clone(),
        blueprint,
        graph_version: state.graph.version,
        status,
        pause_reason,
        archived,
        total_turns: state.total_turns,
        rework_rounds,
        max_rework_rounds: state.graph.limits.max_rework_rounds,
        stages,
        nodes,
        edges,
        board,
        suggestions: state.suggestions.clone(),
        active_forks,
        visual_rounds,
        review_card,
        pinned_mounts: state.graph.pinned_mounts.clone(),
    }
}

fn derive_live_stage_status(
    stage_id: &StageId,
    swarm: &SwarmState,
    receipt: Option<&aethereal_bloomery_swarm::StageReceipt>,
) -> Str {
    let mut has_failed = false;
    let mut has_running = false;
    let mut has_waiting = false;
    let mut has_hibernated = false;
    let mut executable_count: usize = 0;
    let mut executable_done: usize = 0;

    for node in &swarm.graph.nodes {
        if node.stage_id != *stage_id {
            continue;
        }
        let phase = swarm.nodes.get(&node.id).map_or(NodePhase::Idle, |rt| rt.phase);
        match phase {
            NodePhase::Failed => has_failed = true,
            NodePhase::Working => has_running = true,
            NodePhase::Waiting => has_waiting = true,
            NodePhase::Hibernated => has_hibernated = true,
            NodePhase::Idle | NodePhase::Queued | NodePhase::Done => {}
        }
        if matches!(node.kind, NodeKind::Worker { .. } | NodeKind::ExpertGate { .. } | NodeKind::Watcher { .. }) {
            executable_count += 1;
            if phase == NodePhase::Done {
                executable_done += 1;
            }
        }
    }

    if has_failed {
        return Str::from_static("failed");
    }
    if has_running {
        return Str::from_static("running");
    }
    if has_waiting {
        return Str::from_static("waiting");
    }
    if has_hibernated {
        return Str::from_static("paused");
    }
    if executable_count > 0 && executable_done == executable_count {
        return Str::from_static("done");
    }
    receipt.map_or_else(|| Str::from_static("idle"), |r| r.status.clone())
}

fn project_stage(stage: &aethereal_bloomery_swarm::Stage, swarm: &SwarmState) -> StageSwarmStage {
    let receipt = swarm.stage_receipts.get(&stage.id);
    let status_text = derive_live_stage_status(&stage.id, swarm, receipt);
    let branch = receipt.and_then(|r| r.branch.clone());
    let summary = receipt.map_or_else(Str::empty, |r| r.summary.clone());
    let rework_rounds = receipt.map_or(0, |r| r.rework_rounds);
    let artifact_digests = receipt.map_or_else(Vec::new, |r| r.artifact_digests.clone());
    let has_gate_verdict = swarm.graph.nodes.iter().any(|node| {
        node.stage_id == stage.id
            && matches!(node.kind, NodeKind::ExpertGate { .. })
            && swarm.gate_verdicts.contains_key(&node.id)
    });
    let review_card = if artifact_digests.is_empty() && !has_gate_verdict {
        None
    } else {
        build_swarm_visual_review_card(swarm, None, Some(&stage.id), None).map(|mut card| {
            let suffix = if card.has_visuals() {
                "Visual Review"
            } else {
                "Critique Review"
            };
            card.title = text!("{} · {suffix}", stage.title.as_str());
            card
        })
    };
    StageSwarmStage {
        id: stage.id.clone(),
        title: stage.title.clone(),
        order: stage.order,
        status: status_text,
        branch,
        summary,
        rework_rounds,
        artifact_digests,
        review_card,
    }
}

fn project_node(node: &Node, state: &SwarmState) -> StageSwarmNode {
    let runtime = state.nodes.get(&node.id);
    let phase = runtime.map_or(NodePhase::Idle, |rt| rt.phase);
    let branch = runtime.and_then(|rt| rt.branch.clone());
    let last_summary = runtime.map_or_else(Str::empty, |rt| rt.last_summary.clone());
    let turns_run = runtime.map_or(0, |rt| rt.turns_run);
    let rework_count = runtime.map_or(0, |rt| rt.rework_count);
    let mut artifact_digests = runtime.map_or_else(Vec::new, |rt| rt.artifact_digests.clone());

    let (kind, target_slice, slot_opt, critique_opt, oracles) = match &node.kind {
        NodeKind::Oracle { oracles } => {
            let labels = oracles.iter().map(|oracle| oracle.label.clone()).collect();
            for oracle in oracles {
                if let Some(digest) = oracle.pinned_digest {
                    if !artifact_digests.contains(&digest) {
                        artifact_digests.push(digest);
                    }
                }
            }
            (StageSwarmNodeKind::Oracle, Str::empty(), None, None, labels)
        }
        NodeKind::Worker { target_slice, slot } => {
            (StageSwarmNodeKind::Worker, target_slice.clone(), Some(slot), None, Vec::new())
        }
        NodeKind::ExpertGate { card, slot } => {
            (StageSwarmNodeKind::ExpertGate, Str::empty(), Some(slot), Some(card), Vec::new())
        }
        NodeKind::Watcher { card, slot } => {
            (StageSwarmNodeKind::Watcher, Str::empty(), Some(slot), Some(card), Vec::new())
        }
        NodeKind::OwnerGate { .. } => (StageSwarmNodeKind::OwnerGate, Str::empty(), None, None, Vec::new()),
        NodeKind::Board => (StageSwarmNodeKind::Board, Str::empty(), None, None, Vec::new()),
    };

    let (provider, model, effort, fence_label, transport_label, is_remote_transport) = slot_opt.map_or_else(
        || (Str::empty(), Str::empty(), Str::empty(), Str::empty(), Str::empty(), false),
        extract_slot_fields,
    );
    let (critique_title, critique_checklist) =
        critique_opt.map_or_else(|| (Str::empty(), Vec::new()), |card| (card.title.clone(), card.checklist.clone()));
    let last_verdict = if kind == StageSwarmNodeKind::ExpertGate {
        infer_verdict_label(&last_summary)
    } else {
        Str::empty()
    };

    StageSwarmNode {
        id: node.id.clone(),
        stage_id: node.stage_id.clone(),
        title: node.title.clone(),
        kind,
        phase,
        branch,
        target_slice,
        provider,
        model,
        effort,
        fence_label,
        critique_title,
        critique_checklist,
        last_verdict,
        last_summary,
        oracles,
        turns_run,
        rework_count,
        artifact_digests: artifact_digests.into_iter().take(MAX_NODE_VISUAL_ROUNDS).collect(),
        visual_rounds: project_node_visual_rounds(node, state),
        transport_label,
        is_remote_transport,
        tool_calls_count: 0,
        active_tool: Str::empty(),
        recent_activity: Vec::new(),
    }
}

fn project_node_visual_rounds(node: &Node, state: &SwarmState) -> Vec<StageSwarmVisualRound> {
    let mut out = Vec::new();
    match &node.kind {
        NodeKind::Oracle { oracles } => {
            for oracle in oracles {
                if let Some(digest) = oracle.pinned_digest {
                    out.push(StageSwarmVisualRound {
                        round: 0,
                        node_id: node.id.clone(),
                        stage_id: node.stage_id.clone(),
                        digest,
                        caption: text!("Oracle · {}", oracle.label.as_str()),
                        badge: Str::from_static("Oracle"),
                    });
                }
            }
        }
        NodeKind::Worker { .. } => {
            let downstream_verdicts: Vec<&aethereal_bloomery_swarm::PanelVerdict> = state
                .graph
                .edges
                .iter()
                .filter(|edge| edge.from == node.id)
                .filter_map(|edge| state.gate_verdicts.get(&edge.to))
                .flatten()
                .collect();
            for (idx, round) in state
                .visual_rounds
                .iter()
                .filter(|round| round.node_id == node.id && !round.artifact_digests.is_empty())
                .enumerate()
            {
                let verdict_opt = downstream_verdicts.get(idx).copied();
                let (badge, verdict_note) = verdict_badge_and_note(round.round, verdict_opt);
                if let Some(digest) = round.artifact_digests.first().copied() {
                    out.push(StageSwarmVisualRound {
                        round: round.round,
                        node_id: node.id.clone(),
                        stage_id: node.stage_id.clone(),
                        digest,
                        caption: text!("{} · R{}{}", node.title.as_str(), round.round, verdict_note.as_str()),
                        badge,
                    });
                }
            }
        }
        NodeKind::ExpertGate { .. } => {
            let history = state.gate_verdicts.get(&node.id).map_or(&[][..], Vec::as_slice);
            let (current_round, prev_round) = select_gate_visual_rounds(state, &node.id);
            for (idx, round) in prev_round.into_iter().chain(current_round).enumerate() {
                let verdict_opt = history.get(idx).or_else(|| history.last());
                let (badge, verdict_note) = verdict_badge_and_note(round.round, verdict_opt);
                if let Some(digest) = round.artifact_digests.first().copied() {
                    out.push(StageSwarmVisualRound {
                        round: round.round,
                        node_id: node.id.clone(),
                        stage_id: node.stage_id.clone(),
                        digest,
                        caption: text!("{} · R{}{}", node.title.as_str(), round.round, verdict_note.as_str()),
                        badge,
                    });
                }
            }
        }
        NodeKind::Watcher { .. } | NodeKind::OwnerGate { .. } | NodeKind::Board => {}
    }
    if out.len() > MAX_NODE_VISUAL_ROUNDS {
        let start = out.len() - MAX_NODE_VISUAL_ROUNDS;
        out.drain(0..start);
    }
    out
}

fn project_run_visual_rounds(state: &SwarmState) -> Vec<StageSwarmVisualRound> {
    let mut out = Vec::new();
    for node in &state.graph.nodes {
        if let NodeKind::Oracle { oracles } = &node.kind {
            for oracle in oracles {
                if let Some(digest) = oracle.pinned_digest {
                    out.push(StageSwarmVisualRound {
                        round: 0,
                        node_id: node.id.clone(),
                        stage_id: node.stage_id.clone(),
                        digest,
                        caption: text!("Oracle Reference · {}", oracle.label.as_str()),
                        badge: Str::from_static("Oracle"),
                    });
                }
            }
        }
    }

    let all_verdicts: Vec<&aethereal_bloomery_swarm::PanelVerdict> =
        state.gate_verdicts.values().flat_map(|list| list.iter()).collect();
    for (round_idx, round) in state.visual_rounds.iter().enumerate() {
        let verdict_opt = all_verdicts.get(round_idx).copied().or_else(|| all_verdicts.last().copied());
        let (badge, verdict_note) = verdict_badge_and_note(round.round, verdict_opt);
        let stage_title = state
            .graph
            .stages
            .iter()
            .find(|stage| stage.id == round.stage_id)
            .map_or(round.stage_id.as_str(), |stage| stage.title.as_str());
        for (view_idx, digest) in round.artifact_digests.iter().enumerate() {
            let caption = if round.artifact_digests.len() > 1 {
                text!("{stage_title} · R{} · View {}{}", round.round, view_idx + 1, verdict_note.as_str())
            } else {
                text!("{stage_title} · R{}{}", round.round, verdict_note.as_str())
            };
            out.push(StageSwarmVisualRound {
                round: round.round,
                node_id: round.node_id.clone(),
                stage_id: round.stage_id.clone(),
                digest: *digest,
                caption,
                badge: badge.clone(),
            });
        }
    }
    if out.len() > MAX_RUN_VISUAL_ROUNDS {
        let start = out.len() - MAX_RUN_VISUAL_ROUNDS;
        out.drain(0..start);
    }
    out
}

fn verdict_badge_and_note(round: u16, verdict: Option<&aethereal_bloomery_swarm::PanelVerdict>) -> (Str, Str) {
    let Some(panel) = verdict else {
        return (text!("R{round}"), Str::empty());
    };
    let label = match panel.kind {
        VerdictKind::Pass => "Pass",
        VerdictKind::Rework => "Rework",
        VerdictKind::Analysis => "Analysis",
        VerdictKind::TasteFork => "TasteFork",
    };
    let note = panel.must_fix.first().map_or_else(
        || text!(" · {label} ({} pass)", panel.pass_votes),
        |first| text!(" · {label}: {}", first.observable_defect.as_str()),
    );
    (text!("R{round} · {label}"), note)
}

fn extract_slot_fields(slot: &SlotConfig) -> (Str, Str, Str, Str, Str, bool) {
    let (provider, transport_label, is_remote) = match &slot.transport {
        SlotTransport::LocalProfile { profile } => (profile.clone(), text!("Local · {}", profile.as_str()), false),
        SlotTransport::RemoteHttp { endpoint, auth_secret } => {
            let label = auth_secret.as_ref().map_or_else(
                || text!("Remote HTTP · {}", endpoint.as_str()),
                |secret| text!("Remote HTTP · {} (secret: {})", endpoint.as_str(), secret.as_str()),
            );
            (endpoint.clone(), label, true)
        }
    };
    let model = if slot.model.as_str().trim().is_empty() {
        Str::from_static("default")
    } else {
        slot.model.clone()
    };
    let effort = if slot.effort.as_str().trim().is_empty() {
        Str::from_static("high")
    } else {
        slot.effort.clone()
    };
    let fence = fence_summary(slot.fence);
    (provider, model, effort, fence, transport_label, is_remote)
}

fn infer_verdict_label(summary: &Str) -> Str {
    let lower = summary.as_str().to_ascii_lowercase();
    if lower.contains("taste") {
        Str::from_static("TasteFork")
    } else if lower.contains("rework") {
        Str::from_static("Rework")
    } else if lower.contains("analysis") {
        Str::from_static("Analysis")
    } else if lower.contains("pass") {
        Str::from_static("Pass")
    } else {
        Str::empty()
    }
}

/// Applies one [`StageSwarmAction`] purely in memory when no host `SwarmDirector` is subscribed (standalone
/// `StageBus` or offscreen `UiSandbox` mode). Returns `true` when `snapshot` changed.
pub fn apply_stage_swarm_action(snapshot: &mut StageSwarmSnapshot, action: &StageSwarmAction) -> bool {
    match action {
        StageSwarmAction::Launch { stage, blueprint, title, goal, branch } => {
            apply_launch_action(snapshot, *stage, *blueprint, title, goal, branch.as_ref())
        }
        StageSwarmAction::Pause { run_id } => apply_pause_action(snapshot, *run_id),
        StageSwarmAction::Resume { run_id } => apply_resume_action(snapshot, *run_id),
        StageSwarmAction::Stop { run_id } => apply_stop_action(snapshot, *run_id),
        StageSwarmAction::PostDirective { run_id, target_node, message } => {
            apply_directive_action(snapshot, *run_id, target_node.as_ref(), message)
        }
        StageSwarmAction::InjectExpertGate { run_id, stage_id, after_node, role } => {
            apply_inject_gate_action(snapshot, *run_id, stage_id, after_node, role)
        }
        StageSwarmAction::UpdateNodeModel { run_id, node_id, provider, model, effort } => {
            apply_update_model_action(snapshot, *run_id, node_id, provider, model, effort)
        }
        StageSwarmAction::ResolveSuggestion { run_id, suggestion_id, resolution } => {
            apply_resolve_suggestion_action(snapshot, *run_id, *suggestion_id, *resolution)
        }
        StageSwarmAction::AnswerTasteFork { run_id, fork_id, choice, approve_advance } => {
            apply_answer_fork_action(snapshot, *run_id, fork_id, choice, *approve_advance)
        }
        StageSwarmAction::ArchiveRun { run_id } => apply_archive_flag(snapshot, *run_id, true),
        StageSwarmAction::UnarchiveRun { run_id } => apply_archive_flag(snapshot, *run_id, false),
        StageSwarmAction::LaunchFulfillmentSwarm { request_id, blueprint } => {
            apply_launch_fulfillment_action(snapshot, *request_id, *blueprint)
        }
        StageSwarmAction::FulfillArtifactRequest { request_id, digest, source_head } => {
            apply_fulfill_request_action(snapshot, *request_id, *digest, source_head.as_ref())
        }
        StageSwarmAction::DeclineArtifactRequest { request_id, reason } => {
            apply_decline_request_action(snapshot, *request_id, reason)
        }
    }
}

fn apply_launch_action(
    snapshot: &mut StageSwarmSnapshot,
    stage: WorkspaceStageId,
    blueprint: SwarmBlueprint,
    title: &Str,
    goal: &Str,
    branch: Option<&HeadRef>,
) -> bool {
    let run_id = snapshot.runs.iter().map(|run| run.run_id).max().unwrap_or(SwarmRunId::new(0)).next();
    let graph = build_blueprint_graph(blueprint, goal.clone(), Vec::new());
    let mut swarm_state = SwarmState::new(graph);
    swarm_state.run_id = run_id;
    swarm_state.stage = stage;
    swarm_state.goal = goal.clone();
    swarm_state.status = RunStatus::Running;

    let resolved_title = if title.as_str().trim().is_empty() {
        text!("{} #{}", blueprint_display_label(blueprint), run_id.raw())
    } else {
        title.clone()
    };
    let mut summary = project_swarm_state(&swarm_state, resolved_title, false);
    let default_branch =
        branch.cloned().unwrap_or_else(|| HeadRef::SwarmWorker { run: run_id, lane: Str::from_static("worker") });
    for node in &mut summary.nodes {
        if node.kind == StageSwarmNodeKind::Worker {
            node.phase = NodePhase::Working;
            node.branch = Some(default_branch.clone());
        }
    }
    if let Some(first_stage) = summary.stages.first_mut() {
        first_stage.status = Str::from_static("working");
        first_stage.branch = Some(default_branch);
    }
    summary.board.push(StageSwarmBoardPost {
        seq: 1,
        author: Str::from_static("director"),
        kind: Str::from_static("launch"),
        body: text!("Swarm launched ({}) · {}", blueprint_display_label(blueprint), goal.as_str()),
        image_blob: None,
        artifact_digests: Vec::new(),
    });
    snapshot.runs.push(summary);
    true
}

fn apply_pause_action(snapshot: &mut StageSwarmSnapshot, run_id: SwarmRunId) -> bool {
    let Some(run) = snapshot.runs.iter_mut().find(|r| r.run_id == run_id) else {
        return false;
    };
    if run.status != StageSwarmStatus::Running {
        return false;
    }
    run.status = StageSwarmStatus::Paused;
    run.pause_reason = Str::from_static("Paused by owner");
    for node in &mut run.nodes {
        if node.phase == NodePhase::Working {
            node.phase = NodePhase::Hibernated;
        }
    }
    true
}

fn apply_resume_action(snapshot: &mut StageSwarmSnapshot, run_id: SwarmRunId) -> bool {
    let Some(run) = snapshot.runs.iter_mut().find(|r| r.run_id == run_id) else {
        return false;
    };
    if run.status != StageSwarmStatus::Paused {
        return false;
    }
    run.status = StageSwarmStatus::Running;
    run.pause_reason = Str::empty();
    for node in &mut run.nodes {
        if node.phase == NodePhase::Hibernated {
            node.phase = NodePhase::Working;
        }
    }
    true
}

fn apply_stop_action(snapshot: &mut StageSwarmSnapshot, run_id: SwarmRunId) -> bool {
    let Some(run) = snapshot.runs.iter_mut().find(|r| r.run_id == run_id) else {
        return false;
    };
    if run.status == StageSwarmStatus::Completed {
        return false;
    }
    run.status = StageSwarmStatus::Completed;
    run.pause_reason = Str::empty();
    for node in &mut run.nodes {
        if matches!(node.phase, NodePhase::Working | NodePhase::Hibernated | NodePhase::Queued) {
            node.phase = NodePhase::Done;
        }
    }
    true
}

fn apply_directive_action(
    snapshot: &mut StageSwarmSnapshot,
    run_id: SwarmRunId,
    target_node: Option<&NodeId>,
    message: &Str,
) -> bool {
    let trimmed = message.as_str().trim();
    if trimmed.is_empty() {
        return false;
    }
    let Some(run) = snapshot.runs.iter_mut().find(|r| r.run_id == run_id) else {
        return false;
    };
    let seq = run.board.last().map_or(1, |post| post.seq.saturating_add(1));
    let body = target_node.map_or_else(|| Str::copy_str(trimmed), |node| text!("@{}: {trimmed}", node.as_str()));
    run.board.push(StageSwarmBoardPost {
        seq,
        author: Str::from_static("owner"),
        kind: Str::from_static("directive"),
        body,
        image_blob: None,
        artifact_digests: Vec::new(),
    });
    true
}

fn apply_inject_gate_action(
    snapshot: &mut StageSwarmSnapshot,
    run_id: SwarmRunId,
    stage_id: &StageId,
    after_node: &NodeId,
    role: &Str,
) -> bool {
    let Some(run) = snapshot.runs.iter_mut().find(|r| r.run_id == run_id) else {
        return false;
    };
    let card = critique_card_for_role(role.as_str());
    let mut gate_num = u64::from(run.graph_version).saturating_add(1);
    let (gate_id, edge_in_id, edge_out_id) = loop {
        let candidate_gate = NodeId(text!("injected-gate-{gate_num}"));
        let candidate_in = EdgeId(text!("edge-in-{gate_num}"));
        let candidate_out = EdgeId(text!("edge-out-{gate_num}"));
        let node_taken = run.nodes.iter().any(|node| node.id == candidate_gate);
        let edge_taken = run.edges.iter().any(|edge| edge.id == candidate_in || edge.id == candidate_out);
        if !node_taken && !edge_taken {
            break (candidate_gate, candidate_in, candidate_out);
        }
        gate_num = gate_num.saturating_add(1);
    };
    let slot = SlotConfig {
        transport: SlotTransport::default(),
        model: Str::from_static("default"),
        effort: Str::from_static("high"),
        fence: card.fence,
    };
    let (provider, model, effort, fence_label, transport_label, is_remote_transport) = extract_slot_fields(&slot);
    run.graph_version = run.graph_version.saturating_add(1);
    run.nodes.push(StageSwarmNode {
        id: gate_id.clone(),
        stage_id: stage_id.clone(),
        title: card.title.clone(),
        kind: StageSwarmNodeKind::ExpertGate,
        phase: NodePhase::Idle,
        branch: None,
        target_slice: Str::empty(),
        provider,
        model,
        effort,
        fence_label,
        critique_title: card.title,
        critique_checklist: card.checklist,
        last_verdict: Str::empty(),
        last_summary: Str::from_static("Injected live via + edge control"),
        oracles: Vec::new(),
        turns_run: 0,
        rework_count: 0,
        artifact_digests: Vec::new(),
        visual_rounds: Vec::new(),
        transport_label,
        is_remote_transport,
        tool_calls_count: 0,
        active_tool: Str::empty(),
        recent_activity: Vec::new(),
    });

    let split_edge =
        run.edges.iter().position(|edge| edge.from == *after_node && edge.condition != EdgeCondition::Rework);
    if let Some(pos) = split_edge {
        let existing = run.edges.remove(pos);
        run.edges.push(StageSwarmEdge {
            id: edge_in_id,
            from: existing.from,
            to: gate_id.clone(),
            condition: existing.condition,
        });
        run.edges.push(StageSwarmEdge {
            id: edge_out_id,
            from: gate_id,
            to: existing.to,
            condition: EdgeCondition::Pass,
        });
    } else {
        run.edges.push(StageSwarmEdge {
            id: edge_in_id,
            from: after_node.clone(),
            to: gate_id,
            condition: EdgeCondition::Always,
        });
    }
    true
}

fn apply_update_model_action(
    snapshot: &mut StageSwarmSnapshot,
    run_id: SwarmRunId,
    node_id: &NodeId,
    provider: &Str,
    model: &Str,
    effort: &Str,
) -> bool {
    let Some(run) = snapshot.runs.iter_mut().find(|r| r.run_id == run_id) else {
        return false;
    };
    let Some(node) = run.nodes.iter_mut().find(|n| n.id == *node_id) else {
        return false;
    };
    node.provider = provider.clone();
    node.model = model.clone();
    node.effort = effort.clone();
    run.graph_version = run.graph_version.saturating_add(1);
    true
}

fn apply_resolve_suggestion_action(
    snapshot: &mut StageSwarmSnapshot,
    run_id: SwarmRunId,
    suggestion_id: SuggestionId,
    resolution: SuggestionResolution,
) -> bool {
    let Some(run) = snapshot.runs.iter_mut().find(|r| r.run_id == run_id) else {
        return false;
    };
    let Some(suggestion) = run.suggestions.iter_mut().find(|item| item.suggestion_id == suggestion_id) else {
        return false;
    };
    let next_status = match resolution {
        SuggestionResolution::Promoted => SuggestionStatus::Promoted,
        SuggestionResolution::Dismissed => SuggestionStatus::Dismissed,
    };
    if suggestion.status == next_status {
        return false;
    }
    suggestion.status = next_status;
    true
}

fn apply_answer_fork_action(
    snapshot: &mut StageSwarmSnapshot,
    run_id: SwarmRunId,
    fork_id: &TasteForkId,
    choice: &Str,
    approve_advance: bool,
) -> bool {
    let Some(run) = snapshot.runs.iter_mut().find(|r| r.run_id == run_id) else {
        return false;
    };
    let before = run.active_forks.len();
    run.active_forks.retain(|fork| fork.fork_id != *fork_id);
    if run.active_forks.len() == before {
        return false;
    }
    let seq = run.board.last().map_or(1, |post| post.seq.saturating_add(1));
    let verb = if approve_advance {
        "Approved"
    } else {
        "Rework"
    };
    run.board.push(StageSwarmBoardPost {
        seq,
        author: Str::from_static("owner"),
        kind: Str::from_static("taste-fork"),
        body: text!("{verb} fork {fork_id}: {}", choice.as_str()),
        image_blob: None,
        artifact_digests: Vec::new(),
    });
    if run.status == StageSwarmStatus::Paused {
        run.status = StageSwarmStatus::Running;
        run.pause_reason = Str::empty();
    }
    true
}

fn apply_archive_flag(snapshot: &mut StageSwarmSnapshot, run_id: SwarmRunId, archived: bool) -> bool {
    let Some(run) = snapshot.runs.iter_mut().find(|r| r.run_id == run_id) else {
        return false;
    };
    if run.archived == archived {
        return false;
    }
    run.archived = archived;
    true
}

/// Returns the short category label for an Advisor Suggestion Table row.
#[must_use]
pub const fn suggestion_category_label(category: SuggestionCategory) -> &'static str {
    match category {
        SuggestionCategory::Perf => "Perf",
        SuggestionCategory::Boilerplate => "Boilerplate",
        SuggestionCategory::Simplify => "Simplify",
        SuggestionCategory::Consistency => "Consistency",
    }
}

fn apply_launch_fulfillment_action(
    snapshot: &mut StageSwarmSnapshot,
    request_id: ArtifactRequestId,
    blueprint: SwarmBlueprint,
) -> bool {
    let Some(req_idx) = snapshot.artifact_requests.iter().position(|r| r.request_id == request_id) else {
        return false;
    };
    let req = snapshot.artifact_requests[req_idx].clone();
    if req.status != StageArtifactRequestStatus::Pending {
        return false;
    }
    let title = text!("Fulfill · {}", req.request_id);
    let goal = req.specification.clone();
    let launched =
        apply_launch_action(snapshot, WorkspaceStageId::Project(req.target_project), blueprint, &title, &goal, None);
    if !launched {
        return false;
    }
    let run_id = snapshot.runs.last().map(|r| r.run_id);
    if let Some(entry) = snapshot.artifact_requests.get_mut(req_idx) {
        entry.status = StageArtifactRequestStatus::InProgress;
        entry.fulfillment_run_id = run_id;
    }
    true
}

fn apply_fulfill_request_action(
    snapshot: &mut StageSwarmSnapshot,
    request_id: ArtifactRequestId,
    digest: Digest,
    source_head: Option<&HeadRef>,
) -> bool {
    let Some(req) = snapshot.artifact_requests.iter_mut().find(|r| r.request_id == request_id) else {
        return false;
    };
    req.status = StageArtifactRequestStatus::Fulfilled;
    req.fulfilled_digest = Some(digest);
    if let Some(head) = source_head {
        req.source_head = Some(head.clone());
    }
    let source_run_id = req.source_run_id;
    let target_project = req.target_project;
    let mount_path = req.mount_path.clone().unwrap_or_else(|| req.request_id.default_mount_path());
    let short = short_digest_hex(digest);
    if let Some(run) = snapshot.runs.iter_mut().find(|r| r.run_id == source_run_id) {
        run.status = StageSwarmStatus::Running;
        run.pause_reason = Str::empty();
        run.pinned_mounts.retain(|m| m.mount_path != mount_path);
        run.pinned_mounts.push(PinnedMount::tree(mount_path.clone(), target_project, None, digest));
        let seq = run.board.last().map_or(1, |p| p.seq.saturating_add(1));
        run.board.push(StageSwarmBoardPost {
            seq,
            author: Str::from_static("director"),
            kind: Str::from_static("artifact"),
            body: text!(
                "Fulfilled federated artifact {} from {} (pinned {} at {})",
                request_id,
                target_project,
                short.as_str(),
                mount_path.as_str()
            ),
            image_blob: None,
            artifact_digests: Vec::new(),
        });
    }
    true
}

fn apply_decline_request_action(
    snapshot: &mut StageSwarmSnapshot,
    request_id: ArtifactRequestId,
    reason: &Str,
) -> bool {
    let Some(req) = snapshot.artifact_requests.iter_mut().find(|r| r.request_id == request_id) else {
        return false;
    };
    req.status = StageArtifactRequestStatus::Declined;
    req.decline_reason = Some(reason.clone());
    let source_run_id = req.source_run_id;
    let target_project = req.target_project;
    if let Some(run) = snapshot.runs.iter_mut().find(|r| r.run_id == source_run_id) {
        let seq = run.board.last().map_or(1, |p| p.seq.saturating_add(1));
        run.board.push(StageSwarmBoardPost {
            seq,
            author: Str::from_static("director"),
            kind: Str::from_static("artifact"),
            body: text!("Declined federated artifact {} from {}: {}", request_id, target_project, reason.as_str()),
            image_blob: None,
            artifact_digests: Vec::new(),
        });
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use aethereal_bloomery_swarm::{SwarmEvent, SwarmRunStarted, advance};

    #[test]
    fn project_stage_derives_live_status_from_child_node_phases_and_preserves_blueprint() {
        // Catches Stage headers staying stuck at `idle` while child nodes are running/failed/waiting/paused/done,
        // and starter blueprints projecting as `Custom` due to capitalized `blueprint_name`.
        let graph = council(Vec::new());
        let mut state = SwarmState::new(graph.clone());
        let _ = advance(
            &mut state,
            &SwarmEvent::RunStarted(SwarmRunStarted {
                run_id: SwarmRunId::new(1),
                stage: WorkspaceStageId::Project(ProjectId::new(1)),
                goal: Str::from_static("Audit swarm runtime"),
                graph,
            }),
        );

        let running_proj = project_swarm_state(&state, Str::empty(), false);
        assert_eq!(running_proj.blueprint, SwarmBlueprint::Council);
        assert_eq!(running_proj.stages[0].status.as_str(), "running");
        assert_eq!(running_proj.stages[1].status.as_str(), "idle");

        state.nodes.get_mut(&NodeId::from_static("read-only-lenses")).expect("lenses").phase = NodePhase::Waiting;
        let waiting_proj = project_swarm_state(&state, Str::empty(), false);
        assert_eq!(waiting_proj.stages[0].status.as_str(), "waiting");

        state.nodes.get_mut(&NodeId::from_static("read-only-lenses")).expect("lenses").phase = NodePhase::Hibernated;
        let paused_proj = project_swarm_state(&state, Str::empty(), false);
        assert_eq!(paused_proj.stages[0].status.as_str(), "paused");

        state.nodes.get_mut(&NodeId::from_static("read-only-lenses")).expect("lenses").phase = NodePhase::Failed;
        let failed_proj = project_swarm_state(&state, Str::empty(), false);
        assert_eq!(failed_proj.stages[0].status.as_str(), "failed");

        state.nodes.get_mut(&NodeId::from_static("read-only-lenses")).expect("lenses").phase = NodePhase::Done;
        let done_proj = project_swarm_state(&state, Str::empty(), false);
        assert_eq!(done_proj.stages[0].status.as_str(), "done");
    }
}
