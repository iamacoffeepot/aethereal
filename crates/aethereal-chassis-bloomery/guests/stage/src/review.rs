//! Typed Domain Review Card vocabulary for Bloomery's Patch Queue (Bloomery ADR-0003).
//!
//! Domain Review Cards let visual, audio, performance, and adversarial critique evidence travel alongside queued
//! patches while keeping [`crate::StageHubSnapshot`] lean: heavy PNG contact sheets and audio clips are stored
//! content-addressed as `Journal` [`Blob`]s and referenced here by [`Ref<Blob>`], loaded on demand only for the patch
//! currently open in Desk's Review surface.

use aethereal_bloomery_journal::{Blob, ErasedRef, Ref};
use aethereal_bloomery_swarm::{
    CritiqueCard, InfoFence, MetricReadout, MustFixItem, NodeKind, OracleThreshold, PanelVerdict, StageId, SwarmState,
    SwarmTasteForkRaised, Verdict, VerdictKind, VisualRound, canonical_metric_key, collect_graph_oracles,
    collect_oracle_thresholds, metric_display_name,
};
use aethereal_data::{Digest, Evolve, Kind, KindId, Plain, Str, text};
use aethereal_tools::ToolSpec;

/// Relative regression percentage threshold above which a metric degrades from `Warn` to `Regressed`.
const METRIC_WARN_REGRESSION_PERCENT: f64 = 5.0;

/// Small epsilon below which before/after floating-point metric changes count as unchanged.
const METRIC_CHANGE_EPSILON: f64 = 1e-9;

/// Primary craft domain of a [`DomainReviewCard`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain, Evolve)]
#[kind(name = "bloomery.review.domain")]
pub enum ReviewDomain {
    Visual,
    Audio,
    Performance,
    #[default]
    General,
}

impl ReviewDomain {
    /// Compact human-readable domain badge label.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Visual => "Visual",
            Self::Audio => "Audio",
            Self::Performance => "Performance",
            Self::General => "General",
        }
    }

    /// Infers the most natural review domain from a Swarm [`CritiqueCard`].
    #[must_use]
    pub fn infer_from_critique_card(card: &CritiqueCard) -> Self {
        if card.fence == InfoFence::VisualOnly {
            return Self::Visual;
        }
        let id = card.id.as_str();
        if id.contains("audio") || id.contains("sound") || id.contains("mix") {
            return Self::Audio;
        }
        if id.contains("parity") || id.contains("perf") || id.contains("budget") {
            return Self::Performance;
        }
        Self::General
    }
}

/// Before/after or standalone visual frame referenced by content-addressed `Journal` PNG/JPEG [`Blob`]s.
#[derive(Debug, Clone, PartialEq, Eq, Plain, Evolve)]
#[kind(name = "bloomery.review.visual_comparison")]
pub struct VisualComparison {
    pub label: Str,
    pub before_blob: Option<Ref<Blob>>,
    pub after_blob: Ref<Blob>,
    pub diff_note: Str,
    pub width_pixels: u32,
    pub height_pixels: u32,
}

impl VisualComparison {
    /// Whether both a before and an after frame are present for side-by-side comparison.
    #[must_use]
    pub const fn is_side_by_side(&self) -> bool {
        self.before_blob.is_some()
    }

    /// Compact resolution caption (`"1024x512"`), or empty when dimensions were not recorded.
    #[must_use]
    pub fn dimensions_label(&self) -> Str {
        if self.width_pixels > 0 && self.height_pixels > 0 {
            text!("{}x{}", self.width_pixels, self.height_pixels)
        } else {
            Str::empty()
        }
    }
}

/// Deterministic pass/warn/regression status computed for one [`ReviewMetric`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Plain, Evolve)]
#[kind(name = "bloomery.review.metric_status")]
pub enum MetricStatus {
    Pass,
    #[default]
    Neutral,
    Warn,
    Regressed,
}

impl MetricStatus {
    /// Compact label surfaced alongside a metric pill.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Pass => "Pass",
            Self::Neutral => "Steady",
            Self::Warn => "Warn",
            Self::Regressed => "Regressed",
        }
    }

    /// Returns the more severe of two metric statuses (`Regressed > Warn > Neutral > Pass`).
    #[must_use]
    pub const fn worst(self, other: Self) -> Self {
        match (self, other) {
            (Self::Regressed, _) | (_, Self::Regressed) => Self::Regressed,
            (Self::Warn, _) | (_, Self::Warn) => Self::Warn,
            (Self::Neutral, _) | (_, Self::Neutral) => Self::Neutral,
            (Self::Pass, Self::Pass) => Self::Pass,
        }
    }
}

/// One quantitative before/after or standalone metric checked against an optional budget bound.
#[derive(Debug, Clone, PartialEq, Plain, Evolve)]
#[kind(name = "bloomery.review.metric")]
pub struct ReviewMetric {
    pub name: Str,
    pub unit: Str,
    pub before: Option<f64>,
    pub after: f64,
    pub higher_is_better: bool,
    pub budget_limit: Option<f64>,
}

impl ReviewMetric {
    /// Raw signed delta (`after - before`) when a baseline value is present.
    #[must_use]
    pub fn delta(&self) -> Option<f64> {
        self.before.map(|before| self.after - before)
    }

    /// Relative percentage delta (`((after - before) / |before|) * 100`) when baseline is non-zero.
    #[must_use]
    pub fn delta_percent(&self) -> Option<f64> {
        let before = self.before?;
        if !before.is_finite() || !self.after.is_finite() || before.abs() <= METRIC_CHANGE_EPSILON {
            return None;
        }
        Some(((self.after - before) / before.abs()) * 100.0)
    }

    /// Whether `after` breaches `budget_limit` (below floor when `higher_is_better`, above ceiling otherwise).
    #[must_use]
    pub fn is_over_budget(&self) -> bool {
        let Some(limit) = self.budget_limit else {
            return false;
        };
        if !self.after.is_finite() || !limit.is_finite() {
            return true;
        }
        if self.higher_is_better {
            self.after < limit - METRIC_CHANGE_EPSILON
        } else {
            self.after > limit + METRIC_CHANGE_EPSILON
        }
    }

    /// Classifies this metric as `Pass`, `Neutral`, `Warn`, or `Regressed` from direction and budget bounds.
    #[must_use]
    pub fn status(&self) -> MetricStatus {
        if !self.after.is_finite() || self.is_over_budget() {
            return MetricStatus::Regressed;
        }

        if let Some(before) = self.before {
            if !before.is_finite() {
                return MetricStatus::Regressed;
            }
            let diff = self.after - before;
            if diff.abs() <= METRIC_CHANGE_EPSILON {
                return if self.budget_limit.is_some() {
                    MetricStatus::Pass
                } else {
                    MetricStatus::Neutral
                };
            }
            let improved = if self.higher_is_better {
                diff > 0.0
            } else {
                diff < 0.0
            };
            if improved {
                return MetricStatus::Pass;
            }
            return match self.delta_percent() {
                Some(percent) if percent.abs() <= METRIC_WARN_REGRESSION_PERCENT => MetricStatus::Warn,
                _ => MetricStatus::Regressed,
            };
        }

        if self.budget_limit.is_some() {
            MetricStatus::Pass
        } else {
            MetricStatus::Neutral
        }
    }

    /// Concise value and delta text (for example `"0.92 -> 0.78 ms (-15.2%)"` or `"-14.2 LUFS"`).
    #[must_use]
    pub fn format_value_and_delta(&self) -> Str {
        let after_text = format_metric_number(self.after);
        let unit_suffix = if self.unit.as_str().trim().is_empty() {
            Str::empty()
        } else {
            text!(" {}", self.unit.as_str().trim())
        };
        let budget_suffix = if self.is_over_budget() {
            self.budget_limit.map_or_else(Str::empty, |limit| text!(" · over {}", format_metric_number(limit)))
        } else {
            Str::empty()
        };

        self.before.map_or_else(
            || text!("{after_text}{unit_suffix}{budget_suffix}"),
            |before| {
                let before_text = format_metric_number(before);
                let percent_suffix = self.delta_percent().map_or_else(Str::empty, |percent| {
                    let sign = if percent > 0.0 {
                        "+"
                    } else {
                        ""
                    };
                    text!(" ({sign}{}%)", format_metric_number(percent))
                });
                text!("{before_text} -> {after_text}{unit_suffix}{percent_suffix}{budget_suffix}")
            },
        )
    }
}

/// Summary verdict emitted by a critic or blind panelist group.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Plain, Evolve)]
#[kind(name = "bloomery.review.critique_verdict")]
pub enum CritiqueVerdict {
    Approve,
    #[default]
    NeedsWork,
    Block,
    Analysis,
}

impl CritiqueVerdict {
    /// Human-readable pill label for this critique verdict.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Approve => "Approve",
            Self::NeedsWork => "Needs Work",
            Self::Block => "Block",
            Self::Analysis => "Analysis",
        }
    }

    /// Returns the stricter of two critique verdicts (`Block > NeedsWork > Analysis > Approve`).
    #[must_use]
    pub const fn worst(self, other: Self) -> Self {
        match (self, other) {
            (Self::Block, _) | (_, Self::Block) => Self::Block,
            (Self::NeedsWork, _) | (_, Self::NeedsWork) => Self::NeedsWork,
            (Self::Analysis, _) | (_, Self::Analysis) => Self::Analysis,
            (Self::Approve, Self::Approve) => Self::Approve,
        }
    }
}

/// Structured critic entry rendered inside a [`DomainReviewCard`], constructible directly from [`CritiqueCard`].
#[derive(Debug, Clone, PartialEq, Eq, Plain, Evolve)]
#[kind(name = "bloomery.review.critique")]
pub struct ReviewCritique {
    pub card_id: Str,
    pub reviewer_role: Str,
    pub verdict: CritiqueVerdict,
    pub score_percent: Option<u8>,
    pub summary: Str,
    pub findings: Vec<Str>,
}

impl From<&CritiqueCard> for ReviewCritique {
    fn from(card: &CritiqueCard) -> Self {
        Self {
            card_id: card.id.clone(),
            reviewer_role: card.title.clone(),
            verdict: CritiqueVerdict::NeedsWork,
            score_percent: None,
            summary: card.calibration_anchor.clone(),
            findings: card.checklist.clone(),
        }
    }
}

impl ReviewCritique {
    /// Builds a [`ReviewCritique`] from a Swarm [`CritiqueCard`] and its aggregated [`PanelVerdict`].
    #[must_use]
    pub fn from_panel_verdict(card: &CritiqueCard, panel: &PanelVerdict) -> Self {
        let verdict = match panel.kind {
            VerdictKind::Pass => CritiqueVerdict::Approve,
            VerdictKind::Rework => CritiqueVerdict::Block,
            VerdictKind::TasteFork => CritiqueVerdict::NeedsWork,
            VerdictKind::Analysis => CritiqueVerdict::Analysis,
        };
        let total_votes = panel.pass_votes.saturating_add(panel.rework_votes).saturating_add(panel.taste_fork_votes);
        let score_percent = panel
            .pass_votes
            .saturating_mul(100)
            .checked_div(total_votes)
            .and_then(|pct| u8::try_from(pct.min(100)).ok());
        let summary = match panel.kind {
            VerdictKind::Pass => text!("Panel passed ({}/{} pass votes)", panel.pass_votes, total_votes.max(1)),
            VerdictKind::Rework => {
                text!("Panel requested rework ({} pass / {} rework)", panel.pass_votes, panel.rework_votes)
            }
            VerdictKind::TasteFork => text!(
                "Panel taste fork ({} pass / {} rework / {} split)",
                panel.pass_votes,
                panel.rework_votes,
                panel.taste_fork_votes
            ),
            VerdictKind::Analysis => text!("Diagnostic panel analysis ({} findings)", panel.must_fix.len()),
        };
        let mut findings = format_must_fix_findings(&panel.must_fix);
        for keep in &panel.do_not_regress {
            if !keep.as_str().trim().is_empty() {
                findings.push(text!("Keep: {}", keep.as_str().trim()));
            }
        }
        Self { card_id: card.id.clone(), reviewer_role: card.title.clone(), verdict, score_percent, summary, findings }
    }

    /// Builds a [`ReviewCritique`] from a Swarm [`CritiqueCard`] and one individual [`Verdict`].
    #[must_use]
    pub fn from_verdict(card: &CritiqueCard, single: &Verdict) -> Self {
        let verdict = match single.kind {
            VerdictKind::Pass => CritiqueVerdict::Approve,
            VerdictKind::Rework => CritiqueVerdict::Block,
            VerdictKind::TasteFork => CritiqueVerdict::NeedsWork,
            VerdictKind::Analysis => CritiqueVerdict::Analysis,
        };
        let score_percent = match single.kind {
            VerdictKind::Pass => Some(100),
            VerdictKind::Rework => Some(0),
            VerdictKind::TasteFork => Some(50),
            VerdictKind::Analysis => None,
        };
        let mut findings = format_must_fix_findings(&single.must_fix);
        for keep in &single.do_not_regress {
            if !keep.as_str().trim().is_empty() {
                findings.push(text!("Keep: {}", keep.as_str().trim()));
            }
        }
        let summary = if single.summary.as_str().trim().is_empty() {
            card.calibration_anchor.clone()
        } else {
            single.summary.clone()
        };
        Self { card_id: card.id.clone(), reviewer_role: card.title.clone(), verdict, score_percent, summary, findings }
    }
}

/// Optional A/B audio comparison referenced by content-addressed `Journal` [`Blob`]s.
#[derive(Debug, Clone, PartialEq, Eq, Plain, Evolve)]
#[kind(name = "bloomery.review.audio_comparison")]
pub struct AudioComparison {
    pub label: Str,
    pub before_audio: Option<Ref<Blob>>,
    pub after_audio: Ref<Blob>,
    pub duration_millis: u32,
    pub format: Str,
}

impl AudioComparison {
    /// Formatted duration label (for example `"4.2s"` or `"850ms"`).
    #[must_use]
    pub fn duration_label(&self) -> Str {
        if self.duration_millis == 0 {
            Str::empty()
        } else if self.duration_millis < 1000 {
            text!("{}ms", self.duration_millis)
        } else {
            let tenths = self.duration_millis / 100;
            text!("{}.{}s", tenths / 10, tenths % 10)
        }
    }
}

/// Structured visual, metric, critique, and audio review card attachable to any queued patch.
#[derive(Debug, Clone, PartialEq, Plain, Evolve)]
#[kind(name = "bloomery.review.domain_card")]
pub struct DomainReviewCard {
    pub title: Str,
    pub domain: ReviewDomain,
    pub summary: Str,
    pub comparisons: Vec<VisualComparison>,
    pub metrics: Vec<ReviewMetric>,
    pub critiques: Vec<ReviewCritique>,
    pub audio_ab: Option<AudioComparison>,
}

impl DomainReviewCard {
    /// Whether this card carries one or more visual comparison sheets.
    #[must_use]
    pub fn has_visuals(&self) -> bool {
        !self.comparisons.is_empty()
    }

    /// Whether this card carries quantitative before/after or budgeted metrics.
    #[must_use]
    pub fn has_metrics(&self) -> bool {
        !self.metrics.is_empty()
    }

    /// Whether this card carries critic verdicts.
    #[must_use]
    pub fn has_critiques(&self) -> bool {
        !self.critiques.is_empty()
    }

    /// Whether this card carries an A/B audio comparison strip.
    #[must_use]
    pub const fn has_audio(&self) -> bool {
        self.audio_ab.is_some()
    }

    /// Most severe [`MetricStatus`] across all metrics on this card (`Neutral` when empty).
    #[must_use]
    pub fn worst_metric_status(&self) -> MetricStatus {
        let mut iter = self.metrics.iter().map(ReviewMetric::status);
        let Some(first) = iter.next() else {
            return MetricStatus::Neutral;
        };
        iter.fold(first, MetricStatus::worst)
    }

    /// Most severe [`CritiqueVerdict`] across all critiques on this card.
    #[must_use]
    pub fn worst_critique_verdict(&self) -> Option<CritiqueVerdict> {
        self.critiques.iter().map(|critique| critique.verdict).reduce(CritiqueVerdict::worst)
    }

    /// Concise summary caption for Queue cards and card headers.
    #[must_use]
    pub fn badge_text(&self) -> Str {
        let mut parts: Vec<Str> = Vec::new();
        parts.push(Str::from_static(self.domain.label()));
        if !self.comparisons.is_empty() {
            let count = self.comparisons.len();
            let noun = if count == 1 {
                "view"
            } else {
                "views"
            };
            parts.push(text!("{count} {noun}"));
        }
        if !self.metrics.is_empty() {
            let count = self.metrics.len();
            let noun = if count == 1 {
                "metric"
            } else {
                "metrics"
            };
            parts.push(text!("{count} {noun}"));
        }
        if !self.critiques.is_empty() {
            let count = self.critiques.len();
            let noun = if count == 1 {
                "critique"
            } else {
                "critiques"
            };
            parts.push(text!("{count} {noun}"));
        }
        if self.audio_ab.is_some() {
            parts.push(Str::from_static("A/B audio"));
        }
        let mut out = String::new();
        for (index, part) in parts.iter().enumerate() {
            if index > 0 {
                out.push_str(" · ");
            }
            out.push_str(part.as_str());
        }
        Str::from_owned(out)
    }
}

/// Durable journal event recording a [`DomainReviewCard`] attached to a queued patch or branch.
#[derive(Debug, Clone, PartialEq, Plain, Evolve)]
#[kind(name = "bloomery.review.domain_card_attached")]
pub struct DomainReviewAttached {
    pub patch_id: Option<u64>,
    pub branch: Str,
    pub commit: Option<Digest>,
    pub card: DomainReviewCard,
}

/// Audio A/B preview command routed from Desk through [`crate::StageBus`] to `QueueBridge`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.review.audio_command")]
pub enum ReviewAudioCommand {
    Play { patch_id: u64, blob: Ref<Blob> },
    Stop,
}

/// Input payload for one visual comparison supplied to `attach_review_card`.
///
/// Callers may reference pre-staged `Journal` [`Blob`]s (`before_blob` / `after_blob`) or supply raw PNG/JPEG bytes
/// (`before_png` / `after_png`) which `QueueBridge` validates and stages content-addressed into `Journal`.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.review.visual_comparison_input")]
pub struct VisualComparisonInput {
    pub label: Str,
    pub before_blob: Option<Ref<Blob>>,
    pub before_png: Option<Vec<u8>>,
    pub after_blob: Option<Ref<Blob>>,
    pub after_png: Option<Vec<u8>>,
    pub diff_note: Str,
    pub width_pixels: u32,
    pub height_pixels: u32,
}

/// Input payload for an optional A/B audio comparison supplied to `attach_review_card`.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.review.audio_comparison_input")]
pub struct AudioComparisonInput {
    pub label: Str,
    pub before_audio: Option<Ref<Blob>>,
    pub before_audio_bytes: Option<Vec<u8>>,
    pub after_audio: Option<Ref<Blob>>,
    pub after_audio_bytes: Option<Vec<u8>>,
    pub duration_millis: u32,
    pub format: Str,
}

/// Engine tool input served by `QueueBridge` (`attach_review_card`) to attach visual, metric, critique, and audio
/// evidence to a queued patch or branch.
#[derive(Debug, Clone, PartialEq, Plain)]
#[kind(name = "bloomery.review.attach_review_card")]
pub struct AttachReviewCard {
    pub patch_id: Option<u64>,
    pub branch: Str,
    pub commit: Option<Digest>,
    pub title: Str,
    pub domain: ReviewDomain,
    pub summary: Str,
    pub comparisons: Vec<VisualComparisonInput>,
    pub metrics: Vec<ReviewMetric>,
    pub critiques: Vec<ReviewCritique>,
    pub audio_ab: Option<AudioComparisonInput>,
}

/// Tool response returned by `QueueBridge` after staging blobs and persisting [`DomainReviewAttached`].
#[derive(Debug, Clone, PartialEq, Plain)]
#[kind(name = "bloomery.review.card_attached")]
pub struct ReviewCardAttached {
    pub patch_id: Option<u64>,
    pub branch: Str,
    pub card_title: Str,
    pub staged_blobs: u32,
    pub applied_to_queued_patch: bool,
    pub card: DomainReviewCard,
}

impl ToolSpec for AttachReviewCard {
    const NAME: &'static str = "attach_review_card";
    const DOC: &'static str = "Attaches a typed DomainReviewCard (visual contact sheets, quantitative metrics, CritiqueCard verdicts, and optional A/B audio) to a queued patch or branch, storing raw PNG/audio payloads content-addressed in the Journal.";
    type Input = Self;
    type Output = ReviewCardAttached;
}

/// Maximum visual comparisons packed onto one auto-assembled Swarm [`DomainReviewCard`].
const MAX_SWARM_REVIEW_COMPARISONS: usize = 6;

/// Converts a content-addressed `Blob` [`Digest`] into a typed [`Ref<Blob>`] via [`ErasedRef::from_parts`].
#[must_use]
pub fn blob_ref_from_digest(digest: Digest) -> Option<Ref<Blob>> {
    ErasedRef::from_parts(Blob::KEY, KindId::of::<Blob>(), digest).typed::<Blob>()
}

/// Assembles a unified [`DomainReviewCard`] from a folded [`SwarmState`] carrying Before/After (or Locked Reference
/// vs. Candidate) visual comparison sheets, Oracle numeric metric deltas, and blind panel [`CritiqueCard`] verdicts.
///
/// Returns `None` when the run has neither visual artifacts, quantitative metrics, nor recorded gate verdicts.
#[must_use]
pub fn build_swarm_visual_review_card(
    state: &SwarmState,
    title_override: Option<&Str>,
    stage_filter: Option<&StageId>,
    fork: Option<&SwarmTasteForkRaised>,
) -> Option<DomainReviewCard> {
    let oracles = collect_graph_oracles(&state.graph);
    let bounds = collect_oracle_thresholds(&oracles);

    let scoped_rounds: Vec<&VisualRound> = state
        .visual_rounds
        .iter()
        .filter(|round| stage_filter.is_none_or(|stage_id| &round.stage_id == stage_id))
        .collect();
    let visual_rounds: Vec<&VisualRound> = if scoped_rounds.iter().any(|round| !round.artifact_digests.is_empty()) {
        scoped_rounds.iter().copied().filter(|round| !round.artifact_digests.is_empty()).collect()
    } else {
        state.visual_rounds.iter().filter(|round| !round.artifact_digests.is_empty()).collect()
    };

    let comparisons = build_swarm_comparisons(&oracles, &visual_rounds, fork);
    let metric_rounds: Vec<&VisualRound> = if scoped_rounds.iter().any(|round| !round.metrics.is_empty()) {
        scoped_rounds.into_iter().filter(|round| !round.metrics.is_empty()).collect()
    } else {
        state.visual_rounds.iter().filter(|round| !round.metrics.is_empty()).collect()
    };
    let metrics = build_swarm_metrics(&metric_rounds, &bounds);
    let critiques = build_swarm_critiques(state, stage_filter);

    if comparisons.is_empty() && metrics.is_empty() && critiques.is_empty() {
        return None;
    }

    let domain = infer_swarm_review_domain(state, &comparisons, &metrics, &critiques);
    let default_suffix = if comparisons.is_empty() {
        "Critique Review"
    } else {
        "Visual Review"
    };
    let title = title_override
        .filter(|text| !text.as_str().trim().is_empty())
        .cloned()
        .unwrap_or_else(|| text!("{} {default_suffix}", state.graph.blueprint_name.as_str()));
    let summary = fork.map_or_else(
        || {
            if let Some(latest) = visual_rounds.last() {
                if !latest.summary.as_str().trim().is_empty() {
                    return latest.summary.clone();
                }
            }
            if state.goal.as_str().trim().is_empty() {
                Str::from_static("Visual gatekeeping review")
            } else {
                state.goal.clone()
            }
        },
        |active_fork| active_fork.prompt.clone(),
    );

    Some(DomainReviewCard { title, domain, summary, comparisons, metrics, critiques, audio_ab: None })
}

fn build_swarm_comparisons(
    oracles: &[aethereal_bloomery_swarm::OracleRef],
    visual_rounds: &[&VisualRound],
    fork: Option<&SwarmTasteForkRaised>,
) -> Vec<VisualComparison> {
    let pinned_refs: Vec<(&Str, Ref<Blob>)> = oracles
        .iter()
        .filter_map(|oracle| {
            let digest = oracle.pinned_digest?;
            let blob = blob_ref_from_digest(digest)?;
            Some((&oracle.label, blob))
        })
        .collect();

    let mut out = Vec::new();
    if let Some(latest) = visual_rounds.last() {
        let previous = visual_rounds.len().checked_sub(2).and_then(|idx| visual_rounds.get(idx).copied());
        for (idx, digest) in latest.artifact_digests.iter().take(MAX_SWARM_REVIEW_COMPARISONS).enumerate() {
            let Some(after_blob) = blob_ref_from_digest(*digest) else {
                continue;
            };
            let view_num = idx + 1;
            if let Some((ref_label, ref_blob)) = pinned_refs.get(idx).or_else(|| pinned_refs.first()) {
                out.push(VisualComparison {
                    label: text!("Reference vs. R{} · View {view_num}", latest.round),
                    before_blob: Some(*ref_blob),
                    after_blob,
                    diff_note: text!("Locked Oracle ({}) vs. candidate R{}", ref_label.as_str(), latest.round),
                    width_pixels: 0,
                    height_pixels: 0,
                });
            } else if let Some(prev) = previous {
                let before_blob = prev
                    .artifact_digests
                    .get(idx)
                    .or_else(|| prev.artifact_digests.first())
                    .and_then(|prev_digest| blob_ref_from_digest(*prev_digest));
                out.push(VisualComparison {
                    label: text!("R{} -> R{} · View {view_num}", prev.round, latest.round),
                    before_blob,
                    after_blob,
                    diff_note: text!("Round {} baseline vs. Round {} candidate", prev.round, latest.round),
                    width_pixels: 0,
                    height_pixels: 0,
                });
            } else {
                out.push(VisualComparison {
                    label: text!("Round {} · View {view_num}", latest.round),
                    before_blob: None,
                    after_blob,
                    diff_note: Str::empty(),
                    width_pixels: 0,
                    height_pixels: 0,
                });
            }
        }
        return out;
    }

    if let Some(active_fork) = fork {
        for (idx, digest) in active_fork.artifact_digests.iter().take(MAX_SWARM_REVIEW_COMPARISONS).enumerate() {
            let Some(after_blob) = blob_ref_from_digest(*digest) else {
                continue;
            };
            let before_blob = pinned_refs.get(idx).or_else(|| pinned_refs.first()).map(|(_, blob)| *blob);
            out.push(VisualComparison {
                label: text!("Candidate Sheet {}", idx + 1),
                before_blob,
                after_blob,
                diff_note: active_fork.prompt.clone(),
                width_pixels: 0,
                height_pixels: 0,
            });
        }
    }
    out
}

fn build_swarm_metrics(metric_rounds: &[&VisualRound], bounds: &[OracleThreshold]) -> Vec<ReviewMetric> {
    let Some(latest) = metric_rounds.last() else {
        return Vec::new();
    };
    let previous = metric_rounds.len().checked_sub(2).and_then(|idx| metric_rounds.get(idx).copied());

    let mut out = Vec::new();
    for readout in &latest.metrics {
        let Some(after) = readout.value_f64() else {
            continue;
        };
        let key = canonical_metric_key(readout.name.as_str());
        let matched_bound = bounds.iter().find(|bound| canonical_metric_key(bound.key.as_str()) == key);
        let before = previous.and_then(|prev| find_metric_value(&prev.metrics, &key));
        let name = matched_bound.map_or_else(|| metric_display_name(&key), |bound| bound.display_name.clone());
        let unit = if readout.unit.as_str().trim().is_empty() {
            matched_bound.map_or_else(Str::empty, |bound| bound.unit.clone())
        } else {
            readout.unit.clone()
        };
        let higher_is_better = matched_bound.map_or(readout.higher_is_better, |bound| bound.higher_is_better);
        let budget_limit = matched_bound.map(OracleThreshold::limit_value);
        out.push(ReviewMetric { name, unit, before, after, higher_is_better, budget_limit });
    }
    out
}

fn find_metric_value(metrics: &[MetricReadout], canonical_key: &str) -> Option<f64> {
    metrics
        .iter()
        .find(|item| canonical_metric_key(item.name.as_str()) == canonical_key)
        .and_then(MetricReadout::value_f64)
}

fn build_swarm_critiques(state: &SwarmState, stage_filter: Option<&StageId>) -> Vec<ReviewCritique> {
    let mut critiques = Vec::new();
    for node in &state.graph.nodes {
        let NodeKind::ExpertGate { card, .. } = &node.kind else {
            continue;
        };
        if let Some(filter_stage) = stage_filter {
            let same_stage = &node.stage_id == filter_stage;
            let connected_from_stage = state.graph.edges.iter().any(|edge| {
                edge.to == node.id && state.graph.node(&edge.from).is_some_and(|src| &src.stage_id == filter_stage)
            });
            if !same_stage && !connected_from_stage {
                continue;
            }
        }
        if let Some(latest_verdict) = state.gate_verdicts.get(&node.id).and_then(|history| history.last()) {
            critiques.push(ReviewCritique::from_panel_verdict(card, latest_verdict));
        }
    }
    critiques
}

fn infer_swarm_review_domain(
    state: &SwarmState,
    comparisons: &[VisualComparison],
    metrics: &[ReviewMetric],
    critiques: &[ReviewCritique],
) -> ReviewDomain {
    if !comparisons.is_empty() {
        return ReviewDomain::Visual;
    }
    let bp = state.graph.blueprint_name.as_str().to_ascii_lowercase();
    if bp.contains("atelier") {
        return ReviewDomain::Visual;
    }
    if bp.contains("crystallize") || !metrics.is_empty() {
        return ReviewDomain::Performance;
    }
    if let Some(first) = critiques.first() {
        if let Some(card) = state.graph.nodes.iter().find_map(|node| match &node.kind {
            NodeKind::ExpertGate { card, .. } if card.id == first.card_id => Some(card),
            _ => None,
        }) {
            return ReviewDomain::infer_from_critique_card(card);
        }
    }
    ReviewDomain::General
}

fn format_must_fix_findings(items: &[MustFixItem]) -> Vec<Str> {
    items
        .iter()
        .map(|item| {
            let loc = item.location.as_str().trim();
            let defect = item.observable_defect.as_str().trim();
            let fix = item.concrete_fix_target.as_str().trim();
            if loc.is_empty() {
                if fix.is_empty() {
                    Str::copy_str(defect)
                } else {
                    text!("{defect} -> {fix}")
                }
            } else if fix.is_empty() {
                text!("[{loc}] {defect}")
            } else {
                text!("[{loc}] {defect} -> {fix}")
            }
        })
        .collect()
}

fn format_metric_number(value: f64) -> Str {
    if !value.is_finite() {
        return Str::from_static("NaN");
    }
    let rounded = value.round();
    if (value - rounded).abs() <= 1e-6 && value.abs() < 1e15 {
        return text!("{rounded:.0}");
    }
    let two_dp = format!("{value:.2}");
    let trimmed = two_dp.trim_end_matches('0').trim_end_matches('.');
    Str::copy_str(trimmed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use aethereal_bloomery_journal::Batch;
    use aethereal_bloomery_swarm::{QuorumRule, aggregate_panel_verdicts, portrait_autopsy_panel};

    #[test]
    fn review_metric_classifies_lower_is_better_and_budget_breach() {
        let improved = ReviewMetric {
            name: Str::from_static("Frame Time"),
            unit: Str::from_static("ms"),
            before: Some(0.92),
            after: 0.78,
            higher_is_better: false,
            budget_limit: Some(1.2),
        };
        assert_eq!(improved.status(), MetricStatus::Pass);
        assert!(!improved.is_over_budget());
        assert!(improved.format_value_and_delta().as_str().contains("0.92 -> 0.78 ms"));
        assert!(improved.format_value_and_delta().as_str().contains("-15.22%"));

        let small_warn = ReviewMetric {
            name: Str::from_static("VRAM"),
            unit: Str::from_static("MB"),
            before: Some(40.0),
            after: 41.5,
            higher_is_better: false,
            budget_limit: Some(64.0),
        };
        assert_eq!(small_warn.status(), MetricStatus::Warn);

        let large_regression = ReviewMetric {
            name: Str::from_static("VRAM"),
            unit: Str::from_static("MB"),
            before: Some(40.0),
            after: 48.0,
            higher_is_better: false,
            budget_limit: Some(64.0),
        };
        assert_eq!(large_regression.status(), MetricStatus::Regressed);

        let over_budget_despite_improvement = ReviewMetric {
            name: Str::from_static("Frame Time"),
            unit: Str::from_static("ms"),
            before: Some(2.4),
            after: 1.8,
            higher_is_better: false,
            budget_limit: Some(1.5),
        };
        assert!(over_budget_despite_improvement.is_over_budget());
        assert_eq!(over_budget_despite_improvement.status(), MetricStatus::Regressed);
    }

    #[test]
    fn review_metric_classifies_higher_is_better_and_floor_budget() {
        let improved_fps = ReviewMetric {
            name: Str::from_static("Throughput"),
            unit: Str::from_static("fps"),
            before: Some(90.0),
            after: 120.0,
            higher_is_better: true,
            budget_limit: Some(60.0),
        };
        assert_eq!(improved_fps.status(), MetricStatus::Pass);

        let dropped_below_floor = ReviewMetric {
            name: Str::from_static("Throughput"),
            unit: Str::from_static("fps"),
            before: Some(58.0),
            after: 59.0,
            higher_is_better: true,
            budget_limit: Some(60.0),
        };
        assert!(dropped_below_floor.is_over_budget());
        assert_eq!(dropped_below_floor.status(), MetricStatus::Regressed);

        let standalone_pass = ReviewMetric {
            name: Str::from_static("Loudness"),
            unit: Str::from_static("LUFS"),
            before: None,
            after: -14.2,
            higher_is_better: true,
            budget_limit: Some(-16.0),
        };
        assert_eq!(standalone_pass.status(), MetricStatus::Pass);
        assert_eq!(standalone_pass.format_value_and_delta().as_str(), "-14.2 LUFS");
    }

    #[test]
    fn critique_card_converts_to_review_critique_with_panel_verdict_parity() {
        let card = portrait_autopsy_panel();
        let baseline = ReviewCritique::from(&card);
        assert_eq!(baseline.card_id, card.id);
        assert_eq!(baseline.reviewer_role, card.title);
        assert_eq!(baseline.findings, card.checklist);
        assert_eq!(ReviewDomain::infer_from_critique_card(&card), ReviewDomain::Visual);

        let verdicts = vec![
            Verdict {
                judge_id: Str::from_static("panel-a"),
                kind: VerdictKind::Rework,
                summary: Str::from_static("Chin shadow flat on 3/4 view"),
                must_fix: vec![MustFixItem {
                    location: Str::from_static("view:three-quarter"),
                    observable_defect: Str::from_static("Chin cast shadow too faint"),
                    concrete_fix_target: Str::from_static("Deepen ambient occlusion under jawline by 15%"),
                }],
                do_not_regress: vec![Str::from_static("Eye binocular convergence")],
            },
            Verdict {
                judge_id: Str::from_static("panel-b"),
                kind: VerdictKind::Pass,
                summary: Str::from_static("Proportions read cleanly"),
                must_fix: Vec::new(),
                do_not_regress: vec![Str::from_static("Eye binocular convergence")],
            },
        ];
        let aggregated = aggregate_panel_verdicts(QuorumRule::UnanimousPassOrOverlapRework, &verdicts);
        let converted = ReviewCritique::from_panel_verdict(&card, &aggregated);
        assert_eq!(converted.card_id.as_str(), "portrait-autopsy");
        assert_eq!(converted.reviewer_role.as_str(), "Portrait Autopsy Panel");
        assert_eq!(converted.verdict, CritiqueVerdict::Block);
        assert_eq!(converted.score_percent, Some(50));
        assert!(converted.findings.iter().any(|item| item.as_str().contains("[view:three-quarter]")));
        assert!(converted.findings.iter().any(|item| item.as_str().contains("Keep: Eye binocular convergence")));
    }

    #[test]
    fn domain_review_card_badge_summarizes_attached_evidence() {
        let mut batch = Batch::new();
        let after_blob = batch.stage(&Blob(vec![1, 2, 3])).expect("stage blob");
        let audio_blob = batch.stage(&Blob(vec![4, 5, 6])).expect("stage audio");
        let card = DomainReviewCard {
            title: Str::from_static("Character Turntable v3"),
            domain: ReviewDomain::Visual,
            summary: Str::from_static("Updated rim light and shadow planes."),
            comparisons: vec![VisualComparison {
                label: Str::from_static("5-View Sheet"),
                before_blob: None,
                after_blob,
                diff_note: Str::from_static("Crisper jawline shadow"),
                width_pixels: 1280,
                height_pixels: 720,
            }],
            metrics: vec![ReviewMetric {
                name: Str::from_static("Triangles"),
                unit: Str::from_static("k"),
                before: Some(274.0),
                after: 268.0,
                higher_is_better: false,
                budget_limit: Some(300.0),
            }],
            critiques: vec![ReviewCritique::from(&portrait_autopsy_panel())],
            audio_ab: Some(AudioComparison {
                label: Str::from_static("Footstep Foley"),
                before_audio: None,
                after_audio: audio_blob,
                duration_millis: 1400,
                format: Str::from_static("wav"),
            }),
        };
        assert_eq!(card.badge_text().as_str(), "Visual · 1 view · 1 metric · 1 critique · A/B audio");
        assert_eq!(card.worst_metric_status(), MetricStatus::Pass);
        assert_eq!(card.worst_critique_verdict(), Some(CritiqueVerdict::NeedsWork));
    }

    #[test]
    fn analysis_verdict_maps_to_analysis_critique_and_text_only_card_uses_critique_review_title() {
        // Catches diagnostic Analysis verdicts rendering as Needs Work and text-only cards titling as Visual Review.
        use aethereal_bloomery_swarm::{
            NodeId, SwarmEvent, SwarmRunStarted, SwarmState, SwarmVerdictRecorded, advance, council,
        };
        use core::slice;

        let card = portrait_autopsy_panel();
        let single = Verdict {
            judge_id: Str::from_static("lens-1"),
            kind: VerdictKind::Analysis,
            summary: Str::from_static("Identified two architecture seams."),
            must_fix: vec![MustFixItem {
                location: Str::from_static("session/lifecycle"),
                observable_defect: Str::from_static("Stale session handle"),
                concrete_fix_target: Str::from_static("Reap on completion"),
            }],
            do_not_regress: vec![Str::from_static("Keep deterministic replay")],
        };
        let panel = aggregate_panel_verdicts(QuorumRule::DiagnosticAnalysisOnly, slice::from_ref(&single));

        let from_panel = ReviewCritique::from_panel_verdict(&card, &panel);
        assert_eq!(from_panel.verdict, CritiqueVerdict::Analysis);
        assert_eq!(from_panel.verdict.label(), "Analysis");
        assert_eq!(from_panel.score_percent, None);

        let from_single = ReviewCritique::from_verdict(&card, &single);
        assert_eq!(from_single.verdict, CritiqueVerdict::Analysis);
        assert_eq!(from_single.score_percent, None);
        assert_eq!(CritiqueVerdict::Analysis.worst(CritiqueVerdict::Approve), CritiqueVerdict::Analysis);
        assert_eq!(CritiqueVerdict::Analysis.worst(CritiqueVerdict::NeedsWork), CritiqueVerdict::NeedsWork);

        let graph = council(Vec::new());
        let mut state = SwarmState::new(graph.clone());
        let _ = advance(
            &mut state,
            &SwarmEvent::RunStarted(SwarmRunStarted {
                run_id: aethereal_bloomery_journal::SwarmRunId::new(1),
                stage: aethereal_bloomery_journal::StageId::Void,
                goal: text!("Audit"),
                graph,
            }),
        );
        let _ = advance(
            &mut state,
            &SwarmEvent::VerdictRecorded(SwarmVerdictRecorded {
                run_id: aethereal_bloomery_journal::SwarmRunId::new(1),
                gate_id: NodeId::from_static("read-only-lenses"),
                verdict: panel,
            }),
        );
        let built = build_swarm_visual_review_card(&state, None, None, None).expect("critique card");
        assert!(!built.has_visuals());
        assert_eq!(built.title.as_str(), "Council Critique Review");
        assert_eq!(built.critiques[0].verdict, CritiqueVerdict::Analysis);
    }
}
