//! The root's barrier: a reaction sees each view at the entry it reacts to, commits all it emitted with its advance at
//! once, and is not run again after a restart.

use super::*;
use aethereal_data::KindKey;

#[test]
fn a_reaction_sees_each_view_at_its_entry_and_not_at_one_already_committed_after_it() -> Result<(), Unheard> {
    // Catches a root that lets a view fold past the entry a reaction reacts to before the reaction runs: here the bump
    // after the ping is committed with it, so a view folded to the log's head would answer the sum with it.
    let mut harness = fresh()?;
    let (views, reactors) = (views_one(), reactors_one());
    deploy(&mut harness, &Deployment::default().view(SUM, &views).reactor(Watch::<0>::NAME, &reactors))?;
    seed(&mut harness, &[Bump { by: 1 }])?;

    let mut batch = Batch::new();
    assert_eq!(batch.event(&Ping { value: 7 }, Cause::Seed), Ok(()));
    assert_eq!(batch.event(&Bump { by: 100 }, Cause::Seed), Ok(()));
    commit(&mut harness, &batch)?;
    settle(&mut harness);
    seed(&mut harness, &[Ping { value: 8 }])?;

    assert_eq!(pongs(&mut harness)?, [Pong { value: 7, seen: 1 }, Pong { value: 8, seen: 101 }]);

    Ok(())
}

#[test]
fn a_reaction_reads_and_queries_two_views_and_commits_all_it_emits_with_its_advance_at_once() -> Result<(), Unheard> {
    // Catches a reaction whose read or queries are not answered, a query answered by the wrong view, and intents
    // committed apart from the advance that says they were made, or caused by another entry than the one reacted to.
    let mut harness = fresh()?;
    let (views, reactors) = (views_one(), reactors_one());
    let deployment = Deployment::default().view(SUM, &views).view(Tally::NAME, &views).reactor(Busy::NAME, &reactors);
    deploy(&mut harness, &deployment)?;
    commit(&mut harness, &posting(&[2, 3]))?;
    seed(&mut harness, &[Bump { by: 4 }])?;

    let mut batch = Batch::new();
    let notes: Vec<Ref<Note>> = [1, 2, 3].into_iter().filter_map(|text| batch.stage(&Note { text }).ok()).collect();
    let Ok(notes) = batch.stage(&Notes { notes }) else {
        panic!("notes stage");
    };
    let bundle = views.reference();
    assert_eq!(batch.event(&Order { bundle, notes }, Cause::Seed), Ok(()));
    commit(&mut harness, &batch)?;
    settle(&mut harness);

    let entries = log(&mut harness)?;
    let Some(order) = entries.iter().find(|entry| entry.kind_key == Order::KEY).map(|entry| entry.seq) else {
        panic!("the order is in the log");
    };
    let made: Vec<(KindKey, Cause)> =
        entries.iter().filter(|entry| entry.seq > order).map(|entry| (entry.kind_key, entry.cause)).collect();
    let caused = Cause::Entry(order);
    assert_eq!(
        made,
        [
            (Pong::KEY, caused),
            (aethereal_bloomery_program::Requested::KEY, caused),
            (aethereal_bloomery_journal::HeadMoved::KEY, caused),
            (crate::ReactorAdvanced::KEY, caused),
        ]
    );
    assert_eq!(pongs(&mut harness)?, [Pong { value: 3, seen: 9 }]);
    let note = staged(&Note { text: 3 });
    let requested = events::<aethereal_bloomery_program::Requested>(&entries);
    assert_eq!(requested[0].2.program.bundle, bundle);
    assert_eq!(requested[0].2.input, note.erase());
    let moved = events::<aethereal_bloomery_journal::HeadMoved>(&entries);
    assert_eq!(moved.last().map(|(_, _, moved)| (moved.symbol, moved.to)), Some((LAST, note.erase())));
    let advanced = events::<crate::ReactorAdvanced>(&entries);
    assert_eq!(
        advanced.last().map(|(_, _, advanced)| *advanced),
        Some(crate::ReactorAdvanced { reactor: Busy::NAME, through: order })
    );

    Ok(())
}

#[test]
fn a_restart_rebuilds_the_views_and_reacts_to_nothing_twice() -> Result<(), Unheard> {
    // Catches a root that reacts again after a restart to entries its reactors already advanced through, or one that
    // skips the views' rebuild along with the reactions.
    let memory = Arc::new(Memory::default());
    let (views, reactors) = (views_one(), reactors_one());
    {
        let mut harness = over(&memory, ReactorSettings::default())?;
        deploy(&mut harness, &Deployment::default().view(SUM, &views).reactor(Watch::<0>::NAME, &reactors))?;
        seed(&mut harness, &[Bump { by: 2 }])?;
        seed(&mut harness, &[Ping { value: 1 }])?;
        seed(&mut harness, &[Bump { by: 3 }])?;
        seed(&mut harness, &[Ping { value: 2 }])?;
        assert_eq!(pongs(&mut harness)?.len(), 2);
    }

    let mut harness = over(&memory, ReactorSettings::default())?;
    settle(&mut harness);
    assert_eq!(pongs(&mut harness)?.len(), 2);
    assert_eq!(total(&mut harness)?, Some(5));
    seed(&mut harness, &[Ping { value: 3 }])?;

    assert_eq!(
        pongs(&mut harness)?,
        [Pong { value: 1, seen: 2 }, Pong { value: 2, seen: 5 }, Pong { value: 3, seen: 5 }]
    );

    Ok(())
}

#[test]
fn a_restart_reacts_to_an_entry_left_unreacted_at_its_snapshot_while_a_query_waits_for_the_whole_log()
-> Result<(), Unheard> {
    // Catches a restarted root whose replay folds a view past an entry its reactor had not committed a reaction to
    // before the crash, so the reaction sees a later entry's bump; and one that answers a query asked as it begins
    // before its replay has deployed the view again, as not deployed, or before the view has folded the log on disk.
    let memory = Arc::new(Memory::default());
    let (views, reactors) = (views_one(), reactors_one());
    {
        let holding_reactions = Arc::new(Holding::over(&memory, vec![KindId::of::<CompileReactorBundle>()]));
        let mut harness = running(holding_reactions, ReactorSettings::default())?;
        deploy(&mut harness, &Deployment::default().view(SUM, &views).reactor(Watch::<0>::NAME, &reactors))?;
        seed(&mut harness, &[Bump { by: 2 }])?;
        // The reaction to the ping never runs before the crash, and the bump after it is committed all the same.
        seed(&mut harness, &[Ping { value: 1 }])?;
        seed(&mut harness, &[Bump { by: 3 }])?;
        assert_eq!(pongs(&mut harness)?, []);
    }

    let mut harness = over(&memory, ReactorSettings::default())?;
    let asked = asking(&mut harness, SUM, &Total)?;

    assert_eq!(total_of(&mut harness, asked)?, Some(5));
    settle(&mut harness);
    assert_eq!(pongs(&mut harness)?, [Pong { value: 1, seen: 2 }]);

    Ok(())
}
