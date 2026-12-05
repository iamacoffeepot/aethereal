//! A view's rounds of queries: bounded however many wait, taking turns with its folds while it catches up, and a query
//! that halts its view failing it at once.

use super::*;
use crate::host::runner::MOST_QUERIES_PER_ROUND;

/// A runner holding back every round of queries until the test lets it go.
fn holding_queries(memory: &Arc<Memory>) -> Arc<Holding> {
    Arc::new(Holding::over(memory, vec![KindId::of::<QueryInstance>()]))
}

#[test]
fn a_burst_of_queries_is_answered_in_rounds_of_at_most_the_bound() -> Result<(), Unheard> {
    // Catches a runner that hands its view every query waiting in one round, whose answer then grows with the burst
    // past what one piece of mail may carry and fails a healthy view; and one that loses the queries past a round's
    // bound, or leaves them waiting once the round before is answered.
    let memory = Arc::new(Memory::default());
    let jobs = holding_opens(&memory);
    let mut harness = running(Arc::clone(&jobs), ReactorSettings::default())?;
    seed(&mut harness, &[Bump { by: 4 }])?;
    deploy(&mut harness, &Deployment::default().view(SUM, &views_one()))?;
    let burst = 3 * MOST_QUERIES_PER_ROUND + 8;
    let asked = (0..burst).map(|_| asking_direct(&mut harness, SUM, &Total)).collect::<Result<Vec<_>, _>>()?;
    settle(&mut harness);

    jobs.let_go_all();
    let started = settle(&mut harness);

    assert_eq!(count::<QueryInstance>(&started), burst.div_ceil(MOST_QUERIES_PER_ROUND));
    for asked in asked {
        assert_eq!(total_of(&mut harness, asked)?, Some(4));
    }
    assert_eq!(view_faults(&mut harness)?, []);

    Ok(())
}

#[test]
fn a_view_behind_folds_between_rounds_of_queries_that_keep_coming() -> Result<(), Unheard> {
    // Catches a runner that always starts a round of the queries waiting before its next batch: with a query asked
    // during every round it never folds again, never tells the root it reached its target, and the reaction reading it
    // never runs.
    const BUMPS: u32 = 8;
    let memory = Arc::new(Memory::default());
    let jobs = holding_queries(&memory);
    let mut harness = running(Arc::clone(&jobs), ReactorSettings { view_catchup_batch_size: 1, ..Default::default() })?;
    let reactors = reactors_one();
    deploy(&mut harness, &Deployment::default().view(SUM, &views_one()).reactor(Watch::<0>::NAME, &reactors))?;
    // A round in flight as the log moves, so every query after it waits for the one before to be answered.
    let mut asked = vec![asking_direct(&mut harness, SUM, &Total)?];
    settle(&mut harness);
    let mut batch = Batch::new();
    for by in 1..=BUMPS {
        assert_eq!(batch.event(&Bump { by }, Cause::Seed), Ok(()));
    }
    assert_eq!(batch.event(&Ping { value: 1 }, Cause::Seed), Ok(()));
    commit(&mut harness, &batch)?;
    settle(&mut harness);

    // A query asked as each round is answered, for twice as many rounds as the log has entries left to fold, the
    // reaction's query and its pong among them.
    for _ in 0..2 * (BUMPS + 3) {
        asked.push(asking_direct(&mut harness, SUM, &Total)?);
        jobs.let_go_all();
        settle(&mut harness);
    }

    let sum = u64::from((1..=BUMPS).sum::<u32>());
    assert_eq!(pongs(&mut harness)?, [Pong { value: 1, seen: sum }]);
    jobs.let_go_all();
    settle(&mut harness);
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
    // Asked while the view opens, so the three go to it in one round.
    let read = asking_direct(&mut harness, BRITTLE, &Probe::Read)?;
    let crack = asking_direct(&mut harness, BRITTLE, &Probe::Crack)?;
    let after = asking_direct(&mut harness, BRITTLE, &Probe::Read)?;

    jobs.let_go_all();
    let started = settle(&mut harness);

    assert_eq!(count::<QueryInstance>(&started), 1);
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
