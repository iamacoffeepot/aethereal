//! A view's warm-up as its queries see it: those asked while its first version opens wait for it to serve, or are told
//! it failed, and a first version or a swap reaches the entry it was pinned to while the log keeps moving.

use super::*;

/// Commits a batch of one bump without settling, so the log moves beside a runner stepping page by page.
fn bump_unsettled(harness: &mut Harness<Desk>, by: u32) -> Result<(), Unheard> {
    let mut batch = Batch::new();
    assert_eq!(batch.event(&Bump { by }, Cause::Seed), Ok(()));
    commit(harness, &batch)?;

    Ok(())
}

#[test]
fn a_query_asked_while_a_new_view_opens_waits_for_it_to_serve() -> Result<(), Unheard> {
    // Catches a runner that answers a query asked while its first version is still opening as not deployed, which a
    // caller asking just after a deployment would read as the view missing.
    let memory = Arc::new(Memory::default());
    let jobs = holding_opens(&memory);
    let mut harness = running(Arc::clone(&jobs), ReactorSettings::default())?;
    seed(&mut harness, &[Bump { by: 4 }])?;
    deploy(&mut harness, &Deployment::default().view(SUM, &views_one()))?;
    let asked = asking(&mut harness, SUM, &Total)?;
    settle(&mut harness);
    assert_eq!(jobs.count(), 1);

    jobs.let_go_all();

    assert_eq!(total_of(&mut harness, asked)?, Some(4));

    Ok(())
}

#[test]
fn a_query_asked_while_a_new_view_that_fails_warms_is_answered_that_it_faulted_as_is_every_query_after()
-> Result<(), Unheard> {
    // Catches a runner whose first version fails as it warms and that answers the queries it held as not deployed, or
    // keeps them waiting for ever, or that forgets the failure and answers later queries as if no view were deployed.
    let memory = Arc::new(Memory::default());
    let jobs = holding_opens(&memory);
    let mut harness = running(Arc::clone(&jobs), ReactorSettings::default())?;
    seed(&mut harness, &[Bump { by: 4 }])?;
    deploy(&mut harness, &Deployment::default().view(SUM, &views_broken()))?;
    let asked = asking(&mut harness, SUM, &Total)?;

    jobs.let_go_all();

    assert_eq!(queried(&mut harness, asked)?, ViewQueried::Faulted);
    let asked = asking(&mut harness, SUM, &Total)?;
    assert_eq!(queried(&mut harness, asked)?, ViewQueried::Faulted);
    let asked = asking_direct(&mut harness, SUM, &Total)?;
    assert_eq!(queried(&mut harness, asked)?, ViewQueried::Faulted);
    settle(&mut harness);
    assert_eq!(view_faults(&mut harness)?.len(), 1);

    Ok(())
}

#[test]
fn a_first_version_serves_at_the_entry_its_deployment_pinned_while_the_log_keeps_moving() -> Result<(), Unheard> {
    // Catches a first version that serves only once it has folded up to the root's latest target: with an entry
    // committed during every step it never catches up, and the query it holds is never answered.
    let memory = Arc::new(Memory::default());
    let jobs = holding_opens(&memory);
    let settings = ReactorSettings { view_catchup_batch_size: 1, ..ReactorSettings::default() };
    let mut harness = running(Arc::clone(&jobs), settings)?;
    seed(&mut harness, &[Bump { by: 1 }])?;
    deploy(&mut harness, &Deployment::default().view(SUM, &views_one()))?;
    let asked = asking(&mut harness, SUM, &Total)?;

    jobs.let_go_all();
    for by in 2..=6 {
        bump_unsettled(&mut harness, by)?;
        harness.step();
    }

    let answered_at = total_of(&mut harness, asked)?;
    assert!(answered_at.is_some_and(|sum| sum >= 1 && sum < (1..=6).sum()), "served at pin, not {answered_at:?}");
    settle(&mut harness);
    assert_eq!(total(&mut harness)?, Some((1..=6).sum()));

    Ok(())
}

#[test]
fn a_new_version_swaps_in_at_its_pinned_cutover_while_the_log_keeps_moving() -> Result<(), Unheard> {
    // Catches a warm-up or a swap that waits for both versions to fold up to the root's latest target: with an entry
    // committed during every step neither ever does, and the first version serves for ever; and a swap that lets the
    // first version answer again once the second has.
    let memory = Arc::new(Memory::default());
    let jobs = holding_opens(&memory);
    let settings = ReactorSettings { view_catchup_batch_size: 1, ..ReactorSettings::default() };
    let mut harness = running(Arc::clone(&jobs), settings)?;
    deploy(&mut harness, &Deployment::default().view(SUM, &views_one()))?;
    jobs.let_go_all();
    settle(&mut harness);
    seed(&mut harness, &[Bump { by: 1 }])?;
    deploy(&mut harness, &Deployment::default().view(SUM, &views_three()))?;
    jobs.let_go_all();

    // Every bump is one, so the first version answers a count of them, under a hundred, and the second a hundred
    // times that.
    let mut answers = Vec::new();
    for _ in 0..12 {
        let asked = asking(&mut harness, SUM, &Total)?;
        bump_unsettled(&mut harness, 1)?;
        harness.step();
        answers.push(total_of(&mut harness, asked)?.unwrap_or_default());
    }

    let Some(swapped) = answers.iter().position(|&total| total >= 100) else {
        panic!("the second version swaps in while the log moves, not {answers:?}");
    };
    let (before, after) = answers.split_at(swapped);
    assert!(before.iter().all(|&total| total < 100), "{answers:?}");
    assert!(after.iter().all(|&total| total >= 100), "{answers:?}");
    settle(&mut harness);
    assert_eq!(total(&mut harness)?, Some(100 * 13));
    let sum = runner(&mut harness, SUM);
    assert_eq!(
        harness.resources(sum),
        1,
        "the runner holds its share of the compiler while its ViewWorker holds the instance"
    );
    assert_eq!(view_faults(&mut harness)?, []);

    Ok(())
}

/// Commits `deployment` and steps until the root has seated the runner of the view `name`, and no further: the step
/// the root spawned it on, and told it to deploy, before that mail reaches it.
fn deploy_until_seated(
    harness: &mut Harness<Desk>,
    deployment: &Deployment<'_>,
    name: ViewName,
) -> Result<(), Unheard> {
    commit(harness, &deployment.batch().0)?;
    let path = aethereal_actor::path::<ViewRunner>(name);
    loop {
        harness.step();
        let engine = Steps::engine(harness.host());
        if engine.table().found(path.names(), ViewRunner::KEY).is_some() {
            return Ok(());
        }

        // A job run inline finishes into the next step, so only a step that leaves nothing to run and hands out no
        // job is the end of the deployment's work.
        let is_idle = engine.is_idle();
        let has_jobbed = !engine.take_jobbed().is_empty();
        assert!(!is_idle || has_jobbed, "the root spawns the runner of {name}");
    }
}

#[test]
fn a_query_asked_of_a_runner_just_spawned_waits_for_the_version_it_is_told_to_deploy() -> Result<(), Unheard> {
    // Catches a runner that answers a query asked directly in the step between its spawn and the deployment reaching
    // it as not deployed, which a caller asking as soon as the runner appears reads as the view missing.
    let mut harness = fresh()?;
    seed(&mut harness, &[Bump { by: 4 }])?;
    deploy_until_seated(&mut harness, &Deployment::default().view(SUM, &views_one()), SUM)?;

    let asked = asking_direct(&mut harness, SUM, &Total)?;

    assert_eq!(total_of(&mut harness, asked)?, Some(4));

    Ok(())
}

#[test]
fn a_query_held_from_a_runner_s_spawn_is_answered_not_deployed_when_the_view_is_retired_before_it_serves()
-> Result<(), Unheard> {
    // Catches a runner that keeps a query it held from its spawn waiting for ever once its view is retired before any
    // version served, or answers it as though the view had failed.
    let memory = Arc::new(Memory::default());
    let jobs = holding_opens(&memory);
    let mut harness = running(Arc::clone(&jobs), ReactorSettings::default())?;
    deploy_until_seated(&mut harness, &Deployment::default().view(SUM, &views_one()), SUM)?;
    let asked = asking_direct(&mut harness, SUM, &Total)?;

    deploy(&mut harness, &Deployment::default())?;

    assert_eq!(queried(&mut harness, asked)?, ViewQueried::NotDeployed);
    jobs.let_go_all();
    settle(&mut harness);
    assert_eq!(view_faults(&mut harness)?, []);

    Ok(())
}
