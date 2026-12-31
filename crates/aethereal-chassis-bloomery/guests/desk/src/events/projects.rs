//! Project sidebar archive/restore/delete, undo toast, starter ideas, and in-place rename handlers for [`Desk`].

use crate::desk_state::{ArchiveUndoToast, OpenAgentTab, ProjectRenameState};
use crate::items::{DrawerTab, StageLens};
use crate::{Desk, DeskNode, ProjectsSidebarNode};
use aethereal_actor::{Fault, Turn};
use aethereal_bloomery_stage::{
    AgentId, ProjectId, ProjectRosterChanged, ProjectRosterState, StageAgentAction, StageAgentRoster, StageAgentScope,
    StageBusCommand, StageId,
};
use aethereal_data::{Str, text};
use aethereal_ui::ItemKey;
use core::mem;

#[aethereal_ui::events]
impl Desk {
    /// Selects a project row, or starts in-place rename when double-clicking the already-active user project.
    pub fn project_row_clicked(&mut self, turn: &mut Turn<'_, Self>, index: u64) -> Result<(), Fault> {
        let Some(stage_id) = self.project_entry_id(index) else {
            return Ok(());
        };
        let Some(project) = stage_id.project() else {
            self.drawer_cache.project_clicks.clear();
            return self.select_stage_by_index(turn, index);
        };
        let blocked = self.is_stage_rebuilding(project) || self.is_stage_upgrade_failed(project);
        let already_active = self.active_stage_id() == stage_id;
        let now_millis = turn.wall_time().millis();
        let is_double = self.drawer_cache.project_clicks.record_and_is_double_click(project, now_millis);
        if already_active && !blocked && is_double {
            self.start_project_rename(index);
            return Ok(());
        }

        self.select_stage_by_index(turn, index)
    }

    /// Restores the most recently archived project from the 1-click Undo toast and selects it.
    pub fn undo_archive_project(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Some(project) = self.drawer_cache.archive_undo.project() else {
            return Ok(());
        };
        self.drawer_cache.archive_undo.clear();
        self.set_project_roster(project, ProjectRosterState::Active, turn)?;
        if !self.has_archived_projects() {
            self.archived_section_open = false;
        }
        self.select_stage(StageId::Project(project), turn)
    }

    /// Dismisses the transient archive Undo toast without restoring the project.
    pub fn dismiss_archive_undo(&mut self) {
        self.drawer_cache.archive_undo.clear();
    }
}

#[aethereal_ui::events]
impl Desk {
    /// Creates a new blank project and immediately switches the Right panel to `Chat` so the user lands on the composer.
    pub fn create_blank_stage(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.close_popovers();
        self.drawer_tab = DrawerTab::Chat;
        self.queue_open = false;
        if !self.right_panel_open() {
            self.enter_direct_mode(turn)?;
        }
        self.set_active_lens(StageLens::Empty, turn)?;
        let min_project = self.next_fresh_project_id();
        self.drawer_cache.colony.pending_new_project_rename = Some(min_project);
        self.send_stage_command(&StageBusCommand::CreateBlankStageAt { title: Str::empty(), min_project }, turn)?;
        self.sync_stage_rect(turn)?;
        if !self.maybe_focus_pending_new_project_rename() {
            self.settle_focus();
        }
        Ok(())
    }

    /// Moves `project` between active, archived, and deleted here and in
    /// [`StageBus`](aethereal_bloomery_stage::StageBus), which has it journaled.
    pub fn set_project_roster(
        &mut self,
        project: ProjectId,
        state: ProjectRosterState,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let changed = ProjectRosterChanged { project, state };
        self.place_on_roster(changed);
        self.send_stage_command(&StageBusCommand::SetProjectRoster(changed), turn)
    }

    /// Takes each entry of `next` the last snapshot did not hold, so one sent before a click here undoes nothing.
    pub fn apply_project_roster(&mut self, next: &[ProjectRosterChanged]) {
        for changed in next {
            if !self.stage_hub.project_roster.contains(changed) {
                self.place_on_roster(*changed);
            }
        }
    }

    /// Lists `changed.project` where it now stands. One put away keeps no upgrade card, badge, or port in progress.
    fn place_on_roster(&mut self, changed: ProjectRosterChanged) {
        let ProjectRosterChanged { project, state } = changed;
        self.archived_stages.retain(|archived| *archived != project);
        self.deleted_stages.retain(|deleted| *deleted != project);
        match state {
            ProjectRosterState::Active => return,
            ProjectRosterState::Archived => self.archived_stages.push(project),
            ProjectRosterState::Deleted => self.deleted_stages.push(project),
        }

        let _ = self.drawer_cache.stage_upgrades.remove(project);
        self.drawer_cache.stage_upgrades.clear_porting(project);
    }

    pub fn archive_project(&mut self, turn: &mut Turn<'_, Self>, index: u64) -> Result<(), Fault> {
        let entries = self.all_project_entries();
        let Some((stage_id, title, _)) = entries.get(usize::try_from(index).unwrap_or(usize::MAX)).cloned() else {
            return Ok(());
        };
        let Some(project) = stage_id.project() else {
            return Ok(());
        };
        self.set_project_roster(project, ProjectRosterState::Archived, turn)?;
        if self.drawer_cache.project_rename.is_editing_project(project) {
            self.drawer_cache.project_rename = ProjectRenameState::Idle;
        }
        self.drawer_cache.archive_undo = ArchiveUndoToast::Visible { project, title };
        self.archive_project_scoped_agents(project, turn)?;
        if self.active_stage_id() == stage_id {
            let next_active = entries
                .into_iter()
                .map(|(id, _, _)| id)
                .find(|&id| !self.is_stage_archived(id) && !self.is_stage_deleted(id))
                .unwrap_or(StageId::Void);
            self.select_stage(next_active, turn)?;
        }
        Ok(())
    }

    fn archive_project_scoped_agents(&mut self, project: ProjectId, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.project_active_agent.retain(|(stage, _)| *stage != StageId::Project(project));
        let to_archive: Vec<AgentId> = self
            .stage_hub
            .agents
            .iter()
            .filter(|agent| {
                !matches!(agent.roster, StageAgentRoster::Archived | StageAgentRoster::Deleted)
                    && agent.scope == StageAgentScope::Project(project)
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

    pub fn restore_archived_project(&mut self, turn: &mut Turn<'_, Self>, index: u64) -> Result<(), Fault> {
        let Some(stage_id) = self.project_entry_id(index) else {
            return Ok(());
        };
        if let Some(project) = stage_id.project() {
            self.set_project_roster(project, ProjectRosterState::Active, turn)?;
            if self.drawer_cache.archive_undo.project() == Some(project) {
                self.drawer_cache.archive_undo.clear();
            }
        }
        self.ensure_project_expanded(stage_id);
        if !self.has_archived_projects() {
            self.archived_section_open = false;
        }
        Ok(())
    }

    pub fn soft_delete_archived_project(&mut self, turn: &mut Turn<'_, Self>, index: u64) -> Result<(), Fault> {
        let Some(stage_id) = self.project_entry_id(index) else {
            return Ok(());
        };
        let Some(project) = stage_id.project() else {
            return Ok(());
        };
        self.drawer_cache.colony.confirm_delete_archived_project = None;
        self.set_project_roster(project, ProjectRosterState::Deleted, turn)?;
        if self.drawer_cache.archive_undo.project() == Some(project) {
            self.drawer_cache.archive_undo.clear();
        }
        self.archive_project_scoped_agents(project, turn)?;
        if !self.has_archived_projects() {
            self.archived_section_open = false;
        }
        Ok(())
    }

    /// Arms 2-step confirmation before permanently removing an archived project from the Archive footer.
    pub fn request_delete_archived_project(&mut self, index: u64) {
        if let Some(project) = self.project_entry_id(index).and_then(StageId::project) {
            self.drawer_cache.colony.confirm_delete_archived_project = Some(project);
        }
    }

    /// Cancels a pending 2-step archive project deletion confirmation.
    pub fn cancel_delete_archived_project(&mut self) {
        self.drawer_cache.colony.confirm_delete_archived_project = None;
    }

    /// Cancels inline project rename; if the project was freshly created and unconfirmed, removes the placeholder.
    pub fn cancel_project_rename(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let state = mem::take(&mut self.drawer_cache.project_rename);
        let ProjectRenameState::Editing { stage, is_new_project, .. } = state else {
            return Ok(());
        };
        if is_new_project {
            self.set_project_roster(stage, ProjectRosterState::Deleted, turn)?;
            self.stage_hub.stages.retain(|item| item.id != StageId::Project(stage));
            if self.active_stage_id() == StageId::Project(stage) {
                let fallback = self
                    .all_project_entries()
                    .into_iter()
                    .map(|(id, _, _)| id)
                    .find(|&id| !self.is_stage_archived(id) && !self.is_stage_deleted(id))
                    .unwrap_or(StageId::Void);
                self.select_stage(fallback, turn)?;
            }
        }
        self.settle_focus();
        Ok(())
    }

    /// Focuses inline rename on a newly created project once it arrives in `stage_hub.stages`.
    pub fn maybe_focus_pending_new_project_rename(&mut self) -> bool {
        let Some(min_project) = self.drawer_cache.colony.pending_new_project_rename else {
            return false;
        };
        let found_index =
            self.all_project_entries().into_iter().enumerate().find_map(|(idx, (stage_id, _, _))| {
                stage_id.project().filter(|p| *p >= min_project).map(|_| idx as u64)
            });
        let Some(index) = found_index else {
            return false;
        };
        self.drawer_cache.colony.pending_new_project_rename = None;
        if let Some(stage_id) = self.project_entry_id(index) {
            self.ensure_project_expanded(stage_id);
        }
        self.start_project_rename_with_flag(index, true);
        true
    }

    /// Starts in-place renaming directly on the project row with a clean empty draft showing the old title as placeholder.
    pub fn start_project_rename(&mut self, index: u64) {
        self.start_project_rename_with_flag(index, false);
    }

    fn start_project_rename_with_flag(&mut self, index: u64, is_new_project: bool) {
        let Ok(idx) = usize::try_from(index) else {
            return;
        };
        let Some((stage_id, title, _)) = self.all_project_entries().into_iter().nth(idx) else {
            return;
        };
        let Some(stage) = stage_id.project() else {
            return;
        };
        self.drawer_cache.project_rename =
            ProjectRenameState::Editing { stage, original: title, draft: Str::empty(), is_new_project };
        let input_path =
            DeskNode::ProjectsSidebar(ProjectsSidebarNode::ProjectRenameInput(ItemKey::from(index))).path();
        self.ui.focus(&input_path);
    }

    pub fn submit_project_rename(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let state = mem::take(&mut self.drawer_cache.project_rename);
        let (project, draft) = match state {
            ProjectRenameState::Editing { stage, draft, .. } => (stage, draft),
            ProjectRenameState::Idle => return Ok(()),
        };
        let trimmed = draft.as_str().trim();
        if trimmed.is_empty() {
            return Ok(());
        }
        let title = Str::copy_str(trimmed);
        if let Some(stage) = self.stage_hub.stages.iter_mut().find(|item| item.id == StageId::Project(project)) {
            stage.title = title.clone();
        }
        self.send_stage_command(&StageBusCommand::RenameStage { id: project, title }, turn)
    }

    #[must_use]
    pub fn project_entry_id(&self, index: u64) -> Option<StageId> {
        let idx = usize::try_from(index).unwrap_or(usize::MAX);
        self.all_project_entries().into_iter().nth(idx).map(|(stage_id, _, _)| stage_id)
    }

    #[must_use]
    pub fn project_rename_draft(&self) -> String {
        match &self.drawer_cache.project_rename {
            ProjectRenameState::Editing { draft, .. } => draft.as_str().to_owned(),
            ProjectRenameState::Idle => String::new(),
        }
    }

    #[must_use]
    pub fn project_rename_placeholder(&self) -> Str {
        self.drawer_cache.project_rename.placeholder()
    }

    #[must_use]
    pub fn has_archive_undo_toast(&self) -> bool {
        self.drawer_cache.archive_undo.is_visible()
    }

    #[must_use]
    pub fn archive_undo_label(&self) -> Str {
        text!("Archived {}", self.drawer_cache.archive_undo.title())
    }
}
