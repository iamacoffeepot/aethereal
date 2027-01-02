//! Asynchronous host Review action state machine for [`ReviewQueue`]: Live Preview deploy + rollback, deterministic
//! `Merge` (`merge_branch` + `publish_build`, rebuilding cleanly on 3-way merge commits), and `Discard` with automatic
//! Live Preview rollback — reading patch details on demand from `ReviewView` and baseline from `BuildView`.

use super::{
    PendingAgentLinkOp, PendingJournalEvent, PendingReviewAction, ReviewQueue, ReviewQueueHost, ViewCheck, append,
    ask_view, broadcast_activity, decode_view_answer, deploy_pin_to_programs_pin, pump_work,
};
use crate::queue::resolve_stage_pin_layer;
use crate::{BindStageActor, StageBus, StageRuntimeFault};
use aethereal_actor::{Answered, Fault, Turn, path};
use aethereal_bloomery_build::{BuildGraph, BuildStatus};
use aethereal_bloomery_journal::{Blob, HeadRef, Ref, Seq, StageId};
use aethereal_bloomery_programs::{
    BranchMerged, BuildPublished, BuildQueued, DeployPin, DeployTarget, MergeBranch, MergeConflictPolicy,
    PlanCrateGraph, PlanMode, PublishBuild, RequestBuild, WaitForBuild,
};
use aethereal_bloomery_reactor::{View, ViewQueried};
use aethereal_bloomery_tree::{Commit, Tree};
use aethereal_bloomery_views::{
    BuildQuery, BuildSnapshot, BuildView, MAIN_SOURCE, PatchCloseOutcome, PatchClosed, ReviewAnswer, ReviewPatchDetail,
    ReviewPatchLookup, ReviewQuery, ReviewView, StagePinLayer, StagePinned, UPSTREAM_SOURCE,
};
use aethereal_data::{Budget, KindName, Plain, Str, from_bytes, text, to_bytes};
use aethereal_tools::{CallTool, Called, Caller, ListTools, Sheets, ToolSpec, Tools};
use aethereal_ui::{ListScreens, PinLayer, PinName, PinScreen, PinnedScreen, ScreenList, UnpinScreen};

/// Maximum payload bytes decoded when inspecting tool replies during Review actions.
const INPUT_BYTES: usize = 1 << 20;

/// Timeout in milliseconds when rebuilding a clean 3-way merge commit before publishing.
const MERGE_REBUILD_TIMEOUT_MILLIS: u32 = 120_000;

/// Ask context for fetching the current `Tools` revision before invoking engine tools.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.queue.listing_tools")]
pub struct ListingTools;

/// Ask context identifying which step of an active Review action a `CallTool` answer belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.queue.action_step")]
pub enum ActionStep {
    UnpinPreviousForPreview,
    PublishPreview,
    ListScreensForPreview,
    PinForPreview,
    UnpinForRollback,
    PublishRollback,
    UnpinPreviewForMerge,
    MergeIntoMain,
    PlanMergeRebuild,
    RequestMergeRebuild,
    WaitMergeRebuild,
    PublishMerged,
    ListScreensForMerge,
    PinForMerge,
}

/// What `engine/deployed` held before entering Live Preview.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PreviewBaseline {
    Upstream,
    Deployed { commit: Ref<Commit>, builds: Vec<Seq> },
}

/// Whether Live Preview pinned a new screen that must be unpinned on switch or rollback.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PreviewPin {
    Unpinned,
    Pinned(PinName),
}

/// Strictly ephemeral Live Preview lifecycle tracked by [`ReviewQueue`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum PreviewState {
    #[default]
    Inactive,
    Active {
        patch_id: u64,
        baseline: PreviewBaseline,
        pin: PreviewPin,
    },
}

/// Whether exiting Live Preview leaves the patch queued or discards it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExitPreviewOutcome {
    KeepInQueue,
    DiscardPatch { patch_id: u64, branch: HeadRef },
}

/// Sub-phase of entering Live Preview.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EnterPreviewPhase {
    Publishing,
    CheckingPin { published_kinds: Vec<KindName> },
    Pinning,
}

/// Sub-phase of deterministic Merge.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MergePhase {
    Merging,
    PlanningRebuild {
        merged_commit: Ref<Commit>,
        merged_tree: Ref<Tree>,
    },
    RequestingRebuild {
        merged_commit: Ref<Commit>,
    },
    WaitingRebuild {
        merged_commit: Ref<Commit>,
        build: Seq,
    },
    Publishing,
    ReadingStagePins {
        published_kinds: Vec<KindName>,
        published_modules: Vec<Ref<Blob>>,
    },
    CheckingPin {
        published_kinds: Vec<KindName>,
        published_modules: Vec<Ref<Blob>>,
        stage_pins: Vec<aethereal_bloomery_views::ReviewStagePin>,
        roster: Vec<crate::ProjectRosterChanged>,
    },
    Pinning {
        stage_pin: StagePinned,
    },
}

/// Snapshot of patch metadata fetched from `ReviewView::Patch(id)` for the active Review action.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActionPatchInfo {
    pub patch_id: u64,
    pub stage: StageId,
    pub title: Str,
    pub branch: HeadRef,
    pub crate_dir: Str,
    pub commit: Ref<Commit>,
    pub branch_tree: Ref<Tree>,
    pub branch_build: Seq,
    pub pin: Option<DeployPin>,
}

impl ActionPatchInfo {
    fn from_detail(detail: &ReviewPatchDetail) -> Self {
        Self {
            patch_id: detail.summary.id,
            stage: detail.summary.stage,
            title: detail.summary.title.clone(),
            branch: detail.summary.branch.clone(),
            crate_dir: detail.crate_dir.clone(),
            commit: detail.summary.commit,
            branch_tree: detail.tree,
            branch_build: detail.build,
            pin: deploy_pin_to_programs_pin(&detail.pin),
        }
    }
}

/// Review action waiting for `ListTools` to supply the current `Tools` revision.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PendingAction {
    EnterPreview(ActionPatchInfo),
    ExitPreview { outcome: ExitPreviewOutcome },
    Merge(ActionPatchInfo),
}

/// In-flight Review action executing against `Tools` at a known revision.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ActiveAction {
    EnterPreview { info: ActionPatchInfo, phase: EnterPreviewPhase },
    ExitPreview { outcome: ExitPreviewOutcome },
    Merge { info: ActionPatchInfo, phase: MergePhase },
}

/// Serialized host Review action state machine for [`ReviewQueue`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum ActionState {
    #[default]
    Idle,
    LoadingPatch(PendingReviewAction),
    CapturingBaseline(ActionPatchInfo),
    FetchingTools(PendingAction),
    Running {
        revision: u64,
        action: ActiveAction,
    },
}

/// Starts the next queued Review action once no action is active and `Lane` is idle.
pub fn pump_next_action(queue: &mut ReviewQueue, turn: &mut Turn<'_, ReviewQueue>) -> Result<(), Fault> {
    if !matches!(queue.host.action_state, ActionState::Idle) || !queue.host.lane.is_idle() {
        return Ok(());
    }
    let Some(next) = queue.host.pending_actions.pop_front() else {
        return Ok(());
    };
    let patch_id = next.patch_id();
    queue.host.action_state = ActionState::LoadingPatch(next);
    if !ask_view::<ReviewView>(&ReviewQuery::Patch(patch_id), &ViewCheck::ActionPatch(next), turn)? {
        queue.host.action_state = ActionState::Idle;
    }
    Ok(())
}

pub fn on_action_patch_read(
    queue: &mut ReviewQueue,
    action: PendingReviewAction,
    answered: Answered<ViewQueried>,
    turn: &mut Turn<'_, ReviewQueue>,
) -> Result<(), Fault> {
    if !matches!(queue.host.action_state, ActionState::LoadingPatch(pending) if pending == action) {
        return finish_action(queue, turn);
    }

    let detail = match decode_view_answer::<ReviewView>(turn, answered) {
        Ok(ReviewAnswer::Patch(ReviewPatchLookup::Found(detail))) => detail,
        _ => return finish_action(queue, turn),
    };
    let info = ActionPatchInfo::from_detail(&detail);

    match action {
        PendingReviewAction::TogglePreview(id) => {
            let currently_previewing =
                matches!(queue.host.preview_state, PreviewState::Active { patch_id, .. } if patch_id == id);
            if currently_previewing {
                let pending = PendingAction::ExitPreview { outcome: ExitPreviewOutcome::KeepInQueue };
                return fetch_tools_for(queue, pending, turn);
            }
            if matches!(queue.host.preview_state, PreviewState::Inactive) {
                queue.host.action_state = ActionState::CapturingBaseline(info.clone());
                if !ask_view::<BuildView>(&BuildQuery::Overview { recent: 0 }, &ViewCheck::Baseline, turn)? {
                    refuse_preview(&info.title, &text!("the engine has no room to ask {}", BuildView::NAME), turn)?;
                    return finish_action(queue, turn);
                }
                return Ok(());
            }
            fetch_tools_for(queue, PendingAction::EnterPreview(info), turn)
        }
        PendingReviewAction::Discard(id) => {
            let currently_previewing =
                matches!(queue.host.preview_state, PreviewState::Active { patch_id, .. } if patch_id == id);
            if currently_previewing {
                let pending = PendingAction::ExitPreview {
                    outcome: ExitPreviewOutcome::DiscardPatch { patch_id: id, branch: info.branch },
                };
                return fetch_tools_for(queue, pending, turn);
            }
            close_patch_and_finish(queue, id, info.branch, PatchCloseOutcome::Discarded, turn)
        }
        PendingReviewAction::Complete(id) => {
            if queue.host.merge_errors.remove(&id).is_some() {
                broadcast_activity(queue, turn)?;
            }
            fetch_tools_for(queue, PendingAction::Merge(info), turn)
        }
    }
}

pub fn on_baseline_read(
    queue: &mut ReviewQueue,
    answered: Answered<ViewQueried>,
    turn: &mut Turn<'_, ReviewQueue>,
) -> Result<(), Fault> {
    let ActionState::CapturingBaseline(info) = queue.host.action_state.clone() else {
        return finish_action(queue, turn);
    };

    let snapshot = match decode_view_answer::<BuildView>(turn, answered) {
        Ok(snapshot) => snapshot,
        Err(why) => {
            refuse_preview(&info.title, &why, turn)?;
            return finish_action(queue, turn);
        }
    };
    let baseline = snapshot.deployed.map_or(PreviewBaseline::Upstream, |deployed| PreviewBaseline::Deployed {
        commit: deployed.commit,
        builds: deployed.builds,
    });
    queue.host.preview_state = PreviewState::Active { patch_id: 0, baseline, pin: PreviewPin::Unpinned };
    fetch_tools_for(queue, PendingAction::EnterPreview(info), turn)
}

pub fn on_tools_listed(
    queue: &mut ReviewQueue,
    answered: &Answered<Sheets>,
    turn: &mut Turn<'_, ReviewQueue>,
) -> Result<(), Fault> {
    let ActionState::FetchingTools(pending) = queue.host.action_state.clone() else {
        return finish_action(queue, turn);
    };
    let Answered::Yes(Sheets { revision, .. }) = answered else {
        return finish_action(queue, turn);
    };
    begin_with_revision(queue, *revision, pending, turn)
}

pub fn on_action_tool_answered(
    queue: &mut ReviewQueue,
    answered: Answered<Called>,
    step: ActionStep,
    turn: &mut Turn<'_, ReviewQueue>,
) -> Result<(), Fault> {
    match step {
        ActionStep::UnpinPreviousForPreview => after_unpin_previous_for_preview(queue, turn),
        ActionStep::PublishPreview => after_publish_preview(queue, answered, turn),
        ActionStep::ListScreensForPreview => after_list_screens_for_preview(queue, answered, turn),
        ActionStep::PinForPreview => after_pin_for_preview(queue, answered, turn),
        ActionStep::UnpinForRollback => dispatch_publish_rollback(queue, turn),
        ActionStep::PublishRollback => after_publish_rollback(queue, turn),
        ActionStep::UnpinPreviewForMerge => dispatch_merge_into_main(queue, turn),
        ActionStep::MergeIntoMain => after_merge_into_main(queue, answered, turn),
        ActionStep::PlanMergeRebuild => after_plan_merge_rebuild(queue, answered, turn),
        ActionStep::RequestMergeRebuild => after_request_merge_rebuild(queue, answered, turn),
        ActionStep::WaitMergeRebuild => after_wait_merge_rebuild(queue, answered, turn),
        ActionStep::PublishMerged => after_publish_merged(queue, answered, turn),
        ActionStep::ListScreensForMerge => after_list_screens_for_merge(queue, answered, turn),
        ActionStep::PinForMerge => after_pin_for_merge(queue, answered, turn),
    }
}

pub fn on_merge_stage_pins_read(
    queue: &mut ReviewQueue,
    answered: Answered<ViewQueried>,
    turn: &mut Turn<'_, ReviewQueue>,
) -> Result<(), Fault> {
    let (revision, info, published_kinds, published_modules) = match queue.host.action_state.clone() {
        ActionState::Running {
            revision,
            action:
                ActiveAction::Merge { info, phase: MergePhase::ReadingStagePins { published_kinds, published_modules } },
        } => (revision, info, published_kinds, published_modules),
        _ => return finish_action(queue, turn),
    };

    let (stage_pins, roster) = match decode_view_answer::<ReviewView>(turn, answered) {
        Ok(ReviewAnswer::Summary(summary)) => (summary.stage_pins, summary.project_roster),
        _ => (Vec::new(), Vec::new()),
    };
    queue.host.action_state = ActionState::Running {
        revision,
        action: ActiveAction::Merge {
            info,
            phase: MergePhase::CheckingPin { published_kinds, published_modules, stage_pins, roster },
        },
    };
    call_tool(queue, &ListScreens, ActionStep::ListScreensForMerge, turn)
}

fn fetch_tools_for(
    queue: &mut ReviewQueue,
    pending: PendingAction,
    turn: &mut Turn<'_, ReviewQueue>,
) -> Result<(), Fault> {
    queue.host.action_state = ActionState::FetchingTools(pending);
    turn.to(path::<Tools>(())).ask(&ListTools, &ListingTools)?;
    Ok(())
}

fn begin_with_revision(
    queue: &mut ReviewQueue,
    revision: u64,
    pending: PendingAction,
    turn: &mut Turn<'_, ReviewQueue>,
) -> Result<(), Fault> {
    match pending {
        PendingAction::EnterPreview(info) => {
            let commit = info.commit;
            let build = info.branch_build;
            queue.host.action_state = ActionState::Running {
                revision,
                action: ActiveAction::EnterPreview { info, phase: EnterPreviewPhase::Publishing },
            };
            if let Some(pin_name) = clear_preview_pin(queue) {
                return call_tool(queue, &UnpinScreen { name: pin_name }, ActionStep::UnpinPreviousForPreview, turn);
            }
            dispatch_publish_preview(queue, commit, build, turn)
        }
        PendingAction::ExitPreview { outcome } => {
            queue.host.action_state = ActionState::Running { revision, action: ActiveAction::ExitPreview { outcome } };
            if let Some(pin_name) = clear_preview_pin(queue) {
                return call_tool(queue, &UnpinScreen { name: pin_name }, ActionStep::UnpinForRollback, turn);
            }
            dispatch_publish_rollback(queue, turn)
        }
        PendingAction::Merge(info) => {
            let keep_preview_pin = match (&queue.host.preview_state, &info.pin) {
                (PreviewState::Active { pin: PreviewPin::Pinned(active), .. }, Some(merge_pin)) => {
                    active == &merge_pin.name
                }
                _ => false,
            };
            queue.host.action_state =
                ActionState::Running { revision, action: ActiveAction::Merge { info, phase: MergePhase::Merging } };
            if !keep_preview_pin {
                if let Some(pin_name) = clear_preview_pin(queue) {
                    return call_tool(queue, &UnpinScreen { name: pin_name }, ActionStep::UnpinPreviewForMerge, turn);
                }
            }
            dispatch_merge_into_main(queue, turn)
        }
    }
}

fn clear_preview_pin(queue: &mut ReviewQueue) -> Option<PinName> {
    let PreviewState::Active { pin, .. } = &mut queue.host.preview_state else {
        return None;
    };
    let PreviewPin::Pinned(name) = pin else {
        return None;
    };
    let removed = name.clone();
    *pin = PreviewPin::Unpinned;
    Some(removed)
}

fn after_unpin_previous_for_preview(queue: &mut ReviewQueue, turn: &mut Turn<'_, ReviewQueue>) -> Result<(), Fault> {
    let info = match queue.host.action_state.clone() {
        ActionState::Running { action: ActiveAction::EnterPreview { info, .. }, .. } => info,
        _ => return finish_action(queue, turn),
    };
    dispatch_publish_preview(queue, info.commit, info.branch_build, turn)
}

fn dispatch_publish_preview(
    queue: &mut ReviewQueue,
    commit: Ref<Commit>,
    build: Seq,
    turn: &mut Turn<'_, ReviewQueue>,
) -> Result<(), Fault> {
    let req = PublishBuild { target: DeployTarget::Commit(commit), builds: vec![build], promote: false };
    call_tool(queue, &req, ActionStep::PublishPreview, turn)
}

fn after_publish_preview(
    queue: &mut ReviewQueue,
    answered: Answered<Called>,
    turn: &mut Turn<'_, ReviewQueue>,
) -> Result<(), Fault> {
    let Some(published) = decode_tool_output::<BuildPublished>(answered, turn) else {
        if matches!(queue.host.preview_state, PreviewState::Active { patch_id: 0, .. }) {
            queue.host.preview_state = PreviewState::Inactive;
        }
        broadcast_activity(queue, turn)?;
        return finish_action(queue, turn);
    };

    let (revision, info) = match queue.host.action_state.clone() {
        ActionState::Running { revision, action: ActiveAction::EnterPreview { info, .. } } => (revision, info),
        _ => return finish_action(queue, turn),
    };

    if let Some(pin_spec) = &info.pin {
        if resolve_pin_kind(pin_spec, &published.kinds).is_some() {
            queue.host.action_state = ActionState::Running {
                revision,
                action: ActiveAction::EnterPreview {
                    info,
                    phase: EnterPreviewPhase::CheckingPin { published_kinds: published.kinds },
                },
            };
            return call_tool(queue, &ListScreens, ActionStep::ListScreensForPreview, turn);
        }
    }

    mark_previewing(queue, info.patch_id, turn)
}

fn after_list_screens_for_preview(
    queue: &mut ReviewQueue,
    answered: Answered<Called>,
    turn: &mut Turn<'_, ReviewQueue>,
) -> Result<(), Fault> {
    let (revision, info, published_kinds) = match queue.host.action_state.clone() {
        ActionState::Running {
            revision,
            action: ActiveAction::EnterPreview { info, phase: EnterPreviewPhase::CheckingPin { published_kinds } },
        } => (revision, info, published_kinds),
        _ => return finish_action(queue, turn),
    };

    let Some(pin_spec) = info.pin.clone() else {
        return mark_previewing(queue, info.patch_id, turn);
    };
    let Some(kind) = resolve_pin_kind(&pin_spec, &published_kinds) else {
        return mark_previewing(queue, info.patch_id, turn);
    };

    let existing_screen = decode_tool_output::<ScreenList>(answered, turn)
        .and_then(|list| list.screens.into_iter().find(|s| s.name == pin_spec.name && s.kind == kind));
    if let Some(screen) = existing_screen {
        if screen.layer == PinLayer::Board {
            if let Some(project) = info.stage.project() {
                let _ = turn.to(path::<StageBus>(())).send(&BindStageActor { actor: screen.actor, stage: project });
            }
        }
        return mark_previewing(queue, info.patch_id, turn);
    }

    let layer = resolve_stage_pin_layer(&pin_spec.name, pin_spec.layer);
    let req = PinScreen { name: pin_spec.name.clone(), kind, layer, at: pin_spec.at };
    queue.host.action_state = ActionState::Running {
        revision,
        action: ActiveAction::EnterPreview { info, phase: EnterPreviewPhase::Pinning },
    };
    call_tool(queue, &req, ActionStep::PinForPreview, turn)
}

fn after_pin_for_preview(
    queue: &mut ReviewQueue,
    answered: Answered<Called>,
    turn: &mut Turn<'_, ReviewQueue>,
) -> Result<(), Fault> {
    let info = match queue.host.action_state.clone() {
        ActionState::Running { action: ActiveAction::EnterPreview { info, .. }, .. } => info,
        _ => return finish_action(queue, turn),
    };

    let succeeded = matches!(answered, Answered::Yes(Called::Output(_)));
    if let Some(pinned) = decode_tool_output::<PinnedScreen>(answered, turn) {
        if pinned.layer == PinLayer::Board {
            if let Some(project) = info.stage.project() {
                let _ = turn.to(path::<StageBus>(())).send(&BindStageActor { actor: pinned.actor, stage: project });
            }
        }
    }
    if succeeded {
        if let (PreviewState::Active { pin: preview_pin, .. }, Some(pin_spec)) =
            (&mut queue.host.preview_state, info.pin)
        {
            *preview_pin = PreviewPin::Pinned(pin_spec.name);
        }
    }

    mark_previewing(queue, info.patch_id, turn)
}

fn mark_previewing(queue: &mut ReviewQueue, patch_id: u64, turn: &mut Turn<'_, ReviewQueue>) -> Result<(), Fault> {
    if let PreviewState::Active { patch_id: active_id, .. } = &mut queue.host.preview_state {
        *active_id = patch_id;
    }
    broadcast_activity(queue, turn)?;
    finish_action(queue, turn)
}

fn dispatch_publish_rollback(queue: &mut ReviewQueue, turn: &mut Turn<'_, ReviewQueue>) -> Result<(), Fault> {
    let req = match &queue.host.preview_state {
        PreviewState::Inactive => return after_publish_rollback(queue, turn),
        PreviewState::Active { baseline: PreviewBaseline::Deployed { commit, builds }, .. } => {
            PublishBuild { target: DeployTarget::Commit(*commit), builds: builds.clone(), promote: false }
        }
        PreviewState::Active { baseline: PreviewBaseline::Upstream, .. } => PublishBuild {
            target: DeployTarget::Head(Str::copy_str(UPSTREAM_SOURCE.symbol().as_str())),
            builds: Vec::new(),
            promote: false,
        },
    };
    call_tool(queue, &req, ActionStep::PublishRollback, turn)
}

fn after_publish_rollback(queue: &mut ReviewQueue, turn: &mut Turn<'_, ReviewQueue>) -> Result<(), Fault> {
    let outcome = match queue.host.action_state.clone() {
        ActionState::Running { action: ActiveAction::ExitPreview { outcome }, .. } => outcome,
        _ => ExitPreviewOutcome::KeepInQueue,
    };

    queue.host.preview_state = PreviewState::Inactive;
    broadcast_activity(queue, turn)?;

    if let ExitPreviewOutcome::DiscardPatch { patch_id, branch } = outcome {
        return close_patch_and_finish(queue, patch_id, branch, PatchCloseOutcome::Discarded, turn);
    }

    finish_action(queue, turn)
}

fn dispatch_merge_into_main(queue: &mut ReviewQueue, turn: &mut Turn<'_, ReviewQueue>) -> Result<(), Fault> {
    let ActionState::Running { action: ActiveAction::Merge { info, .. }, .. } = queue.host.action_state.clone() else {
        return finish_action(queue, turn);
    };
    let req = MergeBranch {
        from: info.branch.to_ref_name(),
        into: Str::copy_str(MAIN_SOURCE.symbol().as_str()),
        owned_branch: None,
        resolutions: Vec::new(),
        conflict_policy: MergeConflictPolicy::Refuse,
    };
    call_tool(queue, &req, ActionStep::MergeIntoMain, turn)
}

fn after_merge_into_main(
    queue: &mut ReviewQueue,
    answered: Answered<Called>,
    turn: &mut Turn<'_, ReviewQueue>,
) -> Result<(), Fault> {
    let (revision, info) = match queue.host.action_state.clone() {
        ActionState::Running { revision, action: ActiveAction::Merge { info, .. } } => (revision, info),
        _ => return finish_action(queue, turn),
    };

    let reason = tool_refusal_reason(&answered);
    let Some(merged) = decode_tool_output::<BranchMerged>(answered, turn) else {
        return fail_merge_patch(queue, info.patch_id, reason, turn);
    };

    let merged_commit = merged.into.commit;
    let merged_tree = merged.into.tree;
    if merged_tree == info.branch_tree {
        let build = info.branch_build;
        queue.host.action_state =
            ActionState::Running { revision, action: ActiveAction::Merge { info, phase: MergePhase::Publishing } };
        let req = PublishBuild { target: DeployTarget::Commit(merged_commit), builds: vec![build], promote: false };
        return call_tool(queue, &req, ActionStep::PublishMerged, turn);
    }

    let crate_dir = info.crate_dir.clone();
    queue.host.action_state = ActionState::Running {
        revision,
        action: ActiveAction::Merge { info, phase: MergePhase::PlanningRebuild { merged_commit, merged_tree } },
    };
    call_tool(
        queue,
        &PlanCrateGraph { tree: merged_tree, crate_dir, mode: PlanMode::Guest },
        ActionStep::PlanMergeRebuild,
        turn,
    )
}

fn after_plan_merge_rebuild(
    queue: &mut ReviewQueue,
    answered: Answered<Called>,
    turn: &mut Turn<'_, ReviewQueue>,
) -> Result<(), Fault> {
    let (revision, info, merged_commit, merged_tree) = match queue.host.action_state.clone() {
        ActionState::Running {
            revision,
            action: ActiveAction::Merge { info, phase: MergePhase::PlanningRebuild { merged_commit, merged_tree } },
        } => (revision, info, merged_commit, merged_tree),
        _ => return finish_action(queue, turn),
    };

    let reason = tool_refusal_reason(&answered);
    let Some(graph) = decode_tool_output::<BuildGraph>(answered, turn) else {
        return fail_merge_patch(queue, info.patch_id, reason, turn);
    };

    queue.host.action_state = ActionState::Running {
        revision,
        action: ActiveAction::Merge { info, phase: MergePhase::RequestingRebuild { merged_commit } },
    };
    call_tool(queue, &RequestBuild { tree: merged_tree, graph }, ActionStep::RequestMergeRebuild, turn)
}

fn after_request_merge_rebuild(
    queue: &mut ReviewQueue,
    answered: Answered<Called>,
    turn: &mut Turn<'_, ReviewQueue>,
) -> Result<(), Fault> {
    let (revision, info, merged_commit) = match queue.host.action_state.clone() {
        ActionState::Running {
            revision,
            action: ActiveAction::Merge { info, phase: MergePhase::RequestingRebuild { merged_commit } },
        } => (revision, info, merged_commit),
        _ => return finish_action(queue, turn),
    };

    let reason = tool_refusal_reason(&answered);
    let Some(queued) = decode_tool_output::<BuildQueued>(answered, turn) else {
        return fail_merge_patch(queue, info.patch_id, reason, turn);
    };

    queue.host.action_state = ActionState::Running {
        revision,
        action: ActiveAction::Merge { info, phase: MergePhase::WaitingRebuild { merged_commit, build: queued.build } },
    };
    let req = WaitForBuild { build: queued.build, timeout_millis: Some(MERGE_REBUILD_TIMEOUT_MILLIS) };
    call_tool(queue, &req, ActionStep::WaitMergeRebuild, turn)
}

fn after_wait_merge_rebuild(
    queue: &mut ReviewQueue,
    answered: Answered<Called>,
    turn: &mut Turn<'_, ReviewQueue>,
) -> Result<(), Fault> {
    let (revision, info, merged_commit, build) = match queue.host.action_state.clone() {
        ActionState::Running {
            revision,
            action: ActiveAction::Merge { info, phase: MergePhase::WaitingRebuild { merged_commit, build } },
        } => (revision, info, merged_commit, build),
        _ => return finish_action(queue, turn),
    };

    let completed = decode_tool_output::<BuildSnapshot>(answered, turn)
        .and_then(|snap| snap.ended.into_iter().find(|entry| entry.build == build))
        .is_some_and(|entry| matches!(entry.record.status, BuildStatus::Completed { .. }));
    if !completed {
        return fail_merge_patch(queue, info.patch_id, Str::from_static("Merge rebuild did not complete"), turn);
    }

    queue.host.action_state =
        ActionState::Running { revision, action: ActiveAction::Merge { info, phase: MergePhase::Publishing } };
    let req = PublishBuild { target: DeployTarget::Commit(merged_commit), builds: vec![build], promote: false };
    call_tool(queue, &req, ActionStep::PublishMerged, turn)
}

fn after_publish_merged(
    queue: &mut ReviewQueue,
    answered: Answered<Called>,
    turn: &mut Turn<'_, ReviewQueue>,
) -> Result<(), Fault> {
    let (revision, info) = match queue.host.action_state.clone() {
        ActionState::Running { revision, action: ActiveAction::Merge { info, phase: MergePhase::Publishing } } => {
            (revision, info)
        }
        _ => return finish_action(queue, turn),
    };

    let reason = tool_refusal_reason(&answered);
    let Some(published) = decode_tool_output::<BuildPublished>(answered, turn) else {
        return fail_merge_patch(queue, info.patch_id, reason, turn);
    };

    if let Some(pin_spec) = &info.pin {
        if resolve_pin_kind(pin_spec, &published.kinds).is_some() {
            queue.host.action_state = ActionState::Running {
                revision,
                action: ActiveAction::Merge {
                    info: info.clone(),
                    phase: MergePhase::ReadingStagePins {
                        published_kinds: published.kinds,
                        published_modules: published.modules,
                    },
                },
            };
            if ask_view::<ReviewView>(&ReviewQuery::Summary, &ViewCheck::MergeStagePins, turn)? {
                return Ok(());
            }
        }
    }

    complete_merged_patch(queue, info.patch_id, info.branch, turn)
}

fn after_list_screens_for_merge(
    queue: &mut ReviewQueue,
    answered: Answered<Called>,
    turn: &mut Turn<'_, ReviewQueue>,
) -> Result<(), Fault> {
    let (revision, info, published_kinds, published_modules, stage_pins, roster) = match queue.host.action_state.clone()
    {
        ActionState::Running {
            revision,
            action:
                ActiveAction::Merge {
                    info,
                    phase: MergePhase::CheckingPin { published_kinds, published_modules, stage_pins, roster },
                },
        } => (revision, info, published_kinds, published_modules, stage_pins, roster),
        _ => return finish_action(queue, turn),
    };

    let Some(pin_spec) = info.pin.clone() else {
        return complete_merged_patch(queue, info.patch_id, info.branch, turn);
    };
    let Some(kind) = resolve_pin_kind(&pin_spec, &published_kinds) else {
        return complete_merged_patch(queue, info.patch_id, info.branch, turn);
    };

    let layer = resolve_stage_pin_layer(&pin_spec.name, pin_spec.layer);
    let stage = info.stage.project().unwrap_or_else(|| {
        stage_pins
            .iter()
            .find(|existing| {
                existing.stage.pin_label().as_str() == pin_spec.name.key().as_str() || existing.kind == kind
            })
            .map_or_else(|| ReviewQueueHost::next_unused_project_id(&stage_pins, &roster), |existing| existing.stage)
    });
    let persisted = StagePinned {
        stage,
        kind: kind.clone(),
        layer: to_stage_pin_layer(layer.unwrap_or(PinLayer::Board)),
        at: pin_spec.at,
        modules: published_modules,
    };

    let existing_screen = decode_tool_output::<ScreenList>(answered, turn)
        .and_then(|list| list.screens.into_iter().find(|s| s.name == pin_spec.name && s.kind == kind));
    if let Some(screen) = existing_screen {
        if screen.layer == PinLayer::Board {
            let _ = turn.to(path::<StageBus>(())).send(&BindStageActor { actor: screen.actor, stage });
        }
        append::record(queue, PendingJournalEvent::StagePinned(persisted), turn)?;
        return complete_merged_patch(queue, info.patch_id, info.branch, turn);
    }

    let req = PinScreen { name: pin_spec.name, kind, layer, at: pin_spec.at };
    queue.host.action_state = ActionState::Running {
        revision,
        action: ActiveAction::Merge { info, phase: MergePhase::Pinning { stage_pin: persisted } },
    };
    call_tool(queue, &req, ActionStep::PinForMerge, turn)
}

fn after_pin_for_merge(
    queue: &mut ReviewQueue,
    answered: Answered<Called>,
    turn: &mut Turn<'_, ReviewQueue>,
) -> Result<(), Fault> {
    let (info, stage_pin) = match queue.host.action_state.clone() {
        ActionState::Running {
            action: ActiveAction::Merge { info, phase: MergePhase::Pinning { stage_pin } }, ..
        } => (info, stage_pin),
        _ => return finish_action(queue, turn),
    };

    let reason = tool_refusal_reason(&answered);
    let Some(pinned) = decode_tool_output::<PinnedScreen>(answered, turn) else {
        let pin_label = stage_pin.stage.pin_label();
        let detail =
            text!("Failed to pin merged stage `{}` ({}): {reason}", pin_label.as_str(), stage_pin.kind.as_str());
        let _ = turn.to(path::<StageBus>(())).send(&StageRuntimeFault {
            seq: 0,
            source: text!("merge {}", pin_label.as_str()),
            detail: detail.clone(),
        });
        return fail_merge_patch(queue, info.patch_id, detail, turn);
    };
    if pinned.layer == PinLayer::Board {
        let _ = turn.to(path::<StageBus>(())).send(&BindStageActor { actor: pinned.actor, stage: stage_pin.stage });
    }

    append::record(queue, PendingJournalEvent::StagePinned(stage_pin), turn)?;
    complete_merged_patch(queue, info.patch_id, info.branch, turn)
}

fn complete_merged_patch(
    queue: &mut ReviewQueue,
    patch_id: u64,
    branch: HeadRef,
    turn: &mut Turn<'_, ReviewQueue>,
) -> Result<(), Fault> {
    queue.host.preview_state = PreviewState::Inactive;
    queue.host.merge_errors.remove(&patch_id);
    queue.host.sabi.promote_patch_baseline(patch_id);
    broadcast_activity(queue, turn)?;
    close_patch_and_finish(queue, patch_id, branch, PatchCloseOutcome::Merged, turn)
}

fn close_patch_and_finish(
    queue: &mut ReviewQueue,
    patch_id: u64,
    branch: HeadRef,
    outcome: PatchCloseOutcome,
    turn: &mut Turn<'_, ReviewQueue>,
) -> Result<(), Fault> {
    queue.host.merge_errors.remove(&patch_id);
    append::record(queue, PendingJournalEvent::PatchClosed(PatchClosed { patch_id, outcome }), turn)?;
    queue.host.pending_agent_links.push_back(PendingAgentLinkOp::Close { patch_id, branch });
    finish_action(queue, turn)
}

fn fail_merge_patch(
    queue: &mut ReviewQueue,
    patch_id: u64,
    reason: Str,
    turn: &mut Turn<'_, ReviewQueue>,
) -> Result<(), Fault> {
    queue.host.merge_errors.insert(patch_id, reason);
    broadcast_activity(queue, turn)?;
    finish_action(queue, turn)
}

fn finish_action(queue: &mut ReviewQueue, turn: &mut Turn<'_, ReviewQueue>) -> Result<(), Fault> {
    queue.host.action_state = ActionState::Idle;
    pump_work(queue, turn)
}

fn refuse_preview(title: &Str, why: &Str, turn: &mut Turn<'_, ReviewQueue>) -> Result<(), Fault> {
    let source = text!("preview {title}");
    let detail = text!("Not entered, as leaving it could not put back what is deployed now: {why}");
    turn.to(path::<StageBus>(())).send(&StageRuntimeFault { seq: 0, source, detail })?;
    Ok(())
}

fn call_tool<T: ToolSpec<Input = T> + Plain>(
    queue: &mut ReviewQueue,
    input: &T,
    step: ActionStep,
    turn: &mut Turn<'_, ReviewQueue>,
) -> Result<(), Fault> {
    let ActionState::Running { revision, .. } = queue.host.action_state else {
        return finish_action(queue, turn);
    };
    let Ok(blob) = turn.put(to_bytes(input)?) else {
        return finish_action(queue, turn);
    };
    let request = CallTool { tool: Str::from_static(T::NAME), revision, input: blob, caller: Caller::Owner };
    turn.to(path::<Tools>(())).ask(&request, &step)?;
    Ok(())
}

fn decode_tool_output<T: Plain>(answered: Answered<Called>, turn: &mut Turn<'_, ReviewQueue>) -> Option<T> {
    let Answered::Yes(Called::Output(blob)) = answered else {
        return None;
    };
    let bytes = turn.read(&blob);
    from_bytes::<T>(bytes, &mut Budget::new(INPUT_BYTES)).ok()
}

fn tool_refusal_reason(answered: &Answered<Called>) -> Str {
    match answered {
        Answered::Yes(Called::Refused(reason)) if !reason.is_empty() => reason.clone(),
        Answered::Yes(Called::Refused(_)) => Str::from_static("Tool refused merge step"),
        Answered::No(why) => text!("Merge step failed: {why:?}"),
        Answered::Yes(Called::Output(_) | Called::Image { .. }) => {
            Str::from_static("Could not decode merge tool response")
        }
    }
}

fn resolve_pin_kind(pin: &DeployPin, kinds: &[KindName]) -> Option<KindName> {
    if let Some(kind) = &pin.kind {
        return Some(kind.clone());
    }
    if let [only] = kinds {
        return Some(only.clone());
    }
    None
}

const fn to_stage_pin_layer(layer: PinLayer) -> StagePinLayer {
    match layer {
        PinLayer::Back => StagePinLayer::Back,
        PinLayer::Board => StagePinLayer::Board,
        PinLayer::Top => StagePinLayer::Top,
    }
}
