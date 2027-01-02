//! Review queue command executor re-exports and host integration tests.
//!
//! Durable review state (queued/closed patches, merge checks, review cards, attention verdicts, steering cadence,
//! and project roster) is folded exclusively by [`ReviewView`](aethereal_bloomery_views::ReviewView) inside
//! `Reactors`. Live commands (`TogglePreviewPatch`, `CompletePatch`, `DiscardPatch`, `LoadPatchFileDiff`,
//! `SetSteeringCadence`, `RecordAttentionVerdict`, `SetProjectRoster`, `StageAgentAction`,
//! `RegisterVerifiedPatch`, and the `attach_review_card` tool) are executed directly by [`ReviewQueue`] in
//! `aethereal_bloomery_stage::queue` with zero `Journal::Listen` shadow scanning.

#[cfg(test)]
mod review_tests;
#[cfg(test)]
mod tests;

pub use aethereal_bloomery_build::AttentionVerdictRecorded;
pub use aethereal_bloomery_stage::{
    ReviewAction, ReviewActivitySnapshot, ReviewQueue, ReviewQueueConfig, resolve_stage_pin_layer, truncate_utf8,
};
