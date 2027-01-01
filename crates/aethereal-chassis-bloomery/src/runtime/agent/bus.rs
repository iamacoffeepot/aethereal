//! Colony host runtime actor ([`AgentBridge`]) coordinating `AgentBus`, `AgentRoster`, `codeBranch` inheritance and
//! rollback, `CompactionTable`, `CircuitBreaker`, `ACTIVE_AGENTS` bundle loading, `HumanInbox`, non-blocking timers,
//! and the fixed LLM colony tool bridge on `AcpSessions` (Bloomery ADR-0005 §2.2–2.7, ADR-0006).

use super::code::{
    CodeError, CompileFailureReport, DiagnosticAttachment, PromotionPlan, PromotionTarget, PromotionTargetRequest,
    ResolvedCodeSource, complete_code_promotion, effective_code_source, nearest_code_ancestor, open_code_branch,
    plan_code_promotion, record_compile_failure, record_good_wasm, reset_code_branch, resolve_builtin_agent_source,
};
#[path = "hotswap.rs"]
mod hotswap;

use super::loader::{
    AGENT_JOURNAL_DECODE_BUDGET_BYTES, AgentBundleLoader, AgentPublishing, AgentSetRef, DeployedAgent,
    UnpublishedAgentModule,
};
use super::policy::{CircuitBreaker, CircuitBreakerDecision, CompactionTable};
use super::roster::{
    AgentRecord, AgentRoster, CortexSession, EffortUpdate, EphemeralArchivePolicy, KnownGoodWasm, ModelSelection,
    ModelUpdate, ProviderConstraint, RootAgentSpec, RosterError, SelectedAgent,
};
use aethereal_actor::{
    Answered, Anywhere, Beginning, Ended, Fault, Level, ProtocolRef, Sleep, Slept, Turn, actor, path,
};
use aethereal_bloomery_acp::{
    AcpSessions, AgentToolsWorker, BindSessionColony, ColonyAgentEntry, ColonyAgentSpawned, ColonyDispatcher,
    ColonyMailSent, ColonySendMail, ColonySessionScope, ColonySnapshot, ColonySpawnAgent, ColonyWorker,
    HibernateSession, SessionColony, SessionConfig, SetSessionConfig, UpdateColonySnapshot,
};
use aethereal_bloomery_agent::{
    ACTIVE_AGENTS, AgentActor, AgentBinding, AgentBus, AgentBusEvent, AgentControl, AgentLifetime, AgentMail, AgentSet,
    AgentStatus, BindAgentActor, CodeSource, DataLink, DeliverControl, DeliverMail, DeliverTimer, DeliverTurnDone,
    HumanInbox, InboxEntry, InboxEntryId, InboxEntryKind, InitialPrompt, MAX_AGENT_TOOLS_PER_AGENT, Patch, PatchId,
    PatchPreviewWasm, PatchReviewCard, PromptRequest, Recipient, SessionScope, SpawnAgentSpec, SubscribeColonyBridge,
    TimerToken, ToolsEndpoint, TurnDone,
};
use aethereal_bloomery_build::{BuildCompleted, BuildFailed, BuildRequested};
use aethereal_bloomery_journal::{
    Advanced, AgentId, ArtifactRead, Blob, EntriesRead, Entry, HeadMoved, HeadRef, Journal, Listen, ReadArtifact,
    ReadEntries, Ref, Seq, StageId, Symbol,
};
use aethereal_bloomery_llm::{AgentProfileName, ModelId, SessionId};
use aethereal_bloomery_stage::{
    ColonyDeskDirective, LoadPatch, StageBus, StageBusCommand, StageColonyAction, StageColonyAgent,
    StageColonySnapshot, StageColonySync, StageColonyTool, StageColonyToolResult, StageDeployedAgent,
    SubscribeAgentBridge,
};
use aethereal_bloomery_tree::{Commit, Tree};
use aethereal_data::{ActorPath, Bound, Budget, FixedStr, KindName, Plain, Str, from_bytes, text, to_json};
use aethereal_library::{BytesPublished, BytesStaged, Defaulted, Defaults, Library, MadeModule, PublishBytes};
use aethereal_substrate::{Bootstrap, Bootstrapping, Host, Unbuilt};
use aethereal_tools::{Call, Called, Caller, Offered, Output, Table, ToolScope, ToolSheet, Tooling};
use core::time::Duration;
use hotswap::{
    CompletedBuildRecord, FailedBuildRecord, FailedSwapTarget, HotSwapStaging, LiveAgentActor, PendingReactiveSwap,
    RequestedBuildRecord, TreeCrateKey,
};
use std::collections::{BTreeMap, BTreeSet};

/// Maximum journal entries fetched per head-scan page when following [`ACTIVE_AGENTS`].
const HEAD_SCAN_PAGE_ENTRIES: u32 = 128;

/// Static configuration for [`AgentBridge`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent_bridge.config")]
pub struct AgentBridgeConfig {
    /// Initial colony policy settings (spawn depth cap, ephemeral auto-archive countdown, circuit breaker, compaction).
    pub settings: AgentBridgeSettings,
}

/// Configurable colony host runtime settings (Bloomery ADR-0005 §2.5, §2.7).
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent_bridge.settings")]
pub struct AgentBridgeSettings {
    /// Maximum supervision depth allowed for spawned child agents (default `4`).
    pub max_depth: u16,
    /// Auto-archive countdown for completed ephemeral agents (`Manual` or `AfterSeconds`).
    pub ephemeral_archive: EphemeralArchivePolicy,
    /// Maximum consecutive autonomous agent-to-agent hops without human input (`0` disables cap).
    pub max_autonomous_hops: u32,
    /// Per-`(provider, model)` compaction threshold and idle prompt-cache TTL table.
    pub compaction: CompactionTable,
}

impl Default for AgentBridgeSettings {
    fn default() -> Self {
        Self {
            max_depth: super::roster::DEFAULT_MAX_SPAWN_DEPTH,
            ephemeral_archive: EphemeralArchivePolicy::default(),
            max_autonomous_hops: super::policy::DEFAULT_MAX_AUTONOMOUS_HOPS,
            compaction: CompactionTable::default(),
        }
    }
}

/// Ask context for scanning `Journal` entries for [`ACTIVE_AGENTS`], branch heads, and Sabi build completions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent_bridge.scanning_heads")]
pub enum ScanningAgentHeads {
    /// Background head scan following [`ACTIVE_AGENTS`], branch `HeadMoved`, `BuildRequested`, and `BuildCompleted`.
    ActiveAgents,
}

/// Ask context for reading [`AgentSet`], its `.wasm` bundles, branch [`Commit`]s, or candidate `.wasm` builds from
/// `Journal`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent_bridge.reading_agents")]
pub enum ReadingAgents {
    /// Reading the [`AgentSet`] artifact referenced by [`ACTIVE_AGENTS`].
    AgentSet { generation: u64 },
    /// Reading one `.wasm` bundle listed inside [`AgentSet`] to validate `bloomery.agents`.
    AgentBundle { generation: u64, key: FixedStr<64>, module: Ref<Blob> },
    /// Reading a branch head [`Commit`] artifact to resolve its immutable `Ref<Tree>`.
    BranchCommit { commit: Ref<Commit> },
    /// Reading the compiled `.wasm` artifact for a reactive `(tree_hash, crate)` branch swap.
    ReactiveSwapArtifact { swap_id: u64 },
}

/// Ask context waiting for `Library` to finish publishing default `Code` before calling `PublishBytes` or `StageBytes`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent_bridge.opening_library")]
pub enum OpeningAgentLibrary {
    /// Opening `Library` before publishing an `ACTIVE_AGENTS` bundle group.
    PublishActiveAgents,
    /// Opening `Library` before retrying `Library::StageBytes` for a reactive code-source swap.
    HotSwap { swap_id: u64 },
}

/// Ask context for `Library::PublishBytes` of one validated agent module.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent_bridge.publishing_module")]
pub struct PublishingAgentModule {
    pub key: FixedStr<64>,
    pub module: Ref<Blob>,
}

/// Ask context for a direct `0`-token `/` tool invocation dispatched from Desk through `StageBus`.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent_bridge.direct_tool_call")]
pub struct DirectToolCallContext {
    agent_id: AgentId,
    tool_name: Str,
    output: Output,
}

/// Continuation for non-blocking [`Sleep`] timers managed by [`AgentBridge`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent_bridge.timer")]
pub enum BridgeTimer {
    /// Delayed non-blocking self-wakeup scheduled by an agent via `ScheduleSelf`.
    AgentWakeup { agent_id: AgentId, token: TimerToken },
    /// Ephemeral auto-archive deadline check scheduled when an unselected ephemeral agent enters `Done`.
    EphemeralArchiveSweep { agent_id: AgentId, deadline_millis: u64 },
}

/// Live tool offer tracked for one agent inside [`AgentBridge`].
#[derive(Debug, Clone, PartialEq, Eq, Bound)]
#[kind(name = "bloomery.agent_bridge.offered_tools_entry")]
pub struct OfferedToolsEntry {
    pub revision: u64,
    pub session_tools: Vec<ToolSheet>,
    pub colony_tools: Vec<ToolSheet>,
    pub worker: ProtocolRef<Tooling>,
}

/// Recorded LLM cortex control request emitted by a programmable agent actor over `AgentGuest`.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent_bridge.cortex_request")]
pub enum CortexRequest {
    /// Agent requested appending a prompt to its own ACP session.
    Prompt { agent_id: AgentId, request: PromptRequest },
    /// Agent requested cancelling its active LLM turn.
    Interrupt { agent_id: AgentId },
    /// Agent requested compacting its own ACP session transcript.
    Compact { agent_id: AgentId },
    /// Agent requested hibernating its own ACP subprocess while remaining resident at `0` tokens.
    Hibernate { agent_id: AgentId },
}

/// Command to register a top-level root agent in the colony supervision tree.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent_bridge.create_root_agent")]
pub struct CreateRootAgent {
    pub spec: RootAgentSpec,
}

/// Answer to [`CreateRootAgent`].
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent_bridge.create_root_result")]
pub enum CreateRootResult {
    Created { agent_id: AgentId },
    Refused { error: RosterError },
}

/// Command to bind a live registered actor path to its durable [`AgentId`] on both [`AgentBridge`] and [`AgentBus`].
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent_bridge.bind_actor_path")]
pub struct BindAgentActorPath {
    pub agent_id: AgentId,
    pub actor: ActorPath,
}

/// Command to bind a durable ACP [`SessionId`] to `agent_id` and expose the five fixed colony tools in that session.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent_bridge.bind_session")]
pub struct BindAgentSession {
    pub agent_id: AgentId,
    pub session: SessionId,
}

/// Command to apply a lifecycle control action (`Pause`, `Resume`, `StopTurn`, `Archive`, `Wake`) with subtree cascades.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent_bridge.control_agent")]
pub struct ControlAgent {
    pub agent_id: AgentId,
    pub control: AgentControl,
    pub reason: Str,
}

/// Answer to [`ControlAgent`].
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent_bridge.control_result")]
pub enum ControlAgentResult {
    Applied { affected: Vec<AgentId> },
    Refused { error: RosterError },
}

/// Command to select/focus an agent (holding any `Done` ephemeral timer) or clear selection with [`SelectedAgent::None`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent_bridge.select_agent")]
pub struct SelectAgent {
    pub selected: SelectedAgent,
}

/// Command promoting an ephemeral agent to [`AgentLifetime::Persistent`] (`Keep`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent_bridge.keep_agent")]
pub struct KeepAgent {
    pub agent_id: AgentId,
}

/// Command restoring an archived agent as [`AgentLifetime::Persistent`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent_bridge.restore_agent")]
pub struct RestoreAgent {
    pub agent_id: AgentId,
    pub restore_subtree: bool,
}

/// Answer to [`RestoreAgent`].
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent_bridge.restore_result")]
pub enum RestoreAgentResult {
    Restored { agents: Vec<AgentId> },
    Refused { error: RosterError },
}

/// Command updating mutable `(model, effort)` within an agent's locked LLM provider.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent_bridge.update_model")]
pub struct UpdateAgentModel {
    pub agent_id: AgentId,
    /// Optional locked-provider check; if `Expect(profile)` differs from the locked provider, the update is refused.
    pub provider: ProviderConstraint,
    pub model: ModelUpdate,
    pub effort: EffortUpdate,
}

/// Answer to [`UpdateAgentModel`].
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent_bridge.update_model_result")]
pub enum UpdateAgentModelResult {
    Updated,
    Refused { error: RosterError },
}

/// Command opening a local `codeBranch` on a persistent agent (rejected for ephemeral agents).
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent_bridge.open_code_branch")]
pub struct OpenCodeBranch {
    pub agent_id: AgentId,
    pub branch: HeadRef,
}

/// Answer to [`OpenCodeBranch`].
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent_bridge.open_code_branch_result")]
pub enum OpenCodeBranchResult {
    Opened,
    Refused { error: CodeError },
}

/// Whether a promotion request carries a pre-staged [`Ref<Patch>`] artifact for `HumanInbox`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Plain)]
#[kind(name = "bloomery.agent_bridge.promotion_patch_ref")]
pub enum PromotionPatchRef {
    /// No pre-staged [`Patch`] record; attach the diff blob directly under `Patch::KEY`.
    #[default]
    Unstaged,
    /// Pre-staged [`Patch`] artifact reference in the journal.
    Staged(Ref<Patch>),
}

/// Command promoting `agent_id`'s local `codeBranch` strictly monotonically into its nearest code-owning ancestor (or
/// posting a typed `Patch` to `HumanInbox` targeting `engine/main` when no ancestor owns a `codeBranch`).
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent_bridge.promote_code_branch")]
pub struct PromoteCodeBranch {
    pub agent_id: AgentId,
    /// Target branch preference validated against the strictly monotonic ancestor invariant.
    pub requested_target: PromotionTargetRequest,
    /// Concise summary used when emitting a typed `Patch` into `HumanInbox`.
    pub summary: Str,
    /// Content-addressed diff blob for the promotion patch.
    pub diff_blob: Ref<Blob>,
    /// Journal `BuildRequested` entries verifying the promoted code.
    pub build_ids: Vec<Seq>,
    /// Staged [`Ref<Patch>`] link attached when targeting `HumanInbox`.
    pub patch_ref: PromotionPatchRef,
}

/// Answer to [`PromoteCodeBranch`].
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent_bridge.promote_code_branch_result")]
pub enum PromoteCodeBranchResult {
    /// Merged into a code-owning ancestor and cleared the child's local `codeBranch`.
    PromotedToAncestor { plan: PromotionPlan },
    /// Emitted a typed `Patch` entry into `HumanInbox` targeting `engine/main` and cleared the local `codeBranch`.
    SubmittedToHumanInbox { plan: PromotionPlan, inbox_entry_id: InboxEntryId, patch_id: PatchId },
    /// Refused (unknown agent, no local `codeBranch`, or attempted to skip a code-owning ancestor).
    Refused { error: CodeError },
}

/// Result of a Sabi compilation triggered by an agent editing its own `codeBranch`.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent_bridge.code_build_result")]
pub enum CodeBuildResult {
    /// Compilation succeeded; update last-known-good `.wasm` to `wasm`.
    Succeeded { wasm: Ref<Blob> },
    /// Compilation failed; retain last-known-good `.wasm`, mark agent `Error`, and post `CompileError` to `HumanInbox`.
    Failed { source_branch: HeadRef, diagnostic: Str, attachment: DiagnosticAttachment },
}

/// Command reporting a `codeBranch` build outcome for `agent_id`.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent_bridge.record_code_build")]
pub struct RecordCodeBuild {
    pub agent_id: AgentId,
    pub outcome: CodeBuildResult,
}

/// Answer to [`RecordCodeBuild`].
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent_bridge.record_code_build_result")]
pub enum RecordCodeBuildResult {
    RecordedGood { wasm: Ref<Blob> },
    RolledBack { report: CompileFailureReport },
    Refused { error: CodeError },
}

/// Command delivering mail from `Recipient::Human` to `target`, resetting the autonomous turn circuit breaker.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent_bridge.send_human_mail")]
pub struct SendHumanMail {
    pub target: AgentId,
    pub mail: AgentMail,
}

/// Command forwarding a completed LLM cortex turn to `target` via `AgentBus`.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent_bridge.forward_turn_done")]
pub struct ForwardTurnDone {
    pub target: AgentId,
    pub done: TurnDone,
}

/// Command marking one `HumanInbox` entry as read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent_bridge.mark_inbox_read")]
pub struct MarkInboxEntryRead {
    pub entry_id: InboxEntryId,
}

/// Command marking one `HumanInbox` entry as resolved.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent_bridge.resolve_inbox_entry")]
pub struct ResolveInboxEntry {
    pub entry_id: InboxEntryId,
}

/// Command triggering an explicit ephemeral auto-archive sweep at the current engine clock time.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent_bridge.sweep_ephemeral")]
pub struct SweepEphemeralArchives;

/// Query requesting the authoritative [`HumanInbox`] held by [`AgentBridge`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent_bridge.read_inbox")]
pub struct ReadColonyInbox;

/// Query requesting the resolved effective code source and monotonic promotion target for `agent_id`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent_bridge.query_code_inheritance")]
pub struct QueryCodeInheritance {
    pub agent_id: AgentId,
}

/// Answer to [`QueryCodeInheritance`].
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent_bridge.code_inheritance")]
pub enum CodeInheritance {
    Resolved {
        effective_source: ResolvedCodeSource,
        promotion_target: PromotionTarget,
        last_known_good_wasm: KnownGoodWasm,
    },
    Refused {
        error: CodeError,
    },
}

/// Query requesting a full read-only snapshot of [`AgentBridge`]'s colony state.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent_bridge.query_state")]
pub struct QueryColonyState;

/// Read-only snapshot of the live colony runtime state.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent_bridge.state_snapshot")]
pub struct ColonyStateSnapshot {
    pub agents: Vec<AgentRecord>,
    pub selected: SelectedAgent,
    pub inbox: HumanInbox,
    pub deployed_agents: Vec<DeployedAgent>,
    pub published_bundle_keys: Vec<FixedStr<64>>,
    pub circuit_breaker_hops: u32,
    pub circuit_breaker_tripped: bool,
    pub cortex_requests: Vec<CortexRequest>,
}

/// Host colony runtime actor bridging `AgentBus`, `Journal` (`ACTIVE_AGENTS`), `Library`, and `AcpSessions` (Bloomery
/// ADR-0005, ADR-0006).
#[derive(Bound)]
#[kind(name = "bloomery.agent_bridge.actor")]
pub struct AgentBridge {
    roster: AgentRoster,
    compaction: CompactionTable,
    circuit_breaker: CircuitBreaker,
    loader: AgentBundleLoader,
    inbox: HumanInbox,
    next_inbox_entry_id: InboxEntryId,
    next_patch_id: PatchId,
    offered_by_agent: BTreeMap<AgentId, OfferedToolsEntry>,
    offered_by_path: BTreeMap<ActorPath, OfferedToolsEntry>,
    colony_revision: u64,
    cortex_requests: Vec<CortexRequest>,
    project_by_agent: BTreeMap<AgentId, StageId>,
    patches: Vec<LoadPatch>,
    session_scopes: BTreeMap<AgentId, ToolScope>,
    published_kinds: BTreeMap<KindName, Ref<Blob>>,
    requested_builds: BTreeMap<Seq, RequestedBuildRecord>,
    completed_by_tree: BTreeMap<TreeCrateKey, CompletedBuildRecord>,
    failed_builds: BTreeMap<Seq, FailedBuildRecord>,
    branch_commits: BTreeMap<Symbol, Ref<Commit>>,
    commit_trees: BTreeMap<Ref<Commit>, Ref<Tree>>,
    branch_trees: BTreeMap<Symbol, Ref<Tree>>,
    reading_commits: BTreeSet<Ref<Commit>>,
    live_actors: BTreeMap<AgentId, LiveAgentActor>,
    pending_swaps: BTreeMap<u64, PendingReactiveSwap>,
    failed_swaps: BTreeMap<AgentId, FailedSwapTarget>,
    next_hot_swap_id: u64,
    next_spawn_slot: u64,
}

impl AgentBridge {
    fn now_millis(turn: &Turn<'_, Self>) -> u64 {
        turn.now().nanos() / 1_000_000
    }

    fn alloc_inbox_entry_id(&mut self) -> InboxEntryId {
        let id = self.next_inbox_entry_id;
        self.next_inbox_entry_id = id.next();
        id
    }

    fn alloc_patch_id(&mut self) -> PatchId {
        let id = self.next_patch_id;
        self.next_patch_id = id.next();
        id
    }

    fn build_colony_snapshot(&mut self, turn: &Turn<'_, Self>) -> ColonySnapshot {
        self.colony_revision = self.colony_revision.saturating_add(1);
        let dispatcher = ColonyWorker::Active(turn.me().protocol::<ColonyDispatcher>());
        let mut agents = Vec::new();
        for record in self.roster.iter() {
            let (session_tools, tools, worker) = match self.offered_by_agent.get(&record.agent_id) {
                Some(entry) if record.is_active() => {
                    (entry.session_tools.clone(), entry.colony_tools.clone(), AgentToolsWorker::Active(entry.worker))
                }
                _ => (Vec::new(), Vec::new(), AgentToolsWorker::Absent),
            };
            agents.push(ColonyAgentEntry {
                agent_id: record.agent_id,
                parent: record.lineage.parent_id(),
                depth: record.depth,
                archetype: record.archetype.clone(),
                label: record.label.clone(),
                lifetime: record.lifetime,
                status: record.status,
                archived: record.is_archived(),
                session_tools,
                tools,
                worker,
            });
        }

        ColonySnapshot { revision: self.colony_revision, agents, dispatcher }
    }

    fn build_stage_colony_snapshot(&self) -> StageColonySnapshot {
        let mut agents = Vec::new();
        for record in self.roster.iter() {
            let effective = effective_code_source(&self.roster, record.agent_id).ok();
            let inherited_from = match effective {
                Some(ResolvedCodeSource::Branch { owner, .. }) if owner != record.agent_id => Some(owner),
                _ => None,
            };
            let tools = self
                .offered_by_agent
                .get(&record.agent_id)
                .map(|entry| {
                    entry
                        .colony_tools
                        .iter()
                        .chain(entry.session_tools.iter())
                        .map(|sheet| StageColonyTool {
                            name: sheet.name.clone(),
                            description: sheet.description.clone(),
                        })
                        .collect()
                })
                .unwrap_or_default();
            let done_deadline_millis = match record.ephemeral_timer {
                super::roster::EphemeralTimerState::Counting { deadline_millis } => Some(deadline_millis),
                super::roster::EphemeralTimerState::Inactive | super::roster::EphemeralTimerState::HeldBySelection => {
                    None
                }
            };
            let project = self.project_by_agent.get(&record.agent_id).copied().unwrap_or(StageId::Void);
            let (_, _, resolved_file) = resolve_builtin_agent_source(record.archetype.as_str());
            let source_file = Str::from_static(resolved_file);
            agents.push(StageColonyAgent {
                agent_id: record.agent_id,
                label: record.label.clone(),
                parent: record.lineage.parent_id(),
                project,
                depth: u8::try_from(record.depth).unwrap_or(u8::MAX),
                lifetime: record.lifetime,
                status: record.status,
                status_detail: record.status_detail.clone(),
                archived: record.is_archived(),
                provider: Str::copy_str(record.provider.as_str()),
                model: record.model.model().map_or_else(Str::empty, |m| Str::copy_str(m.as_str())),
                code_branch: match &record.code_source {
                    CodeSource::Branch(branch) => Some(branch.clone()),
                    CodeSource::Inherit => None,
                },
                inherited_from,
                source_file,
                tools,
                done_deadline_millis,
                last_known_good_wasm: record.last_known_good_wasm.blob(),
            });
        }

        let deployed_agents = self
            .loader
            .deployed_agents
            .iter()
            .map(|item| StageDeployedAgent {
                actor_kind: item.manifest.actor_kind.clone(),
                label: item.manifest.label.clone(),
                default_prompt: item.manifest.default_prompt.clone(),
                offers_tooling: item.offers_tooling,
            })
            .collect();

        let ephemeral_auto_archive_seconds = match self.roster.ephemeral_policy() {
            EphemeralArchivePolicy::AfterSeconds(secs) => Some(secs),
            EphemeralArchivePolicy::Manual => None,
        };

        StageColonySnapshot {
            revision: self.colony_revision,
            agents,
            selected: self.roster.selected_agent(),
            inbox: self.inbox.clone(),
            patches: self.patches.clone(),
            deployed_agents,
            circuit_breaker_hops: self.circuit_breaker.consecutive_hops(),
            circuit_breaker_tripped: self.circuit_breaker.is_tripped(),
            max_spawn_depth: u8::try_from(self.roster.max_depth()).unwrap_or(u8::MAX),
            max_autonomous_hops: self.circuit_breaker.max_autonomous_hops(),
            ephemeral_auto_archive_seconds,
            human_source_path: Str::from_static(aethereal_bloomery_agents::HUMAN_ACTOR_SOURCE_PATH),
        }
    }

    pub(super) fn publish_colony_snapshot(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let snapshot = self.build_colony_snapshot(turn);
        turn.to(path::<AcpSessions>(())).send(&UpdateColonySnapshot { snapshot })?;
        let stage_snapshot = self.build_stage_colony_snapshot();
        turn.to(path::<StageBus>(())).send(&StageColonySync { snapshot: stage_snapshot })?;
        Ok(())
    }

    fn schedule_ephemeral_sweep(
        &self,
        agent_id: AgentId,
        deadline_millis: u64,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let now_millis = Self::now_millis(turn);
        let delay_millis = deadline_millis.saturating_sub(now_millis);
        let until = turn.now() + Duration::from_millis(delay_millis);
        let timer = BridgeTimer::EphemeralArchiveSweep { agent_id, deadline_millis };
        turn.run(&Sleep { until }, &timer)?;
        Ok(())
    }

    fn deliver_archive_controls(&self, archived: &[AgentId], turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        for &target in archived {
            turn.to(path::<AgentBus>(())).send(&DeliverControl { target, control: AgentControl::Archive })?;
        }
        Ok(())
    }

    fn trigger_circuit_breaker(
        &mut self,
        trigger_sender: AgentId,
        hops: u32,
        max_hops: u32,
        participants: &[AgentId],
        turn: &mut Turn<'_, Self>,
    ) -> Result<Vec<AgentId>, Fault> {
        let reason = text!("Paused by autonomous turn circuit breaker ({hops}/{max_hops})");
        let mut paused_set = BTreeSet::new();
        for &participant in participants {
            if let Ok(subtree) = self.roster.pause_subtree(participant, reason.clone()) {
                for id in subtree {
                    paused_set.insert(id);
                }
            }
        }

        let paused: Vec<AgentId> = paused_set.into_iter().collect();
        for &target in &paused {
            turn.to(path::<AgentBus>(())).send(&DeliverControl { target, control: AgentControl::Pause })?;
        }

        let entry_id = self.alloc_inbox_entry_id();
        let entry = CircuitBreaker::build_inbox_entry(
            entry_id,
            trigger_sender,
            hops,
            max_hops,
            &paused,
            Self::now_millis(turn),
        );
        self.inbox.push(entry);
        self.publish_colony_snapshot(turn)?;

        Ok(paused)
    }

    fn append_human_mail_to_inbox(
        &mut self,
        sender: AgentBinding,
        mail: &AgentMail,
        turn: &Turn<'_, Self>,
    ) -> InboxEntryId {
        let kind = if mail.attachments.iter().any(|link| link.patch.is_patch()) {
            InboxEntryKind::Patch
        } else {
            InboxEntryKind::Message
        };
        let title = sender
            .agent_id()
            .and_then(|id| self.roster.get(id))
            .map_or_else(|| Str::from_static("Agent message"), |record| record.label.clone());
        let id = self.alloc_inbox_entry_id();
        let created_at_millis = if mail.sent_at_millis > 0 {
            mail.sent_at_millis
        } else {
            Self::now_millis(turn)
        };
        self.inbox.push(InboxEntry {
            id,
            kind,
            sender: mail.sender,
            title,
            body: mail.body.clone(),
            attachments: mail.attachments.clone(),
            created_at_millis,
            read: false,
            resolved: false,
        });
        id
    }

    fn ingest_journal_entry(&mut self, entry: &Entry, commits_to_read: &mut Vec<Ref<Commit>>) -> bool {
        self.loader.scanned_seq = entry.seq;
        let mut reactive_changed = false;
        let empty = BTreeMap::new();
        let _ = entry
            .dispatch(&empty)
            .on(|moved: HeadMoved| {
                if moved.symbol == ACTIVE_AGENTS.symbol() {
                    if let Some(agent_set_ref) = moved.to.typed::<AgentSet>() {
                        self.loader.latest_agent_set = AgentSetRef::At(agent_set_ref);
                    }
                    return;
                }
                if let Some(commit_ref) = moved.to.typed::<Commit>() {
                    self.branch_commits.insert(moved.symbol, commit_ref);
                    if let Some(&tree) = self.commit_trees.get(&commit_ref) {
                        self.branch_trees.insert(moved.symbol, tree);
                        reactive_changed = true;
                    } else if self.reading_commits.insert(commit_ref) {
                        commits_to_read.push(commit_ref);
                    }
                }
            })
            .on(|requested: BuildRequested| {
                self.requested_builds
                    .insert(entry.seq, RequestedBuildRecord { tree: requested.tree, target: requested.target });
            })
            .on(|completed: BuildCompleted| {
                self.failed_builds.remove(&completed.build);
                if let Some(requested) = self.requested_builds.get(&completed.build).cloned() {
                    let key = TreeCrateKey::new(requested.tree, completed.target.as_str());
                    self.completed_by_tree.insert(
                        key,
                        CompletedBuildRecord {
                            build: completed.build,
                            tree: requested.tree,
                            target: completed.target,
                            wasm: completed.wasm,
                        },
                    );
                    reactive_changed = true;
                }
            })
            .on(|failed: BuildFailed| {
                self.failed_builds.insert(
                    failed.build,
                    FailedBuildRecord {
                        target: failed.target,
                        failed_crate: failed.failed_crate,
                        detail: failed.detail,
                    },
                );
            });
        reactive_changed
    }

    fn start_head_scan(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if self.loader.scanning_heads {
            return Ok(());
        }
        self.loader.scanning_heads = true;
        let read = ReadEntries { since: self.loader.scanned_seq, limit: HEAD_SCAN_PAGE_ENTRIES };
        turn.to(path::<Journal>(())).ask(&read, &ScanningAgentHeads::ActiveAgents)?;
        Ok(())
    }

    fn maybe_load_agent_set(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if self.loader.publishing == AgentPublishing::Underway {
            return Ok(());
        }
        let AgentSetRef::At(target) = self.loader.latest_agent_set else {
            return Ok(());
        };
        if self.loader.loaded_agent_set == AgentSetRef::At(target) {
            return Ok(());
        }
        self.loader.loaded_agent_set = AgentSetRef::At(target);
        self.loader.agent_set_generation = self.loader.agent_set_generation.saturating_add(1);
        let generation = self.loader.agent_set_generation;
        self.loader.pending_bundles_remaining = 0;
        self.loader.pending_bundles.clear();
        self.loader.unpublished_modules.clear();
        turn.to(path::<Journal>(()))
            .ask(&ReadArtifact { digest: target.digest() }, &ReadingAgents::AgentSet { generation })?;
        Ok(())
    }

    fn publish_agent_set(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if self.loader.unpublished_modules.is_empty() {
            self.loader.finish_load();
            return self.maybe_load_agent_set(turn);
        }
        self.loader.prepare_publish_queue();
        self.loader.publishing = AgentPublishing::Underway;
        turn.to(path::<Library>(()))
            .ask(&Defaults { modules: Vec::new() }, &OpeningAgentLibrary::PublishActiveAgents)?;
        Ok(())
    }

    fn publish_next_agent_module(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Some(UnpublishedAgentModule { key, module, wasm }) = self.loader.unpublished_modules.pop() else {
            self.loader.publishing = AgentPublishing::Idle;
            self.loader.finish_load();
            return self.maybe_load_agent_set(turn);
        };
        let publish = PublishBytes { modules: vec![wasm] };
        turn.to(path::<Library>(())).ask(&publish, &PublishingAgentModule { key, module })?;
        Ok(())
    }

    fn validate_offered_tools_with_table(
        session_tools: &[ToolSheet],
        colony_tools: &[ToolSheet],
        worker: ProtocolRef<Tooling>,
    ) -> bool {
        if session_tools.is_empty() && colony_tools.is_empty() {
            return false;
        }
        let combined: Vec<ToolSheet> = session_tools.iter().chain(colony_tools.iter()).cloned().collect();
        let mut table = Table::new();
        table.take(combined, worker, MAX_AGENT_TOOLS_PER_AGENT) == Offered::Yes
    }

    fn handle_spawn_request(
        &mut self,
        parent: AgentId,
        spec: SpawnAgentSpec,
        turn: &mut Turn<'_, Self>,
    ) -> Result<ColonyAgentSpawned, Fault> {
        let initial_prompt = spec.initial_prompt.clone();
        match self.roster.spawn_child(parent, spec) {
            Ok(agent_id) => {
                let (depth, lifetime) = match self.roster.get(agent_id) {
                    Some(record) => (record.depth, record.lifetime),
                    None => (0, AgentLifetime::Ephemeral),
                };
                if let InitialPrompt::Text(prompt_text) = initial_prompt {
                    self.cortex_requests
                        .push(CortexRequest::Prompt { agent_id, request: PromptRequest::new(prompt_text) });
                }
                self.reconcile_agent(agent_id, turn)?;
                self.publish_colony_snapshot(turn)?;
                Ok(ColonyAgentSpawned::Spawned { agent_id, depth, lifetime })
            }
            Err(error) => Ok(ColonyAgentSpawned::Refused { reason: text!("{error}") }),
        }
    }

    fn invoke_agent_tool_direct(
        &self,
        agent_id: AgentId,
        tool_name: Str,
        arguments_json: Str,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(offered) = self.offered_by_agent.get(&agent_id) else {
            let result = StageColonyToolResult {
                agent_id,
                tool_name,
                succeeded: false,
                output: Str::from_static("Agent has no live offered tools."),
            };
            turn.to(path::<StageBus>(()))
                .send(&StageBusCommand::ColonyDirective(ColonyDeskDirective::ToolResult(result)))?;
            return Ok(());
        };
        let Some(sheet) = offered
            .colony_tools
            .iter()
            .chain(offered.session_tools.iter())
            .find(|item| item.name == tool_name)
            .cloned()
        else {
            let result = StageColonyToolResult {
                agent_id,
                tool_name: tool_name.clone(),
                succeeded: false,
                output: text!("Agent offers no tool `{tool_name}`."),
            };
            turn.to(path::<StageBus>(()))
                .send(&StageBusCommand::ColonyDirective(ColonyDeskDirective::ToolResult(result)))?;
            return Ok(());
        };
        let json_str = if arguments_json.as_str().trim().is_empty() {
            "{}"
        } else {
            arguments_json.as_str()
        };
        let encoded = match sheet.input.bytes_of(json_str, &mut Budget::new(1 << 20)) {
            Ok(bytes) => bytes,
            Err(error) => {
                let result = StageColonyToolResult {
                    agent_id,
                    tool_name,
                    succeeded: false,
                    output: text!("Invalid tool arguments: {error}"),
                };
                turn.to(path::<StageBus>(()))
                    .send(&StageBusCommand::ColonyDirective(ColonyDeskDirective::ToolResult(result)))?;
                return Ok(());
            }
        };
        let Ok(input_blob) = turn.put(encoded) else {
            let result = StageColonyToolResult {
                agent_id,
                tool_name,
                succeeded: false,
                output: Str::from_static("Engine blob budget refused tool arguments."),
            };
            turn.to(path::<StageBus>(()))
                .send(&StageBusCommand::ColonyDirective(ColonyDeskDirective::ToolResult(result)))?;
            return Ok(());
        };
        let call = Call { tool: sheet.name.clone(), input: input_blob, caller: Caller::Owner };
        let ctx = DirectToolCallContext { agent_id, tool_name: sheet.name, output: sheet.output };
        turn.to(offered.worker).ask(&call, &ctx)?;
        Ok(())
    }
}

#[actor(parent = Anywhere, depends(AgentBus, Journal, Library, AcpSessions, StageBus), spawns(AgentActor))]
impl AgentBridge {
    fn begin(config: AgentBridgeConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        let settings = config.settings;
        turn.to(path::<AgentBus>(())).send(&SubscribeColonyBridge)?;
        turn.to(path::<Journal>(())).send(&Listen)?;
        turn.to(path::<StageBus>(())).send(&SubscribeAgentBridge)?;

        let mut bridge = Self {
            roster: AgentRoster::new(settings.max_depth, settings.ephemeral_archive),
            compaction: settings.compaction,
            circuit_breaker: CircuitBreaker::new(settings.max_autonomous_hops),
            loader: AgentBundleLoader::default(),
            inbox: HumanInbox::new(),
            next_inbox_entry_id: InboxEntryId::new(1),
            next_patch_id: PatchId::new(1),
            offered_by_agent: BTreeMap::new(),
            offered_by_path: BTreeMap::new(),
            colony_revision: 0,
            cortex_requests: Vec::new(),
            project_by_agent: BTreeMap::new(),
            patches: Vec::new(),
            session_scopes: BTreeMap::new(),
            published_kinds: BTreeMap::new(),
            requested_builds: BTreeMap::new(),
            completed_by_tree: BTreeMap::new(),
            failed_builds: BTreeMap::new(),
            branch_commits: BTreeMap::new(),
            commit_trees: BTreeMap::new(),
            branch_trees: BTreeMap::new(),
            reading_commits: BTreeSet::new(),
            live_actors: BTreeMap::new(),
            pending_swaps: BTreeMap::new(),
            failed_swaps: BTreeMap::new(),
            next_hot_swap_id: 1,
            next_spawn_slot: 1,
        };

        bridge.loader.scanning_heads = true;
        let read = ReadEntries { since: Seq::ZERO, limit: HEAD_SCAN_PAGE_ENTRIES };
        turn.to(path::<Journal>(())).ask(&read, &ScanningAgentHeads::ActiveAgents)?;

        bridge.colony_revision = 1;
        let initial_snapshot = ColonySnapshot {
            revision: bridge.colony_revision,
            agents: Vec::new(),
            dispatcher: ColonyWorker::Active(turn.me().protocol::<ColonyDispatcher>()),
        };
        turn.to(path::<AcpSessions>(())).send(&UpdateColonySnapshot { snapshot: initial_snapshot })?;
        let stage_snapshot = bridge.build_stage_colony_snapshot();
        turn.to(path::<StageBus>(())).send(&StageColonySync { snapshot: stage_snapshot })?;

        Ok(bridge)
    }

    /// Registers a new root (depth `0`) agent in the colony supervision tree and spawns its live `AgentActor` when
    /// `ACTIVE_AGENTS` is published.
    #[request]
    fn create_root_agent(
        &mut self,
        cmd: CreateRootAgent,
        turn: &mut Turn<'_, Self>,
    ) -> Result<CreateRootResult, Fault> {
        match self.roster.spawn_root(cmd.spec) {
            Ok(agent_id) => {
                self.reconcile_agent(agent_id, turn)?;
                self.publish_colony_snapshot(turn)?;
                Ok(CreateRootResult::Created { agent_id })
            }
            Err(error) => Ok(CreateRootResult::Refused { error }),
        }
    }

    /// Spawns a child agent under `request.parent` (spoken by [`ColonyDispatcher`] for ACP `spawn_agent`).
    #[request]
    fn colony_spawn_agent(
        &mut self,
        request: ColonySpawnAgent,
        turn: &mut Turn<'_, Self>,
    ) -> Result<ColonyAgentSpawned, Fault> {
        self.handle_spawn_request(request.parent, request.spec, turn)
    }

    /// Receives an ACP session's unforgeable [`ToolScope`] update from [`AcpSessions`] and delivers fresh
    /// [`AgentIdentity`](aethereal_bloomery_agent::AgentIdentity) to the bound agent and its direct children.
    #[tell]
    fn colony_session_scope(&mut self, scope: ColonySessionScope, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        match scope.scope {
            SessionScope::Active(active) => {
                self.session_scopes.insert(scope.agent_id, active);
            }
            SessionScope::Inactive => {
                self.session_scopes.remove(&scope.agent_id);
            }
        }
        self.deliver_identity_and_children(scope.agent_id, turn)
    }

    /// Routes asynchronous mail from an ACP session (spoken by [`ColonyDispatcher`] for ACP `send_mail`).
    #[request]
    fn colony_send_mail(
        &mut self,
        request: ColonySendMail,
        turn: &mut Turn<'_, Self>,
    ) -> Result<ColonyMailSent, Fault> {
        let Some(sender_record) = self.roster.get(request.sender) else {
            return Ok(ColonyMailSent::Refused { reason: text!("unknown sender agent {}", request.sender) });
        };
        if sender_record.is_archived() || sender_record.status == AgentStatus::Paused {
            return Ok(ColonyMailSent::Refused {
                reason: text!("sender agent {} is paused or archived", request.sender),
            });
        }

        let mut mail = request.mail;
        mail.sender = Recipient::Agent(request.sender);
        if mail.sent_at_millis == 0 {
            mail.sent_at_millis = Self::now_millis(turn);
        }

        match request.recipient {
            Recipient::Human => {
                self.append_human_mail_to_inbox(AgentBinding::Bound(request.sender), &mail, turn);
                Ok(ColonyMailSent::Delivered)
            }
            Recipient::Agent(target) => {
                let Some(target_record) = self.roster.get(target) else {
                    return Ok(ColonyMailSent::Refused { reason: text!("unknown target agent {target}") });
                };
                if target_record.is_archived() {
                    return Ok(ColonyMailSent::Refused { reason: text!("target agent {target} is archived") });
                }

                let decision = self.circuit_breaker.record_autonomous_hop(request.sender, target);
                if let CircuitBreakerDecision::Tripped { hops, max_hops, participants } = decision {
                    let _ = self.trigger_circuit_breaker(request.sender, hops, max_hops, &participants, turn)?;
                    return Ok(ColonyMailSent::Refused {
                        reason: text!("autonomous turn circuit breaker tripped ({hops}/{max_hops})"),
                    });
                }

                turn.to(path::<AgentBus>(())).send(&DeliverMail { target, mail })?;
                Ok(ColonyMailSent::Delivered)
            }
        }
    }

    /// Binds a live registered actor path to its durable [`AgentId`] across [`AgentBridge`] and [`AgentBus`].
    #[tell]
    fn bind_actor_path(&mut self, bind: BindAgentActorPath, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if self.roster.bind_actor(bind.agent_id, bind.actor.clone()).is_err() {
            return Ok(());
        }
        turn.to(path::<AgentBus>(())).send(&BindAgentActor { actor: bind.actor.clone(), agent_id: bind.agent_id })?;

        if let Some(tools) = self.offered_by_path.get(&bind.actor).cloned() {
            turn.watch(tools.worker);
            self.offered_by_agent.insert(bind.agent_id, tools);
        }
        self.deliver_identity(bind.agent_id, turn)?;

        self.publish_colony_snapshot(turn)
    }

    /// Binds an ACP [`SessionId`] to `agent_id` and enables the five fixed colony tools in that session.
    #[tell]
    fn bind_session(&mut self, bind: BindAgentSession, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if self.roster.bind_session(bind.agent_id, bind.session.clone()).is_err() {
            return Ok(());
        }
        let cmd = BindSessionColony { session: bind.session, colony: SessionColony::Agent(bind.agent_id) };
        turn.to(path::<AcpSessions>(())).send(&cmd)?;
        Ok(())
    }

    /// Applies a lifecycle control command (`Pause`, `Resume`, `StopTurn`, `Archive`, `Wake`) with subtree cascades.
    #[request]
    fn control_agent(&mut self, cmd: ControlAgent, turn: &mut Turn<'_, Self>) -> Result<ControlAgentResult, Fault> {
        let affected = match cmd.control {
            AgentControl::Pause => self.roster.pause_subtree(cmd.agent_id, cmd.reason),
            AgentControl::Resume => self.roster.resume_subtree(cmd.agent_id),
            AgentControl::StopTurn => self.roster.stop_turn_subtree(cmd.agent_id),
            AgentControl::Archive => self.roster.archive_subtree(cmd.agent_id),
            AgentControl::Wake => {
                if self.roster.get(cmd.agent_id).is_some() {
                    Ok(vec![cmd.agent_id])
                } else {
                    Err(RosterError::UnknownAgent(cmd.agent_id))
                }
            }
        };

        let affected = match affected {
            Ok(ids) => ids,
            Err(error) => return Ok(ControlAgentResult::Refused { error }),
        };

        for &target in &affected {
            turn.to(path::<AgentBus>(())).send(&DeliverControl { target, control: cmd.control })?;
        }
        if cmd.control == AgentControl::Resume {
            self.circuit_breaker.record_human_input();
        }
        self.publish_colony_snapshot(turn)?;

        Ok(ControlAgentResult::Applied { affected })
    }

    /// Selects or unselects an agent, resetting and holding `Done` ephemeral timers while viewed.
    #[tell]
    fn select_agent(&mut self, cmd: SelectAgent, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let now_millis = Self::now_millis(turn);
        if let Ok(Some((released, deadline_millis))) = self.roster.select_agent(cmd.selected, now_millis) {
            self.schedule_ephemeral_sweep(released, deadline_millis, turn)?;
        }
        Ok(())
    }

    /// Promotes an ephemeral agent to [`AgentLifetime::Persistent`] (`Keep`).
    #[tell]
    fn keep_agent(&mut self, cmd: KeepAgent, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if self.roster.keep_agent(cmd.agent_id).is_ok() {
            self.publish_colony_snapshot(turn)?;
        }
        Ok(())
    }

    /// Restores an archived agent as [`AgentLifetime::Persistent`].
    #[request]
    fn restore_agent(&mut self, cmd: RestoreAgent, turn: &mut Turn<'_, Self>) -> Result<RestoreAgentResult, Fault> {
        match self.roster.restore_agent(cmd.agent_id, cmd.restore_subtree) {
            Ok(agents) => {
                for &id in &agents {
                    self.reconcile_agent(id, turn)?;
                }
                self.publish_colony_snapshot(turn)?;
                Ok(RestoreAgentResult::Restored { agents })
            }
            Err(error) => Ok(RestoreAgentResult::Refused { error }),
        }
    }

    /// Updates mutable `(model, effort)` within an agent's locked provider and forwards live ACP session config.
    #[request]
    fn update_agent_model(
        &mut self,
        cmd: UpdateAgentModel,
        turn: &mut Turn<'_, Self>,
    ) -> Result<UpdateAgentModelResult, Fault> {
        if let Err(error) =
            self.roster.update_model_and_effort(cmd.agent_id, &cmd.provider, cmd.model.clone(), cmd.effort)
        {
            return Ok(UpdateAgentModelResult::Refused { error });
        }

        if let Some(CortexSession::Attached(session)) =
            self.roster.get(cmd.agent_id).map(|record| record.session.clone())
        {
            if let ModelUpdate::Set(model) = cmd.model {
                let set = SetSessionConfig { session: session.clone(), config: SessionConfig::Model(model) };
                turn.to(path::<AcpSessions>(())).send(&set)?;
            }
            if let EffortUpdate::Set(effort) = cmd.effort {
                let set = SetSessionConfig { session, config: SessionConfig::ThoughtLevel(effort) };
                turn.to(path::<AcpSessions>(())).send(&set)?;
            }
        }

        Ok(UpdateAgentModelResult::Updated)
    }

    /// Opens a local `codeBranch` on a persistent agent (rejected on ephemeral agents) and reconciles live actors.
    #[request]
    fn open_code_branch(
        &mut self,
        cmd: OpenCodeBranch,
        turn: &mut Turn<'_, Self>,
    ) -> Result<OpenCodeBranchResult, Fault> {
        match open_code_branch(&mut self.roster, cmd.agent_id, cmd.branch) {
            Ok(()) => {
                self.clear_failed_swaps_subtree(cmd.agent_id);
                self.reconcile_all_agents(turn)?;
                self.publish_colony_snapshot(turn)?;
                Ok(OpenCodeBranchResult::Opened)
            }
            Err(error) => Ok(OpenCodeBranchResult::Refused { error }),
        }
    }

    /// Promotes `cmd.agent_id`'s local `codeBranch` strictly monotonically without skipping any code-owning ancestor.
    #[request]
    fn promote_code_branch(
        &mut self,
        cmd: PromoteCodeBranch,
        turn: &mut Turn<'_, Self>,
    ) -> Result<PromoteCodeBranchResult, Fault> {
        let plan = match plan_code_promotion(&self.roster, cmd.agent_id, &cmd.requested_target) {
            Ok(plan) => plan,
            Err(error) => return Ok(PromoteCodeBranchResult::Refused { error }),
        };

        if let Err(error) = complete_code_promotion(&mut self.roster, cmd.agent_id) {
            return Ok(PromoteCodeBranchResult::Refused { error });
        }

        match &plan.target {
            PromotionTarget::AncestorBranch { .. } => Ok(PromoteCodeBranchResult::PromotedToAncestor { plan }),
            PromotionTarget::HumanInboxEngineMain => {
                let patch_id = self.alloc_patch_id();
                let inbox_entry_id = self.alloc_inbox_entry_id();
                let link = match cmd.patch_ref {
                    PromotionPatchRef::Staged(patch_ref) => {
                        DataLink::for_patch(patch_ref, cmd.diff_blob, cmd.summary.clone())
                    }
                    PromotionPatchRef::Unstaged => DataLink::for_kind::<Patch>(cmd.diff_blob, cmd.summary.clone()),
                };
                let body = text!(
                    "Promote `{}` into `{}` (patch {patch_id}, {} verifying build(s)).",
                    plan.source_branch.to_ref_name(),
                    HeadRef::EngineMain.to_ref_name(),
                    cmd.build_ids.len()
                );
                self.inbox.push(InboxEntry {
                    id: inbox_entry_id,
                    kind: InboxEntryKind::Patch,
                    sender: Recipient::Agent(cmd.agent_id),
                    title: cmd.summary,
                    body,
                    attachments: vec![link],
                    created_at_millis: Self::now_millis(turn),
                    read: false,
                    resolved: false,
                });

                Ok(PromoteCodeBranchResult::SubmittedToHumanInbox { plan, inbox_entry_id, patch_id })
            }
        }
    }

    /// Records a `codeBranch` build outcome, retaining last-known-good `.wasm` and posting `CompileError` on failure.
    #[request]
    fn record_code_build(
        &mut self,
        cmd: RecordCodeBuild,
        turn: &mut Turn<'_, Self>,
    ) -> Result<RecordCodeBuildResult, Fault> {
        match cmd.outcome {
            CodeBuildResult::Succeeded { wasm } => {
                if let Err(error) = record_good_wasm(&mut self.roster, cmd.agent_id, wasm) {
                    return Ok(RecordCodeBuildResult::Refused { error });
                }
                self.publish_colony_snapshot(turn)?;
                Ok(RecordCodeBuildResult::RecordedGood { wasm })
            }
            CodeBuildResult::Failed { source_branch, diagnostic, attachment } => {
                let entry_id = self.alloc_inbox_entry_id();
                let report = match record_compile_failure(
                    &mut self.roster,
                    cmd.agent_id,
                    &source_branch,
                    diagnostic,
                    Self::now_millis(turn),
                    entry_id,
                    attachment,
                ) {
                    Ok(report) => report,
                    Err(error) => return Ok(RecordCodeBuildResult::Refused { error }),
                };
                self.inbox.push(report.inbox_entry.clone());
                self.publish_colony_snapshot(turn)?;
                Ok(RecordCodeBuildResult::RolledBack { report })
            }
        }
    }

    /// Delivers human mail to `cmd.target` and resets the autonomous turn circuit breaker.
    #[tell]
    fn send_human_mail(&mut self, cmd: SendHumanMail, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.circuit_breaker.record_human_input();
        let mut mail = cmd.mail;
        mail.sender = Recipient::Human;
        if mail.sent_at_millis == 0 {
            mail.sent_at_millis = Self::now_millis(turn);
        }
        turn.to(path::<AgentBus>(())).send(&DeliverMail { target: cmd.target, mail })?;
        Ok(())
    }

    /// Forwards a completed LLM cortex turn to `cmd.target` through `AgentBus`.
    #[tell]
    fn forward_turn_done(&mut self, cmd: ForwardTurnDone, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        turn.to(path::<AgentBus>(())).send(&DeliverTurnDone { target: cmd.target, done: cmd.done })?;
        Ok(())
    }

    /// Marks one `HumanInbox` entry as read.
    #[tell]
    fn mark_inbox_read(&mut self, cmd: MarkInboxEntryRead, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if self.inbox.mark_read(cmd.entry_id) {
            self.publish_colony_snapshot(turn)?;
        }
        Ok(())
    }

    /// Marks one `HumanInbox` entry as resolved.
    #[tell]
    fn resolve_inbox_entry(&mut self, cmd: ResolveInboxEntry, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if self.inbox.resolve(cmd.entry_id) {
            self.publish_colony_snapshot(turn)?;
        }
        Ok(())
    }

    /// Handles typed colony actions forwarded from Desk and `ViewerBridge` through `StageBus` (Bloomery ADR-0005,
    /// ADR-0006, ADR-0007).
    #[tell]
    #[allow(clippy::too_many_lines, reason = "dispatches all typed StageColonyAction variants in one match")]
    fn on_stage_colony_action(&mut self, action: StageColonyAction, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        match action {
            StageColonyAction::CreateAgent { project, label, archetype, provider, model, lifetime } => {
                let profile = AgentProfileName::parse(provider.as_str())
                    .or_else(|_| AgentProfileName::parse("agy"))
                    .expect("fallback ACP profile name is valid");
                let mut spec = RootAgentSpec::persistent_default(label, profile);
                spec.lifetime = lifetime;
                if let Some(kind) = archetype {
                    spec.archetype = kind;
                }
                if !model.is_empty() {
                    spec.model = ModelId::parse(model.as_str())
                        .map_or(ModelSelection::ProviderDefault, ModelSelection::Explicit);
                }
                if let Ok(agent_id) = self.roster.spawn_root(spec) {
                    self.project_by_agent.insert(agent_id, project);
                    self.reconcile_agent(agent_id, turn)?;
                    self.publish_colony_snapshot(turn)?;
                }
            }
            StageColonyAction::KeepAgent { agent_id } => {
                if self.roster.keep_agent(agent_id).is_ok() {
                    self.publish_colony_snapshot(turn)?;
                }
            }
            StageColonyAction::RestoreAgent { agent_id, restore_subtree } => {
                if let Ok(restored) = self.roster.restore_agent(agent_id, restore_subtree) {
                    for id in restored {
                        self.reconcile_agent(id, turn)?;
                    }
                    self.publish_colony_snapshot(turn)?;
                }
            }
            StageColonyAction::ControlAgent { agent_id, control, reason } => {
                let reason = reason.unwrap_or_else(Str::empty);
                let affected = match control {
                    AgentControl::Pause => self.roster.pause_subtree(agent_id, reason),
                    AgentControl::Resume => self.roster.resume_subtree(agent_id),
                    AgentControl::StopTurn => self.roster.stop_turn_subtree(agent_id),
                    AgentControl::Archive => self.roster.archive_subtree(agent_id),
                    AgentControl::Wake => {
                        if self.roster.get(agent_id).is_some() {
                            Ok(vec![agent_id])
                        } else {
                            Err(RosterError::UnknownAgent(agent_id))
                        }
                    }
                };
                if let Ok(ids) = affected {
                    for &target in &ids {
                        turn.to(path::<AgentBus>(())).send(&DeliverControl { target, control })?;
                    }
                    if control == AgentControl::Resume {
                        self.circuit_breaker.record_human_input();
                    }
                    self.publish_colony_snapshot(turn)?;
                }
            }
            StageColonyAction::SelectAgent { agent_id } => {
                let now_millis = Self::now_millis(turn);
                let selected = SelectedAgent::from_option(agent_id);
                if let Ok(Some((released, deadline_millis))) = self.roster.select_agent(selected, now_millis) {
                    self.schedule_ephemeral_sweep(released, deadline_millis, turn)?;
                }
                self.publish_colony_snapshot(turn)?;
            }
            StageColonyAction::OpenCodeBranch { agent_id, branch } => {
                if open_code_branch(&mut self.roster, agent_id, branch).is_ok() {
                    self.publish_colony_snapshot(turn)?;
                }
            }
            StageColonyAction::ResetCodeBranch { agent_id } => {
                if reset_code_branch(&mut self.roster, agent_id).is_ok() {
                    self.publish_colony_snapshot(turn)?;
                }
            }
            StageColonyAction::PromoteCodeBranch { agent_id, summary, diff_text, diff_blob, build_ids } => {
                if diff_text.as_str().trim().is_empty() {
                    return Ok(());
                }
                if let Ok(plan) = plan_code_promotion(&self.roster, agent_id, &PromotionTargetRequest::Automatic) {
                    let target = plan.target.clone();
                    let source_branch = plan.source_branch.clone();
                    let already_pending = self.patches.iter().any(|existing| {
                        existing.patch.author == agent_id && existing.patch.source_branch == source_branch
                    });
                    if already_pending {
                        return Ok(());
                    }
                    if complete_code_promotion(&mut self.roster, agent_id).is_ok() {
                        if matches!(target, PromotionTarget::HumanInboxEngineMain) {
                            let patch_id = self.alloc_patch_id();
                            let entry_id = self.alloc_inbox_entry_id();
                            let patch = Patch {
                                patch_id,
                                author: agent_id,
                                source_branch,
                                target_branch: HeadRef::EngineMain,
                                summary: summary.clone(),
                                diff_blob,
                                build_ids,
                                review_card: PatchReviewCard::Absent,
                                sabi_evidence: Vec::new(),
                                preview_wasm: PatchPreviewWasm::Absent,
                            };
                            let label = text!("Patch #{}", patch_id.raw());
                            let link = DataLink::for_kind::<Patch>(diff_blob, label);
                            self.inbox.push(InboxEntry {
                                id: entry_id,
                                kind: InboxEntryKind::Patch,
                                sender: Recipient::Agent(agent_id),
                                title: summary,
                                body: Str::from_static("Local codeBranch promotion ready for review."),
                                attachments: vec![link],
                                created_at_millis: Self::now_millis(turn),
                                read: false,
                                resolved: false,
                            });
                            self.patches.retain(|existing| existing.patch.patch_id != patch_id);
                            self.patches.push(LoadPatch {
                                patch,
                                diff_text,
                                cost: None,
                                attention: None,
                                review_cards: Vec::new(),
                            });
                        }
                        self.publish_colony_snapshot(turn)?;
                    }
                }
            }
            StageColonyAction::HotSwapCodeBranch { agent_id } => {
                let mut changed = false;
                if let Some(record) = self.roster.get_mut(agent_id) {
                    if matches!(record.code_source, CodeSource::Branch(_)) {
                        record.status = AgentStatus::Reflex;
                        record.status_detail = Str::from_static("hot-swapped codeBranch");
                        changed = true;
                    }
                }
                if changed {
                    self.publish_colony_snapshot(turn)?;
                }
            }
            StageColonyAction::SendHumanMail { target, body } => {
                self.circuit_breaker.record_human_input();
                let mut mail = AgentMail::new(Recipient::Human, body);
                mail.sender = Recipient::Human;
                turn.to(path::<AgentBus>(())).send(&DeliverMail { target, mail })?;
                self.publish_colony_snapshot(turn)?;
            }
            StageColonyAction::InvokeAgentTool { agent_id, tool_name, arguments_json } => {
                self.invoke_agent_tool_direct(agent_id, tool_name, arguments_json, turn)?;
            }
            StageColonyAction::MarkInboxRead { entry_id } => {
                if self.inbox.mark_read(entry_id) {
                    self.publish_colony_snapshot(turn)?;
                }
            }
            StageColonyAction::ResolveInboxEntry { entry_id } => {
                if self.inbox.resolve(entry_id) {
                    self.publish_colony_snapshot(turn)?;
                }
            }
            StageColonyAction::ResolvePatch { patch_id } => {
                let matching_diff_blob =
                    self.patches.iter().find(|p| p.patch.patch_id == patch_id).map(|p| p.patch.diff_blob);
                let mut changed = false;
                if let Some(diff_blob) = matching_diff_blob {
                    for entry in &mut self.inbox.entries {
                        let matches_patch = entry.kind == InboxEntryKind::Patch
                            && entry.attachments.iter().any(|link| link.is_kind::<Patch>() && link.blob == diff_blob);
                        if matches_patch && !entry.resolved {
                            entry.read = true;
                            entry.resolved = true;
                            changed = true;
                        }
                    }
                }
                let prev_len = self.patches.len();
                self.patches.retain(|p| p.patch.patch_id != patch_id);
                if changed || self.patches.len() != prev_len {
                    self.publish_colony_snapshot(turn)?;
                }
            }
            StageColonyAction::UpdateSettings {
                max_spawn_depth,
                max_autonomous_hops,
                ephemeral_auto_archive_seconds,
                compact_after_tokens,
                idle_hibernate_seconds,
            } => {
                self.roster.set_max_depth(u16::from(max_spawn_depth));
                self.circuit_breaker.set_max_autonomous_hops(max_autonomous_hops);
                let policy = match ephemeral_auto_archive_seconds {
                    Some(seconds) => EphemeralArchivePolicy::AfterSeconds(seconds),
                    None => EphemeralArchivePolicy::Manual,
                };
                self.roster.set_ephemeral_policy(policy);
                if let Some(tokens) = compact_after_tokens {
                    self.compaction.default_policy.compact_after_tokens = u64::from(tokens);
                }
                if let Some(seconds) = idle_hibernate_seconds {
                    self.compaction.default_policy.idle_hibernate_seconds = seconds;
                }
                self.publish_colony_snapshot(turn)?;
            }
        }
        Ok(())
    }

    /// Sweeps any expired unselected `Done` ephemeral agents immediately at the current engine clock time.
    #[tell]
    fn sweep_ephemeral(&mut self, _: SweepEphemeralArchives, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let archived = self.roster.sweep_ephemeral_archives(Self::now_millis(turn));
        if !archived.is_empty() {
            self.deliver_archive_controls(&archived, turn)?;
            self.publish_colony_snapshot(turn)?;
        }
        Ok(())
    }

    /// Returns the authoritative [`HumanInbox`].
    #[request]
    fn read_inbox(&mut self, _: ReadColonyInbox) -> Result<HumanInbox, Fault> {
        Ok(self.inbox.clone())
    }

    /// Resolves effective `codeBranch` inheritance and strictly monotonic promotion target for `query.agent_id`.
    #[request]
    fn query_code_inheritance(&mut self, query: QueryCodeInheritance) -> Result<CodeInheritance, Fault> {
        let effective_source = match effective_code_source(&self.roster, query.agent_id) {
            Ok(source) => source,
            Err(error) => return Ok(CodeInheritance::Refused { error }),
        };
        let promotion_target = match nearest_code_ancestor(&self.roster, query.agent_id) {
            Ok(target) => target,
            Err(error) => return Ok(CodeInheritance::Refused { error }),
        };
        let last_known_good_wasm =
            self.roster.get(query.agent_id).map_or(KnownGoodWasm::None, |record| record.last_known_good_wasm);

        Ok(CodeInheritance::Resolved { effective_source, promotion_target, last_known_good_wasm })
    }

    /// Returns a full read-only snapshot of the colony host runtime state.
    #[request]
    fn query_state(&mut self, _: QueryColonyState) -> Result<ColonyStateSnapshot, Fault> {
        Ok(ColonyStateSnapshot {
            agents: self.roster.iter().cloned().collect(),
            selected: self.roster.selected(),
            inbox: self.inbox.clone(),
            deployed_agents: self.loader.deployed_agents.clone(),
            published_bundle_keys: self.loader.published_modules.keys().copied().collect(),
            circuit_breaker_hops: self.circuit_breaker.consecutive_hops(),
            circuit_breaker_tripped: self.circuit_breaker.is_tripped(),
            cortex_requests: self.cortex_requests.clone(),
        })
    }

    /// Handles outbound colony events emitted by [`AgentBus`].
    #[tell]
    fn on_bus_event(&mut self, event: AgentBusEvent, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        match event {
            AgentBusEvent::Registered { actor, agent_id, .. } => {
                let resolved = agent_id.agent_id().or_else(|| self.roster.find_by_actor_path(&actor));
                if let Some(id) = resolved {
                    let _ = self.roster.bind_actor(id, actor.clone());
                    if let Some(tools) = self.offered_by_path.get(&actor).cloned() {
                        self.offered_by_agent.insert(id, tools);
                    }
                    self.publish_colony_snapshot(turn)?;
                }
                Ok(())
            }
            AgentBusEvent::PromptRequested { actor, agent_id, request } => {
                let Some(id) = agent_id.agent_id().or_else(|| self.roster.find_by_actor_path(&actor)) else {
                    return Ok(());
                };
                let _ = self.roster.report_status(id, AgentStatus::Thinking, Str::empty(), Self::now_millis(turn));
                self.cortex_requests.push(CortexRequest::Prompt { agent_id: id, request });
                self.publish_colony_snapshot(turn)
            }
            AgentBusEvent::InterruptRequested { actor, agent_id } => {
                let Some(id) = agent_id.agent_id().or_else(|| self.roster.find_by_actor_path(&actor)) else {
                    return Ok(());
                };
                self.cortex_requests.push(CortexRequest::Interrupt { agent_id: id });
                Ok(())
            }
            AgentBusEvent::CompactRequested { actor, agent_id } => {
                let Some(id) = agent_id.agent_id().or_else(|| self.roster.find_by_actor_path(&actor)) else {
                    return Ok(());
                };
                let _policy =
                    self.roster.get(id).map(|record| self.compaction.policy_for(record.provider(), &record.model));
                self.cortex_requests.push(CortexRequest::Compact { agent_id: id });
                Ok(())
            }
            AgentBusEvent::HibernateRequested { actor, agent_id } => {
                let Some(id) = agent_id.agent_id().or_else(|| self.roster.find_by_actor_path(&actor)) else {
                    return Ok(());
                };
                let _ = self.roster.report_status(id, AgentStatus::Resting, Str::empty(), Self::now_millis(turn));
                self.cortex_requests.push(CortexRequest::Hibernate { agent_id: id });
                if let Some(CortexSession::Attached(session)) = self.roster.get(id).map(|record| record.session.clone())
                {
                    turn.to(path::<AcpSessions>(())).send(&HibernateSession { session })?;
                }
                self.publish_colony_snapshot(turn)
            }
            AgentBusEvent::PathMailSent { .. } => Ok(()),
            AgentBusEvent::MailSent { actor, sender_id, recipient, mail } => {
                let resolved_sender = match sender_id {
                    AgentBinding::Bound(id) => AgentBinding::Bound(id),
                    AgentBinding::Unbound => {
                        self.roster.find_by_actor_path(&actor).map_or(AgentBinding::Unbound, AgentBinding::Bound)
                    }
                };
                match recipient {
                    Recipient::Human => {
                        self.append_human_mail_to_inbox(resolved_sender, &mail, turn);
                    }
                    Recipient::Agent(target) => {
                        if let AgentBinding::Bound(sender) = resolved_sender {
                            let decision = self.circuit_breaker.record_autonomous_hop(sender, target);
                            if let CircuitBreakerDecision::Tripped { hops, max_hops, participants } = decision {
                                let _ = self.trigger_circuit_breaker(sender, hops, max_hops, &participants, turn)?;
                            }
                        }
                    }
                }
                Ok(())
            }
            AgentBusEvent::ToolsChanged { actor, agent_id, revision, session_tools, colony_tools, worker } => {
                let resolved = agent_id.agent_id().or_else(|| self.roster.find_by_actor_path(&actor));
                match worker {
                    ToolsEndpoint::Offered(worker_ref)
                        if Self::validate_offered_tools_with_table(&session_tools, &colony_tools, worker_ref) =>
                    {
                        turn.watch(worker_ref);
                        let entry = OfferedToolsEntry { revision, session_tools, colony_tools, worker: worker_ref };
                        self.offered_by_path.insert(actor.clone(), entry.clone());
                        if let Some(id) = resolved {
                            let is_current = self
                                .roster
                                .get(id)
                                .and_then(|r| r.actor_path.actor_path())
                                .is_none_or(|path| *path == actor);
                            if is_current {
                                self.offered_by_agent.insert(id, entry);
                            }
                        }
                    }
                    ToolsEndpoint::Offered(_) | ToolsEndpoint::Withdrawn => {
                        self.offered_by_path.remove(&actor);
                        if let Some(id) = resolved {
                            let is_current = self.roster.get(id).is_some_and(|r| r.actor_path.matches(&actor));
                            if is_current {
                                self.offered_by_agent.remove(&id);
                            }
                        }
                    }
                }
                self.publish_colony_snapshot(turn)
            }
            AgentBusEvent::ToolsRefused { actor, agent_id, reason } => {
                turn.log(Level::Warn, format_args!("agent {agent_id:?} at {actor} had tool offer refused: {reason}"));
                Ok(())
            }
            AgentBusEvent::SpawnRequested { actor, parent_id, spec } => {
                let Some(parent) = parent_id.agent_id().or_else(|| self.roster.find_by_actor_path(&actor)) else {
                    return Ok(());
                };
                let outcome = self.handle_spawn_request(parent, spec, turn)?;
                if let ColonyAgentSpawned::Refused { reason } = outcome {
                    turn.log(Level::Warn, format_args!("spawn request from {parent} refused: {reason}"));
                }
                Ok(())
            }
            AgentBusEvent::TimerScheduled { actor, agent_id, delay_millis, token } => {
                let Some(id) = agent_id.agent_id().or_else(|| self.roster.find_by_actor_path(&actor)) else {
                    return Ok(());
                };
                let until = turn.now() + Duration::from_millis(delay_millis);
                turn.run(&Sleep { until }, &BridgeTimer::AgentWakeup { agent_id: id, token })?;
                Ok(())
            }
            AgentBusEvent::StatusReported { actor, agent_id, status, detail } => {
                let Some(id) = agent_id.agent_id().or_else(|| self.roster.find_by_actor_path(&actor)) else {
                    return Ok(());
                };
                let now_millis = Self::now_millis(turn);
                if let Ok(Some(deadline_millis)) = self.roster.report_status(id, status, detail, now_millis) {
                    self.schedule_ephemeral_sweep(id, deadline_millis, turn)?;
                }
                self.publish_colony_snapshot(turn)
            }
            AgentBusEvent::CodeSourceChanged { actor, agent_id, source } => {
                let Some(id) = agent_id.agent_id().or_else(|| self.roster.find_by_actor_path(&actor)) else {
                    return Ok(());
                };
                let applied = match source {
                    CodeSource::Inherit => reset_code_branch(&mut self.roster, id),
                    CodeSource::Branch(head) => open_code_branch(&mut self.roster, id, head),
                };
                if let Err(error) = applied {
                    turn.log(Level::Warn, format_args!("agent {id} code source change refused: {error}"));
                    return Ok(());
                }
                self.clear_failed_swaps_subtree(id);
                self.publish_colony_snapshot(turn)?;
                self.start_head_scan(turn)?;
                self.reconcile_all_agents(turn)
            }
            AgentBusEvent::Unregistered { actor, agent_id } => {
                let resolved = agent_id.agent_id().or_else(|| self.roster.find_by_actor_path(&actor));
                self.offered_by_path.remove(&actor);
                if let Some(id) = resolved {
                    let is_current = self.roster.get(id).is_some_and(|r| r.actor_path.matches(&actor));
                    if is_current {
                        let _ = self.roster.unbind_actor_path(&actor);
                        self.offered_by_agent.remove(&id);
                        if self.live_actors.get(&id).is_some_and(|live| live.path == actor) {
                            self.live_actors.remove(&id);
                        }
                    }
                }
                self.publish_colony_snapshot(turn)
            }
        }
    }

    /// Journal advanced: scan new entries for [`ACTIVE_AGENTS`] head moves.
    #[tell]
    fn on_journal_advanced(&mut self, _: Advanced, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.start_head_scan(turn)
    }

    /// Processes a page of journal entries looking for [`ACTIVE_AGENTS`], branch heads, and Sabi builds.
    #[answer]
    fn on_heads_scanned(
        &mut self,
        (answered, ScanningAgentHeads::ActiveAgents): (Answered<EntriesRead>, ScanningAgentHeads),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        self.loader.scanning_heads = false;
        let Answered::Yes(EntriesRead::Read { entries: entries_blob, head }) = answered else {
            return Ok(());
        };

        let mut budget = Budget::new(AGENT_JOURNAL_DECODE_BUDGET_BYTES);
        let entries: Vec<Entry> = from_bytes(turn.read(&entries_blob), &mut budget).unwrap_or_default();
        let mut commits_to_read = Vec::new();
        let mut reactive_changed = false;
        for entry in &entries {
            if self.ingest_journal_entry(entry, &mut commits_to_read) {
                reactive_changed = true;
            }
        }
        for commit in commits_to_read {
            turn.to(path::<Journal>(()))
                .ask(&ReadArtifact { digest: commit.digest() }, &ReadingAgents::BranchCommit { commit })?;
        }

        if self.loader.scanned_seq < head && !entries.is_empty() {
            return self.start_head_scan(turn);
        }

        self.maybe_load_agent_set(turn)?;
        if reactive_changed {
            self.reconcile_all_agents(turn)?;
        }
        Ok(())
    }

    /// Processes `Journal::ReadArtifact` replies while loading [`AgentSet`], its `.wasm` bundles, branch commits, or
    /// candidate reactive-swap `.wasm` builds.
    #[answer]
    fn on_agents_read(
        &mut self,
        (answered, context): (Answered<ArtifactRead>, ReadingAgents),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        match context {
            ReadingAgents::AgentSet { generation } => {
                if generation != self.loader.agent_set_generation {
                    return Ok(());
                }
                let Answered::Yes(ArtifactRead::Found { payload, .. }) = answered else {
                    return Ok(());
                };
                let mut budget = Budget::new(AGENT_JOURNAL_DECODE_BUDGET_BYTES);
                let Ok(agent_set) = from_bytes::<AgentSet>(turn.read(&payload), &mut budget) else {
                    return Ok(());
                };
                if agent_set.bundles.is_empty() {
                    self.loader.finish_load();
                    return Ok(());
                }

                self.loader.pending_bundles_remaining = u32::try_from(agent_set.bundles.len()).unwrap_or(u32::MAX);
                self.loader.pending_bundles.clear();
                for (key, blob_ref) in agent_set.bundles {
                    let read = ReadArtifact { digest: blob_ref.digest() };
                    let ctx = ReadingAgents::AgentBundle { generation, key, module: blob_ref };
                    turn.to(path::<Journal>(())).ask(&read, &ctx)?;
                }
                Ok(())
            }
            ReadingAgents::AgentBundle { generation, key, module } => {
                if generation != self.loader.agent_set_generation {
                    return Ok(());
                }
                if let Answered::Yes(ArtifactRead::Found { payload, .. }) = answered {
                    if let Err(error) = self.loader.keep_bundle(key, module, &payload, turn) {
                        turn.log(Level::Warn, format_args!("agent bundle `{key}` rejected: {error}"));
                    }
                }
                self.loader.pending_bundles_remaining = self.loader.pending_bundles_remaining.saturating_sub(1);
                if self.loader.pending_bundles_remaining == 0 {
                    return self.publish_agent_set(turn);
                }
                Ok(())
            }
            ReadingAgents::BranchCommit { commit } => {
                self.reading_commits.remove(&commit);
                let Answered::Yes(ArtifactRead::Found { payload, .. }) = answered else {
                    return Ok(());
                };
                let mut budget = Budget::new(AGENT_JOURNAL_DECODE_BUDGET_BYTES);
                let Ok(decoded) = from_bytes::<Commit>(turn.read(&payload), &mut budget) else {
                    return Ok(());
                };
                self.commit_trees.insert(commit, decoded.tree);
                let mut updated = false;
                for (&symbol, &head_commit) in &self.branch_commits {
                    if head_commit == commit {
                        self.branch_trees.insert(symbol, decoded.tree);
                        updated = true;
                    }
                }
                if updated {
                    self.reconcile_all_agents(turn)?;
                }
                Ok(())
            }
            ReadingAgents::ReactiveSwapArtifact { swap_id } => {
                self.finish_reactive_swap_artifact_read(swap_id, answered, turn)
            }
        }
    }

    /// `Library` finished default `Code` publishing and is ready to accept `PublishBytes` groups.
    #[answer]
    fn on_library_opened(
        &mut self,
        (answered, context): (Answered<Defaulted>, OpeningAgentLibrary),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        if let OpeningAgentLibrary::HotSwap { swap_id } = context {
            return self.finish_reactive_swap_library_ready(swap_id, answered, turn);
        }
        if !matches!(answered, Answered::Yes(Defaulted::Taken { .. })) {
            turn.log(Level::Error, format_args!("deployed agents were not published: {answered:?}"));
            self.loader.unpublished_modules.clear();
        }
        self.publish_next_agent_module(turn)
    }

    /// Handles the outcome of publishing one agent `.wasm` bundle group to `Library`, spawning any pending `Inherit`
    /// agents once their archetype kind is published.
    #[answer]
    fn on_agent_module_published(
        &mut self,
        (answered, PublishingAgentModule { key, module }): (Answered<BytesPublished>, PublishingAgentModule),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        if let Answered::Yes(BytesPublished::Published { made, .. }) = answered {
            let mut budget = Budget::new(AGENT_JOURNAL_DECODE_BUDGET_BYTES);
            if let Ok(modules) = from_bytes::<Vec<MadeModule>>(turn.read(&made), &mut budget) {
                for made_module in modules {
                    for kind in made_module.kinds {
                        self.published_kinds.insert(kind, module);
                    }
                }
            }
            self.loader.mark_published(key, module);
            self.reconcile_all_agents(turn)?;
            self.publish_colony_snapshot(turn)?;
        } else {
            turn.log(Level::Warn, format_args!("agent bundle `{key}` was not published: {answered:?}"));
        }
        self.publish_next_agent_module(turn)
    }

    /// Handles non-blocking [`Sleep`] wakeups for both `ScheduleSelf` agent timers and ephemeral auto-archive sweeps.
    #[answer]
    fn on_timer_elapsed(
        &mut self,
        (answered, timer): (Answered<Slept>, BridgeTimer),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        if !matches!(answered, Answered::Yes(_)) {
            return Ok(());
        }
        match timer {
            BridgeTimer::AgentWakeup { agent_id, token } => {
                let active = self
                    .roster
                    .get(agent_id)
                    .is_some_and(|record| record.is_active() && record.status != AgentStatus::Paused);
                if active {
                    turn.to(path::<AgentBus>(())).send(&DeliverTimer { target: agent_id, token })?;
                }
                Ok(())
            }
            BridgeTimer::EphemeralArchiveSweep { .. } => {
                let archived = self.roster.sweep_ephemeral_archives(Self::now_millis(turn));
                if !archived.is_empty() {
                    self.deliver_archive_controls(&archived, turn)?;
                    self.publish_colony_snapshot(turn)?;
                }
                Ok(())
            }
        }
    }

    /// Cleans up offered tools when a watched agent [`Tooling`] worker terminates.
    #[ended]
    fn on_ended(&mut self, ended: Ended, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let ended_id = ended.actor().id();
        let mut changed = false;
        self.live_actors.retain(|_, live| live.actor.id() != ended_id);
        self.offered_by_agent.retain(|_, entry| {
            let keep = entry.worker.id() != ended_id;
            if !keep {
                changed = true;
            }
            keep
        });
        self.offered_by_path.retain(|_, entry| entry.worker.id() != ended_id);
        if changed {
            self.publish_colony_snapshot(turn)?;
        }
        Ok(())
    }

    /// Delivers the answer of a direct `0`-token `/` tool call back to `Desk` through `StageBus`.
    #[answer]
    #[allow(clippy::unused_self, reason = "actor answer handler takes &mut self")]
    fn on_direct_tool_called(
        &mut self,
        (answered, ctx): (Answered<Called>, DirectToolCallContext),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let (succeeded, output) = match answered {
            Answered::Yes(Called::Output(bytes)) => match &ctx.output {
                Output::Value(schema) | Output::ValueOrImage(schema) => {
                    let raw = turn.read(&bytes);
                    match to_json(schema, raw, &mut Budget::new(1 << 20)) {
                        Ok(json) => (true, Str::from_owned(json)),
                        Err(error) => (false, text!("Output decode failed: {error}")),
                    }
                }
                Output::Json | Output::JsonOrImage => {
                    let raw = turn.read(&bytes);
                    (true, Str::copy_str(&String::from_utf8_lossy(raw)))
                }
                Output::Image => (true, Str::from_static("<image output>")),
            },
            Answered::Yes(Called::Image { text, .. }) => (true, text),
            Answered::Yes(Called::Refused(reason)) => (false, reason),
            Answered::No(why) => (false, text!("Tool call did not answer: {why:?}")),
        };
        let result = StageColonyToolResult { agent_id: ctx.agent_id, tool_name: ctx.tool_name, succeeded, output };
        turn.to(path::<StageBus>(()))
            .send(&StageBusCommand::ColonyDirective(ColonyDeskDirective::ToolResult(result)))?;
        Ok(())
    }

    /// Spawns and binds the locked candidate `#[agent]` actor once `Library::StageBytes` finishes.
    #[answer]
    fn on_hot_swap_staged(
        &mut self,
        (answered, HotSwapStaging { swap_id }): (Answered<BytesStaged>, HotSwapStaging),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        self.finish_reactive_swap_staged(swap_id, answered, turn)
    }
}

impl<H: Host> Bootstrap<H> for AgentBridge {
    const SECTION: &'static str = "agent_bridge";
    type Settings = ();
    type Needs = ();
    type Provides = ();

    async fn bootstrap((): (), (): (), cx: &mut Bootstrapping<'_, H, Self>) -> Result<(), Unbuilt> {
        cx.begin(&(), AgentBridgeConfig::default())?;
        Ok(())
    }
}
