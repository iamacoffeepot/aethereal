//! Typed stage-upgrade lifecycle notices routed from `Boot` through [`StageBus`](super::StageBus) exclusively to
//! Studio observers (`Desk`), never broadcast to unrelated user stages.

use aethereal_bloomery_journal::{HeadRef, ProjectId};
use aethereal_data::{Plain, Str};

/// Lifecycle state of one stale deployed stage rebuilding against an updated Bloomery Studio `BASE_LAYER`.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.stage.upgrade_state")]
pub enum StageUpgradeState {
    /// Stale stage is queued or rebuilding in the background against the updated Bloomery `BASE_LAYER`.
    Rebuilding { stage: ProjectId, kind: Str, branch: HeadRef, crate_dir: Str },
    /// Source-breaking upgrade where automatic Sabi compilation failed; carries concise compiler diagnostics so
    /// `Desk` can offer a calm one-click agent port.
    Failed { stage: ProjectId, kind: Str, branch: HeadRef, crate_dir: Str, diagnostics: Str },
    /// Rebuilt stage compiled and pinned live; clears any rebuilding or failed badge.
    Ready { stage: ProjectId },
    /// This Bloomery ships other versions of `guests`, named for a person, than the user deployed their own over: theirs
    /// stay live (Bloomery ADR-0003).
    Kept { guests: Vec<Str> },
}

impl StageUpgradeState {
    /// The project this upgrade state is of: none for the guests kept over an upgrade, which are the whole Studio's.
    #[must_use]
    pub const fn stage(&self) -> Option<ProjectId> {
        match self {
            Self::Rebuilding { stage, .. } | Self::Failed { stage, .. } | Self::Ready { stage } => Some(*stage),
            Self::Kept { .. } => None,
        }
    }
}

/// Typed stage-upgrade status notice sent to [`StageBus`](super::StageBus) and routed exclusively to `Desk` observers.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.stage.upgrade_notice")]
pub struct StageUpgradeNotice {
    pub state: StageUpgradeState,
}
