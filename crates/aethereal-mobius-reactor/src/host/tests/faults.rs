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
    // The set names the ghost view, so it is not refused, from a bundle that declares no such view, so it never runs.
    let base = Deployment::default().view(SUM, &views).view(Ghost::NAME, &views).reactor(Other::<1>::NAME, &reactors);
    let deployment = reasons.iter().fold(base, |deployment, (name, _)| deployment.reactor(*name, &reactors));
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

#[test]
fn acyclic_chain_runs_past_loop_iteration_limit_and_stops_only_at_causal_depth() -> Result<(), Unheard> {
    // Catches conflating acyclic DAG depth with loop re-entry counts: a 5-stage acyclic chain of distinct reactors
    // must complete when `most_loop_iterations` is tight (1), and fault only when `most_causal_depth` is exceeded.
    let reactors = reactors_one();
    let chain = Deployment::default()
        .reactor(Relay0::NAME, &reactors)
        .reactor(Relay1::NAME, &reactors)
        .reactor(Relay2::NAME, &reactors)
        .reactor(Relay3::NAME, &reactors)
        .reactor(Relay4::NAME, &reactors);

    // Tight loop limit (1), roomy DAG ceiling (16): all 5 stages finish cleanly with zero faults.
    let settings = ReactorSettings { most_loop_iterations: 1, most_causal_depth: 16, ..ReactorSettings::default() };
    let mut harness = over(&Arc::new(Memory::default()), settings)?;
    deploy(&mut harness, &chain)?;
    seed(&mut harness, &[Step0 { value: 0 }])?;

    let entries = log(&mut harness)?;
    let finals: Vec<u32> = events::<Step5>(&entries).into_iter().map(|(.., s)| s.value).collect();
    assert_eq!(finals, vec![5]);
    assert!(reactor_faults(&mut harness)?.is_empty());

    // Roomy loop limit (16), tight DAG ceiling (3): stops before Relay4 reacts to depth-4 Step4.
    let tight_dag = ReactorSettings { most_loop_iterations: 16, most_causal_depth: 3, ..ReactorSettings::default() };
    let mut harness = over(&Arc::new(Memory::default()), tight_dag)?;
    deploy(&mut harness, &chain)?;
    seed(&mut harness, &[Step0 { value: 0 }])?;

    let entries = log(&mut harness)?;
    assert!(events::<Step5>(&entries).is_empty());
    let faults = reactor_faults(&mut harness)?;
    assert_eq!(
        faults.iter().map(|f| (f.reactor, f.reason)).collect::<Vec<_>>(),
        vec![(Relay4::NAME, ReactorFaultReason::LoopLimit)]
    );

    Ok(())
}

#[test]
fn self_and_mutual_loops_stop_at_most_loop_iterations_below_causal_depth_ceiling() -> Result<(), Unheard> {
    // Catches a self-loop or mutual A <-> B cycle running all the way to `most_causal_depth` (256) instead of stopping
    // at `most_loop_iterations`.
    let reactors = reactors_one();
    let settings = ReactorSettings { most_loop_iterations: 2, most_causal_depth: 256, ..ReactorSettings::default() };

    // Self-loop: Looper runs at reentries 0, 1, 2 (emitting Ping 1, 2, 3) and faults on Ping 3 (reentries 3 > 2).
    let mut harness = over(&Arc::new(Memory::default()), settings.clone())?;
    deploy(&mut harness, &Deployment::default().reactor(Looper::NAME, &reactors))?;
    seed(&mut harness, &[Ping { value: 0 }])?;

    let entries = log(&mut harness)?;
    let pings: Vec<u32> = events::<Ping>(&entries).into_iter().map(|(.., p)| p.value).collect();
    assert_eq!(pings, vec![0, 1, 2, 3]);
    let faults = reactor_faults(&mut harness)?;
    assert_eq!(
        faults.iter().map(|f| (f.reactor, f.reason)).collect::<Vec<_>>(),
        vec![(Looper::NAME, ReactorFaultReason::LoopLimit)]
    );

    // Mutual cycle A -> B -> A -> B: A runs at reentries 0, 1, 2 (depth 0, 2, 4), B runs at reentries 0, 1, 2 (depth
    // 1, 3, 5), then A faults on depth-6 Step0 (reentries 3 > 2), long before causal depth 256.
    let mut harness = over(&Arc::new(Memory::default()), settings)?;
    let mutual = Deployment::default().reactor(MutualA::NAME, &reactors).reactor(MutualB::NAME, &reactors);
    deploy(&mut harness, &mutual)?;
    seed(&mut harness, &[Step0 { value: 0 }])?;

    let entries = log(&mut harness)?;
    let step0_values: Vec<u32> = events::<Step0>(&entries).into_iter().map(|(.., s)| s.value).collect();
    assert_eq!(step0_values, vec![0, 2, 4, 6]);
    let faults = reactor_faults(&mut harness)?;
    assert_eq!(
        faults.iter().map(|f| (f.reactor, f.reason)).collect::<Vec<_>>(),
        vec![(MutualA::NAME, ReactorFaultReason::LoopLimit)]
    );

    Ok(())
}

#[test]
fn wide_fanout_commits_in_one_batch_under_default_settings() -> Result<(), Unheard> {
    // Catches default `most_intents_per_reaction` (raised from 32 to 256) failing on a wide fan-out without chunking.
    let mut harness = fresh()?;
    let reactors = reactors_one();
    deploy(&mut harness, &Deployment::default().reactor(Fanout::NAME, &reactors))?;
    seed(&mut harness, &[Ping { value: 64 }])?;

    let entries = log(&mut harness)?;
    let acks: Vec<u32> = events::<Ack>(&entries).into_iter().map(|(.., ack)| ack.version).collect();
    assert_eq!(acks, (0..64).collect::<Vec<_>>());
    assert!(reactor_faults(&mut harness)?.is_empty());

    Ok(())
}

#[test]
fn explicit_loop_budget_on_reactor_set_overrides_host_default_both_up_and_down() -> Result<(), Unheard> {
    // Catches `ReactorSet::loop_budgets` being ignored by the host or failing to update on a live deployment change.
    let reactors = reactors_one();
    let settings = ReactorSettings { most_loop_iterations: 2, most_causal_depth: 32, ..ReactorSettings::default() };
    let mut harness = over(&Arc::new(Memory::default()), settings)?;

    // Override upward: host default is 2, explicit budget is 5 -> emits Ping 1..=6 before stopping.
    deploy(&mut harness, &Deployment::default().reactor(Looper::NAME, &reactors).loop_budget(Looper::NAME, 5))?;
    seed(&mut harness, &[Ping { value: 0 }])?;
    let entries = log(&mut harness)?;
    let pings: Vec<u32> = events::<Ping>(&entries).into_iter().map(|(.., p)| p.value).collect();
    assert_eq!(pings, vec![0, 1, 2, 3, 4, 5, 6]);
    assert_eq!(reactor_faults(&mut harness)?.len(), 1);

    // Override downward on the same reactor: explicit budget 1 -> emits Ping 11, 12 before stopping.
    deploy(&mut harness, &Deployment::default().reactor(Looper::NAME, &reactors).loop_budget(Looper::NAME, 1))?;
    seed(&mut harness, &[Ping { value: 10 }])?;
    let entries = log(&mut harness)?;
    let second_run: Vec<u32> =
        events::<Ping>(&entries).into_iter().map(|(.., p)| p.value).filter(|&v| v >= 10).collect();
    assert_eq!(second_run, vec![10, 11, 12]);
    assert_eq!(reactor_faults(&mut harness)?.len(), 2);

    Ok(())
}
