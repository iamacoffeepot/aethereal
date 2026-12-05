//! Faults, each recorded with its reactor's advance so the entry is not reacted to again, and none keeping another
//! reactor, or the faulted one's next reaction, from running.

use super::*;

#[test]
fn each_fault_is_recorded_with_an_advance_and_leaves_every_reactor_reacting() -> Result<(), Unheard> {
    // Catches a fault recorded for the wrong reason, without the advance that keeps it from being reacted to again
    // after a restart, with its long detail lost in the mail that carries it, or one that stops other reactors, or the
    // faulted reactor's next reaction.
    let settings = ReactorSettings { most_intents_per_reaction: 2, ..ReactorSettings::default() };
    let mut harness = over(&Arc::new(Memory::default()), settings)?;
    let (views, reactors) = (views_one(), reactors_one());
    let reasons = [
        (Nosy::NAME, ReactorFaultReason::UndeclaredView),
        (Haunted::NAME, ReactorFaultReason::ViewUnavailable),
        (Greedy::NAME, ReactorFaultReason::IntentLimit),
        (Orphan::NAME, ReactorFaultReason::OrphanStaged),
        (Forger::NAME, ReactorFaultReason::Failed),
        (Verbose::NAME, ReactorFaultReason::Failed),
        (Exhausted::<STARVED>::NAME, ReactorFaultReason::OutOfFuel),
        (Exhausted::<BLOATED>::NAME, ReactorFaultReason::OutOfMemory),
        (Exhausted::<TRAPPED>::NAME, ReactorFaultReason::Trapped),
    ];
    let deployment = reasons
        .iter()
        .fold(Deployment::default().view(SUM, &views).reactor(Other::<1>::NAME, &reactors), |deployment, (name, _)| {
            deployment.reactor(*name, &reactors)
        });
    deploy(&mut harness, &deployment)?;

    seed(&mut harness, &[Ping { value: 1 }])?;
    seed(&mut harness, &[Ping { value: 2 }])?;

    let entries = log(&mut harness)?;
    let pings: Vec<Seq> = events::<Ping>(&entries).into_iter().map(|(seq, ..)| seq).collect();
    let faults = reactor_faults(&mut harness)?;
    for ping in &pings {
        let mut found: Vec<(ReactorName, ReactorFaultReason)> =
            faults.iter().filter(|fault| fault.entry == *ping).map(|fault| (fault.reactor, fault.reason)).collect();
        found.sort_by_key(|(name, _)| *name);
        let mut expected = reasons.to_vec();
        expected.sort_by_key(|(name, _)| *name);
        assert_eq!(found, expected, "the faults at {ping:?}");
    }
    let long = faults.iter().filter(|fault| fault.detail == verbose_detail()).count();
    assert_eq!(long, 2 * 4);
    let advanced = events::<crate::ReactorAdvanced>(&entries);
    for (name, _) in &reasons {
        let through: Vec<Seq> = advanced
            .iter()
            .filter(|(_, _, advance)| advance.reactor == *name)
            .map(|(_, _, advance)| advance.through)
            .collect();
        assert_eq!(through, pings, "{name}'s advances");
    }
    assert_eq!(events::<Ack>(&entries).len(), 2);

    Ok(())
}

#[test]
fn a_reactor_that_answers_itself_is_stopped_at_the_most_causal_depth() -> Result<(), Unheard> {
    // Catches a loop guard that counts from the wrong entry, lets a chain run past its bound, or stops one before it.
    let settings = ReactorSettings { most_causal_depth: 2, ..ReactorSettings::default() };
    let mut harness = over(&Arc::new(Memory::default()), settings)?;
    let reactors = reactors_one();
    deploy(&mut harness, &Deployment::default().reactor(Looper::NAME, &reactors))?;

    seed(&mut harness, &[Ping { value: 0 }])?;

    let entries = log(&mut harness)?;
    let pings: Vec<u32> = events::<Ping>(&entries).into_iter().map(|(_, _, ping)| ping.value).collect();
    assert_eq!(pings, [0, 1, 2, 3]);
    let faults = reactor_faults(&mut harness)?;
    assert_eq!(faults.iter().map(|fault| fault.reason).collect::<Vec<_>>(), [ReactorFaultReason::LoopLimit]);

    Ok(())
}
