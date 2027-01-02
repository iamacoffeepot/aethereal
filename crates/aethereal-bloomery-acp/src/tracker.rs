//! The sessions an external agent drives, folded from the journal's entries alone (ADR-0069 §6, ADR-0070): each
//! session's opening, whether a prompt of it runs and which entry began it, its slots, and which runs its tool calls
//! requested. A restart folds the whole log again, so a prompt that ended is never run twice; and a live entry is
//! folded the same way, answering what the peer driver is to do about it.

use crate::AcpTurnTelemetry;
use crate::mail::RunOutcome;
use aethereal_bloomery_journal::{Cause, Entry, ErasedRef, Journaled, Seq};
use aethereal_bloomery_llm::{
    AcpSessionBound, EarlyCancels, ExternalSessionId, ProgramBundleUpgraded, SessionCancelled, SessionCompacted,
    SessionDriver, SessionFaulted, SessionId, SessionOpened, SessionSlotsAdded, SessionToolsUpdated, SlotDecl,
    SlotName, ToolCallSettled, ToolOffer, TurnCompleted, UserPrompted,
};
use aethereal_bloomery_program::{Fault, Memoized, Requested, Transition, decode};
use aethereal_data::{Decode, Kind, Plain};
use std::collections::BTreeMap;

/// Where a session's prompts stand.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
pub enum Phase {
    /// No prompt runs: the next is taken.
    Idle,
    /// The prompt the entry `trigger` holds runs.
    Running { trigger: Seq },
    /// It was cancelled or faulted, and takes nothing more.
    Ended,
}

/// One session an agent drives, as the log has it.
/// Whether an external ACP session identifier has been recorded for a tracked session.
#[derive(Debug, Clone, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.acp.tracked_external_session")]
enum TrackedExternalSession {
    #[default]
    Unbound,
    Bound(ExternalSessionId),
}

#[derive(Debug, Clone, PartialEq, Eq, Plain)]
pub struct Tracked {
    opened: SessionOpened,
    phase: Phase,
    external_session: TrackedExternalSession,
    slots: BTreeMap<SlotName, SlotDecl>,
}

impl Tracked {
    /// How it was opened.
    #[must_use]
    pub const fn opened(&self) -> &SessionOpened {
        &self.opened
    }

    /// Its slots as they now stand.
    #[must_use]
    pub const fn slots(&self) -> &BTreeMap<SlotName, SlotDecl> {
        &self.slots
    }

    /// Its bound provider-side external session identifier, when recorded.
    #[must_use]
    pub const fn external_session_id(&self) -> Option<&ExternalSessionId> {
        match &self.external_session {
            TrackedExternalSession::Bound(id) => Some(id),
            TrackedExternalSession::Unbound => None,
        }
    }

    /// Fills each slot `updates` names with its reference.
    fn fill(&mut self, updates: &BTreeMap<SlotName, ErasedRef>) {
        for (name, reference) in updates {
            if let Some(slot) = self.slots.get_mut(name) {
                *slot = SlotDecl::Filled(*reference);
            }
        }
    }
}

/// What an entry folded asks of the peer driver.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Folded {
    /// Nothing.
    Nothing,
    /// A new agent-driven session opened.
    Opened { session: SessionId },
    /// The prompt of the entry `trigger` is to run: its session was idle, and is now running it.
    Prompted { session: SessionId, trigger: Seq, prompted: UserPrompted },
    /// The session's running prompt finished and the session is idle again.
    TurnCompleted { session: SessionId },
    /// Per-turn ACP token usage telemetry recorded beside a completed turn.
    TurnTelemetry { session: SessionId, context_tokens: u64, context_limit_tokens: u64 },
    /// A tracked session completed compaction and unbound its external provider session.
    SessionCompacted { session: SessionId },
    /// The session, which had not ended, is cancelled.
    Cancelled { session: SessionId },
    /// A run a tool call of the session requested at `request` ended, as `outcome` says.
    RunEnded { session: SessionId, request: Seq, outcome: RunOutcome },
    /// One or more tracked sessions had a bundled tool program superseded by a host upgrade.
    BundleUpgraded { sessions: Vec<SessionId> },
    /// A tracked session received newly declared slots without overwriting existing ones.
    SessionSlotsAdded { session: SessionId, slots: BTreeMap<SlotName, SlotDecl> },
    /// A tracked session's offered tool list was replaced (for example after a host upgrade added new core tools).
    SessionToolsUpdated { session: SessionId, tools: Vec<ToolOffer> },
}

/// Every session an agent drives, and the runs their calls requested.
#[derive(Debug, Clone, Default, PartialEq, Eq, Plain)]
pub struct Tracker {
    sessions: BTreeMap<SessionId, Tracked>,
    early_cancels: EarlyCancels,
    /// Each run a session's call requested, by its request's position, while it runs.
    requests: BTreeMap<Seq, SessionId>,
}

/// The event of the kind `K` `entry` holds: none when it holds another, or bytes that do not read as one.
fn event<K: Kind + Decode<Journaled>>(entry: &Entry) -> Option<K> {
    (entry.kind_key == K::KEY).then(|| decode::<K>(&entry.payload).ok()).flatten()
}

impl Tracker {
    /// The session `session`, when an agent drives it.
    #[must_use]
    pub fn session(&self, session: &SessionId) -> Option<&Tracked> {
        self.sessions.get(session)
    }

    /// Each session whose prompt runs, with the entry that began it.
    pub fn running(&self) -> impl Iterator<Item = (&SessionId, Seq)> {
        self.sessions.iter().filter_map(|(session, tracked)| match tracked.phase {
            Phase::Running { trigger } => Some((session, trigger)),
            Phase::Idle | Phase::Ended => None,
        })
    }

    /// Folds `entry`, and answers with what it asks of the peer driver.
    pub fn fold(&mut self, entry: &Entry) -> Folded {
        if let Some(opened) = event::<SessionOpened>(entry) {
            return self.opened(entry, opened);
        }
        if let Some(bound) = event::<AcpSessionBound>(entry) {
            if let Some(tracked) = self.sessions.get_mut(&bound.session) {
                tracked.external_session = TrackedExternalSession::Bound(bound.external_session_id);
            }
            return Folded::Nothing;
        }
        if let Some(upgraded) = event::<ProgramBundleUpgraded>(entry) {
            return self.upgrade_bundle(upgraded);
        }
        if let Some(added) = event::<SessionSlotsAdded>(entry) {
            return self.add_session_slots(added);
        }
        if let Some(updated) = event::<SessionToolsUpdated>(entry) {
            return self.update_session_tools(updated);
        }
        if let Some(prompted) = event::<UserPrompted>(entry) {
            return self.prompted(entry.seq, prompted);
        }
        if let Some(requested) = event::<Requested>(entry) {
            self.requested(entry, &requested);
            return Folded::Nothing;
        }
        if let Some(transition) = event::<Transition>(entry) {
            return self.ended(entry, RunOutcome::Result { at: entry.seq, result: transition.result });
        }
        if let Some(memoized) = event::<Memoized>(entry) {
            return self.ended(entry, RunOutcome::Result { at: entry.seq, result: memoized.result });
        }
        if let Some(fault) = event::<Fault>(entry) {
            return self.ended(entry, RunOutcome::Fault { at: entry.seq, detail: fault.detail });
        }
        if let Some(settled) = event::<ToolCallSettled>(entry) {
            if let Some(tracked) = self.sessions.get_mut(&settled.session) {
                tracked.fill(&settled.slot_updates);
            }
            return Folded::Nothing;
        }
        if let Some(completed) = event::<TurnCompleted>(entry) {
            if let Some(tracked) = self.sessions.get_mut(&completed.session)
                && let Phase::Running { .. } = tracked.phase
            {
                tracked.fill(&completed.slots);
                tracked.phase = Phase::Idle;
                return Folded::TurnCompleted { session: completed.session };
            }
            return Folded::Nothing;
        }
        if let Some(faulted) = event::<SessionFaulted>(entry) {
            self.end(&faulted.session);
            return Folded::Nothing;
        }
        if let Some(telemetry) = event::<AcpTurnTelemetry>(entry) {
            if let Some(context_tokens) = telemetry.effective_context_tokens() {
                return Folded::TurnTelemetry {
                    session: telemetry.session,
                    context_tokens,
                    context_limit_tokens: telemetry.context_limit_tokens,
                };
            }
            return Folded::Nothing;
        }
        if let Some(compacted) = event::<SessionCompacted>(entry) {
            if let Some(tracked) = self.sessions.get_mut(&compacted.session) {
                if tracked.phase != Phase::Ended {
                    return Folded::SessionCompacted { session: compacted.session };
                }
            }
            return Folded::Nothing;
        }
        if let Some(cancelled) = event::<SessionCancelled>(entry) {
            return self.cancelled(entry, cancelled);
        }

        Folded::Nothing
    }

    /// A session opened: tracked when an agent drives it, and its first opening alone. One cancelled before it opened
    /// is tracked as ended, and asks nothing of the peer driver.
    fn opened(&mut self, entry: &Entry, opened: SessionOpened) -> Folded {
        if let SessionDriver::Program(_) = opened.driver {
            return Folded::Nothing;
        }
        if self.sessions.contains_key(&opened.session) {
            return Folded::Nothing;
        }
        let session = opened.session.clone();
        let slots = opened.slots.clone();
        let external_session = match &opened.driver {
            SessionDriver::Acp(acp) => acp
                .external_session_id
                .as_deref()
                .and_then(|raw| ExternalSessionId::parse(raw).ok())
                .map_or(TrackedExternalSession::Unbound, TrackedExternalSession::Bound),
            SessionDriver::Program(_) => TrackedExternalSession::Unbound,
        };
        let (phase, folded) = match self.early_cancels.standing_over(&session, entry.cause) {
            Some(_) => (Phase::Ended, Folded::Nothing),
            None => (Phase::Idle, Folded::Opened { session: session.clone() }),
        };
        self.sessions.insert(session, Tracked { opened, phase, external_session, slots });

        folded
    }

    /// Every agent-driven session that is currently idle and ready for prompts or pre-warming.
    pub fn idle_sessions(&self) -> impl Iterator<Item = &SessionId> {
        self.sessions.iter().filter_map(|(session, tracked)| (tracked.phase == Phase::Idle).then_some(session))
    }

    /// Whether `session` is currently idle (neither running a prompt nor ended).
    #[must_use]
    pub fn is_idle(&self, session: &SessionId) -> bool {
        self.sessions.get(session).is_some_and(|tracked| tracked.phase == Phase::Idle)
    }

    /// Merges newly declared slots into an open tracked session without clobbering any existing slot.
    fn add_session_slots(&mut self, added: SessionSlotsAdded) -> Folded {
        let Some(tracked) = self.sessions.get_mut(&added.session) else {
            return Folded::Nothing;
        };
        if tracked.phase == Phase::Ended {
            return Folded::Nothing;
        }
        let mut inserted = BTreeMap::new();
        for (name, decl) in added.slots {
            if !tracked.slots.contains_key(&name) {
                tracked.opened.slots.entry(name.clone()).or_insert(decl);
                tracked.slots.insert(name.clone(), decl);
                inserted.insert(name, decl);
            }
        }
        if inserted.is_empty() {
            Folded::Nothing
        } else {
            Folded::SessionSlotsAdded { session: added.session, slots: inserted }
        }
    }

    /// Replaces the static offered tool list of an open tracked session when it actually changed.
    fn update_session_tools(&mut self, updated: SessionToolsUpdated) -> Folded {
        let Some(tracked) = self.sessions.get_mut(&updated.session) else {
            return Folded::Nothing;
        };
        if tracked.phase == Phase::Ended || tracked.opened.tools == updated.tools {
            return Folded::Nothing;
        }
        tracked.opened.tools = updated.tools.clone();
        Folded::SessionToolsUpdated { session: updated.session, tools: updated.tools }
    }

    /// Rewrites tool bundle references across open sessions when a host upgrade supersedes a bundled program `.wasm`.
    fn upgrade_bundle(&mut self, upgraded: ProgramBundleUpgraded) -> Folded {
        let mut sessions = Vec::new();
        for (session, tracked) in &mut self.sessions {
            let mut changed = false;
            for offer in &mut tracked.opened.tools {
                if offer.program.bundle == upgraded.from {
                    offer.program.bundle = upgraded.to;
                    changed = true;
                }
            }
            if changed {
                sessions.push(session.clone());
            }
        }
        if sessions.is_empty() {
            Folded::Nothing
        } else {
            Folded::BundleUpgraded { sessions }
        }
    }

    /// A prompt at `seq`: taken when its session is idle, as `SessionView` takes it, and passed over otherwise.
    fn prompted(&mut self, seq: Seq, prompted: UserPrompted) -> Folded {
        let Some(tracked) = self.sessions.get_mut(&prompted.session) else {
            return Folded::Nothing;
        };
        if tracked.phase != Phase::Idle {
            return Folded::Nothing;
        }
        tracked.phase = Phase::Running { trigger: seq };

        Folded::Prompted { session: prompted.session.clone(), trigger: seq, prompted }
    }

    /// A request caused by a running prompt's entry is a tool call of that prompt's session.
    fn requested(&mut self, entry: &Entry, _: &Requested) {
        let Cause::Entry(cause) = entry.cause else {
            return;
        };
        let session = self.running().find(|(_, trigger)| *trigger == cause).map(|(session, _)| session.clone());
        if let Some(session) = session {
            self.requests.insert(entry.seq, session);
        }
    }

    /// A run ended: what a session's call requested is told to it.
    fn ended(&mut self, entry: &Entry, outcome: RunOutcome) -> Folded {
        let Cause::Entry(request) = entry.cause else {
            return Folded::Nothing;
        };
        let Some(session) = self.requests.remove(&request) else {
            return Folded::Nothing;
        };

        Folded::RunEnded { session, request, outcome }
    }

    /// A session is cancelled: it ends, and the peer driver stops it when it had not ended already. One not opened yet
    /// is ended as it opens.
    fn cancelled(&mut self, entry: &Entry, cancelled: SessionCancelled) -> Folded {
        let session = cancelled.session.clone();
        let Some(tracked) = self.sessions.get(&session) else {
            self.early_cancels.keep(entry.seq, cancelled);
            return Folded::Nothing;
        };
        if tracked.phase == Phase::Ended {
            return Folded::Nothing;
        }
        self.end(&session);

        Folded::Cancelled { session }
    }

    /// The session ends, and its runs are no longer awaited.
    fn end(&mut self, session: &SessionId) {
        if let Some(tracked) = self.sessions.get_mut(session) {
            tracked.phase = Phase::Ended;
        }
        self.requests.retain(|_, requester| requester != session);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use aethereal_bloomery_journal::{Batch, Blob, Ref};
    use aethereal_bloomery_llm::{AgentProfileName, SessionBuilder, ToolName, TurnStopReason};
    use aethereal_bloomery_program::{ProgramName, ProgramRef};
    use aethereal_data::{Encode, Str, text};

    /// The entry at `seq` of `event`, caused by `cause`, as the journal records it.
    fn entry<K: Kind + Encode<Journaled>>(seq: u64, event: &K, cause: Cause) -> Entry {
        let mut batch = Batch::new();
        let Ok(()) = batch.event(event, cause) else {
            panic!("the event is written");
        };
        let (_, events, _) = batch.into_parts();
        let Some(staged) = events.into_iter().next() else {
            panic!("the batch holds the event");
        };
        staged.into_entry(Seq::new(seq), 0)
    }

    /// The artifact a batch stages for `value`.
    fn staged<K: Kind + Encode<Journaled>>(value: &K) -> Ref<K> {
        let Ok(reference) = Batch::new().stage(value) else {
            panic!("the value stages");
        };
        reference
    }

    /// The session named `name`.
    fn session(name: &str) -> SessionId {
        let Ok(session) = SessionId::parse(name) else {
            panic!("`{name}` is a session's identifier");
        };
        session
    }

    /// A program, in a bundle of no code: what a request names, never run here.
    fn program() -> ProgramRef {
        ProgramRef { bundle: staged(&Blob(b"bundle".to_vec())), name: ProgramName::new("tool") }
    }

    /// The session `name`, driven by an agent, with a `tree` slot.
    fn agent_session(name: &str) -> SessionOpened {
        let Ok(agent) = AgentProfileName::parse("claude") else {
            panic!("`claude` is an agent's profile");
        };
        let mut builder = SessionBuilder::acp(session(name), agent, Str::empty());
        let Ok(slot) = SlotName::parse("tree") else {
            panic!("`tree` is a slot's name");
        };
        let Ok(_) = builder.slot(slot, staged(&Blob(b"first".to_vec()))) else {
            panic!("the slot is declared");
        };
        builder.build()
    }

    /// A prompt of the session `name`.
    fn prompt(name: &str) -> UserPrompted {
        UserPrompted { session: session(name), content: text!("go"), attachments: Vec::new() }
    }

    /// The end of a prompt of the session `name`.
    fn completed(name: &str) -> TurnCompleted {
        TurnCompleted {
            session: session(name),
            stop_reason: TurnStopReason::EndTurn,
            assistant_text: Str::empty(),
            slots: BTreeMap::new(),
        }
    }

    #[test]
    fn a_prompt_runs_once_while_its_agent_session_is_idle_and_never_again_once_folded_past() {
        // Catches a prompt run again as a restart refolds a log whose prompt already completed, a second prompt taken
        // while one runs (which SessionView passes over), and a session a program drives taken as an agent's.
        let mut tracker = Tracker::default();
        let provider = SessionBuilder::new(session("api"), program(), text!("model"), Str::empty()).build();

        assert_eq!(
            tracker.fold(&entry(1, &agent_session("peer"), Cause::Seed)),
            Folded::Opened { session: session("peer") }
        );
        assert_eq!(tracker.fold(&entry(2, &provider, Cause::Seed)), Folded::Nothing);
        assert_eq!(tracker.fold(&entry(3, &prompt("api"), Cause::Seed)), Folded::Nothing);
        let taken = Folded::Prompted { session: session("peer"), trigger: Seq::new(4), prompted: prompt("peer") };
        assert_eq!(tracker.fold(&entry(4, &prompt("peer"), Cause::Seed)), taken);
        assert_eq!(tracker.fold(&entry(5, &prompt("peer"), Cause::Seed)), Folded::Nothing);
        assert_eq!(tracker.running().collect::<Vec<_>>(), [(&session("peer"), Seq::new(4))]);
        assert_eq!(
            tracker.fold(&entry(6, &completed("peer"), Cause::Entry(Seq::new(4)))),
            Folded::TurnCompleted { session: session("peer") }
        );
        assert_eq!(tracker.running().count(), 0);
    }

    #[test]
    fn a_run_ends_to_the_session_whose_running_prompt_requested_it_and_its_slots_follow_settlements() {
        // Catches a run's end lost or told to no session when its request was caused by the prompt, a run requested by
        // something else (a reactor) taken as the session's, and a slot the settlement filled left stale for the next
        // prompt's worker.
        let mut tracker = Tracker::default();
        let request = Requested { program: program(), input: staged(&Blob(b"input".to_vec())).erase() };
        let result = staged(&Blob(b"result".to_vec())).erase();
        let transition = Transition { program: program(), input: request.input, result };
        let (Ok(tree), Ok(tool)) = (SlotName::parse("tree"), ToolName::parse("edit_file")) else {
            panic!("`tree` is a slot's name and `edit_file` a tool's");
        };
        let settled = ToolCallSettled {
            session: session("peer"),
            tool_use_id: text!("call"),
            tool_name: tool,
            input: aethereal_bloomery_llm::ToolCallInput::Omitted,
            content: Str::empty(),
            attachments: Vec::new(),
            is_error: false,
            slot_updates: BTreeMap::from([(tree.clone(), result)]),
        };

        tracker.fold(&entry(1, &agent_session("peer"), Cause::Seed));
        tracker.fold(&entry(2, &prompt("peer"), Cause::Seed));
        assert_eq!(tracker.fold(&entry(3, &request, Cause::Entry(Seq::new(2)))), Folded::Nothing);
        assert_eq!(tracker.fold(&entry(4, &request, Cause::Entry(Seq::new(1)))), Folded::Nothing);
        assert_eq!(tracker.fold(&entry(5, &transition, Cause::Entry(Seq::new(4)))), Folded::Nothing);
        let ended = Folded::RunEnded {
            session: session("peer"),
            request: Seq::new(3),
            outcome: RunOutcome::Result { at: Seq::new(6), result },
        };
        assert_eq!(tracker.fold(&entry(6, &transition, Cause::Entry(Seq::new(3)))), ended);
        tracker.fold(&entry(7, &settled, Cause::Entry(Seq::new(6))));
        let slots = tracker.session(&session("peer")).map(Tracked::slots);
        assert_eq!(slots.and_then(|slots| slots.get(&tree)), Some(&SlotDecl::Filled(result)));
    }

    #[test]
    fn a_session_cancelled_between_its_request_and_its_opening_opens_ended() {
        // Catches a cancel passed over as the cancel of no session, so the agent of a request cancelled at once is
        // started and runs its prompt; and one that outlives its session's request, which ends a session asked anew.
        let mut tracker = Tracker::default();
        let cancel = |name| SessionCancelled { session: session(name), reason: Str::empty() };

        assert_eq!(tracker.fold(&entry(2, &cancel("peer"), Cause::Seed)), Folded::Nothing);
        assert_eq!(tracker.fold(&entry(3, &agent_session("peer"), Cause::Entry(Seq::new(1)))), Folded::Nothing);
        assert_eq!(tracker.fold(&entry(4, &prompt("peer"), Cause::Entry(Seq::new(1)))), Folded::Nothing);

        tracker.fold(&entry(5, &cancel("anew"), Cause::Seed));
        let opened = Folded::Opened { session: session("anew") };
        assert_eq!(tracker.fold(&entry(7, &agent_session("anew"), Cause::Entry(Seq::new(6)))), opened);
    }

    #[test]
    fn a_cancelled_session_is_stopped_once_and_takes_no_prompt_after() {
        // Catches a cancel of a session already faulted stopping a worker twice, and a prompt after a cancel run.
        let mut tracker = Tracker::default();
        let cancelled = SessionCancelled { session: session("peer"), reason: Str::empty() };
        let faulted = SessionFaulted { session: session("other"), detail: Str::empty() };
        let cancel_other = SessionCancelled { session: session("other"), reason: Str::empty() };

        tracker.fold(&entry(1, &agent_session("peer"), Cause::Seed));
        tracker.fold(&entry(2, &agent_session("other"), Cause::Seed));
        tracker.fold(&entry(3, &prompt("peer"), Cause::Seed));
        assert_eq!(tracker.fold(&entry(4, &cancelled, Cause::Seed)), Folded::Cancelled { session: session("peer") });
        assert_eq!(tracker.fold(&entry(5, &cancelled, Cause::Seed)), Folded::Nothing);
        assert_eq!(tracker.fold(&entry(6, &prompt("peer"), Cause::Seed)), Folded::Nothing);
        tracker.fold(&entry(7, &faulted, Cause::Seed));
        assert_eq!(tracker.fold(&entry(8, &cancel_other, Cause::Seed)), Folded::Nothing);
        assert_eq!(tracker.running().count(), 0);
    }

    #[test]
    fn tracker_folds_acp_session_bound_and_signals_turn_completed() {
        let mut tracker = Tracker::default();
        let opened = agent_session("peer");
        let sid = opened.session.clone();
        assert_eq!(tracker.fold(&entry(1, &opened, Cause::Seed)), Folded::Opened { session: sid.clone() });

        let ext = ExternalSessionId::parse("agy-ext-7").expect("external session id");
        assert_eq!(
            tracker.fold(&entry(
                2,
                &AcpSessionBound { session: sid.clone(), external_session_id: ext.clone() },
                Cause::Seed
            )),
            Folded::Nothing
        );
        assert_eq!(tracker.session(&sid).and_then(Tracked::external_session_id), Some(&ext));

        let prompt = UserPrompted { session: sid.clone(), content: text!("hi"), attachments: Vec::new() };
        assert!(matches!(tracker.fold(&entry(3, &prompt, Cause::Seed)), Folded::Prompted { .. }));

        let done = completed("peer");
        assert_eq!(tracker.fold(&entry(4, &done, Cause::Seed)), Folded::TurnCompleted { session: sid });
    }

    #[test]
    fn tracker_folds_program_bundle_upgraded_across_open_sessions() {
        // Catches an existing open ACP session continuing to invoke a stale pre-upgrade tool bundle after Boot
        // refreshes RELEASE_HEAD and emits ProgramBundleUpgraded.
        let mut tracker = Tracker::default();
        let old_bundle = staged(&Blob(b"old-programs-wasm".to_vec()));
        let new_bundle = staged(&Blob(b"new-programs-wasm".to_vec()));
        let mut opened = agent_session("peer");
        opened.tools = vec![aethereal_bloomery_llm::ToolOffer {
            tool_name: ToolName::parse("build").expect("valid tool name"),
            program: ProgramRef { bundle: old_bundle, name: ProgramName::new("bloomery.build.build") },
            description: None,
            input_bindings: BTreeMap::new(),
            output_binding: None,
        }];
        let sid = opened.session.clone();
        tracker.fold(&entry(1, &opened, Cause::Seed));

        let folded = tracker.fold(&entry(2, &ProgramBundleUpgraded { from: old_bundle, to: new_bundle }, Cause::Seed));
        assert_eq!(folded, Folded::BundleUpgraded { sessions: vec![sid.clone()] });
        let updated = tracker.session(&sid).expect("session remains tracked");
        assert_eq!(updated.opened().tools[0].program.bundle, new_bundle);
    }

    #[test]
    fn tracker_folds_session_tools_updated_idempotently_and_skips_ended_or_unknown() {
        // Catches `Tracker` dropping newly introduced core tools from `SessionToolsUpdated`, emitting redundant
        // updates when tools already match, or mutating an ended session.
        let mut tracker = Tracker::default();
        let bundle = staged(&Blob(b"programs-wasm".to_vec()));
        let build_offer = aethereal_bloomery_llm::ToolOffer {
            tool_name: ToolName::parse("build").expect("valid tool name"),
            program: ProgramRef { bundle, name: ProgramName::new("bloomery.build.build") },
            description: None,
            input_bindings: BTreeMap::new(),
            output_binding: None,
        };
        let sync_offer = aethereal_bloomery_llm::ToolOffer {
            tool_name: ToolName::parse("sync_branch").expect("valid tool name"),
            program: ProgramRef { bundle, name: ProgramName::new("bloomery.sync_branch") },
            description: None,
            input_bindings: BTreeMap::new(),
            output_binding: None,
        };
        let mut opened = agent_session("peer");
        opened.tools = vec![build_offer.clone()];
        let sid = opened.session.clone();
        let mut ended = agent_session("ended");
        ended.tools = vec![build_offer.clone()];
        let ended_sid = ended.session.clone();

        tracker.fold(&entry(1, &opened, Cause::Seed));
        tracker.fold(&entry(2, &ended, Cause::Seed));
        tracker.fold(&entry(3, &SessionCancelled { session: ended_sid.clone(), reason: Str::empty() }, Cause::Seed));

        let upgraded = vec![build_offer, sync_offer];
        assert_eq!(
            tracker.fold(&entry(
                4,
                &SessionToolsUpdated { session: sid.clone(), tools: upgraded.clone() },
                Cause::Seed
            )),
            Folded::SessionToolsUpdated { session: sid.clone(), tools: upgraded.clone() }
        );
        assert_eq!(tracker.session(&sid).expect("tracked").opened().tools, upgraded);

        assert_eq!(
            tracker.fold(&entry(
                5,
                &SessionToolsUpdated { session: sid.clone(), tools: upgraded.clone() },
                Cause::Seed
            )),
            Folded::Nothing
        );
        assert_eq!(
            tracker.fold(&entry(
                6,
                &SessionToolsUpdated { session: ended_sid.clone(), tools: upgraded.clone() },
                Cause::Seed
            )),
            Folded::Nothing
        );
        assert_eq!(tracker.session(&ended_sid).expect("ended tracked").opened().tools.len(), 1);
        assert_eq!(
            tracker.fold(&entry(7, &SessionToolsUpdated { session: session("unknown"), tools: upgraded }, Cause::Seed)),
            Folded::Nothing
        );
    }

    #[test]
    fn tracker_folds_session_slots_added_idempotently_without_clobbering_existing_or_ended() {
        // Catches `Tracker` clobbering existing slots on `SessionSlotsAdded`, emitting redundant notifications when no
        // new slot was added, or mutating an ended session.
        let mut tracker = Tracker::default();
        let workspace = SlotName::parse("workspace").expect("slot");
        let owned_branch = SlotName::parse("owned_branch").expect("slot");
        let ws_initial = staged(&Blob(b"workspace-initial".to_vec()));
        let ws_clobber = staged(&Blob(b"workspace-clobber".to_vec()));
        let branch_ref = staged(&Blob(b"owned-branch-meta".to_vec()));
        let branch_ref_v2 = staged(&Blob(b"owned-branch-meta-v2".to_vec()));

        let mut opened = agent_session("legacy");
        opened.slots = BTreeMap::from([(workspace.clone(), SlotDecl::Filled(ws_initial.erase()))]);
        let sid = opened.session.clone();

        let mut ended = agent_session("ended");
        ended.slots = BTreeMap::from([(workspace.clone(), SlotDecl::Filled(ws_initial.erase()))]);
        let ended_sid = ended.session.clone();

        tracker.fold(&entry(1, &opened, Cause::Seed));
        tracker.fold(&entry(2, &ended, Cause::Seed));
        tracker.fold(&entry(3, &SessionCancelled { session: ended_sid.clone(), reason: Str::empty() }, Cause::Seed));

        let backfill = BTreeMap::from([
            (workspace.clone(), SlotDecl::Filled(ws_clobber.erase())),
            (owned_branch.clone(), SlotDecl::Filled(branch_ref.erase())),
        ]);
        let expected_inserted = BTreeMap::from([(owned_branch.clone(), SlotDecl::Filled(branch_ref.erase()))]);
        assert_eq!(
            tracker.fold(&entry(4, &SessionSlotsAdded { session: sid.clone(), slots: backfill.clone() }, Cause::Seed)),
            Folded::SessionSlotsAdded { session: sid.clone(), slots: expected_inserted }
        );
        let tracked = tracker.session(&sid).expect("tracked");
        assert_eq!(tracked.slots().get(&workspace), Some(&SlotDecl::Filled(ws_initial.erase())));
        assert_eq!(tracked.slots().get(&owned_branch), Some(&SlotDecl::Filled(branch_ref.erase())));
        assert_eq!(tracked.opened().slots.get(&owned_branch), Some(&SlotDecl::Filled(branch_ref.erase())));

        assert_eq!(
            tracker.fold(&entry(
                5,
                &SessionSlotsAdded {
                    session: sid.clone(),
                    slots: BTreeMap::from([(owned_branch.clone(), SlotDecl::Filled(branch_ref_v2.erase()))]),
                },
                Cause::Seed
            )),
            Folded::Nothing
        );
        assert_eq!(
            tracker.session(&sid).expect("tracked").slots().get(&owned_branch),
            Some(&SlotDecl::Filled(branch_ref.erase()))
        );
        assert_eq!(
            tracker.fold(&entry(
                6,
                &SessionSlotsAdded { session: ended_sid.clone(), slots: backfill.clone() },
                Cause::Seed
            )),
            Folded::Nothing
        );
        assert!(!tracker.session(&ended_sid).expect("ended tracked").slots().contains_key(&owned_branch));
        assert_eq!(
            tracker.fold(&entry(7, &SessionSlotsAdded { session: session("unknown"), slots: backfill }, Cause::Seed)),
            Folded::Nothing
        );
    }
}
