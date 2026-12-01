//! What each running guest is relied on for (ADR-0054): every proof made at run time, a cast or a guard proving a
//! sender, relies on the guest it proves for what its protocol takes, held by the actor that made the proof, native or
//! guest, until it ends; a native actor is relied on for nothing. What each turn asked for is read in the engine's
//! record of its turns, and what each guest is relied on for, with how many hold it, in its table. A guest moves onto
//! new code only when that code takes what a live holder relies on it for.
#![cfg(not(target_arch = "wasm32"))]

use aethereal_actor::{
    ActorRef, Actors, Answered, AnsweredWith, Beginning, Bytes, Entry, ErasedActorRef, FalseRely, Fault, Given, Handle,
    Level, Links, Origin, ProtocolRef, Publisher, Reliance, Relied, Relying, Speaks, Table, Turn, Unanswered, actor,
};
use aethereal_chassis_headless::guest::Runtime;
use aethereal_data::{ActorId, ActorPath, Bound, Encode, Kind, KindId, PathSegment, Plain};
use aethereal_guest_echo as echo;
use aethereal_substrate::Engine;
use aethereal_substrate::harness::{Askable, Bench, Harness, Ran, Steps, Turned, Unheard};
use std::num::NonZeroUsize;
use std::sync::Arc;

/// The echo guest the build script built.
const ECHO: &[u8] = include_bytes!(env!("AETHEREAL_GUEST_ECHO"));

/// The echo guest's second build, whose dropper takes no pings.
const ECHO_V2: &[u8] = include_bytes!(env!("AETHEREAL_GUEST_ECHO_V2"));

/// A word to a surveyor to prove the actor it is made for, by the proof it names.
#[derive(Plain)]
#[kind(name = "aether.test.survey")]
struct Survey {
    by: echo::Proof,
}

/// A native root that proves the actor at its path on each word to, as the word says, and tells it a ping.
#[derive(Bound)]
#[kind(name = "aether.test.surveyor")]
struct Surveyor {
    at: ActorPath,
}

#[actor]
impl Surveyor {
    fn begin(surveyor: Self) -> Result<Self, Fault> {
        Ok(surveyor)
    }

    #[tell]
    fn survey(&mut self, survey: Survey, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Some(found) = turn.resolve(&self.at) else {
            return Ok(());
        };
        let proven: Option<ProtocolRef<(echo::Ping,)>> = match survey.by {
            echo::Proof::Told => turn.cast(found),
            echo::Proof::Asked => turn.cast::<echo::Pings>(found).map(ProtocolRef::narrow),
        };
        if let Some(proven) = proven {
            turn.to(proven).send(&echo::Ping { n: 0 })?;
        }

        Ok(())
    }
}

/// A native root that takes pings only from an actor that speaks pongs, and tells it one back: its guard proves the
/// sender.
#[derive(Bound)]
#[kind(name = "aether.test.listener")]
struct Listener;

#[actor]
impl Listener {
    fn begin(listener: Self) -> Result<Self, Fault> {
        Ok(listener)
    }

    #[tell]
    fn ping(&mut self, _: echo::Ping, turn: &mut Turn<'_, Self, Speaks<(echo::Pong,)>>) -> Result<(), Fault> {
        turn.to(*turn.from()).send(&echo::Pong { n: 0 })?;

        Ok(())
    }
}

/// A word to a holder to prove the actor it is made for, by a cast to the tuple `(Ping,)`.
#[derive(Plain)]
#[kind(name = "aether.test.hold")]
struct Hold;

/// A word to a holder to close.
#[derive(Plain)]
#[kind(name = "aether.test.close")]
struct Close;

/// A native root, one under each key, that proves the actor at its path on each word to, and closes when told: what
/// it proved it holds until it ends.
#[derive(Bound)]
#[kind(name = "aether.test.holder")]
struct Holder {
    at: ActorPath,
}

#[actor(key = u64)]
impl Holder {
    fn begin(holder: Self) -> Result<Self, Fault> {
        Ok(holder)
    }

    #[tell]
    fn hold(&mut self, _: Hold, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Some(found) = turn.resolve(&self.at) else {
            return Ok(());
        };
        let _: Option<ProtocolRef<(echo::Ping,)>> = turn.cast(found);

        Ok(())
    }

    #[tell]
    fn close(&mut self, _: Close, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        turn.close();

        Ok(())
    }
}

/// A word to a visitor to prove the actor at `at`, by a cast to the tuple `(Ping,)`.
#[derive(Bound)]
#[kind(name = "aether.test.visit")]
struct Visit {
    at: ActorPath,
}

/// A native root that proves the actor at the path each word to it names: what it proved it holds until it ends.
#[derive(Bound)]
#[kind(name = "aether.test.visitor")]
struct Visitor;

#[actor]
impl Visitor {
    fn begin(visitor: Self) -> Result<Self, Fault> {
        Ok(visitor)
    }

    #[tell]
    fn visit(&mut self, visit: Visit, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Some(found) = turn.resolve(&visit.at) else {
            return Ok(());
        };
        let _: Option<ProtocolRef<(echo::Ping,)>> = turn.cast(found);

        Ok(())
    }
}

/// A word that carries a reference proven for the tuple `(Ping,)`, which its reader proves as it reads it.
#[derive(Bound)]
#[kind(name = "aether.test.carry")]
struct Carry {
    to: ProtocolRef<(echo::Ping,)>,
}

/// A word that carries a reference proven for `Pings`, whose ping is answered with a pong.
#[derive(Bound)]
#[kind(name = "aether.test.carry_pings")]
struct CarryPings {
    to: ProtocolRef<echo::Pings>,
}

/// What a recipient answers a word it read with.
#[derive(Plain)]
#[kind(name = "aether.test.carried")]
struct Carried;

/// A native root that reads the reference in each word it is asked, and closes when told: what reading it proved it
/// holds until it ends.
#[derive(Plain)]
#[kind(name = "aether.test.recipient")]
struct Recipient;

#[actor]
impl Recipient {
    fn begin(recipient: Self) -> Result<Self, Fault> {
        Ok(recipient)
    }

    #[request]
    fn carry(&mut self, _: Carry) -> Result<Carried, Fault> {
        Ok(Carried)
    }

    #[request]
    fn carry_pings(&mut self, _: CarryPings) -> Result<Carried, Fault> {
        Ok(Carried)
    }

    #[tell]
    fn close(&mut self, _: Close, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        turn.close();

        Ok(())
    }
}

/// A word to a relay to ask itself a weighing, keeping the reference it was made with in the ask's context.
#[derive(Plain)]
#[kind(name = "aether.test.relay_word")]
struct Relayed;

/// What a relay asks itself.
#[derive(Plain)]
#[kind(name = "aether.test.weigh")]
struct Weigh;

/// What a relay answers a weighing with.
#[derive(Plain)]
#[kind(name = "aether.test.weight")]
struct Weight;

/// What a relay keeps with each weighing until it is answered: the reference it was made with.
#[derive(Bound)]
#[kind(name = "aether.test.relay_kept")]
struct RelayKept {
    to: ProtocolRef<(echo::Ping,)>,
}

/// A native root made with a reference it did not prove, handed in its config, which it keeps in the context of an ask
/// of its own, and reads back as the answer arrives.
#[derive(Bound)]
#[kind(name = "aether.test.relay")]
struct Relay {
    to: ProtocolRef<(echo::Ping,)>,
}

#[actor]
impl Relay {
    fn begin(relay: Self) -> Result<Self, Fault> {
        Ok(relay)
    }

    #[tell]
    fn relay(&mut self, _: Relayed, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        turn.to(turn.me()).ask(&Weigh, &RelayKept { to: self.to })?;

        Ok(())
    }

    #[request]
    fn weigh(&mut self, _: Weigh) -> Result<Weight, Fault> {
        Ok(Weight)
    }

    #[answer]
    fn weighed(&mut self, _: (Answered<Weight>, RelayKept)) -> Result<(), Fault> {
        Ok(())
    }
}

/// How many responders a visitor proves in turn, each closed before the next.
const VISITED: u64 = 64;

/// What the library is made from: the engine's one publisher.
#[derive(Bound)]
#[kind(name = "aether.test.shelves")]
struct Shelves {
    publisher: Given<Publisher>,
}

/// A word to the library to publish `blob`, a group of one, as the head of every kind it makes, the dropper's among
/// them.
#[derive(Bound)]
#[kind(name = "aether.test.publish")]
struct Publish {
    blob: Bytes,
}

/// A native root that holds the engine's publisher and publishes what it is told to, and logs a publish the engine
/// refused, living on to publish again.
#[derive(Bound)]
#[kind(name = "aether.test.library")]
struct Library {
    publisher: Handle<Publisher>,
}

#[actor]
impl Library {
    fn begin(shelves: Shelves, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        Ok(Self { publisher: turn.take(shelves.publisher)? })
    }

    #[tell]
    fn publish(&mut self, publish: Publish, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if let Err(refused) = turn.publish(&self.publisher, &[publish.blob]) {
            turn.log(Level::Warn, format_args!("not published: {refused}"));
        }

        Ok(())
    }
}

/// A word to a founder to stand up an echo and a messenger beside it.
#[derive(Plain)]
#[kind(name = "aether.test.found")]
struct Found;

/// Why a founder stood up nothing: a spawn was refused, or the echo did not prove.
#[derive(Plain)]
#[kind(name = "aether.test.unfounded")]
struct Unfounded;

/// A native root that, on a word to, stands up an echo of the code it holds and proves it by a cast to the tuple
/// `(Ping,)`, then, in the same turn, stands up a messenger of the same code made with the reference: the messenger
/// proves it as it reads its config, before the echo is in the table.
#[derive(Bound)]
#[kind(name = "aether.test.founder")]
struct Founder {
    code: Bytes,
}

#[actor(spawns(echo::Echo, echo::Messenger))]
impl Founder {
    fn begin(founder: Self) -> Result<Self, Fault> {
        Ok(founder)
    }

    #[tell]
    fn found(&mut self, _: Found, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let origin = Origin::Blob(&self.code);
        let stood = turn.spawn_from::<echo::Echo>(origin, &(), &echo::EchoConfig);
        let Some(to) = stood.ok().and_then(|echo| turn.cast(echo)) else {
            return Err(Fault::new(&Unfounded)?);
        };
        let Ok(_) = turn.spawn_from::<echo::Messenger>(origin, &(), &echo::Deliver { to }) else {
            return Err(Fault::new(&Unfounded)?);
        };

        Ok(())
    }
}

/// The path of the root singleton of the type `K`.
fn root_path<K: Kind>() -> ActorPath {
    ActorPath::from_root(&PathSegment::new(K::NAME, &()))
}

/// An engine running guests, the echo guest put in it as code, with an echo, a timekeeper, a listener, a surveyor made
/// for the actor at `surveyed`, a relier made for the actor at `relied_on`, and an impostor made for the echo, each a
/// root, and a harness over it.
fn program(surveyed: ActorPath, relied_on: ActorPath) -> Result<Harness<Bench>, Unheard> {
    let mut engine =
        Engine::new(NonZeroUsize::MIN, 1024, 1 << 20, 1 << 23, 0).with_guests(Arc::new(Runtime::default())).ready();
    let Ok(code) = engine.put_code(ECHO.to_vec()) else {
        panic!("the echo guest is fit to run");
    };
    engine.add_root_from::<echo::Echo>(&code, &(), &echo::EchoConfig)?;
    engine.add_root_from::<echo::Timekeeper>(&code, &(), &echo::EchoConfig)?;
    engine.add_root_from::<echo::Relier>(&code, &(), &echo::RelyingOn { at: relied_on })?;
    engine.add_root_from::<echo::Impostor>(&code, &(), &echo::RelyingOn { at: root_path::<echo::Echo>() })?;
    engine.add_root::<Listener>(&(), Listener)?;
    engine.add_root::<Surveyor>(&(), Surveyor { at: surveyed })?;

    Harness::bare(engine)
}

/// What the actor `actor` refers to is relied on for, as of the last step, when it is a live guest.
///
/// # Panics
///
/// When it is not.
fn relied_on(harness: &mut Harness<Bench>, actor: impl Into<ErasedActorRef>) -> Vec<Reliance> {
    let Relied::Guest { reliances, .. } = harness.relied(actor) else {
        panic!("the actor is a live guest");
    };

    reliances.all().to_vec()
}

/// What the turns of `by` among `turned` asked that a guest be relied on for, with the guest, in the order asked.
fn asked_by<A>(turned: &[Turned], by: ActorRef<A>) -> Vec<(ActorId, Relying)> {
    let by = by.seated();

    turned.iter().filter(|turn| turn.actor == by).flat_map(|turn| turn.relied.iter().copied()).collect()
}

/// How the turns of `by` among `turned` that handled mail ended, in the order they ran: its closing turn is left out.
fn outcomes<A>(turned: &[Turned], by: ActorRef<A>) -> Vec<Result<(), Fault>> {
    let by = by.seated();
    let handled = turned.iter().filter(|turn| turn.actor == by && !matches!(turn.ran, Ran::Closing));

    handled.map(|turn| turn.outcome.clone()).collect()
}

/// That `kind` is relied on, answered as `answer` says.
const fn relying(kind: KindId, answer: AnsweredWith) -> Relying {
    Relying { kind, answer }
}

/// That `relying` is relied on by `holders` live holders.
const fn held(relying: Relying, holders: u32) -> Reliance {
    Reliance { relying, holders }
}

#[test]
fn a_native_cast_of_a_guest_relies_on_it_for_its_protocol_held_by_the_caster() -> Result<(), Unheard> {
    // Catches a cast that writes no reliance, one that loses the answer a named protocol carries for its kind, and one
    // the guest is not counted as relied on for once.
    let mut harness = program(root_path::<echo::Echo>(), root_path::<Listener>())?;
    let (surveyor, echo) = (harness.root::<Surveyor>(), harness.root::<echo::Echo>());

    harness.tell(surveyor, &Survey { by: echo::Proof::Asked })?;
    let turned = harness.settle_turns();

    let pinged = relying(KindId::of::<echo::Ping>(), AnsweredWith::kind(KindId::of::<echo::Pong>()));
    assert_eq!(asked_by(&turned, surveyor), vec![(echo.id(), pinged)]);
    assert_eq!(relied_on(&mut harness, echo), vec![held(pinged, 1)]);

    Ok(())
}

#[test]
fn a_cast_of_a_guest_to_a_protocol_whose_answers_it_does_not_give_is_refused() -> Result<(), Unheard> {
    // Catches a cast, by native code or by a guest's host, that checks the protocol's kinds and not the answers it
    // carries for them: a timekeeper takes pings and answers none, so a reference to it proven for `Pings`, whose ping
    // is answered with a pong, would ask what it never answers, and rely on it for an answer its code does not give.
    let mut harness = program(root_path::<echo::Timekeeper>(), root_path::<echo::Timekeeper>())?;
    let (surveyor, relier, timekeeper) =
        (harness.root::<Surveyor>(), harness.root::<echo::Relier>(), harness.root::<echo::Timekeeper>());

    harness.tell(surveyor, &Survey { by: echo::Proof::Asked })?;
    harness.tell(relier, &echo::Prove { by: echo::Proof::Asked })?;
    let turned = harness.settle_turns();

    assert_eq!(asked_by(&turned, surveyor), vec![]);
    assert_eq!(asked_by(&turned, relier), vec![]);
    assert_eq!(outcomes(&turned, timekeeper), vec![], "no ping reached the timekeeper");
    assert_eq!(relied_on(&mut harness, timekeeper), vec![]);

    Ok(())
}

#[test]
fn a_repeat_cast_writes_no_effect_and_another_answer_is_kept_beside_the_first() -> Result<(), Unheard> {
    // Catches a proof that asks for its reliance again each time, which a guest proven every turn would pay for in
    // every turn and which would count its holder twice, and a second proof of a kind by one holder that drops or
    // overwrites the answer of the first.
    let mut harness = program(root_path::<echo::Echo>(), root_path::<Listener>())?;
    let (surveyor, echo) = (harness.root::<Surveyor>(), harness.root::<echo::Echo>());
    harness.tell(surveyor, &Survey { by: echo::Proof::Asked })?;
    harness.settle();

    harness.tell(surveyor, &Survey { by: echo::Proof::Asked })?;
    let again = harness.settle_turns();
    harness.tell(surveyor, &Survey { by: echo::Proof::Told })?;
    let told = harness.settle_turns();

    let ping = KindId::of::<echo::Ping>();
    let pinged = relying(ping, AnsweredWith::kind(KindId::of::<echo::Pong>()));
    let told_ping = relying(ping, AnsweredWith::NOTHING);
    assert_eq!(asked_by(&again, surveyor), vec![]);
    assert_eq!(asked_by(&told, surveyor), vec![(echo.id(), told_ping)]);
    assert_eq!(relied_on(&mut harness, echo), vec![held(told_ping, 1), held(pinged, 1)]);

    Ok(())
}

#[test]
fn a_proof_of_a_native_actor_relies_on_nothing() -> Result<(), Unheard> {
    // Catches a native actor relied on, whose code never moves, which every cast of it would pay an effect for, by a
    // native turn's cast or a guest's.
    let mut harness = program(root_path::<Listener>(), root_path::<Listener>())?;
    let (surveyor, relier, listener) =
        (harness.root::<Surveyor>(), harness.root::<echo::Relier>(), harness.root::<Listener>());

    harness.tell(surveyor, &Survey { by: echo::Proof::Told })?;
    harness.tell(relier, &echo::Prove { by: echo::Proof::Told })?;
    let turned = harness.settle_turns();

    assert_eq!(asked_by(&turned, surveyor), vec![]);
    assert_eq!(asked_by(&turned, relier), vec![]);
    assert!(matches!(harness.relied(listener), Relied::Native));

    Ok(())
}

#[test]
fn a_guests_cast_and_guard_rely_on_the_guests_they_prove_held_by_the_guest() -> Result<(), Unheard> {
    // Catches a guest's proof that its host writes no reliance for, by a cast or by a guard, and one held by another
    // actor than the guest whose turn proved it.
    let mut harness = program(root_path::<Listener>(), root_path::<echo::Timekeeper>())?;
    let (relier, timekeeper) = (harness.root::<echo::Relier>(), harness.root::<echo::Timekeeper>());

    harness.tell(relier, &echo::Prove { by: echo::Proof::Told })?;
    let turned = harness.settle_turns();

    let by_cast = relying(KindId::of::<echo::Ping>(), AnsweredWith::NOTHING);
    let by_guard = relying(KindId::of::<echo::Pong>(), AnsweredWith::NOTHING);
    assert_eq!(asked_by(&turned, relier), vec![(timekeeper.id(), by_cast)]);
    assert_eq!(asked_by(&turned, timekeeper), vec![(relier.id(), by_guard)]);
    assert_eq!(relied_on(&mut harness, timekeeper), vec![held(by_cast, 1)]);
    assert_eq!(relied_on(&mut harness, relier), vec![held(by_guard, 1)]);

    Ok(())
}

#[test]
fn a_native_guard_relies_on_a_guest_sender_held_by_the_receiver() -> Result<(), Unheard> {
    // Catches a guard that proves a guest sender and writes no reliance, and one held by the sender where the receiver
    // proved it.
    let mut harness = program(root_path::<Listener>(), root_path::<Listener>())?;
    let (relier, listener) = (harness.root::<echo::Relier>(), harness.root::<Listener>());

    harness.tell(relier, &echo::Prove { by: echo::Proof::Told })?;
    let turned = harness.settle_turns();

    let ponged = relying(KindId::of::<echo::Pong>(), AnsweredWith::NOTHING);
    assert_eq!(asked_by(&turned, listener), vec![(relier.id(), ponged)]);
    assert_eq!(relied_on(&mut harness, relier), vec![held(ponged, 1)]);

    Ok(())
}

#[test]
fn a_guests_reliances_end_with_it() -> Result<(), Unheard> {
    // Catches reliances kept for a guest that has ended, which a guest seated in its place later would inherit.
    let mut harness = program(root_path::<echo::Echo>(), root_path::<Listener>())?;
    let (surveyor, echo) = (harness.root::<Surveyor>(), harness.root::<echo::Echo>());
    harness.tell(surveyor, &Survey { by: echo::Proof::Asked })?;
    harness.settle();
    let was_relied_on = !relied_on(&mut harness, echo).is_empty();

    harness.tell(echo, &echo::Shut)?;
    harness.settle();

    assert!(was_relied_on);
    assert!(relied_on(&mut harness, echo).is_empty());

    Ok(())
}

/// The program, once its impostor has been told to pose as a word said, and the step settled.
struct Posed {
    harness: Harness<Bench>,
    impostor: ActorRef<echo::Impostor>,
    /// The turns the step ran.
    turned: Vec<Turned>,
}

/// The program, once its impostor has been told to pose as `on` and `kind` say, and the step settled.
fn posed(on: echo::Posed, kind: echo::PosedKind) -> Result<Posed, Unheard> {
    let mut harness = program(root_path::<Listener>(), root_path::<Listener>())?;
    let impostor = harness.root::<echo::Impostor>();

    harness.tell(impostor, &echo::Pose { on, kind })?;
    let turned = harness.settle_turns();

    Ok(Posed { harness, impostor, turned })
}

#[test]
fn a_guests_host_relies_on_nothing_it_did_not_check_of_a_proof_the_guest_says_it_made_itself() -> Result<(), Unheard> {
    // Catches a host that takes a guest's word for a proof it says it checked itself: a guest could rely on another
    // guest for a kind that guest's next code drops, and park that guest's group from ever moving, or rely on an actor
    // for a kind its type does not list. Each refused word fails the impostor's turn, which ends it, so each runs on an
    // engine of its own; the last, a proof the impostor could make, shows the call is read.
    let Ok(false_rely) = Fault::new(&FalseRely) else {
        panic!("a false reliance's reason writes");
    };

    let mut other = posed(echo::Posed::Other, echo::PosedKind::Ping)?;
    let other_echo = other.harness.root::<echo::Echo>();
    let unlisted = posed(echo::Posed::Itself, echo::PosedKind::Pong)?;
    let mut own = posed(echo::Posed::Itself, echo::PosedKind::Ping)?;

    let pinged = relying(KindId::of::<echo::Ping>(), AnsweredWith::NOTHING);
    assert_eq!(outcomes(&other.turned, other.impostor), vec![Err(false_rely.clone())]);
    assert_eq!(asked_by(&other.turned, other.impostor), vec![]);
    assert_eq!(relied_on(&mut other.harness, other_echo), vec![]);
    assert_eq!(outcomes(&unlisted.turned, unlisted.impostor), vec![Err(false_rely)]);
    assert_eq!(asked_by(&unlisted.turned, unlisted.impostor), vec![]);
    assert_eq!(outcomes(&own.turned, own.impostor), vec![Ok(())]);
    assert_eq!(asked_by(&own.turned, own.impostor), vec![(own.impostor.id(), pinged)]);
    assert_eq!(relied_on(&mut own.harness, own.impostor), vec![held(pinged, 1)]);

    Ok(())
}

/// The path of the dropper under `key`.
fn dropper_path(key: u64) -> ActorPath {
    ActorPath::from_root(&PathSegment::new(echo::Dropper::NAME, &key))
}

/// An engine running guests, the echo guest and its second build put in it as code, with a dropper under each of the
/// keys 1 and 2 made from the first, a surveyor and a holder under each of the keys 1 and 2 made for the first dropper,
/// a courier, a dispatcher made for the first dropper, which spawns heralds of native code, a recipient, and a library
/// holding the engine's publisher, each a root, and a harness over it: with the second build.
fn droppers() -> Result<(Harness<Bench>, Bytes), Unheard> {
    let mut engine = Engine::new(NonZeroUsize::MIN, 1024, 1 << 20, 1 << 23, 0)
        .with_guests(Arc::new(Runtime::default()))
        .with_links(Links::default().with::<echo::Herald>())
        .ready();
    let (Ok(first), Ok(second)) = (engine.put_code(ECHO.to_vec()), engine.put_code(ECHO_V2.to_vec())) else {
        panic!("both builds of the echo guest are fit to run");
    };
    let config = echo::MoverConfig { holds: false };
    engine.add_root_from::<echo::Dropper>(&first, &1, &config)?;
    engine.add_root_from::<echo::Dropper>(&first, &2, &config)?;
    engine.add_root_from::<echo::Courier>(&first, &(), &echo::EchoConfig)?;
    engine.add_root_from::<echo::Dispatcher>(&first, &(), &echo::RelyingOn { at: dropper_path(1) })?;
    engine.add_root::<Surveyor>(&(), Surveyor { at: dropper_path(1) })?;
    engine.add_root::<Holder>(&1, Holder { at: dropper_path(1) })?;
    engine.add_root::<Holder>(&2, Holder { at: dropper_path(1) })?;
    engine.add_root::<Recipient>(&(), Recipient)?;
    let Ok(publisher) = engine.publisher() else {
        panic!("the engine hands out its publisher once");
    };
    engine.add_root::<Library>(&(), Shelves { publisher })?;

    Ok((Harness::bare(engine)?, second))
}

/// The dropper under `key`.
fn dropper(harness: &mut Harness<Bench>, key: u64) -> ActorRef<echo::Dropper> {
    let Some(seated) = Table::resolve(harness.host().engine().table(), &dropper_path(key)) else {
        panic!("the program has a dropper under {key}");
    };

    ActorRef::found(seated)
}

/// The version of the code that answered a probe of `dropper`, once it has, or none when it did not answer.
fn version(harness: &mut Harness<Bench>, dropper: ActorRef<echo::Dropper>) -> Result<Option<u64>, Unheard> {
    let asked = harness.ask(dropper, &echo::Probe)?;
    let version = match harness.answer(asked)? {
        Answered::Yes(report) => Some(report.version),
        Answered::No(_) => None,
    };

    Ok(version)
}

/// The lines `actor` has logged at `Error`, oldest first.
fn errors<A>(harness: &mut Harness<Bench>, actor: ActorRef<A>) -> Vec<String> {
    let logged = harness.host().engine().log(actor.seated());
    let errors = logged.filter_map(|entry| match entry {
        Entry::Line { level: Level::Error, text } => Some(text.clone()),
        _ => None,
    });

    errors.collect()
}

/// The holder under `key`.
fn holder(harness: &mut Harness<Bench>, key: u64) -> ActorRef<Holder> {
    let path = ActorPath::from_root(&PathSegment::new(Holder::NAME, &key));
    let Some(seated) = Table::resolve(harness.host().engine().table(), &path) else {
        panic!("the program has a holder under {key}");
    };

    ActorRef::found(seated)
}

/// The line a dropper logs as it is parked on publish 1, relied on for pings, told, by the actor at `by`.
fn parked_by(by: &ActorPath) -> String {
    let told_ping = relying(KindId::of::<echo::Ping>(), AnsweredWith::NOTHING);

    format!(
        "did not move to publish 1: it is relied on for {told_ping}, by {by}, which its new code does not take; parked"
    )
}

#[test]
fn a_holder_outside_the_group_that_relied_on_a_guest_since_the_publish_was_checked_parks_the_group_naming_it()
-> Result<(), Unheard> {
    // Catches a guest moved onto code that drops a kind a reference to it was proven for; a parked line that does not
    // name who relies on it; and a group that moves its guests no proof relies on and leaves the one relied on, which
    // would send what the others' code no longer reads. The surveyor proves the first dropper in the publish's own
    // step, once the publish's check has read the table, as only a holder outside the group that took its reliance
    // since the check can (ADR-0054).
    let (mut harness, second) = droppers()?;
    let (surveyor, library) = (harness.root::<Surveyor>(), harness.root::<Library>());
    let (relied, free) = (dropper(&mut harness, 1), dropper(&mut harness, 2));

    harness.tell(surveyor, &Survey { by: echo::Proof::Told })?;
    harness.tell(library, &Publish { blob: second })?;
    harness.settle();
    let (relied_version, free_version) = (version(&mut harness, relied)?, version(&mut harness, free)?);

    let told_ping = relying(KindId::of::<echo::Ping>(), AnsweredWith::NOTHING);
    assert_eq!(relied_on(&mut harness, relied), vec![held(told_ping, 1)]);
    assert_eq!(relied_version, Some(1), "the dropper relied on for pings runs its first version");
    assert_eq!(errors(&mut harness, relied), vec![parked_by(&root_path::<Surveyor>())]);
    assert_eq!(free_version, Some(1), "the dropper no proof relies on stays with its group");
    let with_it = format!("did not move to publish 1: {}, of its group, did not: ", dropper_path(1));
    let parked_with = errors(&mut harness, free).iter().all(|line| line.starts_with(&with_it));
    assert!(parked_with, "the other dropper names the one that did not move");

    Ok(())
}

/// A word to a patron to stand up a messenger from its kind's head, made with a reference to the actor at the patron's
/// path.
#[derive(Plain)]
#[kind(name = "aether.test.commission")]
struct Commission;

/// Why a patron stood up nothing: nothing lives at its path, or the spawn was refused.
#[derive(Plain)]
#[kind(name = "aether.test.uncommissioned")]
struct Uncommissioned;

/// A native root that, on each word to commission, stands up a messenger from its kind's head, made with a reference to
/// the actor at its path that the patron does not prove itself, as a guest could write one: the messenger proves it as
/// it reads its config, and the patron relies on nothing.
#[derive(Plain)]
#[kind(name = "aether.test.patron")]
struct Patron {
    at: ActorPath,
}

#[actor(spawns(echo::Messenger))]
impl Patron {
    fn begin(patron: Self) -> Result<Self, Fault> {
        Ok(patron)
    }

    #[tell]
    fn commission(&mut self, _: Commission, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Some(found) = turn.resolve(&self.at) else {
            return Err(Fault::new(&Uncommissioned)?);
        };
        let deliver = echo::Deliver { to: ProtocolRef::found(found.seated()) };
        let Ok(_) = turn.spawn_from::<echo::Messenger>(Origin::Head, &(), &deliver) else {
            return Err(Fault::new(&Uncommissioned)?);
        };

        Ok(())
    }
}

/// An engine running guests, the echo guest and its second build put in it as code, with a dropper under 1 and a mover
/// that holds until it is told to let go, each made from the first, a patron made for the dropper, and a library
/// holding the engine's publisher, each a root, and a harness over it: with the second build.
fn patronage() -> Result<(Harness<Bench>, Bytes), Unheard> {
    let mut engine =
        Engine::new(NonZeroUsize::MIN, 1024, 1 << 20, 1 << 23, 0).with_guests(Arc::new(Runtime::default())).ready();
    let (Ok(first), Ok(second)) = (engine.put_code(ECHO.to_vec()), engine.put_code(ECHO_V2.to_vec())) else {
        panic!("both builds of the echo guest are fit to run");
    };
    engine.add_root_from::<echo::Dropper>(&first, &1, &echo::MoverConfig { holds: false })?;
    engine.add_root_from::<echo::Mover>(&first, &(), &echo::MoverConfig { holds: true })?;
    engine.add_root::<Patron>(&(), Patron { at: dropper_path(1) })?;
    let Ok(publisher) = engine.publisher() else {
        panic!("the engine hands out its publisher once");
    };
    engine.add_root::<Library>(&(), Shelves { publisher })?;

    Ok((Harness::bare(engine)?, second))
}

#[test]
fn a_guest_stood_up_on_its_kinds_head_that_relies_on_a_guest_still_behind_parks_the_group_naming_it()
-> Result<(), Unheard> {
    // Catches a guest already on its kind's head counted inside the group, as a guest of one of its kinds: it does not
    // move, so nothing checks its references again, and the dropper would move off the pings the messenger relies on
    // it for. The messenger is stood up from the new head while the mover holds the group with `Later`, after the
    // publish was checked (ADR-0054).
    let (mut harness, second) = patronage()?;
    let (patron, library, mover) = (harness.root::<Patron>(), harness.root::<Library>(), harness.root::<echo::Mover>());
    let dropper = dropper(&mut harness, 1);
    harness.tell(library, &Publish { blob: second })?;
    harness.settle();

    harness.tell(patron, &Commission)?;
    harness.settle();
    harness.tell(mover, &echo::LetGo)?;
    harness.settle();
    let version = version(&mut harness, dropper)?;

    let Ok(messenger) = root_path::<Patron>().child(&PathSegment::new(echo::Messenger::NAME, &())) else {
        panic!("a messenger beneath a root is not too deep");
    };
    assert_eq!(version, Some(1), "the dropper the messenger relies on for pings runs its first version");
    assert_eq!(errors(&mut harness, dropper), vec![parked_by(&messenger)]);
    let with_it = format!("did not move to publish 1: {}, of its group, did not: ", dropper_path(1));
    let named: Vec<bool> = errors(&mut harness, mover).iter().map(|line| line.starts_with(&with_it)).collect();
    assert_eq!(named, [true], "the mover is parked with it, naming the dropper");

    Ok(())
}

#[test]
fn a_reliance_whose_holder_ends_is_released_and_its_guest_moves_off_the_kind() -> Result<(), Unheard> {
    // Catches reliances that outlive their holder, which would keep a guest from ever moving off a kind no live actor
    // holds a reference proven for: the fault of reliances that only grow.
    let (mut harness, second) = droppers()?;
    let (holder, library, dropper) = (holder(&mut harness, 1), harness.root::<Library>(), dropper(&mut harness, 1));
    harness.tell(holder, &Hold)?;
    harness.settle();
    let while_held = relied_on(&mut harness, dropper);

    harness.tell(holder, &Close)?;
    harness.settle();
    let once_ended = relied_on(&mut harness, dropper);
    harness.tell(library, &Publish { blob: second })?;
    harness.settle();

    let told_ping = relying(KindId::of::<echo::Ping>(), AnsweredWith::NOTHING);
    assert_eq!(while_held, vec![held(told_ping, 1)]);
    assert_eq!(once_ended, vec![]);
    assert_eq!(version(&mut harness, dropper)?, Some(2), "the dropper no live actor relies on moved");
    assert_eq!(errors(&mut harness, dropper), Vec::<String>::new());

    Ok(())
}

#[test]
fn a_reliance_held_by_two_holders_is_kept_while_either_lives_and_released_with_the_last() -> Result<(), Unheard> {
    // Catches a reliance released as its first holder ends, while another still holds a reference proven for it, and
    // a second holder not counted: a publish that drops the kind would go ahead under the holder that lives.
    let (mut harness, second) = droppers()?;
    let (first, other) = (holder(&mut harness, 1), holder(&mut harness, 2));
    let (library, dropper) = (harness.root::<Library>(), dropper(&mut harness, 1));
    harness.tell(first, &Hold)?;
    harness.tell(other, &Hold)?;
    harness.settle();
    let held_by_both = relied_on(&mut harness, dropper);

    harness.tell(first, &Close)?;
    harness.settle();
    let held_by_one = relied_on(&mut harness, dropper);
    harness.tell(library, &Publish { blob: second.clone() })?;
    harness.settle();
    let version_held = version(&mut harness, dropper)?;
    harness.tell(other, &Close)?;
    harness.settle();
    let once_both_ended = relied_on(&mut harness, dropper);
    harness.tell(library, &Publish { blob: second })?;
    harness.settle();

    let told_ping = relying(KindId::of::<echo::Ping>(), AnsweredWith::NOTHING);
    assert_eq!(held_by_both, vec![held(told_ping, 2)]);
    assert_eq!(held_by_one, vec![held(told_ping, 1)]);
    assert_eq!(version_held, Some(1), "the publish is refused while the other holder lives");
    assert_eq!(once_both_ended, vec![]);
    assert_eq!(version(&mut harness, dropper)?, Some(2), "the dropper no live actor relies on moved");

    Ok(())
}

/// The path of the responder under `key`.
fn responder_path(key: u64) -> ActorPath {
    ActorPath::from_root(&PathSegment::new(echo::Responder::NAME, &key))
}

#[test]
fn a_holder_that_proves_many_guests_each_ending_in_turn_holds_a_bounded_set() -> Result<(), Unheard> {
    // Catches a holder's set that keeps what it holds of every guest it ever proved until the holder itself ends, which
    // grows without bound in a long-lived holder of short-lived guests; a pruning that drops what it holds of a guest
    // that lives; a table's copy left behind the seat's set; and a pruning that lets go of a live guest's count.
    let mut engine =
        Engine::new(NonZeroUsize::MIN, 1024, 1 << 20, 1 << 23, 0).with_guests(Arc::new(Runtime::default())).ready();
    let Ok(code) = engine.put_code(ECHO.to_vec()) else {
        panic!("the echo guest is fit to run");
    };
    engine.add_root_from::<echo::Echo>(&code, &(), &echo::EchoConfig)?;
    for key in 0..VISITED {
        engine.add_root_from::<echo::Responder>(&code, &key, &echo::EchoConfig)?;
    }
    engine.add_root::<Visitor>(&(), Visitor)?;
    let mut harness = Harness::bare(engine)?;
    let (visitor, echo) = (harness.root::<Visitor>(), harness.root::<echo::Echo>());
    harness.tell(visitor, &Visit { at: root_path::<echo::Echo>() })?;
    harness.settle();

    for key in 0..VISITED {
        let Some(responder) = Table::resolve(harness.host().engine().table(), &responder_path(key)) else {
            panic!("the program has a responder under {key}");
        };
        harness.tell(visitor, &Visit { at: responder_path(key) })?;
        harness.settle();
        harness.tell(ActorRef::<echo::Responder>::found(responder), &echo::Shut)?;
        harness.settle();
    }

    let told_ping = relying(KindId::of::<echo::Ping>(), AnsweredWith::NOTHING);
    let holding = harness.holding(visitor).to_vec();
    assert!(holding.contains(&(echo.seated().id, told_ping)), "the visitor still holds the echo, which lives");
    assert!(holding.len() <= 2, "the visitor holds the echo and at most the last responder: {holding:?}");
    assert_eq!(relied_on(&mut harness, echo), vec![held(told_ping, 1)]);

    Ok(())
}

/// A reference to the dropper `dropper`, proven for the tuple `(Ping,)` by no one: as a guest could write one, or a
/// holder that has ended could have left one in mail.
fn unproven<A>(dropper: ActorRef<A>) -> ProtocolRef<(echo::Ping,)> {
    ProtocolRef::found(dropper.seated())
}

/// What became of asking the recipient `kind`, once it has answered.
fn carried<K: Kind + Encode<Actors>>(harness: &mut Harness<Bench>, kind: &K) -> Result<Answered<Carried>, Unheard>
where
    ActorRef<Recipient>: Askable<K, Answer = Carried>,
{
    let recipient = harness.root::<Recipient>();
    let asked = harness.ask(recipient, kind)?;

    harness.answer(asked)
}

#[test]
fn a_reference_whose_actor_does_not_keep_its_protocol_does_not_read_and_its_request_is_answered_unreadable()
-> Result<(), Unheard> {
    // Catches a protocol reference read as its bytes say, with nothing checked, which a guest could write to any actor:
    // one whose protocol carries an answer its target does not give would be read as proven; and a refused read that
    // relies on anything.
    let (mut harness, _) = droppers()?;
    let recipient = harness.root::<Recipient>();
    let held = dropper(&mut harness, 1);

    let unanswered = carried(&mut harness, &CarryPings { to: ProtocolRef::found(held.seated()) })?;
    let kept = carried(&mut harness, &Carry { to: unproven(held) })?;

    let told_ping = relying(KindId::of::<echo::Ping>(), AnsweredWith::NOTHING);
    assert!(matches!(kept, Answered::Yes(Carried)), "a reference to a dropper that takes pings reads");
    assert!(matches!(unanswered, Answered::No(Unanswered::Unreadable)), "a dropper answers no ping with a pong");
    assert_eq!(harness.holding(recipient), [(held.seated().id, told_ping)]);

    Ok(())
}

#[test]
fn a_reference_to_a_guest_that_moved_off_its_kind_does_not_read_and_its_request_is_answered_unreadable()
-> Result<(), Unheard> {
    // Catches a reference a holder that has ended could leave behind its target's move read as proven, and a check
    // against the type the guest left rather than the one it runs; and a refused read that relies on anything.
    let (mut harness, second) = droppers()?;
    let (library, recipient) = (harness.root::<Library>(), harness.root::<Recipient>());
    let moved = dropper(&mut harness, 2);
    harness.tell(library, &Publish { blob: second })?;
    harness.settle();

    let moved_version = version(&mut harness, moved)?;
    let dropped = carried(&mut harness, &Carry { to: unproven(moved) })?;

    assert_eq!(moved_version, Some(2), "the dropper no live actor relies on moved");
    assert!(matches!(dropped, Answered::No(Unanswered::Unreadable)), "a dropper that moved takes no pings");
    assert_eq!(harness.holding(recipient), []);

    Ok(())
}

#[test]
fn a_reference_to_an_actor_that_has_ended_reads_as_one_and_relies_on_nothing() -> Result<(), Unheard> {
    // Catches a reference refused because its actor has ended, which the table no longer holds: a reference to an
    // ended actor reads as one, as every reference does, and mail sent through it is dropped.
    let (mut harness, _) = droppers()?;
    let (ended, recipient) = (holder(&mut harness, 2), harness.root::<Recipient>());
    harness.tell(ended, &Close)?;
    harness.settle();

    let read = carried(&mut harness, &Carry { to: unproven(ended) })?;

    assert!(matches!(read, Answered::Yes(Carried)));
    assert_eq!(harness.holding(recipient), []);

    Ok(())
}

#[test]
fn a_native_reader_holds_what_its_read_proved_so_a_move_that_drops_the_kind_is_parked_naming_it() -> Result<(), Unheard>
{
    // Catches a read that proves a reference to a guest and relies on nothing, which would let the guest move off a
    // kind a live actor holds a reference for; a parked line that does not name the reader; and a read made again that
    // asks for its reliance again, counting its reader twice. The first read is in the publish's own step, once the
    // publish's check has read the table, as only a holder outside the group that took its reliance since can be.
    let (mut harness, second) = droppers()?;
    let (library, recipient, dropper) =
        (harness.root::<Library>(), harness.root::<Recipient>(), dropper(&mut harness, 1));
    let mut reads = Vec::new();
    let asked = harness.ask(recipient, &Carry { to: unproven(dropper) })?;
    harness.tell(library, &Publish { blob: second })?;
    reads.push(asked_by(&harness.settle_turns(), recipient));
    harness.answer(asked)?;

    let asked = harness.ask(recipient, &Carry { to: unproven(dropper) })?;
    reads.push(asked_by(&harness.settle_turns(), recipient));
    harness.answer(asked)?;

    let told_ping = relying(KindId::of::<echo::Ping>(), AnsweredWith::NOTHING);
    assert_eq!(reads, [vec![(dropper.seated().id, told_ping)], vec![]], "a read made again asks for nothing");
    assert_eq!(relied_on(&mut harness, dropper), vec![held(told_ping, 1)]);
    assert_eq!(harness.holding(recipient), [(dropper.seated().id, told_ping)]);
    assert_eq!(version(&mut harness, dropper)?, Some(1), "the dropper its reader relies on for pings stays");
    assert_eq!(errors(&mut harness, dropper), vec![parked_by(&root_path::<Recipient>())]);

    Ok(())
}

#[test]
fn a_reliance_got_by_reading_is_released_as_its_reader_ends() -> Result<(), Unheard> {
    // Catches a reliance a read took that outlives its reader, which would keep the guest from ever moving off a kind
    // no live actor holds a reference for.
    let (mut harness, second) = droppers()?;
    let (library, recipient, dropper) =
        (harness.root::<Library>(), harness.root::<Recipient>(), dropper(&mut harness, 1));
    carried(&mut harness, &Carry { to: unproven(dropper) })?;
    let while_read = relied_on(&mut harness, dropper);

    harness.tell(recipient, &Close)?;
    harness.settle();
    let once_ended = relied_on(&mut harness, dropper);
    harness.tell(library, &Publish { blob: second })?;
    harness.settle();

    let told_ping = relying(KindId::of::<echo::Ping>(), AnsweredWith::NOTHING);
    assert_eq!(while_read, vec![held(told_ping, 1)]);
    assert_eq!(once_ended, vec![]);
    assert_eq!(version(&mut harness, dropper)?, Some(2), "the dropper no live actor relies on moved");
    assert_eq!(errors(&mut harness, dropper), Vec::<String>::new());

    Ok(())
}

#[test]
fn a_context_read_as_its_answer_arrives_makes_its_asker_a_holder() -> Result<(), Unheard> {
    // Catches an ask's context read back with its references unproven: an asker that keeps a reference it did not
    // prove itself, as one handed it in its config, would hold it with no reliance, and the guest could move off the
    // kind under it.
    let (mut harness, _) = droppers()?;
    let dropper = dropper(&mut harness, 1);
    harness.add_root::<Relay>(&(), Relay { to: unproven(dropper) })?;
    harness.settle();
    let relay = harness.root::<Relay>();
    let before = harness.holding(relay).to_vec();

    harness.tell(relay, &Relayed)?;
    harness.settle();

    let told_ping = relying(KindId::of::<echo::Ping>(), AnsweredWith::NOTHING);
    assert_eq!(before, vec![], "a reference handed in a config is held by no one");
    assert_eq!(harness.holding(relay), [(dropper.seated().id, told_ping)]);
    assert_eq!(relied_on(&mut harness, dropper), vec![held(told_ping, 1)]);

    Ok(())
}

/// What became of asking the courier to read a word carrying `to`, once it has answered.
fn delivered(
    harness: &mut Harness<Bench>,
    to: ProtocolRef<(echo::Ping,)>,
) -> Result<Answered<echo::Delivered>, Unheard> {
    let courier = harness.root::<echo::Courier>();
    let asked = harness.ask(courier, &echo::Deliver { to })?;

    harness.answer(asked)
}

#[test]
fn a_reference_a_guest_reads_whose_actor_does_not_keep_its_protocol_does_not_read_and_its_request_is_answered_unreadable()
-> Result<(), Unheard> {
    // Catches a guest's read of a protocol reference that takes it as its bytes say, with nothing checked, which another
    // guest could write to any actor or a holder that has ended could leave behind its target's move; and a refused read
    // that relies on anything. The courier moves with the droppers, and its state holds no reference, so it holds
    // nothing once it has moved (ADR-0054).
    let (mut harness, second) = droppers()?;
    let (library, courier) = (harness.root::<Library>(), harness.root::<echo::Courier>());
    let (held, moved) = (dropper(&mut harness, 1), dropper(&mut harness, 2));

    let kept = delivered(&mut harness, unproven(held))?;
    let holding = harness.holding(courier).to_vec();
    harness.tell(library, &Publish { blob: second })?;
    harness.settle();
    let moved_version = version(&mut harness, moved)?;
    let dropped = delivered(&mut harness, unproven(moved))?;

    let told_ping = relying(KindId::of::<echo::Ping>(), AnsweredWith::NOTHING);
    assert!(matches!(kept, Answered::Yes(echo::Delivered)), "a reference to a dropper that takes pings reads");
    assert_eq!(moved_version, Some(2), "the dropper no live actor relies on moved");
    assert!(matches!(dropped, Answered::No(Unanswered::Unreadable)), "a dropper that moved takes no pings");
    assert_eq!(holding, [(held.seated().id, told_ping)]);
    assert_eq!(harness.holding(courier), [], "the refused read holds nothing");

    Ok(())
}

#[test]
fn a_guest_reader_holds_what_its_read_proved_so_its_group_moves_only_with_the_guest_it_relies_on() -> Result<(), Unheard>
{
    // Catches a guest's read that proves a reference to a guest and relies on nothing, or relies held by another actor
    // than the reader, which would leave a holder outside the group and park it; and a read made again that asks for its
    // reliance again, counting its reader twice. The courier is a guest of the dropper's group, its only holder, so the
    // group moves (ADR-0054); its state holds no reference, so it holds nothing once it has moved.
    let (mut harness, second) = droppers()?;
    let (library, courier, dropper) =
        (harness.root::<Library>(), harness.root::<echo::Courier>(), dropper(&mut harness, 1));
    let mut reads = Vec::new();
    for _ in 0..2 {
        let asked = harness.ask(courier, &echo::Deliver { to: unproven(dropper) })?;
        reads.push(asked_by(&harness.settle_turns(), courier));
        harness.answer(asked)?;
    }
    let held_before = (relied_on(&mut harness, dropper), harness.holding(courier).to_vec());

    harness.tell(library, &Publish { blob: second })?;
    harness.settle();

    let told_ping = relying(KindId::of::<echo::Ping>(), AnsweredWith::NOTHING);
    assert_eq!(reads, [vec![(dropper.seated().id, told_ping)], vec![]], "a read made again asks for nothing");
    assert_eq!(held_before, (vec![held(told_ping, 1)], vec![(dropper.seated().id, told_ping)]));
    assert_eq!(relied_on(&mut harness, dropper), vec![], "released as the courier moved");
    assert_eq!(harness.holding(courier), []);
    assert_eq!(version(&mut harness, dropper)?, Some(2), "the dropper moved with its reader");
    assert_eq!(errors(&mut harness, dropper), Vec::<String>::new());

    Ok(())
}

#[test]
fn a_reliance_a_guest_got_by_reading_is_released_as_it_ends() -> Result<(), Unheard> {
    // Catches a reliance a guest's read took that outlives the guest, which would keep its target from ever moving off a
    // kind no live actor holds a reference for.
    let (mut harness, second) = droppers()?;
    let (library, courier, dropper) =
        (harness.root::<Library>(), harness.root::<echo::Courier>(), dropper(&mut harness, 1));
    delivered(&mut harness, unproven(dropper))?;
    let while_read = relied_on(&mut harness, dropper);

    harness.tell(courier, &echo::Shut)?;
    harness.settle();
    let once_ended = relied_on(&mut harness, dropper);
    harness.tell(library, &Publish { blob: second })?;
    harness.settle();

    let told_ping = relying(KindId::of::<echo::Ping>(), AnsweredWith::NOTHING);
    assert_eq!(while_read, vec![held(told_ping, 1)]);
    assert_eq!(once_ended, vec![]);
    assert_eq!(version(&mut harness, dropper)?, Some(2), "the dropper no live actor relies on moved");
    assert_eq!(errors(&mut harness, dropper), Vec::<String>::new());

    Ok(())
}

#[test]
fn a_native_child_a_guest_begins_holds_what_reading_its_config_proved_until_it_ends() -> Result<(), Unheard> {
    // Catches a native child of a guest whose config's references are read unproven, so it holds a reference with no
    // reliance; and a reliance its read took that outlives it, or is held by its parent, whose own proof would then be
    // counted twice.
    let (mut harness, _) = droppers()?;
    let (dispatcher, dropper) = (harness.root::<echo::Dispatcher>(), dropper(&mut harness, 1));
    harness.tell(dispatcher, &echo::Dispatch)?;
    harness.settle();
    let Ok(path) = root_path::<echo::Dispatcher>().child(&PathSegment::new(echo::Herald::NAME, &0_u64)) else {
        panic!("a herald's path is two deep");
    };
    let Some(herald) = Table::resolve(harness.host().engine().table(), &path) else {
        panic!("the dispatcher spawned its herald");
    };
    let herald = ActorRef::<echo::Herald>::found(herald);
    let held_by_both = relied_on(&mut harness, dropper);
    let herald_holds = harness.holding(herald).to_vec();

    harness.tell(herald, &echo::Shut)?;
    harness.settle();

    let told_ping = relying(KindId::of::<echo::Ping>(), AnsweredWith::NOTHING);
    assert_eq!(herald_holds, [(dropper.seated().id, told_ping)]);
    assert_eq!(held_by_both, vec![held(told_ping, 2)], "the dispatcher's cast and the herald's read each hold it");
    assert_eq!(relied_on(&mut harness, dropper), vec![held(told_ping, 1)]);

    Ok(())
}

#[test]
fn a_guest_reading_a_reference_to_a_sibling_stood_up_before_it_in_the_turn_holds_what_its_read_proved()
-> Result<(), Unheard> {
    // Catches a guest's read, as it begins, of a reference to an actor its spawner's turn stood up before it, which the
    // table holds only once the step's stands are folded, taken as one to an actor that has ended: the reader would hold
    // the reference relying on nothing.
    let (mut harness, second) = droppers()?;
    harness.add_root::<Founder>(&(), Founder { code: second })?;
    harness.settle();
    let founder = harness.root::<Founder>();

    harness.tell(founder, &Found)?;
    harness.settle();

    let table = harness.host().engine().table();
    let child = |name| root_path::<Founder>().child(&PathSegment::new(name, &())).ok();
    let echo = child(echo::Echo::NAME).and_then(|path| Table::resolve(table, &path));
    let messenger = child(echo::Messenger::NAME).and_then(|path| Table::resolve(table, &path));
    let (Some(echo), Some(messenger)) = (echo, messenger) else {
        panic!("the founder stood up its echo and its messenger");
    };
    let (echo, messenger) = (ActorRef::<echo::Echo>::found(echo), ActorRef::<echo::Messenger>::found(messenger));

    let told_ping = relying(KindId::of::<echo::Ping>(), AnsweredWith::NOTHING);
    assert_eq!(harness.holding(messenger), [(echo.seated().id, told_ping)]);
    assert_eq!(relied_on(&mut harness, echo), vec![held(told_ping, 2)], "the founder's cast and the read each hold it");

    Ok(())
}

/// The child of the dispatcher at `segment`, once the dispatcher has stood it up.
fn dispatched<A>(harness: &mut Harness<Bench>, segment: &PathSegment) -> ActorRef<A> {
    let Ok(path) = root_path::<echo::Dispatcher>().child(segment) else {
        panic!("a dispatcher's child's path is two deep");
    };
    let Some(seated) = Table::resolve(harness.host().engine().table(), &path) else {
        panic!("the dispatcher stood up its child at {path}");
    };

    ActorRef::found(seated)
}

/// The segment of the dispatcher's dropper, and of its herald, each under the key nought.
fn under_nought<K: Kind>() -> PathSegment {
    PathSegment::new(K::NAME, &0_u64)
}

#[test]
fn a_native_child_a_guest_begins_holds_what_its_read_of_a_sibling_stood_up_before_it_in_the_call_proved()
-> Result<(), Unheard> {
    // Catches a native child's read, as a guest's call begins it, of a reference to a sibling the call stood up before
    // it, which its host learns the type of only from the call's records, taken as one to an actor that has ended: the
    // child would hold the reference relying on nothing, and the sibling would move off the kind under it. The call is
    // in the publish's own step, once the publish's check has read the table, which holds neither of them yet.
    let (mut harness, second) = droppers()?;
    let (library, dispatcher) = (harness.root::<Library>(), harness.root::<echo::Dispatcher>());

    harness.tell(dispatcher, &echo::DispatchBeside)?;
    harness.tell(library, &Publish { blob: second })?;
    harness.settle();
    let dropper = dispatched::<echo::Dropper>(&mut harness, &under_nought::<echo::Dropper>());
    let herald = dispatched::<echo::Herald>(&mut harness, &under_nought::<echo::Herald>());
    let (holds, relied) = (harness.holding(herald).to_vec(), relied_on(&mut harness, dropper));

    let told_ping = relying(KindId::of::<echo::Ping>(), AnsweredWith::NOTHING);
    let Ok(herald_path) = root_path::<echo::Dispatcher>().child(&under_nought::<echo::Herald>()) else {
        panic!("a herald's path is two deep");
    };
    assert_eq!(holds, [(dropper.seated().id, told_ping)]);
    assert_eq!(relied, vec![held(told_ping, 1)], "the herald's read alone holds it");
    assert_eq!(version(&mut harness, dropper)?, Some(1), "the dropper its herald relies on for pings stays");
    assert_eq!(errors(&mut harness, dropper), vec![parked_by(&herald_path)]);

    Ok(())
}

#[test]
fn a_child_of_another_blob_a_guest_begins_holds_what_its_read_of_a_sibling_stood_up_before_it_in_the_call_proved()
-> Result<(), Unheard> {
    // Catches a guest child of other code's read, as a guest's call begins it apart, of a reference to a sibling the
    // call stood up before it, taken as one to an actor that has ended, or held by another actor than the child.
    let (mut harness, second) = droppers()?;
    let dispatcher = harness.root::<echo::Dispatcher>();
    harness.tell(dispatcher, &echo::SendBeside { code: second })?;
    harness.settle();

    let dropper = dispatched::<echo::Dropper>(&mut harness, &under_nought::<echo::Dropper>());
    let messenger = dispatched::<echo::Messenger>(&mut harness, &PathSegment::new(echo::Messenger::NAME, &()));
    let told_ping = relying(KindId::of::<echo::Ping>(), AnsweredWith::NOTHING);
    assert_eq!(harness.holding(messenger), [(dropper.seated().id, told_ping)]);
    assert_eq!(relied_on(&mut harness, dropper), vec![held(told_ping, 1)]);

    Ok(())
}

#[test]
fn a_read_of_a_sibling_whose_type_does_not_keep_its_protocol_fails_the_turn_that_stood_both_up() -> Result<(), Unheard>
{
    // Catches a read taken as kept while its host did not know its actor's type that is never held to it once the
    // call's records name the type: a herald would stand holding a reference to a messenger, proven for pings, which a
    // messenger does not take.
    let (mut harness, _) = droppers()?;
    let dispatcher = harness.root::<echo::Dispatcher>();
    let Ok(false_rely) = Fault::new(&FalseRely) else {
        panic!("a false reliance's reason writes");
    };

    harness.tell(dispatcher, &echo::DispatchAstray)?;
    let turned = harness.settle_turns();

    let Ok(herald_path) = root_path::<echo::Dispatcher>().child(&under_nought::<echo::Herald>()) else {
        panic!("a herald's path is two deep");
    };
    assert_eq!(outcomes(&turned, dispatcher), vec![Err(false_rely)]);
    assert_eq!(Table::resolve(harness.host().engine().table(), &herald_path), None, "no herald stood up");

    Ok(())
}

/// The peer's module, built alone: guests of a kind outside the group of a publish of the echo's builds.
const ECHO_PEER: &[u8] = include_bytes!(env!("AETHEREAL_GUEST_ECHO_PEER"));

/// An engine of one part with no fused hops running guests: a dropper under the key 1 made from the echo, a peer under
/// the key 1 made from the peer's module for the dropper, and a library holding the engine's publisher, each a root,
/// and a harness over it: with the peer and the dropper, the echo's second build, and a second blob of the peer's
/// module, which its peers move onto.
struct Peered {
    harness: Harness<Bench>,
    peer: ActorRef<echo::Peer>,
    dropper: ActorRef<echo::Dropper>,
    library: ActorRef<Library>,
    second: Bytes,
    peers: Bytes,
}

/// The [`Peered`] program.
fn peered() -> Result<Peered, Unheard> {
    let mut engine =
        Engine::new(NonZeroUsize::MIN, 1024, 1 << 20, 1 << 23, 0).with_guests(Arc::new(Runtime::default())).ready();
    let put = [ECHO, ECHO_V2, ECHO_PEER, ECHO_PEER].map(|bytes| engine.put_code(bytes.to_vec()));
    let [Ok(first), Ok(second), Ok(peer), Ok(peers)] = put else {
        panic!("the echo guest's builds are fit to run");
    };
    engine.add_root_from::<echo::Dropper>(&first, &1, &echo::MoverConfig { holds: false })?;
    engine.add_root_from::<echo::Peer>(&peer, &1, &echo::RelyingOn { at: dropper_path(1) })?;
    let Ok(publisher) = engine.publisher() else {
        panic!("the engine hands out its publisher once");
    };
    engine.add_root::<Library>(&(), Shelves { publisher })?;
    let mut harness = Harness::bare(engine)?;
    let (dropper, library) = (dropper(&mut harness, 1), harness.root::<Library>());
    let path = ActorPath::from_root(&PathSegment::new(echo::Peer::NAME, &1_u64));
    let Some(seated) = Table::resolve(harness.host().engine().table(), &path) else {
        panic!("the program has a peer under 1");
    };

    Ok(Peered { harness, peer: ActorRef::found(seated), dropper, library, second, peers })
}

#[test]
fn a_reliance_a_moved_guest_no_longer_holds_is_released_and_a_publish_that_drops_its_kind_goes_ahead()
-> Result<(), Unheard> {
    // Catches a guest that moves onto new code still counted on for what its old code proved and its new state does
    // not hold: the peer's cast of the dropper for pings left nothing in its state, so once the peer has moved nothing
    // it holds proves the dropper takes pings, and a publish of the dropper's second version, which does not, would be
    // refused for a holder that holds nothing. And the table's copy of the peer's set left as it was, which a later
    // check would tally it by.
    let Peered { mut harness, peer, dropper, library, second, peers } = peered()?;
    harness.tell(peer, &echo::Rely)?;
    harness.settle();
    let while_held = relied_on(&mut harness, dropper);

    harness.tell(library, &Publish { blob: peers })?;
    harness.settle();
    let once_moved = (relied_on(&mut harness, dropper), harness.holding(peer).to_vec());
    harness.tell(library, &Publish { blob: second })?;
    harness.settle();

    let told_ping = relying(KindId::of::<echo::Ping>(), AnsweredWith::NOTHING);
    assert_eq!(while_held, vec![held(told_ping, 1)]);
    assert_eq!(once_moved, (vec![], vec![]), "released as the peer moved");
    assert_eq!(version(&mut harness, dropper)?, Some(2), "the dropper no live actor relies on moved");
    Ok(())
}

#[test]
fn a_reliance_a_moved_guest_holds_only_in_the_context_of_an_ask_still_out_is_kept() -> Result<(), Unheard> {
    // Catches a holder set rebuilt from the new state alone: the peer's ask of the dropper keeps a reference proven for
    // pings in its context, which its new code is handed with the answer, so the dropper must still take pings, and a
    // publish of its second version would go ahead under it. And one left as the old code made it, which would keep the
    // peer's proof for probes, which nothing it holds still makes.
    let Peered { mut harness, peer, dropper, library, second, peers } = peered()?;
    harness.tell(peer, &echo::Inquire)?;
    harness.tell(library, &Publish { blob: peers })?;
    harness.step();
    let once_moved = relied_on(&mut harness, dropper);
    harness.tell(library, &Publish { blob: second })?;
    harness.settle();

    let told_ping = relying(KindId::of::<echo::Ping>(), AnsweredWith::NOTHING);
    let ping = (dropper.seated().id, told_ping);
    assert_eq!(once_moved, vec![held(told_ping, 1)], "the probe's reliance released, the context's kept");
    assert_eq!(harness.holding(peer), [ping]);
    assert_eq!(version(&mut harness, dropper)?, Some(1), "the publish is refused while the peer holds it");
    Ok(())
}
