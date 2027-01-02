//! Real-Wasmtime integration tests for `aethereal-daemons` covering every ADR-0075 contract:
//! 1. Singleton & instanced (`turn.key()`) spawning with `None` default config and `Some(json)` custom config, plus
//!    refusal checks (`NotPublished`, `WrongParent`, `NotSupervised`, `AlreadyRunning`, `InvalidKey`, `InvalidConfig`,
//!    `BeginFailed`).
//! 2. Recursive `StartDaemon` transitive dependency startup, `StartBatch` multi-wave startup (`A -> B -> C`), and cycle rejection.
//! 3. `RestartPolicy::Permanent` backoff + crash-loop circuit breaker -> `Faulted`, `Transient` (trap restarts, clean
//!    close stays stopped), and `Temporary`.
//! 4. `DependencyRestart::OneForOne` vs `Cascade`.
//! 5. `StopMode::Unused` (`InUse { holders }` while `CallerActor` lives, succeeds after it ends), `StopMode::Cascade`
//!    (reverse leaf-first order), `StopMode::Force` evicting `WedgedDaemon` via `terminate_child`, and `Unresponsive` on
//!    grace timeout under `Unused`.
//! 6. `RestartDaemon` tool handoff (zero `Offered::Taken` race), in-place hot-upgrade + `Tools::ReplaceOffer`, and
//!    `CodeStatus::OutOfDate` visibility with `pinned_by`.
//! 7. Ambient `DaemonsQuery` from WASM guests, ambient `path::<Daemons>(())` rejecting control messages, and
//!    `DaemonsTools` round-trip (`list_daemons`, `start_daemon`, `stop_daemon`, `restart_daemon`).
//! 8. Tight `Library` <-> `Daemons` publish barrier: automatic wave startup before `PublishBytes` returns,
//!    fail-closed rollback on `begin()` trap, engine presets (`DaemonsSettings` / `ConfigureDaemon`), and
//!    administrative stop persistence across publishes.

#![cfg(all(not(target_arch = "wasm32"), feature = "test-guest"))]

mod common;

use aethereal_actor::{Answered, Declared, Listed};
use aethereal_daemons::{
    BatchRefused, BatchResult, CodeStatus, DaemonConfigured, DaemonEvent, DaemonId, DaemonList, DaemonPreset,
    DaemonRestarted, DaemonSpec, DaemonStarted, DaemonState, DaemonStopped, Daemons, DaemonsControl, DaemonsQuery,
    DaemonsSettings, DaemonsTools, DependencyRestart, ListDaemons, RestartDaemonInput, RestartPolicy, RestartResult,
    StartDaemonInput, StartRefused, StartResult, StopDaemonInput, StopMode, StopRefused, StopResult,
};
use aethereal_data::{ActorPath, KeyName, Kind, KindName, Str};
use aethereal_guest_daemons_sample::{
    CallerActor, CrashyDaemon, DepCheck, DepStatus, DependentDaemon, GetIdentity, Identity, InstancedDaemon,
    LeafDaemon, PermanentDaemon, PinHolder, Ping, PinnedDaemon, Pong, QueryDaemonsNow, QueryGuest, RefreshTools,
    SamplePingTool, SamplePingV2Tool, SetDeferUpgrade, SingletonDaemon, ToolsRefreshed, TriggerCleanClose,
    TriggerFault, TriggerTrap, UnsupervisedActor, WedgedDaemon, WrongParentActor,
};
use aethereal_library::BytesPublished;
use aethereal_substrate::harness::Unheard;
use aethereal_tools::{Offered, unfit_sheets};
use common::{Env, ObserverSubscription, SAMPLE_WASM, SAMPLE_WASM_V2, json};

#[test]
fn singleton_and_instanced_spawning_with_default_and_custom_json_config_and_validation() -> Result<(), Unheard> {
    // Catches broken dynamic JSON key/config encoding, `turn.key()` mismatch on instanced daemons, or missing
    // upfront validation of parent, Supervised protocol, duplicate launches, and `begin` traps.
    let mut env = Env::new("daemons_spawn_and_config")?;

    // 1. Singleton with `config: None` receives schema defaults (`{}` -> `label = "default"`, `budget = 100`).
    let StartResult::Started { path: singleton_path } =
        env.start_daemon(DaemonSpec::singleton(SingletonDaemon::NAME))?
    else {
        panic!("SingletonDaemon should start with default config");
    };
    env.harness.step();
    let singleton = env.resolve::<SingletonDaemon>(&singleton_path).expect("singleton live");
    let asked = env.harness.ask(singleton, &Ping)?;
    let Answered::Yes(pong) = env.harness.answer(asked)? else {
        panic!("SingletonDaemon should answer Ping");
    };
    assert_eq!(pong, Pong { label: Str::from_static("default"), budget: 100, version: 1, hits: 1 });

    // Duplicate launch while running must be refused.
    assert_eq!(
        env.start_daemon(DaemonSpec::singleton(SingletonDaemon::NAME))?,
        StartResult::Refused(StartRefused::AlreadyRunning(DaemonId::singleton(SingletonDaemon::NAME)))
    );

    // Stop and relaunch with custom JSON config.
    assert_eq!(env.stop_daemon(SingletonDaemon::NAME, None, StopMode::Unused)?, StopResult::Stopped);
    let custom_spec =
        DaemonSpec::singleton(SingletonDaemon::NAME).with_config(json(r#"{"label":"custom","budget":777}"#));
    let StartResult::Started { path: singleton_path } = env.start_daemon(custom_spec)? else {
        panic!("SingletonDaemon should relaunch at the same path with custom JSON config");
    };
    env.harness.step();
    let singleton = env.resolve::<SingletonDaemon>(&singleton_path).expect("relaunched singleton live");
    let asked = env.harness.ask(singleton, &Ping)?;
    let Answered::Yes(pong) = env.harness.answer(asked)? else {
        panic!("relaunched SingletonDaemon should answer Ping");
    };
    assert_eq!(pong, Pong { label: Str::from_static("custom"), budget: 777, version: 1, hits: 1 });

    // 2. Instanced daemons (`key = u64`): one via typed `DaemonSpec::instanced`, one via raw JSON integer key.
    let spec_42 = DaemonSpec::instanced(InstancedDaemon::NAME, &42u64);
    let StartResult::Started { path: path_42 } = env.start_daemon(spec_42)? else {
        panic!("InstancedDaemon:42 should start");
    };
    let spec_99 = DaemonSpec::singleton(InstancedDaemon::NAME)
        .with_key_json(json("99"))
        .with_config(json(r#"{"tag":"worker-99"}"#));
    let StartResult::Started { path: path_99 } = env.start_daemon(spec_99)? else {
        panic!("InstancedDaemon:99 should start");
    };
    env.harness.step();

    assert_eq!(path_42, ActorPath::new("aether.daemons/aether.daemons.sample.instanced:42"));
    assert_eq!(path_99, ActorPath::new("aether.daemons/aether.daemons.sample.instanced:99"));

    let actor_42 = env.resolve::<InstancedDaemon>(&path_42).expect("42 live");
    let asked = env.harness.ask(actor_42, &GetIdentity)?;
    let Answered::Yes(id_42) = env.harness.answer(asked)? else {
        panic!("InstancedDaemon:42 should answer GetIdentity");
    };
    assert_eq!(
        id_42,
        Identity {
            key: 42,
            generation: 0,
            tag: Str::from_static("untagged"),
            path: ActorPath::new("aether.daemons/aether.daemons.sample.instanced:42.0"),
        }
    );

    let before_entry = env
        .find_daemon(&DaemonId::instanced(InstancedDaemon::NAME, KeyName::new("42")))?
        .expect("InstancedDaemon:42 tracked before restart");
    assert_eq!(before_entry.generation, 0);
    assert_eq!(before_entry.restart, RestartPolicy::Permanent);
    assert_eq!(before_entry.on_dependency_restart, DependencyRestart::OneForOne);

    // Restart keyed daemon `InstancedDaemon:42`: logical key stays 42 while ADR-0076 generation advances to 1.
    assert_eq!(
        env.restart_daemon(InstancedDaemon::NAME, Some(KeyName::new("42")), StopMode::Unused)?,
        RestartResult::Restarted { path: path_42.clone() }
    );
    let after_entry = env
        .find_daemon(&DaemonId::instanced(InstancedDaemon::NAME, KeyName::new("42")))?
        .expect("InstancedDaemon:42 tracked after restart");
    assert_eq!(after_entry.generation, 1);
    env.harness.step();
    let actor_42_gen1 = env.resolve::<InstancedDaemon>(&path_42).expect("42 gen 1 live");
    assert_ne!(actor_42.id(), actor_42_gen1.id(), "restarted generation must have a distinct concrete ActorId");
    let asked = env.harness.ask(actor_42_gen1, &GetIdentity)?;
    let Answered::Yes(id_42_gen1) = env.harness.answer(asked)? else {
        panic!("InstancedDaemon:42 gen 1 should answer GetIdentity");
    };
    assert_eq!(
        id_42_gen1,
        Identity {
            key: 42,
            generation: 1,
            tag: Str::from_static("untagged"),
            path: ActorPath::new("aether.daemons/aether.daemons.sample.instanced:42.1"),
        }
    );

    let actor_99 = env.resolve::<InstancedDaemon>(&path_99).expect("99 live");
    let asked = env.harness.ask(actor_99, &GetIdentity)?;
    let Answered::Yes(id_99) = env.harness.answer(asked)? else {
        panic!("InstancedDaemon:99 should answer GetIdentity");
    };
    assert_eq!(
        id_99,
        Identity {
            key: 99,
            generation: 0,
            tag: Str::from_static("worker-99"),
            path: ActorPath::new("aether.daemons/aether.daemons.sample.instanced:99.0"),
        }
    );

    // 3. Upfront validation refusals.
    let missing_kind = KindName::new("aether.daemons.sample.does_not_exist");
    assert_eq!(
        env.start_daemon(DaemonSpec::singleton(missing_kind.clone()))?,
        StartResult::Refused(StartRefused::NotPublished(missing_kind))
    );
    assert_eq!(
        env.start_daemon(DaemonSpec::singleton(WrongParentActor::NAME))?,
        StartResult::Refused(StartRefused::WrongParent(WrongParentActor::NAME))
    );
    assert_eq!(
        env.start_daemon(DaemonSpec::singleton(PermanentDaemon::NAME))?,
        StartResult::Refused(StartRefused::NotReplaceable(PermanentDaemon::NAME))
    );
    assert_eq!(
        env.start_daemon(DaemonSpec::singleton(UnsupervisedActor::NAME))?,
        StartResult::Refused(StartRefused::NotSupervised(UnsupervisedActor::NAME))
    );
    assert!(matches!(
        env.start_daemon(DaemonSpec::singleton(InstancedDaemon::NAME))?,
        StartResult::Refused(StartRefused::InvalidKey(_))
    ));
    assert!(matches!(
        env.start_daemon(DaemonSpec::with_key_name(SingletonDaemon::NAME, &KeyName::new("bad")))?,
        StartResult::Refused(StartRefused::InvalidKey(_))
    ));
    assert!(matches!(
        env.start_daemon(
            DaemonSpec::instanced(InstancedDaemon::NAME, &7u64).with_config(json(r#"{"unknown_field":1}"#))
        )?,
        StartResult::Refused(StartRefused::InvalidConfig(_))
    ));
    assert!(matches!(
        env.start_daemon(DaemonSpec::singleton(CrashyDaemon::NAME).with_config(json(r#"{"fail_in_begin":true}"#)))?,
        StartResult::Refused(StartRefused::BeginFailed(_))
    ));

    Ok(())
}

#[test]
fn start_daemon_auto_starts_transitive_deps_and_start_batch_rejects_cycles() -> Result<(), Unheard> {
    // Catches broken transitive dependency resolution in `StartDaemon`, cycle acceptance in `StartBatch`, or spawning
    // dependent waves before `Table` folds in wave 0.
    let mut env = Env::new("daemons_batch_and_deps")?;

    // Cycle detection rejects upfront before spawning anything.
    let id_1 = DaemonId::typed(InstancedDaemon::NAME, &1u64);
    let id_2 = DaemonId::typed(InstancedDaemon::NAME, &2u64);
    let cyclic = vec![
        DaemonSpec::instanced(InstancedDaemon::NAME, &1u64).with_after(vec![id_2.clone()]),
        DaemonSpec::instanced(InstancedDaemon::NAME, &2u64).with_after(vec![id_1.clone()]),
    ];
    assert!(matches!(env.start_batch(cyclic)?, BatchResult::Refused(BatchRefused::Cycle(_))));
    assert!(env.list_daemons()?.daemons.is_empty(), "rejected cyclic batch must spawn nothing");

    // Configure a preset for SingletonDaemon, then call StartDaemon(LeafDaemon) directly with nothing running:
    // Daemons must bring up SingletonDaemon (wave 0) -> DependentDaemon (wave 1) -> LeafDaemon (wave 2) automatically.
    assert_eq!(
        env.configure_daemon(
            SingletonDaemon::NAME,
            DaemonPreset::new().with_config(json(r#"{"label":"auto-dep","budget":99}"#)),
        )?,
        DaemonConfigured
    );
    let StartResult::Started { path: auto_leaf_path } = env.start_daemon(DaemonSpec::singleton(LeafDaemon::NAME))?
    else {
        panic!("StartDaemon(LeafDaemon) should auto-start missing transitive dependencies");
    };
    assert_eq!(auto_leaf_path, ActorPath::new("aether.daemons/aether.daemons.sample.leaf"));
    env.harness.step();

    let leaf = env.resolve::<LeafDaemon>(&auto_leaf_path).expect("LeafDaemon live after transitive start");
    let asked = env.harness.ask(leaf, &DepCheck)?;
    let Answered::Yes(status) = env.harness.answer(asked)? else {
        panic!("LeafDaemon should answer DepCheck");
    };
    assert_eq!(
        status,
        DepStatus {
            self_hits: 1,
            upstream: Pong { label: Str::from_static("auto-dep"), budget: 99, version: 1, hits: 1 },
        }
    );

    // Stop the whole chain, then verify StartBatch in reverse order (`Leaf`, `Dependent`, `Singleton`) spawns in 3
    // topological waves with explicit batch config.
    assert_eq!(env.stop_daemon(SingletonDaemon::NAME, None, StopMode::Cascade)?, StopResult::Stopped);
    let batch = vec![
        DaemonSpec::singleton(LeafDaemon::NAME),
        DaemonSpec::singleton(DependentDaemon::NAME),
        DaemonSpec::singleton(SingletonDaemon::NAME).with_config(json(r#"{"label":"root-wave","budget":42}"#)),
    ];
    let BatchResult::Started { paths } = env.start_batch(batch)? else {
        panic!("3-wave StartBatch should succeed");
    };
    assert_eq!(
        paths,
        vec![
            ActorPath::new("aether.daemons/aether.daemons.sample.leaf"),
            ActorPath::new("aether.daemons/aether.daemons.sample.dependent"),
            ActorPath::new("aether.daemons/aether.daemons.sample.singleton"),
        ]
    );
    env.harness.step();

    // Ask LeafDaemon -> hops Leaf -> Dependent -> Singleton over real typed paths in WASM.
    let leaf = env.resolve::<LeafDaemon>(&paths[0]).expect("LeafDaemon live");
    let asked = env.harness.ask(leaf, &DepCheck)?;
    let Answered::Yes(status) = env.harness.answer(asked)? else {
        panic!("LeafDaemon should answer DepCheck");
    };
    assert_eq!(
        status,
        DepStatus {
            self_hits: 1,
            upstream: Pong { label: Str::from_static("root-wave"), budget: 42, version: 1, hits: 1 },
        }
    );

    Ok(())
}

#[test]
fn a_refused_start_stops_what_it_started_and_nothing_that_ran_before() -> Result<(), Unheard> {
    // Catches a start refused in a later wave that answers and leaves the daemons of the earlier waves running under
    // supervision, where a publish stops them; and one that stops a daemon it found running with those it started.
    let mut env = Env::new("daemons_start_rollback")?;
    let failing = DaemonSpec::singleton(LeafDaemon::NAME).with_config(json(r#"{"fail_in_begin":true}"#));
    let running = |env: &mut Env| -> Result<Vec<DaemonId>, Unheard> {
        let daemons = env.list_daemons()?.daemons;
        Ok(daemons.into_iter().map(|daemon| DaemonId { kind: daemon.kind, key: daemon.key }).collect())
    };

    // `LeafDaemon`'s two missing dependencies are started a wave each ahead of it, and then it is refused.
    let refused = env.start_daemon(failing.clone())?;
    assert!(matches!(refused, StartResult::Refused(StartRefused::BeginFailed(_))), "{refused:?}");
    assert_eq!(running(&mut env)?, [], "the dependencies started for a refused daemon are stopped");

    let batch = vec![failing.clone(), DaemonSpec::singleton(DependentDaemon::NAME)];
    let singleton = DaemonId::singleton(SingletonDaemon::NAME);
    let started = env.start_daemon(DaemonSpec::singleton(SingletonDaemon::NAME))?;
    assert!(matches!(started, StartResult::Started { .. }), "{started:?}");
    let BatchResult::Refused(BatchRefused::SpecRefused { daemon, reason }) = env.start_batch(batch)? else {
        panic!("a batch whose last wave fails is refused");
    };
    assert_eq!(daemon, DaemonId::singleton(LeafDaemon::NAME));
    assert!(matches!(reason, StartRefused::BeginFailed(_)), "{reason:?}");
    assert_eq!(running(&mut env)?, [singleton], "the batch's own daemon is stopped, and the one it found is not");

    Ok(())
}

#[test]
fn restart_policies_backoff_and_crash_loop_circuit_breaker() -> Result<(), Unheard> {
    // Catches broken `Permanent` backoff/circuit-breaker tripping to `Faulted`, `Transient` restarting on clean close,
    // or `Temporary` auto-restarting after trap.
    let mut env = Env::new("daemons_supervision_policies")?;
    let crashy_id = DaemonId::singleton(CrashyDaemon::NAME);

    // 1. Permanent: crashes 1 and 2 respawn after backoff; crash 3 within window trips into Faulted.
    let StartResult::Started { path: crashy_path } =
        env.start_daemon(DaemonSpec::singleton(CrashyDaemon::NAME).with_restart(RestartPolicy::Permanent))?
    else {
        panic!("CrashyDaemon should start");
    };
    env.harness.step();

    // Crash #1 -> Backoff -> respawns.
    let _ = env.drain_events()?;
    let actor = env.resolve::<CrashyDaemon>(&crashy_path).expect("crashy live");
    env.harness.tell(actor, &TriggerTrap)?;
    env.wait_for_event(|e| matches!(e, DaemonEvent::Started { id, .. } if *id == crashy_id))?;
    let entry = env.find_daemon(&crashy_id)?.expect("crashy tracked");
    assert_eq!(entry.crashes, 1);
    assert_eq!(entry.state, DaemonState::Running);

    // Crash #2 -> Backoff -> respawns.
    let events_1 = env.drain_events()?;
    assert!(events_1.iter().any(|e| matches!(e, DaemonEvent::Restarting { id, attempt: 1, .. } if *id == crashy_id)));
    let actor = env.resolve::<CrashyDaemon>(&crashy_path).expect("crashy respawned #1");
    env.harness.tell(actor, &TriggerTrap)?;
    env.wait_for_event(|e| matches!(e, DaemonEvent::Started { id, .. } if *id == crashy_id))?;
    let entry = env.find_daemon(&crashy_id)?.expect("crashy tracked");
    assert_eq!(entry.crashes, 2);
    assert_eq!(entry.state, DaemonState::Running);

    // Crash #3 -> trips circuit breaker into Faulted!
    let _ = env.drain_events()?;
    let actor = env.resolve::<CrashyDaemon>(&crashy_path).expect("crashy respawned #2");
    env.harness.tell(actor, &TriggerTrap)?;
    env.wait_for_event(|e| matches!(e, DaemonEvent::Faulted { id, crashes: 3, .. } if *id == crashy_id))?;
    let entry = env.find_daemon(&crashy_id)?.expect("faulted entry tracked");
    assert!(matches!(entry.state, DaemonState::Faulted { crashes: 3, .. }));

    // Manual RestartDaemon recovers a Faulted daemon back to Running.
    assert!(matches!(env.restart_daemon(CrashyDaemon::NAME, None, StopMode::Unused)?, RestartResult::Restarted { .. }));
    assert_eq!(env.stop_daemon(CrashyDaemon::NAME, None, StopMode::Unused)?, StopResult::Stopped);

    // 2. Transient: trap restarts, clean close stays stopped.
    let StartResult::Started { path: crashy_path } =
        env.start_daemon(DaemonSpec::singleton(CrashyDaemon::NAME).with_restart(RestartPolicy::Transient))?
    else {
        panic!("Transient CrashyDaemon should start");
    };
    env.harness.step();
    let _ = env.drain_events()?;
    let actor = env.resolve::<CrashyDaemon>(&crashy_path).expect("transient live");
    env.harness.tell(actor, &TriggerTrap)?;
    env.wait_for_event(|e| matches!(e, DaemonEvent::Started { id, .. } if *id == crashy_id))?;
    let entry = env.find_daemon(&crashy_id)?.expect("transient respawned");
    assert_eq!(entry.crashes, 1);

    let _ = env.drain_events()?;
    let actor = env.resolve::<CrashyDaemon>(&crashy_path).expect("transient respawned");
    env.harness.tell(actor, &TriggerCleanClose)?;
    env.wait_for_event(|e| matches!(e, DaemonEvent::Stopped { id, clean: true } if *id == crashy_id))?;
    assert!(env.list_daemons()?.daemons.is_empty());

    // 3. Temporary: trap stays stopped (no respawn).
    let StartResult::Started { path: crashy_path } =
        env.start_daemon(DaemonSpec::singleton(CrashyDaemon::NAME).with_restart(RestartPolicy::Temporary))?
    else {
        panic!("Temporary CrashyDaemon should start");
    };
    env.harness.step();
    let _ = env.drain_events()?;
    let actor = env.resolve::<CrashyDaemon>(&crashy_path).expect("temporary live");
    env.harness.tell(actor, &TriggerTrap)?;
    env.wait_for_event(|e| matches!(e, DaemonEvent::Stopped { id, clean: false } if *id == crashy_id))?;
    assert!(env.list_daemons()?.daemons.is_empty());

    Ok(())
}

#[test]
fn dependency_restart_one_for_one_vs_cascade() -> Result<(), Unheard> {
    // Catches `OneForOne` spuriously restarting dependents or `Cascade` failing to restart dependents when a singleton
    // dependency crashes and respawns.
    let mut env = Env::new("daemons_dep_restart")?;

    // 1. OneForOne (default): DependentDaemon stays alive with incremented `self_hits` while SingletonDaemon respawns.
    let BatchResult::Started { paths } = env.start_batch(vec![
        DaemonSpec::singleton(SingletonDaemon::NAME).with_restart(RestartPolicy::Permanent),
        DaemonSpec::singleton(DependentDaemon::NAME).with_dependency_restart(DependencyRestart::OneForOne),
    ])?
    else {
        panic!("OneForOne batch should start");
    };
    let (singleton_path, dep_path) = (paths[0].clone(), paths[1].clone());
    env.harness.step();

    let dep = env.resolve::<DependentDaemon>(&dep_path).expect("dep live");
    let asked = env.harness.ask(dep, &DepCheck)?;
    let Answered::Yes(before) = env.harness.answer(asked)? else {
        panic!("DepCheck should answer");
    };
    assert_eq!(before.self_hits, 1);
    assert_eq!(before.upstream.hits, 1);

    // Fault SingletonDaemon and wait for automatic respawn.
    let singleton_id = DaemonId::singleton(SingletonDaemon::NAME);
    let dep_id = DaemonId::singleton(DependentDaemon::NAME);
    let _ = env.drain_events()?;
    let singleton = env.resolve::<SingletonDaemon>(&singleton_path).expect("singleton live");
    env.harness.tell(singleton, &TriggerFault)?;
    env.wait_for_event(|e| matches!(e, DaemonEvent::Started { id, .. } if *id == singleton_id))?;
    env.harness.step();

    let dep = env.resolve::<DependentDaemon>(&dep_path).expect("dep still live");
    let asked = env.harness.ask(dep, &DepCheck)?;
    let Answered::Yes(after) = env.harness.answer(asked)? else {
        panic!("DepCheck after OneForOne restart should answer");
    };
    assert_eq!(after.self_hits, 2, "OneForOne dependent must NOT have restarted");
    assert_eq!(after.upstream.hits, 1, "upstream SingletonDaemon should be a fresh instance");

    // 2. Cascade: replace DependentDaemon with `DependencyRestart::Cascade`, then restart SingletonDaemon.
    assert_eq!(env.stop_daemon(DependentDaemon::NAME, None, StopMode::Unused)?, StopResult::Stopped);
    let StartResult::Started { .. } = env.start_daemon(
        DaemonSpec::singleton(DependentDaemon::NAME).with_dependency_restart(DependencyRestart::Cascade),
    )?
    else {
        panic!("Cascade DependentDaemon should start");
    };
    env.harness.step();

    // Hit DependentDaemon twice so `self_hits == 2`.
    let dep = env.resolve::<DependentDaemon>(&dep_path).expect("cascade dep live");
    let asked = env.harness.ask(dep, &DepCheck)?;
    let _ = env.harness.answer(asked)?;
    let asked = env.harness.ask(dep, &DepCheck)?;
    let Answered::Yes(before_cascade) = env.harness.answer(asked)? else {
        panic!("second DepCheck should answer");
    };
    assert_eq!(before_cascade.self_hits, 2);

    // Fault SingletonDaemon -> DependentDaemon must stop and respawn fresh (`self_hits` resets to 1!).
    let _ = env.drain_events()?;
    let singleton = env.resolve::<SingletonDaemon>(&singleton_path).expect("singleton live");
    env.harness.tell(singleton, &TriggerFault)?;
    env.wait_for_event(|e| matches!(e, DaemonEvent::Started { id, .. } if *id == dep_id))?;
    env.harness.step();

    let dep = env.resolve::<DependentDaemon>(&dep_path).expect("cascade dep respawned");
    let asked = env.harness.ask(dep, &DepCheck)?;
    let Answered::Yes(after_cascade) = env.harness.answer(asked)? else {
        panic!("DepCheck after Cascade restart should answer");
    };
    assert_eq!(after_cascade.self_hits, 1, "Cascade dependent must have restarted cleanly");
    assert_eq!(after_cascade.upstream.hits, 1);

    Ok(())
}

#[test]
fn stop_modes_unused_cascade_unresponsive_and_force_eviction() -> Result<(), Unheard> {
    // Catches `Daemons`'s own spawn reliance blocking `StopMode::Unused`, missing `InUse` refusal while a caller
    // lives, wrong reverse order in `StopMode::Cascade`, silent force-kill under `Unused`, or wedged daemon surviving
    // `StopMode::Force`.
    let mut env = Env::new("daemons_stop_modes")?;

    // 1. StopMode::Unused: refused while CallerActor lives, succeeds once CallerActor ends.
    let StartResult::Started { .. } = env.start_daemon(DaemonSpec::singleton(SingletonDaemon::NAME))? else {
        panic!("SingletonDaemon should start");
    };
    env.harness.step();

    let caller = env.spawn_caller(CallerActor::NAME)?;
    let refused = env.stop_daemon(SingletonDaemon::NAME, None, StopMode::Unused)?;
    let StopResult::Refused(StopRefused::InUse { holders }) = refused else {
        panic!("expected StopRefused::InUse while CallerActor lives, got {refused:?}");
    };
    assert_eq!(holders.len(), 1, "Daemons itself must be filtered out of holders_of");
    assert!(
        holders[0].path.as_ref().is_some_and(|p| p.last().kind() == &CallerActor::NAME),
        "holder must name CallerActor, got {holders:?}"
    );

    env.close_caller(caller)?;
    // Restart SingletonDaemon onto generation 1, spawn a new CallerActor against gen 1, and verify StopMode::Unused
    // tracks holders across generations!
    assert!(matches!(
        env.restart_daemon(SingletonDaemon::NAME, None, StopMode::Unused)?,
        RestartResult::Restarted { .. }
    ));
    env.harness.step();
    let caller_gen1 = env.spawn_caller(CallerActor::NAME)?;
    assert!(matches!(
        env.stop_daemon(SingletonDaemon::NAME, None, StopMode::Unused)?,
        StopResult::Refused(StopRefused::InUse { .. })
    ));
    env.close_caller(caller_gen1)?;
    assert_eq!(
        env.stop_daemon(SingletonDaemon::NAME, None, StopMode::Unused)?,
        StopResult::Stopped,
        "StopMode::Unused must succeed once CallerActor on generation 1 ends"
    );

    // 2. StopMode::Cascade: stops Leaf -> Dependent -> Singleton strictly leaf-first.
    let BatchResult::Started { .. } = env.start_batch(vec![
        DaemonSpec::singleton(SingletonDaemon::NAME),
        DaemonSpec::singleton(DependentDaemon::NAME),
        DaemonSpec::singleton(LeafDaemon::NAME),
    ])?
    else {
        panic!("3-level chain should start");
    };
    env.harness.step();
    let _ = env.drain_events()?;

    assert_eq!(env.stop_daemon(SingletonDaemon::NAME, None, StopMode::Cascade)?, StopResult::Stopped);
    let stopped_order: Vec<KindName> = env
        .drain_events()?
        .into_iter()
        .filter_map(|event| match event {
            DaemonEvent::Stopped { id, .. } => Some(id.kind),
            _ => None,
        })
        .collect();
    assert_eq!(
        stopped_order,
        vec![LeafDaemon::NAME, DependentDaemon::NAME, SingletonDaemon::NAME],
        "StopMode::Cascade must stop daemons strictly leaf-first"
    );

    // 3. WedgedDaemon: Unused times out into Unresponsive without killing; Force evicts via terminate_child.
    let wedged_spec = DaemonSpec::singleton(WedgedDaemon::NAME).with_stop_grace_nanos(25_000_000);
    let StartResult::Started { path: wedged_path } = env.start_daemon(wedged_spec)? else {
        panic!("WedgedDaemon should start");
    };
    env.harness.step();

    assert_eq!(env.stop_daemon(WedgedDaemon::NAME, None, StopMode::Unused)?, StopResult::Unresponsive);
    let entry = env.find_daemon(&DaemonId::singleton(WedgedDaemon::NAME))?.expect("wedged entry remains");
    assert_eq!(entry.state, DaemonState::Unresponsive);

    // Verify WedgedDaemon is still alive (Unused never silently force-kills!).
    let wedged = env.resolve::<WedgedDaemon>(&wedged_path).expect("wedged daemon still alive after Unused timeout");
    let asked = env.harness.ask(wedged, &Ping)?;
    assert!(matches!(env.harness.answer(asked)?, Answered::Yes(_)));

    // Now StopMode::Force evicts WedgedDaemon via `turn.terminate_child` (auto-unbinding logical slot)!
    assert_eq!(env.stop_daemon(WedgedDaemon::NAME, None, StopMode::Force)?, StopResult::Stopped);
    assert!(env.find_daemon(&DaemonId::singleton(WedgedDaemon::NAME))?.is_none());
    assert!(env.resolve::<WedgedDaemon>(&wedged_path).is_none(), "terminated daemon must be removed from Table");

    // Respawn WedgedDaemon after forced termination -> gets a fresh concrete generation at the same logical path!
    let StartResult::Started { path: wedged_path_2 } =
        env.start_daemon(DaemonSpec::singleton(WedgedDaemon::NAME).with_stop_grace_nanos(25_000_000))?
    else {
        panic!("WedgedDaemon should respawn cleanly after Force termination");
    };
    assert_eq!(wedged_path_2, wedged_path);
    env.harness.step();
    let wedged_2 = env.resolve::<WedgedDaemon>(&wedged_path_2).expect("respawned wedged daemon live");
    assert_ne!(wedged.id(), wedged_2.id(), "respawned wedged daemon must occupy a new concrete generation");
    let asked = env.harness.ask(wedged_2, &Ping)?;
    assert!(matches!(env.harness.answer(asked)?, Answered::Yes(_)));
    assert_eq!(env.stop_daemon(WedgedDaemon::NAME, None, StopMode::Force)?, StopResult::Stopped);

    Ok(())
}

#[test]
fn restart_tool_handoff_hot_upgrade_replace_offer_and_out_of_date_visibility() -> Result<(), Unheard> {
    // Catches `Offered::Taken` tool races during `RestartDaemon`, broken `ReplaceOffer` on hot-upgraded WASM daemons,
    // or missing `CodeStatus::OutOfDate` reporting when a live guest defers upgrade while pinned.
    let mut env = Env::new("daemons_upgrade_and_tools")?;

    // 1. Start SingletonDaemon (v1) and verify its `sample_ping` tool is offered directly to `Tools`.
    let StartResult::Started { path: singleton_path } =
        env.start_daemon(DaemonSpec::singleton(SingletonDaemon::NAME))?
    else {
        panic!("SingletonDaemon should start");
    };
    env.harness.step();
    env.harness.step();

    let pong: Pong = env.call_tool("sample_ping", &SamplePingTool)?.expect("sample_ping tool succeeds");
    assert_eq!(pong.version, 1);
    assert_eq!(pong.hits, 1);

    // 2. RestartDaemon waits for Ended(old) so Tools clears old's tool before new's Offer lands (zero Taken race).
    assert!(matches!(
        env.restart_daemon(SingletonDaemon::NAME, None, StopMode::Unused)?,
        RestartResult::Restarted { .. }
    ));
    env.harness.step();
    env.harness.step();

    let pong: Pong = env.call_tool("sample_ping", &SamplePingTool)?.expect("sample_ping works after RestartDaemon");
    assert_eq!(pong.version, 1);
    assert_eq!(pong.hits, 1, "restarted daemon has fresh hits counter");

    // 3. Start PinnedDaemon (v1), defer its upgrade (`Upgrade::Later`), and attach PinHolder (`depends(PinnedDaemon)`).
    let StartResult::Started { path: pinned_path } = env.start_daemon(DaemonSpec::singleton(PinnedDaemon::NAME))?
    else {
        panic!("PinnedDaemon should start");
    };
    env.harness.step();
    let pinned = env.resolve::<PinnedDaemon>(&pinned_path).expect("PinnedDaemon live");
    env.harness.tell(pinned, &SetDeferUpgrade { defer: true })?;
    let pin_holder = env.spawn_caller(PinHolder::NAME)?;

    // 4. Publish SAMPLE_WASM_V2! Because `PinnedDaemon` answers `Upgrade::Later`, ADR-0054 holds the publish group on
    // v1 until it is ready, so `ListDaemons` reports `CodeStatus::OutOfDate { running, head, pinned_by }`!
    env.publish_bytes(SAMPLE_WASM_V2)?;
    env.harness.step();
    env.harness.step();

    let pinned_entry = env.find_daemon(&DaemonId::singleton(PinnedDaemon::NAME))?.expect("pinned entry");
    match &pinned_entry.code_status {
        CodeStatus::OutOfDate { running, head, pinned_by } => {
            assert_ne!(running, head, "running blob hash must differ from v2 head hash");
            assert!(
                pinned_by.iter().any(|h| h.path.as_ref().is_some_and(|p| p.last().kind() == &PinHolder::NAME)),
                "pinned_by must list PinHolder, got {pinned_by:?}"
            );
        }
        CodeStatus::UpToDate => panic!("expected PinnedDaemon CodeStatus::OutOfDate, got UpToDate"),
    }

    // 5. Release defer on PinnedDaemon and close PinHolder -> the publish group commits atomically, moving BOTH
    // `SingletonDaemon` (with `take_over` preserving state) and `PinnedDaemon` onto v2!
    env.harness.tell(pinned, &SetDeferUpgrade { defer: false })?;
    env.close_caller(pin_holder)?;
    env.harness.step();
    env.harness.step();
    env.harness.step();

    let singleton_entry = env.find_daemon(&DaemonId::singleton(SingletonDaemon::NAME))?.expect("singleton entry");
    assert_eq!(singleton_entry.code_status, CodeStatus::UpToDate);
    let pinned_after = env.find_daemon(&DaemonId::singleton(PinnedDaemon::NAME))?.expect("pinned entry");
    assert_eq!(pinned_after.code_status, CodeStatus::UpToDate, "PinnedDaemon must upgrade to v2 once released");

    let singleton = env.resolve::<SingletonDaemon>(&singleton_path).expect("SingletonDaemon live on v2");
    let asked = env.harness.ask(singleton, &Ping)?;
    let Answered::Yes(upgraded_pong) = env.harness.answer(asked)? else {
        panic!("upgraded SingletonDaemon should answer Ping");
    };
    assert_eq!(upgraded_pong.version, 2, "SingletonDaemon must run v2 after upgrade");
    assert_eq!(upgraded_pong.hits, 2, "in-place take_over must preserve hits");

    // 6. Call `RefreshTools` on upgraded SingletonDaemon -> invokes `Tools::ReplaceOffer` atomically!
    let asked = env.harness.ask(singleton, &RefreshTools)?;
    let Answered::Yes(ToolsRefreshed { offered }) = env.harness.answer(asked)? else {
        panic!("RefreshTools should answer");
    };
    assert_eq!(offered, Offered::Yes, "ReplaceOffer must atomically swap v1 tool to v2 tool");

    let sheets = env.list_tools()?;
    assert!(!sheets.tools.iter().any(|s| s.name.as_str() == "sample_ping"), "v1 tool withdrawn atomically");
    assert!(sheets.tools.iter().any(|s| s.name.as_str() == "sample_ping_v2"), "v2 tool live immediately");
    let pong_v2: Pong = env.call_tool("sample_ping_v2", &SamplePingV2Tool)?.expect("sample_ping_v2 works");
    assert_eq!(pong_v2.version, 2);

    let asked = env.harness.ask(pinned, &Ping)?;
    let Answered::Yes(pinned_pong) = env.harness.answer(asked)? else {
        panic!("upgraded PinnedDaemon should answer Ping");
    };
    assert_eq!(pinned_pong.version, 2);

    Ok(())
}

#[test]
fn ambient_query_capability_gated_control_and_daemons_tools_roundtrip() -> Result<(), Unheard> {
    // Catches ambient `path::<Daemons>(())` accepting control mail, broken WASM guest `DaemonsQuery`, or unfit /
    // broken `DaemonsTools` sheets and round-trips.
    let mut env = Env::new("daemons_authority_and_tools")?;

    // 1. Validate DaemonsTools sheets with `unfit_sheets` (zero bad flags / non-object schemas).
    let tool_sheets = DaemonsTools::tool_sheets();
    assert!(unfit_sheets(&tool_sheets, &["list_daemons"]).is_empty(), "all DaemonsTools sheets must be valid");

    // 2. Ambient `path::<Daemons>(())` keeps `DaemonsQuery` and NEVER keeps `DaemonsControl`!
    let declared = Declared::of::<Daemons>();
    assert!(declared.keeps_all(DaemonsQuery::PROVING.relying()), "ambient Daemons must speak DaemonsQuery");
    assert!(
        !declared.keeps_all(DaemonsControl::PROVING.relying()),
        "ambient Daemons must NOT speak DaemonsControl (capability-gated via private Controller)"
    );
    let ambient_daemons = env.harness.root::<Daemons>();
    assert_ne!(
        ambient_daemons.id(),
        env.control.id(),
        "DaemonsControl capability ref must point to private child Controller, not ambient Daemons"
    );

    // 3. Real WASM guest (`QueryGuest`) addresses ambient `DaemonsQuery` cleanly.
    let StartResult::Started { path: query_path } = env.start_daemon(DaemonSpec::singleton(QueryGuest::NAME))? else {
        panic!("QueryGuest should start");
    };
    env.harness.step();
    let query_guest = env.resolve::<QueryGuest>(&query_path).expect("QueryGuest live");
    let asked = env.harness.ask(query_guest, &QueryDaemonsNow)?;
    let Answered::Yes(guest_list) = env.harness.answer(asked)? else {
        panic!("QueryGuest should receive DaemonList from ambient DaemonsQuery");
    };
    assert!(guest_list.daemons.iter().any(|entry| entry.kind == QueryGuest::NAME));

    // 4. DaemonsTools round-trip through `Tools`: start_daemon -> list_daemons -> restart_daemon -> stop_daemon.
    let started: DaemonStarted = env
        .call_tool(
            "start_daemon",
            &StartDaemonInput {
                kind: SingletonDaemon::NAME,
                key: None,
                config: Some(json(r#"{"label":"via-tool","budget":55}"#)),
                restart: Some(RestartPolicy::Transient),
                on_dependency_restart: None,
                stop_grace_nanos: None,
            },
        )?
        .expect("start_daemon tool should succeed");
    assert_eq!(started.path, ActorPath::new("aether.daemons/aether.daemons.sample.singleton"));

    let listed: DaemonList = env.call_tool("list_daemons", &ListDaemons)?.expect("list_daemons tool should succeed");
    assert!(listed.daemons.iter().any(|entry| entry.kind == SingletonDaemon::NAME));

    let restarted: DaemonRestarted = env
        .call_tool(
            "restart_daemon",
            &RestartDaemonInput { kind: SingletonDaemon::NAME, key: None, mode: Some(StopMode::Unused) },
        )?
        .expect("restart_daemon tool should succeed");
    assert_eq!(restarted.path, started.path);

    let stopped: DaemonStopped = env
        .call_tool(
            "stop_daemon",
            &StopDaemonInput { kind: SingletonDaemon::NAME, key: None, mode: Some(StopMode::Unused) },
        )?
        .expect("stop_daemon tool should succeed");
    assert!(stopped.stopped);

    let listed_after: DaemonList = env.call_tool("list_daemons", &ListDaemons)?.expect("list_daemons after stop");
    assert!(!listed_after.daemons.iter().any(|entry| entry.kind == SingletonDaemon::NAME));

    Ok(())
}

#[test]
fn publish_barrier_auto_starts_singleton_daemons_in_waves_before_publish_returns() -> Result<(), Unheard> {
    // Catches races where `Library::PublishBytes` answers `Published` before singleton daemons finish multi-wave
    // startup and fold into `Table`, or auto-starting ineligible actor kinds (instanced, permanent, unsupervised,
    // wrong parent), or ignoring `DaemonsSettings` / `ConfigureDaemon` presets.
    let settings = DaemonsSettings::default().with_preset(
        SingletonDaemon::NAME,
        DaemonPreset::new()
            .with_config(json(r#"{"label":"from-settings","budget":77}"#))
            .with_restart(RestartPolicy::Transient),
    );
    let mut env = Env::boot("daemons_publish_barrier", settings)?;

    // Override preset dynamically via `ConfigureDaemon` before publishing.
    assert_eq!(
        env.configure_daemon(
            SingletonDaemon::NAME,
            DaemonPreset::new()
                .with_config(json(r#"{"label":"from-preset","budget":321}"#))
                .with_restart(RestartPolicy::Transient),
        )?,
        DaemonConfigured
    );

    // Publish `SAMPLE_WASM` with zero manual `StartDaemon` calls and zero extra `step()` calls after PublishBytes.
    let published = env.publish_bytes_raw(SAMPLE_WASM)?;
    assert!(matches!(published, BytesPublished::Published { publish: 1, .. }), "{published:?}");

    // Immediately (ZERO extra `step()` calls!) every eligible singleton daemon across all 3 waves must already be
    // live and folded in `Table`, so resolving and calling `LeafDaemon -> DependentDaemon -> SingletonDaemon` works
    // on the very next turn with zero race.
    let leaf_path = ActorPath::new("aether.daemons/aether.daemons.sample.leaf");
    let leaf =
        env.resolve::<LeafDaemon>(&leaf_path).expect("LeafDaemon must already be live when PublishBytes returns");
    let asked = env.harness.ask(leaf, &DepCheck)?;
    let Answered::Yes(status) = env.harness.answer(asked)? else {
        panic!("LeafDaemon should answer DepCheck immediately after PublishBytes");
    };
    assert_eq!(
        status,
        DepStatus {
            self_hits: 1,
            upstream: Pong { label: Str::from_static("from-preset"), budget: 321, version: 1, hits: 1 },
        }
    );

    // Verify ineligible kinds were NOT auto-started.
    let listed = env.list_daemons()?;
    let running_kinds: Vec<KindName> = listed.daemons.iter().map(|entry| entry.kind.clone()).collect();
    for expected in [
        SingletonDaemon::NAME,
        DependentDaemon::NAME,
        LeafDaemon::NAME,
        CrashyDaemon::NAME,
        PinnedDaemon::NAME,
        QueryGuest::NAME,
        WedgedDaemon::NAME,
    ] {
        assert!(running_kinds.contains(&expected), "expected `{expected}` to auto-start");
    }
    for ineligible in [InstancedDaemon::NAME, PermanentDaemon::NAME, UnsupervisedActor::NAME, WrongParentActor::NAME] {
        assert!(!running_kinds.contains(&ineligible), "ineligible kind `{ineligible}` must not auto-start");
    }

    // Verify the `PublishSynced { number: 1 }` event was pushed to subscribers.
    let events = env.drain_events()?;
    assert!(events.contains(&DaemonEvent::PublishSynced { number: 1 }), "expected PublishSynced event: {events:?}");

    Ok(())
}

#[test]
fn publish_barrier_fails_publish_and_rolls_back_partial_daemons_on_begin_trap() -> Result<(), Unheard> {
    // Catches `PublishBytes` returning `Published` when a singleton daemon traps in `begin()`, or leaking earlier-wave
    // daemons started before a later wave failed.
    let settings = DaemonsSettings::default()
        .with_preset(LeafDaemon::NAME, DaemonPreset::new().with_config(json(r#"{"fail_in_begin":true}"#)))
        .with_preset(WedgedDaemon::NAME, DaemonPreset::new().with_stop_grace_nanos(25_000_000));
    let mut env = Env::boot("daemons_publish_rollback", settings)?;

    // Wave 0 (5 daemons) and Wave 1 (`DependentDaemon`) start cleanly, then Wave 2 (`LeafDaemon`) traps in `begin()`.
    // The barrier must roll back all 6 partial daemons and refuse `PublishBytes` (never `Published`).
    let refused = env.publish_bytes_raw(SAMPLE_WASM)?;
    assert!(matches!(refused, BytesPublished::Refused), "expected BytesPublished::Refused, got {refused:?}");

    let remaining = env.list_daemons()?;
    assert!(
        remaining.daemons.is_empty(),
        "failed publish must roll back every partial daemon started in earlier waves: {:?}",
        remaining.daemons
    );

    // Fix the preset via `ConfigureDaemon` and publish `SAMPLE_WASM_V2` -> succeeds cleanly!
    assert_eq!(
        env.configure_daemon(LeafDaemon::NAME, DaemonPreset::new().with_config(json(r#"{"fail_in_begin":false}"#)))?,
        DaemonConfigured
    );
    let published = env.publish_bytes_raw(SAMPLE_WASM_V2)?;
    assert!(matches!(published, BytesPublished::Published { .. }), "fixed publish should succeed: {published:?}");
    let leaf = env
        .resolve::<LeafDaemon>(&ActorPath::new("aether.daemons/aether.daemons.sample.leaf"))
        .expect("LeafDaemon live after fixing preset");
    let asked = env.harness.ask(leaf, &DepCheck)?;
    assert!(matches!(env.harness.answer(asked)?, Answered::Yes(_)));

    Ok(())
}

#[test]
fn administratively_stopped_daemon_stays_stopped_across_publishes_until_explicit_start() -> Result<(), Unheard> {
    // Catches auto-start resurrecting a daemon an administrator explicitly stopped when a later publish arrives, or
    // failing to clear the administrative stop flag on explicit `StartDaemon`.
    let mut env = Env::boot("daemons_admin_stop", DaemonsSettings::default())?;
    let published = env.publish_bytes_raw(SAMPLE_WASM)?;
    assert!(matches!(published, BytesPublished::Published { publish: 1, .. }), "{published:?}");

    // Explicitly stop `LeafDaemon`; a subsequent publish must NOT restart it.
    assert_eq!(env.stop_daemon(LeafDaemon::NAME, None, StopMode::Unused)?, StopResult::Stopped);
    assert!(env.find_daemon(&DaemonId::singleton(LeafDaemon::NAME))?.is_none());

    let second = env.publish_bytes_raw(SAMPLE_WASM_V2)?;
    assert!(matches!(second, BytesPublished::Published { publish: 2, .. }), "{second:?}");
    assert!(
        env.find_daemon(&DaemonId::singleton(LeafDaemon::NAME))?.is_none(),
        "administratively stopped daemon must remain stopped across later publishes"
    );

    // Cascade-stop `SingletonDaemon` -> stops `DependentDaemon` and `SingletonDaemon`, and both stay stopped on a
    // third publish.
    assert_eq!(env.stop_daemon(SingletonDaemon::NAME, None, StopMode::Cascade)?, StopResult::Stopped);
    let third = env.publish_bytes_raw(SAMPLE_WASM)?;
    assert!(matches!(third, BytesPublished::Published { publish: 3, .. }), "{third:?}");
    assert!(env.find_daemon(&DaemonId::singleton(SingletonDaemon::NAME))?.is_none());
    assert!(env.find_daemon(&DaemonId::singleton(DependentDaemon::NAME))?.is_none());
    assert!(env.find_daemon(&DaemonId::singleton(LeafDaemon::NAME))?.is_none());

    // A start that is refused, and undone, leaves them stopped as they were.
    let failing = DaemonSpec::singleton(LeafDaemon::NAME).with_config(json(r#"{"fail_in_begin":true}"#));
    assert!(matches!(env.start_daemon(failing)?, StartResult::Refused(StartRefused::BeginFailed(_))));
    let fourth = env.publish_bytes_raw(SAMPLE_WASM_V2)?;
    assert!(matches!(fourth, BytesPublished::Published { publish: 4, .. }), "{fourth:?}");
    assert!(env.find_daemon(&DaemonId::singleton(SingletonDaemon::NAME))?.is_none());

    // Explicit `StartDaemon(LeafDaemon)` clears the administrative stop flags and brings up all three in wave order.
    let StartResult::Started { path } = env.start_daemon(DaemonSpec::singleton(LeafDaemon::NAME))? else {
        panic!("explicit StartDaemon(LeafDaemon) must bring up its stopped dependencies too");
    };
    env.harness.step();
    let leaf = env.resolve::<LeafDaemon>(&path).expect("LeafDaemon live after explicit StartDaemon");
    let asked = env.harness.ask(leaf, &DepCheck)?;
    assert!(matches!(env.harness.answer(asked)?, Answered::Yes(_)));

    Ok(())
}

#[test]
fn unsubscribe_daemons_stops_event_delivery_and_resubscribe_sends_fresh_snapshot() -> Result<(), Unheard> {
    // Catches `UnsubscribeDaemons` leaving the sender registered on `Daemons::subscribers`, failing to stop live
    // `DaemonEvent` traffic after unsubscribe, or breaking idempotency and subsequent re-subscription.
    let mut env = Env::new("daemons_unsubscribe")?;
    let daemons = env.harness.root::<Daemons>();
    assert_eq!(env.harness.state(daemons)?.subscriber_count(), 1, "EventObserver subscribes on begin");
    let initial = env.drain_events()?;
    assert!(
        initial.iter().any(|event| matches!(event, DaemonEvent::Snapshot { .. })),
        "initial SubscribeDaemons must deliver Snapshot: {initial:?}"
    );

    // Unsubscribe and confirm subscriber_count drops to zero and idempotent repeat is a clean no-op.
    env.set_observer_subscription(ObserverSubscription::Unsubscribe)?;
    assert_eq!(env.harness.state(daemons)?.subscriber_count(), 0);
    env.set_observer_subscription(ObserverSubscription::Unsubscribe)?;
    assert_eq!(env.harness.state(daemons)?.subscriber_count(), 0);

    // Lifecycle transitions while unsubscribed must deliver zero events.
    let StartResult::Started { .. } = env.start_daemon(DaemonSpec::singleton(SingletonDaemon::NAME))? else {
        panic!("SingletonDaemon should start cleanly");
    };
    assert!(matches!(
        env.restart_daemon(SingletonDaemon::NAME, None, StopMode::Unused)?,
        RestartResult::Restarted { .. }
    ));
    env.harness.settle();
    assert!(
        env.drain_events()?.is_empty(),
        "unsubscribed actor must receive zero DaemonEvent notifications during start/restart"
    );

    // Re-subscribing resumes live events with an immediate fresh Snapshot containing the running daemon.
    env.set_observer_subscription(ObserverSubscription::Subscribe)?;
    assert_eq!(env.harness.state(daemons)?.subscriber_count(), 1);
    let snapshot_events = env.drain_events()?;
    assert!(
        snapshot_events.iter().any(|event| matches!(
            event,
            DaemonEvent::Snapshot { daemons } if daemons.iter().any(|entry| entry.kind == SingletonDaemon::NAME)
        )),
        "re-subscribing must deliver a fresh Snapshot including SingletonDaemon: {snapshot_events:?}"
    );

    assert_eq!(env.stop_daemon(SingletonDaemon::NAME, None, StopMode::Unused)?, StopResult::Stopped);
    env.harness.settle();
    let stop_events = env.drain_events()?;
    assert!(
        stop_events.iter().any(|event| matches!(
            event,
            DaemonEvent::Stopped { id, clean: true } if id.kind == SingletonDaemon::NAME
        )),
        "re-subscribed actor must receive subsequent DaemonEvent::Stopped: {stop_events:?}"
    );

    Ok(())
}
