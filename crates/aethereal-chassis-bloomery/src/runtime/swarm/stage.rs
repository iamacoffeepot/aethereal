//! `StageBus` bridge handlers and live snapshot publishing for [`SwarmDirector`] (Bloomery ADR-0006 Phase 2B).

use crate::runtime::swarm::{AppendAck, PendingAppend, PendingEvent, SwarmDirector, federation};
use aethereal_actor::{Fault, Turn, path};
use aethereal_bloomery_journal::{HeadRef, StageId as WorkspaceStageId, SwarmRunId};
use aethereal_bloomery_llm::{SessionCancelled, SessionId, UserPrompted};
use aethereal_bloomery_stage::{
    StageBus, StageSwarmAction, StageSwarmSnapshot, StageSwarmSync, blueprint_display_label, build_blueprint_graph,
    critique_card_for_role, project_swarm_state,
};
use aethereal_bloomery_swarm::{
    Edge, EdgeCondition, EdgeId, Node, NodeId, NodeKind, OracleRef, PauseReason, SlotConfig, SlotTransport,
    SuggestionId, SuggestionResolution, SwarmBoardPosted, SwarmGraphMutated, SwarmGraphOp, SwarmRunCompleted,
    SwarmRunPaused, SwarmRunResumed, SwarmRunStarted, SwarmSlotKey, SwarmSuggestionResolved, SwarmTasteForkAnswered,
    TasteForkId,
};
use aethereal_data::{Str, text};

impl SwarmDirector {
    /// Publishes the full projected [`StageSwarmSnapshot`] onto [`StageBus`] so `Desk` reflects every swarm change.
    pub fn publish_stage_swarm_snapshot(&self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let mut runs = Vec::with_capacity(self.runs.len());
        for state in self.runs.values() {
            let title = self.run_titles.get(&state.run_id).cloned().unwrap_or_default();
            let archived = self.archived_runs.contains(&state.run_id);
            let mut projected = project_swarm_state(state, title, archived);
            for node in &mut projected.nodes {
                if let Some(activity) = self.slot_activity.get(&SwarmSlotKey::new(state.run_id, node.id.clone())) {
                    node.tool_calls_count = activity.tool_calls_count;
                    node.active_tool = activity.active_tool.clone();
                    node.recent_activity.clone_from(&activity.recent_activity);
                    if node.last_summary.is_empty() && !activity.last_output_excerpt.is_empty() {
                        node.last_summary = activity.last_output_excerpt.clone();
                    }
                }
            }
            runs.push(projected);
        }
        let artifact_requests =
            self.federated_requests.values().map(federation::FederatedArtifactRecord::to_stage_request).collect();
        let sync = StageSwarmSync { snapshot: StageSwarmSnapshot { runs, artifact_requests } };
        turn.to(path::<StageBus>(())).send(&sync)?;
        Ok(())
    }

    /// Handles one [`StageSwarmAction`] forwarded from `Desk` over [`StageBus`].
    pub fn handle_stage_swarm_action(
        &mut self,
        action: StageSwarmAction,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        match action {
            StageSwarmAction::Launch { stage, blueprint, title, goal, branch } => {
                self.launch_from_stage(stage, blueprint, title, goal, branch.as_ref(), turn)
            }
            StageSwarmAction::Pause { run_id } => self.pause_from_stage(run_id, turn),
            StageSwarmAction::Resume { run_id } => self.resume_from_stage(run_id, turn),
            StageSwarmAction::Stop { run_id } => self.stop_from_stage(run_id, turn),
            StageSwarmAction::PostDirective { run_id, target_node, message } => {
                self.post_directive_from_stage(run_id, target_node, &message, turn)
            }
            StageSwarmAction::InjectExpertGate { run_id, stage_id, after_node, role } => {
                self.inject_gate_from_stage(run_id, stage_id, after_node, &role, turn)
            }
            StageSwarmAction::UpdateNodeModel { run_id, node_id, provider, model, effort } => {
                self.update_node_model_from_stage(run_id, node_id, &provider, model, effort, turn)
            }
            StageSwarmAction::ResolveSuggestion { run_id, suggestion_id, resolution } => {
                self.resolve_suggestion_from_stage(run_id, suggestion_id, resolution, turn)
            }
            StageSwarmAction::AnswerTasteFork { run_id, fork_id, choice, approve_advance } => {
                self.answer_taste_fork_from_stage(run_id, fork_id, choice, approve_advance, turn)
            }
            StageSwarmAction::ArchiveRun { run_id } => {
                if self.runs.contains_key(&run_id) && self.archived_runs.insert(run_id) {
                    self.publish_stage_swarm_snapshot(turn)?;
                }
                Ok(())
            }
            StageSwarmAction::UnarchiveRun { run_id } => {
                if self.archived_runs.remove(&run_id) {
                    self.publish_stage_swarm_snapshot(turn)?;
                }
                Ok(())
            }
            StageSwarmAction::LaunchFulfillmentSwarm { request_id, blueprint } => {
                let _ = federation::launch_fulfillment_swarm(self, request_id, blueprint, None, turn)?;
                self.publish_stage_swarm_snapshot(turn)
            }
            StageSwarmAction::FulfillArtifactRequest { request_id, digest, source_head } => {
                federation::fulfill_artifact_request(self, request_id, digest, source_head, None, turn)?;
                self.publish_stage_swarm_snapshot(turn)
            }
            StageSwarmAction::DeclineArtifactRequest { request_id, reason } => {
                federation::decline_artifact_request(self, request_id, reason, None, turn)?;
                self.publish_stage_swarm_snapshot(turn)
            }
        }
    }

    pub fn alloc_run_id(&mut self) -> SwarmRunId {
        loop {
            let candidate = SwarmRunId::new(self.next_run_seq);
            self.next_run_seq = self.next_run_seq.saturating_add(1);
            if candidate != SwarmRunId::new(0) && !self.runs.contains_key(&candidate) {
                return candidate;
            }
        }
    }

    fn launch_from_stage(
        &mut self,
        stage: WorkspaceStageId,
        blueprint: aethereal_bloomery_swarm::SwarmBlueprint,
        title: Str,
        goal: Str,
        branch: Option<&HeadRef>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let run_id = self.alloc_run_id();
        let resolved_title = if title.as_str().trim().is_empty() {
            text!("{} · {run_id}", blueprint_display_label(blueprint))
        } else {
            title
        };
        self.run_titles.insert(run_id, resolved_title);

        let mut oracles = vec![OracleRef::labeled(Str::from_static("Zero clippy warnings & clean UiSandbox audit"))];
        if let Some(base_branch) = branch {
            oracles.push(OracleRef::labeled(text!("Base branch: {base_branch}")));
        }

        let target_slice = if goal.as_str().trim().is_empty() {
            Str::from_static("workspace")
        } else {
            goal.clone()
        };
        let graph = build_blueprint_graph(blueprint, target_slice, oracles);
        if graph.validate().is_err() {
            return Ok(());
        }

        let started = SwarmRunStarted { run_id, stage, goal, graph };
        self.enqueue_append(
            PendingAppend { events: vec![PendingEvent::RunStarted(Box::new(started))], ack: AppendAck::None },
            turn,
        )
    }

    fn pause_from_stage(&mut self, run_id: SwarmRunId, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if !self.runs.contains_key(&run_id) {
            return Ok(());
        }
        let paused = SwarmRunPaused { run_id, reason: PauseReason::OwnerRequested };
        self.enqueue_append(PendingAppend { events: vec![PendingEvent::RunPaused(paused)], ack: AppendAck::None }, turn)
    }

    fn resume_from_stage(&mut self, run_id: SwarmRunId, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if !self.runs.contains_key(&run_id) {
            return Ok(());
        }
        let resumed = SwarmRunResumed { run_id };
        self.enqueue_append(
            PendingAppend { events: vec![PendingEvent::RunResumed(resumed)], ack: AppendAck::None },
            turn,
        )
    }

    fn stop_from_stage(&mut self, run_id: SwarmRunId, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if !self.runs.contains_key(&run_id) {
            return Ok(());
        }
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
        self.hibernate_run_slot_sessions(run_id, turn)?;
        events.push(PendingEvent::RunCompleted(SwarmRunCompleted {
            run_id,
            summary: Str::from_static("Stopped by owner"),
        }));
        self.enqueue_append(PendingAppend { events, ack: AppendAck::None }, turn)
    }

    fn post_directive_from_stage(
        &mut self,
        run_id: SwarmRunId,
        target_node: Option<NodeId>,
        message: &Str,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let trimmed = message.as_str().trim();
        if trimmed.is_empty() || !self.runs.contains_key(&run_id) {
            return Ok(());
        }
        let seq = self.alloc_board_seq(run_id);
        let body =
            target_node.as_ref().map_or_else(|| Str::copy_str(trimmed), |node| text!("@{}: {trimmed}", node.as_str()));
        let mut events = vec![PendingEvent::BoardPosted(SwarmBoardPosted {
            run_id,
            seq,
            author: Str::from_static("owner"),
            kind: Str::from_static("directive"),
            body: body.clone(),
            artifact_digests: Vec::new(),
        })];
        if let Some(node_id) = target_node {
            if let Some(binding) = self.slot_sessions.get(&SwarmSlotKey::new(run_id, node_id)) {
                events.push(PendingEvent::UserPrompted(UserPrompted {
                    session: binding.session.clone(),
                    content: body,
                    attachments: Vec::new(),
                }));
            }
        }
        self.enqueue_append(PendingAppend { events, ack: AppendAck::None }, turn)
    }

    fn inject_gate_from_stage(
        &mut self,
        run_id: SwarmRunId,
        stage_id: aethereal_bloomery_swarm::StageId,
        after_node: NodeId,
        role: &Str,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(state) = self.runs.get(&run_id) else {
            return Ok(());
        };
        if state.graph.node(&after_node).is_none() {
            return Ok(());
        }
        let resolved_stage = if state.graph.stages.iter().any(|stage| stage.id == stage_id) {
            stage_id
        } else {
            state.graph.node(&after_node).map_or_else(|| stage_id.clone(), |node| node.stage_id.clone())
        };
        let card = critique_card_for_role(role.as_str());
        let mut suffix = u64::from(state.graph.version).saturating_add(1);
        let (gate_id, incoming_edge_id, outgoing_edge_id) = loop {
            let candidate_gate = NodeId(text!("gate-injected-{suffix}"));
            let candidate_in = EdgeId(text!("edge-in-injected-{suffix}"));
            let candidate_out = EdgeId(text!("edge-out-injected-{suffix}"));
            let node_taken = state.graph.node(&candidate_gate).is_some();
            let edge_taken = state.graph.edges.iter().any(|edge| edge.id == candidate_in || edge.id == candidate_out);
            if !node_taken && !edge_taken {
                break (candidate_gate, candidate_in, candidate_out);
            }
            suffix = suffix.saturating_add(1);
        };
        let slot = SlotConfig {
            transport: SlotTransport::LocalProfile { profile: self.config.default_profile.clone() },
            model: Str::empty(),
            effort: Str::from_static("high"),
            fence: card.fence,
        };
        let gate = Node {
            id: gate_id.clone(),
            stage_id: resolved_stage,
            title: card.title.clone(),
            kind: NodeKind::ExpertGate { card, slot },
        };

        let outgoing =
            state.graph.edges.iter().find(|edge| edge.from == after_node && edge.condition != EdgeCondition::Rework);
        let ops = if let Some(target_edge) = outgoing {
            vec![SwarmGraphOp::InsertGateOnEdge {
                target_edge: target_edge.id.clone(),
                gate,
                incoming_edge_id,
                outgoing_edge_id,
                outgoing_condition: EdgeCondition::Pass,
            }]
        } else {
            vec![
                SwarmGraphOp::AddNode(gate),
                SwarmGraphOp::ConnectEdge(Edge {
                    id: incoming_edge_id,
                    from: after_node,
                    to: gate_id,
                    condition: EdgeCondition::Always,
                }),
            ]
        };

        let mutated = SwarmGraphMutated { run_id, ops, interrupt: false };
        self.enqueue_append(
            PendingAppend { events: vec![PendingEvent::GraphMutated(mutated)], ack: AppendAck::None },
            turn,
        )
    }

    fn update_node_model_from_stage(
        &mut self,
        run_id: SwarmRunId,
        node_id: NodeId,
        provider: &Str,
        model: Str,
        effort: Str,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(state) = self.runs.get(&run_id) else {
            return Ok(());
        };
        let Some(node) = state.graph.node(&node_id) else {
            return Ok(());
        };
        let current_slot = match &node.kind {
            NodeKind::Worker { slot, .. } | NodeKind::ExpertGate { slot, .. } | NodeKind::Watcher { slot, .. } => {
                slot.clone()
            }
            NodeKind::Oracle { .. } | NodeKind::OwnerGate { .. } | NodeKind::Board => return Ok(()),
        };
        let trimmed_provider = provider.as_str().trim();
        let transport = if trimmed_provider.starts_with("http://")
            || trimmed_provider.starts_with("https://")
            || trimmed_provider.starts_with("ws://")
            || trimmed_provider.starts_with("wss://")
        {
            let existing_secret = match &current_slot.transport {
                SlotTransport::RemoteHttp { auth_secret, .. } => auth_secret.clone(),
                SlotTransport::LocalProfile { .. } => None,
            };
            SlotTransport::RemoteHttp { endpoint: Str::copy_str(trimmed_provider), auth_secret: existing_secret }
        } else {
            let resolved_provider = if trimmed_provider.is_empty() {
                self.config.default_profile.clone()
            } else {
                Str::copy_str(trimmed_provider)
            };
            SlotTransport::LocalProfile { profile: resolved_provider }
        };
        let updated_slot = SlotConfig { transport, model, effort, fence: current_slot.fence };
        let mutated = SwarmGraphMutated {
            run_id,
            ops: vec![SwarmGraphOp::UpdateNodeConfig { node: node_id, slot: updated_slot }],
            interrupt: false,
        };
        self.enqueue_append(
            PendingAppend { events: vec![PendingEvent::GraphMutated(mutated)], ack: AppendAck::None },
            turn,
        )
    }

    fn resolve_suggestion_from_stage(
        &mut self,
        run_id: SwarmRunId,
        suggestion_id: SuggestionId,
        resolution: SuggestionResolution,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(state) = self.runs.get(&run_id) else {
            return Ok(());
        };
        let exists = state.suggestions.iter().any(|item| item.suggestion_id == suggestion_id);
        if !exists {
            return Ok(());
        }
        let target_worker = if resolution == SuggestionResolution::Promoted {
            state
                .graph
                .nodes
                .iter()
                .find(|node| matches!(node.kind, NodeKind::Worker { .. }))
                .map(|node| node.id.clone())
        } else {
            None
        };
        let resolved = SwarmSuggestionResolved { run_id, suggestion_id, action: resolution, target_worker };
        self.enqueue_append(
            PendingAppend { events: vec![PendingEvent::SuggestionResolved(resolved)], ack: AppendAck::None },
            turn,
        )
    }

    fn answer_taste_fork_from_stage(
        &mut self,
        run_id: SwarmRunId,
        fork_id: TasteForkId,
        choice: Str,
        approve_advance: bool,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(state) = self.runs.get(&run_id) else {
            return Ok(());
        };
        if !state.active_forks.contains_key(&fork_id) {
            return Ok(());
        }
        let answered = SwarmTasteForkAnswered { run_id, fork_id, choice, approve_advance };
        self.enqueue_append(
            PendingAppend { events: vec![PendingEvent::TasteForkAnswered(answered)], ack: AppendAck::None },
            turn,
        )
    }
}
