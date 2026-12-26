//! Safe-point live topology mutation helpers for [`SwarmGraph`] (Bloomery ADR-0006).

use crate::events::{NodePhase, SwarmEffect, SwarmGraphMutated};
use crate::graph::{Edge, EdgeId, GraphValidationError, NodeId, NodeKind, SwarmGraph, SwarmGraphOp};
use crate::machine::{NodeRuntimeState, PendingMutation, SwarmState};
use alloc::collections::BTreeSet;
use alloc::vec::Vec;
use core::mem;

/// Applies `mutation` immediately if safe (or if `mutation.interrupt` is true), otherwise defers it to
/// `state.pending_mutations` until every affected active worker reaches a turn boundary.
pub fn handle_graph_mutation(state: &mut SwarmState, mutation: &SwarmGraphMutated, effects: &mut Vec<SwarmEffect>) {
    let blocking_workers = active_workers_touched(&mutation.ops, state);
    if !blocking_workers.is_empty() && !mutation.interrupt {
        state.pending_mutations.push(PendingMutation { ops: mutation.ops.clone(), waiting_on: blocking_workers });
        return;
    }

    if mutation.interrupt {
        for worker_id in &blocking_workers {
            if let Some(runtime) = state.nodes.get_mut(worker_id) {
                runtime.phase = NodePhase::Idle;
            }
            effects.push(SwarmEffect::CancelSlot { node_id: worker_id.clone() });
        }
    }

    let _ = apply_ops_atomically(state, &mutation.ops);
}

/// Flushes any queued [`PendingMutation`] whose blocking workers have left [`NodePhase::Working`].
pub fn flush_ready_mutations(state: &mut SwarmState) {
    let mut still_waiting = Vec::new();
    let pending = mem::take(&mut state.pending_mutations);
    for item in pending {
        let blocked = item.waiting_on.iter().any(|id| is_node_working(state, id));
        if blocked {
            still_waiting.push(item);
        } else {
            let _ = apply_ops_atomically(state, &item.ops);
        }
    }
    state.pending_mutations = still_waiting;
}

/// Validates and applies `ops` atomically against a candidate clone of `state.graph`.
pub fn apply_ops_atomically(state: &mut SwarmState, ops: &[SwarmGraphOp]) -> Result<(), GraphValidationError> {
    let mut candidate = state.graph.clone();
    for op in ops {
        apply_single_op(&mut candidate, op)?;
    }
    candidate.validate()?;
    candidate.version = candidate.version.saturating_add(1);

    for node in &candidate.nodes {
        state.nodes.entry(node.id.clone()).or_default();
    }
    let valid_ids: BTreeSet<NodeId> = candidate.nodes.iter().map(|node| node.id.clone()).collect();
    state.nodes.retain(|id, _| valid_ids.contains(id));
    state.graph = candidate;
    Ok(())
}

fn active_workers_touched(ops: &[SwarmGraphOp], state: &SwarmState) -> Vec<NodeId> {
    let mut touched = BTreeSet::new();
    for op in ops {
        match op {
            SwarmGraphOp::RemoveNode(id) | SwarmGraphOp::UpdateNodeConfig { node: id, .. } => {
                if is_worker_working(state, id) {
                    touched.insert(id.clone());
                }
            }
            SwarmGraphOp::DisconnectEdge(edge_id) => {
                if let Some(edge) = state.graph.edges.iter().find(|edge| &edge.id == edge_id) {
                    if is_worker_working(state, &edge.from) {
                        touched.insert(edge.from.clone());
                    }
                    if is_worker_working(state, &edge.to) {
                        touched.insert(edge.to.clone());
                    }
                }
            }
            SwarmGraphOp::InsertGateOnEdge { target_edge, .. } => {
                if let Some(edge) = state.graph.edges.iter().find(|edge| &edge.id == target_edge) {
                    if is_worker_working(state, &edge.to) {
                        touched.insert(edge.to.clone());
                    }
                }
            }
            SwarmGraphOp::AddStage(_)
            | SwarmGraphOp::AddNode(_)
            | SwarmGraphOp::ConnectEdge(_)
            | SwarmGraphOp::AttachOracle { .. } => {}
        }
    }
    touched.into_iter().collect()
}

fn is_node_working(state: &SwarmState, id: &NodeId) -> bool {
    state.nodes.get(id).is_some_and(|runtime: &NodeRuntimeState| runtime.phase == NodePhase::Working)
}

fn is_worker_working(state: &SwarmState, id: &NodeId) -> bool {
    if !is_node_working(state, id) {
        return false;
    }
    state.graph.node(id).is_some_and(|node| matches!(node.kind, NodeKind::Worker { .. }))
}

fn apply_single_op(graph: &mut SwarmGraph, op: &SwarmGraphOp) -> Result<(), GraphValidationError> {
    match op {
        SwarmGraphOp::AddStage(stage) => {
            graph.stages.push(stage.clone());
        }
        SwarmGraphOp::AddNode(node) => {
            graph.nodes.push(node.clone());
        }
        SwarmGraphOp::RemoveNode(node_id) => {
            graph.nodes.retain(|node| &node.id != node_id);
            graph.edges.retain(|edge| &edge.from != node_id && &edge.to != node_id);
        }
        SwarmGraphOp::ConnectEdge(edge) => {
            graph.edges.push(edge.clone());
        }
        SwarmGraphOp::DisconnectEdge(edge_id) => {
            graph.edges.retain(|edge| &edge.id != edge_id);
        }
        SwarmGraphOp::AttachOracle { oracle_node, oracle } => {
            let Some(node) = graph.node_mut(oracle_node) else {
                return Err(GraphValidationError::UnknownEdgeEndpoint {
                    edge: EdgeId::from_static("attach-oracle"),
                    endpoint: oracle_node.clone(),
                });
            };
            if let NodeKind::Oracle { oracles } = &mut node.kind {
                oracles.push(oracle.clone());
            }
        }
        SwarmGraphOp::UpdateNodeConfig { node: node_id, slot } => {
            if let Some(node) = graph.node_mut(node_id) {
                match &mut node.kind {
                    NodeKind::Worker { slot: current, .. }
                    | NodeKind::ExpertGate { slot: current, .. }
                    | NodeKind::Watcher { slot: current, .. } => {
                        *current = slot.clone();
                    }
                    NodeKind::Oracle { .. } | NodeKind::OwnerGate { .. } | NodeKind::Board => {}
                }
            }
        }
        SwarmGraphOp::InsertGateOnEdge {
            target_edge,
            gate,
            incoming_edge_id,
            outgoing_edge_id,
            outgoing_condition,
        } => {
            let Some(position) = graph.edges.iter().position(|edge| &edge.id == target_edge) else {
                return Err(GraphValidationError::UnknownEdgeEndpoint {
                    edge: target_edge.clone(),
                    endpoint: gate.id.clone(),
                });
            };
            let existing = graph.edges.remove(position);
            let gate_id = gate.id.clone();
            graph.nodes.push(gate.clone());
            graph.edges.push(Edge {
                id: incoming_edge_id.clone(),
                from: existing.from,
                to: gate_id.clone(),
                condition: existing.condition,
            });
            graph.edges.push(Edge {
                id: outgoing_edge_id.clone(),
                from: gate_id,
                to: existing.to,
                condition: *outgoing_condition,
            });
        }
    }
    Ok(())
}
