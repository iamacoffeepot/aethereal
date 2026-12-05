//! A view's query bursts and fault containment: answered directly on its worker thread without compute jobs,
//! interleaved cleanly with catch-up paging, and failing immediately on a query halt.

use super::*;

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
    let started = settle(&mut harness);

    assert!(!started.contains(&KindId::of::<CompileViewBundle>()), "{started:?}");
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
    for _ in 0..4 * (BUMPS + 2) {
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
    let started = settle(&mut harness);

    assert!(!started.contains(&KindId::of::<CompileViewBundle>()), "{started:?}");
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
