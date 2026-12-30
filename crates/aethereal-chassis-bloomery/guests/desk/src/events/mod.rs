//! Declarative UI event handlers bound by `#[aethereal_ui::events]` for [`Desk`].

mod canvas;
mod composer;
mod projects;
mod review;

use crate::CopiedCodeBlock;
use crate::code::unpack_code_block_key;
use crate::desk_state::{ActiveAgent, HistoryFilter, OpenAgentStage, PlayModeSavedRails, SettingsTab};
use crate::items::{DrawerTab, EffortLevel, QueueFilter, RailSide, StageLens};
use crate::{BloomModalNode, Desk, DeskNode, ReviewStageNode};
use aethereal_actor::{Fault, Turn};
use aethereal_bloomery_bundle::BundleMode;
use aethereal_bloomery_desk_ui::canvas::{
    DragAction, InspectAction, ResizeAction, StageCanvasAction, ToolMode, WindowChromeAction,
};
use aethereal_bloomery_desk_ui::state::Visibility;
use aethereal_bloomery_desk_ui::styles::WorkbenchTheme;
use aethereal_bloomery_stage::{
    AgentId, AttentionVerdict, StageBusCommand, StageHibernationPolicy, StageId, SteeringCadence,
};
use aethereal_data::Str;
use aethereal_ui::Copying;
use aethereal_ui::EventData;
use aethereal_window::WriteClipboard;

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
        self.toggle_step_recording_impl(turn)
    }

    pub fn toggle_projects_sidebar(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.close_popovers();
        self.play_mode_saved_rails = PlayModeSavedRails::Inactive;
        self.projects_sidebar_open = !self.projects_sidebar_open;
        if self.projects_sidebar_open {
            let active_id = self.active_stage_id();
            self.ensure_project_expanded(active_id);
        }
        self.sync_stage_rect(turn)?;
        self.settle_focus();
        Ok(())
    }

    pub fn toggle_right_panel(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.play_mode_saved_rails = PlayModeSavedRails::Inactive;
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
        self.archive_project_impl(turn, index)
    }

    pub fn restore_archived_project(&mut self, turn: &mut Turn<'_, Self>, index: u64) -> Result<(), Fault> {
        self.restore_archived_project_impl(turn, index)
    }

    pub fn soft_delete_archived_project(&mut self, turn: &mut Turn<'_, Self>, index: u64) -> Result<(), Fault> {
        self.soft_delete_archived_project_impl(turn, index)
    }

    pub fn select_project_subtab(&mut self, turn: &mut Turn<'_, Self>, key: u64) -> Result<(), Fault> {
        self.select_project_subtab_impl(turn, key)
    }

    pub fn toggle_agent_history_section(&mut self) {
        self.agent_history_open = !self.agent_history_open;
    }

    pub fn select_main_agent(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.switch_active_agent(ActiveAgent::Main, turn)
    }

    pub fn select_agent(&mut self, turn: &mut Turn<'_, Self>, raw_agent_id: u64) -> Result<(), Fault> {
        let agent_id = AgentId::new(u32::try_from(raw_agent_id).unwrap_or(0));
        self.drawer_tab = DrawerTab::Chat;
        if !self.right_panel_open() {
            self.enter_direct_mode(turn)?;
        }
        self.switch_active_agent(ActiveAgent::Agent(agent_id), turn)
    }

    pub fn pop_active_agent_to_stage(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if let ActiveAgent::Agent(agent_id) = self.active_agent {
            self.pop_agent_to_stage(u64::from(agent_id.raw()), turn)?;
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
        self.restore_and_open_agent(AgentId::new(u32::try_from(agent_id).unwrap_or(0)), turn)
    }

    pub fn recover_agent_clicked(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.recover_active_agent(turn)
    }

    pub fn open_agent_review_clicked(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.open_active_agent_review(turn)
    }

    pub fn open_worker_chat(&mut self, turn: &mut Turn<'_, Self>, worker_id: u64) -> Result<(), Fault> {
        let agent_id = AgentId::new(u32::try_from(worker_id).unwrap_or(0));
        if self.stage_hub.agents.iter().any(|agent| agent.id == agent_id) {
            self.drawer_tab = DrawerTab::Chat;
            self.switch_active_agent(ActiveAgent::Agent(agent_id), turn)?;
        }
        Ok(())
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
        self.toggle_review_file_section_impl(file_index);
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

    pub fn set_hibernation_30m(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let mut next = self.runtime_settings();
        next.idle_hibernation = StageHibernationPolicy::AfterSeconds(1800);
        self.update_runtime_settings(next, turn)
    }

    pub fn set_hibernation_1h(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let mut next = self.runtime_settings();
        next.idle_hibernation = StageHibernationPolicy::AfterSeconds(3600);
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
        self.select_stage(StageId::Void, turn)
    }

    pub fn select_stage_by_index(&mut self, turn: &mut Turn<'_, Self>, index: u64) -> Result<(), Fault> {
        let Some(stage_id) = self.project_entry_id(index) else {
            return Ok(());
        };
        if stage_id.project().is_some_and(|p| self.is_stage_rebuilding(p)) {
            return Ok(());
        }
        let is_live = self.stage_hub.stages.iter().any(|item| item.id == stage_id);
        if let Some(project) = stage_id.project() {
            if self.is_stage_upgrade_failed(project) && !is_live {
                return self.select_failed_stage_upgrade_by_name(project, turn);
            }
        }
        self.select_stage(stage_id, turn)
    }

    #[allow(clippy::unnecessary_wraps, reason = "events macro handler returns Result")]
    pub fn toggle_stage_upgrade_diagnostics(&mut self, _: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.toggle_stage_upgrade_diagnostics_impl();
        Ok(())
    }

    pub fn port_failed_stage_with_agent(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.port_failed_stage_with_agent_impl(turn)
    }

    pub fn dismiss_failed_stage_upgrade(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.dismiss_failed_stage_upgrade_impl(turn)
    }

    pub fn create_blank_stage(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.create_blank_stage_impl(turn)
    }

    pub fn select_app_lens(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.open_app_tab_impl(turn)
    }

    pub fn close_app_tab(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.close_app_tab_impl(turn)
    }

    pub fn open_files_from_empty_workspace(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.open_files_from_empty_workspace_impl(turn)
    }

    pub fn toggle_app_play_mode(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.toggle_true_play_mode(turn)
    }

    pub fn trigger_active_stage_action(&mut self, turn: &mut Turn<'_, Self>, index: u64) -> Result<(), Fault> {
        self.trigger_active_stage_action_impl(index, turn)
    }

    pub fn select_review_lens(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.select_review_lens_impl(turn)
    }

    pub fn open_patch_review(&mut self, turn: &mut Turn<'_, Self>, id: u64) -> Result<(), Fault> {
        self.open_patch_review_impl(turn, id)
    }

    pub fn toggle_review_preview(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if self.is_review_live_mode() {
            self.set_review_mode_diff(turn)
        } else {
            self.set_review_mode_live(turn)
        }
    }

    pub fn set_review_mode_diff(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.set_review_mode_diff_impl(turn)
    }

    pub fn set_review_mode_live(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.set_review_mode_live_impl(turn)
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
        self.queue_filter = QueueFilter::CurrentProject;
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

    pub fn load_review_file_diff(&mut self, turn: &mut Turn<'_, Self>, file_index: usize) -> Result<(), Fault> {
        self.load_review_file_diff_impl(turn, file_index)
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
        self.file_browser_up_impl(turn)
    }

    pub fn select_file_lens(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if self.file_has_open_file() {
            self.set_active_lens(StageLens::File, turn)?;
        }
        self.sync_stage_rect(turn)
    }

    pub fn close_file_lens(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.close_file_lens_impl(turn)
    }

    pub fn select_file_branch(&mut self, turn: &mut Turn<'_, Self>, index: u64) -> Result<(), Fault> {
        self.select_file_branch_impl(turn, index)
    }

    pub fn typed_file_search(&mut self, value: String) {
        self.file_search_query = Str::from_owned(value);
        self.drawer_cache.file_search_active_match = 0;
        self.refresh_file_search_cache();
    }

    pub fn clear_file_search(&mut self) {
        self.file_search_query = Str::empty();
        self.drawer_cache.file_search_active_match = 0;
        self.refresh_file_search_cache();
    }

    pub fn toggle_file_search_regex(&mut self) {
        self.file_search_regex = !self.file_search_regex;
        self.drawer_cache.file_search_active_match = 0;
        self.refresh_file_search_cache();
    }

    pub fn prev_file_search_match(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.step_file_search_match(-1, turn)
    }

    pub fn next_file_search_match(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.step_file_search_match(1, turn)
    }

    pub fn select_file_search_match(&mut self, turn: &mut Turn<'_, Self>, index: u64) -> Result<(), Fault> {
        let Ok(idx) = usize::try_from(index) else {
            return Ok(());
        };
        self.jump_to_file_search_match(idx, turn)
    }

    pub fn sync_file_link(&mut self, turn: &mut Turn<'_, Self>, index: u64) -> Result<(), Fault> {
        self.request_sync_branch_link(index, turn)
    }

    pub fn toggle_file_link_follow(&mut self, turn: &mut Turn<'_, Self>, index: u64) -> Result<(), Fault> {
        self.request_toggle_branch_link_follow(index, turn)
    }

    pub fn toggle_files_drawer(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.toggle_files_drawer_impl(turn)
    }

    pub fn file_browser_open(&mut self, turn: &mut Turn<'_, Self>, index: u64) -> Result<(), Fault> {
        self.file_browser_open_impl(turn, index)
    }

    pub fn close_patch_review(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.close_patch_review_impl(turn)
    }

    pub fn merge_open_review_patch(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.merge_open_review_patch_impl(turn)
    }

    pub fn discard_open_review_patch(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Some(patch_id) = self.open_review.patch_id() else {
            return Ok(());
        };
        self.discard_patch(turn, patch_id)
    }

    pub fn send_queued_message_now(&mut self, turn: &mut Turn<'_, Self>, id: u64) -> Result<(), Fault> {
        self.send_queued_message_now_impl(turn, id)
    }

    pub fn remove_queued_message(&mut self, id: u64) {
        self.queued_messages.retain(|item| item.id != id);
        self.focus_line();
    }

    pub fn remove_attachment_chip(&mut self, encoded_id: u64) {
        self.remove_attachment_chip_impl(encoded_id);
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

    pub fn discard_patch(&mut self, turn: &mut Turn<'_, Self>, id: u64) -> Result<(), Fault> {
        self.discard_patch_impl(turn, id)
    }

    pub fn typed(&mut self, text: String) {
        self.state.type_line(text);
        self.release_unnamed_pins();
        self.sync_draft_doc();
    }

    pub fn submitted(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.submitted_impl(turn)
    }

    pub fn stop_active_turn_clicked(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.stop_active_turn_clicked_impl(turn)
    }

    pub fn cancel_xray(&mut self) {
        self.cancel_active_tool();
    }

    pub fn preview_chat_patch(&mut self, turn: &mut Turn<'_, Self>, id: u64) -> Result<(), Fault> {
        self.preview_chat_patch_impl(turn, id)
    }

    pub fn review_chat_patch(&mut self, turn: &mut Turn<'_, Self>, id: u64) -> Result<(), Fault> {
        self.review_chat_patch_impl(turn, id)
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
            self.close_popovers();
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
        self.clear_markup_impl();
    }

    pub fn toggle_tools(&mut self, id: u64) {
        self.thread.toggle_tools(id);
    }

    /// Expands or collapses one oversized fenced code block inside a chat bubble.
    pub fn toggle_code_block(&mut self, key: u64) {
        let target = unpack_code_block_key(key);
        if let Some(pos) = self.drawer_cache.expanded_code_blocks.iter().position(|pair| *pair == target) {
            self.drawer_cache.expanded_code_blocks.swap_remove(pos);
        } else {
            self.drawer_cache.expanded_code_blocks.push(target);
        }
    }

    /// Copies the verbatim source of an oversized chat code block to the host clipboard via `WriteClipboard`.
    pub fn copy_code_block(&mut self, turn: &mut Turn<'_, Self>, key: u64) -> Result<(), Fault> {
        let (message_id, block_index) = unpack_code_block_key(key);
        let Some(code) = self.code_block_source(message_id, block_index) else {
            return Ok(());
        };
        let Ok(text) = turn.put_utf8_owned(String::from(code.as_str())) else {
            return Ok(());
        };
        turn.run(&WriteClipboard { text }, &Copying::Copy)?;
        self.drawer_cache.copied_code_block = CopiedCodeBlock::Block { message_id, block_index };

        Ok(())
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
        self.on_stage_canvas_impl(turn, action)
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

    pub fn start_project_rename(&mut self, index: u64) {
        self.start_project_rename_impl(index);
    }

    pub fn typed_project_rename(&mut self, value: String) {
        if let crate::ProjectRenameState::Editing { draft, .. } = &mut self.drawer_cache.project_rename {
            *draft = Str::from_owned(value);
        }
    }

    pub fn cancel_project_rename(&mut self) {
        self.drawer_cache.project_rename = crate::ProjectRenameState::Idle;
    }

    pub fn submit_project_rename(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.submit_project_rename_impl(turn)
    }

    pub fn open_import_bloom_modal(&mut self) {
        self.show_import_bloom_modal();
        self.ui.focus(&DeskNode::BloomModal(BloomModalNode::BloomImportPathInput).path());
    }

    pub fn close_bloom_modal(&mut self) {
        self.dismiss_bloom_modal();
        self.settle_focus();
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

    pub fn toggle_git_config(&mut self) {
        self.toggle_git_config_impl();
    }

    pub fn close_git_config(&mut self) {
        self.close_git_config_impl();
    }

    pub fn dismiss_git_error(&mut self) {
        self.dismiss_git_error_impl();
    }

    pub fn typed_git_url(&mut self, value: String) {
        self.drawer_cache.git_editor.url_draft = value;
    }

    pub fn typed_git_branch(&mut self, value: String) {
        self.drawer_cache.git_editor.branch_draft = value;
    }

    pub fn typed_git_secret(&mut self, value: String) {
        self.drawer_cache.git_editor.secret_name_draft = value;
    }

    pub fn typed_git_author_name(&mut self, value: String) {
        self.drawer_cache.git_editor.author_name_draft = value;
    }

    pub fn typed_git_author_email(&mut self, value: String) {
        self.drawer_cache.git_editor.author_email_draft = value;
    }

    pub fn select_git_link_policy(&mut self, id: u32) {
        self.select_git_link_policy_impl(id);
    }

    pub fn save_git_config(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.save_git_config_impl(turn)
    }

    pub fn trigger_git_pull(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.trigger_git_pull_impl(turn)
    }

    pub fn trigger_git_push(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.trigger_git_push_impl(turn)
    }

    pub fn trigger_git_remove(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.trigger_git_remove_impl(turn)
    }

    pub fn toggle_settings_modal(&mut self) {
        self.toggle_settings_modal_impl();
    }

    pub fn close_settings_modal(&mut self) {
        self.close_settings_modal_impl();
    }

    pub fn select_settings_tab_appearance(&mut self) {
        self.settings_tab = SettingsTab::Appearance;
    }

    pub fn select_settings_tab_agents(&mut self) {
        self.settings_tab = SettingsTab::Agents;
    }

    pub fn select_settings_tab_git_remotes(&mut self) {
        self.settings_tab = SettingsTab::GitRemotes;
    }

    pub fn select_settings_tab_storage(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.select_settings_tab_storage_impl(turn)
    }

    pub fn refresh_storage_stats(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.refresh_storage_stats_impl(turn)
    }

    pub fn open_add_git_remote(&mut self) {
        self.open_add_git_remote_impl();
    }

    pub fn edit_git_remote(&mut self, index: u64) {
        self.edit_git_remote_by_index(index);
    }

    pub fn select_git_target_head(&mut self, index: u64) {
        self.select_git_target_head_by_index(index);
    }

    pub fn typed_git_custom_head(&mut self, value: String) {
        self.typed_git_custom_head_impl(value);
    }

    pub fn dismiss_git_form_error(&mut self) {
        self.dismiss_git_form_error_impl();
    }

    pub fn dismiss_git_remote_error(&mut self, index: u64) {
        self.dismiss_git_remote_error_by_index(index);
    }

    pub fn pull_git_remote(&mut self, turn: &mut Turn<'_, Self>, index: u64) -> Result<(), Fault> {
        self.pull_git_remote_by_index(index, turn)
    }

    pub fn push_git_remote(&mut self, turn: &mut Turn<'_, Self>, index: u64) -> Result<(), Fault> {
        self.push_git_remote_by_index(index, turn)
    }

    pub fn remove_git_remote(&mut self, turn: &mut Turn<'_, Self>, index: u64) -> Result<(), Fault> {
        self.remove_git_remote_by_index(index, turn)
    }
}

#[aethereal_ui::events]
impl Desk {
    pub fn set_theme(&mut self, turn: &mut Turn<'_, Self>, theme: WorkbenchTheme) -> Result<(), Fault> {
        self.theme = theme;
        self.refresh_file_view_cache();
        self.sync_theme_to_stage_bus(turn)
    }
}
