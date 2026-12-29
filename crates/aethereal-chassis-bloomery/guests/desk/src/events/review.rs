//! Patch review lens, live preview toggle, merge/discard, and file browser drawer handlers for [`Desk`].

use crate::Desk;
use crate::desk_state::{MergingPatch, OpenReview};
use crate::items::{DrawerTab, StageLens, stage_display_name};
use aethereal_actor::{Fault, Turn};
use aethereal_bloomery_desk_ui::review;
use aethereal_bloomery_desk_ui::state::Visibility;
use aethereal_bloomery_stage::StageBusCommand;
use aethereal_data::Str;

impl Desk {
    pub fn toggle_review_file_section_impl(&mut self, file_index: usize) {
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

    pub fn select_review_lens_impl(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if self.drawer_cache.domain_review.swarm_review.is_some() && self.open_review.patch_id().is_none() {
            self.set_active_lens(StageLens::SwarmReview, turn)?;
            self.sync_stage_rect(turn)?;
            self.settle_focus();
            return Ok(());
        }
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

    pub fn open_patch_review_impl(&mut self, turn: &mut Turn<'_, Self>, id: u64) -> Result<(), Fault> {
        let Some(patch) = self.stage_hub.patches.iter().find(|item| item.id == id).cloned() else {
            return Ok(());
        };
        if self.active_stage_id() != patch.stage {
            self.select_stage(patch.stage, turn)?;
        }
        self.open_review = OpenReview::Patch(id);
        self.review_lightbox.close();
        self.drawer_cache.review_file_diffs.reset_for_patch(id);
        self.drawer_cache.domain_review.reset_for_patch();
        if patch.attention.has_overrides() {
            self.review_sabi_panel.open_attention();
        } else {
            self.review_sabi_panel.close();
        }
        self.refresh_review_view_cache();
        self.request_open_review_images(turn);
        self.auto_load_open_review_diffs(turn)?;
        self.set_active_lens(StageLens::Review { patch_id: id, live_preview: false }, turn)?;
        self.sync_stage_rect(turn)?;
        self.settle_focus();
        Ok(())
    }

    pub fn set_review_mode_diff_impl(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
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

    pub fn set_review_mode_live_impl(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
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

    pub fn file_browser_up_impl(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if self.file_dir_stack.len() <= 1 {
            return Ok(());
        }
        self.file_dir_stack.pop();
        if let Some((label, tree)) = self.file_dir_stack.last().cloned() {
            self.request_tree_artifact(label, tree, false, turn)?;
        }
        Ok(())
    }

    pub fn close_file_lens_impl(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.file_open.close();
        self.file_open_lines.clear();
        let active_stage = self.active_stage_id();
        self.drawer_cache.project_open_files.clear_for_project(active_stage);
        self.refresh_file_view_cache();
        if self.active_lens == StageLens::File {
            self.set_active_lens(StageLens::Game, turn)?;
        }
        self.sync_stage_rect(turn)
    }

    pub fn select_file_branch_impl(&mut self, turn: &mut Turn<'_, Self>, index: u64) -> Result<(), Fault> {
        let Ok(idx) = usize::try_from(index) else {
            return Ok(());
        };
        let items = self.file_branch_items();
        let Some(selected) = items.get(idx) else {
            return Ok(());
        };
        let name = selected.name.clone();
        self.file_branch = name.clone();
        self.file_dir_stack.clear();
        self.file_search_query = Str::empty();
        self.refresh_file_search_cache();
        self.drawer_cache.file_branch_links.clear();
        self.drawer_cache.swarm.file_branch_diff = None;
        if !self.file_can_diff_vs_main() {
            self.drawer_cache.swarm.file_diff_vs_main = false;
            self.drawer_cache.swarm.file_diff_status = Str::empty();
        } else if self.drawer_cache.swarm.file_diff_vs_main {
            self.request_branch_diff(turn)?;
        }
        if let Some((_, tree)) = self.file_branches.iter().find(|(b, _)| b == &name).cloned() {
            self.request_branch_index(tree, turn)?;
            self.request_branch_links(turn)?;
            return self.request_tree_artifact(Str::from_static("root"), tree, true, turn);
        }
        if !self.is_sandbox() {
            return self.request_file_browser_root(turn);
        }
        Ok(())
    }

    pub fn toggle_files_drawer_impl(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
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

    pub fn file_browser_open_impl(&mut self, turn: &mut Turn<'_, Self>, index: u64) -> Result<(), Fault> {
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
            self.refresh_file_search_cache();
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

    pub fn close_patch_review_impl(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if self.is_swarm_review_active() {
            self.review_lightbox.close();
            self.drawer_cache.domain_review.swarm_review = None;
            self.refresh_review_domain_cache();
            self.active_lens = StageLens::Swarm;
            return self.sync_stage_rect(turn);
        }
        if let Some(patch_id) = self.open_review.close() {
            self.review_lightbox.close();
            self.drawer_cache.review_file_diffs.clear();
            self.drawer_cache.domain_review.reset_for_patch();
            self.review_sabi_panel.close();
            self.refresh_review_view_cache();
            if self.stage_hub.patches.iter().any(|item| item.id == patch_id && item.previewing) {
                self.send_stage_command(&StageBusCommand::TogglePreviewPatch(patch_id), turn)?;
            }
            if matches!(self.active_lens, StageLens::Review { .. }) {
                self.active_lens = StageLens::Game;
            }
        } else if self.drawer_cache.domain_review.swarm_review.take().is_some() {
            self.review_lightbox.close();
            self.refresh_review_domain_cache();
            if self.active_lens == StageLens::SwarmReview {
                self.active_lens = StageLens::Swarm;
            }
        }
        self.sync_stage_rect(turn)
    }

    pub fn merge_open_review_patch_impl(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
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

    pub fn discard_patch_impl(&mut self, turn: &mut Turn<'_, Self>, id: u64) -> Result<(), Fault> {
        if self.open_review.is_patch(id) {
            let _ = self.open_review.close();
            self.review_lightbox.close();
            self.drawer_cache.review_file_diffs.clear();
            self.drawer_cache.domain_review.reset_for_patch();
            self.review_sabi_panel.close();
            if matches!(self.active_lens, StageLens::Review { .. }) {
                self.active_lens = StageLens::Game;
            }
            self.refresh_review_view_cache();
        }
        self.send_stage_command(&StageBusCommand::DiscardPatch(id), turn)?;
        self.sync_stage_rect(turn)
    }

    pub fn ask_main_to_resolve_patch(&mut self, id: u64) {
        let Some(patch) = self.stage_hub.patches.iter().find(|item| item.id == id) else {
            return;
        };
        let stage = stage_display_name(patch.stage, &self.stage_hub.stages);
        self.state.type_line(format!(
            "Resolve the overlapping hunks in queued patch '{}' from {} onto {} and prepare it for merge.",
            patch.title.as_str(),
            patch.branch.to_ref_name().as_str(),
            stage,
        ));
        self.drawer_tab = DrawerTab::Chat;
        self.sync_draft_doc();
        self.focus_line();
    }
}
