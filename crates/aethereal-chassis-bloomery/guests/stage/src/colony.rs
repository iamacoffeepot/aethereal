//! Shared colony runtime bridge and typed `Patch` / `Inbox` stage protocols over [`StageBus`](crate::StageBus)
//! (Bloomery ADR-0005, ADR-0006, ADR-0007).
//!
//! Keeps [`StageGuest`](crate::StageGuest) ABI-stable for existing user stages while giving host `AgentBridge`,
//! `ViewerBridge`, `Desk`, `PatchStage`, and `InboxStage` one typed actor-message seam with zero stringly-typed IDs.

use crate::review::DomainReviewCard;
use crate::sabi::{AttentionFrameId, AttentionSummary, AttentionVerdict, CostSummary};
use aethereal_actor::protocol;
use aethereal_bloomery_agent::{
    AgentControl, AgentId, AgentLifetime, AgentStatus, AutoTriagePolicy, DataLink, HeadRef, HumanInbox, InboxEntryId,
    InboxEntryKind, Patch, PatchId, StageId,
};
use aethereal_bloomery_journal::{Blob, Ref, Seq};
use aethereal_data::{ActorPath, KindName, Plain, Str};

/// Hydrates `PatchStage` with a typed [`Patch`], its unified diff text, and optional Sabi / review evidence.
#[derive(Debug, Clone, PartialEq, Plain)]
#[kind(name = "bloomery.patch_stage.load_patch")]
pub struct LoadPatch {
    /// Typed patch metadata targeting a branch.
    pub patch: Patch,
    /// Unified diff text decoded from `patch.diff_blob` (stored internally as a `Rope`).
    pub diff_text: Str,
    /// Optional Sabi Cost proof summary attached to this patch.
    pub cost: Option<CostSummary>,
    /// Optional Sabi Attention audit summary attached to this patch.
    pub attention: Option<AttentionSummary>,
    /// Optional typed [`DomainReviewCard`] attachments (metrics, critiques, visual/audio evidence).
    pub review_cards: Vec<DomainReviewCard>,
}

/// Hydrates `InboxStage` with a snapshot of `Human`'s typed [`HumanInbox`].
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.inbox_stage.load_inbox")]
pub struct LoadInbox {
    /// Durable mailbox entries to render.
    pub inbox: HumanInbox,
}

/// Typed action emitted when the human clicks `Apply to main` (or `Apply patch`) in `PatchStage`.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.patch_stage.apply_patch")]
pub struct ApplyPatch {
    /// Stable identifier of the patch being applied.
    pub patch_id: PatchId,
    /// Source branch containing the candidate commits.
    pub source_branch: HeadRef,
    /// Target branch to merge into (`engine/main` or nearest code-owning ancestor).
    pub target_branch: HeadRef,
}

/// Typed action emitted when the human clicks `Dismiss` in `PatchStage`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.patch_stage.dismiss_patch")]
pub struct DismissPatch {
    /// Stable identifier of the patch being dismissed.
    pub patch_id: PatchId,
}

/// Typed action emitted when the human clicks `Chat` in `PatchStage` to jump to the authoring agent.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.patch_stage.open_agent_chat")]
pub struct OpenAgentChat {
    /// Authoring agent whose chat thread should be focused.
    pub agent: AgentId,
}

/// Typed action emitted when the human records a Sabi Attention verdict (`Helpful` / `False Positive`) in `PatchStage`.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.patch_stage.record_attention_verdict")]
pub struct RecordPatchAttentionVerdict {
    /// Patch being audited.
    pub patch_id: PatchId,
    /// Frame identifier of the Attention finding.
    pub frame_id: AttentionFrameId,
    /// Fingerprint identifying the Attention finding across builds.
    pub fingerprint: Str,
    /// Human verdict recorded for feedback calibration.
    pub verdict: AttentionVerdict,
}

/// Outbound typed action emitted by `PatchStage` to subscribed listeners.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.patch_stage.action")]
pub enum PatchAction {
    /// Apply and merge this patch into its target branch.
    Apply(ApplyPatch),
    /// Dismiss this patch without merging.
    Dismiss(DismissPatch),
    /// Focus the authoring agent's chat thread to steer follow-up changes.
    OpenChat(OpenAgentChat),
    /// Record human Sabi Attention verdict calibration feedback.
    RecordAttentionVerdict(RecordPatchAttentionVerdict),
}

/// Protocol hearing tuple for actors subscribing to [`PatchAction`] events from `PatchStage`.
pub type PatchActionHearing = (PatchAction,);

/// Subscribes the sender to typed [`PatchAction`] emissions from `PatchStage`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.patch_stage.subscribe_actions")]
pub struct SubscribePatchActions;

/// Narrow protocol spoken by a live pinned `PatchStage` actor for typed hydration and action subscription.
#[protocol(LoadPatch, SubscribePatchActions)]
pub struct PatchStageActor;

/// Typed action emitted when the human opens one `InboxStage` entry.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.inbox_stage.open_entry")]
pub struct OpenInboxEntry {
    /// Identifier of the selected inbox entry.
    pub entry_id: InboxEntryId,
    /// Classification determining which stage or chat surface opens.
    pub kind: InboxEntryKind,
    /// Colony identity that delivered the entry.
    pub sender: ActorPath,
    /// First attached typed [`DataLink`], when present.
    pub primary_link: Option<DataLink>,
}

/// Typed action emitted when the human resolves one `InboxStage` entry via `Done`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.inbox_stage.resolve_entry")]
pub struct ResolveInboxEntry {
    /// Identifier of the resolved inbox entry.
    pub entry_id: InboxEntryId,
}

/// Typed action emitted when the human clicks `Code` in `InboxStage` to open `human.rs` (ADR-0006 §2.1).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.inbox_stage.open_human_code")]
pub struct OpenHumanCode;

/// Outbound typed action emitted by `InboxStage` to subscribed listeners.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.inbox_stage.action")]
pub enum InboxAction {
    /// Open the selected inbox entry (Patch stage, agent chat, or agent code stage).
    OpenEntry(OpenInboxEntry),
    /// Mark an inbox entry as resolved.
    ResolveEntry(ResolveInboxEntry),
    /// Open `human.rs` in the Code stage so the user can inspect or edit `Human`'s mailbox actor.
    OpenHumanCode(OpenHumanCode),
}

/// Protocol hearing tuple for actors subscribing to [`InboxAction`] events from `InboxStage`.
pub type InboxActionHearing = (InboxAction,);

/// Subscribes the sender to typed [`InboxAction`] emissions from `InboxStage`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.inbox_stage.subscribe_actions")]
pub struct SubscribeInboxActions;

/// Narrow protocol spoken by a live pinned `InboxStage` actor for typed hydration and action subscription.
#[protocol(LoadInbox, SubscribeInboxActions)]
pub struct InboxStageActor;

/// One `#[tool]` exported by a live colony agent, surfaced in Desk's `/` direct tool invocation menu.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.colony.stage_tool")]
pub struct StageColonyTool {
    pub name: Str,
    pub description: Str,
}

/// One live colony agent record projected from host `AgentBridge` into `StageHubSnapshot`.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.colony.stage_agent")]
pub struct StageColonyAgent {
    pub agent_id: AgentId,
    pub path: ActorPath,
    pub crate_name: Str,
    pub label: Str,
    pub parent: Option<AgentId>,
    pub project: StageId,
    pub depth: u8,
    pub lifetime: AgentLifetime,
    pub status: AgentStatus,
    pub status_detail: Str,
    pub archived: bool,
    pub provider: Str,
    pub model: Str,
    pub code_branch: Option<HeadRef>,
    pub inherited_from: Option<AgentId>,
    pub source_file: Str,
    pub tools: Vec<StageColonyTool>,
    pub done_deadline_millis: Option<u64>,
    pub last_known_good_wasm: Option<Ref<Blob>>,
}

/// One deployed `#[agent]` archetype discovered from `ACTIVE_AGENTS` (`bloomery.agents` WASM section).
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.colony.deployed_agent")]
pub struct StageDeployedAgent {
    pub actor_kind: KindName,
    pub label: Str,
    pub default_prompt: Str,
    pub offers_tooling: bool,
}

/// Authoritative colony snapshot pushed from host `AgentBridge` through [`StageBus`](crate::StageBus) to `Desk`.
#[derive(Debug, Clone, Default, PartialEq, Plain)]
#[kind(name = "bloomery.colony.stage_snapshot")]
pub struct StageColonySnapshot {
    pub revision: u64,
    pub agents: Vec<StageColonyAgent>,
    pub selected: Option<AgentId>,
    pub inbox: HumanInbox,
    pub patches: Vec<LoadPatch>,
    pub deployed_agents: Vec<StageDeployedAgent>,
    pub circuit_breaker_hops: u32,
    pub circuit_breaker_tripped: bool,
    pub max_spawn_depth: u8,
    pub max_autonomous_hops: u32,
    pub ephemeral_auto_archive_seconds: Option<u64>,
    pub human_source_path: Str,
}

/// Sent by host `AgentBridge` on startup to receive [`StageColonyAction`] deliveries from [`StageBus`](crate::StageBus).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.colony.subscribe_agent_bridge")]
pub struct SubscribeAgentBridge;

/// Sent by `Desk` on startup to receive [`ColonyDeskDirective`] deliveries from [`StageBus`](crate::StageBus).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.colony.subscribe_desk_directives")]
pub struct SubscribeColonyDirectives;

/// Authoritative colony state sync sent from host `AgentBridge` into [`StageBus`](crate::StageBus).
#[derive(Debug, Clone, Default, PartialEq, Plain)]
#[kind(name = "bloomery.colony.stage_sync")]
pub struct StageColonySync {
    pub snapshot: StageColonySnapshot,
}

/// Result of a direct `0`-token `/` tool invocation executed by host `AgentBridge` against a live agent's `Tooling`.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.colony.tool_result")]
pub struct StageColonyToolResult {
    pub agent_id: AgentId,
    pub tool_name: Str,
    pub succeeded: bool,
    pub output: Str,
}

/// Typed host-to-Desk navigation or feedback directive emitted by `ViewerBridge` (`PatchStage` / `InboxStage`) or
/// `AgentBridge` (direct `/` tool execution).
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.colony.desk_directive")]
pub enum ColonyDeskDirective {
    /// Focus `agent_id`'s Chat pane and show the quiet `<- Back to Inbox` return bar when `from_label` is non-empty.
    FocusAgentChat { agent_id: AgentId, from_label: Str },
    /// Open the source file of `agent_id`'s code in a file tab.
    FocusAgentCode { agent_id: AgentId },
    /// Focus the Chat pane of the agent living at logical [`ActorPath`] `path`.
    FocusActorChat { path: ActorPath, from_label: Str },
    /// Open the source file of the code of the agent living at logical [`ActorPath`] `path` in a file tab.
    FocusActorCode { path: ActorPath },
    /// Open `Human`'s programmable mailbox actor source (`HumanActor`'s `human.rs`).
    OpenHumanCode,
    /// Deliver the output of a direct `0`-token `/` tool invocation into `Desk`'s active agent transcript.
    ToolResult(StageColonyToolResult),
}

/// Typed colony runtime commands forwarded from `Desk` or `ViewerBridge` through [`StageBus`](crate::StageBus) to
/// host `AgentBridge`.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.colony.stage_action")]
pub enum StageColonyAction {
    /// Create a new root colony agent under `project`.
    CreateAgent {
        project: StageId,
        label: Str,
        archetype: Option<KindName>,
        provider: Str,
        model: Str,
        lifetime: AgentLifetime,
    },
    /// Promote an ephemeral agent to [`AgentLifetime::Persistent`] (`Keep`).
    KeepAgent { agent_id: AgentId },
    /// Restore an archived agent as [`AgentLifetime::Persistent`].
    RestoreAgent { agent_id: AgentId, restore_subtree: bool },
    /// Apply a lifecycle control (`Pause`, `Resume`, `StopTurn`, `Archive`, `Wake`) with subtree cascades.
    ControlAgent { agent_id: AgentId, control: AgentControl, reason: Option<Str> },
    /// Notify `AgentBridge` which agent is currently selected (holds `Done` ephemeral auto-archive countdown).
    SelectAgent { agent_id: Option<AgentId> },
    /// Lazily open a local `codeBranch` override on a persistent agent.
    OpenCodeBranch { agent_id: AgentId, branch: HeadRef },
    /// Reset an agent's local `codeBranch` override back to inheriting its nearest code ancestor or `engine/main`.
    ResetCodeBranch { agent_id: AgentId },
    /// Monotonically promote an agent's `codeBranch` override (to nearest code ancestor or as a `Patch` to `HumanInbox`).
    PromoteCodeBranch { agent_id: AgentId, summary: Str, diff_text: Str, diff_blob: Ref<Blob>, build_ids: Vec<Seq> },
    /// Request a live hot-swap rebuild of an agent's `codeBranch`.
    HotSwapCodeBranch { agent_id: AgentId },
    /// Deliver human mail to `target`, resetting the autonomous turn circuit breaker.
    SendHumanMail { target: AgentId, body: Str },
    /// Directly invoke an agent's exported `#[tool]` at `0` LLM tokens via Composer `/`.
    InvokeAgentTool { agent_id: AgentId, tool_name: Str, arguments_json: Str },
    /// Mark one `HumanInbox` entry as read.
    MarkInboxRead { entry_id: InboxEntryId },
    /// Mark one `HumanInbox` entry as resolved.
    ResolveInboxEntry { entry_id: InboxEntryId },
    /// Mark any `HumanInbox` entry matching `patch_id` as resolved (after `Apply` or `Dismiss`).
    ResolvePatch { patch_id: PatchId },
    /// Update the live `HumanActor`'s `AutoTriagePolicy`.
    SetHumanAutoTriage { policy: AutoTriagePolicy },
    /// Update colony guardrails, ephemeral auto-archive timer, and default compaction/idle policy.
    UpdateSettings {
        max_spawn_depth: u8,
        max_autonomous_hops: u32,
        ephemeral_auto_archive_seconds: Option<u64>,
        compact_after_tokens: Option<u32>,
        idle_hibernate_seconds: Option<u64>,
    },
}
