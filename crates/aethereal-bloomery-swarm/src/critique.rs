//! Six-part [`CritiqueCard`] anatomy, host-enforced [`InfoFence`] tool lists (aligned with ADR-0070's
//! `PermissionPolicy::OfferedToolsOnly`), deterministic multi-panel verdict aggregation, and the starter Critique
//! Library (Bloomery ADR-0006).

use aethereal_data::{Evolve, Plain, Str, text};
use alloc::collections::BTreeMap;
use alloc::vec;
use alloc::vec::Vec;

/// Hard upper bound on `must_fix` items carried by a single or aggregated verdict.
pub const MAX_MUST_FIX_ITEMS: usize = 5;

/// Host-enforced MCP tool fence mapped to `PermissionPolicy::OfferedToolsOnly` (ADR-0070).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Plain, Evolve)]
#[kind(name = "bloomery.swarm.info_fence")]
pub enum InfoFence {
    /// Picture-only visual evaluator: receives image/capture tools and verdict submission only; zero source tools.
    VisualOnly,
    /// Adversarial code evaluator: receives read-only source, build, sandbox, and verdict tools; zero write tools.
    CodeReadOnly,
    /// Background shadow watcher: strictly read-only inspection and suggestion posting; zero write or queue tools.
    ReadOnlyWatcher,
    /// Scoped write worker: branch-isolated source tools, build, sandbox, board, and patch enqueueing.
    ScopedWorker,
    /// Read-only council synthesizer: read-only source, board, suggestions, and report publishing.
    CouncilSynthesizer,
}

/// Exact `bloomery.*` MCP tool names offered under `fence` when paired with `PermissionPolicy::OfferedToolsOnly`.
#[must_use]
pub const fn offered_tools(fence: InfoFence) -> &'static [&'static str] {
    match fence {
        InfoFence::VisualOnly => {
            &["bloomery.read_artifact_image", "bloomery.capture_ui_sandbox", "bloomery.swarm_submit_verdict"]
        }
        InfoFence::CodeReadOnly => &[
            "bloomery.source_read_file",
            "bloomery.source_search_tree",
            "bloomery.request_build",
            "bloomery.wait_for_build",
            "bloomery.build_status",
            "bloomery.open_build_ui_sandbox",
            "bloomery.inspect_ui_sandbox",
            "bloomery.capture_ui_sandbox",
            "bloomery.read_artifact_image",
            "bloomery.swarm_read_board",
            "bloomery.swarm_submit_verdict",
        ],
        InfoFence::ReadOnlyWatcher => {
            &["bloomery.source_read_file", "bloomery.source_search_tree", "bloomery.swarm_propose_suggestion"]
        }
        InfoFence::ScopedWorker => &[
            "bloomery.source_read_file",
            "bloomery.source_write_file",
            "bloomery.source_search_tree",
            "bloomery.commit_workspace",
            "bloomery.request_build",
            "bloomery.wait_for_build",
            "bloomery.build_status",
            "bloomery.open_build_ui_sandbox",
            "bloomery.inspect_ui_sandbox",
            "bloomery.capture_ui_sandbox",
            "bloomery.swarm_read_board",
            "bloomery.swarm_post_board",
            "bloomery.swarm_submit_artifact",
            "bloomery.swarm_request_artifact",
            "bloomery.enqueue_patch",
        ],
        InfoFence::CouncilSynthesizer => &[
            "bloomery.source_read_file",
            "bloomery.source_search_tree",
            "bloomery.swarm_read_board",
            "bloomery.swarm_propose_suggestion",
            "bloomery.swarm_publish_report",
        ],
    }
}

/// How an evaluator carries context across rework rounds.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain, Evolve)]
#[kind(name = "bloomery.swarm.round_memory_mode")]
pub enum RoundMemoryMode {
    /// Fresh, zero-prior evaluation on every round.
    #[default]
    BlindFresh,
    /// Round 2+ receives only Round N-1's artifact alongside its prior `must_fix` and `do_not_regress` list.
    ChecklistDelta,
}

/// Deterministic rule combining multiple blind panelists' verdicts into one edge transition.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain, Evolve)]
#[kind(name = "bloomery.swarm.quorum_rule")]
pub enum QuorumRule {
    /// Unanimous `Pass` advances; any `Rework` loops back prioritizing overlapping faults; split raises `TasteFork`.
    #[default]
    UnanimousPassOrOverlapRework,
    /// Majority `Pass` advances; ties or explicit `TasteFork` escalate to `OwnerGate`.
    MajorityPass,
    /// Diagnostic-only gate: merges findings into an `Analysis` payload for the downstream stage.
    DiagnosticAnalysisOnly,
}

/// Six-part typed critique specification driving an `ExpertGate` or `Watcher` node.
#[derive(Debug, Clone, PartialEq, Eq, Plain, Evolve)]
#[kind(name = "bloomery.swarm.critique_card")]
pub struct CritiqueCard {
    /// Stable identifier (for example, `"portrait-autopsy"`).
    pub id: Str,
    /// Human-readable title displayed on the graph and inspector.
    pub title: Str,
    /// Orthogonal diagnostic checklist items steering evaluation attention.
    pub checklist: Vec<Str>,
    /// Calibration anchor defining pass vs. rework quality bars.
    pub calibration_anchor: Str,
    /// Host-enforced MCP tool fence.
    pub fence: InfoFence,
    /// Number of independent parallel panelists blinded to one another (1 for single reviewer).
    pub panel_size: u8,
    /// Quorum rule collapsing panelist responses into a single routing decision.
    pub quorum: QuorumRule,
    /// Whether round 2+ sees prior checklist delta or starts completely fresh.
    pub round_memory: RoundMemoryMode,
}

/// Machine-routable verdict kind returned by an `ExpertGate`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain, Evolve)]
#[kind(name = "bloomery.swarm.verdict_kind")]
pub enum VerdictKind {
    /// Gate passed; advance baton along the `Pass` edge.
    Pass,
    /// Objective defect(s) found; loop back along the `Rework` edge with `must_fix`.
    Rework,
    /// Injected specialist analysis; forward structured diagnosis along the `Analysis` edge.
    Analysis,
    /// Subjective or irreconcilable split; escalate to `OwnerGate`.
    TasteFork,
}

/// One concrete, bounded defect entry inside a [`Verdict`].
#[derive(Debug, Clone, PartialEq, Eq, Plain, Evolve)]
#[kind(name = "bloomery.swarm.must_fix_item")]
pub struct MustFixItem {
    /// Normalized location key used for overlap detection across panelists.
    pub location: Str,
    /// Observable fault grounded in the rendered image, test output, or diff.
    pub observable_defect: Str,
    /// Actionable concrete fix target for the upstream worker.
    pub concrete_fix_target: Str,
}

/// Single evaluator's typed verdict output.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.swarm.verdict")]
pub struct Verdict {
    /// Panelist or evaluator identifier.
    pub judge_id: Str,
    /// Routing outcome.
    pub kind: VerdictKind,
    /// Concise summary (for example, `"20/20 views pass Gate 3"`).
    pub summary: Str,
    /// Actionable defects (truncated to [`MAX_MUST_FIX_ITEMS`] on aggregation).
    pub must_fix: Vec<MustFixItem>,
    /// Verified traits the next rework round must preserve.
    pub do_not_regress: Vec<Str>,
}

/// Aggregated routing result produced by [`aggregate_panel_verdicts`].
#[derive(Debug, Clone, PartialEq, Eq, Plain, Evolve)]
#[kind(name = "bloomery.swarm.panel_verdict")]
pub struct PanelVerdict {
    /// Final routing outcome after applying the [`QuorumRule`].
    pub kind: VerdictKind,
    /// Number of panelists that voted `Pass`.
    pub pass_votes: u32,
    /// Number of panelists that voted `Rework`.
    pub rework_votes: u32,
    /// Number of panelists that voted `TasteFork`.
    pub taste_fork_votes: u32,
    /// Deduplicated `must_fix` items sorted by cross-panel overlap descending and capped at [`MAX_MUST_FIX_ITEMS`].
    pub must_fix: Vec<MustFixItem>,
    /// Deduplicated union of `do_not_regress` invariants across all panelists.
    pub do_not_regress: Vec<Str>,
}

/// Deterministically aggregates one or more blind panelist [`Verdict`]s under `rule`.
///
/// Empty input fails closed to [`VerdictKind::Rework`]. Overlapping `must_fix` locations flagged by multiple panelists
/// are sorted first and capped at [`MAX_MUST_FIX_ITEMS`].
#[must_use]
pub fn aggregate_panel_verdicts(rule: QuorumRule, verdicts: &[Verdict]) -> PanelVerdict {
    if verdicts.is_empty() {
        return PanelVerdict {
            kind: VerdictKind::Rework,
            pass_votes: 0,
            rework_votes: 0,
            taste_fork_votes: 0,
            must_fix: Vec::new(),
            do_not_regress: Vec::new(),
        };
    }

    let mut pass_votes: u32 = 0;
    let mut rework_votes: u32 = 0;
    let mut taste_fork_votes: u32 = 0;
    let mut analysis_votes: u32 = 0;

    let mut fault_counts: BTreeMap<Str, (u32, usize, MustFixItem)> = BTreeMap::new();
    let mut keep_seen: BTreeMap<Str, usize> = BTreeMap::new();
    let mut do_not_regress: Vec<Str> = Vec::new();
    let mut order_index: usize = 0;

    for verdict in verdicts {
        match verdict.kind {
            VerdictKind::Pass => pass_votes += 1,
            VerdictKind::Rework => rework_votes += 1,
            VerdictKind::TasteFork => taste_fork_votes += 1,
            VerdictKind::Analysis => analysis_votes += 1,
        }

        for item in &verdict.must_fix {
            let key = item.location.trim().to_ascii_lowercase();
            let entry = fault_counts.entry(key).or_insert_with(|| {
                let first_order = order_index;
                order_index += 1;
                (0, first_order, item.clone())
            });
            entry.0 += 1;
        }

        for keep in &verdict.do_not_regress {
            let key = keep.trim().to_ascii_lowercase();
            if !key.is_empty() && !keep_seen.contains_key(&key) {
                keep_seen.insert(key, do_not_regress.len());
                do_not_regress.push(keep.clone());
            }
        }
    }

    let mut ranked_faults: Vec<(u32, usize, MustFixItem)> = fault_counts.into_values().collect();
    ranked_faults.sort_by(|left, right| right.0.cmp(&left.0).then_with(|| left.1.cmp(&right.1)));
    let must_fix: Vec<MustFixItem> =
        ranked_faults.into_iter().take(MAX_MUST_FIX_ITEMS).map(|(_, _, item)| item).collect();

    let kind = match rule {
        QuorumRule::DiagnosticAnalysisOnly => VerdictKind::Analysis,
        QuorumRule::UnanimousPassOrOverlapRework => {
            if rework_votes > 0 {
                VerdictKind::Rework
            } else if taste_fork_votes > 0 {
                VerdictKind::TasteFork
            } else if analysis_votes > 0 && pass_votes == 0 {
                VerdictKind::Analysis
            } else {
                VerdictKind::Pass
            }
        }
        QuorumRule::MajorityPass => {
            let total = u32::try_from(verdicts.len()).unwrap_or(u32::MAX);
            if taste_fork_votes > 0 {
                VerdictKind::TasteFork
            } else if pass_votes * 2 > total {
                VerdictKind::Pass
            } else if rework_votes * 2 > total {
                VerdictKind::Rework
            } else {
                VerdictKind::TasteFork
            }
        }
    };

    PanelVerdict { kind, pass_votes, rework_votes, taste_fork_votes, must_fix, do_not_regress }
}

/// Starter Critique Library: 3-expert picture-only portrait autopsy panel.
#[must_use]
pub fn portrait_autopsy_panel() -> CritiqueCard {
    CritiqueCard {
        id: text!("portrait-autopsy"),
        title: text!("Portrait Autopsy Panel"),
        checklist: vec![
            text!("Verify eye height, socket depth, and binocular gaze convergence on one focal point"),
            text!("Check 3-value shadow plane separation, upper-lid shadow, and chin cast shadow"),
            text!("Check silhouette readability, hairline airiness, and ear/neck anatomical anchor"),
            text!("Flag any uncanny flatness or regression against locked traits"),
        ],
        calibration_anchor: text!(
            "Assume defects exist until verified; B- indicates uncanny or generic proportions, A+ means ready to lock"
        ),
        fence: InfoFence::VisualOnly,
        panel_size: 3,
        quorum: QuorumRule::UnanimousPassOrOverlapRework,
        round_memory: RoundMemoryMode::ChecklistDelta,
    }
}

/// Starter Critique Library: 3-expert picture-only creature and prop silhouette panel.
#[must_use]
pub fn creature_silhouette_panel() -> CritiqueCard {
    CritiqueCard {
        id: text!("creature-silhouette"),
        title: text!("Creature & Prop Silhouette Panel"),
        checklist: vec![
            text!("Check silhouette clarity and negative space across front, three-quarter, and profile views"),
            text!("Check weight distribution, ground contact, and anatomical load paths"),
            text!("Reject generic surface noise where sculpted physical form is required"),
        ],
        calibration_anchor: text!(
            "Reject muddy silhouettes or noisy decals; require crisp iconic form readable at gameplay distance"
        ),
        fence: InfoFence::VisualOnly,
        panel_size: 3,
        quorum: QuorumRule::UnanimousPassOrOverlapRework,
        round_memory: RoundMemoryMode::ChecklistDelta,
    }
}

/// Starter Critique Library: picture-only painterly medium and shader evaluator.
#[must_use]
pub fn painterly_medium_panel() -> CritiqueCard {
    CritiqueCard {
        id: text!("painterly-medium"),
        title: text!("Painterly Medium Panel"),
        checklist: vec![
            text!("Verify paper/brush medium readability without plastic specular clipping"),
            text!("Check ink contour weight stability and clean figure-ground contrast across moods"),
            text!("Check color clipping and value hierarchy around the focal area"),
        ],
        calibration_anchor: text!("Hold every mood to coherent value hierarchy and zero blown-out chroma clipping"),
        fence: InfoFence::VisualOnly,
        panel_size: 3,
        quorum: QuorumRule::UnanimousPassOrOverlapRework,
        round_memory: RoundMemoryMode::ChecklistDelta,
    }
}

/// Starter Critique Library: adversarial code, build, and parity reviewer.
#[must_use]
pub fn adversarial_code_reviewer() -> CritiqueCard {
    CritiqueCard {
        id: text!("adversarial-code"),
        title: text!("Adversarial Code & Build Reviewer"),
        checklist: vec![
            text!("Independently run tests, wasm32 browser check, and clippy rather than trusting claims"),
            text!("Check ADR invariants, shared-seam discipline, and edge-case failure modes"),
            text!("Inspect offscreen sandbox renders and frame budgets where UI or rendering changed"),
        ],
        calibration_anchor: text!(
            "Assume a defect exists until disproved by reproduction; emit numbered concrete must_fix items on failure"
        ),
        fence: InfoFence::CodeReadOnly,
        panel_size: 1,
        quorum: QuorumRule::UnanimousPassOrOverlapRework,
        round_memory: RoundMemoryMode::ChecklistDelta,
    }
}

/// Starter Critique Library: pixel-parity and runtime budget gatekeeper for `Crystallize`.
#[must_use]
pub fn pixel_parity_gate() -> CritiqueCard {
    CritiqueCard {
        id: text!("pixel-parity"),
        title: text!("Visual & Metric Parity Gate"),
        checklist: vec![
            text!("Compare all locked reference views against mean pixel error ceiling"),
            text!("Verify triangle count, LOD seam integrity, and frame budget millis"),
            text!("Confirm native and wasm32 outputs match bit-for-bit"),
        ],
        calibration_anchor: text!("Hard numeric gate: fail any view exceeding error, seam, or frame-budget bounds"),
        fence: InfoFence::CodeReadOnly,
        panel_size: 1,
        quorum: QuorumRule::UnanimousPassOrOverlapRework,
        round_memory: RoundMemoryMode::ChecklistDelta,
    }
}

/// Starter Critique Library: strictly read-only diagnostic audit lenses for the `Council` blueprint.
#[must_use]
pub fn council_lenses_panel() -> CritiqueCard {
    CritiqueCard {
        id: text!("council-lenses"),
        title: text!("Orthogonal Lenses"),
        checklist: vec![
            text!("Inspect architecture, invariants, and failure modes strictly read-only across the target slice"),
            text!("Identify concrete defects, edge cases, and design trade-offs with exact file locations"),
            text!("Submit a structured diagnostic Analysis verdict for the downstream Council Synthesizer"),
        ],
        calibration_anchor: text!(
            "Read-only diagnostic analysis only: ground every finding in source or tests and emit VerdictKind::Analysis"
        ),
        fence: InfoFence::CodeReadOnly,
        panel_size: 1,
        quorum: QuorumRule::DiagnosticAnalysisOnly,
        round_memory: RoundMemoryMode::BlindFresh,
    }
}

/// Starter Critique Library: read-only background code advisor watchers (`Perf`, `Boilerplate`, `Simplify`).
#[must_use]
pub fn code_advisor_watchers() -> CritiqueCard {
    CritiqueCard {
        id: text!("code-advisor-watchers"),
        title: text!("Code Advisor Watchers"),
        checklist: vec![
            text!("Perf: flag redundant allocations, repeated tree builds, or quadratic loops on hot paths"),
            text!("Boilerplate: flag duplicated helpers that belong in one shared module"),
            text!("Simplify: flag tangled control flow or unnecessary indirection"),
        ],
        calibration_anchor: text!(
            "Read-only hygiene only: emit concrete, deduplicated suggestions with exact file locations"
        ),
        fence: InfoFence::ReadOnlyWatcher,
        panel_size: 3,
        quorum: QuorumRule::DiagnosticAnalysisOnly,
        round_memory: RoundMemoryMode::BlindFresh,
    }
}
