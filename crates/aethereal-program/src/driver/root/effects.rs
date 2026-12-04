//! A sampled run's effects: the driver's own clock, the capabilities it relays to their handlers, and the places a run
//! holds while it waits on either (ADR-0064, §7).

use super::{Declares, Driver, Parking, Place, Relaying, Running, Sleeping, Stage, unpack};
use crate::driver::SuspendedRun;
use crate::driver::jobs::{ResumeRun, Resumed, Stepping};
use crate::driver::mail::{EffectHandled, HandleEffect};
use crate::{ClockNow, ClockTime, ClockUntil, EffectCall, EffectResult, FaultReason, Mode};
use aethereal_actor::{Answered, Bytes, Fault, Handle, Sleep, Slept, Turn};
use aethereal_data::{Kind, KindId, to_bytes};
use alloc::format;
use alloc::string::String;
use core::mem;
use core::time::Duration;

/// What an effect asks of the driver.
enum Asks {
    /// The wall time now.
    Now,
    /// A wake at the wall time `deadline_millis`.
    Until { deadline_millis: u64 },
    /// What the handler registered for the request kind `kind_id` answers.
    Capability { kind_id: KindId },
    /// Nothing it can read: one of its clock's kinds whose bytes do not read as it.
    Unreadable,
}

/// What `call` asks of the driver: its clock is named by its kinds' keys and ids both.
fn asks(call: &EffectCall) -> Asks {
    let is_now = call.kind_key == ClockNow::KEY && call.kind_id == KindId::of::<ClockNow>();
    let is_until = call.kind_key == ClockUntil::KEY && call.kind_id == KindId::of::<ClockUntil>();
    if is_now {
        return unpack::<ClockNow>(&call.payload).map_or(Asks::Unreadable, |ClockNow| Asks::Now);
    }
    if is_until {
        return unpack::<ClockUntil>(&call.payload)
            .map_or(Asks::Unreadable, |ClockUntil { deadline_millis }| Asks::Until { deadline_millis });
    }

    Asks::Capability { kind_id: call.kind_id }
}

/// Whether `kind_id` is one of the driver's clock's request kinds, which it serves itself.
pub(super) fn is_clock(kind_id: KindId) -> bool {
    kind_id == KindId::of::<ClockNow>() || kind_id == KindId::of::<ClockUntil>()
}

impl Driver {
    /// The run `number`, suspended as `run`, asks for the effect `call`, the plain bytes of an [`EffectCall`]: answered
    /// by the clock, relayed to the handler of its kind, or refused.
    pub(super) fn effect(
        &mut self,
        number: u64,
        result: Declares,
        run: Handle<SuspendedRun>,
        call: Bytes,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        // A pure run is held to its input and what it reads: its module asks for an effect only when it was not built
        // through the SDK, whose pure environment has none.
        if result.mode == Mode::Pure {
            let _dropped = turn.give(run)?;
            return self.fault(number, FaultReason::DisallowedEffect, "a pure program asked for an effect", turn);
        }

        let Ok(effect) = unpack::<EffectCall>(turn.read(&call)) else {
            let _dropped = turn.give(run)?;
            return self.fault(number, FaultReason::Failed, "the run's effect does not read", turn);
        };
        match asks(&effect) {
            Asks::Now => self.tell_time(number, result, run, turn),
            Asks::Until { deadline_millis } => self.park(number, result, run, Parking::Sleep { deadline_millis }, turn),
            Asks::Capability { kind_id } if self.capabilities.contains_key(&kind_id) => {
                self.park(number, result, run, Parking::Relay { kind_id, call }, turn)
            }
            Asks::Capability { .. } => {
                let _dropped = turn.give(run)?;
                let detail = format!("no capability serves the effect of kind {:?}", effect.kind_key);
                self.fault(number, FaultReason::DisallowedEffect, &detail, turn)
            }
            Asks::Unreadable => {
                let _dropped = turn.give(run)?;
                self.fault(number, FaultReason::Failed, "the run's clock effect does not read", turn)
            }
        }
    }

    /// Holds the run `number`, suspended as `run`, while `parking` is answered: in a place among the suspended when one
    /// is free, and otherwise in its place in flight until one is. A sleep whose deadline has passed is answered at
    /// once, and takes no place.
    fn park(
        &mut self,
        number: u64,
        result: Declares,
        run: Handle<SuspendedRun>,
        parking: Parking,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let wall = turn.wall_time().millis();
        if matches!(parking, Parking::Sleep { deadline_millis } if wall >= deadline_millis) {
            return self.tell_time(number, result, run, turn);
        }

        let most_suspended = usize::try_from(self.config.most_suspended_runs).unwrap_or(usize::MAX);
        if self.placed(Place::Suspended) >= most_suspended {
            self.set(number, Stage::Blocked { result, run, parking });
            self.blocked.push_back(number);
            return Ok(());
        }

        match parking {
            Parking::Sleep { deadline_millis } => self.sleep(number, result, run, deadline_millis, turn),
            Parking::Relay { kind_id, call } => {
                // The handler may have ended while the run waited for a place.
                let Some(&handler) = self.capabilities.get(&kind_id) else {
                    let _dropped = turn.give(run)?;
                    return self.fault(number, FaultReason::Failed, "the capability's handler ended", turn);
                };
                turn.to(handler).ask(&HandleEffect { call }, &Relaying { number })?;
                self.set(number, Stage::Relay { result, run });
                Ok(())
            }
        }
    }

    /// Sleeps the run `number`, suspended as `run`, on the host's timer for as long as the wall time is short of
    /// `deadline_millis`, which it is.
    fn sleep(
        &mut self,
        number: u64,
        result: Declares,
        run: Handle<SuspendedRun>,
        deadline_millis: u64,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let left = deadline_millis.saturating_sub(turn.wall_time().millis());
        let until = turn.now() + Duration::from_millis(left);
        let sleep = turn.run(&Sleep { until }, &Sleeping { number })?;
        self.set(number, Stage::Sleep { result, run, deadline_millis, sleep });

        Ok(())
    }

    /// The run `number` waited in flight for a place among the suspended, which is free.
    pub(super) fn unblock(&mut self, number: u64, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Some(running) = self.runs.get_mut(&number) else {
            return Ok(());
        };
        let Stage::Blocked { result, run, parking } = mem::replace(&mut running.stage, Stage::Committing) else {
            return Ok(());
        };

        self.park(number, result, run, parking, turn)
    }

    /// The sleep of the run `number` ended: it is answered the wall time, once that has reached its deadline.
    pub(super) fn woke(
        &mut self,
        number: u64,
        answered: &Answered<Slept>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        // A sleep that ends after its run was let go wakes nothing.
        let Some(Running { stage: stage @ Stage::Sleep { .. }, .. }) = self.runs.get_mut(&number) else {
            return Ok(());
        };
        let Stage::Sleep { result, run, deadline_millis, .. } = mem::replace(stage, Stage::Committing) else {
            return Ok(());
        };
        if let Answered::No(why) = answered {
            let _dropped = turn.give(run)?;
            let detail = format!("the run's sleep did not end: {why:?}");
            return self.fault(number, FaultReason::Failed, &detail, turn);
        }

        // The wall clock may lag the timer the run slept on: it sleeps again until its deadline has come.
        let wall = turn.wall_time().millis();
        if wall < deadline_millis {
            return self.sleep(number, result, run, deadline_millis, turn);
        }

        let Some(reply) = Self::time_reply(wall, turn)? else {
            let _dropped = turn.give(run)?;
            return self.fault(number, FaultReason::Failed, "the clock's reply does not fit the engine", turn);
        };
        self.wake(number, result, run, reply);

        Ok(())
    }

    /// The handler answered the effect of the run `number`: its reply resumes the run, and anything else fails it.
    pub(super) fn relayed(
        &mut self,
        number: u64,
        answered: Answered<EffectHandled>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(Running { stage: stage @ Stage::Relay { .. }, .. }) = self.runs.get_mut(&number) else {
            return Ok(());
        };
        let Stage::Relay { result, run } = mem::replace(stage, Stage::Committing) else {
            return Ok(());
        };

        let (reason, detail) = match answered {
            Answered::Yes(EffectHandled::Replied { reply }) => {
                self.wake(number, result, run, reply);
                return Ok(());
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

        self.fault(number, reason, &detail, turn)
    }

    /// The run `number`'s effect was answered with `reply`: it waits for a place in flight to resume in.
    fn wake(&mut self, number: u64, result: Declares, run: Handle<SuspendedRun>, reply: Bytes) {
        self.set(number, Stage::Woken { result, run, reply });
        self.woken.push_back(number);
    }

    /// Resumes the run `number`, whose effect was answered, in the place in flight it was given.
    pub(super) fn resume_woken(&mut self, number: u64, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Some(running) = self.runs.get_mut(&number) else {
            return Ok(());
        };
        let Stage::Woken { result, .. } = running.stage else {
            return Ok(());
        };
        let Stage::Woken { run, reply, .. } = mem::replace(&mut running.stage, Stage::Resuming { result }) else {
            return Ok(());
        };

        self.resume_with(number, run, reply, turn)
    }

    /// Answers the run `number`, suspended as `run`, the wall time now, resuming it in the place in flight it holds.
    fn tell_time(
        &mut self,
        number: u64,
        result: Declares,
        run: Handle<SuspendedRun>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let wall = turn.wall_time().millis();
        let Some(reply) = Self::time_reply(wall, turn)? else {
            let _dropped = turn.give(run)?;
            return self.fault(number, FaultReason::Failed, "the clock's reply does not fit the engine", turn);
        };
        self.set(number, Stage::Resuming { result });

        self.resume_with(number, run, reply, turn)
    }

    /// Resumes the run `number`, suspended as `run`, with `reply`, the plain bytes of its effect's [`EffectResult`].
    fn resume_with(
        &mut self,
        number: u64,
        run: Handle<SuspendedRun>,
        reply: Bytes,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let run = turn.give(run)?;
        let most_fault_detail_bytes = self.config.most_fault_detail_bytes;
        let input = Resumed::EffectReply(reply);
        turn.run(&ResumeRun { run, input, most_fault_detail_bytes }, &Stepping { number })?;

        Ok(())
    }

    /// The clock's reply of the wall time `millis`, packed as plain data and put as a blob: none when the engine has no
    /// room for it.
    fn time_reply(millis: u64, turn: &mut Turn<'_, Self>) -> Result<Option<Bytes>, Fault> {
        let time = ClockTime { millis };
        let reply =
            EffectResult { kind_key: ClockTime::KEY, kind_id: KindId::of::<ClockTime>(), payload: to_bytes(&time)? };

        Ok(turn.put(to_bytes(&reply)?).ok())
    }
}
