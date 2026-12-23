//! Multi-agent view models, session stream switching, timeline restoration, and lifecycle actions for [`Desk`].

use crate::ChatPaneNode;
use crate::Desk;
use crate::desk_state::{
    ActiveAgent, AgentConnectionNotice, DraftAgentTab, FollowedAgentSession, InlineAgentRename, OpenAgentStage,
    OpenAgentTab, PendingDraftBind,
};
use crate::items::{
    ActiveAgentCardItem, AgentStageTimelineItem, AgentSwitcherItem, AgentTabItem, DRAFT_TAB_TAG, DrawerTab,
    EffortLevel, HistoryPopoverItem, SidebarAgentItem, StageLens,
};
use crate::live::DeskQuery;
use aethereal_actor::{Fault, Tick, Turn, path};
use aethereal_bloomery_acp::{AcpSessions, AcpStreamEvents, SubscribeStream, UnsubscribeStream};
use aethereal_bloomery_desk_ui::styles;
use aethereal_bloomery_desk_ui::thread::{Moment, Thread};
use aethereal_bloomery_desk_ui::tool_group::{Reported, ToolStatus};
use aethereal_bloomery_llm::{SessionId, SessionQuery, SessionView};
use aethereal_bloomery_reactor::{QueryView, Reactors, View as _};
use aethereal_bloomery_stage::{
    StageAgentAction, StageAgentPhase, StageAgentRole, StageAgentRoster, StageAgentScope, StageAgentSummary,
    StageBusCommand, StageThoughtLevel, is_void_stage,
};
use aethereal_bloomery_views::{AgentDetail, AgentId, AgentQuery, AgentTimelineItem, AgentView};
use aethereal_data::{Str, text, to_bytes};
use aethereal_render::text::Colour;
use core::mem;

/// Default maximum timeline entries requested when opening an agent conversation.
const MAX_AGENT_TIMELINE_ITEMS: u32 = 120;

impl Desk {
    /// Whether the right chat dock header agent bar should be displayed.
    #[allow(clippy::unused_self, reason = "called via self.method() from view! markup")]
    #[must_use]
    pub const fn show_agent_bar(&self) -> bool {
        true
    }

    /// Currently active uninitialized draft tab, if [`Desk::active_agent`] is [`ActiveAgent::Draft`].
    #[must_use]
    pub fn active_draft_tab(&self) -> Option<&DraftAgentTab> {
        let draft_id = self.active_agent.draft_id()?;
        self.draft_agent_tabs.iter().find(|tab| tab.id == draft_id)
    }

    /// Whether the provider picker is locked for the current chat (unlocked only while in `Draft`).
    #[must_use]
    pub const fn is_active_provider_locked(&self) -> bool {
        !self.active_agent.is_draft()
    }

    /// Currently active background agent summary from `stage_hub.agents`, if not on Main.
    #[must_use]
    pub fn active_agent_summary(&self) -> Option<&StageAgentSummary> {
        let id = self.active_agent.agent_id()?;
        self.stage_hub.agents.iter().find(|agent| agent.id == id)
    }

    /// Agent summary currently popped out to `StageLens::Agent`, if any.
    #[must_use]
    pub fn stage_agent_summary(&self) -> Option<&StageAgentSummary> {
        let id = self.open_agent_stage.agent_id()?;
        self.stage_hub.agents.iter().find(|agent| agent.id == id)
    }

    /// Label shown on the active agent tab/switcher trigger.
    #[must_use]
    pub fn active_agent_title(&self) -> Str {
        if self.active_agent.is_draft() {
            return Str::from_static("New chat");
        }
        self.active_agent_summary().map_or_else(|| Str::from_static("Main"), |agent| agent.title.clone())
    }

    /// Status dot colour for the active agent in the right chat header.
    /// Unified status dot colour for `Main` across header, sidebar, and switcher dropdown.
    #[must_use]
    pub fn main_agent_dot_colour(&self) -> Colour {
        if self.is_waiting() && self.active_agent.is_main() {
            self.working_dot_colour()
        } else {
            styles::chrome(self.theme).ink_muted
        }
    }

    #[must_use]
    pub fn active_agent_dot_colour(&self) -> Colour {
        if let Some(agent) = self.active_agent_summary() {
            return self.agent_phase_colour(agent.phase);
        }
        self.main_agent_dot_colour()
    }

    /// Empty-state card heading tailored to the active project agent or Draft tab.
    #[must_use]
    pub fn empty_state_title_label(&self) -> Str {
        if self.active_agent.is_draft() {
            return text!("New chat in {}", self.active_stage_title());
        }
        self.active_agent_summary().map_or_else(|| text!("{}", self.active_stage_title()), |agent| agent.title.clone())
    }

    /// Empty-state card description tailored to the active project agent or Draft tab.
    #[must_use]
    pub fn empty_state_body_label(&self) -> Str {
        if self.active_agent.is_draft() {
            return Str::from_static(
                "Draft tab — no branch or session initialized yet. Pick provider, model, and effort below, or start typing.",
            );
        }
        self.active_agent_summary().map_or_else(
            || {
                if self.is_on_void() {
                    Str::from_static(
                        "Void controls Bloomery Studio and your customizable home canvas. Every change lands via the Patch Queue.",
                    )
                } else {
                    Str::from_static(
                        "Click the stage to play directly, sketch or pin elements on screen, or message an agent on its own branch.",
                    )
                }
            },
            |agent| {
                let scope = match &agent.scope {
                    StageAgentScope::General => "general workspace",
                    StageAgentScope::Project(project) => project.as_str(),
                };
                text!("Isolated agent on {} ({scope}). Changes queue into Ready to Review.", agent.branch)
            },
        )
    }

    /// Empty-state card shortcut hint tailored to Main vs worker agents.
    #[must_use]
    pub fn empty_state_hint_label(&self) -> Str {
        if self.active_agent.is_main() {
            Str::from_static("F1 Play Mode · Alt X-Ray · /compact · /state <name>")
        } else {
            Str::from_static("/compact · /hibernate · Ready to Review on submit")
        }
    }

    /// Icon tint colour for active vs inactive Agent Bar icon buttons.
    #[must_use]
    pub fn agent_bar_glyph_colour(&self, active: bool) -> Colour {
        let palette = styles::chrome(self.theme);
        if active {
            palette.accent_ink
        } else {
            palette.ink_secondary
        }
    }

    #[must_use]
    pub fn agent_pin_glyph_colour(&self) -> Colour {
        self.agent_bar_glyph_colour(self.active_agent_pinned())
    }

    #[must_use]
    pub fn agent_pop_glyph_colour(&self) -> Colour {
        self.agent_bar_glyph_colour(false)
    }

    #[must_use]
    pub fn agent_more_glyph_colour(&self) -> Colour {
        self.agent_bar_glyph_colour(false)
    }

    #[must_use]
    pub fn show_stage_agent_empty(&self) -> bool {
        self.stage_agent_timeline.is_empty()
    }

    /// Colour representing one [`StageAgentPhase`].
    #[must_use]
    pub fn agent_phase_colour(&self, phase: StageAgentPhase) -> Colour {
        let palette = styles::chrome(self.theme);
        match phase {
            StageAgentPhase::Running => self.working_dot_colour(),
            StageAgentPhase::Faulted => palette.stop_ink,
            StageAgentPhase::Stopped | StageAgentPhase::Idle => palette.ink_muted,
        }
    }

    /// Whether the active agent's branch is behind `engine/main`.
    #[must_use]
    pub fn show_active_agent_behind_chip(&self) -> bool {
        self.active_agent_summary().is_some_and(|agent| agent.behind_main)
    }

    /// Open patch ID belonging to the active agent's branch, if any.
    #[must_use]
    pub fn active_agent_open_patch_id(&self) -> Option<u64> {
        let agent = self.active_agent_summary()?;
        self.stage_hub.patches.iter().find(|patch| patch.branch == agent.branch).map(|patch| patch.id)
    }

    /// Whether the active agent has an open Ready-to-Review patch chip (`→ Review #N`).
    #[must_use]
    pub fn show_active_agent_review_chip(&self) -> bool {
        self.active_agent_open_patch_id().is_some()
    }

    /// Label for the active agent's open review patch chip.
    #[must_use]
    pub fn active_agent_review_chip_label(&self) -> Str {
        self.active_agent_open_patch_id().map_or_else(Str::empty, |id| text!("→ Review #{id}"))
    }

    /// Whether the collapsible Agent History list in the left sidebar is open.
    #[must_use]
    pub fn show_agent_history_list(&self) -> bool {
        self.agent_history_open && self.has_history_agents()
    }

    /// Whether the currently viewed chat tab has a live running turn.
    #[must_use]
    pub fn is_active_chat_running(&self) -> bool {
        match self.active_agent {
            ActiveAgent::Main | ActiveAgent::Draft(_) => self.state.waits(),
            ActiveAgent::Agent(agent_id) => {
                self.state.waits()
                    || self
                        .stage_hub
                        .agents
                        .iter()
                        .any(|agent| agent.id == agent_id && agent.phase == StageAgentPhase::Running)
            }
        }
    }

    /// Saves the current chat's live `Thread` and outbound `queued_messages` into the ephemeral cache before leaving it.
    pub fn stash_current_thread(&mut self) {
        let key = self.active_agent;
        if !self.thread.is_empty() {
            let current = mem::take(&mut self.thread);
            if let Some((_, slot)) = self.drawer_cache.chat_threads.iter_mut().find(|(k, _)| *k == key) {
                *slot = current;
            } else {
                self.drawer_cache.chat_threads.push((key, current));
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

    /// Restores a previously stashed live `Thread` for `target`, or returns an empty `Thread`.
    fn take_cached_thread(&mut self, target: ActiveAgent) -> Thread {
        self.queued_messages =
            if let Some(pos) = self.drawer_cache.agent_queued_messages.iter().position(|(k, _)| *k == target) {
                self.drawer_cache.agent_queued_messages.swap_remove(pos).1
            } else {
                Vec::new()
            };
        if let Some(pos) = self.drawer_cache.chat_threads.iter().position(|(k, _)| *k == target) {
            self.drawer_cache.chat_threads.swap_remove(pos).1
        } else {
            Thread::default()
        }
    }

    fn stash_current_capabilities(&mut self) {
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

    fn take_cached_capabilities(&mut self, agent: ActiveAgent) -> super::desk_state::SessionCapabilities {
        if let Some(idx) = self.drawer_cache.agent_capabilities.iter().position(|(key, _)| *key == agent) {
            self.drawer_cache.agent_capabilities.remove(idx).1
        } else {
            super::desk_state::SessionCapabilities::default()
        }
    }

    fn switch_to_stage_fallback_agent(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let stage = Str::copy_str(self.active_stage_id());
        if is_void_stage(stage.as_str()) {
            return self.switch_active_agent(ActiveAgent::Main, turn);
        }
        if let Some(agent) = self.stage_hub.agents.iter().find(|item| {
            item.roster == StageAgentRoster::Active
                && matches!(&item.scope, StageAgentScope::Project(p) if p.as_str() == stage.as_str())
                && self.active_agent != ActiveAgent::Agent(item.id)
        }) {
            let id = agent.id;
            return self.switch_active_agent(ActiveAgent::Agent(id), turn);
        }
        if let Some(draft) = self
            .draft_agent_tabs
            .iter()
            .find(|d| d.project.as_str() == stage.as_str() && self.active_agent != ActiveAgent::Draft(d.id))
        {
            let id = draft.id;
            return self.switch_active_agent(ActiveAgent::Draft(id), turn);
        }
        self.create_new_agent(turn)
    }

    /// Records the active tab for `project` so returning to that project restores its own chat.
    fn remember_project_agent(&mut self, project: &str, agent: ActiveAgent) {
        if project.is_empty() {
            return;
        }
        if let Some((_, slot)) = self.project_active_agent.iter_mut().find(|(p, _)| p.as_str() == project) {
            *slot = agent;
        } else {
            self.project_active_agent.push((Str::copy_str(project), agent));
        }
    }

    fn agent_belongs_to_project(&self, agent: ActiveAgent, project: &str) -> bool {
        match agent {
            ActiveAgent::Main => is_void_stage(project),
            ActiveAgent::Draft(draft_id) => {
                self.draft_agent_tabs.iter().any(|d| d.id == draft_id && d.project.as_str() == project)
            }
            ActiveAgent::Agent(agent_id) => self.stage_hub.agents.iter().any(|a| {
                a.id == agent_id
                    && a.roster != StageAgentRoster::Deleted
                    && matches!(&a.scope, StageAgentScope::Project(p) if p.as_str() == project)
            }),
        }
    }

    /// Isolates chats per project when switching stages: Void uses `Main`; every other project uses its own
    /// primary project-scoped agent or lazy project `Draft` tab.
    pub fn sync_active_agent_for_stage(
        &mut self,
        prev_stage: &str,
        next_stage: &str,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        self.remember_project_agent(prev_stage, self.active_agent);
        if is_void_stage(next_stage) {
            let remembered = self
                .project_active_agent
                .iter()
                .find(|(p, _)| is_void_stage(p.as_str()))
                .map(|(_, agent)| *agent)
                .filter(|agent| self.agent_belongs_to_project(*agent, next_stage))
                .unwrap_or(ActiveAgent::Main);
            return self.switch_active_agent(remembered, turn);
        }
        if let Some(remembered) = self
            .project_active_agent
            .iter()
            .find(|(p, _)| p.as_str() == next_stage)
            .map(|(_, agent)| *agent)
            .filter(|agent| self.agent_belongs_to_project(*agent, next_stage))
        {
            return self.switch_active_agent(remembered, turn);
        }
        if let Some(existing_id) = self
            .stage_hub
            .agents
            .iter()
            .find(|a| {
                a.roster == StageAgentRoster::Active
                    && matches!(&a.scope, StageAgentScope::Project(p) if p.as_str() == next_stage)
            })
            .map(|a| a.id)
        {
            return self.switch_active_agent(ActiveAgent::Agent(existing_id), turn);
        }
        if let Some(existing_draft) =
            self.draft_agent_tabs.iter().find(|d| d.project.as_str() == next_stage).map(|d| d.id)
        {
            return self.switch_active_agent(ActiveAgent::Draft(existing_draft), turn);
        }
        self.create_new_agent(turn)
    }

    /// Synchronizes `DeskState` waiting/idle status when the active peer agent's phase changes in `StageHubSnapshot`.
    pub fn sync_active_agent_running_state(
        &mut self,
        prev_running: bool,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let ActiveAgent::Agent(agent_id) = self.active_agent else {
            return Ok(());
        };
        let Some(phase) = self.stage_hub.agents.iter().find(|a| a.id == agent_id).map(|a| a.phase) else {
            return Ok(());
        };
        if phase == StageAgentPhase::Running {
            if !self.state.waits() {
                self.state.begin_waiting(Str::empty());
            }
            turn.subscribe::<Tick>();
        } else if prev_running && self.state.waits() {
            let now_seconds = turn.wall_time().secs();
            self.end_turn(Str::empty(), now_seconds);
            if !self.queued_messages.is_empty() {
                let next = self.queued_messages.remove(0);
                self.dispatch_queued_message(next, turn)?;
            }
        }
        Ok(())
    }

    /// Open tabs shown in the pure Chat Agent Tab Bar for the active project.
    #[must_use]
    pub fn open_agent_tab_items(&self) -> Vec<AgentTabItem> {
        let project = self.active_stage_id();
        let show_main = self.is_on_void() || self.active_agent.is_main();
        let mut tabs = Vec::new();
        if show_main {
            tabs.push(AgentTabItem {
                key: 0,
                agent_id: 0,
                is_draft: false,
                is_main: true,
                active: self.active_agent.is_main(),
                can_close: false,
                is_archived: false,
                show_more_btn: false,
                can_manage_live: false,
                title: Str::from_static("Main"),
                branch_label: Str::from_static("main"),
                dot_colour: self.main_agent_dot_colour(),
            });
        }
        for agent in &self.stage_hub.agents {
            let matches_project = match &agent.scope {
                StageAgentScope::Project(proj) => proj.as_str() == project,
                StageAgentScope::General => self.is_on_void(),
            };
            let is_open_tab = matches_project
                && (self.open_agent_tabs.contains(&OpenAgentTab::Agent(agent.id))
                    || self.active_agent.agent_id() == Some(agent.id));
            let is_active_roster = agent.roster == StageAgentRoster::Active && matches_project;
            if !(is_active_roster || is_open_tab) {
                continue;
            }
            let branch_label = if agent.branch.is_empty() {
                Str::from_static("isolated branch")
            } else {
                agent.branch.clone()
            };
            tabs.push(AgentTabItem {
                key: agent.id,
                agent_id: agent.id,
                is_draft: false,
                is_main: false,
                active: self.active_agent.agent_id() == Some(agent.id),
                can_close: true,
                is_archived: agent.roster == StageAgentRoster::Archived,
                show_more_btn: self.active_agent.agent_id() == Some(agent.id),
                can_manage_live: true,
                title: agent.title.clone(),
                branch_label,
                dot_colour: self.agent_phase_colour(agent.phase),
            });
        }
        let project_drafts: Vec<&DraftAgentTab> =
            self.draft_agent_tabs.iter().filter(|draft| draft.project.as_str() == project).collect();
        let is_sole_project_draft = tabs.is_empty() && project_drafts.len() == 1;
        for draft in project_drafts {
            let title = if is_sole_project_draft {
                Str::from_owned(self.active_stage_title())
            } else {
                Str::from_static("New chat")
            };
            tabs.push(AgentTabItem {
                key: DRAFT_TAB_TAG | draft.id,
                agent_id: 0,
                is_draft: true,
                is_main: false,
                active: self.active_agent.draft_id() == Some(draft.id),
                can_close: !is_sole_project_draft,
                is_archived: false,
                show_more_btn: self.active_agent.draft_id() == Some(draft.id),
                can_manage_live: false,
                title,
                branch_label: Str::from_static("draft · isolated branch"),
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
            .filter(|agent| match &agent.scope {
                StageAgentScope::Project(proj) => proj.as_str() == project,
                StageAgentScope::General => true,
            })
            .filter(|agent| {
                needle.is_empty()
                    || agent.title.as_str().to_ascii_lowercase().contains(&needle)
                    || agent.branch.as_str().to_ascii_lowercase().contains(&needle)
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
                    id: agent.id,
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

    /// Whether the currently viewed chat tab should show the quiet read-only footer instead of the live composer.
    #[must_use]
    pub fn is_active_agent_readonly(&self) -> bool {
        if let Some(agent) = self.active_agent_summary() {
            if agent.roster == StageAgentRoster::Archived || agent.phase == StageAgentPhase::Faulted {
                return true;
            }
        }
        false
    }

    /// Quiet status copy inside the read-only footer for archived or provider-disconnected chats.
    #[must_use]
    pub fn readonly_footer_label(&self) -> &'static str {
        if let Some(agent) = self.active_agent_summary() {
            if agent.roster == StageAgentRoster::Archived {
                return "Archived · Read-only transcript";
            }
            if agent.phase == StageAgentPhase::Faulted {
                return "Unavailable on provider · Read-only transcript";
            }
        }
        "Read-only transcript"
    }

    /// Action button label inside the quiet read-only footer.
    #[must_use]
    pub fn readonly_footer_action_label(&self) -> &'static str {
        if self.active_agent_summary().is_some_and(|agent| agent.roster == StageAgentRoster::Archived) {
            "Restore"
        } else {
            "New chat"
        }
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
        if !self.open_agent_tabs.contains(&OpenAgentTab::Agent(key)) {
            self.open_agent_tabs.push(OpenAgentTab::Agent(key));
        }
        self.switch_active_agent(ActiveAgent::Agent(key), turn)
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
        self.open_agent_tabs.retain(|tab| *tab != OpenAgentTab::Agent(key));
        let action = StageAgentAction::Hibernate { agent_id: key };
        self.send_stage_command(&StageBusCommand::Agent(action), turn)?;
        let roster_action = StageAgentAction::SetRoster { agent_id: key, roster: StageAgentRoster::Recent };
        self.send_stage_command(&StageBusCommand::Agent(roster_action), turn)?;
        if self.active_agent.agent_id() == Some(key) {
            self.switch_active_agent(ActiveAgent::Main, turn)?;
        }
        Ok(())
    }

    /// Opens a past/hibernated/archived agent from the `⏱` History popover inline as a chat tab (never hijacks Stage).
    pub fn open_history_agent_inline(&mut self, agent_id: u64, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.close_popovers();
        self.drawer_tab = DrawerTab::Chat;
        if !self.open_agent_tabs.contains(&OpenAgentTab::Agent(agent_id)) {
            self.open_agent_tabs.push(OpenAgentTab::Agent(agent_id));
        }
        self.switch_active_agent(ActiveAgent::Agent(agent_id), turn)
    }

    /// Triggers inline rename for any live agent tab from its `⋯` or right-click context menu.
    pub fn start_rename_agent_by_key(&mut self, key: u64, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if key == 0 || (key & DRAFT_TAB_TAG) != 0 {
            return Ok(());
        }
        self.select_agent_tab_by_key(key, turn)?;
        let title = self
            .stage_hub
            .agents
            .iter()
            .find(|agent| agent.id == key)
            .map_or_else(Str::empty, |agent| agent.title.clone());
        self.agent_rename = InlineAgentRename::Editing { agent_id: key, draft: title };
        Ok(())
    }

    /// Sends a manual context compaction command for the specified live agent tab.
    pub fn compact_agent_by_key(&mut self, key: u64, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if key == 0 || (key & DRAFT_TAB_TAG) != 0 {
            return Ok(());
        }
        let action = StageAgentAction::Compact { agent_id: key };
        self.send_stage_command(&StageBusCommand::Agent(action), turn)
    }

    /// Archives or restores the specified live agent tab.
    pub fn toggle_archive_agent_by_key(&mut self, key: u64, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if key == 0 || (key & DRAFT_TAB_TAG) != 0 {
            return Ok(());
        }
        let currently_archived = self
            .stage_hub
            .agents
            .iter()
            .find(|agent| agent.id == key)
            .is_some_and(|agent| agent.roster == StageAgentRoster::Archived);
        let roster = if currently_archived {
            StageAgentRoster::Active
        } else {
            StageAgentRoster::Archived
        };
        let action = StageAgentAction::SetRoster { agent_id: key, roster };
        self.send_stage_command(&StageBusCommand::Agent(action), turn)?;
        if !currently_archived {
            self.open_agent_tabs.retain(|tab| *tab != OpenAgentTab::Agent(key));
            if self.active_agent.agent_id() == Some(key) {
                self.switch_active_agent(ActiveAgent::Main, turn)?;
            }
        }
        Ok(())
    }

    /// Whether the Pin (`📌`) and Pop (`⤢`) controls are enabled (shown for non-Main agents).
    #[must_use]
    pub fn show_active_agent_controls(&self) -> bool {
        !self.active_agent.is_main()
    }

    /// Whether the active non-Main agent is currently pinned.
    #[must_use]
    pub fn active_agent_pinned(&self) -> bool {
        self.active_agent_summary().is_some_and(|agent| agent.pinned)
    }

    /// Whether the inline rename editor is visible beneath the agent bar.
    #[must_use]
    pub const fn is_renaming_agent(&self) -> bool {
        self.agent_rename.is_editing()
    }

    /// Current text inside the inline agent rename editor.
    #[must_use]
    pub fn agent_rename_draft(&self) -> String {
        String::from(self.agent_rename.draft())
    }

    /// Label for the `Move to Project / General` menu item inside the `⋯` overflow menu.
    #[must_use]
    pub fn agent_rescope_menu_label(&self) -> Str {
        let Some(agent) = self.active_agent_summary() else {
            return Str::from_static("New Main Thread");
        };
        match &agent.scope {
            StageAgentScope::General => text!("Move to {}", self.active_stage_id()),
            StageAgentScope::Project(_) => Str::from_static("Move to General"),
        }
    }

    /// Whether the degraded connection banner is visible in the right chat dock.
    #[must_use]
    pub const fn show_agent_notice_banner(&self) -> bool {
        self.agent_notice.is_visible()
    }

    /// Whether the degraded connection banner uses the severe warning tint.
    #[must_use]
    pub const fn agent_notice_severe(&self) -> bool {
        self.agent_notice.is_severe()
    }

    /// Human-readable status text shown inside the degraded connection banner.
    #[must_use]
    pub fn agent_notice_text(&self) -> Str {
        match &self.agent_notice {
            AgentConnectionNotice::Healthy => Str::empty(),
            AgentConnectionNotice::Hibernated => Str::from_static("Hibernated · Next message wakes session"),
            AgentConnectionNotice::Detached { reason } => {
                if reason.is_empty() {
                    Str::from_static("Session detached · Transcript preserved")
                } else {
                    text!("Detached: {reason}")
                }
            }
            AgentConnectionNotice::ProviderUnavailable { detail } => {
                if detail.is_empty() {
                    Str::from_static("Provider unavailable · Transcript preserved")
                } else {
                    text!("Provider unavailable: {detail}")
                }
            }
            AgentConnectionNotice::AuthRequired { detail } => {
                if detail.is_empty() {
                    Str::from_static("Sign-in required · Transcript preserved")
                } else {
                    text!("Sign-in required: {detail}")
                }
            }
        }
    }

    /// Label for the recovery action button in the degraded connection banner.
    #[must_use]
    pub fn agent_notice_action_label(&self) -> &'static str {
        if self.agent_notice.is_detached() {
            "Continue from Journal"
        } else {
            "Retry"
        }
    }

    /// Whether the degraded connection banner should show a recovery action button.
    #[must_use]
    pub const fn show_agent_notice_action(&self) -> bool {
        self.agent_notice.is_severe()
    }

    /// Items listed in the right chat `[● Main ▾]` agent switcher dropdown (non-Main Active + Recent agents).
    #[must_use]
    pub fn agent_switcher_items(&self) -> Vec<AgentSwitcherItem> {
        self.stage_hub
            .agents
            .iter()
            .filter(|agent| {
                agent.role != StageAgentRole::Main
                    && matches!(agent.roster, StageAgentRoster::Active | StageAgentRoster::Recent)
            })
            .map(|agent| {
                let meta = match (&agent.scope, agent.open_patch_count) {
                    (StageAgentScope::Project(proj), count) if count > 0 => text!("{proj} · {count} patch"),
                    (StageAgentScope::Project(proj), _) => proj.clone(),
                    (StageAgentScope::General, count) if count > 0 => text!("{count} patch"),
                    (StageAgentScope::General, _) => {
                        if agent.roster == StageAgentRoster::Recent {
                            Str::from_static("recent")
                        } else {
                            Str::empty()
                        }
                    }
                };
                AgentSwitcherItem {
                    id: agent.id,
                    title: agent.title.clone(),
                    has_meta: !meta.is_empty(),
                    meta,
                    dot_colour: self.agent_phase_colour(agent.phase),
                    active: self.active_agent.is_agent(agent.id),
                    pinned: agent.pinned,
                }
            })
            .collect()
    }

    /// Active agents scoped to a specific project `stage_id` for the left sidebar project tree.
    #[must_use]
    pub fn project_sidebar_agents(&self, stage_id: &str) -> Vec<SidebarAgentItem> {
        self.stage_hub
            .agents
            .iter()
            .filter(|agent| {
                agent.role != StageAgentRole::Main
                    && agent.roster == StageAgentRoster::Active
                    && matches!(&agent.scope, StageAgentScope::Project(p) if p.as_str() == stage_id)
            })
            .map(|agent| self.sidebar_agent_item(agent))
            .collect()
    }

    /// General-scope active agents listed in the left sidebar `AGENTS` section.
    #[must_use]
    pub fn general_sidebar_agents(&self) -> Vec<SidebarAgentItem> {
        self.stage_hub
            .agents
            .iter()
            .filter(|agent| {
                agent.role != StageAgentRole::Main
                    && agent.roster == StageAgentRoster::Active
                    && agent.scope == StageAgentScope::General
            })
            .map(|agent| self.sidebar_agent_item(agent))
            .collect()
    }

    /// Recent + Archived agents listed under the left sidebar `History` footer toggle.
    #[must_use]
    pub fn history_sidebar_agents(&self) -> Vec<SidebarAgentItem> {
        self.stage_hub
            .agents
            .iter()
            .filter(|agent| {
                agent.role != StageAgentRole::Main
                    && matches!(agent.roster, StageAgentRoster::Recent | StageAgentRoster::Archived)
            })
            .map(|agent| self.sidebar_agent_item(agent))
            .collect()
    }

    #[must_use]
    pub fn has_history_agents(&self) -> bool {
        !self.history_sidebar_agents().is_empty()
    }

    #[must_use]
    pub fn agent_history_toggle_label(&self) -> String {
        format!("Agent History ({})", self.history_sidebar_agents().len())
    }

    fn sidebar_agent_item(&self, agent: &StageAgentSummary) -> SidebarAgentItem {
        let meta = if agent.open_patch_count > 0 {
            text!("P{}", agent.open_patch_count)
        } else if agent.roster == StageAgentRoster::Archived {
            Str::from_static("arch")
        } else if agent.roster == StageAgentRoster::Recent {
            Str::from_static("recent")
        } else {
            Str::empty()
        };
        SidebarAgentItem {
            id: agent.id,
            title: agent.title.clone(),
            has_meta: !meta.is_empty(),
            meta,
            dot_colour: self.agent_phase_colour(agent.phase),
            active: self.active_agent.is_agent(agent.id),
            archived: agent.roster == StageAgentRoster::Archived,
        }
    }

    /// Compact clickable background agent cards shown inside Main's chat dock when agents are active.
    #[must_use]
    pub fn main_active_agent_cards(&self) -> Vec<ActiveAgentCardItem> {
        if !self.active_agent.is_main() || self.is_on_void() {
            return Vec::new();
        }
        self.stage_hub
            .agents
            .iter()
            .filter(|agent| {
                agent.role != StageAgentRole::Main
                    && (agent.phase == StageAgentPhase::Running
                        || (agent.roster == StageAgentRoster::Active && agent.open_patch_count > 0))
            })
            .take(4)
            .map(|agent| {
                let meta = agent
                    .recent_steps
                    .last()
                    .filter(|s| !s.is_empty())
                    .cloned()
                    .unwrap_or_else(|| agent.detail.clone());
                ActiveAgentCardItem {
                    id: agent.id,
                    title: agent.title.clone(),
                    meta,
                    dot_colour: self.agent_phase_colour(agent.phase),
                }
            })
            .collect()
    }

    #[must_use]
    pub fn show_main_active_agent_cards(&self) -> bool {
        !self.main_active_agent_cards().is_empty()
    }

    /// Whether the full-stage `StageLens::Agent` tab is present in the Stage Lens Strip.
    #[must_use]
    pub const fn has_open_agent_stage_tab(&self) -> bool {
        self.open_agent_stage.is_open()
    }

    /// Whether `StageLens::Agent` is currently selected.
    #[must_use]
    pub fn is_agent_lens_active(&self) -> bool {
        matches!(self.active_lens, StageLens::Agent { .. }) && self.open_agent_stage.is_open()
    }

    /// Whether the full-stage Agent overlay covers the stage well.
    #[must_use]
    pub fn show_agent_stage_surface(&self) -> bool {
        self.is_agent_lens_active()
    }

    /// Tab label in the Stage Lens Strip for the popped-out `StageLens::Agent`.
    #[must_use]
    pub fn agent_stage_tab_label(&self) -> Str {
        self.stage_agent_summary().map_or_else(
            || Str::from_static("Agent"),
            |agent| {
                if agent.title.as_str().starts_with("Agent") {
                    agent.title.clone()
                } else {
                    text!("Agent: {}", agent.title)
                }
            },
        )
    }

    /// Title shown in the full-stage `StageLens::Agent` header.
    #[must_use]
    pub fn stage_agent_title(&self) -> Str {
        self.stage_agent_summary().map_or_else(|| Str::from_static("Agent"), |agent| agent.title.clone())
    }

    /// Metadata subtitle (`branch · profile · phase`) shown in the full-stage `StageLens::Agent` header.
    #[must_use]
    pub fn stage_agent_meta(&self) -> Str {
        self.stage_agent_summary().map_or_else(Str::empty, |agent| {
            let phase = match agent.phase {
                StageAgentPhase::Idle => "Idle",
                StageAgentPhase::Running => "Running",
                StageAgentPhase::Stopped => "Stopped",
                StageAgentPhase::Faulted => "Faulted",
            };
            let model_label = if agent.model.is_empty() {
                agent.profile.as_str()
            } else {
                agent.model.as_str()
            };
            let thought = match agent.thought_level {
                StageThoughtLevel::ProviderDefault => "default",
                StageThoughtLevel::Low => "low",
                StageThoughtLevel::Medium => "med",
                StageThoughtLevel::High => "high",
            };
            text!("{} · gen {} · {model_label} ({thought}) · {phase}", agent.branch, agent.generation)
        })
    }

    /// Append-only timeline items rendered inside `StageLens::Agent`.
    #[must_use]
    pub fn stage_agent_timeline_items(&self) -> Vec<AgentStageTimelineItem> {
        self.stage_agent_timeline.clone()
    }

    /// Switches the right chat dock to `target`, unsubscribing the prior ACP stream and loading the target's
    /// durable transcript + live stream.
    pub fn switch_active_agent(&mut self, target: ActiveAgent, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.agent_rename.cancel();
        if self.active_agent == target {
            return Ok(());
        }

        self.stash_current_thread();
        self.stash_current_capabilities();
        self.unsubscribe_followed_agent_stream(turn)?;
        self.active_agent = target;
        let project = Str::copy_str(self.active_stage_id());
        self.remember_project_agent(project.as_str(), target);
        self.agent_notice = AgentConnectionNotice::Healthy;
        self.selected_profile = Str::empty();
        self.selected_model = super::desk_state::SessionModelChoice::ProviderDefault;
        self.session_capabilities = self.take_cached_capabilities(target);
        self.pending_agent_config = super::desk_state::PendingAgentConfig::None;
        self.thread = self.take_cached_thread(target);
        if !self.thread.is_empty() {
            self.chat_open = true;
        }
        self.state.settle();

        match target {
            ActiveAgent::Main => {
                self.followed_agent_session = FollowedAgentSession::None;
                self.resubscribe_main_session(turn)?;
            }
            ActiveAgent::Agent(agent_id) => {
                if let Some(summary) = self.stage_hub.agents.iter().find(|agent| agent.id == agent_id).cloned() {
                    if let Ok(session) = SessionId::parse(summary.session.as_str()) {
                        self.subscribe_agent_stream(session, turn)?;
                    }
                    if summary.phase == StageAgentPhase::Running {
                        self.state.begin_waiting(Str::empty());
                        turn.subscribe::<Tick>();
                    }
                }
                self.query_agent_detail(agent_id, false, turn)?;
            }
            ActiveAgent::Draft(draft_id) => {
                if let Some(draft) = self.draft_agent_tabs.iter().find(|tab| tab.id == draft_id).cloned() {
                    self.selected_profile = draft.profile;
                    self.selected_model = draft.model;
                    self.effort = draft.effort;
                }
                self.focus_line();
            }
        }
        self.settle_focus();
        Ok(())
    }

    /// Pops `agent_id` out into the full-stage `StageLens::Agent` canvas and snaps the right chat dock back to Main.
    pub fn pop_agent_to_stage(&mut self, agent_id: u64, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.open_agent_stage = OpenAgentStage::Agent(agent_id);
        self.stage_agent_timeline.clear();
        self.set_active_lens(StageLens::Agent { agent_id }, turn)?;
        if self.active_agent.is_agent(agent_id) {
            self.switch_active_agent(ActiveAgent::Main, turn)?;
        }
        self.query_agent_detail(agent_id, true, turn)?;
        self.sync_stage_rect(turn)
    }

    /// Closes the full-stage `StageLens::Agent` tab and returns to the active project stage lens.
    pub fn close_agent_stage(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.open_agent_stage.close();
        self.stage_agent_timeline.clear();
        if matches!(self.active_lens, StageLens::Agent { .. }) {
            self.set_active_lens(StageLens::Game, turn)?;
        }
        self.sync_stage_rect(turn)
    }

    /// Queries `AgentView::ById` for `agent_id` (either for the right dock or full-stage `StageLens::Agent`).
    pub fn query_agent_detail(&self, agent_id: u64, for_stage: bool, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if self.is_sandbox() {
            return Ok(());
        }
        let query = AgentQuery::ById { agent_id: AgentId(agent_id), max_timeline: MAX_AGENT_TIMELINE_ITEMS };
        if let Ok(encoded) = to_bytes(&query) {
            if let Ok(handle) = turn.put(encoded) {
                turn.to(path::<Reactors>(())).ask(
                    &QueryView { view: AgentView::NAME, query: handle },
                    &DeskQuery::AgentDetail { agent_id, for_stage },
                )?;
            }
        }
        Ok(())
    }

    /// Applies an [`AgentDetail`] answer from `AgentView` into either the right chat dock or `StageLens::Agent`.
    pub fn apply_agent_detail(
        &mut self,
        agent_id: u64,
        for_stage: bool,
        detail: &AgentDetail,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        if for_stage {
            if self.open_agent_stage.agent_id() == Some(agent_id) {
                self.stage_agent_timeline = build_stage_timeline_items(detail);
            }
            return Ok(());
        }
        if !self.active_agent.is_agent(agent_id) {
            return Ok(());
        }
        if !self.is_sandbox() && !self.followed_agent_session.matches(&detail.summary.session) {
            self.subscribe_agent_stream(detail.summary.session.clone(), turn)?;
        }
        let now_secs = turn.wall_time().secs();
        let is_running = detail.summary.phase == aethereal_bloomery_views::AgentPhase::Running;
        let timeline_turns = detail
            .timeline
            .iter()
            .filter(|item| {
                matches!(
                    item,
                    AgentTimelineItem::UserTurn { .. }
                        | AgentTimelineItem::AssistantTurn { .. }
                        | AgentTimelineItem::StatusNote { .. }
                )
            })
            .count();
        let cached_turns =
            self.thread.messages().iter().filter(|msg| !matches!(msg.role, super::ChatRole::Tools(_))).count();
        if !detail.timeline.is_empty() && (self.thread.is_empty() || (!is_running && timeline_turns > cached_turns)) {
            self.thread = Thread::default();
            restore_thread_from_timeline(&mut self.thread, &detail.timeline, is_running, now_secs, self.now_nanos);
        }
        if !self.thread.is_empty() {
            self.chat_open = true;
        }
        if is_running {
            if !self.state.waits() {
                self.state.begin_waiting(Str::empty());
            }
            turn.subscribe::<Tick>();
        } else {
            self.state.settle();
        }
        if let Ok(encoded) = to_bytes(&SessionQuery::BySession(detail.summary.session.clone())) {
            if let Ok(handle) = turn.put(encoded) {
                turn.to(path::<Reactors>(())).ask(
                    &QueryView { view: SessionView::NAME, query: handle },
                    &DeskQuery::Session { session: detail.summary.session.clone() },
                )?;
            }
        }
        Ok(())
    }

    fn subscribe_agent_stream(&mut self, session: SessionId, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if self.is_sandbox() {
            return Ok(());
        }
        if self.followed_agent_session.matches(&session) {
            return Ok(());
        }
        self.unsubscribe_followed_agent_stream(turn)?;
        let listener = turn.me().protocol::<AcpStreamEvents>();
        turn.to(path::<AcpSessions>(())).send(&SubscribeStream { session: session.clone(), listener })?;
        self.followed_agent_session = FollowedAgentSession::Session(session);
        Ok(())
    }

    fn unsubscribe_followed_agent_stream(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if self.is_sandbox() {
            self.followed_agent_session = FollowedAgentSession::None;
            return Ok(());
        }
        if let Some(prev) = self.followed_agent_session.take() {
            let listener = turn.me().protocol::<AcpStreamEvents>();
            turn.to(path::<AcpSessions>(())).send(&UnsubscribeStream { session: prev, listener })?;
        }
        Ok(())
    }

    /// Opens a fresh local Draft agent tab scoped to the active project, pre-filled with the sticky last-used
    /// `(provider, model, effort)`, immediately activates it, and focuses the composer without spawning an ACP session
    /// until the first message is sent.
    pub fn create_new_agent(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.close_popovers();
        self.stash_current_thread();
        self.stash_current_capabilities();
        self.unsubscribe_followed_agent_stream(turn)?;
        let draft_id = self.next_draft_agent_id;
        self.next_draft_agent_id = self.next_draft_agent_id.saturating_add(1);
        let project = Str::copy_str(self.active_stage_id());
        let profile = if self.last_used_agent_config.profile.is_empty() {
            let effective = self.effective_profile_name();
            if effective.is_empty() {
                Str::from_static("agy")
            } else {
                effective
            }
        } else {
            self.last_used_agent_config.profile.clone()
        };
        let model = self.last_used_agent_config.model.clone();
        let effort = self.last_used_agent_config.effort;
        self.draft_agent_tabs.push(DraftAgentTab {
            id: draft_id,
            project,
            profile: profile.clone(),
            model: model.clone(),
            effort,
        });
        let project_key = Str::copy_str(self.active_stage_id());
        self.open_agent_tabs.push(OpenAgentTab::Draft(draft_id));
        self.active_agent = ActiveAgent::Draft(draft_id);
        self.remember_project_agent(project_key.as_str(), ActiveAgent::Draft(draft_id));
        self.selected_profile = profile;
        self.selected_model = model;
        self.effort = effort;
        self.agent_notice = AgentConnectionNotice::Healthy;
        self.agent_rename.cancel();
        self.thread = Thread::default();
        self.state.settle();
        self.chat_open = true;
        self.focus_line();
        Ok(())
    }

    /// Initializes the currently active `Draft` agent tab on first send, dispatching `StageAgentAction::Create` with
    /// `initial_prompt`, saving sticky last-used config, and recording a bind so the tab promotes in place.
    pub fn initialize_draft_on_first_send(
        &mut self,
        draft_id: u64,
        prompt: &Str,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(draft) = self.draft_agent_tabs.iter().find(|tab| tab.id == draft_id).cloned() else {
            return Ok(());
        };
        let profile = if draft.profile.is_empty() {
            Str::from_static("agy")
        } else {
            draft.profile.clone()
        };
        self.last_used_agent_config.profile = profile.clone();
        self.last_used_agent_config.model = draft.model.clone();
        self.last_used_agent_config.effort = draft.effort;
        let title = auto_title_from_prompt(prompt.as_str());
        let known_max_agent_id = self.stage_hub.agents.iter().map(|agent| agent.id).max().unwrap_or(0);
        self.pending_draft_bind = PendingDraftBind::Awaiting {
            draft_id,
            project: draft.project.clone(),
            title: title.clone(),
            known_max_agent_id,
        };
        let thought_level = match draft.effort {
            EffortLevel::Low => StageThoughtLevel::Low,
            EffortLevel::Med => StageThoughtLevel::Medium,
            EffortLevel::High => StageThoughtLevel::High,
        };
        let outbound_prompt = self.outbound_request_text(prompt);
        let action = StageAgentAction::Create {
            title,
            scope: StageAgentScope::Project(draft.project),
            profile,
            model: draft.model.to_wire(),
            thought_level,
            initial_prompt: Some(outbound_prompt),
        };
        self.send_stage_command(&StageBusCommand::Agent(action), turn)?;
        self.reconcile_pending_draft_bind(turn)?;
        Ok(())
    }

    /// Promotes a pending `Draft` tab to `ActiveAgent::Agent(new_id)` as soon as its created `StageAgentSummary` lands
    /// in `stage_hub.agents`.
    pub fn reconcile_pending_draft_bind(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let pending = self.pending_draft_bind.clone();
        let PendingDraftBind::Awaiting { draft_id, project, title, known_max_agent_id } = pending else {
            return Ok(());
        };
        let matched = self
            .stage_hub
            .agents
            .iter()
            .filter(|agent| agent.id > known_max_agent_id)
            .find(|agent| {
                agent.title == title || matches!(&agent.scope, StageAgentScope::Project(proj) if *proj == project)
            })
            .map(|agent| (agent.id, agent.session.clone()));
        let Some((agent_id, session_str)) = matched else {
            return Ok(());
        };
        self.pending_draft_bind = PendingDraftBind::None;
        self.draft_agent_tabs.retain(|tab| tab.id != draft_id);
        for slot in &mut self.open_agent_tabs {
            if *slot == OpenAgentTab::Draft(draft_id) {
                *slot = OpenAgentTab::Agent(agent_id);
            }
        }
        if !self.open_agent_tabs.contains(&OpenAgentTab::Agent(agent_id)) {
            self.open_agent_tabs.push(OpenAgentTab::Agent(agent_id));
        }
        for (_, cached_agent) in &mut self.project_active_agent {
            if *cached_agent == ActiveAgent::Draft(draft_id) {
                *cached_agent = ActiveAgent::Agent(agent_id);
            }
        }
        for (cached_key, _) in &mut self.drawer_cache.chat_threads {
            if *cached_key == ActiveAgent::Draft(draft_id) {
                *cached_key = ActiveAgent::Agent(agent_id);
            }
        }
        for (cached_key, _) in &mut self.drawer_cache.agent_queued_messages {
            if *cached_key == ActiveAgent::Draft(draft_id) {
                *cached_key = ActiveAgent::Agent(agent_id);
            }
        }
        if self.active_agent == ActiveAgent::Draft(draft_id) {
            self.active_agent = ActiveAgent::Agent(agent_id);
            if let Ok(session_id) = SessionId::parse(session_str.as_str()) {
                self.subscribe_agent_stream(session_id, turn)?;
            }
        }
        Ok(())
    }

    /// Closes an open agent tab: unsent `Draft` tabs are discarded cleanly; live `Agent` tabs hibernate and leave the
    /// open tab bar while remaining reopenable from project history.
    pub fn close_agent_tab(&mut self, tab: OpenAgentTab, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.open_agent_tabs.retain(|open| *open != tab);
        match tab {
            OpenAgentTab::Draft(draft_id) => {
                self.draft_agent_tabs.retain(|draft| draft.id != draft_id);
                if self.active_agent == ActiveAgent::Draft(draft_id) {
                    self.switch_to_stage_fallback_agent(turn)?;
                }
            }
            OpenAgentTab::Agent(agent_id) => {
                if let Some(summary) = self.stage_hub.agents.iter().find(|agent| agent.id == agent_id) {
                    if summary.roster != StageAgentRoster::Archived {
                        let action = StageAgentAction::Hibernate { agent_id };
                        self.send_stage_command(&StageBusCommand::Agent(action), turn)?;
                    }
                }
                if self.active_agent == ActiveAgent::Agent(agent_id) {
                    if let Some(&fallback) = self.open_agent_tabs.last() {
                        self.activate_open_tab(fallback, turn)?;
                    } else {
                        self.create_new_agent(turn)?;
                    }
                }
            }
        }
        Ok(())
    }

    /// Activates one [`OpenAgentTab`] (either a local Draft tab or an initialized peer agent).
    pub fn activate_open_tab(&mut self, tab: OpenAgentTab, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        match tab {
            OpenAgentTab::Draft(draft_id) => {
                let Some(draft) = self.draft_agent_tabs.iter().find(|item| item.id == draft_id).cloned() else {
                    return Ok(());
                };
                self.unsubscribe_followed_agent_stream(turn)?;
                self.active_agent = ActiveAgent::Draft(draft_id);
                self.selected_profile = draft.profile;
                self.selected_model = draft.model;
                self.effort = draft.effort;
                self.agent_notice = AgentConnectionNotice::Healthy;
                self.thread = Thread::default();
                self.state.settle();
                self.focus_line();
                Ok(())
            }
            OpenAgentTab::Agent(agent_id) => self.switch_active_agent(ActiveAgent::Agent(agent_id), turn),
        }
    }

    /// Toggles pin stickiness on the currently active non-Main agent.
    pub fn toggle_active_agent_pin(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Some(agent_id) = self.active_agent.agent_id() else {
            return Ok(());
        };
        let pinned = !self.active_agent_pinned();
        self.send_stage_command(&StageBusCommand::Agent(StageAgentAction::SetPinned { agent_id, pinned }), turn)
    }

    /// Opens inline rename for the currently active non-Main agent.
    pub fn begin_rename_active_agent(&mut self) {
        let Some(agent) = self.active_agent_summary() else {
            return;
        };
        self.agent_rename = InlineAgentRename::Editing { agent_id: agent.id, draft: agent.title.clone() };
        self.ui.focus(&crate::DeskNode::chat(ChatPaneNode::AgentRenameInput).path());
    }

    /// Commits the inline agent rename draft to `StageBus`.
    pub fn commit_rename_agent(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let InlineAgentRename::Editing { agent_id, draft } = &self.agent_rename else {
            return Ok(());
        };
        let trimmed = draft.as_str().trim();
        let action = (!trimmed.is_empty())
            .then(|| StageAgentAction::Rename { agent_id: *agent_id, title: Str::copy_str(trimmed) });
        self.agent_rename.cancel();
        if let Some(rename) = action {
            self.send_stage_command(&StageBusCommand::Agent(rename), turn)?;
        }
        Ok(())
    }

    /// Toggles the active non-Main agent between `General` and the active project stage.
    pub fn toggle_active_agent_scope(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Some(agent) = self.active_agent_summary() else {
            return Ok(());
        };
        let next_scope = match &agent.scope {
            StageAgentScope::General => StageAgentScope::Project(Str::copy_str(self.active_stage_id())),
            StageAgentScope::Project(_) => StageAgentScope::General,
        };
        let action = StageAgentAction::Rescope { agent_id: agent.id, scope: next_scope };
        self.send_stage_command(&StageBusCommand::Agent(action), turn)
    }

    /// Archives the active non-Main agent and switches to the active project's fallback chat.
    pub fn archive_active_agent(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Some(agent_id) = self.active_agent.agent_id() else {
            return Ok(());
        };
        self.open_agent_tabs.retain(|tab| *tab != OpenAgentTab::Agent(agent_id));
        if let Some(summary) = self.stage_hub.agents.iter_mut().find(|item| item.id == agent_id) {
            summary.roster = StageAgentRoster::Archived;
        }
        self.send_stage_command(
            &StageBusCommand::Agent(StageAgentAction::SetRoster { agent_id, roster: StageAgentRoster::Archived }),
            turn,
        )?;
        self.switch_to_stage_fallback_agent(turn)
    }

    /// Restores an archived/recent agent back to the Active bar and opens it in the right dock.
    pub fn restore_and_open_agent(&mut self, agent_id: u64, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.send_stage_command(
            &StageBusCommand::Agent(StageAgentAction::SetRoster { agent_id, roster: StageAgentRoster::Active }),
            turn,
        )?;
        self.switch_active_agent(ActiveAgent::Agent(agent_id), turn)
    }

    /// Recovers from a `Detached`, `ProviderUnavailable`, or `AuthRequired` notice on the active agent.
    pub fn recover_active_agent(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let is_detached = self.agent_notice.is_detached();
        self.agent_notice = AgentConnectionNotice::Healthy;
        if let ActiveAgent::Agent(agent_id) = self.active_agent {
            if is_detached {
                let action = StageAgentAction::OpenGeneration {
                    agent_id,
                    reason: Str::from_static("Continued from durable journal"),
                };
                self.send_stage_command(&StageBusCommand::Agent(action), turn)?;
            } else {
                self.query_agent_detail(agent_id, false, turn)?;
            }
        }
        Ok(())
    }

    /// Opens the active agent's open Ready-to-Review patch directly in `StageLens::Review`.
    pub fn open_active_agent_review(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if let Some(patch_id) = self.active_agent_open_patch_id() {
            self.open_patch_review(turn, patch_id)?;
        }
        Ok(())
    }
}

fn build_stage_timeline_items(detail: &AgentDetail) -> Vec<AgentStageTimelineItem> {
    detail
        .timeline
        .iter()
        .enumerate()
        .map(|(idx, item)| {
            let id = u64::try_from(idx).unwrap_or(0);
            match item {
                AgentTimelineItem::UserTurn { generation, content, .. } => AgentStageTimelineItem {
                    id,
                    kind_label: text!("USER · gen {generation}"),
                    body: content.clone(),
                    is_divider: false,
                    is_error: false,
                },
                AgentTimelineItem::ToolStep { tool_name, summary, is_error, .. } => AgentStageTimelineItem {
                    id,
                    kind_label: text!(
                        "TOOL · {} {}",
                        tool_name.as_str(),
                        if *is_error {
                            "✗"
                        } else {
                            "✓"
                        }
                    ),
                    body: if summary.is_empty() {
                        Str::from_static("Settled")
                    } else {
                        summary.clone()
                    },
                    is_divider: false,
                    is_error: *is_error,
                },
                AgentTimelineItem::AssistantTurn { generation, text: reply, .. } => AgentStageTimelineItem {
                    id,
                    kind_label: text!("ASSISTANT · gen {generation}"),
                    body: reply.clone(),
                    is_divider: false,
                    is_error: false,
                },
                AgentTimelineItem::CompactionDivider { through_seq, summary, .. } => AgentStageTimelineItem {
                    id,
                    kind_label: text!("COMPACTED THROUGH #{}", through_seq.value()),
                    body: summary.clone(),
                    is_divider: true,
                    is_error: false,
                },
                AgentTimelineItem::GenerationHandoff { from_generation, to_generation, reason, .. } => {
                    AgentStageTimelineItem {
                        id,
                        kind_label: text!("HANDOFF · gen {from_generation} → gen {to_generation}"),
                        body: reason.clone(),
                        is_divider: true,
                        is_error: false,
                    }
                }
                AgentTimelineItem::StatusNote { detail: note, .. } => AgentStageTimelineItem {
                    id,
                    kind_label: Str::from_static("STATUS"),
                    body: note.clone(),
                    is_divider: true,
                    is_error: true,
                },
            }
        })
        .collect()
}

fn restore_thread_from_timeline(
    thread: &mut Thread,
    timeline: &[AgentTimelineItem],
    is_running: bool,
    now_secs: u64,
    now_nanos: u64,
) {
    *thread = Thread::default();
    let moment = Moment { wall_seconds: now_secs, nanos: now_nanos };
    let mut has_open_tools = false;
    for item in timeline {
        match item {
            AgentTimelineItem::UserTurn { content, attachment_count, .. } => {
                if has_open_tools {
                    thread.end_turn(Str::empty(), moment);
                    has_open_tools = false;
                }
                let badge = if *attachment_count > 0 {
                    text!("{attachment_count} attachment(s)")
                } else {
                    Str::empty()
                };
                let _ = thread.asked(content.clone(), badge, now_secs);
            }
            AgentTimelineItem::ToolStep { tool_use_id, tool_name, input, is_error, .. } => {
                let status = if *is_error {
                    ToolStatus::Failed
                } else {
                    ToolStatus::Done
                };
                let parsed_input = match input {
                    aethereal_bloomery_llm::ToolCallInput::Recorded(json) => Some(json.clone()),
                    aethereal_bloomery_llm::ToolCallInput::Truncated { preview, .. } => {
                        aethereal_data::Json::parse(preview.as_str(), &mut aethereal_data::Budget::new(1 << 16)).ok()
                    }
                    aethereal_bloomery_llm::ToolCallInput::Omitted => None,
                };
                let reported =
                    Reported { name: Some(Str::copy_str(tool_name.as_str())), title: None, input: parsed_input };
                thread.tool_began(tool_use_id.clone(), &reported, status, moment);
                has_open_tools = true;
            }
            AgentTimelineItem::AssistantTurn { text: reply, .. } => {
                thread.end_turn(reply.clone(), moment);
                has_open_tools = false;
            }
            AgentTimelineItem::CompactionDivider { through_seq, summary, .. } => {
                if has_open_tools {
                    thread.end_turn(Str::empty(), moment);
                    has_open_tools = false;
                }
                thread.notice(text!("*Compacted through #{}:* {summary}", through_seq.value()), now_secs);
            }
            AgentTimelineItem::GenerationHandoff { from_generation, to_generation, reason, .. } => {
                if has_open_tools {
                    thread.end_turn(Str::empty(), moment);
                    has_open_tools = false;
                }
                thread.notice(
                    text!("*Session handoff (gen {from_generation} → gen {to_generation}):* {reason}"),
                    now_secs,
                );
            }
            AgentTimelineItem::StatusNote { detail, .. } => {
                if has_open_tools {
                    thread.end_turn(Str::empty(), moment);
                    has_open_tools = false;
                }
                thread.notice(detail.clone(), now_secs);
            }
        }
    }
    if !is_running && has_open_tools {
        thread.end_turn(Str::empty(), moment);
    }
}

/// Derives a concise initial tab title from a Draft agent's first prompt.
fn auto_title_from_prompt(prompt: &str) -> Str {
    let trimmed = prompt.trim();
    if trimmed.is_empty() {
        return Str::from_static("New chat");
    }
    let first_line = trimmed.lines().next().unwrap_or(trimmed).trim();
    let max_chars = 28_usize;
    let mut chars = first_line.chars();
    let taken: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        text!("{}…", taken.trim_end())
    } else {
        Str::from_owned(taken)
    }
}
