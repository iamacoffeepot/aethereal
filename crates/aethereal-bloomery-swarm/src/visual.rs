//! Visual gatekeeping evidence assembly, per-round visual artifact history, structured Oracle thresholds, and
//! `RoundMemoryMode` prompt construction for blind `VisualGate` and parity evaluators (Bloomery ADR-0006 Phase 3).

use crate::critique::{CritiqueCard, PanelVerdict, RoundMemoryMode};
use crate::graph::{NodeId, NodeKind, OracleRef, OracleThreshold, StageId, SwarmGraph};
use crate::machine::SwarmState;
use aethereal_data::{Digest, Evolve, Plain, Str};
use alloc::string::String;
use alloc::vec::Vec;
use core::fmt::Write as _;

/// One quantitative metric readout emitted by a visual worker or parity builder (for example triangles, frame millis,
/// or mean pixel diff).
#[derive(Debug, Clone, PartialEq, Eq, Plain, Evolve)]
#[kind(name = "bloomery.swarm.metric_readout")]
pub struct MetricReadout {
    /// Canonical metric identifier (for example `"triangles"`, `"frame_millis"`, `"pixel_diff"`).
    pub name: Str,
    /// Spelled-out or standard unit label (for example `"tris"`, `"millis"`, `"pixels"`, `"%"`).
    pub unit: Str,
    /// Decimal numeric reading formatted as text so `Plain` and `Eq` hold without float NaN ambiguity.
    pub value: Str,
    /// Whether higher numeric values represent improvement (`false` for triangles, frame millis, pixel diff).
    pub higher_is_better: bool,
}

impl MetricReadout {
    /// Constructs a lower-is-better metric readout (triangles, frame time, outline thickness, pixel error).
    #[must_use]
    pub const fn lower_is_better(name: Str, unit: Str, value: Str) -> Self {
        Self { name, unit, value, higher_is_better: false }
    }

    /// Constructs a higher-is-better metric readout (frame rate, parity score).
    #[must_use]
    pub const fn higher_is_better(name: Str, unit: Str, value: Str) -> Self {
        Self { name, unit, value, higher_is_better: true }
    }

    /// Parses the numeric value as `f64` when finite.
    #[must_use]
    pub fn value_f64(&self) -> Option<f64> {
        parse_metric_scalar(self.value.as_str())
    }
}

/// One round of visual artifacts and structured metric readouts submitted by a swarm node.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.swarm.visual_round")]
pub struct VisualRound {
    /// 1-based round index for this emitting node (`1` -> `R1`, `2` -> `R2`, ...).
    pub round: u16,
    /// Emitting worker or builder node id.
    pub node_id: NodeId,
    /// Owning stage id.
    pub stage_id: StageId,
    /// Content-addressed BLAKE3 digests of the rendered visual artifacts in this round.
    pub artifact_digests: Vec<Digest>,
    /// Concise summary recorded for this round (never forwarded to `VisualOnly` blind evaluators).
    pub summary: Str,
    /// Quantitative metric readouts associated with this round.
    pub metrics: Vec<MetricReadout>,
}

/// Collects every [`OracleRef`] declared across all `Oracle` nodes in `graph`.
#[must_use]
pub fn collect_graph_oracles(graph: &SwarmGraph) -> Vec<OracleRef> {
    let mut out = Vec::new();
    for node in &graph.nodes {
        if let NodeKind::Oracle { oracles } = &node.kind {
            out.extend(oracles.iter().cloned());
        }
    }
    out
}

/// Collects all structured [`OracleThreshold`] entries attached directly to `oracles`.
#[must_use]
pub fn collect_oracle_thresholds(oracles: &[OracleRef]) -> Vec<OracleThreshold> {
    oracles.iter().filter_map(|oracle| oracle.threshold.clone()).collect()
}

/// Whether `graph` declares any pinned visual oracle artifacts or structured numeric thresholds.
#[must_use]
pub fn graph_has_visual_or_metric_oracles(graph: &SwarmGraph) -> bool {
    let oracles = collect_graph_oracles(graph);
    oracles.iter().any(|oracle| oracle.pinned_digest.is_some() || oracle.threshold.is_some())
}

/// Parses a single `key = value [unit]` threshold expression strictly at external `swarm.toml` manifest ingress.
#[cfg(feature = "manifest")]
#[must_use]
#[allow(clippy::cast_possible_truncation, reason = "bounded range check precedes micro-unit i64 conversion")]
pub fn parse_manifest_oracle_threshold(raw: &str) -> Option<OracleThreshold> {
    let (raw_key, raw_value) = raw.split_once('=')?;
    let key_token = raw_key.trim().to_ascii_lowercase();
    let value_token = raw_value.trim();
    let (scalar_part, explicit_unit) = split_number_and_unit(value_token);
    let limit_value = parse_metric_scalar(scalar_part)?;
    let scaled = limit_value * OracleThreshold::MICROS_PER_UNIT;
    if !scaled.is_finite() || !(-9e15..=9e15).contains(&scaled) {
        return None;
    }
    let limit_micros = scaled as i64;
    let (canonical_key, display_name, default_unit, higher_is_better) = classify_metric_key(&key_token);
    let unit = if explicit_unit.is_empty() {
        Str::from_static(default_unit)
    } else {
        Str::copy_str(explicit_unit)
    };
    Some(OracleThreshold {
        key: Str::copy_str(&canonical_key),
        display_name: Str::copy_str(&display_name),
        unit,
        limit_micros,
        limit_text: Str::copy_str(value_token),
        higher_is_better,
    })
}

/// Builds a strictly host-fenced, zero-builder-prose evaluation prompt for a `VisualOnly` `ExpertGate` node, binding
/// visual artifact `Digest`s, Oracle reference `Digest`s & structured numeric thresholds, and prior checklist delta
/// strictly according to [`CritiqueCard::round_memory`].
#[must_use]
pub fn build_visual_gate_directive(state: &SwarmState, gate_id: &NodeId) -> Str {
    let Some(node) = state.graph.node(gate_id) else {
        return Str::from_static("Evaluate the latest visual artifacts using `read_artifact_image`.");
    };
    let NodeKind::ExpertGate { card, .. } = &node.kind else {
        return Str::from_static("Evaluate the latest visual artifacts using `read_artifact_image`.");
    };

    let prior_verdicts = state.gate_verdicts.get(gate_id).map_or(&[][..], Vec::as_slice);
    let round_number = u16::try_from(prior_verdicts.len().saturating_add(1)).unwrap_or(u16::MAX);
    let use_delta = round_number > 1 && card.round_memory == RoundMemoryMode::ChecklistDelta;
    let mode_label = if use_delta {
        "ChecklistDelta"
    } else {
        "BlindFresh"
    };

    let (current_round, previous_round) = select_gate_visual_rounds(state, gate_id);
    let oracles = collect_graph_oracles(&state.graph);
    let thresholds = collect_oracle_thresholds(&oracles);

    let mut out = String::new();
    let _ = writeln!(out, "VisualGate Evaluation (Round {round_number} · {mode_label})");
    let _ = writeln!(out, "Gate: {} ({})", card.title.as_str(), node.title.as_str());
    out.push_str(
        "Fence: VisualOnly (builder prose, rationale, and source diffs are withheld).
",
    );
    out.push_str(
        "Inspect images using `read_artifact_image` and submit your structured critique via `submit_verdict`.
",
    );

    append_visual_round_digests(&mut out, "Current round artifacts", current_round);
    if use_delta {
        append_visual_round_digests(&mut out, "Previous round artifacts", previous_round);
        if let Some(prior) = prior_verdicts.last() {
            append_prior_checklist(&mut out, prior);
        }
    }
    append_oracle_references_and_thresholds(&mut out, &oracles, &thresholds);
    append_critique_checklist(&mut out, card);
    Str::from_owned(out)
}

/// Builds a parity/budget evaluation prompt for a `CodeAndVisual` `ExpertGate` node (for example Crystallize parity),
/// pairing rendered artifacts, quantitative metric readouts, and structured Oracle thresholds.
#[must_use]
pub fn build_parity_gate_directive(state: &SwarmState, gate_id: &NodeId, handoff: &str) -> Str {
    let Some(node) = state.graph.node(gate_id) else {
        return Str::copy_str(handoff);
    };
    let NodeKind::ExpertGate { card, .. } = &node.kind else {
        return Str::copy_str(handoff);
    };

    let (current_round, _) = select_gate_visual_rounds(state, gate_id);
    let oracles = collect_graph_oracles(&state.graph);
    let thresholds = collect_oracle_thresholds(&oracles);

    let mut out = String::new();
    let _ = writeln!(out, "ParityGate Evaluation: {} ({})", card.title.as_str(), node.title.as_str());
    if !handoff.trim().is_empty() {
        let _ = writeln!(out, "Handoff: {}", handoff.trim());
    }
    append_visual_round_digests(&mut out, "Rendered artifacts", current_round);
    if let Some(round) = current_round {
        if !round.metrics.is_empty() {
            out.push_str(
                "Measured metrics:
",
            );
            for metric in &round.metrics {
                let unit = metric.unit.as_str();
                if unit.is_empty() {
                    let _ = writeln!(out, "  - {}: {}", metric.name.as_str(), metric.value.as_str());
                } else {
                    let _ = writeln!(out, "  - {}: {} {unit}", metric.name.as_str(), metric.value.as_str());
                }
            }
        }
    }
    append_oracle_references_and_thresholds(&mut out, &oracles, &thresholds);
    append_critique_checklist(&mut out, card);
    Str::from_owned(out)
}

/// Selects `(current_round, previous_round)` of visual artifacts emitted by upstream nodes feeding `gate_id`.
#[must_use]
pub fn select_gate_visual_rounds<'a>(
    state: &'a SwarmState,
    gate_id: &NodeId,
) -> (Option<&'a VisualRound>, Option<&'a VisualRound>) {
    let upstream: Vec<&NodeId> =
        state.graph.edges.iter().filter(|edge| &edge.to == gate_id).map(|edge| &edge.from).collect();
    let matching: Vec<&VisualRound> = state
        .visual_rounds
        .iter()
        .filter(|round| !round.artifact_digests.is_empty() && upstream.contains(&&round.node_id))
        .collect();
    let pool: Vec<&VisualRound> = if matching.is_empty() {
        state.visual_rounds.iter().filter(|round| !round.artifact_digests.is_empty()).collect()
    } else {
        matching
    };
    let current = pool.last().copied();
    let previous = pool.len().checked_sub(2).and_then(|idx| pool.get(idx).copied());
    (current, previous)
}

/// Normalizes a metric key so Oracle thresholds (`max_triangles`, `frame_budget_millis`) match worker readouts
/// (`triangles`, `frame_millis`).
#[must_use]
pub fn canonical_metric_key(raw: &str) -> String {
    let lower = raw.trim().to_ascii_lowercase().replace([' ', '-'], "_");
    if lower.contains("triangle") || lower == "tris" || lower == "tri_count" {
        return String::from("triangles");
    }
    if lower.contains("frame")
        && (lower.contains("millis") || lower.contains("ms") || lower.contains("time") || lower.contains("budget"))
    {
        return String::from("frame_millis");
    }
    if lower.contains("pixel_diff") || lower.contains("pixel_error") || lower.contains("mean_error") {
        return String::from("pixel_diff");
    }
    if lower.contains("outline") && lower.contains("pixel") {
        return String::from("outline_pixels");
    }
    if lower.contains("fps") || lower.contains("frame_rate") {
        return String::from("fps");
    }
    lower
}

/// Human-friendly display name for a canonical metric key.
#[must_use]
pub fn metric_display_name(key: &str) -> Str {
    match canonical_metric_key(key).as_str() {
        "triangles" => Str::from_static("Triangles"),
        "frame_millis" => Str::from_static("Frame Time"),
        "pixel_diff" => Str::from_static("Pixel Diff"),
        "outline_pixels" => Str::from_static("Outline Width"),
        "fps" => Str::from_static("Frame Rate"),
        other => Str::copy_str(other),
    }
}

fn append_visual_round_digests(out: &mut String, label: &str, round: Option<&VisualRound>) {
    let Some(round) = round else {
        return;
    };
    if round.artifact_digests.is_empty() {
        return;
    }
    let _ = writeln!(out, "{label} (R{}):", round.round);
    for (idx, digest) in round.artifact_digests.iter().enumerate() {
        let _ = writeln!(out, "  - view {}: {digest}", idx + 1);
    }
}

fn append_prior_checklist(out: &mut String, prior: &PanelVerdict) {
    if !prior.must_fix.is_empty() {
        out.push_str(
            "Prior must_fix checklist:
",
        );
        for item in &prior.must_fix {
            let _ = writeln!(
                out,
                "  - [{}] {} -> {}",
                item.location.as_str(),
                item.observable_defect.as_str(),
                item.concrete_fix_target.as_str()
            );
        }
    }
    if !prior.do_not_regress.is_empty() {
        out.push_str(
            "Prior do_not_regress locks:
",
        );
        for keep in &prior.do_not_regress {
            let _ = writeln!(out, "  - {}", keep.as_str());
        }
    }
}

fn append_oracle_references_and_thresholds(out: &mut String, oracles: &[OracleRef], thresholds: &[OracleThreshold]) {
    let pinned: Vec<&OracleRef> = oracles.iter().filter(|oracle| oracle.pinned_digest.is_some()).collect();
    if !pinned.is_empty() {
        out.push_str(
            "Oracle reference artifacts:
",
        );
        for oracle in pinned {
            if let Some(digest) = oracle.pinned_digest {
                let _ = writeln!(out, "  - {}: {digest}", oracle.label.as_str());
            }
        }
    }
    if !thresholds.is_empty() {
        out.push_str(
            "Oracle numeric bounds:
",
        );
        for threshold in thresholds {
            let cmp = if threshold.higher_is_better {
                ">="
            } else {
                "<="
            };
            let unit = threshold.unit.as_str();
            if unit.is_empty() {
                let _ =
                    writeln!(out, "  - {} {cmp} {}", threshold.display_name.as_str(), threshold.limit_text.as_str());
            } else {
                let _ = writeln!(
                    out,
                    "  - {} {cmp} {} {unit}",
                    threshold.display_name.as_str(),
                    threshold.limit_text.as_str()
                );
            }
        }
    }
}

fn append_critique_checklist(out: &mut String, card: &CritiqueCard) {
    out.push_str(
        "Diagnostic checklist:
",
    );
    for item in &card.checklist {
        let _ = writeln!(out, "  - {}", item.as_str());
    }
    let _ = writeln!(out, "Calibration anchor: {}", card.calibration_anchor.as_str());
}

#[cfg(feature = "manifest")]
fn split_number_and_unit(raw: &str) -> (&str, &str) {
    let trimmed = raw.trim();
    if let Some((first, rest)) = trimmed.split_once(char::is_whitespace) {
        (first.trim(), rest.trim())
    } else {
        (trimmed, "")
    }
}

fn parse_metric_scalar(raw: &str) -> Option<f64> {
    let trimmed = raw.trim().trim_end_matches('%');
    if trimmed.is_empty() {
        return None;
    }
    let (digits, multiplier) = trimmed.strip_suffix(['k', 'K']).map_or_else(
        || trimmed.strip_suffix(['m', 'M']).map_or((trimmed, 1.0), |prefix| (prefix, 1_000_000.0)),
        |prefix| (prefix, 1_000.0),
    );
    let parsed = digits.parse::<f64>().ok()?;
    let scaled = parsed * multiplier;
    scaled.is_finite().then_some(scaled)
}

#[cfg(feature = "manifest")]
fn classify_metric_key(raw_key: &str) -> (String, String, &'static str, bool) {
    let key = canonical_metric_key(raw_key);
    match key.as_str() {
        "triangles" => (key, String::from("Triangles"), "tris", false),
        "frame_millis" => (key, String::from("Frame Time"), "millis", false),
        "pixel_diff" => (key, String::from("Pixel Diff"), "%", false),
        "outline_pixels" => (key, String::from("Outline Width"), "pixels", false),
        "fps" => (key, String::from("Frame Rate"), "fps", true),
        other => {
            let higher_is_better = raw_key.starts_with("min_");
            (String::from(other), String::from(other), "", higher_is_better)
        }
    }
}
