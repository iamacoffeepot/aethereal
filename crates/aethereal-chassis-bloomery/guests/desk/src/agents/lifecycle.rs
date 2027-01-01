//! Agent switching, stage pop-out, detail fetching, ACP stream subscriptions, draft creation, and lifecycle actions.

use crate::desk_state::{
    ActiveAgent, AgentConnectionNotice, ComposerDraftKey, DraftAgentTab, FollowedAgentSession, InlineAgentRename,
    OpenAgentStage, OpenAgentTab, PendingAgentConfig, PendingDraftBind, SessionModelChoice,
};
use crate::items::{EffortLevel, StageLens};
use crate::live::DeskQuery;
use crate::{ChatRole, Desk};
use aethereal_actor::{Fault, Tick, Turn, path};
use aethereal_bloomery_acp::{AcpSessions, AcpStreamEvents, SubscribeStream, UnsubscribeStream};
use aethereal_bloomery_desk_ui::thread::Thread;
use aethereal_bloomery_llm::{MediaRef, SessionId, SessionQuery, SessionView};
use aethereal_bloomery_reactor::{QueryView, Reactors, View as _};
use aethereal_bloomery_stage::{
    StageAgentAction, StageAgentPhase, StageAgentRoster, StageAgentScope, StageBus, StageBusCommand, StageColonyAction,
    StageId, StageThoughtLevel,
};
use aethereal_bloomery_views::{AgentDetail, AgentId, AgentQuery, AgentTimelineItem, AgentView, agent_wire_session_id};
use aethereal_data::{Str, to_bytes};

impl Desk {
    /// Switches the right chat dock to `target`, unsubscribing the prior ACP stream and loading the target's
    /// durable transcript + live stream.
    pub fn switch_active_agent(&mut self, target: ActiveAgent, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.agent_rename.cancel();
        self.refresh_wall_clock(turn);
        let project = self.active_stage_id();
        if self.active_agent == target {
            self.switch_composer_draft(ComposerDraftKey { project, agent: target });
            self.sync_chat_clock_timer(turn)?;
            return Ok(());
        }

        let prev_agent = self.active_agent;
        self.stash_current_thread();
        self.stash_current_capabilities();
        self.unsubscribe_followed_agent_stream(turn)?;
        self.active_agent = target;
        self.remember_project_agent(project, target);
        self.switch_composer_draft(ComposerDraftKey { project, agent: target });
        if let ActiveAgent::Draft(prev_draft_id) = prev_agent {
            self.prune_empty_draft_if_abandoned(prev_draft_id);
        }
        self.agent_notice = AgentConnectionNotice::Healthy;
        self.selected_profile = Str::empty();
        self.selected_model = SessionModelChoice::ProviderDefault;
        self.session_capabilities = self.take_cached_capabilities(target);
        self.pending_agent_config = PendingAgentConfig::None;
        self.thread = self.take_cached_thread(target);
        if !self.thread.is_empty() {
            self.chat_open = true;
        }
        self.state.settle();

        match target {
            ActiveAgent::None => {
                self.followed_agent_session = FollowedAgentSession::None;
            }
            ActiveAgent::Main => {
                self.followed_agent_session = FollowedAgentSession::None;
                self.resubscribe_main_session(turn)?;
            }
            ActiveAgent::Agent(agent_id) => {
                if let Some(saved) = self.drawer_cache.colony.saved_agent_config(agent_id).cloned() {
                    if !saved.profile.is_empty() {
                        self.selected_profile = saved.profile;
                    }
                    if saved.model != SessionModelChoice::ProviderDefault {
                        self.selected_model = saved.model;
                    }
                    self.effort = saved.effort;
                }
                if let Some(summary) = self.stage_hub.agents.iter().find(|agent| agent.id == agent_id).cloned() {
                    if self.selected_profile.is_empty() && !summary.profile.is_empty() {
                        self.selected_profile = summary.profile.clone();
                    }
                    if self.selected_model == SessionModelChoice::ProviderDefault && !summary.model.is_empty() {
                        self.selected_model = SessionModelChoice::Explicit(summary.model.clone());
                    }
                    match summary.thought_level {
                        StageThoughtLevel::Low => self.effort = EffortLevel::Low,
                        StageThoughtLevel::Medium => self.effort = EffortLevel::Med,
                        StageThoughtLevel::High => self.effort = EffortLevel::High,
                        StageThoughtLevel::ProviderDefault => {}
                    }
                    if let Ok(session) = agent_wire_session_id(summary.session) {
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
        self.sync_active_markup_buffer();
        let selected = match target {
            ActiveAgent::Agent(agent_id) => Some(agent_id),
            ActiveAgent::None | ActiveAgent::Main | ActiveAgent::Draft(_) => None,
        };
        if !self.is_sandbox() {
            turn.to(path::<StageBus>(()))
                .send(&StageBusCommand::Colony(StageColonyAction::SelectAgent { agent_id: selected }))?;
        }
        self.settle_focus();
        self.sync_chat_clock_timer(turn)?;
        Ok(())
    }

    /// Pops `agent_id` out into the full-stage `StageLens::Agent` canvas and snaps the right chat dock back to Main.
    pub fn pop_agent_to_stage(&mut self, raw_agent_id: u64, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let agent_id = AgentId::new(u32::try_from(raw_agent_id).unwrap_or(0));
        self.open_agent_stage = OpenAgentStage::Agent(agent_id);
        self.stage_agent_timeline.clear();
        self.set_active_lens(StageLens::Agent { agent_id }, turn)?;
        if self.active_agent.is_agent(agent_id) {
            self.switch_to_stage_fallback_agent(turn)?;
        }
        self.query_agent_detail(agent_id, true, turn)?;
        self.sync_stage_rect(turn)
    }

    /// Closes the full-stage `StageLens::Agent` tab and returns to the active project stage lens.
    pub fn close_agent_stage(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.open_agent_stage.close();
        self.stage_agent_timeline.clear();
        if matches!(self.active_lens, StageLens::Agent { .. }) {
            let next = self.fallback_lens_after_close();
            self.set_active_lens(next, turn)?;
        }
        self.sync_stage_rect(turn)
    }

    /// Queries `AgentView::ById` for `agent_id` (either for the right dock or full-stage `StageLens::Agent`).
    pub fn query_agent_detail(
        &self,
        agent_id: AgentId,
        for_stage: bool,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        if self.is_sandbox() {
            return Ok(());
        }
        let query = AgentQuery::ById { agent_id, max_timeline: super::MAX_AGENT_TIMELINE_ITEMS };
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
        agent_id: AgentId,
        for_stage: bool,
        detail: &AgentDetail,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        if for_stage {
            if self.open_agent_stage.agent_id() == Some(agent_id) {
                self.stage_agent_timeline = super::timeline::build_stage_timeline_items(detail);
            }
            return Ok(());
        }
        if !self.active_agent.is_agent(agent_id) {
            return Ok(());
        }
        if !self.is_sandbox() && !self.followed_agent_session.matches(&detail.summary.session) {
            self.subscribe_agent_stream(detail.summary.session.clone(), turn)?;
        }
        let now_seconds = turn.wall_time().secs();
        self.refresh_wall_clock(turn);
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
        let cached_turns = self.thread.messages().iter().filter(|msg| !matches!(msg.role, ChatRole::Tools(_))).count();
        let missing_assistant_reply = !is_running
            && matches!(detail.timeline.last(), Some(AgentTimelineItem::AssistantTurn { .. }))
            && !matches!(self.thread.messages().last().map(|msg| &msg.role), Some(ChatRole::Partner));
        if !detail.timeline.is_empty()
            && (self.thread.is_empty() || (!is_running && (timeline_turns > cached_turns || missing_assistant_reply)))
        {
            self.thread = Thread::default();
            super::timeline::restore_thread_from_timeline(
                &mut self.thread,
                &detail.timeline,
                is_running,
                now_seconds,
                self.now_nanos,
            );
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
        self.sync_chat_clock_timer(turn)?;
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

    /// Pre-subscribes `Desk` to the next generation's ACP stream when sending a follow-up prompt to a stopped or
    /// faulted peer agent, so live tokens from the recovered generation arrive without a gap.
    pub fn presubscribe_agent_prompt_session(
        &mut self,
        agent_id: AgentId,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        if self.is_sandbox() {
            return Ok(());
        }
        let next_session = self
            .stage_hub
            .agents
            .iter()
            .find(|agent| agent.id == agent_id)
            .filter(|agent| matches!(agent.phase, StageAgentPhase::Stopped | StageAgentPhase::Faulted))
            .and_then(|agent| agent_wire_session_id(agent.session.next_generation()).ok());
        if let Some(session) = next_session {
            self.subscribe_agent_stream(session, turn)?;
        }
        Ok(())
    }

    /// Subscribes `Desk` to live `AcpStreamEvent`s for `session`, unsubscribing any previously followed peer session.
    pub fn subscribe_agent_stream(&mut self, session: SessionId, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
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

    /// Whether local draft `draft_id` on `project` currently has an empty composer draft and no pending submission.
    #[must_use]
    pub fn is_draft_composer_empty(&self, project: StageId, draft_id: u64) -> bool {
        let awaiting_bind = matches!(
            self.pending_draft_bind,
            PendingDraftBind::Awaiting { draft_id: awaiting, .. } if awaiting == draft_id
        );
        if awaiting_bind {
            return false;
        }
        let key = ComposerDraftKey { project, agent: ActiveAgent::Draft(draft_id) };
        if self.drawer_cache.composer_draft_key == key {
            return self.state.draft().trim().is_empty();
        }
        self.drawer_cache
            .composer_drafts
            .iter()
            .find(|(existing, _)| *existing == key)
            .is_none_or(|(_, draft)| draft.text.as_str().trim().is_empty())
    }

    /// Removes `draft_id` when it is no longer active, was never submitted, and has no typed composer draft.
    pub fn prune_empty_draft_if_abandoned(&mut self, draft_id: u64) {
        if self.active_agent == ActiveAgent::Draft(draft_id) {
            return;
        }
        let Some(project) = self.draft_agent_tabs.iter().find(|tab| tab.id == draft_id).map(|tab| tab.project) else {
            return;
        };
        if !self.is_draft_composer_empty(project, draft_id) {
            return;
        }
        self.draft_agent_tabs.retain(|tab| tab.id != draft_id);
        self.open_agent_tabs.retain(|tab| *tab != OpenAgentTab::Draft(draft_id));
        self.project_active_agent.retain(|(_, active)| *active != ActiveAgent::Draft(draft_id));
        self.discard_composer_draft(ActiveAgent::Draft(draft_id));
    }

    /// Opens a fresh local Draft agent tab scoped to the active project, pre-filled with the sticky last-used
    /// `(provider, model, effort)`, immediately activates it, and focuses the composer without spawning an ACP session
    /// until the first message is sent. Reuses the active draft when it is already an empty draft on this project.
    pub fn create_new_agent(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let project = self.active_stage_id();
        if let ActiveAgent::Draft(current_draft_id) = self.active_agent {
            let same_project =
                self.draft_agent_tabs.iter().any(|tab| tab.id == current_draft_id && tab.project == project);
            if same_project && self.is_draft_composer_empty(project, current_draft_id) {
                self.close_popovers();
                self.chat_open = true;
                self.focus_line();
                return Ok(());
            }
        }
        let prev_agent = self.active_agent;
        self.close_popovers();
        self.stash_current_thread();
        self.stash_current_capabilities();
        self.unsubscribe_followed_agent_stream(turn)?;
        let draft_id = self.next_draft_agent_id;
        self.next_draft_agent_id = self.next_draft_agent_id.saturating_add(1);
        let title = self.next_sequential_draft_title(project);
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
        let archetype = self.selected_new_agent_archetype();
        self.draft_agent_tabs.push(DraftAgentTab {
            id: draft_id,
            project,
            title,
            custom_title: false,
            archetype,
            profile: profile.clone(),
            model: model.clone(),
            effort,
        });
        let project_key = self.active_stage_id();
        self.open_agent_tabs.push(OpenAgentTab::Draft(draft_id));
        self.active_agent = ActiveAgent::Draft(draft_id);
        self.remember_project_agent(project_key, ActiveAgent::Draft(draft_id));
        self.switch_composer_draft(ComposerDraftKey { project: project_key, agent: ActiveAgent::Draft(draft_id) });
        if let ActiveAgent::Draft(prev_draft_id) = prev_agent {
            self.prune_empty_draft_if_abandoned(prev_draft_id);
        }
        self.selected_profile = profile.clone();
        self.selected_model = model;
        self.effort = effort;
        self.session_capabilities.clear();
        self.session_capabilities.profile = profile;
        self.pending_agent_config = PendingAgentConfig::None;
        self.agent_notice = AgentConnectionNotice::Healthy;
        self.agent_rename.cancel();
        self.thread = Thread::default();
        self.state.settle();
        self.chat_open = true;
        self.focus_line();
        Ok(())
    }

    /// Promotes `ActiveAgent::None` into a local [`DraftAgentTab`] attached to the active project so sending a
    /// message from the unified New agent screen spawns and immediately submits cleanly.
    pub fn ensure_draft_for_immediate_send(&mut self) {
        if !self.active_agent.is_none() {
            return;
        }
        let draft_id = self.next_draft_agent_id;
        self.next_draft_agent_id = self.next_draft_agent_id.saturating_add(1);
        let project = self.active_stage_id();
        let title = self.next_sequential_draft_title(project);
        let profile = if !self.selected_profile.is_empty() {
            self.selected_profile.clone()
        } else if !self.last_used_agent_config.profile.is_empty() {
            self.last_used_agent_config.profile.clone()
        } else {
            let effective = self.effective_profile_name();
            if effective.is_empty() {
                Str::from_static("agy")
            } else {
                effective
            }
        };
        let model = self.selected_model.clone();
        let effort = self.effort;
        let archetype = self.selected_new_agent_archetype();
        self.draft_agent_tabs.push(DraftAgentTab {
            id: draft_id,
            project,
            title,
            custom_title: false,
            archetype,
            profile,
            model,
            effort,
        });
        self.open_agent_tabs.push(OpenAgentTab::Draft(draft_id));
        self.active_agent = ActiveAgent::Draft(draft_id);
        self.remember_project_agent(project, ActiveAgent::Draft(draft_id));
    }

    /// Initializes the currently active `Draft` agent tab on first send, dispatching `StageAgentAction::Create` with
    /// `initial_prompt` and the selected archetype system prompt, saving sticky config, and binding in place.
    pub fn initialize_draft_on_first_send(
        &mut self,
        draft_id: u64,
        title_prompt: &Str,
        outbound_prompt: &Str,
        initial_media: Vec<MediaRef>,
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
        let title = if draft.custom_title && !draft.title.is_empty() {
            draft.title.clone()
        } else {
            super::timeline::auto_title_from_prompt(title_prompt.as_str())
        };
        let (archetype_name, system_prompt) = self.resolve_archetype_prompt(&draft.archetype);
        let known_max_agent_id = self.stage_hub.agents.iter().map(|agent| agent.id).max().unwrap_or(AgentId::MAIN);
        let scope = match draft.project {
            StageId::Void => StageAgentScope::General,
            StageId::Project(p) => StageAgentScope::Project(p),
        };
        self.pending_draft_bind =
            PendingDraftBind::Awaiting { draft_id, project: draft.project, title: title.clone(), known_max_agent_id };
        self.drawer_cache.colony.pending_select_created_agent = Some(crate::colony::PendingCreatedAgent {
            prev_max_id: known_max_agent_id.raw(),
            title: title.clone(),
            archetype: archetype_name,
            scope,
            persistence: crate::colony::AgentPersistence::Persistent,
        });
        if !draft.project.is_void() {
            self.ensure_project_expanded(draft.project);
        }
        let thought_level = match draft.effort {
            EffortLevel::Low => StageThoughtLevel::Low,
            EffortLevel::Med => StageThoughtLevel::Medium,
            EffortLevel::High => StageThoughtLevel::High,
        };
        let action = StageAgentAction::Create {
            title,
            scope,
            profile,
            model: draft.model.to_wire(),
            thought_level,
            initial_prompt: Some(outbound_prompt.clone()),
            initial_media,
            system_prompt,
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
        let matches_draft_project = |agent: &&aethereal_bloomery_stage::StageAgentSummary| {
            agent.id > known_max_agent_id
                && agent.roster == StageAgentRoster::Active
                && match project {
                    StageId::Void => agent.scope == StageAgentScope::General,
                    StageId::Project(p) => agent.scope == StageAgentScope::Project(p),
                }
        };
        let matched = self
            .stage_hub
            .agents
            .iter()
            .filter(matches_draft_project)
            .find(|agent| agent.title == title)
            .or_else(|| self.stage_hub.agents.iter().find(matches_draft_project))
            .map(|agent| (agent.id, agent.session));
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
        self.rebind_composer_draft(
            ComposerDraftKey { project, agent: ActiveAgent::Draft(draft_id) },
            ComposerDraftKey { project, agent: ActiveAgent::Agent(agent_id) },
        );
        if self.active_agent == ActiveAgent::Draft(draft_id) {
            self.active_agent = ActiveAgent::Agent(agent_id);
            if let Ok(session_id) = agent_wire_session_id(session_str) {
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
                self.discard_composer_draft(ActiveAgent::Draft(draft_id));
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
                        self.switch_to_stage_fallback_agent(turn)?;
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
                if !self.draft_agent_tabs.iter().any(|item| item.id == draft_id) {
                    return Ok(());
                }
                self.switch_active_agent(ActiveAgent::Draft(draft_id), turn)
            }
            OpenAgentTab::Agent(agent_id) => self.switch_active_agent(ActiveAgent::Agent(agent_id), turn),
        }
    }

    /// Computes the next unused sequential `Chat <N>` label for `project` without renaming existing tabs.
    #[must_use]
    pub fn next_sequential_draft_title(&self, project: StageId) -> Str {
        for number in 1_u32.. {
            let candidate = aethereal_data::text!("Chat {number}");
            let used_by_draft =
                self.draft_agent_tabs.iter().any(|draft| draft.project == project && draft.title == candidate);
            let used_by_agent = self.stage_hub.agents.iter().any(|agent| {
                let same_project = match &agent.scope {
                    StageAgentScope::Project(p) => project == StageId::Project(*p),
                    StageAgentScope::General => project.is_void(),
                };
                same_project && agent.roster == StageAgentRoster::Active && agent.title == candidate
            });
            if !used_by_draft && !used_by_agent {
                return candidate;
            }
        }
        Str::from_static("Chat")
    }

    /// Commits the inline agent or draft tab rename.
    pub fn commit_rename_agent(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        match self.agent_rename.clone() {
            InlineAgentRename::Idle => Ok(()),
            InlineAgentRename::EditingDraft { draft_id, draft } => {
                let trimmed = draft.as_str().trim();
                self.agent_rename.cancel();
                if !trimmed.is_empty() {
                    if let Some(tab) = self.draft_agent_tabs.iter_mut().find(|item| item.id == draft_id) {
                        tab.title = Str::copy_str(trimmed);
                        tab.custom_title = true;
                    }
                }
                self.settle_focus();
                Ok(())
            }
            InlineAgentRename::Editing { agent_id, draft } => {
                let trimmed = draft.as_str().trim();
                let action =
                    (!trimmed.is_empty()).then(|| StageAgentAction::Rename { agent_id, title: Str::copy_str(trimmed) });
                self.agent_rename.cancel();
                if let Some(rename) = action {
                    if let Some(agent) = self.stage_hub.agents.iter_mut().find(|entry| entry.id == agent_id) {
                        agent.title = Str::copy_str(trimmed);
                    }
                    self.send_stage_command(&StageBusCommand::Agent(rename), turn)?;
                }
                self.settle_focus();
                Ok(())
            }
        }
    }

    /// Restores an archived/recent agent back to the Active bar and opens it in the right dock.
    pub fn restore_and_open_agent(&mut self, agent_id: AgentId, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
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
        let active_profile = self.effective_profile_name();
        self.clear_profile_model_probe(active_profile.as_str());
        self.ensure_profile_models_queried(active_profile.as_str(), turn)?;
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
}
