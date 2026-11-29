//! What each running guest is relied on for (ADR-0054): every proof made at run time, a cast or a guard proving a
//! sender, relies on the guest it proves for what its protocol takes, by the code that proved it. A native turn's
//! proofs rely as the program, and a guest's as its module; a native actor is relied on for nothing. What each turn
//! asked for is read in the engine's record of its turns, and what each guest is relied on for in its table. A guest
//! moves onto new code only when that code takes what it is relied on for.
#![cfg(not(target_arch = "wasm32"))]

use aethereal_actor::{
    ActorRef, Answered, AnsweredWith, Beginning, Bytes, Entry, ErasedActorRef, FalseRely, Fault, Given, Handle, Level,
    ProtocolRef, Prover, Publisher, Reliance, Relied, Speaks, Table, Turn, actor,
};
use aethereal_chassis_headless::guest::Runtime;
use aethereal_data::{ActorId, ActorPath, Bound, Kind, KindId, PathSegment, Plain};
use aethereal_guest_echo as echo;
use aethereal_substrate::Engine;
use aethereal_substrate::harness::{Bench, Harness, Ran, Steps, Turned, Unheard};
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

/// What the library is made from: the engine's one publisher.
#[derive(Bound)]
#[kind(name = "aether.test.shelves")]
struct Shelves {
    publisher: Given<Publisher>,
}

/// A word to the library to publish `blob` as the head of the dropper's kind.
#[derive(Bound)]
#[kind(name = "aether.test.publish")]
struct Publish {
    blob: Bytes,
}

/// Why the library did not publish: the engine refused it.
#[derive(Plain)]
#[kind(name = "aether.test.unpublished")]
struct Unpublished;

/// A native root that holds the engine's publisher and publishes what it is told to as the dropper's kind's head.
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
        let Ok(_) = turn.publish(&self.publisher, &echo::Dropper::NAME, &publish.blob) else {
            return Err(Fault::new(&Unpublished)?);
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
/// root, and a harness over it: with the echo's code.
fn program(surveyed: ActorPath, relied_on: ActorPath) -> Result<(Harness<Bench>, Bytes), Unheard> {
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

    Ok((Harness::bare(engine)?, code))
}

/// What the actor `actor` refers to is relied on for, as of the last step, when it is a live guest.
///
/// # Panics
///
/// When it is not.
fn relied_on(harness: &mut Harness<Bench>, actor: impl Into<ErasedActorRef>) -> Vec<Reliance> {
    let Relied::Guest(reliances) = harness.relied(actor) else {
        panic!("the actor is a live guest");
    };

    reliances.all().to_vec()
}

/// What the turns of `by` among `turned` asked that a guest be relied on for, with the guest, in the order asked.
fn asked_by<A>(turned: &[Turned], by: ActorRef<A>) -> Vec<(ActorId, Reliance)> {
    let by = by.seated();

    turned.iter().filter(|turn| turn.actor == by).flat_map(|turn| turn.relied.iter().copied()).collect()
}

/// How the turns of `by` among `turned` that handled mail ended, in the order they ran: its closing turn is left out.
fn outcomes<A>(turned: &[Turned], by: ActorRef<A>) -> Vec<Result<(), Fault>> {
    let by = by.seated();
    let handled = turned.iter().filter(|turn| turn.actor == by && !matches!(turn.ran, Ran::Closing));

    handled.map(|turn| turn.outcome.clone()).collect()
}

/// That `kind` is relied on, answered as `answer` says, by `prover`.
const fn reliance(kind: KindId, answer: AnsweredWith, prover: Prover) -> Reliance {
    Reliance { kind, answer, prover }
}

#[test]
fn a_native_cast_of_a_guest_relies_on_it_for_its_protocol_as_the_program() -> Result<(), Unheard> {
    // Catches a cast that writes no reliance, one that loses the answer a named protocol carries for its kind, and one
    // that names a guest's module, or nothing, where the program proved it.
    let (mut harness, _) = program(root_path::<echo::Echo>(), root_path::<Listener>())?;
    let (surveyor, echo) = (harness.root::<Surveyor>(), harness.root::<echo::Echo>());

    harness.tell(surveyor, &Survey { by: echo::Proof::Asked })?;
    let turned = harness.settle_turns();

    let pinged = reliance(KindId::of::<echo::Ping>(), AnsweredWith::Kind(KindId::of::<echo::Pong>()), Prover::Program);
    assert_eq!(asked_by(&turned, surveyor), vec![(echo.id(), pinged)]);
    assert_eq!(relied_on(&mut harness, echo), vec![pinged]);

    Ok(())
}

#[test]
fn a_proof_already_relied_on_asks_for_nothing_and_another_answer_is_kept_beside_it() -> Result<(), Unheard> {
    // Catches a proof that asks for its reliance again each time, which a guest proven every turn would pay for in
    // every turn, and a second proof of a kind by one prover that drops or overwrites the answer of the first.
    let (mut harness, _) = program(root_path::<echo::Echo>(), root_path::<Listener>())?;
    let (surveyor, echo) = (harness.root::<Surveyor>(), harness.root::<echo::Echo>());
    harness.tell(surveyor, &Survey { by: echo::Proof::Asked })?;
    harness.settle();

    harness.tell(surveyor, &Survey { by: echo::Proof::Asked })?;
    let again = harness.settle_turns();
    harness.tell(surveyor, &Survey { by: echo::Proof::Told })?;
    let told = harness.settle_turns();

    let ping = KindId::of::<echo::Ping>();
    let pinged = reliance(ping, AnsweredWith::Kind(KindId::of::<echo::Pong>()), Prover::Program);
    let told_ping = reliance(ping, AnsweredWith::Nothing, Prover::Program);
    assert_eq!(asked_by(&again, surveyor), vec![]);
    assert_eq!(asked_by(&told, surveyor), vec![(echo.id(), told_ping)]);
    assert_eq!(relied_on(&mut harness, echo), vec![told_ping, pinged]);

    Ok(())
}

#[test]
fn a_proof_of_a_native_actor_relies_on_nothing() -> Result<(), Unheard> {
    // Catches a native actor relied on, whose code never moves, which every cast of it would pay an effect for, by a
    // native turn's cast or a guest's.
    let (mut harness, _) = program(root_path::<Listener>(), root_path::<Listener>())?;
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
fn a_guests_cast_and_guard_rely_on_the_guests_they_prove_as_its_module() -> Result<(), Unheard> {
    // Catches a guest's proof that its host writes no reliance for, by a cast or by a guard, and one written as the
    // program's where a module proved it.
    let (mut harness, code) = program(root_path::<Listener>(), root_path::<echo::Timekeeper>())?;
    let (relier, timekeeper) = (harness.root::<echo::Relier>(), harness.root::<echo::Timekeeper>());

    harness.tell(relier, &echo::Prove { by: echo::Proof::Told })?;
    let turned = harness.settle_turns();

    let module = Prover::module(code.id());
    let by_cast = reliance(KindId::of::<echo::Ping>(), AnsweredWith::Nothing, module);
    let by_guard = reliance(KindId::of::<echo::Pong>(), AnsweredWith::Nothing, module);
    assert_eq!(asked_by(&turned, relier), vec![(timekeeper.id(), by_cast)]);
    assert_eq!(asked_by(&turned, timekeeper), vec![(relier.id(), by_guard)]);
    assert_eq!(relied_on(&mut harness, timekeeper), vec![by_cast]);
    assert_eq!(relied_on(&mut harness, relier), vec![by_guard]);

    Ok(())
}

#[test]
fn a_native_guard_relies_on_a_guest_sender_as_the_program() -> Result<(), Unheard> {
    // Catches a guard that proves a guest sender and writes no reliance, and one that names the sender's own module
    // where the receiver's code, the program's, proved it.
    let (mut harness, _) = program(root_path::<Listener>(), root_path::<Listener>())?;
    let (relier, listener) = (harness.root::<echo::Relier>(), harness.root::<Listener>());

    harness.tell(relier, &echo::Prove { by: echo::Proof::Told })?;
    let turned = harness.settle_turns();

    let ponged = reliance(KindId::of::<echo::Pong>(), AnsweredWith::Nothing, Prover::Program);
    assert_eq!(asked_by(&turned, listener), vec![(relier.id(), ponged)]);
    assert_eq!(relied_on(&mut harness, relier), vec![ponged]);

    Ok(())
}

#[test]
fn a_guests_reliances_end_with_it() -> Result<(), Unheard> {
    // Catches reliances kept for a guest that has ended, which a guest seated in its place later would inherit.
    let (mut harness, _) = program(root_path::<echo::Echo>(), root_path::<Listener>())?;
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
    /// The echo's code.
    code: Bytes,
    impostor: ActorRef<echo::Impostor>,
    /// The turns the step ran.
    turned: Vec<Turned>,
}

/// The program, once its impostor has been told to pose as `on` and `kind` say, and the step settled.
fn posed(on: echo::Posed, kind: echo::PosedKind) -> Result<Posed, Unheard> {
    let (mut harness, code) = program(root_path::<Listener>(), root_path::<Listener>())?;
    let impostor = harness.root::<echo::Impostor>();

    harness.tell(impostor, &echo::Pose { on, kind })?;
    let turned = harness.settle_turns();

    Ok(Posed { harness, code, impostor, turned })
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

    let pinged = reliance(KindId::of::<echo::Ping>(), AnsweredWith::Nothing, Prover::module(own.code.id()));
    assert_eq!(outcomes(&other.turned, other.impostor), vec![Err(false_rely.clone())]);
    assert_eq!(asked_by(&other.turned, other.impostor), vec![]);
    assert_eq!(relied_on(&mut other.harness, other_echo), vec![]);
    assert_eq!(outcomes(&unlisted.turned, unlisted.impostor), vec![Err(false_rely)]);
    assert_eq!(asked_by(&unlisted.turned, unlisted.impostor), vec![]);
    assert_eq!(outcomes(&own.turned, own.impostor), vec![Ok(())]);
    assert_eq!(asked_by(&own.turned, own.impostor), vec![(own.impostor.id(), pinged)]);
    assert_eq!(relied_on(&mut own.harness, own.impostor), vec![pinged]);

    Ok(())
}

/// The path of the dropper under `key`.
fn dropper_path(key: u64) -> ActorPath {
    ActorPath::from_root(&PathSegment::new(echo::Dropper::NAME, &key))
}

/// An engine running guests, the echo guest and its second build put in it as code, with a dropper under each of the
/// keys 1 and 2 made from the first, a surveyor made for the first dropper, and a library holding the engine's
/// publisher, each a root, and a harness over it: with the second build.
fn droppers() -> Result<(Harness<Bench>, Bytes), Unheard> {
    let mut engine =
        Engine::new(NonZeroUsize::MIN, 1024, 1 << 20, 1 << 23, 0).with_guests(Arc::new(Runtime::default())).ready();
    let (Ok(first), Ok(second)) = (engine.put_code(ECHO.to_vec()), engine.put_code(ECHO_V2.to_vec())) else {
        panic!("both builds of the echo guest are fit to run");
    };
    let config = echo::MoverConfig { holds: false };
    engine.add_root_from::<echo::Dropper>(&first, &1, &config)?;
    engine.add_root_from::<echo::Dropper>(&first, &2, &config)?;
    engine.add_root::<Surveyor>(&(), Surveyor { at: dropper_path(1) })?;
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

#[test]
fn a_guest_relied_on_for_a_kind_its_new_code_drops_stays_on_its_old_code() -> Result<(), Unheard> {
    // Catches a guest moved onto code that drops a kind a reference to it was proven for, which a cast that finds it
    // relied on for the protocol then does not check, and a move held back for a guest no proof relies on.
    let (mut harness, second) = droppers()?;
    let (surveyor, library) = (harness.root::<Surveyor>(), harness.root::<Library>());
    let (relied, free) = (dropper(&mut harness, 1), dropper(&mut harness, 2));
    harness.tell(surveyor, &Survey { by: echo::Proof::Told })?;
    harness.settle();

    harness.tell(library, &Publish { blob: second })?;
    harness.settle();
    let (relied_version, free_version) = (version(&mut harness, relied)?, version(&mut harness, free)?);

    let told_ping = reliance(KindId::of::<echo::Ping>(), AnsweredWith::Nothing, Prover::Program);
    let refused =
        format!("did not move to publish 1: it is relied on for {told_ping}, which its new code does not take");
    assert_eq!(relied_on(&mut harness, relied), vec![told_ping]);
    assert_eq!(relied_version, Some(1), "the dropper relied on for pings runs its first version");
    assert_eq!(errors(&mut harness, relied), vec![format!("{refused}; parked")]);
    assert_eq!(free_version, Some(2), "the dropper no proof relies on moved");
    assert_eq!(errors(&mut harness, free), Vec::<String>::new());

    Ok(())
}
