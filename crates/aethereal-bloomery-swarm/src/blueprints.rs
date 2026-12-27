//! Starter [`SwarmBlueprint`] presets (`Foundry`, `Atelier`, `Crystallize`, `Council`) that construct validated
//! multi-stage [`SwarmGraph`]s without blank-canvas guesswork (Bloomery ADR-0006).

use crate::critique::{
    InfoFence, adversarial_code_reviewer, code_advisor_watchers, council_lenses_panel, pixel_parity_gate,
    portrait_autopsy_panel,
};
use crate::graph::{
    Edge, EdgeCondition, EdgeId, Node, NodeId, NodeKind, OracleRef, PausePolicy, SlotConfig, Stage, StageId,
    SwarmGraph, SwarmLimits,
};
use aethereal_data::{Plain, Str, text};
use alloc::vec;
use alloc::vec::Vec;

/// Starter topology blueprint selector carried by `swarm.toml` and Desk's lazy Draft Swarm spawner.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.swarm.blueprint")]
pub enum SwarmBlueprint {
    /// Engine crates, tools, compilers, and Bloomery screens.
    #[default]
    Foundry,
    /// Characters, creatures, props, shaders, and UI lookdev.
    Atelier,
    /// Porting and optimizing locked prototypes into permanent runtime formats.
    Crystallize,
    /// Strictly read-only audits, ADR preparation, and codebase triage.
    Council,
    /// User-customized graph saved as a project blueprint.
    Custom,
}

impl SwarmBlueprint {
    /// Parses a `swarm.toml` or display blueprint name case-insensitively (`"foundry"`, `"atelier"`, `"crystallize"`,
    /// `"council"`, `"custom"`).
    #[must_use]
    pub fn parse(input: &str) -> Option<Self> {
        let trimmed = input.trim();
        if trimmed.eq_ignore_ascii_case("foundry") {
            Some(Self::Foundry)
        } else if trimmed.eq_ignore_ascii_case("atelier") {
            Some(Self::Atelier)
        } else if trimmed.eq_ignore_ascii_case("crystallize") {
            Some(Self::Crystallize)
        } else if trimmed.eq_ignore_ascii_case("council") {
            Some(Self::Council)
        } else if trimmed.eq_ignore_ascii_case("custom") {
            Some(Self::Custom)
        } else {
            None
        }
    }

    /// Canonical lowercase slug for display and `swarm.toml`.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Foundry => "foundry",
            Self::Atelier => "atelier",
            Self::Crystallize => "crystallize",
            Self::Council => "council",
            Self::Custom => "custom",
        }
    }
}

fn edge(id: &'static str, from: &NodeId, to: &NodeId, condition: EdgeCondition) -> Edge {
    Edge { id: EdgeId::from_static(id), from: from.clone(), to: to.clone(), condition }
}

/// Constructs a validated starter **`Foundry`** graph:
/// `Oracle -> Architect -> Domain Builder -> Adversarial Code Gate -> Patch Queue` plus a read-only `Code Advisor`.
#[must_use]
pub fn foundry(target_slice: Str, oracles: Vec<OracleRef>) -> SwarmGraph {
    let stage_design = StageId::from_static("stage-design");
    let stage_build = StageId::from_static("stage-build");
    let stage_verify = StageId::from_static("stage-verify");
    let stage_watch = StageId::from_static("stage-watch");

    let oracle_id = NodeId::from_static("oracle");
    let architect_id = NodeId::from_static("architect");
    let builder_id = NodeId::from_static("builder");
    let reviewer_id = NodeId::from_static("adversarial-reviewer");
    let queue_id = NodeId::from_static("patch-queue");
    let watcher_id = NodeId::from_static("code-advisor");
    let board_id = NodeId::from_static("board");

    SwarmGraph {
        version: 1,
        blueprint_name: text!("Foundry"),
        stages: vec![
            Stage { id: stage_design.clone(), title: text!("Stage 1: Architecture"), order: 1 },
            Stage { id: stage_build.clone(), title: text!("Stage 2: Implementation"), order: 2 },
            Stage { id: stage_verify.clone(), title: text!("Stage 3: Verification"), order: 3 },
            Stage { id: stage_watch.clone(), title: text!("Background Hygiene"), order: 4 },
        ],
        nodes: vec![
            Node {
                id: oracle_id.clone(),
                stage_id: stage_design.clone(),
                title: text!("Oracle Locks"),
                kind: NodeKind::Oracle { oracles },
            },
            Node {
                id: architect_id.clone(),
                stage_id: stage_design,
                title: text!("Architect"),
                kind: NodeKind::Worker {
                    target_slice: target_slice.clone(),
                    slot: SlotConfig::local(InfoFence::ScopedWorker),
                },
            },
            Node {
                id: builder_id.clone(),
                stage_id: stage_build,
                title: text!("Domain Builder"),
                kind: NodeKind::Worker { target_slice, slot: SlotConfig::local(InfoFence::ScopedWorker) },
            },
            Node {
                id: reviewer_id.clone(),
                stage_id: stage_verify.clone(),
                title: text!("Adversarial Reviewer"),
                kind: NodeKind::ExpertGate {
                    card: adversarial_code_reviewer(),
                    slot: SlotConfig::local(InfoFence::CodeReadOnly),
                },
            },
            Node {
                id: queue_id.clone(),
                stage_id: stage_verify,
                title: text!("Patch Queue"),
                kind: NodeKind::OwnerGate { enqueues_patch: true },
            },
            Node {
                id: watcher_id,
                stage_id: stage_watch.clone(),
                title: text!("Code Advisor"),
                kind: NodeKind::Watcher {
                    card: code_advisor_watchers(),
                    slot: SlotConfig::local(InfoFence::ReadOnlyWatcher),
                },
            },
            Node { id: board_id, stage_id: stage_watch, title: text!("Swarm Board"), kind: NodeKind::Board },
        ],
        edges: vec![
            edge("e-oracle-arch", &oracle_id, &architect_id, EdgeCondition::Always),
            edge("e-arch-build", &architect_id, &builder_id, EdgeCondition::Always),
            edge("e-build-review", &builder_id, &reviewer_id, EdgeCondition::Always),
            edge("e-review-rework", &reviewer_id, &builder_id, EdgeCondition::Rework),
            edge("e-review-pass", &reviewer_id, &queue_id, EdgeCondition::Pass),
            edge("e-review-fork", &reviewer_id, &queue_id, EdgeCondition::TasteFork),
        ],
        limits: SwarmLimits::default(),
        pause_policy: PausePolicy::TasteForkOnly,
        pinned_mounts: Vec::new(),
    }
}

/// Constructs a validated starter **`Atelier`** graph:
/// `Canon Oracle -> Lookdev Worker -> 3-Expert Blind Visual Panel -> Owner Taste-Fork Gate` plus a read-only watcher.
#[must_use]
pub fn atelier(target_slice: Str, oracles: Vec<OracleRef>) -> SwarmGraph {
    let stage_lookdev = StageId::from_static("stage-lookdev");
    let stage_critique = StageId::from_static("stage-critique");
    let stage_watch = StageId::from_static("stage-watch");

    let oracle_id = NodeId::from_static("oracle");
    let lane_id = NodeId::from_static("lookdev-lane");
    let critics_id = NodeId::from_static("blind-visual-panel");
    let owner_id = NodeId::from_static("owner-lock");
    let watcher_id = NodeId::from_static("budget-watcher");
    let board_id = NodeId::from_static("board");

    SwarmGraph {
        version: 1,
        blueprint_name: text!("Atelier"),
        stages: vec![
            Stage { id: stage_lookdev.clone(), title: text!("Stage 1: Lookdev"), order: 1 },
            Stage { id: stage_critique.clone(), title: text!("Stage 2: Blind Visual Critique"), order: 2 },
            Stage { id: stage_watch.clone(), title: text!("Background Watch"), order: 3 },
        ],
        nodes: vec![
            Node {
                id: oracle_id.clone(),
                stage_id: stage_lookdev.clone(),
                title: text!("Canon & Reference Locks"),
                kind: NodeKind::Oracle { oracles },
            },
            Node {
                id: lane_id.clone(),
                stage_id: stage_lookdev,
                title: text!("Lookdev Lane"),
                kind: NodeKind::Worker { target_slice, slot: SlotConfig::local(InfoFence::ScopedWorker) },
            },
            Node {
                id: critics_id.clone(),
                stage_id: stage_critique.clone(),
                title: text!("3-Expert Blind Visual Panel"),
                kind: NodeKind::ExpertGate {
                    card: portrait_autopsy_panel(),
                    slot: SlotConfig::local(InfoFence::VisualOnly),
                },
            },
            Node {
                id: owner_id.clone(),
                stage_id: stage_critique,
                title: text!("Owner Visual Lock"),
                kind: NodeKind::OwnerGate { enqueues_patch: true },
            },
            Node {
                id: watcher_id,
                stage_id: stage_watch.clone(),
                title: text!("Budget & Style Watcher"),
                kind: NodeKind::Watcher {
                    card: code_advisor_watchers(),
                    slot: SlotConfig::local(InfoFence::ReadOnlyWatcher),
                },
            },
            Node { id: board_id, stage_id: stage_watch, title: text!("Swarm Board"), kind: NodeKind::Board },
        ],
        edges: vec![
            Edge {
                id: EdgeId::from_static("e-oracle-lane"),
                from: oracle_id,
                to: lane_id.clone(),
                condition: EdgeCondition::Always,
            },
            Edge {
                id: EdgeId::from_static("e-lane-critics"),
                from: lane_id.clone(),
                to: critics_id.clone(),
                condition: EdgeCondition::Always,
            },
            Edge {
                id: EdgeId::from_static("e-critics-rework"),
                from: critics_id.clone(),
                to: lane_id,
                condition: EdgeCondition::Rework,
            },
            Edge {
                id: EdgeId::from_static("e-critics-pass"),
                from: critics_id.clone(),
                to: owner_id.clone(),
                condition: EdgeCondition::Pass,
            },
            Edge {
                id: EdgeId::from_static("e-critics-fork"),
                from: critics_id,
                to: owner_id,
                condition: EdgeCondition::TasteFork,
            },
        ],
        limits: SwarmLimits::default(),
        pause_policy: PausePolicy::TasteForkOnly,
        pinned_mounts: Vec::new(),
    }
}

/// Constructs a validated starter **`Crystallize`** graph:
/// `Locked Reference Oracle -> Converter Worker -> Parity Builder -> Visual & Metric Parity Gate -> Patch Queue`.
#[must_use]
pub fn crystallize(target_slice: Str, oracles: Vec<OracleRef>) -> SwarmGraph {
    let stage_convert = StageId::from_static("stage-convert");
    let stage_parity = StageId::from_static("stage-parity");
    let stage_watch = StageId::from_static("stage-watch");

    let oracle_id = NodeId::from_static("oracle");
    let converter_id = NodeId::from_static("converter");
    let parity_builder_id = NodeId::from_static("parity-builder");
    let parity_gate_id = NodeId::from_static("parity-gate");
    let queue_id = NodeId::from_static("patch-queue");
    let watcher_id = NodeId::from_static("code-advisor");
    let board_id = NodeId::from_static("board");

    SwarmGraph {
        version: 1,
        blueprint_name: text!("Crystallize"),
        stages: vec![
            Stage { id: stage_convert.clone(), title: text!("Stage 1: Crystallize"), order: 1 },
            Stage { id: stage_parity.clone(), title: text!("Stage 2: Parity Gate"), order: 2 },
            Stage { id: stage_watch.clone(), title: text!("Background Hygiene"), order: 3 },
        ],
        nodes: vec![
            Node {
                id: oracle_id.clone(),
                stage_id: stage_convert.clone(),
                title: text!("Locked Prototype References"),
                kind: NodeKind::Oracle { oracles },
            },
            Node {
                id: converter_id.clone(),
                stage_id: stage_convert.clone(),
                title: text!("Converter Worker"),
                kind: NodeKind::Worker {
                    target_slice: target_slice.clone(),
                    slot: SlotConfig::local(InfoFence::ScopedWorker),
                },
            },
            Node {
                id: parity_builder_id.clone(),
                stage_id: stage_convert,
                title: text!("Parity Builder"),
                kind: NodeKind::Worker { target_slice, slot: SlotConfig::local(InfoFence::ScopedWorker) },
            },
            Node {
                id: parity_gate_id.clone(),
                stage_id: stage_parity.clone(),
                title: text!("Visual & Metric Parity Gate"),
                kind: NodeKind::ExpertGate {
                    card: pixel_parity_gate(),
                    slot: SlotConfig::local(InfoFence::CodeReadOnly),
                },
            },
            Node {
                id: queue_id.clone(),
                stage_id: stage_parity,
                title: text!("Patch Queue"),
                kind: NodeKind::OwnerGate { enqueues_patch: true },
            },
            Node {
                id: watcher_id,
                stage_id: stage_watch.clone(),
                title: text!("Code Advisor"),
                kind: NodeKind::Watcher {
                    card: code_advisor_watchers(),
                    slot: SlotConfig::local(InfoFence::ReadOnlyWatcher),
                },
            },
            Node { id: board_id, stage_id: stage_watch, title: text!("Swarm Board"), kind: NodeKind::Board },
        ],
        edges: vec![
            edge("e-oracle-conv", &oracle_id, &converter_id, EdgeCondition::Always),
            edge("e-conv-parity", &converter_id, &parity_builder_id, EdgeCondition::Always),
            edge("e-parity-gate", &parity_builder_id, &parity_gate_id, EdgeCondition::Always),
            edge("e-gate-rework", &parity_gate_id, &parity_builder_id, EdgeCondition::Rework),
            edge("e-gate-pass", &parity_gate_id, &queue_id, EdgeCondition::Pass),
            edge("e-gate-fork", &parity_gate_id, &queue_id, EdgeCondition::TasteFork),
        ],
        limits: SwarmLimits::default(),
        pause_policy: PausePolicy::TasteForkOnly,
        pinned_mounts: Vec::new(),
    }
}

/// Constructs a validated starter **`Council`** graph (strictly read-only, zero write workers):
/// `Snapshot Oracle -> Read-Only Lenses -> Synthesizer -> Owner Report`.
#[must_use]
pub fn council(oracles: Vec<OracleRef>) -> SwarmGraph {
    let stage_audit = StageId::from_static("stage-audit");
    let stage_report = StageId::from_static("stage-report");

    let oracle_id = NodeId::from_static("oracle");
    let lenses_id = NodeId::from_static("read-only-lenses");
    let synthesizer_id = NodeId::from_static("synthesizer");
    let owner_id = NodeId::from_static("owner-report");
    let board_id = NodeId::from_static("board");

    let mut synth_card = code_advisor_watchers();
    synth_card.id = text!("council-synthesizer");
    synth_card.title = text!("Council Synthesizer");
    synth_card.fence = InfoFence::CouncilSynthesizer;
    synth_card.panel_size = 1;

    SwarmGraph {
        version: 1,
        blueprint_name: text!("Council"),
        stages: vec![
            Stage { id: stage_audit.clone(), title: text!("Stage 1: Read-Only Lenses"), order: 1 },
            Stage { id: stage_report.clone(), title: text!("Stage 2: Synthesis"), order: 2 },
        ],
        nodes: vec![
            Node {
                id: oracle_id.clone(),
                stage_id: stage_audit.clone(),
                title: text!("Snapshot Oracle"),
                kind: NodeKind::Oracle { oracles },
            },
            Node {
                id: lenses_id.clone(),
                stage_id: stage_audit,
                title: text!("Orthogonal Lenses"),
                kind: NodeKind::ExpertGate {
                    card: council_lenses_panel(),
                    slot: SlotConfig::local(InfoFence::CodeReadOnly),
                },
            },
            Node {
                id: synthesizer_id.clone(),
                stage_id: stage_report.clone(),
                title: text!("Synthesizer"),
                kind: NodeKind::ExpertGate { card: synth_card, slot: SlotConfig::local(InfoFence::CouncilSynthesizer) },
            },
            Node {
                id: owner_id.clone(),
                stage_id: stage_report.clone(),
                title: text!("Ranked Decision Table"),
                kind: NodeKind::OwnerGate { enqueues_patch: false },
            },
            Node { id: board_id, stage_id: stage_report, title: text!("Swarm Board"), kind: NodeKind::Board },
        ],
        edges: vec![
            Edge {
                id: EdgeId::from_static("e-oracle-lenses"),
                from: oracle_id,
                to: lenses_id.clone(),
                condition: EdgeCondition::Always,
            },
            Edge {
                id: EdgeId::from_static("e-lenses-synth"),
                from: lenses_id,
                to: synthesizer_id.clone(),
                condition: EdgeCondition::Analysis,
            },
            Edge {
                id: EdgeId::from_static("e-synth-report"),
                from: synthesizer_id,
                to: owner_id,
                condition: EdgeCondition::Analysis,
            },
        ],
        limits: SwarmLimits::default(),
        pause_policy: PausePolicy::Never,
        pinned_mounts: Vec::new(),
    }
}
