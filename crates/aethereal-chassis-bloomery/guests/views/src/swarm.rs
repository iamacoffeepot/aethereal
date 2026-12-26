//! [`SwarmView`]: pure journal-folded view of Bloomery's project-scoped swarm runs (Bloomery ADR-0006).
//!
//! Subscribes to all 14 `bloomery.swarm.*` journal events and folds each run directly through
//! `aethereal_bloomery_swarm::advance`, projecting compact overview cards (for the Projects sidebar heartbeat and
//! right `Swarm` tab strip), full run snapshots (for the Center Topology Map and contextual inspector), and bounded
//! Swarm Board slices (for `swarm_read_board`).

use aethereal_bloomery_reactor::view;
use aethereal_bloomery_swarm::{
    ArtifactWait, NodeRuntimeState, PendingMutation, RunStatus, StageReceipt, SuggestionRecord, SwarmArtifactRequested,
    SwarmBoardPosted, SwarmEvent, SwarmGraph, SwarmGraphMutated, SwarmHeadAdvanced, SwarmNodeTransitioned,
    SwarmRunCompleted, SwarmRunPaused, SwarmRunResumed, SwarmRunStarted, SwarmState, SwarmSuggestionProposed,
    SwarmSuggestionResolved, SwarmTasteForkAnswered, SwarmTasteForkRaised, SwarmVerdictRecorded, advance,
};
use aethereal_data::{Plain, Str};
use alloc::boxed::Box;
use alloc::collections::BTreeMap;
use alloc::vec::Vec;

/// Query asked of [`SwarmView`].
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.swarm_query")]
pub enum SwarmQuery {
    /// Lists swarm run summaries (optionally filtered to one isolated `project_id`), newest first.
    Overview {
        /// When `Some`, returns runs owned by that isolated project only.
        project_id: Option<Str>,
    },
    /// Full state snapshot for one swarm run.
    Run {
        /// Target run identifier.
        run_id: Str,
    },
    /// Bounded slice of Swarm Board posts after `since_seq` for `run_id`.
    Board {
        /// Target run identifier.
        run_id: Str,
        /// Return posts with `seq > since_seq`.
        since_seq: u64,
        /// Maximum number of posts returned.
        limit: u32,
    },
}

/// Compact summary row projected for the Projects sidebar heartbeat and right `Swarm` tab strip.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.swarm_run_summary")]
pub struct SwarmRunSummary {
    /// Unique run identifier.
    pub run_id: Str,
    /// Owning isolated project id.
    pub project_id: Str,
    /// Run goal text.
    pub goal: Str,
    /// Blueprint or custom topology label.
    pub blueprint_name: Str,
    /// Current version of the live graph.
    pub graph_version: u32,
    /// Current run lifecycle status.
    pub status: RunStatus,
    /// Total turns dispatched so far.
    pub total_turns: u32,
    /// Open background `Watcher` suggestions awaiting triage.
    pub open_suggestions: u32,
    /// Dismissed background `Watcher` suggestions (persistent counter).
    pub dismissed_suggestions: u32,
    /// Waiting `TasteFork` decisions requiring owner input.
    pub waiting_taste_forks: u32,
    /// Unfulfilled federated cross-project `ArtifactRequest`s.
    pub waiting_artifacts: u32,
}

/// Complete queryable snapshot of one swarm run for the Center Topology Map and contextual right inspector.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.swarm_run_snapshot")]
pub struct SwarmRunSnapshot {
    /// Unique run identifier.
    pub run_id: Str,
    /// Owning isolated project id.
    pub project_id: Str,
    /// Run goal text.
    pub goal: Str,
    /// Active versioned swarm topology.
    pub graph: SwarmGraph,
    /// Current lifecycle status.
    pub status: RunStatus,
    /// Total turns dispatched so far.
    pub total_turns: u32,
    /// Per-node runtime telemetry keyed by node identifier string.
    pub nodes: BTreeMap<Str, NodeRuntimeState>,
    /// Stage outcome receipts in graph stage order.
    pub stage_receipts: Vec<StageReceipt>,
    /// Chronological Swarm Board posts.
    pub board: Vec<SwarmBoardPosted>,
    /// Deduplicated background `Watcher` suggestion rows.
    pub suggestions: Vec<SuggestionRecord>,
    /// Waiting `TasteFork` cards.
    pub active_forks: Vec<SwarmTasteForkRaised>,
    /// Federated cross-project `ArtifactRequest` waits.
    pub artifact_waits: Vec<ArtifactWait>,
    /// Live graph mutations queued for turn-boundary safe-points.
    pub pending_mutations: Vec<PendingMutation>,
}

/// Answer returned by [`SwarmView`].
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.swarm_answer")]
pub enum SwarmAnswer {
    /// List of run summaries, newest first.
    Overview(Vec<SwarmRunSummary>),
    /// Full snapshot for the queried run, or `None` if unknown.
    Run(Option<Box<SwarmRunSnapshot>>),
    /// Bounded Swarm Board slice for the queried run.
    Board(Vec<SwarmBoardPosted>),
}

/// Pure view folding all `bloomery.swarm.*` journal events via `aethereal_bloomery_swarm::advance`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SwarmView {
    runs: BTreeMap<Str, SwarmState>,
    order: Vec<Str>,
}

impl SwarmView {
    /// Answers `query` from the folded swarm states.
    #[must_use]
    pub fn answer(&self, query: &SwarmQuery) -> SwarmAnswer {
        match query {
            SwarmQuery::Overview { project_id } => {
                let mut rows = Vec::new();
                for run_id in self.order.iter().rev() {
                    if let Some(state) = self.runs.get(run_id) {
                        if project_id.as_ref().is_some_and(|filter| &state.project_id != filter) {
                            continue;
                        }
                        rows.push(summarize(state));
                    }
                }
                SwarmAnswer::Overview(rows)
            }
            SwarmQuery::Run { run_id } => SwarmAnswer::Run(self.runs.get(run_id).map(|s| Box::new(snapshot_of(s)))),
            SwarmQuery::Board { run_id, since_seq, limit } => {
                let Some(state) = self.runs.get(run_id) else {
                    return SwarmAnswer::Board(Vec::new());
                };
                let max_items = usize::try_from(*limit).unwrap_or(usize::MAX);
                let posts = state.board.iter().filter(|post| post.seq > *since_seq).take(max_items).cloned().collect();
                SwarmAnswer::Board(posts)
            }
        }
    }

    fn fold_existing(&mut self, run_id: &Str, event: &SwarmEvent) {
        if let Some(state) = self.runs.get_mut(run_id) {
            let _ = advance(state, event);
        }
    }
}

fn summarize(state: &SwarmState) -> SwarmRunSummary {
    let waiting_artifacts = state.artifact_waits.values().filter(|wait| wait.fulfilled_digest.is_none()).count();
    SwarmRunSummary {
        run_id: state.run_id.clone(),
        project_id: state.project_id.clone(),
        goal: state.goal.clone(),
        blueprint_name: state.graph.blueprint_name.clone(),
        graph_version: state.graph.version,
        status: state.status.clone(),
        total_turns: state.total_turns,
        open_suggestions: u32::try_from(state.open_suggestion_count()).unwrap_or(u32::MAX),
        dismissed_suggestions: u32::try_from(state.dismissed_suggestion_count()).unwrap_or(u32::MAX),
        waiting_taste_forks: u32::try_from(state.active_forks.len()).unwrap_or(u32::MAX),
        waiting_artifacts: u32::try_from(waiting_artifacts).unwrap_or(u32::MAX),
    }
}

fn snapshot_of(state: &SwarmState) -> SwarmRunSnapshot {
    let mut stage_receipts = Vec::new();
    for stage in &state.graph.stages {
        if let Some(receipt) = state.stage_receipts.get(&stage.id) {
            stage_receipts.push(receipt.clone());
        }
    }
    let nodes = state.nodes.iter().map(|(id, runtime)| (id.0.clone(), runtime.clone())).collect();
    SwarmRunSnapshot {
        run_id: state.run_id.clone(),
        project_id: state.project_id.clone(),
        goal: state.goal.clone(),
        graph: state.graph.clone(),
        status: state.status.clone(),
        total_turns: state.total_turns,
        nodes,
        stage_receipts,
        board: state.board.clone(),
        suggestions: state.suggestions.clone(),
        active_forks: state.active_forks.values().cloned().collect(),
        artifact_waits: state.artifact_waits.values().cloned().collect(),
        pending_mutations: state.pending_mutations.clone(),
    }
}

#[view(
    name = "bloomery.swarm",
    doc = "Tracks Bloomery's project-scoped multi-stage swarm runs, live topology versions, \
           Stage Receipts, Swarm Board posts, deduplicated Watcher suggestions, waiting \
           Taste-Forks, and federated ArtifactRequests.",
    query = SwarmQuery,
    answer = SwarmAnswer,
)]
impl SwarmView {
    #[query]
    fn query(&self, query: &SwarmQuery) -> Result<SwarmAnswer, FaultError> {
        Ok(self.answer(query))
    }

    #[on]
    fn run_started(&mut self, started: SwarmRunStarted) -> Result<(), FaultError> {
        let run_id = started.run_id.clone();
        let mut state = SwarmState::new(started.graph.clone());
        let _ = advance(&mut state, &SwarmEvent::RunStarted(started));
        if !self.runs.contains_key(&run_id) {
            self.order.push(run_id.clone());
        }
        self.runs.insert(run_id, state);
        Ok(())
    }

    #[on]
    fn graph_mutated(&mut self, mutated: SwarmGraphMutated) -> Result<(), FaultError> {
        let run_id = mutated.run_id.clone();
        self.fold_existing(&run_id, &SwarmEvent::GraphMutated(mutated));
        Ok(())
    }

    #[on]
    fn node_transitioned(&mut self, transitioned: SwarmNodeTransitioned) -> Result<(), FaultError> {
        let run_id = transitioned.run_id.clone();
        self.fold_existing(&run_id, &SwarmEvent::NodeTransitioned(transitioned));
        Ok(())
    }

    #[on]
    fn board_posted(&mut self, posted: SwarmBoardPosted) -> Result<(), FaultError> {
        let run_id = posted.run_id.clone();
        self.fold_existing(&run_id, &SwarmEvent::BoardPosted(posted));
        Ok(())
    }

    #[on]
    fn verdict_recorded(&mut self, recorded: SwarmVerdictRecorded) -> Result<(), FaultError> {
        let run_id = recorded.run_id.clone();
        self.fold_existing(&run_id, &SwarmEvent::VerdictRecorded(recorded));
        Ok(())
    }

    #[on]
    fn suggestion_proposed(&mut self, proposed: SwarmSuggestionProposed) -> Result<(), FaultError> {
        let run_id = proposed.run_id.clone();
        self.fold_existing(&run_id, &SwarmEvent::SuggestionProposed(proposed));
        Ok(())
    }

    #[on]
    fn suggestion_resolved(&mut self, resolved: SwarmSuggestionResolved) -> Result<(), FaultError> {
        let run_id = resolved.run_id.clone();
        self.fold_existing(&run_id, &SwarmEvent::SuggestionResolved(resolved));
        Ok(())
    }

    #[on]
    fn taste_fork_raised(&mut self, raised: SwarmTasteForkRaised) -> Result<(), FaultError> {
        let run_id = raised.run_id.clone();
        self.fold_existing(&run_id, &SwarmEvent::TasteForkRaised(raised));
        Ok(())
    }

    #[on]
    fn taste_fork_answered(&mut self, answered: SwarmTasteForkAnswered) -> Result<(), FaultError> {
        let run_id = answered.run_id.clone();
        self.fold_existing(&run_id, &SwarmEvent::TasteForkAnswered(answered));
        Ok(())
    }

    #[on]
    fn artifact_requested(&mut self, requested: SwarmArtifactRequested) -> Result<(), FaultError> {
        let run_id = requested.run_id.clone();
        self.fold_existing(&run_id, &SwarmEvent::ArtifactRequested(requested));
        Ok(())
    }

    #[on]
    fn run_paused(&mut self, paused: SwarmRunPaused) -> Result<(), FaultError> {
        let run_id = paused.run_id.clone();
        self.fold_existing(&run_id, &SwarmEvent::RunPaused(paused));
        Ok(())
    }

    #[on]
    fn run_resumed(&mut self, resumed: SwarmRunResumed) -> Result<(), FaultError> {
        let run_id = resumed.run_id.clone();
        self.fold_existing(&run_id, &SwarmEvent::RunResumed(resumed));
        Ok(())
    }

    #[on]
    fn run_completed(&mut self, completed: SwarmRunCompleted) -> Result<(), FaultError> {
        let run_id = completed.run_id.clone();
        self.fold_existing(&run_id, &SwarmEvent::RunCompleted(completed));
        Ok(())
    }

    #[on]
    fn head_advanced(&mut self, advanced: SwarmHeadAdvanced) -> Result<(), FaultError> {
        let run_id = advanced.run_id.clone();
        self.fold_existing(&run_id, &SwarmEvent::HeadAdvanced(advanced));
        Ok(())
    }
}
