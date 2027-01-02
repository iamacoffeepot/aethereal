//! Pure `#![no_std]` Domain Review Card, project roster, and patch reference vocabulary shared across
//! `aethereal-bloomery-views`, `aethereal-bloomery-stage`, `Desk`, and host review tooling (Bloomery ADR-0006).

use aethereal_bloomery_journal::{Blob, ErasedRef, ProjectId, Ref};
use aethereal_bloomery_tree::{Commit, Tree};
use aethereal_data::{Digest, KeyName, Kind, KindId, KindName, Migrate, Plain, Str, text};
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

/// Relative regression percentage threshold above which a metric degrades from `Warn` to `Regressed`.
const METRIC_WARN_REGRESSION_PERCENT: f64 = 5.0;

/// Small epsilon below which before/after floating-point metric changes count as unchanged.
const METRIC_CHANGE_EPSILON: f64 = 1e-9;

/// Primary craft domain of a [`DomainReviewCard`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain, Migrate)]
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
}

/// Before/after or standalone visual frame referenced by content-addressed `Journal` PNG/JPEG [`Blob`]s.
#[derive(Debug, Clone, PartialEq, Eq, Plain, Migrate)]
#[kind(name = "bloomery.review.visual_comparison")]
pub struct VisualComparison {
    pub label: Str,
    pub before_blob: Option<Ref<Blob>>,
    pub after_blob: Ref<Blob>,
    pub diff_note: Str,
    pub width_pixels: u32,
    pub height_pixels: u32,
}

/// Deterministic pass/warn/regression status computed for one [`ReviewMetric`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Plain, Migrate)]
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
}

/// One quantitative before/after or standalone metric checked against an optional budget bound.
#[derive(Debug, Clone, PartialEq, Plain, Migrate)]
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

    /// Concise value and delta text (for example `"0.92 -> 0.78 ms (-15.22%)"` or `"-14.2 LUFS"`).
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
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Plain, Migrate)]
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
}

/// Structured critic entry rendered inside a [`DomainReviewCard`].
#[derive(Debug, Clone, PartialEq, Eq, Plain, Migrate)]
#[kind(name = "bloomery.review.critique")]
pub struct ReviewCritique {
    pub card_id: Str,
    pub reviewer_role: Str,
    pub verdict: CritiqueVerdict,
    pub score_percent: Option<u8>,
    pub summary: Str,
    pub findings: Vec<Str>,
}

/// Optional A/B audio comparison referenced by content-addressed `Journal` [`Blob`]s.
#[derive(Debug, Clone, PartialEq, Eq, Plain, Migrate)]
#[kind(name = "bloomery.review.audio_comparison")]
pub struct AudioComparison {
    pub label: Str,
    pub before_audio: Option<Ref<Blob>>,
    pub after_audio: Ref<Blob>,
    pub duration_millis: u32,
    pub format: Str,
}

/// Structured visual, metric, critique, and audio review card attachable to any queued patch.
#[derive(Debug, Clone, PartialEq, Plain, Migrate)]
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
#[derive(Debug, Clone, PartialEq, Plain, Migrate)]
#[kind(name = "bloomery.review.domain_card_attached")]
pub struct DomainReviewAttached {
    pub patch_id: Option<u64>,
    pub branch: Str,
    pub commit: Option<Digest>,
    pub card: DomainReviewCard,
}

/// Converts a content-addressed `Blob` [`Digest`] into a typed [`Ref<Blob>`] via [`ErasedRef::from_parts`].
#[must_use]
pub fn blob_ref_from_digest(digest: Digest) -> Option<Ref<Blob>> {
    ErasedRef::from_parts(Blob::KEY, KindId::of::<Blob>(), digest).typed::<Blob>()
}

/// Where one project stands in the Projects sidebar.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain, Migrate)]
#[kind(name = "bloomery.stage.project_roster_state")]
pub enum ProjectRosterState {
    /// Listed among the active projects, restored and kept up to date at boot.
    Active,
    /// Listed in the collapsible `Archived (N)` section; boot leaves it alone.
    Archived,
    /// Soft-deleted: listed nowhere, recoverable via `/restore-project`; boot leaves it alone.
    Deleted,
}

/// Durable journal event moving a project between `Active`, `Archived`, and `Deleted`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain, Migrate)]
#[kind(name = "bloomery.stage.project_roster_changed")]
pub struct ProjectRosterChanged {
    pub project: ProjectId,
    pub state: ProjectRosterState,
}

/// Exact pre-truncation file and line diff totals for one queued patch.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain, Migrate)]
#[kind(name = "bloomery.stage.patch_diff_stats")]
pub struct PatchDiffStats {
    pub files: u32,
    pub added: u32,
    pub removed: u32,
}

impl PatchDiffStats {
    /// Whether authoritative diff counts were recorded ahead of display truncation.
    #[must_use]
    pub const fn is_populated(self) -> bool {
        self.files > 0 || self.added > 0 || self.removed > 0
    }
}

/// Optional commit reference carried on patch registrations and journaled patches without `Option<T>`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain, Migrate)]
#[kind(name = "bloomery.stage.patch_commit_ref")]
pub enum PatchCommitRef {
    #[default]
    Absent,
    At(Ref<Commit>),
}

impl PatchCommitRef {
    /// Referenced commit when [`Self::At`].
    #[must_use]
    pub const fn commit(self) -> Option<Ref<Commit>> {
        match self {
            Self::Absent => None,
            Self::At(commit) => Some(commit),
        }
    }
}

/// Optional tree reference carried on patch registrations and journaled patches without `Option<T>`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain, Migrate)]
#[kind(name = "bloomery.stage.patch_tree_ref")]
pub enum PatchTreeRef {
    #[default]
    Absent,
    At(Ref<Tree>),
}

impl PatchTreeRef {
    /// Referenced tree when [`Self::At`].
    #[must_use]
    pub const fn tree(self) -> Option<Ref<Tree>> {
        match self {
            Self::Absent => None,
            Self::At(tree) => Some(tree),
        }
    }
}

/// Optional kind override for a patch screen pin.
#[derive(Debug, Clone, Default, PartialEq, Eq, Plain, Migrate)]
#[kind(name = "bloomery.stage.patch_pin_kind")]
pub enum PatchPinKind {
    #[default]
    Auto,
    Kind(KindName),
}

/// Optional board layer override for a journaled patch pin, independent of `aethereal-ui`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain, Migrate)]
#[kind(name = "bloomery.review.patch_deploy_layer")]
pub enum PatchDeployLayer {
    #[default]
    Auto,
    Back,
    Board,
    Top,
}

/// Optional board pin specification stored on a journaled patch without `aethereal-ui` dependency.
#[derive(Debug, Clone, Default, PartialEq, Eq, Plain, Migrate)]
#[kind(name = "bloomery.review.patch_deploy_pin")]
pub enum PatchDeployPin {
    #[default]
    Absent,
    Pin {
        name: KeyName,
        kind: PatchPinKind,
        layer: PatchDeployLayer,
    },
}

fn format_metric_number(value: f64) -> Str {
    if !value.is_finite() {
        return Str::from_static("NaN");
    }
    let two_dp = format!("{value:.2}");
    let trimmed = two_dp.trim_end_matches('0').trim_end_matches('.');
    if trimmed == "-0" {
        return Str::from_static("0");
    }
    Str::copy_str(trimmed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use aethereal_bloomery_journal::Batch;
    use alloc::vec;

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
            critiques: vec![ReviewCritique {
                card_id: Str::from_static("portrait-autopsy"),
                reviewer_role: Str::from_static("Portrait Autopsy Panel"),
                verdict: CritiqueVerdict::NeedsWork,
                score_percent: Some(100),
                summary: Str::from_static("Clean 3-value shadow grouping"),
                findings: vec![Str::from_static("Consistent rim-light falloff")],
            }],
            audio_ab: Some(AudioComparison {
                label: Str::from_static("Footstep Foley"),
                before_audio: None,
                after_audio: audio_blob,
                duration_millis: 1400,
                format: Str::from_static("wav"),
            }),
        };
        assert_eq!(card.badge_text().as_str(), "Visual · 1 view · 1 metric · 1 critique · A/B audio");
    }
}
