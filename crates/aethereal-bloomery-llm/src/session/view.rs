//! `SessionView`: every session's state, folded from its typed events and the requests and runs that bind to them
//! (ADR-0069, §6).

use super::state::{SessionMetrics, SessionState, Terminal};
use crate::event::control::{
    AcpSessionBound, SessionCancelled, SessionCompacted, SessionOpened, SessionRetryRequested, UserPrompted,
};
use crate::event::progress::{
    LlmTurnDispatched, LlmTurnReceived, SessionFaulted, SessionPaused, ToolCallSettled, ToolWaveDispatched,
    TurnCompleted,
};
use crate::{SessionId, ToolName};
use aethereal_bloomery_journal::{Cause, Entry, Seq};
use aethereal_bloomery_program::{Fault, FaultError, Memoized, ProgramRef, Requested, Transition};
use aethereal_bloomery_reactor::{Event, OnFold, View, ViewEnv, ViewName, dispatch_fold};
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

impl View for SessionView {
    const NAME: ViewName = ViewName::new("bloomery.llm.session");
    const DOC: &'static str = "Every LLM session's state: its settings, slots, prompt, running tools, and token usage.";

    type Subscribes = (
        Event<SessionOpened>,
        Event<AcpSessionBound>,
        Event<UserPrompted>,
        Event<SessionRetryRequested>,
        Event<SessionCancelled>,
        Event<SessionCompacted>,
        Event<LlmTurnDispatched>,
        Event<LlmTurnReceived>,
        Event<SessionPaused>,
        Event<SessionFaulted>,
        Event<ToolWaveDispatched>,
        Event<ToolCallSettled>,
        Event<TurnCompleted>,
        Event<Requested>,
        Event<Transition>,
        Event<Memoized>,
        Event<Fault>,
    );

    type Query = SessionQuery;
    type Answer = SessionAnswer;

    async fn fold(&mut self, entry: &Entry, env: &mut ViewEnv) -> Result<(), FaultError> {
        dispatch_fold(self, entry, env).await
    }

    fn query(&self, query: &SessionQuery) -> Result<SessionAnswer, FaultError> {
        Ok(self.answer(query))
    }
}

impl OnFold<Event<SessionOpened>> for SessionView {
    async fn on(&mut self, _: &Entry, opened: SessionOpened, _: &mut ViewEnv) -> Result<(), FaultError> {
        self.sessions.entry(opened.session.clone()).or_insert_with(|| SessionState::opened(opened));
        Ok(())
    }
}

impl OnFold<Event<AcpSessionBound>> for SessionView {
    async fn on(&mut self, _: &Entry, bound: AcpSessionBound, _: &mut ViewEnv) -> Result<(), FaultError> {
        self.with(&bound.session, |state| state.acp_session_bound(&bound));
        Ok(())
    }
}

impl OnFold<Event<UserPrompted>> for SessionView {
    async fn on(&mut self, entry: &Entry, prompted: UserPrompted, _: &mut ViewEnv) -> Result<(), FaultError> {
        self.with(&prompted.session, |state| state.prompted(entry.seq, &prompted));
        Ok(())
    }
}

impl OnFold<Event<SessionRetryRequested>> for SessionView {
    async fn on(&mut self, entry: &Entry, retry: SessionRetryRequested, _: &mut ViewEnv) -> Result<(), FaultError> {
        self.with(&retry.session, |state| state.retry_requested(entry.seq));
        Ok(())
    }
}

impl OnFold<Event<SessionCancelled>> for SessionView {
    async fn on(&mut self, _: &Entry, cancelled: SessionCancelled, _: &mut ViewEnv) -> Result<(), FaultError> {
        self.with(&cancelled.session, |state| state.cancelled(&cancelled));
        self.forget(&cancelled.session, |_| true);
        Ok(())
    }
}

impl OnFold<Event<SessionCompacted>> for SessionView {
    async fn on(&mut self, _: &Entry, compacted: SessionCompacted, _: &mut ViewEnv) -> Result<(), FaultError> {
        self.with(&compacted.session, |state| state.compacted(&compacted));
        Ok(())
    }
}

impl OnFold<Event<LlmTurnDispatched>> for SessionView {
    async fn on(&mut self, entry: &Entry, dispatched: LlmTurnDispatched, _: &mut ViewEnv) -> Result<(), FaultError> {
        self.turn_dispatched(entry, &dispatched);
        Ok(())
    }
}

impl OnFold<Event<LlmTurnReceived>> for SessionView {
    async fn on(&mut self, entry: &Entry, received: LlmTurnReceived, _: &mut ViewEnv) -> Result<(), FaultError> {
        self.with(&received.session, |state| state.turn_received(entry.seq, &received));
        self.forget(&received.session, is_provider_turn);
        Ok(())
    }
}

impl OnFold<Event<SessionPaused>> for SessionView {
    async fn on(&mut self, _: &Entry, paused: SessionPaused, _: &mut ViewEnv) -> Result<(), FaultError> {
        self.with(&paused.session, |state| state.paused(&paused));
        self.forget(&paused.session, is_provider_turn);
        Ok(())
    }
}

impl OnFold<Event<SessionFaulted>> for SessionView {
    async fn on(&mut self, _: &Entry, faulted: SessionFaulted, _: &mut ViewEnv) -> Result<(), FaultError> {
        self.with(&faulted.session, |state| state.faulted(&faulted));
        self.forget(&faulted.session, |_| true);
        Ok(())
    }
}

impl OnFold<Event<ToolWaveDispatched>> for SessionView {
    async fn on(&mut self, entry: &Entry, dispatched: ToolWaveDispatched, _: &mut ViewEnv) -> Result<(), FaultError> {
        self.wave_dispatched(entry, &dispatched);
        Ok(())
    }
}

impl OnFold<Event<ToolCallSettled>> for SessionView {
    async fn on(&mut self, entry: &Entry, settled: ToolCallSettled, _: &mut ViewEnv) -> Result<(), FaultError> {
        let request = self.sessions.get_mut(&settled.session).and_then(|state| state.call_settled(entry.seq, &settled));
        if let Some(request) = request {
            self.in_flight.remove(&request);
        }
        Ok(())
    }
}

impl OnFold<Event<TurnCompleted>> for SessionView {
    async fn on(&mut self, entry: &Entry, completed: TurnCompleted, _: &mut ViewEnv) -> Result<(), FaultError> {
        self.with(&completed.session, |state| state.turn_completed(entry.seq, &completed));
        Ok(())
    }
}

impl OnFold<Event<Requested>> for SessionView {
    async fn on(&mut self, entry: &Entry, requested: Requested, _: &mut ViewEnv) -> Result<(), FaultError> {
        self.requested(entry, &requested);
        Ok(())
    }
}

impl OnFold<Event<Transition>> for SessionView {
    async fn on(&mut self, entry: &Entry, transition: Transition, _: &mut ViewEnv) -> Result<(), FaultError> {
        self.finished(entry, transition.into());
        Ok(())
    }
}

impl OnFold<Event<Memoized>> for SessionView {
    async fn on(&mut self, entry: &Entry, memoized: Memoized, _: &mut ViewEnv) -> Result<(), FaultError> {
        self.finished(entry, memoized.into());
        Ok(())
    }
}

impl OnFold<Event<Fault>> for SessionView {
    async fn on(&mut self, entry: &Entry, fault: Fault, _: &mut ViewEnv) -> Result<(), FaultError> {
        self.finished(entry, fault.into());
        Ok(())
    }
}

/// Whether `role` is a provider turn's.
const fn is_provider_turn(role: &InFlightRole) -> bool {
    matches!(role, InFlightRole::ProviderTurn { .. })
}
