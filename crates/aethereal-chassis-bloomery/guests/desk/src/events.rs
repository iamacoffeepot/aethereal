//! Declarative UI event handlers bound by `#[aethereal_ui::events]` for [`Desk`].

use crate::desk_state::{ActiveAgent, HistoryFilter, MergingPatch, OpenAgentStage};
use crate::desk_state::{OpenReview, PenPreview};
use crate::items::{
    CHIP_PAYLOAD_MASK, DrawerTab, EffortLevel, PIN_CHIP_TAG, QueueFilter, QueuedMessage, REC_CHIP_TAG, RailSide,
    RecordedSequence, RecordingSession, SCRATCHPAD_SUBTAB_SENTINEL, STROKE_CHIP_TAG, StageLens, stage_display_name,
    strip_token_from_draft,
};
use crate::{BloomModalNode, Desk, DeskNode, ProjectsSidebarNode, ReviewStageNode};
use aethereal_actor::{Fault, Tick, Turn};
use aethereal_bloomery_bundle::BundleMode;
use aethereal_bloomery_desk_ui::canvas::{
    DragAction, InspectAction, ResizeAction, StageCanvasAction, ToolMode, WindowChromeAction,
};
use aethereal_bloomery_desk_ui::review;
use aethereal_bloomery_desk_ui::state::{Submission, Visibility};
use aethereal_bloomery_desk_ui::styles::WorkbenchTheme;
use aethereal_bloomery_stage::{
    AttentionVerdict, StageAgentAction, StageBusCommand, StageHibernationPolicy, SteeringCadence,
};
use aethereal_bloomery_views::{DeskRequested, Stroke};
use aethereal_data::{Str, text};
use aethereal_ui::EventData;
use aethereal_ui::markdown::Document;
use core::mem;

#[aethereal_ui::events]
impl Desk {
    pub fn toggle_play_direct(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if self.state.visibility() == Visibility::Open {
            self.enter_play_mode(turn)
        } else {
            self.enter_direct_mode(turn)
        }
    }

    pub fn toggle_stage_paused(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if self.is_on_void() {
            return Ok(());
        }
        self.step_pending.clear();
        let next = !self.active_stage_paused();
        self.set_stage_paused(next, turn)
    }

    pub fn step_stage_once(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.step_pending.clear();
        self.step_stage_frames(1, turn)
    }

    pub fn step_stage_five(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.enqueue_animated_step(5, turn)
    }

    pub fn step_stage_thirty(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.enqueue_animated_step(30, turn)
    }

    pub fn toggle_step_recording(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if !self.is_on_playable_stage() {
            return Ok(());
        }
        if !self.recording.active {
            let id = self.next_recording_id;
            self.next_recording_id = self.next_recording_id.saturating_add(1);
            let stage = Str::copy_str(self.active_stage_id());
            self.recording = RecordingSession { active: true, id, stage, frames: Vec::new() };
            turn.subscribe::<Tick>();
            return Ok(());
        }
        if self.recording.frames.is_empty() {
            self.record_step_frame(Str::from_static("snapshot"), turn)?;
        }
        let completed = mem::take(&mut self.recording);
        self.recordings.push(RecordedSequence { id: completed.id, stage: completed.stage, frames: completed.frames });
        self.settle_focus();
        Ok(())
    }

    pub fn toggle_projects_sidebar(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.close_popovers();
        self.projects_sidebar_open = !self.projects_sidebar_open;
        if self.projects_sidebar_open {
            let active_id = Str::copy_str(self.active_stage_id());
            self.ensure_project_expanded(&active_id);
        }
        self.sync_stage_rect(turn)?;
        self.settle_focus();
        Ok(())
    }

    pub fn toggle_right_panel(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.toggle_play_direct(turn)
    }

    pub fn select_drawer_chat(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.drawer_tab = DrawerTab::Chat;
        self.queue_open = false;
        self.settle_focus();
        self.sync_stage_rect(turn)
    }

    pub fn project_ctx_new_agent(&mut self, turn: &mut Turn<'_, Self>, index: u64) -> Result<(), Fault> {
        self.select_stage_by_index(turn, index)?;
        if !self.right_panel_open() {
            self.enter_direct_mode(turn)?;
        }
        self.drawer_tab = DrawerTab::Chat;
        self.create_new_agent(turn)
    }

    pub fn project_ctx_open_files(&mut self, turn: &mut Turn<'_, Self>, index: u64) -> Result<(), Fault> {
        self.select_stage_by_index(turn, index)?;
        if !self.right_panel_open() {
            self.enter_direct_mode(turn)?;
        }
        self.select_drawer_files(turn)
    }

    pub fn project_ctx_open_queue(&mut self, turn: &mut Turn<'_, Self>, index: u64) -> Result<(), Fault> {
        self.select_stage_by_index(turn, index)?;
        if !self.right_panel_open() {
            self.enter_direct_mode(turn)?;
        }
        self.select_drawer_queue(turn)
    }

    pub fn select_agent_tab(&mut self, turn: &mut Turn<'_, Self>, key: u64) -> Result<(), Fault> {
        self.select_agent_tab_by_key(key, turn)
    }

    pub fn close_agent_tab_clicked(&mut self, turn: &mut Turn<'_, Self>, key: u64) -> Result<(), Fault> {
        self.close_agent_tab_by_key(key, turn)
    }

    pub fn rename_agent_tab(&mut self, turn: &mut Turn<'_, Self>, key: u64) -> Result<(), Fault> {
        self.start_rename_agent_by_key(key, turn)
    }

    pub fn compact_agent_tab(&mut self, turn: &mut Turn<'_, Self>, key: u64) -> Result<(), Fault> {
        self.compact_agent_by_key(key, turn)
    }

    pub fn toggle_archive_agent_tab(&mut self, turn: &mut Turn<'_, Self>, key: u64) -> Result<(), Fault> {
        self.toggle_archive_agent_by_key(key, turn)
    }

    pub fn open_history_popover_agent(&mut self, turn: &mut Turn<'_, Self>, agent_id: u64) -> Result<(), Fault> {
        self.open_history_agent_inline(agent_id, turn)
    }

    pub fn readonly_footer_clicked(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if let Some(agent) = self.active_agent_summary().cloned() {
            if agent.roster == aethereal_bloomery_stage::StageAgentRoster::Archived {
                return self.restore_and_open_agent(agent.id, turn);
            }
        }
        self.create_new_agent(turn)
    }

    pub fn select_model_direct(&mut self, turn: &mut Turn<'_, Self>, index: u64) -> Result<(), Fault> {
        self.select_model_with_sticky_effort(index, turn)
    }

    pub fn select_model_effort(&mut self, turn: &mut Turn<'_, Self>, key: u64) -> Result<(), Fault> {
        self.select_model_and_effort_key(key, turn)
    }

    pub fn toggle_project_expanded(&mut self, index: u64) {
        let Some(stage_id) = self.project_entry_id(index) else {
            return;
        };
        if let Some(pos) = self.expanded_projects.iter().position(|item| item == &stage_id) {
            self.expanded_projects.remove(pos);
        } else {
            self.expanded_projects.push(stage_id);
        }
    }

    pub fn toggle_archived_section(&mut self) {
        if self.has_archived_projects() {
            self.archived_section_open = !self.archived_section_open;
        } else {
            self.archived_section_open = false;
        }
    }

    pub fn archive_project(&mut self, turn: &mut Turn<'_, Self>, index: u64) -> Result<(), Fault> {
        let entries = self.all_project_entries();
        let Some((stage_id, _, _)) = entries.get(usize::try_from(index).unwrap_or(usize::MAX)).cloned() else {
            return Ok(());
        };
        if aethereal_bloomery_stage::is_void_stage(stage_id.as_str()) {
            return Ok(());
        }
        if !self.is_stage_archived(stage_id.as_str()) {
            self.archived_stages.push(stage_id.clone());
        }
        if self.active_stage_id() == stage_id.as_str() {
            let next_active = entries
                .into_iter()
                .map(|(id, _, _)| id)
                .find(|id| !self.is_stage_archived(id.as_str()) && !self.is_stage_deleted(id.as_str()))
                .unwrap_or_else(|| Str::from_static(aethereal_bloomery_stage::VOID_STAGE_ID));
            self.select_stage(next_active, turn)?;
        }
        Ok(())
    }

    pub fn restore_archived_project(&mut self, index: u64) {
        let Some(stage_id) = self.project_entry_id(index) else {
            return;
        };
        self.archived_stages.retain(|archived| archived != &stage_id);
        self.deleted_stages.retain(|deleted| deleted != &stage_id);
        self.ensure_project_expanded(&stage_id);
        if !self.has_archived_projects() {
            self.archived_section_open = false;
        }
    }

    pub fn soft_delete_archived_project(&mut self, index: u64) {
        let Some(stage_id) = self.project_entry_id(index) else {
            return;
        };
        self.archived_stages.retain(|archived| archived != &stage_id);
        if !self.is_stage_deleted(stage_id.as_str()) {
            self.deleted_stages.push(stage_id);
        }
        if !self.has_archived_projects() {
            self.archived_section_open = false;
        }
    }

    pub fn select_project_subtab(&mut self, turn: &mut Turn<'_, Self>, key: u64) -> Result<(), Fault> {
        let stage_index = key >> 32;
        let patch_id = key & 0xffff_ffff;
        let Some(stage_id) = self.project_entry_id(stage_index) else {
            return Ok(());
        };
        if patch_id == 0 {
            self.select_stage(stage_id, turn)?;
            self.set_active_lens(StageLens::Game, turn)?;
            self.sync_stage_rect(turn)?;
            self.settle_focus();
            return Ok(());
        }
        if patch_id == SCRATCHPAD_SUBTAB_SENTINEL {
            self.select_stage(stage_id, turn)?;
            self.set_active_lens(StageLens::Scratchpad, turn)?;
            self.sync_stage_rect(turn)?;
            self.settle_focus();
            return Ok(());
        }
        self.select_stage(stage_id, turn)?;
        self.open_review = OpenReview::Patch(patch_id);
        self.set_active_lens(StageLens::Review { patch_id, live_preview: false }, turn)?;
        self.refresh_review_view_cache();
        self.sync_stage_rect(turn)?;
        self.settle_focus();
        Ok(())
    }

    pub fn toggle_agent_history_section(&mut self) {
        self.agent_history_open = !self.agent_history_open;
    }

    pub fn select_main_agent(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.switch_active_agent(ActiveAgent::Main, turn)
    }

    pub fn select_agent(&mut self, turn: &mut Turn<'_, Self>, agent_id: u64) -> Result<(), Fault> {
        self.drawer_tab = DrawerTab::Chat;
        if !self.right_panel_open() {
            self.enter_direct_mode(turn)?;
        }
        self.switch_active_agent(ActiveAgent::Agent(agent_id), turn)
    }

    pub fn pop_active_agent_to_stage(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if let ActiveAgent::Agent(agent_id) = self.active_agent {
            self.pop_agent_to_stage(agent_id, turn)?;
        }
        Ok(())
    }

    pub fn pop_agent_card_to_stage(&mut self, turn: &mut Turn<'_, Self>, agent_id: u64) -> Result<(), Fault> {
        self.pop_agent_to_stage(agent_id, turn)
    }

    pub fn select_agent_lens(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if let OpenAgentStage::Agent(agent_id) = self.open_agent_stage {
            self.set_active_lens(StageLens::Agent { agent_id }, turn)?;
            self.sync_stage_rect(turn)?;
        }
        Ok(())
    }

    pub fn close_agent_stage_tab(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.close_agent_stage(turn)
    }

    pub fn open_stage_agent_in_dock(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if let OpenAgentStage::Agent(agent_id) = self.open_agent_stage {
            self.close_agent_stage(turn)?;
            self.switch_active_agent(ActiveAgent::Agent(agent_id), turn)?;
        }
        Ok(())
    }

    pub fn new_agent_clicked(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.drawer_tab = DrawerTab::Chat;
        self.create_new_agent(turn)
    }

    pub fn toggle_agent_pin(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.toggle_active_agent_pin(turn)
    }

    pub fn start_rename_agent(&mut self) {
        self.begin_rename_active_agent();
    }

    #[allow(clippy::needless_pass_by_value, reason = "aethereal_ui::events passes owned String payload")]
    pub fn typed_agent_rename(&mut self, value: String) {
        self.agent_rename.set_draft(Str::from_owned(value));
    }

    pub fn submit_agent_rename(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.commit_rename_agent(turn)
    }

    pub fn cancel_agent_rename(&mut self) {
        self.agent_rename.cancel();
    }

    pub fn toggle_agent_scope(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.toggle_active_agent_scope(turn)
    }

    pub fn archive_agent_clicked(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.archive_active_agent(turn)
    }

    pub fn restore_agent_clicked(&mut self, turn: &mut Turn<'_, Self>, agent_id: u64) -> Result<(), Fault> {
        self.restore_and_open_agent(agent_id, turn)
    }

    pub fn recover_agent_clicked(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.recover_active_agent(turn)
    }

    pub fn open_agent_review_clicked(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.open_active_agent_review(turn)
    }

    pub fn open_worker_chat(&mut self, turn: &mut Turn<'_, Self>, worker_id: u64) -> Result<(), Fault> {
        if self.stage_hub.agents.iter().any(|agent| agent.id == worker_id) {
            self.drawer_tab = DrawerTab::Chat;
            self.switch_active_agent(ActiveAgent::Agent(worker_id), turn)?;
        }
        Ok(())
    }

    pub fn set_theme_sumi(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.theme = WorkbenchTheme::Sumi;
        self.refresh_file_view_cache();
        self.sync_theme_to_stage_bus(turn)
    }

    pub fn set_theme_obsidian(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.theme = WorkbenchTheme::Obsidian;
        self.refresh_file_view_cache();
        self.sync_theme_to_stage_bus(turn)
    }

    pub fn set_theme_kuro(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.theme = WorkbenchTheme::Kuro;
        self.refresh_file_view_cache();
        self.sync_theme_to_stage_bus(turn)
    }

    pub fn set_theme_washi(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.theme = WorkbenchTheme::Washi;
        self.refresh_file_view_cache();
        self.sync_theme_to_stage_bus(turn)
    }

    pub fn set_ui_scale_percent(&mut self, percent: u16, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.ui_scale_percent = percent.clamp(85, 160);
        self.ui.set_ui_scale(f32::from(self.ui_scale_percent) / 100.0);
        self.sync_stage_rect(turn)
    }

    pub fn set_ui_scale_100(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.set_ui_scale_percent(100, turn)
    }

    pub fn set_ui_scale_115(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.set_ui_scale_percent(115, turn)
    }

    pub fn set_ui_scale_130(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.set_ui_scale_percent(130, turn)
    }

    pub fn toggle_review_file_section(&mut self, file_index: usize) {
        let Some(patch) = self.open_review_patch() else {
            return;
        };
        let files = review::parse_patch_files(patch);
        let Some(file) = files.get(file_index) else {
            return;
        };
        if let Some(pos) = self.collapsed_review_files.iter().position(|p| p == &file.path) {
            self.collapsed_review_files.remove(pos);
        } else {
            self.collapsed_review_files.push(file.path.clone());
        }
        self.refresh_review_view_cache();
    }

    pub fn set_dock_left(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.rail_side = RailSide::Left;
        self.sync_stage_rect(turn)
    }

    pub fn set_dock_right(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.rail_side = RailSide::Right;
        self.sync_stage_rect(turn)
    }

    pub fn toggle_review_cost_panel(&mut self) {
        self.review_sabi_panel.toggle_cost();
        if self.review_sabi_panel.is_cost() {
            self.ui.jump(&DeskNode::ReviewStage(ReviewStageNode::ReviewDiffScroll).path(), aethereal_ui::Jump::Item(0));
        }
    }

    pub fn toggle_review_attention_panel(&mut self) {
        self.review_sabi_panel.toggle_attention();
        if self.review_sabi_panel.is_attention() {
            self.ui.jump(&DeskNode::ReviewStage(ReviewStageNode::ReviewDiffScroll).path(), aethereal_ui::Jump::Item(0));
        }
    }

    pub fn open_review_attention_panel(&mut self) {
        self.review_sabi_panel.open_attention();
        self.ui.jump(&DeskNode::ReviewStage(ReviewStageNode::ReviewDiffScroll).path(), aethereal_ui::Jump::Item(0));
    }

    pub fn set_cadence_per_edit(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.apply_steering_cadence(SteeringCadence::PerEdit, turn)
    }

    pub fn set_cadence_per_compile(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.apply_steering_cadence(SteeringCadence::PerCompile, turn)
    }

    pub fn set_cadence_pre_pr(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.apply_steering_cadence(SteeringCadence::PrePr, turn)
    }

    pub fn mark_attention_helpful(&mut self, turn: &mut Turn<'_, Self>, index: u64) -> Result<(), Fault> {
        self.record_review_verdict(index, AttentionVerdict::RealCatch, turn)
    }

    pub fn mark_attention_noise(&mut self, turn: &mut Turn<'_, Self>, index: u64) -> Result<(), Fault> {
        self.record_review_verdict(index, AttentionVerdict::Noise, turn)
    }

    pub fn mark_attention_taste(&mut self, turn: &mut Turn<'_, Self>, index: u64) -> Result<(), Fault> {
        self.record_review_verdict(index, AttentionVerdict::TasteOnly, turn)
    }

    pub fn set_effort_high(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.select_effort_level(EffortLevel::High, turn)
    }

    pub fn set_effort_med(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.select_effort_level(EffortLevel::Med, turn)
    }

    pub fn set_effort_low(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.select_effort_level(EffortLevel::Low, turn)
    }

    pub fn select_profile_option(&mut self, turn: &mut Turn<'_, Self>, id: u64) -> Result<(), Fault> {
        self.select_profile_by_index(id, turn)
    }

    pub fn select_model_option(&mut self, turn: &mut Turn<'_, Self>, id: u64) -> Result<(), Fault> {
        self.select_model_by_index(id, turn)
    }

    pub fn set_hibernation_off(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let mut next = self.runtime_settings();
        next.idle_hibernation = StageHibernationPolicy::Off;
        self.update_runtime_settings(next, turn)
    }

    pub fn set_hibernation_5m(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let mut next = self.runtime_settings();
        next.idle_hibernation = StageHibernationPolicy::AfterSeconds(300);
        self.update_runtime_settings(next, turn)
    }

    pub fn set_hibernation_15m(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let mut next = self.runtime_settings();
        next.idle_hibernation = StageHibernationPolicy::AfterSeconds(900);
        self.update_runtime_settings(next, turn)
    }

    pub fn toggle_auto_compact_on_hibernate(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let mut next = self.runtime_settings();
        next.auto_compact_on_hibernate = !next.auto_compact_on_hibernate;
        self.update_runtime_settings(next, turn)
    }

    pub fn set_lru_cap_4(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let mut next = self.runtime_settings();
        next.active_lru_cap = 4;
        self.update_runtime_settings(next, turn)
    }

    pub fn set_lru_cap_8(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let mut next = self.runtime_settings();
        next.active_lru_cap = 8;
        self.update_runtime_settings(next, turn)
    }

    pub fn set_lru_cap_12(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let mut next = self.runtime_settings();
        next.active_lru_cap = 12;
        self.update_runtime_settings(next, turn)
    }

    pub fn open_history_lens(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.open_history_stage(turn)
    }

    pub fn close_history_lens(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.close_history_stage(turn)
    }

    pub fn set_history_filter_all(&mut self) {
        self.history_filter = HistoryFilter::All;
    }

    pub fn set_history_filter_recent(&mut self) {
        self.history_filter = HistoryFilter::Recent;
    }

    pub fn set_history_filter_archived(&mut self) {
        self.history_filter = HistoryFilter::Archived;
    }

    #[allow(clippy::needless_pass_by_value, reason = "aethereal_ui::events passes owned String payload")]
    pub fn typed_history_search(&mut self, value: String) {
        self.history_search = Str::from_owned(value);
    }

    pub fn archive_history_agent_clicked(&mut self, turn: &mut Turn<'_, Self>, agent_id: u64) -> Result<(), Fault> {
        self.archive_agent_by_id(agent_id, turn)
    }

    pub fn delete_history_agent_clicked(&mut self, turn: &mut Turn<'_, Self>, agent_id: u64) -> Result<(), Fault> {
        self.delete_agent_by_id(agent_id, turn)
    }

    pub fn toggle_file_markdown_mode(&mut self) {
        self.file_markdown_rendered = !self.file_markdown_rendered;
    }

    pub fn switch_to_void(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.select_stage(Str::from_static(aethereal_bloomery_stage::VOID_STAGE_ID), turn)
    }

    pub fn select_stage_by_index(&mut self, turn: &mut Turn<'_, Self>, index: u64) -> Result<(), Fault> {
        let Some(stage_id) = self.project_entry_id(index) else {
            return Ok(());
        };
        self.select_stage(stage_id, turn)
    }

    pub fn create_blank_stage(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.close_popovers();
        self.set_active_lens(StageLens::Game, turn)?;
        let _ = self.open_review.close();
        self.refresh_review_view_cache();
        self.send_stage_command(&StageBusCommand::CreateBlankStage { title: Str::empty() }, turn)?;
        self.settle_focus();
        Ok(())
    }

    pub fn select_game_lens(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.set_active_lens(StageLens::Game, turn)?;
        self.sync_stage_rect(turn)?;
        self.settle_focus();
        Ok(())
    }

    pub fn select_scratchpad_lens(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.set_active_lens(StageLens::Scratchpad, turn)?;
        self.sync_stage_rect(turn)?;
        self.settle_focus();
        Ok(())
    }

    pub fn select_review_lens(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Some(patch_id) = self.open_review.patch_id() else {
            return Ok(());
        };
        if self.is_review_live_mode() {
            return self.set_review_mode_diff(turn);
        }
        self.set_active_lens(StageLens::Review { patch_id, live_preview: false }, turn)?;
        self.sync_stage_rect(turn)?;
        self.settle_focus();
        Ok(())
    }

    pub fn open_patch_review(&mut self, turn: &mut Turn<'_, Self>, id: u64) -> Result<(), Fault> {
        let Some(patch) = self.stage_hub.patches.iter().find(|item| item.id == id).cloned() else {
            return Ok(());
        };
        if self.active_stage_id() != patch.stage.as_str() {
            self.select_stage(patch.stage, turn)?;
        }
        self.open_review = OpenReview::Patch(id);
        if patch.attention.has_overrides() {
            self.review_sabi_panel.open_attention();
        } else {
            self.review_sabi_panel.close();
        }
        self.refresh_review_view_cache();
        self.set_active_lens(StageLens::Review { patch_id: id, live_preview: false }, turn)?;
        self.sync_stage_rect(turn)?;
        self.settle_focus();
        Ok(())
    }

    pub fn toggle_review_preview(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if self.is_review_live_mode() {
            self.set_review_mode_diff(turn)
        } else {
            self.set_review_mode_live(turn)
        }
    }

    pub fn set_review_mode_diff(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Some(patch_id) = self.open_review.patch_id() else {
            return Ok(());
        };
        if self.stage_hub.patches.iter().any(|item| item.id == patch_id && item.previewing) {
            self.send_stage_command(&StageBusCommand::TogglePreviewPatch(patch_id), turn)?;
            if self.is_sandbox() {
                return self.sync_stage_rect(turn);
            }
            return Ok(());
        }
        self.set_active_lens(StageLens::Review { patch_id, live_preview: false }, turn)?;
        self.sync_stage_rect(turn)
    }

    pub fn set_review_mode_live(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Some(patch_id) = self.open_review.patch_id() else {
            return Ok(());
        };
        if let Some(patch) = self.stage_hub.patches.iter().find(|item| item.id == patch_id) {
            if patch.previewing {
                self.set_active_lens(StageLens::Review { patch_id, live_preview: true }, turn)?;
                return self.sync_stage_rect(turn);
            }
            self.send_stage_command(&StageBusCommand::TogglePreviewPatch(patch_id), turn)?;
            if self.is_sandbox() {
                return self.sync_stage_rect(turn);
            }
        }
        Ok(())
    }

    pub fn select_drawer_queue(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.drawer_tab = DrawerTab::Queue;
        self.queue_open = true;
        self.sync_stage_rect(turn)
    }

    pub fn set_queue_filter_all(&mut self) {
        self.queue_filter = QueueFilter::All;
    }

    pub fn set_queue_filter_current(&mut self) {
        if !self.is_on_void() {
            self.queue_filter = QueueFilter::CurrentProject;
        }
    }

    pub fn toggle_workers_section(&mut self) {
        if self.has_filtered_workers() {
            self.workers_section_open = !self.workers_section_open;
        }
    }

    pub fn toggle_patches_section(&mut self) {
        if self.has_filtered_patches() {
            self.patches_section_open = !self.patches_section_open;
        }
    }

    pub fn pin_review_line(&mut self, row_id: u64) {
        self.pin_review_diff_row(row_id);
    }

    pub fn select_drawer_files(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.drawer_tab = DrawerTab::Files;
        self.queue_open = true;
        if self.file_dir_stack.is_empty() {
            self.request_file_browser_root(turn)?;
        }
        self.sync_stage_rect(turn)
    }

    pub fn file_browser_refresh(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.request_file_browser_root(turn)
    }

    pub fn file_browser_up(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if self.file_dir_stack.len() <= 1 {
            return Ok(());
        }
        self.file_dir_stack.pop();
        if let Some((label, tree)) = self.file_dir_stack.last().cloned() {
            self.request_tree_artifact(label, tree, false, turn)?;
        }
        Ok(())
    }

    pub fn select_file_lens(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if self.file_has_open_file() {
            self.set_active_lens(StageLens::File, turn)?;
        }
        self.sync_stage_rect(turn)
    }

    pub fn close_file_lens(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.file_open.close();
        self.file_open_lines.clear();
        self.refresh_file_view_cache();
        if self.active_lens == StageLens::File {
            self.set_active_lens(StageLens::Game, turn)?;
        }
        self.sync_stage_rect(turn)
    }

    pub fn select_file_branch(&mut self, turn: &mut Turn<'_, Self>, index: u64) -> Result<(), Fault> {
        let Ok(idx) = usize::try_from(index) else {
            return Ok(());
        };
        let Some((name, tree)) = self.file_branches.get(idx).cloned() else {
            return Ok(());
        };
        self.file_branch = name;
        self.file_dir_stack.clear();
        self.file_search_query = Str::empty();
        self.request_branch_index(tree, turn)?;
        self.request_tree_artifact(Str::from_static("root"), tree, true, turn)
    }

    pub fn typed_file_search(&mut self, value: String) {
        self.file_search_query = Str::from_owned(value);
    }

    pub fn clear_file_search(&mut self) {
        self.file_search_query = Str::empty();
    }

    pub fn toggle_files_drawer(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.close_popovers();
        if self.state.visibility() == Visibility::Minimized {
            self.queue_open = true;
            self.drawer_tab = DrawerTab::Files;
            if self.file_dir_stack.is_empty() {
                self.request_file_browser_root(turn)?;
            }
            return self.enter_direct_mode(turn);
        }
        if self.queue_open && self.drawer_tab == DrawerTab::Files {
            self.queue_open = false;
        } else {
            self.queue_open = true;
            self.drawer_tab = DrawerTab::Files;
            if self.file_dir_stack.is_empty() {
                self.request_file_browser_root(turn)?;
            }
        }
        self.sync_stage_rect(turn)
    }

    pub fn file_browser_open(&mut self, turn: &mut Turn<'_, Self>, index: u64) -> Result<(), Fault> {
        if let Some(indexed) = self.file_branch_index.iter().find(|item| item.index == index).cloned() {
            if let Some(blob) = indexed.blob {
                return self.request_file_artifact(indexed.name, blob, turn);
            }
        }
        let Some(entry) = self.file_entries.iter().find(|item| item.index == index).cloned() else {
            return Ok(());
        };
        if let Some(tree) = entry.tree {
            self.file_search_query = Str::empty();
            return self.request_tree_artifact(entry.name, tree, true, turn);
        }
        if let Some(blob) = entry.blob {
            let mut full_path = String::new();
            for (idx, (seg, _)) in self.file_dir_stack.iter().enumerate() {
                if idx > 0 {
                    if !full_path.is_empty() {
                        full_path.push('/');
                    }
                    full_path.push_str(seg.as_str());
                }
            }
            if !full_path.is_empty() {
                full_path.push('/');
            }
            full_path.push_str(entry.name.as_str());
            return self.request_file_artifact(Str::from_owned(full_path), blob, turn);
        }
        Ok(())
    }

    pub fn close_patch_review(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if let Some(patch_id) = self.open_review.close() {
            self.review_sabi_panel.close();
            self.refresh_review_view_cache();
            if self.stage_hub.patches.iter().any(|item| item.id == patch_id && item.previewing) {
                self.send_stage_command(&StageBusCommand::TogglePreviewPatch(patch_id), turn)?;
            }
            if matches!(self.active_lens, StageLens::Review { .. }) {
                self.active_lens = StageLens::Game;
            }
        }
        self.sync_stage_rect(turn)
    }

    pub fn merge_open_review_patch(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Some(patch_id) = self.open_review.patch_id() else {
            return Ok(());
        };
        if self.merging_patch.is_patch(patch_id) {
            return Ok(());
        }
        if self.review_patch_clean() {
            self.merging_patch = MergingPatch::Merging(patch_id);
            return self.send_stage_command(&StageBusCommand::CompletePatch(patch_id), turn);
        }
        self.ask_main_to_resolve_patch(patch_id);
        Ok(())
    }

    pub fn discard_open_review_patch(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Some(patch_id) = self.open_review.patch_id() else {
            return Ok(());
        };
        self.discard_patch(turn, patch_id)
    }

    pub fn send_queued_message_now(&mut self, turn: &mut Turn<'_, Self>, id: u64) -> Result<(), Fault> {
        let Some(pos) = self.queued_messages.iter().position(|item| item.id == id) else {
            return Ok(());
        };
        let queued = self.queued_messages.remove(pos);
        if self.is_waiting() {
            self.interrupt_active_turn(turn)?;
        }
        self.dispatch_queued_message(queued, turn)?;
        self.focus_line();
        Ok(())
    }

    pub fn remove_queued_message(&mut self, id: u64) {
        self.queued_messages.retain(|item| item.id != id);
        self.focus_line();
    }

    pub fn remove_attachment_chip(&mut self, encoded_id: u64) {
        let tag = encoded_id & !CHIP_PAYLOAD_MASK;
        let payload = encoded_id & CHIP_PAYLOAD_MASK;
        if tag == PIN_CHIP_TAG {
            if let Ok(pin_id) = u32::try_from(payload) {
                if let Some(pos) = self.pins.iter().position(|held| held.pin.id == pin_id) {
                    let removed = self.pins.remove(pos);
                    let cleaned = strip_token_from_draft(self.state.draft(), removed.pin.label.as_str());
                    self.state.type_line(cleaned);
                    self.sync_draft_doc();
                }
            }
        } else if tag == STROKE_CHIP_TAG {
            if let Ok(index) = usize::try_from(payload) {
                if index < self.strokes.len() {
                    let _ = self.strokes.remove(index);
                }
            }
        } else if tag == REC_CHIP_TAG {
            self.recordings.retain(|seq| (seq.id & CHIP_PAYLOAD_MASK) != payload);
        }
        self.settle_focus();
    }

    pub fn toggle_queue_drawer(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.close_popovers();
        if self.state.visibility() == Visibility::Minimized {
            self.queue_open = true;
            return self.enter_direct_mode(turn);
        }
        self.queue_open = !self.queue_open;
        self.sync_stage_rect(turn)
    }

    pub fn toggle_worker_expand(&mut self, id: u64) {
        self.expanded_worker.toggle(id);
    }

    pub fn cancel_worker(&mut self, turn: &mut Turn<'_, Self>, id: u64) -> Result<(), Fault> {
        if self.expanded_worker.is_expanded(id) {
            self.expanded_worker.clear();
        }
        self.send_stage_command(&StageBusCommand::CancelWorker(id), turn)
    }

    fn ask_main_to_resolve_patch(&mut self, id: u64) {
        let Some(patch) = self.stage_hub.patches.iter().find(|item| item.id == id) else {
            return;
        };
        let stage = stage_display_name(patch.stage.as_str(), &self.stage_hub.stages);
        self.state.type_line(format!(
            "Resolve the overlapping hunks in queued patch '{}' from {} onto {} and prepare it for merge.",
            patch.title.as_str(),
            patch.branch.as_str(),
            stage,
        ));
        self.drawer_tab = DrawerTab::Chat;
        self.sync_draft_doc();
        self.focus_line();
    }

    pub fn discard_patch(&mut self, turn: &mut Turn<'_, Self>, id: u64) -> Result<(), Fault> {
        if self.open_review.is_patch(id) {
            let _ = self.open_review.close();
            self.review_sabi_panel.close();
            if matches!(self.active_lens, StageLens::Review { .. }) {
                self.active_lens = StageLens::Game;
            }
            self.refresh_review_view_cache();
        }
        self.send_stage_command(&StageBusCommand::DiscardPatch(id), turn)?;
        self.sync_stage_rect(turn)
    }

    pub fn typed(&mut self, text: String) {
        self.state.type_line(text);
        self.release_unnamed_pins();
        self.sync_draft_doc();
    }

    pub fn submitted(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if self.is_active_chat_running() {
            if !self.ready_to_send() {
                self.stop_active_turn(turn)?;
                self.focus_line();
                return Ok(());
            }
            let attachments = self.format_attachments();
            let text = self.compose_outbound_text();
            let strokes = mem::take(&mut self.strokes);
            let pins = self.picked_pins();
            let media = self.collect_recording_media();
            let id = self.next_queued_message_id;
            self.next_queued_message_id = self.next_queued_message_id.saturating_add(1);
            self.queued_messages.push(QueuedMessage { id, text, attachments, strokes, pins, media });
            self.state.type_line(String::new());
            self.draft_doc = Document::default();
            self.clear_submitted_markup();
            self.tool = ToolMode::None;
            return Ok(());
        }

        if self.try_local_slash_command(turn)? {
            return Ok(());
        }

        let attachments = self.format_attachments();
        let recording_media = self.collect_recording_media();
        if (!self.state.has_draft() && self.has_attachments()) || !self.recordings.is_empty() {
            self.state.type_line(String::from(self.compose_outbound_text().as_str()));
        }
        let sent_text = Str::copy_str(self.state.draft().trim());
        if self.state.submit() == Submission::Asked {
            let now_secs = turn.wall_time().secs();
            self.wall_now_secs = now_secs;
            self.draft_doc = Document::default();
            let user_id = self.thread.asked(sent_text.clone(), attachments.clone(), now_secs);
            if let ActiveAgent::Draft(draft_id) = self.active_agent {
                self.chat_open = true;
                self.sent_attachments = attachments;
                self.tool = ToolMode::None;
                self.pen_preview.clear();
                self.clear_submitted_markup();
                self.initialize_draft_on_first_send(draft_id, &sent_text, turn)?;
                turn.subscribe::<Tick>();
                return Ok(());
            }
            if let ActiveAgent::Agent(agent_id) = self.active_agent {
                self.chat_open = true;
                self.sent_attachments = attachments;
                self.tool = ToolMode::None;
                self.pen_preview.clear();
                self.clear_submitted_markup();
                let action = StageAgentAction::Prompt { agent_id, content: self.outbound_request_text(&sent_text) };
                self.send_stage_command(&StageBusCommand::Agent(action), turn)?;
                turn.subscribe::<Tick>();
                return Ok(());
            }
            let session = match self.request_session(turn)? {
                Ok(session) => session,
                Err(refused) => {
                    self.thread.notice(text!("**This desk cannot open a session:** {refused}"), now_secs);
                    self.state.settle();
                    return Ok(());
                }
            };
            let requested = DeskRequested {
                session,
                text: self.outbound_request_text(&sent_text),
                viewport: self.ui.logical_size(),
                strokes: self.strokes.clone(),
                pins: self.picked_pins(),
                media: recording_media,
            };
            self.chat_open = true;
            self.sent_attachments = attachments;
            self.tool = ToolMode::None;
            self.pen_preview.clear();
            turn.subscribe::<Tick>();
            self.submit_or_capture(user_id, requested, self.window.id(), turn)?;
        }

        Ok(())
    }

    pub fn settle_focus(&mut self) {
        if self.tool.captures() || !self.markdown_raw || self.any_popover_open() {
            let _ = self.ui.clear_focus();
        } else {
            self.focus_line();
        }
    }

    pub fn toggle_paint(&mut self) {
        self.pen_preview.clear();
        self.tool = if self.tool.is_paint() {
            ToolMode::None
        } else {
            ToolMode::Pen
        };
        self.settle_focus();
    }

    pub fn select_pen(&mut self) {
        self.pen_preview.clear();
        self.tool = if self.tool == ToolMode::Pen {
            ToolMode::None
        } else {
            ToolMode::Pen
        };
        self.settle_focus();
    }

    pub fn select_arrow(&mut self) {
        self.pen_preview.clear();
        self.tool = if self.tool == ToolMode::Arrow {
            ToolMode::None
        } else {
            ToolMode::Arrow
        };
        self.settle_focus();
    }

    pub fn select_box(&mut self) {
        self.pen_preview.clear();
        self.tool = if self.tool == ToolMode::Box {
            ToolMode::None
        } else {
            ToolMode::Box
        };
        self.settle_focus();
    }

    pub fn toggle_pick(&mut self) {
        self.pen_preview.clear();
        self.tool = if self.tool == ToolMode::Pick {
            ToolMode::None
        } else {
            ToolMode::Pick
        };
        self.settle_focus();
    }

    pub fn toggle_inspect(&mut self) {
        self.pen_preview.clear();
        if self.tool == ToolMode::Inspect {
            self.tool = ToolMode::None;
            self.xray_leave();
        } else {
            self.tool = ToolMode::Inspect;
        }
        self.settle_focus();
    }

    pub fn toggle_markdown(&mut self) {
        self.markdown_raw = !self.markdown_raw;
        self.sync_draft_doc();
        self.settle_focus();
    }

    #[allow(clippy::unused_self, reason = "called via self.method() from view! markup")]
    pub fn link_clicked(&mut self, _: String) {}

    pub fn edit_markdown(&mut self) {
        self.markdown_raw = true;
        self.focus_line();
    }

    pub fn pick_ink_0(&mut self) {
        self.ink = 0;
        self.settle_focus();
    }

    pub fn pick_ink_1(&mut self) {
        self.ink = 1;
        self.settle_focus();
    }

    pub fn pick_ink_2(&mut self) {
        self.ink = 2;
        self.settle_focus();
    }

    pub fn pick_ink_3(&mut self) {
        self.ink = 3;
        self.settle_focus();
    }

    pub fn undo_last_stroke(&mut self) {
        self.undo_stroke();
        self.settle_focus();
    }

    pub fn clear_markup(&mut self) {
        self.strokes.clear();
        self.undone_strokes.clear();
        self.pen_preview.clear();
        self.pins.clear();
        self.recordings.clear();
        self.settle_focus();
    }

    pub fn toggle_tools(&mut self, id: u64) {
        self.thread.toggle_tools(id);
    }

    pub fn on_void_drawer_drag(&mut self, action: EventData<DragAction>) {
        self.handle_void_drawer_drag(action);
    }

    pub fn on_grip_drag(&mut self, action: EventData<DragAction>) {
        self.handle_grip_drag(action);
    }

    pub fn on_projects_sidebar_resize(
        &mut self,
        turn: &mut Turn<'_, Self>,
        action: EventData<ResizeAction>,
    ) -> Result<(), Fault> {
        self.handle_projects_sidebar_resize(turn, action)
    }

    pub fn on_rail_resize(&mut self, turn: &mut Turn<'_, Self>, action: EventData<ResizeAction>) -> Result<(), Fault> {
        self.handle_rail_resize(turn, action)
    }

    pub fn on_drawer_resize(
        &mut self,
        turn: &mut Turn<'_, Self>,
        action: EventData<ResizeAction>,
    ) -> Result<(), Fault> {
        self.handle_drawer_resize(turn, action)
    }

    pub fn on_window_chrome(
        &mut self,
        turn: &mut Turn<'_, Self>,
        action: EventData<WindowChromeAction>,
    ) -> Result<(), Fault> {
        self.handle_window_chrome(turn, action)
    }

    /// Handles typed X-Ray hover, leave, and pick actions raised by `InspectOverlay`.
    pub fn on_inspect(&mut self, turn: &mut Turn<'_, Self>, action: EventData<InspectAction>) -> Result<(), Fault> {
        match action.0 {
            InspectAction::Leave => {
                self.xray_leave();
                Ok(())
            }
            InspectAction::Hover(pt) => self.xray_hover(pt, turn),
            InspectAction::Pick(pt) => self.xray_pick(pt, turn),
        }
    }

    /// Handles typed stage click, pin, and stroke annotation actions raised by `MarkupCanvas`.
    pub fn on_stage_canvas(
        &mut self,
        turn: &mut Turn<'_, Self>,
        action: EventData<StageCanvasAction>,
    ) -> Result<(), Fault> {
        match action.0 {
            StageCanvasAction::StageClick => {
                self.close_popovers();
                let _ = self.ui.clear_focus();
                if self.is_on_playable_stage() && self.active_stage_paused() {
                    self.set_stage_paused(false, turn)?;
                }
            }
            StageCanvasAction::Pin(pt) => {
                self.drop_spot(pt);
                if self.recording.active {
                    let label = self.pins.last().map_or_else(|| Str::from_static("pin"), |h| h.pin.label.clone());
                    self.record_step_frame(text!("pin {label}"), turn)?;
                }
            }
            StageCanvasAction::StrokeDown(pt) => {
                self.pen_preview = match self.tool {
                    ToolMode::Pen => PenPreview::Drawing(Stroke::Pen { ink: self.ink, points: vec![pt] }),
                    ToolMode::Arrow => PenPreview::Drawing(Stroke::Arrow { ink: self.ink, start: pt, end: pt }),
                    ToolMode::Box => PenPreview::Drawing(Stroke::Box { ink: self.ink, start: pt, end: pt }),
                    ToolMode::None | ToolMode::Pick | ToolMode::Inspect => PenPreview::Idle,
                };
            }
            StageCanvasAction::StrokeMove(pt) => match &mut self.pen_preview {
                PenPreview::Drawing(Stroke::Pen { points, .. }) => points.push(pt),
                PenPreview::Drawing(Stroke::Arrow { end, .. } | Stroke::Box { end, .. }) => *end = pt,
                PenPreview::Idle => {}
            },
            StageCanvasAction::StrokeUp(pt) => {
                if let Some(mut done) = self.pen_preview.finish() {
                    let stroke_kind = match &mut done {
                        Stroke::Pen { points, .. } => {
                            points.push(pt);
                            "Pen"
                        }
                        Stroke::Arrow { end, .. } => {
                            *end = pt;
                            "Arrow"
                        }
                        Stroke::Box { end, .. } => {
                            *end = pt;
                            "Box"
                        }
                    };
                    self.strokes.push(done);
                    self.undone_strokes.clear();
                    if self.recording.active {
                        self.record_step_frame(text!("markup {stroke_kind}"), turn)?;
                    }
                }
            }
        }
        Ok(())
    }

    pub fn minimize(&mut self) {
        self.tool = ToolMode::None;
        self.pen_preview.clear();
        self.state.minimize();
    }

    pub fn restore(&mut self) {
        self.state.restore();
        self.focus_line();
    }

    fn project_entry_id(&self, index: u64) -> Option<Str> {
        let idx = usize::try_from(index).unwrap_or(usize::MAX);
        self.all_project_entries().into_iter().nth(idx).map(|(stage_id, _, _)| stage_id)
    }

    #[must_use]
    pub fn is_renaming_project(&self) -> bool {
        matches!(self.drawer_cache.project_rename, super::ProjectRenameState::Editing { .. })
    }

    #[must_use]
    pub fn project_rename_draft(&self) -> String {
        match &self.drawer_cache.project_rename {
            super::ProjectRenameState::Editing { draft, .. } => draft.as_str().to_owned(),
            super::ProjectRenameState::Idle => String::new(),
        }
    }

    pub fn start_project_rename(&mut self, index: u64) {
        let Ok(idx) = usize::try_from(index) else {
            return;
        };
        let Some((stage_id, title, _)) = self.all_project_entries().into_iter().nth(idx) else {
            return;
        };
        if aethereal_bloomery_stage::is_void_stage(stage_id.as_str()) {
            return;
        }
        self.drawer_cache.project_rename = super::ProjectRenameState::Editing { stage_id, draft: title };
        self.ui.focus(&DeskNode::ProjectsSidebar(ProjectsSidebarNode::ProjectRenameInput).path());
    }

    pub fn typed_project_rename(&mut self, value: String) {
        if let super::ProjectRenameState::Editing { draft, .. } = &mut self.drawer_cache.project_rename {
            *draft = Str::from_owned(value);
        }
    }

    pub fn cancel_project_rename(&mut self) {
        self.drawer_cache.project_rename = super::ProjectRenameState::Idle;
    }

    pub fn submit_project_rename(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let state = mem::take(&mut self.drawer_cache.project_rename);
        let (stage_id, draft) = match state {
            super::ProjectRenameState::Editing { stage_id, draft } => (stage_id, draft),
            super::ProjectRenameState::Idle => return Ok(()),
        };
        let trimmed = draft.as_str().trim();
        if trimmed.is_empty() {
            return Ok(());
        }
        let title = Str::copy_str(trimmed);
        if let Some(stage) = self.stage_hub.stages.iter_mut().find(|item| item.id == stage_id) {
            stage.title = title.clone();
        }
        self.send_stage_command(&StageBusCommand::RenameStage { id: stage_id, title }, turn)
    }

    pub fn open_import_bloom_modal(&mut self) {
        self.show_import_bloom_modal();
        self.ui.focus(&DeskNode::BloomModal(BloomModalNode::BloomImportPathInput).path());
    }

    pub fn close_bloom_modal(&mut self) {
        self.dismiss_bloom_modal();
    }

    pub fn typed_import_bloom_path(&mut self, value: String) {
        self.update_import_bloom_path(value);
    }

    pub fn submit_inspect_bloom(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.request_inspect_bloom_from_prompt(turn)
    }

    pub fn confirm_import_bloom(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.request_confirm_import_bloom(turn)
    }

    pub fn select_drawer_export(&mut self) {
        self.switch_to_export_tab();
    }

    pub fn project_ctx_open_export(&mut self, turn: &mut Turn<'_, Self>, index: u64) -> Result<(), Fault> {
        self.select_stage_by_index(turn, index)?;
        if !self.right_panel_open() {
            self.enter_direct_mode(turn)?;
        }
        self.switch_to_export_tab();
        Ok(())
    }

    pub fn select_export_bloom_play_only(&mut self) {
        self.update_export_bloom_mode(BundleMode::PlayOnly);
    }

    pub fn select_export_bloom_hybrid(&mut self) {
        self.update_export_bloom_mode(BundleMode::Hybrid);
    }

    pub fn select_export_bloom_source_only(&mut self) {
        self.update_export_bloom_mode(BundleMode::SourceOnly);
    }

    pub fn typed_export_bloom_dir(&mut self, value: String) {
        self.update_export_bloom_dir(value);
    }

    pub fn typed_export_bloom_output(&mut self, value: String) {
        self.update_export_bloom_output(value);
    }

    pub fn submit_export_bloom(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.request_export_bloom(turn)
    }

    pub fn browse_import_bloom(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.request_browse_import_bloom(turn)
    }

    pub fn browse_export_bloom_dir(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.request_browse_export_dir(turn)
    }

    pub fn browse_export_bloom_output(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.request_browse_export_output(turn)
    }
}
