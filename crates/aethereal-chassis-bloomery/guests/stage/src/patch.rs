//! Typed `PatchStage` and `InboxStage` hydration, action, and viewer-to-Desk navigation protocols
//! (Bloomery ADR-0006, ADR-0007).
//!
//! Keeps [`StageGuest`](crate::StageGuest) ABI-stable for existing user stages while giving `Viewers`, `Desk`,
//! `PatchStage`, and `InboxStage` one typed actor-message seam with zero stringly-typed IDs.

use crate::review::DomainReviewCard;
use crate::sabi::{AttentionFrameId, AttentionSummary, AttentionVerdict, CostSummary};
use aethereal_actor::protocol;
use aethereal_bloomery_agent::{
    AgentId, DataLink, GrantColony, HeadRef, HumanInbox, InboxEntryId, InboxEntryKind, Patch, PatchId,
};
use aethereal_data::{ActorPath, Plain, Str};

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

/// Tells a live `PatchStage` actor to bind `Watched<ReviewView>` directly to `ReviewQuery::Patch(patch_id)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.patch_stage.watch_patch")]
pub struct WatchPatch {
    /// Numeric patch identifier watched in `ReviewView`.
    pub patch_id: u64,
}

/// Narrow protocol spoken by a live pinned `PatchStage` actor for typed hydration, reactive watching, and actions.
#[protocol(LoadPatch, WatchPatch, SubscribePatchActions)]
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
#[protocol(LoadInbox, SubscribeInboxActions, GrantColony)]
pub struct InboxStageActor;

/// Sent by `Desk` on startup to receive [`ColonyDeskDirective`] navigation deliveries from [`StageBus`](crate::StageBus).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.colony.subscribe_desk_directives")]
pub struct SubscribeColonyDirectives;

/// Typed viewer-to-Desk navigation directive emitted by `Viewers` (`PatchStage` / `InboxStage`).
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
}

/// Deterministic content-addressed placeholder `Blob` reference keyed by `patch_id` for `DataLink::for_patch`.
#[must_use]
pub fn patch_diff_blob_for_id(patch_id: u64) -> aethereal_bloomery_journal::Ref<aethereal_bloomery_journal::Blob> {
    crate::review::blob_ref_from_digest(aethereal_data::Digest::of(&patch_id.to_le_bytes()))
        .unwrap_or_else(|| unreachable!("Blob Ref from digest is always valid"))
}
