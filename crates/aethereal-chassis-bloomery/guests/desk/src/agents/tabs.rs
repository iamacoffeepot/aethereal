//! Agent thread/capability caching, stage synchronization, open tab strip, and history popover actions for [`Desk`].

use crate::agents::{CachedAgentThread, ThreadStreamCompleteness, ThreadSyncState};
use crate::desk_state::{
    ActiveAgent, ComposerDraftKey, DraftAgentTab, InlineAgentRename, OpenAgentTab, SessionCapabilities,
};
use crate::items::{AgentTabItem, DRAFT_TAB_TAG, DrawerTab, HistoryPopoverItem};
use crate::{ChatPaneNode, Desk, DeskNode};
use aethereal_actor::{Fault, Tick, Turn};
use aethereal_bloomery_desk_ui::styles;
use aethereal_bloomery_desk_ui::thread::Thread;
use aethereal_bloomery_stage::{
    AgentId, ProjectId, StageAgentAction, StageAgentPhase, StageAgentRoster, StageAgentScope, StageBusCommand, StageId,
};
use aethereal_bloomery_views::agent_wire_session_id;
use aethereal_data::Str;
use core::mem;

impl Desk {
    /// Saves the current chat's live `Thread`, journal sync state, and outbound `queued_messages` into the ephemeral
    /// cache before leaving it.
    pub fn stash_current_thread(&mut self) {
        let key = self.active_agent;
        let mut sync = mem::take(&mut self.drawer_cache.active_thread_sync);
        if self.is_active_chat_running() || matches!(sync.stream, ThreadStreamCompleteness::Streaming) {
            sync.stream = ThreadStreamCompleteness::DetachedMidTurn;
        }
        if !self.thread.is_empty() || sync != ThreadSyncState::default() {
            let entry = CachedAgentThread { thread: mem::take(&mut self.thread), sync };
            if let Some((_, slot)) = self.drawer_cache.chat_threads.iter_mut().find(|(k, _)| *k == key) {
                *slot = entry;
            } else {
                self.drawer_cache.chat_threads.push((key, entry));
            }
        }
        let queued = mem::take(&mut self.queued_messages);
        if queued.is_empty() {
            self.drawer_cache.agent_queued_messages.retain(|(k, _)| *k != key);
        } else if let Some((_, slot)) = self.drawer_cache.agent_queued_messages.iter_mut().find(|(k, _)| *k == key) {
            *slot = queued;
        } else {
            self.drawer_cache.agent_queued_messages.push((key, queued));
        }
    }

    /// Restores a previously stashed live `Thread` and journal sync state for `target`, or returns an empty `Thread`.
    pub fn take_cached_thread(&mut self, target: ActiveAgent) -> Thread {
        self.queued_messages =
            if let Some(pos) = self.drawer_cache.agent_queued_messages.iter().position(|(k, _)| *k == target) {
                self.drawer_cache.agent_queued_messages.swap_remove(pos).1
            } else {
                Vec::new()
            };
        if let Some(pos) = self.drawer_cache.chat_threads.iter().position(|(k, _)| *k == target) {
            let cached = self.drawer_cache.chat_threads.swap_remove(pos).1;
            self.drawer_cache.active_thread_sync = cached.sync;
            cached.thread
        } else {
            self.drawer_cache.active_thread_sync = ThreadSyncState::default();
            Thread::default()
        }
    }

    pub fn stash_current_capabilities(&mut self) {
        if self.session_capabilities.available_models.is_empty()
            && self.session_capabilities.current_model.as_str().is_none()
        {
            return;
        }
        let key = self.active_agent;
        let caps = self.session_capabilities.clone();
        if let Some((_, existing)) = self.drawer_cache.agent_capabilities.iter_mut().find(|(k, _)| *k == key) {
            *existing = caps;
        } else {
            self.drawer_cache.agent_capabilities.push((key, caps));
        }
    }

    pub fn take_cached_capabilities(&mut self, agent: ActiveAgent) -> SessionCapabilities {
        if let Some(idx) = self.drawer_cache.agent_capabilities.iter().position(|(key, _)| *key == agent) {
            self.drawer_cache.agent_capabilities.remove(idx).1
        } else {
            SessionCapabilities::default()
        }
    }

    pub fn switch_to_stage_fallback_agent(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let stage = self.active_stage_id();
        if let Some(agent) = self.stage_hub.agents.iter().find(|item| {
            item.roster == StageAgentRoster::Active
                && match stage {
                    StageId::Void => item.scope == StageAgentScope::General,
                    StageId::Project(p) => item.scope == StageAgentScope::Project(p),
                }
                && self.active_agent != ActiveAgent::Agent(item.id)
        }) {
            let id = agent.id;
            return self.switch_active_agent(ActiveAgent::Agent(id), turn);
        }
        if let Some(draft) =
            self.draft_agent_tabs.iter().find(|d| d.project == stage && self.active_agent != ActiveAgent::Draft(d.id))
        {
            let id = draft.id;
            return self.switch_active_agent(ActiveAgent::Draft(id), turn);
        }
        self.switch_active_agent(ActiveAgent::None, turn)
    }

    /// Records the active tab for `project` so returning to that project restores its own chat.
    pub fn remember_project_agent(&mut self, project: StageId, agent: ActiveAgent) {
        if let Some((_, slot)) = self.project_active_agent.iter_mut().find(|(p, _)| *p == project) {
            *slot = agent;
        } else {
            self.project_active_agent.push((project, agent));
        }
    }

    fn agent_belongs_to_project(&self, agent: ActiveAgent, project: StageId) -> bool {
        if self.is_stage_archived(project) || self.is_stage_deleted(project) {
            return false;
        }
        match agent {
            ActiveAgent::None => false,
            ActiveAgent::Main => false,
            ActiveAgent::Draft(draft_id) => {
                self.draft_agent_tabs.iter().any(|d| d.id == draft_id && d.project == project)
            }
            ActiveAgent::Agent(agent_id) => self.stage_hub.agents.iter().any(|a| {
                a.id == agent_id
                    && a.roster == StageAgentRoster::Active
                    && match project {
                        StageId::Void => a.scope == StageAgentScope::General,
                        StageId::Project(p) => a.scope == StageAgentScope::Project(p),
                    }
            }),
        }
    }

    /// Synchronizes the active chat agent when switching projects, preferring the project's remembered or first
    /// active agent and falling back cleanly to `ActiveAgent::None` when no agent exists yet (never fabricating `Main`).
    pub fn sync_active_agent_for_stage(
        &mut self,
        prev_stage: StageId,
        next_stage: StageId,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        if self.active_agent.has_selection() {
            self.remember_project_agent(prev_stage, self.active_agent);
        }
        let result = if let Some(remembered) = self
            .project_active_agent
            .iter()
            .find(|(p, _)| *p == next_stage)
            .map(|(_, agent)| *agent)
            .filter(|agent| self.agent_belongs_to_project(*agent, next_stage))
        {
            self.switch_active_agent(remembered, turn)
        } else if let Some(existing_id) = (!self.is_stage_archived(next_stage) && !self.is_stage_deleted(next_stage))
            .then(|| {
                self.stage_hub
                    .agents
                    .iter()
                    .find(|a| {
                        a.roster == StageAgentRoster::Active
                            && match next_stage {
                                StageId::Void => a.scope == StageAgentScope::General,
                                StageId::Project(p) => a.scope == StageAgentScope::Project(p),
                            }
                    })
                    .map(|a| a.id)
            })
            .flatten()
        {
            self.switch_active_agent(ActiveAgent::Agent(existing_id), turn)
        } else if let Some(existing_draft) =
            self.draft_agent_tabs.iter().find(|d| d.project == next_stage).map(|d| d.id)
        {
            self.switch_active_agent(ActiveAgent::Draft(existing_draft), turn)
        } else {
            self.switch_active_agent(ActiveAgent::None, turn)
        };
        self.switch_composer_draft(ComposerDraftKey { project: next_stage, agent: self.active_agent });
        result
    }

    /// Ensures the active chat tab is scoped to `project` (never Void's `Main` chat), reusing an active project agent
    /// or draft tab if one exists and otherwise opening a fresh project-scoped draft tab.
    pub fn ensure_project_scoped_chat_for(
        &mut self,
        project: ProjectId,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let stage = StageId::Project(project);
        if self.agent_belongs_to_project(self.active_agent, stage) {
            return Ok(());
        }
        if let Some(existing_id) = self
            .stage_hub
            .agents
            .iter()
            .find(|agent| agent.roster == StageAgentRoster::Active && agent.scope == StageAgentScope::Project(project))
            .map(|agent| agent.id)
        {
            return self.switch_active_agent(ActiveAgent::Agent(existing_id), turn);
        }
        if let Some(existing_draft) =
            self.draft_agent_tabs.iter().find(|draft| draft.project == stage).map(|draft| draft.id)
        {
            return self.switch_active_agent(ActiveAgent::Draft(existing_draft), turn);
        }
        self.create_new_agent(turn)
    }

    /// Synchronizes `DeskState` waiting/idle status and ACP stream subscription when the active peer agent's phase or
    /// generation changes in `StageHubSnapshot`.
    pub fn sync_active_agent_running_state(
        &mut self,
        prev_phase: Option<StageAgentPhase>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let ActiveAgent::Agent(agent_id) = self.active_agent else {
            return Ok(());
        };
        let Some(agent) = self.stage_hub.agents.iter().find(|a| a.id == agent_id).cloned() else {
            return Ok(());
        };
        let awaiting_next_generation = self.state.waits()
            && matches!(agent.phase, StageAgentPhase::Stopped | StageAgentPhase::Faulted)
            && agent_wire_session_id(agent.session.next_generation())
                .is_ok_and(|next| self.followed_agent_session.matches(&next));
        if !awaiting_next_generation {
            if let Ok(session_id) = agent_wire_session_id(agent.session) {
                if !self.followed_agent_session.matches(&session_id) {
                    self.subscribe_agent_stream(session_id, turn)?;
                }
            }
        }

        let prev_running = prev_phase == Some(StageAgentPhase::Running);
        match agent.phase {
            StageAgentPhase::Running => {
                if !self.state.waits() {
                    self.state.begin_waiting(Str::empty());
                }
                turn.subscribe::<Tick>();
            }
            StageAgentPhase::Idle => {
                if prev_running && self.state.waits() {
                    let now_seconds = turn.wall_time().secs();
                    self.refresh_wall_clock(turn);
                    self.end_turn(Str::empty(), now_seconds);
                    if self.queued_messages.is_empty() {
                        self.query_agent_detail(agent_id, false, turn)?;
                    } else {
                        self.dispatch_next_queued(turn)?;
                    }
                }
            }
            StageAgentPhase::Stopped | StageAgentPhase::Faulted => {
                let transitioned = prev_running || (prev_phase.is_some() && prev_phase != Some(agent.phase));
                if transitioned && self.state.waits() {
                    let now_seconds = turn.wall_time().secs();
                    self.refresh_wall_clock(turn);
                    self.end_turn(Str::empty(), now_seconds);
                }
            }
        }
        self.sync_chat_clock_timer(turn)
    }

    /// Open tabs shown in the pure Chat Agent Tab Bar for the active project.
    #[must_use]
    pub fn open_agent_tab_items(&self) -> Vec<AgentTabItem> {
        let project = self.active_stage_id();
        let show_main = self.active_agent.is_main();
        let mut tabs = Vec::new();
        if show_main {
            tabs.push(AgentTabItem {
                key: 0,
                agent_id: 0,
                is_main: true,
                active: self.active_agent.is_main(),
                can_close: false,
                show_more_btn: false,
                can_manage_live: false,
                can_rename: false,
                close_menu_label: Str::from_static("Close tab"),
                title: Str::from_static("Main"),
                branch_label: Str::from_static("main"),
                dot_colour: self.main_agent_dot_colour(),
            });
        }
        for agent in &self.stage_hub.agents {
            let matches_project = match &agent.scope {
                StageAgentScope::Project(proj) => project == StageId::Project(*proj),
                StageAgentScope::General => self.is_on_void(),
            };
            let is_open_tab = matches_project
                && (self.open_agent_tabs.contains(&OpenAgentTab::Agent(agent.id))
                    || self.active_agent.agent_id() == Some(agent.id));
            let is_active_roster = agent.roster == StageAgentRoster::Active && matches_project;
            if !(is_active_roster || is_open_tab) {
                continue;
            }
            let branch_label = agent.branch.to_ref_name();
            tabs.push(AgentTabItem {
                key: u64::from(agent.id.raw()),
                agent_id: u64::from(agent.id.raw()),
                is_main: false,
                active: self.active_agent.agent_id() == Some(agent.id),
                can_close: true,
                show_more_btn: self.active_agent.agent_id() == Some(agent.id),
                can_manage_live: true,
                can_rename: true,
                close_menu_label: Str::from_static("Hibernate & close tab"),
                title: agent.title.clone(),
                branch_label,
                dot_colour: self.agent_phase_colour(agent.phase),
            });
        }
        let project_drafts: Vec<&DraftAgentTab> =
            self.draft_agent_tabs.iter().filter(|draft| draft.project == project).collect();
        let is_sole_project_draft = tabs.is_empty() && project_drafts.len() == 1;
        for (idx, draft) in project_drafts.into_iter().enumerate() {
            let title = if draft.title.is_empty() {
                aethereal_data::text!("Chat {}", idx + 1)
            } else {
                draft.title.clone()
            };
            tabs.push(AgentTabItem {
                key: DRAFT_TAB_TAG | draft.id,
                agent_id: 0,
                is_main: false,
                active: self.active_agent.draft_id() == Some(draft.id),
                can_close: !is_sole_project_draft,
                show_more_btn: self.active_agent.draft_id() == Some(draft.id),
                can_manage_live: false,
                can_rename: true,
                close_menu_label: Str::from_static("Close draft tab"),
                title,
                branch_label: Str::from_static("draft · unsent tab"),
                dot_colour: styles::chrome(self.theme).ink_muted,
            });
        }
        if tabs.len() == 1 {
            tabs[0].can_close = false;
        }
        tabs
    }

    /// Past, hibernated, archived, or disconnected agents shown inside the lightweight `⏱` History popover.
    #[must_use]
    pub fn project_history_popover_items(&self) -> Vec<HistoryPopoverItem> {
        let project = self.active_stage_id();
        let needle = self.history_search.as_str().trim().to_ascii_lowercase();
        self.stage_hub
            .agents
            .iter()
            .filter(|agent| agent.roster != StageAgentRoster::Deleted)
            .filter(|agent| self.agent_belongs_to_live_scope(agent.scope))
            .filter(|agent| match &agent.scope {
                StageAgentScope::Project(proj) => project == StageId::Project(*proj),
                StageAgentScope::General => true,
            })
            .filter(|agent| {
                needle.is_empty()
                    || agent.title.as_str().to_ascii_lowercase().contains(&needle)
                    || agent.branch.to_ref_name().as_str().to_ascii_lowercase().contains(&needle)
            })
            .map(|agent| {
                let status_label = if agent.roster == StageAgentRoster::Archived {
                    Str::from_static("Archived")
                } else if agent.phase == StageAgentPhase::Stopped {
                    Str::from_static("Hibernated")
                } else if agent.phase == StageAgentPhase::Faulted {
                    Str::from_static("Disconnected")
                } else if agent.roster == StageAgentRoster::Recent {
                    Str::from_static("Recent")
                } else {
                    Str::from_static("Active")
                };
                HistoryPopoverItem {
                    id: u64::from(agent.id.raw()),
                    title: agent.title.clone(),
                    status_label,
                    dot_colour: self.agent_phase_colour(agent.phase),
                    archived: agent.roster == StageAgentRoster::Archived,
                }
            })
            .collect()
    }

    /// Whether the lightweight `⏱` History popover currently has zero matching rows.
    #[must_use]
    pub fn project_history_popover_empty(&self) -> bool {
        self.project_history_popover_items().is_empty()
    }

    /// Selects a tab in the pure Chat Agent Tab Bar (`0` = Main, `DRAFT_TAB_TAG | id` = Draft, else live `AgentId`).
    pub fn select_agent_tab_by_key(&mut self, key: u64, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.drawer_tab = DrawerTab::Chat;
        if key == 0 {
            return self.switch_active_agent(ActiveAgent::Main, turn);
        }
        if (key & DRAFT_TAB_TAG) != 0 {
            let draft_id = key & !DRAFT_TAB_TAG;
            self.close_popovers();
            return self.switch_active_agent(ActiveAgent::Draft(draft_id), turn);
        }
        let agent_id = AgentId::new(u32::try_from(key).unwrap_or(0));
        if !self.open_agent_tabs.contains(&OpenAgentTab::Agent(agent_id)) {
            self.open_agent_tabs.push(OpenAgentTab::Agent(agent_id));
        }
        self.switch_active_agent(ActiveAgent::Agent(agent_id), turn)
    }

    /// Closes a tab from the pure Chat Agent Tab Bar (discards unsent Draft; hibernates live agent into History).
    pub fn close_agent_tab_by_key(&mut self, key: u64, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if key == 0 {
            return Ok(());
        }
        if (key & DRAFT_TAB_TAG) != 0 {
            let draft_id = key & !DRAFT_TAB_TAG;
            self.close_agent_tab(OpenAgentTab::Draft(draft_id), turn)?;
            return Ok(());
        }
        let agent_id = AgentId::new(u32::try_from(key).unwrap_or(0));
        self.open_agent_tabs.retain(|tab| *tab != OpenAgentTab::Agent(agent_id));
        let action = StageAgentAction::Hibernate { agent_id };
        self.send_stage_command(&StageBusCommand::Agent(action), turn)?;
        let roster_action = StageAgentAction::SetRoster { agent_id, roster: StageAgentRoster::Recent };
        self.send_stage_command(&StageBusCommand::Agent(roster_action), turn)?;
        if self.active_agent.agent_id() == Some(agent_id) {
            self.switch_to_stage_fallback_agent(turn)?;
        }
        Ok(())
    }

    /// Opens a past/hibernated/archived agent from the `⏱` History popover inline as a chat tab (never hijacks Stage).
    pub fn open_history_agent_inline(&mut self, raw_agent_id: u64, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let agent_id = AgentId::new(u32::try_from(raw_agent_id).unwrap_or(0));
        self.close_popovers();
        self.drawer_tab = DrawerTab::Chat;
        if !self.open_agent_tabs.contains(&OpenAgentTab::Agent(agent_id)) {
            self.open_agent_tabs.push(OpenAgentTab::Agent(agent_id));
        }
        self.switch_active_agent(ActiveAgent::Agent(agent_id), turn)
    }

    /// Triggers inline rename for any live agent or draft tab from its `⋯` or right-click context menu.
    pub fn start_rename_agent_by_key(&mut self, key: u64, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if key == 0 {
            return Ok(());
        }
        if (key & DRAFT_TAB_TAG) != 0 {
            let draft_id = key & !DRAFT_TAB_TAG;
            self.select_agent_tab_by_key(key, turn)?;
            let title = self
                .draft_agent_tabs
                .iter()
                .find(|draft| draft.id == draft_id)
                .map_or_else(Str::empty, |draft| draft.title.clone());
            self.agent_rename = InlineAgentRename::EditingDraft { draft_id, draft: title };
            self.ui.focus(&DeskNode::chat(ChatPaneNode::AgentRenameInput).path());
            return Ok(());
        }
        let agent_id = AgentId::new(u32::try_from(key).unwrap_or(0));
        self.select_agent_tab_by_key(key, turn)?;
        let title = self
            .stage_hub
            .agents
            .iter()
            .find(|agent| agent.id == agent_id)
            .map_or_else(Str::empty, |agent| agent.title.clone());
        self.agent_rename = InlineAgentRename::Editing { agent_id, draft: title };
        self.ui.focus(&DeskNode::chat(ChatPaneNode::AgentRenameInput).path());
        Ok(())
    }

    /// Sends a manual context compaction command for the specified live agent tab.
    pub fn compact_agent_by_key(&mut self, key: u64, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if key == 0 || (key & DRAFT_TAB_TAG) != 0 {
            return Ok(());
        }
        let agent_id = AgentId::new(u32::try_from(key).unwrap_or(0));
        let action = StageAgentAction::Compact { agent_id };
        self.send_stage_command(&StageBusCommand::Agent(action), turn)
    }

    /// Archives or restores the specified live agent tab.
    pub fn toggle_archive_agent_by_key(&mut self, key: u64, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if key == 0 || (key & DRAFT_TAB_TAG) != 0 {
            return Ok(());
        }
        let agent_id = AgentId::new(u32::try_from(key).unwrap_or(0));
        let currently_archived = self
            .stage_hub
            .agents
            .iter()
            .find(|agent| agent.id == agent_id)
            .is_some_and(|agent| agent.roster == StageAgentRoster::Archived);
        let roster = if currently_archived {
            StageAgentRoster::Active
        } else {
            StageAgentRoster::Archived
        };
        let action = StageAgentAction::SetRoster { agent_id, roster };
        self.send_stage_command(&StageBusCommand::Agent(action), turn)?;
        if !currently_archived {
            self.open_agent_tabs.retain(|tab| *tab != OpenAgentTab::Agent(agent_id));
            if self.active_agent.agent_id() == Some(agent_id) {
                self.switch_to_stage_fallback_agent(turn)?;
            }
        }
        Ok(())
    }
}
