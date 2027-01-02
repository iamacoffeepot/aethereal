//! Deployed multi-stage Bloomery guest declaring typed [`PatchStage`] (`Input = Patch`) and [`InboxStage`]
//! (`Input = HumanInbox`) via `bloomery.stages` (Bloomery ADR-0003, ADR-0006).
//!
//! Both stages reuse Bloomery Desk's native [`WorkbenchTheme`](aethereal_bloomery_desk_ui::WorkbenchTheme)
//! (`Sumi`, `Obsidian`, `Kuro`, and `Washi`), emit typed action messages cleanly without bespoke queue coupling, and render
//! unified diffs via ADR-0062 [`Rope`](aethereal_data::Rope) + [`RopeText`](aethereal_ui::prelude::RopeText) inside
//! scrollable stage wells.

#![forbid(unsafe_code)]

pub mod action;
pub mod diff;
pub mod inbox;
pub mod patch;
mod styles;

pub use action::{
    ApplyPatch, DismissPatch, InboxAction, InboxActionHearing, InboxStageActor, LoadInbox, LoadPatch, OpenAgentChat,
    OpenHumanCode, OpenInboxEntry, PatchAction, PatchActionHearing, PatchStageActor, RecordPatchAttentionVerdict,
    ResolveInboxEntry, SetStageTheme, SetStageUiScale, SubscribeInboxActions, SubscribePatchActions, WatchPatch,
};
pub use diff::{DiffChunk, DiffSection, DiffStats, ParsedDiff, parse_unified_diff};
pub use inbox::{InboxFilter, InboxStage};
pub use patch::{PatchResolution, PatchStage};

/// Pre-compiled `wasm32-unknown-unknown` guest module containing [`PatchStage`] and [`InboxStage`].
#[cfg(all(feature = "bundled", not(target_arch = "wasm32")))]
#[must_use]
pub const fn wasm() -> &'static [u8] {
    include_bytes!(env!("AETHEREAL_BLOOMERY_PATCH_WASM"))
}

aethereal_bloomery_stage::stages!(PatchStage, InboxStage);
