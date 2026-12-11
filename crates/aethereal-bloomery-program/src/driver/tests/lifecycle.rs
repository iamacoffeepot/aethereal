//! The driver as it begins over a log a stop left, as it runs many requests at once, and as another appends beside it.

use super::*;
use aethereal_actor::Sleep;
use core::time::Duration;

/// A harness running the journal alone over `memory`: an engine before the driver entered it, or one that stopped
/// mid-run.
fn journal_alone(memory: &Arc<Memory>) -> Result<Harness<Desk>, Unheard> {
    let program = Desk::program().with_cycle::<()>().root_with::<Journal>(roomy());
    let mut harness = Harness::of(program)?;
    harness.set_wall_time(NOW);
    Steps::engine(harness.host()).set_jobs(Arc::new(Holding::over(Shared::over(memory), Vec::new())));

    Ok(harness)
}

#[test]
fn a_request_a_stop_left_open_fails_as_interrupted_before_any_call_is_run() -> Result<(), Unheard> {
    // Catches a driver that runs a request it finds open as it begins, which may have half run, leaves it open for
    // good, or runs a call asked as it begins before it has read the log.
    let memory = Arc::new(Memory::default());
    let (batch, program, input) = requesting::<Double>(&bundle(), 2);
    commit(&mut journal_alone(&memory)?, &batch)?;

    let mut harness = over(Shared::over(&memory))?;
    let called = call(&mut harness, program, input.erase())?;

    let entries = log(&mut harness)?;
    let interrupted = faults(&entries);
    assert_eq!(interrupted.len(), 1);
    assert_eq!((interrupted[0].0, interrupted[0].1), (Seq::new(2), Cause::Entry(Seq::new(1))));
    assert_eq!(interrupted[0].2.reason, FaultReason::Interrupted);
    assert_eq!(called, Called::Transition { seq: Seq::new(4), result: doubled_ref(4).erase() });

    Ok(())
}

#[test]
fn requests_past_the_most_runs_wait_and_run_in_the_order_made() -> Result<(), Unheard> {
    // Catches a driver that spawns every request at once past its active-run bound, runs one at a time when it may
    // run more, or dispatches waiting requests out of FIFO order.
    let mut batch = Batch::new();
    let Ok(bundle_ref) = batch.stage(&bundle()) else {
        panic!("the bundle stages");
    };
    for value in [50, 50, 50, 50] {
        let staged = batch.stage(&Number { value });
        let Ok(input) = staged else {
            panic!("a number stages");
        };
        assert_eq!(batch.event(&Requested::for_program::<Clocked>(bundle_ref, input), Cause::Seed), Ok(()));
    }
    let runner = Arc::new(Holding::over(Shared::over(&Arc::new(Memory::default())), vec![KindId::of::<Sleep>()]));
    let settings = DriverSettings { most_concurrent_runs: 1, most_suspended_runs: 1, ..DriverSettings::default() };
    let mut harness = running(Arc::clone(&runner), settings)?;
    commit(&mut harness, &batch)?;
    settle(&mut harness);

    let mut most = 0;
    let mut now_millis = NOW.millis();
    while runner.count() > 0 {
        most = most.max(runner.count());
        now_millis += 60;
        harness.set_wall_time(WallTime::from_millis(now_millis));
        harness.advance(Duration::from_millis(60));
        runner.wake_first();
        settle(&mut harness);
    }

    assert_eq!(most, 2);
    let causes: Vec<Cause> = transitions(&log(&mut harness)?).into_iter().map(|(_, cause, _)| cause).collect();
    assert_eq!(causes.len(), 4);
    let mut initial = [causes[0], causes[1]];
    initial.sort();
    assert_eq!(initial, [Cause::Entry(Seq::new(1)), Cause::Entry(Seq::new(2))]);
    assert_eq!(&causes[2..], &[Cause::Entry(Seq::new(3)), Cause::Entry(Seq::new(4))]);

    Ok(())
}

#[test]
fn an_append_that_loses_the_race_for_the_head_is_made_again_after_it() -> Result<(), Unheard> {
    // Catches a driver that answers a call unavailable, or drops its request, when another appended first.
    let memory = Arc::new(Memory::default());
    let (batch, bundle_ref, input) = seeding(&bundle(), 5);
    commit(&mut journal_alone(&memory)?, &batch)?;
    let mut rival = Batch::new();
    assert_eq!(rival.event(&Number { value: 99 }, Cause::Seed), Ok(()));

    let mut harness = over(Shared::over(&memory).contended(rival))?;
    let called = call(&mut harness, ProgramRef::of::<Double>(bundle_ref), input.erase())?;

    assert_eq!(called, Called::Transition { seq: Seq::new(4), result: doubled_ref(10).erase() });
    let entries = log(&mut harness)?;
    assert_eq!(events::<Number>(&entries).iter().map(|(seq, ..)| *seq).collect::<Vec<_>>(), [Seq::new(1), Seq::new(2)]);
    assert_eq!(events::<Requested>(&entries).len(), 1);

    Ok(())
}

#[test]
fn recovery_chunks_and_adapts_when_open_requests_exceed_journal_batch_limit() -> Result<(), Unheard> {
    // Catches `Driver::recover` packing every open request into one batch and silently abandoning recovery when the
    // journal refuses it with `Appended::TooLarge`, stranding open `Requested` entries forever.
    let memory = Arc::new(Memory::default());
    let mut seed = Batch::new();
    let Ok(bundle_ref) = seed.stage(&bundle()) else {
        panic!("the bundle stages");
    };
    let mut inputs = Vec::new();
    for value in 1..=10u32 {
        let Ok(input) = seed.stage(&Number { value }) else {
            panic!("a number stages");
        };
        inputs.push(input);
        assert_eq!(seed.event(&Requested::for_program::<Double>(bundle_ref, input), Cause::Seed), Ok(()));
    }
    commit(&mut journal_alone(&memory)?, &seed)?;

    // Restart with a journal whose `most_batch_events` is smaller than both the 10 open requests and the default
    // recovery chunk size so `Driver` must adaptively split and commit multiple recovery batches before entering Ready.
    let tight_journal = JournalSettings { most_batch_events: 3, ..roomy() };
    let program = Desk::program()
        .with_cycle::<()>()
        .root_with::<Journal>(tight_journal)
        .root_with::<Driver>(DriverSettings::default());
    let mut harness = Harness::of(program)?;
    harness.set_wall_time(NOW);
    Steps::engine(harness.host()).set_jobs(Arc::new(Holding::over(Shared::over(&memory), Vec::new())));
    Steps::engine(harness.host()).record_jobs();

    let called = call(&mut harness, ProgramRef::of::<Double>(bundle_ref), inputs[0].erase())?;

    let entries = log(&mut harness)?;
    let interrupted = faults(&entries);
    assert_eq!(interrupted.len(), 10);
    for (index, (_, cause, fault)) in interrupted.iter().enumerate() {
        let expected_seq = Seq::new(u64::try_from(index + 1).unwrap_or(0));
        assert_eq!(*cause, Cause::Entry(expected_seq));
        assert_eq!(fault.reason, FaultReason::Interrupted);
    }
    assert!(matches!(called, Called::Transition { seq, .. } if seq > interrupted[9].0), "{called:?}");

    Ok(())
}
