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
        (Smuggler::NAME, ReactorFaultReason::UndeclaredEmission),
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

#[test]
fn artifact_subscription_triggers_on_both_transition_and_memoized_with_prefetched_config() -> Result<(), Unheard> {
    // Catches artifact-kind subscriptions missing `Memoized` runs (breaking cache-hit transparency), firing on
    // unrelated produced artifact kinds, or failing to deliver pre-fetched static `ReactorRef::config` bytes.
    let mut harness = fresh()?;
    let reactors = reactors_one();
    let cfg = BiasConfig { bias: 100 };
    let mut stage_cfg = Batch::new();
    let Ok(cfg_ref) = stage_cfg.stage(&cfg) else {
        panic!("bias config stages");
    };
    let Ok(note_a) = stage_cfg.stage(&Note { text: 7 }) else {
        panic!("note a stages");
    };
    let Ok(note_b) = stage_cfg.stage(&Note { text: 9 }) else {
        panic!("note b stages");
    };
    let Ok(other_art) = stage_cfg.stage(&Notes { notes: vec![note_a] }) else {
        panic!("notes artifact stages");
    };
    let Ok(prog_blob) = stage_cfg.stage(&Blob(b"prog".to_vec())) else {
        panic!("prog blob stages");
    };
    assert_eq!(stage_cfg.event(&Bump { by: 1 }, Cause::Seed), Ok(()));
    commit(&mut harness, &stage_cfg)?;
    settle(&mut harness);

    let deployment = Deployment::default().reactor_configured(Biased::NAME, &reactors, cfg_ref.erase());
    deploy(&mut harness, &deployment)?;

    let program = ProgramRef { bundle: prog_blob, name: ProgramName::new("make-note") };
    let mut batch = Batch::new();
    assert_eq!(
        batch.event(&Transition { program, input: note_a.erase(), result: note_a.erase() }, Cause::Seed),
        Ok(())
    );
    assert_eq!(
        batch.event(&Transition { program, input: note_a.erase(), result: other_art.erase() }, Cause::Seed),
        Ok(())
    );
    assert_eq!(
        batch.event(&Memoized { program, input: note_b.erase(), result: note_b.erase(), of: Seq::new(1) }, Cause::Seed),
        Ok(())
    );
    commit(&mut harness, &batch)?;
    settle(&mut harness);

    let entries = log(&mut harness)?;
    let pongs: Vec<Pong> = events::<Pong>(&entries).into_iter().map(|(.., pong)| pong).collect();
    assert_eq!(pongs, vec![Pong { value: 7, seen: 107 }, Pong { value: 9, seen: 109 }]);
    assert!(events::<ReactorFault>(&entries).is_empty());

    Ok(())
}

#[test]
fn static_config_mismatches_and_missing_configs_fault_at_deploy_time() -> Result<(), Unheard> {
    // Catches deploying a configured reactor without config, with a missing config digest, with a config of the wrong
    // kind, or binding a config artifact to an unconfigured reactor.
    let mut harness = fresh()?;
    let reactors = reactors_one();
    let mut seed_batch = Batch::new();
    let Ok(wrong_kind) = seed_batch.stage(&Note { text: 5 }) else {
        panic!("note stages");
    };
    let Ok(right_kind) = seed_batch.stage(&BiasConfig { bias: 1 }) else {
        panic!("bias config stages");
    };
    assert_eq!(seed_batch.event(&Bump { by: 1 }, Cause::Seed), Ok(()));
    commit(&mut harness, &seed_batch)?;
    settle(&mut harness);

    // 1. Configured reactor with no config bound -> ConfigMissing.
    deploy(&mut harness, &Deployment::default().reactor(Biased::NAME, &reactors))?;
    // 2. Configured reactor with wrong kind bound -> ConfigInvalid.
    deploy(&mut harness, &Deployment::default().reactor_configured(Biased::NAME, &reactors, wrong_kind.erase()))?;
    // 3. Unconfigured reactor with a config bound -> ConfigInvalid.
    deploy(&mut harness, &Deployment::default().reactor_configured(Other::<1>::NAME, &reactors, right_kind.erase()))?;

    let entries = log(&mut harness)?;
    let faults: Vec<(ReactorName, ReactorFaultReason)> =
        events::<ReactorFault>(&entries).into_iter().map(|(.., f)| (f.reactor, f.reason)).collect();
    assert_eq!(
        faults,
        vec![
            (Biased::NAME, ReactorFaultReason::ConfigMissing),
            (Biased::NAME, ReactorFaultReason::ConfigInvalid),
            (Other::<1>::NAME, ReactorFaultReason::ConfigInvalid),
        ]
    );

    Ok(())
}
