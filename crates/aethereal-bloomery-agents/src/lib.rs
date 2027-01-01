//! Built-in starter programmable `#[agent]` bundle declaring [`HumanActor`], [`BuildMedic`], and [`DefaultAgent`] via
//! `bloomery.agents` (Bloomery ADR-0005, ADR-0006).
//!
//! All three actors compile into one WebAssembly module via [`aethereal_bloomery_agent::agents!`]:
//! - [`HumanActor`]: the programmable replaceable singleton `Human` mailbox actor holding durable
//!   [`HumanInbox`](aethereal_bloomery_agent::HumanInbox) state, classifying incoming mail/patches/diagnostics, and
//!   exposing typed `#[tool]` actions (`list_inbox`, `mark_resolved`, `set_auto_triage`).
//! - [`BuildMedic`]: a `0`-token reflex watcher tracking consecutive build failures per
//!   [`HeadRef`](aethereal_bloomery_agent::HeadRef) in durable Rust state, handling subscribed `HeadMoved`,
//!   `BuildCompleted`, and `BuildFailed` [`AgentEvent`](aethereal_bloomery_agent::AgentEvent) notifications, and waking
//!   its LLM cortex only when `wake_threshold` is reached.
//! - [`DefaultAgent`]: the real editable baseline actor for general Bloomery chat agents, forwarding mail to its LLM
//!   session while providing `0`-token reflexes, timers, build notifications, native WASM child spawning/termination
//!   (`spawn_child`, `terminate_child`), and typed `#[tool]` actions (`send_mail`, `set_code_source`).

#![forbid(unsafe_code)]

pub mod default_agent;
pub mod human;
pub mod medic;

/// Workspace-relative crate directory holding the built-in starter `#[agent]` actors.
pub const STARTER_AGENTS_CRATE_DIR: &str = "crates/aethereal-bloomery-agents";

/// Workspace-relative source path for [`HumanActor`]'s programmable mailbox.
pub const HUMAN_ACTOR_SOURCE_PATH: &str = "crates/aethereal-bloomery-agents/src/human.rs";

/// Workspace-relative source path for [`BuildMedic`]'s `0`-token build watcher.
pub const BUILD_MEDIC_SOURCE_PATH: &str = "crates/aethereal-bloomery-agents/src/medic.rs";

/// Workspace-relative source path for [`DefaultAgent`]'s editable baseline actor.
pub const DEFAULT_AGENT_SOURCE_PATH: &str = "crates/aethereal-bloomery-agents/src/default_agent.rs";

pub use default_agent::{
    AutoReplyUpdate, ChildSpawnConfig, DefaultAgent, DefaultAgentConfig, DefaultAgentState, DefaultBuildEvent,
    IdentityBinding, IdleTimerState, PatchReviewer, PolicyOverride, PolicySource, ReadSelfStateIn, ReadSelfStateOut,
    SendMailIn, SendMailOut, SendPatchIn, SendPatchOut, SetCodeSourceIn, SetCodeSourceOut, SetCompactionPolicyIn,
    SetCompactionPolicyOut, SetSelfNoteIn, SetSelfNoteOut, SpawnChildIn, SpawnChildOut, TerminateChildIn,
    TerminateChildOut,
};
pub use human::{
    AutoTriagePolicy, HumanActor, HumanActorConfig, HumanMailbox, ListInboxIn, ListInboxOut, MarkHumanInboxRead,
    MarkResolvedIn, MarkResolvedOut, PatchPolicy, PendingPatchVerification, ReadHumanActorInbox, RecordCircuitBreaker,
    RecordCompileError, RecordPatchEntry, ResolveHumanInboxEntry, ResolveHumanInboxPatch, SetAutoTriageIn,
    SetAutoTriageOut, SetHumanAutoTriage, SetHumanPatchPolicy, SetPatchPolicyIn, SetPatchPolicyOut,
};
pub use medic::{
    BranchFailureEntry, BranchFailureTracker, BuildMedic, BuildMedicConfig, DEFAULT_WAKE_THRESHOLD, ObserveBuildResult,
    ReadBranchHealthIn, ReadBranchHealthOut, ReadEventStatsIn, ReadEventStatsOut, ResetBranchFailuresIn,
    ResetBranchFailuresOut, SetWakeThresholdIn, SetWakeThresholdOut,
};

/// Pre-compiled `wasm32-unknown-unknown` guest module containing [`HumanActor`], [`BuildMedic`], and [`DefaultAgent`].
#[cfg(all(feature = "bundled", not(target_arch = "wasm32")))]
#[must_use]
pub const fn wasm() -> &'static [u8] {
    include_bytes!(env!("AETHEREAL_BLOOMERY_AGENTS_WASM"))
}

aethereal_bloomery_agent::agents!(HumanActor, BuildMedic, DefaultAgent);
