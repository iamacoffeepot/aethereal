//! Host effect execution for [`SwarmDirector`](crate::runtime::swarm::SwarmDirector) (Bloomery ADR-0006, ADR-0070).
//!
//! Translates every [`SwarmEffect`] returned by `aethereal_bloomery_swarm::advance` into concrete `AcpSessions`,
//! `Journal`, and owner-telemetry operations while strictly preserving role-fenced `InfoFence` tool allowlists and
//! FIFO ordering between `SpawnAcpSlot` (`SessionOpened`) and `PromptSlot` (`UserPrompted`).

use crate::runtime::swarm::federation;
use crate::runtime::swarm::fences::{
    build_slot_system_prompt, session_stage_for_fence, slot_session_configs, swarm_slot_session_id, swarm_worker_branch,
};
use crate::runtime::swarm::{
    AppendAck, DEFAULT_ACP_PROFILE, MainSourceState, PendingAppend, PendingEffect, PendingEvent, ReleaseState,
    SpawnSlotBatch, SwarmDirector, SwarmNotification, SwarmQueuedPatch, SwarmSlotBinding,
};
use aethereal_actor::{Fault, Level, Turn, path};
use aethereal_bloomery_acp::{
    AcpSessions, BindSessionRemote, BindSessionStage, HibernateSession, RemoteEndpointTarget, SetSessionConfig,
};
use aethereal_bloomery_journal::{StageId as WorkspaceStageId, SwarmRunId};
use aethereal_bloomery_llm::{AgentProfileName, SessionCancelled, SessionId, UserPrompted};
use aethereal_bloomery_stage::build_swarm_visual_review_card;
use aethereal_bloomery_swarm::{NodeId, NodeKind, SlotConfig, SlotTransport, SwarmEffect, SwarmSlotKey};
use aethereal_data::text;
use core::mem;

/// Executes `effects` emitted for `run_id`, deferring slot effects cleanly when genesis artifact reads are in flight.
pub fn execute_effects(
    director: &mut SwarmDirector,
    run_id: SwarmRunId,
    effects: Vec<SwarmEffect>,
    turn: &mut Turn<'_, SwarmDirector>,
) -> Result<(), Fault> {
    for effect in effects {
        if director.genesis_loading() || !director.deferred_effects.is_empty() {
            director.deferred_effects.push(PendingEffect { run_id, effect });
            continue;
        }
        execute_one_effect(director, run_id, effect, turn)?;
    }
    Ok(())
}

/// Flushes deferred [`SwarmEffect`]s once `Release` and `MAIN_SOURCE` artifact reads settle.
pub fn flush_deferred_effects(director: &mut SwarmDirector, turn: &mut Turn<'_, SwarmDirector>) -> Result<(), Fault> {
    if director.genesis_loading() || director.deferred_effects.is_empty() {
        return Ok(());
    }
    let queued = mem::take(&mut director.deferred_effects);
    for pending in queued {
        execute_one_effect(director, pending.run_id, pending.effect, turn)?;
    }
    Ok(())
}

fn execute_one_effect(
    director: &mut SwarmDirector,
    run_id: SwarmRunId,
    effect: SwarmEffect,
    turn: &mut Turn<'_, SwarmDirector>,
) -> Result<(), Fault> {
    let workspace_stage = director.runs.get(&run_id).map_or(WorkspaceStageId::Void, |state| state.stage);

    match effect {
        SwarmEffect::SpawnAcpSlot { node_id, slot, .. } => {
            execute_spawn_slot(director, run_id, workspace_stage, &node_id, slot, turn)
        }
        SwarmEffect::PromptSlot { node_id, fence, directive } => {
            let Some(session) = resolve_slot_session(director, run_id, &node_id, turn) else {
                return Ok(());
            };
            let stage = session_stage_for_fence(workspace_stage, fence);
            director.bind_session_stage(&session, stage, turn)?;
            director.enqueue_append(
                PendingAppend {
                    events: vec![PendingEvent::UserPrompted(UserPrompted {
                        session,
                        content: directive,
                        attachments: Vec::new(),
                    })],
                    ack: AppendAck::None,
                },
                turn,
            )
        }
        SwarmEffect::CancelSlot { node_id } => {
            let Some(session) = resolve_slot_session(director, run_id, &node_id, turn) else {
                return Ok(());
            };
            if !director.cancelled_sessions.contains(&session) {
                director.cancelled_sessions.push(session.clone());
            }
            let reason = text!("Cancelled by SwarmDirector for run `{run_id}`");
            director.enqueue_append(
                PendingAppend {
                    events: vec![PendingEvent::SessionCancelled(SessionCancelled { session, reason })],
                    ack: AppendAck::None,
                },
                turn,
            )
        }
        SwarmEffect::HibernateSlot { node_id } => {
            let Some(session) = resolve_slot_session(director, run_id, &node_id, turn) else {
                return Ok(());
            };
            if !director.hibernated_sessions.contains(&session) {
                director.hibernated_sessions.push(session.clone());
            }
            turn.to(path::<AcpSessions>(())).send(&HibernateSession { session })?;
            Ok(())
        }
        SwarmEffect::EnqueuePatch { stage_id, branch, summary } => {
            let review_card = director
                .runs
                .get(&run_id)
                .and_then(|state| build_swarm_visual_review_card(state, None, Some(&stage_id), None));
            director.queued_patches.push(SwarmQueuedPatch {
                run_id,
                stage: workspace_stage,
                stage_id,
                branch,
                summary,
                review_card,
            });
            Ok(())
        }
        SwarmEffect::NotifyOwner { title, detail } => {
            director.notifications.push(SwarmNotification { run_id, stage: workspace_stage, title, detail });
            Ok(())
        }
        SwarmEffect::EmitArtifactRequest {
            request_id,
            requesting_node,
            target_project,
            specification,
            oracle_constraints,
            mount_path,
        } => {
            federation::route_outbound_request(
                director,
                run_id,
                workspace_stage,
                requesting_node,
                request_id,
                target_project,
                specification,
                oracle_constraints,
                mount_path,
            );
            director.publish_stage_swarm_snapshot(turn)?;
            Ok(())
        }
    }
}

fn execute_spawn_slot(
    director: &mut SwarmDirector,
    run_id: SwarmRunId,
    workspace_stage: WorkspaceStageId,
    node_id: &NodeId,
    slot: SlotConfig,
    turn: &mut Turn<'_, SwarmDirector>,
) -> Result<(), Fault> {
    let slot_key = SwarmSlotKey::new(run_id, node_id.clone());
    let session = match swarm_slot_session_id(&slot_key) {
        Ok(session) => session,
        Err(why) => {
            turn.log(Level::Error, format_args!("could not derive swarm slot session id: {why}"));
            return Ok(());
        }
    };

    let (is_worker, system_prompt, branch_ref, branch_label, branch_head) = match director.runs.get(&run_id) {
        Some(state) => match state.graph.node(node_id) {
            Some(node) => {
                let is_worker = matches!(node.kind, NodeKind::Worker { .. });
                let branch_ref = is_worker.then(|| swarm_worker_branch(&slot_key));
                let branch_symbol = branch_ref.as_ref().and_then(|head| head.to_symbol().ok());
                let branch_label = branch_ref.as_ref().map(aethereal_bloomery_journal::HeadRef::to_ref_name);
                let prompt = build_slot_system_prompt(run_id, &state.goal, node, &state.graph, branch_ref.as_ref());
                let branch_head = match (branch_symbol, &director.main_source_state) {
                    (Some(symbol), MainSourceState::Ready { commit, .. }) => Some((symbol, *commit)),
                    _ => None,
                };
                (is_worker, prompt, branch_ref, branch_label, branch_head)
            }
            None => (false, text!("Swarm slot `{}`", node_id.as_str()), None, None, None),
        },
        None => (false, text!("Swarm slot `{}`", node_id.as_str()), None, None, None),
    };

    let (profile, remote_target) = resolve_transport(&slot.transport, director.config.default_profile.as_str());
    let binding = SwarmSlotBinding {
        run_id,
        node_id: node_id.clone(),
        session: session.clone(),
        fence: slot.fence,
        branch: branch_ref,
        remote_endpoint: remote_target.as_ref().map(|target| target.endpoint.clone()),
    };
    director.slot_sessions.insert(slot_key.clone(), binding);
    director.session_to_slot.insert(session.clone(), slot_key);

    let stage = session_stage_for_fence(workspace_stage, slot.fence);
    director.bind_session_stage(&session, stage, turn)?;
    director.bind_session_remote(&session, remote_target, turn)?;

    for config in slot_session_configs(&slot) {
        turn.to(path::<AcpSessions>(())).send(&SetSessionConfig { session: session.clone(), config })?;
    }

    let _ = is_worker;
    director.enqueue_append(
        PendingAppend {
            events: vec![PendingEvent::SpawnSlot(Box::new(SpawnSlotBatch {
                workspace_stage,
                branch: branch_head,
                session,
                profile,
                slot,
                system_prompt,
                branch_label,
            }))],
            ack: AppendAck::None,
        },
        turn,
    )
}

fn resolve_slot_session(
    director: &SwarmDirector,
    run_id: SwarmRunId,
    node_id: &NodeId,
    turn: &mut Turn<'_, SwarmDirector>,
) -> Option<SessionId> {
    let key = SwarmSlotKey::new(run_id, node_id.clone());
    if let Some(binding) = director.slot_sessions.get(&key) {
        return Some(binding.session.clone());
    }
    match swarm_slot_session_id(&key) {
        Ok(session) => Some(session),
        Err(why) => {
            turn.log(Level::Error, format_args!("could not resolve swarm slot session id: {why}"));
            None
        }
    }
}

fn resolve_transport(
    transport: &SlotTransport,
    default_profile: &str,
) -> (AgentProfileName, Option<RemoteEndpointTarget>) {
    match transport {
        SlotTransport::LocalProfile { profile } => {
            let parsed = AgentProfileName::parse(profile.as_str().trim())
                .or_else(|_| AgentProfileName::parse(default_profile.trim()))
                .unwrap_or_else(|_| {
                    AgentProfileName::parse(DEFAULT_ACP_PROFILE)
                        .unwrap_or_else(|_| unreachable!("DEFAULT_ACP_PROFILE is a valid AgentProfileName"))
                });
            (parsed, None)
        }
        SlotTransport::RemoteHttp { endpoint, auth_secret } => {
            let fallback = AgentProfileName::parse(default_profile.trim()).unwrap_or_else(|_| {
                AgentProfileName::parse(DEFAULT_ACP_PROFILE)
                    .unwrap_or_else(|_| unreachable!("DEFAULT_ACP_PROFILE is a valid AgentProfileName"))
            });
            let remote = RemoteEndpointTarget { endpoint: endpoint.clone(), auth_secret: auth_secret.clone() };
            (fallback, Some(remote))
        }
    }
}

impl SwarmDirector {
    #[must_use]
    pub fn genesis_loading(&self) -> bool {
        let release_loading = matches!(self.release_state, ReleaseState::Reading(_));
        let main_loading = matches!(self.main_source_state, MainSourceState::Reading(_));
        release_loading || main_loading
    }

    pub fn bind_session_stage(
        &mut self,
        session: &SessionId,
        stage: aethereal_bloomery_acp::SessionStage,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        if self.bound_session_stages.get(session) == Some(&stage) {
            return Ok(());
        }
        self.bound_session_stages.insert(session.clone(), stage);
        turn.to(path::<AcpSessions>(())).send(&BindSessionStage { session: session.clone(), stage })?;
        Ok(())
    }

    pub fn bind_session_remote(
        &mut self,
        session: &SessionId,
        remote: Option<RemoteEndpointTarget>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        if self.bound_session_remotes.get(session) == remote.as_ref() {
            return Ok(());
        }
        match &remote {
            Some(target) => {
                self.bound_session_remotes.insert(session.clone(), target.clone());
            }
            None => {
                self.bound_session_remotes.remove(session);
            }
        }
        turn.to(path::<AcpSessions>(())).send(&BindSessionRemote { session: session.clone(), remote })?;
        Ok(())
    }
}
