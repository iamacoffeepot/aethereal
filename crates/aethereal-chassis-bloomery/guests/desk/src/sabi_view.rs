//! Compact Sabi Cost & Attention card summary helpers and Settings Steering Cadence actions for [`Desk`].
//!
//! Full interactive Sabi Cost proofs, Attention findings, and `Helpful` / `Noise` verdicts live inside the deployed
//! typed `PatchStage` (`aethereal-bloomery-patch`, Bloomery ADR-0006 §2.3).

use crate::Desk;
use aethereal_actor::{Fault, Turn};
use aethereal_bloomery_stage::{AttentionSummary, CostSummary, ReviewAction, SteeringCadence, TrajectoryPhase};
use aethereal_data::{Str, text};

impl Desk {
    #[must_use]
    pub fn is_cadence_per_edit(&self) -> bool {
        self.drawer_cache.review.steering_cadence == SteeringCadence::PerEdit
    }

    #[must_use]
    pub fn is_cadence_per_compile(&self) -> bool {
        self.drawer_cache.review.steering_cadence == SteeringCadence::PerCompile
    }

    #[must_use]
    pub fn is_cadence_pre_pr(&self) -> bool {
        self.drawer_cache.review.steering_cadence == SteeringCadence::PrePr
    }

    pub fn apply_steering_cadence(&mut self, cadence: SteeringCadence, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.drawer_cache.review.steering_cadence = cadence;
        self.send_review_action(&ReviewAction::SetSteeringCadence(cadence), turn)
    }
}

/// Compact `N override` / `N overrides` label reused on Inbox patch cards.
#[must_use]
pub fn override_count_label(count: u32) -> Str {
    if count == 1 {
        Str::from_static("1 override")
    } else {
        text!("{count} overrides")
    }
}

/// Compact inline Sabi verification summary string rendered on Inbox patch cards.
#[must_use]
pub fn queue_patch_sabi_meta(cost: &CostSummary, attention: &AttentionSummary) -> Str {
    let has_cost = cost.is_present();
    let has_attention = attention.has_findings() || attention.phase != TrajectoryPhase::Quiet;

    if attention.has_overrides() {
        if has_cost {
            return cost.badge_text();
        }
        return Str::empty();
    }

    if has_cost && has_attention {
        return text!("{} · {}", cost.badge_text().as_str(), attention.badge_text().as_str());
    }

    if has_cost {
        return cost.badge_text();
    }

    if has_attention {
        return attention.badge_text();
    }

    Str::empty()
}
