//! Asynchronous host Review action state machine for [`QueueBridge`]: Live Preview deploy + rollback,
//! deterministic `Merge` (`merge_branch` + `publish_build`, rebuilding cleanly on 3-way merge commits), and `Discard`
//! with automatic Live Preview rollback.

use super::{INPUT_BYTES, PendingJournalEvent, QueueBridge, ViewCheck, agents, diff, review};
use crate::runtime::asked::Asked;
use aethereal_actor::{Answered, Fault, Turn, path};
use aethereal_bloomery_build::{BuildGraph, BuildStatus};
use aethereal_bloomery_journal::{Blob, Ref, Seq, StageId};
use aethereal_bloomery_programs::{
    BranchMerged, BuildPublished, BuildQueued, DeployPin, DeployTarget, MergeBranch, MergeConflictPolicy,
    PlanCrateGraph, PlanMode, PublishBuild, RequestBuild, WaitForBuild,
};
use aethereal_bloomery_reactor::{QueryView, Reactors, View, ViewQueried, to_bare};
use aethereal_bloomery_stage::{BindStageActor, MergeStatus, StageBus, StageQueueAction, StageRuntimeFault};
use aethereal_bloomery_tree::{Commit, Tree};
use aethereal_bloomery_views::{
    BuildQuery, BuildSnapshot, BuildView, MAIN_SOURCE, StagePinLayer, StagePinned, UPSTREAM_SOURCE,
};
use aethereal_data::{Budget, KindName, Plain, Str, from_bytes, text, to_bytes};
use aethereal_tools::{CallTool, Called, Caller, ListTools, Sheets, ToolSpec, Tools};
use aethereal_ui::{ListScreens, PinLayer, PinName, PinScreen, PinnedScreen, ScreenList, UnpinScreen};

/// Timeout in milliseconds when rebuilding a clean 3-way merge commit before publishing.
const MERGE_REBUILD_TIMEOUT_MILLIS: u32 = 120_000;

/// Ask context for fetching the current `Tools` revision before invoking engine tools.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.queue_bridge.listing_tools")]
pub struct ListingTools;

/// Ask context identifying which step of an active Review action a `CallTool` answer belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.queue_bridge.action_step")]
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
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.queue_bridge.preview_baseline")]
pub enum PreviewBaseline {
    /// `BuildView` said nothing was deployed; rollback restores `engine/upstream` with no builds.
    Upstream,
    /// A custom commit + build set was active; rollback republishes it.
    Deployed { commit: Ref<Commit>, builds: Vec<Seq> },
}

/// Whether Live Preview pinned a new screen that must be unpinned on switch or rollback.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.queue_bridge.preview_pin")]
pub enum PreviewPin {
    Unpinned,
    Pinned(PinName),
}

/// Live Preview lifecycle tracked by [`QueueBridge`].
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.queue_bridge.preview_state")]
pub enum PreviewState {
    Inactive,
    Active { baseline: PreviewBaseline, pin: PreviewPin },
}

/// Whether exiting Live Preview leaves the patch queued or discards it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.queue_bridge.exit_preview_outcome")]
pub enum ExitPreviewOutcome {
    KeepInQueue,
    DiscardPatch(u64),
}

/// Sub-phase of entering Live Preview.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.queue_bridge.enter_preview_phase")]
pub enum EnterPreviewPhase {
    Publishing,
    CheckingPin { published_kinds: Vec<KindName> },
    Pinning,
}

/// Sub-phase of deterministic Merge.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.queue_bridge.merge_phase")]
pub enum MergePhase {
    Merging,
    PlanningRebuild { merged_commit: Ref<Commit>, merged_tree: Ref<Tree> },
    RequestingRebuild { merged_commit: Ref<Commit> },
    WaitingRebuild { merged_commit: Ref<Commit>, build: Seq },
    Publishing { merged_commit: Ref<Commit> },
    CheckingPin { merged_commit: Ref<Commit>, published_kinds: Vec<KindName>, published_modules: Vec<Ref<Blob>> },
    Pinning { merged_commit: Ref<Commit>, stage_pin: StagePinned },
}

/// Review action waiting for `ListTools` to supply the current `Tools` revision.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.queue_bridge.pending_action")]
pub enum PendingAction {
    EnterPreview {
        patch_id: u64,
        pin: Option<DeployPin>,
    },
    ExitPreview {
        outcome: ExitPreviewOutcome,
    },
    Merge {
        patch_id: u64,
        stage: StageId,
        crate_dir: Str,
        branch_tree: Ref<Tree>,
        branch_build: Seq,
        pin: Option<DeployPin>,
    },
}

/// In-flight Review action executing against `Tools` at a known revision.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.queue_bridge.active_action")]
pub enum ActiveAction {
    EnterPreview {
        patch_id: u64,
        pin: Option<DeployPin>,
        phase: EnterPreviewPhase,
    },
    ExitPreview {
        outcome: ExitPreviewOutcome,
    },
    Merge {
        patch_id: u64,
        stage: StageId,
        crate_dir: Str,
        branch_tree: Ref<Tree>,
        branch_build: Seq,
        pin: Option<DeployPin>,
        phase: MergePhase,
    },
}

/// Serialized host Review action state machine for [`QueueBridge`].
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.queue_bridge.action_state")]
pub enum ActionState {
    Idle,
    CapturingBaseline { patch_id: u64, pin: Option<DeployPin> },
    FetchingTools(PendingAction),
    Running { revision: u64, action: ActiveAction },
}

#[derive(Clone)]
struct EnterPreviewContext {
    revision: u64,
    patch_id: u64,
    pin: Option<DeployPin>,
    phase: EnterPreviewPhase,
}

#[derive(Clone)]
struct MergeContext {
    revision: u64,
    patch_id: u64,
    stage: StageId,
    crate_dir: Str,
    branch_tree: Ref<Tree>,
    branch_build: Seq,
    pin: Option<DeployPin>,
    phase: MergePhase,
}

impl MergeContext {
    fn into_running_state(self, phase: MergePhase) -> ActionState {
        ActionState::Running {
            revision: self.revision,
            action: ActiveAction::Merge {
                patch_id: self.patch_id,
                stage: self.stage,
                crate_dir: self.crate_dir,
                branch_tree: self.branch_tree,
                branch_build: self.branch_build,
                pin: self.pin,
                phase,
            },
        }
    }
}

/// Enqueues one [`StageQueueAction`] from `StageBus` and starts it if no action is currently in flight.
pub fn handle_queue_action(
    bridge: &mut QueueBridge,
    action: StageQueueAction,
    turn: &mut Turn<'_, QueueBridge>,
) -> Result<(), Fault> {
    match action {
        StageQueueAction::CancelWorker(id) => return bridge.cancel_worker(id, turn),
        StageQueueAction::SetSteeringCadence(cadence) => return bridge.set_steering_cadence(cadence, turn),
        StageQueueAction::RecordAttentionVerdict { patch_id, frame_id, fingerprint, verdict } => {
            return bridge.record_attention_verdict(patch_id, &frame_id, &fingerprint, verdict, turn);
        }
        StageQueueAction::ReviewAudioPreview(command) => {
            return review::handle_audio_preview_command(bridge, command, turn);
        }
        StageQueueAction::LoadPatchFileDiff { request_id, patch_id, path } => {
            return diff::start_load_patch_file_diff(bridge, request_id, patch_id, path, turn);
        }
        StageQueueAction::Agent(agent_action) => {
            return agents::handle_stage_agent_action(bridge, agent_action, turn);
        }
        StageQueueAction::SetProjectRoster(changed) => return bridge.record_project_roster(changed, turn),
        StageQueueAction::RegisterVerifiedPatch(registration) => {
            return bridge.handle_register_verified_patch(*registration, turn);
        }
        StageQueueAction::TogglePreviewPatch(_)
        | StageQueueAction::DiscardPatch(_)
        | StageQueueAction::CompletePatch(_) => {}
    }

    bridge.pending_actions.push_back(action);
    pump_next_action(bridge, turn)
}

/// Starts the next queued Review action once no action is currently active.
pub fn pump_next_action(bridge: &mut QueueBridge, turn: &mut Turn<'_, QueueBridge>) -> Result<(), Fault> {
    if !matches!(bridge.action_state, ActionState::Idle) {
        return Ok(());
    }

    while let Some(action) = bridge.pending_actions.pop_front() {
        let started = match action {
            StageQueueAction::CancelWorker(id) => {
                bridge.cancel_worker(id, turn)?;
                false
            }
            StageQueueAction::TogglePreviewPatch(id) => start_toggle_preview(bridge, id, turn)?,
            StageQueueAction::DiscardPatch(id) => start_discard_patch(bridge, id, turn)?,
            StageQueueAction::CompletePatch(id) => start_merge_patch(bridge, id, turn)?,
            StageQueueAction::SetSteeringCadence(cadence) => {
                bridge.set_steering_cadence(cadence, turn)?;
                false
            }
            StageQueueAction::RecordAttentionVerdict { patch_id, frame_id, fingerprint, verdict } => {
                bridge.record_attention_verdict(patch_id, &frame_id, &fingerprint, verdict, turn)?;
                false
            }
            StageQueueAction::ReviewAudioPreview(command) => {
                review::handle_audio_preview_command(bridge, command, turn)?;
                false
            }
            StageQueueAction::LoadPatchFileDiff { request_id, patch_id, path } => {
                diff::start_load_patch_file_diff(bridge, request_id, patch_id, path, turn)?;
                false
            }
            StageQueueAction::Agent(agent_action) => {
                agents::handle_stage_agent_action(bridge, agent_action, turn)?;
                false
            }
            StageQueueAction::SetProjectRoster(changed) => {
                bridge.record_project_roster(changed, turn)?;
                false
            }
            StageQueueAction::RegisterVerifiedPatch(registration) => {
                bridge.handle_register_verified_patch(*registration, turn)?;
                false
            }
        };
        if started {
            return Ok(());
        }
    }

    Ok(())
}

/// Answers `ListTools` with the live `Tools` revision and starts executing the pending Review action.
pub fn on_tools_listed(
    bridge: &mut QueueBridge,
    answered: &Answered<Sheets>,
    turn: &mut Turn<'_, QueueBridge>,
) -> Result<(), Fault> {
    let ActionState::FetchingTools(pending) = bridge.action_state.clone() else {
        return finish_action(bridge, turn);
    };

    let Answered::Yes(Sheets { revision, .. }) = answered else {
        return finish_action(bridge, turn);
    };

    begin_with_revision(bridge, *revision, pending, turn)
}

/// Captures the pre-preview deployment from `BuildView` before fetching `Tools` revision for Live Preview, or refuses
/// the preview when it does not read: leaving it would then publish something other than what was deployed.
pub fn on_baseline_read(
    bridge: &mut QueueBridge,
    answered: Answered<ViewQueried>,
    turn: &mut Turn<'_, QueueBridge>,
) -> Result<(), Fault> {
    let ActionState::CapturingBaseline { patch_id, pin } = bridge.action_state.clone() else {
        return finish_action(bridge, turn);
    };

    let snapshot = match turn.view_answer::<BuildView>(answered) {
        Ok(snapshot) => snapshot,
        Err(why) => {
            refuse_preview(bridge, patch_id, &why, turn)?;
            return finish_action(bridge, turn);
        }
    };
    let baseline = snapshot.deployed.map_or(PreviewBaseline::Upstream, |deployed| PreviewBaseline::Deployed {
        commit: deployed.commit,
        builds: deployed.builds,
    });
    bridge.preview_state = PreviewState::Active { baseline, pin: PreviewPin::Unpinned };

    fetch_tools_for(bridge, PendingAction::EnterPreview { patch_id, pin }, turn)
}

/// Dispatches a `CallTool` answer for the currently active Review action.
pub fn on_action_tool_answered(
    bridge: &mut QueueBridge,
    answered: Answered<Called>,
    step: ActionStep,
    turn: &mut Turn<'_, QueueBridge>,
) -> Result<(), Fault> {
    match step {
        ActionStep::UnpinPreviousForPreview => after_unpin_previous_for_preview(bridge, turn),
        ActionStep::PublishPreview => after_publish_preview(bridge, answered, turn),
        ActionStep::ListScreensForPreview => after_list_screens_for_preview(bridge, answered, turn),
        ActionStep::PinForPreview => after_pin_for_preview(bridge, answered, turn),
        ActionStep::UnpinForRollback => dispatch_publish_rollback(bridge, turn),
        ActionStep::PublishRollback => after_publish_rollback(bridge, turn),
        ActionStep::UnpinPreviewForMerge => dispatch_merge_into_main(bridge, turn),
        ActionStep::MergeIntoMain => after_merge_into_main(bridge, answered, turn),
        ActionStep::PlanMergeRebuild => after_plan_merge_rebuild(bridge, answered, turn),
        ActionStep::RequestMergeRebuild => after_request_merge_rebuild(bridge, answered, turn),
        ActionStep::WaitMergeRebuild => after_wait_merge_rebuild(bridge, answered, turn),
        ActionStep::PublishMerged => after_publish_merged(bridge, answered, turn),
        ActionStep::ListScreensForMerge => after_list_screens_for_merge(bridge, answered, turn),
        ActionStep::PinForMerge => after_pin_for_merge(bridge, answered, turn),
    }
}

fn enter_preview_context(state: &ActionState) -> Option<EnterPreviewContext> {
    let ActionState::Running { revision, action } = state else {
        return None;
    };

    match action {
        ActiveAction::EnterPreview { patch_id, pin, phase } => Some(EnterPreviewContext {
            revision: *revision,
            patch_id: *patch_id,
            pin: pin.clone(),
            phase: phase.clone(),
        }),
        _ => None,
    }
}

fn merge_context(state: &ActionState) -> Option<MergeContext> {
    let ActionState::Running { revision, action } = state else {
        return None;
    };

    match action {
        ActiveAction::Merge { patch_id, stage, crate_dir, branch_tree, branch_build, pin, phase } => {
            Some(MergeContext {
                revision: *revision,
                patch_id: *patch_id,
                stage: *stage,
                crate_dir: crate_dir.clone(),
                branch_tree: *branch_tree,
                branch_build: *branch_build,
                pin: pin.clone(),
                phase: phase.clone(),
            })
        }
        _ => None,
    }
}

fn start_toggle_preview(bridge: &mut QueueBridge, id: u64, turn: &mut Turn<'_, QueueBridge>) -> Result<bool, Fault> {
    let Some(record) = bridge.patches.iter().find(|r| r.patch.id == id) else {
        return Ok(false);
    };

    if record.patch.previewing {
        let pending = PendingAction::ExitPreview { outcome: ExitPreviewOutcome::KeepInQueue };
        fetch_tools_for(bridge, pending, turn)?;
        return Ok(true);
    }

    let pin = record.pin.clone();
    if matches!(bridge.preview_state, PreviewState::Inactive) {
        let Ok(query) = turn.put(to_bare(&BuildQuery::Overview { recent: 0 })?) else {
            refuse_preview(bridge, id, &text!("the engine has no room to ask {}", BuildView::NAME), turn)?;
            return Ok(false);
        };
        bridge.action_state = ActionState::CapturingBaseline { patch_id: id, pin };
        turn.to(path::<Reactors>(())).ask(&QueryView { view: BuildView::NAME, query }, &ViewCheck::Baseline)?;
        return Ok(true);
    }

    fetch_tools_for(bridge, PendingAction::EnterPreview { patch_id: id, pin }, turn)?;
    Ok(true)
}

/// Tells the person why the preview of patch `id` was not entered: `why` what is deployed does not read.
fn refuse_preview(bridge: &QueueBridge, id: u64, why: &Str, turn: &mut Turn<'_, QueueBridge>) -> Result<(), Fault> {
    let patch = bridge.patches.iter().find(|record| record.patch.id == id);
    let source = patch.map_or_else(|| text!("preview of patch {id}"), |record| text!("preview {}", record.patch.title));
    let detail = text!("Not entered, as leaving it could not put back what is deployed now: {why}");
    turn.to(path::<StageBus>(())).send(&StageRuntimeFault { seq: 0, source, detail })?;

    Ok(())
}

fn start_discard_patch(bridge: &mut QueueBridge, id: u64, turn: &mut Turn<'_, QueueBridge>) -> Result<bool, Fault> {
    if bridge.patches.iter().any(|r| r.patch.id == id && r.patch.previewing) {
        let pending = PendingAction::ExitPreview { outcome: ExitPreviewOutcome::DiscardPatch(id) };
        fetch_tools_for(bridge, pending, turn)?;
        return Ok(true);
    }

    let removed_branch = bridge.patches.iter().find(|record| record.patch.id == id).map(|r| r.patch.branch.clone());
    let before = bridge.patches.len();
    bridge.patches.retain(|record| record.patch.id != id);
    if let Some(branch) = removed_branch {
        agents::close_agent_patch(bridge, id, &branch, turn)?;
    }
    if bridge.patches.len() != before {
        bridge.sync_stage_bus(turn)?;
    }

    Ok(false)
}

fn start_merge_patch(bridge: &mut QueueBridge, id: u64, turn: &mut Turn<'_, QueueBridge>) -> Result<bool, Fault> {
    let Some(record) = bridge.patches.iter_mut().find(|r| r.patch.id == id) else {
        return Ok(false);
    };
    record.patch.merge_error = Str::empty();

    let pending = PendingAction::Merge {
        patch_id: id,
        stage: record.patch.stage,
        crate_dir: record.crate_dir.clone(),
        branch_tree: record.tree,
        branch_build: record.build,
        pin: record.pin.clone(),
    };
    fetch_tools_for(bridge, pending, turn)?;

    Ok(true)
}

fn fetch_tools_for(
    bridge: &mut QueueBridge,
    pending: PendingAction,
    turn: &mut Turn<'_, QueueBridge>,
) -> Result<(), Fault> {
    bridge.action_state = ActionState::FetchingTools(pending);
    turn.to(path::<Tools>(())).ask(&ListTools, &ListingTools)?;

    Ok(())
}

fn begin_with_revision(
    bridge: &mut QueueBridge,
    revision: u64,
    pending: PendingAction,
    turn: &mut Turn<'_, QueueBridge>,
) -> Result<(), Fault> {
    match pending {
        PendingAction::EnterPreview { patch_id, pin } => {
            bridge.action_state = ActionState::Running {
                revision,
                action: ActiveAction::EnterPreview { patch_id, pin, phase: EnterPreviewPhase::Publishing },
            };

            if let Some(pin_name) = clear_preview_pin(bridge) {
                return call_tool(bridge, &UnpinScreen { name: pin_name }, ActionStep::UnpinPreviousForPreview, turn);
            }

            dispatch_publish_preview(bridge, patch_id, turn)
        }
        PendingAction::ExitPreview { outcome } => {
            bridge.action_state = ActionState::Running { revision, action: ActiveAction::ExitPreview { outcome } };

            if let Some(pin_name) = clear_preview_pin(bridge) {
                return call_tool(bridge, &UnpinScreen { name: pin_name }, ActionStep::UnpinForRollback, turn);
            }

            dispatch_publish_rollback(bridge, turn)
        }
        PendingAction::Merge { patch_id, stage, crate_dir, branch_tree, branch_build, pin } => {
            let keep_preview_pin = match (&bridge.preview_state, &pin) {
                (PreviewState::Active { pin: PreviewPin::Pinned(active), .. }, Some(merge_pin)) => {
                    active == &merge_pin.name
                }
                _ => false,
            };

            bridge.action_state = ActionState::Running {
                revision,
                action: ActiveAction::Merge {
                    patch_id,
                    stage,
                    crate_dir,
                    branch_tree,
                    branch_build,
                    pin,
                    phase: MergePhase::Merging,
                },
            };

            if !keep_preview_pin {
                if let Some(pin_name) = clear_preview_pin(bridge) {
                    return call_tool(bridge, &UnpinScreen { name: pin_name }, ActionStep::UnpinPreviewForMerge, turn);
                }
            }

            dispatch_merge_into_main(bridge, turn)
        }
    }
}

fn clear_preview_pin(bridge: &mut QueueBridge) -> Option<PinName> {
    let PreviewState::Active { pin, .. } = &mut bridge.preview_state else {
        return None;
    };

    let PreviewPin::Pinned(name) = pin else {
        return None;
    };

    let removed = name.clone();
    *pin = PreviewPin::Unpinned;

    Some(removed)
}

fn after_unpin_previous_for_preview(bridge: &mut QueueBridge, turn: &mut Turn<'_, QueueBridge>) -> Result<(), Fault> {
    let Some(ctx) = enter_preview_context(&bridge.action_state) else {
        return finish_action(bridge, turn);
    };

    dispatch_publish_preview(bridge, ctx.patch_id, turn)
}

fn dispatch_publish_preview(
    bridge: &mut QueueBridge,
    patch_id: u64,
    turn: &mut Turn<'_, QueueBridge>,
) -> Result<(), Fault> {
    let Some(record) = bridge.patches.iter().find(|r| r.patch.id == patch_id) else {
        return finish_action(bridge, turn);
    };

    let req = PublishBuild { target: DeployTarget::Commit(record.commit), builds: vec![record.build], promote: false };
    call_tool(bridge, &req, ActionStep::PublishPreview, turn)
}

fn after_publish_preview(
    bridge: &mut QueueBridge,
    answered: Answered<Called>,
    turn: &mut Turn<'_, QueueBridge>,
) -> Result<(), Fault> {
    let Some(published) = decode_tool_output::<BuildPublished>(answered, turn) else {
        if !bridge.patches.iter().any(|r| r.patch.previewing) {
            bridge.preview_state = PreviewState::Inactive;
        }
        bridge.sync_stage_bus(turn)?;
        return finish_action(bridge, turn);
    };

    let Some(ctx) = enter_preview_context(&bridge.action_state) else {
        return finish_action(bridge, turn);
    };

    if let Some(pin_spec) = ctx.pin {
        if resolve_pin_kind(&pin_spec, &published.kinds).is_some() {
            bridge.action_state = ActionState::Running {
                revision: ctx.revision,
                action: ActiveAction::EnterPreview {
                    patch_id: ctx.patch_id,
                    pin: Some(pin_spec),
                    phase: EnterPreviewPhase::CheckingPin { published_kinds: published.kinds },
                },
            };
            return call_tool(bridge, &ListScreens, ActionStep::ListScreensForPreview, turn);
        }
    }

    mark_previewing(bridge, ctx.patch_id, turn)
}

fn after_list_screens_for_preview(
    bridge: &mut QueueBridge,
    answered: Answered<Called>,
    turn: &mut Turn<'_, QueueBridge>,
) -> Result<(), Fault> {
    let Some(ctx) = enter_preview_context(&bridge.action_state) else {
        return finish_action(bridge, turn);
    };

    let (Some(pin_spec), EnterPreviewPhase::CheckingPin { published_kinds }) = (ctx.pin, ctx.phase) else {
        return finish_action(bridge, turn);
    };

    let Some(kind) = resolve_pin_kind(&pin_spec, &published_kinds) else {
        return mark_previewing(bridge, ctx.patch_id, turn);
    };

    let existing_screen = decode_tool_output::<ScreenList>(answered, turn)
        .and_then(|list| list.screens.into_iter().find(|s| s.name == pin_spec.name && s.kind == kind));
    if let Some(screen) = existing_screen {
        if screen.layer == PinLayer::Board {
            if let Some(project) =
                bridge.patches.iter().find(|r| r.patch.id == ctx.patch_id).and_then(|r| r.patch.stage.project())
            {
                let _ = turn.to(path::<StageBus>(())).send(&BindStageActor { actor: screen.actor, stage: project });
            }
        }
        return mark_previewing(bridge, ctx.patch_id, turn);
    }

    let layer = resolve_stage_pin_layer(&pin_spec.name, pin_spec.layer);
    let req = PinScreen { name: pin_spec.name.clone(), kind, layer, at: pin_spec.at };
    bridge.action_state = ActionState::Running {
        revision: ctx.revision,
        action: ActiveAction::EnterPreview {
            patch_id: ctx.patch_id,
            pin: Some(pin_spec),
            phase: EnterPreviewPhase::Pinning,
        },
    };

    call_tool(bridge, &req, ActionStep::PinForPreview, turn)
}

fn after_pin_for_preview(
    bridge: &mut QueueBridge,
    answered: Answered<Called>,
    turn: &mut Turn<'_, QueueBridge>,
) -> Result<(), Fault> {
    let Some(ctx) = enter_preview_context(&bridge.action_state) else {
        return finish_action(bridge, turn);
    };

    let succeeded = matches!(answered, Answered::Yes(Called::Output(_)));
    if let Some(pinned) = decode_tool_output::<PinnedScreen>(answered, turn) {
        if pinned.layer == PinLayer::Board {
            if let Some(project) =
                bridge.patches.iter().find(|r| r.patch.id == ctx.patch_id).and_then(|r| r.patch.stage.project())
            {
                let _ = turn.to(path::<StageBus>(())).send(&BindStageActor { actor: pinned.actor, stage: project });
            }
        }
    }
    if succeeded {
        if let (PreviewState::Active { pin: preview_pin, .. }, Some(pin_spec)) = (&mut bridge.preview_state, ctx.pin) {
            *preview_pin = PreviewPin::Pinned(pin_spec.name);
        }
    }

    mark_previewing(bridge, ctx.patch_id, turn)
}

fn mark_previewing(bridge: &mut QueueBridge, patch_id: u64, turn: &mut Turn<'_, QueueBridge>) -> Result<(), Fault> {
    for record in &mut bridge.patches {
        record.patch.previewing = record.patch.id == patch_id;
    }

    bridge.sync_stage_bus(turn)?;
    finish_action(bridge, turn)
}

fn dispatch_publish_rollback(bridge: &mut QueueBridge, turn: &mut Turn<'_, QueueBridge>) -> Result<(), Fault> {
    let req = match &bridge.preview_state {
        // No preview was entered, so what is deployed stays.
        PreviewState::Inactive => return after_publish_rollback(bridge, turn),
        PreviewState::Active { baseline: PreviewBaseline::Deployed { commit, builds }, .. } => {
            PublishBuild { target: DeployTarget::Commit(*commit), builds: builds.clone(), promote: false }
        }
        PreviewState::Active { baseline: PreviewBaseline::Upstream, .. } => PublishBuild {
            target: DeployTarget::Head(Str::copy_str(UPSTREAM_SOURCE.symbol().as_str())),
            builds: Vec::new(),
            promote: false,
        },
    };

    call_tool(bridge, &req, ActionStep::PublishRollback, turn)
}

fn after_publish_rollback(bridge: &mut QueueBridge, turn: &mut Turn<'_, QueueBridge>) -> Result<(), Fault> {
    let outcome = match bridge.action_state {
        ActionState::Running { action: ActiveAction::ExitPreview { outcome }, .. } => outcome,
        _ => ExitPreviewOutcome::KeepInQueue,
    };

    bridge.preview_state = PreviewState::Inactive;
    for record in &mut bridge.patches {
        record.patch.previewing = false;
    }

    if let ExitPreviewOutcome::DiscardPatch(id) = outcome {
        let removed_branch = bridge.patches.iter().find(|record| record.patch.id == id).map(|r| r.patch.branch.clone());
        bridge.patches.retain(|record| record.patch.id != id);
        if let Some(branch) = removed_branch {
            agents::close_agent_patch(bridge, id, &branch, turn)?;
        }
    }

    bridge.sync_stage_bus(turn)?;
    finish_action(bridge, turn)
}

fn dispatch_merge_into_main(bridge: &mut QueueBridge, turn: &mut Turn<'_, QueueBridge>) -> Result<(), Fault> {
    let Some(ctx) = merge_context(&bridge.action_state) else {
        return finish_action(bridge, turn);
    };

    let found = bridge.patches.iter().find(|r| r.patch.id == ctx.patch_id).map(|r| r.patch.branch.clone());
    let Some(branch) = found else {
        return finish_action(bridge, turn);
    };

    let req = MergeBranch {
        from: branch.to_ref_name(),
        into: Str::copy_str(MAIN_SOURCE.symbol().as_str()),
        owned_branch: None,
        resolutions: Vec::new(),
        conflict_policy: MergeConflictPolicy::Refuse,
    };
    call_tool(bridge, &req, ActionStep::MergeIntoMain, turn)
}

fn after_merge_into_main(
    bridge: &mut QueueBridge,
    answered: Answered<Called>,
    turn: &mut Turn<'_, QueueBridge>,
) -> Result<(), Fault> {
    let Some(ctx) = merge_context(&bridge.action_state) else {
        return finish_action(bridge, turn);
    };

    let reason = tool_refusal_reason(&answered);
    let Some(merged) = decode_tool_output::<BranchMerged>(answered, turn) else {
        if let Some(record) = bridge.patches.iter_mut().find(|r| r.patch.id == ctx.patch_id) {
            record.patch.merge_status = MergeStatus::Overlaps;
            record.patch.merge_error = reason;
        }
        bridge.sync_stage_bus(turn)?;
        return finish_action(bridge, turn);
    };

    let merged_commit = merged.into.commit;
    let merged_tree = merged.into.tree;
    let branch_tree = ctx.branch_tree;
    let branch_build = ctx.branch_build;
    let crate_dir = ctx.crate_dir.clone();

    if merged_tree == branch_tree {
        bridge.action_state = ctx.into_running_state(MergePhase::Publishing { merged_commit });
        let req =
            PublishBuild { target: DeployTarget::Commit(merged_commit), builds: vec![branch_build], promote: false };
        return call_tool(bridge, &req, ActionStep::PublishMerged, turn);
    }

    bridge.action_state = ctx.into_running_state(MergePhase::PlanningRebuild { merged_commit, merged_tree });
    call_tool(
        bridge,
        &PlanCrateGraph { tree: merged_tree, crate_dir, mode: PlanMode::Guest },
        ActionStep::PlanMergeRebuild,
        turn,
    )
}

fn after_plan_merge_rebuild(
    bridge: &mut QueueBridge,
    answered: Answered<Called>,
    turn: &mut Turn<'_, QueueBridge>,
) -> Result<(), Fault> {
    let Some(ctx) = merge_context(&bridge.action_state) else {
        return finish_action(bridge, turn);
    };

    let MergePhase::PlanningRebuild { merged_commit, merged_tree } = ctx.phase else {
        return finish_action(bridge, turn);
    };

    let reason = tool_refusal_reason(&answered);
    let Some(graph) = decode_tool_output::<BuildGraph>(answered, turn) else {
        return fail_merge_patch(bridge, ctx.patch_id, reason, turn);
    };

    bridge.action_state = ctx.into_running_state(MergePhase::RequestingRebuild { merged_commit });
    call_tool(bridge, &RequestBuild { tree: merged_tree, graph }, ActionStep::RequestMergeRebuild, turn)
}

fn after_request_merge_rebuild(
    bridge: &mut QueueBridge,
    answered: Answered<Called>,
    turn: &mut Turn<'_, QueueBridge>,
) -> Result<(), Fault> {
    let Some(ctx) = merge_context(&bridge.action_state) else {
        return finish_action(bridge, turn);
    };

    let MergePhase::RequestingRebuild { merged_commit } = ctx.phase else {
        return finish_action(bridge, turn);
    };

    let reason = tool_refusal_reason(&answered);
    let Some(queued) = decode_tool_output::<BuildQueued>(answered, turn) else {
        return fail_merge_patch(bridge, ctx.patch_id, reason, turn);
    };

    bridge.action_state = ctx.into_running_state(MergePhase::WaitingRebuild { merged_commit, build: queued.build });
    let req = WaitForBuild { build: queued.build, timeout_millis: Some(MERGE_REBUILD_TIMEOUT_MILLIS) };
    call_tool(bridge, &req, ActionStep::WaitMergeRebuild, turn)
}

fn after_wait_merge_rebuild(
    bridge: &mut QueueBridge,
    answered: Answered<Called>,
    turn: &mut Turn<'_, QueueBridge>,
) -> Result<(), Fault> {
    let Some(ctx) = merge_context(&bridge.action_state) else {
        return finish_action(bridge, turn);
    };

    let MergePhase::WaitingRebuild { merged_commit, build } = ctx.phase else {
        return finish_action(bridge, turn);
    };

    let completed = decode_tool_output::<BuildSnapshot>(answered, turn)
        .and_then(|snap| snap.ended.into_iter().find(|entry| entry.build == build))
        .is_some_and(|entry| matches!(entry.record.status, BuildStatus::Completed { .. }));
    if !completed {
        return fail_merge_patch(bridge, ctx.patch_id, Str::from_static("Merge rebuild did not complete"), turn);
    }

    bridge.action_state = ctx.into_running_state(MergePhase::Publishing { merged_commit });
    let req = PublishBuild { target: DeployTarget::Commit(merged_commit), builds: vec![build], promote: false };
    call_tool(bridge, &req, ActionStep::PublishMerged, turn)
}

fn after_publish_merged(
    bridge: &mut QueueBridge,
    answered: Answered<Called>,
    turn: &mut Turn<'_, QueueBridge>,
) -> Result<(), Fault> {
    let reason = tool_refusal_reason(&answered);
    let Some(published) = decode_tool_output::<BuildPublished>(answered, turn) else {
        let patch_id = merge_context(&bridge.action_state).map(|ctx| ctx.patch_id);
        if let Some(patch_id) = patch_id {
            return fail_merge_patch(bridge, patch_id, reason, turn);
        }
        bridge.sync_stage_bus(turn)?;
        return finish_action(bridge, turn);
    };

    let Some(ctx) = merge_context(&bridge.action_state) else {
        return finish_action(bridge, turn);
    };

    let MergePhase::Publishing { merged_commit } = ctx.phase else {
        return finish_action(bridge, turn);
    };

    if let Some(pin_spec) = &ctx.pin {
        if resolve_pin_kind(pin_spec, &published.kinds).is_some() {
            let phase = MergePhase::CheckingPin {
                merged_commit,
                published_kinds: published.kinds,
                published_modules: published.modules,
            };
            bridge.action_state = ctx.into_running_state(phase);
            return call_tool(bridge, &ListScreens, ActionStep::ListScreensForMerge, turn);
        }
    }

    complete_merged_patch(bridge, ctx.patch_id, merged_commit, turn)
}

fn after_list_screens_for_merge(
    bridge: &mut QueueBridge,
    answered: Answered<Called>,
    turn: &mut Turn<'_, QueueBridge>,
) -> Result<(), Fault> {
    let Some(ctx) = merge_context(&bridge.action_state) else {
        return finish_action(bridge, turn);
    };

    let Some(pin_spec) = ctx.pin.clone() else {
        return finish_action(bridge, turn);
    };

    let MergePhase::CheckingPin { merged_commit, published_kinds, published_modules } = ctx.phase.clone() else {
        return finish_action(bridge, turn);
    };

    let Some(kind) = resolve_pin_kind(&pin_spec, &published_kinds) else {
        return complete_merged_patch(bridge, ctx.patch_id, merged_commit, turn);
    };

    let layer = resolve_stage_pin_layer(&pin_spec.name, pin_spec.layer);
    let stage = ctx.stage.project().unwrap_or_else(|| {
        bridge
            .stage_pins
            .values()
            .find(|existing| {
                existing.stage.pin_label().as_str() == pin_spec.name.key().as_str() || existing.kind == kind
            })
            .map_or_else(|| bridge.next_unused_project_id(), |existing| existing.stage)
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
        record_stage_pinned(bridge, persisted, turn)?;
        return complete_merged_patch(bridge, ctx.patch_id, merged_commit, turn);
    }

    let req = PinScreen { name: pin_spec.name, kind, layer, at: pin_spec.at };
    bridge.action_state = ctx.into_running_state(MergePhase::Pinning { merged_commit, stage_pin: persisted });
    call_tool(bridge, &req, ActionStep::PinForMerge, turn)
}

fn after_pin_for_merge(
    bridge: &mut QueueBridge,
    answered: Answered<Called>,
    turn: &mut Turn<'_, QueueBridge>,
) -> Result<(), Fault> {
    let Some(ctx) = merge_context(&bridge.action_state) else {
        return finish_action(bridge, turn);
    };

    let MergePhase::Pinning { merged_commit, stage_pin } = ctx.phase.clone() else {
        return finish_action(bridge, turn);
    };

    let reason = tool_refusal_reason(&answered);
    let Some(pinned) = decode_tool_output::<PinnedScreen>(answered, turn) else {
        let pin_label = stage_pin.stage.pin_label();
        let detail = aethereal_data::text!(
            "Failed to pin merged stage `{}` ({}): {reason}",
            pin_label.as_str(),
            stage_pin.kind.as_str(),
        );
        let _ = turn.to(path::<StageBus>(())).send(&StageRuntimeFault {
            seq: 0,
            source: aethereal_data::text!("merge {}", pin_label.as_str()),
            detail: detail.clone(),
        });
        return fail_merge_patch(bridge, ctx.patch_id, detail, turn);
    };
    if pinned.layer == PinLayer::Board {
        let _ = turn.to(path::<StageBus>(())).send(&BindStageActor { actor: pinned.actor, stage: stage_pin.stage });
    }

    record_stage_pinned(bridge, stage_pin, turn)?;
    complete_merged_patch(bridge, ctx.patch_id, merged_commit, turn)
}

fn record_stage_pinned(
    bridge: &mut QueueBridge,
    pinned: StagePinned,
    turn: &mut Turn<'_, QueueBridge>,
) -> Result<(), Fault> {
    bridge.pending_events.push_back(PendingJournalEvent::StagePinned(pinned));
    bridge.pump_journal_append(turn)
}

const fn to_stage_pin_layer(layer: PinLayer) -> StagePinLayer {
    match layer {
        PinLayer::Back => StagePinLayer::Back,
        PinLayer::Board => StagePinLayer::Board,
        PinLayer::Top => StagePinLayer::Top,
    }
}

fn complete_merged_patch(
    bridge: &mut QueueBridge,
    patch_id: u64,
    merged_commit: Ref<Commit>,
    turn: &mut Turn<'_, QueueBridge>,
) -> Result<(), Fault> {
    bridge.preview_state = PreviewState::Inactive;
    let merged_branch =
        bridge.patches.iter().find(|record| record.patch.id == patch_id).map(|r| r.patch.branch.clone());
    bridge.sabi.promote_patch_baseline(patch_id);
    bridge.patches.retain(|record| record.patch.id != patch_id);
    if let Some(branch) = merged_branch {
        agents::close_agent_patch(bridge, patch_id, &branch, turn)?;
    }
    for record in &mut bridge.patches {
        record.patch.previewing = false;
    }

    let _ = bridge.recheck_patches_against_main(merged_commit);
    bridge.sync_stage_bus(turn)?;

    finish_action(bridge, turn)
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

fn tool_refusal_reason(answered: &Answered<Called>) -> Str {
    match answered {
        Answered::Yes(Called::Refused(reason)) if !reason.is_empty() => reason.clone(),
        Answered::Yes(Called::Refused(_)) => Str::from_static("Tool refused merge step"),
        Answered::No(why) => aethereal_data::text!("Merge step failed: {why:?}"),
        Answered::Yes(Called::Output(_) | Called::Image { .. }) => {
            Str::from_static("Could not decode merge tool response")
        }
    }
}

fn fail_merge_patch(
    bridge: &mut QueueBridge,
    patch_id: u64,
    reason: Str,
    turn: &mut Turn<'_, QueueBridge>,
) -> Result<(), Fault> {
    if let Some(record) = bridge.patches.iter_mut().find(|r| r.patch.id == patch_id) {
        record.patch.merge_error = reason;
    }
    bridge.sync_stage_bus(turn)?;
    finish_action(bridge, turn)
}

fn finish_action(bridge: &mut QueueBridge, turn: &mut Turn<'_, QueueBridge>) -> Result<(), Fault> {
    bridge.action_state = ActionState::Idle;
    pump_next_action(bridge, turn)
}

fn call_tool<T: ToolSpec<Input = T> + Plain>(
    bridge: &mut QueueBridge,
    input: &T,
    step: ActionStep,
    turn: &mut Turn<'_, QueueBridge>,
) -> Result<(), Fault> {
    let ActionState::Running { revision, .. } = bridge.action_state else {
        return finish_action(bridge, turn);
    };

    let Ok(blob) = turn.put(to_bytes(input)?) else {
        return finish_action(bridge, turn);
    };

    let request = CallTool { tool: Str::from_static(T::NAME), revision, input: blob, caller: Caller::Owner };
    turn.to(path::<Tools>(())).ask(&request, &step)?;

    Ok(())
}

/// Decodes a `Called::Output` tool response into `T`, returning `None` on refusal or decode error.
fn decode_tool_output<T: Plain>(answered: Answered<Called>, turn: &mut Turn<'_, QueueBridge>) -> Option<T> {
    let Answered::Yes(Called::Output(blob)) = answered else {
        return None;
    };

    let bytes = turn.read(&blob);
    from_bytes::<T>(bytes, &mut Budget::new(INPUT_BYTES)).ok()
}

/// Resolves the actor kind to pin: `pin.kind` when supplied, or the sole kind exported by the published module.
fn resolve_pin_kind(pin: &DeployPin, kinds: &[KindName]) -> Option<KindName> {
    if let Some(kind) = &pin.kind {
        return Some(kind.clone());
    }

    if let [only] = kinds {
        return Some(only.clone());
    }

    None
}
