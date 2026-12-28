//! Project sidebar archive/restore/delete, subtab navigation, and inline project rename handlers for [`Desk`].

use crate::desk_state::{OpenAgentTab, OpenReview};
use crate::items::{SCRATCHPAD_SUBTAB_SENTINEL, StageLens};
use crate::{Desk, DeskNode, ProjectsSidebarNode};
use aethereal_actor::{Fault, Turn};
use aethereal_bloomery_stage::{StageAgentAction, StageAgentRoster, StageAgentScope, StageBusCommand};
use aethereal_data::Str;
use core::mem;

impl Desk {
    pub fn archive_project_impl(&mut self, turn: &mut Turn<'_, Self>, index: u64) -> Result<(), Fault> {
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
        self.archive_project_scoped_agents(&stage_id, turn)?;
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

    fn archive_project_scoped_agents(&mut self, stage_id: &Str, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.project_active_agent.retain(|(project, _)| project != stage_id);
        let to_archive: Vec<u64> = self
            .stage_hub
            .agents
            .iter()
            .filter(|agent| {
                !matches!(agent.roster, StageAgentRoster::Archived | StageAgentRoster::Deleted)
                    && matches!(&agent.scope, StageAgentScope::Project(project) if project == stage_id)
            })
            .map(|agent| agent.id)
            .collect();
        for agent_id in to_archive {
            self.open_agent_tabs.retain(|tab| *tab != OpenAgentTab::Agent(agent_id));
            if let Some(summary) = self.stage_hub.agents.iter_mut().find(|item| item.id == agent_id) {
                summary.roster = StageAgentRoster::Archived;
            }
            self.send_stage_command(
                &StageBusCommand::Agent(StageAgentAction::SetRoster { agent_id, roster: StageAgentRoster::Archived }),
                turn,
            )?;
        }
        Ok(())
    }

    pub fn restore_archived_project_impl(&mut self, index: u64) {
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

    pub fn soft_delete_archived_project_impl(&mut self, turn: &mut Turn<'_, Self>, index: u64) -> Result<(), Fault> {
        let Some(stage_id) = self.project_entry_id(index) else {
            return Ok(());
        };
        self.archived_stages.retain(|archived| archived != &stage_id);
        if !self.is_stage_deleted(stage_id.as_str()) {
            self.deleted_stages.push(stage_id.clone());
        }
        self.archive_project_scoped_agents(&stage_id, turn)?;
        if !self.has_archived_projects() {
            self.archived_section_open = false;
        }
        Ok(())
    }

    pub fn select_project_subtab_impl(&mut self, turn: &mut Turn<'_, Self>, key: u64) -> Result<(), Fault> {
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

    pub fn start_project_rename_impl(&mut self, index: u64) {
        let Ok(idx) = usize::try_from(index) else {
            return;
        };
        let Some((stage_id, title, _)) = self.all_project_entries().into_iter().nth(idx) else {
            return;
        };
        if aethereal_bloomery_stage::is_void_stage(stage_id.as_str()) {
            return;
        }
        self.drawer_cache.project_rename = crate::ProjectRenameState::Editing { stage_id, draft: title };
        self.ui.focus(&DeskNode::ProjectsSidebar(ProjectsSidebarNode::ProjectRenameInput).path());
    }

    pub fn submit_project_rename_impl(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let state = mem::take(&mut self.drawer_cache.project_rename);
        let (stage_id, draft) = match state {
            crate::ProjectRenameState::Editing { stage_id, draft } => (stage_id, draft),
            crate::ProjectRenameState::Idle => return Ok(()),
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

    #[must_use]
    pub fn project_entry_id(&self, index: u64) -> Option<Str> {
        let idx = usize::try_from(index).unwrap_or(usize::MAX);
        self.all_project_entries().into_iter().nth(idx).map(|(stage_id, _, _)| stage_id)
    }

    #[must_use]
    pub fn is_renaming_project(&self) -> bool {
        matches!(self.drawer_cache.project_rename, crate::ProjectRenameState::Editing { .. })
    }

    #[must_use]
    pub fn project_rename_draft(&self) -> String {
        match &self.drawer_cache.project_rename {
            crate::ProjectRenameState::Editing { draft, .. } => draft.as_str().to_owned(),
            crate::ProjectRenameState::Idle => String::new(),
        }
    }
}
