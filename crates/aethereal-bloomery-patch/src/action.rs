//! Typed hydration inputs, appearance controls, and outbound human-action messages emitted by [`crate::PatchStage`]
//! and [`crate::InboxStage`], re-exported from [`aethereal_bloomery_stage`] (Bloomery ADR-0006).

use aethereal_bloomery_desk_ui::styles::WorkbenchTheme;
use aethereal_data::Plain;

pub use aethereal_bloomery_stage::{
    ApplyPatch, DismissPatch, InboxAction, InboxActionHearing, InboxStageActor, LoadInbox, LoadPatch, OpenAgentChat,
    OpenHumanCode, OpenInboxEntry, PatchAction, PatchActionHearing, PatchStageActor, RecordPatchAttentionVerdict,
    ResolveInboxEntry, SubscribeInboxActions, SubscribePatchActions, WatchPatch,
};

/// Selects any of the four Bloomery Studio [`WorkbenchTheme`] palettes (`Sumi`, `Obsidian`, `Kuro`, `Washi`) on a
/// [`crate::PatchStage`] or [`crate::InboxStage`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.patch.set_stage_theme")]
pub struct SetStageTheme {
    pub theme: WorkbenchTheme,
}

/// Applies the studio UI scale factor (for example, `1.0`, `1.15`, or `1.30`) to a [`crate::PatchStage`] or
/// [`crate::InboxStage`] screen.
#[derive(Debug, Clone, Copy, PartialEq, Plain)]
#[kind(name = "bloomery.patch.set_stage_ui_scale")]
pub struct SetStageUiScale {
    pub scale: f32,
}
