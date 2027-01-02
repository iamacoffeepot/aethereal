//! One session's state, folded from its events (ADR-0069, §6): what [`SessionView`](super::SessionView) keeps of each
//! session and answers with, and what [`SessionReactor`](super::SessionReactor) applies the events it emits to, so
//! what it decides next is what the view will hold once they are committed.
//!
//! A session a provider program drives moves through its provider's turns and its tools' waves. One an external agent
//! drives runs each prompt as one external turn, which its host records as tool calls settled and the turn completed;
//! every other progress event is the provider loop's, and finds it in no phase that takes it.

use crate::contract::content::{ContentBlock, MediaRef, Message, Role};
use crate::contract::usage::TokenUsage;
use crate::event::control::{AcpSessionBound, SessionCancelled, SessionCompacted, SessionOpened, UserPrompted};
use crate::event::progress::{
    LlmTurnDispatched, LlmTurnReceived, PauseReason, SessionFaulted, SessionPaused, ToolCallInput, ToolCallSettled,
    ToolWaveDispatched, TurnCompleted,
};
use crate::ids::ExternalSessionId;
use crate::{ProgramDriver, SessionDriver, SlotDecl, SlotName, ToolName, ToolOffer, plan_waves};
use aethereal_bloomery_journal::{Blob, ErasedRef, Ref, Seq};
use aethereal_bloomery_program::{Fault, Memoized, ProgramRef, Transition};
use aethereal_data::{Json, Plain, Str};
use alloc::collections::BTreeMap;
use alloc::vec::Vec;
use core::mem;

/// What a call the model made but no tool answered is told, when a turn limit leaves it unrun.
const NOT_RUN: &str = "not run: the prompt reached the most turns the session allows";
/// What a call is told that has no result when its turn's results are gathered, which a session's own events never
/// leave: the message is whole either way.
const NO_RESULT: &str = "the call has no result";

/// What a session is doing.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.llm.session_status")]
pub enum SessionStatus {
    /// Nothing: it waits for a prompt.
    Idle,
    /// A prompt or a retry was taken at `trigger`, and the reaction to that entry asks the provider for the turn.
    Dispatching {
        /// The turn it asks for.
        turn_index: u32,
        /// The entry whose reaction asks.
        trigger: Seq,
    },
    /// The provider was asked for a turn and has not yet answered.
    WaitingProvider {
        /// The turn.
        turn_index: u32,
    },
    /// The tools a turn called are running, a wave at a time.
    RunningTools {
        /// The turn.
        turn_index: u32,
        /// The wave running.
        wave_index: u32,
    },
    /// The prompt taken at `trigger` is with the external agent driving the session, whose host records its tool calls
    /// and its end.
    RunningExternal {
        /// The prompt's entry.
        trigger: Seq,
    },
    /// The provider refused for now: it waits for a retry or a compaction.
    Paused(PauseReason),
    /// It was cancelled, and runs nothing more.
    Cancelled {
        /// Why.
        reason: Str,
    },
    /// It failed, and runs nothing more.
    Faulted {
        /// What went wrong.
        detail: Str,
    },
}

/// A call the model made, as its message holds it.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
pub struct ToolUse {
    /// The provider's identifier for the call.
    pub id: Str,
    /// The tool called.
    pub name: ToolName,
    /// The arguments.
    pub input: Json,
}

/// How a tool call's run ended, as its terminal entry says.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
pub enum Terminal {
    /// It made this result, run now or reused.
    Result(ErasedRef),
    /// It failed, saying this.
    Fault(Str),
}

impl From<Transition> for Terminal {
    fn from(transition: Transition) -> Self {
        Self::Result(transition.result)
    }
}

impl From<Memoized> for Terminal {
    fn from(memoized: Memoized) -> Self {
        Self::Result(memoized.result)
    }
}

impl From<Fault> for Terminal {
    fn from(fault: Fault) -> Self {
        Self::Fault(fault.detail)
    }
}

/// Where a call of the running wave stands.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
pub enum CallState {
    /// Its request is in the batch that dispatched its wave, not yet folded.
    Dispatched,
    /// Its request is the entry at `request`, and it runs.
    Running {
        /// The request's entry.
        request: Seq,
    },
    /// Its run ended.
    Finished {
        /// The request's entry.
        request: Seq,
        /// How.
        outcome: Terminal,
    },
}

/// A call the running wave requested.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
pub struct WaveCall {
    /// Its place among the turn's calls.
    pub index: u32,
    /// The provider's identifier for it.
    pub tool_use_id: Str,
    /// The tool it calls.
    pub tool_name: ToolName,
    /// Where it stands.
    pub state: CallState,
}

impl WaveCall {
    /// How its run ended: none while it runs.
    #[must_use]
    pub const fn outcome(&self) -> Option<&Terminal> {
        match &self.state {
            CallState::Finished { outcome, .. } => Some(outcome),
            CallState::Dispatched | CallState::Running { .. } => None,
        }
    }

    /// Whether it is the call requested at `request`.
    fn requested_at(&self, request: Seq) -> bool {
        match self.state {
            CallState::Running { request: at } | CallState::Finished { request: at, .. } => at == request,
            CallState::Dispatched => false,
        }
    }
}

/// What the model is shown of a call: its result's text and media, or why it failed.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
pub struct ToolOutcome {
    /// The text.
    pub content: Str,
    /// Media the tool made.
    pub attachments: Vec<MediaRef>,
    /// Whether the call failed.
    pub is_error: bool,
}

impl ToolOutcome {
    /// A failure, told as `content`.
    #[must_use]
    pub fn error(content: Str) -> Self {
        Self { content, attachments: Vec::new(), is_error: true }
    }

    /// The result block answering the call `tool_use_id`.
    fn block(&self, tool_use_id: Str) -> ContentBlock {
        ContentBlock::ToolResult {
            tool_use_id,
            content: self.content.clone(),
            attachments: self.attachments.clone(),
            is_error: self.is_error,
        }
    }
}

/// The tools one turn called, run in the waves [`plan_waves`] made of them.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
pub struct ToolRound {
    turn_index: u32,
    uses: Vec<ToolUse>,
    waves: Vec<Vec<u32>>,
    wave_index: u32,
    calls: Vec<WaveCall>,
    results: BTreeMap<u32, ToolOutcome>,
}

impl ToolRound {
    /// The round of the calls `uses` of the turn `turn_index`, planned over `offers`, before any wave runs.
    fn planned(turn_index: u32, uses: Vec<ToolUse>, offers: &[ToolOffer]) -> Self {
        let waves = plan_waves(uses.iter().map(|call| &call.name), offers)
            .iter()
            .map(|wave| wave.indices().filter_map(|index| u32::try_from(index).ok()).collect())
            .collect();

        Self { turn_index, uses, waves, wave_index: 0, calls: Vec::new(), results: BTreeMap::new() }
    }

    /// The turn whose calls these are.
    #[must_use]
    pub const fn turn_index(&self) -> u32 {
        self.turn_index
    }

    /// The calls, as the model wrote them.
    #[must_use]
    pub fn uses(&self) -> &[ToolUse] {
        &self.uses
    }

    /// The call at `index` among the turn's calls.
    #[must_use]
    pub fn use_at(&self, index: u32) -> Option<&ToolUse> {
        self.uses.get(usize::try_from(index).ok()?)
    }

    /// The places of the calls of the wave `wave_index`: none past the last wave.
    #[must_use]
    pub fn wave(&self, wave_index: u32) -> Option<&[u32]> {
        self.waves.get(usize::try_from(wave_index).ok()?).map(Vec::as_slice)
    }

    /// The wave running, or last run.
    #[must_use]
    pub const fn wave_index(&self) -> u32 {
        self.wave_index
    }

    /// The calls the running wave requested.
    #[must_use]
    pub fn calls(&self) -> &[WaveCall] {
        &self.calls
    }

    /// The call of the running wave requested at `request`.
    #[must_use]
    pub fn call_requested_at(&self, request: Seq) -> Option<&WaveCall> {
        self.calls.iter().find(|call| call.requested_at(request))
    }

    /// Whether every call the running wave requested has finished.
    #[must_use]
    pub fn is_wave_finished(&self) -> bool {
        self.calls.iter().all(|call| call.outcome().is_some())
    }

    /// Whether the call at `index` has settled, or was answered as it was dispatched.
    #[must_use]
    pub fn is_settled(&self, index: u32) -> bool {
        self.results.contains_key(&index)
    }

    /// The result blocks answering every call, in the order the model wrote them: a call with no result is told
    /// `missing`, as an error.
    fn result_blocks(&self, missing: &'static str) -> Vec<ContentBlock> {
        (0..)
            .zip(&self.uses)
            .map(|(index, call)| {
                let missed = || ToolOutcome::error(Str::from_static(missing));
                self.results.get(&index).cloned().unwrap_or_else(missed).block(call.id.clone())
            })
            .collect()
    }

    /// The place of the first call of the running wave identified as `tool_use_id` among `candidates` that has not
    /// settled.
    fn unsettled(&self, tool_use_id: &str, mut candidates: impl Iterator<Item = u32>) -> Option<u32> {
        candidates.find(|&index| {
            let is_named = self.use_at(index).is_some_and(|call| *call.id == *tool_use_id);

            is_named && !self.is_settled(index)
        })
    }
}

/// The last turn the provider answered, as far as metrics go.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
enum LastTurn {
    /// No turn has been answered.
    NotYet,
    /// A turn was answered, reporting these tokens when the provider reported them.
    Received(Option<TokenUsage>),
}

/// What the session is doing, with what it needs to go on.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
enum Phase {
    Idle,
    Dispatching { turn_index: u32, trigger: Seq },
    WaitingProvider { turn_index: u32 },
    RunningTools(ToolRound),
    RunningExternal { trigger: Seq },
    Paused(PauseReason),
    Cancelled { reason: Str },
    Faulted { detail: Str },
}

/// A message of the prompt, with the entry that added it, so a compaction through an entry replaces what it covers.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
struct Said {
    at: Seq,
    message: Message,
}

/// A session's cumulative and last turn's token usage.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.llm.session_metrics")]
pub struct SessionMetrics {
    /// The tokens of every turn answered.
    pub usage: TokenUsage,
    /// The tokens of the last turn answered: none before any, or when the provider did not report them.
    pub last_turn_usage: Option<TokenUsage>,
    /// The turns answered.
    pub turns_completed: u32,
    /// The share of every turn's prompt read from the cache, in thousandths: none before any prompt token.
    pub cache_hit_ratio_millis: Option<u16>,
    /// The share of the last turn's prompt read from the cache, in thousandths: none when it has no usage.
    pub last_turn_cache_hit_ratio_millis: Option<u16>,
}

/// One session, as its events made it.
/// Whether an external ACP provider session identifier has been bound to a Bloomery session.
#[derive(Debug, Clone, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.llm.bound_external_session")]
enum BoundExternalSession {
    #[default]
    Unbound,
    Bound(ExternalSessionId),
}

#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.llm.session_state")]
pub struct SessionState {
    opened: SessionOpened,
    phase: Phase,
    bound_external_session: BoundExternalSession,
    slots: BTreeMap<SlotName, SlotDecl>,
    prompt: Vec<Said>,
    unanswered: Vec<ContentBlock>,
    turns_in_prompt: u32,
    turns_completed: u32,
    usage: TokenUsage,
    last_turn: LastTurn,
}

impl SessionState {
    /// The session `opened` opens, idle, its slots as declared.
    #[must_use]
    pub fn opened(opened: SessionOpened) -> Self {
        let slots = opened.slots.clone();
        let bound_external_session = match &opened.driver {
            SessionDriver::Acp(acp) => acp
                .external_session_id
                .as_deref()
                .and_then(|raw| ExternalSessionId::parse(raw).ok())
                .map_or(BoundExternalSession::Unbound, BoundExternalSession::Bound),
            SessionDriver::Program(_) => BoundExternalSession::Unbound,
        };

        Self {
            opened,
            phase: Phase::Idle,
            bound_external_session,
            slots,
            prompt: Vec::new(),
            unanswered: Vec::new(),
            turns_in_prompt: 0,
            turns_completed: 0,
            usage: TokenUsage::default(),
            last_turn: LastTurn::NotYet,
        }
    }

    /// What it was opened with: its slots as they began.
    #[must_use]
    pub const fn config(&self) -> &SessionOpened {
        &self.opened
    }

    /// Rewrites any tool or provider program bundle reference matching `from` to `to` after a host release upgrade.
    pub fn upgrade_program_bundle(&mut self, from: Ref<Blob>, to: Ref<Blob>) -> bool {
        let mut changed = false;
        for offer in &mut self.opened.tools {
            if offer.program.bundle == from {
                offer.program.bundle = to;
                changed = true;
            }
        }
        if let SessionDriver::Program(driver) = &mut self.opened.driver {
            if driver.provider.bundle == from {
                driver.provider.bundle = to;
                changed = true;
            }
        }
        changed
    }

    /// Replaces the offered tool list of an open session, leaving its driver, system prompt, slots, and transcript
    /// untouched. Ended sessions ignore tool updates.
    pub fn update_tools(&mut self, tools: Vec<ToolOffer>) {
        if self.is_ended() {
            return;
        }
        self.opened.tools = tools;
    }

    /// Merges newly declared slots into an open session without clobbering any slot already present. Ended sessions
    /// ignore slot additions. Returns `true` when at least one new slot was inserted.
    pub fn add_slots(&mut self, slots: BTreeMap<SlotName, SlotDecl>) -> bool {
        if self.is_ended() {
            return false;
        }
        let mut changed = false;
        for (name, decl) in slots {
            if !self.slots.contains_key(&name) {
                self.opened.slots.entry(name.clone()).or_insert(decl);
                self.slots.insert(name, decl);
                changed = true;
            }
        }
        changed
    }

    /// What it is doing.
    #[must_use]
    pub fn status(&self) -> SessionStatus {
        match &self.phase {
            Phase::Idle => SessionStatus::Idle,
            Phase::Dispatching { turn_index, trigger } => {
                SessionStatus::Dispatching { turn_index: *turn_index, trigger: *trigger }
            }
            Phase::WaitingProvider { turn_index } => SessionStatus::WaitingProvider { turn_index: *turn_index },
            Phase::RunningTools(round) => {
                SessionStatus::RunningTools { turn_index: round.turn_index, wave_index: round.wave_index }
            }
            Phase::RunningExternal { trigger } => SessionStatus::RunningExternal { trigger: *trigger },
            Phase::Paused(reason) => SessionStatus::Paused(reason.clone()),
            Phase::Cancelled { reason } => SessionStatus::Cancelled { reason: reason.clone() },
            Phase::Faulted { detail } => SessionStatus::Faulted { detail: detail.clone() },
        }
    }

    /// The slots as they stand.
    #[must_use]
    pub const fn slots(&self) -> &BTreeMap<SlotName, SlotDecl> {
        &self.slots
    }

    /// The slots that hold an artifact, and what each holds.
    #[must_use]
    pub fn filled_slots(&self) -> BTreeMap<SlotName, ErasedRef> {
        self.slots.iter().filter_map(|(name, slot)| Some((name.clone(), slot.erased_ref()?))).collect()
    }

    /// The prompt's messages, as the next turn is sent them, a compaction's summary in place of what it covers.
    #[must_use]
    pub fn messages(&self) -> Vec<Message> {
        self.prompt.iter().map(|said| said.message.clone()).collect()
    }

    /// The tools running: none while no turn's tools run.
    #[must_use]
    pub const fn round(&self) -> Option<&ToolRound> {
        match &self.phase {
            Phase::RunningTools(round) => Some(round),
            _ => None,
        }
    }

    /// The turns the provider has answered over the session: the index of the next turn asked for.
    #[must_use]
    pub const fn turns_completed(&self) -> u32 {
        self.turns_completed
    }

    /// Whether the prompt has taken the most turns the session's provider loop allows: never, when an external agent
    /// keeps its own loop.
    #[must_use]
    pub const fn is_out_of_turns(&self) -> bool {
        match &self.opened.driver {
            SessionDriver::Program(driver) => self.turns_in_prompt >= driver.max_turns_per_prompt,
            SessionDriver::Acp(_) => false,
        }
    }

    /// Whether the reaction to the entry at `trigger` is the one to ask the provider for a turn.
    #[must_use]
    pub fn is_dispatching_for(&self, trigger: Seq) -> bool {
        matches!(self.phase, Phase::Dispatching { trigger: at, .. } if at == trigger)
    }

    /// Whether the provider is asked for the turn `turn_index`, and has not answered.
    #[must_use]
    pub fn is_waiting_for(&self, turn_index: u32) -> bool {
        matches!(self.phase, Phase::WaitingProvider { turn_index: waiting } if waiting == turn_index)
    }

    /// The text of the last message, which the model wrote when its turns end.
    #[must_use]
    pub fn last_text(&self) -> Str {
        let Some(said) = self.prompt.last() else {
            return Str::empty();
        };
        let texts: Vec<&Str> = said
            .message
            .content
            .iter()
            .filter_map(|block| match block {
                ContentBlock::Text(text) => Some(text),
                _ => None,
            })
            .collect();

        // One block's text is shared as it is; only several are joined into a new string.
        if let [only] = texts.as_slice() {
            return Str::clone(only);
        }

        Str::from_owned(texts.iter().map(|text| text.as_str()).collect())
    }

    /// The prompt's messages the next turn is sent: with the results of the turn's tools, in the order the model
    /// called them, when they have run.
    #[must_use]
    pub fn next_messages(&self) -> Vec<Message> {
        let mut messages = self.messages();
        if let Phase::RunningTools(round) = &self.phase {
            messages.push(Message { role: Role::User, content: round.result_blocks(NO_RESULT) });
        }

        messages
    }

    /// The provider loop driving it: none when an external agent does.
    #[must_use]
    pub const fn program(&self) -> Option<&ProgramDriver> {
        self.opened.program()
    }

    /// The provider program: none when an external agent drives the session.
    #[must_use]
    pub fn provider(&self) -> Option<ProgramRef> {
        self.program().map(|driver| driver.provider)
    }

    /// The offer of the tool `name`.
    #[must_use]
    pub fn offer(&self, name: &ToolName) -> Option<&ToolOffer> {
        self.opened.tools.iter().find(|offer| offer.tool_name == *name)
    }

    /// Its token usage.
    #[must_use]
    pub fn metrics(&self) -> SessionMetrics {
        let last_turn_usage = match self.last_turn {
            LastTurn::NotYet => None,
            LastTurn::Received(usage) => usage,
        };

        SessionMetrics {
            usage: self.usage,
            last_turn_usage,
            turns_completed: self.turns_completed,
            cache_hit_ratio_millis: self.usage.cache_hit_ratio_millis(),
            last_turn_cache_hit_ratio_millis: last_turn_usage.and_then(|usage| usage.cache_hit_ratio_millis()),
        }
    }

    /// Folds the prompt at `at`: taken only while idle, as the start of a prompt the reaction to `at` asks the provider
    /// for, or the external agent driving the session takes; a prompt while the session is busy, paused, or ended is
    /// not taken. Answers whether it was.
    pub fn prompted(&mut self, at: Seq, prompted: &UserPrompted) -> bool {
        if self.phase != Phase::Idle {
            return false;
        }

        let mut content = mem::take(&mut self.unanswered);
        content.push(ContentBlock::Text(prompted.content.clone()));
        content.extend(prompted.attachments.iter().copied().map(ContentBlock::Media));
        self.prompt.push(Said { at, message: Message { role: Role::User, content } });
        self.turns_in_prompt = 0;
        self.phase = match &self.opened.driver {
            SessionDriver::Program(_) => Phase::Dispatching { turn_index: self.turns_completed, trigger: at },
            SessionDriver::Acp(_) => Phase::RunningExternal { trigger: at },
        };

        true
    }

    /// Folds the retry at `at`: taken only while paused, as the reaction to `at` asks the provider for the turn again.
    /// Answers whether it was.
    pub fn retry_requested(&mut self, at: Seq) -> bool {
        if !matches!(self.phase, Phase::Paused(_)) {
            return false;
        }

        self.phase = Phase::Dispatching { turn_index: self.turns_completed, trigger: at };

        true
    }

    /// Folds the turn dispatched at `at`: the provider is asked for it, the results of the tools run before it added
    /// to the prompt. Answers whether it was the session's next turn.
    pub fn turn_dispatched(&mut self, at: Seq, dispatched: &LlmTurnDispatched) -> bool {
        // The next turn is the one after every turn answered: the tools' results answer the turn they were called in.
        if dispatched.turn_index != self.turns_completed {
            return false;
        }

        match &self.phase {
            Phase::Dispatching { .. } => {}
            Phase::RunningTools(round) => {
                let content = round.result_blocks(NO_RESULT);
                self.prompt.push(Said { at, message: Message { role: Role::User, content } });
            }
            _ => return false,
        }
        self.phase = Phase::WaitingProvider { turn_index: dispatched.turn_index };

        true
    }

    /// Folds the turn received at `at`: the model's message added to the prompt and its tokens counted, and the tools
    /// it called planned. Answers whether it was the turn asked for.
    pub fn turn_received(&mut self, at: Seq, received: &LlmTurnReceived) -> bool {
        if !self.is_waiting_for(received.turn_index) {
            return false;
        }

        let message = received.assistant_message.clone();
        let uses: Vec<ToolUse> = message
            .content
            .iter()
            .filter_map(|block| match block {
                ContentBlock::ToolUse { id, name, input } => {
                    Some(ToolUse { id: id.clone(), name: name.clone(), input: input.clone() })
                }
                _ => None,
            })
            .collect();
        self.prompt.push(Said { at, message });
        self.turns_completed = self.turns_completed.saturating_add(1);
        self.turns_in_prompt = self.turns_in_prompt.saturating_add(1);
        self.usage = self.usage.saturating_add(received.usage.unwrap_or_default());
        self.last_turn = LastTurn::Received(received.usage);
        if !uses.is_empty() {
            self.phase = Phase::RunningTools(ToolRound::planned(received.turn_index, uses, &self.opened.tools));
        }

        true
    }

    /// Folds a wave's dispatch: its calls requested, and the calls refused before running answered.
    pub fn wave_dispatched(&mut self, dispatched: &ToolWaveDispatched) -> bool {
        let Phase::RunningTools(round) = &mut self.phase else {
            return false;
        };
        let Some(wave) = round.wave(dispatched.wave_index).map(<[u32]>::to_vec) else {
            return false;
        };
        if round.turn_index != dispatched.turn_index {
            return false;
        }

        round.wave_index = dispatched.wave_index;
        round.calls.clear();
        for call in &dispatched.calls {
            let taken = round.calls.iter().map(|call| call.index).collect::<Vec<_>>();
            let free = wave.iter().copied().filter(|index| !taken.contains(index));
            let Some(index) = round.unsettled(&call.tool_use_id, free) else {
                continue;
            };
            round.calls.push(WaveCall {
                index,
                tool_use_id: call.tool_use_id.clone(),
                tool_name: call.tool_name.clone(),
                state: CallState::Dispatched,
            });
        }
        for block in &dispatched.immediate_errors {
            let ContentBlock::ToolResult { tool_use_id, content, attachments, is_error } = block else {
                continue;
            };
            let requested = round.calls.iter().map(|call| call.index).collect::<Vec<_>>();
            let free = wave.iter().copied().filter(|index| !requested.contains(index));
            let Some(index) = round.unsettled(tool_use_id, free) else {
                continue;
            };
            let outcome =
                ToolOutcome { content: content.clone(), attachments: attachments.clone(), is_error: *is_error };
            round.results.insert(index, outcome);
        }

        true
    }

    /// Folds the request at `request` of the running wave's call `tool_use_id`.
    pub fn call_requested(&mut self, tool_use_id: &str, request: Seq) {
        let Phase::RunningTools(round) = &mut self.phase else {
            return;
        };
        let call = round
            .calls
            .iter_mut()
            .find(|call| call.state == CallState::Dispatched && *call.tool_use_id == *tool_use_id);
        if let Some(call) = call {
            call.state = CallState::Running { request };
        }
    }

    /// Folds the end of the run requested at `request`.
    pub fn call_finished(&mut self, request: Seq, outcome: Terminal) {
        let Phase::RunningTools(round) = &mut self.phase else {
            return;
        };
        let call = round.calls.iter_mut().find(|call| call.state == CallState::Running { request });
        if let Some(call) = call {
            call.state = CallState::Finished { request, outcome };
        }
    }

    /// Folds a call's settlement: its result kept for the model, and the slots it fills filled. Answers the entry the
    /// call was requested at, when it was a call of the running wave. A call an external agent made, while its prompt
    /// runs, is added to the transcript whole, the call and its result, as a provider's calls are.
    pub fn call_settled(&mut self, at: Seq, settled: &ToolCallSettled) -> Option<Seq> {
        if let Phase::RunningExternal { .. } = self.phase {
            self.external_call_settled(at, settled);
            return None;
        }

        let Phase::RunningTools(round) = &mut self.phase else {
            return None;
        };
        let requested = round.calls.iter().map(|call| call.index);
        let index = round.unsettled(&settled.tool_use_id, requested)?;
        let request = round.calls.iter().find(|call| call.index == index).and_then(|call| match call.state {
            CallState::Running { request } | CallState::Finished { request, .. } => Some(request),
            CallState::Dispatched => None,
        });
        let outcome = ToolOutcome {
            content: settled.content.clone(),
            attachments: settled.attachments.clone(),
            is_error: settled.is_error,
        };
        round.results.insert(index, outcome);
        self.fill(&settled.slot_updates);

        request
    }

    /// Folds the settlement at `at` of a call the external agent made: the call, as the agent's, and its result, as the
    /// user's answer, added to the transcript, and the slots it fills filled.
    /// Returns the provider-assigned external session identifier bound to this session, when known.
    #[must_use]
    pub const fn external_session_id(&self) -> Option<&ExternalSessionId> {
        match &self.bound_external_session {
            BoundExternalSession::Bound(id) => Some(id),
            BoundExternalSession::Unbound => None,
        }
    }

    /// Folds an [`AcpSessionBound`] event recording the provider's external session identifier.
    pub fn acp_session_bound(&mut self, bound: &AcpSessionBound) {
        self.bound_external_session = BoundExternalSession::Bound(bound.external_session_id.clone());
    }

    fn external_call_settled(&mut self, at: Seq, settled: &ToolCallSettled) {
        self.fill(&settled.slot_updates);
        let input = match &settled.input {
            ToolCallInput::Recorded(json) => json.clone(),
            ToolCallInput::Truncated { .. } | ToolCallInput::Omitted => Json::empty_object(),
        };
        let call = ContentBlock::ToolUse { id: settled.tool_use_id.clone(), name: settled.tool_name.clone(), input };
        let result = ContentBlock::ToolResult {
            tool_use_id: settled.tool_use_id.clone(),
            content: settled.content.clone(),
            attachments: settled.attachments.clone(),
            is_error: settled.is_error,
        };
        self.prompt.push(Said { at, message: Message { role: Role::Assistant, content: Vec::from([call]) } });
        self.prompt.push(Said { at, message: Message { role: Role::User, content: Vec::from([result]) } });
    }

    /// Fills each slot `updates` names that the session declares with what it names.
    fn fill(&mut self, updates: &BTreeMap<SlotName, ErasedRef>) {
        for (name, reference) in updates {
            if let Some(slot) = self.slots.get_mut(name) {
                *slot = SlotDecl::Filled(*reference);
            }
        }
    }

    /// Folds the session's pause, while the provider was asked for a turn.
    pub fn paused(&mut self, paused: &SessionPaused) {
        if matches!(self.phase, Phase::WaitingProvider { .. }) {
            self.phase = Phase::Paused(paused.reason.clone());
        }
    }

    /// Folds the session's fault: it ends, unless it had.
    pub fn faulted(&mut self, faulted: &SessionFaulted) {
        if !self.is_ended() {
            self.phase = Phase::Faulted { detail: faulted.detail.clone() };
        }
    }

    /// Folds the session's cancellation: it ends, unless it had.
    pub fn cancelled(&mut self, cancelled: &SessionCancelled) {
        if !self.is_ended() {
            self.phase = Phase::Cancelled { reason: cancelled.reason.clone() };
        }
    }

    /// Folds the end at `at` of a prompt's turns: idle again, any call a turn limit left unrun answered as such at the
    /// head of the next prompt, so every call in the prompt is answered. The end of an external agent's prompt is taken
    /// only while it runs, as the agent's one turn: its last text added to the transcript, and its slots as they end.
    pub fn turn_completed(&mut self, at: Seq, completed: &TurnCompleted) {
        match &self.phase {
            Phase::Cancelled { .. } | Phase::Faulted { .. } => return,
            Phase::RunningExternal { .. } => self.external_turn_completed(at, completed),
            Phase::RunningTools(round) => self.unanswered = round.result_blocks(NOT_RUN),
            Phase::Idle | Phase::Dispatching { .. } | Phase::WaitingProvider { .. } | Phase::Paused(_) => {}
        }
        self.phase = Phase::Idle;
    }

    /// Folds the end at `at` of the external agent's turn: its text, when it wrote any, added as its message, its slots
    /// filled as they end, and its turn counted.
    fn external_turn_completed(&mut self, at: Seq, completed: &TurnCompleted) {
        if !completed.assistant_text.is_empty() {
            let content = Vec::from([ContentBlock::Text(completed.assistant_text.clone())]);
            self.prompt.push(Said { at, message: Message { role: Role::Assistant, content } });
        }
        self.fill(&completed.slots);
        self.turns_completed = self.turns_completed.saturating_add(1);
        self.turns_in_prompt = self.turns_in_prompt.saturating_add(1);
        self.last_turn = LastTurn::Received(None);
    }

    /// Folds a compaction: the messages added through `through_seq` replaced by the summary, while the session is idle
    /// or paused, when no turn is half done.
    pub fn compacted(&mut self, compacted: &SessionCompacted) {
        if !matches!(self.phase, Phase::Idle | Phase::Paused(_)) {
            return;
        }

        let through = compacted.through_seq;
        let summary = compacted.summary_messages.iter().map(|message| Said { at: through, message: message.clone() });
        let kept = self.prompt.drain(..).filter(|said| said.at > through).collect::<Vec<_>>();
        self.prompt = summary.chain(kept).collect();
    }

    /// Whether it was cancelled or failed.
    #[must_use]
    pub const fn is_ended(&self) -> bool {
        matches!(self.phase, Phase::Cancelled { .. } | Phase::Faulted { .. })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::samples::{program, slot, tool};
    use crate::{
        AgentProfileName, LlmTurnResult, SessionBuilder, SessionId, StopReason, ToolCallDispatch, TurnStopReason,
    };
    use aethereal_bloomery_journal::{Batch, Blob, Journaled, Ref};
    use aethereal_data::{Encode, Kind, text};

    /// The artifact a batch stages for `value`.
    fn staged<K: Kind + Encode<Journaled>>(value: &K) -> Ref<K> {
        let Ok(reference) = Batch::new().stage(value) else {
            panic!("the value stages");
        };
        reference
    }

    /// A session `s` an external agent drives, with a `note` slot.
    fn agent_session() -> SessionState {
        let (Ok(id), Ok(agent)) = (SessionId::parse("s"), AgentProfileName::parse("claude")) else {
            panic!("the session's identifier and the agent's profile are names");
        };
        let mut builder = SessionBuilder::acp(id, agent, Str::empty());
        let Ok(_) = builder.slot(slot("note"), staged(&Blob(b"note".to_vec()))) else {
            panic!("the slot is declared");
        };
        SessionState::opened(builder.build())
    }

    /// Folds into `state` every event of the provider loop, as the loop would emit them.
    fn fold_provider_loop(state: &mut SessionState) {
        let Ok(id) = SessionId::parse("s") else {
            panic!("`s` is a session's identifier");
        };
        let provider = SessionBuilder::new(id.clone(), program(), text!("model"), Str::empty()).build();
        let Some(driver) = provider.program() else {
            panic!("a provider drives the session built with one");
        };
        let input = staged(&driver.turn_input(Str::empty(), Vec::new(), Vec::new()));
        let call = ContentBlock::ToolUse { id: text!("call-1"), name: tool("edit"), input: Json::empty_object() };
        let assistant_message = Message { role: Role::Assistant, content: Vec::from([call]) };
        let result = LlmTurnResult::Completed {
            assistant_message: assistant_message.clone(),
            stop_reason: StopReason::ToolUse,
            usage: None,
        };
        let received = LlmTurnReceived {
            session: id.clone(),
            turn_index: 0,
            result: staged(&result),
            assistant_message,
            stop_reason: StopReason::ToolUse,
            usage: None,
        };
        let wave = ToolWaveDispatched {
            session: id.clone(),
            turn_index: 0,
            wave_index: 0,
            calls: Vec::from([ToolCallDispatch { tool_use_id: text!("call-1"), tool_name: tool("edit") }]),
            immediate_errors: Vec::new(),
        };
        let reason = PauseReason::RateLimited { retry_after_millis: None, detail: Str::empty() };

        assert!(!state.retry_requested(Seq::new(10)));
        assert!(!state.turn_dispatched(Seq::new(11), &LlmTurnDispatched { session: id.clone(), turn_index: 0, input }));
        assert!(!state.turn_received(Seq::new(12), &received));
        state.paused(&SessionPaused { session: id, reason });
        assert!(!state.wave_dispatched(&wave));
        state.call_requested("call-1", Seq::new(13));
        state.call_finished(Seq::new(13), Terminal::Fault(Str::empty()));
        assert!(!state.is_dispatching_for(Seq::new(10)));
    }

    #[test]
    fn an_agent_driven_session_takes_none_of_the_provider_loops_events() {
        // Catches an agent-driven session moved into the provider loop by its events: a retry, a turn dispatched or
        // received, a pause, or a wave, which would leave it waiting on a provider it has none of, or a model's message
        // and its tokens added to a transcript only the agent's host writes.
        let Ok(id) = SessionId::parse("s") else {
            panic!("`s` is a session's identifier");
        };
        let prompted = UserPrompted { session: id.clone(), content: text!("go"), attachments: Vec::new() };
        let mut idle = agent_session();
        let mut running = agent_session();
        assert!(running.prompted(Seq::new(1), &prompted));
        let (idle_before, running_before) = (idle.clone(), running.clone());

        fold_provider_loop(&mut running);
        assert!(!running.prompted(Seq::new(14), &prompted), "a prompt while the agent runs is not taken");
        assert_eq!(running, running_before, "the agent's prompt runs on untouched");
        assert_eq!(running.status(), SessionStatus::RunningExternal { trigger: Seq::new(1) });

        idle.turn_completed(
            Seq::new(2),
            &TurnCompleted {
                session: id,
                stop_reason: TurnStopReason::EndTurn,
                assistant_text: text!("stray"),
                slots: BTreeMap::new(),
            },
        );
        assert_eq!(idle, idle_before, "an end with no prompt running ends nothing");
        fold_provider_loop(&mut idle);
        assert_eq!(idle, idle_before, "an idle agent's session waits on untouched");
        assert!(idle.prompted(Seq::new(14), &prompted));
        assert_eq!(idle.status(), SessionStatus::RunningExternal { trigger: Seq::new(14) });
        assert_eq!((idle.metrics(), idle.messages().len()), (idle_before.metrics(), 1));
    }
}
