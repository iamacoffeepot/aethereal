//! A sampled run's effects: the driver's clock, the places a run holds while it waits on one, and the capabilities it
//! relays to their handlers.

use super::*;
use crate::EffectResult;
use crate::driver::mail::{EffectHandled, EffectHandler, HandleEffect, RegisterCapability};
use crate::samples::Waited;
use aethereal_actor::{Beginning, Fault, Held, Later, Sleep, Turn, Unanswered, actor};
use aethereal_data::{Bound, text};
use core::time::Duration;

/// The wall time `NOW` moved on by `millis`.
fn now_plus(millis: u64) -> WallTime {
    WallTime::from_millis(NOW.millis() + millis)
}

/// A harness running the journal and the driver within `settings`, holding back every sleep: the runner returned
/// beside it, to end them.
fn sleepy(settings: DriverSettings) -> Result<(Harness<Desk>, Arc<Holding>), Unheard> {
    let runner = Arc::new(Holding::over(Shared::over(&Arc::new(Memory::default())), vec![KindId::of::<Sleep>()]));
    let harness = running(Arc::clone(&runner), settings)?;

    Ok((harness, runner))
}

/// Moves the wall time to `wall_time`, and the step time on by as much, then ends the first sleep held.
fn wake(harness: &mut Harness<Desk>, runner: &Holding, wall_time: WallTime, by: Duration) {
    harness.set_wall_time(wall_time);
    harness.advance(by);
    runner.wake_first();
}

/// The result of the one transition `entries` hold caused by the request at `request`, read as a `K`.
fn made<K: Kind>(entries: &[Entry], request: u64) -> Option<Ref<K>> {
    transitions(entries)
        .into_iter()
        .find(|(_, cause, _)| *cause == Cause::Entry(Seq::new(request)))
        .and_then(|(.., transition)| transition.result.typed::<K>())
}

/// The fault `entries` hold caused by the request at `request`.
fn fault_for(entries: &[Entry], request: u64) -> Option<crate::Fault> {
    faults(entries).into_iter().find(|(_, cause, _)| *cause == Cause::Entry(Seq::new(request))).map(|(.., f)| f)
}

/// The position of the last entry of the log.
fn last(harness: &mut Harness<Desk>) -> Result<u64, Unheard> {
    Ok(log(harness)?.last().map_or(0, |entry| entry.seq.value()))
}

/// Requests `P` on the number `value`, settled so its bundle has compiled, and answers with the request's position.
fn request<P: Program<Input = Number>>(harness: &mut Harness<Desk>, value: u32) -> Result<u64, Unheard> {
    commit(harness, &requesting::<P>(&bundle(), value).0)?;
    let position = last(harness)?;
    settle(harness);

    Ok(position)
}

#[test]
fn a_sampled_runs_clock_reads_the_hosts_wall_time_and_a_deadline_passed_wakes_it_at_once() -> Result<(), Unheard> {
    // Catches a clock read from the step's time rather than the wall's, and a deadline already passed that sleeps on
    // the host's timer all the same.
    let mut harness = fresh()?;
    commit(&mut harness, &requesting::<Clocked>(&bundle(), 0).0)?;
    let jobs = settle(&mut harness);

    let waited = Waited { asked: NOW.millis(), woke: NOW.millis() };
    assert_eq!(made::<Waited>(&log(&mut harness)?, 1), Some(staged(&waited)));
    assert_eq!(count::<Sleep>(&jobs), 0);

    Ok(())
}

#[test]
fn a_deadline_to_come_sleeps_until_the_wall_time_reaches_it() -> Result<(), Unheard> {
    // Catches a run resumed as soon as its sleep ends whatever the wall time says, which answers it a time short of
    // its deadline, and a run answered the time it asked rather than the time it woke at.
    let (mut harness, runner) = sleepy(DriverSettings::default())?;
    commit(&mut harness, &requesting::<Clocked>(&bundle(), 50).0)?;
    settle(&mut harness);
    assert_eq!(runner.count(), 1);

    wake(&mut harness, &runner, now_plus(30), Duration::from_millis(50));
    settle(&mut harness);
    assert!(transitions(&log(&mut harness)?).is_empty(), "the wall time is short of the deadline");
    assert_eq!(runner.count(), 1, "the run sleeps again for what is left");

    wake(&mut harness, &runner, now_plus(52), Duration::from_millis(20));
    settle(&mut harness);
    let waited = Waited { asked: NOW.millis(), woke: NOW.millis() + 52 };
    assert_eq!(made::<Waited>(&log(&mut harness)?, 1), Some(staged(&waited)));

    Ok(())
}

#[test]
fn a_run_asleep_holds_no_place_in_flight_and_one_past_the_suspended_bound_waits_for_a_place() -> Result<(), Unheard> {
    // Catches a sleeping run that keeps its place in flight, so one sleep starves every other request, and a run that
    // finds the suspended places full and is failed or lost rather than kept in flight until one frees, or kept
    // waiting by the very run it keeps from resuming.
    let settings = DriverSettings { most_concurrent_runs: 1, most_suspended_runs: 1, ..DriverSettings::default() };
    let (mut harness, runner) = sleepy(settings)?;
    let mut batch = Batch::new();
    let seeded = batch.stage(&bundle()).and_then(|bundle| Ok((bundle, batch.stage(&Number { value: 50 })?)));
    let Ok((bundle_ref, fifty)) = seeded else {
        panic!("a bundle and a number stage");
    };
    let numbers = [80, 3, 4].map(|value| batch.stage(&Number { value }));
    let [Ok(eighty), Ok(three), Ok(four)] = numbers else {
        panic!("the numbers stage");
    };
    for request in [
        Requested::for_program::<Clocked>(bundle_ref, fifty),
        Requested::for_program::<Double>(bundle_ref, three),
        Requested::for_program::<Clocked>(bundle_ref, eighty),
        Requested::for_program::<Double>(bundle_ref, four),
    ] {
        assert_eq!(batch.event(&request, Cause::Seed), Ok(()));
    }
    commit(&mut harness, &batch)?;
    settle(&mut harness);

    let entries = log(&mut harness)?;
    assert_eq!(made::<Doubled>(&entries, 2), Some(doubled_ref(6)), "the pure run finishes while the first sleeps");
    assert_eq!(runner.count(), 2, "both sleepers occupy the active-run bound, so the fourth request waits");
    assert_eq!(transitions(&entries).len(), 1);

    wake(&mut harness, &runner, now_plus(50), Duration::from_millis(50));
    settle(&mut harness);
    let entries = log(&mut harness)?;
    let first = Waited { asked: NOW.millis(), woke: NOW.millis() + 50 };
    assert_eq!(made::<Waited>(&entries, 1), Some(staged(&first)));
    assert_eq!(
        made::<Doubled>(&entries, 4),
        Some(doubled_ref(8)),
        "the fourth request spawns and finishes once the first sleeper closes"
    );
    assert_eq!(runner.count(), 1, "the second sleeper keeps sleeping for what is left of its time");

    wake(&mut harness, &runner, now_plus(80), Duration::from_millis(30));
    settle(&mut harness);
    let second = Waited { asked: NOW.millis(), woke: NOW.millis() + 80 };
    assert_eq!(made::<Waited>(&log(&mut harness)?, 3), Some(staged(&second)));

    Ok(())
}

#[test]
fn an_effect_is_relayed_to_its_handler_and_the_run_ends_as_the_handler_answers() -> Result<(), Unheard> {
    // Catches a request not handed to its handler as the run asked it, a reply not handed back to the run, and a
    // refusal or failure read as each other or as a reply.
    let mut harness = fresh()?;
    let driver = harness.root::<Driver>();
    let handler = harness.protocol::<EffectHandler>();
    harness.tell(driver, &RegisterCapability { kind_id: KindId::of::<Ping>(), handler })?;

    let replied = request::<Pinger>(&mut harness, 7)?;
    let asked = harness.asked::<HandleEffect>()?;
    let call =
        from_bytes::<EffectCall>(harness.read(&asked.request.call).unwrap_or_default(), &mut Budget::new(1 << 16))?;
    assert_eq!(
        call,
        EffectCall { kind_key: Ping::KEY, kind_id: KindId::of::<Ping>(), payload: to_bytes(&Ping { value: 7 })? }
    );
    let reply =
        EffectResult { kind_key: Pong::KEY, kind_id: KindId::of::<Pong>(), payload: to_bytes(&Pong { value: 70 })? };
    let reply = harness.put(to_bytes(&reply)?)?;
    harness.reply(asked, &EffectHandled::Replied { reply })?;
    settle(&mut harness);
    assert_eq!(made::<Doubled>(&log(&mut harness)?, replied), Some(doubled_ref(70)));

    let denied = request::<Pinger>(&mut harness, 1)?;
    let asked = harness.asked::<HandleEffect>()?;
    let detail = harness.put_utf8(String::from("not for this program"))?;
    harness.reply(asked, &EffectHandled::Denied { detail })?;
    settle(&mut harness);
    let failed = request::<Pinger>(&mut harness, 2)?;
    let asked = harness.asked::<HandleEffect>()?;
    let detail = harness.put_utf8(String::from("the service is down"))?;
    harness.reply(asked, &EffectHandled::Failed { detail })?;
    settle(&mut harness);
    let unanswered = request::<Pinger>(&mut harness, 3)?;
    let asked = harness.asked::<HandleEffect>()?;
    harness.unanswered(asked, Unanswered::Failed)?;
    settle(&mut harness);

    let entries = log(&mut harness)?;
    let fault = |request| fault_for(&entries, request).map(|fault| (fault.reason, fault.detail));
    assert_eq!(fault(denied), Some((FaultReason::DisallowedEffect, text!("not for this program"))));
    assert_eq!(fault(failed), Some((FaultReason::Failed, text!("the service is down"))));
    assert_eq!(fault(unanswered).map(|(reason, _)| reason), Some(FaultReason::Failed));

    Ok(())
}

#[test]
fn an_effect_nothing_serves_or_any_a_pure_program_asks_for_is_disallowed() -> Result<(), Unheard> {
    // Catches an effect of a kind no handler registered for left waiting for good, and a pure program served the
    // clock a sampled one would be, which would let its result, memoized, stand for a time it read once.
    let mut harness = fresh()?;
    let unserved = request::<Pinger>(&mut harness, 1)?;
    settle(&mut harness);
    let smuggled = request::<Smuggle>(&mut harness, 1)?;
    settle(&mut harness);

    let entries = log(&mut harness)?;
    assert_eq!(fault_for(&entries, unserved).map(|fault| fault.reason), Some(FaultReason::DisallowedEffect));
    assert_eq!(fault_for(&entries, smuggled).map(|fault| fault.reason), Some(FaultReason::DisallowedEffect));

    Ok(())
}

#[test]
fn a_sampled_program_calling_an_undeclared_clock_or_capability_effect_is_disallowed() -> Result<(), Unheard> {
    // Catches `try_inline_clock` serving `ClockNow` before checking the program's declared effects, and a capability
    // handler receiving a call that the program's manifest never declared.
    let mut harness = fresh()?;
    let driver = harness.root::<Driver>();
    let handler = harness.protocol::<EffectHandler>();
    harness.tell(driver, &RegisterCapability { kind_id: KindId::of::<Ping>(), handler })?;

    let clock = request::<UndeclaredClock>(&mut harness, 1)?;
    let ping = request::<UndeclaredPing>(&mut harness, 2)?;
    settle(&mut harness);

    let entries = log(&mut harness)?;
    assert_eq!(fault_for(&entries, clock).map(|fault| fault.reason), Some(FaultReason::DisallowedEffect));
    assert_eq!(fault_for(&entries, ping).map(|fault| fault.reason), Some(FaultReason::DisallowedEffect));
    assert_eq!(harness.rest(), Vec::new(), "the registered Ping handler was never asked");

    Ok(())
}

/// A handler that holds every effect it is handed, answering none, until it is told to [`Quit`].
#[derive(Bound)]
#[kind(name = "test.program.holder")]
struct Holder {
    held: Vec<Held<EffectHandled>>,
}

/// What a [`Holder`] is made from: nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "test.program.unconfigured")]
struct Unconfigured;

/// Tells a [`Holder`] to end, owing what it holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "test.program.quit")]
struct Quit;

#[actor]
impl Holder {
    fn begin(_: Unconfigured, _: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        Ok(Self { held: Vec::new() })
    }

    #[request]
    fn handle_effect(&mut self, _: HandleEffect, turn: &mut Turn<'_, Self>) -> Result<Later<EffectHandled>, Fault> {
        let (held, later) = turn.hold();
        self.held.push(held);

        Ok(later)
    }

    #[tell]
    fn quit(&mut self, _: Quit, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        turn.close();

        Ok(())
    }
}

#[test]
fn a_handler_that_ends_fails_the_run_it_held_and_serves_no_more() -> Result<(), Unheard> {
    // Catches a run left suspended for good on a handler that ended owing its answer, and a handler that ended kept
    // registered, so every later effect of its kind is relayed to nothing.
    let mut harness = fresh()?;
    harness.add_root::<Holder>(&(), Unconfigured)?;
    let holder = harness.root::<Holder>();
    let driver = harness.root::<Driver>();
    harness.tell(driver, &RegisterCapability { kind_id: KindId::of::<Ping>(), handler: holder.protocol() })?;

    let held = request::<Pinger>(&mut harness, 1)?;
    settle(&mut harness);
    assert!(fault_for(&log(&mut harness)?, held).is_none(), "the run waits on its handler");
    assert_eq!(harness.state(holder)?.held.len(), 1);
    harness.tell(holder, &Quit)?;
    settle(&mut harness);
    let after = request::<Pinger>(&mut harness, 2)?;
    settle(&mut harness);

    let entries = log(&mut harness)?;
    assert_eq!(fault_for(&entries, held).map(|fault| fault.reason), Some(FaultReason::Failed));
    assert_eq!(fault_for(&entries, after).map(|fault| fault.reason), Some(FaultReason::DisallowedEffect));

    Ok(())
}
