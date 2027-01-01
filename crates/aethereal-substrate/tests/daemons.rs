//! Integration tests for the ADR-0075 actor and substrate seams:
//! - parent-only `terminate_child` (debts, blobs, watchers, subtree teardown, and non-parent rejection),
//! - dynamic `spawn_named_raw` key/config validation and `Beginning::key()`,
//! - read-only `Turn` views (`holders_of`, `guests_of`, `head`, `blob_hash`), and
//! - `Declared::depends()` singleton guest reliance completeness under ADR-0054 publish checks.

use aethereal_actor::{
    ActorRef, Answered, Anywhere, Beginning, Birth, BlobId, BlobType, Bytes, Declared, DeclaredRef, Dependent, Ended,
    Ending, ErasedActorRef, Fault, Given, Guests, Handle, Held, How, Later, Links, NoContext, ProtocolRef, Publisher,
    Refused, Runs, Terminated, Top, Turn, Unanswered, Unfit, actor, path, protocol, section,
};
use aethereal_data::{
    ActorId, ActorPath, Bound, Budget, Digest, KeyName, Kind, KindName, Plain, Schema, SchemaNodes, Str, text, to_bytes,
};
use aethereal_substrate::Engine;
use aethereal_substrate::harness::{Bench, Harness, Steps, Unheard};
use std::collections::HashMap;
use std::num::NonZeroUsize;
use std::sync::{Arc, RwLock};

#[derive(Plain)]
#[kind(name = "aether.test.daemons.hold_ask")]
struct HoldAsk;

#[derive(Plain)]
#[kind(name = "aether.test.daemons.hold_reply")]
struct HoldReply;

#[derive(Bound)]
#[kind(name = "aether.test.daemons.park_blob")]
struct ParkBlob {
    blob: Bytes,
}

#[derive(Plain)]
#[kind(name = "aether.test.daemons.spawn_wedged")]
struct SpawnWedged;

#[derive(Plain)]
#[kind(name = "aether.test.daemons.spawn_chain")]
struct SpawnChain;

#[derive(Bound)]
#[kind(name = "aether.test.daemons.kill")]
struct Kill {
    target: ErasedActorRef,
}

#[derive(Debug, PartialEq, Eq, Plain)]
#[kind(name = "aether.test.daemons.killed")]
struct Killed {
    accepted: bool,
}

#[derive(Bound)]
#[kind(name = "aether.test.daemons.watch_actor")]
struct WatchActor {
    target: ErasedActorRef,
}

#[derive(Plain)]
#[kind(name = "aether.test.daemons.end_ran")]
struct EndRan;

#[derive(Plain)]
#[kind(name = "aether.test.daemons.probe_state")]
struct ProbeState;

#[derive(Bound)]
#[kind(name = "aether.test.daemons.state_report")]
struct StateReport {
    end_ran: bool,
    ended_terminated: u32,
    ended_actors: Vec<ErasedActorRef>,
    ask_ended: bool,
}

#[derive(Bound)]
#[kind(name = "aether.test.daemons.ask_wedged")]
struct AskWedged {
    target: ActorRef<WedgedChild>,
}

#[derive(Bound)]
#[kind(name = "aether.test.daemons.child_ref")]
struct ChildRef {
    child: ActorRef<WedgedChild>,
}

#[derive(Bound)]
#[kind(name = "aether.test.daemons.chain_refs")]
struct ChainRefs {
    child: ActorRef<ChainParent>,
    grandchild: ActorRef<WedgedChild>,
}

#[derive(Bound)]
#[kind(name = "aether.test.daemons.wedged_child")]
struct WedgedChild {
    watcher: ActorRef<Observer>,
    blob: Option<Bytes>,
    held: Vec<Held<HoldReply>>,
}

#[derive(Bound)]
#[kind(name = "aether.test.daemons.wedged_config")]
struct WedgedConfig {
    watcher: ActorRef<Observer>,
}

#[actor(parent = Anywhere)]
impl WedgedChild {
    fn begin(config: WedgedConfig) -> Result<Self, Fault> {
        Ok(Self { watcher: config.watcher, blob: None, held: Vec::new() })
    }

    #[tell]
    fn park_blob(&mut self, msg: ParkBlob) -> Result<(), Fault> {
        self.blob = Some(msg.blob);

        Ok(())
    }

    #[request]
    fn hold_ask(&mut self, _: HoldAsk, turn: &mut Turn<'_, Self>) -> Result<Later<HoldReply>, Fault> {
        let (held, later) = turn.hold();
        self.held.push(held);

        Ok(later)
    }

    fn end(self, turn: &mut Ending<'_, Self>) -> Result<(), Fault> {
        turn.to(self.watcher).send(&EndRan)?;

        Ok(())
    }
}

#[derive(Bound)]
#[kind(name = "aether.test.daemons.chain_parent")]
struct ChainParent {
    grandchild: ActorRef<WedgedChild>,
}

#[derive(Plain)]
#[kind(name = "aether.test.daemons.get_grandchild")]
struct GetGrandchild;

#[actor(parent = Supervisor, spawns(WedgedChild))]
impl ChainParent {
    fn begin(config: WedgedConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        let grandchild = turn.spawn::<WedgedChild>(&(), config).map_err(|_| Fault::bare::<EndRan>())?;

        Ok(Self { grandchild })
    }

    #[request]
    fn get_grandchild(&mut self, _: GetGrandchild) -> Result<ChildRef, Fault> {
        Ok(ChildRef { child: self.grandchild })
    }
}

#[derive(Bound)]
#[kind(name = "aether.test.daemons.observer")]
struct Observer {
    end_ran: bool,
    ended_terminated: u32,
    ended_actors: Vec<ErasedActorRef>,
    ask_ended: bool,
}

#[actor(parent = Top)]
impl Observer {
    fn begin(_: Observer) -> Result<Self, Fault> {
        Ok(Self { end_ran: false, ended_terminated: 0, ended_actors: Vec::new(), ask_ended: false })
    }

    #[tell]
    fn watch_actor(&mut self, msg: WatchActor, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        turn.watch(msg.target);

        Ok(())
    }

    #[tell]
    fn end_ran(&mut self, _: EndRan) -> Result<(), Fault> {
        self.end_ran = true;

        Ok(())
    }

    #[tell]
    fn ask_wedged(&mut self, msg: AskWedged, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        turn.to(msg.target).ask_bare(&HoldAsk)?;

        Ok(())
    }

    #[request]
    fn try_kill(&mut self, msg: Kill, turn: &mut Turn<'_, Self>) -> Result<Killed, Fault> {
        Ok(Killed { accepted: turn.terminate_child(msg.target) })
    }

    #[answer]
    fn hold_answered(&mut self, (reply, _): (Answered<HoldReply>, NoContext)) -> Result<(), Fault> {
        if matches!(reply, Answered::No(Unanswered::Ended)) {
            self.ask_ended = true;
        }

        Ok(())
    }

    #[ended]
    fn watched_ended(&mut self, ended: Ended) -> Result<(), Fault> {
        self.ended_actors.push(ended.actor());
        if let How::Failed(fault) = ended.how()
            && matches!(fault.read::<Terminated>(&mut Budget::new(1024)), Ok(Some(Terminated)))
        {
            self.ended_terminated += 1;
        }

        Ok(())
    }

    #[request]
    fn probe(&mut self, _: ProbeState) -> Result<StateReport, Fault> {
        Ok(StateReport {
            end_ran: self.end_ran,
            ended_terminated: self.ended_terminated,
            ended_actors: self.ended_actors.clone(),
            ask_ended: self.ask_ended,
        })
    }
}

#[derive(Bound)]
#[kind(name = "aether.test.daemons.supervisor")]
struct Supervisor {
    observer: ActorRef<Observer>,
}

#[actor(parent = Top, spawns(WedgedChild, ChainParent))]
impl Supervisor {
    fn begin(config: Supervisor) -> Result<Self, Fault> {
        Ok(config)
    }

    #[request]
    fn spawn_wedged(&mut self, _: SpawnWedged, turn: &mut Turn<'_, Self>) -> Result<ChildRef, Fault> {
        let child = turn
            .spawn::<WedgedChild>(&(), WedgedConfig { watcher: self.observer })
            .map_err(|_| Fault::bare::<EndRan>())?;

        Ok(ChildRef { child })
    }

    #[request]
    fn spawn_chain(&mut self, _: SpawnChain, turn: &mut Turn<'_, Self>) -> Result<Later<ChainRefs>, Fault> {
        let child = turn
            .spawn::<ChainParent>(&(), WedgedConfig { watcher: self.observer })
            .map_err(|_| Fault::bare::<EndRan>())?;
        let (held, later) = turn.hold();
        turn.to(child).ask(&GetGrandchild, &PendingChain { held, child })?;

        Ok(later)
    }

    #[answer]
    fn chain_grandchild(
        &mut self,
        (answer, ctx): (Answered<ChildRef>, PendingChain),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        if let Answered::Yes(reply) = answer {
            turn.answer(ctx.held, &ChainRefs { child: ctx.child, grandchild: reply.child })?;
        }

        Ok(())
    }

    #[request]
    fn kill(&mut self, msg: Kill, turn: &mut Turn<'_, Self>) -> Result<Killed, Fault> {
        Ok(Killed { accepted: turn.terminate_child(msg.target) })
    }
}

#[derive(Bound)]
#[kind(name = "aether.test.daemons.pending_chain")]
struct PendingChain {
    held: Held<ChainRefs>,
    child: ActorRef<ChainParent>,
}

#[test]
fn parent_terminates_wedged_child_reclaiming_debts_blobs_and_notifying_watchers() -> Result<(), Unheard> {
    // Catches `terminate_child` running the wedged child's `end()` handler, leaking held blobs or debts instead of
    // answering `Unanswered::Ended`, or failing to notify watchers with `Terminated` (ADR-0075).
    // Tight 6 KiB blob budget fits one 4 KiB blob, not two.
    let mut engine = Engine::new(NonZeroUsize::MIN, 1 << 20, 0, 6144, 0).ready();
    let observer_id = engine.add_root::<Observer>(
        &(),
        Observer { end_ran: false, ended_terminated: 0, ended_actors: Vec::new(), ask_ended: false },
    )?;
    let observer_ref = ActorRef::<Observer>::found(aethereal_actor::Seated {
        id: observer_id,
        seat: engine.table().seat(observer_id).expect("observer seated"),
    });
    engine.add_root::<Supervisor>(&(), Supervisor { observer: observer_ref })?;

    let mut harness = Harness::<Bench>::bare(engine)?;
    let supervisor = harness.root::<Supervisor>();
    let observer = harness.root::<Observer>();

    let child_ask = harness.ask(supervisor, &SpawnWedged)?;
    harness.settle();
    let Answered::Yes(ChildRef { child }) = harness.answer(child_ask)? else {
        panic!("supervisor spawns wedged child");
    };

    harness.tell(observer, &WatchActor { target: child.into() })?;
    let blob = harness.put(vec![0xab; 4096])?;
    harness.tell(child, &ParkBlob { blob })?;
    harness.tell(observer, &AskWedged { target: child })?;
    harness.settle();
    assert!(Steps::engine(harness.host()).table().is_live(child.id()));
    assert!(harness.put(vec![0x00; 4096]).is_err(), "blob is pinned by child, leaving no room for a second");

    let kill_ask = harness.ask(supervisor, &Kill { target: child.into() })?;
    harness.settle();
    let Answered::Yes(Killed { accepted }) = harness.answer(kill_ask)? else {
        panic!("supervisor answers kill");
    };
    assert!(accepted, "direct parent termination is accepted");
    assert!(!Steps::engine(harness.host()).table().is_live(child.id()), "child removed from table");
    assert!(harness.put(vec![0x00; 4096]).is_ok(), "blob pinned only by terminated child is reclaimed");

    let probe = harness.ask(observer, &ProbeState)?;
    harness.settle();
    let Answered::Yes(report) = harness.answer(probe)? else {
        panic!("observer answers probe");
    };
    assert!(!report.end_ran, "forced termination must not run the wedged child's end() handler");
    assert_eq!(report.ended_terminated, 1, "watcher receives Ended with Terminated fault");
    assert_eq!(report.ended_actors, vec![ErasedActorRef::from(child)]);
    assert!(report.ask_ended, "held debt on terminated child is answered Unanswered::Ended");

    Ok(())
}

#[test]
fn terminate_child_rejects_non_parent_grandparent_and_root_targets() -> Result<(), Unheard> {
    // Catches an unrelated actor, grandparent, or root-target caller terminating an actor it does not directly parent
    // (ADR-0075).
    let mut engine = Engine::new(NonZeroUsize::MIN, 1 << 20, 0, 1 << 24, 0).ready();
    let observer_id = engine.add_root::<Observer>(
        &(),
        Observer { end_ran: false, ended_terminated: 0, ended_actors: Vec::new(), ask_ended: false },
    )?;
    let observer_ref = ActorRef::<Observer>::found(aethereal_actor::Seated {
        id: observer_id,
        seat: engine.table().seat(observer_id).expect("observer seated"),
    });
    engine.add_root::<Supervisor>(&(), Supervisor { observer: observer_ref })?;

    let mut harness = Harness::<Bench>::bare(engine)?;
    let supervisor = harness.root::<Supervisor>();
    let observer = harness.root::<Observer>();

    let chain_ask = harness.ask(supervisor, &SpawnChain)?;
    harness.settle();
    let Answered::Yes(ChainRefs { child, grandchild }) = harness.answer(chain_ask)? else {
        panic!("supervisor spawns chain");
    };

    // Unrelated root trying to terminate supervisor's child -> rejected.
    let bad1 = harness.ask(observer, &Kill { target: child.into() })?;
    // Unrelated actor trying to terminate a root -> rejected.
    let bad2 = harness.ask(observer, &Kill { target: supervisor.into() })?;
    // Grandparent trying to terminate grandchild directly -> rejected.
    let bad3 = harness.ask(supervisor, &Kill { target: grandchild.into() })?;
    harness.settle();

    assert_eq!(harness.answer(bad1)?, Answered::Yes(Killed { accepted: false }));
    assert_eq!(harness.answer(bad2)?, Answered::Yes(Killed { accepted: false }));
    assert_eq!(harness.answer(bad3)?, Answered::Yes(Killed { accepted: false }));

    let table = Steps::engine(harness.host()).table();
    assert!(table.is_live(supervisor.id()));
    assert!(table.is_live(child.id()));
    assert!(table.is_live(grandchild.id()));

    Ok(())
}

#[test]
fn terminate_child_recursively_ends_live_subtree() -> Result<(), Unheard> {
    // Catches `terminate_child` leaving live grandchildren orphaned or failing to answer their debts and notify their
    // watchers when a parent terminates their subtree root (ADR-0075).
    let mut engine = Engine::new(NonZeroUsize::MIN, 1 << 20, 0, 1 << 24, 0).ready();
    let observer_id = engine.add_root::<Observer>(
        &(),
        Observer { end_ran: false, ended_terminated: 0, ended_actors: Vec::new(), ask_ended: false },
    )?;
    let observer_ref = ActorRef::<Observer>::found(aethereal_actor::Seated {
        id: observer_id,
        seat: engine.table().seat(observer_id).expect("observer seated"),
    });
    engine.add_root::<Supervisor>(&(), Supervisor { observer: observer_ref })?;

    let mut harness = Harness::<Bench>::bare(engine)?;
    let supervisor = harness.root::<Supervisor>();
    let observer = harness.root::<Observer>();

    let chain_ask = harness.ask(supervisor, &SpawnChain)?;
    harness.settle();
    let Answered::Yes(ChainRefs { child, grandchild }) = harness.answer(chain_ask)? else {
        panic!("supervisor spawns chain");
    };

    harness.tell(observer, &WatchActor { target: child.into() })?;
    harness.tell(observer, &WatchActor { target: grandchild.into() })?;
    harness.tell(observer, &AskWedged { target: grandchild })?;
    harness.settle();

    let kill_ask = harness.ask(supervisor, &Kill { target: child.into() })?;
    harness.settle();
    assert_eq!(harness.answer(kill_ask)?, Answered::Yes(Killed { accepted: true }));

    let table = Steps::engine(harness.host()).table();
    assert!(!table.is_live(child.id()), "child terminated");
    assert!(!table.is_live(grandchild.id()), "grandchild recursively terminated");

    let probe = harness.ask(observer, &ProbeState)?;
    harness.settle();
    let Answered::Yes(report) = harness.answer(probe)? else {
        panic!("observer answers probe");
    };
    assert!(!report.end_ran, "grandchild's end() handler must not run");
    assert_eq!(report.ended_terminated, 2, "both child and grandchild deliver Terminated endings");
    assert!(report.ask_ended, "held debt on terminated grandchild answered Unanswered::Ended");

    Ok(())
}

#[derive(Plain)]
#[kind(name = "aether.test.daemons.svc_ping")]
struct SvcPing;

#[derive(Debug, PartialEq, Eq, Plain)]
#[kind(name = "aether.test.daemons.svc_pong")]
struct SvcPong {
    value: u64,
}

#[derive(Plain)]
#[kind(name = "aether.test.daemons.svc_legacy")]
struct SvcLegacy;

#[derive(Plain)]
#[kind(name = "aether.test.daemons.svc_stop")]
struct SvcStop;

#[derive(Plain)]
#[kind(name = "aether.test.daemons.svc_cfg")]
struct SvcConfig {
    seed: u64,
    label: Str,
}

#[protocol(SvcStop, SvcPing(answers = SvcPong))]
struct SvcProto;

#[derive(Plain)]
#[kind(name = "aether.test.daemons.svc")]
struct ServiceV1 {
    seed: u64,
}

#[actor(parent = HostRoot)]
impl ServiceV1 {
    fn begin(cfg: SvcConfig) -> Result<Self, Fault> {
        Ok(Self { seed: cfg.seed })
    }

    #[tell]
    fn stop(&mut self, _: SvcStop, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        turn.close();

        Ok(())
    }

    #[request]
    fn ping(&mut self, _: SvcPing) -> Result<SvcPong, Fault> {
        Ok(SvcPong { value: self.seed })
    }

    #[tell]
    fn legacy(&mut self, _: SvcLegacy) -> Result<(), Fault> {
        Ok(())
    }
}

#[derive(Plain)]
#[kind(name = "aether.test.daemons.svc")]
struct ServiceV2 {
    seed: u64,
}

#[actor(parent = HostRoot)]
impl ServiceV2 {
    fn begin(cfg: SvcConfig) -> Result<Self, Fault> {
        Ok(Self { seed: cfg.seed })
    }

    #[tell]
    fn stop(&mut self, _: SvcStop, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        turn.close();

        Ok(())
    }

    #[request]
    fn ping(&mut self, _: SvcPing) -> Result<SvcPong, Fault> {
        Ok(SvcPong { value: self.seed + 1 })
    }
}

#[derive(Plain)]
#[kind(name = "aether.test.daemons.worker_cfg")]
struct WorkerConfig {
    multiplier: u64,
}

#[derive(Plain)]
#[kind(name = "aether.test.daemons.worker")]
struct KeyedWorker {
    key_value: u64,
    multiplier: u64,
}

#[actor(parent = HostRoot, key = u64)]
impl KeyedWorker {
    fn begin(cfg: WorkerConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        let key_value = turn.key().unwrap_or(0);

        Ok(Self { key_value, multiplier: cfg.multiplier })
    }

    #[tell]
    fn stop(&mut self, _: SvcStop, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        turn.close();

        Ok(())
    }

    #[request]
    fn ping(&mut self, _: SvcPing) -> Result<SvcPong, Fault> {
        Ok(SvcPong { value: self.key_value * self.multiplier })
    }
}

#[derive(Plain)]
#[kind(name = "aether.test.daemons.path_caller")]
struct PathCaller;

#[actor(parent = HostRoot, depends(ServiceV1))]
impl PathCaller {
    fn begin(caller: Self) -> Result<Self, Fault> {
        Ok(caller)
    }

    #[tell]
    fn stop(&mut self, _: SvcStop, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        turn.close();

        Ok(())
    }

    #[tell]
    fn poke(&mut self, _: SvcLegacy, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        turn.to(path::<ServiceV1>(())).send(&SvcLegacy)?;

        Ok(())
    }
}

#[derive(Bound)]
#[kind(name = "aether.test.daemons.publish_blob")]
struct PublishBlob {
    code: Bytes,
}

#[derive(Debug, PartialEq, Eq, Plain)]
#[kind(name = "aether.test.daemons.publish_reply")]
struct PublishReply {
    ok: bool,
    dependents: Vec<ActorPath>,
}

#[derive(Bound)]
#[kind(name = "aether.test.daemons.raw_spawn")]
struct RawSpawn {
    kind: KindName,
    key: Option<KeyName>,
    config_bytes: Bytes,
}

#[derive(Debug, PartialEq, Eq, Bound)]
#[kind(name = "aether.test.daemons.raw_spawn_reply")]
struct RawSpawnReply {
    actor: Option<ErasedActorRef>,
    refused: Option<Str>,
}

#[derive(Plain)]
#[kind(name = "aether.test.daemons.ping_spawned")]
struct PingSpawned {
    index: u32,
}

#[derive(Plain)]
#[kind(name = "aether.test.daemons.spawn_caller")]
struct SpawnCaller;

#[derive(Bound)]
#[kind(name = "aether.test.daemons.caller_ref")]
struct CallerRef {
    caller: ActorRef<PathCaller>,
}

#[derive(Plain)]
#[kind(name = "aether.test.daemons.inspect_views")]
struct InspectViews {
    kind: KindName,
    target: ActorId,
}

#[derive(Plain)]
#[kind(name = "aether.test.daemons.views_report")]
struct ViewsReport {
    head_hash: Option<Digest>,
    head_config_matches: bool,
    guest_count: u32,
    guest_blob_hash: Option<Digest>,
    holders: Vec<ActorPath>,
}

#[derive(Bound)]
#[kind(name = "aether.test.daemons.host_cfg")]
struct HostRootConfig {
    publisher: Given<Publisher>,
}

#[derive(Bound)]
#[kind(name = "aether.test.daemons.host_root")]
struct HostRoot {
    publisher: Handle<Publisher>,
    spawned: Vec<ProtocolRef<SvcProto>>,
    ping_debts: Vec<Held<SvcPong>>,
}

#[actor(parent = Top, spawns(SvcProto, PathCaller))]
impl HostRoot {
    fn begin(cfg: HostRootConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        let publisher = turn.take(cfg.publisher)?;

        Ok(Self { publisher, spawned: Vec::new(), ping_debts: Vec::new() })
    }

    #[request]
    fn publish(&mut self, msg: PublishBlob, turn: &mut Turn<'_, Self>) -> Result<PublishReply, Fault> {
        let _ = turn.load_code(&msg.code);
        match turn.publish(&self.publisher, &[msg.code]) {
            Ok(_) => Ok(PublishReply { ok: true, dependents: Vec::new() }),
            Err(Refused::Dependents(dependents)) => Ok(PublishReply {
                ok: false,
                dependents: dependents.into_iter().map(|Dependent { holder, .. }| holder).collect(),
            }),
            Err(_) => Ok(PublishReply { ok: false, dependents: Vec::new() }),
        }
    }

    #[request]
    fn raw_spawn(&mut self, msg: RawSpawn, turn: &mut Turn<'_, Self>) -> Result<RawSpawnReply, Fault> {
        let bytes = turn.read(&msg.config_bytes).to_vec();
        match turn.spawn_named_raw::<SvcProto>(&msg.kind, msg.key.as_ref(), &bytes) {
            Ok(actor) => {
                let erased = ErasedActorRef::from(actor);
                self.spawned.push(actor);

                Ok(RawSpawnReply { actor: Some(erased), refused: None })
            }
            Err(Refused::Config) => Ok(RawSpawnReply { actor: None, refused: Some(text!("config")) }),
            Err(Refused::Unplaced) => Ok(RawSpawnReply { actor: None, refused: Some(text!("unplaced")) }),
            Err(other) => Ok(RawSpawnReply { actor: None, refused: Some(text!("{other}")) }),
        }
    }

    #[request]
    fn ping_spawned(&mut self, msg: PingSpawned, turn: &mut Turn<'_, Self>) -> Result<Later<SvcPong>, Fault> {
        let target = self.spawned[msg.index as usize];
        turn.to(target).ask_bare(&SvcPing)?;

        let (debt, later) = turn.hold();
        self.ping_debts.push(debt);

        Ok(later)
    }

    #[answer]
    fn ping_answered(
        &mut self,
        (reply, _): (Answered<SvcPong>, NoContext),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        if let Some(debt) = self.ping_debts.pop() {
            match reply {
                Answered::Yes(pong) => turn.answer(debt, &pong)?,
                Answered::No(_) => drop(debt),
            }
        }

        Ok(())
    }

    #[request]
    fn spawn_caller(&mut self, _: SpawnCaller, turn: &mut Turn<'_, Self>) -> Result<CallerRef, Fault> {
        let caller = turn.spawn::<PathCaller>(&(), PathCaller).map_err(|_| Fault::bare::<EndRan>())?;

        Ok(CallerRef { caller })
    }

    #[request]
    fn kill(&mut self, msg: Kill, turn: &mut Turn<'_, Self>) -> Result<Killed, Fault> {
        Ok(Killed { accepted: turn.terminate_child(msg.target) })
    }

    #[request]
    fn inspect(&mut self, msg: InspectViews, turn: &mut Turn<'_, Self>) -> Result<ViewsReport, Fault> {
        let head = turn.head(&msg.kind);
        let head_hash = head.as_ref().map(|h| h.hash());
        let head_config_matches = head
            .as_ref()
            .is_some_and(|h| h.declared().config_schema().nodes().as_ref() == &SchemaNodes::of(&SvcConfig::SHAPE));
        let mut guest_count = 0u32;
        let mut guest_blob_hash = None;
        turn.guests_of(&msg.kind, |guest| {
            guest_count += 1;
            guest_blob_hash = turn.blob_hash(guest.blob);
        });
        let holders = turn.holders_of(msg.target).into_iter().filter_map(|(_, path)| path).collect();

        Ok(ViewsReport { head_hash, head_config_matches, guest_count, guest_blob_hash, holders })
    }
}

struct CatalogEntry {
    declared: Vec<DeclaredRef>,
    links: Links,
}

struct LoadedModule {
    types: Vec<Arc<BlobType>>,
    bytes: Vec<u8>,
}

struct TestGuests {
    catalog: HashMap<Vec<u8>, CatalogEntry>,
    loaded: RwLock<HashMap<BlobId, LoadedModule>>,
}

impl TestGuests {
    fn new() -> Self {
        let mut catalog = HashMap::new();
        catalog.insert(
            b"mod-svc-v1".to_vec(),
            CatalogEntry {
                declared: vec![section_declared::<ServiceV1>(), section_declared::<KeyedWorker>()],
                links: Links::default().with::<ServiceV1>().with::<KeyedWorker>(),
            },
        );
        catalog.insert(
            b"mod-svc-v2".to_vec(),
            CatalogEntry {
                declared: vec![section_declared::<ServiceV2>()],
                links: Links::default().with::<ServiceV2>(),
            },
        );

        Self { catalog, loaded: RwLock::new(HashMap::new()) }
    }
}

fn section_declared<A: aethereal_actor::Actor>() -> DeclaredRef {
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
            .map(|h| match h {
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

impl Guests for TestGuests {
    fn load(&self, code: BlobId, bytes: &[u8]) -> Result<(), Unfit> {
        let entry = self.catalog.get(bytes).ok_or(Unfit::Undeclared)?;
        let types = entry
            .declared
            .iter()
            .map(|declared| Arc::new(BlobType { blob: code, declared: declared.clone() }))
            .collect();
        self.loaded.write().expect("lock").insert(code, LoadedModule { types, bytes: bytes.to_vec() });

        Ok(())
    }

    fn unload(&self, code: BlobId) {
        self.loaded.write().expect("lock").remove(&code);
    }

    fn made(&self, code: BlobId, declared: &'static Declared) -> Option<Arc<BlobType>> {
        let loaded = self.loaded.read().ok()?;
        loaded.get(&code)?.types.iter().find(|t| *t.declared == *declared).cloned()
    }

    fn named(&self, code: BlobId, kind: &KindName) -> Option<Arc<BlobType>> {
        let loaded = self.loaded.read().ok()?;
        loaded.get(&code)?.types.iter().find(|t| t.declared.name() == kind).cloned()
    }

    fn kinds(&self, code: BlobId) -> Vec<KindName> {
        let Ok(loaded) = self.loaded.read() else {
            return Vec::new();
        };
        let Some(module) = loaded.get(&code) else {
            return Vec::new();
        };
        let mut kinds: Vec<KindName> = module.types.iter().map(|t| t.declared.name().clone()).collect();
        kinds.sort();

        kinds
    }

    fn types(&self, code: BlobId) -> Option<Arc<[DeclaredRef]>> {
        let loaded = self.loaded.read().ok()?;
        let module = loaded.get(&code)?;
        let declared: Vec<DeclaredRef> = module.types.iter().map(|t| t.declared.clone()).collect();

        Some(declared.into())
    }

    fn begin(
        &self,
        code: &Bytes,
        made: &Arc<BlobType>,
        config: &[u8],
        birth: Birth<'_>,
    ) -> Result<Box<dyn Runs>, Refused> {
        let bytes = {
            let loaded = self.loaded.read().map_err(|_| Refused::NotMade)?;
            loaded.get(&code.id()).ok_or(Refused::NotMade)?.bytes.clone()
        };
        let link =
            self.catalog.get(&bytes).and_then(|entry| entry.links.get(made.declared.name())).ok_or(Refused::NotMade)?;

        (link.begin)(config, birth)
    }
}

#[test]
fn spawn_named_raw_validates_key_and_config_exposes_key_in_begin_and_table_views() -> Result<(), Unheard> {
    // Catches `spawn_named_raw` accepting malformed config bytes or mismatched singleton/instanced keying,
    // `Beginning::key()` failing to parse an instanced actor's key, or `Turn` read-only `head`/`guests_of`/`blob_hash`
    // disagreeing with the published blob (ADR-0054, ADR-0075).
    let mut engine =
        Engine::new(NonZeroUsize::MIN, 1 << 20, 0, 1 << 24, 0).with_guests(Arc::new(TestGuests::new())).ready();
    let publisher = engine.publisher().expect("publisher");
    engine.add_root::<HostRoot>(&(), HostRootConfig { publisher })?;

    let mut harness = Harness::<Bench>::bare(engine)?;
    let host = harness.root::<HostRoot>();

    let v1_bytes = b"mod-svc-v1".to_vec();
    let expected_hash = Digest::of(&v1_bytes);
    let v1_blob = harness.put(v1_bytes)?;
    let pub_ask = harness.ask(host, &PublishBlob { code: v1_blob })?;
    harness.settle();
    assert_eq!(harness.answer(pub_ask)?, Answered::Yes(PublishReply { ok: true, dependents: Vec::new() }));

    // Invalid config bytes for singleton -> Refused::Config.
    let bad_cfg = harness.put(vec![0xff, 0xff])?;
    let bad_ask = harness.ask(host, &RawSpawn { kind: ServiceV1::NAME, key: None, config_bytes: bad_cfg })?;
    harness.settle();
    assert_eq!(harness.answer(bad_ask)?, Answered::Yes(RawSpawnReply { actor: None, refused: Some(text!("config")) }));

    // Key supplied for singleton -> Refused::Unplaced.
    let svc_cfg_bytes = to_bytes(&SvcConfig { seed: 7, label: text!("baker") }).expect("svc config encodes");
    let svc_cfg_blob = harness.put(svc_cfg_bytes.clone())?;
    let wrong_key_ask = harness
        .ask(host, &RawSpawn { kind: ServiceV1::NAME, key: Some(KeyName::new("extra")), config_bytes: svc_cfg_blob })?;
    harness.settle();
    assert_eq!(
        harness.answer(wrong_key_ask)?,
        Answered::Yes(RawSpawnReply { actor: None, refused: Some(text!("unplaced")) })
    );

    // Valid singleton spawn_named_raw succeeds and answers Ping with seed 7.
    let svc_cfg_blob = harness.put(svc_cfg_bytes)?;
    let ok_ask = harness.ask(host, &RawSpawn { kind: ServiceV1::NAME, key: None, config_bytes: svc_cfg_blob })?;
    harness.settle();
    let Answered::Yes(RawSpawnReply { actor: Some(svc_ref), refused: None }) = harness.answer(ok_ask)? else {
        panic!("singleton spawn_named_raw succeeds");
    };
    let ping_ask = harness.ask(host, &PingSpawned { index: 0 })?;
    harness.settle();
    assert_eq!(harness.answer(ping_ask)?, Answered::Yes(SvcPong { value: 7 }));

    // Missing key for instanced actor -> Refused::Unplaced.
    let worker_cfg_bytes = to_bytes(&WorkerConfig { multiplier: 3 }).expect("worker config encodes");
    let worker_cfg_blob = harness.put(worker_cfg_bytes.clone())?;
    let missing_key =
        harness.ask(host, &RawSpawn { kind: KeyedWorker::NAME, key: None, config_bytes: worker_cfg_blob })?;
    harness.settle();
    assert_eq!(
        harness.answer(missing_key)?,
        Answered::Yes(RawSpawnReply { actor: None, refused: Some(text!("unplaced")) })
    );

    // Valid instanced spawn_named_raw under key "42" -> Beginning::key() parses 42, Ping returns 42 * 3 = 126.
    let worker_cfg_blob = harness.put(worker_cfg_bytes)?;
    let worker_ask = harness.ask(
        host,
        &RawSpawn { kind: KeyedWorker::NAME, key: Some(KeyName::new("42")), config_bytes: worker_cfg_blob },
    )?;
    harness.settle();
    let Answered::Yes(RawSpawnReply { actor: Some(worker_ref), refused: None }) = harness.answer(worker_ask)? else {
        panic!("instanced spawn_named_raw succeeds");
    };
    assert!(Steps::engine(harness.host()).table().is_live(worker_ref.id()));
    let worker_ping = harness.ask(host, &PingSpawned { index: 1 })?;
    harness.settle();
    assert_eq!(harness.answer(worker_ping)?, Answered::Yes(SvcPong { value: 126 }));

    // Read-only Turn views (`head`, `guests_of`, `blob_hash`, `holders_of`) match live state.
    let views_ask = harness.ask(host, &InspectViews { kind: ServiceV1::NAME, target: svc_ref.id() })?;
    harness.settle();
    let Answered::Yes(report) = harness.answer(views_ask)? else {
        panic!("inspect answers");
    };
    assert_eq!(report.head_hash, Some(expected_hash));
    assert!(report.head_config_matches);
    assert_eq!(report.guest_count, 1);
    assert_eq!(report.guest_blob_hash, Some(expected_hash));
    assert_eq!(report.holders, vec![ActorPath::from_root(&aethereal_data::PathSegment::new(HostRoot::NAME, &()))]);

    Ok(())
}

#[test]
fn depends_on_singleton_guest_records_reliance_blocks_breaking_publish_and_releases_on_end() -> Result<(), Unheard> {
    // Catches `Seat::reaching` checking a singleton guest in `Declared::depends()` without recording `What::Relied` +
    // `What::Holding` for the spawned actor, which would let an incompatible publish drop a relied-on handler or hide
    // the dependent from `holders_of` (ADR-0054, ADR-0075).
    let mut engine =
        Engine::new(NonZeroUsize::MIN, 1 << 20, 0, 1 << 24, 0).with_guests(Arc::new(TestGuests::new())).ready();
    let publisher = engine.publisher().expect("publisher");
    engine.add_root::<HostRoot>(&(), HostRootConfig { publisher })?;

    let mut harness = Harness::<Bench>::bare(engine)?;
    let host = harness.root::<HostRoot>();

    let v1_blob = harness.put(b"mod-svc-v1".to_vec())?;
    let pub_v1 = harness.ask(host, &PublishBlob { code: v1_blob })?;
    harness.settle();
    assert_eq!(harness.answer(pub_v1)?, Answered::Yes(PublishReply { ok: true, dependents: Vec::new() }));

    let svc_cfg = harness.put(to_bytes(&SvcConfig { seed: 1, label: text!("v1") }).expect("encodes"))?;
    let spawn_svc = harness.ask(host, &RawSpawn { kind: ServiceV1::NAME, key: None, config_bytes: svc_cfg })?;
    harness.settle();
    let Answered::Yes(RawSpawnReply { actor: Some(svc_ref), refused: None }) = harness.answer(spawn_svc)? else {
        panic!("service v1 spawns");
    };

    // Spawn PathCaller, which only declares `depends(ServiceV1)` and never calls `turn.found` or stores a ref.
    let spawn_caller = harness.ask(host, &SpawnCaller)?;
    harness.settle();
    let Answered::Yes(CallerRef { caller }) = harness.answer(spawn_caller)? else {
        panic!("caller spawns");
    };
    let caller_path = Steps::engine(harness.host()).table().path(caller.id()).expect("caller has path in table");

    // `holders_of(svc_ref.id())` must include `PathCaller`!
    let views_ask = harness.ask(host, &InspectViews { kind: ServiceV1::NAME, target: svc_ref.id() })?;
    harness.settle();
    let Answered::Yes(report) = harness.answer(views_ask)? else {
        panic!("inspect answers");
    };
    assert!(report.holders.contains(&caller_path), "holders_of must include depends()-only caller");

    // Publishing ServiceV2 (which drops `SvcLegacy`) MUST be refused with `PathCaller` named in `Dependents`!
    let v2_blob = harness.put(b"mod-svc-v2".to_vec())?;
    let pub_v2_blocked = harness.ask(host, &PublishBlob { code: v2_blob })?;
    harness.settle();
    assert_eq!(
        harness.answer(pub_v2_blocked)?,
        Answered::Yes(PublishReply { ok: false, dependents: vec![caller_path.clone()] })
    );

    // Terminate PathCaller via `terminate_child` — its reliances must be cleanly released (`What::Unrelied`)!
    let kill_caller = harness.ask(host, &Kill { target: caller.into() })?;
    harness.settle();
    assert_eq!(harness.answer(kill_caller)?, Answered::Yes(Killed { accepted: true }));

    let views_after = harness.ask(host, &InspectViews { kind: ServiceV1::NAME, target: svc_ref.id() })?;
    harness.settle();
    let Answered::Yes(report_after) = harness.answer(views_after)? else {
        panic!("inspect after answers");
    };
    assert!(!report_after.holders.contains(&caller_path), "terminated caller removed from holders_of");

    // Now publishing ServiceV2 succeeds!
    let v2_blob_again = harness.put(b"mod-svc-v2".to_vec())?;
    let pub_v2_ok = harness.ask(host, &PublishBlob { code: v2_blob_again })?;
    harness.settle();
    assert_eq!(harness.answer(pub_v2_ok)?, Answered::Yes(PublishReply { ok: true, dependents: Vec::new() }));

    Ok(())
}
