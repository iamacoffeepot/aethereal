//! Host colony runtime actor (`ColonyRuntime`) bridging `AgentBus`, [`Colony`], Views (`GenesisView`, `BranchView`,
//! `BuildView`, `AgentView`), `Library`, `AcpSessions`, and `StageBus` patch verification (Bloomery ADR-0005, ADR-0006).

#[path = "hotswap.rs"]
mod hotswap;
#[path = "verify.rs"]
mod verify;

use super::code::{
    CodeError, CompileFailureReport, DiagnosticAttachment, PromotionPlan, PromotionTarget, PromotionTargetRequest,
    ResolvedCodeSource, complete_code_promotion, effective_code_source, open_code_branch, plan_code_promotion,
    record_compile_failure, record_good_wasm, reset_code_branch,
};
use super::loader::{
    AGENT_JOURNAL_DECODE_BUDGET_BYTES, AgentBundleLoader, AgentPublishing, AgentSetRef, DeployedAgent,
    LoadedAgentBundle, UnpublishedAgentModule,
};
use super::policy::{CircuitBreaker, CircuitBreakerDecision, CompactionTable};
use super::roster::{
    AgentRecord, AgentRoster, DeskAgentSpec, EffortSelection, EffortUpdate, EphemeralArchivePolicy, KnownGoodWasm,
    ModelSelection, ModelUpdate, ProviderConstraint, RootAgentSpec, RosterError, SelectedAgent,
};
use crate::runtime::queue::artifacts::BuildAnalyseStep;
use aethereal_actor::{
    Answered, Anywhere, Beginning, Bytes, Ended, Fault, Held, Level, ProtocolRef, Reply, Sleep, Slept, Turn, actor,
    path,
};
use aethereal_bloomery_acp::{
    AcpSessions, AgentToolsWorker, BindSessionColony, ColonyAgentEntry, ColonyAgentId, ColonyDispatcher,
    ColonySessionScope, ColonySnapshot as AcpColonySnapshot, ColonySupervisor, ColonyTurnTelemetry, ColonyWorker,
    ParentActorPath, SessionColony, ThoughtLevel, UpdateColonySnapshot,
};
use aethereal_bloomery_agent::{
    ACTIVE_AGENTS, AgentActor, AgentBus, AgentBusEvent, AgentControl, AgentEvent, AgentLifetime, AgentMail,
    AgentPauseChanged, AgentSet, AgentStateSaved, AgentStatus, AutoTriagePolicy, BroadcastEvent, CodeSource, Colony,
    ColonyAction, ColonyAgent, ColonyArchetypeChoice, ColonyArchiveCountdown, ColonyArchivePolicy, ColonyCodeOverride,
    ColonyCompactThreshold, ColonyDeployedAgent, ColonyIdleHibernate, ColonyKnownGoodWasm, ColonyParent,
    ColonyPatchSummary, ColonySelectedAgent, ColonySnapshot, ColonyTool, ColonyToolResult, DataLinkPatch,
    DeliverControl, DeliverIdentity, DeliverMail, DeliverTimer, DeliverTurnDone, EmitColonyToolResult, HumanInbox,
    InboxEntry, InboxEntryId, InboxEntryKind, InitialPrompt, MAX_AGENT_TOOLS_PER_AGENT, Patch, PatchId,
    PatchPreviewWasm, PatchReviewCard, PromptRequest, SessionScope, SpawnAgentSpec, SubscribeColonyBridge,
    SubscribeColonyRuntime, SyncColonySnapshot, TimerToken, TurnDone, TurnOutcome, colony_human_path,
    declared_offers_tooling, is_human_actor_path, logical_actor_path, read_agent_manifest,
};
use aethereal_bloomery_agents::{
    HumanActor, HumanMailbox, MarkHumanInboxRead, ReadHumanActorInbox, RecordCircuitBreaker, RecordCompileError,
    RecordPatchEntry, ResolveHumanInboxEntry, ResolveHumanInboxPatch, SetHumanAutoTriage as HumanSetAutoTriage,
};
use aethereal_bloomery_build::{BuildCompleted, BuildFailed, BuildStatus};
use aethereal_bloomery_journal::{
    AgentId, Append, Appended, ArtifactRead, Batch, Blob, Cause, HeadMoved, HeadRef, Journal, ReadArtifact, Ref, Seq,
    Symbol,
};
use aethereal_bloomery_llm::{AgentProfileName, ModelId, SessionId, TurnStopReason};
use aethereal_bloomery_reactor::{Reactors, ViewUpdated, ViewWatched, WatchState, WatchTicket, Watched};
use aethereal_bloomery_stage::{StageBus, StageId};
use aethereal_bloomery_tree::{Commit, Tree};
use aethereal_bloomery_views::{
    ActiveAgentsHead, AgentAnswer, AgentColonySnapshot, AgentConfig, AgentLastTurn, AgentModelChoice, AgentPhase,
    AgentQuery, AgentRosterState, AgentScope, AgentThoughtLevel, AgentView, BranchHead, BranchQuery, BranchSnapshot,
    BranchView, BuildQuery, BuildSnapshot, BuildView, GenesisQuery, GenesisSnapshot, GenesisView,
    agent_wire_session_id,
};
use aethereal_data::{
    ActorId, ActorPath, Bound, Budget, Ephemeral, FixedStr, Kind, KindKey, KindName, Plain, Str, from_bytes, text,
    to_bytes, to_json,
};
use aethereal_library::{BytesPublished, BytesStaged, Defaulted, Defaults, Library, MadeModule, PublishBytes};
use aethereal_substrate::{Bootstrap, Bootstrapping, Host, Unbuilt};
use aethereal_tools::{Call, Called, Caller, Offered, Output, Sheets, Table, ToolScope, ToolSheet, Tooling, Tools};
use core::time::Duration;
pub use hotswap::ActiveActorTarget;
use hotswap::{
    AwaitingBeginRollback, CompletedBuildRecord, FailedBuildRecord, FailedSwapTarget, HotSwapStaging, LastKnownGood,
    LiveAgentActor, LiveHumanActor, PendingReactiveSwap, PendingRespawn, RequestedBuildRecord, SwapSlot, TreeCrateKey,
};
use std::collections::{BTreeMap, BTreeSet};
use verify::{
    DetectCrateCtx, DetectCrateDirDone, DetectTestCratesCtx, DetectTestCratesDone, PendingVerification, VerifyPatchCtx,
    VerifyPatchJobDone, VerifyToolsListCtx,
};

/// Delay before retrying view watches when [`Reactors`] has not deployed `ACTIVE_REACTORS` yet.
const WATCH_RETRY_DELAY_MILLIS: u64 = 50;

/// Runtime configuration passed to [`ColonyRuntime`] at startup.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.colony_runtime.config")]
pub struct ColonyRuntimeConfig {
    /// Maximum child depth permitted beneath root agents.
    pub max_depth: u16,
    /// Ephemeral auto-archive policy for unselected `Done` ephemeral agents.
    pub ephemeral_policy: EphemeralArchivePolicy,
    /// Maximum consecutive autonomous agent-to-agent hops without human input (`0` disables cap).
    pub max_autonomous_hops: u32,
    /// Compaction and idle-hibernation policies by `(provider, model)`.
    pub compaction: CompactionTable,
}

impl Default for ColonyRuntimeConfig {
    fn default() -> Self {
        Self {
            max_depth: super::roster::DEFAULT_MAX_SPAWN_DEPTH,
            ephemeral_policy: EphemeralArchivePolicy::default(),
            max_autonomous_hops: super::policy::DEFAULT_MAX_AUTONOMOUS_HOPS,
            compaction: CompactionTable::default(),
        }
    }
}

/// Optional settings wrapper for host bootstrap.
pub type ColonyRuntimeSettings = ColonyRuntimeConfig;

/// Ask context identifying which reactive view watch answered [`ViewWatched`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.colony_runtime.watch")]
pub enum ColonyWatch {
    Genesis(WatchTicket),
    Branch(WatchTicket),
    Build(WatchTicket),
    Agent(WatchTicket),
}

/// Whether a view watch has processed its initial historical snapshot yet.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.colony_runtime.view_sync_phase")]
enum ViewSyncPhase {
    #[default]
    Initial,
    Live,
}

/// Coalesced retry timer state when one or more view watches report `NotDeployed` at boot.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.colony_runtime.retry_watch_phase")]
enum RetryWatchPhase {
    #[default]
    Idle,
    Armed,
}

/// Last observed durable fields for one agent from [`AgentView`], used to detect live deltas cleanly.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.colony_runtime.seen_agent_entry")]
struct SeenAgentEntry {
    generation: u32,
    session: SessionId,
    branch: HeadRef,
    title: Str,
    scope: AgentScope,
    config: AgentConfig,
    roster_state: AgentRosterState,
    archive_count: u32,
    last_prompt_seq: Seq,
    last_turn_seq: Seq,
    last_settle_seq: Seq,
}

/// Live reactive [`Watched`] handles held by [`ColonyRuntime`].
#[derive(Default)]
struct ColonyWatches {
    genesis: Watched<GenesisView>,
    branch: Watched<BranchView>,
    build: Watched<BuildView>,
    agent: Watched<AgentView>,
}

/// Ask context tracking one serialized `Journal::Append` committing coalesced [`AgentStateSaved`] checkpoints and
/// [`AgentPauseChanged`] events.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent_bridge.appending_agent_state")]
pub struct AppendingAgentState {
    append_id: u64,
}

/// Single-in-flight append state machine for persisting live `#[agent]` state checkpoints and the colony's pauses to
/// `Journal`.
#[derive(Debug, Clone, Default, Bound)]
#[kind(name = "bloomery.agent_bridge.state_save_append_phase")]
enum StateSaveAppendPhase {
    /// No append of agent states or pauses is currently in flight.
    #[default]
    Idle,
    /// One coalesced batch is being appended (retrying automatically on `Appended::HeadMoved`).
    InFlight {
        append_id: u64,
        batch: Bytes,
        /// The pauses and releases in `batch`, which the journal holds once it commits.
        pauses: Vec<AgentPauseChanged>,
    },
}

/// Ask context while reading [`AgentSet`], its `.wasm` bundles, or candidate `.wasm` builds from `Journal`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent_bridge.reading_agents")]
pub enum ReadingAgents {
    /// Reading the [`AgentSet`] artifact referenced by [`ACTIVE_AGENTS`].
    AgentSet { generation: u64 },
    /// Reading one `.wasm` bundle listed inside [`AgentSet`] to validate `bloomery.agents`.
    AgentBundle { generation: u64, key: FixedStr<64>, module: Ref<Blob> },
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

/// Ask context waiting for live `HumanActor` to answer [`ReadHumanActorInbox`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent_bridge.reading_human_inbox")]
pub struct ReadingHumanInbox;

/// Ask context unifying `Answered<Called>` replies on [`ColonyRuntime`] (direct `/` tool calls and patch-verification
/// Sabi build tool calls).
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent_bridge.direct_tool_call")]
pub enum BridgeToolCallContext {
    /// Direct `0`-token `/` tool invocation dispatched from Desk through `Colony`.
    Direct { agent_id: AgentId, tool_name: Str, output: Output },
    /// `plan_crate_graph` or `request_build` call made while verifying an unbuilt `PatchProposal`.
    VerifyBuild { verify_id: u64 },
}

/// Continuation for non-blocking [`Sleep`] timers managed by [`ColonyRuntime`].
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent_bridge.timer")]
pub enum BridgeTimer {
    /// Delayed non-blocking self-wakeup scheduled by an agent via `ScheduleSelf`.
    AgentWakeup { target: ActorPath, token: TimerToken },
    /// Ephemeral auto-archive deadline check scheduled when an unselected ephemeral agent enters `Done`.
    EphemeralArchiveSweep { agent_id: AgentId, deadline_millis: u64 },
    /// Retry subscribing to any view watches that answered `NotDeployed` while `Boot` was deploying reactors.
    RetryWatches,
}

/// Live tool offer tracked for one logical [`ActorPath`] inside [`ColonyRuntime`].
#[derive(Debug, Clone, PartialEq, Eq, Bound)]
#[kind(name = "bloomery.agent_bridge.offered_tools_entry")]
pub struct OfferedToolsEntry {
    pub revision: u64,
    pub session_tools: Vec<ToolSheet>,
    pub colony_tools: Vec<ToolSheet>,
    pub worker: ProtocolRef<Tooling>,
}

/// System inbox notification queued strictly while `HumanActor` has not yet booted from `ACTIVE_AGENTS`, flushed into
/// live `HumanActor` the instant it registers.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent_bridge.pending_human_notice")]
enum PendingHumanNotice {
    CompileError(RecordCompileError),
    CircuitBreaker(RecordCircuitBreaker),
    PatchEntry(RecordPatchEntry),
    MarkRead(MarkHumanInboxRead),
    ResolveEntry(ResolveHumanInboxEntry),
    ResolvePatch(ResolveHumanInboxPatch),
    SetAutoTriage(HumanSetAutoTriage),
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

/// Command to spawn a child agent under `parent` in the colony roster.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent_bridge.spawn_child_agent")]
pub struct SpawnChildAgent {
    pub parent: AgentId,
    pub spec: SpawnAgentSpec,
}

/// Answer to [`SpawnChildAgent`].
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent_bridge.spawn_child_result")]
pub enum SpawnChildResult {
    Spawned { agent_id: AgentId, depth: u16, lifetime: AgentLifetime },
    Refused { error: RosterError },
}

/// Command to bind a live registered actor path to its durable [`AgentId`] on [`ColonyRuntime`].
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent_bridge.bind_actor_path")]
pub struct BindAgentActorPath {
    pub agent_id: AgentId,
    pub actor: ActorPath,
}

/// Command to bind a durable ACP [`SessionId`] to `agent_id` and expose the three fixed colony tools in that session.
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

/// Command switching live replaceable `HumanActor`'s code source (`Inherit` or `Branch(head)` for `Origin::Locked`
/// preview with automatic rollback on failure).
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent_bridge.set_human_code_source")]
pub struct SetHumanCodeSource {
    pub source: CodeSource,
}

/// Command configuring the live `HumanActor`'s deterministic [`AutoTriagePolicy`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent_bridge.set_human_auto_triage")]
pub struct SetHumanAutoTriage {
    pub policy: AutoTriagePolicy,
}

/// Whether a promotion request carries a pre-staged [`Ref<Patch>`] artifact for `HumanActor`'s inbox.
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
/// posting a typed `Patch` to live `HumanActor` targeting `engine/main` when no ancestor owns a `codeBranch`).
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent_bridge.promote_code_branch")]
pub struct PromoteCodeBranch {
    pub agent_id: AgentId,
    /// Target branch preference validated against the strictly monotonic ancestor invariant.
    pub requested_target: PromotionTargetRequest,
    /// Concise summary used when emitting a typed `Patch` into `HumanActor`'s inbox.
    pub summary: Str,
    /// Content-addressed diff blob for the promotion patch.
    pub diff_blob: Ref<Blob>,
    /// Journal `BuildRequested` entries verifying the promoted code.
    pub build_ids: Vec<Seq>,
    /// Staged [`Ref<Patch>`] link attached when targeting `HumanActor`.
    pub patch_ref: PromotionPatchRef,
}

/// Answer to [`PromoteCodeBranch`].
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent_bridge.promote_code_branch_result")]
pub enum PromoteCodeBranchResult {
    /// Merged into a code-owning ancestor and cleared the child's local `codeBranch`.
    PromotedToAncestor { plan: PromotionPlan },
    /// Emitted a typed `Patch` entry into live `HumanActor` targeting `engine/main` and cleared the local `codeBranch`.
    SubmittedToHumanInbox { plan: PromotionPlan, patch_id: PatchId },
    /// Refused (unknown agent, no local `codeBranch`, or attempted to skip a code-owning ancestor).
    Refused { error: CodeError },
}

/// Result of a Sabi compilation triggered by an agent editing its own `codeBranch`.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent_bridge.code_build_result")]
pub enum CodeBuildResult {
    /// Compilation succeeded; update last-known-good `.wasm` to `wasm`.
    Succeeded { wasm: Ref<Blob> },
    /// Compilation failed; retain last-known-good `.wasm`, mark agent `Error`, and post `CompileError` to `HumanActor`.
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

/// Command delivering mail from `HumanActor` to `target`, resetting the autonomous turn circuit breaker.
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

/// Command marking one entry in live `HumanActor`'s inbox as read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent_bridge.mark_inbox_read")]
pub struct MarkInboxEntryRead {
    pub entry_id: InboxEntryId,
}

/// Command marking one entry in live `HumanActor`'s inbox as resolved.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent_bridge.resolve_inbox_entry")]
pub struct ResolveInboxEntry {
    pub entry_id: InboxEntryId,
}

/// Command triggering an explicit ephemeral auto-archive sweep at the current engine clock time.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent_bridge.sweep_ephemeral")]
pub struct SweepEphemeralArchives;

/// Query requesting the live [`HumanInbox`] directly from live `HumanActor` (or the last projected snapshot if
/// `HumanActor` has not booted yet).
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

/// Query requesting a full read-only snapshot of [`ColonyRuntime`]'s colony state.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent_bridge.query_state")]
pub struct QueryColonyState;

/// Read-only status of the live replaceable `HumanActor` inside [`ColonyStateSnapshot`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent_bridge.human_actor_snapshot")]
pub enum HumanActorSnapshot {
    #[default]
    Unspawned,
    Live {
        logical_path: ActorPath,
        concrete_path: ActorPath,
        target: ActiveActorTarget,
    },
}

/// Read-only snapshot of the live colony runtime state.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent_bridge.state_snapshot")]
pub struct ColonyStateSnapshot {
    pub supervisor: ActorPath,
    pub human: HumanActorSnapshot,
    pub human_code_source: CodeSource,
    pub agents: Vec<AgentRecord>,
    pub selected: SelectedAgent,
    pub inbox: HumanInbox,
    pub deployed_agents: Vec<DeployedAgent>,
    pub published_bundle_keys: Vec<FixedStr<64>>,
    pub circuit_breaker_hops: u32,
    pub circuit_breaker_tripped: bool,
    pub cortex_requests: Vec<CortexRequest>,
}

/// Dynamic live `#[agent]` actor registered on `AgentBus` (for example a WASM child spawned beneath a parent actor).
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent_bridge.registered_actor")]
struct RegisteredActorMeta {
    logical_path: ActorPath,
    concrete_path: ActorPath,
    archetype: KindName,
    subscriptions: Vec<KindKey>,
}

/// Host colony runtime actor bridging `AgentBus`, [`Colony`], Views (`GenesisView`, `BranchView`, `BuildView`,
/// `AgentView`), `Library`, `AcpSessions`, and `StageBus` patch verification (Bloomery ADR-0005, ADR-0006).
#[derive(Bound)]
#[kind(name = "bloomery.colony.runtime")]
pub struct ColonyRuntime {
    roster: AgentRoster,
    compaction: CompactionTable,
    circuit_breaker: CircuitBreaker,
    loader: AgentBundleLoader,
    /// Read-only projection of live `HumanActor`'s authoritative mailbox (never mutated locally).
    projected_inbox: HumanInbox,
    pending_inbox_reads: Vec<Held<HumanInbox>>,
    pending_human_notices: Vec<PendingHumanNotice>,
    next_patch_id: PatchId,
    /// Live tool offers keyed by canonical logical [`ActorPath`] (covers `HumanActor`, roster agents, and WASM children).
    offered_by_path: BTreeMap<ActorPath, OfferedToolsEntry>,
    /// Live registered `#[agent]` actors keyed by concrete [`ActorPath`] (owns `on = [...]` subscriptions and dynamic children).
    registered_actors: BTreeMap<ActorPath, RegisteredActorMeta>,
    colony_revision: u64,
    cortex_requests: Vec<CortexRequest>,
    project_by_agent: BTreeMap<AgentId, StageId>,
    patches: Vec<ColonyPatchSummary>,
    session_scopes: BTreeMap<AgentId, ToolScope>,
    published_kinds: BTreeMap<KindName, Ref<Blob>>,
    requested_builds: BTreeMap<Seq, RequestedBuildRecord>,
    completed_by_tree: BTreeMap<TreeCrateKey, CompletedBuildRecord>,
    completed_test_by_tree: BTreeMap<TreeCrateKey, CompletedBuildRecord>,
    completed_by_seq: BTreeMap<Seq, CompletedBuildRecord>,
    test_build_seqs: BTreeSet<Seq>,
    failed_builds: BTreeMap<Seq, FailedBuildRecord>,
    analyse_steps: Ephemeral<BTreeMap<Seq, BuildAnalyseStep>>,
    pending_verifications: BTreeMap<u64, PendingVerification>,
    next_verify_id: u64,
    latest_turn_tokens: BTreeMap<SessionId, u64>,
    watches: Ephemeral<ColonyWatches>,
    branch_view_phase: ViewSyncPhase,
    build_view_phase: ViewSyncPhase,
    agent_view_phase: ViewSyncPhase,
    retry_watch: RetryWatchPhase,
    seen_agents: BTreeMap<AgentId, SeenAgentEntry>,
    bound_colony_sessions: BTreeMap<SessionId, AgentId>,
    branch_commits: BTreeMap<Symbol, Ref<Commit>>,
    branch_trees: BTreeMap<Symbol, Ref<Tree>>,
    live_human: LiveHumanActor,
    human_code_source: CodeSource,
    live_actors: BTreeMap<AgentId, LiveAgentActor>,
    last_known_good: BTreeMap<SwapSlot, LastKnownGood>,
    pending_swaps: BTreeMap<u64, PendingReactiveSwap>,
    pending_respawns: Vec<(ActorId, PendingRespawn)>,
    awaiting_begin_rollback: Vec<(ActorId, AwaitingBeginRollback)>,
    failed_swaps: BTreeMap<SwapSlot, FailedSwapTarget>,
    next_hot_swap_id: u64,
    pub(super) saved_actor_states: BTreeMap<ActorPath, Vec<u8>>,
    dirty_state_saves: BTreeSet<ActorPath>,
    /// The agents the journal says are paused. Where the roster says otherwise, the journal is yet to be told.
    journaled_pauses: BTreeSet<AgentId>,
    state_save_append: StateSaveAppendPhase,
    next_state_save_append_id: u64,
}

impl ColonyRuntime {
    /// Returns `true` while any `AgentStateSaved` checkpoint or change of an agent's pause is queued or awaiting
    /// `Journal::Append` commit.
    #[must_use]
    pub fn has_pending_state_saves(&self) -> bool {
        let is_in_flight = matches!(self.state_save_append, StateSaveAppendPhase::InFlight { .. });
        is_in_flight || !self.dirty_state_saves.is_empty() || !self.unjournaled_pauses().is_empty()
    }

    /// The pauses and releases the journal does not hold yet: wherever it and the roster disagree, so no way a pause
    /// begins or ends can go unwritten.
    ///
    /// There are none to tell before [`AgentView`] delivers its initial snapshot, as the roster is still being brought
    /// up to durable state.
    fn unjournaled_pauses(&self) -> Vec<AgentPauseChanged> {
        if !matches!(self.watches.agent.state(), WatchState::Ready { .. }) {
            return Vec::new();
        }

        self.roster
            .iter()
            .filter(|record| record.is_held() != self.journaled_pauses.contains(&record.agent_id))
            .map(|record| AgentPauseChanged { agent_id: record.agent_id, paused: record.is_held() })
            .collect()
    }

    /// Notes that the journal holds `change`.
    fn note_journaled_pause(&mut self, change: AgentPauseChanged) {
        if change.paused {
            self.journaled_pauses.insert(change.agent_id);
        } else {
            self.journaled_pauses.remove(&change.agent_id);
        }
    }

    /// Looks up the active [`ActiveActorTarget`] (`Head` or `Locked`) for a live root agent actor.
    #[must_use]
    pub fn live_actor_target(&self, agent_id: AgentId) -> Option<&ActiveActorTarget> {
        self.live_actors.get(&agent_id).map(|live| &live.target)
    }

    pub(super) fn now_millis(turn: &Turn<'_, Self>) -> u64 {
        turn.now().nanos() / 1_000_000
    }

    pub(super) fn alloc_patch_id(&mut self) -> PatchId {
        let id = self.next_patch_id;
        self.next_patch_id = id.next();
        id
    }

    fn human_logical_path(&self) -> ActorPath {
        colony_human_path(self.roster.supervisor())
    }

    pub(super) fn request_human_inbox_refresh(&self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if let LiveHumanActor::Live { mailbox, .. } = self.live_human {
            turn.to(mailbox).ask(&ReadHumanActorInbox, &ReadingHumanInbox)?;
        }
        Ok(())
    }

    pub(super) fn flush_pending_human_notices(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let LiveHumanActor::Live { mailbox, .. } = self.live_human else {
            return Ok(());
        };
        if self.pending_human_notices.is_empty() {
            return Ok(());
        }
        let queued = core::mem::take(&mut self.pending_human_notices);
        for notice in queued {
            self.deliver_human_notice_to_mailbox(mailbox, notice, turn)?;
        }
        self.request_human_inbox_refresh(turn)
    }

    /// Returns the live `HumanActor` inbox projection, surfacing any queued system alerts immediately when `HumanActor`
    /// has not yet booted (for example when `ACTIVE_AGENTS` itself contains an invalid bundle).
    fn effective_inbox(&self) -> HumanInbox {
        let mut inbox = self.projected_inbox.clone();
        if matches!(self.live_human, LiveHumanActor::Live { .. }) || self.pending_human_notices.is_empty() {
            return inbox;
        }
        let mut next_id = inbox.entries.iter().map(|entry| entry.id.raw()).max().unwrap_or(0);
        for notice in &self.pending_human_notices {
            match notice {
                PendingHumanNotice::CompileError(msg) => {
                    next_id = next_id.saturating_add(1);
                    inbox.push(InboxEntry {
                        id: InboxEntryId::new(next_id),
                        kind: InboxEntryKind::CompileError,
                        sender: msg.sender.clone(),
                        title: text!("Compile error in {}", msg.file_path),
                        body: text!("{}: {}", msg.branch, msg.diagnostic),
                        attachments: Vec::new(),
                        created_at_millis: msg.occurred_at_millis,
                        read: false,
                        resolved: false,
                    });
                }
                PendingHumanNotice::CircuitBreaker(msg) => {
                    next_id = next_id.saturating_add(1);
                    inbox.push(InboxEntry {
                        id: InboxEntryId::new(next_id),
                        kind: InboxEntryKind::CircuitBreaker,
                        sender: msg.sender.clone(),
                        title: text!("Circuit breaker after {} turns", msg.autonomous_turns),
                        body: msg.reason.clone(),
                        attachments: Vec::new(),
                        created_at_millis: msg.occurred_at_millis,
                        read: false,
                        resolved: false,
                    });
                }
                PendingHumanNotice::PatchEntry(_)
                | PendingHumanNotice::MarkRead(_)
                | PendingHumanNotice::ResolveEntry(_)
                | PendingHumanNotice::ResolvePatch(_)
                | PendingHumanNotice::SetAutoTriage(_) => {}
            }
        }
        inbox
    }

    fn deliver_human_notice(&mut self, notice: PendingHumanNotice, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if let LiveHumanActor::Live { mailbox, .. } = self.live_human {
            self.deliver_human_notice_to_mailbox(mailbox, notice, turn)?;
            self.request_human_inbox_refresh(turn)?;
        } else {
            self.pending_human_notices.push(notice);
            self.publish_colony_snapshot(turn)?;
        }
        Ok(())
    }

    /// Surfaces a deduplicated visible `HumanInbox` alert whenever an `ACTIVE_AGENTS` bundle fails validation or
    /// publishing, so broken agent bundles are never silent in Desk/Inbox.
    fn report_invalid_agent_bundle(
        &mut self,
        key: FixedStr<64>,
        module: Ref<Blob>,
        reason: Str,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        if !self.loader.record_bundle_failure_alert(key, module) {
            return Ok(());
        }
        let sender = self.roster.supervisor().clone();
        let branch = HeadRef::EngineDeployed;
        let file_path = text!("ACTIVE_AGENTS bundle `{key}`");
        let diagnostic = text!(
            "Failed to load agent bundle `{key}` ({reason}). Agents in this bundle are unavailable and will not expose session-local tools (`set_code_source`, `send_patch`) until a valid bundle is published to `{}`.",
            ACTIVE_AGENTS.symbol(),
        );
        self.deliver_human_notice(
            PendingHumanNotice::CompileError(RecordCompileError {
                sender,
                branch,
                file_path,
                diagnostic,
                occurred_at_millis: Self::now_millis(turn),
            }),
            turn,
        )
    }

    fn deliver_human_notice_to_mailbox(
        &self,
        mailbox: ProtocolRef<HumanMailbox>,
        notice: PendingHumanNotice,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        match notice {
            PendingHumanNotice::CompileError(msg) => {
                turn.to(mailbox).send(&msg)?;
            }
            PendingHumanNotice::CircuitBreaker(msg) => {
                turn.to(mailbox).send(&msg)?;
            }
            PendingHumanNotice::PatchEntry(msg) => {
                turn.to(mailbox).send(&msg)?;
            }
            PendingHumanNotice::MarkRead(msg) => {
                turn.to(mailbox).send(&msg)?;
            }
            PendingHumanNotice::ResolveEntry(msg) => {
                turn.to(mailbox).send(&msg)?;
            }
            PendingHumanNotice::ResolvePatch(msg) => {
                turn.to(mailbox).send(&msg)?;
            }
            PendingHumanNotice::SetAutoTriage(msg) => {
                turn.to(mailbox).send(&msg)?;
            }
        }
        Ok(())
    }

    fn manifest_metadata(&self, archetype: &KindName) -> (Str, Str) {
        match self.loader.manifest_for(archetype) {
            Some(manifest) => (manifest.crate_name.clone(), manifest.source_file.clone()),
            None => (Str::empty(), Str::empty()),
        }
    }

    fn build_acp_colony_snapshot(&mut self, turn: &Turn<'_, Self>) -> AcpColonySnapshot {
        self.colony_revision = self.colony_revision.saturating_add(1);
        let supervisor = self.roster.supervisor().clone();
        let dispatcher = ColonyWorker::Active(turn.me().protocol::<ColonyDispatcher>());
        let mut agents = Vec::new();
        let mut included_paths = BTreeSet::new();

        // 1. Live replaceable singleton `HumanActor` (`.../human`).
        if let LiveHumanActor::Live { logical_path, .. } = &self.live_human {
            let (crate_name, source_file) = self.manifest_metadata(&HumanActor::NAME);
            let label = self.loader.human_manifest().map_or_else(|| Str::from_static("Human"), |m| m.label.clone());
            let (session_tools, tools, worker) = match self.offered_by_path.get(logical_path) {
                Some(entry) => {
                    (entry.session_tools.clone(), entry.colony_tools.clone(), AgentToolsWorker::Active(entry.worker))
                }
                None => (Vec::new(), Vec::new(), AgentToolsWorker::Absent),
            };
            included_paths.insert(logical_path.clone());
            agents.push(ColonyAgentEntry {
                path: logical_path.clone(),
                parent_path: ParentActorPath::Root,
                agent_id: ColonyAgentId::None,
                archetype: HumanActor::NAME,
                label,
                crate_name,
                source_file,
                code_source: self.human_code_source.clone(),
                lifetime: AgentLifetime::Persistent,
                status: AgentStatus::Resting,
                archived: false,
                session_tools,
                tools,
                worker,
            });
        }

        // 2. Durable Desk-tracked roster agents.
        for record in self.roster.iter() {
            let (crate_name, source_file) = self.manifest_metadata(&record.archetype);
            let parent_path = match self.roster.parent_path_of(record.agent_id) {
                None => ParentActorPath::Root,
                Some(parent) => ParentActorPath::Parent(parent),
            };
            let (session_tools, tools, worker) = match self.offered_by_path.get(&record.actor_path) {
                Some(entry) if record.is_active() => {
                    (entry.session_tools.clone(), entry.colony_tools.clone(), AgentToolsWorker::Active(entry.worker))
                }
                _ => (Vec::new(), Vec::new(), AgentToolsWorker::Absent),
            };
            included_paths.insert(record.actor_path.clone());
            agents.push(ColonyAgentEntry {
                path: record.actor_path.clone(),
                parent_path,
                agent_id: ColonyAgentId::Id(record.agent_id),
                archetype: record.archetype.clone(),
                label: record.label.clone(),
                crate_name,
                source_file,
                code_source: record.code_source.clone(),
                lifetime: record.lifetime,
                status: record.status,
                archived: record.is_archived(),
                session_tools,
                tools,
                worker,
            });
        }

        // 3. Dynamically spawned WASM sub-actors registered directly on `AgentBus`.
        for meta in self.registered_actors.values() {
            if !included_paths.insert(meta.logical_path.clone()) {
                continue;
            }
            let (crate_name, source_file) = self.manifest_metadata(&meta.archetype);
            let label = self
                .loader
                .manifest_for(&meta.archetype)
                .map_or_else(|| Str::copy_str(meta.archetype.as_str()), |m| m.label.clone());
            let parent_path = match meta.logical_path.parent() {
                Some(parent) if parent != supervisor => ParentActorPath::Parent(parent),
                _ => ParentActorPath::Root,
            };
            let (session_tools, tools, worker) = match self.offered_by_path.get(&meta.logical_path) {
                Some(entry) => {
                    (entry.session_tools.clone(), entry.colony_tools.clone(), AgentToolsWorker::Active(entry.worker))
                }
                None => (Vec::new(), Vec::new(), AgentToolsWorker::Absent),
            };
            agents.push(ColonyAgentEntry {
                path: meta.logical_path.clone(),
                parent_path,
                agent_id: ColonyAgentId::None,
                archetype: meta.archetype.clone(),
                label,
                crate_name,
                source_file,
                code_source: CodeSource::Inherit,
                lifetime: AgentLifetime::Ephemeral,
                status: AgentStatus::Resting,
                archived: false,
                session_tools,
                tools,
                worker,
            });
        }

        AcpColonySnapshot {
            revision: self.colony_revision,
            supervisor: ColonySupervisor::Root(supervisor),
            agents,
            dispatcher,
        }
    }

    fn build_colony_ui_snapshot(&self) -> ColonySnapshot {
        let mut agents = Vec::new();
        for record in self.roster.iter() {
            let code_override = match &record.code_source {
                CodeSource::Branch(head) => ColonyCodeOverride::LocalBranch(head.clone()),
                CodeSource::Inherit => match effective_code_source(&self.roster, record.agent_id).ok() {
                    Some(ResolvedCodeSource::Branch { owner, .. }) if owner != record.agent_id => {
                        ColonyCodeOverride::FollowingAncestor(owner)
                    }
                    _ => ColonyCodeOverride::FollowingMain,
                },
            };
            let tools = self
                .offered_by_path
                .get(&record.actor_path)
                .map(|entry| {
                    entry
                        .colony_tools
                        .iter()
                        .chain(entry.session_tools.iter())
                        .map(|sheet| ColonyTool { name: sheet.name.clone(), description: sheet.description.clone() })
                        .collect()
                })
                .unwrap_or_default();
            let archive_countdown = match record.ephemeral_timer {
                super::roster::EphemeralTimerState::Counting { deadline_millis } => {
                    ColonyArchiveCountdown::DeadlineMillis(deadline_millis)
                }
                super::roster::EphemeralTimerState::Inactive | super::roster::EphemeralTimerState::HeldBySelection => {
                    ColonyArchiveCountdown::Inactive
                }
            };
            let project = self.project_by_agent.get(&record.agent_id).copied().unwrap_or(StageId::Void);
            let (crate_name, source_file) = self.manifest_metadata(&record.archetype);
            let parent = self.roster.parent_id_of(record.agent_id).map_or(ColonyParent::Root, ColonyParent::Agent);
            let last_known_good_wasm =
                record.last_known_good_wasm.blob().map_or(ColonyKnownGoodWasm::Absent, ColonyKnownGoodWasm::Blob);
            agents.push(ColonyAgent {
                agent_id: record.agent_id,
                path: record.actor_path.clone(),
                crate_name,
                label: record.label.clone(),
                parent,
                project,
                depth: u8::try_from(self.roster.depth_of(record.agent_id)).unwrap_or(u8::MAX),
                lifetime: record.lifetime,
                status: record.status,
                status_detail: record.status_detail.clone(),
                archived: record.is_archived(),
                provider: Str::copy_str(record.provider.as_str()),
                model: record.model.model().map_or_else(Str::empty, |m| Str::copy_str(m.as_str())),
                code_override,
                source_file,
                tools,
                archive_countdown,
                last_known_good_wasm,
            });
        }
        let deployed_agents = self
            .loader
            .deployed_agents
            .iter()
            .map(|entry| ColonyDeployedAgent {
                actor_kind: entry.manifest.actor_kind.clone(),
                label: entry.manifest.label.clone(),
                default_prompt: entry.manifest.default_prompt.clone(),
                offers_tooling: entry.offers_tooling,
            })
            .collect();
        let ephemeral_auto_archive = match self.roster.ephemeral_policy() {
            EphemeralArchivePolicy::Manual => ColonyArchivePolicy::Manual,
            EphemeralArchivePolicy::AfterSeconds(seconds) => ColonyArchivePolicy::AfterSeconds(seconds),
        };
        let human_source_path =
            self.loader.human_manifest().map_or_else(Str::empty, |manifest| manifest.source_file.clone());
        ColonySnapshot {
            revision: self.colony_revision,
            agents,
            selected: ColonySelectedAgent::from_option(self.roster.selected()),
            inbox: self.effective_inbox(),
            patches: self.patches.clone(),
            deployed_agents,
            circuit_breaker_hops: self.circuit_breaker.consecutive_hops(),
            circuit_breaker_tripped: self.circuit_breaker.is_tripped(),
            max_spawn_depth: u8::try_from(self.roster.max_depth()).unwrap_or(u8::MAX),
            max_autonomous_hops: self.circuit_breaker.max_autonomous_hops(),
            ephemeral_auto_archive,
            human_source_path,
        }
    }

    pub(super) fn publish_colony_snapshot(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let acp_snapshot = self.build_acp_colony_snapshot(turn);
        turn.to(path::<AcpSessions>(())).send(&UpdateColonySnapshot { snapshot: acp_snapshot })?;
        let colony_snapshot = self.build_colony_ui_snapshot();
        turn.to(path::<Colony>(())).send(&SyncColonySnapshot { snapshot: colony_snapshot })?;
        self.flush_agent_saves(turn)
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

    fn deliver_archive_controls(&mut self, archived: &[AgentId], turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        for &agent_id in archived {
            if let Some(live) = self.live_actors.remove(&agent_id) {
                let _ = turn.terminate_child(live.actor);
            }
            if let Some(record) = self.roster.get(agent_id) {
                turn.to(path::<AgentBus>(()))
                    .send(&DeliverControl { target: record.actor_path.clone(), control: AgentControl::Archive })?;
            }
        }
        Ok(())
    }

    fn trigger_circuit_breaker(
        &mut self,
        trigger_sender: ActorPath,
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
        for &id in &paused {
            if let Some(record) = self.roster.get(id) {
                turn.to(path::<AgentBus>(()))
                    .send(&DeliverControl { target: record.actor_path.clone(), control: AgentControl::Pause })?;
            }
        }

        let entry = CircuitBreaker::build_inbox_entry(
            InboxEntryId::new(0),
            trigger_sender,
            hops,
            max_hops,
            &paused,
            Self::now_millis(turn),
        );
        self.deliver_human_notice(
            PendingHumanNotice::CircuitBreaker(RecordCircuitBreaker {
                sender: entry.sender,
                reason: entry.body,
                autonomous_turns: hops,
                occurred_at_millis: entry.created_at_millis,
            }),
            turn,
        )?;
        self.publish_colony_snapshot(turn)?;

        Ok(paused)
    }

    fn has_event_subscriber(&self, key: KindKey) -> bool {
        self.registered_actors.values().any(|meta| meta.subscriptions.contains(&key))
    }

    fn latest_view_seq(&self) -> Seq {
        [self.watches.genesis.seq(), self.watches.branch.seq(), self.watches.build.seq(), self.watches.agent.seq()]
            .into_iter()
            .flatten()
            .max()
            .unwrap_or(Seq::ZERO)
    }

    fn any_watch_needs_retry(&self) -> bool {
        matches!(self.watches.genesis.state(), WatchState::NotDeployed | WatchState::Faulted)
            || matches!(self.watches.branch.state(), WatchState::NotDeployed | WatchState::Faulted)
            || matches!(self.watches.build.state(), WatchState::NotDeployed | WatchState::Faulted)
            || matches!(self.watches.agent.state(), WatchState::NotDeployed | WatchState::Faulted)
    }

    fn arm_watch_retry(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if self.retry_watch == RetryWatchPhase::Armed {
            return Ok(());
        }
        self.retry_watch = RetryWatchPhase::Armed;
        let until = turn.now() + Duration::from_millis(WATCH_RETRY_DELAY_MILLIS);
        turn.run(&Sleep { until }, &BridgeTimer::RetryWatches)?;
        Ok(())
    }

    pub(super) fn ensure_view_watches(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let mut watches = core::mem::take(&mut *self.watches);
        let result = (|| -> Result<(), Fault> {
            if matches!(watches.genesis.state(), WatchState::Idle | WatchState::NotDeployed | WatchState::Faulted) {
                let _ = watches.genesis.watch(GenesisQuery::Current, turn, ColonyWatch::Genesis)?;
            }
            if matches!(watches.branch.state(), WatchState::Idle | WatchState::NotDeployed | WatchState::Faulted) {
                let _ = watches.branch.watch(BranchQuery::All, turn, ColonyWatch::Branch)?;
            }
            if matches!(watches.build.state(), WatchState::Idle | WatchState::NotDeployed | WatchState::Faulted) {
                let _ = watches.build.watch(BuildQuery::All, turn, ColonyWatch::Build)?;
            }
            if matches!(watches.agent.state(), WatchState::Idle | WatchState::NotDeployed | WatchState::Faulted) {
                let _ = watches.agent.watch(AgentQuery::Colony, turn, ColonyWatch::Agent)?;
            }
            Ok(())
        })();
        *self.watches = watches;
        result
    }

    fn sync_genesis_view(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Some(snapshot) = self.watches.genesis.value().cloned() else {
            return Ok(());
        };
        self.apply_genesis_view(&snapshot, turn)
    }

    fn apply_genesis_view(&mut self, snapshot: &GenesisSnapshot, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if let ActiveAgentsHead::At(agent_set_ref) = snapshot.active_agents {
            self.loader.latest_agent_set = AgentSetRef::At(agent_set_ref);
            self.maybe_load_agent_set(turn)?;
        }
        Ok(())
    }

    fn sync_branch_view(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let WatchState::Ready { seq, value } = self.watches.branch.state() else {
            return Ok(());
        };
        let seq = *seq;
        let snapshot = value.clone();
        self.apply_branch_view(seq, &snapshot, turn)
    }

    fn apply_branch_view(
        &mut self,
        seq: Seq,
        snapshot: &BranchSnapshot,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let is_live = self.branch_view_phase == ViewSyncPhase::Live;
        let wants_head_moved = is_live && self.has_event_subscriber(HeadMoved::KEY);
        let mut tree_changed = false;
        let mut moved_events = Vec::new();

        for BranchHead { head, commit, tree } in &snapshot.heads {
            let commit_changed = self.branch_commits.insert(*head, *commit) != Some(*commit);
            if self.branch_trees.insert(*head, *tree) != Some(*tree) {
                tree_changed = true;
            }
            if commit_changed && wants_head_moved {
                if let Some(event) = AgentEvent::from_value(seq, &HeadMoved { symbol: *head, to: commit.erase() }) {
                    moved_events.push(event);
                }
            }
        }
        self.branch_view_phase = ViewSyncPhase::Live;

        for event in moved_events {
            turn.to(path::<AgentBus>(())).send(&BroadcastEvent { event })?;
        }
        if tree_changed {
            self.reconcile_all_agents(turn)?;
        }
        Ok(())
    }

    fn sync_build_view(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let WatchState::Ready { seq, value } = self.watches.build.state() else {
            return Ok(());
        };
        let seq = *seq;
        let snapshot = value.clone();
        self.apply_build_view(seq, &snapshot, turn)
    }

    fn apply_build_view(&mut self, seq: Seq, snapshot: &BuildSnapshot, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let is_live = self.build_view_phase == ViewSyncPhase::Live;
        let wants_completed = is_live && self.has_event_subscriber(BuildCompleted::KEY);
        let wants_failed = is_live && self.has_event_subscriber(BuildFailed::KEY);
        let mut build_events = Vec::new();
        let mut builds_changed = false;

        for output in &snapshot.analyse_outputs {
            self.analyse_steps
                .insert(output.build, BuildAnalyseStep { result: output.result, staged: output.staged.clone() });
        }

        for entry in snapshot.active.iter().chain(snapshot.queued.iter()).chain(snapshot.ended.iter().rev()) {
            self.requested_builds.entry(entry.build).or_insert_with(|| RequestedBuildRecord {
                tree: entry.record.request.tree,
                target: entry.record.request.target.clone(),
            });

            match &entry.record.status {
                BuildStatus::Running => {}
                BuildStatus::Completed { wasm, cached_steps, ran_steps, diagnostics } => {
                    if let std::collections::btree_map::Entry::Vacant(slot) = self.completed_by_seq.entry(entry.build) {
                        let record = CompletedBuildRecord {
                            build: entry.build,
                            tree: entry.record.request.tree,
                            target: entry.record.request.target.clone(),
                            wasm: *wasm,
                        };
                        let key = TreeCrateKey::new(record.tree, record.target.as_str());
                        slot.insert(record.clone());
                        if self.test_build_seqs.contains(&entry.build) {
                            self.completed_test_by_tree.insert(key, record);
                        } else {
                            self.completed_by_tree.insert(key, record);
                        }
                        builds_changed = true;
                        if wants_completed {
                            let completed = BuildCompleted {
                                build: entry.build,
                                target: entry.record.request.target.clone(),
                                wasm: *wasm,
                                cached_steps: *cached_steps,
                                ran_steps: *ran_steps,
                                diagnostics: diagnostics.clone(),
                            };
                            if let Some(event) = AgentEvent::from_value(seq, &completed) {
                                build_events.push(event);
                            }
                        }
                    }
                }
                BuildStatus::Failed { failed_crate, detail, diagnostics } => {
                    if let std::collections::btree_map::Entry::Vacant(slot) = self.failed_builds.entry(entry.build) {
                        slot.insert(FailedBuildRecord {
                            target: entry.record.request.target.clone(),
                            failed_crate: failed_crate.clone(),
                            detail: detail.clone(),
                            diagnostics: diagnostics.clone(),
                        });
                        builds_changed = true;
                        if wants_failed {
                            let failed = BuildFailed {
                                build: entry.build,
                                target: entry.record.request.target.clone(),
                                failed_crate: failed_crate.clone(),
                                detail: detail.clone(),
                                diagnostics: diagnostics.clone(),
                            };
                            if let Some(event) = AgentEvent::from_value(seq, &failed) {
                                build_events.push(event);
                            }
                        }
                    }
                }
            }
        }
        self.build_view_phase = ViewSyncPhase::Live;

        for event in build_events {
            turn.to(path::<AgentBus>(())).send(&BroadcastEvent { event })?;
        }
        if builds_changed {
            self.resume_pending_verifications_for_builds(turn)?;
            self.reconcile_all_agents(turn)?;
        }
        Ok(())
    }

    fn sync_agent_view(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Some(AgentAnswer::Colony(snapshot)) = self.watches.agent.value().cloned() else {
            return Ok(());
        };
        self.apply_agent_view(snapshot, turn)
    }

    fn apply_agent_view(&mut self, snapshot: AgentColonySnapshot, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        #[derive(Clone, Copy)]
        enum TurnDeltaKind {
            Prompted,
            TurnCompleted,
            Settled,
        }

        let is_live = self.agent_view_phase == ViewSyncPhase::Live;
        let mut needs_reconcile = false;
        let mut needs_snapshot = false;
        let mut needs_identities = false;
        let mut live_turns: Vec<(AgentId, SessionId, TurnStopReason, Str)> = Vec::new();

        for saved in snapshot.saved_states {
            if !is_live
                || (matches!(self.state_save_append, StateSaveAppendPhase::Idle)
                    && !self.dirty_state_saves.contains(&saved.actor))
            {
                self.saved_actor_states.insert(saved.actor, saved.state_envelope);
            }
        }

        for entry in snapshot.agents {
            let summary = entry.summary;
            let agent_id = summary.agent_id;
            let cur_turn_seq = match &entry.last_turn {
                AgentLastTurn::None => Seq::ZERO,
                AgentLastTurn::Completed { seq, .. } => *seq,
            };
            let prev = self.seen_agents.get(&agent_id).cloned();

            let (prev_prompt_seq, prev_turn_seq, prev_settle_seq) = match &prev {
                None => {
                    self.roster.sync_desk_agent(DeskAgentSpec {
                        agent_id,
                        label: summary.title.clone(),
                        provider: summary.config.profile.clone(),
                        model: model_selection_from_choice(summary.config.model.clone()),
                        effort: effort_selection_from_thought(summary.config.thought_level),
                        app_branch: summary.branch.clone(),
                        session: summary.session.clone(),
                    });
                    self.project_by_agent.insert(agent_id, stage_id_from_scope(summary.scope));
                    needs_reconcile = true;
                    needs_snapshot = true;

                    if matches!(summary.roster_state, AgentRosterState::Archived | AgentRosterState::Deleted) {
                        if self.roster.get(agent_id).is_some_and(AgentRecord::is_active) {
                            for archived_id in self.roster.archive_subtree(agent_id).unwrap_or_default() {
                                self.journaled_pauses.remove(&archived_id);
                            }
                        }
                    } else if !is_live {
                        if summary.phase == AgentPhase::Faulted {
                            let _ = self.roster.finish_turn(agent_id, AgentStatus::Error, summary.detail.clone());
                        } else if let AgentLastTurn::Completed {
                            seq,
                            session,
                            stop_reason: TurnStopReason::Refusal,
                            assistant_text,
                        } = &entry.last_turn
                        {
                            let is_latest = *session == summary.session
                                && *seq >= entry.last_settle_seq
                                && *seq >= entry.last_prompt_seq;
                            if is_latest {
                                let detail = if assistant_text.as_str().trim().is_empty() {
                                    Str::from_static("Turn refused")
                                } else {
                                    assistant_text.clone()
                                };
                                let _ = self.roster.finish_turn(agent_id, AgentStatus::Error, detail);
                            }
                        }
                    }

                    (Seq::ZERO, Seq::ZERO, Seq::ZERO)
                }
                Some(prev) => {
                    if summary.generation != prev.generation
                        || summary.session != prev.session
                        || summary.branch != prev.branch
                    {
                        self.roster.sync_desk_generation(
                            agent_id,
                            summary.session.clone(),
                            summary.branch.clone(),
                            summary.config.profile.clone(),
                            model_selection_from_choice(summary.config.model.clone()),
                            effort_selection_from_thought(summary.config.thought_level),
                        );
                        needs_reconcile = true;
                        needs_snapshot = true;
                        needs_identities = true;
                    } else if summary.config != prev.config
                        && self.roster.sync_desk_config(
                            agent_id,
                            summary.config.profile.clone(),
                            model_selection_from_choice(summary.config.model.clone()),
                            effort_selection_from_thought(summary.config.thought_level),
                        )
                    {
                        needs_snapshot = true;
                        needs_identities = true;
                    }

                    if summary.title != prev.title && self.roster.rename(agent_id, summary.title.clone()).is_ok() {
                        needs_snapshot = true;
                    }
                    if summary.scope != prev.scope {
                        self.project_by_agent.insert(agent_id, stage_id_from_scope(summary.scope));
                        needs_snapshot = true;
                    }

                    if entry.archive_count > prev.archive_count
                        && self.roster.get(agent_id).is_some_and(AgentRecord::is_active)
                    {
                        for archived_id in self.roster.archive_subtree(agent_id).unwrap_or_default() {
                            self.journaled_pauses.remove(&archived_id);
                        }
                        needs_snapshot = true;
                    }
                    match summary.roster_state {
                        AgentRosterState::Active | AgentRosterState::Recent => {
                            if self.roster.get(agent_id).is_some_and(AgentRecord::is_archived)
                                && self.roster.restore_agent(agent_id, true).is_ok()
                            {
                                needs_reconcile = true;
                                needs_snapshot = true;
                            }
                        }
                        AgentRosterState::Archived | AgentRosterState::Deleted => {
                            if self.roster.get(agent_id).is_some_and(AgentRecord::is_active) {
                                for archived_id in self.roster.archive_subtree(agent_id).unwrap_or_default() {
                                    self.journaled_pauses.remove(&archived_id);
                                }
                                needs_snapshot = true;
                            }
                        }
                    }

                    (prev.last_prompt_seq, prev.last_turn_seq, prev.last_settle_seq)
                }
            };

            if is_live {
                let mut deltas: Vec<(Seq, TurnDeltaKind)> = Vec::new();
                if entry.last_prompt_seq > prev_prompt_seq {
                    deltas.push((entry.last_prompt_seq, TurnDeltaKind::Prompted));
                }
                if cur_turn_seq > prev_turn_seq {
                    deltas.push((cur_turn_seq, TurnDeltaKind::TurnCompleted));
                }
                if entry.last_settle_seq > prev_settle_seq && entry.last_settle_seq != cur_turn_seq {
                    deltas.push((entry.last_settle_seq, TurnDeltaKind::Settled));
                }
                deltas.sort_by_key(|(seq, _)| *seq);

                for (_, kind) in deltas {
                    match kind {
                        TurnDeltaKind::Prompted => {
                            if self.roster.mark_turn_started(agent_id) {
                                needs_snapshot = true;
                            }
                        }
                        TurnDeltaKind::TurnCompleted => {
                            if let AgentLastTurn::Completed { session, stop_reason, assistant_text, .. } =
                                &entry.last_turn
                            {
                                if self.roster.get(agent_id).is_some_and(|rec| rec.session.matches(session)) {
                                    let (status, detail) = match stop_reason {
                                        TurnStopReason::EndTurn
                                        | TurnStopReason::MaxTokens
                                        | TurnStopReason::MaxTurns => (AgentStatus::Resting, Str::empty()),
                                        TurnStopReason::Refusal => {
                                            let detail = if assistant_text.as_str().trim().is_empty() {
                                                Str::from_static("Turn refused")
                                            } else {
                                                assistant_text.clone()
                                            };
                                            (AgentStatus::Error, detail)
                                        }
                                    };
                                    if self.roster.finish_turn(agent_id, status, detail) {
                                        needs_snapshot = true;
                                    }
                                    live_turns.push((agent_id, session.clone(), *stop_reason, assistant_text.clone()));
                                }
                            }
                        }
                        TurnDeltaKind::Settled => {
                            if summary.phase == AgentPhase::Faulted {
                                if self.roster.finish_turn(agent_id, AgentStatus::Error, summary.detail.clone()) {
                                    needs_snapshot = true;
                                }
                            } else if self.roster.clear_thinking(agent_id) {
                                needs_snapshot = true;
                            }
                        }
                    }
                }
            }

            self.seen_agents.insert(
                agent_id,
                SeenAgentEntry {
                    generation: summary.generation,
                    session: summary.session,
                    branch: summary.branch,
                    title: summary.title,
                    scope: summary.scope,
                    config: summary.config,
                    roster_state: summary.roster_state,
                    archive_count: entry.archive_count,
                    last_prompt_seq: entry.last_prompt_seq,
                    last_turn_seq: cur_turn_seq,
                    last_settle_seq: entry.last_settle_seq,
                },
            );
        }

        if !is_live {
            for agent_id in snapshot.paused {
                self.note_journaled_pause(AgentPauseChanged { agent_id, paused: true });
                self.roster.replay_pause(agent_id, true);
                needs_snapshot = true;
            }
        }

        self.agent_view_phase = ViewSyncPhase::Live;

        let archived_live: Vec<AgentId> = self
            .live_actors
            .keys()
            .copied()
            .filter(|id| self.roster.get(*id).is_some_and(AgentRecord::is_archived))
            .collect();
        if !archived_live.is_empty() {
            self.deliver_archive_controls(&archived_live, turn)?;
        }

        self.sync_colony_session_bindings(turn)?;

        for (agent_id, session, stop_reason, assistant_text) in live_turns {
            if let Some(record) = self.roster.get(agent_id) {
                let context_tokens = self.latest_turn_tokens.get(&session).copied().unwrap_or(0);
                let outcome = match stop_reason {
                    TurnStopReason::EndTurn | TurnStopReason::MaxTokens | TurnStopReason::MaxTurns => {
                        TurnOutcome::Completed
                    }
                    TurnStopReason::Refusal => TurnOutcome::Failed,
                };
                let done = TurnDone {
                    session: aethereal_bloomery_journal::AgentSessionId::new(record.agent_id, 1),
                    outcome,
                    context_tokens,
                    context_limit_tokens: 0,
                    summary: assistant_text,
                    attachments: Vec::new(),
                };
                turn.to(path::<AgentBus>(())).send(&DeliverTurnDone { target: record.actor_path.clone(), done })?;
            }
        }

        if needs_reconcile {
            self.reconcile_all_agents(turn)?;
        }
        if needs_identities {
            self.push_all_live_identities(turn)?;
        }
        if needs_snapshot {
            self.publish_colony_snapshot(turn)?;
        } else {
            self.flush_agent_saves(turn)?;
        }
        Ok(())
    }

    /// Tells the live actor at `target` what the colony holds of `agent_id`: who it is, and that it is paused when it
    /// is held so.
    ///
    /// A control sent while no actor stood at the path reached nobody, so an agent paused before its actor is live has
    /// not been told.
    fn introduce_agent(&self, agent_id: AgentId, target: ActorPath, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let identity = self.identity_for(agent_id);
        turn.to(path::<AgentBus>(())).send(&DeliverIdentity { target: target.clone(), identity })?;
        if self.roster.get(agent_id).is_some_and(AgentRecord::is_held) {
            turn.to(path::<AgentBus>(())).send(&DeliverControl { target, control: AgentControl::Pause })?;
        }
        Ok(())
    }

    fn push_all_live_identities(&self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let ids: Vec<AgentId> = self.roster.iter().filter(|r| r.is_active()).map(|r| r.agent_id).collect();
        for id in ids {
            if let Some(record) = self.roster.get(id) {
                let identity = self.identity_for(id);
                turn.to(path::<AgentBus>(())).send(&DeliverIdentity { target: record.actor_path.clone(), identity })?;
            }
        }
        Ok(())
    }

    /// Synchronizes every active roster agent's bound ACP [`SessionId`] into [`AcpSessions`] and unbinds stale or
    /// archived sessions so colony and session-local tools track Desk generations cleanly.
    fn sync_colony_session_bindings(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let mut desired: BTreeMap<SessionId, AgentId> = BTreeMap::new();
        for record in self.roster.iter() {
            if record.is_active()
                && let Some(session) = record.session.session()
            {
                desired.insert(session.clone(), record.agent_id);
            }
        }

        let stale: Vec<SessionId> = self
            .bound_colony_sessions
            .iter()
            .filter(|(session, agent_id)| desired.get(*session) != Some(*agent_id))
            .map(|(session, _)| session.clone())
            .collect();
        for session in stale {
            self.bound_colony_sessions.remove(&session);
            if !desired.contains_key(&session) {
                turn.to(path::<AcpSessions>(()))
                    .send(&BindSessionColony { session, colony: SessionColony::Unbound })?;
            }
        }

        for (session, agent_id) in desired {
            if self.bound_colony_sessions.get(&session) != Some(&agent_id) {
                self.bound_colony_sessions.insert(session.clone(), agent_id);
                turn.to(path::<AcpSessions>(()))
                    .send(&BindSessionColony { session, colony: SessionColony::Agent(agent_id) })?;
            }
        }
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
            self.reconcile_all_agents(turn)?;
            self.publish_colony_snapshot(turn)?;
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

    /// Appends the agent states and pauses the journal does not hold yet as one batch, unless one is in flight: its
    /// answer flushes what has changed since.
    fn flush_agent_saves(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if matches!(self.state_save_append, StateSaveAppendPhase::InFlight { .. }) {
            return Ok(());
        }
        let pauses = self.unjournaled_pauses();
        if self.dirty_state_saves.is_empty() && pauses.is_empty() {
            return Ok(());
        }

        let dirty = core::mem::take(&mut self.dirty_state_saves);
        let mut batch = Batch::new();
        let mut count = 0_usize;
        for actor in dirty {
            let Some(state_envelope) = self.saved_actor_states.get(&actor).cloned() else {
                continue;
            };
            if let Err(error) = batch.event(&AgentStateSaved { actor: actor.clone(), state_envelope }, Cause::Seed) {
                turn.log(Level::Warn, format_args!("failed to stage AgentStateSaved for `{actor}`: {error}"));
                continue;
            }
            count += 1;
        }
        for change in &pauses {
            if let Err(error) = batch.event(change, Cause::Seed) {
                turn.log(Level::Warn, format_args!("failed to stage the pause of agent {}: {error}", change.agent_id));
                continue;
            }
            count += 1;
        }
        if count == 0 {
            return Ok(());
        }
        let raw_batch = to_bytes(&batch)?;
        let Ok(batch_blob) = turn.put(raw_batch) else {
            turn.log(Level::Warn, format_args!("failed to stage the journal batch of agent states and pauses"));
            return Ok(());
        };
        let append_id = self.next_state_save_append_id;
        self.next_state_save_append_id = self.next_state_save_append_id.saturating_add(1);
        let expect_head = self.latest_view_seq();
        turn.to(path::<Journal>(()))
            .ask(&Append { expect_head, batch: batch_blob.clone() }, &AppendingAgentState { append_id })?;
        self.state_save_append = StateSaveAppendPhase::InFlight { append_id, batch: batch_blob, pauses };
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
    ) -> Result<SpawnChildResult, Fault> {
        let initial_prompt = spec.initial_prompt.clone();
        match self.roster.spawn_child(parent, spec) {
            Ok(agent_id) => {
                let depth = self.roster.depth_of(agent_id);
                let lifetime = self.roster.get(agent_id).map_or(AgentLifetime::Ephemeral, |record| record.lifetime);
                if let InitialPrompt::Text(prompt_text) = initial_prompt {
                    self.cortex_requests
                        .push(CortexRequest::Prompt { agent_id, request: PromptRequest::new(prompt_text) });
                    self.roster.mark_turn_started(agent_id);
                }
                if let Ok(session) = agent_wire_session_id(agent_id.session(1)) {
                    let _ = self.roster.bind_session(agent_id, session);
                }
                self.sync_colony_session_bindings(turn)?;
                self.reconcile_agent(agent_id, turn)?;
                self.publish_colony_snapshot(turn)?;
                Ok(SpawnChildResult::Spawned { agent_id, depth, lifetime })
            }
            Err(error) => Ok(SpawnChildResult::Refused { error }),
        }
    }

    fn invoke_agent_tool_direct(
        &mut self,
        agent_id: AgentId,
        tool_name: Str,
        arguments_json: Str,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(actor_path) = self.roster.get(agent_id).map(|record| record.actor_path.clone()) else {
            let result = ColonyToolResult {
                agent_id,
                tool_name,
                succeeded: false,
                output: text!("unknown colony agent {agent_id}"),
            };
            turn.to(path::<Colony>(())).send(&EmitColonyToolResult(result))?;
            return Ok(());
        };
        let Some(offered) = self.offered_by_path.get(&actor_path).cloned() else {
            let result = ColonyToolResult {
                agent_id,
                tool_name,
                succeeded: false,
                output: Str::from_static("Agent has no live offered tools."),
            };
            turn.to(path::<Colony>(())).send(&EmitColonyToolResult(result))?;
            return Ok(());
        };
        let Some(sheet) =
            offered.colony_tools.iter().chain(offered.session_tools.iter()).find(|s| s.name == tool_name).cloned()
        else {
            let result = ColonyToolResult {
                agent_id,
                tool_name: tool_name.clone(),
                succeeded: false,
                output: text!("Agent offers no tool `{tool_name}`."),
            };
            turn.to(path::<Colony>(())).send(&EmitColonyToolResult(result))?;
            return Ok(());
        };
        let args = if arguments_json.as_str().trim().is_empty() {
            "{}"
        } else {
            arguments_json.as_str()
        };
        let wire_bytes = match sheet.input.bytes_of(args, &mut Budget::new(1 << 20)) {
            Ok(bytes) => bytes,
            Err(error) => {
                let result = ColonyToolResult {
                    agent_id,
                    tool_name,
                    succeeded: false,
                    output: text!("Invalid JSON arguments: {error}"),
                };
                turn.to(path::<Colony>(())).send(&EmitColonyToolResult(result))?;
                return Ok(());
            }
        };
        let Ok(input) = turn.put(wire_bytes) else {
            let result = ColonyToolResult {
                agent_id,
                tool_name,
                succeeded: false,
                output: Str::from_static("Failed to allocate tool input bytes."),
            };
            turn.to(path::<Colony>(())).send(&EmitColonyToolResult(result))?;
            return Ok(());
        };
        let call = Call { tool: tool_name.clone(), input, caller: Caller::Owner };
        turn.to(offered.worker)
            .ask(&call, &BridgeToolCallContext::Direct { agent_id, tool_name, output: sheet.output })?;
        Ok(())
    }
}

#[actor(
    parent = Anywhere,
    depends(AgentBus, Colony, Journal, Reactors, Library, AcpSessions, StageBus, Tools),
    spawns(AgentActor, HumanMailbox)
)]
impl ColonyRuntime {
    fn begin(config: ColonyRuntimeConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        turn.to(path::<AgentBus>(())).send(&SubscribeColonyBridge)?;
        turn.to(path::<Colony>(())).send(&SubscribeColonyRuntime)?;

        let mut watches = ColonyWatches::default();
        let _ = watches.genesis.watch(GenesisQuery::Current, turn, ColonyWatch::Genesis)?;
        let _ = watches.branch.watch(BranchQuery::All, turn, ColonyWatch::Branch)?;
        let _ = watches.build.watch(BuildQuery::All, turn, ColonyWatch::Build)?;
        let _ = watches.agent.watch(AgentQuery::Colony, turn, ColonyWatch::Agent)?;

        let loader = AgentBundleLoader::default();
        let supervisor = turn.path().clone();
        let roster = AgentRoster::with_supervisor(supervisor.clone(), config.max_depth, config.ephemeral_policy);
        let dispatcher = ColonyWorker::Active(turn.me().protocol::<ColonyDispatcher>());
        turn.to(path::<AcpSessions>(())).send(&UpdateColonySnapshot {
            snapshot: AcpColonySnapshot {
                revision: 0,
                supervisor: ColonySupervisor::Root(supervisor),
                agents: Vec::new(),
                dispatcher,
            },
        })?;

        Ok(Self {
            roster,
            compaction: config.compaction,
            circuit_breaker: CircuitBreaker::new(config.max_autonomous_hops),
            loader,
            projected_inbox: HumanInbox::default(),
            pending_inbox_reads: Vec::new(),
            pending_human_notices: Vec::new(),
            next_patch_id: PatchId::new(1),
            offered_by_path: BTreeMap::new(),
            registered_actors: BTreeMap::new(),
            colony_revision: 0,
            cortex_requests: Vec::new(),
            project_by_agent: BTreeMap::new(),
            patches: Vec::new(),
            session_scopes: BTreeMap::new(),
            published_kinds: BTreeMap::new(),
            requested_builds: BTreeMap::new(),
            completed_by_tree: BTreeMap::new(),
            completed_test_by_tree: BTreeMap::new(),
            completed_by_seq: BTreeMap::new(),
            test_build_seqs: BTreeSet::new(),
            failed_builds: BTreeMap::new(),
            analyse_steps: Ephemeral::default(),
            pending_verifications: BTreeMap::new(),
            next_verify_id: 1,
            latest_turn_tokens: BTreeMap::new(),
            watches: Ephemeral::new(watches),
            branch_view_phase: ViewSyncPhase::Initial,
            build_view_phase: ViewSyncPhase::Initial,
            agent_view_phase: ViewSyncPhase::Initial,
            retry_watch: RetryWatchPhase::Idle,
            seen_agents: BTreeMap::new(),
            bound_colony_sessions: BTreeMap::new(),
            branch_commits: BTreeMap::new(),
            branch_trees: BTreeMap::new(),
            live_human: LiveHumanActor::Unspawned,
            human_code_source: CodeSource::Inherit,
            live_actors: BTreeMap::new(),
            last_known_good: BTreeMap::new(),
            pending_swaps: BTreeMap::new(),
            pending_respawns: Vec::new(),
            awaiting_begin_rollback: Vec::new(),
            failed_swaps: BTreeMap::new(),
            next_hot_swap_id: 1,
            saved_actor_states: BTreeMap::new(),
            dirty_state_saves: BTreeSet::new(),
            journaled_pauses: BTreeSet::new(),
            state_save_append: StateSaveAppendPhase::Idle,
            next_state_save_append_id: 1,
        })
    }

    /// Registers a top-level root colony agent and publishes an updated [`ColonySnapshot`] to [`AcpSessions`].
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

    /// Spawns a child colony agent under `cmd.parent` in the roster.
    #[request]
    fn spawn_child_agent(
        &mut self,
        cmd: SpawnChildAgent,
        turn: &mut Turn<'_, Self>,
    ) -> Result<SpawnChildResult, Fault> {
        self.handle_spawn_request(cmd.parent, cmd.spec, turn)
    }

    /// Receives an authoritative per-session [`ToolScope`] update from [`AcpSessions`] and pushes refreshed
    /// [`AgentIdentity`] records to the agent and its direct children.
    #[tell]
    fn colony_session_scope(&mut self, scope: ColonySessionScope, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        match scope.scope {
            SessionScope::Active(tool_scope) => {
                self.session_scopes.insert(scope.agent_id, tool_scope);
            }
            SessionScope::Inactive => {
                self.session_scopes.remove(&scope.agent_id);
            }
        }
        self.push_identity_and_children(scope.agent_id, turn)
    }

    /// Receives live per-turn token usage telemetry from [`AcpSessions`] for [`DeliverTurnDone`].
    #[tell]
    fn colony_turn_telemetry(&mut self, telemetry: ColonyTurnTelemetry) -> Result<(), Fault> {
        self.latest_turn_tokens.insert(telemetry.session, telemetry.context_tokens);
        Ok(())
    }

    /// Binds a live registered actor path to its durable [`AgentId`] and pushes its authoritative [`AgentIdentity`].
    #[tell]
    fn bind_actor_path(&mut self, bind: BindAgentActorPath, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if self.roster.bind_actor(bind.agent_id, bind.actor.clone()).is_err() {
            return Ok(());
        }
        self.introduce_agent(bind.agent_id, logical_actor_path(&bind.actor), turn)?;
        self.publish_colony_snapshot(turn)
    }

    /// Binds a durable ACP [`SessionId`] to `bind.agent_id` and exposes the three fixed colony tools in that session.
    #[tell]
    fn bind_session(&mut self, bind: BindAgentSession, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if self.roster.bind_session(bind.agent_id, bind.session).is_err() {
            return Ok(());
        }
        self.sync_colony_session_bindings(turn)?;
        self.publish_colony_snapshot(turn)
    }

    /// Applies `Pause`, `Resume`, `StopTurn`, `Archive`, or `Wake` with subtree cascades and native `terminate_child`.
    #[request]
    fn control_agent(&mut self, cmd: ControlAgent, turn: &mut Turn<'_, Self>) -> Result<ControlAgentResult, Fault> {
        let affected = match cmd.control {
            AgentControl::Pause => self.roster.pause_subtree(cmd.agent_id, cmd.reason),
            AgentControl::Resume => self.roster.resume_subtree(cmd.agent_id),
            AgentControl::StopTurn => self.roster.stop_turn_subtree(cmd.agent_id),
            AgentControl::Archive => self.roster.archive_subtree(cmd.agent_id),
            AgentControl::Wake => self.roster.wake_agent(cmd.agent_id),
        };

        let affected = match affected {
            Ok(ids) => ids,
            Err(error) => return Ok(ControlAgentResult::Refused { error }),
        };

        if cmd.control == AgentControl::Archive {
            self.deliver_archive_controls(&affected, turn)?;
            self.sync_colony_session_bindings(turn)?;
        } else {
            for &id in &affected {
                if let Some(record) = self.roster.get(id) {
                    turn.to(path::<AgentBus>(()))
                        .send(&DeliverControl { target: record.actor_path.clone(), control: cmd.control })?;
                }
            }
        }
        if cmd.control == AgentControl::Resume {
            self.circuit_breaker.record_human_input();
        }
        self.publish_colony_snapshot(turn)?;
        Ok(ControlAgentResult::Applied { affected })
    }

    /// Updates which agent is currently selected/viewed by the human (holding or restarting ephemeral `Done` timers).
    #[tell]
    fn select_agent(&mut self, cmd: SelectAgent, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let now_millis = Self::now_millis(turn);
        if let Some((agent_id, deadline_millis)) = self.roster.select_agent(cmd.selected, now_millis) {
            self.schedule_ephemeral_sweep(agent_id, deadline_millis, turn)?;
        }
        self.publish_colony_snapshot(turn)
    }

    /// Promotes an ephemeral agent to [`AgentLifetime::Persistent`] (`Keep`), cancelling its auto-archive timer.
    #[tell]
    fn keep_agent(&mut self, cmd: KeepAgent, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if self.roster.keep_agent(cmd.agent_id).is_ok() {
            self.publish_colony_snapshot(turn)?;
        }
        Ok(())
    }

    /// Restores an archived agent as [`AgentLifetime::Persistent`], optionally restoring its archived-with-parent subtree.
    #[request]
    fn restore_agent(&mut self, cmd: RestoreAgent, turn: &mut Turn<'_, Self>) -> Result<RestoreAgentResult, Fault> {
        match self.roster.restore_agent(cmd.agent_id, cmd.restore_subtree) {
            Ok(agents) => {
                self.sync_colony_session_bindings(turn)?;
                for &id in &agents {
                    self.reconcile_agent(id, turn)?;
                }
                self.publish_colony_snapshot(turn)?;
                Ok(RestoreAgentResult::Restored { agents })
            }
            Err(error) => Ok(RestoreAgentResult::Refused { error }),
        }
    }

    /// Updates mutable `(model, effort)` within an agent's locked provider, refusing any provider change.
    #[request]
    fn update_agent_model(
        &mut self,
        cmd: UpdateAgentModel,
        turn: &mut Turn<'_, Self>,
    ) -> Result<UpdateAgentModelResult, Fault> {
        match self.roster.update_model_and_effort(cmd.agent_id, &cmd.provider, cmd.model, cmd.effort) {
            Ok(()) => {
                if let Some(record) = self.roster.get(cmd.agent_id)
                    && let Some(session) = record.session.session().cloned()
                {
                    if let Some(model) = record.model.model().cloned() {
                        turn.to(path::<AcpSessions>(())).send(&aethereal_bloomery_acp::SetSessionConfig {
                            session: session.clone(),
                            config: aethereal_bloomery_acp::SessionConfig::Model(model),
                        })?;
                    }
                    if let Some(level) = record.effort.effort() {
                        turn.to(path::<AcpSessions>(())).send(&aethereal_bloomery_acp::SetSessionConfig {
                            session,
                            config: aethereal_bloomery_acp::SessionConfig::ThoughtLevel(level),
                        })?;
                    }
                }
                self.push_identity_and_children(cmd.agent_id, turn)?;
                Ok(UpdateAgentModelResult::Updated)
            }
            Err(error) => Ok(UpdateAgentModelResult::Refused { error }),
        }
    }

    /// Opens a local `codeBranch` on a persistent agent (refused for ephemeral agents).
    #[request]
    fn open_code_branch(
        &mut self,
        cmd: OpenCodeBranch,
        turn: &mut Turn<'_, Self>,
    ) -> Result<OpenCodeBranchResult, Fault> {
        match open_code_branch(&mut self.roster, cmd.agent_id, cmd.branch) {
            Ok(()) => {
                self.clear_failed_swaps_subtree(cmd.agent_id);
                self.publish_colony_snapshot(turn)?;
                self.ensure_view_watches(turn)?;
                self.reconcile_all_agents(turn)?;
                Ok(OpenCodeBranchResult::Opened)
            }
            Err(error) => Ok(OpenCodeBranchResult::Refused { error }),
        }
    }

    /// Switches live replaceable `HumanActor`'s code source (`Inherit` or `Branch(head)` for `Origin::Locked` swap).
    #[tell]
    fn set_human_code_source(&mut self, cmd: SetHumanCodeSource, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.human_code_source = cmd.source;
        self.failed_swaps.remove(&SwapSlot::Human);
        self.publish_colony_snapshot(turn)?;
        self.ensure_view_watches(turn)?;
        self.reconcile_human(turn)
    }

    /// Configures live `HumanActor`'s deterministic [`AutoTriagePolicy`].
    #[tell]
    fn set_human_auto_triage(&mut self, cmd: SetHumanAutoTriage, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.deliver_human_notice(PendingHumanNotice::SetAutoTriage(HumanSetAutoTriage { policy: cmd.policy }), turn)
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

        let sender =
            self.roster.get(cmd.agent_id).map_or_else(|| self.human_logical_path(), |record| record.actor_path.clone());

        if let Err(error) = complete_code_promotion(&mut self.roster, cmd.agent_id) {
            return Ok(PromoteCodeBranchResult::Refused { error });
        }

        match &plan.target {
            PromotionTarget::AncestorBranch { .. } => Ok(PromoteCodeBranchResult::PromotedToAncestor { plan }),
            PromotionTarget::HumanInboxEngineMain => {
                let patch_id = self.alloc_patch_id();
                let patch_ref = match cmd.patch_ref {
                    PromotionPatchRef::Staged(r) => DataLinkPatch::Patch(r),
                    PromotionPatchRef::Unstaged => DataLinkPatch::None,
                };
                let summary_body = text!(
                    "Promote `{}` into `{}` (patch {patch_id}, {} verifying build(s)).",
                    plan.source_branch.to_ref_name(),
                    HeadRef::EngineMain.to_ref_name(),
                    cmd.build_ids.len()
                );
                self.deliver_human_notice(
                    PendingHumanNotice::PatchEntry(RecordPatchEntry {
                        sender,
                        patch_ref,
                        diff_blob: cmd.diff_blob,
                        title: cmd.summary,
                        summary: summary_body,
                        occurred_at_millis: Self::now_millis(turn),
                    }),
                    turn,
                )?;

                Ok(PromoteCodeBranchResult::SubmittedToHumanInbox { plan, patch_id })
            }
        }
    }

    /// Records a `codeBranch` build outcome, retaining last-known-good `.wasm` and posting `CompileError` to live
    /// `HumanActor` on failure.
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
                let report = match record_compile_failure(
                    &mut self.roster,
                    cmd.agent_id,
                    &source_branch,
                    diagnostic,
                    Self::now_millis(turn),
                    InboxEntryId::new(0),
                    attachment,
                ) {
                    Ok(report) => report,
                    Err(error) => return Ok(RecordCodeBuildResult::Refused { error }),
                };
                let entry = report.inbox_entry.clone();
                let file_path = self
                    .roster
                    .get(cmd.agent_id)
                    .and_then(|record| self.loader.manifest_for(&record.archetype))
                    .map_or_else(|| Str::from_static("agent.rs"), |m| m.source_file.clone());
                self.deliver_human_notice(
                    PendingHumanNotice::CompileError(RecordCompileError {
                        sender: entry.sender,
                        branch: source_branch,
                        file_path,
                        diagnostic: entry.body,
                        occurred_at_millis: entry.created_at_millis,
                    }),
                    turn,
                )?;
                self.publish_colony_snapshot(turn)?;
                Ok(RecordCodeBuildResult::RolledBack { report })
            }
        }
    }

    /// Delivers mail from `HumanActor` to `cmd.target` and resets the autonomous turn circuit breaker.
    #[tell]
    fn send_human_mail(&mut self, cmd: SendHumanMail, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.circuit_breaker.record_human_input();
        let Some(target_path) = self.roster.get(cmd.target).map(|r| r.actor_path.clone()) else {
            return Ok(());
        };
        let mut mail = cmd.mail;
        mail.sender = self.human_logical_path();
        if mail.sent_at_millis == 0 {
            mail.sent_at_millis = Self::now_millis(turn);
        }
        turn.to(path::<AgentBus>(())).send(&DeliverMail { to: target_path, mail })?;
        Ok(())
    }

    /// Forwards a completed LLM cortex turn to `cmd.target` through `AgentBus`.
    #[tell]
    fn forward_turn_done(&mut self, cmd: ForwardTurnDone, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if let Some(target_path) = self.roster.get(cmd.target).map(|r| r.actor_path.clone()) {
            turn.to(path::<AgentBus>(())).send(&DeliverTurnDone { target: target_path, done: cmd.done })?;
        }
        Ok(())
    }

    /// Forwards a mark-read command directly to live `HumanActor` and refreshes the Desk projection.
    #[tell]
    fn mark_inbox_read(&mut self, cmd: MarkInboxEntryRead, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.deliver_human_notice(PendingHumanNotice::MarkRead(MarkHumanInboxRead { entry_id: cmd.entry_id }), turn)
    }

    /// Forwards a mark-resolved command directly to live `HumanActor` and refreshes the Desk projection.
    #[tell]
    fn resolve_inbox_entry(&mut self, cmd: ResolveInboxEntry, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.deliver_human_notice(
            PendingHumanNotice::ResolveEntry(ResolveHumanInboxEntry { entry_id: cmd.entry_id }),
            turn,
        )
    }

    /// Handles live Desk and Viewer colony actions routed directly through [`Colony`].
    #[tell]
    fn on_colony_action(&mut self, action: ColonyAction, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        match action {
            ColonyAction::CreateAgent { project, label, archetype, provider, model, lifetime } => {
                let Ok(profile) =
                    AgentProfileName::parse(provider.as_str()).or_else(|_| AgentProfileName::parse("agy"))
                else {
                    return Ok(());
                };
                let mut spec = RootAgentSpec::persistent_default(label, profile);
                spec.lifetime = lifetime;
                if let ColonyArchetypeChoice::Kind(kind) = archetype {
                    spec.archetype = kind;
                }
                if !model.is_empty() {
                    spec.model = ModelId::parse(model.as_str())
                        .map_or(ModelSelection::ProviderDefault, ModelSelection::Explicit);
                }
                if let Ok(agent_id) = self.roster.spawn_root(spec) {
                    self.project_by_agent.insert(agent_id, project);
                    if let Ok(session) = agent_wire_session_id(agent_id.session(1)) {
                        let _ = self.roster.bind_session(agent_id, session);
                    }
                    self.sync_colony_session_bindings(turn)?;
                    self.reconcile_agent(agent_id, turn)?;
                    self.publish_colony_snapshot(turn)?;
                }
            }
            ColonyAction::KeepAgent { agent_id } => {
                if self.roster.keep_agent(agent_id).is_ok() {
                    self.publish_colony_snapshot(turn)?;
                }
            }
            ColonyAction::RestoreAgent { agent_id, restore_subtree } => {
                if let Ok(restored) = self.roster.restore_agent(agent_id, restore_subtree) {
                    self.sync_colony_session_bindings(turn)?;
                    for id in restored {
                        self.reconcile_agent(id, turn)?;
                    }
                    self.publish_colony_snapshot(turn)?;
                }
            }
            ColonyAction::ControlAgent { agent_id, control, reason } => {
                let affected = match control {
                    AgentControl::Pause => self.roster.pause_subtree(agent_id, reason),
                    AgentControl::Resume => self.roster.resume_subtree(agent_id),
                    AgentControl::StopTurn => self.roster.stop_turn_subtree(agent_id),
                    AgentControl::Archive => self.roster.archive_subtree(agent_id),
                    AgentControl::Wake => self.roster.wake_agent(agent_id),
                };
                if let Ok(ids) = affected {
                    if control == AgentControl::Archive {
                        self.deliver_archive_controls(&ids, turn)?;
                        self.sync_colony_session_bindings(turn)?;
                    } else {
                        for &id in &ids {
                            if let Some(record) = self.roster.get(id) {
                                turn.to(path::<AgentBus>(()))
                                    .send(&DeliverControl { target: record.actor_path.clone(), control })?;
                            }
                        }
                    }
                    if control == AgentControl::Resume {
                        self.circuit_breaker.record_human_input();
                    }
                    self.publish_colony_snapshot(turn)?;
                }
            }
            ColonyAction::SelectAgent { selected } => {
                let now_millis = Self::now_millis(turn);
                let selected = SelectedAgent::from_option(selected.agent_id());
                if let Some((released, deadline_millis)) = self.roster.select_agent(selected, now_millis) {
                    self.schedule_ephemeral_sweep(released, deadline_millis, turn)?;
                }
                self.publish_colony_snapshot(turn)?;
            }
            ColonyAction::OpenCodeBranch { agent_id, branch } => {
                if open_code_branch(&mut self.roster, agent_id, branch).is_ok() {
                    self.clear_failed_swaps_subtree(agent_id);
                    self.publish_colony_snapshot(turn)?;
                    self.ensure_view_watches(turn)?;
                    self.reconcile_all_agents(turn)?;
                }
            }
            ColonyAction::ResetCodeBranch { agent_id } => {
                if reset_code_branch(&mut self.roster, agent_id).is_ok() {
                    self.clear_failed_swaps_subtree(agent_id);
                    self.publish_colony_snapshot(turn)?;
                    self.reconcile_all_agents(turn)?;
                }
            }
            ColonyAction::PromoteCodeBranch { agent_id, summary, diff_text, diff_blob, build_ids } => {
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
                    let sender = self
                        .roster
                        .get(agent_id)
                        .map_or_else(|| self.human_logical_path(), |record| record.actor_path.clone());
                    if complete_code_promotion(&mut self.roster, agent_id).is_ok() {
                        if matches!(target, PromotionTarget::HumanInboxEngineMain) {
                            let patch_id = self.alloc_patch_id();
                            let patch = Patch {
                                patch_id,
                                author: agent_id,
                                source_branch,
                                target_branch: HeadRef::EngineMain,
                                summary: summary.clone(),
                                diff_blob,
                                build_ids,
                                review_card: PatchReviewCard::default(),
                                sabi_evidence: Vec::new(),
                                preview_wasm: PatchPreviewWasm::Absent,
                            };
                            let patch_ref =
                                Batch::new().stage(&patch).map_or(DataLinkPatch::None, DataLinkPatch::Patch);
                            let body = text!(
                                "Promote `{}` into `{}` (patch {patch_id}).",
                                patch.source_branch.to_ref_name(),
                                HeadRef::EngineMain.to_ref_name(),
                            );
                            self.patches.retain(|existing| existing.patch.patch_id != patch_id);
                            self.patches.push(ColonyPatchSummary { patch, diff_text });
                            self.deliver_human_notice(
                                PendingHumanNotice::PatchEntry(RecordPatchEntry {
                                    sender,
                                    patch_ref,
                                    diff_blob,
                                    title: summary,
                                    summary: body,
                                    occurred_at_millis: Self::now_millis(turn),
                                }),
                                turn,
                            )?;
                        }
                        self.publish_colony_snapshot(turn)?;
                    }
                }
            }
            ColonyAction::HotSwapCodeBranch { agent_id } => {
                self.clear_failed_swaps_subtree(agent_id);
                self.ensure_view_watches(turn)?;
                self.reconcile_agent(agent_id, turn)?;
                self.publish_colony_snapshot(turn)?;
            }
            ColonyAction::SendHumanMail { target, body } => {
                self.circuit_breaker.record_human_input();
                if let Some(target_path) = self.roster.get(target).map(|r| r.actor_path.clone()) {
                    let mail = AgentMail::new(self.human_logical_path(), body).at_millis(Self::now_millis(turn));
                    turn.to(path::<AgentBus>(())).send(&DeliverMail { to: target_path, mail })?;
                    self.publish_colony_snapshot(turn)?;
                }
            }
            ColonyAction::InvokeAgentTool { agent_id, tool_name, arguments_json } => {
                self.invoke_agent_tool_direct(agent_id, tool_name, arguments_json, turn)?;
            }
            ColonyAction::MarkInboxRead { entry_id } => {
                self.deliver_human_notice(PendingHumanNotice::MarkRead(MarkHumanInboxRead { entry_id }), turn)?;
            }
            ColonyAction::ResolveInboxEntry { entry_id } => {
                self.deliver_human_notice(PendingHumanNotice::ResolveEntry(ResolveHumanInboxEntry { entry_id }), turn)?;
            }
            ColonyAction::ResolvePatch { patch_id } => {
                let matching_diff_blob =
                    self.patches.iter().find(|p| p.patch.patch_id == patch_id).map(|p| p.patch.diff_blob);
                let prev_len = self.patches.len();
                self.patches.retain(|p| p.patch.patch_id != patch_id);
                if let Some(diff_blob) = matching_diff_blob {
                    self.deliver_human_notice(
                        PendingHumanNotice::ResolvePatch(ResolveHumanInboxPatch { diff_blob }),
                        turn,
                    )?;
                }
                if self.patches.len() != prev_len {
                    self.publish_colony_snapshot(turn)?;
                }
            }
            ColonyAction::SetHumanAutoTriage { policy } => {
                self.deliver_human_notice(PendingHumanNotice::SetAutoTriage(HumanSetAutoTriage { policy }), turn)?;
            }
            ColonyAction::UpdateSettings {
                max_spawn_depth,
                max_autonomous_hops,
                ephemeral_auto_archive,
                compact_after_tokens,
                idle_hibernate,
            } => {
                self.roster.set_max_depth(u16::from(max_spawn_depth));
                self.circuit_breaker.set_max_autonomous_hops(max_autonomous_hops);
                let policy = match ephemeral_auto_archive {
                    ColonyArchivePolicy::AfterSeconds(seconds) => EphemeralArchivePolicy::AfterSeconds(seconds),
                    ColonyArchivePolicy::Manual => EphemeralArchivePolicy::Manual,
                };
                self.roster.set_ephemeral_policy(policy);
                if let ColonyCompactThreshold::Tokens(tokens) = compact_after_tokens {
                    self.compaction.default_policy.compact_after_tokens = u64::from(tokens);
                }
                if let ColonyIdleHibernate::Seconds(seconds) = idle_hibernate {
                    self.compaction.default_policy.idle_hibernate_seconds = seconds;
                }
                self.push_all_live_identities(turn)?;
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
            self.sync_colony_session_bindings(turn)?;
            self.publish_colony_snapshot(turn)?;
        }
        Ok(())
    }

    /// Reads live `HumanActor`'s authoritative [`HumanInbox`] (or the cached projection if not yet booted).
    #[request]
    fn read_inbox(&mut self, _: ReadColonyInbox, turn: &mut Turn<'_, Self>) -> Result<Reply<HumanInbox>, Fault> {
        if let LiveHumanActor::Live { mailbox, .. } = self.live_human {
            let (held, later) = turn.hold();
            self.pending_inbox_reads.push(held);
            turn.to(mailbox).ask(&ReadHumanActorInbox, &ReadingHumanInbox)?;
            return Ok(Reply::Later(later));
        }
        Ok(Reply::Now(self.effective_inbox()))
    }

    /// Answers the effective `codeBranch` inheritance and monotonic promotion target for `query.agent_id`.
    #[request]
    fn query_code_inheritance(&mut self, query: QueryCodeInheritance) -> Result<CodeInheritance, Fault> {
        let effective_source = match effective_code_source(&self.roster, query.agent_id) {
            Ok(source) => source,
            Err(error) => return Ok(CodeInheritance::Refused { error }),
        };
        let promotion_target = match super::code::nearest_code_ancestor(&self.roster, query.agent_id) {
            Ok(target) => target,
            Err(error) => return Ok(CodeInheritance::Refused { error }),
        };
        let last_known_good_wasm =
            self.roster.get(query.agent_id).map_or(KnownGoodWasm::None, |record| record.last_known_good_wasm);
        Ok(CodeInheritance::Resolved { effective_source, promotion_target, last_known_good_wasm })
    }

    /// Answers a full read-only snapshot of [`ColonyRuntime`]'s live colony state.
    #[request]
    fn query_state(&mut self, _: QueryColonyState) -> Result<ColonyStateSnapshot, Fault> {
        let human = match &self.live_human {
            LiveHumanActor::Unspawned => HumanActorSnapshot::Unspawned,
            LiveHumanActor::Live { logical_path, concrete_path, target, .. } => HumanActorSnapshot::Live {
                logical_path: logical_path.clone(),
                concrete_path: concrete_path.clone(),
                target: target.clone(),
            },
        };
        Ok(ColonyStateSnapshot {
            supervisor: self.roster.supervisor().clone(),
            human,
            human_code_source: self.human_code_source.clone(),
            agents: self.roster.iter().cloned().collect(),
            selected: SelectedAgent::from_option(self.roster.selected()),
            inbox: self.effective_inbox(),
            deployed_agents: self.loader.deployed_agents.clone(),
            published_bundle_keys: self.loader.published_modules.keys().copied().collect(),
            circuit_breaker_hops: self.circuit_breaker.consecutive_hops(),
            circuit_breaker_tripped: self.circuit_breaker.is_tripped(),
            cortex_requests: self.cortex_requests.clone(),
        })
    }

    /// Handles `AgentBus` bridge events emitted by live `#[agent]` actors (including live `HumanActor` and nested
    /// WASM children).
    #[tell]
    fn on_bus_event(&mut self, event: AgentBusEvent, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        match event {
            AgentBusEvent::Registered { actor, concrete, subscriptions, .. } => {
                let archetype = actor
                    .segments()
                    .last()
                    .map_or_else(|| aethereal_bloomery_agents::DefaultAgent::NAME, |seg| seg.kind().clone());
                self.registered_actors.insert(
                    concrete.clone(),
                    RegisteredActorMeta {
                        logical_path: actor.clone(),
                        concrete_path: concrete.clone(),
                        archetype,
                        subscriptions,
                    },
                );
                self.confirm_generation_registered(&actor, &concrete, turn)?;
                if let Some(agent_id) = self.roster.find_by_actor_path(&actor) {
                    self.introduce_agent(agent_id, actor, turn)?;
                }
                self.publish_colony_snapshot(turn)
            }
            AgentBusEvent::ToolsChanged { actor, session_tools, colony_tools, worker, revision, .. } => {
                match worker {
                    aethereal_bloomery_agent::ToolsEndpoint::Offered(tooling) => {
                        if !Self::validate_offered_tools_with_table(&session_tools, &colony_tools, tooling) {
                            turn.log(
                                Level::Warn,
                                format_args!("rejected offered tool sheets from actor `{actor}` (table validation)"),
                            );
                            return Ok(());
                        }
                        turn.watch(tooling);
                        self.offered_by_path.insert(
                            actor,
                            OfferedToolsEntry { revision, session_tools, colony_tools, worker: tooling },
                        );
                    }
                    aethereal_bloomery_agent::ToolsEndpoint::Withdrawn => {
                        self.offered_by_path.remove(&actor);
                    }
                }
                self.publish_colony_snapshot(turn)
            }
            AgentBusEvent::PromptRequested { actor, request } => {
                if let Some(id) = self.roster.find_by_actor_path(&actor) {
                    self.cortex_requests.push(CortexRequest::Prompt { agent_id: id, request });
                    if self.roster.mark_turn_started(id) {
                        self.publish_colony_snapshot(turn)?;
                    }
                }
                Ok(())
            }
            AgentBusEvent::InterruptRequested { actor } => {
                if let Some(id) = self.roster.find_by_actor_path(&actor) {
                    self.cortex_requests.push(CortexRequest::Interrupt { agent_id: id });
                    if self.roster.clear_thinking(id) {
                        self.publish_colony_snapshot(turn)?;
                    }
                }
                Ok(())
            }
            AgentBusEvent::CompactRequested { actor } => {
                if let Some(id) = self.roster.find_by_actor_path(&actor) {
                    self.cortex_requests.push(CortexRequest::Compact { agent_id: id });
                }
                Ok(())
            }
            AgentBusEvent::HibernateRequested { actor } => {
                if let Some(id) = self.roster.find_by_actor_path(&actor) {
                    self.cortex_requests.push(CortexRequest::Hibernate { agent_id: id });
                    if self.roster.clear_thinking(id) {
                        self.publish_colony_snapshot(turn)?;
                    }
                }
                Ok(())
            }
            AgentBusEvent::MailSent { actor, to, .. } => {
                if is_human_actor_path(&to) {
                    // Mail was delivered directly into live `HumanActor::on_mail` by `AgentBus`; refresh our
                    // read-only Desk / InboxStage projection from live `HumanActor`.
                    self.request_human_inbox_refresh(turn)?;
                    return Ok(());
                }
                if is_human_actor_path(&actor) {
                    self.circuit_breaker.record_human_input();
                    return Ok(());
                }
                if let (Some(sender_id), Some(target_id)) =
                    (self.roster.find_by_actor_path(&actor), self.roster.find_by_actor_path(&to))
                    && sender_id != target_id
                {
                    if let CircuitBreakerDecision::Tripped { hops, max_hops, participants } =
                        self.circuit_breaker.record_autonomous_hop(sender_id, target_id)
                    {
                        self.trigger_circuit_breaker(actor, hops, max_hops, &participants, turn)?;
                    }
                }
                Ok(())
            }
            AgentBusEvent::SpawnRequested { actor, spec } => {
                let Some(parent) = self.roster.find_by_actor_path(&actor) else {
                    return Ok(());
                };
                if let SpawnChildResult::Refused { error } = self.handle_spawn_request(parent, spec, turn)? {
                    turn.log(Level::Warn, format_args!("spawn request from {parent} refused: {error}"));
                }
                Ok(())
            }
            AgentBusEvent::TimerScheduled { actor, delay_millis, token } => {
                let until = turn.now() + Duration::from_millis(delay_millis);
                turn.run(&Sleep { until }, &BridgeTimer::AgentWakeup { target: actor, token })?;
                Ok(())
            }
            AgentBusEvent::StatusReported { actor, status, detail } => {
                if is_human_actor_path(&actor) {
                    self.request_human_inbox_refresh(turn)?;
                    return Ok(());
                }
                let Some(id) = self.roster.find_by_actor_path(&actor) else {
                    return Ok(());
                };
                let now_millis = Self::now_millis(turn);
                if let Ok(Some(deadline_millis)) = self.roster.report_status(id, status, detail, now_millis) {
                    self.schedule_ephemeral_sweep(id, deadline_millis, turn)?;
                }
                self.publish_colony_snapshot(turn)
            }
            AgentBusEvent::CodeSourceChanged { actor, source } => {
                if is_human_actor_path(&actor) {
                    self.human_code_source = source;
                    self.failed_swaps.remove(&SwapSlot::Human);
                    self.publish_colony_snapshot(turn)?;
                    self.ensure_view_watches(turn)?;
                    return self.reconcile_human(turn);
                }
                let Some(id) = self.roster.find_by_actor_path(&actor) else {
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
                self.ensure_view_watches(turn)?;
                self.reconcile_all_agents(turn)
            }
            AgentBusEvent::VerifyPatchRequested { actor, request_id, sender, proposal } => {
                self.start_patch_verification(actor, request_id, sender, *proposal, turn)
            }
            AgentBusEvent::StateSaved { actor, state_envelope } => {
                let raw = turn.read(&state_envelope).to_vec();
                if self.saved_actor_states.get(&actor) == Some(&raw) {
                    return Ok(());
                }
                self.saved_actor_states.insert(actor.clone(), raw);
                self.dirty_state_saves.insert(actor);
                self.flush_agent_saves(turn)
            }
            AgentBusEvent::ToolsRefused { actor, reason } => {
                turn.log(Level::Warn, format_args!("agent `{actor}` tool offer refused by AgentBus: {reason}"));
                Ok(())
            }
            AgentBusEvent::Unregistered { actor, concrete } => {
                self.registered_actors.remove(&concrete);
                let still_has_live_gen = self.registered_actors.values().any(|meta| meta.logical_path == actor);
                if !still_has_live_gen {
                    self.offered_by_path.remove(&actor);
                }
                if let Some(id) = self.roster.find_by_actor_path(&actor)
                    && self.live_actors.get(&id).is_some_and(|live| live.concrete_path == concrete)
                {
                    self.live_actors.remove(&id);
                }
                self.publish_colony_snapshot(turn)
            }
        }
    }

    /// Receives pushed [`ViewUpdated`] notifications from `GenesisView`, `BranchView`, `BuildView`, and `AgentView`.
    #[tell]
    fn on_view_updated(&mut self, updated: ViewUpdated, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let genesis_changed = self.watches.genesis.on_updated(&updated, turn);
        let branch_changed = self.watches.branch.on_updated(&updated, turn);
        let build_changed = self.watches.build.on_updated(&updated, turn);
        let agent_changed = self.watches.agent.on_updated(&updated, turn);

        if genesis_changed {
            self.sync_genesis_view(turn)?;
        }
        if branch_changed {
            self.sync_branch_view(turn)?;
        }
        if build_changed {
            self.sync_build_view(turn)?;
        }
        if agent_changed {
            self.sync_agent_view(turn)?;
        }
        if self.any_watch_needs_retry() {
            self.arm_watch_retry(turn)?;
        }
        Ok(())
    }

    /// Processes [`ViewWatched`] answers for `GenesisView`, `BranchView`, `BuildView`, and `AgentView`.
    #[answer]
    fn on_view_watched(
        &mut self,
        (answered, which): (Answered<ViewWatched>, ColonyWatch),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let mut watches = core::mem::take(&mut *self.watches);
        let changed = match which {
            ColonyWatch::Genesis(ticket) => watches.genesis.on_watched(ticket, answered, turn),
            ColonyWatch::Branch(ticket) => watches.branch.on_watched(ticket, answered, turn),
            ColonyWatch::Build(ticket) => watches.build.on_watched(ticket, answered, turn),
            ColonyWatch::Agent(ticket) => watches.agent.on_watched(ticket, answered, turn),
        };
        *self.watches = watches;
        let changed = changed?;

        if changed {
            match which {
                ColonyWatch::Genesis(_) => self.sync_genesis_view(turn)?,
                ColonyWatch::Branch(_) => self.sync_branch_view(turn)?,
                ColonyWatch::Build(_) => self.sync_build_view(turn)?,
                ColonyWatch::Agent(_) => self.sync_agent_view(turn)?,
            }
        }
        if self.any_watch_needs_retry() {
            self.arm_watch_retry(turn)?;
        }
        Ok(())
    }

    /// Processes `Journal::ReadArtifact` replies while loading [`AgentSet`], its `.wasm` bundles, or candidate
    /// reactive-swap `.wasm` builds.
    #[answer]
    fn on_agents_read(
        &mut self,
        (answered, ctx): (Answered<ArtifactRead>, ReadingAgents),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        match ctx {
            ReadingAgents::ReactiveSwapArtifact { swap_id } => {
                self.finish_reactive_swap_artifact_read(swap_id, answered, turn)
            }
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
                    return self.maybe_load_agent_set(turn);
                }
                self.loader.pending_bundles_remaining = u32::try_from(agent_set.bundles.len()).unwrap_or(u32::MAX);
                for (key, module) in agent_set.bundles {
                    turn.to(path::<Journal>(())).ask(
                        &ReadArtifact { digest: module.digest() },
                        &ReadingAgents::AgentBundle { generation, key, module },
                    )?;
                }
                Ok(())
            }
            ReadingAgents::AgentBundle { generation, key, module } => {
                if generation != self.loader.agent_set_generation {
                    return Ok(());
                }
                self.loader.pending_bundles_remaining = self.loader.pending_bundles_remaining.saturating_sub(1);
                match answered {
                    Answered::Yes(ArtifactRead::Found { payload, .. }) => {
                        let raw = turn.read(&payload);
                        let budget_bytes = raw.len().saturating_mul(4).max(AGENT_JOURNAL_DECODE_BUDGET_BYTES);
                        let mut budget = Budget::new(budget_bytes);
                        let wasm = match from_bytes::<Blob>(raw, &mut budget) {
                            Ok(Blob(bytes)) => bytes,
                            Err(_) => raw.to_vec(),
                        };
                        match read_agent_manifest(&wasm) {
                            Ok(manifest) => {
                                let mut agents = Vec::with_capacity(manifest.agents.len());
                                for entry in manifest.agents {
                                    let offers_tooling =
                                        declared_offers_tooling(&wasm, &entry.actor_kind).unwrap_or(false);
                                    agents.push(DeployedAgent {
                                        bundle_key: key,
                                        module,
                                        manifest: entry,
                                        offers_tooling,
                                    });
                                }
                                self.loader.pending_bundles.push(LoadedAgentBundle { key, module, agents });
                                if self.loader.published_modules.get(&key) != Some(&module)
                                    && let Ok(blob) = turn.put(wasm)
                                {
                                    self.loader.unpublished_modules.push(UnpublishedAgentModule {
                                        key,
                                        module,
                                        wasm: blob,
                                    });
                                }
                            }
                            Err(error) => {
                                turn.log(
                                    Level::Warn,
                                    format_args!("skipping invalid agent bundle `{key}` in ACTIVE_AGENTS: {error}"),
                                );
                                self.report_invalid_agent_bundle(
                                    key,
                                    module,
                                    text!("manifest validation failed: {error}"),
                                    turn,
                                )?;
                            }
                        }
                    }
                    other => {
                        let reason = match other {
                            Answered::Yes(ArtifactRead::Missing) => Str::from_static("artifact missing from journal"),
                            Answered::Yes(ArtifactRead::Corrupt) => Str::from_static("artifact corrupt in journal"),
                            Answered::Yes(ArtifactRead::Failed) => Str::from_static("journal failed to read artifact"),
                            Answered::Yes(ArtifactRead::Found { .. }) => Str::empty(),
                            Answered::No(unheard) => text!("journal read unheard: {unheard:?}"),
                        };
                        turn.log(
                            Level::Warn,
                            format_args!("skipping unreadable agent bundle `{key}` in ACTIVE_AGENTS: {reason}"),
                        );
                        self.report_invalid_agent_bundle(key, module, reason, turn)?;
                    }
                }
                if self.loader.pending_bundles_remaining == 0 {
                    self.publish_agent_set(turn)?;
                }
                Ok(())
            }
        }
    }

    /// `Library::Defaults` answered: start publishing queued validated agent modules or retry `StageBytes`.
    #[answer]
    fn on_library_opened(
        &mut self,
        (answered, ctx): (Answered<Defaulted>, OpeningAgentLibrary),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        match ctx {
            OpeningAgentLibrary::PublishActiveAgents => {
                if !matches!(answered, Answered::Yes(Defaulted::Taken { .. })) {
                    self.loader.publishing = AgentPublishing::Idle;
                    let failed = core::mem::take(&mut self.loader.unpublished_modules);
                    for item in failed {
                        turn.log(
                            Level::Warn,
                            format_args!(
                                "agent bundle `{}` was not published because Library failed to open: {answered:?}",
                                item.key,
                            ),
                        );
                        self.report_invalid_agent_bundle(
                            item.key,
                            item.module,
                            text!("Library failed to open: {answered:?}"),
                            turn,
                        )?;
                    }
                    return Ok(());
                }
                self.publish_next_agent_module(turn)
            }
            OpeningAgentLibrary::HotSwap { swap_id } => {
                self.finish_reactive_swap_library_opened(swap_id, &answered, turn)
            }
        }
    }

    /// One validated agent bundle finished `Library::PublishBytes`; advance to the next bundle and reconcile live
    /// `HumanActor` and roster agents.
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
            // Commit deployed_agents early so HumanActor / roster agents immediately have live manifest metadata.
            for bundle in &self.loader.pending_bundles {
                if bundle.key == key && bundle.module == module {
                    for agent in &bundle.agents {
                        if let Some(slot) = self
                            .loader
                            .deployed_agents
                            .iter_mut()
                            .find(|existing| existing.manifest.actor_kind == agent.manifest.actor_kind)
                        {
                            *slot = agent.clone();
                        } else {
                            self.loader.deployed_agents.push(agent.clone());
                        }
                    }
                }
            }
            self.reconcile_all_agents(turn)?;
            self.publish_colony_snapshot(turn)?;
        } else {
            turn.log(Level::Warn, format_args!("agent bundle `{key}` was not published: {answered:?}"));
            self.report_invalid_agent_bundle(key, module, text!("Library::PublishBytes failed: {answered:?}"), turn)?;
        }
        self.publish_next_agent_module(turn)
    }

    /// Receives live [`HumanInbox`] replies from live `HumanActor`, updates the read-only Desk projection, and
    /// resolves any held [`ReadColonyInbox`] requests.
    #[answer]
    fn on_human_inbox_read(
        &mut self,
        (answered, ReadingHumanInbox): (Answered<HumanInbox>, ReadingHumanInbox),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        if let Answered::Yes(inbox) = answered {
            self.projected_inbox = inbox;
        }
        let snapshot = self.projected_inbox.clone();
        for held in core::mem::take(&mut self.pending_inbox_reads) {
            turn.answer(held, &snapshot)?;
        }
        self.publish_colony_snapshot(turn)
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
            BridgeTimer::AgentWakeup { target, token } => {
                let is_paused = self
                    .roster
                    .find_by_actor_path(&target)
                    .and_then(|id| self.roster.get(id))
                    .is_some_and(|record| !record.is_active() || record.is_paused());
                if !is_paused {
                    turn.to(path::<AgentBus>(())).send(&DeliverTimer { target, token })?;
                }
                Ok(())
            }
            BridgeTimer::EphemeralArchiveSweep { .. } => {
                let archived = self.roster.sweep_ephemeral_archives(Self::now_millis(turn));
                if !archived.is_empty() {
                    self.deliver_archive_controls(&archived, turn)?;
                    self.sync_colony_session_bindings(turn)?;
                    self.publish_colony_snapshot(turn)?;
                }
                Ok(())
            }
            BridgeTimer::RetryWatches => {
                self.retry_watch = RetryWatchPhase::Idle;
                self.ensure_view_watches(turn)
            }
        }
    }

    /// Drives same-slot ADR-0076 respawn, `begin()`-fault rollback, and cleanup when a watched child or `Tooling`
    /// worker terminates.
    #[ended]
    fn on_ended(&mut self, ended: Ended, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let ended_id = ended.actor().id();
        let mut changed = false;

        if matches!(self.live_human, LiveHumanActor::Live { mailbox, .. } if mailbox.id() == ended_id) {
            self.live_human = LiveHumanActor::Unspawned;
            changed = true;
        }
        self.live_actors.retain(|_, live| live.actor.id() != ended_id);
        self.offered_by_path.retain(|_, entry| {
            let keep = entry.worker.id() != ended_id;
            if !keep {
                changed = true;
            }
            keep
        });

        let handled_swap = self.handle_hot_swap_child_ended(ended_id, turn)?;
        if changed && !handled_swap {
            self.publish_colony_snapshot(turn)?;
        }
        Ok(())
    }

    /// Delivers `Answered<Called>` replies for direct `0`-token `/` tool calls and patch-verification build tools.
    #[answer]
    fn on_direct_tool_called(
        &mut self,
        (answered, ctx): (Answered<Called>, BridgeToolCallContext),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        match ctx {
            BridgeToolCallContext::Direct { agent_id, tool_name, output: output_kind } => {
                let (succeeded, output) = match answered {
                    Answered::Yes(Called::Output(bytes)) => match &output_kind {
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
                let result = ColonyToolResult { agent_id, tool_name, succeeded, output };
                turn.to(path::<Colony>(())).send(&EmitColonyToolResult(result))?;
                Ok(())
            }
            BridgeToolCallContext::VerifyBuild { verify_id } => {
                self.on_verify_build_tool_answered(verify_id, answered, turn)
            }
        }
    }

    /// Initiates same-slot ADR-0076 respawn once `Library::StageBytes` finishes staging a branch `.wasm` candidate.
    #[answer]
    fn on_hot_swap_staged(
        &mut self,
        (answered, HotSwapStaging { swap_id }): (Answered<BytesStaged>, HotSwapStaging),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        self.finish_reactive_swap_staged(swap_id, answered, turn)
    }

    #[answer]
    fn on_detect_crate_dir(
        &mut self,
        (answered, DetectCrateCtx { verify_id }): (Answered<DetectCrateDirDone>, DetectCrateCtx),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        self.on_detect_crate_done(verify_id, answered, turn)
    }

    #[answer]
    fn on_detect_test_crates(
        &mut self,
        (answered, DetectTestCratesCtx { verify_id }): (Answered<DetectTestCratesDone>, DetectTestCratesCtx),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        self.on_detect_test_crates_done(verify_id, answered, turn)
    }

    #[answer]
    fn on_verify_tools_listed_answer(
        &mut self,
        (answered, VerifyToolsListCtx { verify_id }): (Answered<Sheets>, VerifyToolsListCtx),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        self.on_verify_tools_listed(verify_id, answered, turn)
    }

    #[answer]
    fn on_verify_patch_job_answer(
        &mut self,
        (answered, VerifyPatchCtx { verify_id }): (Answered<VerifyPatchJobDone>, VerifyPatchCtx),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        self.on_verify_patch_job_done(verify_id, answered, turn)
    }

    #[answer]
    fn on_agent_state_appended(
        &mut self,
        (answered, AppendingAgentState { append_id }): (Answered<Appended>, AppendingAgentState),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let StateSaveAppendPhase::InFlight { append_id: active_id, batch, pauses } = &self.state_save_append else {
            return Ok(());
        };
        if *active_id != append_id {
            return Ok(());
        }
        if let Answered::Yes(Appended::HeadMoved { actual }) = answered {
            let retry_batch = batch.clone();
            turn.to(path::<Journal>(()))
                .ask(&Append { expect_head: actual, batch: retry_batch }, &AppendingAgentState { append_id })?;
            return Ok(());
        }

        let pauses = pauses.clone();
        self.state_save_append = StateSaveAppendPhase::Idle;
        // The pauses are still to be written, so flushing again at once could go round for ever: the next change does.
        if !matches!(answered, Answered::Yes(Appended::Committed { .. })) {
            turn.log(Level::Warn, format_args!("agent states and pauses did not commit to the journal: {answered:?}"));
            return Ok(());
        }

        for change in pauses {
            self.note_journaled_pause(change);
        }
        self.flush_agent_saves(turn)
    }
}

impl<H: Host> Bootstrap<H> for ColonyRuntime {
    const SECTION: &'static str = "colony_runtime";
    type Settings = ();
    type Needs = ();
    type Provides = ();

    async fn bootstrap((): (), (): (), cx: &mut Bootstrapping<'_, H, Self>) -> Result<(), Unbuilt> {
        cx.begin(&(), ColonyRuntimeConfig::default())?;
        Ok(())
    }
}

fn model_selection_from_choice(choice: AgentModelChoice) -> ModelSelection {
    match choice {
        AgentModelChoice::ProviderDefault => ModelSelection::ProviderDefault,
        AgentModelChoice::Explicit(model) => ModelSelection::Explicit(model),
    }
}

const fn effort_selection_from_thought(level: AgentThoughtLevel) -> EffortSelection {
    match level {
        AgentThoughtLevel::ProviderDefault => EffortSelection::ProviderDefault,
        AgentThoughtLevel::Low => EffortSelection::Explicit(ThoughtLevel::Low),
        AgentThoughtLevel::Medium => EffortSelection::Explicit(ThoughtLevel::Medium),
        AgentThoughtLevel::High => EffortSelection::Explicit(ThoughtLevel::High),
    }
}

const fn stage_id_from_scope(scope: AgentScope) -> StageId {
    match scope {
        AgentScope::General => StageId::Void,
        AgentScope::Project(project) => StageId::Project(project),
    }
}
