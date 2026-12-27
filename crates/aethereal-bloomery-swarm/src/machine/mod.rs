//! Pure sans-I/O deterministic state machine folding [`SwarmEvent`]s into [`SwarmState`] and emitting host
//! [`SwarmEffect`]s (Bloomery ADR-0006).

mod mutations;
#[cfg(test)]
mod tests;

use self::mutations::{flush_ready_mutations, handle_graph_mutation};
use crate::critique::{InfoFence, PanelVerdict, VerdictKind};
use crate::events::{
    NodePhase, PauseReason, SuggestionCategory, SuggestionResolution, SuggestionStatus, SwarmArtifactRequested,
    SwarmBoardPosted, SwarmEffect, SwarmEvent, SwarmHeadAdvanced, SwarmNodeTransitioned, SwarmRunCompleted,
    SwarmRunStarted, SwarmSuggestionProposed, SwarmSuggestionResolved, SwarmTasteForkAnswered, SwarmTasteForkRaised,
    SwarmVerdictRecorded,
};
use crate::graph::{
    EdgeCondition, NodeId, NodeKind, OracleRef, PausePolicy, SlotConfig, StageId, SwarmGraph, SwarmGraphOp,
};
use crate::mounts::PinnedMount;
use crate::visual::{
    VisualRound, build_parity_gate_directive, build_visual_gate_directive, graph_has_visual_or_metric_oracles,
    parse_metric_readouts, select_gate_visual_rounds,
};
use aethereal_data::{Digest, Plain, Str, text};
use alloc::collections::{BTreeMap, BTreeSet};
use alloc::vec::Vec;
use core::mem;

/// Top-level lifecycle state of a swarm run.
#[derive(Debug, Clone, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.swarm.run_status")]
pub enum RunStatus {
    /// No run started yet.
    #[default]
    Idle,
    /// Graph is actively executing and routing turns.
    Running,
    /// Run is paused and active slots have been hibernated.
    Paused(PauseReason),
    /// Run finished cleanly or was stopped permanently.
    Completed,
}

/// Runtime telemetry tracked per node inside [`SwarmState`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.swarm.node_runtime_state")]
pub struct NodeRuntimeState {
    /// Current node lifecycle phase.
    pub phase: NodePhase,
    /// Most recent isolated branch ref produced by this node.
    pub branch: Option<Str>,
    /// Most recent outcome summary string.
    pub last_summary: Str,
    /// Total turns completed on this node.
    pub turns_run: u32,
    /// Rework loops routed into this node.
    pub rework_count: u16,
    /// Artifact digests emitted by this node (for inline timeline thumbnails and Gallery).
    pub artifact_digests: Vec<Digest>,
}

/// Concise rollup of what a [`crate::graph::Stage`] produced (rendered in Desk's Stage Outcome cards).
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.swarm.stage_receipt")]
pub struct StageReceipt {
    /// Stage identifier.
    pub stage_id: StageId,
    /// Current short status label (`"idle"`, `"working"`, `"rework"`, `"pass"`, `"taste-fork"`).
    pub status: Str,
    /// Most recent branch produced by workers in this stage.
    pub branch: Option<Str>,
    /// Short outcome summary.
    pub summary: Str,
    /// Visual or build artifact digests emitted by this stage.
    pub artifact_digests: Vec<Digest>,
    /// Number of rework rounds recorded in this stage.
    pub rework_rounds: u16,
}

/// One deduplicated row inside the background `Watcher` Advisor Table.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.swarm.suggestion_record")]
pub struct SuggestionRecord {
    /// Unique suggestion id.
    pub suggestion_id: Str,
    /// Category column.
    pub category: SuggestionCategory,
    /// Normalized deduplication key paired with `category`.
    pub dedupe_key: Str,
    /// Concise suggestion title.
    pub title: Str,
    /// File path or symbol location.
    pub location: Str,
    /// Short rationale.
    pub rationale: Str,
    /// Current status (`Open`, `Promoted`, or `Dismissed`).
    pub status: SuggestionStatus,
}

/// Deferred live topology mutation waiting for in-flight workers to finish their current turn.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.swarm.pending_mutation")]
pub struct PendingMutation {
    /// Atomic mutation batch waiting for safe-point application.
    pub ops: Vec<SwarmGraphOp>,
    /// Worker nodes whose active turn blocked immediate application.
    pub waiting_on: Vec<NodeId>,
}

/// Cross-project Federated Artifact Request tracked without touching the remote project's tree.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.swarm.artifact_wait")]
pub struct ArtifactWait {
    /// Unique request id.
    pub request_id: Str,
    /// Worker node parked on this artifact.
    pub requesting_node: NodeId,
    /// Target isolated project id.
    pub target_project: Str,
    /// Specification and oracle bounds.
    pub specification: Str,
    /// Fulfilled BLAKE3 digest once published by the target project.
    pub fulfilled_digest: Option<Digest>,
    /// Structured oracle constraints requested from the target project.
    pub oracle_constraints: Vec<Str>,
    /// Optional local mount path for the read-only pinned `BranchLink`.
    pub mount_path: Option<Str>,
    /// Optional upstream Journal head symbol reported on fulfillment.
    pub source_head: Option<Str>,
}

/// Complete foldable state of one project-scoped swarm run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SwarmState {
    /// Active run identifier.
    pub run_id: Str,
    /// Owning isolated project / `StageAgentScope` id.
    pub project_id: Str,
    /// Run goal text.
    pub goal: Str,
    /// Active versioned swarm topology.
    pub graph: SwarmGraph,
    /// Top-level lifecycle status.
    pub status: RunStatus,
    /// Total agent turns dispatched across the run.
    pub total_turns: u32,
    /// Per-node runtime states.
    pub nodes: BTreeMap<NodeId, NodeRuntimeState>,
    /// Per-stage summary receipts.
    pub stage_receipts: BTreeMap<StageId, StageReceipt>,
    /// Chronological Swarm Board posts.
    pub board: Vec<SwarmBoardPosted>,
    /// Deduplicated background `Watcher` suggestion rows.
    pub suggestions: Vec<SuggestionRecord>,
    /// Live graph mutations queued for turn-boundary safe-points.
    pub pending_mutations: Vec<PendingMutation>,
    /// Waiting `TasteFork` cards indexed by `fork_id`.
    pub active_forks: BTreeMap<Str, SwarmTasteForkRaised>,
    /// Outbound cross-project `ArtifactRequest`s indexed by `request_id`.
    pub artifact_waits: BTreeMap<Str, ArtifactWait>,
    /// Prompts queued behind `max_concurrent_sessions` or while paused.
    pub queued_prompts: Vec<(NodeId, Str)>,
    /// Last monotonic host timestamp (millis) when background `Watcher` waves ran.
    pub last_watcher_wave_millis: Option<u64>,
    /// Nodes for which `SpawnAcpSlot` has already been emitted.
    pub spawned_slots: BTreeSet<NodeId>,
    /// Ordered per-round visual artifact and metric submissions across the run (`R1`, `R2`, ...).
    pub visual_rounds: Vec<VisualRound>,
    /// Historical aggregated verdicts recorded per `ExpertGate` node (enabling `ChecklistDelta` on Round 2+).
    pub gate_verdicts: BTreeMap<NodeId, Vec<PanelVerdict>>,
}

impl SwarmState {
    /// Creates an empty idle state seeded with `graph`.
    #[must_use]
    pub fn new(graph: SwarmGraph) -> Self {
        Self {
            run_id: Str::from_static(""),
            project_id: Str::from_static(""),
            goal: Str::from_static(""),
            graph,
            status: RunStatus::Idle,
            total_turns: 0,
            nodes: BTreeMap::new(),
            stage_receipts: BTreeMap::new(),
            board: Vec::new(),
            suggestions: Vec::new(),
            pending_mutations: Vec::new(),
            active_forks: BTreeMap::new(),
            artifact_waits: BTreeMap::new(),
            queued_prompts: Vec::new(),
            last_watcher_wave_millis: None,
            spawned_slots: BTreeSet::new(),
            visual_rounds: Vec::new(),
            gate_verdicts: BTreeMap::new(),
        }
    }

    /// Count of suggestions currently marked [`SuggestionStatus::Open`].
    #[must_use]
    pub fn open_suggestion_count(&self) -> usize {
        self.suggestions.iter().filter(|item| item.status == SuggestionStatus::Open).count()
    }

    /// Count of suggestions currently marked [`SuggestionStatus::Dismissed`].
    #[must_use]
    pub fn dismissed_suggestion_count(&self) -> usize {
        self.suggestions.iter().filter(|item| item.status == SuggestionStatus::Dismissed).count()
    }

    /// Count of currently active (`Working`) ACP nodes.
    #[must_use]
    pub fn active_session_count(&self) -> usize {
        self.nodes.values().filter(|runtime| runtime.phase == NodePhase::Working).count()
    }
}

/// Pure deterministic transition function folding `event` into `state` and returning host [`SwarmEffect`]s.
#[must_use]
pub fn advance(state: &mut SwarmState, event: &SwarmEvent) -> Vec<SwarmEffect> {
    let mut effects = Vec::new();
    match event {
        SwarmEvent::RunStarted(started) => on_run_started(state, started, &mut effects),
        SwarmEvent::GraphMutated(mutation) => handle_graph_mutation(state, mutation, &mut effects),
        SwarmEvent::NodeTransitioned(transition) => on_node_transitioned(state, transition, &mut effects),
        SwarmEvent::BoardPosted(post) => state.board.push(post.clone()),
        SwarmEvent::VerdictRecorded(recorded) => on_verdict_recorded(state, recorded, &mut effects),
        SwarmEvent::SuggestionProposed(proposed) => on_suggestion_proposed(state, proposed),
        SwarmEvent::SuggestionResolved(resolved) => on_suggestion_resolved(state, resolved, &mut effects),
        SwarmEvent::TasteForkRaised(fork) => on_taste_fork_raised(state, fork, &mut effects),
        SwarmEvent::TasteForkAnswered(answered) => on_taste_fork_answered(state, answered, &mut effects),
        SwarmEvent::ArtifactRequested(request) => on_artifact_requested(state, request, &mut effects),
        SwarmEvent::RunPaused(paused) => pause_run(state, paused.reason.clone(), &mut effects),
        SwarmEvent::RunResumed(_) => on_run_resumed(state, &mut effects),
        SwarmEvent::RunCompleted(completed) => on_run_completed(state, completed, &mut effects),
        SwarmEvent::HeadAdvanced(head) => on_head_advanced(state, head, &mut effects),
    }
    effects
}

fn on_run_started(state: &mut SwarmState, started: &SwarmRunStarted, effects: &mut Vec<SwarmEffect>) {
    if started.graph.validate().is_err() {
        return;
    }

    state.run_id = started.run_id.clone();
    state.project_id = started.project_id.clone();
    state.goal = started.goal.clone();
    state.graph = started.graph.clone();
    state.status = RunStatus::Running;
    state.total_turns = 0;
    state.nodes.clear();
    state.stage_receipts.clear();
    state.pending_mutations.clear();
    state.active_forks.clear();
    state.artifact_waits.clear();
    state.queued_prompts.clear();
    state.spawned_slots.clear();
    state.visual_rounds.clear();
    state.gate_verdicts.clear();

    for stage in &state.graph.stages {
        state.stage_receipts.insert(
            stage.id.clone(),
            StageReceipt {
                stage_id: stage.id.clone(),
                status: text!("idle"),
                branch: None,
                summary: Str::from_static(""),
                artifact_digests: Vec::new(),
                rework_rounds: 0,
            },
        );
    }
    for node in &state.graph.nodes {
        state.nodes.insert(node.id.clone(), NodeRuntimeState::default());
    }

    let entry_targets = find_entry_nodes(&state.graph);
    let directive = started.goal.clone();
    for target in entry_targets {
        dispatch_or_queue_node(state, &target, directive.clone(), effects);
    }
}

fn find_entry_nodes(graph: &SwarmGraph) -> Vec<NodeId> {
    let mut entries = Vec::new();
    for node in &graph.nodes {
        if matches!(node.kind, NodeKind::Oracle { .. }) {
            for edge in graph.outgoing(&node.id, EdgeCondition::Always) {
                if !entries.contains(&edge.to) {
                    entries.push(edge.to.clone());
                }
            }
        }
    }
    if entries.is_empty() {
        for node in &graph.nodes {
            if matches!(node.kind, NodeKind::Worker { .. }) {
                entries.push(node.id.clone());
                break;
            }
        }
    }
    entries
}

fn on_node_transitioned(state: &mut SwarmState, transition: &SwarmNodeTransitioned, effects: &mut Vec<SwarmEffect>) {
    let stage_id = state.graph.node(&transition.node_id).map(|node| node.stage_id.clone());
    let is_worker =
        state.graph.node(&transition.node_id).is_some_and(|node| matches!(node.kind, NodeKind::Worker { .. }));

    let entry = state.nodes.entry(transition.node_id.clone()).or_default();
    entry.phase = transition.phase;
    if transition.branch.is_some() {
        entry.branch.clone_from(&transition.branch);
    }
    if !transition.summary.is_empty() {
        entry.last_summary = transition.summary.clone();
    }
    if transition.phase == NodePhase::Done {
        entry.turns_run = entry.turns_run.saturating_add(1);
    }
    for digest in &transition.artifact_digests {
        if !entry.artifact_digests.contains(digest) {
            entry.artifact_digests.push(*digest);
        }
    }

    if let Some(stage_id) = stage_id {
        let parsed_metrics = parse_metric_readouts(transition.summary.as_str());
        if !transition.artifact_digests.is_empty() || !parsed_metrics.is_empty() {
            let prior_count = state.visual_rounds.iter().filter(|round| round.node_id == transition.node_id).count();
            let round_number = u16::try_from(prior_count.saturating_add(1)).unwrap_or(u16::MAX);
            state.visual_rounds.push(VisualRound {
                round: round_number,
                node_id: transition.node_id.clone(),
                stage_id: stage_id.clone(),
                artifact_digests: transition.artifact_digests.clone(),
                summary: transition.summary.clone(),
                metrics: parsed_metrics,
            });
        }
        if let Some(receipt) = state.stage_receipts.get_mut(&stage_id) {
            receipt.status = match transition.phase {
                NodePhase::Working => text!("working"),
                NodePhase::Done => text!("done"),
                NodePhase::Waiting => text!("waiting"),
                NodePhase::Hibernated => text!("hibernated"),
                NodePhase::Failed => text!("failed"),
                NodePhase::Idle | NodePhase::Queued => receipt.status.clone(),
            };
            if transition.branch.is_some() {
                receipt.branch.clone_from(&transition.branch);
            }
            if !transition.summary.is_empty() {
                receipt.summary = transition.summary.clone();
            }
            for digest in &transition.artifact_digests {
                if !receipt.artifact_digests.contains(digest) {
                    receipt.artifact_digests.push(*digest);
                }
            }
        }
    }

    if transition.phase != NodePhase::Working {
        flush_ready_mutations(state);
    }

    if state.status != RunStatus::Running {
        return;
    }

    if is_worker && transition.phase == NodePhase::Done {
        let outgoing: Vec<NodeId> = state
            .graph
            .outgoing(&transition.node_id, EdgeCondition::Always)
            .into_iter()
            .map(|e| e.to.clone())
            .collect();
        let handoff = if transition.summary.is_empty() {
            text!("Evaluate worker submission")
        } else {
            transition.summary.clone()
        };
        for target in outgoing {
            route_into_target(state, &target, &transition.node_id, handoff.clone(), effects);
        }
    }

    drain_queued_prompts(state, effects);
}

fn on_verdict_recorded(state: &mut SwarmState, recorded: &SwarmVerdictRecorded, effects: &mut Vec<SwarmEffect>) {
    state.gate_verdicts.entry(recorded.gate_id.clone()).or_default().push(recorded.verdict.clone());
    let evaluated_digests = select_gate_visual_rounds(state, &recorded.gate_id)
        .0
        .map_or_else(Vec::new, |round| round.artifact_digests.clone());
    let verdict_summary = format_verdict_summary(&recorded.verdict);
    if let Some(runtime) = state.nodes.get_mut(&recorded.gate_id) {
        runtime.phase = NodePhase::Done;
        runtime.turns_run = runtime.turns_run.saturating_add(1);
        runtime.last_summary = verdict_summary;
        for digest in evaluated_digests {
            if !runtime.artifact_digests.contains(&digest) {
                runtime.artifact_digests.push(digest);
            }
        }
    }
    flush_ready_mutations(state);

    let stage_id = state.graph.node(&recorded.gate_id).map(|node| node.stage_id.clone());
    if let Some(stage_id) = stage_id {
        if let Some(receipt) = state.stage_receipts.get_mut(&stage_id) {
            receipt.status = match recorded.verdict.kind {
                VerdictKind::Pass => text!("pass"),
                VerdictKind::Rework => {
                    receipt.rework_rounds = receipt.rework_rounds.saturating_add(1);
                    text!("rework")
                }
                VerdictKind::Analysis => text!("analysis"),
                VerdictKind::TasteFork => text!("taste-fork"),
            };
        }
    }

    if state.status != RunStatus::Running {
        return;
    }

    match recorded.verdict.kind {
        VerdictKind::Pass => {
            if state.graph.pause_policy == PausePolicy::EveryRound {
                pause_run(state, PauseReason::RoundCheckpoint { gate_id: recorded.gate_id.clone() }, effects);
                return;
            }
            let targets: Vec<NodeId> = state
                .graph
                .outgoing(&recorded.gate_id, EdgeCondition::Pass)
                .into_iter()
                .map(|e| e.to.clone())
                .collect();
            let directive = text!("Gate passed");
            for target in targets {
                route_into_target(state, &target, &recorded.gate_id, directive.clone(), effects);
            }
        }
        VerdictKind::Rework => {
            let targets: Vec<NodeId> = state
                .graph
                .outgoing(&recorded.gate_id, EdgeCondition::Rework)
                .into_iter()
                .map(|e| e.to.clone())
                .collect();
            let directive = format_rework_directive(&recorded.verdict);
            for target in targets {
                let next_rework = state.nodes.entry(target.clone()).or_default().rework_count.saturating_add(1);
                if let Some(runtime) = state.nodes.get_mut(&target) {
                    runtime.rework_count = next_rework;
                }
                if next_rework > state.graph.limits.max_rework_rounds {
                    pause_run(state, PauseReason::ReworkLimitReached { node_id: target }, effects);
                    return;
                }
                dispatch_or_queue_node(state, &target, directive.clone(), effects);
            }
        }
        VerdictKind::Analysis => {
            let targets: Vec<NodeId> = state
                .graph
                .outgoing(&recorded.gate_id, EdgeCondition::Analysis)
                .into_iter()
                .map(|e| e.to.clone())
                .collect();
            let directive = format_rework_directive(&recorded.verdict);
            for target in targets {
                route_into_target(state, &target, &recorded.gate_id, directive.clone(), effects);
            }
        }
        VerdictKind::TasteFork => {
            let fork_id = text!("fork-{}-{}", recorded.gate_id.as_str(), state.total_turns);
            let reason = PauseReason::TasteFork { fork_id };
            pause_run(state, reason, effects);
        }
    }

    drain_queued_prompts(state, effects);
}

fn route_into_target(
    state: &mut SwarmState,
    target: &NodeId,
    source: &NodeId,
    directive: Str,
    effects: &mut Vec<SwarmEffect>,
) {
    let Some(node) = state.graph.node(target).cloned() else {
        return;
    };
    match node.kind {
        NodeKind::OwnerGate { enqueues_patch } => {
            if let Some(runtime) = state.nodes.get_mut(target) {
                runtime.phase = NodePhase::Waiting;
            }
            if enqueues_patch {
                let branch = find_latest_branch(state, source);
                effects.push(SwarmEffect::EnqueuePatch { stage_id: node.stage_id, branch, summary: directive.clone() });
            }
            effects.push(SwarmEffect::NotifyOwner { title: node.title, detail: directive });
        }
        NodeKind::Worker { .. } => {
            dispatch_or_queue_node(state, target, directive, effects);
        }
        NodeKind::ExpertGate { slot, .. } => {
            let resolved_directive = if slot.fence == InfoFence::VisualOnly {
                build_visual_gate_directive(state, target)
            } else if !state.visual_rounds.is_empty() || graph_has_visual_or_metric_oracles(&state.graph) {
                build_parity_gate_directive(state, target, directive.as_str())
            } else {
                directive
            };
            dispatch_or_queue_node(state, target, resolved_directive, effects);
        }
        NodeKind::Oracle { .. } | NodeKind::Watcher { .. } | NodeKind::Board => {}
    }
}

fn find_latest_branch(state: &SwarmState, preferred: &NodeId) -> Option<Str> {
    if let Some(branch) = state.nodes.get(preferred).and_then(|runtime| runtime.branch.clone()) {
        return Some(branch);
    }
    for edge in &state.graph.edges {
        if &edge.to == preferred {
            if let Some(branch) = state.nodes.get(&edge.from).and_then(|runtime| runtime.branch.clone()) {
                return Some(branch);
            }
        }
    }
    state.nodes.values().find_map(|runtime| runtime.branch.clone())
}

fn format_verdict_summary(verdict: &PanelVerdict) -> Str {
    match verdict.kind {
        VerdictKind::Pass => text!("Pass ({} pass)", verdict.pass_votes),
        VerdictKind::Rework => {
            text!("Rework ({} pass / {} rework)", verdict.pass_votes, verdict.rework_votes)
        }
        VerdictKind::Analysis => text!("Analysis ({} findings)", verdict.must_fix.len()),
        VerdictKind::TasteFork => text!(
            "TasteFork ({} pass / {} rework / {} split)",
            verdict.pass_votes,
            verdict.rework_votes,
            verdict.taste_fork_votes
        ),
    }
}

fn format_rework_directive(verdict: &PanelVerdict) -> Str {
    if verdict.must_fix.is_empty() {
        return text!("Address reviewer findings and preserve verified traits");
    }
    let first = &verdict.must_fix[0];
    text!(
        "REWORK ({} items): [{}] {} -> {}",
        verdict.must_fix.len(),
        first.location.as_str(),
        first.observable_defect.as_str(),
        first.concrete_fix_target.as_str()
    )
}

fn on_suggestion_proposed(state: &mut SwarmState, proposed: &SwarmSuggestionProposed) {
    let normalized_key = proposed.dedupe_key.trim().to_ascii_lowercase();
    if let Some(existing) = state
        .suggestions
        .iter_mut()
        .find(|item| item.category == proposed.category && item.dedupe_key == normalized_key)
    {
        if existing.status == SuggestionStatus::Open {
            existing.title = proposed.title.clone();
            existing.location = proposed.location.clone();
            existing.rationale = proposed.rationale.clone();
        }
        return;
    }

    state.suggestions.push(SuggestionRecord {
        suggestion_id: proposed.suggestion_id.clone(),
        category: proposed.category,
        dedupe_key: normalized_key,
        title: proposed.title.clone(),
        location: proposed.location.clone(),
        rationale: proposed.rationale.clone(),
        status: SuggestionStatus::Open,
    });
}

fn on_suggestion_resolved(state: &mut SwarmState, resolved: &SwarmSuggestionResolved, effects: &mut Vec<SwarmEffect>) {
    let mut promoted_directive: Option<Str> = None;
    for item in &mut state.suggestions {
        if item.suggestion_id == resolved.suggestion_id {
            match resolved.action {
                SuggestionResolution::Dismissed => {
                    item.status = SuggestionStatus::Dismissed;
                }
                SuggestionResolution::Promoted => {
                    item.status = SuggestionStatus::Promoted;
                    promoted_directive =
                        Some(text!("Promoted suggestion [{}]: {}", item.location.as_str(), item.title.as_str()));
                }
            }
            break;
        }
    }

    if let Some(directive) = promoted_directive {
        let target = resolved.target_worker.clone().or_else(|| {
            state
                .graph
                .nodes
                .iter()
                .find(|node| matches!(node.kind, NodeKind::Worker { .. }))
                .map(|node| node.id.clone())
        });
        if let Some(worker_id) = target {
            dispatch_or_queue_node(state, &worker_id, directive, effects);
        }
    }
}

fn on_taste_fork_raised(state: &mut SwarmState, fork: &SwarmTasteForkRaised, effects: &mut Vec<SwarmEffect>) {
    state.active_forks.insert(fork.fork_id.clone(), fork.clone());
    pause_run(state, PauseReason::TasteFork { fork_id: fork.fork_id.clone() }, effects);
}

fn on_taste_fork_answered(state: &mut SwarmState, answered: &SwarmTasteForkAnswered, effects: &mut Vec<SwarmEffect>) {
    let Some(fork) = state.active_forks.remove(&answered.fork_id) else {
        return;
    };
    state.status = RunStatus::Running;

    let condition = if answered.approve_advance {
        EdgeCondition::Pass
    } else {
        EdgeCondition::Rework
    };
    let targets: Vec<NodeId> =
        state.graph.outgoing(&fork.gate_id, condition).into_iter().map(|e| e.to.clone()).collect();
    let directive = text!("Owner TasteFork choice: {}", answered.choice.as_str());
    for target in targets {
        route_into_target(state, &target, &fork.gate_id, directive.clone(), effects);
    }
    drain_queued_prompts(state, effects);
}

fn on_artifact_requested(state: &mut SwarmState, request: &SwarmArtifactRequested, effects: &mut Vec<SwarmEffect>) {
    if let Some(digest) = request.fulfilled_digest {
        let mut resolved_mount = request.mount_path.clone();
        if let Some(wait) = state.artifact_waits.get_mut(&request.request_id) {
            wait.fulfilled_digest = Some(digest);
            if request.source_head.is_some() {
                wait.source_head.clone_from(&request.source_head);
            }
            if resolved_mount.is_none() {
                resolved_mount.clone_from(&wait.mount_path);
            }
        }
        for node in &mut state.graph.nodes {
            if let NodeKind::Oracle { oracles } = &mut node.kind {
                oracles.push(OracleRef::pinned(request.specification.clone(), request.target_project.clone(), digest));
                break;
            }
        }
        let mount_path = resolved_mount.unwrap_or_else(|| text!("mounts/{}", request.request_id.as_str()));
        let source_head = request.source_head.clone().unwrap_or_else(|| request.target_project.clone());
        let mount = PinnedMount::tree(mount_path.clone(), source_head, None, digest);
        if mount.validate().is_ok() {
            state.graph.pinned_mounts.retain(|existing| existing.mount_path != mount_path);
            state.graph.pinned_mounts.push(mount);
        }
        if matches!(
            &state.status,
            RunStatus::Paused(PauseReason::AwaitingFederatedArtifact { request_id }) if request_id == &request.request_id
        ) {
            state.status = RunStatus::Running;
        }
        let directive = text!(
            "Federated artifact {} fulfilled from {} (pinned read-only at {})",
            request.request_id.as_str(),
            request.target_project.as_str(),
            mount_path.as_str()
        );
        dispatch_or_queue_node(state, &request.requesting_node, directive, effects);
        return;
    }

    state.artifact_waits.insert(
        request.request_id.clone(),
        ArtifactWait {
            request_id: request.request_id.clone(),
            requesting_node: request.requesting_node.clone(),
            target_project: request.target_project.clone(),
            specification: request.specification.clone(),
            fulfilled_digest: None,
            oracle_constraints: request.oracle_constraints.clone(),
            mount_path: request.mount_path.clone(),
            source_head: None,
        },
    );
    if let Some(runtime) = state.nodes.get_mut(&request.requesting_node) {
        runtime.phase = NodePhase::Waiting;
    }
    effects.push(SwarmEffect::EmitArtifactRequest {
        request_id: request.request_id.clone(),
        requesting_node: request.requesting_node.clone(),
        target_project: request.target_project.clone(),
        specification: request.specification.clone(),
        oracle_constraints: request.oracle_constraints.clone(),
        mount_path: request.mount_path.clone(),
    });
    if state.active_session_count() == 0 {
        state.status =
            RunStatus::Paused(PauseReason::AwaitingFederatedArtifact { request_id: request.request_id.clone() });
    }
}

fn on_run_resumed(state: &mut SwarmState, effects: &mut Vec<SwarmEffect>) {
    if matches!(state.status, RunStatus::Paused(_)) {
        state.status = RunStatus::Running;
        drain_queued_prompts(state, effects);
    }
}

fn on_run_completed(state: &mut SwarmState, completed: &SwarmRunCompleted, effects: &mut Vec<SwarmEffect>) {
    state.status = RunStatus::Completed;
    state.active_forks.clear();
    state.queued_prompts.clear();
    hibernate_all_slots_on_completion(state, effects);
    effects.push(SwarmEffect::NotifyOwner { title: text!("Swarm completed"), detail: completed.summary.clone() });
}

fn on_head_advanced(state: &mut SwarmState, head: &SwarmHeadAdvanced, effects: &mut Vec<SwarmEffect>) {
    if let Some(last) = state.last_watcher_wave_millis {
        if head.now_millis.saturating_sub(last) < state.graph.limits.watcher_cooldown_millis {
            return;
        }
    }
    state.last_watcher_wave_millis = Some(head.now_millis);

    let watchers: Vec<(NodeId, StageId, SlotConfig)> = state
        .graph
        .nodes
        .iter()
        .filter_map(|node| match &node.kind {
            NodeKind::Watcher { slot, .. } => Some((node.id.clone(), node.stage_id.clone(), slot.clone())),
            NodeKind::Oracle { .. }
            | NodeKind::Worker { .. }
            | NodeKind::ExpertGate { .. }
            | NodeKind::OwnerGate { .. }
            | NodeKind::Board => None,
        })
        .collect();

    let directive = text!("Audit canonical head {} (read-only)", head.head_ref.as_str());
    for (node_id, stage_id, slot) in watchers {
        if state.spawned_slots.insert(node_id.clone()) {
            effects.push(SwarmEffect::SpawnAcpSlot { node_id: node_id.clone(), stage_id, slot: slot.clone() });
        }
        effects.push(SwarmEffect::PromptSlot {
            node_id,
            fence: InfoFence::ReadOnlyWatcher,
            directive: directive.clone(),
        });
    }
}

fn pause_run(state: &mut SwarmState, reason: PauseReason, effects: &mut Vec<SwarmEffect>) {
    state.status = RunStatus::Paused(reason.clone());
    hibernate_active_slots(state, effects);
    let detail = match reason {
        PauseReason::OwnerRequested => text!("Paused by owner"),
        PauseReason::TasteFork { fork_id } => text!("TasteFork awaiting owner choice: {}", fork_id.as_str()),
        PauseReason::ReworkLimitReached { node_id } => {
            text!("Rework limit reached on node {}", node_id.as_str())
        }
        PauseReason::TurnLimitReached => text!("Maximum turn limit reached"),
        PauseReason::RoundCheckpoint { gate_id } => {
            text!("Round checkpoint after gate {}", gate_id.as_str())
        }
        PauseReason::AwaitingFederatedArtifact { request_id } => {
            text!("Waiting on federated artifact {}", request_id.as_str())
        }
    };
    effects.push(SwarmEffect::NotifyOwner { title: text!("Swarm paused"), detail });
}

fn hibernate_active_slots(state: &mut SwarmState, effects: &mut Vec<SwarmEffect>) {
    for (node_id, runtime) in &mut state.nodes {
        if matches!(runtime.phase, NodePhase::Working | NodePhase::Idle | NodePhase::Queued) {
            if state.spawned_slots.contains(node_id) {
                runtime.phase = NodePhase::Hibernated;
                effects.push(SwarmEffect::HibernateSlot { node_id: node_id.clone() });
            }
        }
    }
}

fn hibernate_all_slots_on_completion(state: &mut SwarmState, effects: &mut Vec<SwarmEffect>) {
    for (node_id, runtime) in &mut state.nodes {
        let is_slot_node = state.graph.node(node_id).is_some_and(|node| {
            matches!(node.kind, NodeKind::Worker { .. } | NodeKind::ExpertGate { .. } | NodeKind::Watcher { .. })
        });
        if !is_slot_node || runtime.phase == NodePhase::Hibernated {
            continue;
        }
        let executed_or_active = state.spawned_slots.contains(node_id)
            || runtime.turns_run > 0
            || matches!(runtime.phase, NodePhase::Working | NodePhase::Waiting | NodePhase::Done | NodePhase::Failed);
        if executed_or_active {
            if !matches!(runtime.phase, NodePhase::Done | NodePhase::Failed) {
                runtime.phase = NodePhase::Hibernated;
            }
            effects.push(SwarmEffect::HibernateSlot { node_id: node_id.clone() });
        }
    }
}

fn dispatch_or_queue_node(state: &mut SwarmState, node_id: &NodeId, directive: Str, effects: &mut Vec<SwarmEffect>) {
    if state.status != RunStatus::Running {
        state.queued_prompts.push((node_id.clone(), directive));
        return;
    }

    if state.total_turns >= state.graph.limits.max_turns {
        pause_run(state, PauseReason::TurnLimitReached, effects);
        return;
    }

    let Some(node) = state.graph.node(node_id).cloned() else {
        return;
    };
    let slot = match &node.kind {
        NodeKind::Worker { slot, .. } | NodeKind::ExpertGate { slot, .. } | NodeKind::Watcher { slot, .. } => {
            slot.clone()
        }
        NodeKind::Oracle { .. } | NodeKind::OwnerGate { .. } | NodeKind::Board => return,
    };

    if state.active_session_count() >= usize::from(state.graph.limits.max_concurrent_sessions) {
        if let Some(runtime) = state.nodes.get_mut(node_id) {
            runtime.phase = NodePhase::Queued;
        }
        state.queued_prompts.push((node_id.clone(), directive));
        return;
    }

    if state.spawned_slots.insert(node_id.clone()) {
        effects.push(SwarmEffect::SpawnAcpSlot {
            node_id: node_id.clone(),
            stage_id: node.stage_id,
            slot: slot.clone(),
        });
    }

    state.total_turns = state.total_turns.saturating_add(1);
    if let Some(runtime) = state.nodes.get_mut(node_id) {
        runtime.phase = NodePhase::Working;
    }
    effects.push(SwarmEffect::PromptSlot { node_id: node_id.clone(), fence: slot.fence, directive });
}

fn drain_queued_prompts(state: &mut SwarmState, effects: &mut Vec<SwarmEffect>) {
    if state.status != RunStatus::Running {
        return;
    }
    let queued = mem::take(&mut state.queued_prompts);
    for (node_id, directive) in queued {
        dispatch_or_queue_node(state, &node_id, directive, effects);
    }
}
