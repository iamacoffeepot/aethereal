//! Main session lifecycle, `AcpSessions` config sync, and `Reactors::QueryView` reply handling for [`Desk`].

use super::{DeskQuery, SessionLink};
use crate::Desk;
use crate::desk_state::AgentConnectionNotice;
use aethereal_actor::{Answered, Fault, Turn, path};
use aethereal_bloomery_acp::{
    AcpSessions, AcpStreamEvents, HibernateSession, SessionConfig, SetSessionConfig, SetThoughtLevel, SubscribeStream,
    ThoughtLevel, UnsubscribeStream,
};
use aethereal_bloomery_llm::{
    IdError, ModelId, Role, SessionAnswer, SessionId, SessionQuery, SessionState, SessionStatus, SessionView,
};
use aethereal_bloomery_reactor::{QueryView, Reactors, View, ViewQueried};
use aethereal_bloomery_views::{
    AgentAnswer, BranchSnapshot, DEPLOYED_SOURCE, DeskLife, DeskSession, DeskSessions, GenesisSnapshot, MAIN_SOURCE,
};
use aethereal_data::{Budget, Str, from_bytes, text};

impl Desk {
    /// The session the desk's next request goes to, followed from now on: its stream subscribed to before the request
    /// that opens it is appended.
    pub fn request_session(&mut self, turn: &mut Turn<'_, Self>) -> Result<Result<DeskSession, IdError>, Fault> {
        let session = self.link.session.next_request(&self.id);
        if self.is_sandbox() {
            return Ok(Ok(session));
        }
        let id = match session.id() {
            Ok(id) => id,
            Err(refused) => return Ok(Err(refused)),
        };
        self.follow(DeskSessions { last: session.clone(), life: DeskLife::Live }, id, turn)?;

        Ok(Ok(session))
    }

    /// Pushes an explicit user-selected effort level to `AcpSessions` for the desk's session.
    pub fn push_effort_level(&self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.push_session_config(turn)
    }

    /// Pushes the active model and reasoning effort configuration to `AcpSessions` for Main's session.
    pub fn push_session_config(&self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if self.is_sandbox() {
            return Ok(());
        }
        let session = match &self.link.session {
            SessionLink::Following { id, .. } => id.clone(),
            SessionLink::Asking | SessionLink::Unopened => {
                let Ok(id) = self.link.session.next_request(&self.id).id() else {
                    return Ok(());
                };
                id
            }
        };
        let level_wire = Str::from_static(self.effort.thought_level_value());
        turn.to(path::<AcpSessions>(())).send(&SetThoughtLevel { session: session.clone(), level: level_wire })?;
        if let Some(level) = ThoughtLevel::parse(self.effort.thought_level_value()) {
            turn.to(path::<AcpSessions>(()))
                .send(&SetSessionConfig { session: session.clone(), config: SessionConfig::ThoughtLevel(level) })?;
        }
        if let Some(raw_model) = self.selected_model.as_str() {
            if let Ok(model_id) = ModelId::parse(raw_model) {
                turn.to(path::<AcpSessions>(()))
                    .send(&SetSessionConfig { session, config: SessionConfig::Model(model_id) })?;
            }
        }
        Ok(())
    }

    /// Marks Main's active desk session ended so the next turn opens a fresh generation (used by `/compact`).
    pub fn mark_main_session_ended(&mut self) {
        if let SessionLink::Following { sessions, .. } = &mut self.link.session {
            sessions.life = DeskLife::Ended;
        }
    }

    /// Sends [`HibernateSession`] for Main's current session so its idle ACP subprocess stops cleanly.
    pub fn hibernate_main_session(&self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if self.is_sandbox() {
            return Ok(());
        }
        if let SessionLink::Following { id, .. } = &self.link.session {
            turn.to(path::<AcpSessions>(())).send(&HibernateSession { session: id.clone() })?;
        }
        Ok(())
    }

    /// Follows `sessions`' latest, `id`, subscribing to its stream, unless the desk follows it already.
    fn follow(&mut self, sessions: DeskSessions, id: SessionId, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if self.link.session.follows(&id) {
            return Ok(());
        }
        let listener = turn.me().protocol::<AcpStreamEvents>();
        if let SessionLink::Following { id: prev, .. } = &self.link.session {
            turn.to(path::<AcpSessions>(())).send(&UnsubscribeStream { session: prev.clone(), listener })?;
        }
        turn.to(path::<AcpSessions>(())).send(&SubscribeStream { session: id.clone(), listener })?;
        self.link.session = SessionLink::Following { sessions, id };
        self.link.settled_turns = 0;

        Ok(())
    }

    /// Re-subscribes to Main's desk session and refreshes its transcript when switching back from another agent.
    pub fn resubscribe_main_session(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if self.is_sandbox() {
            return Ok(());
        }
        if let SessionLink::Following { id, .. } = &self.link.session {
            let listener = turn.me().protocol::<AcpStreamEvents>();
            turn.to(path::<AcpSessions>(())).send(&SubscribeStream { session: id.clone(), listener })?;
        }
        self.query_genesis(turn)
    }

    /// Handles `Reactors::QueryView` answers for [`GenesisView`](aethereal_bloomery_views::GenesisView) and [`SessionView`].
    pub fn on_view_queried(
        &mut self,
        answered: Answered<ViewQueried>,
        querying: DeskQuery,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        if querying == DeskQuery::Genesis {
            self.runtime_sync.genesis_in_flight = false;
        }
        let Answered::Yes(ViewQueried::Answer { payload, .. }) = answered else {
            match querying {
                DeskQuery::Genesis => {
                    if self.link.session == SessionLink::Asking {
                        self.link.session = SessionLink::Unopened;
                    }
                    if self.runtime_sync.genesis_dirty {
                        self.runtime_sync.genesis_dirty = false;
                        self.query_genesis(turn)?;
                    }
                }
                DeskQuery::Session { session } => {
                    let matches_main = self.active_agent.is_main() && self.link.session.follows(&session);
                    let matches_agent = !self.active_agent.is_main() && self.followed_agent_session.matches(&session);
                    if (matches_main || matches_agent) && self.is_waiting() {
                        let reason = match &answered {
                            Answered::Yes(ViewQueried::Faulted) => Str::from_static(
                                "Session view faulted in journal — restart Bloomery to refresh active reactors.",
                            ),
                            Answered::Yes(ViewQueried::NotDeployed) => {
                                Str::from_static("Session view is not deployed yet.")
                            }
                            Answered::Yes(ViewQueried::Fault { detail }) => {
                                let msg = turn.read_utf8(detail);
                                text!("Session view query faulted: {msg}")
                            }
                            _ => Str::from_static("Session view did not answer."),
                        };
                        let now_seconds = turn.wall_time().millis() / 1000;
                        self.agent_notice = AgentConnectionNotice::Detached { reason: reason.clone() };
                        self.thread.notice(text!("**Session error:** {reason}"), now_seconds);
                        self.end_turn(Str::empty(), now_seconds);
                    }
                }
                DeskQuery::AgentDetail { .. } | DeskQuery::Branches => {}
            }
            return Ok(());
        };
        let bytes = turn.read(&payload);

        match querying {
            DeskQuery::Genesis => {
                if let Ok(snapshot) = from_bytes::<GenesisSnapshot>(bytes, &mut Budget::new(1 << 20)) {
                    self.apply_genesis_snapshot(snapshot, turn)?;
                }
                if self.runtime_sync.genesis_dirty {
                    self.runtime_sync.genesis_dirty = false;
                    self.query_genesis(turn)?;
                }
            }
            DeskQuery::Session { session } => {
                let Ok(answer) = from_bytes::<SessionAnswer>(bytes, &mut Budget::new(1 << 22)) else {
                    return Ok(());
                };
                let matches_main = self.active_agent.is_main() && self.link.session.follows(&session);
                let matches_agent = !self.active_agent.is_main() && self.followed_agent_session.matches(&session);
                if matches_main || matches_agent {
                    if let SessionAnswer::Session(state) = answer {
                        self.apply_session_state(&state, turn)?;
                    }
                }
            }
            DeskQuery::AgentDetail { agent_id, for_stage } => {
                let Ok(answer) = from_bytes::<AgentAnswer>(bytes, &mut Budget::new(1 << 22)) else {
                    return Ok(());
                };
                if let AgentAnswer::Detail(Some(detail)) = answer {
                    self.apply_agent_detail(agent_id, for_stage, &detail, turn)?;
                }
            }
            DeskQuery::Branches => {
                let Ok(snapshot) = from_bytes::<BranchSnapshot>(bytes, &mut Budget::new(1 << 20)) else {
                    self.file_status = Str::from_static("Could not decode branches");
                    return Ok(());
                };
                self.file_branches =
                    snapshot.heads.iter().map(|head| (Str::copy_str(head.head.as_str()), head.tree)).collect();
                let head = snapshot
                    .heads
                    .iter()
                    .find(|item| item.head.as_str() == self.file_branch.as_str())
                    .or_else(|| snapshot.get(DEPLOYED_SOURCE.symbol()))
                    .or_else(|| snapshot.get(MAIN_SOURCE.symbol()))
                    .or_else(|| snapshot.heads.first());
                let Some(head) = head else {
                    self.file_status = Str::from_static("No source branches found");
                    return Ok(());
                };
                self.file_branch = Str::copy_str(head.head.as_str());
                self.file_dir_stack.clear();
                self.request_branch_index(head.tree, turn)?;
                self.request_branch_links(turn)?;
                self.request_tree_artifact(Str::from_static("root"), head.tree, true, turn)?;
            }
        }

        Ok(())
    }

    /// Follows the desk's latest session as the snapshot tells of it, unless the desk follows a later one already,
    /// and queries [`SessionView`] for the session followed.
    fn apply_genesis_snapshot(&mut self, snapshot: GenesisSnapshot, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        match snapshot.desk {
            Some(told) if self.link.session.is_behind(&told) => {
                if let Ok(id) = told.last.id() {
                    self.follow(told, id, turn)?;
                }
            }
            Some(told) => self.link.session.ended_as(&told),
            None if self.link.session == SessionLink::Asking => self.link.session = SessionLink::Unopened,
            None => {}
        }
        if !self.active_agent.is_main() {
            return Ok(());
        }
        let SessionLink::Following { id, .. } = &self.link.session else {
            return Ok(());
        };
        let session = id.clone();

        if let Some(query) = Self::put_encoded(&SessionQuery::BySession(session.clone()), turn) {
            turn.to(path::<Reactors>(()))
                .ask(&QueryView { view: SessionView::NAME, query }, &DeskQuery::Session { session })?;
        }

        Ok(())
    }

    /// Synchronizes folded [`SessionState`] into [`Desk`]'s visible chat turns and waiting state.
    fn apply_session_state(&mut self, state: &SessionState, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let now_seconds = turn.wall_time().secs();
        let history = state.messages();
        let status = state.status();
        let turns = state.turns_completed();
        if let SessionLink::Following { sessions, .. } = &mut self.link.session {
            if matches!(status, SessionStatus::Cancelled { .. } | SessionStatus::Faulted { .. }) {
                sessions.life = DeskLife::Ended;
            }
        }

        if !self.state.waits() && self.thread.is_empty() && !history.is_empty() {
            self.thread.restore(&history, now_seconds);
            if !self.thread.is_empty() {
                self.chat_open = true;
            }
            self.link.settled_turns = turns;
            if matches!(status, SessionStatus::Idle | SessionStatus::Cancelled { .. } | SessionStatus::Faulted { .. }) {
                self.state.dock_idle();
            }
            return Ok(());
        }

        if matches!(status, SessionStatus::Idle) && turns > self.link.settled_turns {
            let replied = history.last().is_some_and(|message| message.role == Role::Assistant);
            let committed = if replied {
                state.last_text()
            } else {
                Str::empty()
            };
            self.link.settled_turns = turns;
            self.agent_notice = AgentConnectionNotice::Healthy;
            self.end_turn(committed, now_seconds);
            self.flush_pending_agent_config(turn)?;
            self.dispatch_next_queued(turn)?;
            return Ok(());
        }

        if self.state.waits() {
            match status {
                SessionStatus::Faulted { detail } => {
                    if !self.link.auth_notice_shown {
                        self.thread.notice(text!("**Session faulted:** {detail}"), now_seconds);
                    }
                    self.end_turn(Str::empty(), now_seconds);
                }
                SessionStatus::Cancelled { reason } => {
                    self.thread.notice(text!("*Cancelled:* {reason}"), now_seconds);
                    self.end_turn(Str::empty(), now_seconds);
                }
                _ => {}
            }
        }

        Ok(())
    }
}
