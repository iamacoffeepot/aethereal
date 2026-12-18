//! Declarative UI event handlers bound by `#[aethereal_ui::events]` for [`Desk`].

use crate::Desk;
use crate::items::{
    CHIP_PAYLOAD_MASK, DrawerTab, EffortLevel, PIN_CHIP_TAG, QueuedMessage, REC_CHIP_TAG, RailSide, RecordedSequence,
    RecordingSession, STROKE_CHIP_TAG, StageLens, build_demo_lens, stage_display_name, strip_token_from_draft,
};
use aethereal_actor::{Fault, Tick, Turn};
use aethereal_bloomery_desk_ui::canvas::ToolMode;
use aethereal_bloomery_desk_ui::review;
use aethereal_bloomery_desk_ui::state::{Submission, Visibility};
use aethereal_bloomery_desk_ui::styles::{self, WorkbenchTheme};
use aethereal_bloomery_stage::{MergeStatus, StageBusCommand};
use aethereal_bloomery_views::{DeskRequested, Stroke};
use aethereal_data::{Str, text};
use aethereal_math::Vec2;
use aethereal_ui::markdown::Document;
use core::mem;

#[aethereal_ui::events]
impl Desk {
    pub(crate) fn toggle_play_direct(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if self.state.visibility() == Visibility::Open {
            self.enter_play_mode(turn)
        } else {
            self.enter_direct_mode(turn)
        }
    }

    pub(crate) fn toggle_stage_paused(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if self.stage_hub.active_stage.is_none() {
            return Ok(());
        }
        self.pending_step_frames = 0;
        self.pending_step_stage = None;
        let next = !self.active_stage_paused();
        self.set_stage_paused(next, turn)
    }

    pub(crate) fn step_stage_once(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.pending_step_frames = 0;
        self.pending_step_stage = None;
        self.step_stage_frames(1, turn)
    }

    pub(crate) fn step_stage_five(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.enqueue_animated_step(5, turn)
    }

    pub(crate) fn step_stage_thirty(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.enqueue_animated_step(30, turn)
    }

    pub(crate) fn toggle_step_recording(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if !self.is_on_playable_stage() {
            return Ok(());
        }
        if !self.recording.active {
            let id = self.next_recording_id;
            self.next_recording_id = self.next_recording_id.saturating_add(1);
            let stage = self.stage_hub.active_stage.clone().unwrap_or_else(|| Str::from_static("stage"));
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

    pub(crate) fn toggle_stage_menu(&mut self) {
        if self.stage_menu_open {
            self.close_popovers();
            self.settle_focus();
        } else {
            self.prefs_menu_open = false;
            self.stage_menu_open = true;
            self.tool = ToolMode::None;
            self.preview = None;
            let _ = self.ui.clear_focus();
        }
    }

    pub(crate) fn toggle_prefs_menu(&mut self) {
        if self.prefs_menu_open {
            self.close_popovers();
            self.settle_focus();
        } else {
            self.stage_menu_open = false;
            self.prefs_menu_open = true;
            self.tool = ToolMode::None;
            self.preview = None;
            let _ = self.ui.clear_focus();
        }
    }

    pub(crate) fn dismiss_popovers(&mut self) {
        self.close_popovers();
        self.settle_focus();
    }

    pub(crate) fn set_theme_sumi(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.theme = WorkbenchTheme::Sumi;
        self.refresh_file_view_cache();
        self.sync_theme_to_stage_bus(turn)
    }

    pub(crate) fn set_theme_obsidian(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.theme = WorkbenchTheme::Obsidian;
        self.refresh_file_view_cache();
        self.sync_theme_to_stage_bus(turn)
    }

    pub(crate) fn set_theme_kuro(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.theme = WorkbenchTheme::Kuro;
        self.refresh_file_view_cache();
        self.sync_theme_to_stage_bus(turn)
    }

    pub(crate) fn set_theme_washi(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.theme = WorkbenchTheme::Washi;
        self.refresh_file_view_cache();
        self.sync_theme_to_stage_bus(turn)
    }

    pub(crate) fn set_ui_scale_percent(&mut self, percent: u16, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.ui_scale_percent = percent.clamp(85, 160);
        self.ui.set_ui_scale(f32::from(self.ui_scale_percent) / 100.0);
        self.sync_stage_rect(turn)
    }

    pub(crate) fn set_ui_scale_100(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.set_ui_scale_percent(100, turn)
    }

    pub(crate) fn set_ui_scale_115(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.set_ui_scale_percent(115, turn)
    }

    pub(crate) fn set_ui_scale_130(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.set_ui_scale_percent(130, turn)
    }

    pub(crate) fn toggle_review_file_section(&mut self, file_index: usize) {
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

    pub(crate) fn set_dock_left(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.rail_side = RailSide::Left;
        self.sync_stage_rect(turn)
    }

    pub(crate) fn set_dock_right(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.rail_side = RailSide::Right;
        self.sync_stage_rect(turn)
    }

    pub(crate) fn toggle_effort_menu(&mut self) {
        let next = !self.effort_menu_open;
        self.close_popovers();
        self.effort_menu_open = next;
        self.settle_focus();
    }

    pub(crate) fn set_effort_high(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.effort = EffortLevel::High;
        self.effort_menu_open = false;
        self.push_effort_level(turn)?;
        self.settle_focus();
        Ok(())
    }

    pub(crate) fn set_effort_med(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.effort = EffortLevel::Med;
        self.effort_menu_open = false;
        self.push_effort_level(turn)?;
        self.settle_focus();
        Ok(())
    }

    pub(crate) fn set_effort_low(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.effort = EffortLevel::Low;
        self.effort_menu_open = false;
        self.push_effort_level(turn)?;
        self.settle_focus();
        Ok(())
    }

    pub(crate) fn toggle_add_project_menu(&mut self) {
        let next = !self.add_project_menu_open;
        self.close_popovers();
        self.add_project_menu_open = next;
        self.settle_focus();
    }

    pub(crate) fn toggle_add_lens_menu(&mut self) {
        let next = !self.add_lens_menu_open;
        self.close_popovers();
        self.add_lens_menu_open = next;
        self.settle_focus();
    }

    pub(crate) fn reopen_demo_lens(&mut self, turn: &mut Turn<'_, Self>, id: u64) -> Result<(), Fault> {
        self.close_popovers();
        if let Some(pos) = self.closed_demo_lenses.iter().position(|lens| lens.id == id) {
            let lens = self.closed_demo_lenses.remove(pos);
            let lens_id = lens.id;
            self.open_demo_lenses.push(lens);
            self.active_lens = StageLens::Demo { id: lens_id };
            return self.sync_stage_rect(turn);
        }
        Ok(())
    }

    pub(crate) fn toggle_file_markdown_mode(&mut self) {
        self.file_markdown_rendered = !self.file_markdown_rendered;
    }

    pub(crate) fn switch_to_void(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.select_stage(None, turn)
    }

    pub(crate) fn select_stage_by_index(&mut self, turn: &mut Turn<'_, Self>, index: u64) -> Result<(), Fault> {
        let Some(stage_id) = self.stage_menu_items().into_iter().find(|item| item.index == index).map(|item| item.id)
        else {
            return Ok(());
        };
        self.select_stage(Some(stage_id), turn)
    }

    pub(crate) fn create_blank_stage(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.close_popovers();
        self.active_lens = StageLens::Game;
        self.open_review_patch_id = None;
        self.refresh_review_view_cache();
        Self::send_stage_command(&StageBusCommand::CreateBlankStage { title: Str::empty() }, turn)?;
        self.settle_focus();
        Ok(())
    }

    pub(crate) fn create_demo_lens(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.close_popovers();
        let Some(active_id) = self.stage_hub.active_stage.clone() else {
            return Ok(());
        };
        let stage_title = self.active_stage_title();
        let id = self.next_demo_lens_id;
        self.next_demo_lens_id = self.next_demo_lens_id.saturating_add(1);
        let lens = build_demo_lens(id, active_id.as_str(), &stage_title);
        self.open_demo_lenses.push(lens);
        self.active_lens = StageLens::Demo { id };
        self.sync_stage_rect(turn)?;
        self.settle_focus();
        Ok(())
    }

    pub(crate) fn select_game_lens(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.active_lens = StageLens::Game;
        self.sync_stage_rect(turn)?;
        self.settle_focus();
        Ok(())
    }

    pub(crate) fn select_review_lens(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Some(patch_id) = self.open_review_patch_id else {
            return Ok(());
        };
        let live_preview = matches!(self.active_lens, StageLens::Review { patch_id: current, live_preview: true } if current == patch_id);
        self.active_lens = StageLens::Review { patch_id, live_preview };
        self.sync_stage_rect(turn)?;
        self.settle_focus();
        Ok(())
    }

    pub(crate) fn open_patch_review(&mut self, turn: &mut Turn<'_, Self>, id: u64) -> Result<(), Fault> {
        let Some(patch) = self.stage_hub.patches.iter().find(|item| item.id == id).cloned() else {
            return Ok(());
        };
        if self.active_stage_id() != Some(patch.stage.as_str()) {
            self.select_stage(Some(patch.stage), turn)?;
        }
        self.open_review_patch_id = Some(id);
        self.refresh_review_view_cache();
        self.queue_open = true;
        self.drawer_tab = DrawerTab::Review;
        self.drawer_expanded = true;
        self.drawer_width = self.drawer_width.max(styles::QUEUE_PANE_EXPANDED_WIDTH_PIXELS);
        self.active_lens = StageLens::Game;
        self.sync_stage_rect(turn)
    }

    pub(crate) fn set_review_mode_diff(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Some(patch_id) = self.open_review_patch_id else {
            return Ok(());
        };
        if self.stage_hub.patches.iter().any(|item| item.id == patch_id && item.previewing) {
            Self::send_stage_command(&StageBusCommand::TogglePreviewPatch(patch_id), turn)?;
        }
        self.queue_open = true;
        self.drawer_tab = DrawerTab::Review;
        self.active_lens = StageLens::Game;
        self.sync_stage_rect(turn)
    }

    pub(crate) fn set_review_mode_live(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Some(patch_id) = self.open_review_patch_id else {
            return Ok(());
        };
        self.active_lens = StageLens::Review { patch_id, live_preview: true };
        if let Some(patch) = self.stage_hub.patches.iter().find(|item| item.id == patch_id)
            && !patch.previewing
        {
            Self::send_stage_command(&StageBusCommand::TogglePreviewPatch(patch_id), turn)?;
        }
        self.sync_stage_rect(turn)
    }

    pub(crate) fn select_drawer_queue(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.drawer_tab = DrawerTab::Queue;
        self.sync_stage_rect(turn)
    }

    pub(crate) fn select_drawer_review(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.drawer_tab = DrawerTab::Review;
        if self.open_review_patch_id.is_none()
            && let Some(first) = self.stage_hub.patches.first()
        {
            self.open_review_patch_id = Some(first.id);
            self.refresh_review_view_cache();
        }
        self.drawer_expanded = true;
        self.drawer_width = self.drawer_width.max(styles::QUEUE_PANE_EXPANDED_WIDTH_PIXELS);
        self.sync_stage_rect(turn)
    }

    pub(crate) fn select_drawer_files(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.drawer_tab = DrawerTab::Files;
        self.drawer_expanded = true;
        self.drawer_width = self.drawer_width.max(styles::QUEUE_PANE_EXPANDED_WIDTH_PIXELS);
        if self.file_dir_stack.is_empty() {
            self.request_file_browser_root(turn)?;
        }
        self.sync_stage_rect(turn)
    }

    pub(crate) fn file_browser_refresh(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.request_file_browser_root(turn)
    }

    pub(crate) fn file_browser_up(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if self.file_dir_stack.len() <= 1 {
            return Ok(());
        }
        self.file_dir_stack.pop();
        if let Some((label, tree)) = self.file_dir_stack.last().cloned() {
            self.request_tree_artifact(label, tree, false, turn)?;
        }
        Ok(())
    }

    pub(crate) fn file_browser_back(&mut self) {
        self.file_open_path = None;
        self.file_open_lines.clear();
        self.refresh_file_view_cache();
        self.file_status = text!("{} items", self.file_entries.len());
    }

    pub(crate) fn file_browser_open(&mut self, turn: &mut Turn<'_, Self>, index: u64) -> Result<(), Fault> {
        let Some(entry) = self.file_entries.iter().find(|item| item.index == index).cloned() else {
            return Ok(());
        };
        if let Some(tree) = entry.tree {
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
            self.drawer_expanded = true;
            self.sync_stage_rect(turn)?;
            return self.request_file_artifact(Str::from_owned(full_path), blob, turn);
        }
        Ok(())
    }

    pub(crate) fn close_patch_review(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if let Some(patch_id) = self.open_review_patch_id.take() {
            self.refresh_review_view_cache();
            if self.stage_hub.patches.iter().any(|item| item.id == patch_id && item.previewing) {
                Self::send_stage_command(&StageBusCommand::TogglePreviewPatch(patch_id), turn)?;
            }
            if matches!(self.active_lens, StageLens::Review { .. }) {
                self.active_lens = StageLens::Game;
            }
        }
        self.sync_stage_rect(turn)
    }

    pub(crate) fn merge_open_review_patch(&mut self) {
        if let Some(patch_id) = self.open_review_patch_id {
            self.ask_main_to_merge_patch(patch_id);
        }
    }

    pub(crate) fn discard_open_review_patch(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Some(patch_id) = self.open_review_patch_id else {
            return Ok(());
        };
        self.discard_patch(turn, patch_id)
    }

    pub(crate) fn select_demo_lens(&mut self, turn: &mut Turn<'_, Self>, id: u64) -> Result<(), Fault> {
        if self.open_demo_lenses.iter().any(|lens| lens.id == id) {
            self.active_lens = StageLens::Demo { id };
            self.sync_stage_rect(turn)?;
        }
        Ok(())
    }

    pub(crate) fn close_demo_lens(&mut self, turn: &mut Turn<'_, Self>, id: u64) -> Result<(), Fault> {
        if let Some(pos) = self.open_demo_lenses.iter().position(|lens| lens.id == id) {
            let removed = self.open_demo_lenses.remove(pos);
            if !self.closed_demo_lenses.iter().any(|l| l.id == removed.id) {
                self.closed_demo_lenses.push(removed);
            }
        }
        if matches!(self.active_lens, StageLens::Demo { id: active } if active == id) {
            self.active_lens = StageLens::Game;
        }
        self.sync_stage_rect(turn)
    }

    pub(crate) fn dec_demo_param_a(&mut self) {
        self.adjust_active_demo_lens(-2, 0);
    }

    pub(crate) fn inc_demo_param_a(&mut self) {
        self.adjust_active_demo_lens(2, 0);
    }

    pub(crate) fn dec_demo_param_b(&mut self) {
        self.adjust_active_demo_lens(0, -2);
    }

    pub(crate) fn inc_demo_param_b(&mut self) {
        self.adjust_active_demo_lens(0, 2);
    }

    pub(crate) fn send_demo_to_main(&mut self) {
        let Some(lens) = self.active_demo_lens().cloned() else {
            return;
        };
        let stage = stage_display_name(lens.stage.as_str(), &self.stage_hub.stages);
        self.state.type_line(format!(
            "Apply {} values to {}: {} = {}, {} = {}.",
            lens.title.as_str(),
            stage,
            lens.param_a_label.as_str(),
            lens.param_a_value,
            lens.param_b_label.as_str(),
            lens.param_b_value,
        ));
        self.sync_draft_doc();
        self.focus_line();
    }

    pub(crate) fn send_queued_message_now(&mut self, turn: &mut Turn<'_, Self>, id: u64) -> Result<(), Fault> {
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

    pub(crate) fn remove_queued_message(&mut self, id: u64) {
        self.queued_messages.retain(|item| item.id != id);
        self.focus_line();
    }

    pub(crate) fn remove_attachment_chip(&mut self, encoded_id: u64) {
        let tag = encoded_id & !CHIP_PAYLOAD_MASK;
        let payload = encoded_id & CHIP_PAYLOAD_MASK;
        if tag == PIN_CHIP_TAG {
            if let Ok(pin_id) = u32::try_from(payload)
                && let Some(pos) = self.pins.iter().position(|held| held.pin.id == pin_id)
            {
                let removed = self.pins.remove(pos);
                let cleaned = strip_token_from_draft(self.state.draft(), removed.pin.label.as_str());
                self.state.type_line(cleaned);
                self.sync_draft_doc();
            }
        } else if tag == STROKE_CHIP_TAG {
            if let Ok(index) = usize::try_from(payload)
                && index < self.strokes.len()
            {
                let _ = self.strokes.remove(index);
            }
        } else if tag == REC_CHIP_TAG {
            self.recordings.retain(|seq| (seq.id & CHIP_PAYLOAD_MASK) != payload);
        }
        self.settle_focus();
    }

    pub(crate) fn toggle_queue_drawer(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.close_popovers();
        if self.state.visibility() == Visibility::Minimized {
            self.queue_open = true;
            return self.enter_direct_mode(turn);
        }
        self.queue_open = !self.queue_open;
        self.sync_stage_rect(turn)
    }

    #[allow(clippy::unused_self, reason = "called via self.method() from view! markup")]
    pub(crate) fn seed_demo_queue(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        Self::send_stage_command(&StageBusCommand::SeedDemoQueue, turn)
    }

    pub(crate) fn toggle_worker_expand(&mut self, id: u64) {
        self.expanded_worker_id = if self.expanded_worker_id == Some(id) {
            None
        } else {
            Some(id)
        };
    }

    pub(crate) fn toggle_patch_expand(&mut self, id: u64) {
        self.expanded_patch_id = if self.expanded_patch_id == Some(id) {
            None
        } else {
            Some(id)
        };
    }

    pub(crate) fn cancel_worker(&mut self, turn: &mut Turn<'_, Self>, id: u64) -> Result<(), Fault> {
        if self.expanded_worker_id == Some(id) {
            self.expanded_worker_id = None;
        }
        Self::send_stage_command(&StageBusCommand::CancelWorker(id), turn)
    }

    pub(crate) fn ask_main_about_worker(&mut self, id: u64) {
        let Some(job) = self.stage_hub.workers.iter().find(|item| item.id == id) else {
            return;
        };
        let stage = stage_display_name(job.stage.as_str(), &self.stage_hub.stages);
        self.state.type_line(format!("Adjust worker #{} on {} ({}): ", job.id, stage, job.intent.as_str()));
        self.sync_draft_doc();
        self.focus_line();
    }

    pub(crate) fn stop_preview_patch(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Some(id) = self.previewing_patch().map(|patch| patch.id) else {
            return Ok(());
        };
        if matches!(self.active_lens, StageLens::Review { patch_id, live_preview: true } if patch_id == id) {
            self.active_lens = StageLens::Review { patch_id: id, live_preview: false };
        }
        Self::send_stage_command(&StageBusCommand::TogglePreviewPatch(id), turn)?;
        self.sync_stage_rect(turn)
    }

    pub(crate) fn ask_main_to_merge_patch(&mut self, id: u64) {
        let Some(patch) = self.stage_hub.patches.iter().find(|item| item.id == id) else {
            return;
        };
        let stage = stage_display_name(patch.stage.as_str(), &self.stage_hub.stages);
        let note = match patch.merge_status {
            MergeStatus::Clean => "it is marked clean",
            MergeStatus::Overlaps => "resolve any overlapping hunks carefully before applying",
        };
        self.state.type_line(format!(
            "Review, merge, and apply queued patch '{}' from {} onto {} ({}).",
            patch.title.as_str(),
            patch.branch.as_str(),
            stage,
            note,
        ));
        self.sync_draft_doc();
        self.focus_line();
    }

    pub(crate) fn discard_patch(&mut self, turn: &mut Turn<'_, Self>, id: u64) -> Result<(), Fault> {
        if self.expanded_patch_id == Some(id) {
            self.expanded_patch_id = None;
        }
        if self.open_review_patch_id == Some(id) {
            self.open_review_patch_id = None;
            if matches!(self.active_lens, StageLens::Review { .. }) {
                self.active_lens = StageLens::Game;
            }
            self.refresh_review_view_cache();
        }
        Self::send_stage_command(&StageBusCommand::DiscardPatch(id), turn)?;
        self.sync_stage_rect(turn)
    }

    pub(crate) fn typed(&mut self, text: String) {
        self.state.type_line(text);
        self.release_unnamed_pins();
        self.sync_draft_doc();
    }

    pub(crate) fn submitted(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if self.state.waits() {
            if !self.ready_to_send() {
                self.stop_active_turn(turn)?;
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
                text: sent_text,
                viewport: self.ui.logical_size(),
                strokes: self.strokes.clone(),
                pins: self.picked_pins(),
                media: recording_media,
            };
            self.chat_open = true;
            self.sent_attachments = attachments;
            self.tool = ToolMode::None;
            self.preview = None;
            turn.subscribe::<Tick>();
            self.submit_or_capture(user_id, requested, self.window, turn)?;
        }

        Ok(())
    }

    pub(crate) fn settle_focus(&mut self) {
        if self.tool.captures() || !self.markdown_raw || self.any_popover_open() {
            let _ = self.ui.clear_focus();
        } else {
            self.focus_line();
        }
    }

    pub(crate) fn toggle_paint(&mut self) {
        self.preview = None;
        self.tool = if self.tool.is_paint() {
            ToolMode::None
        } else {
            ToolMode::Pen
        };
        self.settle_focus();
    }

    pub(crate) fn select_pen(&mut self) {
        self.preview = None;
        self.tool = if self.tool == ToolMode::Pen {
            ToolMode::None
        } else {
            ToolMode::Pen
        };
        self.settle_focus();
    }

    pub(crate) fn select_arrow(&mut self) {
        self.preview = None;
        self.tool = if self.tool == ToolMode::Arrow {
            ToolMode::None
        } else {
            ToolMode::Arrow
        };
        self.settle_focus();
    }

    pub(crate) fn select_box(&mut self) {
        self.preview = None;
        self.tool = if self.tool == ToolMode::Box {
            ToolMode::None
        } else {
            ToolMode::Box
        };
        self.settle_focus();
    }

    pub(crate) fn toggle_pick(&mut self) {
        self.preview = None;
        self.tool = if self.tool == ToolMode::Pick {
            ToolMode::None
        } else {
            ToolMode::Pick
        };
        self.settle_focus();
    }

    pub(crate) fn toggle_inspect(&mut self) {
        self.preview = None;
        if self.tool == ToolMode::Inspect {
            self.tool = ToolMode::None;
            self.xray_leave();
        } else {
            self.tool = ToolMode::Inspect;
        }
        self.settle_focus();
    }

    pub(crate) fn toggle_markdown(&mut self) {
        self.markdown_raw = !self.markdown_raw;
        self.sync_draft_doc();
        self.settle_focus();
    }

    #[allow(clippy::unused_self, reason = "called via self.method() from view! markup")]
    pub(crate) fn link_clicked(&mut self, _: String) {}

    pub(crate) fn edit_markdown(&mut self) {
        self.markdown_raw = true;
        self.focus_line();
    }

    pub(crate) fn pick_ink_0(&mut self) {
        self.ink = 0;
        self.settle_focus();
    }

    pub(crate) fn pick_ink_1(&mut self) {
        self.ink = 1;
        self.settle_focus();
    }

    pub(crate) fn pick_ink_2(&mut self) {
        self.ink = 2;
        self.settle_focus();
    }

    pub(crate) fn pick_ink_3(&mut self) {
        self.ink = 3;
        self.settle_focus();
    }

    pub(crate) fn undo_last_stroke(&mut self) {
        self.undo_stroke();
        self.settle_focus();
    }

    pub(crate) fn clear_markup(&mut self) {
        self.strokes.clear();
        self.undone_strokes.clear();
        self.preview = None;
        self.pins.clear();
        self.recordings.clear();
        self.settle_focus();
    }

    pub(crate) fn toggle_tools(&mut self, id: u64) {
        self.thread.toggle_tools(id);
    }

    /// Handles pointer events raised by `MarkupCanvas`, `GripHandle`, and `InspectOverlay`.
    #[allow(clippy::needless_pass_by_value, reason = "aethereal_ui::events passes owned String payload")]
    pub(crate) fn on_canvas(&mut self, turn: &mut Turn<'_, Self>, payload: String) -> Result<(), Fault> {
        if payload == "stage_click" {
            self.close_popovers();
            let _ = self.ui.clear_focus();
            if self.is_on_playable_stage() && self.active_stage_paused() {
                self.set_stage_paused(false, turn)?;
            }
            return Ok(());
        }

        let Some((kind, rest)) = payload.split_once(':') else {
            return Ok(());
        };

        if kind == "g" {
            self.handle_grip_event(rest);
            return Ok(());
        }

        if kind == "r" {
            return self.handle_resize_event(rest, turn);
        }

        if kind == "q" {
            return self.handle_drawer_resize_event(rest, turn);
        }

        if kind == "v" {
            self.handle_void_drawer_drag(rest);
            return Ok(());
        }

        if kind == "w" {
            return self.handle_window_chrome_event(rest, turn);
        }

        if kind == "ix" {
            self.xray_leave();
            return Ok(());
        }

        if kind == "ih" || kind == "ip" {
            let Some((xs, ys)) = rest.split_once(',') else {
                return Ok(());
            };
            let (Ok(x), Ok(y)) = (xs.parse::<f32>(), ys.parse::<f32>()) else {
                return Ok(());
            };
            let pt = Vec2::new(x, y);
            if kind == "ih" {
                return self.xray_hover(pt, turn);
            }
            return self.xray_pick(pt, turn);
        }

        let Some((xs, ys)) = rest.split_once(',') else {
            return Ok(());
        };
        let (Ok(x), Ok(y)) = (xs.parse::<f32>(), ys.parse::<f32>()) else {
            return Ok(());
        };
        let pt = Vec2::new(x, y);

        match kind {
            "p" => {
                self.drop_spot(pt);
                if self.recording.active {
                    let label = self.pins.last().map_or_else(|| Str::from_static("pin"), |h| h.pin.label.clone());
                    self.record_step_frame(text!("pin {label}"), turn)?;
                }
            }
            "d" => {
                self.preview = match self.tool {
                    ToolMode::Pen => Some(Stroke::Pen { ink: self.ink, points: vec![pt] }),
                    ToolMode::Arrow => Some(Stroke::Arrow { ink: self.ink, start: pt, end: pt }),
                    ToolMode::Box => Some(Stroke::Box { ink: self.ink, start: pt, end: pt }),
                    ToolMode::None | ToolMode::Pick | ToolMode::Inspect => None,
                };
            }
            "m" => match &mut self.preview {
                Some(Stroke::Pen { points, .. }) => points.push(pt),
                Some(Stroke::Arrow { end, .. } | Stroke::Box { end, .. }) => *end = pt,
                None => {}
            },
            "u" => {
                if let Some(mut done) = self.preview.take() {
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
            _ => {}
        }
        Ok(())
    }

    pub(crate) fn minimize(&mut self) {
        self.tool = ToolMode::None;
        self.preview = None;
        self.state.minimize();
    }

    pub(crate) fn restore(&mut self) {
        self.state.restore();
        self.focus_line();
    }
}
