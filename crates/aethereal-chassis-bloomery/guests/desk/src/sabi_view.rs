//! Sabi Cost & Attention Review bar projections, expandable ledger/audit row builders, Workspace Preferences
//! steering cadence toggles, and human Review verdict feedback actions for [`Desk`].

use crate::Desk;
use crate::items::{ReviewAttentionRow, ReviewCostRow};
use aethereal_actor::{Fault, Turn};
use aethereal_bloomery_desk_ui::styles::SabiTone;
use aethereal_bloomery_stage::{
    AttentionFrameRole, AttentionItem, AttentionResolution, AttentionSummary, AttentionVerdict, CostProofTier,
    CostSummary, StageBusCommand, SteeringCadence, TrajectoryPhase,
};
use aethereal_data::{Str, text};

impl Desk {
    #[must_use]
    pub fn review_cost_badge_text(&self) -> Str {
        self.open_review_patch().map_or_else(|| Str::from_static("Cost · pending"), |patch| patch.cost.badge_text())
    }

    #[must_use]
    pub fn review_cost_tone(&self) -> SabiTone {
        let Some(patch) = self.open_review_patch() else {
            return SabiTone::Muted;
        };
        cost_summary_tone(&patch.cost)
    }

    #[must_use]
    pub fn review_attention_badge_text(&self) -> Str {
        let Some(patch) = self.open_review_patch() else {
            return Str::from_static("Attention · idle");
        };
        if patch.attention.has_overrides() {
            let count = patch.attention.items.len();
            return text!("Attention · {count}");
        }
        patch.attention.badge_text()
    }

    #[must_use]
    pub fn review_cost_header_title(&self) -> Str {
        let count = self.open_review_patch().map_or(0, |patch| patch.cost.entries.len());
        if count == 0 {
            Str::from_static("SABI COST LEDGER")
        } else if count == 1 {
            Str::from_static("SABI COST LEDGER · 1 function")
        } else {
            text!("SABI COST LEDGER · {count} functions")
        }
    }

    #[must_use]
    pub fn review_attention_header_title(&self) -> Str {
        let count = self.open_review_patch().map_or(0, |patch| patch.attention.items.len());
        if count == 0 {
            Str::from_static("SABI ATTENTION AUDIT")
        } else if count == 1 {
            Str::from_static("SABI ATTENTION AUDIT · 1 item")
        } else {
            text!("SABI ATTENTION AUDIT · {count} items")
        }
    }

    #[must_use]
    pub fn review_attention_tone(&self) -> SabiTone {
        let Some(patch) = self.open_review_patch() else {
            return SabiTone::Muted;
        };
        attention_summary_tone(&patch.attention)
    }

    #[must_use]
    pub fn review_has_overrides(&self) -> bool {
        self.open_review_patch().is_some_and(|patch| patch.attention.has_overrides())
    }

    #[must_use]
    pub fn review_override_badge_text(&self) -> Str {
        let count = self.open_review_patch().map_or(0, |patch| patch.attention.discharged_count);
        override_count_label(count)
    }

    #[must_use]
    pub fn review_phase_visible(&self) -> bool {
        self.open_review_patch().is_some_and(|patch| patch.attention.phase != TrajectoryPhase::Quiet)
    }

    #[must_use]
    pub fn review_phase_label(&self) -> &'static str {
        self.open_review_patch().map_or("Quiet", |patch| patch.attention.phase.label())
    }

    #[must_use]
    pub fn review_phase_tone(&self) -> SabiTone {
        let phase = self.open_review_patch().map_or(TrajectoryPhase::Quiet, |patch| patch.attention.phase);
        trajectory_phase_tone(phase)
    }

    #[must_use]
    pub fn review_cadence_label(&self) -> Str {
        text!("Steer: {}", self.stage_hub.steering_cadence.label())
    }

    #[must_use]
    pub fn is_review_cost_open(&self) -> bool {
        self.review_sabi_panel.is_cost()
    }

    #[must_use]
    pub fn is_review_attention_open(&self) -> bool {
        self.review_sabi_panel.is_attention()
    }

    #[must_use]
    pub fn review_cost_has_rows(&self) -> bool {
        self.open_review_patch().is_some_and(|patch| !patch.cost.entries.is_empty())
    }

    #[must_use]
    pub fn review_cost_rows(&self) -> Vec<ReviewCostRow> {
        let Some(patch) = self.open_review_patch() else {
            return Vec::new();
        };

        patch
            .cost
            .entries
            .iter()
            .enumerate()
            .map(|(index, entry)| {
                let bounds = text!(
                    "time {} · space {} · allocs {}",
                    entry.time_bound.as_str(),
                    entry.space_bound.as_str(),
                    entry.allocs_bound.as_str(),
                );
                let tone = cost_entry_tone(entry.proof_tier, entry.super_linear);
                let has_cert = !entry.certificate_prefix.is_empty();
                let cert_prefix = if has_cert {
                    text!("cert {}", entry.certificate_prefix.as_str())
                } else {
                    Str::empty()
                };
                ReviewCostRow {
                    id: index as u64,
                    fn_id: entry.fn_id.clone(),
                    bounds,
                    tier_label: Str::from_static(entry.proof_tier.label()),
                    cert_prefix,
                    has_cert,
                    tone,
                }
            })
            .collect()
    }

    #[must_use]
    pub fn review_attention_has_rows(&self) -> bool {
        self.open_review_patch().is_some_and(|patch| patch.attention.has_findings())
    }

    #[must_use]
    pub fn review_attention_rows(&self) -> Vec<ReviewAttentionRow> {
        let Some(patch) = self.open_review_patch() else {
            return Vec::new();
        };

        patch.attention.items.iter().enumerate().map(|(index, item)| build_attention_row(index as u64, item)).collect()
    }

    #[must_use]
    pub fn is_cadence_per_edit(&self) -> bool {
        self.stage_hub.steering_cadence == SteeringCadence::PerEdit
    }

    #[must_use]
    pub fn is_cadence_per_compile(&self) -> bool {
        self.stage_hub.steering_cadence == SteeringCadence::PerCompile
    }

    #[must_use]
    pub fn is_cadence_pre_pr(&self) -> bool {
        self.stage_hub.steering_cadence == SteeringCadence::PrePr
    }

    #[must_use]
    pub fn steering_cadence_hint(&self) -> &'static str {
        match self.stage_hub.steering_cadence {
            SteeringCadence::PerEdit => "Steers after individual file edits.",
            SteeringCadence::PerCompile => "Steers at compile & patch submit checkpoints.",
            SteeringCadence::PrePr => "Checks only before review / merge.",
        }
    }

    pub fn apply_steering_cadence(&mut self, cadence: SteeringCadence, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.stage_hub.steering_cadence = cadence;
        Self::send_stage_command(&StageBusCommand::SetSteeringCadence(cadence), turn)
    }

    pub fn record_review_verdict(
        &mut self,
        index: u64,
        verdict: AttentionVerdict,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(patch_id) = self.open_review.patch_id() else {
            return Ok(());
        };
        let Ok(slot) = usize::try_from(index) else {
            return Ok(());
        };

        let Some(patch) = self.stage_hub.patches.iter_mut().find(|item| item.id == patch_id) else {
            return Ok(());
        };
        let Some(item) = patch.attention.items.get_mut(slot) else {
            return Ok(());
        };

        item.verdict = verdict;
        let frame_id = item.frame_id.clone();
        let fingerprint = item.fingerprint.clone();
        let command = StageBusCommand::RecordAttentionVerdict { patch_id, frame_id, fingerprint, verdict };
        Self::send_stage_command(&command, turn)
    }
}

/// Compact `N override` / `N overrides` label reused across Queue patch cards and the Review header.
#[must_use]
pub fn override_count_label(count: u32) -> Str {
    if count == 1 {
        Str::from_static("1 override")
    } else {
        text!("{count} overrides")
    }
}

/// Compact inline Sabi verification summary string rendered on Queue drawer patch cards.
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

fn build_attention_row(id: u64, item: &AttentionItem) -> ReviewAttentionRow {
    let is_defect = item.role == AttentionFrameRole::Defect;
    let role_tone = if is_defect {
        SabiTone::Danger
    } else {
        SabiTone::Warn
    };
    let (resolution_label, resolution_tone, override_reason) = match &item.resolution {
        AttentionResolution::Open => (Str::from_static("Open"), role_tone, Str::empty()),
        AttentionResolution::Addressed => (Str::from_static("Addressed"), SabiTone::Clean, Str::empty()),
        AttentionResolution::Discharged { reason } => {
            (Str::from_static("Overridden"), SabiTone::Warn, text!("Agent override: {}", reason.as_str()))
        }
    };

    let detail_trail = format_attention_detail(&item.why_trail, &item.budget_note);
    let score_label = text!("obj {} · taste {}", item.objective_score, item.taste_score);
    let has_location = !item.location.is_empty();
    let has_override_reason = !override_reason.is_empty();
    let has_detail_trail = !detail_trail.is_empty();

    ReviewAttentionRow {
        id,
        role_label: Str::from_static(item.role.label()),
        role_tone,
        resolution_label,
        resolution_tone,
        location: item.location.clone(),
        has_location,
        score_label,
        summary: item.summary.clone(),
        override_reason,
        has_override_reason,
        detail_trail,
        has_detail_trail,
        verdict_helpful: item.verdict == AttentionVerdict::RealCatch,
        verdict_noise: item.verdict == AttentionVerdict::Noise,
        verdict_taste: item.verdict == AttentionVerdict::TasteOnly,
    }
}

fn format_attention_detail(why_trail: &Str, budget_note: &Str) -> Str {
    if !why_trail.is_empty() && !budget_note.is_empty() {
        return text!("why: {} · {}", why_trail.as_str(), budget_note.as_str());
    }

    if !why_trail.is_empty() {
        return text!("why: {}", why_trail.as_str());
    }

    if !budget_note.is_empty() {
        return budget_note.clone();
    }

    Str::empty()
}

fn cost_summary_tone(cost: &CostSummary) -> SabiTone {
    if !cost.is_present() {
        return SabiTone::Muted;
    }

    if cost.budget_breaches > 0 {
        return SabiTone::Danger;
    }

    if cost.super_linear_count > 0 || cost.unproved_count > 0 {
        return SabiTone::Warn;
    }

    SabiTone::Clean
}

const fn cost_entry_tone(tier: CostProofTier, super_linear: bool) -> SabiTone {
    if super_linear {
        return SabiTone::Warn;
    }

    match tier {
        CostProofTier::StaticMir | CostProofTier::TraitContract | CostProofTier::TrustedAxiom => SabiTone::Clean,
        CostProofTier::WasmEmpirical => SabiTone::Muted,
        CostProofTier::Unproved => SabiTone::Warn,
    }
}

fn attention_summary_tone(attention: &AttentionSummary) -> SabiTone {
    if attention.open_defects > 0 || attention.balloon_squeeze {
        return SabiTone::Danger;
    }

    if attention.discharged_count > 0 || attention.open_hotspots > 0 {
        return SabiTone::Warn;
    }

    if attention.addressed_count > 0 || attention.phase == TrajectoryPhase::Clean {
        return SabiTone::Clean;
    }

    SabiTone::Muted
}

const fn trajectory_phase_tone(phase: TrajectoryPhase) -> SabiTone {
    match phase {
        TrajectoryPhase::Quiet | TrajectoryPhase::Steady => SabiTone::Muted,
        TrajectoryPhase::Clean | TrajectoryPhase::Converging => SabiTone::Clean,
        TrajectoryPhase::Oscillating => SabiTone::Warn,
        TrajectoryPhase::BalloonSqueeze | TrajectoryPhase::ObjectiveEscalation | TrajectoryPhase::BudgetRegression => {
            SabiTone::Danger
        }
    }
}
