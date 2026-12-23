//! A view's query bursts and fault containment: answered directly on its worker thread without compute jobs,
//! interleaved cleanly with catch-up paging, and failing immediately on a query halt.

use super::*;
use core::pin::Pin;

#[test]
fn a_burst_of_queries_is_answered_whole_inline_with_no_compute_jobs() -> Result<(), Unheard> {
    // Catches a runner that drops queued queries when a burst arrives before its view finishes opening, or routes
    // steady-state queries through compute jobs.
    let memory = Arc::new(Memory::default());
    let jobs = holding_opens(&memory);
    let mut harness = running(Arc::clone(&jobs), ReactorSettings::default())?;
    seed(&mut harness, &[Bump { by: 4 }])?;
    deploy(&mut harness, &Deployment::default().view(SUM, &views_one()))?;
    let burst = 200;
    let asked = (0..burst).map(|_| asking_direct(&mut harness, SUM, &Total)).collect::<Result<Vec<_>, _>>()?;
    settle(&mut harness);

    jobs.let_go_all();
    settle(&mut harness);

    assert_eq!(compiles(&mut harness, SUM)?, 1);
    for asked in asked {
        assert_eq!(total_of(&mut harness, asked)?, Some(4));
    }
    assert_eq!(view_faults(&mut harness)?, []);

    Ok(())
}

#[test]
fn a_view_behind_folds_between_queries_that_keep_coming() -> Result<(), Unheard> {
    // Catches a runner whose inline query handling starves log paging so a view catching up never reaches its target
    // and never unblocks a reaction reading it.
    const BUMPS: u32 = 8;
    let memory = Arc::new(Memory::default());
    let mut harness = over(&memory, ReactorSettings { view_catchup_batch_size: 1, ..Default::default() })?;
    let reactors = reactors_one();
    deploy(&mut harness, &Deployment::default().view(SUM, &views_one()).reactor(Watch::<0>::NAME, &reactors))?;
    let mut batch = Batch::new();
    for by in 1..=BUMPS {
        assert_eq!(batch.event(&Bump { by }, Cause::Seed), Ok(()));
    }
    assert_eq!(batch.event(&Ping { value: 1 }, Cause::Seed), Ok(()));
    commit(&mut harness, &batch)?;

    let mut asked = Vec::new();
    for _ in 0..10 * (BUMPS + 2) {
        asked.push(asking_direct(&mut harness, SUM, &Total)?);
        harness.step();
    }
    settle(&mut harness);

    let sum = u64::from((1..=BUMPS).sum::<u32>());
    assert_eq!(pongs(&mut harness)?, [Pong { value: 1, seen: sum }]);
    let totals = asked.into_iter().map(|asked| total_of(&mut harness, asked)).collect::<Result<Vec<_>, _>>()?;
    assert!(totals.is_sorted(), "{totals:?}");
    assert_eq!(totals.last(), Some(&Some(sum)), "{totals:?}");

    Ok(())
}

#[test]
fn a_query_that_halts_its_view_fails_it_at_once_answering_the_queries_before_it() -> Result<(), Unheard> {
    // Catches a halt read as the view's own refusal, which keeps a view whose state may be half-changed serving; one
    // whose failure waits for the next fold to be recorded, which a log that has stopped moving never brings; queries
    // after the halt put to the halted view; and the queries before it answered other than they were.
    let memory = Arc::new(Memory::default());
    let jobs = holding_opens(&memory);
    let mut harness = running(Arc::clone(&jobs), ReactorSettings::default())?;
    seed(&mut harness, &[Bump { by: 4 }])?;
    deploy(&mut harness, &Deployment::default().view(BRITTLE, &views_brittle()))?;
    // Asked while the view opens, so the three are drained together once it serves.
    let read = asking_direct(&mut harness, BRITTLE, &Probe::Read)?;
    let crack = asking_direct(&mut harness, BRITTLE, &Probe::Crack)?;
    let after = asking_direct(&mut harness, BRITTLE, &Probe::Read)?;

    jobs.let_go_all();
    settle(&mut harness);

    assert_eq!(compiles(&mut harness, BRITTLE)?, 1);
    assert_eq!(answered::<Totalled>(&mut harness, read)?, Some(Totalled { total: 4 }));
    assert_eq!(queried(&mut harness, crack)?, ViewQueried::Faulted);
    assert_eq!(queried(&mut harness, after)?, ViewQueried::Faulted);
    let faults = view_faults(&mut harness)?;
    let [fault] = faults.as_slice() else {
        panic!("the halt is recorded once, with no fold after it, not {faults:?}");
    };
    assert_eq!((fault.view, fault.reason, fault.detail.as_str()), (BRITTLE, ViewFaultReason::Trapped, "cracked"));
    let asked = asking_direct(&mut harness, BRITTLE, &Probe::Read)?;
    assert_eq!(queried(&mut harness, asked)?, ViewQueried::Faulted);
    let asked = asking(&mut harness, BRITTLE, &Probe::Read)?;
    assert_eq!(queried(&mut harness, asked)?, ViewQueried::Faulted);

    Ok(())
}

#[test]
fn a_view_and_reactor_reading_more_than_64_artifacts_pipeline_reads_in_order() -> Result<(), Unheard> {
    // Catches a read window in `ViewRunner` or `Reaction` that drops targets past `MOST_INFLIGHT_READS`, mis-indexes
    // pipelined replies, or stalls before resuming.
    let memory = Arc::new(Memory::default());
    let mut harness = over(&memory, ReactorSettings::default())?;
    deploy(
        &mut harness,
        &Deployment::default().view(Tally::NAME, &views_one()).reactor(SumNotes::NAME, &reactors_one()),
    )?;

    let mut batch = Batch::new();
    let mut refs = Vec::new();
    for text in 1_u32..=150 {
        let Ok(note_ref) = batch.stage(&Note { text }) else {
            panic!("note stages");
        };
        refs.push(note_ref);
    }
    let Ok(notes_ref) = batch.stage(&Notes { notes: refs }) else {
        panic!("notes list stages");
    };
    assert_eq!(batch.event(&Posted { notes: notes_ref }, Cause::Seed), Ok(()));
    commit(&mut harness, &batch)?;
    settle(&mut harness);

    let expected_sum: u32 = (1_u32..=150).sum();
    let asked = asking_direct(&mut harness, Tally::NAME, &Totals)?;
    settle(&mut harness);
    assert_eq!(answered::<Totaled>(&mut harness, asked)?, Some(Totaled { total: expected_sum, posts: 1 }));
    assert_eq!(pongs(&mut harness)?, [Pong { value: 150, seen: u64::from(expected_sum) }]);

    Ok(())
}

#[test]
fn a_reaction_that_suspends_on_reads_closes_with_nothing_logged_as_dropped() -> Result<(), Unheard> {
    // Catches a reaction that lets go of its bundle's code or its suspended run by giving it to no mail, which the
    // engine drops and logs as lost on every reaction, where closing drops what it holds with no record (ADR-0010).
    let mut harness = fresh()?;
    Steps::engine(harness.host()).record_turns();
    deploy(
        &mut harness,
        &Deployment::default().view(Tally::NAME, &views_one()).reactor(SumNotes::NAME, &reactors_one()),
    )?;

    commit(&mut harness, &posting(&[2, 3]))?;
    settle(&mut harness);

    assert_eq!(ask::<Totals, Totaled>(&mut harness, Tally::NAME, &Totals)?, Some(Totaled { total: 5, posts: 1 }));
    assert_eq!(pongs(&mut harness)?, [Pong { value: 2, seen: 5 }]);
    assert_eq!(dropped_by_reactions(&mut harness), Vec::<String>::new());

    Ok(())
}

#[test]
fn an_unanswered_compile_preserves_its_reason_in_view_and_reactor_faults() -> Result<(), Unheard> {
    // Catches `ViewRunner` or `Reactors` discarding `Unanswered` behind a generic string when a compiler ends without
    // answering.
    let mut harness = fresh()?;
    let (views, reactors) = (views_panicking(), reactors_panicking());
    deploy(&mut harness, &Deployment::default().view(SUM, &views).reactor(Other::<3>::NAME, &reactors))?;
    seed(&mut harness, &[Ping { value: 1 }])?;

    let v_faults = view_faults(&mut harness)?;
    assert_eq!(v_faults.len(), 1, "{v_faults:?}");
    assert_eq!(v_faults[0].reason, ViewFaultReason::Failed);
    assert!(v_faults[0].detail.contains("Ended"), "expected Unanswered::Ended, got {:?}", v_faults[0].detail);

    let r_faults = reactor_faults(&mut harness)?;
    assert_eq!(r_faults.len(), 1, "{r_faults:?}");
    assert_eq!(r_faults[0].reason, ReactorFaultReason::Failed);
    assert!(r_faults[0].detail.contains("Ended"), "expected Unanswered::Ended, got {:?}", r_faults[0].detail);

    Ok(())
}

#[test]
fn a_cancelled_blocking_reaction_unwinds_without_committing_on_stop() -> Result<(), Unheard> {
    // Catches `Reaction` regressing to a sync actor or ignoring `Reactors::stop` (`turn.interrupt`),
    // which would let a queued blocking reaction execute and commit after shutdown began.
    use aethereal_actor::Declared;
    use aethereal_bloomery_journal::Vault;
    use core::task::{Context, Poll, Waker};

    assert!(Declared::of::<Reaction>().is_blocking());

    let memory = Arc::new(Memory::default());
    let mut harness = over(&memory, ReactorSettings::default())?;
    deploy(&mut harness, &Deployment::default().reactor(SumNotes::NAME, &reactors_one()))?;
    // Warm the compiled reactor bundle with one settled reaction so the second reaction spawns directly.
    commit(&mut harness, &posting(&[1]))?;
    settle(&mut harness);
    assert_eq!(pongs(&mut harness)?.len(), 1);
    let head_before = log(&mut harness)?.len();

    // Queue a second reaction and step sync turns until its blocking turn is in flight, before pumping it.
    commit(&mut harness, &posting(&[2]))?;
    for _ in 0..32 {
        harness.step();
        if !Steps::engine(harness.host()).blocking_in_flight().is_empty() {
            break;
        }
    }
    assert!(
        !Steps::engine(harness.host()).blocking_in_flight().is_empty(),
        "the spawned blocking Reaction has a turn in flight"
    );

    // Quitting broadcasts `Stop`; `Reactors::stop` interrupts the blocking child before its turn executes.
    Steps::engine(harness.host()).quit();
    settle(&mut harness);
    assert!(
        Steps::engine(harness.host()).blocking_in_flight().is_empty(),
        "no blocking reaction remains in flight after stop"
    );
    drop(harness);

    // Verify from the persisted journal entries that only the `Posted` entry landed after `head_before`:
    // neither a second `Pong` nor a spurious `ReactorFault` was committed by the cancelled reaction.
    let mut reading = memory.read_entries(Seq::ZERO, 1_000);
    let mut cx = Context::from_waker(Waker::noop());
    let Poll::Ready(Ok(page)) = Pin::new(&mut reading).poll(&mut cx) else {
        panic!("in-memory vault reads synchronously");
    };
    assert_eq!(
        page.entries.len(),
        head_before + 1,
        "only the second Posted entry should be in the journal; cancelled reaction must commit nothing"
    );

    Ok(())
}

#[test]
fn a_cancelled_blocking_view_worker_unwinds_without_faulting_on_stop() -> Result<(), Unheard> {
    // Catches `ViewWorker` regressing to a sync actor or `ViewRunner::stop` failing to interrupt its blocking worker
    // before shutdown completes, which would leave a fold running or record a spurious `ViewFault`.
    use crate::ViewWorker;
    use aethereal_actor::Declared;
    use aethereal_bloomery_journal::Vault;
    use core::task::{Context, Poll, Waker};

    assert!(Declared::of::<ViewWorker>().is_blocking());

    let memory = Arc::new(Memory::default());
    let mut harness = over(&memory, ReactorSettings::default())?;
    deploy(&mut harness, &Deployment::default().view(SUM, &views_one()))?;
    seed(&mut harness, &[Bump { by: 1 }])?;
    settle(&mut harness);
    let asked = asking_direct(&mut harness, SUM, &Total)?;
    settle(&mut harness);
    assert_eq!(total_of(&mut harness, asked)?, Some(1));
    let head_before = log(&mut harness)?.len();

    // Append another entry without settling and step sync turns until `ViewWorker` has `FoldEntries` in flight.
    let mut batch = Batch::new();
    batch.event(&Bump { by: 2 }, Cause::Seed).unwrap_or_else(|e| panic!("bump encodes: {e}"));
    commit(&mut harness, &batch)?;
    for _ in 0..32 {
        harness.step();
        let has_worker = Steps::engine(harness.host())
            .blocking_in_flight()
            .iter()
            .any(|flight| *flight.actor.last().kind() == ViewWorker::NAME);
        if has_worker {
            break;
        }
    }
    assert!(
        Steps::engine(harness.host())
            .blocking_in_flight()
            .iter()
            .any(|flight| *flight.actor.last().kind() == ViewWorker::NAME),
        "the blocking ViewWorker has a turn in flight"
    );

    // Quitting broadcasts `Stop`; `ViewRunner::stop` interrupts the blocking `ViewWorker` before its turn executes.
    Steps::engine(harness.host()).quit();
    settle(&mut harness);
    assert!(
        Steps::engine(harness.host()).blocking_in_flight().is_empty(),
        "no blocking ViewWorker remains in flight after stop"
    );
    drop(harness);

    // Only the second `Posted` entry should be in the journal: no spurious `ViewFault` on cancellation.
    let mut reading = memory.read_entries(Seq::ZERO, 1_000);
    let mut cx = Context::from_waker(Waker::noop());
    let Poll::Ready(Ok(page)) = Pin::new(&mut reading).poll(&mut cx) else {
        panic!("in-memory vault reads synchronously");
    };
    assert_eq!(
        page.entries.len(),
        head_before + 1,
        "only the second Posted entry should be in the journal; cancelled ViewWorker must not record a fault"
    );

    Ok(())
}
