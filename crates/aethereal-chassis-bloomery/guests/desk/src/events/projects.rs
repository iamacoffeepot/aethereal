//! Project sidebar archive/restore/delete, undo toast, starter ideas, and in-place rename handlers for [`Desk`].

use crate::desk_state::{ArchiveUndoToast, OpenAgentTab, OpenReview, ProjectRenameState};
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
            self.start_project_rename_impl(index);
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

    /// Prefills the Chat composer with a clickable starter idea on a blank project and focuses Chat.
    pub fn pick_blank_stage_starter(&mut self, turn: &mut Turn<'_, Self>, idea_index: u64) -> Result<(), Fault> {
        let prompt = starter_idea_prompt(idea_index);
        self.drawer_tab = DrawerTab::Chat;
        self.queue_open = false;
        if !self.right_panel_open() {
            self.enter_direct_mode(turn)?;
        }
        self.state.type_line(String::from(prompt));
        self.sync_draft_doc();
        self.focus_line();
        self.sync_stage_rect(turn)
    }
}

fn starter_idea_prompt(idea_index: u64) -> &'static str {
    match idea_index {
        0 => {
            "Build a 4-pad Simon Says color memory mini-game with click counter, streak tracking, and crisp animations."
        }
        1 => {
            "Build an interactive particle canvas where clicking and dragging spawns drifting glowing particles with gravity and color controls."
        }
        _ => {
            "Build an interactive live status dashboard with metric cards, filter controls, and a clean responsive layout."
        }
    }
}

impl Desk {
    /// Creates a new blank project and immediately switches the Right panel to `Chat` so the user lands on the composer.
    pub fn create_blank_stage_impl(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.close_popovers();
        self.drawer_tab = DrawerTab::Chat;
        self.queue_open = false;
        if !self.right_panel_open() {
            self.enter_direct_mode(turn)?;
        }
        self.set_active_lens(StageLens::Game, turn)?;
        let _ = self.open_review.close();
        self.refresh_review_view_cache();
        let min_project = self.next_fresh_project_id();
        self.send_stage_command(&StageBusCommand::CreateBlankStageAt { title: Str::empty(), min_project }, turn)?;
        self.sync_stage_rect(turn)?;
        self.settle_focus();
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

    pub fn archive_project_impl(&mut self, turn: &mut Turn<'_, Self>, index: u64) -> Result<(), Fault> {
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

    pub fn restore_archived_project_impl(&mut self, turn: &mut Turn<'_, Self>, index: u64) -> Result<(), Fault> {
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

    pub fn soft_delete_archived_project_impl(&mut self, turn: &mut Turn<'_, Self>, index: u64) -> Result<(), Fault> {
        let Some(stage_id) = self.project_entry_id(index) else {
            return Ok(());
        };
        let Some(project) = stage_id.project() else {
            return Ok(());
        };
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
        self.select_stage(stage_id, turn)?;
        self.open_review = OpenReview::Patch(patch_id);
        self.set_active_lens(StageLens::Review { patch_id, live_preview: false }, turn)?;
        self.refresh_review_view_cache();
        self.sync_stage_rect(turn)?;
        self.settle_focus();
        Ok(())
    }

    /// Starts in-place renaming directly on the project row with a clean empty draft showing the old title as placeholder.
    pub fn start_project_rename_impl(&mut self, index: u64) {
        let Ok(idx) = usize::try_from(index) else {
            return;
        };
        let Some((stage_id, title, _)) = self.all_project_entries().into_iter().nth(idx) else {
            return;
        };
        let Some(stage) = stage_id.project() else {
            return;
        };
        self.drawer_cache.project_rename = ProjectRenameState::Editing { stage, original: title, draft: Str::empty() };
        let input_path =
            DeskNode::ProjectsSidebar(ProjectsSidebarNode::ProjectRenameInput(ItemKey::from(index))).path();
        self.ui.focus(&input_path);
    }

    pub fn submit_project_rename_impl(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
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
    pub fn is_renaming_project(&self) -> bool {
        self.drawer_cache.project_rename.is_editing()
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
