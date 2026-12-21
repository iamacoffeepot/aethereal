//! `SessionReactor`: the session loop, asking the provider for turns and running the tools they call, wave by wave
//! (ADR-0069, §6).

use super::state::{SessionState, Terminal, ToolOutcome, WaveCall};
use super::view::{InFlightRole, SessionAnswer, SessionQuery, SessionView};
use crate::codec::{decode_tool_result, encode_tool_input, tool_declarations, validate_offer};
use crate::contract::content::ContentBlock;
use crate::contract::turn::LlmTurnResult;
use crate::contract::usage::StopReason;
use crate::event::control::{SessionRetryRequested, UserPrompted};
use crate::event::progress::{
    LlmTurnDispatched, LlmTurnReceived, PauseReason, SessionFaulted, SessionPaused, ToolCallDispatch, ToolCallInput,
    ToolCallSettled, ToolWaveDispatched, TurnCompleted, TurnStopReason,
};
use crate::{ProgramDriver, SessionId, SlotName, ToolDeclaration, ToolName, ToolOffer};
use aethereal_bloomery_journal::{Blob, Cause, Entry, ErasedRef, Ref, Seq};
use aethereal_bloomery_program::{
    BundleManifest, Fault, FaultError, Memoized, ProgramManifest, ProgramRef, ReadBatch, ReadError, Transition,
    read_manifest,
};
use aethereal_bloomery_reactor::{
    AnyRequest, Event, OnReaction, Queries, Reactor, ReactorEnv, ReactorName, dispatch_reaction,
};
use aethereal_data::{Budget, Json, Str, text};
use alloc::collections::{BTreeMap, BTreeSet};
use alloc::vec::Vec;
use core::iter;

/// The most bytes the codec writes and reads for one tool declaration, call, or result.
const CODEC_BUDGET_BYTES: usize = 1 << 20;

/// The session loop of every session a provider program drives: on a prompt, or a retry of a paused session, it asks
/// the session's provider for a turn; on the turn's answer it records the model's message and runs the tools it called,
/// wave by wave, as [`plan_waves`] planned them; once the last wave's calls settle it asks the provider for the next
/// turn with their results, until the model stops or the prompt takes the most turns the session allows (ADR-0069, §6).
/// A session an external agent drives is left to the agent's host: the reactor takes nothing of it.
///
/// It is the one part of a session that reads bundles and erased tool artifacts: each reaction reads every tool's
/// bundle and the results it decodes in one batch, checks every offer against its program's manifest, and declares the
/// tools in the order of their names, so every turn's prompt opens with the same text. What it knows of the session it
/// asks [`SessionView`] as of the entry it reacts to, and the events it emits it applies to that state as the view will,
/// so what it decides next follows from what the view will hold.
///
/// A wave's calls end in the order the driver commits their runs, and each run's reaction settles its own call; but a
/// view answers as of the entry reacted to, so the reaction to the run that ends last cannot see the settlements of the
/// others when they are committed after its run. That reaction, seeing every call of the wave ended, closes the wave:
/// it decodes every result not yet settled as of its entry, as their own reactions do, applies their slot updates, and
/// dispatches the next wave or turn in its own batch.
///
/// [`plan_waves`]: crate::plan_waves
#[derive(Debug, Default)]
pub struct SessionReactor;

/// What the session loop reads, emits, and is configured by: the session's view, the session's progress events and its
/// providers' and tools' runs, and nothing. The runs are requested erased, since the provider and the tools are chosen
/// by each session's opening, not built into the reactor.
type SessionEnv = ReactorEnv<
    <SessionReactor as Reactor>::Reads,
    <SessionReactor as Reactor>::Emits,
    <SessionReactor as Reactor>::Config,
>;

impl Reactor for SessionReactor {
    const NAME: ReactorName = ReactorName::new("bloomery.llm.session");
    const DOC: &'static str = "Runs LLM sessions: asks their providers for turns and runs the tools the turns call.";

    type Subscribes =
        (Event<UserPrompted>, Event<SessionRetryRequested>, Event<Transition>, Event<Memoized>, Event<Fault>);
    type Reads = (SessionView,);
    type Emits = (
        Event<LlmTurnDispatched>,
        Event<LlmTurnReceived>,
        Event<ToolWaveDispatched>,
        Event<ToolCallSettled>,
        Event<TurnCompleted>,
        Event<SessionPaused>,
        Event<SessionFaulted>,
        AnyRequest,
    );
    type Config = ();

    async fn react(&self, entry: &Entry, env: &mut SessionEnv) -> Result<(), FaultError> {
        dispatch_reaction(self, entry, env).await
    }
}

impl OnReaction<Event<UserPrompted>> for SessionReactor {
    async fn on(&self, entry: &Entry, prompted: UserPrompted, env: &mut SessionEnv) -> Result<(), FaultError> {
        begin_turn(entry.seq, prompted.session, env).await
    }
}

impl OnReaction<Event<SessionRetryRequested>> for SessionReactor {
    async fn on(&self, entry: &Entry, retry: SessionRetryRequested, env: &mut SessionEnv) -> Result<(), FaultError> {
        begin_turn(entry.seq, retry.session, env).await
    }
}

impl OnReaction<Event<Transition>> for SessionReactor {
    async fn on(&self, entry: &Entry, transition: Transition, env: &mut SessionEnv) -> Result<(), FaultError> {
        run_ended(entry, transition.into(), env).await
    }
}

impl OnReaction<Event<Memoized>> for SessionReactor {
    async fn on(&self, entry: &Entry, memoized: Memoized, env: &mut SessionEnv) -> Result<(), FaultError> {
        run_ended(entry, memoized.into(), env).await
    }
}

impl OnReaction<Event<Fault>> for SessionReactor {
    async fn on(&self, entry: &Entry, fault: Fault, env: &mut SessionEnv) -> Result<(), FaultError> {
        run_ended(entry, fault.into(), env).await
    }
}

/// Takes the end at `entry` of a run, as `outcome`, when a session requested it: the answer to the turn the session
/// waits for, or the end of one of its tool calls.
async fn run_ended(entry: &Entry, outcome: Terminal, env: &mut SessionEnv) -> Result<(), FaultError> {
    let Cause::Entry(request) = entry.cause else {
        return Ok(());
    };
    let answer = env.query::<SessionView>(&SessionQuery::ByRequest(request)).await?;
    let SessionAnswer::Request { in_flight, session } = answer else {
        return Ok(());
    };
    let Some(driver) = session.program().cloned() else {
        return Ok(());
    };
    let mut loop_ = Loop { state: session, driver, at: entry.seq, env };
    match in_flight.role {
        InFlightRole::ProviderTurn { turn_index } if loop_.state.is_waiting_for(turn_index) => {
            loop_.turn_answered(turn_index, outcome).await
        }
        InFlightRole::ToolCall { .. } => loop_.call_ended(request).await,
        InFlightRole::ProviderTurn { .. } => Ok(()),
    }
}

/// Asks the provider of `session` for a turn, when the prompt or retry at `trigger` was taken.
async fn begin_turn(trigger: Seq, session: SessionId, env: &mut SessionEnv) -> Result<(), FaultError> {
    let SessionAnswer::Session(state) = env.query::<SessionView>(&SessionQuery::BySession(session)).await? else {
        return Ok(());
    };
    // A session an external agent drives is its host's to run: only a provider loop is asked for turns here.
    let Some(driver) = state.program().cloned() else {
        return Ok(());
    };
    if !state.is_dispatching_for(trigger) {
        return Ok(());
    }

    let mut loop_ = Loop { state, driver, at: trigger, env };
    let Some((toolbox, _)) = loop_.load(&[]).await? else {
        return Ok(());
    };

    loop_.dispatch_turn(&toolbox)
}

/// The tools of a session as their bundles declare them.
struct Toolbox {
    /// Each tool's program's manifest.
    manifests: BTreeMap<ProgramRef, ProgramManifest>,
    /// The tools as the model is told of them, in the order of their names.
    declarations: Vec<ToolDeclaration>,
}

impl Toolbox {
    /// The manifest of the program `offer` offers.
    fn manifest(&self, offer: &ToolOffer) -> Result<&ProgramManifest, Str> {
        self.manifests.get(&offer.program).ok_or_else(|| text!("no manifest of tool {}", offer.tool_name))
    }
}

/// One reaction's run of a session's loop: the session as the view answered it, with every event emitted since applied,
/// the provider loop driving it, and the environment it emits through.
struct Loop<'env> {
    state: SessionState,
    driver: ProgramDriver,
    at: Seq,
    env: &'env mut SessionEnv,
}

impl Loop<'_> {
    /// Reads every tool's bundle and the artifacts `results` name in one batch, and the session's tools from the
    /// bundles: none when one does not read, or an offer does not fit its program, which faults the session.
    async fn load(
        &mut self,
        results: &[ErasedRef],
    ) -> Result<Option<(Toolbox, Vec<Result<Vec<u8>, ReadError>>)>, FaultError> {
        let bundles: Vec<Ref<Blob>> = self
            .state
            .config()
            .tools
            .iter()
            .map(|offer| offer.program.bundle)
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        let mut batch = ReadBatch::new();
        let bundle_slice = batch.add_all(&bundles);
        let result_slice = batch.add_all_erased(results);
        let mut fetched = self.env.read_batch(batch).await;
        let read = fetched.take_all(bundle_slice);
        let results = fetched.take_all_erased(result_slice);

        let toolbox = bundles.iter().zip(read).map(|(bundle, read)| {
            let blob = read.map_err(|error| text!("tool bundle {:?} does not read: {error}", bundle.digest()))?;
            let manifest = read_manifest(&blob.0)
                .map_err(|error| text!("tool bundle {:?} declares no programs: {error}", bundle.digest()))?;
            Ok((*bundle, manifest))
        });
        let toolbox = toolbox.collect::<Result<BTreeMap<_, _>, Str>>().and_then(|bundles| self.toolbox(&bundles));
        match toolbox {
            Ok(toolbox) => Ok(Some((toolbox, results))),
            Err(detail) => {
                self.fault(detail)?;
                Ok(None)
            }
        }
    }

    /// The session's tools, each offer checked against its program's manifest in `bundles`.
    fn toolbox(&self, bundles: &BTreeMap<Ref<Blob>, BundleManifest>) -> Result<Toolbox, Str> {
        let offers = &self.state.config().tools;
        let mut manifests = BTreeMap::new();
        for offer in offers {
            let tool = &offer.tool_name;
            let manifest = bundles
                .get(&offer.program.bundle)
                .and_then(|bundle| bundle.program(&offer.program.name))
                .ok_or_else(|| text!("tool {tool}: its bundle declares no program {}", offer.program.name))?;
            validate_offer(offer, manifest, self.state.slots()).map_err(|error| text!("tool {tool}: {error}"))?;
            manifests.insert(offer.program, manifest.clone());
        }
        let declarations = tool_declarations(offers, &manifests, &mut Budget::new(CODEC_BUDGET_BYTES))
            .map_err(|error| text!("{error}"))?;

        Ok(Toolbox { manifests, declarations })
    }

    /// Asks the provider for the next turn, sending the prompt with the results of the tools run since the last.
    fn dispatch_turn(&mut self, toolbox: &Toolbox) -> Result<(), FaultError> {
        let system = self.state.config().system.clone();
        let input = self.driver.turn_input(system, self.state.next_messages(), toolbox.declarations.clone());
        let input = self.env.stage(&input)?;
        let dispatched = LlmTurnDispatched { session: self.session(), turn_index: self.state.turns_completed(), input };
        self.env.emit(&dispatched)?;
        self.env.request_erased(self.driver.provider, input.erase())?;
        self.state.turn_dispatched(self.at, &dispatched);

        Ok(())
    }

    /// Takes the provider's answer to the turn `turn_index`: pauses on a passing refusal, faults on a lasting one or a
    /// failed run, and otherwise records the model's message and runs the tools it called, or ends the prompt's turns.
    async fn turn_answered(&mut self, turn_index: u32, outcome: Terminal) -> Result<(), FaultError> {
        let result = match outcome {
            Terminal::Fault(detail) => return self.fault(text!("the provider failed: {detail}")),
            Terminal::Result(result) => result,
        };
        let Some(result_ref) = result.typed::<LlmTurnResult>() else {
            return self.fault(text!("the provider made something other than a turn's result"));
        };
        let result = match self.env.read(result_ref).await {
            Ok(result) => result,
            Err(error) => return self.fault(text!("the provider's result does not read: {error}")),
        };

        let (assistant_message, stop_reason, usage) = match result {
            LlmTurnResult::Completed { assistant_message, stop_reason, usage } => {
                (assistant_message, stop_reason, usage)
            }
            LlmTurnResult::RateLimited { retry_after_millis, detail } => {
                return self.pause(PauseReason::RateLimited { retry_after_millis, detail });
            }
            LlmTurnResult::ContextLengthExceeded { detail } => {
                return self.pause(PauseReason::ContextLengthExceeded { detail });
            }
            LlmTurnResult::Rejected { status_code, detail } => {
                return self.fault(text!("the provider rejected the turn with status {status_code}: {detail}"));
            }
        };
        let received = LlmTurnReceived {
            session: self.session(),
            turn_index,
            result: result_ref,
            assistant_message,
            stop_reason,
            usage,
        };
        self.env.emit(&received)?;
        self.state.turn_received(self.at, &received);

        if self.state.round().is_none() {
            return self.complete(stopped(stop_reason));
        }
        if self.state.is_out_of_turns() {
            return self.complete(TurnStopReason::MaxTurns);
        }

        let Some((toolbox, _)) = self.load(&[]).await? else {
            return Ok(());
        };
        self.run_waves(&toolbox, 0)
    }

    /// Settles the tool call requested at `request`, whose run ended as of the entry reacted to; and, when it is the
    /// last of its wave to end, settles every call of the wave not yet settled as their own reactions do and runs the
    /// next wave or turn.
    async fn call_ended(&mut self, request: Seq) -> Result<(), FaultError> {
        let Some(round) = self.state.round() else {
            return Ok(());
        };
        let Some(own) = round.call_requested_at(request).cloned() else {
            return Ok(());
        };
        let closes = round.is_wave_finished();
        let others: Vec<WaveCall> = round
            .calls()
            .iter()
            .filter(|call| closes && call.index != own.index && !round.is_settled(call.index))
            .cloned()
            .collect();
        let next_wave = round.wave_index().saturating_add(1);

        let settling: Vec<&WaveCall> = iter::once(&own).chain(&others).collect();
        let results: Vec<ErasedRef> = settling
            .iter()
            .filter_map(|call| match call.outcome() {
                Some(Terminal::Result(result)) => Some(*result),
                Some(Terminal::Fault(_)) | None => None,
            })
            .collect();
        let Some((toolbox, bytes)) = self.load(&results).await? else {
            return Ok(());
        };

        let mut read = bytes.into_iter();
        let mut settlements = Vec::with_capacity(settling.len());
        for call in settling {
            let outcome = match call.outcome() {
                Some(Terminal::Result(result)) => {
                    let bytes = read.next().unwrap_or(Err(ReadError::Unanswered));
                    self.decode(&toolbox, call, *result, bytes)
                }
                Some(Terminal::Fault(detail)) => (ToolOutcome::error(detail.clone()), BTreeMap::new()),
                None => continue,
            };
            settlements.push(self.settlement(call, outcome));
        }
        drop(read);

        for (place, settled) in settlements.iter().enumerate() {
            // Only its own call's settlement is this reaction's to record: each other's is its own reaction's.
            if place == 0 {
                self.env.emit(settled)?;
            }
            self.state.call_settled(self.at, settled);
        }

        if closes {
            return self.run_waves(&toolbox, next_wave);
        }
        Ok(())
    }

    /// What the model is shown of `call`'s result `result`, read as `bytes`, and the slots it fills: an error, which
    /// the model may correct, when the result does not read as its program makes it.
    fn decode(
        &self,
        toolbox: &Toolbox,
        call: &WaveCall,
        result: ErasedRef,
        bytes: Result<Vec<u8>, ReadError>,
    ) -> (ToolOutcome, BTreeMap<SlotName, ErasedRef>) {
        let decoded = self
            .state
            .offer(&call.tool_name)
            .ok_or_else(|| text!("the session offers no tool {}", call.tool_name))
            .and_then(|offer| Ok((offer, toolbox.manifest(offer)?)))
            .and_then(|(offer, manifest)| {
                let bytes = bytes.map_err(|error| text!("the tool's result does not read: {error}"))?;
                decode_tool_result(
                    offer,
                    manifest,
                    result,
                    &bytes,
                    self.state.slots(),
                    self.state.config().max_tool_result_bytes,
                    &mut Budget::new(CODEC_BUDGET_BYTES),
                )
                .map_err(|error| text!("the tool's result does not read: {error}"))
            });

        match decoded {
            Ok(decoded) => {
                let outcome =
                    ToolOutcome { content: decoded.content, attachments: decoded.attachments, is_error: false };
                (outcome, decoded.slot_updates)
            }
            Err(detail) => (ToolOutcome::error(detail), BTreeMap::new()),
        }
    }

    /// The settlement of `call` as `outcome`, filling `slot_updates`.
    fn settlement(
        &self,
        call: &WaveCall,
        (outcome, slot_updates): (ToolOutcome, BTreeMap<SlotName, ErasedRef>),
    ) -> ToolCallSettled {
        ToolCallSettled {
            session: self.session(),
            tool_use_id: call.tool_use_id.clone(),
            tool_name: call.tool_name.clone(),
            input: ToolCallInput::Omitted,
            content: outcome.content,
            attachments: outcome.attachments,
            is_error: outcome.is_error,
            slot_updates,
        }
    }

    /// Dispatches the waves of the running turn from `wave_index` on: each wave's calls requested together, those
    /// refused before running answered at once. A wave whose every call was refused leaves nothing to wait for, so the
    /// next is dispatched in the same batch; once no wave is left, the next turn is.
    fn run_waves(&mut self, toolbox: &Toolbox, mut wave_index: u32) -> Result<(), FaultError> {
        loop {
            let Some(round) = self.state.round() else {
                return Ok(());
            };
            let turn_index = round.turn_index();
            let Some(wave) = round.wave(wave_index).map(<[u32]>::to_vec) else {
                return self.dispatch_turn(toolbox);
            };

            let mut calls = Vec::new();
            let mut immediate_errors = Vec::new();
            let mut requests = Vec::new();
            for index in wave {
                let Some(call) = self.state.round().and_then(|round| round.use_at(index)).cloned() else {
                    continue;
                };
                match self.prepare(toolbox, &call.name, &call.input) {
                    Ok(request) => {
                        calls.push(ToolCallDispatch { tool_use_id: call.id, tool_name: call.name });
                        requests.push(request);
                    }
                    Err(detail) => immediate_errors.push(ContentBlock::ToolResult {
                        tool_use_id: call.id,
                        content: detail,
                        attachments: Vec::new(),
                        is_error: true,
                    }),
                }
            }

            let dispatched =
                ToolWaveDispatched { session: self.session(), turn_index, wave_index, calls, immediate_errors };
            self.env.emit(&dispatched)?;
            let waits = !requests.is_empty();
            for (program, input) in requests {
                self.env.request_erased(program, input)?;
            }
            self.state.wave_dispatched(&dispatched);
            if waits {
                return Ok(());
            }
            wave_index = wave_index.saturating_add(1);
        }
    }

    /// The program the call of `tool` on `arguments` runs, and its input, staged: why not, to tell the model, when the
    /// session offers no such tool, the arguments do not fit the program's input, or the input does not stage.
    fn prepare(
        &mut self,
        toolbox: &Toolbox,
        tool: &ToolName,
        arguments: &Json,
    ) -> Result<(ProgramRef, ErasedRef), Str> {
        let offer = self.state.offer(tool).ok_or_else(|| text!("the session offers no tool {tool}"))?;
        let manifest = toolbox.manifest(offer)?;
        let encoded =
            encode_tool_input(offer, manifest, arguments, self.state.slots(), &mut Budget::new(CODEC_BUDGET_BYTES))
                .map_err(|error| text!("the arguments do not fit tool {tool}: {error}"))?;
        let program = offer.program;
        let input = self
            .env
            .stage_erased(manifest.input.clone(), encoded.payload, encoded.citations)
            .map_err(|error| text!("the input of tool {tool} does not stage: {error}"))?;

        Ok((program, input))
    }

    /// Ends the prompt's turns for `stop_reason`, with every filled slot.
    fn complete(&mut self, stop_reason: TurnStopReason) -> Result<(), FaultError> {
        let completed = TurnCompleted {
            session: self.session(),
            stop_reason,
            assistant_text: self.state.last_text(),
            slots: self.state.filled_slots(),
        };
        self.env.emit(&completed)?;
        self.state.turn_completed(self.at, &completed);

        Ok(())
    }

    /// Pauses the session for `reason`.
    fn pause(&mut self, reason: PauseReason) -> Result<(), FaultError> {
        let paused = SessionPaused { session: self.session(), reason };
        self.env.emit(&paused)?;
        self.state.paused(&paused);

        Ok(())
    }

    /// Ends the session on `detail`.
    fn fault(&mut self, detail: Str) -> Result<(), FaultError> {
        let faulted = SessionFaulted { session: self.session(), detail };
        self.env.emit(&faulted)?;
        self.state.faulted(&faulted);

        Ok(())
    }

    /// The session's identifier.
    fn session(&self) -> SessionId {
        self.state.config().session.clone()
    }
}

/// Why a prompt's turns ended, when the model stopped for `stop_reason` without calling a tool.
const fn stopped(stop_reason: StopReason) -> TurnStopReason {
    match stop_reason {
        StopReason::EndTurn | StopReason::ToolUse => TurnStopReason::EndTurn,
        StopReason::MaxTokens => TurnStopReason::MaxTokens,
        StopReason::Refusal => TurnStopReason::Refusal,
    }
}
