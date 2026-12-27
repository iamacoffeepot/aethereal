//! Visual gatekeeping evidence assembly, per-round visual artifact history, Oracle numeric bound parsing, and
//! `RoundMemoryMode` prompt construction for blind `VisualGate` and parity evaluators (Bloomery ADR-0006 Phase 3).

use crate::critique::{CritiqueCard, PanelVerdict, RoundMemoryMode};
use crate::graph::{NodeId, NodeKind, OracleRef, StageId, SwarmGraph};
use crate::machine::SwarmState;
use aethereal_data::{Digest, Plain, Str, text};
use alloc::string::String;
use alloc::vec::Vec;
use core::fmt::Write as _;

/// Structured prefix separating human summary prose from machine-readable metric readouts inside a transition summary.
const METRICS_TAIL_MARKER: &str = " | metrics: ";

/// One quantitative metric readout emitted by a visual worker or parity builder (for example triangles, frame millis,
/// or mean pixel diff).
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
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
    pub fn lower_is_better(name: Str, unit: Str, value: Str) -> Self {
        Self { name, unit, value, higher_is_better: false }
    }

    /// Constructs a higher-is-better metric readout (frame rate, parity score).
    #[must_use]
    pub fn higher_is_better(name: Str, unit: Str, value: Str) -> Self {
        Self { name, unit, value, higher_is_better: true }
    }

    /// Parses the numeric value as `f64` when finite.
    #[must_use]
    pub fn value_f64(&self) -> Option<f64> {
        parse_metric_scalar(self.value.as_str())
    }
}

/// Numeric ceiling or floor declared on an `Oracle` node (for example `max_triangles = 260000` or
/// `frame_budget_millis = 1.0`).
#[derive(Debug, Clone, PartialEq)]
pub struct OracleBound {
    /// Normalized canonical metric key matching [`MetricReadout::name`].
    pub key: Str,
    /// Display metric label (for example `"Triangles"`, `"Frame Budget"`, `"Pixel Diff"`).
    pub display_name: Str,
    /// Unit label inferred from the oracle key or value.
    pub unit: Str,
    /// Raw bound text as written on the oracle reference.
    pub limit_text: Str,
    /// Parsed finite numeric bound.
    pub limit_value: f64,
    /// Whether passing values must be greater than or equal to `limit_value`.
    pub higher_is_better: bool,
}

/// One round of visual artifacts and optional metric readouts submitted by a swarm node.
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

/// Whether `graph` declares any pinned visual oracle artifacts or parseable numeric bounds.
#[must_use]
pub fn graph_has_visual_or_metric_oracles(graph: &SwarmGraph) -> bool {
    let oracles = collect_graph_oracles(graph);
    oracles.iter().any(|oracle| oracle.pinned_digest.is_some()) || !parse_oracle_bounds(&oracles).is_empty()
}

/// Appends structured `metrics` onto `summary` in a single canonical format parsed back identically during journal
/// replay by [`parse_metric_readouts`].
#[must_use]
pub fn format_summary_with_metrics(summary: &str, metrics: &[MetricReadout]) -> Str {
    let base = summary.trim();
    if metrics.is_empty() {
        return Str::copy_str(base);
    }

    let mut out = String::new();
    if base.is_empty() {
        out.push_str(METRICS_TAIL_MARKER.trim_start());
    } else {
        out.push_str(base);
        out.push_str(METRICS_TAIL_MARKER);
    }
    for (index, metric) in metrics.iter().enumerate() {
        if index > 0 {
            out.push_str(", ");
        }
        let key = canonical_metric_key(metric.name.as_str());
        let value = metric.value.as_str().trim();
        let unit = metric.unit.as_str().trim();
        if unit.is_empty() {
            let _ = write!(out, "{key}={value}");
        } else {
            let _ = write!(out, "{key}={value} {unit}");
        }
    }
    Str::from_owned(out)
}

/// Extracts quantitative [`MetricReadout`] entries from a transition summary string.
///
/// Understands both structured `key=value [unit]` tails emitted by [`format_summary_with_metrics`] and concise human
/// shorthand such as `"0.58 ms, 274k tris"` or `"triangles = 248000, frame_millis = 0.82"`.
#[must_use]
pub fn parse_metric_readouts(summary: &str) -> Vec<MetricReadout> {
    let mut metrics = Vec::new();
    if let Some((_, tail)) = summary.split_once(METRICS_TAIL_MARKER) {
        parse_structured_metric_list(tail, &mut metrics);
        return metrics;
    }
    if let Some(tail) = summary.trim().strip_prefix("metrics:") {
        parse_structured_metric_list(tail, &mut metrics);
        return metrics;
    }

    for segment in summary.split([',', ';', '·', '\n']) {
        let trimmed = segment.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Some((raw_key, raw_val)) = trimmed.split_once('=') {
            if let Some(readout) = parse_key_value_metric(raw_key, raw_val) {
                upsert_metric(&mut metrics, readout);
            }
            continue;
        }
        if let Some(readout) = parse_shorthand_metric(trimmed) {
            upsert_metric(&mut metrics, readout);
        }
    }
    metrics
}

/// Parses numeric bounds from `OracleRef` labels (for example `"max_triangles = 260000"`,
/// `"frame_budget_millis = 1.0"`, `"max_outline_pixels = 2"`, `"max_pixel_diff = 0.02"`).
#[must_use]
pub fn parse_oracle_bounds(oracles: &[OracleRef]) -> Vec<OracleBound> {
    let mut bounds = Vec::new();
    for oracle in oracles {
        let Some((raw_key, raw_value)) = oracle.label.as_str().split_once('=') else {
            continue;
        };
        let key_token = raw_key.trim().to_ascii_lowercase();
        let value_token = raw_value.trim();
        let (scalar_part, explicit_unit) = split_number_and_unit(value_token);
        let Some(limit_value) = parse_metric_scalar(scalar_part) else {
            continue;
        };
        let (canonical_key, display_name, default_unit, higher_is_better) = classify_metric_key(&key_token);
        let unit = if explicit_unit.is_empty() {
            Str::from_static(default_unit)
        } else {
            Str::copy_str(explicit_unit)
        };
        bounds.push(OracleBound {
            key: Str::copy_str(&canonical_key),
            display_name: Str::copy_str(&display_name),
            unit,
            limit_text: Str::copy_str(value_token),
            limit_value,
            higher_is_better,
        });
    }
    bounds
}

/// Builds a strictly host-fenced, zero-builder-prose evaluation prompt for a `VisualOnly` `ExpertGate` node, binding
/// visual artifact `Digest`s, Oracle reference `Digest`s & numeric bounds, and prior checklist delta strictly
/// according to [`CritiqueCard::round_memory`].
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
    let bounds = parse_oracle_bounds(&oracles);

    let mut out = String::new();
    let _ = writeln!(out, "VisualGate Evaluation (Round {round_number} · {mode_label})");
    let _ = writeln!(out, "Gate: {} ({})", card.title.as_str(), gate_id.as_str());
    let _ = writeln!(
        out,
        "Fence: VisualOnly — inspect images strictly via `read_artifact_image` / `capture_ui_sandbox` and submit via `swarm_submit_verdict`."
    );

    append_visual_round_digests(&mut out, "Current round artifacts", current_round);
    if use_delta {
        append_visual_round_digests(&mut out, "Previous round artifacts", previous_round);
        if let Some(prior) = prior_verdicts.last() {
            append_prior_checklist(&mut out, prior);
        }
    }

    append_oracle_references_and_bounds(&mut out, &oracles, &bounds);
    append_critique_checklist(&mut out, card);
    Str::from_owned(out)
}

/// Builds a visual-and-metric parity directive for `CodeReadOnly` parity gates (such as `Crystallize`'s
/// `Visual & Metric Parity Gate`), combining structured visual round digests, Oracle references & numeric bounds,
/// and prior checklist deltas with the upstream handoff summary.
#[must_use]
pub fn build_parity_gate_directive(state: &SwarmState, gate_id: &NodeId, handoff: &str) -> Str {
    let Some(node) = state.graph.node(gate_id) else {
        return Str::copy_str(handoff);
    };
    let NodeKind::ExpertGate { card, .. } = &node.kind else {
        return Str::copy_str(handoff);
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
    let bounds = parse_oracle_bounds(&oracles);

    let mut out = String::new();
    let _ = writeln!(out, "ParityGate Evaluation (Round {round_number} · {mode_label})");
    if !handoff.trim().is_empty() {
        let _ = writeln!(out, "Handoff: {}", handoff.trim());
    }
    append_visual_round_digests(&mut out, "Current round artifacts", current_round);
    if use_delta {
        append_visual_round_digests(&mut out, "Previous round artifacts", previous_round);
        if let Some(prior) = prior_verdicts.last() {
            append_prior_checklist(&mut out, prior);
        }
    }
    append_oracle_references_and_bounds(&mut out, &oracles, &bounds);
    append_critique_checklist(&mut out, card);
    Str::from_owned(out)
}

/// Returns `(current_round, previous_round)` from `state.visual_rounds` relevant to `gate_id`, preferring upstream
/// nodes connected into `gate_id` and falling back to run-wide visual rounds.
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

/// Normalizes a metric key so Oracle bounds (`max_triangles`, `frame_budget_millis`) match worker readouts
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
        out.push_str("Prior must_fix checklist:\n");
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
        out.push_str("Prior do_not_regress locks:\n");
        for keep in &prior.do_not_regress {
            let _ = writeln!(out, "  - {}", keep.as_str());
        }
    }
}

fn append_oracle_references_and_bounds(out: &mut String, oracles: &[OracleRef], bounds: &[OracleBound]) {
    let pinned: Vec<&OracleRef> = oracles.iter().filter(|oracle| oracle.pinned_digest.is_some()).collect();
    if !pinned.is_empty() {
        out.push_str("Oracle reference artifacts:\n");
        for oracle in pinned {
            if let Some(digest) = oracle.pinned_digest {
                let _ = writeln!(out, "  - {}: {digest}", oracle.label.as_str());
            }
        }
    }
    if !bounds.is_empty() {
        out.push_str("Oracle numeric bounds:\n");
        for bound in bounds {
            let cmp = if bound.higher_is_better {
                ">="
            } else {
                "<="
            };
            let unit = bound.unit.as_str();
            if unit.is_empty() {
                let _ = writeln!(out, "  - {} {cmp} {}", bound.display_name.as_str(), bound.limit_text.as_str());
            } else {
                let _ = writeln!(out, "  - {} {cmp} {} {unit}", bound.display_name.as_str(), bound.limit_text.as_str());
            }
        }
    }
}

fn append_critique_checklist(out: &mut String, card: &CritiqueCard) {
    out.push_str("Diagnostic checklist:\n");
    for item in &card.checklist {
        let _ = writeln!(out, "  - {}", item.as_str());
    }
    let _ = writeln!(out, "Calibration anchor: {}", card.calibration_anchor.as_str());
}

fn parse_structured_metric_list(tail: &str, metrics: &mut Vec<MetricReadout>) {
    for segment in tail.split(',') {
        let trimmed = segment.trim();
        if let Some((raw_key, raw_val)) = trimmed.split_once('=') {
            if let Some(readout) = parse_key_value_metric(raw_key, raw_val) {
                upsert_metric(metrics, readout);
            }
        }
    }
}

fn parse_key_value_metric(raw_key: &str, raw_val: &str) -> Option<MetricReadout> {
    let key_token = raw_key.trim().to_ascii_lowercase();
    if key_token.is_empty() {
        return None;
    }
    let (scalar_part, explicit_unit) = split_number_and_unit(raw_val.trim());
    let _ = parse_metric_scalar(scalar_part)?;
    let (canonical_key, _, default_unit, higher_is_better) = classify_metric_key(&key_token);
    let unit = if explicit_unit.is_empty() {
        Str::from_static(default_unit)
    } else {
        Str::copy_str(explicit_unit)
    };
    Some(MetricReadout {
        name: Str::copy_str(&canonical_key),
        unit,
        value: Str::copy_str(scalar_part),
        higher_is_better,
    })
}

fn parse_shorthand_metric(segment: &str) -> Option<MetricReadout> {
    let lower = segment.to_ascii_lowercase();
    let tokens: Vec<&str> = lower.split_whitespace().collect();
    if tokens.len() < 2 {
        return None;
    }
    for window in tokens.windows(2) {
        let value_tok = window[0];
        let unit_tok = window[1].trim_matches(|ch: char| !ch.is_ascii_alphanumeric() && ch != '%');
        if let Some(scalar) = parse_metric_scalar(value_tok) {
            if matches!(unit_tok, "ms" | "millis") {
                return Some(MetricReadout::lower_is_better(
                    Str::from_static("frame_millis"),
                    Str::from_static("millis"),
                    format_scalar(scalar),
                ));
            }
            if matches!(unit_tok, "tris" | "triangles") {
                return Some(MetricReadout::lower_is_better(
                    Str::from_static("triangles"),
                    Str::from_static("tris"),
                    format_scalar(scalar),
                ));
            }
            if unit_tok == "fps" {
                return Some(MetricReadout::higher_is_better(
                    Str::from_static("fps"),
                    Str::from_static("fps"),
                    format_scalar(scalar),
                ));
            }
        }
    }
    None
}

fn upsert_metric(list: &mut Vec<MetricReadout>, readout: MetricReadout) {
    if let Some(existing) = list.iter_mut().find(|item| item.name == readout.name) {
        *existing = readout;
    } else {
        list.push(readout);
    }
}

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

#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_precision_loss,
    reason = "bounded range check precedes i64 formatting"
)]
fn format_scalar(value: f64) -> Str {
    if !value.is_finite() {
        return Str::from_static("0");
    }
    if (-1e15..=1e15).contains(&value) {
        let truncated = value as i64;
        let diff = value - (truncated as f64);
        if (-1e-6..=1e-6).contains(&diff) {
            return text!("{truncated}");
        }
    }
    let formatted = text!("{value:.3}");
    let trimmed = formatted.as_str().trim_end_matches('0').trim_end_matches('.');
    Str::copy_str(trimmed)
}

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
