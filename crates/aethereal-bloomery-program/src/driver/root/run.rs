//! One program invocation as its own blocking actor (`/driver/<request_seq>`): owns its compiled bundle handle and
//! isolated Wasmtime store, executes WASM steps off the step barrier on the host's blocking crew (ADR-0072), batches
//! journal reads into single `ReadArtifacts` asks, delegates `ClockUntil` sleeps to [`Driver`], and closes once it
//! hands its terminal batch back to [`Driver`].

use super::{Declares, Driver, Outcome, Unput, cut, is_clock, pack, put_detail};
use crate::driver::executor::{ExecutionLimits, ExecutionStep, InPlaceStep, ProgramBundleCode, SuspendedRun};
use crate::driver::mail::{EffectHandled, EffectHandler, HandleEffect};
use crate::{
    ClockNow, ClockTime, ClockUntil, EffectCall, EffectResult, FaultReason, Mode, Requested, ResumeInput, StartRequest,
    Transition, unpack, verify_output,
};
use aethereal_actor::{Answered, Beginning, BlockingTurn, Bytes, Fault, Given, Handle, ProtocolRef, actor, path};
use aethereal_bloomery_journal::{
    ArtifactRead, ArtifactsRead, Batch, Cause, ErasedRef, Journal, ReadArtifact, ReadArtifacts, Seq,
};
use aethereal_data::{Bound, Kind, KindId, Plain, Str, text, to_bytes};
use alloc::collections::BTreeMap;
use alloc::vec::Vec;
use core::mem;

/// Limits carried into a [`ProgramRun`] child actor.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.program.run_limits")]
pub struct RunLimits {
    pub fuel_per_run: u64,
    pub memory_limit_bytes: u64,
    pub most_fault_detail_bytes: u32,
}

/// Configuration for one [`ProgramRun`] invocation actor.
#[derive(Bound)]
#[kind(name = "bloomery.program.run_config")]
pub struct RunConfig {
    pub request: Seq,
    pub requested: Requested,
    pub declared: Declares,
    pub limits: RunLimits,
    pub bundle: Given<ProgramBundleCode>,
    pub capabilities: BTreeMap<KindId, ProtocolRef<EffectHandler>>,
}

/// Sent by a finished [`ProgramRun`] back to [`Driver`] with its packed terminal journal batch.
#[derive(Bound)]
#[kind(name = "bloomery.program.run_finished")]
pub struct RunFinished {
    pub request: Seq,
    pub batch: Bytes,
    pub outcome: Outcome,
}

/// Sent by [`Driver`] on shutdown to cancel an active [`ProgramRun`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.program.cancel_run")]
pub struct CancelRun;

/// Asked by a blocking [`ProgramRun`] of its sync parent [`Driver`] to sleep until `deadline_millis`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.program.sleep_until")]
pub struct SleepUntil {
    pub deadline_millis: u64,
}

/// Answered by [`Driver`] once the sleep reaches `wall_millis`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.program.slept_at")]
pub struct SleptAt {
    pub wall_millis: u64,
}

/// Context for artifact reads issued by a [`ProgramRun`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.program.run_fetching")]
pub enum RunFetching {
    /// Reading the program's initial input artifact.
    Input,
    /// Reading a batch of artifacts requested by `Step::Read`.
    ReadBatch,
}

/// Context for a `ClockUntil` sleep ask delegated to [`Driver`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.program.run_sleeping")]
pub struct RunSleeping;

/// Context for a capability effect ask issued by a [`ProgramRun`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.program.run_relaying")]
pub struct RunRelaying;

/// Maximum digests requested in a single `Journal::ReadArtifacts` batch ask so each reply stays well within the
/// engine's blob budget while collapsing dozens of reads into one journal transaction.
const MOST_BATCH_READS: usize = 64;

/// Lifecycle state of one [`ProgramRun`] actor.
#[derive(Bound)]
enum RunState {
    /// Waiting on `Journal::ReadArtifact` for the invocation's input.
    LoadingInput,
    /// Waiting on batched `Journal::ReadArtifacts` replies from `Step::Read`.
    Reading { run: Handle<SuspendedRun>, targets: Vec<ErasedRef>, fetched: Vec<Option<Vec<u8>>>, next_offset: u32 },
    /// Waiting on [`Driver`]'s [`SleepUntil`] until `deadline_millis`.
    Sleeping { run: Handle<SuspendedRun>, deadline_millis: u64 },
    /// Waiting on a direct `EffectHandler` ask.
    Relaying { run: Handle<SuspendedRun> },
    /// Terminal batch sent to [`Driver`], or cancelled: it closes, and its bundle and any suspended run are dropped
    /// with it (ADR-0010).
    Finished,
}

/// What a sampled effect call asks for.
enum EffectAsk {
    Now,
    Until { deadline_millis: u64 },
    Capability { kind_id: KindId },
    Unreadable,
}

fn classify_effect(call: &EffectCall) -> EffectAsk {
    let is_now = call.kind_key == ClockNow::KEY && call.kind_id == KindId::of::<ClockNow>();
    let is_until = call.kind_key == ClockUntil::KEY && call.kind_id == KindId::of::<ClockUntil>();
    if is_now {
        return unpack::<ClockNow>(&call.payload).map_or(EffectAsk::Unreadable, |ClockNow| EffectAsk::Now);
    }
    if is_until {
        return unpack::<ClockUntil>(&call.payload)
            .map_or(EffectAsk::Unreadable, |ClockUntil { deadline_millis }| EffectAsk::Until { deadline_millis });
    }

    EffectAsk::Capability { kind_id: call.kind_id }
}

/// An instanced blocking child actor representing one program invocation, running WebAssembly steps off the step
/// barrier on the host's blocking crew (ADR-0064, ADR-0072).
#[derive(Bound)]
#[kind(name = "bloomery.program.run")]
pub struct ProgramRun {
    request: Seq,
    requested: Requested,
    declared: Declares,
    limits: RunLimits,
    capabilities: BTreeMap<KindId, ProtocolRef<EffectHandler>>,
    bundle: Handle<ProgramBundleCode>,
    state: RunState,
}

#[actor(blocking, key = u64, parent = Driver, depends(Journal))]
impl ProgramRun {
    /// Keeps the compiled bundle handle and asks the journal for the input artifact: zero WASM work runs in `begin` so
    /// [`Driver`] can spawn bursts cheaply and the blocking crew schedules execution fairly across worker cores.
    fn begin(config: RunConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        let bundle = turn.take(config.bundle)?;
        turn.to(path::<Journal>(()))
            .ask(&ReadArtifact { digest: config.requested.input.digest() }, &RunFetching::Input)?;

        Ok(Self {
            request: config.request,
            requested: config.requested,
            declared: config.declared,
            limits: config.limits,
            capabilities: config.capabilities,
            bundle,
            state: RunState::LoadingInput,
        })
    }

    #[tell]
    fn cancel(&mut self, _: CancelRun, turn: &mut BlockingTurn<'_, Self>) -> Result<(), Fault> {
        self.state = RunState::Finished;
        turn.close();

        Ok(())
    }

    #[answer]
    fn fetched(
        &mut self,
        (answered, fetching): (Answered<ArtifactRead>, RunFetching),
        turn: &mut BlockingTurn<'_, Self>,
    ) -> Result<(), Fault> {
        match fetching {
            RunFetching::Input => self.input_read(answered, turn),
            RunFetching::ReadBatch => Ok(()),
        }
    }

    #[answer]
    fn fetched_batch(
        &mut self,
        (answered, fetching): (Answered<ArtifactsRead>, RunFetching),
        turn: &mut BlockingTurn<'_, Self>,
    ) -> Result<(), Fault> {
        match fetching {
            RunFetching::ReadBatch => self.artifacts_read(answered, turn),
            RunFetching::Input => Ok(()),
        }
    }

    #[answer]
    fn slept(
        &mut self,
        (answered, RunSleeping): (Answered<SleptAt>, RunSleeping),
        turn: &mut BlockingTurn<'_, Self>,
    ) -> Result<(), Fault> {
        let RunState::Sleeping { run, deadline_millis } = mem::replace(&mut self.state, RunState::Finished) else {
            return Ok(());
        };
        let wall_millis = match answered {
            Answered::Yes(SleptAt { wall_millis }) => wall_millis,
            Answered::No(why) => {
                let detail = text!("the run's sleep did not end: {why:?}");
                return self.finish_fault(FaultReason::Failed, detail, turn);
            }
        };
        if wall_millis < deadline_millis {
            return self.start_sleep(run, deadline_millis, turn);
        }

        let reply = Self::clock_reply(wall_millis)?;
        self.resume_and_drive(run, ResumeInput::EffectReply(reply), turn)
    }

    #[answer]
    fn relayed(
        &mut self,
        (answered, RunRelaying): (Answered<EffectHandled>, RunRelaying),
        turn: &mut BlockingTurn<'_, Self>,
    ) -> Result<(), Fault> {
        let RunState::Relaying { run } = mem::replace(&mut self.state, RunState::Finished) else {
            return Ok(());
        };
        let (reason, detail) = match answered {
            Answered::Yes(EffectHandled::Replied { reply }) => {
                let Ok(effect_result) = unpack::<EffectResult>(turn.read(&reply)) else {
                    return self.finish_fault(FaultReason::Failed, text!("the effect's reply does not read"), turn);
                };
                return self.resume_and_drive(run, ResumeInput::EffectReply(effect_result), turn);
            }
            Answered::Yes(EffectHandled::Denied { detail }) => {
                (FaultReason::DisallowedEffect, Str::copy_str(turn.read_utf8(&detail)))
            }
            Answered::Yes(EffectHandled::Failed { detail }) => {
                (FaultReason::Failed, Str::copy_str(turn.read_utf8(&detail)))
            }
            Answered::No(why) => (FaultReason::Failed, text!("the capability's handler did not answer: {why:?}")),
        };

        self.finish_fault(reason, detail, turn)
    }
}

impl ProgramRun {
    fn input_read(&mut self, answered: Answered<ArtifactRead>, turn: &mut BlockingTurn<'_, Self>) -> Result<(), Fault> {
        if !matches!(self.state, RunState::LoadingInput) {
            return Ok(());
        }
        let input = self.requested.input;
        let payload = match answered {
            Answered::Yes(ArtifactRead::Found { kind_key, kind_id, payload })
                if kind_key == input.kind_key() && kind_id == input.kind_id() =>
            {
                payload
            }
            Answered::Yes(ArtifactRead::Found { .. }) => {
                return self.finish_fault(FaultReason::InputType, text!("the input is kept as another kind"), turn);
            }
            Answered::Yes(ArtifactRead::Missing) => {
                return self.finish_fault(FaultReason::InputMissing, text!("the journal keeps no such input"), turn);
            }
            Answered::Yes(ArtifactRead::Corrupt) => {
                return self.finish_fault(FaultReason::Failed, text!("the input is corrupt"), turn);
            }
            Answered::Yes(ArtifactRead::Failed) => {
                return self.finish_fault(FaultReason::Failed, text!("the input could not be read"), turn);
            }
            Answered::No(why) => {
                let detail = text!("the input could not be read: {why:?}");
                return self.finish_fault(FaultReason::Failed, detail, turn);
            }
        };

        let request = StartRequest {
            name: self.requested.program.name,
            input_ref: input,
            input_bytes: turn.read(&payload).to_vec(),
        };
        let limits = ExecutionLimits {
            fuel_per_run: self.limits.fuel_per_run,
            memory_limit_bytes: usize::try_from(self.limits.memory_limit_bytes).unwrap_or(usize::MAX),
        };
        let cancel = turn.cancel_hook();
        let step = turn.resource(&self.bundle)?.start(request, limits, cancel);

        match step {
            ExecutionStep::NeedRead { run, targets } => {
                let run = turn.keep(run)?;
                self.begin_reads(run, targets, turn)
            }
            ExecutionStep::NeedEffect { run, call } => {
                let run = turn.keep(run)?;
                self.handle_effect(run, &call, turn)
            }
            ExecutionStep::Done { result, batch } => self.finish_done(result, batch, turn),
            ExecutionStep::Fault { reason, detail } => self.finish_fault(reason, detail, turn),
            ExecutionStep::NeedBundle => {
                self.finish_fault(FaultReason::Failed, text!("the compiled bundle was unavailable"), turn)
            }
        }
    }

    fn artifacts_read(
        &mut self,
        answered: Answered<ArtifactsRead>,
        turn: &mut BlockingTurn<'_, Self>,
    ) -> Result<(), Fault> {
        let RunState::Reading { targets, fetched, next_offset, .. } = &mut self.state else {
            return Ok(());
        };
        let items = match answered {
            Answered::Yes(ArtifactsRead::Read { items }) => items,
            Answered::Yes(ArtifactsRead::Failed) => {
                return self.finish_fault(
                    FaultReason::Failed,
                    text!("an artifact the run reads could not be read"),
                    turn,
                );
            }
            Answered::No(why) => {
                let detail = text!("an artifact the run reads could not be read: {why:?}");
                return self.finish_fault(FaultReason::Failed, detail, turn);
            }
        };

        let start = fetched.len();
        let offset_usize = usize::try_from(*next_offset).unwrap_or(usize::MAX);
        let expected = offset_usize.saturating_sub(start);
        if items.len() != expected {
            return self.finish_fault(FaultReason::Failed, text!("an artifact the run reads could not be read"), turn);
        }

        for (offset, item) in items.into_iter().enumerate() {
            let Some(&target) = targets.get(start + offset) else {
                return self.finish_fault(
                    FaultReason::Failed,
                    text!("an artifact the run reads could not be read"),
                    turn,
                );
            };
            let resolved = match item {
                ArtifactRead::Found { kind_key, kind_id, payload }
                    if kind_key == target.kind_key() && kind_id == target.kind_id() =>
                {
                    Some(turn.read(&payload).to_vec())
                }
                ArtifactRead::Found { .. } | ArtifactRead::Missing => None,
                ArtifactRead::Corrupt => {
                    return self.finish_fault(FaultReason::Failed, text!("an artifact the run reads is corrupt"), turn);
                }
                ArtifactRead::Failed => {
                    return self.finish_fault(
                        FaultReason::Failed,
                        text!("an artifact the run reads could not be read"),
                        turn,
                    );
                }
            };
            fetched.push(resolved);
        }

        if offset_usize < targets.len() {
            let batch_end = offset_usize.saturating_add(MOST_BATCH_READS).min(targets.len());
            let digests = targets[offset_usize..batch_end].iter().map(ErasedRef::digest).collect();
            *next_offset = u32::try_from(batch_end).unwrap_or(u32::MAX);
            turn.to(path::<Journal>(())).ask(&ReadArtifacts { digests }, &RunFetching::ReadBatch)?;
            return Ok(());
        }

        let RunState::Reading { run, fetched, .. } = mem::replace(&mut self.state, RunState::Finished) else {
            return Ok(());
        };

        self.resume_and_drive(run, ResumeInput::Artifacts(fetched), turn)
    }

    fn resume_and_drive(
        &mut self,
        mut run: Handle<SuspendedRun>,
        mut input: ResumeInput,
        turn: &mut BlockingTurn<'_, Self>,
    ) -> Result<(), Fault> {
        loop {
            let cancel = turn.cancel_hook();
            let step = turn.open(&mut run)?.resume_in_place(input, cancel);
            match step {
                InPlaceStep::NeedRead { targets } => return self.begin_reads(run, targets, turn),
                InPlaceStep::NeedEffect { call } => match self.try_inline_clock(&call, turn)? {
                    Some(reply) => input = ResumeInput::EffectReply(reply),
                    None => return self.handle_effect(run, &call, turn),
                },
                InPlaceStep::Done { result, batch } => {
                    return self.finish_done(result, batch, turn);
                }
                InPlaceStep::Fault { reason, detail } => {
                    return self.finish_fault(reason, detail, turn);
                }
            }
        }
    }

    fn try_inline_clock(
        &self,
        call: &EffectCall,
        turn: &BlockingTurn<'_, Self>,
    ) -> Result<Option<EffectResult>, Fault> {
        if !self.declared.allows_effect(call.kind_key) {
            return Ok(None);
        }
        let wall_millis = turn.wall_time().millis();
        match classify_effect(call) {
            EffectAsk::Now => Ok(Some(Self::clock_reply(wall_millis)?)),
            EffectAsk::Until { deadline_millis } if wall_millis >= deadline_millis => {
                Ok(Some(Self::clock_reply(wall_millis)?))
            }
            EffectAsk::Until { .. } | EffectAsk::Capability { .. } | EffectAsk::Unreadable => Ok(None),
        }
    }

    fn begin_reads(
        &mut self,
        run: Handle<SuspendedRun>,
        targets: Vec<ErasedRef>,
        turn: &mut BlockingTurn<'_, Self>,
    ) -> Result<(), Fault> {
        if targets.is_empty() {
            return self.resume_and_drive(run, ResumeInput::Artifacts(Vec::new()), turn);
        }
        let Ok(batch_end_u32) = u32::try_from(targets.len().min(MOST_BATCH_READS)) else {
            return self.finish_fault(FaultReason::Failed, text!("the run asked to read too many artifacts"), turn);
        };
        let batch_end = usize::try_from(batch_end_u32).unwrap_or(usize::MAX);
        let digests = targets[..batch_end].iter().map(ErasedRef::digest).collect();
        turn.to(path::<Journal>(())).ask(&ReadArtifacts { digests }, &RunFetching::ReadBatch)?;
        let fetched = Vec::with_capacity(targets.len());
        self.state = RunState::Reading { run, targets, fetched, next_offset: batch_end_u32 };

        Ok(())
    }

    fn handle_effect(
        &mut self,
        run: Handle<SuspendedRun>,
        call: &EffectCall,
        turn: &mut BlockingTurn<'_, Self>,
    ) -> Result<(), Fault> {
        if self.declared.mode == Mode::Pure {
            return self.finish_fault(FaultReason::DisallowedEffect, text!("a pure program asked for an effect"), turn);
        }
        if !self.declared.effects.contains(&call.kind_key) {
            let detail = text!("the program did not declare the effect of kind {:?}", call.kind_key);
            return self.finish_fault(FaultReason::DisallowedEffect, detail, turn);
        }
        match classify_effect(call) {
            EffectAsk::Now => {
                let reply = Self::clock_reply(turn.wall_time().millis())?;
                self.resume_and_drive(run, ResumeInput::EffectReply(reply), turn)
            }
            EffectAsk::Until { deadline_millis } => {
                let wall_millis = turn.wall_time().millis();
                if wall_millis >= deadline_millis {
                    let reply = Self::clock_reply(wall_millis)?;
                    return self.resume_and_drive(run, ResumeInput::EffectReply(reply), turn);
                }
                self.start_sleep(run, deadline_millis, turn)
            }
            EffectAsk::Capability { kind_id } if !is_clock(kind_id) => {
                let Some(&handler) = self.capabilities.get(&kind_id) else {
                    let detail = text!("no capability serves the effect of kind {:?}", call.kind_key);
                    return self.finish_fault(FaultReason::DisallowedEffect, detail, turn);
                };
                let Ok(call_bytes) = turn.put(to_bytes(call)?) else {
                    return Err(Fault::new(&Unput)?);
                };
                turn.to(handler).ask(&HandleEffect { call: call_bytes }, &RunRelaying)?;
                self.state = RunState::Relaying { run };
                Ok(())
            }
            EffectAsk::Capability { .. } => {
                let detail = text!("no capability serves the effect of kind {:?}", call.kind_key);
                self.finish_fault(FaultReason::DisallowedEffect, detail, turn)
            }
            EffectAsk::Unreadable => {
                self.finish_fault(FaultReason::Failed, text!("the run's clock effect does not read"), turn)
            }
        }
    }

    fn start_sleep(
        &mut self,
        run: Handle<SuspendedRun>,
        deadline_millis: u64,
        turn: &mut BlockingTurn<'_, Self>,
    ) -> Result<(), Fault> {
        turn.to(turn.parent()).ask(&SleepUntil { deadline_millis }, &RunSleeping)?;
        self.state = RunState::Sleeping { run, deadline_millis };

        Ok(())
    }

    fn finish_done(
        &mut self,
        result: ErasedRef,
        mut batch: Batch,
        turn: &mut BlockingTurn<'_, Self>,
    ) -> Result<(), Fault> {
        if let Err(error) = verify_output(result, &batch, self.declared.kind_key, self.declared.kind_id) {
            return self.finish_fault(error.reason(), text!("{error}"), turn);
        }
        let transition = Transition { program: self.requested.program, input: self.requested.input, result };
        batch.event(&transition, Cause::Entry(self.request))?;
        let Ok(batch) = turn.put(to_bytes(&batch)?) else {
            return self.finish_fault(
                FaultReason::Failed,
                text!("the run's output is larger than the engine's budget for blobs"),
                turn,
            );
        };
        self.send_finished(batch, Outcome::Transition { result }, turn)
    }

    fn finish_fault(
        &mut self,
        reason: FaultReason,
        detail: Str,
        turn: &mut BlockingTurn<'_, Self>,
    ) -> Result<(), Fault> {
        let detail = cut(detail, self.limits.most_fault_detail_bytes);
        let detail_utf8 = put_detail(&detail, turn)?;
        let fault = crate::Fault { program: self.requested.program, input: self.requested.input, reason, detail };
        let mut batch = Batch::new();
        batch.event(&fault, Cause::Entry(self.request))?;
        let batch = pack(&batch, turn)?;
        self.send_finished(batch, Outcome::Fault { reason, detail: detail_utf8 }, turn)
    }

    fn send_finished(
        &mut self,
        batch: Bytes,
        outcome: Outcome,
        turn: &mut BlockingTurn<'_, Self>,
    ) -> Result<(), Fault> {
        self.state = RunState::Finished;
        turn.to(turn.parent()).send(&RunFinished { request: self.request, batch, outcome })?;
        turn.close();

        Ok(())
    }

    fn clock_reply(millis: u64) -> Result<EffectResult, Fault> {
        let time = ClockTime { millis };
        Ok(EffectResult { kind_key: ClockTime::KEY, kind_id: KindId::of::<ClockTime>(), payload: to_bytes(&time)? })
    }
}
