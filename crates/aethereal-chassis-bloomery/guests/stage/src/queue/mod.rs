//! Direct guest-addressable [`ReviewQueue`] root actor executing live review, preview, merge, diff, review-card,
//! roster, and UI-initiated agent actions against `ReviewView`, `AgentView`, `BuildView`, `Journal`, and `Tools`
//! without `Journal::Listen` shadow scanning or `StageBus` proxying (ADR-0006, ADR-0065, Bloomery ADR-0006).

#[cfg(feature = "host")]
mod host;

use crate::{
    AttentionFrameId, AttentionVerdict, LoadPatchFileDiff, PatchFileDiffLoaded, ProjectRosterChanged, StageAgentAction,
    SteeringCadence, SubscribeProjectRoster, VerifiedPatchRegistration,
};
use aethereal_actor::{Reply, Speaks, Top, actor};
use aethereal_data::{Bound, Ephemeral, Plain, Str, text};
use aethereal_ui::{PinLayer, PinName};

#[cfg(feature = "host")]
use {
    crate::StageBus,
    aethereal_actor::{Answered, Beginning, Ended, Ending, Fault, Turn},
    aethereal_bloomery_acp::AcpSessions,
    aethereal_bloomery_journal::{Appended, ArtifactRead, Journal},
    aethereal_bloomery_reactor::{Reactors, ViewAvailable, ViewQueried, ViewUpdated, ViewWatched},
    aethereal_tools::{Call, Called, Offered, Sheets, Tools},
    host::{
        ActionStep, ArtifactContext, AwaitingReviewView, CheckMergesDone, CheckingMerges, JournalAppend, ListingTools,
        OfferingTools, ReviewQueueHost, ReviewQueueWatch, ViewCheck,
    },
};

#[cfg(not(feature = "host"))]
#[derive(Default)]
struct ReviewQueueHost;

/// Configuration for [`ReviewQueue`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.queue.config")]
pub struct ReviewQueueConfig;

/// Direct review, preview, merge, roster, steering, and UI-agent commands sent to [`ReviewQueue`].
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.queue.action")]
pub enum ReviewAction {
    TogglePreviewPatch(u64),
    DiscardPatch(u64),
    CompletePatch(u64),
    SetSteeringCadence(SteeringCadence),
    RecordAttentionVerdict { patch_id: u64, frame_id: AttentionFrameId, fingerprint: Str, verdict: AttentionVerdict },
    Agent(StageAgentAction),
    SetProjectRoster(ProjectRosterChanged),
    RegisterVerifiedPatch(Box<VerifiedPatchRegistration>),
}

/// Ephemeral live-preview patch marker tracked by [`ReviewQueue`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.queue.previewing_patch")]
pub enum PreviewingPatch {
    #[default]
    None,
    Active(u64),
}

impl PreviewingPatch {
    /// Whether `patch_id` is currently deployed in Live Preview.
    #[must_use]
    pub const fn is_active(self, patch_id: u64) -> bool {
        matches!(self, Self::Active(active) if active == patch_id)
    }
}

/// Ephemeral merge refusal detail for one queued patch.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.queue.patch_merge_error")]
pub struct PatchMergeError {
    pub patch_id: u64,
    pub reason: Str,
}

/// Strictly ephemeral live review activity pushed from [`ReviewQueue`] directly to subscribers such as `Desk`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.queue.activity_snapshot")]
pub struct ReviewActivitySnapshot {
    pub previewing: PreviewingPatch,
    pub merge_errors: Vec<PatchMergeError>,
}

impl ReviewActivitySnapshot {
    /// Returns the live merge refusal text for `patch_id`, or an empty `Str` when none is recorded.
    #[must_use]
    pub fn merge_error_for(&self, patch_id: u64) -> Str {
        self.merge_errors
            .iter()
            .find(|entry| entry.patch_id == patch_id)
            .map_or_else(Str::empty, |entry| entry.reason.clone())
    }
}

/// Subscribes the sender to live [`ReviewActivitySnapshot`] pushes from [`ReviewQueue`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.queue.subscribe_activity")]
pub struct SubscribeReviewActivity;

/// Unsubscribes the sender from [`ReviewActivitySnapshot`] pushes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.queue.unsubscribe_activity")]
pub struct UnsubscribeReviewActivity;

/// Direct host command executor for Bloomery's Review queue, Live Preview, deterministic Merge, on-demand patch file
/// diffs, `attach_review_card`, steering cadence, project roster, and UI-initiated agent actions.
///
/// Every build sees [`ReviewQueue`] with one identical [`KindId`](aethereal_data::KindId) so `Desk`, `Viewers`,
/// `ColonyRuntime`, and `Boot` address `path::<ReviewQueue>(())` directly without linking host dependencies.
#[derive(Bound)]
#[kind(name = "bloomery.queue")]
pub struct ReviewQueue {
    host: Ephemeral<ReviewQueueHost>,
}

#[actor(
    parent = Top,
    depends(AcpSessions, Journal, Reactors, StageBus, Tools),
    run(with = "host")
)]
impl ReviewQueue {
    fn begin(config: ReviewQueueConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        host::handle_begin(config, turn)
    }

    fn end(self, turn: &mut Ending<'_, Self>) -> Result<(), Fault> {
        host::handle_end(self, turn)
    }

    #[tell]
    fn review_action(&mut self, action: ReviewAction, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        host::handle_review_action(self, action, turn)
    }

    #[request]
    fn load_patch_file_diff(
        &mut self,
        request: LoadPatchFileDiff,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Reply<PatchFileDiffLoaded>, Fault> {
        host::handle_load_patch_file_diff(self, request, turn)
    }

    #[tell]
    fn subscribe_activity(
        &mut self,
        _: SubscribeReviewActivity,
        turn: &mut Turn<'_, Self, Speaks<(ReviewActivitySnapshot,)>>,
    ) -> Result<(), Fault> {
        host::handle_subscribe_activity(self, turn)
    }

    #[tell]
    fn unsubscribe_activity(&mut self, _: UnsubscribeReviewActivity, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        host::handle_unsubscribe_activity(self, turn);
        Ok(())
    }

    #[tell]
    fn subscribe_project_roster(
        &mut self,
        _: SubscribeProjectRoster,
        turn: &mut Turn<'_, Self, Speaks<(ProjectRosterChanged,)>>,
    ) -> Result<(), Fault> {
        host::handle_subscribe_project_roster(self, turn)
    }

    #[cfg(feature = "host")]
    #[request]
    fn tool_call(&mut self, call: Call, turn: &mut Turn<'_, Self>) -> Result<Reply<Called>, Fault> {
        host::handle_tool_call(self, &call, turn)
    }

    #[cfg(feature = "host")]
    #[tell]
    fn view_updated(&mut self, updated: ViewUpdated, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        host::handle_view_updated(self, updated, turn)
    }

    #[answer]
    fn view_available(
        &mut self,
        answered: (Answered<ViewAvailable>, AwaitingReviewView),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        host::handle_view_available(self, answered, turn)
    }

    #[answer]
    fn view_watched(
        &mut self,
        answered: (Answered<ViewWatched>, ReviewQueueWatch),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        host::handle_view_watched(self, answered, turn)
    }

    #[answer]
    fn view_queried(
        &mut self,
        answered: (Answered<ViewQueried>, ViewCheck),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        host::handle_view_queried(self, answered, turn)
    }

    #[answer]
    fn tools_offered(
        &mut self,
        answered: (Answered<Offered>, OfferingTools),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        host::handle_tools_offered(self, answered, turn)
    }

    #[answer]
    fn tools_listed(
        &mut self,
        answered: (Answered<Sheets>, ListingTools),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        host::handle_tools_listed(self, &answered.0, turn)
    }

    #[answer]
    fn action_tool_answered(
        &mut self,
        answered: (Answered<Called>, ActionStep),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        host::handle_action_tool_answered(self, answered.0, answered.1, turn)
    }

    #[answer]
    fn merges_checked(
        &mut self,
        answered: (Answered<CheckMergesDone>, CheckingMerges),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        host::handle_merges_checked(self, answered, turn)
    }

    #[answer]
    fn artifact_read(
        &mut self,
        answered: (Answered<ArtifactRead>, ArtifactContext),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        host::handle_artifact_read(self, answered, turn)
    }

    #[answer]
    fn on_journal_appended(
        &mut self,
        (answered, JournalAppend): (Answered<Appended>, JournalAppend),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        host::handle_journal_appended(self, answered, turn)
    }

    #[ended]
    fn subscriber_ended(&mut self, ended: Ended) {
        host::handle_subscriber_ended(self, &ended);
    }
}

/// Normalizes the layer used when pinning a patch screen so stage apps never land on `PinLayer::Back` (which is
/// reserved for the full-window `void` backdrop and bypasses `Screens`'s `SetBoardViewport` framing).
#[must_use]
pub fn resolve_stage_pin_layer(name: &PinName, requested: Option<PinLayer>) -> Option<PinLayer> {
    if requested == Some(PinLayer::Back) && name.key().as_str() != "void" {
        return Some(PinLayer::Board);
    }
    requested
}

/// Truncates `raw` to at most `max_bytes` on a UTF-8 boundary, appending an ellipsis when trimmed.
#[must_use]
pub fn truncate_utf8(raw: &str, max_bytes: usize) -> Str {
    if raw.len() <= max_bytes {
        return Str::copy_str(raw);
    }
    let mut cut = max_bytes.saturating_sub(3);
    while cut > 0 && !raw.is_char_boundary(cut) {
        cut -= 1;
    }
    text!("{}...", &raw[..cut])
}
