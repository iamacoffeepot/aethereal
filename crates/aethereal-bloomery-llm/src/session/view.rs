//! `SessionView`: every session's state, folded from its typed events and the requests and runs that bind to them
//! (ADR-0069, §6).

use super::early::EarlyCancels;
use super::state::{SessionMetrics, SessionState, Terminal};
use crate::event::control::{
    AcpSessionBound, ProgramBundleUpgraded, SessionCancelled, SessionCompacted, SessionOpened, SessionRetryRequested,
    SessionSlotsAdded, SessionToolsUpdated, UserPrompted,
};
use crate::event::progress::{
    LlmTurnDispatched, LlmTurnReceived, SessionFaulted, SessionPaused, ToolCallSettled, ToolWaveDispatched,
    TurnCompleted,
};
use crate::{SessionId, ToolName};
use aethereal_bloomery_journal::{Cause, Entry, Seq};
use aethereal_bloomery_program::{Fault, Memoized, ProgramRef, Requested, Transition};
use aethereal_bloomery_reactor::view;
use aethereal_data::{Plain, Str};
use alloc::collections::{BTreeMap, VecDeque};

/// What a request of a session's reactor runs.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
pub enum InFlightRole {
    /// The provider's turn.
    ProviderTurn {
        /// The turn.
        turn_index: u32,
    },
    /// A tool call.
    ToolCall {
        /// The model's identifier for the call.
        tool_use_id: Str,
        /// The tool called.
        tool_name: ToolName,
    },
}

/// A request a session's reactor made, and what it runs for the session.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.llm.in_flight")]
pub struct InFlight {
    /// The session.
    pub session: SessionId,
    /// What it runs.
    pub role: InFlightRole,
}

/// What [`SessionView`] is asked.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.llm.session_query")]
pub enum SessionQuery {
    /// A session's state.
    BySession(SessionId),
    /// The request at an entry, and its session's state.
    ByRequest(Seq),
    /// A session's token usage.
    Metrics(SessionId),
}

/// What [`SessionView`] answers.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.llm.session_answer")]
pub enum SessionAnswer {
    /// The session's state.
    Session(SessionState),
    /// The request, and its session's state.
    Request {
        /// What the request runs.
        in_flight: InFlight,
        /// The session's state.
        session: SessionState,
    },
    /// The session's token usage.
    Metrics(SessionMetrics),
    /// No session is opened of the identifier, or no session's request is at the entry.
    Unknown,
}

/// A request a batch of the session's reactor is about to make: the next of the batch's requests of `program` is it.
#[derive(Debug, Clone)]
struct Binding {
    in_flight: InFlight,
    program: ProgramRef,
}

/// Every session's state, folded purely from the typed `bloomery.llm.*` events and the requests, runs, reuses, and faults
/// of programs (ADR-0069, §6): it reads no artifact, so it never meets a bundle or a tool's erased bytes.
///
/// A session an external agent drives is folded from the same events: its prompts, the tool calls its host records
/// settled, its turns completed, and its cancellation or fault. It makes no request, so none of its runs is bound.
///
/// A batch of the session's reactor holds the event that dispatches a provider turn or a tool wave before its
/// requests, each caused by the entry it reacts to: so a request is bound to its session by its cause and its place
/// among its batch's requests, whatever sessions run at once. The run a request comes to is bound to the request by its
/// cause in turn.
#[derive(Debug, Default)]
pub struct SessionView {
    sessions: BTreeMap<SessionId, SessionState>,
    early_cancels: EarlyCancels,
    in_flight: BTreeMap<Seq, InFlight>,
    binding: BTreeMap<Seq, VecDeque<Binding>>,
}

impl SessionView {
    /// Answers `query` from the sessions as folded so far.
    fn answer(&self, query: &SessionQuery) -> SessionAnswer {
        let answer = match query {
            SessionQuery::BySession(session) => self.sessions.get(session).cloned().map(SessionAnswer::Session),
            SessionQuery::ByRequest(request) => self.in_flight.get(request).and_then(|in_flight| {
                let session = self.sessions.get(&in_flight.session)?.clone();
                Some(SessionAnswer::Request { in_flight: in_flight.clone(), session })
            }),
            SessionQuery::Metrics(session) => {
                self.sessions.get(session).map(|state| SessionAnswer::Metrics(state.metrics()))
            }
        };

        answer.unwrap_or(SessionAnswer::Unknown)
    }

    /// Folds a provider turn's dispatch at `entry`, its request bound to come next in its batch.
    fn turn_dispatched(&mut self, entry: &Entry, dispatched: &LlmTurnDispatched) {
        let Some(state) = self.sessions.get_mut(&dispatched.session) else {
            return;
        };

        let Some(provider) = state.provider() else {
            return;
        };

        if state.turn_dispatched(entry.seq, dispatched) {
            let role = InFlightRole::ProviderTurn { turn_index: dispatched.turn_index };
            let in_flight = InFlight { session: dispatched.session.clone(), role };
            let binding = Binding { in_flight, program: provider };
            self.bind(entry.cause, [binding]);
        }
    }

    /// Folds a tool wave's dispatch at `entry`, its calls' requests bound to come next in its batch, in its calls'
    /// order.
    fn wave_dispatched(&mut self, entry: &Entry, dispatched: &ToolWaveDispatched) {
        let Some(state) = self.sessions.get_mut(&dispatched.session) else {
            return;
        };

        if state.wave_dispatched(dispatched) {
            let mut bindings = VecDeque::new();
            for call in &dispatched.calls {
                let Some(offer) = state.offer(&call.tool_name) else {
                    continue;
                };
                let role =
                    InFlightRole::ToolCall { tool_use_id: call.tool_use_id.clone(), tool_name: call.tool_name.clone() };
                let in_flight = InFlight { session: dispatched.session.clone(), role };
                bindings.push_back(Binding { in_flight, program: offer.program });
            }
            self.bind(entry.cause, bindings);
        }
    }

    /// Folds `requested` at `entry`: the next its batch's reaction bound, when it requests the program bound.
    fn requested(&mut self, entry: &Entry, requested: &Requested) {
        let Cause::Entry(cause) = entry.cause else {
            return;
        };
        let Some(bindings) = self.binding.get_mut(&cause) else {
            return;
        };
        let is_bound = bindings.front().is_some_and(|binding| binding.program == requested.program);
        if !is_bound {
            return;
        }

        let Some(Binding { in_flight, .. }) = bindings.pop_front() else {
            return;
        };
        if bindings.is_empty() {
            self.binding.remove(&cause);
        }
        if let InFlightRole::ToolCall { tool_use_id, .. } = &in_flight.role {
            self.with(&in_flight.session, |state| state.call_requested(tool_use_id, entry.seq));
        }
        self.in_flight.insert(entry.seq, in_flight);
    }

    /// Folds the end at `entry` of a run, as `outcome`, when it ran a tool call a session requested.
    fn finished(&mut self, entry: &Entry, outcome: Terminal) {
        let Cause::Entry(request) = entry.cause else {
            return;
        };
        let Some(InFlight { session, role: InFlightRole::ToolCall { .. } }) = self.in_flight.get(&request) else {
            return;
        };
        let Some(state) = self.sessions.get_mut(session) else {
            return;
        };

        state.call_finished(request, outcome);
    }

    /// Runs `change` on the state of `session`, when it is opened.
    fn with<T>(&mut self, session: &SessionId, change: impl FnOnce(&mut SessionState) -> T) {
        if let Some(state) = self.sessions.get_mut(session) {
            change(state);
        }
    }

    /// Binds `bindings` to the requests of the batch caused by `cause`, which follow.
    fn bind(&mut self, cause: Cause, bindings: impl IntoIterator<Item = Binding>) {
        let Cause::Entry(cause) = cause else {
            return;
        };
        self.binding.entry(cause).or_default().extend(bindings);
    }

    /// Forgets the requests of `session` whose roles `forgotten` holds for: their runs no longer bear on it.
    fn forget(&mut self, session: &SessionId, forgotten: impl Fn(&InFlightRole) -> bool) {
        self.in_flight.retain(|_, in_flight| in_flight.session != *session || !forgotten(&in_flight.role));
    }
}

#[view(
    name = "bloomery.llm.session",
    doc = "Every LLM session's state: its settings, slots, prompt, running tools, and token usage.",
    query = SessionQuery,
    answer = SessionAnswer,
)]
impl SessionView {
    #[query]
    fn query(&self, query: &SessionQuery) -> Result<SessionAnswer, FaultError> {
        Ok(self.answer(query))
    }

    #[on]
    fn session_opened(&mut self, opened: SessionOpened, entry: &Entry) -> Result<(), FaultError> {
        if self.sessions.contains_key(&opened.session) {
            return Ok(());
        }
        let session = opened.session.clone();
        let mut state = SessionState::opened(opened);
        if let Some(cancelled) = self.early_cancels.standing_over(&session, entry.cause) {
            state.cancelled(&cancelled);
        }
        self.sessions.insert(session, state);

        Ok(())
    }

    #[on]
    fn acp_session_bound(&mut self, bound: AcpSessionBound) -> Result<(), FaultError> {
        self.with(&bound.session, |state| state.acp_session_bound(&bound));
        Ok(())
    }

    #[on]
    fn program_bundle_upgraded(&mut self, upgraded: ProgramBundleUpgraded) -> Result<(), FaultError> {
        for state in self.sessions.values_mut() {
            let _ = state.upgrade_program_bundle(upgraded.from, upgraded.to);
        }
        Ok(())
    }

    #[on]
    fn session_slots_added(&mut self, added: SessionSlotsAdded) -> Result<(), FaultError> {
        self.with(&added.session, |state| {
            let _ = state.add_slots(added.slots);
        });
        Ok(())
    }

    #[on]
    fn session_tools_updated(&mut self, updated: SessionToolsUpdated) -> Result<(), FaultError> {
        self.with(&updated.session, |state| state.update_tools(updated.tools));
        Ok(())
    }

    #[on]
    fn user_prompted(&mut self, prompted: UserPrompted, entry: &Entry) -> Result<(), FaultError> {
        self.with(&prompted.session, |state| state.prompted(entry.seq, &prompted));
        Ok(())
    }

    #[on]
    fn retry_requested(&mut self, retry: SessionRetryRequested, entry: &Entry) -> Result<(), FaultError> {
        self.with(&retry.session, |state| state.retry_requested(entry.seq));
        Ok(())
    }

    #[on]
    fn session_cancelled(&mut self, cancelled: SessionCancelled, entry: &Entry) -> Result<(), FaultError> {
        let Some(state) = self.sessions.get_mut(&cancelled.session) else {
            self.early_cancels.keep(entry.seq, cancelled);
            return Ok(());
        };
        state.cancelled(&cancelled);
        self.forget(&cancelled.session, |_| true);

        Ok(())
    }

    #[on]
    fn session_compacted(&mut self, compacted: SessionCompacted) -> Result<(), FaultError> {
        self.with(&compacted.session, |state| state.compacted(&compacted));
        Ok(())
    }

    #[on]
    fn turn_dispatched_event(&mut self, dispatched: LlmTurnDispatched, entry: &Entry) -> Result<(), FaultError> {
        self.turn_dispatched(entry, &dispatched);
        Ok(())
    }

    #[on]
    fn turn_received(&mut self, received: LlmTurnReceived, entry: &Entry) -> Result<(), FaultError> {
        self.with(&received.session, |state| state.turn_received(entry.seq, &received));
        self.forget(&received.session, is_provider_turn);
        Ok(())
    }

    #[on]
    fn session_paused(&mut self, paused: SessionPaused) -> Result<(), FaultError> {
        self.with(&paused.session, |state| state.paused(&paused));
        self.forget(&paused.session, is_provider_turn);
        Ok(())
    }

    #[on]
    fn session_faulted(&mut self, faulted: SessionFaulted) -> Result<(), FaultError> {
        self.with(&faulted.session, |state| state.faulted(&faulted));
        self.forget(&faulted.session, |_| true);
        Ok(())
    }

    #[on]
    fn tool_wave_dispatched(&mut self, dispatched: ToolWaveDispatched, entry: &Entry) -> Result<(), FaultError> {
        self.wave_dispatched(entry, &dispatched);
        Ok(())
    }

    #[on]
    fn tool_call_settled(&mut self, settled: ToolCallSettled, entry: &Entry) -> Result<(), FaultError> {
        let request = self.sessions.get_mut(&settled.session).and_then(|state| state.call_settled(entry.seq, &settled));
        if let Some(request) = request {
            self.in_flight.remove(&request);
        }
        Ok(())
    }

    #[on]
    fn turn_completed(&mut self, completed: TurnCompleted, entry: &Entry) -> Result<(), FaultError> {
        self.with(&completed.session, |state| state.turn_completed(entry.seq, &completed));
        Ok(())
    }

    #[on]
    fn program_requested(&mut self, requested: Requested, entry: &Entry) -> Result<(), FaultError> {
        self.requested(entry, &requested);
        Ok(())
    }

    #[on]
    fn program_transition(&mut self, transition: Transition, entry: &Entry) -> Result<(), FaultError> {
        self.finished(entry, transition.into());
        Ok(())
    }

    #[on]
    fn program_memoized(&mut self, memoized: Memoized, entry: &Entry) -> Result<(), FaultError> {
        self.finished(entry, memoized.into());
        Ok(())
    }

    #[on]
    fn program_fault(&mut self, fault: Fault, entry: &Entry) -> Result<(), FaultError> {
        self.finished(entry, fault.into());
        Ok(())
    }
}

/// Whether `role` is a provider turn's.
const fn is_provider_turn(role: &InFlightRole) -> bool {
    matches!(role, InFlightRole::ProviderTurn { .. })
}

#[cfg(test)]
mod tests {
    use super::{SessionAnswer, SessionQuery, SessionView};
    use crate::event::control::{
        AcpDriver, SessionCancelled, SessionOpened, SessionSlotsAdded, SessionToolsUpdated, UserPrompted,
    };
    use crate::{AgentProfileName, OutputBinding, SessionDriver, SessionId, SlotDecl, SlotName, ToolName, ToolOffer};
    use aethereal_bloomery_journal::{Batch, Blob, Cause, Entry, Journaled, Ref, Seq};
    use aethereal_bloomery_program::{ProgramName, ProgramRef};
    use aethereal_bloomery_reactor::{Subscription, SubscriptionSet, View, ViewFoldStep, ViewQueryReply, ViewRun};
    use aethereal_data::{Budget, Encode, Kind, KindId, Str, from_bytes, text, to_bytes};
    use alloc::collections::BTreeMap;
    use alloc::vec;
    use alloc::vec::Vec;

    fn entry<K: Kind + Encode<Journaled>>(seq: u64, event: &K) -> Entry {
        let mut batch = Batch::new();
        batch.event(event, Cause::Seed).expect("stage event");
        let (_, mut events, _) = batch.into_parts();
        events.remove(0).into_entry(Seq::new(seq), 0)
    }

    fn blob_ref(bytes: &[u8]) -> Ref<Blob> {
        Batch::new().stage(&Blob(bytes.to_vec())).expect("stage blob")
    }

    fn offer(tool_name: &str, program_name: &'static str, bundle: Ref<Blob>, workspace: &SlotName) -> ToolOffer {
        ToolOffer {
            tool_name: ToolName::parse(tool_name).expect("tool name"),
            program: ProgramRef { bundle, name: ProgramName::new(program_name) },
            description: Some(text!("run {tool_name}")),
            input_bindings: BTreeMap::from([(crate::FieldName::parse("tree").expect("field"), workspace.clone())]),
            output_binding: Some(OutputBinding::Fields(BTreeMap::from([(
                crate::FieldName::parse("tree").expect("field"),
                workspace.clone(),
            )]))),
        }
    }

    fn query_session(run: &ViewRun, session: SessionId) -> SessionAnswer {
        let reply = run.query(&to_bytes(&SessionQuery::BySession(session)).expect("encode query"));
        let ViewQueryReply::Answer { payload, .. } = reply else {
            panic!("expected view answer: {reply:?}");
        };
        from_bytes::<SessionAnswer>(&payload, &mut Budget::new(1 << 20)).expect("decode answer")
    }

    #[test]
    fn session_view_folds_session_tools_updated_preserving_state_and_ignoring_unknown_or_ended() {
        // Catches `SessionToolsUpdated` clobbering system prompt, slots, driver, or messages, faulting on an unknown
        // session, or mutating a cancelled session.
        let sid = SessionId::parse("desk-1").expect("session id");
        let closed_sid = SessionId::parse("desk-closed").expect("session id");
        let unknown_sid = SessionId::parse("desk-unknown").expect("session id");
        let workspace = SlotName::parse("workspace").expect("slot");
        let owned_branch = SlotName::parse("owned_branch").expect("slot");
        let bundle_v1 = blob_ref(b"bundle-v1");
        let bundle_v2 = blob_ref(b"bundle-v2");
        let ws_blob = blob_ref(b"workspace-tree");
        let branch_blob = blob_ref(b"branch-meta");

        let slots = BTreeMap::from([
            (workspace.clone(), SlotDecl::Filled(ws_blob.erase())),
            (owned_branch.clone(), SlotDecl::Filled(branch_blob.erase())),
        ]);
        let initial_tools = vec![offer("read_file", "bloomery.tree.read_file", bundle_v1, &workspace)];
        let upgraded_tools = vec![
            offer("read_file", "bloomery.tree.read_file", bundle_v2, &workspace),
            offer("sync_branch", "bloomery.sync_branch", bundle_v2, &workspace),
        ];

        let opened = SessionOpened {
            session: sid.clone(),
            driver: SessionDriver::Acp(AcpDriver {
                agent: AgentProfileName::parse("agy").expect("profile"),
                model: Some(text!("claude-opus")),
                mode: Some(text!("code")),
                external_session_id: None,
            }),
            system: text!("stable system prompt"),
            tools: initial_tools.clone(),
            slots: slots.clone(),
            max_tool_result_bytes: 8_192,
        };
        let closed_opened = SessionOpened { session: closed_sid.clone(), ..opened.clone() };

        let mut run = ViewRun::new::<SessionView>();
        let events: Vec<Entry> = vec![
            entry(1, &opened),
            entry(2, &UserPrompted { session: sid.clone(), content: text!("hello"), attachments: Vec::new() }),
            entry(3, &closed_opened),
            entry(4, &SessionCancelled { session: closed_sid.clone(), reason: text!("done") }),
            entry(5, &SessionToolsUpdated { session: sid.clone(), tools: upgraded_tools.clone() }),
            entry(6, &SessionToolsUpdated { session: closed_sid.clone(), tools: upgraded_tools.clone() }),
            entry(7, &SessionToolsUpdated { session: unknown_sid.clone(), tools: upgraded_tools.clone() }),
        ];
        assert_eq!(run.fold_batch(events), ViewFoldStep::Done);

        let SessionAnswer::Session(state) = query_session(&run, sid) else {
            panic!("expected open session");
        };
        assert_eq!(state.config().tools, upgraded_tools);
        assert_eq!(state.config().system, Str::from_static("stable system prompt"));
        assert_eq!(state.config().driver, opened.driver);
        assert_eq!(state.filled_slots().get(&workspace).copied(), Some(ws_blob.erase()));
        assert_eq!(state.filled_slots().get(&owned_branch).copied(), Some(branch_blob.erase()));
        assert_eq!(state.messages().len(), 1);

        let SessionAnswer::Session(closed_state) = query_session(&run, closed_sid) else {
            panic!("expected cancelled session");
        };
        assert_eq!(closed_state.config().tools, initial_tools);

        assert!(matches!(query_session(&run, unknown_sid), SessionAnswer::Unknown));
        assert!(
            <SessionView as View>::Subscribes::SUBSCRIPTIONS.contains(&Subscription::Event(SessionToolsUpdated::KEY))
        );
        let _ = KindId::of::<SessionToolsUpdated>();
    }

    #[test]
    fn session_view_folds_session_slots_added_idempotently_without_clobbering_existing_or_ended() {
        // Catches `SessionSlotsAdded` clobbering an existing slot value, failing to expose the newly added slot on both
        // `slots()` and `config().slots`, faulting on an unknown session, or mutating a cancelled session.
        let sid = SessionId::parse("desk-legacy").expect("session id");
        let closed_sid = SessionId::parse("desk-closed").expect("session id");
        let unknown_sid = SessionId::parse("desk-unknown").expect("session id");
        let workspace = SlotName::parse("workspace").expect("slot");
        let owned_branch = SlotName::parse("owned_branch").expect("slot");
        let ws_initial = blob_ref(b"workspace-tree-initial");
        let ws_overwrite_attempt = blob_ref(b"workspace-tree-clobber");
        let branch_blob = blob_ref(b"owned-branch-v1");
        let branch_blob_v2 = blob_ref(b"owned-branch-v2");
        let bundle = blob_ref(b"bundle-v1");

        let opened = SessionOpened {
            session: sid.clone(),
            driver: SessionDriver::Acp(AcpDriver {
                agent: AgentProfileName::parse("agy").expect("profile"),
                model: None,
                mode: None,
                external_session_id: None,
            }),
            system: text!("stable system prompt"),
            tools: vec![offer("read_file", "bloomery.tree.read_file", bundle, &workspace)],
            slots: BTreeMap::from([(workspace.clone(), SlotDecl::Filled(ws_initial.erase()))]),
            max_tool_result_bytes: 8_192,
        };
        let closed_opened = SessionOpened { session: closed_sid.clone(), ..opened.clone() };

        let first_add = BTreeMap::from([
            (workspace.clone(), SlotDecl::Filled(ws_overwrite_attempt.erase())),
            (owned_branch.clone(), SlotDecl::Filled(branch_blob.erase())),
        ]);
        let duplicate_add = BTreeMap::from([(owned_branch.clone(), SlotDecl::Filled(branch_blob_v2.erase()))]);

        let mut run = ViewRun::new::<SessionView>();
        let events: Vec<Entry> = vec![
            entry(1, &opened),
            entry(2, &closed_opened),
            entry(3, &SessionCancelled { session: closed_sid.clone(), reason: text!("done") }),
            entry(4, &SessionSlotsAdded { session: sid.clone(), slots: first_add.clone() }),
            entry(5, &SessionSlotsAdded { session: sid.clone(), slots: duplicate_add }),
            entry(6, &SessionSlotsAdded { session: closed_sid.clone(), slots: first_add.clone() }),
            entry(7, &SessionSlotsAdded { session: unknown_sid.clone(), slots: first_add }),
        ];
        assert_eq!(run.fold_batch(events), ViewFoldStep::Done);

        let SessionAnswer::Session(state) = query_session(&run, sid) else {
            panic!("expected open session");
        };
        assert_eq!(
            state.filled_slots().get(&workspace).copied(),
            Some(ws_initial.erase()),
            "existing workspace slot must never be clobbered"
        );
        assert_eq!(
            state.filled_slots().get(&owned_branch).copied(),
            Some(branch_blob.erase()),
            "missing owned_branch slot must be backfilled and subsequent adds must be idempotent"
        );
        assert_eq!(state.config().slots.get(&workspace), Some(&SlotDecl::Filled(ws_initial.erase())));
        assert_eq!(state.config().slots.get(&owned_branch), Some(&SlotDecl::Filled(branch_blob.erase())));

        let SessionAnswer::Session(closed_state) = query_session(&run, closed_sid) else {
            panic!("expected cancelled session");
        };
        assert!(!closed_state.slots().contains_key(&owned_branch));

        assert!(matches!(query_session(&run, unknown_sid), SessionAnswer::Unknown));
        assert!(
            <SessionView as View>::Subscribes::SUBSCRIPTIONS.contains(&Subscription::Event(SessionSlotsAdded::KEY))
        );
        let _ = KindId::of::<SessionSlotsAdded>();
    }
}
