//! `SessionView`: every session's state, folded from its typed events and the requests and runs that bind to them
//! (ADR-0069, §6).

use super::state::{SessionMetrics, SessionState, Terminal};
use crate::event::control::{SessionCancelled, SessionCompacted, SessionOpened, SessionRetryRequested, UserPrompted};
use crate::event::progress::{
    LlmTurnDispatched, LlmTurnReceived, SessionFaulted, SessionPaused, ToolCallSettled, ToolWaveDispatched,
    TurnCompleted,
};
use crate::{SessionId, ToolName};
use aethereal_data::{Decode, Kind, KindId, KindKey, Plain, Str};
use aethereal_mobius_journal::{Cause, Entry, Journaled, Seq};
use aethereal_mobius_program::{Fault, FaultError, Memoized, ProgramRef, Requested, Transition, decode};
use aethereal_mobius_reactor::{Event, View, ViewEnv, ViewName};
use alloc::collections::{BTreeMap, VecDeque};
use alloc::format;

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
#[kind(name = "mobius.llm.in_flight")]
pub struct InFlight {
    /// The session.
    pub session: SessionId,
    /// What it runs.
    pub role: InFlightRole,
}

/// What [`SessionView`] is asked.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "mobius.llm.session_query")]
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
#[kind(name = "mobius.llm.session_answer")]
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

/// Every session's state, folded purely from the typed `mobius.llm.*` events and the requests, runs, reuses, and faults
/// of programs (ADR-0069, §6): it reads no artifact, so it never meets a bundle or a tool's erased bytes.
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

    /// Folds `entry`.
    fn apply(&mut self, entry: &Entry) -> Result<(), FaultError> {
        let at = entry.seq;
        let key = entry.kind_key;
        if key == SessionOpened::KEY {
            let opened = decoded::<SessionOpened>(entry)?;
            self.sessions.entry(opened.session.clone()).or_insert_with(|| SessionState::opened(opened));
        } else if key == UserPrompted::KEY {
            let prompted = decoded::<UserPrompted>(entry)?;
            self.with(&prompted.session, |state| state.prompted(at, &prompted));
        } else if key == SessionRetryRequested::KEY {
            let retry = decoded::<SessionRetryRequested>(entry)?;
            self.with(&retry.session, |state| state.retry_requested(at));
        } else if key == SessionCancelled::KEY {
            let cancelled = decoded::<SessionCancelled>(entry)?;
            self.with(&cancelled.session, |state| state.cancelled(&cancelled));
            self.forget(&cancelled.session, |_| true);
        } else if key == SessionCompacted::KEY {
            let compacted = decoded::<SessionCompacted>(entry)?;
            self.with(&compacted.session, |state| state.compacted(&compacted));
        } else if key == LlmTurnDispatched::KEY {
            self.turn_dispatched(entry)?;
        } else if key == LlmTurnReceived::KEY {
            let received = decoded::<LlmTurnReceived>(entry)?;
            self.with(&received.session, |state| state.turn_received(at, &received));
            self.forget(&received.session, is_provider_turn);
        } else if key == SessionPaused::KEY {
            let paused = decoded::<SessionPaused>(entry)?;
            self.with(&paused.session, |state| state.paused(&paused));
            self.forget(&paused.session, is_provider_turn);
        } else if key == SessionFaulted::KEY {
            let faulted = decoded::<SessionFaulted>(entry)?;
            self.with(&faulted.session, |state| state.faulted(&faulted));
            self.forget(&faulted.session, |_| true);
        } else if key == ToolWaveDispatched::KEY {
            self.wave_dispatched(entry)?;
        } else if key == ToolCallSettled::KEY {
            let settled = decoded::<ToolCallSettled>(entry)?;
            let request = self.sessions.get_mut(&settled.session).and_then(|state| state.call_settled(&settled));
            if let Some(request) = request {
                self.in_flight.remove(&request);
            }
        } else if key == TurnCompleted::KEY {
            let completed = decoded::<TurnCompleted>(entry)?;
            self.with(&completed.session, |state| state.turn_completed(&completed));
        } else if key == Requested::KEY {
            self.requested(entry)?;
        } else if is_run_end(key) {
            self.finished(entry)?;
        }

        Ok(())
    }

    /// Folds a provider turn's dispatch, its request bound to come next in its batch.
    fn turn_dispatched(&mut self, entry: &Entry) -> Result<(), FaultError> {
        let dispatched = decoded::<LlmTurnDispatched>(entry)?;
        let Some(state) = self.sessions.get_mut(&dispatched.session) else {
            return Ok(());
        };

        if state.turn_dispatched(entry.seq, &dispatched) {
            let role = InFlightRole::ProviderTurn { turn_index: dispatched.turn_index };
            let in_flight = InFlight { session: dispatched.session.clone(), role };
            let binding = Binding { in_flight, program: state.provider() };
            self.bind(entry.cause, [binding]);
        }

        Ok(())
    }

    /// Folds a tool wave's dispatch, its calls' requests bound to come next in its batch, in its calls' order.
    fn wave_dispatched(&mut self, entry: &Entry) -> Result<(), FaultError> {
        let dispatched = decoded::<ToolWaveDispatched>(entry)?;
        let Some(state) = self.sessions.get_mut(&dispatched.session) else {
            return Ok(());
        };

        if state.wave_dispatched(&dispatched) {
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

        Ok(())
    }

    /// Folds a request: the next its batch's reaction bound, when it requests the program bound.
    fn requested(&mut self, entry: &Entry) -> Result<(), FaultError> {
        let Cause::Entry(cause) = entry.cause else {
            return Ok(());
        };
        let Some(bindings) = self.binding.get_mut(&cause) else {
            return Ok(());
        };
        let requested = decoded::<Requested>(entry)?;
        let is_bound = bindings.front().is_some_and(|binding| binding.program == requested.program);
        if !is_bound {
            return Ok(());
        }

        let Some(Binding { in_flight, .. }) = bindings.pop_front() else {
            return Ok(());
        };
        if bindings.is_empty() {
            self.binding.remove(&cause);
        }
        if let InFlightRole::ToolCall { tool_use_id, .. } = &in_flight.role {
            self.with(&in_flight.session, |state| state.call_requested(tool_use_id, entry.seq));
        }
        self.in_flight.insert(entry.seq, in_flight);

        Ok(())
    }

    /// Folds the end of a run, when it ran a tool call a session requested.
    fn finished(&mut self, entry: &Entry) -> Result<(), FaultError> {
        let Cause::Entry(request) = entry.cause else {
            return Ok(());
        };
        let Some(InFlight { session, role: InFlightRole::ToolCall { .. } }) = self.in_flight.get(&request) else {
            return Ok(());
        };
        let Some(state) = self.sessions.get_mut(session) else {
            return Ok(());
        };

        let outcome = terminal(entry)?;
        state.call_finished(request, outcome);

        Ok(())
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
    const NAME: ViewName = ViewName::new("mobius.llm.session");
    const DOC: &'static str = "Every LLM session's state: its settings, slots, prompt, running tools, and token usage.";

    type Subscribes = (
        Event<SessionOpened>,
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

    async fn fold(&mut self, entry: &Entry, _: &mut ViewEnv) -> Result<(), FaultError> {
        self.apply(entry)
    }

    fn query(&self, query: &SessionQuery) -> Result<SessionAnswer, FaultError> {
        Ok(self.answer(query))
    }
}

/// Whether `key` is the kind of an entry a run ends with: a transition, a reuse, or a fault.
fn is_run_end(key: KindKey) -> bool {
    [Transition::KEY, Memoized::KEY, Fault::KEY].contains(&key)
}

/// Whether `role` is a provider turn's.
const fn is_provider_turn(role: &InFlightRole) -> bool {
    matches!(role, InFlightRole::ProviderTurn { .. })
}

/// The event `K` of `entry`, which must be of `K`'s layout.
pub(super) fn decoded<K: Kind + Decode<Journaled>>(entry: &Entry) -> Result<K, FaultError> {
    if entry.kind_id != KindId::of::<K>() {
        return Err(FaultError::new(format!("an entry of {} is of another layout", K::NAME)));
    }

    decode(&entry.payload).map_err(|error| FaultError::new(format!("an entry of {} does not read: {error}", K::NAME)))
}

/// How the run `entry` ends came out: a transition's or a reuse's result, or a fault's detail.
pub(super) fn terminal(entry: &Entry) -> Result<Terminal, FaultError> {
    let key = entry.kind_key;
    if key == Transition::KEY {
        return Ok(Terminal::Result(decoded::<Transition>(entry)?.result));
    }
    if key == Memoized::KEY {
        return Ok(Terminal::Result(decoded::<Memoized>(entry)?.result));
    }

    let fault = decoded::<Fault>(entry)?;

    Ok(Terminal::Fault(Str::from_owned(fault.detail)))
}
