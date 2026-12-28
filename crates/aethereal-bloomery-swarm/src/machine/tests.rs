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
    SwarmEffect, SwarmEvent, SwarmGraphMutated, SwarmHeadAdvanced, SwarmNodeTransitioned, SwarmRunCompleted,
    SwarmRunStarted, SwarmSuggestionProposed, SwarmSuggestionResolved, SwarmTasteForkAnswered, SwarmTasteForkRaised,
    SwarmVerdictRecorded,
};
use crate::graph::{ArtifactRequestId, OracleThreshold, SuggestionId, TasteForkId};
use crate::graph::{
    Edge, EdgeCondition, EdgeId, GraphValidationError, Node, NodeId, NodeKind, OracleRef, SlotConfig, StageId,
    SwarmGraph, SwarmGraphOp,
};
use crate::machine::{RunStatus, SwarmState, advance};
use aethereal_bloomery_journal::{HeadRef, ProjectId, StageId as WorkspaceStageId, SwarmRunId};
use aethereal_data::{Budget, Digest, Str, from_bytes, text, to_bytes};
use alloc::vec;
use alloc::vec::Vec;

const WIRE_BUDGET_BYTES: usize = 1_048_576;

fn sample_oracles() -> Vec<OracleRef> {
    vec![
        OracleRef::labeled(text!("tests pass")),
        OracleRef::with_threshold(
            text!("frame_budget_millis = 1.0"),
            OracleThreshold::max(text!("frame_millis"), text!("Frame Time"), text!("millis"), 1_000_000, text!("1.0")),
        ),
    ]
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
    assert_eq!(
        visual,
        &["bloomery.read_artifact_image", "bloomery.capture_ui_sandbox", "bloomery.swarm_submit_verdict"]
    );
    assert!(!visual.iter().any(|tool| tool.contains("board")
        || tool.contains("source_")
        || tool.contains("write")
        || tool.contains("build")
        || tool.contains("enqueue")));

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
            run_id: SwarmRunId::new(1),
            stage: WorkspaceStageId::Project(ProjectId::new(1)),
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
            run_id: SwarmRunId::new(1),
            node_id: NodeId::from_static("architect"),
            phase: NodePhase::Done,
            branch: Some(HeadRef::SwarmWorker { run: SwarmRunId::new(1), lane: text!("arch") }),
            summary: text!("ADR seams ready"),
            artifact_digests: Vec::new(),
            metrics: Vec::new(),
        }),
    );
    assert!(to_builder.iter().any(|e| matches!(
        e,
        SwarmEffect::PromptSlot { node_id, .. } if node_id.as_str() == "builder"
    )));

    let to_reviewer = advance(
        &mut state,
        &SwarmEvent::NodeTransitioned(SwarmNodeTransitioned {
            run_id: SwarmRunId::new(1),
            node_id: NodeId::from_static("builder"),
            phase: NodePhase::Done,
            branch: Some(HeadRef::SwarmWorker { run: SwarmRunId::new(1), lane: text!("build-1") }),
            summary: text!("Built and tested (0.48 ms)"),
            artifact_digests: Vec::new(),
            metrics: Vec::new(),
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
            run_id: SwarmRunId::new(1),
            gate_id: NodeId::from_static("adversarial-reviewer"),
            verdict: pass_verdict,
        }),
    );
    assert!(to_queue.iter().any(|e| matches!(
        e,
        SwarmEffect::EnqueuePatch { branch: Some(branch), .. } if branch.to_ref_name().as_str() == "branch/swarm-1-build-1"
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
            run_id: SwarmRunId::new(2),
            stage: WorkspaceStageId::Project(ProjectId::new(1)),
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
            run_id: SwarmRunId::new(2),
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
            run_id: SwarmRunId::new(2),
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
            run_id: SwarmRunId::new(3),
            stage: WorkspaceStageId::Project(ProjectId::new(1)),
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
            run_id: SwarmRunId::new(3),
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
            run_id: SwarmRunId::new(3),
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
            run_id: SwarmRunId::new(3),
            node_id: NodeId::from_static("architect"),
            phase: NodePhase::Done,
            branch: None,
            summary: text!("done"),
            artifact_digests: Vec::new(),
            metrics: Vec::new(),
        }),
    );
    assert_eq!(state.graph.version, 3);
    assert!(state.pending_mutations.is_empty());

    // 3. Interrupting the now-working `builder` cancels it immediately and applies.
    let interrupt_effects = advance(
        &mut state,
        &SwarmEvent::GraphMutated(SwarmGraphMutated {
            run_id: SwarmRunId::new(3),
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
            run_id: SwarmRunId::new(4),
            stage: WorkspaceStageId::Project(ProjectId::new(1)),
            goal: text!("Watch test"),
            graph,
        }),
    );

    let wave1 = advance(
        &mut state,
        &SwarmEvent::HeadAdvanced(SwarmHeadAdvanced {
            run_id: SwarmRunId::new(4),
            head_ref: HeadRef::EngineMain,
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
            run_id: SwarmRunId::new(4),
            head_ref: HeadRef::Project(ProjectId::new(1)),
            now_millis: 1_100_000,
        }),
    );
    assert!(suppressed.is_empty());

    // Duplicate `(category, dedupe_key)` updates in place rather than multiplying rows.
    let _ = advance(
        &mut state,
        &SwarmEvent::SuggestionProposed(SwarmSuggestionProposed {
            run_id: SwarmRunId::new(4),
            suggestion_id: SuggestionId::new(SwarmRunId::new(1), 1),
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
            run_id: SwarmRunId::new(4),
            suggestion_id: SuggestionId::new(SwarmRunId::new(1), 2),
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
            run_id: SwarmRunId::new(4),
            suggestion_id: SuggestionId::new(SwarmRunId::new(1), 1),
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
            run_id: SwarmRunId::new(4),
            suggestion_id: SuggestionId::new(SwarmRunId::new(1), 3),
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
            run_id: SwarmRunId::new(4),
            suggestion_id: SuggestionId::new(SwarmRunId::new(1), 3),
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
            run_id: SwarmRunId::new(5),
            stage: WorkspaceStageId::Project(ProjectId::new(2)),
            goal: text!("Lookdev pass"),
            graph,
        }),
    );

    // 1. Federated artifact request parks `lookdev-lane` and emits cross-project request.
    let req_effects = advance(
        &mut state,
        &SwarmEvent::ArtifactRequested(SwarmArtifactRequested {
            run_id: SwarmRunId::new(5),
            request_id: ArtifactRequestId::new(SwarmRunId::new(5), 12),
            requesting_node: NodeId::from_static("lookdev-lane"),
            target_project: ProjectId::new(9),
            specification: text!("Canon palette pack"),
            fulfilled_digest: None,
            oracle_constraints: vec![text!("palette_colors <= 16")],
            mount_path: Some(text!("mounts/canon-palette")),
            source_head: None,
        }),
    );
    assert!(req_effects.iter().any(|e| matches!(
        e,
        SwarmEffect::EmitArtifactRequest { request_id, target_project, .. }
            if *request_id == ArtifactRequestId::new(SwarmRunId::new(5), 12) && *target_project == ProjectId::new(9)
    )));

    // Fulfilling with a BLAKE3 digest mounts read-only pin and wakes the worker.
    let pinned_digest = Digest::of(b"canon-pack-v1");
    let wake_effects = advance(
        &mut state,
        &SwarmEvent::ArtifactRequested(SwarmArtifactRequested {
            run_id: SwarmRunId::new(5),
            request_id: ArtifactRequestId::new(SwarmRunId::new(5), 12),
            requesting_node: NodeId::from_static("lookdev-lane"),
            target_project: ProjectId::new(9),
            specification: text!("Canon palette pack"),
            fulfilled_digest: Some(pinned_digest),
            oracle_constraints: vec![text!("palette_colors <= 16")],
            mount_path: Some(text!("mounts/canon-palette")),
            source_head: Some(HeadRef::Project(ProjectId::new(9))),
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
            run_id: SwarmRunId::new(5),
            fork_id: TasteForkId::new(NodeId::from_static("visual-panel"), 1),
            gate_id: NodeId::from_static("blind-visual-panel"),
            prompt: text!("Solemn vs gentle smile?"),
            options: vec![text!("Option A"), text!("Option B")],
            artifact_digests: vec![pinned_digest],
        }),
    );
    assert_eq!(
        state.status,
        RunStatus::Paused(PauseReason::TasteFork { fork_id: TasteForkId::new(NodeId::from_static("visual-panel"), 1) })
    );

    let answer_effects = advance(
        &mut state,
        &SwarmEvent::TasteForkAnswered(SwarmTasteForkAnswered {
            run_id: SwarmRunId::new(5),
            fork_id: TasteForkId::new(NodeId::from_static("visual-panel"), 1),
            choice: text!("Option A"),
            approve_advance: true,
        }),
    );
    assert_eq!(state.status, RunStatus::Running);
    assert!(answer_effects.iter().any(|e| matches!(e, SwarmEffect::EnqueuePatch { .. })));
}

fn find_visual_panel_prompt(effects: &[SwarmEffect]) -> &str {
    effects
        .iter()
        .find_map(|effect| match effect {
            SwarmEffect::PromptSlot { node_id, fence, directive }
                if node_id.as_str() == "blind-visual-panel" && *fence == InfoFence::VisualOnly =>
            {
                Some(directive.as_str())
            }
            _ => None,
        })
        .expect("must prompt blind-visual-panel under VisualOnly")
}

fn submit_lookdev_round(
    state: &mut SwarmState,
    digest: Digest,
    prose: &str,
    tris: &str,
    millis: &str,
) -> Vec<SwarmEffect> {
    use crate::visual::MetricReadout;
    advance(
        state,
        &SwarmEvent::NodeTransitioned(SwarmNodeTransitioned {
            run_id: SwarmRunId::new(6),
            node_id: NodeId::from_static("lookdev-lane"),
            phase: NodePhase::Done,
            branch: Some(HeadRef::SwarmWorker { run: SwarmRunId::new(6), lane: text!("lookdev") }),
            summary: Str::copy_str(prose),
            artifact_digests: vec![digest],
            metrics: vec![
                MetricReadout::lower_is_better(text!("triangles"), text!("tris"), text!("{tris}")),
                MetricReadout::lower_is_better(text!("frame_millis"), text!("millis"), text!("{millis}")),
            ],
        }),
    )
}

#[test]
fn visual_gate_binds_blind_fresh_r1_and_checklist_delta_r2_without_builder_prose() {
    // Catches builder prose leaking into blind VisualOnly evaluator directives, or Round 2+ failing to carry
    // previous-round digests alongside prior must_fix and do_not_regress checklists under ChecklistDelta.
    use crate::blueprints::atelier;
    use crate::critique::PanelVerdict;

    let ref_digest = Digest::of(b"oracle-reference-sheet");
    let r1_digest = Digest::of(b"lookdev-round-1-render");
    let r2_digest = Digest::of(b"lookdev-round-2-render");
    let graph = atelier(
        text!("assets/hero"),
        vec![
            OracleRef::pinned(text!("refs/hero_canon.png"), ProjectId::new(9), ref_digest),
            OracleRef::with_threshold(
                text!("max_triangles = 260000"),
                OracleThreshold::max(
                    text!("triangles"),
                    text!("Triangles"),
                    text!("tris"),
                    260_000_000_000,
                    text!("260000"),
                ),
            ),
            OracleRef::with_threshold(
                text!("frame_budget_millis = 1.0"),
                OracleThreshold::max(
                    text!("frame_millis"),
                    text!("Frame Time"),
                    text!("millis"),
                    1_000_000,
                    text!("1.0"),
                ),
            ),
        ],
    );
    let mut state = SwarmState::new(graph.clone());
    let _ = advance(
        &mut state,
        &SwarmEvent::RunStarted(SwarmRunStarted {
            run_id: SwarmRunId::new(6),
            stage: WorkspaceStageId::Project(ProjectId::new(3)),
            goal: text!("Lookdev hero portrait"),
            graph,
        }),
    );

    let r1_effects = submit_lookdev_round(
        &mut state,
        r1_digest,
        "BUILDER_PROSE_R1_SECRET: I tweaked the rim shader and think it looks awesome",
        "274000",
        "1.15",
    );
    let r1_prompt = find_visual_panel_prompt(&r1_effects);
    assert!(r1_prompt.contains("Round 1 · BlindFresh"));
    assert!(r1_prompt.contains(text!("{r1_digest}").as_str()));
    assert!(r1_prompt.contains(text!("{ref_digest}").as_str()));
    assert!(r1_prompt.contains("Triangles <= 260000"));
    assert!(r1_prompt.contains("Frame Time <= 1.0"));
    assert!(!r1_prompt.contains("BUILDER_PROSE_R1_SECRET"), "VisualOnly prompt must never leak builder prose");
    assert!(!r1_prompt.contains("Previous round artifacts"), "Round 1 BlindFresh must not include prior round section");

    let _ = advance(
        &mut state,
        &SwarmEvent::VerdictRecorded(SwarmVerdictRecorded {
            run_id: SwarmRunId::new(6),
            gate_id: NodeId::from_static("blind-visual-panel"),
            verdict: PanelVerdict {
                kind: VerdictKind::Rework,
                pass_votes: 0,
                rework_votes: 3,
                taste_fork_votes: 0,
                must_fix: vec![MustFixItem {
                    location: text!("view:three-quarter"),
                    observable_defect: text!("Jawline shadow too faint"),
                    concrete_fix_target: text!("Deepen chin cast shadow by 15%"),
                }],
                do_not_regress: vec![text!("Crisp eye binocular convergence")],
            },
        }),
    );

    let r2_effects = submit_lookdev_round(
        &mut state,
        r2_digest,
        "BUILDER_PROSE_R2_SECRET: fixed the jaw lighting",
        "248000",
        "0.82",
    );
    let r2_prompt = find_visual_panel_prompt(&r2_effects);
    assert!(r2_prompt.contains("Round 2 · ChecklistDelta"));
    assert!(r2_prompt.contains(text!("{r2_digest}").as_str()));
    assert!(r2_prompt.contains(text!("{r1_digest}").as_str()));
    assert!(r2_prompt.contains("Jawline shadow too faint"));
    assert!(r2_prompt.contains("Crisp eye binocular convergence"));
    assert!(!r2_prompt.contains("BUILDER_PROSE_R2_SECRET"), "R2 VisualOnly prompt must never leak builder prose");
    assert_eq!(state.visual_rounds.len(), 2);
    assert_eq!(state.visual_rounds[0].round, 1);
    assert_eq!(state.visual_rounds[1].round, 2);
    assert_eq!(state.visual_rounds[1].metrics.len(), 2);
}

#[test]
fn council_lenses_fence_avoids_deadlock_and_blueprint_parse_is_case_insensitive() {
    // Catches Council Orthogonal Lenses missing swarm_submit_verdict (structural deadlock) and SwarmBlueprint::parse
    // rejecting capitalized starter blueprint names.
    let graph = council(sample_oracles());
    assert!(graph.validate().is_ok());

    let lenses = graph.node(&NodeId::from_static("read-only-lenses")).expect("Orthogonal Lenses node");
    let NodeKind::ExpertGate { card, slot } = &lenses.kind else {
        panic!("Orthogonal Lenses must be an ExpertGate");
    };
    assert_eq!(card.id.as_str(), "council-lenses");
    assert_eq!(card.quorum, QuorumRule::DiagnosticAnalysisOnly);
    assert_eq!(card.panel_size, 1);
    assert_eq!(slot.fence, InfoFence::CodeReadOnly);

    let tools = offered_tools(slot.fence);
    assert!(tools.contains(&"bloomery.swarm_submit_verdict"));
    assert!(tools.contains(&"bloomery.swarm_read_board"));
    assert!(!tools.contains(&"bloomery.source_write_file"));
    assert!(!tools.contains(&"bloomery.commit_workspace"));
    assert!(!tools.contains(&"bloomery.enqueue_patch"));

    assert_eq!(crate::SwarmBlueprint::parse("Foundry"), Some(crate::SwarmBlueprint::Foundry));
    assert_eq!(crate::SwarmBlueprint::parse("COUNCIL"), Some(crate::SwarmBlueprint::Council));
    assert_eq!(crate::SwarmBlueprint::parse("  Atelier "), Some(crate::SwarmBlueprint::Atelier));
    assert_eq!(crate::SwarmBlueprint::parse("Crystallize"), Some(crate::SwarmBlueprint::Crystallize));
    assert_eq!(crate::SwarmBlueprint::parse("Custom"), Some(crate::SwarmBlueprint::Custom));
    assert_eq!(crate::SwarmBlueprint::parse("unknown"), None);
}

#[test]
fn run_completion_hibernates_all_executed_slots_without_clobbering_done_or_failed_phases() {
    // Catches orphan ACP subprocess leaks where Stage 1 (already NodePhase::Done) was skipped by
    // on_run_completed, and catches completion clobbering Done/Failed display status into Hibernated.
    let graph = council(sample_oracles());
    let mut state = SwarmState::new(graph.clone());
    let run_id = SwarmRunId::new(7);
    let lenses_id = NodeId::from_static("read-only-lenses");
    let synth_id = NodeId::from_static("synthesizer");

    let _ = advance(
        &mut state,
        &SwarmEvent::RunStarted(SwarmRunStarted {
            run_id,
            stage: WorkspaceStageId::Project(ProjectId::new(4)),
            goal: text!("Audit swarm lifecycle"),
            graph,
        }),
    );

    let verdict = aggregate_panel_verdicts(
        QuorumRule::DiagnosticAnalysisOnly,
        &[Verdict {
            judge_id: text!("lens-1"),
            kind: VerdictKind::Analysis,
            summary: text!("Found lifecycle issue"),
            must_fix: vec![MustFixItem {
                location: text!("machine/mod.rs"),
                observable_defect: text!("Stage 1 ACP slot stays alive after completion"),
                concrete_fix_target: text!("Emit HibernateSlot for every executed slot"),
            }],
            do_not_regress: vec![text!("Preserve Done status")],
        }],
    );
    let _ = advance(
        &mut state,
        &SwarmEvent::VerdictRecorded(SwarmVerdictRecorded { run_id, gate_id: lenses_id.clone(), verdict }),
    );
    let _ = advance(
        &mut state,
        &SwarmEvent::NodeTransitioned(SwarmNodeTransitioned {
            run_id,
            node_id: synth_id.clone(),
            phase: NodePhase::Done,
            branch: None,
            summary: text!("Published final report"),
            artifact_digests: Vec::new(),
            metrics: Vec::new(),
        }),
    );

    let completed_effects = advance(
        &mut state,
        &SwarmEvent::RunCompleted(SwarmRunCompleted { run_id, summary: text!("Published final report") }),
    );
    assert_eq!(state.status, RunStatus::Completed);
    assert!(
        completed_effects.iter().any(|e| matches!(e, SwarmEffect::HibernateSlot { node_id } if node_id == &lenses_id))
    );
    assert!(
        completed_effects.iter().any(|e| matches!(e, SwarmEffect::HibernateSlot { node_id } if node_id == &synth_id))
    );
    assert_eq!(state.nodes.get(&lenses_id).map(|rt| rt.phase), Some(NodePhase::Done));
    assert_eq!(state.nodes.get(&synth_id).map(|rt| rt.phase), Some(NodePhase::Done));

    let foundry_graph = foundry(text!("crates/example"), sample_oracles());
    let mut aborted = SwarmState::new(foundry_graph.clone());
    let aborted_run = SwarmRunId::new(8);
    let _ = advance(
        &mut aborted,
        &SwarmEvent::RunStarted(SwarmRunStarted {
            run_id: aborted_run,
            stage: WorkspaceStageId::Project(ProjectId::new(1)),
            goal: text!("Stop mid-flight"),
            graph: foundry_graph,
        }),
    );
    let architect_id = NodeId::from_static("architect");
    let builder_id = NodeId::from_static("builder");
    aborted.spawned_slots.insert(builder_id.clone());
    if let Some(rt) = aborted.nodes.get_mut(&builder_id) {
        rt.phase = NodePhase::Failed;
    }
    let abort_effects = advance(
        &mut aborted,
        &SwarmEvent::RunCompleted(SwarmRunCompleted { run_id: aborted_run, summary: text!("Stopped by owner") }),
    );
    assert!(
        abort_effects.iter().any(|e| matches!(e, SwarmEffect::HibernateSlot { node_id } if node_id == &architect_id))
    );
    assert!(
        abort_effects.iter().any(|e| matches!(e, SwarmEffect::HibernateSlot { node_id } if node_id == &builder_id))
    );
    assert_eq!(aborted.nodes.get(&architect_id).map(|rt| rt.phase), Some(NodePhase::Hibernated));
    assert_eq!(aborted.nodes.get(&builder_id).map(|rt| rt.phase), Some(NodePhase::Failed));
}
