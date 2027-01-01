//! Integration tests for replaceable actors, `Generation<K>` keys, parent-owned logical bindings, subtree isolation,
//! forced termination / fault auto-unbind, and `depends(...)` reliance tracking (ADR-0076).

use aethereal_actor::{
    Actor, ActorRef, Answered, Beginning, Birth, BlobId, BlobType, Bytes, Code, Declared, DeclaredRef, Effect, Ended,
    Ending, Fault, Guests, Held, Later, Links, MailId, Origin, ProtocolRef, Refused, Runs, SeatNumber, Seated, Table,
    Top, Turn, Unanswered, Unfit, What, actor, path, protocol, section,
};
use aethereal_data::{
    ActorId, ActorPath, Bound, Budget, KeyName, Kind, KindName, PathSegment, Plain, TypedKey, to_bytes,
};
use aethereal_substrate::harness::{Bench, Harness, Steps, Unheard};
use aethereal_substrate::{ActorTable, Context, Engine, child_id, path_id};
use std::collections::BTreeMap;
use std::num::NonZeroUsize;
use std::sync::{Arc, RwLock};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.test.rep.empty")]
struct Empty;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.test.rep.crash_reason")]
struct CrashReason;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.test.rep.ping")]
struct Ping;

#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.test.rep.pong")]
struct Pong {
    generation: u64,
    tag: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.test.rep.close")]
struct CloseNow;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.test.rep.crash")]
struct CrashNow;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.test.rep.read_cache")]
struct ReadCache;

#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.test.rep.cache_value")]
struct CacheValue {
    value: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.test.rep.world_key")]
struct WorldKey(KeyName);

impl TypedKey for WorldKey {
    fn to_name(&self) -> KeyName {
        self.0.clone()
    }

    fn from_name(name: &KeyName) -> Option<Self> {
        Some(Self(name.clone()))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.test.rep.spawn_baker")]
struct SpawnBaker {
    tag: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.test.rep.spawn_outcome")]
enum SpawnOutcome {
    Spawned { id_bits: u64 },
    KeyTaken,
    KeyTooLong,
    Missing,
    Other,
}

#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.test.rep.spawn_world")]
struct SpawnWorld {
    key: KeyName,
    tag: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.test.rep.world_reply")]
struct WorldReply {
    key: KeyName,
    generation: u64,
    tag: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.test.rep.terminate_baker")]
struct TerminateBaker;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.test.rep.done")]
struct Done;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.test.rep.check_child")]
struct CheckChild;

#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.test.rep.child_found")]
struct ChildFound {
    id_bits: Option<u64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.test.rep.watch_baker")]
struct WatchBaker;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.test.rep.watched_endings")]
struct WatchedEndings;

#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.test.rep.endings_count")]
struct EndingsCount {
    count: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.test.rep.probe_cache")]
struct ProbeCache;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.test.rep.probe_stale")]
struct ProbeStale;

#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.test.rep.stale_status")]
enum StaleStatus {
    Answered { generation: u64, tag: u64 },
    Ended,
    Missing,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.test.rep.probe_path")]
struct ProbePath;

#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.test.rep.probe_world")]
struct ProbeWorld {
    key: KeyName,
}

#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.test.rep.resolve_concrete")]
struct ResolveConcrete {
    path: ActorPath,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.test.rep.save_baker")]
struct SaveBaker;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.test.rep.ask_ctx")]
struct AskCtx;

#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.test.rep.cache")]
struct Cache {
    value: u64,
}

#[actor(parent = Baker)]
impl Cache {
    fn begin(config: Self) -> Result<Self, Fault> {
        Ok(config)
    }

    #[request]
    fn read(&mut self, _: ReadCache) -> Result<CacheValue, Fault> {
        Ok(CacheValue { value: self.value })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.test.rep.baker")]
struct Baker {
    tag: u64,
    begin_gen: u64,
    end_gen: u64,
}

#[actor(parent = Supervisor, replaceable, spawns(Cache))]
impl Baker {
    fn begin(config: Self, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        let generation = turn.generation().expect("replaceable actor has a generation in begin");
        let cache_value = generation * 100 + config.tag;
        let _ = turn.spawn::<Cache>(&(), Cache { value: cache_value });

        Ok(Self { tag: config.tag, begin_gen: generation, end_gen: 0 })
    }

    fn end(mut self, turn: &mut Ending<'_, Self>) -> Result<(), Fault> {
        self.end_gen = turn.generation().expect("replaceable actor has a generation in end");
        assert_eq!(self.end_gen, self.begin_gen);

        Ok(())
    }

    #[request]
    fn ping(&mut self, _: Ping, turn: &mut Turn<'_, Self>) -> Result<Pong, Fault> {
        let generation = turn.generation().expect("replaceable actor has a generation in turn");
        assert_eq!(generation, self.begin_gen);

        Ok(Pong { generation, tag: self.tag })
    }

    #[tell]
    fn close_now(&mut self, _: CloseNow, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        turn.close();

        Ok(())
    }

    #[tell]
    fn crash_now(&mut self, _: CrashNow) -> Result<(), Fault> {
        Err(Fault::bare::<CrashReason>())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.test.rep.world_sim")]
struct WorldSim {
    tag: u64,
    begin_key: KeyName,
    begin_gen: u64,
}

#[actor(parent = Supervisor, key = WorldKey, replaceable)]
impl WorldSim {
    fn begin(config: Self, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        let key = turn.key().expect("keyed replaceable actor parses its logical key in begin");
        let generation = turn.generation().expect("keyed replaceable actor has a generation in begin");

        Ok(Self { tag: config.tag, begin_key: key.to_name(), begin_gen: generation })
    }

    #[request]
    fn ping(&mut self, _: Ping, turn: &mut Turn<'_, Self>) -> Result<WorldReply, Fault> {
        let key = turn.key().expect("keyed replaceable actor parses its logical key in turn");
        let generation = turn.generation().expect("keyed replaceable actor has a generation in turn");
        assert_eq!(key.to_name(), self.begin_key);
        assert_eq!(generation, self.begin_gen);

        Ok(WorldReply { key: key.to_name(), generation, tag: self.tag })
    }

    #[tell]
    fn close_now(&mut self, _: CloseNow, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        turn.close();

        Ok(())
    }
}

#[derive(Bound)]
#[kind(name = "aether.test.rep.supervisor")]
struct Supervisor {
    last_baker: Option<ActorRef<Baker>>,
    endings: u64,
}

#[actor(parent = Top, spawns(Baker, WorldSim))]
impl Supervisor {
    fn begin(_: Empty, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        assert_eq!(turn.generation(), None, "permanent actor has no generation");

        Ok(Self { last_baker: None, endings: 0 })
    }

    #[request]
    fn spawn_baker(&mut self, msg: SpawnBaker, turn: &mut Turn<'_, Self>) -> Result<SpawnOutcome, Fault> {
        let outcome = match turn.spawn::<Baker>(&(), Baker { tag: msg.tag, begin_gen: 0, end_gen: 0 }) {
            Ok(actor_ref) => {
                let id_bits = actor_ref.seated().id.bits();
                self.last_baker = Some(actor_ref);
                SpawnOutcome::Spawned { id_bits }
            }
            Err(Refused::KeyTaken) => SpawnOutcome::KeyTaken,
            Err(Refused::KeyTooLong) => SpawnOutcome::KeyTooLong,
            Err(Refused::Missing(_)) => SpawnOutcome::Missing,
            Err(_) => SpawnOutcome::Other,
        };

        Ok(outcome)
    }

    #[request]
    fn spawn_world(&mut self, msg: SpawnWorld, turn: &mut Turn<'_, Self>) -> Result<SpawnOutcome, Fault> {
        let key = WorldKey(msg.key.clone());
        let config = WorldSim { tag: msg.tag, begin_key: msg.key, begin_gen: 0 };
        let outcome = match turn.spawn::<WorldSim>(&key, config) {
            Ok(actor_ref) => SpawnOutcome::Spawned { id_bits: actor_ref.seated().id.bits() },
            Err(Refused::KeyTaken) => SpawnOutcome::KeyTaken,
            Err(Refused::KeyTooLong) => SpawnOutcome::KeyTooLong,
            Err(_) => SpawnOutcome::Other,
        };

        Ok(outcome)
    }

    #[request]
    fn terminate_baker(&mut self, _: TerminateBaker, turn: &mut Turn<'_, Self>) -> Result<Done, Fault> {
        if let Some(baker) = turn.child::<Baker>(turn.me(), &()) {
            turn.terminate_child(baker);
        }

        Ok(Done)
    }

    #[request]
    fn check_child(&mut self, _: CheckChild, turn: &mut Turn<'_, Self>) -> Result<ChildFound, Fault> {
        let id_bits = turn.child::<Baker>(turn.me(), &()).map(|found| found.seated().id.bits());

        Ok(ChildFound { id_bits })
    }

    #[request]
    fn watch_baker(&mut self, _: WatchBaker, turn: &mut Turn<'_, Self>) -> Result<Done, Fault> {
        turn.watch(path::<Baker>(()));

        Ok(Done)
    }

    #[request]
    fn endings(&mut self, _: WatchedEndings) -> Result<EndingsCount, Fault> {
        Ok(EndingsCount { count: self.endings })
    }

    #[ended]
    fn on_ended(&mut self, _: Ended) -> Result<(), Fault> {
        self.endings += 1;

        Ok(())
    }
}

#[derive(Bound)]
#[kind(name = "aether.test.rep.consumer")]
struct Consumer {
    saved_baker: Option<ActorRef<Baker>>,
    pending_path: Option<Held<StaleStatus>>,
    pending_cache: Option<Held<CacheValue>>,
    pending_world: Option<Held<WorldReply>>,
}

#[actor(parent = Top, depends(Supervisor))]
impl Consumer {
    fn begin(_: Empty) -> Result<Self, Fault> {
        Ok(Self { saved_baker: None, pending_path: None, pending_cache: None, pending_world: None })
    }

    #[request]
    fn save_baker(&mut self, _: SaveBaker, turn: &mut Turn<'_, Self>) -> Result<ChildFound, Fault> {
        let found = turn.found(&path::<Baker>(()));
        self.saved_baker = found;

        Ok(ChildFound { id_bits: found.map(|actor_ref| actor_ref.seated().id.bits()) })
    }

    #[request]
    fn probe_path(&mut self, _: ProbePath, turn: &mut Turn<'_, Self>) -> Result<Later<StaleStatus>, Fault> {
        let (held, later) = turn.hold::<StaleStatus>();
        self.pending_path = Some(held);
        turn.to(path::<Baker>(())).ask(&Ping, &AskCtx)?;

        Ok(later)
    }

    #[request]
    fn probe_stale(&mut self, _: ProbeStale, turn: &mut Turn<'_, Self>) -> Result<Later<StaleStatus>, Fault> {
        let (held, later) = turn.hold::<StaleStatus>();
        let Some(stale) = self.saved_baker else {
            turn.answer(held, &StaleStatus::Missing)?;
            return Ok(later);
        };
        self.pending_path = Some(held);
        turn.to(stale).ask(&Ping, &AskCtx)?;

        Ok(later)
    }

    #[request]
    fn probe_cache(&mut self, _: ProbeCache, turn: &mut Turn<'_, Self>) -> Result<Later<CacheValue>, Fault> {
        let (held, later) = turn.hold::<CacheValue>();
        let Some(baker) = turn.found(&path::<Baker>(())) else {
            turn.answer(held, &CacheValue { value: 0 })?;
            return Ok(later);
        };
        let Some(cache) = turn.child::<Cache>(baker, &()) else {
            turn.answer(held, &CacheValue { value: 0 })?;
            return Ok(later);
        };
        self.pending_cache = Some(held);
        turn.to(cache).ask(&ReadCache, &AskCtx)?;

        Ok(later)
    }

    #[request]
    fn probe_world(&mut self, msg: ProbeWorld, turn: &mut Turn<'_, Self>) -> Result<Later<WorldReply>, Fault> {
        let (held, later) = turn.hold::<WorldReply>();
        self.pending_world = Some(held);
        turn.to(path::<WorldSim>(WorldKey(msg.key))).ask(&Ping, &AskCtx)?;

        Ok(later)
    }

    #[request]
    fn resolve_concrete(&mut self, msg: ResolveConcrete, turn: &mut Turn<'_, Self>) -> Result<ChildFound, Fault> {
        let id_bits = turn.resolve(&msg.path).map(|found| found.seated().id.bits());

        Ok(ChildFound { id_bits })
    }

    #[answer]
    fn on_pong(&mut self, (answer, _): (Answered<Pong>, AskCtx), turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if let Some(held) = self.pending_path.take() {
            let reply = match answer {
                Answered::Yes(pong) => StaleStatus::Answered { generation: pong.generation, tag: pong.tag },
                Answered::No(Unanswered::Ended) => StaleStatus::Ended,
                Answered::No(_) => StaleStatus::Missing,
            };
            turn.answer(held, &reply)?;
        }

        Ok(())
    }

    #[answer]
    fn on_cache(
        &mut self,
        (answer, _): (Answered<CacheValue>, AskCtx),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        if let Some(held) = self.pending_cache.take() {
            let reply = match answer {
                Answered::Yes(value) => value,
                Answered::No(_) => CacheValue { value: 0 },
            };
            turn.answer(held, &reply)?;
        }

        Ok(())
    }

    #[answer]
    fn on_world(
        &mut self,
        (answer, _): (Answered<WorldReply>, AskCtx),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        if let Some(held) = self.pending_world.take() {
            let reply = match answer {
                Answered::Yes(value) => value,
                Answered::No(_) => WorldReply { key: KeyName::new("ended"), generation: 999, tag: 0 },
            };
            turn.answer(held, &reply)?;
        }

        Ok(())
    }
}

/// Pre-booted test rig with `Supervisor` and `Consumer` roots.
type BenchRig = (Harness<Bench>, ActorRef<Supervisor>, ActorRef<Consumer>);

/// Helper to build a bare harness with `Supervisor` and `Consumer` roots already added.
fn setup_bench() -> Result<BenchRig, Unheard> {
    let mut engine = Engine::new(NonZeroUsize::MIN, 1 << 20, 0, 1 << 24, 0).ready();
    engine.add_root::<Supervisor>(&(), Empty)?;
    engine.add_root::<Consumer>(&(), Empty)?;
    let mut harness = Harness::<Bench>::bare(engine)?;
    let sup = harness.root::<Supervisor>();
    let consumer = harness.root::<Consumer>();

    Ok((harness, sup, consumer))
}

/// Sends a request through `harness`, settles, and returns the answered value.
fn ask_sync<R, K>(harness: &mut Harness<Bench>, target: R, kind: &K) -> Result<R::Answer, Unheard>
where
    R: aethereal_substrate::harness::Askable<K>,
    R::Answer: aethereal_data::Decode<aethereal_actor::Actors>,
    K: Kind + aethereal_data::Encode<aethereal_actor::Actors>,
{
    let id = harness.ask(target, kind)?;
    harness.settle();
    match harness.answer(id)? {
        Answered::Yes(reply) => Ok(reply),
        Answered::No(why) => panic!("unexpected unanswered reply: {why:?}"),
    }
}

#[test]
fn singleton_replaceable_lifecycle_generation_bump_and_stale_ref_isolation() -> Result<(), Unheard> {
    // Catches concrete path reuse, stale ActorRef routing to a newcomer, or failure to auto-unbind on close.
    let (mut harness, supervisor, consumer) = setup_bench()?;

    let SpawnOutcome::Spawned { id_bits: gen0_id } = ask_sync(&mut harness, supervisor, &SpawnBaker { tag: 10 })?
    else {
        panic!("gen 0 spawn succeeds");
    };
    assert_eq!(ask_sync(&mut harness, supervisor, &SpawnBaker { tag: 11 })?, SpawnOutcome::KeyTaken);
    assert_eq!(ask_sync(&mut harness, supervisor, &CheckChild)?, ChildFound { id_bits: Some(gen0_id) });
    assert_eq!(ask_sync(&mut harness, consumer, &SaveBaker)?, ChildFound { id_bits: Some(gen0_id) });
    assert_eq!(ask_sync(&mut harness, consumer, &ProbePath)?, StaleStatus::Answered { generation: 0, tag: 10 });

    let _ = ask_sync(&mut harness, supervisor, &WatchBaker)?;
    let baker0 =
        harness.host().engine().table().found_binding(path::<Baker>(()).names(), Baker::KEY).expect("gen 0 bound");
    harness.tell(ActorRef::<Baker>::found(baker0), &CloseNow)?;
    harness.settle();

    assert_eq!(ask_sync(&mut harness, supervisor, &WatchedEndings)?, EndingsCount { count: 1 });
    assert_eq!(ask_sync(&mut harness, supervisor, &CheckChild)?, ChildFound { id_bits: None });
    assert_eq!(ask_sync(&mut harness, consumer, &ProbePath)?, StaleStatus::Ended);

    let SpawnOutcome::Spawned { id_bits: gen1_id } = ask_sync(&mut harness, supervisor, &SpawnBaker { tag: 20 })?
    else {
        panic!("gen 1 respawn succeeds after close");
    };
    assert_ne!(gen0_id, gen1_id, "gen 1 must have a distinct concrete ActorId (ADR-0008)");
    assert_eq!(ask_sync(&mut harness, consumer, &ProbeStale)?, StaleStatus::Ended, "stale gen 0 ref must stay dead");
    assert_eq!(ask_sync(&mut harness, consumer, &ProbePath)?, StaleStatus::Answered { generation: 1, tag: 20 });

    Ok(())
}

#[test]
fn keyed_replaceable_slots_isolate_keys_and_reject_length_overflow() -> Result<(), Unheard> {
    // Catches keyed generation stripping, cross-key interference on stop/respawn, and >64-byte KeyName overflow.
    let (mut harness, supervisor, consumer) = setup_bench()?;

    let overworld = KeyName::new("overworld");
    let nether = KeyName::new("nether");
    let SpawnOutcome::Spawned { id_bits: ow0 } =
        ask_sync(&mut harness, supervisor, &SpawnWorld { key: overworld.clone(), tag: 1 })?
    else {
        panic!("overworld gen 0 spawns");
    };
    let SpawnOutcome::Spawned { id_bits: ne0 } =
        ask_sync(&mut harness, supervisor, &SpawnWorld { key: nether.clone(), tag: 2 })?
    else {
        panic!("nether gen 0 spawns");
    };
    assert_ne!(ow0, ne0);
    assert_eq!(
        ask_sync(&mut harness, consumer, &ProbeWorld { key: overworld.clone() })?,
        WorldReply { key: overworld.clone(), generation: 0, tag: 1 }
    );
    assert_eq!(
        ask_sync(&mut harness, consumer, &ProbeWorld { key: nether.clone() })?,
        WorldReply { key: nether.clone(), generation: 0, tag: 2 }
    );

    let ow_ref = harness
        .host()
        .engine()
        .table()
        .found_binding(path::<WorldSim>(WorldKey(overworld.clone())).names(), WorldSim::KEY)
        .expect("overworld gen 0 bound");
    harness.tell(ActorRef::<WorldSim>::found(ow_ref), &CloseNow)?;
    harness.settle();

    let SpawnOutcome::Spawned { id_bits: ow1 } =
        ask_sync(&mut harness, supervisor, &SpawnWorld { key: overworld.clone(), tag: 3 })?
    else {
        panic!("overworld gen 1 respawns");
    };
    assert_ne!(ow0, ow1);
    assert_eq!(
        ask_sync(&mut harness, consumer, &ProbeWorld { key: overworld.clone() })?,
        WorldReply { key: overworld, generation: 1, tag: 3 }
    );
    assert_eq!(
        ask_sync(&mut harness, consumer, &ProbeWorld { key: nether.clone() })?,
        WorldReply { key: nether, generation: 0, tag: 2 },
        "nether must stay at gen 0 untouched"
    );

    let full_64 = KeyName::parse(&"k".repeat(64)).expect("64-byte logical key is valid");
    assert_eq!(ask_sync(&mut harness, supervisor, &SpawnWorld { key: full_64, tag: 9 })?, SpawnOutcome::KeyTooLong);

    Ok(())
}

#[test]
fn logical_dotted_key_does_not_collide_with_concrete_generation_path() -> Result<(), Unheard> {
    // Catches storing bindings in the same map as concrete actors, where logical `foo.0` would collide with concrete
    // `foo` gen 0 (`:foo.0`).
    let (mut harness, supervisor, consumer) = setup_bench()?;

    let foo = KeyName::new("foo");
    let foo_dot_zero = KeyName::new("foo.0");
    let SpawnOutcome::Spawned { id_bits: foo_id } =
        ask_sync(&mut harness, supervisor, &SpawnWorld { key: foo.clone(), tag: 100 })?
    else {
        panic!("logical foo spawns at concrete :foo.0");
    };
    let SpawnOutcome::Spawned { id_bits: foo0_id } =
        ask_sync(&mut harness, supervisor, &SpawnWorld { key: foo_dot_zero.clone(), tag: 200 })?
    else {
        panic!("logical foo.0 spawns at concrete :foo.0.0 without collision");
    };
    assert_ne!(foo_id, foo0_id);

    assert_eq!(
        ask_sync(&mut harness, consumer, &ProbeWorld { key: foo.clone() })?,
        WorldReply { key: foo, generation: 0, tag: 100 }
    );
    assert_eq!(
        ask_sync(&mut harness, consumer, &ProbeWorld { key: foo_dot_zero.clone() })?,
        WorldReply { key: foo_dot_zero.clone(), generation: 0, tag: 200 }
    );

    // Untyped `resolve` checks concrete `actors` first (`.../world_sim:foo.0` is `foo`'s concrete gen 0 actor).
    let concrete_foo_gen0 = path::<WorldSim>(WorldKey(foo_dot_zero)).names().clone();
    assert_eq!(
        ask_sync(&mut harness, consumer, &ResolveConcrete { path: concrete_foo_gen0 })?,
        ChildFound { id_bits: Some(foo_id) }
    );

    Ok(())
}

#[test]
fn fault_and_terminate_child_both_auto_unbind_and_allow_respawn() -> Result<(), Unheard> {
    // Catches bindings leaking after a handler fault or forced `terminate_child`.
    let (mut harness, supervisor, consumer) = setup_bench()?;

    let SpawnOutcome::Spawned { .. } = ask_sync(&mut harness, supervisor, &SpawnBaker { tag: 1 })? else {
        panic!("gen 0 spawns");
    };
    let baker0 =
        harness.host().engine().table().found_binding(path::<Baker>(()).names(), Baker::KEY).expect("gen 0 bound");
    harness.tell(ActorRef::<Baker>::found(baker0), &CrashNow)?;
    harness.settle();
    assert_eq!(ask_sync(&mut harness, supervisor, &CheckChild)?, ChildFound { id_bits: None });

    let SpawnOutcome::Spawned { .. } = ask_sync(&mut harness, supervisor, &SpawnBaker { tag: 2 })? else {
        panic!("gen 1 spawns after fault");
    };
    assert_eq!(ask_sync(&mut harness, consumer, &ProbePath)?, StaleStatus::Answered { generation: 1, tag: 2 });

    let _ = ask_sync(&mut harness, supervisor, &TerminateBaker)?;
    harness.settle();
    assert_eq!(ask_sync(&mut harness, supervisor, &CheckChild)?, ChildFound { id_bits: None });

    let SpawnOutcome::Spawned { .. } = ask_sync(&mut harness, supervisor, &SpawnBaker { tag: 3 })? else {
        panic!("gen 2 spawns after terminate_child");
    };
    assert_eq!(ask_sync(&mut harness, consumer, &ProbePath)?, StaleStatus::Answered { generation: 2, tag: 3 });

    Ok(())
}

#[test]
fn descendant_subtree_is_isolated_across_replaceable_generations() -> Result<(), Unheard> {
    // Catches singleton children beneath a replaceable parent colliding with `KeyTaken` across restarts.
    let (mut harness, supervisor, consumer) = setup_bench()?;

    let SpawnOutcome::Spawned { .. } = ask_sync(&mut harness, supervisor, &SpawnBaker { tag: 7 })? else {
        panic!("gen 0 spawns with singleton Cache child");
    };
    assert_eq!(ask_sync(&mut harness, consumer, &ProbeCache)?, CacheValue { value: 7 });

    let baker0 =
        harness.host().engine().table().found_binding(path::<Baker>(()).names(), Baker::KEY).expect("gen 0 bound");
    harness.tell(ActorRef::<Baker>::found(baker0), &CloseNow)?;
    harness.settle();

    let SpawnOutcome::Spawned { .. } = ask_sync(&mut harness, supervisor, &SpawnBaker { tag: 9 })? else {
        panic!("gen 1 spawns its own singleton Cache child with zero KeyTaken collision");
    };
    assert_eq!(ask_sync(&mut harness, consumer, &ProbeCache)?, CacheValue { value: 109 });

    Ok(())
}

#[test]
fn table_bind_unbind_is_owner_checked_one_hop_and_clears_when_owner_ends() {
    // Catches non-owner Unbind removing another owner's binding, binding to a dead target, or leaking bindings on owner
    // close.
    let mut table = ActorTable::new(NonZeroUsize::MIN);
    let context = Context { root: MailId { sender: ActorId::new(0), count: 0 }, depth: 0 };

    let sup_decl = Declared::of::<Supervisor>();
    let baker_decl = Declared::of::<Baker>();
    let sup_seg = PathSegment::new(Supervisor::NAME, &());
    let sup_path = ActorPath::from_root(&sup_seg);
    let sup_id = path_id(&sup_path);
    let sup_seated = Seated { id: sup_id, seat: SeatNumber::new(1) };

    let other_seg = PathSegment::new(Consumer::NAME, &());
    let other_path = ActorPath::from_root(&other_seg);
    let other_id = path_id(&other_path);
    let other_seated = Seated { id: other_id, seat: SeatNumber::new(2) };

    let gen0_key = KeyName::new("0");
    let baker_concrete_seg = PathSegment::instanced(Baker::NAME, gen0_key.clone());
    let baker_logical_seg = PathSegment::new(Baker::NAME, &());
    let baker_id = child_id(sup_id, &baker_concrete_seg);
    let baker_logical_path = sup_path.child(&baker_logical_seg).expect("logical path fits");
    let baker_seated = Seated { id: baker_id, seat: SeatNumber::new(3) };

    let dead_id = ActorId::new(0xdead_beef);
    let setup = [
        Effect::new(sup_seated, What::Root { from: Code::Linked(sup_decl) }),
        Effect::new(other_seated, What::Root { from: Code::Linked(Declared::of::<Consumer>()) }),
        Effect::new(
            sup_seated,
            What::SpawnInstanced { from: Code::Linked(baker_decl), key: gen0_key, seat: baker_seated.seat },
        ),
        // Binding to a non-live target must be ignored (strictly 1-hop to live actors).
        Effect::new(sup_seated, What::Bind { slot: Box::new(baker_logical_seg.clone()), target: dead_id }),
    ];
    table.fold(&setup, &context);
    assert_eq!(Table::resolve_binding(&table, &baker_logical_path), None);

    // Valid bind succeeds.
    table.fold(
        &[Effect::new(sup_seated, What::Bind { slot: Box::new(baker_logical_seg.clone()), target: baker_id })],
        &context,
    );
    assert_eq!(Table::resolve_binding(&table, &baker_logical_path), Some(baker_seated));

    // Non-owner unbind is ignored.
    table.fold(&[Effect::new(other_seated, What::Unbind { slot: Box::new(baker_logical_seg.clone()) })], &context);
    assert_eq!(Table::resolve_binding(&table, &baker_logical_path), Some(baker_seated));

    // Owner unbind removes the binding.
    table.fold(&[Effect::new(sup_seated, What::Unbind { slot: Box::new(baker_logical_seg.clone()) })], &context);
    assert_eq!(Table::resolve_binding(&table, &baker_logical_path), None);

    // Re-bind, then close the owner: binding auto-clears even though target is still live.
    table
        .fold(&[Effect::new(sup_seated, What::Bind { slot: Box::new(baker_logical_seg), target: baker_id })], &context);
    assert_eq!(Table::resolve_binding(&table, &baker_logical_path), Some(baker_seated));
    table.fold(&[Effect::new(sup_seated, What::Close)], &context);
    assert_eq!(Table::resolve_binding(&table, &baker_logical_path), None);
}

#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.test.rep.guest_svc")]
struct GuestSvc;

#[protocol(Ping)]
struct GuestSvcProto;

#[actor(parent = GuestSup, replaceable)]
impl GuestSvc {
    fn begin(_: Empty) -> Result<Self, Fault> {
        Ok(Self)
    }

    #[request]
    fn ping(&mut self, _: Ping, turn: &mut Turn<'_, Self>) -> Result<Pong, Fault> {
        Ok(Pong { generation: turn.generation().unwrap_or(99), tag: 42 })
    }

    #[tell]
    fn close_now(&mut self, _: CloseNow, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        turn.close();

        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.test.rep.guest_dep")]
struct GuestDep;

#[actor(parent = GuestSup, key = u64, depends(GuestSvc))]
impl GuestDep {
    fn begin(_: Empty) -> Result<Self, Fault> {
        Ok(Self)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.test.rep.spawn_dep")]
struct SpawnDep {
    id: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.test.rep.spawn_guest_svc")]
struct SpawnGuestSvc;

#[derive(Bound)]
#[kind(name = "aether.test.rep.guest_sup_cfg")]
struct GuestSupConfig {
    blob: Bytes,
}

#[derive(Bound)]
#[kind(name = "aether.test.rep.guest_sup")]
struct GuestSup {
    blob: Bytes,
}

#[actor(parent = Top, spawns(GuestSvc, GuestDep))]
impl GuestSup {
    fn begin(config: GuestSupConfig) -> Result<Self, Fault> {
        Ok(Self { blob: config.blob })
    }

    #[request]
    fn spawn_svc(&mut self, _: SpawnGuestSvc, turn: &mut Turn<'_, Self>) -> Result<SpawnOutcome, Fault> {
        let outcome = match turn.spawn_from::<GuestSvc>(Origin::Blob(&self.blob), &(), &Empty) {
            Ok(actor_ref) => SpawnOutcome::Spawned { id_bits: actor_ref.seated().id.bits() },
            Err(Refused::KeyTaken) => SpawnOutcome::KeyTaken,
            Err(_) => SpawnOutcome::Other,
        };

        Ok(outcome)
    }

    #[request]
    fn spawn_dep(&mut self, msg: SpawnDep, turn: &mut Turn<'_, Self>) -> Result<SpawnOutcome, Fault> {
        let outcome = match turn.spawn::<GuestDep>(&msg.id, Empty) {
            Ok(actor_ref) => SpawnOutcome::Spawned { id_bits: actor_ref.seated().id.bits() },
            Err(Refused::Missing(_)) => SpawnOutcome::Missing,
            Err(_) => SpawnOutcome::Other,
        };

        Ok(outcome)
    }
}

/// Minimal in-process `Guests` host exposing `GuestSvc` as a replaceable guest so `Declared::moves()` is true and
/// `What::Relied` / `Table::holders` track concrete bound generations.
struct ReplaceableGuests {
    declared: DeclaredRef,
    links: Links,
    loaded: RwLock<BTreeMap<BlobId, Arc<BlobType>>>,
}

impl ReplaceableGuests {
    fn new() -> Self {
        let links = Links::default().with::<GuestSvc>();

        Self { declared: guest_declared::<GuestSvc>(), links, loaded: RwLock::new(BTreeMap::new()) }
    }
}

fn guest_declared<A: Actor>() -> DeclaredRef {
    let declared = Declared::of::<A>();
    let made = section::Made {
        name: declared.name().clone(),
        id: declared.id(),
        key: declared.key(),
        config: declared.config(),
        keyed: match declared.keyed() {
            aethereal_data::Keyed::Singleton => section::Key::Singleton,
            aethereal_data::Keyed::Instanced => section::Key::Instanced,
        },
        replaceable: declared.is_replaceable(),
        spawner: match declared.spawner() {
            aethereal_actor::Spawner::Nobody => section::Spawned::Nobody,
            aethereal_actor::Spawner::Anyone => section::Spawned::Anyone,
            aethereal_actor::Spawner::Own => section::Spawned::Own,
            aethereal_actor::Spawner::Type(id) => section::Spawned::Type { id },
        },
        depends: Vec::new(),
        spawns: declared.spawns().to_vec(),
        spawns_protocols: Vec::new(),
        handlers: declared
            .handlers()
            .iter()
            .map(|handler| match handler {
                aethereal_actor::Handler::Kind { kind, name, answer } => section::Handled::Kind {
                    kind: *kind,
                    name: name.clone(),
                    answers: match answer.id() {
                        None => section::Answers::Nothing,
                        Some(id) => section::Answers::Kind { id },
                    },
                },
                aethereal_actor::Handler::Ended => section::Handled::Ended,
                aethereal_actor::Handler::Others => section::Handled::Others,
                aethereal_actor::Handler::Answer { kind, name, context } => {
                    section::Handled::Answer { kind: *kind, name: name.clone(), context: *context }
                }
                aethereal_actor::Handler::Stage { kind, name } => {
                    section::Handled::Stage { kind: *kind, name: name.clone() }
                }
            })
            .collect(),
        turns: section::Turns::InSteps,
        state: declared.state().nodes().into_owned(),
        config_schema: declared.config_schema().nodes().into_owned(),
    };
    let bytes = to_bytes(&vec![made]).expect("section encodes");
    let read = section::read(&bytes, &mut Budget::new(1 << 16)).expect("section reads");

    read[0].to_declared()
}

impl Guests for ReplaceableGuests {
    fn load(&self, code: BlobId, _bytes: &[u8]) -> Result<(), Unfit> {
        let made = Arc::new(BlobType { blob: code, declared: self.declared.clone() });
        self.loaded.write().expect("lock").insert(code, made);

        Ok(())
    }

    fn unload(&self, code: BlobId) {
        self.loaded.write().expect("lock").remove(&code);
    }

    fn made(&self, code: BlobId, declared: &'static Declared) -> Option<Arc<BlobType>> {
        let loaded = self.loaded.read().ok()?;
        let made = loaded.get(&code)?;

        (*made.declared == *declared).then(|| made.clone())
    }

    fn named(&self, code: BlobId, kind: &KindName) -> Option<Arc<BlobType>> {
        let loaded = self.loaded.read().ok()?;
        let made = loaded.get(&code)?;

        (made.declared.name() == kind).then(|| made.clone())
    }

    fn kinds(&self, code: BlobId) -> Vec<KindName> {
        let Ok(loaded) = self.loaded.read() else {
            return Vec::new();
        };
        let Some(made) = loaded.get(&code) else {
            return Vec::new();
        };

        vec![made.declared.name().clone()]
    }

    fn types(&self, code: BlobId) -> Option<Arc<[DeclaredRef]>> {
        let loaded = self.loaded.read().ok()?;
        let made = loaded.get(&code)?;

        Some(vec![made.declared.clone()].into())
    }

    fn begin(
        &self,
        _code: &Bytes,
        _made: &Arc<BlobType>,
        config: &[u8],
        birth: Birth<'_>,
    ) -> Result<Box<dyn Runs>, Refused> {
        let link = self.links.get(self.declared.name()).ok_or(Refused::NotMade)?;

        (link.begin)(config, birth)
    }
}

/// Collects every `(holder, target)` reliance currently held in `engine`'s table.
fn held_targets(engine: &Engine) -> Vec<(ActorId, ActorId)> {
    let mut out = Vec::new();
    Table::holders(engine.table(), &mut |holder, held| {
        for &(target, _) in held {
            out.push((holder, target));
        }
    });

    out
}

#[test]
fn depends_on_replaceable_guest_relies_on_bound_concrete_generation_and_updates_on_restart() -> Result<(), Unheard> {
    // Catches `Seat::reaching` or `rely_depends` missing replaceable bindings or recording reliances on the logical
    // slot id instead of the bound concrete generation's ActorId.
    let guests = Arc::new(ReplaceableGuests::new());
    let mut engine = Engine::new(NonZeroUsize::MIN, 1 << 20, 0, 1 << 24, 0).with_guests(guests).ready();
    let blob = engine.put_code(b"replaceable-guest".to_vec()).expect("put guest code");
    engine.add_root::<GuestSup>(&(), GuestSupConfig { blob })?;
    let mut harness = Harness::<Bench>::bare(engine)?;
    let sup = harness.root::<GuestSup>();

    // Missing replaceable dependency refuses spawn.
    assert_eq!(ask_sync(&mut harness, sup, &SpawnDep { id: 1 })?, SpawnOutcome::Missing);

    // Spawn gen 0 -> dependent 1 succeeds and relies on gen 0's concrete ActorId.
    let SpawnOutcome::Spawned { id_bits: gen0_bits } = ask_sync(&mut harness, sup, &SpawnGuestSvc)? else {
        panic!("guest svc gen 0 spawns");
    };
    let SpawnOutcome::Spawned { id_bits: dep1_bits } = ask_sync(&mut harness, sup, &SpawnDep { id: 1 })? else {
        panic!("dep 1 spawns when gen 0 is bound");
    };
    let holders0 = held_targets(Steps::engine(harness.host()));
    assert!(
        holders0.contains(&(ActorId::new(dep1_bits), ActorId::new(gen0_bits))),
        "dep 1 must record What::Relied on gen 0's concrete ActorId: {holders0:?}"
    );

    // Stop gen 0 -> dependent 2 refuses with Missing.
    let svc0 = harness
        .host()
        .engine()
        .table()
        .found_binding(path::<GuestSvc>(()).names(), GuestSvc::KEY)
        .expect("gen 0 bound");
    harness.tell(ActorRef::<GuestSvc>::found(svc0), &CloseNow)?;
    harness.settle();
    assert_eq!(ask_sync(&mut harness, sup, &SpawnDep { id: 2 })?, SpawnOutcome::Missing);

    // Respawn gen 1 -> dependent 2 succeeds and relies on gen 1's concrete ActorId.
    let SpawnOutcome::Spawned { id_bits: gen1_bits } = ask_sync(&mut harness, sup, &SpawnGuestSvc)? else {
        panic!("guest svc gen 1 spawns");
    };
    assert_ne!(gen0_bits, gen1_bits);
    let SpawnOutcome::Spawned { id_bits: dep2_bits } = ask_sync(&mut harness, sup, &SpawnDep { id: 2 })? else {
        panic!("dep 2 spawns when gen 1 is bound");
    };
    let holders1 = held_targets(Steps::engine(harness.host()));
    assert!(
        holders1.contains(&(ActorId::new(dep2_bits), ActorId::new(gen1_bits))),
        "dep 2 must record What::Relied on gen 1's concrete ActorId: {holders1:?}"
    );

    let _ = core::any::type_name::<ProtocolRef<GuestSvcProto>>();

    Ok(())
}
