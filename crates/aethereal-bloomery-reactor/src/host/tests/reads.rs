//! What a set's reactors read: a set one of whose reactors reads a view it does not deploy is refused whole, and a
//! view a set removes runs on while an old version still reacting reads it, until a cutover or a later set lets it go.

use super::*;
use aethereal_bloomery_journal::HeadMoved;

/// The positions of the deployment's moves, in order.
fn moves(harness: &mut Harness<Desk>) -> Result<Vec<Seq>, Unheard> {
    Ok(events::<HeadMoved>(&log(harness)?).into_iter().map(|(seq, ..)| seq).collect())
}

/// Each reactor fault recorded, as its reactor, the entry it was recorded at, and its reason.
fn faulted(harness: &mut Harness<Desk>) -> Result<Vec<(ReactorName, Seq, ReactorFaultReason)>, Unheard> {
    Ok(reactor_faults(harness)?.into_iter().map(|fault| (fault.reactor, fault.entry, fault.reason)).collect())
}

/// The first set, then a set removing the sum the watch still reads, then the first set with a reactor reading a view
/// no set deploys: each refused set also adds a reactor that reads nothing, which a refusal in part would let run.
fn deploy_and_refuse_twice(harness: &mut Harness<Desk>) -> Result<(), Unheard> {
    let (views, reactors) = (views_one(), reactors_one());
    deploy(harness, &Deployment::default().view(SUM, &views).reactor(Watch::<0>::NAME, &reactors))?;
    seed(harness, &[Bump { by: 2 }])?;

    let removing = Deployment::default().reactor(Watch::<0>::NAME, &reactors).reactor(Other::<1>::NAME, &reactors);
    deploy(harness, &removing)?;
    let haunting = Deployment::default()
        .view(SUM, &views)
        .reactor(Watch::<0>::NAME, &reactors)
        .reactor(Haunted::NAME, &reactors)
        .reactor(Other::<1>::NAME, &reactors);
    deploy(harness, &haunting)?;

    Ok(())
}

#[test]
fn a_set_whose_reactor_reads_a_view_it_does_not_deploy_is_refused_whole_and_the_one_before_runs_on()
-> Result<(), Unheard> {
    // Catches a set made in part (its view removed, or its other reactors added) though one of its reactors reads a
    // view it does not deploy, which would leave that reactor failing every reaction; a refusal that stops the
    // deployment before it; and one not recorded as each such reactor's views unavailable, at the move.
    let mut harness = fresh()?;
    deploy_and_refuse_twice(&mut harness)?;

    seed(&mut harness, &[Ping { value: 1 }])?;
    seed(&mut harness, &[Bump { by: 3 }])?;
    seed(&mut harness, &[Ping { value: 2 }])?;

    assert_eq!(pongs(&mut harness)?, [Pong { value: 1, seen: 2 }, Pong { value: 2, seen: 5 }]);
    assert_eq!(total(&mut harness)?, Some(5));
    assert_eq!(events::<Ack>(&log(&mut harness)?), []);
    let moves = moves(&mut harness)?;
    assert_eq!(
        faulted(&mut harness)?,
        [
            (Watch::<0>::NAME, moves[1], ReactorFaultReason::ViewUnavailable),
            (Haunted::NAME, moves[2], ReactorFaultReason::ViewUnavailable)
        ]
    );

    Ok(())
}

#[test]
fn a_restart_refuses_the_same_set_again_records_nothing_twice_and_reacts_on() -> Result<(), Unheard> {
    // Catches a replay that makes a set it refused before the restart, one that records its faults again, and one
    // whose record of a refusal holds back a reactor of the set before it from the entries after it.
    let memory = Arc::new(Memory::default());
    {
        let mut harness = over(&memory, ReactorSettings::default())?;
        deploy_and_refuse_twice(&mut harness)?;
        seed(&mut harness, &[Ping { value: 1 }])?;
        assert_eq!(faulted(&mut harness)?.len(), 2);
    }

    let mut harness = over(&memory, ReactorSettings::default())?;
    settle(&mut harness);
    seed(&mut harness, &[Bump { by: 3 }])?;
    seed(&mut harness, &[Ping { value: 2 }])?;

    assert_eq!(pongs(&mut harness)?, [Pong { value: 1, seen: 2 }, Pong { value: 2, seen: 5 }]);
    assert_eq!(faulted(&mut harness)?.len(), 2);
    assert_eq!(events::<Ack>(&log(&mut harness)?), []);

    Ok(())
}

/// A set moving the mover off the sum, which it removes, to the moved view of `moved`.
fn moving<'a>(moved: &'a Bundle<DeclaredView>, two: &'a Bundle<DeclaredReactor>) -> Deployment<'a> {
    Deployment::default().view(MOVED, moved).reactor(MoverTwo::NAME, two)
}

#[test]
fn a_view_removed_serves_the_old_version_reading_it_until_the_view_it_moves_to_swaps_in() -> Result<(), Unheard> {
    // Catches a view removed in the same move that upgrades the reactor reading it to a view still warming, let go at
    // once while the reactor's old version still reacts and reads it, which fails every reaction until the swap; and
    // one kept, folding and answering, once the swap has moved the reactor off it.
    let memory = Arc::new(Memory::default());
    let runner_jobs = holding_opens(&memory);
    let mut harness = running(Arc::clone(&runner_jobs), ReactorSettings::default())?;
    let (views, moved, one, two) = (views_one(), views_moved(), reactors_one(), reactors_two());
    deploy(&mut harness, &Deployment::default().view(SUM, &views).reactor(MoverOne::NAME, &one))?;
    runner_jobs.let_go_all();
    settle(&mut harness);
    seed(&mut harness, &[Bump { by: 2 }])?;

    deploy(&mut harness, &moving(&moved, &two))?;
    seed(&mut harness, &[Bump { by: 3 }])?;
    seed(&mut harness, &[Ping { value: 1 }])?;
    assert_eq!(pongs(&mut harness)?, [Pong { value: 1, seen: 5 }]);
    assert_eq!(total(&mut harness)?, Some(5));

    runner_jobs.let_go_all();
    settle(&mut harness);
    seed(&mut harness, &[Ping { value: 2 }])?;

    assert_eq!(pongs(&mut harness)?, [Pong { value: 1, seen: 5 }, Pong { value: 2, seen: 5000 }]);
    assert_eq!(reactor_faults(&mut harness)?, []);
    assert_eq!(total(&mut harness)?, None);
    assert_eq!(ask_direct::<Total, Totalled>(&mut harness, SUM, &Total)?, None);
    let sum = runner(&mut harness, SUM);
    assert_eq!(harness.resources(sum), 1, "the runner holds its share of the compiler alone");

    Ok(())
}

#[test]
fn a_view_removed_runs_on_for_the_old_version_reading_it_when_the_view_it_moves_to_fails_as_it_warms()
-> Result<(), Unheard> {
    // Catches a view removed for a reactor's new version let go once that new version's view fails as it warms, which
    // leaves the old version the reactor keeps reading a view no longer there: every reaction after fails.
    let mut harness = fresh()?;
    let (views, shattered, one, two) = (views_one(), views_shattered(), reactors_one(), reactors_two());
    deploy(&mut harness, &Deployment::default().view(SUM, &views).reactor(MoverOne::NAME, &one))?;
    seed(&mut harness, &[Bump { by: 2 }])?;

    deploy(&mut harness, &moving(&shattered, &two))?;
    seed(&mut harness, &[Ping { value: 1 }])?;
    seed(&mut harness, &[Bump { by: 3 }])?;
    seed(&mut harness, &[Ping { value: 2 }])?;

    assert_eq!(view_faults(&mut harness)?.iter().map(|fault| fault.view).collect::<Vec<_>>(), [MOVED]);
    assert_eq!(pongs(&mut harness)?, [Pong { value: 1, seen: 2 }, Pong { value: 2, seen: 5 }]);
    assert_eq!(reactor_faults(&mut harness)?, []);
    assert_eq!(total(&mut harness)?, Some(5));

    Ok(())
}

#[test]
fn a_view_removed_that_no_version_reacting_reads_is_let_go_at_once_while_another_view_warms() -> Result<(), Unheard> {
    // Catches a view removed kept running only because some reactor waits for a view to swap in, though no version
    // reacting reads it.
    let memory = Arc::new(Memory::default());
    let runner_jobs = holding_opens(&memory);
    let mut harness = running(Arc::clone(&runner_jobs), ReactorSettings::default())?;
    let (one, two, one_reactors, two_reactors) = (views_one(), views_two(), reactors_one(), reactors_two());
    let first = Deployment::default().view(SUM, &one).view(Tally::NAME, &one).reactor(Watch::<0>::NAME, &one_reactors);
    deploy(&mut harness, &first)?;
    runner_jobs.let_go_all();
    settle(&mut harness);
    commit(&mut harness, &posting(&[2, 3]))?;
    settle(&mut harness);
    assert_eq!(ask::<Totals, Totaled>(&mut harness, Tally::NAME, &Totals)?, Some(Totaled { total: 5, posts: 1 }));

    deploy(&mut harness, &Deployment::default().view(SUM, &two).reactor(Watch::<0>::NAME, &two_reactors))?;

    assert_eq!(runner_jobs.count(), 1);
    assert_eq!(ask::<Totals, Totaled>(&mut harness, Tally::NAME, &Totals)?, None);
    assert_eq!(ask_direct::<Totals, Totaled>(&mut harness, Tally::NAME, &Totals)?, None);
    assert_eq!(reactor_faults(&mut harness)?, []);

    Ok(())
}

#[test]
fn a_view_retiring_that_a_later_set_deploys_again_runs_on_as_it_was_once_the_reactor_moves_off_it()
-> Result<(), Unheard> {
    // Catches a view retiring that a later set names again let go all the same once the reactor reading it moves off
    // it, or warmed again from the log's start though its version never stopped.
    let memory = Arc::new(Memory::default());
    let runner_jobs = holding_opens(&memory);
    let mut harness = running(Arc::clone(&runner_jobs), ReactorSettings::default())?;
    let (views, moved, one, two) = (views_one(), views_moved(), reactors_one(), reactors_two());
    deploy(&mut harness, &Deployment::default().view(SUM, &views).reactor(MoverOne::NAME, &one))?;
    runner_jobs.let_go_all();
    settle(&mut harness);
    seed(&mut harness, &[Bump { by: 2 }])?;

    deploy(&mut harness, &moving(&moved, &two))?;
    deploy(&mut harness, &moving(&moved, &two).view(SUM, &views))?;
    assert_eq!(runner_jobs.count(), 1);
    runner_jobs.let_go_all();
    settle(&mut harness);
    seed(&mut harness, &[Bump { by: 3 }])?;
    seed(&mut harness, &[Ping { value: 1 }])?;

    assert_eq!(pongs(&mut harness)?, [Pong { value: 1, seen: 5000 }]);
    assert_eq!(total(&mut harness)?, Some(5));
    assert_eq!(view_faults(&mut harness)?, []);

    Ok(())
}
