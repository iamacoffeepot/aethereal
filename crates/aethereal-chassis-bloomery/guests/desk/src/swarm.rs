//! Desk Swarm Topology Map, Right Swarm Inspector, lazy `DraftSwarmTab`, unified Lightbox image loading,
//! and Files `Diff vs. main` branch switcher state and `#[aethereal_ui::events]` handlers (Bloomery ADR-0006 Phase 2B).

use crate::Desk;
use crate::desk_state::{OpenSwarmTarget, ProjectSwarmTabs};
use crate::items::{DrawerTab, StageLens, format_search_file_path};
use crate::live::{DeskArtifactRead, DeskToolCall};
use crate::review::OpenSwarmReview;
use aethereal_actor::{Answered, Fault, Turn, path};
use aethereal_bloomery_desk_ui::styles::{SabiTone, chrome};
use aethereal_bloomery_journal::{Journal, ReadArtifact};
use aethereal_bloomery_stage::{
    BranchDiff, BranchDiffStatus, DiffBranch, DomainReviewCard, HeadRef, ReviewDomain, StageArtifactRequest,
    StageArtifactRequestStatus, StageBusCommand, StageId as WorkspaceStageId, StageSwarmAction, StageSwarmNode,
    StageSwarmNodeKind, StageSwarmStage, StageSwarmStatus, StageSwarmSummary, SwarmRunId, VisualComparison,
    blob_ref_from_digest, blueprint_display_label, project_blueprint_preview, suggestion_category_label,
};
use aethereal_bloomery_swarm::{
    NodeId, NodePhase, StageId, SuggestionCategory, SuggestionResolution, SuggestionStatus, SwarmBlueprint,
    short_digest_hex,
};
use aethereal_data::{Budget, Digest, Str, from_bytes, text};
use aethereal_lattice::controls::{LightboxItem, SegmentItem, SegmentItems};
use aethereal_render::text::Colour;
use aethereal_tools::{CallTool, Called, Caller, ToolSpec as _, Tools};
use aethereal_ui::pixels::Pixels;
use std::collections::BTreeMap;

/// Segment id for the `Foundry` blueprint inside `DraftSwarmTab`.
const DRAFT_BLUEPRINT_FOUNDRY: u32 = 0;

/// Segment id for the `Council` blueprint inside `DraftSwarmTab`.
const DRAFT_BLUEPRINT_COUNCIL: u32 = 1;

/// Segment id for the `Atelier` blueprint inside `DraftSwarmTab`.
const DRAFT_BLUEPRINT_ATELIER: u32 = 2;

/// Segment id for the `Crystallize` blueprint inside `DraftSwarmTab`.
const DRAFT_BLUEPRINT_CRYSTALLIZE: u32 = 3;

/// Advisor Suggestion Table filter index: all open + promoted suggestions.
const ADVISOR_FILTER_ALL: u32 = 0;

/// Advisor Suggestion Table filter index: performance suggestions.
const ADVISOR_FILTER_PERF: u32 = 1;

/// Advisor Suggestion Table filter index: boilerplate consolidation suggestions.
const ADVISOR_FILTER_BOILERPLATE: u32 = 2;

/// Advisor Suggestion Table filter index: simplification suggestions.
const ADVISOR_FILTER_SIMPLIFY: u32 = 3;

/// Advisor Suggestion Table filter index: dismissed suggestions.
const ADVISOR_FILTER_DISMISSED: u32 = 4;

/// High-bit tag identifying a lazy `DraftSwarmTab` key in the Row 2 Swarm Tab Strip.
const SWARM_DRAFT_TAB_TAG: u64 = 1 << 62;

/// High-bit tag distinguishing board-post Lightbox thumbnails from stage-outcome thumbnails.
const SWARM_BOARD_THUMB_TAG: u64 = 1 << 61;

/// High-bit tag distinguishing Topology Map inline node thumbnails from stage/board thumbnails.
const SWARM_NODE_THUMB_TAG: u64 = 1 << 60;

/// Local unlaunched draft swarm tab (zero ACP sessions allocated until the owner clicks **Launch**).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DraftSwarmTab {
    pub id: u64,
    pub stage: WorkspaceStageId,
    pub blueprint: SwarmBlueprint,
    pub title: String,
    pub goal: String,
    pub branch: String,
}

/// Which tab is active in the Swarm workbench for the current project.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum SwarmActiveTab {
    #[default]
    Auto,
    Run(SwarmRunId),
    Draft(u64),
}

/// Which item on the Center Swarm Topology Map is currently focused in the Right Swarm Inspector.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum SwarmSelection {
    #[default]
    Board,
    Stage(StageId),
    Node(NodeId),
}

/// Pending swarm launch waiting for a newly created run id to appear in `StageSwarmSnapshot`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingSwarmLaunch {
    pub stage: WorkspaceStageId,
    pub known_run_ids: Vec<SwarmRunId>,
}

/// Ephemeral Swarm workbench and Files `Diff vs. main` state held inside `DrawerViewCache`.
#[derive(Debug, Default)]
pub struct SwarmWorkbenchState {
    pub active_tab: SwarmActiveTab,
    pub open_tabs: ProjectSwarmTabs,
    pub drafts: Vec<DraftSwarmTab>,
    pub next_draft_id: u64,
    pub selection: SwarmSelection,
    pub advisor_filter: u32,
    pub steering_draft: String,
    pub open_stage_outcomes: Vec<StageId>,
    pub stage_outcomes_initialized: bool,
    pub pending_launch: Option<PendingSwarmLaunch>,
    pub file_diff_vs_main: bool,
    pub file_branch_diff: Option<BranchDiff>,
    pub file_diff_status: Str,
}

/// One tab rendered inside the Row 2 Swarm Tab Strip (`[● Swarm 1] [+]`).
#[derive(Debug, Clone, PartialEq)]
pub struct SwarmTabItem {
    pub key: u64,
    pub title: Str,
    pub active: bool,
    pub dot_colour: Colour,
}

/// One compact blueprint option button inside the `DraftSwarmTab` selector bar.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SwarmSegmentItem {
    pub key: u64,
    pub label: Str,
    pub active: bool,
}

/// One archived swarm entry listed inside the `Archived (N)` popover.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SwarmArchivedItem {
    pub key: u64,
    pub title: Str,
    pub status_label: Str,
}

/// View projection of one node card inside a Stage container on the Center Topology Map.
#[allow(clippy::struct_excessive_bools, reason = "flat declarative UI flags for view! bindings")]
#[derive(Debug, Clone, PartialEq)]
pub struct SwarmNodeCardItem {
    pub key: u64,
    pub title: Str,
    pub kind_label: Str,
    pub kind_tone: SabiTone,
    pub phase_label: Str,
    pub phase_tone: SabiTone,
    pub meta: Str,
    pub has_meta: bool,
    pub activity: Str,
    pub has_activity: bool,
    pub selected: bool,
    pub has_thumb: bool,
    pub thumb_ready: bool,
    pub thumb_pixels: Pixels,
    pub thumb_key: u64,
    pub round_badge: Str,
    pub has_round_badge: bool,
}

/// View projection of one spatial Stage container on the Center Topology Map and Stage Outcome Disclosure.
#[allow(clippy::struct_excessive_bools, reason = "flat declarative UI flags for view! bindings")]
#[derive(Debug, Clone, PartialEq)]
pub struct SwarmStageCardItem {
    pub key: u64,
    pub title: Str,
    pub outcome_header: Str,
    pub status_label: Str,
    pub tone: SabiTone,
    pub selected: bool,
    pub has_branch: bool,
    pub branch: Str,
    pub summary: Str,
    pub has_summary: bool,
    pub open: bool,
    pub has_next_edge: bool,
    pub edge_active: bool,
    pub can_inject_gate: bool,
    pub nodes: Vec<SwarmNodeCardItem>,
    pub has_thumb: bool,
    pub thumb_ready: bool,
    pub thumb_pixels: Pixels,
    pub thumb_key: u64,
    pub has_visual_review: bool,
    pub review_button_label: Str,
}

/// View projection of one chronological Swarm Board post.
#[allow(clippy::struct_excessive_bools, reason = "flat declarative UI flags for view! bindings")]
#[derive(Debug, Clone, PartialEq)]
pub struct SwarmBoardItem {
    pub key: u64,
    pub header: Str,
    pub kind_label: Str,
    pub body: Str,
    pub has_thumb: bool,
    pub thumb_ready: bool,
    pub thumb_pixels: Pixels,
    pub thumb_key: u64,
}

/// View projection of one waiting `TasteFork` checkpoint card.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SwarmForkItem {
    pub key: u64,
    pub prompt: Str,
    pub approve_label: Str,
    pub rework_label: Str,
    pub has_visual_review: bool,
    pub review_button_label: Str,
}

/// View projection of one inbound or outbound federated `ArtifactRequest` row in Desk's Right `Swarm` Tab.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SwarmArtifactRequestItem {
    pub key: u64,
    pub header: Str,
    pub specification: Str,
    pub meta: Str,
    pub has_meta: bool,
    pub status_label: Str,
    pub status_tone: SabiTone,
    pub can_launch: bool,
    pub can_resolve: bool,
}

/// View projection of one Advisor Suggestion Table row inside the focused `Watcher` inspector.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SwarmSuggestionItem {
    pub key: u64,
    pub category_label: Str,
    pub title: Str,
    pub location: Str,
    pub rationale: Str,
    pub status_label: Str,
    pub status_tone: SabiTone,
    pub is_open: bool,
}

/// Simple keyed text line rendered in Oracle specs or Critique checklists.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SwarmTextRowItem {
    pub key: u64,
    pub text: Str,
}

/// One changed file row rendered inside `FilesPane` when `Diff vs. main` is toggled on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileDiffEntryItem {
    pub key: u64,
    pub path: Str,
    pub badge: Str,
    pub tone: SabiTone,
    pub stats_label: Str,
}

#[aethereal_ui::events]
impl Desk {
    /// Focuses the active project's instanced Center Stage `Swarm` tab.
    pub fn select_swarm_lens(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let project = self.active_stage_id();
        let Some(target) = self.open_swarm_target_for_stage(project) else {
            return Ok(());
        };
        self.close_popovers();
        self.drawer_cache.swarm.active_tab = match target {
            OpenSwarmTarget::Draft(id) => SwarmActiveTab::Draft(id),
            OpenSwarmTarget::Run(run_id) => SwarmActiveTab::Run(run_id),
        };
        self.set_active_lens(StageLens::Swarm, turn)?;
        self.request_active_swarm_images(turn);
        self.sync_stage_rect(turn)?;
        self.settle_focus();
        Ok(())
    }

    /// Closes the active project's instanced Center Stage `Swarm` tab without cancelling any running swarm.
    pub fn close_swarm_lens(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let project = self.active_stage_id();
        self.drawer_cache.swarm.open_tabs.close(project);
        if self.active_lens == StageLens::Swarm {
            let next = self.fallback_lens_after_close();
            self.set_active_lens(next, turn)?;
        }
        self.sync_stage_rect(turn)?;
        self.settle_focus();
        Ok(())
    }

    /// Selects the Right Panel `Swarm` inspector tab.
    pub fn select_drawer_swarm(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.drawer_tab = DrawerTab::Swarm;
        self.queue_open = true;
        self.ensure_swarm_tab_selected();
        self.request_active_swarm_images(turn);
        self.settle_focus();
        self.sync_stage_rect(turn)
    }

    /// Switches BOTH the instanced Center Swarm tab and Right Inspector to the clicked swarm.
    pub fn select_swarm_tab(&mut self, turn: &mut Turn<'_, Self>, key: u64) -> Result<(), Fault> {
        let project = self.active_stage_id();
        let target = if (key & SWARM_DRAFT_TAB_TAG) != 0 {
            let draft_id = key & !SWARM_DRAFT_TAB_TAG;
            self.drawer_cache.swarm.active_tab = SwarmActiveTab::Draft(draft_id);
            Some(OpenSwarmTarget::Draft(draft_id))
        } else {
            let index = usize::try_from(key).unwrap_or(usize::MAX);
            let run_id = self.active_project_swarm_runs().get(index).map(|run| run.run_id);
            if let Some(id) = run_id {
                self.drawer_cache.swarm.active_tab = SwarmActiveTab::Run(id);
            }
            run_id.map(OpenSwarmTarget::Run)
        };
        if let Some(open_target) = target {
            self.drawer_cache.swarm.open_tabs.open(project, open_target);
            self.set_active_lens(StageLens::Swarm, turn)?;
            self.sync_stage_rect(turn)?;
        }
        self.drawer_cache.swarm.pending_launch = None;
        self.drawer_cache.swarm.selection = SwarmSelection::Board;
        self.drawer_cache.swarm.stage_outcomes_initialized = false;
        self.request_active_swarm_images(turn);
        self.settle_focus();
        Ok(())
    }

    /// Opens a lazy `DraftSwarmTab` (allocating zero ACP sessions until the user clicks Launch).
    pub fn create_draft_swarm_tab(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let stage = self.active_stage_id();
        let next_id = self.drawer_cache.swarm.next_draft_id.saturating_add(1);
        self.drawer_cache.swarm.next_draft_id = next_id;
        self.drawer_cache.swarm.drafts.push(DraftSwarmTab {
            id: next_id,
            stage,
            blueprint: SwarmBlueprint::Foundry,
            title: String::new(),
            goal: String::new(),
            branch: String::new(),
        });
        self.drawer_cache.swarm.pending_launch = None;
        self.drawer_cache.swarm.active_tab = SwarmActiveTab::Draft(next_id);
        self.drawer_cache.swarm.open_tabs.open(stage, OpenSwarmTarget::Draft(next_id));
        self.drawer_cache.swarm.selection = SwarmSelection::Board;
        if self.drawer_tab != DrawerTab::Swarm {
            self.drawer_tab = DrawerTab::Swarm;
        }
        self.set_active_lens(StageLens::Swarm, turn)?;
        self.sync_stage_rect(turn)?;
        self.settle_focus();
        Ok(())
    }

    /// Discards the active lazy `DraftSwarmTab` without touching `SwarmDirector`.
    pub fn discard_draft_swarm_tab(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let SwarmActiveTab::Draft(draft_id) = self.drawer_cache.swarm.active_tab else {
            return Ok(());
        };
        let project = self.active_stage_id();
        self.drawer_cache.swarm.drafts.retain(|draft| draft.id != draft_id);
        self.drawer_cache.swarm.active_tab = SwarmActiveTab::Auto;
        self.ensure_swarm_tab_selected();
        let replacement = match self.drawer_cache.swarm.active_tab {
            SwarmActiveTab::Run(run_id) => Some(OpenSwarmTarget::Run(run_id)),
            SwarmActiveTab::Draft(id) => Some(OpenSwarmTarget::Draft(id)),
            SwarmActiveTab::Auto => None,
        };
        if let Some(target) = replacement {
            self.drawer_cache.swarm.open_tabs.open(project, target);
        } else {
            self.drawer_cache.swarm.open_tabs.close(project);
            if self.active_lens == StageLens::Swarm {
                let next = self.fallback_lens_after_close();
                self.set_active_lens(next, turn)?;
                self.sync_stage_rect(turn)?;
            }
        }
        Ok(())
    }

    /// Switches the active `DraftSwarmTab`'s starter blueprint (`Foundry | Council | Atelier | Crystallize`).
    pub fn select_draft_blueprint(&mut self, segment: u32) {
        let blueprint = blueprint_for_segment(segment);
        if let Some(draft) = self.active_draft_swarm_mut() {
            draft.blueprint = blueprint;
        }
    }

    /// Switches the active `DraftSwarmTab`'s starter blueprint from a keyed compact segment button.
    pub fn select_draft_blueprint_key(&mut self, key: u64) {
        self.select_draft_blueprint(u32::try_from(key).unwrap_or(DRAFT_BLUEPRINT_FOUNDRY));
    }

    #[allow(clippy::needless_pass_by_value, reason = "aethereal_ui::events passes owned String payload")]
    pub fn typed_draft_title(&mut self, value: String) {
        if let Some(draft) = self.active_draft_swarm_mut() {
            draft.title = value;
        }
    }

    #[allow(clippy::needless_pass_by_value, reason = "aethereal_ui::events passes owned String payload")]
    pub fn typed_draft_goal(&mut self, value: String) {
        if let Some(draft) = self.active_draft_swarm_mut() {
            draft.goal = value;
        }
    }

    #[allow(clippy::needless_pass_by_value, reason = "aethereal_ui::events passes owned String payload")]
    pub fn typed_draft_branch(&mut self, value: String) {
        if let Some(draft) = self.active_draft_swarm_mut() {
            draft.branch = value;
        }
    }

    /// Launches the active lazy `DraftSwarmTab` via `StageBusCommand::Swarm(StageSwarmAction::Launch)`.
    pub fn launch_draft_swarm(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let SwarmActiveTab::Draft(draft_id) = self.drawer_cache.swarm.active_tab else {
            return Ok(());
        };
        let Some(pos) = self.drawer_cache.swarm.drafts.iter().position(|draft| draft.id == draft_id) else {
            return Ok(());
        };
        let draft = self.drawer_cache.swarm.drafts.remove(pos);
        let goal_text = if draft.goal.trim().is_empty() {
            text!("Execute {} workflow", blueprint_display_label(draft.blueprint))
        } else {
            Str::copy_str(draft.goal.trim())
        };
        let title_text = Str::copy_str(draft.title.trim());
        let branch_text = Str::copy_str(draft.branch.trim());
        self.drawer_cache.swarm.active_tab = SwarmActiveTab::Auto;
        self.drawer_cache.swarm.selection = SwarmSelection::Board;
        self.arm_pending_launch(draft.stage);

        let resolved_branch = if !branch_text.is_empty() {
            Some(HeadRef::Branch(branch_text))
        } else if let WorkspaceStageId::Project(project) = draft.stage {
            let project_ref = HeadRef::Project(project);
            let ref_name = project_ref.to_ref_name();
            let exists = self.file_branches.iter().any(|(name, _)| name == &ref_name);
            if exists {
                Some(project_ref)
            } else {
                None
            }
        } else {
            None
        };
        let action = StageSwarmAction::Launch {
            stage: draft.stage,
            blueprint: draft.blueprint,
            title: title_text,
            goal: goal_text,
            branch: resolved_branch,
        };
        self.send_stage_command(&StageBusCommand::Swarm(action), turn)?;
        self.select_newly_launched_swarm_if_waiting();
        self.ensure_swarm_tab_selected();
        Ok(())
    }

    /// Pauses or resumes the active swarm run from the Center Overlay Control Pill.
    pub fn toggle_swarm_pause(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Some(run) = self.active_real_swarm_run() else {
            return Ok(());
        };
        let action = match run.status {
            StageSwarmStatus::Running => StageSwarmAction::Pause { run_id: run.run_id },
            StageSwarmStatus::Paused => StageSwarmAction::Resume { run_id: run.run_id },
            StageSwarmStatus::Completed | StageSwarmStatus::Failed => return Ok(()),
        };
        self.send_stage_command(&StageBusCommand::Swarm(action), turn)
    }

    /// Stops the active swarm run permanently from the Center Overlay Control Pill.
    pub fn stop_active_swarm(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Some(run) = self.active_real_swarm_run() else {
            return Ok(());
        };
        if matches!(run.status, StageSwarmStatus::Completed | StageSwarmStatus::Failed) {
            return Ok(());
        }
        let action = StageSwarmAction::Stop { run_id: run.run_id };
        self.send_stage_command(&StageBusCommand::Swarm(action), turn)
    }

    /// Archives the currently active swarm run into `Archived (N)`.
    pub fn archive_active_swarm_run(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Some(run) = self.active_real_swarm_run() else {
            return Ok(());
        };
        let project = self.active_stage_id();
        let run_id = run.run_id;
        self.drawer_cache.swarm.active_tab = SwarmActiveTab::Auto;
        self.drawer_cache.swarm.open_tabs.close(project);
        self.drawer_cache.swarm.selection = SwarmSelection::Board;
        if self.active_lens == StageLens::Swarm {
            let next = self.fallback_lens_after_close();
            self.set_active_lens(next, turn)?;
            self.sync_stage_rect(turn)?;
        }
        self.send_stage_command(&StageBusCommand::Swarm(StageSwarmAction::ArchiveRun { run_id }), turn)
    }

    /// Restores an archived swarm run from the `Archived (N)` popover back into the active tab strip.
    pub fn unarchive_swarm_run(&mut self, turn: &mut Turn<'_, Self>, key: u64) -> Result<(), Fault> {
        let index = usize::try_from(key).unwrap_or(usize::MAX);
        let archived = self.archived_project_swarm_runs();
        let Some(run) = archived.get(index) else {
            return Ok(());
        };
        let project = self.active_stage_id();
        let run_id = run.run_id;
        self.drawer_cache.swarm.active_tab = SwarmActiveTab::Run(run_id);
        self.drawer_cache.swarm.open_tabs.open(project, OpenSwarmTarget::Run(run_id));
        self.drawer_cache.swarm.selection = SwarmSelection::Board;
        self.set_active_lens(StageLens::Swarm, turn)?;
        self.sync_stage_rect(turn)?;
        self.send_stage_command(&StageBusCommand::Swarm(StageSwarmAction::UnarchiveRun { run_id }), turn)
    }

    /// Selects a Stage container on the Center Topology Map and focuses the Right Swarm Inspector onto it.
    pub fn select_swarm_stage(&mut self, turn: &mut Turn<'_, Self>, stage_key: u64) -> Result<(), Fault> {
        let index = usize::try_from(stage_key).unwrap_or(usize::MAX);
        let stage_id = self.displayed_swarm_summary().and_then(|run| run.stages.get(index).map(|s| s.id.clone()));
        let Some(id) = stage_id else {
            return Ok(());
        };
        self.drawer_cache.swarm.selection = SwarmSelection::Stage(id);
        if self.drawer_tab != DrawerTab::Swarm {
            self.drawer_tab = DrawerTab::Swarm;
            self.queue_open = true;
        }
        self.sync_stage_rect(turn)
    }

    /// Selects a Node card on the Center Topology Map and focuses the Right Swarm Inspector onto it.
    pub fn select_swarm_node(&mut self, turn: &mut Turn<'_, Self>, node_key: u64) -> Result<(), Fault> {
        let index = usize::try_from(node_key).unwrap_or(usize::MAX);
        let node_id = self.displayed_swarm_summary().and_then(|run| run.nodes.get(index).map(|n| n.id.clone()));
        let Some(id) = node_id else {
            return Ok(());
        };
        self.drawer_cache.swarm.selection = SwarmSelection::Node(id);
        if self.drawer_tab != DrawerTab::Swarm {
            self.drawer_tab = DrawerTab::Swarm;
            self.queue_open = true;
        }
        self.sync_stage_rect(turn)
    }

    /// Returns the Right Swarm Inspector from a focused Stage or Node back to the default Board feed.
    pub fn clear_swarm_selection(&mut self) {
        self.drawer_cache.swarm.selection = SwarmSelection::Board;
    }

    /// Injects an `Adversarial Code Reviewer` `ExpertGate` on the edge after `stage_key`.
    pub fn inject_swarm_gate_code(&mut self, turn: &mut Turn<'_, Self>, stage_key: u64) -> Result<(), Fault> {
        self.inject_swarm_gate_with_role(stage_key, "Adversarial Code Reviewer", turn)
    }

    /// Injects a `Portrait Autopsy Panel` `ExpertGate` on the edge after `stage_key`.
    pub fn inject_swarm_gate_portrait(&mut self, turn: &mut Turn<'_, Self>, stage_key: u64) -> Result<(), Fault> {
        self.inject_swarm_gate_with_role(stage_key, "Portrait Autopsy Panel", turn)
    }

    /// Injects a `Pixel-Parity Gate` `ExpertGate` on the edge after `stage_key`.
    pub fn inject_swarm_gate_parity(&mut self, turn: &mut Turn<'_, Self>, stage_key: u64) -> Result<(), Fault> {
        self.inject_swarm_gate_with_role(stage_key, "Pixel-Parity Gate", turn)
    }

    /// Injects a `Creature Silhouette Panel` `ExpertGate` on the edge after `stage_key`.
    pub fn inject_swarm_gate_silhouette(&mut self, turn: &mut Turn<'_, Self>, stage_key: u64) -> Result<(), Fault> {
        self.inject_swarm_gate_with_role(stage_key, "Creature Silhouette Panel", turn)
    }

    /// Toggles one collapsible Stage Outcome `Disclosure` card in the default Board feed.
    pub fn toggle_swarm_stage_outcome(&mut self, stage_key: u64) {
        let index = usize::try_from(stage_key).unwrap_or(usize::MAX);
        let stage_id = self.displayed_swarm_summary().and_then(|run| run.stages.get(index).map(|s| s.id.clone()));
        let Some(id) = stage_id else {
            return;
        };
        self.ensure_stage_outcomes_initialized();
        let open = &mut self.drawer_cache.swarm.open_stage_outcomes;
        if let Some(pos) = open.iter().position(|existing| existing == &id) {
            open.remove(pos);
        } else {
            open.push(id);
        }
    }

    /// Opens a Swarm Topology Map node, Stage Outcome, or Board post thumbnail inside Desk's unified `#1161`
    /// `Lightbox` loaded with the run's multi-round visual sequence (`R1 -> R2 -> R3`) and attached verdict captions.
    pub fn open_swarm_lightbox(&mut self, thumb_key: u64) {
        let Some(run) = self.displayed_swarm_summary() else {
            return;
        };
        let is_board = (thumb_key & SWARM_BOARD_THUMB_TAG) != 0;
        let is_node = (thumb_key & SWARM_NODE_THUMB_TAG) != 0;
        let raw_idx = thumb_key & !(SWARM_BOARD_THUMB_TAG | SWARM_NODE_THUMB_TAG);
        let target_idx = usize::try_from(raw_idx).unwrap_or(usize::MAX);
        let target_digest = if is_board {
            run.board.get(target_idx).and_then(aethereal_bloomery_stage::StageSwarmBoardPost::primary_image_digest)
        } else if is_node {
            run.nodes.get(target_idx).and_then(|node| {
                node.visual_rounds.last().map(|r| r.digest).or_else(|| node.artifact_digests.last().copied())
            })
        } else {
            run.stages.get(target_idx).and_then(|stage| stage.artifact_digests.last().copied())
        };
        let Some(clicked_digest) = target_digest else {
            return;
        };

        let mut items = Vec::new();
        let mut seen_digests = Vec::new();
        let mut start_index = None;

        for round in &run.visual_rounds {
            if let Some(pixels) = self.drawer_cache.domain_review.images.get(&round.digest).cloned() {
                if round.digest == clicked_digest && start_index.is_none() {
                    start_index = Some(items.len());
                }
                seen_digests.push(round.digest);
                items.push(LightboxItem::new(pixels, round.caption.clone()).with_badge(round.badge.clone()));
            }
        }
        for node in &run.nodes {
            for round in &node.visual_rounds {
                if seen_digests.contains(&round.digest) {
                    continue;
                }
                if let Some(pixels) = self.drawer_cache.domain_review.images.get(&round.digest).cloned() {
                    if round.digest == clicked_digest && start_index.is_none() {
                        start_index = Some(items.len());
                    }
                    seen_digests.push(round.digest);
                    items.push(LightboxItem::new(pixels, round.caption.clone()).with_badge(round.badge.clone()));
                }
            }
        }
        for stage in &run.stages {
            for (round_idx, digest) in stage.artifact_digests.iter().enumerate() {
                if seen_digests.contains(digest) {
                    continue;
                }
                if let Some(pixels) = self.drawer_cache.domain_review.images.get(digest).cloned() {
                    if *digest == clicked_digest && start_index.is_none() {
                        start_index = Some(items.len());
                    }
                    seen_digests.push(*digest);
                    let caption = text!("{} · R{}", stage.title.as_str(), round_idx + 1);
                    items.push(LightboxItem::new(pixels, caption).with_badge(stage.status.clone()));
                }
            }
        }
        for post in &run.board {
            if let Some(digest) = post.primary_image_digest() {
                if seen_digests.contains(&digest) {
                    continue;
                }
                if let Some(pixels) = self.drawer_cache.domain_review.images.get(&digest).cloned() {
                    if digest == clicked_digest && start_index.is_none() {
                        start_index = Some(items.len());
                    }
                    seen_digests.push(digest);
                    let caption = text!("Board #{} · {}", post.seq, post.author.as_str());
                    items.push(LightboxItem::new(pixels, caption).with_badge(post.kind.clone()));
                }
            }
        }
        let Some(index) = start_index else {
            return;
        };
        self.review_lightbox.open_at(items, index);
    }

    /// Opens a waiting `TasteFork`'s visual [`DomainReviewCard`] inside Desk's Center `Review` surface so the owner
    /// can compare Before/After sheets, check Oracle metric deltas & blind panel verdicts, and approve or request
    /// rework directly.
    pub fn open_swarm_fork_review(&mut self, turn: &mut Turn<'_, Self>, key: u64) -> Result<(), Fault> {
        let index = usize::try_from(key).unwrap_or(usize::MAX);
        let Some(run) = self.displayed_swarm_summary() else {
            return Ok(());
        };
        let Some(fork) = run.active_forks.get(index).cloned() else {
            return Ok(());
        };
        let card = fork
            .review_card
            .or_else(|| run.review_card.clone())
            .or_else(|| fallback_visual_card_from_digests(&fork.prompt, &fork.artifact_digests));
        let Some(card) = card else {
            return Ok(());
        };
        let approve_label = fork.options.first().cloned().unwrap_or_else(|| Str::from_static("Approve & Advance"));
        let rework_label = fork.options.get(1).cloned().unwrap_or_else(|| Str::from_static("Request Changes"));
        let subtitle = text!(
            "{} · {} · {}",
            blueprint_display_label(run.blueprint),
            run.title.as_str(),
            card.badge_text().as_str()
        );
        let review = OpenSwarmReview {
            run_id: run.run_id,
            title: text!("Visual TasteFork · {}", fork.gate_id.as_str()),
            subtitle,
            badge_label: Str::from_static("TasteFork"),
            fork_id: Some(fork.fork_id),
            approve_label,
            rework_label,
            card,
        };
        self.open_swarm_visual_review(review, turn)
    }

    /// Opens a visual Stage Outcome card in Desk's Center `Review` surface (routing to the matching queued Patch
    /// Queue review when one exists on that branch, or opening a direct Swarm Visual Review card otherwise).
    pub fn open_swarm_stage_review(&mut self, turn: &mut Turn<'_, Self>, stage_key: u64) -> Result<(), Fault> {
        let index = usize::try_from(stage_key).unwrap_or(usize::MAX);
        let Some(run) = self.displayed_swarm_summary() else {
            return Ok(());
        };
        let Some(stage) = run.stages.get(index).cloned() else {
            return Ok(());
        };
        if let Some(branch) = &stage.branch {
            if let Some(patch_id) =
                self.stage_hub.patches.iter().find(|patch| &patch.branch == branch).map(|patch| patch.id)
            {
                return self.open_patch_review_impl(turn, patch_id);
            }
        }
        let card = stage
            .review_card
            .or_else(|| run.review_card.clone())
            .or_else(|| fallback_visual_card_from_digests(&stage.title, &stage.artifact_digests));
        let Some(card) = card else {
            return Ok(());
        };
        let branch_label = stage.branch.as_ref().map_or_else(|| run.title.clone(), HeadRef::to_ref_name);
        let subtitle =
            text!("{} · {} · {}", blueprint_display_label(run.blueprint), branch_label, card.badge_text().as_str());
        let matching_fork = run.active_forks.iter().find(|fork| {
            run.nodes.iter().any(|n| n.id == fork.gate_id && n.stage_id == stage.id)
                || run
                    .edges
                    .iter()
                    .any(|e| e.to == fork.gate_id && run.nodes.iter().any(|n| n.id == e.from && n.stage_id == stage.id))
        });
        let has_visuals = card.has_visuals();
        let review_suffix = if has_visuals {
            "Visual Review"
        } else {
            "Critique Review"
        };
        let default_badge = if has_visuals {
            Str::from_static("Visual")
        } else {
            Str::from_static("Critique")
        };
        let (badge_label, fork_id, approve_label, rework_label) = matching_fork.map_or_else(
            || (default_badge, None, Str::from_static("Approve & Advance"), Str::from_static("Request Changes")),
            |fork| {
                (
                    Str::from_static("TasteFork"),
                    Some(fork.fork_id.clone()),
                    fork.options.first().cloned().unwrap_or_else(|| Str::from_static("Approve & Advance")),
                    fork.options.get(1).cloned().unwrap_or_else(|| Str::from_static("Request Changes")),
                )
            },
        );
        let review = OpenSwarmReview {
            run_id: run.run_id,
            title: text!("{} · {review_suffix}", stage.title.as_str()),
            subtitle,
            badge_label,
            fork_id,
            approve_label,
            rework_label,
            card,
        };
        self.open_swarm_visual_review(review, turn)
    }

    /// Jumps from a Stage Outcome card directly to `DrawerTab::Files` pinned to that stage's isolated branch.
    pub fn inspect_swarm_stage_branch(&mut self, turn: &mut Turn<'_, Self>, stage_key: u64) -> Result<(), Fault> {
        let index = usize::try_from(stage_key).unwrap_or(usize::MAX);
        let branch =
            self.displayed_swarm_summary().and_then(|run| run.stages.get(index).and_then(|stage| stage.branch.clone()));
        let Some(branch_name) = branch else {
            return Ok(());
        };
        self.inspect_branch_in_files(&branch_name.to_ref_name(), turn)
    }

    /// Jumps from the focused Stage or Worker inspector directly to `DrawerTab::Files` pinned to its isolated branch.
    pub fn inspect_selected_swarm_branch(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let branch = self.selected_swarm_branch();
        let Some(branch_name) = branch else {
            return Ok(());
        };
        self.inspect_branch_in_files(&branch_name.to_ref_name(), turn)
    }

    /// Cycles the focused node's ACP provider/profile (`agy` -> `claude` -> `codex` -> `agy`).
    pub fn cycle_selected_node_provider(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Some((run_id, node)) = self.selected_real_swarm_node() else {
            return Ok(());
        };
        let next_provider = match node.provider.as_str() {
            "agy" => Str::from_static("claude"),
            "claude" => Str::from_static("codex"),
            _ => Str::from_static("agy"),
        };
        let action = StageSwarmAction::UpdateNodeModel {
            run_id,
            node_id: node.id,
            provider: next_provider,
            model: node.model,
            effort: node.effort,
        };
        self.send_stage_command(&StageBusCommand::Swarm(action), turn)
    }

    /// Cycles the focused node's model tier (`default` -> `pro` -> `flash` -> `default`).
    pub fn cycle_selected_node_model(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Some((run_id, node)) = self.selected_real_swarm_node() else {
            return Ok(());
        };
        let next_model = match node.model.as_str() {
            "default" | "" => Str::from_static("pro"),
            "pro" => Str::from_static("flash"),
            _ => Str::from_static("default"),
        };
        let action = StageSwarmAction::UpdateNodeModel {
            run_id,
            node_id: node.id,
            provider: node.provider,
            model: next_model,
            effort: node.effort,
        };
        self.send_stage_command(&StageBusCommand::Swarm(action), turn)
    }

    /// Cycles the focused node's reasoning effort (`high` -> `med` -> `low` -> `high`).
    pub fn cycle_selected_node_effort(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Some((run_id, node)) = self.selected_real_swarm_node() else {
            return Ok(());
        };
        let next_effort = match node.effort.as_str() {
            "high" | "" => Str::from_static("med"),
            "med" => Str::from_static("low"),
            _ => Str::from_static("high"),
        };
        let action = StageSwarmAction::UpdateNodeModel {
            run_id,
            node_id: node.id,
            provider: node.provider,
            model: node.model,
            effort: next_effort,
        };
        self.send_stage_command(&StageBusCommand::Swarm(action), turn)
    }

    /// Switches the focused `Watcher` Advisor Suggestion Table filter (`All | Perf | Boilerplate | Simplify | Dismissed`).
    pub fn select_swarm_advisor_filter(&mut self, filter: u32) {
        self.drawer_cache.swarm.advisor_filter = filter;
    }

    /// Promotes one open `Watcher` suggestion row into actionable work.
    pub fn promote_swarm_suggestion(&mut self, turn: &mut Turn<'_, Self>, key: u64) -> Result<(), Fault> {
        self.resolve_swarm_suggestion_by_key(key, SuggestionResolution::Promoted, turn)
    }

    /// Dismisses one open `Watcher` suggestion row (incrementing `Dismissed (N)`).
    pub fn dismiss_swarm_suggestion(&mut self, turn: &mut Turn<'_, Self>, key: u64) -> Result<(), Fault> {
        self.resolve_swarm_suggestion_by_key(key, SuggestionResolution::Dismissed, turn)
    }

    /// Approves and advances a waiting `TasteFork` checkpoint.
    pub fn approve_swarm_fork(&mut self, turn: &mut Turn<'_, Self>, key: u64) -> Result<(), Fault> {
        self.answer_swarm_fork_by_key(key, true, turn)
    }

    /// Sends a waiting `TasteFork` checkpoint back for rework.
    pub fn rework_swarm_fork(&mut self, turn: &mut Turn<'_, Self>, key: u64) -> Result<(), Fault> {
        self.answer_swarm_fork_by_key(key, false, turn)
    }

    /// Launches an isolated fulfillment swarm in the active project for inbound request `key`.
    pub fn launch_fulfillment_swarm_for_request(&mut self, turn: &mut Turn<'_, Self>, key: u64) -> Result<(), Fault> {
        let idx = usize::try_from(key).unwrap_or(usize::MAX);
        let request_id =
            self.stage_hub.swarm.inbound_requests_for_stage(self.active_stage_id()).get(idx).map(|req| req.request_id);
        let Some(request_id) = request_id else {
            return Ok(());
        };
        self.arm_pending_launch(self.active_stage_id());
        let action = StageSwarmAction::LaunchFulfillmentSwarm { request_id, blueprint: SwarmBlueprint::Foundry };
        self.send_stage_command(&StageBusCommand::Swarm(action), turn)
    }

    /// Fulfills inbound request `key` with an immutable BLAKE3 digest, unparking the requesting project's worker.
    pub fn fulfill_inbound_artifact_request(&mut self, turn: &mut Turn<'_, Self>, key: u64) -> Result<(), Fault> {
        let idx = usize::try_from(key).unwrap_or(usize::MAX);
        let target = self
            .stage_hub
            .swarm
            .inbound_requests_for_stage(self.active_stage_id())
            .get(idx)
            .map(|req| (req.request_id, req.specification.clone(), req.target_project));
        let Some((request_id, specification, target_project)) = target else {
            return Ok(());
        };
        let digest = Digest::of(specification.as_bytes());
        let source_head = Some(HeadRef::Project(target_project));
        let action = StageSwarmAction::FulfillArtifactRequest { request_id, digest, source_head };
        self.send_stage_command(&StageBusCommand::Swarm(action), turn)
    }

    /// Declines inbound request `key` without mutating any other project's workspace.
    pub fn decline_inbound_artifact_request(&mut self, turn: &mut Turn<'_, Self>, key: u64) -> Result<(), Fault> {
        let idx = usize::try_from(key).unwrap_or(usize::MAX);
        let request_id =
            self.stage_hub.swarm.inbound_requests_for_stage(self.active_stage_id()).get(idx).map(|req| req.request_id);
        let Some(request_id) = request_id else {
            return Ok(());
        };
        let action = StageSwarmAction::DeclineArtifactRequest {
            request_id,
            reason: Str::from_static("Declined from project inbox"),
        };
        self.send_stage_command(&StageBusCommand::Swarm(action), turn)
    }

    #[allow(clippy::needless_pass_by_value, reason = "aethereal_ui::events passes owned String payload")]
    pub fn typed_swarm_steering(&mut self, value: String) {
        self.drawer_cache.swarm.steering_draft = value;
    }

    /// Posts the Steering Composer text as an Owner directive to the Board or focused node.
    pub fn submit_swarm_steering(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let trimmed = self.drawer_cache.swarm.steering_draft.trim().to_owned();
        if trimmed.is_empty() {
            return Ok(());
        }
        let Some(run) = self.active_real_swarm_run() else {
            return Ok(());
        };
        let target_node = match &self.drawer_cache.swarm.selection {
            SwarmSelection::Node(node_id) => Some(node_id.clone()),
            SwarmSelection::Board | SwarmSelection::Stage(_) => None,
        };
        let action =
            StageSwarmAction::PostDirective { run_id: run.run_id, target_node, message: Str::from_owned(trimmed) };
        self.drawer_cache.swarm.steering_draft.clear();
        self.send_stage_command(&StageBusCommand::Swarm(action), turn)
    }

    /// Toggles `Changed` mode in the `Files` panel (read-only, never mutates `engine/main`).
    pub fn toggle_file_diff_vs_main(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if !self.file_can_diff_vs_main() {
            return Ok(());
        }
        let next = self.files_panel_mode != crate::FilesPanelMode::Changed;
        self.files_panel_mode = if next {
            crate::FilesPanelMode::Changed
        } else {
            crate::FilesPanelMode::Tree
        };
        self.drawer_cache.swarm.file_diff_vs_main = next;
        if next {
            self.request_branch_diff(turn)?;
        } else {
            self.drawer_cache.swarm.file_diff_status = Str::empty();
        }
        Ok(())
    }

    /// Opens one changed file from the read-only `Files` `Changed` list as an instanced diff tab in `FileStage`.
    pub fn open_file_diff_entry(&mut self, turn: &mut Turn<'_, Self>, key: u64) -> Result<(), Fault> {
        let index = usize::try_from(key).unwrap_or(usize::MAX);
        let found = self.drawer_cache.swarm.file_branch_diff.as_ref().and_then(|diff| {
            diff.files.get(index).map(|file| (file.path.clone(), diff.base.clone(), file.diff_lines.clone()))
        });
        let Some((path, base, lines)) = found else {
            return Ok(());
        };
        let branch = self.file_branch.clone();
        self.open_file_tab_with_lines(branch, path, lines, None, crate::OpenFileDiffMode::DiffVs { base }, turn)
    }
}

impl Desk {
    /// Resolves the open instanced Center `Swarm` tab target for `project` if its draft or run still exists.
    fn open_swarm_target_for_stage(&self, project: WorkspaceStageId) -> Option<OpenSwarmTarget> {
        let target = self.drawer_cache.swarm.open_tabs.target_for_project(project)?;
        match target {
            OpenSwarmTarget::Draft(draft_id) => {
                let exists =
                    self.drawer_cache.swarm.drafts.iter().any(|draft| draft.id == draft_id && draft.stage == project);
                if exists {
                    Some(target)
                } else {
                    None
                }
            }
            OpenSwarmTarget::Run(run_id) => {
                let exists = self
                    .stage_hub
                    .swarm
                    .runs
                    .iter()
                    .any(|run| run.run_id == run_id && run.stage == project && !run.archived);
                if exists {
                    Some(target)
                } else {
                    None
                }
            }
        }
    }

    /// Whether the active project currently has an open instanced Center `Swarm` tab.
    #[must_use]
    pub fn has_open_swarm_tab(&self) -> bool {
        self.open_swarm_target_for_stage(self.active_stage_id()).is_some()
    }

    /// Label rendered inside the active project's instanced Center `Swarm` tab (`Swarm: Foundry`, etc.).
    #[must_use]
    pub fn swarm_tab_label(&self) -> Str {
        let project = self.active_stage_id();
        let Some(target) = self.open_swarm_target_for_stage(project) else {
            return Str::empty();
        };
        match target {
            OpenSwarmTarget::Draft(draft_id) => {
                let draft = self.drawer_cache.swarm.drafts.iter().find(|d| d.id == draft_id && d.stage == project);
                let Some(draft) = draft else {
                    return Str::from_static("Swarm");
                };
                let trimmed = draft.title.trim();
                if trimmed.is_empty() {
                    text!("Swarm: {}", blueprint_display_label(draft.blueprint))
                } else {
                    text!("Swarm: {trimmed}")
                }
            }
            OpenSwarmTarget::Run(run_id) => {
                let run = self.stage_hub.swarm.runs.iter().find(|r| r.run_id == run_id && r.stage == project);
                let Some(run) = run else {
                    return Str::from_static("Swarm");
                };
                let trimmed = run.title.as_str().trim();
                if trimmed.is_empty() {
                    text!("Swarm: {}", blueprint_display_label(run.blueprint))
                } else {
                    text!("Swarm: {trimmed}")
                }
            }
        }
    }

    /// Whether the Center Stage `Swarm` Topology Map surface is visible.
    #[must_use]
    pub fn show_swarm_stage_surface(&self) -> bool {
        self.active_lens == StageLens::Swarm && self.has_open_swarm_tab()
    }

    /// Whether the `Swarm` center lens tab is currently selected.
    #[must_use]
    pub fn is_swarm_lens_active(&self) -> bool {
        self.active_lens == StageLens::Swarm && self.has_open_swarm_tab()
    }

    /// Whether the Right Panel `Swarm` tab is currently selected.
    #[must_use]
    pub fn is_drawer_swarm(&self) -> bool {
        self.drawer_tab == DrawerTab::Swarm
    }

    /// Count of active (running/paused, non-archived) swarms in the currently selected project.
    #[must_use]
    pub fn active_project_swarm_count(&self) -> usize {
        self.stage_hub.swarm.active_count_for_stage(self.active_stage_id())
    }

    /// Whether the Right Panel `Swarm` tab displays a quiet active count badge.
    #[must_use]
    pub fn show_swarm_count_badge(&self) -> bool {
        self.active_project_swarm_count() > 0
    }

    /// Active swarm count text rendered inside the `Swarm` tab badge.
    #[must_use]
    pub fn swarm_count_badge_text(&self) -> Str {
        text!("{}", self.active_project_swarm_count())
    }

    /// Active swarm indicator badge rendered next to `project_id` in the left Projects Sidebar (`● N`).
    #[must_use]
    pub fn project_swarm_badge(&self, stage: WorkspaceStageId) -> Str {
        let active = self.stage_hub.swarm.active_count_for_stage(stage);
        let forks = self.stage_hub.swarm.waiting_taste_forks_for_stage(stage);
        let inbound = self.stage_hub.swarm.inbound_pending_requests_for_stage(stage);
        if active == 0 && forks == 0 && inbound == 0 {
            return Str::empty();
        }
        let mut parts: Vec<String> = Vec::new();
        if active > 0 {
            parts.push(format!("● {active}"));
        }
        if forks > 0 {
            parts.push(format!("{forks} fork"));
        }
        if inbound > 0 {
            parts.push(format!("{inbound} req"));
        }
        Str::from_owned(parts.join(" · "))
    }

    /// Called whenever a fresh `StageHubSnapshot` arrives from `StageBus` so newly launched drafts bind cleanly and
    /// visual artifact thumbnails start loading on demand.
    pub fn on_swarm_stage_synced(&mut self, turn: &mut Turn<'_, Self>) {
        self.select_newly_launched_swarm_if_waiting();
        self.ensure_swarm_tab_selected();
        if self.active_lens == StageLens::Swarm || self.drawer_tab == DrawerTab::Swarm {
            self.request_active_swarm_images(turn);
        }
    }

    fn arm_pending_launch(&mut self, stage: WorkspaceStageId) {
        let known_run_ids =
            self.stage_hub.swarm.runs.iter().filter(|run| run.stage == stage).map(|run| run.run_id).collect();
        self.drawer_cache.swarm.pending_launch = Some(PendingSwarmLaunch { stage, known_run_ids });
    }

    fn select_newly_launched_swarm_if_waiting(&mut self) {
        let Some(pending) = &self.drawer_cache.swarm.pending_launch else {
            return;
        };
        let launched = self
            .stage_hub
            .swarm
            .runs
            .iter()
            .rev()
            .find(|run| {
                run.stage == pending.stage
                    && !run.archived
                    && !pending.known_run_ids.iter().any(|known| known == &run.run_id)
            })
            .map(|run| run.run_id);
        if let Some(run_id) = launched {
            let launched_stage = pending.stage;
            self.drawer_cache.swarm.active_tab = SwarmActiveTab::Run(run_id);
            self.drawer_cache.swarm.open_tabs.promote_draft_to_run(launched_stage, run_id);
            self.drawer_cache.swarm.pending_launch = None;
            self.drawer_cache.swarm.selection = SwarmSelection::Board;
            self.drawer_cache.swarm.stage_outcomes_initialized = false;
        }
    }

    fn ensure_swarm_tab_selected(&mut self) {
        let project = self.active_stage_id();
        let valid = match &self.drawer_cache.swarm.active_tab {
            SwarmActiveTab::Auto => false,
            SwarmActiveTab::Run(id) => {
                self.stage_hub.swarm.runs.iter().any(|run| run.run_id == *id && run.stage == project && !run.archived)
            }
            SwarmActiveTab::Draft(id) => {
                self.drawer_cache.swarm.drafts.iter().any(|draft| draft.id == *id && draft.stage == project)
            }
        };
        if valid {
            return;
        }
        if let Some(run) = self.stage_hub.swarm.runs.iter().find(|run| run.stage == project && !run.archived) {
            self.drawer_cache.swarm.active_tab = SwarmActiveTab::Run(run.run_id);
            return;
        }
        if let Some(draft) = self.drawer_cache.swarm.drafts.iter().find(|draft| draft.stage == project) {
            self.drawer_cache.swarm.active_tab = SwarmActiveTab::Draft(draft.id);
            return;
        }
        self.drawer_cache.swarm.active_tab = SwarmActiveTab::Auto;
    }

    fn active_project_swarm_runs(&self) -> Vec<&StageSwarmSummary> {
        let project = self.active_stage_id();
        self.stage_hub.swarm.runs.iter().filter(|run| run.stage == project && !run.archived).collect()
    }

    fn archived_project_swarm_runs(&self) -> Vec<&StageSwarmSummary> {
        let project = self.active_stage_id();
        self.stage_hub.swarm.runs.iter().filter(|run| run.stage == project && run.archived).collect()
    }

    fn active_draft_swarm(&self) -> Option<&DraftSwarmTab> {
        let SwarmActiveTab::Draft(draft_id) = self.drawer_cache.swarm.active_tab else {
            return None;
        };
        let project = self.active_stage_id();
        self.drawer_cache.swarm.drafts.iter().find(|draft| draft.id == draft_id && draft.stage == project)
    }

    fn active_draft_swarm_mut(&mut self) -> Option<&mut DraftSwarmTab> {
        let SwarmActiveTab::Draft(draft_id) = self.drawer_cache.swarm.active_tab else {
            return None;
        };
        self.drawer_cache.swarm.drafts.iter_mut().find(|draft| draft.id == draft_id)
    }

    fn active_real_swarm_run(&self) -> Option<&StageSwarmSummary> {
        let runs = self.active_project_swarm_runs();
        match &self.drawer_cache.swarm.active_tab {
            SwarmActiveTab::Run(id) => runs.into_iter().find(|run| run.run_id == *id),
            SwarmActiveTab::Auto => runs.into_iter().next(),
            SwarmActiveTab::Draft(_) => None,
        }
    }

    /// Returns the currently displayed swarm summary — either a live run or a live preview of the active lazy
    /// `DraftSwarmTab`.
    #[must_use]
    pub fn displayed_swarm_summary(&self) -> Option<StageSwarmSummary> {
        if let Some(draft) = self.active_draft_swarm() {
            return Some(project_blueprint_preview(
                draft.blueprint,
                draft.stage,
                Str::copy_str(draft.title.trim()),
                Str::copy_str(draft.goal.trim()),
            ));
        }
        self.active_real_swarm_run().cloned()
    }

    /// Whether the currently selected swarm tab is a lazy `DraftSwarmTab` (zero ACP sessions allocated).
    #[must_use]
    pub fn is_swarm_draft_selected(&self) -> bool {
        self.active_draft_swarm().is_some()
    }

    /// Whether a launched real swarm run is selected.
    #[must_use]
    pub fn has_active_real_swarm(&self) -> bool {
        self.active_real_swarm_run().is_some()
    }

    /// Whether the project has neither an active swarm nor an open draft tab yet.
    #[must_use]
    pub fn show_swarm_empty_launch_prompt(&self) -> bool {
        !self.is_swarm_draft_selected() && !self.has_active_real_swarm()
    }

    /// Row 2 Swarm Tab Strip items (`[● Swarm 1]`, plus any open draft tab).
    #[must_use]
    pub fn swarm_tab_items(&self) -> Vec<SwarmTabItem> {
        let palette = chrome(self.theme);
        let project = self.active_stage_id();
        let active_real_id = self.active_real_swarm_run().map(|run| run.run_id);
        let active_draft_id = self.active_draft_swarm().map(|draft| draft.id);

        let mut items = Vec::new();
        for (index, run) in self.active_project_swarm_runs().into_iter().enumerate() {
            let dot_colour = match run.status {
                StageSwarmStatus::Running => palette.dot_ready,
                StageSwarmStatus::Paused => palette.dot_working,
                StageSwarmStatus::Completed => palette.ink_muted,
                StageSwarmStatus::Failed => palette.dot_danger,
            };
            items.push(SwarmTabItem {
                key: u64::try_from(index).unwrap_or(0),
                title: run.title.clone(),
                active: active_real_id == Some(run.run_id),
                dot_colour,
            });
        }
        for draft in &self.drawer_cache.swarm.drafts {
            if draft.stage != project {
                continue;
            }
            let title = if draft.title.trim().is_empty() {
                text!("New {}", blueprint_display_label(draft.blueprint))
            } else {
                Str::copy_str(draft.title.trim())
            };
            items.push(SwarmTabItem {
                key: SWARM_DRAFT_TAB_TAG | draft.id,
                title,
                active: active_draft_id == Some(draft.id),
                dot_colour: palette.ink_muted,
            });
        }
        items
    }

    /// Count of archived swarms for the active project (`Archived (N)` stays visible and disabled when 0).
    #[must_use]
    pub fn swarm_archived_count(&self) -> usize {
        self.stage_hub.swarm.archived_count_for_stage(self.active_stage_id())
    }

    /// Whether the active project has any archived swarms.
    #[must_use]
    pub fn swarm_has_archived(&self) -> bool {
        self.swarm_archived_count() > 0
    }

    /// Persistent Row 2 label (`Archived (0)`, `Archived (2)`, ...).
    #[must_use]
    pub fn swarm_archived_label(&self) -> Str {
        text!("Archived ({})", self.swarm_archived_count())
    }

    /// Archived swarm items shown inside the `Archived (N)` popover when count > 0.
    #[must_use]
    pub fn swarm_archived_items(&self) -> Vec<SwarmArchivedItem> {
        self.archived_project_swarm_runs()
            .into_iter()
            .enumerate()
            .map(|(index, run)| SwarmArchivedItem {
                key: u64::try_from(index).unwrap_or(0),
                title: run.title.clone(),
                status_label: Str::from_static(run.status.label()),
            })
            .collect()
    }

    /// Compact overlay control pill summary (`Foundry · v1 · Turn 4 · Rework 1/4` or draft preview label).
    #[must_use]
    pub fn swarm_control_pill_label(&self) -> Str {
        if let Some(draft) = self.active_draft_swarm() {
            return text!("{} Preview · Draft · 0 sessions", blueprint_display_label(draft.blueprint));
        }
        let Some(run) = self.active_real_swarm_run() else {
            return Str::from_static("No active swarm · Click + to configure");
        };
        text!(
            "{} · v{} · Turn {} · Rework {}/{}",
            blueprint_display_label(run.blueprint),
            run.graph_version,
            run.total_turns,
            run.rework_rounds,
            run.max_rework_rounds
        )
    }

    /// Status pill label inside the Center Overlay Control Pill.
    #[must_use]
    pub fn swarm_status_badge_label(&self) -> &'static str {
        if self.is_swarm_draft_selected() {
            return "Draft";
        }
        self.active_real_swarm_run().map_or("Idle", |run| run.status.label())
    }

    /// Semantic tone for the Center Overlay Control Pill status badge.
    #[must_use]
    pub fn swarm_status_badge_tone(&self) -> SabiTone {
        let Some(run) = self.active_real_swarm_run() else {
            return SabiTone::Muted;
        };
        match run.status {
            StageSwarmStatus::Running => SabiTone::Clean,
            StageSwarmStatus::Paused => SabiTone::Warn,
            StageSwarmStatus::Completed => SabiTone::Muted,
            StageSwarmStatus::Failed => SabiTone::Danger,
        }
    }

    /// Pause / Resume button label inside the Center Overlay Control Pill.
    #[must_use]
    pub fn swarm_pause_btn_label(&self) -> &'static str {
        match self.active_real_swarm_run().map(|run| run.status) {
            Some(StageSwarmStatus::Paused) => "Resume",
            _ => "Pause",
        }
    }

    /// Whether the Pause/Resume button is actionable.
    #[must_use]
    pub fn swarm_can_pause_or_resume(&self) -> bool {
        self.active_real_swarm_run()
            .is_some_and(|run| matches!(run.status, StageSwarmStatus::Running | StageSwarmStatus::Paused))
    }

    /// Whether the Stop button is actionable.
    #[must_use]
    pub fn swarm_can_stop(&self) -> bool {
        self.swarm_can_pause_or_resume()
    }

    /// Quiet secondary caption beside the control pill (pause reason or draft guidance).
    #[must_use]
    pub fn swarm_control_caption_text(&self) -> Str {
        if self.is_swarm_draft_selected() {
            return Str::from_static("Live preview · No agents start until Launch");
        }
        self.active_real_swarm_run().map_or_else(Str::empty, |run| {
            if run.pause_reason.is_empty() {
                run.goal.clone()
            } else {
                run.pause_reason.clone()
            }
        })
    }

    /// Spatial Topology Map stage containers + inline `+` gate edges + Stage Outcome cards.
    #[must_use]
    pub fn swarm_stage_cards(&self) -> Vec<SwarmStageCardItem> {
        let Some(run) = self.displayed_swarm_summary() else {
            return Vec::new();
        };
        let is_real = self.has_active_real_swarm();
        let fallback = swarm_placeholder_pixels();
        run.stages
            .iter()
            .enumerate()
            .map(|(stage_idx, stage)| {
                let stage_selected = matches!(
                    &self.drawer_cache.swarm.selection,
                    SwarmSelection::Stage(selected) if selected == &stage.id
                );
                let nodes: Vec<SwarmNodeCardItem> = run
                    .nodes
                    .iter()
                    .enumerate()
                    .filter(|(_, node)| node.stage_id == stage.id)
                    .map(|(node_idx, node)| {
                        build_node_card_item(
                            node_idx,
                            node,
                            &self.drawer_cache.swarm.selection,
                            &self.drawer_cache.domain_review.images,
                            &fallback,
                        )
                    })
                    .collect();
                let open = if self.drawer_cache.swarm.stage_outcomes_initialized {
                    self.drawer_cache.swarm.open_stage_outcomes.contains(&stage.id)
                } else {
                    stage_idx == 0
                };
                let thumb_digest = stage.artifact_digests.last().copied();
                let has_visual_review = stage.review_card.is_some() || !stage.artifact_digests.is_empty();
                let has_visual_sheets = stage.review_card.as_ref().is_some_and(DomainReviewCard::has_visuals)
                    || !stage.artifact_digests.is_empty();
                let review_button_label = if has_visual_sheets {
                    Str::from_static("Open Visual Review")
                } else {
                    Str::from_static("Open Critique Review")
                };
                let thumb_pixels_opt =
                    thumb_digest.and_then(|digest| self.drawer_cache.domain_review.images.get(&digest).cloned());
                let branch = stage.branch.as_ref().map_or_else(Str::empty, HeadRef::to_ref_name);
                let has_branch = !branch.is_empty();
                let summary = stage.summary.clone();
                let has_summary = !summary.as_str().trim().is_empty();
                let tone = stage_status_tone(stage.status.as_str());
                let edge_active = matches!(stage.status.as_str(), "working" | "running" | "pass" | "done");
                let outcome_header = text!("{} · {}", stage.title.as_str(), stage.status.as_str());

                SwarmStageCardItem {
                    key: u64::try_from(stage_idx).unwrap_or(0),
                    title: stage.title.clone(),
                    outcome_header,
                    status_label: stage.status.clone(),
                    tone,
                    selected: stage_selected,
                    has_branch,
                    branch,
                    summary,
                    has_summary,
                    open,
                    has_next_edge: stage_has_sequential_next_edge(&run, stage_idx),
                    edge_active,
                    can_inject_gate: is_real,
                    nodes,
                    has_thumb: thumb_digest.is_some(),
                    thumb_ready: thumb_pixels_opt.is_some(),
                    thumb_pixels: thumb_pixels_opt.unwrap_or_else(|| fallback.clone()),
                    thumb_key: u64::try_from(stage_idx).unwrap_or(0),
                    has_visual_review,
                    review_button_label,
                }
            })
            .collect()
    }

    /// Chronological Swarm Board posts rendered below Stage Outcomes in the default Board feed.
    #[must_use]
    pub fn swarm_board_items(&self) -> Vec<SwarmBoardItem> {
        let Some(run) = self.displayed_swarm_summary() else {
            return Vec::new();
        };
        let fallback = swarm_placeholder_pixels();
        run.board
            .iter()
            .enumerate()
            .map(|(idx, post)| {
                let digest_opt = post.primary_image_digest();
                let pixels_opt =
                    digest_opt.and_then(|digest| self.drawer_cache.domain_review.images.get(&digest).cloned());
                SwarmBoardItem {
                    key: u64::try_from(idx).unwrap_or(0),
                    header: text!("#{} · {}", post.seq, post.author.as_str()),
                    kind_label: post.kind.clone(),
                    body: post.body.clone(),
                    has_thumb: digest_opt.is_some(),
                    thumb_ready: pixels_opt.is_some(),
                    thumb_pixels: pixels_opt.unwrap_or_else(|| fallback.clone()),
                    thumb_key: SWARM_BOARD_THUMB_TAG | u64::try_from(idx).unwrap_or(0),
                }
            })
            .collect()
    }

    /// Pending `TasteFork` checkpoints rendered inline on the Board feed.
    #[must_use]
    pub fn swarm_fork_items(&self) -> Vec<SwarmForkItem> {
        let Some(run) = self.displayed_swarm_summary() else {
            return Vec::new();
        };
        run.active_forks
            .iter()
            .enumerate()
            .map(|(idx, fork)| {
                let approve_label =
                    fork.options.first().cloned().unwrap_or_else(|| Str::from_static("Approve & Advance"));
                let rework_label = fork.options.get(1).cloned().unwrap_or_else(|| Str::from_static("Request Rework"));
                let has_visual_review =
                    fork.review_card.is_some() || !fork.artifact_digests.is_empty() || run.review_card.is_some();
                let has_visual_sheets =
                    fork.review_card.as_ref().or(run.review_card.as_ref()).is_some_and(DomainReviewCard::has_visuals)
                        || !fork.artifact_digests.is_empty();
                let review_button_label = if has_visual_sheets {
                    Str::from_static("Open Visual Review")
                } else {
                    Str::from_static("Open Critique Review")
                };
                SwarmForkItem {
                    key: u64::try_from(idx).unwrap_or(0),
                    prompt: fork.prompt.clone(),
                    approve_label,
                    rework_label,
                    has_visual_review,
                    review_button_label,
                }
            })
            .collect()
    }

    /// Whether any `TasteFork` decision is pending on the active swarm.
    #[must_use]
    pub fn has_swarm_forks(&self) -> bool {
        self.displayed_swarm_summary().is_some_and(|run| !run.active_forks.is_empty())
    }

    /// Whether the Right Swarm Inspector is showing the default Board feed (no Stage or Node selected).
    #[must_use]
    pub fn is_swarm_board_view(&self) -> bool {
        self.has_active_real_swarm() && matches!(self.drawer_cache.swarm.selection, SwarmSelection::Board)
    }

    /// Whether the Right Swarm Inspector is showing a focused Stage or Node inspector.
    #[must_use]
    pub fn is_swarm_focused_view(&self) -> bool {
        self.has_active_real_swarm() && !matches!(self.drawer_cache.swarm.selection, SwarmSelection::Board)
    }

    /// Focused inspector heading (`Stage: ...` or node title).
    #[must_use]
    pub fn swarm_focus_title(&self) -> Str {
        if let Some(stage) = self.selected_swarm_stage() {
            return stage.title;
        }
        if let Some(node) = self.selected_swarm_node() {
            return node.title;
        }
        Str::empty()
    }

    /// Focused inspector kind badge (`Stage`, `Worker`, `ExpertGate`, `Watcher`, `Oracle`, ...).
    #[must_use]
    pub fn swarm_focus_kind_label(&self) -> &'static str {
        if self.selected_swarm_stage().is_some() {
            return "Stage";
        }
        self.selected_swarm_node().map_or("Node", |node| node.kind.label())
    }

    /// Focused inspector status label.
    #[must_use]
    pub fn swarm_focus_status_label(&self) -> Str {
        if let Some(stage) = self.selected_swarm_stage() {
            return stage.status;
        }
        if let Some(node) = self.selected_swarm_node() {
            return Str::from_static(node_phase_label(node.phase));
        }
        Str::empty()
    }

    /// Focused inspector status tone.
    #[must_use]
    pub fn swarm_focus_status_tone(&self) -> SabiTone {
        if let Some(stage) = self.selected_swarm_stage() {
            return stage_status_tone(stage.status.as_str());
        }
        if let Some(node) = self.selected_swarm_node() {
            return node_phase_tone(node.phase);
        }
        SabiTone::Muted
    }

    /// Focused inspector summary line.
    #[must_use]
    pub fn swarm_focus_summary(&self) -> Str {
        if let Some(stage) = self.selected_swarm_stage() {
            return if stage.summary.is_empty() {
                text!("Rework rounds: {}", stage.rework_rounds)
            } else {
                stage.summary
            };
        }
        if let Some(node) = self.selected_swarm_node() {
            return if node.last_summary.is_empty() {
                text!("Turns: {} · Rework: {}", node.turns_run, node.rework_count)
            } else {
                node.last_summary
            };
        }
        Str::empty()
    }

    /// Isolated branch associated with the currently focused Stage or Node, if any.
    #[must_use]
    pub fn selected_swarm_branch(&self) -> Option<HeadRef> {
        if let Some(stage) = self.selected_swarm_stage() {
            return stage.branch;
        }
        if let Some(node) = self.selected_swarm_node() {
            return node.branch;
        }
        None
    }

    /// Whether the focused Stage or Node has an isolated branch to inspect in `Files`.
    #[must_use]
    pub fn swarm_focus_has_branch(&self) -> bool {
        self.selected_swarm_branch().is_some()
    }

    /// Display label of the focused Stage or Node's branch.
    #[must_use]
    pub fn swarm_focus_branch_label(&self) -> Str {
        self.selected_swarm_branch().map_or_else(Str::empty, |b| b.to_ref_name())
    }

    /// Whether the focused item is a `Worker` or `ExpertGate` showing MCP fence and `<Provider> <Model> <Effort>`.
    #[must_use]
    pub fn swarm_focus_has_slot_controls(&self) -> bool {
        self.selected_swarm_node().is_some_and(|node| {
            matches!(
                node.kind,
                StageSwarmNodeKind::Worker | StageSwarmNodeKind::ExpertGate | StageSwarmNodeKind::Watcher
            )
        })
    }

    /// Role MCP fence summary for the focused ACP node.
    #[must_use]
    pub fn swarm_focus_fence_label(&self) -> Str {
        self.selected_swarm_node().map_or_else(Str::empty, |node| node.fence_label)
    }

    /// Whether the focused node executes over a remote Streamable HTTP/WebSocket ACP endpoint.
    #[must_use]
    pub fn swarm_focus_is_remote_transport(&self) -> bool {
        self.selected_swarm_node().is_some_and(|node| node.is_remote_transport)
    }

    /// Redacted transport label for the focused node (shows endpoint and secret name only, never raw secret bytes).
    #[must_use]
    pub fn swarm_focus_transport_label(&self) -> Str {
        self.selected_swarm_node().map_or_else(Str::empty, |node| node.transport_label)
    }

    /// Whether the active project has inbound federated `ArtifactRequest`s in its inbox.
    #[must_use]
    pub fn has_swarm_inbound_requests(&self) -> bool {
        !self.stage_hub.swarm.inbound_requests_for_stage(self.active_stage_id()).is_empty()
    }

    /// Whether the active swarm run has outbound parked or fulfilled `ArtifactRequest`s.
    #[must_use]
    pub fn has_swarm_outbound_requests(&self) -> bool {
        self.active_real_swarm_run()
            .is_some_and(|run| !self.stage_hub.swarm.outbound_requests_for_run(run.run_id).is_empty())
    }

    /// Whether the compact `ARTIFACT REQUESTS` section should display in the Right `Swarm` Tab body.
    #[must_use]
    pub fn has_swarm_artifact_requests(&self) -> bool {
        self.has_swarm_inbound_requests() || self.has_swarm_outbound_requests()
    }

    /// Inbound federated `ArtifactRequest` rows targeting the active isolated project.
    #[must_use]
    pub fn swarm_inbound_request_items(&self) -> Vec<SwarmArtifactRequestItem> {
        self.stage_hub
            .swarm
            .inbound_requests_for_stage(self.active_stage_id())
            .into_iter()
            .enumerate()
            .map(|(idx, req)| project_artifact_request_item(idx, req, true))
            .collect()
    }

    /// Outbound federated `ArtifactRequest` rows emitted by the active swarm run.
    #[must_use]
    pub fn swarm_outbound_request_items(&self) -> Vec<SwarmArtifactRequestItem> {
        let Some(run) = self.active_real_swarm_run() else {
            return Vec::new();
        };
        self.stage_hub
            .swarm
            .outbound_requests_for_run(run.run_id)
            .into_iter()
            .enumerate()
            .map(|(idx, req)| project_artifact_request_item(idx, req, false))
            .collect()
    }

    /// Provider button label inside `<Provider> <Model> <Effort>`.
    #[must_use]
    pub fn swarm_focus_provider_label(&self) -> Str {
        self.selected_swarm_node().map_or_else(Str::empty, |node| {
            let label = swarm_provider_display_label(node.provider.as_str());
            text!("Provider: {label}")
        })
    }

    /// Model button label inside `<Provider> <Model> <Effort>`.
    #[must_use]
    pub fn swarm_focus_model_label(&self) -> Str {
        self.selected_swarm_node().map_or_else(Str::empty, |node| text!("Model: {}", node.model.as_str()))
    }

    /// Effort button label inside `<Provider> <Model> <Effort>`.
    #[must_use]
    pub fn swarm_focus_effort_label(&self) -> Str {
        self.selected_swarm_node().map_or_else(Str::empty, |node| text!("Effort: {}", node.effort.as_str()))
    }

    /// Whether the focused node displays a `LIVE ACTIVITY & OUTPUT` card.
    #[must_use]
    pub fn swarm_focus_has_activity_card(&self) -> bool {
        self.selected_swarm_node().is_some_and(|node| {
            let has_tool_activity =
                node.tool_calls_count > 0 || !node.active_tool.is_empty() || !node.recent_activity.is_empty();
            let has_output_excerpt = matches!(node.kind, StageSwarmNodeKind::Worker | StageSwarmNodeKind::ExpertGate)
                && !node.last_summary.as_str().trim().is_empty();
            matches!(
                node.kind,
                StageSwarmNodeKind::Worker | StageSwarmNodeKind::ExpertGate | StageSwarmNodeKind::Watcher
            ) && (has_tool_activity || has_output_excerpt)
        })
    }

    /// Whether the focused node has a live tool-count / active-tool metadata line.
    #[must_use]
    pub fn swarm_focus_has_activity_meta(&self) -> bool {
        !self.swarm_focus_activity_meta().is_empty()
    }

    /// Compact live tool-count and active-tool line for the focused node inspector.
    #[must_use]
    pub fn swarm_focus_activity_meta(&self) -> Str {
        let Some(node) = self.selected_swarm_node() else {
            return Str::empty();
        };
        format_node_activity_caption(&node)
    }

    /// Recent settled tool call lines displayed inside `LIVE ACTIVITY & OUTPUT`.
    #[must_use]
    pub fn swarm_focus_activity_rows(&self) -> Vec<SwarmTextRowItem> {
        let Some(node) = self.selected_swarm_node() else {
            return Vec::new();
        };
        node.recent_activity
            .iter()
            .enumerate()
            .map(|(idx, line)| SwarmTextRowItem {
                key: u64::try_from(idx).unwrap_or(0),
                text: text!("• {}", line.as_str()),
            })
            .collect()
    }

    /// Whether the focused node has non-empty output or fault summary text.
    #[must_use]
    pub fn swarm_focus_has_output_excerpt(&self) -> bool {
        self.selected_swarm_node().is_some_and(|node| !node.last_summary.as_str().trim().is_empty())
    }

    /// Latest assistant output or fault excerpt rendered inside `LIVE ACTIVITY & OUTPUT`.
    #[must_use]
    pub fn swarm_focus_output_excerpt(&self) -> Str {
        self.selected_swarm_node().map_or_else(Str::empty, |node| node.last_summary)
    }

    /// Whether the focused item is an `ExpertGate` with `CritiqueCard` details.
    #[must_use]
    pub fn swarm_focus_is_expert_gate(&self) -> bool {
        self.selected_swarm_node().is_some_and(|node| node.kind == StageSwarmNodeKind::ExpertGate)
    }

    /// `CritiqueCard` title + verdict badge for a focused `ExpertGate`.
    #[must_use]
    pub fn swarm_focus_critique_header(&self) -> Str {
        let Some(node) = self.selected_swarm_node() else {
            return Str::empty();
        };
        if node.last_verdict.is_empty() {
            node.critique_title
        } else {
            text!("{} · {}", node.critique_title.as_str(), node.last_verdict.as_str())
        }
    }

    /// Checklist items rendered for a focused `ExpertGate`.
    #[must_use]
    pub fn swarm_focus_critique_rows(&self) -> Vec<SwarmTextRowItem> {
        let Some(node) = self.selected_swarm_node() else {
            return Vec::new();
        };
        node.critique_checklist
            .iter()
            .enumerate()
            .map(|(idx, line)| SwarmTextRowItem {
                key: u64::try_from(idx).unwrap_or(0),
                text: text!("• {}", line.as_str()),
            })
            .collect()
    }

    /// Whether the focused item is a `Watcher` showing the deduplicated Advisor Suggestion Table.
    #[must_use]
    pub fn swarm_focus_is_watcher(&self) -> bool {
        self.selected_swarm_node().is_some_and(|node| node.kind == StageSwarmNodeKind::Watcher)
    }

    /// Whether the focused item is an `Oracle` showing locked spec criteria.
    #[must_use]
    pub fn swarm_focus_is_oracle(&self) -> bool {
        self.selected_swarm_node().is_some_and(|node| node.kind == StageSwarmNodeKind::Oracle)
    }

    /// Locked Oracle criteria rows for a focused `Oracle` node.
    #[must_use]
    pub fn swarm_focus_oracle_rows(&self) -> Vec<SwarmTextRowItem> {
        let Some(node) = self.selected_swarm_node() else {
            return Vec::new();
        };
        node.oracles
            .iter()
            .enumerate()
            .map(|(idx, line)| SwarmTextRowItem {
                key: u64::try_from(idx).unwrap_or(0),
                text: text!("• {}", line.as_str()),
            })
            .collect()
    }

    /// Compact option buttons for the `DraftSwarmTab` starter blueprint picker.
    #[must_use]
    pub fn swarm_draft_blueprint_items(&self) -> Vec<SwarmSegmentItem> {
        let selected = self.swarm_draft_blueprint_selected();
        vec![
            SwarmSegmentItem {
                key: u64::from(DRAFT_BLUEPRINT_FOUNDRY),
                label: Str::from_static("Foundry"),
                active: selected == DRAFT_BLUEPRINT_FOUNDRY,
            },
            SwarmSegmentItem {
                key: u64::from(DRAFT_BLUEPRINT_COUNCIL),
                label: Str::from_static("Council"),
                active: selected == DRAFT_BLUEPRINT_COUNCIL,
            },
            SwarmSegmentItem {
                key: u64::from(DRAFT_BLUEPRINT_ATELIER),
                label: Str::from_static("Atelier"),
                active: selected == DRAFT_BLUEPRINT_ATELIER,
            },
            SwarmSegmentItem {
                key: u64::from(DRAFT_BLUEPRINT_CRYSTALLIZE),
                label: Str::from_static("Crystallize"),
                active: selected == DRAFT_BLUEPRINT_CRYSTALLIZE,
            },
        ]
    }

    /// `SegmentedControl` options for the `DraftSwarmTab` starter blueprint picker.
    #[must_use]
    pub fn swarm_draft_blueprint_options(&self) -> SegmentItems {
        [
            SegmentItem::new(DRAFT_BLUEPRINT_FOUNDRY, Str::from_static("Foundry")),
            SegmentItem::new(DRAFT_BLUEPRINT_COUNCIL, Str::from_static("Council")),
            SegmentItem::new(DRAFT_BLUEPRINT_ATELIER, Str::from_static("Atelier")),
            SegmentItem::new(DRAFT_BLUEPRINT_CRYSTALLIZE, Str::from_static("Crystallize")),
        ]
        .into_iter()
        .collect()
    }

    /// Currently selected `DraftSwarmTab` blueprint segment id.
    #[must_use]
    pub fn swarm_draft_blueprint_selected(&self) -> u32 {
        let Some(draft) = self.active_draft_swarm() else {
            return DRAFT_BLUEPRINT_FOUNDRY;
        };
        match draft.blueprint {
            SwarmBlueprint::Foundry | SwarmBlueprint::Custom => DRAFT_BLUEPRINT_FOUNDRY,
            SwarmBlueprint::Council => DRAFT_BLUEPRINT_COUNCIL,
            SwarmBlueprint::Atelier => DRAFT_BLUEPRINT_ATELIER,
            SwarmBlueprint::Crystallize => DRAFT_BLUEPRINT_CRYSTALLIZE,
        }
    }

    #[must_use]
    pub fn swarm_draft_title_string(&self) -> String {
        self.active_draft_swarm().map_or_else(String::new, |draft| draft.title.clone())
    }

    #[must_use]
    pub fn swarm_draft_goal_string(&self) -> String {
        self.active_draft_swarm().map_or_else(String::new, |draft| draft.goal.clone())
    }

    #[must_use]
    pub fn swarm_draft_branch_string(&self) -> String {
        self.active_draft_swarm().map_or_else(String::new, |draft| draft.branch.clone())
    }

    /// Plain-English 1-line workflow subtitle for the currently selected Swarm draft blueprint.
    #[must_use]
    pub fn swarm_draft_blueprint_subtitle(&self) -> &'static str {
        let blueprint = self.active_draft_swarm().map_or(SwarmBlueprint::Foundry, |draft| draft.blueprint);
        swarm_blueprint_subtitle(blueprint)
    }

    /// Project-scoped placeholder shown in the Swarm draft Base Branch input.
    #[must_use]
    pub fn swarm_draft_branch_placeholder(&self) -> Str {
        if self.is_on_void() {
            return Str::from_static("engine/main (default)");
        }
        if let Some(branch) = self.active_project_default_branch() {
            return text!("{branch} (default)");
        }
        Str::from_static("Project branch (auto)")
    }

    /// `SegmentedControl` options for the `Watcher` Advisor Suggestion Table (`All | Perf | Boilerplate | Simplify | Dismissed (N)`).
    #[must_use]
    pub fn swarm_advisor_filter_options(&self) -> SegmentItems {
        let dismissed = self.displayed_swarm_summary().map_or(0, |run| run.dismissed_suggestion_count());
        [
            SegmentItem::new(ADVISOR_FILTER_ALL, Str::from_static("All")),
            SegmentItem::new(ADVISOR_FILTER_PERF, Str::from_static("Perf")),
            SegmentItem::new(ADVISOR_FILTER_BOILERPLATE, Str::from_static("Boilerplate")),
            SegmentItem::new(ADVISOR_FILTER_SIMPLIFY, Str::from_static("Simplify")),
            SegmentItem::new(ADVISOR_FILTER_DISMISSED, text!("Dismissed ({dismissed})")),
        ]
        .into_iter()
        .collect()
    }

    /// Active Advisor Suggestion Table filter segment id.
    #[must_use]
    pub fn swarm_advisor_filter_selected(&self) -> u32 {
        self.drawer_cache.swarm.advisor_filter
    }

    /// Filtered deduplicated suggestions rendered inside the focused `Watcher` inspector.
    #[must_use]
    pub fn swarm_advisor_suggestions(&self) -> Vec<SwarmSuggestionItem> {
        let Some(run) = self.displayed_swarm_summary() else {
            return Vec::new();
        };
        let filter = self.drawer_cache.swarm.advisor_filter;
        run.suggestions
            .iter()
            .enumerate()
            .filter(|(_, item)| matches_advisor_filter(item.category, item.status, filter))
            .map(|(idx, item)| {
                let (status_label, status_tone) = match item.status {
                    SuggestionStatus::Open => (Str::from_static("Open"), SabiTone::Warn),
                    SuggestionStatus::Promoted => (Str::from_static("Promoted"), SabiTone::Clean),
                    SuggestionStatus::Dismissed => (Str::from_static("Dismissed"), SabiTone::Muted),
                };
                SwarmSuggestionItem {
                    key: u64::try_from(idx).unwrap_or(0),
                    category_label: Str::from_static(suggestion_category_label(item.category)),
                    title: item.title.clone(),
                    location: item.location.clone(),
                    rationale: item.rationale.clone(),
                    status_label,
                    status_tone,
                    is_open: item.status == SuggestionStatus::Open,
                }
            })
            .collect()
    }

    /// Steering Composer draft text.
    #[must_use]
    pub fn swarm_steering_string(&self) -> String {
        self.drawer_cache.swarm.steering_draft.clone()
    }

    /// Steering Composer placeholder text (reflects selected node when focused).
    #[must_use]
    pub fn swarm_steering_placeholder(&self) -> Str {
        if let Some(node) = self.selected_swarm_node() {
            return text!("Steer {} or post directive…", node.title.as_str());
        }
        Str::from_static("Steer swarm or post Owner directive…")
    }

    /// Whether the Steering Composer Send button is ready.
    #[must_use]
    pub fn swarm_can_send_steering(&self) -> bool {
        self.has_active_real_swarm() && !self.drawer_cache.swarm.steering_draft.trim().is_empty()
    }

    /// Whether `Diff vs. main` is actionable for the currently selected `Files` branch (disabled on `engine/main`).
    #[must_use]
    pub fn file_can_diff_vs_main(&self) -> bool {
        !self.file_branch.is_empty() && self.file_branch.as_str() != "engine/main"
    }

    /// Whether `Files` is currently displaying the read-only `Changed` view against `engine/main`.
    #[must_use]
    pub fn file_diff_vs_main_active(&self) -> bool {
        self.files_panel_mode == crate::FilesPanelMode::Changed && self.file_can_diff_vs_main()
    }

    /// Changed files returned by read-only `diff_branch` against `engine/main`.
    #[must_use]
    pub fn file_diff_entries(&self) -> Vec<FileDiffEntryItem> {
        let Some(diff) = &self.drawer_cache.swarm.file_branch_diff else {
            return Vec::new();
        };
        diff.files
            .iter()
            .enumerate()
            .map(|(idx, file)| {
                let tone = match file.status {
                    BranchDiffStatus::Added => SabiTone::Clean,
                    BranchDiffStatus::Modified | BranchDiffStatus::TypeChanged => SabiTone::Warn,
                    BranchDiffStatus::Removed => SabiTone::Danger,
                };
                FileDiffEntryItem {
                    key: u64::try_from(idx).unwrap_or(0),
                    path: format_search_file_path(file.path.as_str()),
                    badge: Str::from_static(file.status.badge()),
                    tone,
                    stats_label: text!("+{} -{}", file.added_lines, file.removed_lines),
                }
            })
            .collect()
    }

    /// Summary heading for the read-only `Diff vs. main` section in `FilesPane`.
    #[must_use]
    pub fn file_diff_summary_label(&self) -> Str {
        if let Some(diff) = &self.drawer_cache.swarm.file_branch_diff {
            return text!(
                "DIFF VS. {} · {} files (+{} -{})",
                diff.base.as_str(),
                diff.files.len(),
                diff.total_added,
                diff.total_removed
            );
        }
        if self.drawer_cache.swarm.file_diff_status.is_empty() {
            return text!("DIFF VS. engine/main · {}", self.file_branch.as_str());
        }
        self.drawer_cache.swarm.file_diff_status.clone()
    }

    /// Jumps straight to `DrawerTab::Files` pinned to `branch_name` read-only without mutating `engine/main`.
    pub fn inspect_branch_in_files(&mut self, branch_name: &Str, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.drawer_tab = DrawerTab::Files;
        self.queue_open = true;
        self.file_branch = branch_name.clone();
        self.file_dir_stack.clear();
        self.file_search_query = Str::empty();
        self.drawer_cache.file_tree.clear();
        self.drawer_cache.project_search.clear_results();
        self.refresh_file_search_cache();
        self.drawer_cache.file_branch_links.clear();
        let can_diff = self.file_can_diff_vs_main();
        self.files_panel_mode = if can_diff {
            crate::FilesPanelMode::Changed
        } else {
            crate::FilesPanelMode::Tree
        };
        self.drawer_cache.swarm.file_diff_vs_main = can_diff;
        self.drawer_cache.swarm.file_branch_diff = None;
        self.drawer_cache.swarm.file_diff_status = text!("Loading diff for {}…", branch_name.as_str());

        if let Some((_, tree)) = self.file_branches.iter().find(|(name, _)| name == branch_name).cloned() {
            self.request_branch_index(tree, turn)?;
            self.request_branch_links(turn)?;
            self.request_tree_artifact(Str::from_static("root"), tree, true, turn)?;
        } else if !self.is_sandbox() {
            self.request_file_browser_root(turn)?;
        }
        if self.drawer_cache.swarm.file_diff_vs_main {
            self.request_branch_diff(turn)?;
        }
        self.sync_stage_rect(turn)
    }

    /// Calls read-only `diff_branch` on `SourceTools` for `self.file_branch` vs `engine/main`.
    pub fn request_branch_diff(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if self.is_sandbox() {
            self.drawer_cache.swarm.file_diff_status =
                text!("Read-only diff for {} vs. engine/main", self.file_branch.as_str());
            return Ok(());
        }
        self.drawer_cache.swarm.file_diff_status = text!("Diffing {} vs. engine/main…", self.file_branch.as_str());
        let request = DiffBranch { branch: self.file_branch.clone(), base: Some(Str::from_static("engine/main")) };
        let Some(input) = Self::put_encoded(&request, turn) else {
            return Ok(());
        };
        let call = CallTool {
            tool: Str::from_static(DiffBranch::NAME),
            revision: self.link.tools_revision(),
            input,
            caller: Caller::Owner,
        };
        turn.to(path::<Tools>(())).ask(&call, &DeskToolCall::DiffBranch)?;
        Ok(())
    }

    /// Stores the read-only `diff_branch` response into `DrawerViewCache`.
    pub fn on_branch_diff_loaded(&mut self, answered: Answered<Called>, turn: &mut Turn<'_, Self>) {
        match answered {
            Answered::Yes(Called::Output(bytes)) => {
                let raw = turn.read(&bytes);
                if let Ok(diff) = from_bytes::<BranchDiff>(raw, &mut Budget::new(4 << 20)) {
                    if diff.branch == self.file_branch {
                        self.drawer_cache.swarm.file_branch_diff = Some(diff);
                        self.drawer_cache.swarm.file_diff_status = Str::empty();
                    }
                }
            }
            Answered::Yes(Called::Refused(why)) => {
                self.drawer_cache.swarm.file_branch_diff = None;
                self.drawer_cache.swarm.file_diff_status = why;
            }
            _ => {}
        }
    }

    /// Requests on-demand `Journal::ReadArtifact` loads for visual digests attached to the active swarm's stages and
    /// board posts, sharing Desk's unified decoded image cache (`domain_review.images`).
    pub fn request_active_swarm_images(&mut self, turn: &mut Turn<'_, Self>) {
        if self.is_sandbox() {
            return;
        }
        let Some(run) = self.displayed_swarm_summary() else {
            return;
        };
        let mut digests: Vec<Digest> = Vec::new();
        for stage in &run.stages {
            for digest in &stage.artifact_digests {
                if !digests.contains(digest) {
                    digests.push(*digest);
                }
            }
            if let Some(card) = &stage.review_card {
                collect_card_image_digests(card, &mut digests);
            }
        }
        for node in &run.nodes {
            for digest in &node.artifact_digests {
                if !digests.contains(digest) {
                    digests.push(*digest);
                }
            }
            for round in &node.visual_rounds {
                if !digests.contains(&round.digest) {
                    digests.push(round.digest);
                }
            }
        }
        for round in &run.visual_rounds {
            if !digests.contains(&round.digest) {
                digests.push(round.digest);
            }
        }
        for fork in &run.active_forks {
            for digest in &fork.artifact_digests {
                if !digests.contains(digest) {
                    digests.push(*digest);
                }
            }
            if let Some(card) = &fork.review_card {
                collect_card_image_digests(card, &mut digests);
            }
        }
        if let Some(card) = &run.review_card {
            collect_card_image_digests(card, &mut digests);
        }
        for post in &run.board {
            if let Some(digest) = post.primary_image_digest() {
                if !digests.contains(&digest) {
                    digests.push(digest);
                }
            }
        }
        for digest in digests {
            let loaded = self.drawer_cache.domain_review.images.contains_key(&digest);
            let pending = self.drawer_cache.domain_review.in_flight_images.contains(&digest);
            if loaded || pending {
                continue;
            }
            self.drawer_cache.domain_review.in_flight_images.push(digest);
            let _ =
                turn.to(path::<Journal>(())).ask(&ReadArtifact { digest }, &DeskArtifactRead::ReviewImage { digest });
        }
    }

    fn inject_swarm_gate_with_role(
        &mut self,
        stage_key: u64,
        role: &'static str,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let index = usize::try_from(stage_key).unwrap_or(usize::MAX);
        let Some(run) = self.active_real_swarm_run() else {
            return Ok(());
        };
        let Some(stage) = run.stages.get(index) else {
            return Ok(());
        };
        let after_node = run
            .nodes
            .iter()
            .rev()
            .find(|node| node.stage_id == stage.id)
            .or_else(|| run.nodes.first())
            .map(|node| node.id.clone());
        let Some(after_node) = after_node else {
            return Ok(());
        };
        let action = StageSwarmAction::InjectExpertGate {
            run_id: run.run_id,
            stage_id: stage.id.clone(),
            after_node,
            role: Str::from_static(role),
        };
        self.send_stage_command(&StageBusCommand::Swarm(action), turn)
    }

    fn resolve_swarm_suggestion_by_key(
        &mut self,
        key: u64,
        resolution: SuggestionResolution,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let index = usize::try_from(key).unwrap_or(usize::MAX);
        let Some(run) = self.active_real_swarm_run() else {
            return Ok(());
        };
        let Some(item) = run.suggestions.get(index) else {
            return Ok(());
        };
        let action =
            StageSwarmAction::ResolveSuggestion { run_id: run.run_id, suggestion_id: item.suggestion_id, resolution };
        self.send_stage_command(&StageBusCommand::Swarm(action), turn)
    }

    fn answer_swarm_fork_by_key(
        &mut self,
        key: u64,
        approve_advance: bool,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let index = usize::try_from(key).unwrap_or(usize::MAX);
        let Some(run) = self.active_real_swarm_run() else {
            return Ok(());
        };
        let Some(fork) = run.active_forks.get(index) else {
            return Ok(());
        };
        let choice = if approve_advance {
            fork.options.first().cloned().unwrap_or_else(|| Str::from_static("Approve & Advance"))
        } else {
            fork.options.get(1).cloned().unwrap_or_else(|| Str::from_static("Request Rework"))
        };
        let action = StageSwarmAction::AnswerTasteFork {
            run_id: run.run_id,
            fork_id: fork.fork_id.clone(),
            choice,
            approve_advance,
        };
        self.send_stage_command(&StageBusCommand::Swarm(action), turn)
    }

    fn ensure_stage_outcomes_initialized(&mut self) {
        if self.drawer_cache.swarm.stage_outcomes_initialized {
            return;
        }
        self.drawer_cache.swarm.stage_outcomes_initialized = true;
        if let Some(first_stage) = self.displayed_swarm_summary().and_then(|run| run.stages.into_iter().next()) {
            if !self.drawer_cache.swarm.open_stage_outcomes.contains(&first_stage.id) {
                self.drawer_cache.swarm.open_stage_outcomes.push(first_stage.id);
            }
        }
    }

    fn selected_swarm_stage(&self) -> Option<StageSwarmStage> {
        let SwarmSelection::Stage(stage_id) = &self.drawer_cache.swarm.selection else {
            return None;
        };
        self.displayed_swarm_summary().and_then(|run| run.stages.into_iter().find(|stage| &stage.id == stage_id))
    }

    fn selected_swarm_node(&self) -> Option<StageSwarmNode> {
        let SwarmSelection::Node(node_id) = &self.drawer_cache.swarm.selection else {
            return None;
        };
        self.displayed_swarm_summary().and_then(|run| run.nodes.into_iter().find(|node| &node.id == node_id))
    }

    fn selected_real_swarm_node(&self) -> Option<(SwarmRunId, StageSwarmNode)> {
        let SwarmSelection::Node(node_id) = &self.drawer_cache.swarm.selection else {
            return None;
        };
        let run = self.active_real_swarm_run()?;
        let node = run.nodes.iter().find(|node| &node.id == node_id)?.clone();
        Some((run.run_id, node))
    }
}

fn collect_card_image_digests(card: &DomainReviewCard, digests: &mut Vec<Digest>) {
    for comp in &card.comparisons {
        if let Some(before) = comp.before_blob {
            let digest = before.digest();
            if !digests.contains(&digest) {
                digests.push(digest);
            }
        }
        let after = comp.after_blob.digest();
        if !digests.contains(&after) {
            digests.push(after);
        }
    }
}

fn fallback_visual_card_from_digests(title: &Str, digests: &[Digest]) -> Option<DomainReviewCard> {
    let comparisons: Vec<VisualComparison> = digests
        .iter()
        .enumerate()
        .filter_map(|(idx, digest)| {
            let after_blob = blob_ref_from_digest(*digest)?;
            Some(VisualComparison {
                label: text!("View {}", idx + 1),
                before_blob: None,
                after_blob,
                diff_note: Str::empty(),
                width_pixels: 0,
                height_pixels: 0,
            })
        })
        .collect();
    if comparisons.is_empty() {
        return None;
    }
    Some(DomainReviewCard {
        title: title.clone(),
        domain: ReviewDomain::Visual,
        summary: Str::empty(),
        comparisons,
        metrics: Vec::new(),
        critiques: Vec::new(),
        audio_ab: None,
    })
}

fn build_node_card_item(
    node_idx: usize,
    node: &StageSwarmNode,
    selection: &SwarmSelection,
    images: &BTreeMap<Digest, Pixels>,
    fallback: &Pixels,
) -> SwarmNodeCardItem {
    let selected = matches!(selection, SwarmSelection::Node(id) if id == &node.id);
    let kind_tone = match node.kind {
        StageSwarmNodeKind::Worker => SabiTone::Clean,
        StageSwarmNodeKind::ExpertGate => SabiTone::Warn,
        StageSwarmNodeKind::OwnerGate => SabiTone::Danger,
        StageSwarmNodeKind::Oracle | StageSwarmNodeKind::Watcher | StageSwarmNodeKind::Board => SabiTone::Muted,
    };
    let meta = if node.is_remote_transport {
        node.transport_label.clone()
    } else {
        node.branch.as_ref().map_or_else(
            || {
                if node.provider.is_empty() {
                    Str::empty()
                } else {
                    let provider_label = swarm_provider_display_label(node.provider.as_str());
                    text!("{provider_label} · {} · {}", node.model.as_str(), node.effort.as_str())
                }
            },
            HeadRef::to_ref_name,
        )
    };
    let has_meta = !meta.is_empty();
    let activity = format_node_activity_caption(node);
    let has_activity = !activity.is_empty();

    let is_visual_node =
        matches!(node.kind, StageSwarmNodeKind::Worker | StageSwarmNodeKind::ExpertGate | StageSwarmNodeKind::Oracle);
    let latest_round = node.visual_rounds.last();
    let thumb_digest = if is_visual_node {
        latest_round.map(|r| r.digest).or_else(|| node.artifact_digests.last().copied())
    } else {
        None
    };
    let thumb_pixels_opt = thumb_digest.and_then(|digest| images.get(&digest).cloned());
    let round_badge = latest_round.map_or_else(
        || {
            if thumb_digest.is_some() {
                if node.kind == StageSwarmNodeKind::Oracle {
                    Str::from_static("Oracle")
                } else {
                    text!("{} view(s)", node.artifact_digests.len())
                }
            } else {
                Str::empty()
            }
        },
        |round| round.badge.clone(),
    );

    SwarmNodeCardItem {
        key: u64::try_from(node_idx).unwrap_or(0),
        title: node.title.clone(),
        kind_label: Str::from_static(node.kind.label()),
        kind_tone,
        phase_label: Str::from_static(node_phase_label(node.phase)),
        phase_tone: node_phase_tone(node.phase),
        meta,
        has_meta,
        activity,
        has_activity,
        selected,
        has_thumb: thumb_digest.is_some(),
        thumb_ready: thumb_pixels_opt.is_some(),
        thumb_pixels: thumb_pixels_opt.unwrap_or_else(|| fallback.clone()),
        thumb_key: SWARM_NODE_THUMB_TAG | u64::try_from(node_idx).unwrap_or(0),
        has_round_badge: !round_badge.is_empty(),
        round_badge,
    }
}

const fn blueprint_for_segment(segment: u32) -> SwarmBlueprint {
    match segment {
        DRAFT_BLUEPRINT_COUNCIL => SwarmBlueprint::Council,
        DRAFT_BLUEPRINT_ATELIER => SwarmBlueprint::Atelier,
        DRAFT_BLUEPRINT_CRYSTALLIZE => SwarmBlueprint::Crystallize,
        _ => SwarmBlueprint::Foundry,
    }
}

fn format_node_activity_caption(node: &StageSwarmNode) -> Str {
    let active = node.active_tool.as_str().trim();
    match (node.tool_calls_count, active.is_empty()) {
        (0, true) => Str::empty(),
        (0, false) => text!("{active}…"),
        (1, true) => Str::from_static("1 tool"),
        (count, true) => text!("{count} tools"),
        (count, false) => text!("{count} tools · {active}…"),
    }
}

const fn node_phase_label(phase: NodePhase) -> &'static str {
    match phase {
        NodePhase::Idle => "idle",
        NodePhase::Queued => "queued",
        NodePhase::Working => "running",
        NodePhase::Hibernated => "hibernated",
        NodePhase::Waiting => "blocked",
        NodePhase::Done => "passed",
        NodePhase::Failed => "failed",
    }
}

const fn node_phase_tone(phase: NodePhase) -> SabiTone {
    match phase {
        NodePhase::Idle | NodePhase::Queued => SabiTone::Muted,
        NodePhase::Working | NodePhase::Done => SabiTone::Clean,
        NodePhase::Hibernated | NodePhase::Waiting => SabiTone::Warn,
        NodePhase::Failed => SabiTone::Danger,
    }
}

fn stage_status_tone(status: &str) -> SabiTone {
    match status {
        "pass" | "working" | "running" | "done" => SabiTone::Clean,
        "rework" | "taste-fork" | "waiting" | "paused" => SabiTone::Warn,
        "failed" => SabiTone::Danger,
        _ => SabiTone::Muted,
    }
}

fn matches_advisor_filter(category: SuggestionCategory, status: SuggestionStatus, filter: u32) -> bool {
    match filter {
        ADVISOR_FILTER_DISMISSED => status == SuggestionStatus::Dismissed,
        ADVISOR_FILTER_PERF => status != SuggestionStatus::Dismissed && category == SuggestionCategory::Perf,
        ADVISOR_FILTER_BOILERPLATE => {
            status != SuggestionStatus::Dismissed && category == SuggestionCategory::Boilerplate
        }
        ADVISOR_FILTER_SIMPLIFY => status != SuggestionStatus::Dismissed && category == SuggestionCategory::Simplify,
        _ => status != SuggestionStatus::Dismissed,
    }
}

fn swarm_placeholder_pixels() -> Pixels {
    Pixels::new(1, 1, vec![0, 0, 0, 0]).unwrap_or_else(|_| unreachable!("1x1 transparent RGBA buffer is always valid"))
}

fn project_artifact_request_item(idx: usize, req: &StageArtifactRequest, inbound: bool) -> SwarmArtifactRequestItem {
    let header = if inbound {
        text!("Inbound · {} (from {})", req.request_id, req.source_stage)
    } else {
        text!("Outbound · {} (to {})", req.request_id, req.target_project)
    };
    let (status_label, status_tone) = match req.status {
        StageArtifactRequestStatus::Pending => (Str::from_static("Pending"), SabiTone::Warn),
        StageArtifactRequestStatus::InProgress => (Str::from_static("In Progress"), SabiTone::Clean),
        StageArtifactRequestStatus::Fulfilled => {
            let label = req.fulfilled_digest.map_or_else(
                || Str::from_static("Fulfilled"),
                |digest| text!("Pinned · {}", short_digest_hex(digest).as_str()),
            );
            (label, SabiTone::Clean)
        }
        StageArtifactRequestStatus::Declined => (Str::from_static("Declined"), SabiTone::Danger),
    };
    let mut meta_parts: Vec<String> = Vec::new();
    if let Some(mount) = &req.mount_path {
        meta_parts.push(format!("mount: {}", mount.as_str()));
    }
    if !req.oracle_constraints.is_empty() {
        let joined = req.oracle_constraints.iter().map(Str::as_str).collect::<Vec<_>>().join(", ");
        meta_parts.push(format!("oracles: {joined}"));
    }
    if let Some(reason) = &req.decline_reason {
        meta_parts.push(format!("reason: {}", reason.as_str()));
    }
    let meta = Str::from_owned(meta_parts.join(" · "));
    let has_meta = !meta.is_empty();
    let can_launch = inbound && req.status == StageArtifactRequestStatus::Pending;
    let can_resolve =
        inbound && matches!(req.status, StageArtifactRequestStatus::Pending | StageArtifactRequestStatus::InProgress);

    SwarmArtifactRequestItem {
        key: u64::try_from(idx).unwrap_or(0),
        header,
        specification: req.specification.clone(),
        meta,
        has_meta,
        status_label,
        status_tone,
        can_launch,
        can_resolve,
    }
}

/// Maps raw provider slugs (`agy`, `claude`, `codex`, `gemini`) to plain-English product names for Swarm cards.
#[must_use]
pub fn swarm_provider_display_label(raw: &str) -> &str {
    match raw {
        "agy" | "antigravity" => "Antigravity",
        "claude" => "Claude",
        "codex" => "Codex",
        "gemini" => "Gemini",
        other => other,
    }
}

/// Concise 1-line summary describing a Swarm blueprint's stages in plain English.
#[must_use]
pub const fn swarm_blueprint_subtitle(blueprint: SwarmBlueprint) -> &'static str {
    match blueprint {
        SwarmBlueprint::Foundry | SwarmBlueprint::Custom => "Foundry: Plan → Build → Review",
        SwarmBlueprint::Council => "Council: Parallel perspectives → Synthesis",
        SwarmBlueprint::Atelier => "Atelier: Design → Implement → Polish",
        SwarmBlueprint::Crystallize => "Crystallize: Audit → Harden → Verify",
    }
}

/// Whether `stage_id` is a non-sequential background observer rail (contains only `Watcher` or `Board` nodes).
fn is_background_swarm_stage(run: &StageSwarmSummary, stage_id: &StageId) -> bool {
    let mut has_node = false;
    for node in &run.nodes {
        if node.stage_id == *stage_id {
            has_node = true;
            if !matches!(node.kind, StageSwarmNodeKind::Watcher | StageSwarmNodeKind::Board) {
                return false;
            }
        }
    }

    has_node
}

/// Whether `stage_idx` in `run.stages` transitions sequentially to `stage_idx + 1` (never emitting a trailing arrow
/// after the last sequential stage before a wrapped background watcher rail).
#[must_use]
pub fn stage_has_sequential_next_edge(run: &StageSwarmSummary, stage_idx: usize) -> bool {
    let Some(current) = run.stages.get(stage_idx) else {
        return false;
    };
    let Some(next) = run.stages.get(stage_idx + 1) else {
        return false;
    };

    !is_background_swarm_stage(run, &current.id) && !is_background_swarm_stage(run, &next.id)
}

#[cfg(test)]
mod topology_and_copy_tests {
    use super::{stage_has_sequential_next_edge, swarm_blueprint_subtitle, swarm_provider_display_label};
    use aethereal_bloomery_stage::{StageId as WorkspaceStageId, project_blueprint_preview};
    use aethereal_bloomery_swarm::SwarmBlueprint;
    use aethereal_data::Str;

    #[test]
    fn foundry_atelier_and_crystallize_never_emit_dangling_arrow_before_background_watcher_rail() {
        // Catches a dangling trailing `->` arrow after the last sequential stage before a wrapped Background Hygiene rail.
        let foundry =
            project_blueprint_preview(SwarmBlueprint::Foundry, WorkspaceStageId::Void, Str::empty(), Str::empty());
        let foundry_edges: Vec<bool> =
            (0..foundry.stages.len()).map(|idx| stage_has_sequential_next_edge(&foundry, idx)).collect();
        assert_eq!(foundry_edges, vec![true, true, false, false]);

        let atelier =
            project_blueprint_preview(SwarmBlueprint::Atelier, WorkspaceStageId::Void, Str::empty(), Str::empty());
        let atelier_edges: Vec<bool> =
            (0..atelier.stages.len()).map(|idx| stage_has_sequential_next_edge(&atelier, idx)).collect();
        assert_eq!(atelier_edges, vec![true, false, false]);

        let crystallize =
            project_blueprint_preview(SwarmBlueprint::Crystallize, WorkspaceStageId::Void, Str::empty(), Str::empty());
        let crystallize_edges: Vec<bool> =
            (0..crystallize.stages.len()).map(|idx| stage_has_sequential_next_edge(&crystallize, idx)).collect();
        assert_eq!(crystallize_edges, vec![true, false, false]);

        let council =
            project_blueprint_preview(SwarmBlueprint::Council, WorkspaceStageId::Void, Str::empty(), Str::empty());
        let council_edges: Vec<bool> =
            (0..council.stages.len()).map(|idx| stage_has_sequential_next_edge(&council, idx)).collect();
        assert_eq!(council_edges, vec![true, false]);
    }

    #[test]
    fn swarm_provider_labels_replace_agy_with_antigravity_and_blueprints_have_plain_subtitles() {
        // Catches raw internal `agy` provider slug leaking into Swarm DAG node cards or missing blueprint subtitles.
        assert_eq!(swarm_provider_display_label("agy"), "Antigravity");
        assert_eq!(swarm_provider_display_label("claude"), "Claude");
        assert_eq!(swarm_provider_display_label("codex"), "Codex");
        assert_eq!(swarm_provider_display_label("gemini"), "Gemini");
        assert!(swarm_blueprint_subtitle(SwarmBlueprint::Foundry).contains("Plan → Build → Review"));
        assert!(swarm_blueprint_subtitle(SwarmBlueprint::Council).contains("Parallel perspectives → Synthesis"));
        assert!(swarm_blueprint_subtitle(SwarmBlueprint::Atelier).contains("Design → Implement → Polish"));
        assert!(swarm_blueprint_subtitle(SwarmBlueprint::Crystallize).contains("Audit → Harden → Verify"));
    }
}
