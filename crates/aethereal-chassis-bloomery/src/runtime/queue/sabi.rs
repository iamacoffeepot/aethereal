//! Host-side `sabi-cost` + `sabi-attention` evaluator wired into [`super::QueueBridge`].
//!
//! Consumes compiler-emitted `.cost.ledger`, `.cost.survey`, `sabi-attention.json`, and `.sabi-attention-ledger.json`
//! artifacts through the zero-dependency [`sabi_attention`] crate (Tier-1 `cost_bridge`, Option C `DualHeadModel`,
//! closed-loop trajectory `compute_delta`, `SeamBudget` checks, `AttentionCard` rendering, and `< 1 ms` online
//! `TasteHead` nudging from human Review verdicts).

use super::artifacts::{BuildAnalyseStep, BuildSabiArtifacts, PendingOutputReads};
use aethereal_bloomery_agent::AttentionDischarge;
use aethereal_bloomery_journal::{Seq, StageId};
use aethereal_bloomery_programs::EditSteeringOutcome;
use aethereal_bloomery_stage::{
    AttentionFrameId, AttentionFrameRole, AttentionItem, AttentionResolution, AttentionSummary, AttentionVerdict,
    CostEntrySummary, CostProofTier, CostSummary, SteeringCadence, TrajectoryPhase,
};
use aethereal_data::{Plain, Str, text};
use sabi_attention::card::{CardItem, render_attention_card};
use sabi_attention::config::{AttentionConfig, BudgetViolation, SteeringCadence as SabiCadence};
use sabi_attention::cost_bridge::{CostEvidence, CostProofMethod, apply_cost_evidence};
use sabi_attention::delta::{SymbolSnapshot, TrajectoryVerdict, compute_delta};
use sabi_attention::dual_head::{
    Attribution, DualHeadModel, TasteCalibrationState, VerdictAction, default_objective_head, default_taste_head,
};
use sabi_attention::json::{ledger_from_json, report_from_json};
use sabi_attention::ledger::{DischargeEntry, Ledger, filter_report};
use sabi_attention::model::{AttentionFrame, AttentionReport, FrameRole};
use sabi_attention::schema::FeatureBag;
use sabi_attention::verdicts::{
    OnlineNudgeConfig, SourceAnchor, VerdictEntry, VerdictKind, VerdictSource, apply_online_nudge,
};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

/// Durable journal event recording one human Review verdict (👍 / 👎 / `TasteOnly` / Defer) in `verdicts.jsonl` format.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.sabi.attention_verdict_recorded")]
pub struct AttentionVerdictRecorded {
    pub patch_id: u64,
    pub frame_id: AttentionFrameId,
    pub fingerprint: Str,
    pub verdict: AttentionVerdict,
    pub verdict_jsonl: Str,
}

/// Cached per-frame anchor and four-scale feature snapshot retained so human verdicts can nudge `TasteHead` live.
#[derive(Debug, Clone)]
pub struct TrackedFrameFeatures {
    anchor: SourceAnchor,
    features: FeatureBag,
}

struct BudgetCheck {
    by_frame: BTreeMap<String, Vec<BudgetViolation>>,
    failed: BTreeSet<String>,
    total: u32,
}

struct BuiltItem {
    item: AttentionItem,
    tracked: TrackedFrameFeatures,
    card: CardItem,
}

/// Input bundle for evaluating `sabi-cost` and `sabi-attention` artifacts for one verified patch proposal.
#[derive(Debug, Default)]
pub struct SabiPatchInput<'a> {
    pub cost_ledger_text: Option<&'a Str>,
    pub cost_survey_text: Option<&'a Str>,
    pub attention_report_json: Option<&'a Str>,
    pub baseline_attention_json: Option<&'a Str>,
    pub discharge_ledger_json: Option<&'a Str>,
    pub attention_config_toml: Option<&'a Str>,
    pub discharges: &'a [AttentionDischarge],
}

/// Outcome of evaluating `sabi-cost` and `sabi-attention` artifacts for one patch proposal.
#[derive(Debug, Clone)]
pub enum SabiEvaluation {
    /// Zero unacknowledged blocking `Defect` frames remain; patch may enter Ready to Review.
    Ready {
        cost: CostSummary,
        attention: AttentionSummary,
        tracked_frames: Vec<(AttentionFrameId, TrackedFrameFeatures)>,
    },
    /// One or more actionable `Defect` frames remain open without a formal cost proof or explicit discharge.
    NeedsAttention { open_defects: u32, open_hotspots: u32, findings_card: Str },
}

/// Pure-Rust `sabi-attention` + `cost_bridge` state owned by [`super::QueueBridge`].
#[derive(Debug)]
pub struct SabiEvaluator {
    model: DualHeadModel,
    steering_cadence: SteeringCadence,
    tracked: BTreeMap<(u64, AttentionFrameId), TrackedFrameFeatures>,
    build_targets: BTreeMap<Seq, Str>,
    build_analyse_steps: BTreeMap<Seq, BuildAnalyseStep>,
    build_sabi_cache: BTreeMap<Seq, BuildSabiArtifacts>,
    stage_baselines: BTreeMap<StageId, Str>,
    patch_attention_reports: BTreeMap<u64, (StageId, Str)>,
    pending_reads: BTreeMap<u64, PendingOutputReads>,
}

impl Default for SabiEvaluator {
    fn default() -> Self {
        Self {
            model: DualHeadModel { objective: default_objective_head(), taste: default_taste_head() },
            steering_cadence: SteeringCadence::default(),
            tracked: BTreeMap::new(),
            build_targets: BTreeMap::new(),
            build_analyse_steps: BTreeMap::new(),
            build_sabi_cache: BTreeMap::new(),
            stage_baselines: BTreeMap::new(),
            patch_attention_reports: BTreeMap::new(),
            pending_reads: BTreeMap::new(),
        }
    }
}

impl SabiEvaluator {
    /// Currently configured steering cadence (`PerEdit`, `PerCompile`, or `PrePr`).
    #[must_use]
    pub const fn steering_cadence(&self) -> SteeringCadence {
        self.steering_cadence
    }

    /// Updates the workspace steering cadence.
    pub fn set_steering_cadence(&mut self, cadence: SteeringCadence) {
        self.steering_cadence = cadence;
    }

    /// Registers tracked feature snapshots for an enqueued patch so subsequent verdicts can nudge `TasteHead`.
    pub fn register_patch_frames(&mut self, patch_id: u64, frames: Vec<(AttentionFrameId, TrackedFrameFeatures)>) {
        self.tracked.retain(|(id, _), _| *id != patch_id);
        for (frame_id, tracked) in frames {
            self.tracked.insert((patch_id, frame_id), tracked);
        }
    }

    /// Records the target crate name for a requested Sabi build so target `Analyse` outputs can be matched cleanly.
    pub fn record_build_target(&mut self, build: Seq, target: Str) {
        self.build_targets.insert(build, target);
    }

    /// Returns the recorded Sabi build target crate name for `build`, when known.
    #[must_use]
    pub fn build_target(&self, build: Seq) -> Option<&str> {
        self.build_targets.get(&build).map(Str::as_str)
    }

    /// Records a target crate's `BuildStage::Analyse` `StepCompleted` output references for automatic Sabi extraction.
    pub fn record_analyse_step(&mut self, build: Seq, crate_name: &str, step: BuildAnalyseStep) {
        let matches_target = self.build_targets.get(&build).is_none_or(|target| target.as_str() == crate_name);
        if matches_target {
            self.build_analyse_steps.insert(build, step);
        }
    }

    /// Returns recorded `BuildStage::Analyse` output references for `build`, when present.
    #[must_use]
    pub fn analyse_step(&self, build: Seq) -> Option<BuildAnalyseStep> {
        self.build_analyse_steps.get(&build).cloned()
    }

    /// Returns previously decoded Sabi artifacts for `build`, when already extracted from `Journal`.
    #[must_use]
    pub fn cached_build_artifacts(&self, build: Seq) -> Option<BuildSabiArtifacts> {
        self.build_sabi_cache.get(&build).cloned()
    }

    /// Stores the pending Sabi output blob read queue for an in-flight tool call.
    pub fn start_output_reads(&mut self, call: u64, reads: PendingOutputReads) {
        self.pending_reads.insert(call, reads);
    }

    /// Mutable access to an in-flight tool call's pending output blob read queue.
    pub fn pending_reads_mut(&mut self, call: u64) -> Option<&mut PendingOutputReads> {
        self.pending_reads.get_mut(&call)
    }

    /// Removes and returns the finished output blob read queue for `call`.
    pub fn take_pending_reads(&mut self, call: u64) -> Option<PendingOutputReads> {
        self.pending_reads.remove(&call)
    }

    /// Caches decoded Sabi artifacts extracted from `build`'s `AnalyseResult.outputs`.
    pub fn cache_build_artifacts(&mut self, build: Seq, artifacts: BuildSabiArtifacts) {
        self.build_sabi_cache.insert(build, artifacts);
    }

    /// Records the raw `sabi-attention.json` report belonging to a queued patch so merging promotes it as the stage
    /// baseline for subsequent closed-loop delta calculations.
    pub fn register_patch_attention_report(&mut self, patch_id: u64, stage: StageId, report_json: Option<Str>) {
        if let Some(json) = report_json {
            self.patch_attention_reports.insert(patch_id, (stage, json));
        }
    }

    /// Promotes a merged patch's `sabi-attention.json` report to be the canonical stage baseline, then clears patch
    /// tracking state.
    pub fn promote_patch_baseline(&mut self, patch_id: u64) {
        if let Some((stage, json)) = self.patch_attention_reports.remove(&patch_id) {
            self.stage_baselines.insert(stage, json);
        }
        self.tracked.retain(|(id, _), _| *id != patch_id);
    }

    /// Drops cached feature snapshots and raw report state once a patch is discarded.
    pub fn forget_patch(&mut self, patch_id: u64) {
        self.tracked.retain(|(id, _), _| *id != patch_id);
        let _ = self.patch_attention_reports.remove(&patch_id);
    }

    /// Evaluates extracted Sabi artifacts from a single compiled build for Per-Edit steering without queuing a patch.
    #[must_use]
    pub fn evaluate_build_steering(&self, stage: StageId, artifacts: &BuildSabiArtifacts) -> EditSteeringOutcome {
        let Some(after) = parse_attention_report(artifacts.attention_report_json.as_ref()) else {
            return EditSteeringOutcome::default();
        };

        let config = AttentionConfig { cadence: cadence_to_sabi(self.steering_cadence), ..AttentionConfig::default() };
        let evidence = parse_cost_evidence(artifacts.cost_ledger_text.as_ref(), artifacts.cost_survey_text.as_ref());
        let mut ledger = Ledger::default();
        let mut reports = vec![after];
        let bridge_summary = apply_cost_evidence(&mut reports, &mut ledger, &evidence);
        let auto_discharged: BTreeSet<String> = bridge_summary.auto_discharged_frames.into_iter().collect();
        let Some(after) = reports.into_iter().next() else {
            return EditSteeringOutcome::default();
        };

        let before_json = self.stage_baselines.get(&stage);
        let before_report = parse_attention_report(before_json);
        let before_snapshots = snapshots_for_optional_report(before_report.as_ref(), &evidence);
        let after_snapshots = snapshots_for_report(&after, Some(&evidence));
        let budgets = collect_budget_violations(&after, &config, &evidence);
        let delta = compute_delta(&self.model, &before_snapshots, &after_snapshots, &[], &budgets.failed);
        let outcome = filter_report(&after, &ledger, usize::MAX, 0);

        let mut open_defects = 0_u32;
        let mut open_hotspots = 0_u32;
        let mut card_items = Vec::new();
        for open in &outcome.open {
            let frame = &open.frame;
            if auto_discharged.contains(&frame.frame_id) {
                continue;
            }
            let breaches = budgets.by_frame.get(&frame.frame_id).map_or(&[][..], Vec::as_slice);
            let open_res = AttentionResolution::Open;
            let built = self.build_item(&after.crate_name, frame, &evidence, breaches, open_res, "workspace");
            match frame.role() {
                FrameRole::Defect => open_defects = open_defects.saturating_add(1),
                FrameRole::Hotspot => open_hotspots = open_hotspots.saturating_add(1),
            }
            card_items.push(built.card);
        }

        let findings_card = if open_defects > 0 || open_hotspots > 0 {
            Some(Str::from_owned(render_attention_card(&delta, &[], &card_items, &config)))
        } else {
            None
        };

        EditSteeringOutcome { open_defects, open_hotspots, findings_card }
    }

    /// Evaluates optional `sabi-cost` and `sabi-attention` artifacts for one patch verification request.
    #[must_use]
    pub fn evaluate_patch(&self, input: &SabiPatchInput<'_>, stage: StageId, commit_sha: &str) -> SabiEvaluation {
        let mut config = input
            .attention_config_toml
            .and_then(|toml_text| AttentionConfig::from_toml(toml_text.as_str()).ok())
            .unwrap_or_default();
        if input.attention_config_toml.is_none() {
            config.cadence = cadence_to_sabi(self.steering_cadence);
        }

        let evidence = parse_cost_evidence(input.cost_ledger_text, input.cost_survey_text);
        let mut ledger = parse_discharge_ledger(input.discharge_ledger_json, input.discharges);

        let stage_base = self.stage_baselines.get(&stage);
        let baseline_json = input.baseline_attention_json.or(stage_base);
        let before_report = parse_attention_report(baseline_json);
        let after_report = parse_attention_report(input.attention_report_json);

        let mut reports = after_report.map_or_else(Vec::new, |report| vec![report]);
        let bridge_summary = apply_cost_evidence(&mut reports, &mut ledger, &evidence);
        let auto_discharged: BTreeSet<String> = bridge_summary.auto_discharged_frames.into_iter().collect();

        let Some(after) = reports.into_iter().next() else {
            let cost = build_cost_summary(&evidence, 0);
            let attention = AttentionSummary {
                cadence: self.steering_cadence,
                phase: TrajectoryPhase::Quiet,
                taste_calibrated: self.model.taste.calibration_state() == TasteCalibrationState::Calibrated,
                ..AttentionSummary::default()
            };
            return SabiEvaluation::Ready { cost, attention, tracked_frames: Vec::new() };
        };

        self.evaluate_report(&after, before_report.as_ref(), &evidence, &ledger, &auto_discharged, &config, commit_sha)
    }

    #[allow(clippy::too_many_arguments, reason = "internal helper splitting report evaluation from artifact parsing")]
    fn evaluate_report(
        &self,
        after: &AttentionReport,
        before_report: Option<&AttentionReport>,
        evidence: &CostEvidence,
        ledger: &Ledger,
        auto_discharged: &BTreeSet<String>,
        config: &AttentionConfig,
        commit_sha: &str,
    ) -> SabiEvaluation {
        let before_snapshots = snapshots_for_optional_report(before_report, evidence);
        let after_snapshots = snapshots_for_report(after, Some(evidence));

        let budgets = collect_budget_violations(after, config, evidence);
        let delta = compute_delta(&self.model, &before_snapshots, &after_snapshots, &[], &budgets.failed);
        let outcome = filter_report(after, ledger, usize::MAX, 0);

        let mut items = Vec::new();
        let mut tracked_frames = Vec::new();
        let mut card_items = Vec::new();
        let mut open_defects: u32 = 0;
        let mut open_hotspots: u32 = 0;
        let mut addressed_count: u32 = 0;
        let mut discharged_count: u32 = 0;

        let after_ids: BTreeSet<&str> = after.frames.iter().map(|frame| frame.frame_id.as_str()).collect();
        if let Some(before) = before_report {
            for frame in &before.frames {
                if !after_ids.contains(frame.frame_id.as_str()) {
                    let built = self.build_item(
                        &before.crate_name,
                        frame,
                        evidence,
                        &[],
                        AttentionResolution::Addressed,
                        commit_sha,
                    );
                    addressed_count = addressed_count.saturating_add(1);
                    tracked_frames.push((built.item.frame_id.clone(), built.tracked));
                    items.push(built.item);
                }
            }
        }

        let open_ids: BTreeSet<&str> = outcome.open.iter().map(|entry| entry.frame.frame_id.as_str()).collect();
        for frame in &after.frames {
            if open_ids.contains(frame.frame_id.as_str()) {
                continue;
            }
            let is_proof = auto_discharged.contains(&frame.frame_id);
            let resolution = if is_proof {
                addressed_count = addressed_count.saturating_add(1);
                AttentionResolution::Addressed
            } else {
                discharged_count = discharged_count.saturating_add(1);
                let reason = discharge_reason(ledger, &frame.frame_id);
                AttentionResolution::Discharged { reason }
            };
            let breaches = budgets.by_frame.get(&frame.frame_id).map_or(&[][..], Vec::as_slice);
            let built = self.build_item(&after.crate_name, frame, evidence, breaches, resolution, commit_sha);
            tracked_frames.push((built.item.frame_id.clone(), built.tracked));
            items.push(built.item);
        }

        let mut open_blocking: u32 = 0;
        let mut blocking_keys: Vec<(&str, &str)> = Vec::new();

        for open in &outcome.open {
            let frame = &open.frame;
            let breaches = budgets.by_frame.get(&frame.frame_id).map_or(&[][..], Vec::as_slice);
            let open = AttentionResolution::Open;
            let built = self.build_item(&after.crate_name, frame, evidence, breaches, open, commit_sha);
            let verdict_blocks = matches!(built.card.verdict.action, VerdictAction::Block | VerdictAction::BudgetFail);

            match frame.role() {
                FrameRole::Defect => {
                    open_defects = open_defects.saturating_add(1);
                }
                FrameRole::Hotspot => {
                    open_hotspots = open_hotspots.saturating_add(1);
                }
            }

            let is_defect = frame.role() == FrameRole::Defect;
            if is_defect || verdict_blocks {
                open_blocking = open_blocking.saturating_add(1);
                blocking_keys.push((frame.frame_id.as_str(), frame.fingerprint.as_str()));
            }

            card_items.push(built.card);
            tracked_frames.push((built.item.frame_id.clone(), built.tracked));
            items.push(built.item);
        }

        if open_blocking > 0 {
            let card = render_attention_card(&delta, &[], &card_items, config);
            let findings_card = append_discharge_keys(card, &blocking_keys);
            return SabiEvaluation::NeedsAttention {
                open_defects: open_defects.max(open_blocking),
                open_hotspots,
                findings_card: Str::from_owned(findings_card),
            };
        }

        let cost = build_cost_summary(evidence, budgets.total);
        let phase = map_trajectory_verdict(delta.verdict);
        let attention = AttentionSummary {
            cadence: self.steering_cadence,
            phase,
            items,
            open_defects,
            open_hotspots,
            addressed_count,
            discharged_count,
            balloon_squeeze: delta.verdict == TrajectoryVerdict::BalloonSqueeze,
            taste_calibrated: self.model.taste.calibration_state() == TasteCalibrationState::Calibrated,
        };

        SabiEvaluation::Ready { cost, attention, tracked_frames }
    }

    /// Applies one human Review verdict to `TasteHead` (`< 1 ms` bounded online nudge) and produces a durable journal
    /// record formatted identically to `sabi-attention`'s `verdicts.jsonl`.
    pub fn record_verdict(
        &mut self,
        patch_id: u64,
        frame_id: &AttentionFrameId,
        fingerprint: &Str,
        verdict: AttentionVerdict,
        now_unix_seconds: u64,
    ) -> Option<AttentionVerdictRecorded> {
        let kind = map_verdict_kind(verdict)?;
        let key = (patch_id, frame_id.clone());
        let (anchor, features) = self.tracked.get(&key).map_or_else(
            || {
                (
                    SourceAnchor {
                        repo: String::from("aethereal"),
                        commit_sha: String::from("unknown"),
                        crate_name: String::from("bloomery"),
                        symbol: frame_id.symbol_str().to_owned(),
                        span: None,
                        extractor_version: String::from("bloomery-sabi-v1"),
                        cost_driver_digest: None,
                    },
                    FeatureBag::new_empty(),
                )
            },
            |tracked| (tracked.anchor.clone(), tracked.features.clone()),
        );

        let entry = VerdictEntry {
            anchor,
            kind,
            source: VerdictSource::Human,
            target: kind.default_target(),
            sample_weight: VerdictSource::Human.default_weight(),
            note: format!("bloomery review patch #{patch_id} ({})", fingerprint.as_str()),
            timestamp_unix_secs: now_unix_seconds,
            features,
        };

        apply_online_nudge(&mut self.model.taste, &entry, OnlineNudgeConfig::default());

        Some(AttentionVerdictRecorded {
            patch_id,
            frame_id: frame_id.clone(),
            fingerprint: fingerprint.clone(),
            verdict,
            verdict_jsonl: Str::from_owned(entry.to_json_line()),
        })
    }

    fn build_item(
        &self,
        crate_name: &str,
        frame: &AttentionFrame,
        evidence: &CostEvidence,
        breaches: &[BudgetViolation],
        resolution: AttentionResolution,
        commit_sha: &str,
    ) -> BuiltItem {
        let frame_id = AttentionFrameId::from_external(&frame.frame_id);
        let symbol = frame_id.symbol_str();
        let bag = FeatureBag::from_frame_and_cost(frame, Some(evidence), crate_name, symbol);
        let eval = self.model.evaluate(&bag, !breaches.is_empty());

        let location = first_region_location(frame);
        let why_trail = format_evidence_trail(&eval.evidence);
        let budget_note = format_budget_notes(breaches);
        let role = match frame.role() {
            FrameRole::Defect => AttentionFrameRole::Defect,
            FrameRole::Hotspot => AttentionFrameRole::Hotspot,
        };

        let item = AttentionItem {
            frame_id: frame_id.clone(),
            fingerprint: Str::copy_str(&frame.fingerprint),
            axis: Str::copy_str(&frame.axis),
            role,
            objective_score: eval.objective_score,
            taste_score: eval.taste_score,
            summary: Str::copy_str(&frame.summary),
            location: location.clone(),
            why_trail,
            budget_note,
            resolution,
            verdict: AttentionVerdict::Unrated,
        };

        let span = if location.is_empty() {
            None
        } else {
            Some(location.as_str().to_owned())
        };
        let tracked = TrackedFrameFeatures {
            anchor: SourceAnchor {
                repo: String::from("aethereal"),
                commit_sha: commit_sha.to_owned(),
                crate_name: crate_name.to_owned(),
                symbol: symbol.to_owned(),
                span: span.clone(),
                extractor_version: String::from("bloomery-sabi-v1"),
                cost_driver_digest: None,
            },
            features: bag,
        };

        let question = frame.obligation.questions.first().cloned().unwrap_or_else(|| frame.summary.clone());
        let card_item = CardItem {
            frame_id: frame.frame_id.clone(),
            symbol: symbol.to_owned(),
            span,
            verdict: eval,
            budget_violations: breaches.to_vec(),
            question,
        };

        BuiltItem { item, tracked, card: card_item }
    }
}

fn parse_attention_report(raw: Option<&Str>) -> Option<AttentionReport> {
    raw.and_then(|text| report_from_json(text.as_str()).ok())
}

fn first_region_location(frame: &AttentionFrame) -> Str {
    frame.regions.first().map_or_else(Str::empty, |region| Str::from_owned(region.span.display_short()))
}

fn snapshots_for_optional_report(report: Option<&AttentionReport>, evidence: &CostEvidence) -> Vec<SymbolSnapshot> {
    report.map_or_else(Vec::new, |item| snapshots_for_report(item, Some(evidence)))
}

fn collect_budget_violations(
    report: &AttentionReport,
    config: &AttentionConfig,
    evidence: &CostEvidence,
) -> BudgetCheck {
    let mut by_frame = BTreeMap::new();
    let mut failed = BTreeSet::new();
    let mut total: u32 = 0;

    for frame in &report.frames {
        let frame_id = AttentionFrameId::from_external(&frame.frame_id);
        let symbol = frame_id.symbol_str();
        let breaches = config.evaluate_seam_budgets(&report.crate_name, symbol, evidence);
        if !breaches.is_empty() {
            total = total.saturating_add(u32::try_from(breaches.len()).unwrap_or(u32::MAX));
            failed.insert(frame.frame_id.clone());
            by_frame.insert(frame.frame_id.clone(), breaches);
        }
    }

    BudgetCheck { by_frame, failed, total }
}

fn parse_cost_evidence(ledger_text: Option<&Str>, survey_text: Option<&Str>) -> CostEvidence {
    let mut evidence = CostEvidence::default();
    if let Some(raw) = ledger_text {
        let _ = evidence.merge_ledger_text(raw.as_str());
    }
    if let Some(raw) = survey_text {
        let _ = evidence.merge_survey_text(raw.as_str());
    }
    evidence
}

fn parse_discharge_ledger(ledger_json: Option<&Str>, discharges: &[AttentionDischarge]) -> Ledger {
    let mut ledger = ledger_json.and_then(|raw| ledger_from_json(raw.as_str()).ok()).unwrap_or_default();

    for entry in discharges {
        ledger.record(DischargeEntry {
            frame_id: entry.frame_id.as_str().to_owned(),
            fingerprint: entry.fingerprint.as_str().to_owned(),
            reason: entry.reason.as_str().to_owned(),
        });
    }

    ledger
}

fn snapshots_for_report(report: &AttentionReport, evidence: Option<&CostEvidence>) -> Vec<SymbolSnapshot> {
    report
        .frames
        .iter()
        .map(|frame| {
            let frame_id = AttentionFrameId::from_external(&frame.frame_id);
            let symbol = frame_id.symbol_str();
            SymbolSnapshot {
                frame_id: frame.frame_id.clone(),
                crate_name: report.crate_name.clone(),
                symbol: symbol.to_owned(),
                features: FeatureBag::from_frame_and_cost(frame, evidence, &report.crate_name, symbol),
            }
        })
        .collect()
}

fn build_cost_summary(evidence: &CostEvidence, budget_breaches: u32) -> CostSummary {
    let mut entries = Vec::with_capacity(evidence.entries.len() + evidence.unproved.len());
    let mut proved_closed_count: u32 = 0;
    let mut super_linear_count: u32 = 0;

    for entry in evidence.entries.values() {
        let super_linear = entry.time_class().is_super_linear_or_unbounded()
            || entry.allocs_class().is_super_linear_or_unbounded()
            || entry.space_class().is_super_linear_or_unbounded();
        if entry.is_closed_static_proof() {
            proved_closed_count = proved_closed_count.saturating_add(1);
        }
        if super_linear {
            super_linear_count = super_linear_count.saturating_add(1);
        }

        let (proof_tier, certificate_prefix) = match &entry.proof {
            CostProofMethod::StaticMir { certificate_hash } => {
                let prefix = &certificate_hash[..certificate_hash.len().min(12)];
                (CostProofTier::StaticMir, Str::copy_str(prefix))
            }
            CostProofMethod::TraitContract => (CostProofTier::TraitContract, Str::empty()),
            CostProofMethod::TrustedAxiom(_) => (CostProofTier::TrustedAxiom, Str::empty()),
            CostProofMethod::WasmEmpirical => (CostProofTier::WasmEmpirical, Str::empty()),
        };

        entries.push(CostEntrySummary {
            fn_id: Str::copy_str(&entry.fn_id),
            time_bound: Str::copy_str(&entry.time),
            space_bound: Str::copy_str(&entry.space),
            allocs_bound: Str::copy_str(&entry.allocs),
            proof_tier,
            certificate_prefix,
            assumes_open: !entry.assumes.is_empty(),
            super_linear,
        });
    }

    for unproved in evidence.unproved.values() {
        entries.push(CostEntrySummary {
            fn_id: Str::copy_str(&unproved.fn_id),
            time_bound: Str::from_static("unproved"),
            space_bound: Str::copy_str(&unproved.reason),
            allocs_bound: Str::from_static("unproved"),
            proof_tier: CostProofTier::Unproved,
            certificate_prefix: Str::empty(),
            assumes_open: true,
            super_linear: false,
        });
    }

    let unproved_count = u32::try_from(evidence.unproved.len()).unwrap_or(u32::MAX);

    CostSummary { entries, proved_closed_count, super_linear_count, unproved_count, budget_breaches }
}

fn append_discharge_keys(mut card: String, blocking_keys: &[(&str, &str)]) -> String {
    if blocking_keys.is_empty() {
        return card;
    }

    if !card.ends_with('\n') {
        card.push('\n');
    }
    card.push_str("Discharge keys (pass to PatchProposal.discharges only if intentional):\n");
    for (frame_id, fingerprint) in blocking_keys {
        let _ = writeln!(card, "- frame_id={frame_id} fingerprint={fingerprint}");
    }

    card
}

fn format_evidence_trail(evidence: &[Attribution]) -> Str {
    if evidence.is_empty() {
        return Str::empty();
    }

    Str::join_non_empty(
        evidence.iter().take(4).map(|entry| {
            let tag = if entry.head == "objective" {
                "OBJ"
            } else if entry.head == "proof" {
                "PROOF"
            } else if entry.is_interaction {
                "PAIR"
            } else {
                entry.scale.as_str()
            };
            text!("{tag}:{}({:+.2})", entry.feature, entry.contribution)
        }),
        ", ",
    )
}

fn format_budget_notes(breaches: &[BudgetViolation]) -> Str {
    Str::join_non_empty(breaches.iter().map(|breach| text!("[{}] {}", breach.pattern, breach.reason)), "; ")
}

const fn map_trajectory_verdict(verdict: TrajectoryVerdict) -> TrajectoryPhase {
    match verdict {
        TrajectoryVerdict::Clean => TrajectoryPhase::Clean,
        TrajectoryVerdict::Converging => TrajectoryPhase::Converging,
        TrajectoryVerdict::Steady => TrajectoryPhase::Steady,
        TrajectoryVerdict::Oscillating => TrajectoryPhase::Oscillating,
        TrajectoryVerdict::BalloonSqueeze => TrajectoryPhase::BalloonSqueeze,
        TrajectoryVerdict::ObjectiveEscalation => TrajectoryPhase::ObjectiveEscalation,
        TrajectoryVerdict::BudgetRegression => TrajectoryPhase::BudgetRegression,
    }
}

const fn map_verdict_kind(verdict: AttentionVerdict) -> Option<VerdictKind> {
    match verdict {
        AttentionVerdict::Unrated => None,
        AttentionVerdict::RealCatch => Some(VerdictKind::RealCatch),
        AttentionVerdict::Noise => Some(VerdictKind::Noise),
        AttentionVerdict::TasteOnly => Some(VerdictKind::TasteOnly),
        AttentionVerdict::Defer => Some(VerdictKind::Defer),
    }
}

fn discharge_reason(ledger: &Ledger, frame_id: &str) -> Str {
    ledger.get(frame_id).map_or_else(|| Str::from_static("discharged"), |entry| Str::copy_str(&entry.reason))
}

const fn cadence_to_sabi(cadence: SteeringCadence) -> SabiCadence {
    match cadence {
        SteeringCadence::PerEdit => SabiCadence::PerEdit,
        SteeringCadence::PerCompile => SabiCadence::PerCompile,
        SteeringCadence::PrePr => SabiCadence::PrePr,
    }
}
