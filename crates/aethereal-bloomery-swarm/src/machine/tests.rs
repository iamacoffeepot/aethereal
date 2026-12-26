//! Deterministic unit tests for `aethereal-bloomery-swarm` (blueprints, `Plain` wire round-trips, tool fences,
//! panel quorum aggregation, state-machine routing, safe-point live topology edits, watchers, taste-forks, and
//! federated artifact requests).

use crate::blueprints::{atelier, council, crystallize, foundry};
use crate::critique::{
    InfoFence, MAX_MUST_FIX_ITEMS, MustFixItem, QuorumRule, Verdict, VerdictKind, aggregate_panel_verdicts,
    offered_tools, painterly_medium_panel,
};
use crate::events::{
    NodePhase, PauseReason, SuggestionCategory, SuggestionResolution, SuggestionStatus, SwarmArtifactRequested,
    SwarmEffect, SwarmEvent, SwarmGraphMutated, SwarmHeadAdvanced, SwarmNodeTransitioned, SwarmRunStarted,
    SwarmSuggestionProposed, SwarmSuggestionResolved, SwarmTasteForkAnswered, SwarmTasteForkRaised,
    SwarmVerdictRecorded,
};
use crate::graph::{
    Edge, EdgeCondition, EdgeId, GraphValidationError, Node, NodeId, NodeKind, OracleRef, SlotConfig, StageId,
    SwarmGraph, SwarmGraphOp,
};
use crate::machine::{RunStatus, SwarmState, advance};
use aethereal_data::{Budget, Digest, Str, from_bytes, text, to_bytes};
use alloc::vec;
use alloc::vec::Vec;

const WIRE_BUDGET_BYTES: usize = 1_048_576;

fn sample_oracles() -> Vec<OracleRef> {
    vec![OracleRef::labeled(text!("tests pass")), OracleRef::labeled(text!("frame_budget_millis = 1.0"))]
}

#[test]
fn starter_blueprints_validate_and_roundtrip_plain() {
    let graphs = [
        foundry(text!("crates/example-render"), sample_oracles()),
        atelier(text!("assets/character-a"), sample_oracles()),
        crystallize(text!("crates/example-convert"), sample_oracles()),
        council(sample_oracles()),
    ];

    for graph in graphs {
        graph.validate().expect("starter blueprint must satisfy every graph invariant");
        let encoded = to_bytes(&graph).expect("SwarmGraph must encode as Plain");
        let decoded: SwarmGraph =
            from_bytes(&encoded, &mut Budget::new(WIRE_BUDGET_BYTES)).expect("SwarmGraph must decode as Plain");
        assert_eq!(decoded, graph);
    }
}

#[test]
fn info_fences_enforce_blind_visual_and_readonly_watcher_boundaries() {
    let visual = offered_tools(InfoFence::VisualOnly);
    assert!(visual.contains(&"bloomery.read_artifact_image"));
    assert!(visual.contains(&"bloomery.swarm_submit_verdict"));
    assert!(!visual.iter().any(|tool| tool.contains("source_") || tool.contains("write") || tool.contains("build")));

    let watcher = offered_tools(InfoFence::ReadOnlyWatcher);
    assert!(watcher.contains(&"bloomery.swarm_propose_suggestion"));
    assert!(!watcher.iter().any(|tool| tool.contains("write") || tool.contains("commit") || tool.contains("enqueue")));
}

#[test]
fn graph_validation_rejects_fence_escalation_and_forward_cycles() {
    let mut bad_watcher = foundry(text!("crates/example"), sample_oracles());
    let watcher = bad_watcher.node_mut(&NodeId::from_static("code-advisor")).expect("foundry has code-advisor");
    if let NodeKind::Watcher { slot, .. } = &mut watcher.kind {
        slot.fence = InfoFence::ScopedWorker;
    }
    assert_eq!(
        bad_watcher.validate(),
        Err(GraphValidationError::WatcherNotReadOnly(NodeId::from_static("code-advisor")))
    );

    let mut cyclic = foundry(text!("crates/example"), sample_oracles());
    cyclic.edges.push(Edge {
        id: EdgeId::from_static("e-illegal-forward-cycle"),
        from: NodeId::from_static("builder"),
        to: NodeId::from_static("architect"),
        condition: EdgeCondition::Always,
    });
    assert_eq!(cyclic.validate(), Err(GraphValidationError::ForwardCycleDetected));
}

#[test]
fn panel_quorum_prioritizes_overlapping_defects_caps_at_five_and_detects_taste_fork() {
    let make_fault = |loc: &'static str, defect: &'static str| MustFixItem {
        location: Str::from_static(loc),
        observable_defect: Str::from_static(defect),
        concrete_fix_target: text!("fix"),
    };

    let verdicts = [
        Verdict {
            judge_id: text!("silhouette"),
            kind: VerdictKind::Rework,
            summary: text!("rework"),
            must_fix: vec![
                make_fault("hairline", "too stiff"),
                make_fault("eyes", "too tall"),
                make_fault("jaw", "pinched"),
                make_fault("collar", "gap"),
            ],
            do_not_regress: vec![text!("Rose lenses"), text!("Paper grain")],
        },
        Verdict {
            judge_id: text!("watercolor"),
            kind: VerdictKind::Rework,
            summary: text!("rework"),
            must_fix: vec![
                make_fault("Eyes", "unfocused gaze"),
                make_fault("lip-plane", "flat"),
                make_fault("chin-shadow", "missing"),
            ],
            do_not_regress: vec![text!("rose lenses")],
        },
    ];

    let panel = aggregate_panel_verdicts(QuorumRule::UnanimousPassOrOverlapRework, &verdicts);
    assert_eq!(panel.kind, VerdictKind::Rework);
    assert_eq!(panel.must_fix.len(), MAX_MUST_FIX_ITEMS);
    assert_eq!(panel.must_fix[0].location.as_str(), "eyes");
    assert_eq!(panel.do_not_regress.len(), 2);

    let fork_verdicts = [
        Verdict {
            judge_id: text!("a"),
            kind: VerdictKind::Pass,
            summary: text!("pass"),
            must_fix: Vec::new(),
            do_not_regress: Vec::new(),
        },
        Verdict {
            judge_id: text!("b"),
            kind: VerdictKind::TasteFork,
            summary: text!("fork"),
            must_fix: Vec::new(),
            do_not_regress: Vec::new(),
        },
    ];
    let forked = aggregate_panel_verdicts(QuorumRule::UnanimousPassOrOverlapRework, &fork_verdicts);
    assert_eq!(forked.kind, VerdictKind::TasteFork);

    let empty = aggregate_panel_verdicts(QuorumRule::UnanimousPassOrOverlapRework, &[]);
    assert_eq!(empty.kind, VerdictKind::Rework);
}

#[test]
fn foundry_happy_path_routes_architect_to_builder_to_reviewer_to_patch_queue() {
    let graph = foundry(text!("crates/example-render"), sample_oracles());
    let mut state = SwarmState::new(graph.clone());

    let start_effects = advance(
        &mut state,
        &SwarmEvent::RunStarted(SwarmRunStarted {
            run_id: text!("run-1"),
            project_id: text!("proj-engine"),
            goal: text!("Implement pipeline"),
            graph,
        }),
    );
    assert!(start_effects.iter().any(|e| matches!(
        e,
        SwarmEffect::PromptSlot { node_id, fence: InfoFence::ScopedWorker, .. } if node_id.as_str() == "architect"
    )));

    let to_builder = advance(
        &mut state,
        &SwarmEvent::NodeTransitioned(SwarmNodeTransitioned {
            run_id: text!("run-1"),
            node_id: NodeId::from_static("architect"),
            phase: NodePhase::Done,
            branch: Some(text!("branch/swarm-arch")),
            summary: text!("ADR seams ready"),
            artifact_digests: Vec::new(),
        }),
    );
    assert!(to_builder.iter().any(|e| matches!(
        e,
        SwarmEffect::PromptSlot { node_id, .. } if node_id.as_str() == "builder"
    )));

    let to_reviewer = advance(
        &mut state,
        &SwarmEvent::NodeTransitioned(SwarmNodeTransitioned {
            run_id: text!("run-1"),
            node_id: NodeId::from_static("builder"),
            phase: NodePhase::Done,
            branch: Some(text!("branch/swarm-build-1")),
            summary: text!("Built and tested (0.48 ms)"),
            artifact_digests: Vec::new(),
        }),
    );
    assert!(to_reviewer.iter().any(|e| matches!(
        e,
        SwarmEffect::PromptSlot { node_id, fence: InfoFence::CodeReadOnly, .. }
            if node_id.as_str() == "adversarial-reviewer"
    )));

    let pass_verdict = aggregate_panel_verdicts(
        QuorumRule::UnanimousPassOrOverlapRework,
        &[Verdict {
            judge_id: text!("reviewer"),
            kind: VerdictKind::Pass,
            summary: text!("All gates pass"),
            must_fix: Vec::new(),
            do_not_regress: Vec::new(),
        }],
    );
    let to_queue = advance(
        &mut state,
        &SwarmEvent::VerdictRecorded(SwarmVerdictRecorded {
            run_id: text!("run-1"),
            gate_id: NodeId::from_static("adversarial-reviewer"),
            verdict: pass_verdict,
        }),
    );
    assert!(to_queue.iter().any(|e| matches!(
        e,
        SwarmEffect::EnqueuePatch { branch: Some(branch), .. } if branch.as_str() == "branch/swarm-build-1"
    )));
}

#[test]
fn rework_loop_pauses_and_hibernates_when_hitting_max_rework_rounds() {
    let mut graph = foundry(text!("crates/example"), sample_oracles());
    graph.limits.max_rework_rounds = 1;
    let mut state = SwarmState::new(graph.clone());

    let _ = advance(
        &mut state,
        &SwarmEvent::RunStarted(SwarmRunStarted {
            run_id: text!("run-rework"),
            project_id: text!("proj-engine"),
            goal: text!("Loop test"),
            graph,
        }),
    );

    let rework = aggregate_panel_verdicts(
        QuorumRule::UnanimousPassOrOverlapRework,
        &[Verdict {
            judge_id: text!("reviewer"),
            kind: VerdictKind::Rework,
            summary: text!("1 fault"),
            must_fix: vec![MustFixItem {
                location: text!("seam.rs"),
                observable_defect: text!("crack at LOD 3"),
                concrete_fix_target: text!("weld shared edge"),
            }],
            do_not_regress: Vec::new(),
        }],
    );

    let first_rework = advance(
        &mut state,
        &SwarmEvent::VerdictRecorded(SwarmVerdictRecorded {
            run_id: text!("run-rework"),
            gate_id: NodeId::from_static("adversarial-reviewer"),
            verdict: rework.clone(),
        }),
    );
    assert_eq!(state.status, RunStatus::Running);
    assert!(first_rework.iter().any(|e| matches!(
        e,
        SwarmEffect::PromptSlot { node_id, .. } if node_id.as_str() == "builder"
    )));

    let second_rework = advance(
        &mut state,
        &SwarmEvent::VerdictRecorded(SwarmVerdictRecorded {
            run_id: text!("run-rework"),
            gate_id: NodeId::from_static("adversarial-reviewer"),
            verdict: rework,
        }),
    );
    assert_eq!(
        state.status,
        RunStatus::Paused(PauseReason::ReworkLimitReached { node_id: NodeId::from_static("builder") })
    );
    assert!(second_rework.iter().any(|e| matches!(e, SwarmEffect::HibernateSlot { .. })));
}

#[test]
fn live_graph_mutation_applies_immediately_when_safe_and_defers_or_interrupts_active_worker() {
    let graph = foundry(text!("crates/example"), sample_oracles());
    let mut state = SwarmState::new(graph.clone());

    let _ = advance(
        &mut state,
        &SwarmEvent::RunStarted(SwarmRunStarted {
            run_id: text!("run-live"),
            project_id: text!("proj-engine"),
            goal: text!("Live edit test"),
            graph,
        }),
    );

    // 1. Safe non-destructive injection on upcoming edge `builder -> adversarial-reviewer` applies immediately.
    let injected_gate = Node {
        id: NodeId::from_static("visual-autopsy"),
        stage_id: StageId::from_static("stage-verify"),
        title: text!("Injected Medium Check"),
        kind: NodeKind::ExpertGate { card: painterly_medium_panel(), slot: SlotConfig::local(InfoFence::VisualOnly) },
    };
    let effects_safe = advance(
        &mut state,
        &SwarmEvent::GraphMutated(SwarmGraphMutated {
            run_id: text!("run-live"),
            ops: vec![SwarmGraphOp::InsertGateOnEdge {
                target_edge: EdgeId::from_static("e-build-review"),
                gate: injected_gate,
                incoming_edge_id: EdgeId::from_static("e-build-autopsy"),
                outgoing_edge_id: EdgeId::from_static("e-autopsy-review"),
                outgoing_condition: EdgeCondition::Analysis,
            }],
            interrupt: false,
        }),
    );
    assert!(effects_safe.is_empty());
    assert_eq!(state.graph.version, 2);
    assert!(state.graph.node(&NodeId::from_static("visual-autopsy")).is_some());

    // 2. Updating the currently working `architect` with `interrupt: false` defers until turn boundary.
    let mut updated_slot = SlotConfig::local(InfoFence::ScopedWorker);
    updated_slot.effort = text!("max");
    let _ = advance(
        &mut state,
        &SwarmEvent::GraphMutated(SwarmGraphMutated {
            run_id: text!("run-live"),
            ops: vec![SwarmGraphOp::UpdateNodeConfig {
                node: NodeId::from_static("architect"),
                slot: updated_slot.clone(),
            }],
            interrupt: false,
        }),
    );
    assert_eq!(state.graph.version, 2);
    assert_eq!(state.pending_mutations.len(), 1);

    // Completing `architect` flushes the deferred mutation cleanly.
    let _ = advance(
        &mut state,
        &SwarmEvent::NodeTransitioned(SwarmNodeTransitioned {
            run_id: text!("run-live"),
            node_id: NodeId::from_static("architect"),
            phase: NodePhase::Done,
            branch: None,
            summary: text!("done"),
            artifact_digests: Vec::new(),
        }),
    );
    assert_eq!(state.graph.version, 3);
    assert!(state.pending_mutations.is_empty());

    // 3. Interrupting the now-working `builder` cancels it immediately and applies.
    let interrupt_effects = advance(
        &mut state,
        &SwarmEvent::GraphMutated(SwarmGraphMutated {
            run_id: text!("run-live"),
            ops: vec![SwarmGraphOp::UpdateNodeConfig { node: NodeId::from_static("builder"), slot: updated_slot }],
            interrupt: true,
        }),
    );
    assert_eq!(state.graph.version, 4);
    assert!(interrupt_effects.iter().any(|e| matches!(
        e,
        SwarmEffect::CancelSlot { node_id } if node_id.as_str() == "builder"
    )));
}

#[test]
fn watcher_respects_cooldown_deduplicates_suggestions_and_handles_promote_and_dismiss() {
    let graph = foundry(text!("crates/example"), sample_oracles());
    let mut state = SwarmState::new(graph.clone());
    let _ = advance(
        &mut state,
        &SwarmEvent::RunStarted(SwarmRunStarted {
            run_id: text!("run-watch"),
            project_id: text!("proj-engine"),
            goal: text!("Watch test"),
            graph,
        }),
    );

    let wave1 = advance(
        &mut state,
        &SwarmEvent::HeadAdvanced(SwarmHeadAdvanced {
            run_id: text!("run-watch"),
            head_ref: text!("abc1234"),
            now_millis: 1_000_000,
        }),
    );
    assert!(wave1.iter().any(|e| matches!(
        e,
        SwarmEffect::PromptSlot { node_id, fence: InfoFence::ReadOnlyWatcher, .. }
            if node_id.as_str() == "code-advisor"
    )));

    // Within 900_000 ms cooldown -> ignored.
    let suppressed = advance(
        &mut state,
        &SwarmEvent::HeadAdvanced(SwarmHeadAdvanced {
            run_id: text!("run-watch"),
            head_ref: text!("def5678"),
            now_millis: 1_100_000,
        }),
    );
    assert!(suppressed.is_empty());

    // Duplicate `(category, dedupe_key)` updates in place rather than multiplying rows.
    let _ = advance(
        &mut state,
        &SwarmEvent::SuggestionProposed(SwarmSuggestionProposed {
            run_id: text!("run-watch"),
            suggestion_id: text!("sug-1"),
            category: SuggestionCategory::Perf,
            dedupe_key: text!("Bake::build_tree"),
            title: text!("Build part tree once"),
            location: text!("src/bake.rs"),
            rationale: text!("Avoid per-level rebuild"),
        }),
    );
    let _ = advance(
        &mut state,
        &SwarmEvent::SuggestionProposed(SwarmSuggestionProposed {
            run_id: text!("run-watch"),
            suggestion_id: text!("sug-2"),
            category: SuggestionCategory::Perf,
            dedupe_key: text!("  bake::build_tree  "),
            title: text!("Build each part tree once"),
            location: text!("src/bake.rs"),
            rationale: text!("Avoid per-level rebuild"),
        }),
    );
    assert_eq!(state.suggestions.len(), 1);
    assert_eq!(state.open_suggestion_count(), 1);

    let promote_effects = advance(
        &mut state,
        &SwarmEvent::SuggestionResolved(SwarmSuggestionResolved {
            run_id: text!("run-watch"),
            suggestion_id: text!("sug-1"),
            action: SuggestionResolution::Promoted,
            target_worker: Some(NodeId::from_static("builder")),
        }),
    );
    assert_eq!(state.suggestions[0].status, SuggestionStatus::Promoted);
    assert!(promote_effects.iter().any(|e| matches!(
        e,
        SwarmEffect::PromptSlot { node_id, .. } if node_id.as_str() == "builder"
    )));

    let _ = advance(
        &mut state,
        &SwarmEvent::SuggestionProposed(SwarmSuggestionProposed {
            run_id: text!("run-watch"),
            suggestion_id: text!("sug-3"),
            category: SuggestionCategory::Simplify,
            dedupe_key: text!("union-find"),
            title: text!("Wrap union-find helper"),
            location: text!("src/seam.rs"),
            rationale: text!("Deduplicate two copies"),
        }),
    );
    let _ = advance(
        &mut state,
        &SwarmEvent::SuggestionResolved(SwarmSuggestionResolved {
            run_id: text!("run-watch"),
            suggestion_id: text!("sug-3"),
            action: SuggestionResolution::Dismissed,
            target_worker: None,
        }),
    );
    assert_eq!(state.dismissed_suggestion_count(), 1);
}

#[test]
fn taste_fork_and_federated_artifact_request_pause_and_resume_cleanly() {
    let graph = atelier(text!("assets/character-a"), sample_oracles());
    let mut state = SwarmState::new(graph.clone());
    let _ = advance(
        &mut state,
        &SwarmEvent::RunStarted(SwarmRunStarted {
            run_id: text!("run-atelier"),
            project_id: text!("proj-charlab"),
            goal: text!("Lookdev pass"),
            graph,
        }),
    );

    // 1. Federated artifact request parks `lookdev-lane` and emits cross-project request.
    let req_effects = advance(
        &mut state,
        &SwarmEvent::ArtifactRequested(SwarmArtifactRequested {
            run_id: text!("run-atelier"),
            request_id: text!("req-12"),
            requesting_node: NodeId::from_static("lookdev-lane"),
            target_project: text!("proj-canon"),
            specification: text!("Canon palette pack"),
            fulfilled_digest: None,
        }),
    );
    assert!(req_effects.iter().any(|e| matches!(
        e,
        SwarmEffect::EmitArtifactRequest { request_id, target_project, .. }
            if request_id.as_str() == "req-12" && target_project.as_str() == "proj-canon"
    )));

    // Fulfilling with a BLAKE3 digest mounts read-only pin and wakes the worker.
    let pinned_digest = Digest::of(b"canon-pack-v1");
    let wake_effects = advance(
        &mut state,
        &SwarmEvent::ArtifactRequested(SwarmArtifactRequested {
            run_id: text!("run-atelier"),
            request_id: text!("req-12"),
            requesting_node: NodeId::from_static("lookdev-lane"),
            target_project: text!("proj-canon"),
            specification: text!("Canon palette pack"),
            fulfilled_digest: Some(pinned_digest),
        }),
    );
    assert_eq!(state.status, RunStatus::Running);
    assert!(wake_effects.iter().any(|e| matches!(
        e,
        SwarmEffect::PromptSlot { node_id, .. } if node_id.as_str() == "lookdev-lane"
    )));

    // 2. Raising a TasteFork pauses and answering resumes cleanly into OwnerGate.
    let _ = advance(
        &mut state,
        &SwarmEvent::TasteForkRaised(SwarmTasteForkRaised {
            run_id: text!("run-atelier"),
            fork_id: text!("fork-expr"),
            gate_id: NodeId::from_static("blind-visual-panel"),
            prompt: text!("Solemn vs gentle smile?"),
            options: vec![text!("Option A"), text!("Option B")],
            artifact_digests: vec![pinned_digest],
        }),
    );
    assert_eq!(state.status, RunStatus::Paused(PauseReason::TasteFork { fork_id: text!("fork-expr") }));

    let answer_effects = advance(
        &mut state,
        &SwarmEvent::TasteForkAnswered(SwarmTasteForkAnswered {
            run_id: text!("run-atelier"),
            fork_id: text!("fork-expr"),
            choice: text!("Option A"),
            approve_advance: true,
        }),
    );
    assert_eq!(state.status, RunStatus::Running);
    assert!(answer_effects.iter().any(|e| matches!(e, SwarmEffect::EnqueuePatch { .. })));
}
