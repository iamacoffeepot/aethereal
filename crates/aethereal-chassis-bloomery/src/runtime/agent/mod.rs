//! Colony host runtime (`AgentBridge`) managing Bloomery's programmable `#[agent]` supervision tree, nearest-ancestor
//! `codeBranch` inheritance and strictly monotonic promotion, last-known-good `.wasm` rollback, per-`(provider, model)`
//! compaction policies, autonomous turn circuit breaker, `ACTIVE_AGENTS` bundle loading, and `AcpSessions` colony tool
//! bridging (Bloomery ADR-0005 §2.2–2.7, ADR-0006).

pub mod bus;
pub mod code;
pub mod loader;
pub mod policy;
pub mod roster;
#[cfg(test)]
mod tests;

pub use bus::{
    AgentBridge, AgentBridgeConfig, AgentBridgeSettings, BindAgentActorPath, BindAgentSession, CodeBuildResult,
    CodeInheritance, ColonyStateSnapshot, ControlAgent, ControlAgentResult, CortexRequest, CreateRootAgent,
    CreateRootResult, ForwardTurnDone, KeepAgent, MarkInboxEntryRead, OpenCodeBranch, OpenCodeBranchResult,
    PromoteCodeBranch, PromoteCodeBranchResult, PromotionPatchRef, QueryCodeInheritance, QueryColonyState,
    ReadColonyInbox, RecordCodeBuild, RecordCodeBuildResult, ResolveInboxEntry, RestoreAgent, RestoreAgentResult,
    SelectAgent, SendHumanMail, SweepEphemeralArchives, UpdateAgentModel, UpdateAgentModelResult,
};
pub use code::{
    AgentSelfIdentity, CodeError, CompileFailureReport, DiagnosticAttachment, PromotionPlan, PromotionTarget,
    PromotionTargetRequest, ResolvedCodeSource, agent_self_identity, complete_code_promotion, effective_code_source,
    format_self_identity_header, nearest_code_ancestor, open_code_branch, plan_code_promotion, record_compile_failure,
    record_good_wasm, reset_code_branch, resolve_builtin_agent_source,
};
pub use loader::{AGENT_JOURNAL_DECODE_BUDGET_BYTES, AgentBundleLoader, AgentPublishing, AgentSetRef, DeployedAgent};
pub use policy::{
    CircuitBreaker, CircuitBreakerDecision, CompactionKey, CompactionPolicy, CompactionTable,
    DEFAULT_COMPACT_AFTER_TOKENS, DEFAULT_IDLE_HIBERNATE_SECONDS, DEFAULT_MAX_AUTONOMOUS_HOPS,
};
pub use roster::{
    AgentLineage, AgentRecord, AgentRoster, ArchiveState, BoundActorPath, CortexSession,
    DEFAULT_EPHEMERAL_AUTO_ARCHIVE_SECONDS, DEFAULT_MAX_SPAWN_DEPTH, EffortSelection, EffortUpdate,
    EphemeralArchivePolicy, EphemeralTimerState, KnownGoodWasm, ModelSelection, ModelUpdate, ProviderConstraint,
    RootAgentSpec, RosterError, SelectedAgent,
};
