//! Typed Domain Review Card tool specs for Bloomery's Review queue (Bloomery ADR-0006).
//!
//! Pure `#![no_std]` review card vocabulary lives in `aethereal-bloomery-build` and is re-exported here alongside the
//! `attach_review_card` [`ToolSpec`] input and output payloads.

pub use aethereal_bloomery_build::{
    AudioComparison, CritiqueVerdict, DomainReviewAttached, DomainReviewCard, MetricStatus, ReviewCritique,
    ReviewDomain, ReviewMetric, VisualComparison, blob_ref_from_digest,
};
use aethereal_bloomery_journal::{Blob, Ref};
use aethereal_data::{Digest, Plain, Str};
use aethereal_tools::ToolSpec;

/// Input payload for one visual comparison supplied to `attach_review_card`.
///
/// Callers may reference pre-staged `Journal` [`Blob`]s (`before_blob` / `after_blob`) or supply raw PNG/JPEG bytes
/// (`before_png` / `after_png`) which [`crate::ReviewQueue`] validates and stages content-addressed into `Journal`.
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

/// Engine tool input served by [`crate::ReviewQueue`] (`attach_review_card`) to attach visual, metric, critique, and
/// audio evidence to a queued patch or branch.
#[derive(Debug, Clone, PartialEq, Plain, ToolSpec)]
#[kind(name = "bloomery.review.attach_review_card")]
#[tool(
    output = ReviewCardAttached,
    doc = "Attaches a typed DomainReviewCard (visual contact sheets, quantitative metrics, \
           CritiqueCard verdicts, and optional A/B audio) to a queued patch or branch, \
           storing raw PNG/audio payloads content-addressed in the Journal.",
)]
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

/// Tool response returned by [`crate::ReviewQueue`] after staging blobs and persisting [`DomainReviewAttached`].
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
