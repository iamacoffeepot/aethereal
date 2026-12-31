//! Typed hydration inputs and outbound human-action messages emitted by [`crate::PatchStage`] and
//! [`crate::InboxStage`], re-exported from [`aethereal_bloomery_stage`] (Bloomery ADR-0006).

pub use aethereal_bloomery_stage::{
    ApplyPatch, DismissPatch, InboxAction, InboxActionHearing, InboxStageActor, LoadInbox, LoadPatch, OpenAgentChat,
    OpenHumanCode, OpenInboxEntry, PatchAction, PatchActionHearing, PatchStageActor, RecordPatchAttentionVerdict,
    ResolveInboxEntry, SubscribeInboxActions, SubscribePatchActions,
};
