//! Pure `#![no_std]` wire contracts for `sabi-cost` proofs, `sabi-attention` steering frames, configurable
//! cadence, and human review verdicts shared between build evaluation, programs, views, and UI.

use aethereal_data::{Migrate, Plain, Str, text};
use alloc::vec::Vec;

/// Configurable steering cadence for `sabi-attention` feedback in Bloomery.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain, Migrate)]
#[kind(name = "bloomery.stage.steering_cadence")]
pub enum SteeringCadence {
    /// Surface lightweight local feedback after individual `edit_file` changes.
    PerEdit,
    /// Gate on compilable semantic checkpoints (`request_build` / `submit_patch`).
    #[default]
    PerCompile,
    /// Run strictly as a pre-merge / `submit_patch` gate.
    PrePr,
}

impl SteeringCadence {
    /// Canonical wire string matching `sabi-attention`'s `.sabi-attention.toml` cadence setting.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::PerEdit => "per-edit",
            Self::PerCompile => "per-compile",
            Self::PrePr => "pre-pr",
        }
    }

    /// Short human-readable label for Workspace Preferences and Review chrome.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::PerEdit => "Per-Edit",
            Self::PerCompile => "Per-Compile",
            Self::PrePr => "Pre-PR",
        }
    }
}

/// Provenance tier of one `sabi-cost` summary entry.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain, Migrate)]
#[kind(name = "bloomery.stage.cost_proof_tier")]
pub enum CostProofTier {
    /// Statically verified from MIR/Cost-CFG with a SHA-256 certificate hash.
    StaticMir,
    /// Declared trait method cost contract.
    TraitContract,
    /// Manually audited trusted axiom.
    TrustedAxiom,
    /// Empirical Wasmtime fuel/heap measurement (non-proof telemetry).
    WasmEmpirical,
    /// Function appeared in `.cost.survey` as `UNPROVED`.
    #[default]
    Unproved,
}

impl CostProofTier {
    /// Compact badge label rendered beside one cost ledger row.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::StaticMir => "MIR Proof",
            Self::TraitContract => "Trait Contract",
            Self::TrustedAxiom => "Trusted Axiom",
            Self::WasmEmpirical => "Wasm Empirical",
            Self::Unproved => "Unproved",
        }
    }
}

/// One function's verified or unproved `sabi-cost` bound attached to a queued patch.
#[derive(Debug, Clone, PartialEq, Eq, Plain, Migrate)]
#[kind(name = "bloomery.stage.cost_entry_summary")]
pub struct CostEntrySummary {
    pub fn_id: Str,
    pub time_bound: Str,
    pub space_bound: Str,
    pub allocs_bound: Str,
    pub proof_tier: CostProofTier,
    pub certificate_prefix: Str,
    pub assumes_open: bool,
    pub super_linear: bool,
}

/// Aggregated `sabi-cost` proof summary attached to one `QueuedPatch`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Plain, Migrate)]
#[kind(name = "bloomery.stage.cost_summary")]
pub struct CostSummary {
    pub entries: Vec<CostEntrySummary>,
    pub proved_closed_count: u32,
    pub super_linear_count: u32,
    pub unproved_count: u32,
    pub budget_breaches: u32,
}

impl CostSummary {
    /// Whether any `sabi-cost` ledger or survey data was produced for this patch.
    #[must_use]
    pub fn is_present(&self) -> bool {
        !self.entries.is_empty() || self.unproved_count > 0 || self.budget_breaches > 0
    }

    /// Compact summary text rendered inside the Review `Cost` pill.
    #[must_use]
    pub fn badge_text(&self) -> Str {
        if !self.is_present() {
            return Str::from_static("Cost · pending");
        }

        if self.budget_breaches > 0 {
            return text!("Cost · {} budget breach", self.budget_breaches);
        }

        if self.super_linear_count > 0 {
            return text!("Cost · {} super-linear", self.super_linear_count);
        }

        text!("Cost · {} proved", self.proved_closed_count)
    }
}

/// Operational role of one `sabi-attention` frame.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain, Migrate)]
#[kind(name = "bloomery.stage.attention_frame_role")]
pub enum AttentionFrameRole {
    /// Actionable bug or anti-pattern expected to close to zero when fixed.
    #[default]
    Defect,
    /// Legitimate high-risk review surface closed via semantic-fingerprint sign-off.
    Hotspot,
}

impl AttentionFrameRole {
    /// Short badge label rendered on one Attention item.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Defect => "Defect",
            Self::Hotspot => "Hotspot",
        }
    }
}

/// Lifecycle state of an encountered `sabi-attention` frame across authoring and review.
#[derive(Debug, Clone, Default, PartialEq, Eq, Plain, Migrate)]
#[kind(name = "bloomery.stage.attention_resolution")]
pub enum AttentionResolution {
    /// Still active in the submitted patch without a discharge entry.
    #[default]
    Open,
    /// Encountered earlier during the session and resolved by subsequent edits.
    Addressed,
    /// Kept intentionally with an explicit semantic-fingerprint discharge reason.
    Discharged { reason: Str },
}

impl AttentionResolution {
    /// Short status label rendered beside the frame.
    #[must_use]
    pub const fn label(&self) -> &'static str {
        match self {
            Self::Open => "Open",
            Self::Addressed => "Addressed",
            Self::Discharged { .. } => "Overridden",
        }
    }
}

/// Human review verdict recorded on one `sabi-attention` item (feeds `verdicts.jsonl` and `TasteHead`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain, Migrate)]
#[kind(name = "bloomery.stage.attention_verdict")]
pub enum AttentionVerdict {
    /// No human feedback recorded yet.
    #[default]
    Unrated,
    /// Genuine bug or high-value architectural catch (👍, target `1.0`).
    RealCatch,
    /// False alarm / unhelpful noise (👎, target `0.0`).
    Noise,
    /// Stylistic or taste-only catch (target `0.75`).
    TasteOnly,
    /// Ambiguous or deferred (target `0.5`).
    Defer,
}

impl AttentionVerdict {
    /// Canonical wire string matching `sabi_attention::verdicts::VerdictKind`.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Unrated => "unrated",
            Self::RealCatch => "real_catch",
            Self::Noise => "noise",
            Self::TasteOnly => "taste_only",
            Self::Defer => "defer",
        }
    }
}

/// Closed-loop attention trajectory status between baseline and submitted checkpoints.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain, Migrate)]
#[kind(name = "bloomery.stage.trajectory_phase")]
pub enum TrajectoryPhase {
    /// No attention report was attached to this patch.
    #[default]
    Quiet,
    /// Zero open hazards and no budget regressions.
    Clean,
    /// Additive hazard energy strictly decreased.
    Converging,
    /// No net hazard increase and zero regressions.
    Steady,
    /// Energy reversed direction across consecutive checkpoints.
    Oscillating,
    /// Fixing existing warnings displaced >= 1.5x new hazard energy elsewhere.
    BalloonSqueeze,
    /// Frozen objective safety-floor energy increased strictly.
    ObjectiveEscalation,
    /// One or more explicit Seam Budgets were newly violated.
    BudgetRegression,
}

impl TrajectoryPhase {
    /// Compact label for the Review header trajectory badge.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Quiet => "Quiet",
            Self::Clean => "Clean",
            Self::Converging => "Converging",
            Self::Steady => "Steady",
            Self::Oscillating => "Oscillating",
            Self::BalloonSqueeze => "Balloon Squeeze",
            Self::ObjectiveEscalation => "Escalated",
            Self::BudgetRegression => "Budget Breach",
        }
    }
}

/// Typed identifier for one `sabi-attention` frame, separating its external wire id from its extracted symbol name.
#[derive(Debug, Clone, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Plain, Migrate)]
#[kind(name = "bloomery.stage.attention_frame_id")]
pub struct AttentionFrameId {
    /// Original external `sabi-attention` frame identifier used for verdict persistence.
    pub wire_id: Str,
    /// Extracted symbol or display segment parsed once at external `sabi-attention` ingress.
    pub symbol: Str,
}

impl AttentionFrameId {
    /// Parses an external `sabi-attention` frame identifier (such as `"kind:symbol"`) once at the crate boundary.
    #[must_use]
    pub fn from_external(raw: &str) -> Self {
        let symbol = raw.split_once(':').map_or(raw, |(_, tail)| tail);
        Self { wire_id: Str::copy_str(raw), symbol: Str::copy_str(symbol) }
    }

    /// Extracted symbol segment for UI display and cross-referencing.
    #[must_use]
    pub fn symbol_str(&self) -> &str {
        self.symbol.as_str()
    }
}

/// One encountered, addressed, or discharged `sabi-attention` item displayed in Review.
#[derive(Debug, Clone, PartialEq, Eq, Plain, Migrate)]
#[kind(name = "bloomery.stage.attention_item")]
pub struct AttentionItem {
    pub frame_id: AttentionFrameId,
    pub fingerprint: Str,
    pub axis: Str,
    pub role: AttentionFrameRole,
    pub objective_score: u8,
    pub taste_score: u8,
    pub summary: Str,
    pub location: Str,
    pub why_trail: Str,
    pub budget_note: Str,
    pub resolution: AttentionResolution,
    pub verdict: AttentionVerdict,
}

/// Aggregated `sabi-attention` summary and audit log attached to one `QueuedPatch`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Plain, Migrate)]
#[kind(name = "bloomery.stage.attention_summary")]
pub struct AttentionSummary {
    pub cadence: SteeringCadence,
    pub phase: TrajectoryPhase,
    pub items: Vec<AttentionItem>,
    pub open_defects: u32,
    pub open_hotspots: u32,
    pub addressed_count: u32,
    pub discharged_count: u32,
    pub balloon_squeeze: bool,
    pub taste_calibrated: bool,
}

impl AttentionSummary {
    /// Whether the agent explicitly overrode/discharged any Attention finding (surfaces an alert in Queue and Review).
    #[must_use]
    pub const fn has_overrides(&self) -> bool {
        self.discharged_count > 0
    }

    /// Whether any attention findings were recorded on this patch.
    #[must_use]
    pub fn has_findings(&self) -> bool {
        !self.items.is_empty()
    }

    /// Compact summary text rendered inside the Review `Attention` pill.
    #[must_use]
    pub fn badge_text(&self) -> Str {
        if self.discharged_count > 0 {
            return text!("Attention · {} override", self.discharged_count);
        }

        if self.open_defects > 0 {
            return text!("Attention · {} defect", self.open_defects);
        }

        if self.open_hotspots > 0 {
            return text!("Attention · {} hotspot", self.open_hotspots);
        }

        if self.addressed_count > 0 {
            return text!("Attention · {} addressed", self.addressed_count);
        }

        if self.phase == TrajectoryPhase::Clean {
            return Str::from_static("Attention · clean");
        }

        Str::from_static("Attention · idle")
    }
}

/// Durable journal event recording a workspace change to [`SteeringCadence`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain, Migrate)]
#[kind(name = "bloomery.sabi.steering_cadence_changed")]
pub struct SteeringCadenceChanged {
    pub cadence: SteeringCadence,
}

/// Durable journal event recording one human Review verdict (RealCatch / Noise / TasteOnly / Defer) in
/// `verdicts.jsonl` format.
#[derive(Debug, Clone, PartialEq, Eq, Plain, Migrate)]
#[kind(name = "bloomery.sabi.attention_verdict_recorded")]
pub struct AttentionVerdictRecorded {
    pub patch_id: u64,
    pub frame_id: AttentionFrameId,
    pub fingerprint: Str,
    pub verdict: AttentionVerdict,
    pub verdict_jsonl: Str,
}

/// Concise steering feedback returned by `evaluate_build_steering` for Per-Edit agent guidance.
#[derive(Debug, Clone, Default, PartialEq, Eq, Plain, Migrate)]
#[kind(name = "bloomery.queue.edit_steering_outcome")]
pub struct EditSteeringOutcome {
    /// Number of open `Defect` findings in the build.
    pub open_defects: u32,
    /// Number of open `Hotspot` findings in the build.
    pub open_hotspots: u32,
    /// Compact `sabi-attention` findings card when open defects or hotspots need attention.
    pub findings_card: Option<Str>,
}
