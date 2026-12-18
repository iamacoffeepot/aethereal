//! Deployments through the head: a reactor added or upgraded, a view warmed and swapped in, failed, or superseded as
//! it warms, a view and a reactor upgraded together, bundles described, and a deployment removed and rolled back.

use super::*;

#[test]
fn a_reactor_added_reacts_only_after_the_entry_that_added_it_and_an_upgrade_keeps_its_place() -> Result<(), Unheard> {
    // Catches a reactor added that reacts to the log before it, which would replay every side effect it makes, and
    // one upgraded that starts again from its addition, or from the log's start.
    let mut harness = fresh()?;
    let (views, one, two) = (views_one(), reactors_one(), reactors_two());
    seed(&mut harness, &[Ping { value: 1 }])?;
    deploy(&mut harness, &Deployment::default().view(SUM, &views).reactor(Watch::<0>::NAME, &one))?;
    assert_eq!(pongs(&mut harness)?, []);

    seed(&mut harness, &[Ping { value: 2 }])?;
    deploy(&mut harness, &Deployment::default().view(SUM, &views).reactor(Watch::<0>::NAME, &two))?;
    seed(&mut harness, &[Ping { value: 3 }])?;

    assert_eq!(pongs(&mut harness)?, [Pong { value: 2, seen: 0 }, Pong { value: 3, seen: 1000 }]);

    Ok(())
}

#[test]
fn a_new_view_warms_beside_the_one_serving_and_swaps_in_once_it_has_caught_up() -> Result<(), Unheard> {
    // Catches a runner that stops answering, or stops folding, while a new version warms, swaps one in that has not
    // folded what the old one had, or keeps the old one's instance once the new one serves.
    let memory = Arc::new(Memory::default());
    let runner_jobs = holding_opens(&memory);
    let mut harness = running(Arc::clone(&runner_jobs), ReactorSettings::default())?;
    let (one, two) = (views_one(), views_two());
    deploy(&mut harness, &Deployment::default().view(SUM, &one))?;
    runner_jobs.let_go_all();
    settle(&mut harness);
    seed(&mut harness, &[Bump { by: 1 }, Bump { by: 2 }])?;

    deploy(&mut harness, &Deployment::default().view(SUM, &two))?;
    assert_eq!(runner_jobs.count(), 1);
    assert_eq!(total(&mut harness)?, Some(3));
    seed(&mut harness, &[Bump { by: 3 }])?;
    assert_eq!(total(&mut harness)?, Some(6));

    runner_jobs.let_go_all();
    settle(&mut harness);

    assert_eq!(total(&mut harness)?, Some(60));
    let sum = runner(&mut harness, SUM);
    assert_eq!(
        harness.resources(sum),
        1,
        "the runner holds its share of the compiler while its ViewWorker holds the instance"
    );

    Ok(())
}

#[test]
fn a_new_view_that_fails_as_it_warms_is_recorded_and_the_one_serving_stays() -> Result<(), Unheard> {
    // Catches a runner that swaps in, or keeps, a version that failed, drops the one serving with it, or a fault whose
    // long detail does not cross the mail that carries it.
    let mut harness = fresh()?;
    let (one, broken) = (views_one(), views_broken());
    deploy(&mut harness, &Deployment::default().view(SUM, &one))?;
    seed(&mut harness, &[Bump { by: 2 }])?;

    deploy(&mut harness, &Deployment::default().view(SUM, &broken))?;
    seed(&mut harness, &[Bump { by: 3 }])?;

    let faults = view_faults(&mut harness)?;
    assert_eq!(faults.len(), 1);
    assert_eq!((faults[0].view, faults[0].reason), (SUM, ViewFaultReason::Failed));
    assert_eq!(faults[0].detail, verbose_detail());
    assert_eq!(total(&mut harness)?, Some(5));

    Ok(())
}

#[test]
fn a_new_view_superseded_as_it_warms_is_let_go_for_the_newest() -> Result<(), Unheard> {
    // Catches a runner that swaps in a version superseded as it warmed, takes what its late job hands as the newest's,
    // or keeps the superseded version's instance.
    let memory = Arc::new(Memory::default());
    let runner_jobs = holding_opens(&memory);
    let mut harness = running(Arc::clone(&runner_jobs), ReactorSettings::default())?;
    let (one, two, three) = (views_one(), views_two(), views_three());
    deploy(&mut harness, &Deployment::default().view(SUM, &one))?;
    runner_jobs.let_go_all();
    settle(&mut harness);
    seed(&mut harness, &[Bump { by: 1 }])?;

    deploy(&mut harness, &Deployment::default().view(SUM, &two))?;
    deploy(&mut harness, &Deployment::default().view(SUM, &three))?;
    assert_eq!(runner_jobs.count(), 2);
    runner_jobs.let_go_all();
    settle(&mut harness);

    assert_eq!(total(&mut harness)?, Some(100));
    assert_eq!(view_faults(&mut harness)?, []);
    let sum = runner(&mut harness, SUM);
    assert_eq!(
        harness.resources(sum),
        1,
        "the runner holds its share of the compiler while its ViewWorker holds the instance"
    );

    Ok(())
}

#[test]
fn a_view_and_a_reactor_upgraded_together_change_over_at_one_entry_while_another_reactor_changes_at_once()
-> Result<(), Unheard> {
    // Catches a reactor's new version run against its view's old version, or its old version against the view's new
    // one, while the view warms, and a reactor that reads no warming view held back with those that do.
    let memory = Arc::new(Memory::default());
    let runner_jobs = holding_opens(&memory);
    let mut harness = running(Arc::clone(&runner_jobs), ReactorSettings::default())?;
    let (views_v1, views_v2, one, two) = (views_one(), views_two(), reactors_one(), reactors_two());
    let first =
        Deployment::default().view(SUM, &views_v1).reactor(Watch::<0>::NAME, &one).reactor(Other::<1>::NAME, &one);
    deploy(&mut harness, &first)?;
    runner_jobs.let_go_all();
    settle(&mut harness);
    seed(&mut harness, &[Bump { by: 1 }])?;

    let second =
        Deployment::default().view(SUM, &views_v2).reactor(Watch::<0>::NAME, &two).reactor(Other::<1>::NAME, &two);
    deploy(&mut harness, &second)?;
    seed(&mut harness, &[Ping { value: 1 }])?;
    let acks: Vec<u32> = events::<Ack>(&log(&mut harness)?).into_iter().map(|(_, _, ack)| ack.version).collect();
    assert_eq!(acks, [2]);
    assert_eq!(pongs(&mut harness)?, [Pong { value: 1, seen: 1 }]);

    runner_jobs.let_go_all();
    settle(&mut harness);
    seed(&mut harness, &[Ping { value: 2 }])?;

    assert_eq!(pongs(&mut harness)?, [Pong { value: 1, seen: 1 }, Pong { value: 2, seen: 1010 }]);

    Ok(())
}

#[test]
fn a_bundle_is_described_from_its_section_as_views_or_reactors() -> Result<(), Unheard> {
    // Catches a description read from the wrong section, a view bundle described as reactors, or a blob the journal
    // lacks described as found.
    let mut harness = fresh()?;
    let (views, reactors) = (views_one(), reactors_one());
    let mut batch = Batch::new();
    assert!(batch.stage(&views.blob).is_ok());
    assert!(batch.stage(&reactors.blob).is_ok());
    assert_eq!(batch.event(&Ping { value: 0 }, Cause::Seed), Ok(()));
    commit(&mut harness, &batch)?;
    settle(&mut harness);
    let root = harness.root::<Reactors>();

    let asked = harness.ask(root, &DescribeViewBundle { bundle: views.reference() })?;
    let Answered::Yes(ViewBundleDescribed::Found { manifest }) = harness.answer(asked)? else {
        panic!("the view bundle is described");
    };
    let bytes = harness.read(&manifest).map(<[u8]>::to_vec).unwrap_or_default();
    let manifest = from_bytes::<crate::ViewBundleManifest>(&bytes, &mut Budget::new(1 << 16))?;
    let names: Vec<ViewName> = manifest.views.iter().map(|view| view.name).collect();
    assert_eq!(names, [SUM, Tally::NAME]);

    let asked = harness.ask(root, &DescribeReactorBundle { bundle: reactors.reference() })?;
    let Answered::Yes(ReactorBundleDescribed::Found { manifest }) = harness.answer(asked)? else {
        panic!("the reactor bundle is described");
    };
    let bytes = harness.read(&manifest).map(<[u8]>::to_vec).unwrap_or_default();
    let manifest = from_bytes::<crate::ReactorBundleManifest>(&bytes, &mut Budget::new(1 << 16))?;
    assert_eq!(manifest.reactor(&Busy::NAME).map(|busy| busy.reads.clone()), Some(vec![Tally::NAME, SUM]));

    let asked = harness.ask(root, &DescribeReactorBundle { bundle: views.reference() })?;
    assert!(matches!(harness.answer(asked)?, Answered::Yes(ReactorBundleDescribed::Invalid { .. })));
    let asked = harness.ask(root, &DescribeViewBundle { bundle: staged(&Blob(vec![1, 2, 3])) })?;
    assert!(matches!(harness.answer(asked)?, Answered::Yes(ViewBundleDescribed::Missing)));

    Ok(())
}

#[test]
fn a_deployment_removed_stops_its_views_and_reactors_and_one_rolled_back_to_runs_them_again() -> Result<(), Unheard> {
    // Catches a view removed that still answers, a reactor removed that still reacts, and a deployment rolled back to
    // that is not made again, or whose views are not folded again from the log's start.
    let mut harness = fresh()?;
    let (views, reactors) = (views_one(), reactors_one());
    let set = deploy(&mut harness, &Deployment::default().view(SUM, &views).reactor(Watch::<0>::NAME, &reactors))?;
    seed(&mut harness, &[Bump { by: 4 }])?;
    seed(&mut harness, &[Ping { value: 1 }])?;

    deploy(&mut harness, &Deployment::default())?;
    seed(&mut harness, &[Ping { value: 2 }])?;
    assert_eq!(total(&mut harness)?, None);
    assert_eq!(ask_direct::<Total, Totalled>(&mut harness, SUM, &Total)?, None);

    roll_back(&mut harness, set)?;
    seed(&mut harness, &[Bump { by: 1 }])?;
    seed(&mut harness, &[Ping { value: 3 }])?;

    assert_eq!(total(&mut harness)?, Some(5));
    assert_eq!(pongs(&mut harness)?, [Pong { value: 1, seen: 4 }, Pong { value: 3, seen: 5 }]);

    Ok(())
}
