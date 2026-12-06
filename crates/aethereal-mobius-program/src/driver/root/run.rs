//! One program invocation as its own actor (`/driver/<request_seq>`): owns its compiled bundle handle and isolated
//! Wasmtime store, executes WASM steps directly on its own actor worker thread, fans out reads and effects without
//! funneling through [`Driver`], and closes once it hands its terminal batch back to [`Driver`].

use super::{Declares, Driver, Outcome, Unput, is_clock, pack};
use crate::driver::executor::{ExecutionLimits, ExecutionStep, InPlaceStep, ProgramBundleCode, SuspendedRun};
use crate::driver::mail::{EffectHandled, EffectHandler, HandleEffect};
use crate::{
    ClockNow, ClockTime, ClockUntil, EffectCall, EffectResult, FaultReason, Mode, Requested, ResumeInput, StartRequest,
    Transition, unpack, verify_output,
};
use aethereal_actor::{Answered, Beginning, Bytes, Fault, Given, Handle, ProtocolRef, Sleep, Slept, Turn, actor, path};
use aethereal_data::{Bound, Kind, KindId, Plain, to_bytes};
use aethereal_mobius_journal::{ArtifactRead, Batch, Cause, ErasedRef, Journal, ReadArtifact, Seq};
use alloc::collections::BTreeMap;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use core::mem;
use core::time::Duration;

/// Limits carried into a [`ProgramRun`] child actor.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "mobius.program.run_limits")]
pub struct RunLimits {
    pub fuel_per_run: u64,
    pub memory_limit_bytes: u64,
    pub most_fault_detail_bytes: u32,
}

/// Configuration for one [`ProgramRun`] invocation actor.
#[derive(Bound)]
#[kind(name = "mobius.program.run_config")]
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
#[kind(name = "mobius.program.run_finished")]
pub struct RunFinished {
    pub request: Seq,
    pub batch: Bytes,
    pub outcome: Outcome,
}

/// Sent by [`Driver`] on shutdown to cancel an active [`ProgramRun`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "mobius.program.cancel_run")]
pub struct CancelRun;

/// Context for artifact reads issued by a [`ProgramRun`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "mobius.program.run_fetching")]
pub enum RunFetching {
    /// Reading the program's initial input artifact.
    Input,
    /// Reading the `index`th artifact requested by `Step::Read`.
    Read { index: u32 },
}

/// Context for a `ClockUntil` sleep timer issued by a [`ProgramRun`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "mobius.program.run_sleeping")]
pub struct RunSleeping;

/// Context for a capability effect ask issued by a [`ProgramRun`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "mobius.program.run_relaying")]
pub struct RunRelaying;

/// Maximum concurrent `Journal::ReadArtifact` asks a single run keeps in flight during one `Step::Read` round.
const MOST_INFLIGHT_READS: u32 = 64;

/// One slot of an in-flight `Step::Read` fan-out.
#[derive(Bound)]
enum ReadSlot {
    Waiting,
    Found(Bytes),
    Missing,
}

/// Lifecycle state of one [`ProgramRun`] actor.
#[derive(Bound)]
enum RunState {
    /// Waiting on `Journal::ReadArtifact` for the invocation's input.
    LoadingInput,
    /// Waiting on fanned-out `Journal::ReadArtifact` replies from `Step::Read`.
    Reading { run: Handle<SuspendedRun>, targets: Vec<ErasedRef>, slots: Vec<ReadSlot>, next_ask: u32, remaining: u32 },
    /// Waiting on `Sleep` (`Runner::Io`) until `deadline_millis`.
    Sleeping { run: Handle<SuspendedRun>, deadline_millis: u64 },
    /// Waiting on a direct `EffectHandler` ask.
    Relaying { run: Handle<SuspendedRun> },
    /// Terminal batch sent to [`Driver`]; closing next step.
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

/// An instanced child actor representing one program invocation, running directly on actor worker threads.
#[derive(Bound)]
#[kind(name = "mobius.program.run")]
pub struct ProgramRun {
    request: Seq,
    requested: Requested,
    declared: Declares,
    limits: RunLimits,
    capabilities: BTreeMap<KindId, ProtocolRef<EffectHandler>>,
    bundle: Handle<ProgramBundleCode>,
    state: RunState,
}

#[actor(key = u64, parent = Driver, depends(Journal))]
impl ProgramRun {
    /// Keeps the compiled bundle handle and asks the journal for the input artifact: zero WASM work runs in `begin` so
    /// [`Driver`] can spawn bursts cheaply and the engine distributes execution across worker cores.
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
    fn cancel(&mut self, _: CancelRun, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.drop_run(turn)?;
        turn.close();

        Ok(())
    }

    #[answer]
    fn fetched(
        &mut self,
        (answered, fetching): (Answered<ArtifactRead>, RunFetching),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        match fetching {
            RunFetching::Input => self.input_read(answered, turn),
            RunFetching::Read { index } => self.artifact_read(index, answered, turn),
        }
    }

    #[answer]
    fn slept(
        &mut self,
        (answered, RunSleeping): (Answered<Slept>, RunSleeping),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let RunState::Sleeping { run, deadline_millis } = mem::replace(&mut self.state, RunState::Finished) else {
            return Ok(());
        };
        if let Answered::No(why) = answered {
            let _dropped = turn.give(run)?;
            let detail = format!("the run's sleep did not end: {why:?}");
            return self.finish_fault(FaultReason::Failed, &detail, turn);
        }

        let wall_millis = turn.wall_time().millis();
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
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let RunState::Relaying { run } = mem::replace(&mut self.state, RunState::Finished) else {
            return Ok(());
        };
        let (reason, detail) = match answered {
            Answered::Yes(EffectHandled::Replied { reply }) => {
                let Ok(effect_result) = unpack::<EffectResult>(turn.read(&reply)) else {
                    let _dropped = turn.give(run)?;
                    return self.finish_fault(FaultReason::Failed, "the effect's reply does not read", turn);
                };
                return self.resume_and_drive(run, ResumeInput::EffectReply(effect_result), turn);
            }
            Answered::Yes(EffectHandled::Denied { detail }) => {
                (FaultReason::DisallowedEffect, String::from_utf8_lossy(turn.read(detail.as_bytes())).into_owned())
            }
            Answered::Yes(EffectHandled::Failed { detail }) => {
                (FaultReason::Failed, String::from_utf8_lossy(turn.read(detail.as_bytes())).into_owned())
            }
            Answered::No(why) => (FaultReason::Failed, format!("the capability's handler did not answer: {why:?}")),
        };
        let _dropped = turn.give(run)?;

        self.finish_fault(reason, &detail, turn)
    }
}

impl ProgramRun {
    fn input_read(&mut self, answered: Answered<ArtifactRead>, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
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
                return self.finish_fault(FaultReason::InputType, "the input is kept as another kind", turn);
            }
            Answered::Yes(ArtifactRead::Missing) => {
                return self.finish_fault(FaultReason::InputMissing, "the journal keeps no such input", turn);
            }
            Answered::Yes(ArtifactRead::Corrupt) => {
                return self.finish_fault(FaultReason::Failed, "the input is corrupt", turn);
            }
            Answered::Yes(ArtifactRead::Failed) => {
                return self.finish_fault(FaultReason::Failed, "the input could not be read", turn);
            }
            Answered::No(why) => {
                let detail = format!("the input could not be read: {why:?}");
                return self.finish_fault(FaultReason::Failed, &detail, turn);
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
        let step = turn.resource(&self.bundle)?.start(request, limits);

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
            ExecutionStep::Fault { reason, detail } => self.finish_fault(reason, &detail, turn),
            ExecutionStep::NeedBundle => {
                self.finish_fault(FaultReason::Failed, "the compiled bundle was unavailable", turn)
            }
        }
    }

    fn artifact_read(
        &mut self,
        index: u32,
        answered: Answered<ArtifactRead>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let RunState::Reading { targets, slots, next_ask, remaining, .. } = &mut self.state else {
            return Ok(());
        };
        let slot_index = usize::try_from(index).unwrap_or(usize::MAX);
        let Some(target) = targets.get(slot_index).copied() else {
            return Ok(());
        };
        let Some(slot) = slots.get_mut(slot_index) else {
            return Ok(());
        };

        let resolved = match answered {
            Answered::Yes(ArtifactRead::Found { kind_key, kind_id, payload })
                if kind_key == target.kind_key() && kind_id == target.kind_id() =>
            {
                ReadSlot::Found(payload)
            }
            Answered::Yes(ArtifactRead::Found { .. } | ArtifactRead::Missing) => ReadSlot::Missing,
            Answered::Yes(ArtifactRead::Corrupt) => {
                self.drop_run(turn)?;
                return self.finish_fault(FaultReason::Failed, "an artifact the run reads is corrupt", turn);
            }
            Answered::Yes(ArtifactRead::Failed) => {
                self.drop_run(turn)?;
                return self.finish_fault(FaultReason::Failed, "an artifact the run reads could not be read", turn);
            }
            Answered::No(why) => {
                self.drop_run(turn)?;
                let detail = format!("an artifact the run reads could not be read: {why:?}");
                return self.finish_fault(FaultReason::Failed, &detail, turn);
            }
        };
        if matches!(slot, ReadSlot::Waiting) {
            *slot = resolved;
            *remaining = remaining.saturating_sub(1);
        }

        if let Some(next_target) = usize::try_from(*next_ask).ok().and_then(|pos| targets.get(pos).copied()) {
            let ask_index = *next_ask;
            *next_ask = next_ask.saturating_add(1);
            turn.to(path::<Journal>(()))
                .ask(&ReadArtifact { digest: next_target.digest() }, &RunFetching::Read { index: ask_index })?;
        }

        if *remaining > 0 {
            return Ok(());
        }

        let RunState::Reading { run, slots, .. } = mem::replace(&mut self.state, RunState::Finished) else {
            return Ok(());
        };
        let artifacts = slots
            .into_iter()
            .map(|slot| match slot {
                ReadSlot::Found(bytes) => Some(turn.read(&bytes).to_vec()),
                ReadSlot::Missing | ReadSlot::Waiting => None,
            })
            .collect();

        self.resume_and_drive(run, ResumeInput::Artifacts(artifacts), turn)
    }

    fn resume_and_drive(
        &mut self,
        mut run: Handle<SuspendedRun>,
        mut input: ResumeInput,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        loop {
            let step = turn.open(&mut run)?.resume_in_place(input);
            match step {
                InPlaceStep::NeedRead { targets } => return self.begin_reads(run, targets, turn),
                InPlaceStep::NeedEffect { call } => match self.try_inline_clock(&call, turn)? {
                    Some(reply) => input = ResumeInput::EffectReply(reply),
                    None => return self.handle_effect(run, &call, turn),
                },
                InPlaceStep::Done { result, batch } => {
                    let _dropped = turn.give(run)?;
                    return self.finish_done(result, batch, turn);
                }
                InPlaceStep::Fault { reason, detail } => {
                    let _dropped = turn.give(run)?;
                    return self.finish_fault(reason, &detail, turn);
                }
            }
        }
    }

    fn try_inline_clock(&self, call: &EffectCall, turn: &Turn<'_, Self>) -> Result<Option<EffectResult>, Fault> {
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
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        if targets.is_empty() {
            return self.resume_and_drive(run, ResumeInput::Artifacts(Vec::new()), turn);
        }
        let Ok(total) = u32::try_from(targets.len()) else {
            let _dropped = turn.give(run)?;
            return self.finish_fault(FaultReason::Failed, "the run asked to read too many artifacts", turn);
        };
        let initial = total.min(MOST_INFLIGHT_READS);
        for index in 0..initial {
            let target = targets[usize::try_from(index).unwrap_or(usize::MAX)];
            turn.to(path::<Journal>(()))
                .ask(&ReadArtifact { digest: target.digest() }, &RunFetching::Read { index })?;
        }
        let slots = targets.iter().map(|_| ReadSlot::Waiting).collect();
        self.state = RunState::Reading { run, targets, slots, next_ask: initial, remaining: total };

        Ok(())
    }

    fn handle_effect(
        &mut self,
        run: Handle<SuspendedRun>,
        call: &EffectCall,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        if self.declared.mode == Mode::Pure {
            let _dropped = turn.give(run)?;
            return self.finish_fault(FaultReason::DisallowedEffect, "a pure program asked for an effect", turn);
        }
        if !self.declared.effects.contains(&call.kind_key) {
            let _dropped = turn.give(run)?;
            let detail = format!("the program did not declare the effect of kind {:?}", call.kind_key);
            return self.finish_fault(FaultReason::DisallowedEffect, &detail, turn);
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
                    let _dropped = turn.give(run)?;
                    let detail = format!("no capability serves the effect of kind {:?}", call.kind_key);
                    return self.finish_fault(FaultReason::DisallowedEffect, &detail, turn);
                };
                let Ok(call_bytes) = turn.put(to_bytes(call)?) else {
                    let _dropped = turn.give(run)?;
                    return Err(Fault::new(&Unput)?);
                };
                turn.to(handler).ask(&HandleEffect { call: call_bytes }, &RunRelaying)?;
                self.state = RunState::Relaying { run };
                Ok(())
            }
            EffectAsk::Capability { .. } => {
                let _dropped = turn.give(run)?;
                let detail = format!("no capability serves the effect of kind {:?}", call.kind_key);
                self.finish_fault(FaultReason::DisallowedEffect, &detail, turn)
            }
            EffectAsk::Unreadable => {
                let _dropped = turn.give(run)?;
                self.finish_fault(FaultReason::Failed, "the run's clock effect does not read", turn)
            }
        }
    }

    fn start_sleep(
        &mut self,
        run: Handle<SuspendedRun>,
        deadline_millis: u64,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let left_millis = deadline_millis.saturating_sub(turn.wall_time().millis());
        let until = turn.now() + Duration::from_millis(left_millis);
        turn.run(&Sleep { until }, &RunSleeping)?;
        self.state = RunState::Sleeping { run, deadline_millis };

        Ok(())
    }

    fn finish_done(&mut self, result: ErasedRef, mut batch: Batch, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if let Err(error) = verify_output(result, &batch, self.declared.kind_key, self.declared.kind_id) {
            let detail = format!("{error}");
            return self.finish_fault(error.reason(), &detail, turn);
        }
        let transition = Transition { program: self.requested.program, input: self.requested.input, result };
        batch.event(&transition, Cause::Entry(self.request))?;
        let Ok(batch) = turn.put(to_bytes(&batch)?) else {
            return self.finish_fault(
                FaultReason::Failed,
                "the run's output is larger than the engine's budget for blobs",
                turn,
            );
        };
        self.send_finished(batch, Outcome::Transition { result }, turn)
    }

    fn finish_fault(&mut self, reason: FaultReason, detail: &str, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let limit = usize::try_from(self.limits.most_fault_detail_bytes).unwrap_or(usize::MAX);
        let detail = &detail[..detail.floor_char_boundary(limit)];
        let fault = crate::Fault {
            program: self.requested.program,
            input: self.requested.input,
            reason,
            detail: String::from(detail),
        };
        let mut batch = Batch::new();
        batch.event(&fault, Cause::Entry(self.request))?;
        let batch = pack(&batch, turn)?;
        let Ok(detail_utf8) = turn.put_utf8_owned(String::from(detail)) else {
            return Err(Fault::new(&Unput)?);
        };
        self.send_finished(batch, Outcome::Fault { reason, detail: detail_utf8 }, turn)
    }

    fn send_finished(&mut self, batch: Bytes, outcome: Outcome, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.state = RunState::Finished;
        turn.to(turn.parent()).send(&RunFinished { request: self.request, batch, outcome })?;
        turn.close();

        Ok(())
    }

    fn drop_run(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let run = match mem::replace(&mut self.state, RunState::Finished) {
            RunState::Reading { run, .. } | RunState::Sleeping { run, .. } | RunState::Relaying { run } => run,
            RunState::LoadingInput | RunState::Finished => return Ok(()),
        };
        let _dropped = turn.give(run)?;

        Ok(())
    }

    fn clock_reply(millis: u64) -> Result<EffectResult, Fault> {
        let time = ClockTime { millis };
        Ok(EffectResult { kind_key: ClockTime::KEY, kind_id: KindId::of::<ClockTime>(), payload: to_bytes(&time)? })
    }
}
