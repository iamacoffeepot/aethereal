//! Asynchronous host Review action state machine for [`QueueBridge`]: Live Preview deploy + rollback,
//! deterministic `Merge` (`merge_branch` + `publish_build`, rebuilding cleanly on 3-way merge commits), and `Discard`
//! with automatic Live Preview rollback.

use super::{INPUT_BYTES, QueueBridge, ViewCheck};
use aethereal_actor::{Answered, Fault, Turn, path};
use aethereal_bloomery_build::{BuildGraph, BuildStatus};
use aethereal_bloomery_journal::{Ref, Seq};
use aethereal_bloomery_programs::{
    BranchMerged, BuildPublished, BuildQueued, DeployPin, DeployTarget, MergeBranch, PlanCrateGraph, PublishBuild,
    RequestBuild, WaitForBuild,
};
use aethereal_bloomery_reactor::{QueryView, Reactors, View, ViewQueried, to_bare};
use aethereal_bloomery_stage::{MergeStatus, StageQueueAction};
use aethereal_bloomery_tree::{Commit, Tree};
use aethereal_bloomery_views::{BuildQuery, BuildSnapshot, BuildView, MAIN_SOURCE, UPSTREAM_SOURCE};
use aethereal_data::{Budget, KindName, Plain, Str, from_bytes, to_bytes};
use aethereal_tools::{CallTool, Called, Caller, ListTools, Sheets, ToolSpec, Tools};
use aethereal_ui::{ListScreens, PinName, PinScreen, ScreenList, UnpinScreen};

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
pub(super) enum PreviewBaseline {
    /// No custom deployment was active; rollback restores `engine/upstream` with no builds.
    Upstream,
    /// A custom commit + build set was active; rollback republishes it.
    Deployed { commit: Ref<Commit>, builds: Vec<Seq> },
}

/// Whether Live Preview pinned a new screen that must be unpinned on switch or rollback.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.queue_bridge.preview_pin")]
pub(super) enum PreviewPin {
    Unpinned,
    Pinned(PinName),
}

/// Live Preview lifecycle tracked by [`QueueBridge`].
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.queue_bridge.preview_state")]
pub(super) enum PreviewState {
    Inactive,
    Active { baseline: PreviewBaseline, pin: PreviewPin },
}

/// Whether exiting Live Preview leaves the patch queued or discards it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.queue_bridge.exit_preview_outcome")]
pub(super) enum ExitPreviewOutcome {
    KeepInQueue,
    DiscardPatch(u64),
}

/// Sub-phase of entering Live Preview.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.queue_bridge.enter_preview_phase")]
pub(super) enum EnterPreviewPhase {
    Publishing,
    CheckingPin { published_kinds: Vec<KindName> },
    Pinning,
}

/// Sub-phase of deterministic Merge.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.queue_bridge.merge_phase")]
pub(super) enum MergePhase {
    Merging,
    PlanningRebuild { merged_commit: Ref<Commit>, merged_tree: Ref<Tree> },
    RequestingRebuild { merged_commit: Ref<Commit> },
    WaitingRebuild { merged_commit: Ref<Commit>, build: Seq },
    Publishing { merged_commit: Ref<Commit> },
    CheckingPin { merged_commit: Ref<Commit>, published_kinds: Vec<KindName> },
    Pinning { merged_commit: Ref<Commit> },
}

/// Review action waiting for `ListTools` to supply the current `Tools` revision.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.queue_bridge.pending_action")]
pub(super) enum PendingAction {
    EnterPreview { patch_id: u64, pin: Option<DeployPin> },
    ExitPreview { outcome: ExitPreviewOutcome },
    Merge { patch_id: u64, crate_dir: Str, branch_tree: Ref<Tree>, branch_build: Seq, pin: Option<DeployPin> },
}

/// In-flight Review action executing against `Tools` at a known revision.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.queue_bridge.active_action")]
pub(super) enum ActiveAction {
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
pub(super) enum ActionState {
    Idle,
    CapturingBaseline { patch_id: u64, pin: Option<DeployPin> },
    FetchingTools(PendingAction),
    Running { revision: u64, action: ActiveAction },
}

impl QueueBridge {
    /// Enqueues one [`StageQueueAction`] from `StageBus` and starts it if no action is currently in flight.
    pub(super) fn handle_queue_action(
        &mut self,
        action: StageQueueAction,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        if let StageQueueAction::CancelWorker(id) = action {
            self.cancel_worker(id, turn)?;
            return Ok(());
        }
        self.pending_actions.push_back(action);
        self.pump_next_action(turn)
    }

    /// Starts the next queued Review action once no action is currently active.
    pub(super) fn pump_next_action(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if !matches!(self.action_state, ActionState::Idle) {
            return Ok(());
        }
        while let Some(action) = self.pending_actions.pop_front() {
            let started = match action {
                StageQueueAction::CancelWorker(id) => {
                    self.cancel_worker(id, turn)?;
                    false
                }
                StageQueueAction::TogglePreviewPatch(id) => self.start_toggle_preview(id, turn)?,
                StageQueueAction::DiscardPatch(id) => self.start_discard_patch(id, turn)?,
                StageQueueAction::CompletePatch(id) => self.start_merge_patch(id, turn)?,
            };
            if started {
                return Ok(());
            }
        }
        Ok(())
    }

    /// Answers `ListTools` with the live `Tools` revision and starts executing the pending Review action.
    pub(super) fn on_tools_listed(
        &mut self,
        answered: &Answered<Sheets>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let ActionState::FetchingTools(pending) = self.action_state.clone() else {
            return self.finish_action(turn);
        };
        let Answered::Yes(Sheets { revision, .. }) = answered else {
            return self.finish_action(turn);
        };
        self.begin_with_revision(*revision, pending, turn)
    }

    /// Captures the pre-preview deployment from `BuildView` before fetching `Tools` revision for Live Preview.
    pub(super) fn on_baseline_read(
        &mut self,
        answered: Answered<ViewQueried>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let ActionState::CapturingBaseline { patch_id, pin } = self.action_state.clone() else {
            return self.finish_action(turn);
        };
        let baseline = decode_preview_baseline(answered, turn);
        self.preview_state = PreviewState::Active { baseline, pin: PreviewPin::Unpinned };
        self.fetch_tools_for(PendingAction::EnterPreview { patch_id, pin }, turn)
    }

    /// Dispatches a `CallTool` answer for the currently active Review action.
    pub(super) fn on_action_tool_answered(
        &mut self,
        answered: Answered<Called>,
        step: ActionStep,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        match step {
            ActionStep::UnpinPreviousForPreview => self.after_unpin_previous_for_preview(turn),
            ActionStep::PublishPreview => self.after_publish_preview(answered, turn),
            ActionStep::ListScreensForPreview => self.after_list_screens_for_preview(answered, turn),
            ActionStep::PinForPreview => self.after_pin_for_preview(&answered, turn),
            ActionStep::UnpinForRollback => self.dispatch_publish_rollback(turn),
            ActionStep::PublishRollback => self.after_publish_rollback(turn),
            ActionStep::UnpinPreviewForMerge => self.dispatch_merge_into_main(turn),
            ActionStep::MergeIntoMain => self.after_merge_into_main(answered, turn),
            ActionStep::PlanMergeRebuild => self.after_plan_merge_rebuild(answered, turn),
            ActionStep::RequestMergeRebuild => self.after_request_merge_rebuild(answered, turn),
            ActionStep::WaitMergeRebuild => self.after_wait_merge_rebuild(answered, turn),
            ActionStep::PublishMerged => self.after_publish_merged(answered, turn),
            ActionStep::ListScreensForMerge => self.after_list_screens_for_merge(answered, turn),
            ActionStep::PinForMerge => self.after_pin_for_merge(turn),
        }
    }

    fn cancel_worker(&mut self, id: u64, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let before = self.workers.len();
        self.workers.retain(|record| record.id != id);
        if self.workers.len() != before {
            self.sync_stage_bus(turn)?;
        }
        Ok(())
    }

    fn start_toggle_preview(&mut self, id: u64, turn: &mut Turn<'_, Self>) -> Result<bool, Fault> {
        let Some(record) = self.patches.iter().find(|r| r.patch.id == id) else {
            return Ok(false);
        };
        if record.patch.previewing {
            self.fetch_tools_for(PendingAction::ExitPreview { outcome: ExitPreviewOutcome::KeepInQueue }, turn)?;
            return Ok(true);
        }
        let pin = record.pin.clone();
        if matches!(self.preview_state, PreviewState::Inactive) {
            let Ok(query) = turn.put(to_bare(&BuildQuery::Overview { recent: 0 })?) else {
                return Ok(false);
            };
            self.action_state = ActionState::CapturingBaseline { patch_id: id, pin };
            turn.to(path::<Reactors>(())).ask(&QueryView { view: BuildView::NAME, query }, &ViewCheck::Baseline)?;
            return Ok(true);
        }
        self.fetch_tools_for(PendingAction::EnterPreview { patch_id: id, pin }, turn)?;
        Ok(true)
    }

    fn start_discard_patch(&mut self, id: u64, turn: &mut Turn<'_, Self>) -> Result<bool, Fault> {
        let is_previewing = self.patches.iter().any(|r| r.patch.id == id && r.patch.previewing);
        if is_previewing {
            self.fetch_tools_for(PendingAction::ExitPreview { outcome: ExitPreviewOutcome::DiscardPatch(id) }, turn)?;
            return Ok(true);
        }
        let before = self.patches.len();
        self.patches.retain(|record| record.patch.id != id);
        if self.patches.len() != before {
            self.sync_stage_bus(turn)?;
        }
        Ok(false)
    }

    fn start_merge_patch(&mut self, id: u64, turn: &mut Turn<'_, Self>) -> Result<bool, Fault> {
        let Some(record) = self.patches.iter().find(|r| r.patch.id == id) else {
            return Ok(false);
        };
        let pending = PendingAction::Merge {
            patch_id: id,
            crate_dir: record.crate_dir.clone(),
            branch_tree: record.tree,
            branch_build: record.build,
            pin: record.pin.clone(),
        };
        self.fetch_tools_for(pending, turn)?;
        Ok(true)
    }

    fn fetch_tools_for(&mut self, pending: PendingAction, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.action_state = ActionState::FetchingTools(pending);
        turn.to(path::<Tools>(())).ask(&ListTools, &ListingTools)?;
        Ok(())
    }

    fn begin_with_revision(
        &mut self,
        revision: u64,
        pending: PendingAction,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        match pending {
            PendingAction::EnterPreview { patch_id, pin } => {
                self.action_state = ActionState::Running {
                    revision,
                    action: ActiveAction::EnterPreview { patch_id, pin, phase: EnterPreviewPhase::Publishing },
                };
                if let Some(pin_name) = self.clear_preview_pin() {
                    return self.call_tool(&UnpinScreen { name: pin_name }, ActionStep::UnpinPreviousForPreview, turn);
                }
                self.dispatch_publish_preview(patch_id, turn)
            }
            PendingAction::ExitPreview { outcome } => {
                self.action_state = ActionState::Running { revision, action: ActiveAction::ExitPreview { outcome } };
                if let Some(pin_name) = self.clear_preview_pin() {
                    return self.call_tool(&UnpinScreen { name: pin_name }, ActionStep::UnpinForRollback, turn);
                }
                self.dispatch_publish_rollback(turn)
            }
            PendingAction::Merge { patch_id, crate_dir, branch_tree, branch_build, pin } => {
                let keep_preview_pin = match (&self.preview_state, &pin) {
                    (PreviewState::Active { pin: PreviewPin::Pinned(active), .. }, Some(merge_pin)) => {
                        active == &merge_pin.name
                    }
                    _ => false,
                };
                self.action_state = ActionState::Running {
                    revision,
                    action: ActiveAction::Merge {
                        patch_id,
                        crate_dir,
                        branch_tree,
                        branch_build,
                        pin,
                        phase: MergePhase::Merging,
                    },
                };
                if !keep_preview_pin && let Some(pin_name) = self.clear_preview_pin() {
                    return self.call_tool(&UnpinScreen { name: pin_name }, ActionStep::UnpinPreviewForMerge, turn);
                }
                self.dispatch_merge_into_main(turn)
            }
        }
    }

    fn clear_preview_pin(&mut self) -> Option<PinName> {
        let PreviewState::Active { pin, .. } = &mut self.preview_state else {
            return None;
        };
        let PreviewPin::Pinned(name) = pin else {
            return None;
        };
        let removed = name.clone();
        *pin = PreviewPin::Unpinned;
        Some(removed)
    }

    fn after_unpin_previous_for_preview(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let ActionState::Running { action: ActiveAction::EnterPreview { patch_id, .. }, .. } = self.action_state else {
            return self.finish_action(turn);
        };
        self.dispatch_publish_preview(patch_id, turn)
    }

    fn dispatch_publish_preview(&mut self, patch_id: u64, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Some(record) = self.patches.iter().find(|r| r.patch.id == patch_id) else {
            return self.finish_action(turn);
        };
        let req =
            PublishBuild { target: DeployTarget::Commit(record.commit), builds: vec![record.build], promote: false };
        self.call_tool(&req, ActionStep::PublishPreview, turn)
    }

    fn after_publish_preview(&mut self, answered: Answered<Called>, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Some(published) = decode_tool_output::<BuildPublished>(answered, turn) else {
            if !self.patches.iter().any(|r| r.patch.previewing) {
                self.preview_state = PreviewState::Inactive;
            }
            self.sync_stage_bus(turn)?;
            return self.finish_action(turn);
        };
        let ActionState::Running { revision, action: ActiveAction::EnterPreview { patch_id, pin, .. } } =
            self.action_state.clone()
        else {
            return self.finish_action(turn);
        };
        if let Some(pin_spec) = pin
            && resolve_pin_kind(&pin_spec, &published.kinds).is_some()
        {
            self.action_state = ActionState::Running {
                revision,
                action: ActiveAction::EnterPreview {
                    patch_id,
                    pin: Some(pin_spec),
                    phase: EnterPreviewPhase::CheckingPin { published_kinds: published.kinds },
                },
            };
            return self.call_tool(&ListScreens, ActionStep::ListScreensForPreview, turn);
        }
        self.mark_previewing(patch_id, turn)
    }

    fn after_list_screens_for_preview(
        &mut self,
        answered: Answered<Called>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let ActionState::Running {
            revision,
            action:
                ActiveAction::EnterPreview {
                    patch_id,
                    pin: Some(pin_spec),
                    phase: EnterPreviewPhase::CheckingPin { published_kinds },
                },
        } = self.action_state.clone()
        else {
            return self.finish_action(turn);
        };
        let Some(kind) = resolve_pin_kind(&pin_spec, &published_kinds) else {
            return self.mark_previewing(patch_id, turn);
        };
        let already_pinned = decode_tool_output::<ScreenList>(answered, turn)
            .is_some_and(|list| list.screens.iter().any(|s| s.name == pin_spec.name && s.kind == kind));
        if already_pinned {
            return self.mark_previewing(patch_id, turn);
        }
        let req = PinScreen { name: pin_spec.name.clone(), kind, layer: pin_spec.layer, at: pin_spec.at };
        self.action_state = ActionState::Running {
            revision,
            action: ActiveAction::EnterPreview { patch_id, pin: Some(pin_spec), phase: EnterPreviewPhase::Pinning },
        };
        self.call_tool(&req, ActionStep::PinForPreview, turn)
    }

    fn after_pin_for_preview(&mut self, answered: &Answered<Called>, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let ActionState::Running { action: ActiveAction::EnterPreview { patch_id, pin, .. }, .. } =
            self.action_state.clone()
        else {
            return self.finish_action(turn);
        };
        if matches!(answered, Answered::Yes(Called::Output(_)))
            && let (PreviewState::Active { pin: preview_pin, .. }, Some(pin_spec)) = (&mut self.preview_state, pin)
        {
            *preview_pin = PreviewPin::Pinned(pin_spec.name);
        }
        self.mark_previewing(patch_id, turn)
    }

    fn mark_previewing(&mut self, patch_id: u64, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        for record in &mut self.patches {
            record.patch.previewing = record.patch.id == patch_id;
        }
        self.sync_stage_bus(turn)?;
        self.finish_action(turn)
    }

    fn dispatch_publish_rollback(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let req = match &self.preview_state {
            PreviewState::Active { baseline: PreviewBaseline::Deployed { commit, builds }, .. } => {
                PublishBuild { target: DeployTarget::Commit(*commit), builds: builds.clone(), promote: false }
            }
            PreviewState::Inactive | PreviewState::Active { baseline: PreviewBaseline::Upstream, .. } => PublishBuild {
                target: DeployTarget::Head(Str::copy_str(UPSTREAM_SOURCE.symbol().as_str())),
                builds: Vec::new(),
                promote: false,
            },
        };
        self.call_tool(&req, ActionStep::PublishRollback, turn)
    }

    fn after_publish_rollback(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let outcome = match self.action_state {
            ActionState::Running { action: ActiveAction::ExitPreview { outcome }, .. } => outcome,
            _ => ExitPreviewOutcome::KeepInQueue,
        };
        self.preview_state = PreviewState::Inactive;
        for record in &mut self.patches {
            record.patch.previewing = false;
        }
        if let ExitPreviewOutcome::DiscardPatch(id) = outcome {
            self.patches.retain(|record| record.patch.id != id);
        }
        self.sync_stage_bus(turn)?;
        self.finish_action(turn)
    }

    fn dispatch_merge_into_main(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let ActionState::Running { action: ActiveAction::Merge { patch_id, .. }, .. } = self.action_state else {
            return self.finish_action(turn);
        };
        let Some(branch) = self.patches.iter().find(|r| r.patch.id == patch_id).map(|r| r.patch.branch.clone()) else {
            return self.finish_action(turn);
        };
        self.call_tool(
            &MergeBranch { from: branch, into: Str::copy_str(MAIN_SOURCE.symbol().as_str()) },
            ActionStep::MergeIntoMain,
            turn,
        )
    }

    fn after_merge_into_main(&mut self, answered: Answered<Called>, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let ActionState::Running {
            revision,
            action: ActiveAction::Merge { patch_id, crate_dir, branch_tree, branch_build, pin, .. },
        } = self.action_state.clone()
        else {
            return self.finish_action(turn);
        };
        let Some(merged) = decode_tool_output::<BranchMerged>(answered, turn) else {
            if let Some(record) = self.patches.iter_mut().find(|r| r.patch.id == patch_id) {
                record.patch.merge_status = MergeStatus::Overlaps;
            }
            self.sync_stage_bus(turn)?;
            return self.finish_action(turn);
        };
        let merged_commit = merged.into.commit;
        let merged_tree = merged.into.tree;
        if merged_tree == branch_tree {
            self.action_state = ActionState::Running {
                revision,
                action: ActiveAction::Merge {
                    patch_id,
                    crate_dir,
                    branch_tree,
                    branch_build,
                    pin,
                    phase: MergePhase::Publishing { merged_commit },
                },
            };
            return self.call_tool(
                &PublishBuild {
                    target: DeployTarget::Commit(merged_commit),
                    builds: vec![branch_build],
                    promote: false,
                },
                ActionStep::PublishMerged,
                turn,
            );
        }
        self.action_state = ActionState::Running {
            revision,
            action: ActiveAction::Merge {
                patch_id,
                crate_dir: crate_dir.clone(),
                branch_tree,
                branch_build,
                pin,
                phase: MergePhase::PlanningRebuild { merged_commit, merged_tree },
            },
        };
        self.call_tool(&PlanCrateGraph { tree: merged_tree, crate_dir }, ActionStep::PlanMergeRebuild, turn)
    }

    fn after_plan_merge_rebuild(&mut self, answered: Answered<Called>, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let ActionState::Running {
            revision,
            action:
                ActiveAction::Merge {
                    patch_id,
                    crate_dir,
                    branch_tree,
                    branch_build,
                    pin,
                    phase: MergePhase::PlanningRebuild { merged_commit, merged_tree },
                },
        } = self.action_state.clone()
        else {
            return self.finish_action(turn);
        };
        let Some(graph) = decode_tool_output::<BuildGraph>(answered, turn) else {
            return self.finish_action(turn);
        };
        self.action_state = ActionState::Running {
            revision,
            action: ActiveAction::Merge {
                patch_id,
                crate_dir,
                branch_tree,
                branch_build,
                pin,
                phase: MergePhase::RequestingRebuild { merged_commit },
            },
        };
        self.call_tool(&RequestBuild { tree: merged_tree, graph }, ActionStep::RequestMergeRebuild, turn)
    }

    fn after_request_merge_rebuild(
        &mut self,
        answered: Answered<Called>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let ActionState::Running {
            revision,
            action:
                ActiveAction::Merge {
                    patch_id,
                    crate_dir,
                    branch_tree,
                    branch_build,
                    pin,
                    phase: MergePhase::RequestingRebuild { merged_commit },
                },
        } = self.action_state.clone()
        else {
            return self.finish_action(turn);
        };
        let Some(queued) = decode_tool_output::<BuildQueued>(answered, turn) else {
            return self.finish_action(turn);
        };
        self.action_state = ActionState::Running {
            revision,
            action: ActiveAction::Merge {
                patch_id,
                crate_dir,
                branch_tree,
                branch_build,
                pin,
                phase: MergePhase::WaitingRebuild { merged_commit, build: queued.build },
            },
        };
        self.call_tool(
            &WaitForBuild { build: queued.build, timeout_millis: Some(MERGE_REBUILD_TIMEOUT_MILLIS) },
            ActionStep::WaitMergeRebuild,
            turn,
        )
    }

    fn after_wait_merge_rebuild(&mut self, answered: Answered<Called>, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let ActionState::Running {
            revision,
            action:
                ActiveAction::Merge {
                    patch_id,
                    crate_dir,
                    branch_tree,
                    branch_build,
                    pin,
                    phase: MergePhase::WaitingRebuild { merged_commit, build },
                },
        } = self.action_state.clone()
        else {
            return self.finish_action(turn);
        };
        let completed = decode_tool_output::<BuildSnapshot>(answered, turn)
            .and_then(|snap| snap.ended.into_iter().find(|entry| entry.build == build))
            .is_some_and(|entry| matches!(entry.record.status, BuildStatus::Completed { .. }));
        if !completed {
            return self.finish_action(turn);
        }
        self.action_state = ActionState::Running {
            revision,
            action: ActiveAction::Merge {
                patch_id,
                crate_dir,
                branch_tree,
                branch_build,
                pin,
                phase: MergePhase::Publishing { merged_commit },
            },
        };
        self.call_tool(
            &PublishBuild { target: DeployTarget::Commit(merged_commit), builds: vec![build], promote: false },
            ActionStep::PublishMerged,
            turn,
        )
    }

    fn after_publish_merged(&mut self, answered: Answered<Called>, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Some(published) = decode_tool_output::<BuildPublished>(answered, turn) else {
            self.sync_stage_bus(turn)?;
            return self.finish_action(turn);
        };
        let ActionState::Running {
            revision,
            action:
                ActiveAction::Merge {
                    patch_id,
                    crate_dir,
                    branch_tree,
                    branch_build,
                    pin,
                    phase: MergePhase::Publishing { merged_commit },
                },
        } = self.action_state.clone()
        else {
            return self.finish_action(turn);
        };
        if let Some(pin_spec) = pin
            && resolve_pin_kind(&pin_spec, &published.kinds).is_some()
        {
            self.action_state = ActionState::Running {
                revision,
                action: ActiveAction::Merge {
                    patch_id,
                    crate_dir,
                    branch_tree,
                    branch_build,
                    pin: Some(pin_spec),
                    phase: MergePhase::CheckingPin { merged_commit, published_kinds: published.kinds },
                },
            };
            return self.call_tool(&ListScreens, ActionStep::ListScreensForMerge, turn);
        }
        self.complete_merged_patch(patch_id, merged_commit, turn)
    }

    fn after_list_screens_for_merge(
        &mut self,
        answered: Answered<Called>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let ActionState::Running {
            revision,
            action:
                ActiveAction::Merge {
                    patch_id,
                    crate_dir,
                    branch_tree,
                    branch_build,
                    pin: Some(pin_spec),
                    phase: MergePhase::CheckingPin { merged_commit, published_kinds },
                },
        } = self.action_state.clone()
        else {
            return self.finish_action(turn);
        };
        let Some(kind) = resolve_pin_kind(&pin_spec, &published_kinds) else {
            return self.complete_merged_patch(patch_id, merged_commit, turn);
        };
        let already_pinned = decode_tool_output::<ScreenList>(answered, turn)
            .is_some_and(|list| list.screens.iter().any(|s| s.name == pin_spec.name && s.kind == kind));
        if already_pinned {
            return self.complete_merged_patch(patch_id, merged_commit, turn);
        }
        let req = PinScreen { name: pin_spec.name.clone(), kind, layer: pin_spec.layer, at: pin_spec.at };
        self.action_state = ActionState::Running {
            revision,
            action: ActiveAction::Merge {
                patch_id,
                crate_dir,
                branch_tree,
                branch_build,
                pin: Some(pin_spec),
                phase: MergePhase::Pinning { merged_commit },
            },
        };
        self.call_tool(&req, ActionStep::PinForMerge, turn)
    }

    fn after_pin_for_merge(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let ActionState::Running {
            action: ActiveAction::Merge { patch_id, phase: MergePhase::Pinning { merged_commit }, .. },
            ..
        } = self.action_state
        else {
            return self.finish_action(turn);
        };
        self.complete_merged_patch(patch_id, merged_commit, turn)
    }

    fn complete_merged_patch(
        &mut self,
        patch_id: u64,
        merged_commit: Ref<Commit>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        self.preview_state = PreviewState::Inactive;
        self.patches.retain(|record| record.patch.id != patch_id);
        for record in &mut self.patches {
            record.patch.previewing = false;
        }
        let _ = self.recheck_patches_against_main(merged_commit);
        self.sync_stage_bus(turn)?;
        self.finish_action(turn)
    }

    fn finish_action(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.action_state = ActionState::Idle;
        self.pump_next_action(turn)
    }

    fn call_tool<T: ToolSpec<Input = T> + Plain>(
        &mut self,
        input: &T,
        step: ActionStep,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let ActionState::Running { revision, .. } = self.action_state else {
            return self.finish_action(turn);
        };
        let Ok(blob) = turn.put(to_bytes(input)?) else {
            return self.finish_action(turn);
        };
        turn.to(path::<Tools>(()))
            .ask(&CallTool { tool: Str::from_static(T::NAME), revision, input: blob, caller: Caller::Owner }, &step)?;
        Ok(())
    }
}

/// Decodes the current deployment from `BuildView` into a [`PreviewBaseline`].
fn decode_preview_baseline(answered: Answered<ViewQueried>, turn: &mut Turn<'_, QueueBridge>) -> PreviewBaseline {
    let Answered::Yes(ViewQueried::Answer { payload, .. }) = answered else {
        return PreviewBaseline::Upstream;
    };
    let bytes = turn.read(&payload);
    from_bytes::<BuildSnapshot>(bytes, &mut Budget::new(INPUT_BYTES)).ok().and_then(|snap| snap.deployed).map_or(
        PreviewBaseline::Upstream,
        |deployed| PreviewBaseline::Deployed { commit: deployed.commit, builds: deployed.builds },
    )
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
