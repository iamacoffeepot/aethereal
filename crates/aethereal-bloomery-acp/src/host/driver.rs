//! The peer driver's root as it runs (ADR-0070): it follows the journal, spawns and stops each session's worker, tells
//! each subscriber of a session's stream, and lets the stack's requests in. Its actor block, which every build reads
//! for what the root takes, is `crate::root`'s; each handler there calls its `handle_` here.

use super::worker::{AcpSession, WorkerConfig};
use crate::mail::{
    AgentToolsWorker, ApplyColonySnapshot, ApplySessionColony, ApplySessionConfig, ApplySessionRemote,
    ApplySessionSlots, ApplySessionStage, ApplySessionTools, ApplyStageTools, BindSessionColony, BindSessionRemote,
    BindSessionStage, ColonySessionCompacted, ColonySessionScope, ColonySnapshot, ColonyTurnTelemetry, ColonyWorker,
    InterruptTurn, McpListening, Prewarm, PromptSession, Register, Registered, RunCompact, RunEnded, RunPrompt,
    SessionColony, SessionConfig, SessionKey, SessionStage, SetSessionConfig, SetThoughtLevel, StageToolSnapshot,
    StageToolsWorker, StopSession, ThoughtLevel, Unscoped, Unspawned, Untracked, UpdateColonySnapshot,
    UpdateStageTools,
};
use crate::root::{
    AcpSessions, Appending, Bearer, Booting, Following, IdleCheck, Page, Paging, Port, Subscriber, Waiting, Worker,
    WorkerIdle,
};
use crate::stream::{AcpStreamEvent, StreamEvent, SubscribeStream, UnsubscribeStream};
use crate::tracker::{Folded, Tracker};
use crate::{AcpSessionsSettings, IdleHibernation};
use aethereal_actor::{ActorRef, Answered, Beginning, Ended, Fault, Level, Reply, Sleep, Slept, Spawn, Turn, path};
use aethereal_bloomery_agent::SessionScope;
use aethereal_bloomery_journal::{
    Advanced, Appended, Batch, Cause, EntriesRead, Entry, GetHead, HeadIs, Journal, Landed, Lane, Listen, ProjectId,
    ReadEntries, Seq,
};
use aethereal_bloomery_llm::{SessionFaulted, SessionId, UserPrompted};
use aethereal_bloomery_program::unpack;
use aethereal_data::{text, to_bytes};
use aethereal_tools::ToolScope;
use core::mem;
use core::time::Duration;
use std::collections::{BTreeMap, BTreeSet};

/// The most entries the root asks for in one read of the log.
const PAGE_ENTRIES: u32 = 256;

/// The root's handlers, which `crate::root`'s actor block calls in a build with `host`.
impl AcpSessions {
    pub(crate) fn handle_begin(settings: AcpSessionsSettings, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        turn.to(path::<Journal>(())).send(&Listen)?;
        turn.to(path::<Journal>(())).ask(&GetHead, &Booting)?;

        Ok(Self {
            settings,
            tracker: Tracker::default(),
            following: Following::Booting,
            cursor: Seq::ZERO,
            page: Page::Idle,
            lane: Lane::default(),
            port: Port::Waiting,
            workers: BTreeMap::new(),
            waiting: Vec::new(),
            subscribers: Vec::new(),
            last_connected: BTreeMap::new(),
            cached_profile_models: BTreeMap::new(),
            model_probes: Vec::new(),
            desired_configs: BTreeMap::new(),
            session_stages: BTreeMap::new(),
            session_remotes: BTreeMap::new(),
            stage_tools: BTreeMap::new(),
            session_colonies: BTreeMap::new(),
            colony_snapshot: ColonySnapshot::default(),
            hibernated: BTreeSet::new(),
            pending_prompts: BTreeMap::new(),
            compacting: BTreeSet::new(),
            next: SessionKey(0),
        })
    }

    /// The log's head as the root began: every entry up to it is history.
    pub(crate) fn handle_head_is(
        &mut self,
        (answered, Booting): (Answered<HeadIs>, Booting),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Answered::Yes(HeadIs { head }) = answered else {
            turn.log(Level::Error, format_args!("the journal did not answer its head: {answered:?}"));
            return Ok(());
        };
        self.following = Following::CatchingUp { startup: head };
        self.lane.advanced(head);

        self.follow(turn)
    }

    /// The log moved on.
    pub(crate) fn handle_advanced(
        &mut self,
        Advanced { head }: Advanced,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        self.lane.advanced(head);

        self.follow(turn)
    }

    /// A page of the log: each entry folded, and acted on past the history.
    pub(crate) fn handle_paged(
        &mut self,
        (answered, Paging): (Answered<EntriesRead>, Paging),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        self.page = Page::Idle;
        let Answered::Yes(EntriesRead::Read { entries, head }) = answered else {
            turn.log(Level::Error, "the journal did not read its log for the peer driver");
            return Ok(());
        };
        self.lane.advanced(head);
        let Ok(entries) = unpack::<Vec<Entry>>(turn.read(&entries)) else {
            turn.log(Level::Error, "a page of the log does not read");
            return Ok(());
        };
        for entry in entries {
            let folded = self.tracker.fold(&entry);
            self.cursor = entry.seq;
            if self.following == Following::Live {
                self.act(folded, turn)?;
            }
            self.caught_up(turn)?;
        }

        self.follow(turn)
    }

    /// The stack listens, or does not: each registration held is answered.
    pub(crate) fn handle_mcp_listening(
        &mut self,
        listening: McpListening,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        self.port = match listening {
            McpListening::Bound { port } => Port::Bound(port),
            McpListening::Refused { detail } => Port::Unavailable(detail),
        };
        for Waiting { key, held } in mem::take(&mut self.waiting) {
            let registered = self.registered(key);
            turn.answer(held, &registered)?;
        }

        Ok(())
    }

    /// A worker's session takes `token` as its bearer, answered with the stack's address once it listens.
    pub(crate) fn handle_register(&mut self, register: &Register, turn: &mut Turn<'_, Self>) -> Reply<Registered> {
        let Some(worker) = self.workers.get_mut(&register.key) else {
            return Reply::Now(Registered::Unavailable { detail: text!("the session has ended") });
        };
        worker.bearer = Bearer::Held(register.token);
        if self.port != Port::Waiting {
            return Reply::Now(self.registered(register.key));
        }
        let (held, later) = turn.hold();
        self.waiting.push(Waiting { key: register.key, held });

        Reply::Later(later)
    }

    /// Tells `listener` what the session's agent says from now on, replaying any cached `SessionConnected` snapshot.
    pub(crate) fn handle_subscribe_stream(&mut self, subscribe: &SubscribeStream, turn: &mut Turn<'_, Self>) {
        let already = self
            .subscribers
            .iter()
            .any(|sub| sub.session == subscribe.session && sub.listener.id() == subscribe.listener.id());
        if !already {
            turn.watch(subscribe.listener);
            self.subscribers.push(Subscriber { session: subscribe.session.clone(), listener: subscribe.listener });
        }
        if let Some(cached) = self.last_connected.get(&subscribe.session) {
            let _ = turn.to(subscribe.listener).send(cached);
        }
    }

    /// Stops telling `listener` about `unsubscribe.session`'s live agent stream.
    pub fn handle_unsubscribe_stream(&mut self, unsubscribe: &UnsubscribeStream) {
        self.subscribers
            .retain(|sub| !(sub.session == unsubscribe.session && sub.listener.id() == unsubscribe.listener.id()));
    }

    /// What a session's agent said, from its worker: cached when `SessionConnected` and told to each subscriber.
    pub(crate) fn handle_stream(&mut self, event: &AcpStreamEvent, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        match &event.event {
            StreamEvent::SessionConnected { profile, models, .. } => {
                self.last_connected.insert(event.session.clone(), event.clone());
                self.record_connected_profile_models(profile, models, turn)?;
            }
            StreamEvent::SessionDetached { .. }
            | StreamEvent::ProviderUnavailable { .. }
            | StreamEvent::AuthRequired { .. } => {
                self.last_connected.remove(&event.session);
            }
            _ => {}
        }
        for subscriber in self.subscribers.iter().filter(|subscriber| subscriber.session == event.session) {
            turn.to(subscriber.listener).send(event)?;
        }

        Ok(())
    }

    /// A worker ended, which revokes its session's bearer; or a subscriber did, which is forgotten.
    pub fn handle_bind_session_stage(
        &mut self,
        bind: &BindSessionStage,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let stage = bind.stage;
        let snapshot = match stage {
            SessionStage::Project(project) => {
                self.session_stages.insert(bind.session.clone(), project);
                self.stage_tools.get(&project).cloned().unwrap_or_default()
            }
            SessionStage::Unscoped => {
                self.session_stages.remove(&bind.session);
                StageToolSnapshot::default()
            }
        };
        let worker_actor = self.workers.values().find(|worker| worker.session == bind.session).map(|w| w.actor);
        if let Some(actor) = worker_actor {
            turn.to(actor).send(&ApplySessionStage { stage, snapshot })?;
        }
        Ok(())
    }

    pub fn handle_bind_session_remote(
        &mut self,
        bind: BindSessionRemote,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        match &bind.remote {
            Some(target) => {
                self.session_remotes.insert(bind.session.clone(), target.clone());
            }
            None => {
                self.session_remotes.remove(&bind.session);
            }
        }
        let worker_actor = self.workers.values().find(|worker| worker.session == bind.session).map(|w| w.actor);
        if let Some(actor) = worker_actor {
            turn.to(actor).send(&ApplySessionRemote { remote: bind.remote })?;
        }
        Ok(())
    }

    pub fn handle_update_stage_tools(
        &mut self,
        update: UpdateStageTools,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let project = update.project;
        if let Some(existing) = self.stage_tools.get(&project) {
            if update.revision < existing.revision {
                return Ok(());
            }
        }
        if let StageToolsWorker::Active(worker) = update.worker {
            turn.watch(worker);
        }
        let snapshot = StageToolSnapshot { revision: update.revision, tools: update.tools, worker: update.worker };
        self.stage_tools.insert(project, snapshot.clone());
        self.fan_out_stage_tools(project, &snapshot, turn)
    }

    fn fan_out_stage_tools(
        &self,
        project: ProjectId,
        snapshot: &StageToolSnapshot,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let update = ApplyStageTools { project, snapshot: snapshot.clone() };
        for worker in self.workers.values() {
            let matches_stage = self.session_stages.get(&worker.session).is_some_and(|bound| *bound == project);
            if matches_stage {
                turn.to(worker.actor).send(&update)?;
            }
        }
        Ok(())
    }

    pub fn handle_bind_session_colony(
        &mut self,
        bind: &BindSessionColony,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let colony = bind.colony;
        let previous = match colony {
            SessionColony::Agent(agent_id) => self.session_colonies.insert(bind.session.clone(), agent_id),
            SessionColony::Unbound => self.session_colonies.remove(&bind.session),
        };
        let snapshot = if colony.is_bound() {
            self.colony_snapshot.clone()
        } else {
            ColonySnapshot::default()
        };
        let worker_info =
            self.workers.values().find(|worker| worker.session == bind.session).map(|w| (w.actor, w.scope));
        let deactivated = previous.filter(|prev_id| colony != SessionColony::Agent(*prev_id));
        if let Some((actor, scope)) = worker_info {
            turn.to(actor).send(&ApplySessionColony { colony, snapshot })?;
            if let Some(prev_id) = deactivated {
                self.notify_colony_scope(prev_id, SessionScope::Inactive, turn)?;
            }
            if let SessionColony::Agent(agent_id) = colony {
                self.notify_colony_scope(agent_id, SessionScope::Active(scope), turn)?;
            }
        } else if let Some(prev_id) = deactivated {
            self.notify_colony_scope(prev_id, SessionScope::Inactive, turn)?;
        }
        Ok(())
    }

    pub fn handle_update_colony_snapshot(
        &mut self,
        update: UpdateColonySnapshot,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        if update.snapshot.revision < self.colony_snapshot.revision {
            return Ok(());
        }
        let previous_dispatcher = self.colony_snapshot.dispatcher;
        if let ColonyWorker::Active(dispatcher) = update.snapshot.dispatcher {
            turn.watch(dispatcher);
        }
        for entry in &update.snapshot.agents {
            if let AgentToolsWorker::Active(worker) = entry.worker {
                turn.watch(worker);
            }
        }
        self.colony_snapshot = update.snapshot;
        if self.colony_snapshot.dispatcher != previous_dispatcher {
            self.sync_all_colony_scopes(turn)?;
        }
        self.fan_out_colony_snapshot(turn)
    }

    fn notify_colony_scope(
        &self,
        agent_id: aethereal_bloomery_journal::AgentId,
        scope: SessionScope,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        if let ColonyWorker::Active(dispatcher) = self.colony_snapshot.dispatcher {
            turn.to(dispatcher).send(&ColonySessionScope { agent_id, scope })?;
        }
        Ok(())
    }

    fn sync_all_colony_scopes(&self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let ColonyWorker::Active(dispatcher) = self.colony_snapshot.dispatcher else {
            return Ok(());
        };
        for worker in self.workers.values() {
            if let Some(&agent_id) = self.session_colonies.get(&worker.session) {
                turn.to(dispatcher)
                    .send(&ColonySessionScope { agent_id, scope: SessionScope::Active(worker.scope) })?;
            }
        }
        Ok(())
    }

    fn fan_out_colony_snapshot(&self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let update = ApplyColonySnapshot { snapshot: self.colony_snapshot.clone() };
        for worker in self.workers.values() {
            if self.session_colonies.contains_key(&worker.session) {
                turn.to(worker.actor).send(&update)?;
            }
        }
        Ok(())
    }

    pub(crate) fn handle_ended(&mut self, ended: &Ended, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let id = ended.actor().id();
        let ended_agents: Vec<aethereal_bloomery_journal::AgentId> = self
            .workers
            .values()
            .filter(|worker| worker.actor.id() == id)
            .filter_map(|worker| self.session_colonies.get(&worker.session).copied())
            .collect();
        self.workers.retain(|_, worker| worker.actor.id() != id);
        self.subscribers.retain(|subscriber| subscriber.listener.id() != id);

        let mut cleared = Vec::new();
        for (project, snapshot) in &mut self.stage_tools {
            let matches_worker = match snapshot.worker {
                StageToolsWorker::Active(worker) => worker.id() == id,
                StageToolsWorker::Absent => false,
            };
            if matches_worker {
                snapshot.revision = snapshot.revision.saturating_add(1);
                snapshot.tools.clear();
                snapshot.worker = StageToolsWorker::Absent;
                cleared.push((*project, snapshot.clone()));
            }
        }
        for (project, snapshot) in cleared {
            self.fan_out_stage_tools(project, &snapshot, turn)?;
        }

        let mut colony_changed = false;
        if let ColonyWorker::Active(dispatcher) = self.colony_snapshot.dispatcher {
            if dispatcher.id() == id {
                self.colony_snapshot.dispatcher = ColonyWorker::Absent;
                colony_changed = true;
            }
        }
        for entry in &mut self.colony_snapshot.agents {
            if let AgentToolsWorker::Active(worker) = entry.worker {
                if worker.id() == id {
                    entry.session_tools.clear();
                    entry.tools.clear();
                    entry.worker = AgentToolsWorker::Absent;
                    colony_changed = true;
                }
            }
        }
        for agent_id in ended_agents {
            self.notify_colony_scope(agent_id, SessionScope::Inactive, turn)?;
        }
        if colony_changed {
            self.colony_snapshot.revision = self.colony_snapshot.revision.saturating_add(1);
            self.fan_out_colony_snapshot(turn)?;
        }
        Ok(())
    }

    /// The root's append was answered.
    pub(crate) fn handle_appended(
        &mut self,
        (answered, Appending): (Answered<Appended>, Appending),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let appended = match answered {
            Answered::Yes(appended) => appended,
            Answered::No(unanswered) => {
                turn.log(Level::Error, format_args!("the journal did not answer an append: {unanswered:?}"));
                Appended::Failed
            }
        };
        if let Landed::Refused { appended, .. } = self.lane.landed(appended) {
            turn.log(Level::Error, format_args!("the journal refused the peer driver's fault: {appended:?}"));
        }

        if self.settings.prewarm {
            let idle: Vec<SessionId> =
                self.tracker.idle_sessions().filter(|session| !self.hibernated.contains(*session)).cloned().collect();
            for session in idle {
                if let Ok(worker) = self.worker(&session, turn) {
                    let _ = turn.to(worker).send(&Prewarm);
                }
            }
        }

        self.pump(turn)
    }
}

impl AcpSessions {
    /// Asks for the next page of the log when none is out and the log is ahead.
    fn follow(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let is_started = self.following != Following::Booting;
        let is_behind = self.cursor < self.lane.head();
        if is_started && is_behind && self.page == Page::Idle {
            turn.to(path::<Journal>(())).ask(&ReadEntries { since: self.cursor, limit: PAGE_ENTRIES }, &Paging)?;
            self.page = Page::Asked;
        }

        self.caught_up(turn)
    }

    /// Once the history is read, faults each prompt it leaves running, which the engine stopped as it ran: its agent's
    /// turn, and what the agent did in it beyond what the journal recorded, are gone.
    fn caught_up(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Following::CatchingUp { startup } = self.following else {
            return Ok(());
        };
        if self.cursor < startup {
            return Ok(());
        }
        self.following = Following::Live;
        let interrupted: Vec<(SessionId, Seq)> =
            self.tracker.running().map(|(session, trigger)| (session.clone(), trigger)).collect();
        for (session, trigger) in interrupted {
            let faulted =
                SessionFaulted { session, detail: text!("the engine stopped while the agent ran the prompt") };
            let mut batch = Batch::new();
            batch.event(&faulted, Cause::Entry(trigger))?;
            match turn.put(to_bytes(&batch)?) {
                Ok(batch) => self.lane.push(batch, ()),
                Err(refused) => {
                    turn.log(
                        Level::Error,
                        format_args!("the engine had no room for the peer driver's fault: {refused:?}"),
                    );
                }
            }
        }

        self.flush_all_pending_prompts(turn)?;
        self.pump(turn)
    }

    /// Sends the lane's next append, when one waits and none is out.
    fn pump(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Some(append) = self.lane.next_append() else {
            return Ok(());
        };
        turn.to(path::<Journal>(())).ask(&append, &Appending)?;

        Ok(())
    }

    /// Does what a live entry folded as `folded` asks.
    fn act(&mut self, folded: Folded, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        match folded {
            Folded::Nothing => Ok(()),
            Folded::Opened { session } => {
                if self.settings.prewarm && !self.hibernated.contains(&session) {
                    let worker = self.worker(&session, turn)?;
                    turn.to(worker).send(&Prewarm)?;
                }
                self.flush_pending_prompt(&session, turn)
            }
            Folded::Prompted { session, trigger, prompted } => {
                self.hibernated.remove(&session);
                let worker = self.worker(&session, turn)?;
                self.mark_worker_active(&session, turn);
                turn.to(worker).send(&RunPrompt { trigger, prompted })?;
                Ok(())
            }
            Folded::TurnCompleted { session } => {
                self.schedule_idle_hibernation(&session, turn)?;
                self.flush_pending_prompt(&session, turn)
            }
            Folded::TurnTelemetry { session, context_tokens, context_limit_tokens } => {
                if let ColonyWorker::Active(dispatcher) = self.colony_snapshot.dispatcher {
                    turn.to(dispatcher).send(&ColonyTurnTelemetry { session, context_tokens, context_limit_tokens })?;
                }
                Ok(())
            }
            Folded::SessionCompacted { session } => {
                self.compacting.remove(&session);
                if let ColonyWorker::Active(dispatcher) = self.colony_snapshot.dispatcher {
                    turn.to(dispatcher).send(&ColonySessionCompacted { session: session.clone() })?;
                }
                self.flush_pending_prompt(&session, turn)
            }
            Folded::Cancelled { session } => {
                self.pending_prompts.remove(&session);
                self.compacting.remove(&session);
                self.mark_worker_active(&session, turn);
                let found = self.workers.iter_mut().find(|(_, worker)| worker.session == session);
                if let Some((_, worker)) = found {
                    worker.bearer = Bearer::None;
                    turn.to(worker.actor).send(&StopSession)?;
                }
                Ok(())
            }
            Folded::RunEnded { session, request, outcome } => {
                let found = self.workers.values().find(|worker| worker.session == session);
                if let Some(worker) = found {
                    turn.to(worker.actor).send(&RunEnded { request, outcome })?;
                }
                Ok(())
            }
            Folded::BundleUpgraded { sessions } => {
                for session in sessions {
                    if !self.tracker.is_idle(&session) {
                        continue;
                    }
                    self.mark_worker_active(&session, turn);
                    if let Some((_, worker)) = self.workers.iter_mut().find(|(_, worker)| worker.session == session) {
                        worker.bearer = Bearer::None;
                        turn.to(worker.actor).send(&StopSession)?;
                    }
                }
                Ok(())
            }
            Folded::SessionSlotsAdded { session, slots } => {
                if let Some(worker) = self.workers.values().find(|worker| worker.session == session) {
                    turn.to(worker.actor).send(&ApplySessionSlots { slots })?;
                }
                Ok(())
            }
            Folded::SessionToolsUpdated { session, tools } => {
                if let Some(worker) = self.workers.values().find(|worker| worker.session == session) {
                    turn.to(worker.actor).send(&ApplySessionTools { tools })?;
                }
                Ok(())
            }
        }
    }

    /// Records and forwards a typed [`SessionConfig`] change to the session's worker.
    pub fn handle_set_session_config(&mut self, set: SetSessionConfig, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let entry = self.desired_configs.entry(set.session.clone()).or_default();
        entry.retain(|existing| existing.config_id() != set.config.config_id());
        entry.push(set.config.clone());
        if let Some(worker) = self.workers.values().find(|worker| worker.session == set.session) {
            turn.to(worker.actor).send(&ApplySessionConfig { config: set.config })?;
        }
        Ok(())
    }

    /// Records and forwards an explicit user `thought_level` change to the session's worker.
    pub(crate) fn handle_set_thought_level(
        &mut self,
        set: SetThoughtLevel,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(level) = ThoughtLevel::parse(set.level.as_str()) else {
            return Ok(());
        };
        self.handle_set_session_config(
            SetSessionConfig { session: set.session, config: SessionConfig::ThoughtLevel(level) },
            turn,
        )
    }

    /// Clears any scheduled idle-hibernation timer for `session` and marks its worker active.
    fn mark_worker_active(&mut self, session: &SessionId, turn: &mut Turn<'_, Self>) {
        let Some(worker) = self.workers.values_mut().find(|worker| worker.session == *session) else {
            return;
        };
        if let WorkerIdle::Scheduled { sleep, .. } = mem::replace(&mut worker.idle, WorkerIdle::Active) {
            turn.cancel(sleep);
        }
    }

    /// Marks `session`'s worker idle and schedules a [`Sleep`] timer when `IdleHibernation::AfterSeconds` is active.
    fn schedule_idle_hibernation(&mut self, session: &SessionId, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Some(worker) = self.workers.values_mut().find(|worker| worker.session == *session) else {
            return Ok(());
        };
        if let WorkerIdle::Scheduled { sleep, .. } = mem::replace(&mut worker.idle, WorkerIdle::Active) {
            turn.cancel(sleep);
        }
        let now = turn.now();
        worker.idle = match self.settings.idle_hibernation {
            IdleHibernation::AfterSeconds(seconds) if seconds > 0 => {
                let until = now + Duration::from_secs(seconds);
                let sleep = turn.run(&Sleep { until }, &IdleCheck { session: session.clone(), idle_since: now })?;
                WorkerIdle::Scheduled { since: now, sleep }
            }
            IdleHibernation::Disabled | IdleHibernation::AfterSeconds(_) => WorkerIdle::Idle { since: now },
        };
        Ok(())
    }

    /// Submits a prompt turn to `session`, appending `UserPrompted` immediately when idle or queuing until idle/open.
    pub fn handle_prompt_session(&mut self, prompt: PromptSession, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if prompt.content.as_str().trim().is_empty() {
            return Ok(());
        }
        if self.following == Following::Live
            && self.tracker.is_idle(&prompt.session)
            && !self.compacting.contains(&prompt.session)
        {
            return self.append_user_prompted(prompt.session, prompt.content, turn);
        }
        if self.tracker.session(&prompt.session).is_some()
            && !self.tracker.is_idle(&prompt.session)
            && !self.tracker.running().any(|(running, _)| *running == prompt.session)
        {
            return Ok(());
        }
        let queue = self.pending_prompts.entry(prompt.session).or_default();
        if queue.len() < 16 {
            queue.push(prompt.content);
        }
        Ok(())
    }

    /// Interrupts the active turn running on `session` without ending the durable journal session.
    pub fn handle_cancel_turn(&mut self, session: &SessionId, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.pending_prompts.remove(session);
        if let Some(worker) = self.workers.values().find(|worker| worker.session == *session) {
            turn.to(worker.actor).send(&InterruptTurn)?;
        }
        Ok(())
    }

    /// Runs summary-preserving compaction on an idle live ACP worker (native `/compact` for Claude CLI, or
    /// summarize-and-handoff for generic ACP providers), never cold-wiping context.
    pub fn handle_compact_session(&mut self, session: &SessionId, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if self.following != Following::Live || !self.tracker.is_idle(session) {
            return Ok(());
        }
        let found = self.workers.values().find(|worker| worker.session == *session).map(|w| w.actor);
        let Some(worker_actor) = found else {
            return Ok(());
        };
        if !self.compacting.insert(session.clone()) {
            return Ok(());
        }
        self.mark_worker_active(session, turn);
        turn.to(worker_actor).send(&RunCompact { through_seq: self.cursor })?;
        Ok(())
    }

    /// Clears the in-flight compaction marker if a worker aborted/skipped compaction without committing
    /// `SessionCompacted`, then resumes any queued prompts.
    pub fn handle_compact_settled(&mut self, session: &SessionId, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.compacting.remove(session);
        self.flush_pending_prompt(session, turn)
    }

    /// Appends one `UserPrompted` entry to `Journal` on the peer driver's serialized append lane.
    fn append_user_prompted(
        &mut self,
        session: SessionId,
        content: aethereal_data::Str,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let mut batch = Batch::new();
        batch.event(&UserPrompted { session: session.clone(), content, attachments: Vec::new() }, Cause::Seed)?;
        match turn.put(to_bytes(&batch)?) {
            Ok(bytes) => {
                self.lane.push(bytes, ());
                self.pump(turn)
            }
            Err(refused) => {
                turn.log(
                    Level::Error,
                    format_args!("the engine had no room to stage UserPrompted for {session}: {refused:?}"),
                );
                Ok(())
            }
        }
    }

    /// Flushes the next queued prompt for `session` once it is idle and not compacting.
    fn flush_pending_prompt(&mut self, session: &SessionId, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if self.following != Following::Live || !self.tracker.is_idle(session) || self.compacting.contains(session) {
            return Ok(());
        }
        let next = self.pending_prompts.get_mut(session).and_then(|queue| {
            if queue.is_empty() {
                None
            } else {
                Some(queue.remove(0))
            }
        });
        if self.pending_prompts.get(session).is_some_and(Vec::is_empty) {
            self.pending_prompts.remove(session);
        }
        if let Some(content) = next {
            self.append_user_prompted(session.clone(), content, turn)?;
        }
        Ok(())
    }

    /// Flushes queued prompts for every currently idle session once catch-up completes.
    fn flush_all_pending_prompts(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let ready: Vec<SessionId> = self
            .pending_prompts
            .keys()
            .filter(|session| self.tracker.is_idle(session) && !self.compacting.contains(*session))
            .cloned()
            .collect();
        for session in ready {
            self.flush_pending_prompt(&session, turn)?;
        }
        Ok(())
    }

    /// Hibernates an idle session's ACP subprocess without cancelling the durable journal session.
    pub fn handle_hibernate_session(&mut self, session: &SessionId, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.hibernated.insert(session.clone());
        self.mark_worker_active(session, turn);
        let Some(worker) = self.workers.values_mut().find(|worker| worker.session == *session) else {
            return Ok(());
        };
        worker.bearer = Bearer::None;
        let actor = worker.actor;
        turn.to(actor).send(&StopSession)?;
        let event = AcpStreamEvent { session: session.clone(), event: StreamEvent::SessionHibernated };
        self.handle_stream(&event, turn)
    }

    /// Hibernates `session`'s worker if it has remained continuously idle since `idle_since`.
    pub fn handle_idle_hibernation_elapsed(
        &mut self,
        (answered, IdleCheck { session, idle_since }): (Answered<Slept>, IdleCheck),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        if !matches!(answered, Answered::Yes(_)) {
            return Ok(());
        }
        let should_hibernate = self.workers.values().any(|worker| {
            worker.session == session
                && matches!(worker.idle, WorkerIdle::Scheduled { since, .. } if since == idle_since)
        });
        if should_hibernate {
            self.handle_hibernate_session(&session, turn)?;
        }
        Ok(())
    }

    /// The worker of `session`, spawned for it when it has none.
    fn worker(&mut self, session: &SessionId, turn: &mut Turn<'_, Self>) -> Result<ActorRef<AcpSession>, Fault> {
        if let Some(worker) = self.workers.values().find(|worker| worker.session == *session) {
            return Ok(worker.actor);
        }
        let Some(tracked) = self.tracker.session(session) else {
            return Err(Fault::new(&Untracked { session: session.clone() })?);
        };
        let key = self.next;
        self.next = self.next.next();
        let Some(name) = key.scope_name() else {
            return Err(Fault::new(&Unscoped { key })?);
        };
        let scope = ToolScope::of(turn, name);
        let stage = self.session_stages.get(session).copied().map_or(SessionStage::Unscoped, SessionStage::Project);
        let stage_tools = match stage {
            SessionStage::Project(project) => self.stage_tools.get(&project).cloned().unwrap_or_default(),
            SessionStage::Unscoped => StageToolSnapshot::default(),
        };
        let colony = self.session_colonies.get(session).copied().map_or(SessionColony::Unbound, SessionColony::Agent);
        let colony_snapshot = if colony.is_bound() {
            self.colony_snapshot.clone()
        } else {
            ColonySnapshot::default()
        };
        let config = WorkerConfig {
            key,
            root: turn.me(),
            scope,
            stage,
            stage_tools,
            colony,
            colony_snapshot,
            opened: tracked.opened().clone(),
            bound_external_session: tracked.external_session_id().cloned(),
            slots: tracked.slots().clone(),
            settings: self.settings.clone(),
            desired_configs: self.desired_configs.get(session).cloned().unwrap_or_default(),
            remote: self.session_remotes.get(session).cloned(),
        };
        let actor = match turn.spawn::<AcpSession>(&key.0, config) {
            Ok(actor) => actor,
            Err(refused) => return Err(Fault::new(&Unspawned { detail: text!("{refused:?}") })?),
        };
        turn.watch(actor);
        self.workers.insert(
            key,
            Worker { session: session.clone(), actor, scope, bearer: Bearer::None, idle: WorkerIdle::Active },
        );
        if let SessionColony::Agent(agent_id) = colony {
            self.notify_colony_scope(agent_id, SessionScope::Active(scope), turn)?;
        }

        Ok(actor)
    }

    /// What the registration of the worker `key` comes to, now the stack has said where it listens.
    fn registered(&self, key: SessionKey) -> Registered {
        if !self.workers.contains_key(&key) {
            return Registered::Unavailable { detail: text!("the session has ended") };
        }
        match &self.port {
            Port::Bound(port) => Registered::Ready { url: text!("http://127.0.0.1:{port}/mcp") },
            Port::Unavailable(detail) => Registered::Unavailable { detail: detail.clone() },
            Port::Waiting => Registered::Unavailable { detail: text!("the sessions' MCP stack does not listen yet") },
        }
    }
}

impl AcpSessions {
    /// The [`ToolScope`] currently minted for `session`'s active worker, if spawned.
    #[must_use]
    pub fn session_scope(&self, session: &SessionId) -> Option<ToolScope> {
        self.workers.values().find(|worker| worker.session == *session).map(|worker| worker.scope)
    }

    /// The active [`AcpSession`] worker actor spawned for `session`, if any.
    #[must_use]
    pub fn session_worker(&self, session: &SessionId) -> Option<ActorRef<AcpSession>> {
        self.workers.values().find(|worker| worker.session == *session).map(|worker| worker.actor)
    }

    /// The durable [`SessionColony`] binding currently registered for `session`.
    #[must_use]
    pub fn session_colony(&self, session: &SessionId) -> SessionColony {
        self.session_colonies.get(session).copied().map_or(SessionColony::Unbound, SessionColony::Agent)
    }
}
