//! Typed hydration inputs and outbound human-action messages emitted by [`crate::PatchStage`] and
//! [`crate::InboxStage`] (Bloomery ADR-0006).

use aethereal_bloomery_agent::{
    AgentId, DataLink, HeadRef, HumanInbox, InboxEntryId, InboxEntryKind, Patch, PatchId, Recipient,
};
use aethereal_bloomery_stage::{AttentionSummary, CostSummary, DomainReviewCard};
use aethereal_data::{Plain, Str};

/// Hydrates [`crate::PatchStage`] with a typed [`Patch`], its unified diff text, and optional Sabi / review evidence.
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

/// Hydrates [`crate::InboxStage`] with a snapshot of `Human`'s typed [`HumanInbox`].
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.inbox_stage.load_inbox")]
pub struct LoadInbox {
    /// Durable mailbox entries to render.
    pub inbox: HumanInbox,
}

/// Typed action emitted when the human clicks `Apply to main` (or `Apply patch`) in [`crate::PatchStage`].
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

/// Typed action emitted when the human clicks `Dismiss` in [`crate::PatchStage`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.patch_stage.dismiss_patch")]
pub struct DismissPatch {
    /// Stable identifier of the patch being dismissed.
    pub patch_id: PatchId,
}

/// Typed action emitted when the human clicks `Chat` in [`crate::PatchStage`] to jump to the authoring agent.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.patch_stage.open_agent_chat")]
pub struct OpenAgentChat {
    /// Authoring agent whose chat thread should be focused.
    pub agent: AgentId,
}

/// Outbound typed action emitted by [`crate::PatchStage`] to subscribed listeners.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.patch_stage.action")]
pub enum PatchAction {
    /// Apply and merge this patch into its target branch.
    Apply(ApplyPatch),
    /// Dismiss this patch without merging.
    Dismiss(DismissPatch),
    /// Focus the authoring agent's chat thread to steer follow-up changes.
    OpenChat(OpenAgentChat),
}

/// Protocol hearing tuple for actors subscribing to [`PatchAction`] events from [`crate::PatchStage`].
pub type PatchActionHearing = (PatchAction,);

/// Subscribes the sender to typed [`PatchAction`] emissions from [`crate::PatchStage`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.patch_stage.subscribe_actions")]
pub struct SubscribePatchActions;

/// Typed action emitted when the human opens one [`crate::InboxStage`] entry.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.inbox_stage.open_entry")]
pub struct OpenInboxEntry {
    /// Identifier of the selected inbox entry.
    pub entry_id: InboxEntryId,
    /// Classification determining which stage or chat surface opens.
    pub kind: InboxEntryKind,
    /// Colony identity that delivered the entry.
    pub sender: Recipient,
    /// First attached typed [`DataLink`], when present.
    pub primary_link: Option<DataLink>,
}

/// Typed action emitted when the human resolves one [`crate::InboxStage`] entry via `Done`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.inbox_stage.resolve_entry")]
pub struct ResolveInboxEntry {
    /// Identifier of the resolved inbox entry.
    pub entry_id: InboxEntryId,
}

/// Typed action emitted when the human clicks `Code` in [`crate::InboxStage`] to open `human.rs` (ADR-0006 §2.1).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.inbox_stage.open_human_code")]
pub struct OpenHumanCode;

/// Outbound typed action emitted by [`crate::InboxStage`] to subscribed listeners.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.inbox_stage.action")]
pub enum InboxAction {
    /// Open the target Stage or agent Chat referenced by this inbox entry.
    OpenEntry(OpenInboxEntry),
    /// Mark this inbox entry resolved.
    ResolveEntry(ResolveInboxEntry),
    /// Open `Human`'s programmable mailbox actor source (`human.rs`) in a Code Stage.
    OpenHumanCode(OpenHumanCode),
}

/// Protocol hearing tuple for actors subscribing to [`InboxAction`] events from [`crate::InboxStage`].
pub type InboxActionHearing = (InboxAction,);

/// Subscribes the sender to typed [`InboxAction`] emissions from [`crate::InboxStage`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.inbox_stage.subscribe_actions")]
pub struct SubscribeInboxActions;
