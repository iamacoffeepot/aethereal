//! Colony host runtime (`ColonyRuntime`) managing Bloomery's live replaceable `HumanActor`, programmable `#[agent]`
//! supervision tree via native `ActorPath`, nearest-ancestor `codeBranch` inheritance and strictly monotonic promotion,
//! last-known-good `.wasm` rollback, per-`(provider, model)` compaction policies, autonomous turn circuit breaker,
//! `ACTIVE_AGENTS` bundle loading, and `AcpSessions` colony tool bridging (Bloomery ADR-0005, ADR-0006).

pub mod bus;
pub mod code;
pub mod loader;
mod patch_diff;
pub mod policy;
pub mod roster;
#[cfg(test)]
mod tests;

pub use bus::{
    BindAgentActorPath, BindAgentSession, CodeBuildResult, CodeInheritance, ColonyRuntime, ColonyRuntimeConfig,
    ColonyRuntimeSettings, ColonyStateSnapshot, ControlAgent, ControlAgentResult, CortexRequest, CreateRootAgent,
    CreateRootResult, ForwardTurnDone, HumanActorSnapshot, KeepAgent, MarkInboxEntryRead, OpenCodeBranch,
    OpenCodeBranchResult, PromoteCodeBranch, PromoteCodeBranchResult, PromotionPatchRef, QueryCodeInheritance,
    QueryColonyState, ReadColonyInbox, RecordCodeBuild, RecordCodeBuildResult, ResolveInboxEntry, RestoreAgent,
    RestoreAgentResult, SelectAgent, SendHumanMail, SetHumanAutoTriage, SetHumanCodeSource, SpawnChildAgent,
    SpawnChildResult, SweepEphemeralArchives, UpdateAgentModel, UpdateAgentModelResult,
};
pub use code::{
    AgentSelfIdentity, CodeError, CompileFailureReport, DiagnosticAttachment, PromotionPlan, PromotionTarget,
    PromotionTargetRequest, ResolvedCodeSource, agent_self_identity, complete_code_promotion, effective_code_source,
    nearest_code_ancestor, open_code_branch, plan_code_promotion, record_compile_failure, record_good_wasm,
    reset_code_branch,
};
pub use loader::{AGENT_JOURNAL_DECODE_BUDGET_BYTES, AgentBundleLoader, AgentPublishing, AgentSetRef, DeployedAgent};
pub use policy::{
    AGY_COMPACT_AFTER_TOKENS, AGY_IDLE_HIBERNATE_SECONDS, CLAUDE_COMPACT_AFTER_TOKENS, CLAUDE_IDLE_HIBERNATE_SECONDS,
    CircuitBreaker, CircuitBreakerDecision, CompactionKey, CompactionPolicy, CompactionTable,
    DEFAULT_COMPACT_AFTER_TOKENS, DEFAULT_IDLE_HIBERNATE_SECONDS, DEFAULT_MAX_AUTONOMOUS_HOPS,
};
pub use roster::{
    AgentRecord, AgentRoster, ArchiveState, CortexSession, DEFAULT_EPHEMERAL_AUTO_ARCHIVE_SECONDS,
    DEFAULT_MAX_SPAWN_DEPTH, DEFAULT_SUPERVISOR_PATH, EffortSelection, EffortUpdate, EphemeralArchivePolicy,
    EphemeralTimerState, KnownGoodWasm, ModelSelection, ModelUpdate, ProviderConstraint, RootAgentSpec, RosterError,
    SelectedAgent,
};
