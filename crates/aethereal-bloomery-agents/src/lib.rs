//! Built-in starter programmable `#[agent]` bundle declaring [`HumanActor`] and [`BuildMedic`] via `bloomery.agents`
//! (Bloomery ADR-0005, ADR-0006).
//!
//! Both actors compile into one WebAssembly module via [`aethereal_bloomery_agent::agents!`]:
//! - [`HumanActor`]: the programmable first-class `Human` mailbox actor holding durable
//!   [`HumanInbox`](aethereal_bloomery_agent::HumanInbox) state, classifying incoming mail/patches/diagnostics, and
//!   exposing typed `#[tool]` actions (`list_inbox`, `mark_resolved`, `set_auto_triage`).
//! - [`BuildMedic`]: a `0`-token reflex watcher tracking consecutive build failures per
//!   [`HeadRef`](aethereal_bloomery_agent::HeadRef) in durable Rust state and waking its LLM cortex only when
//!   `wake_threshold` is reached.

#![forbid(unsafe_code)]

pub mod human;
pub mod medic;

/// Workspace-relative source path for [`HumanActor`]'s programmable mailbox.
pub const HUMAN_ACTOR_SOURCE_PATH: &str = "crates/aethereal-bloomery-agents/src/human.rs";

pub use human::{
    AutoTriagePolicy, HumanActor, HumanActorConfig, ListInboxIn, ListInboxOut, MarkResolvedIn, MarkResolvedOut,
    ReadHumanActorInbox, RecordCircuitBreaker, RecordCompileError, RecordPatchEntry, SetAutoTriageIn, SetAutoTriageOut,
};
pub use medic::{
    BranchFailureEntry, BranchFailureTracker, BuildMedic, BuildMedicConfig, DEFAULT_WAKE_THRESHOLD, ObserveBuildResult,
    ReadBranchHealthIn, ReadBranchHealthOut, ResetBranchFailuresIn, ResetBranchFailuresOut, SetWakeThresholdIn,
    SetWakeThresholdOut,
};

/// Pre-compiled `wasm32-unknown-unknown` guest module containing [`HumanActor`] and [`BuildMedic`].
#[cfg(all(feature = "bundled", not(target_arch = "wasm32")))]
#[must_use]
pub const fn wasm() -> &'static [u8] {
    include_bytes!(env!("AETHEREAL_BLOOMERY_AGENTS_WASM"))
}

aethereal_bloomery_agent::agents!(HumanActor, BuildMedic);
