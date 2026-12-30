//! Guests' blocking actors (ADR-0072): each runs its turns apart from the steps, in a wasmtime instance of its own, kept
//! from turn to turn; its host traps that instance as its turn is asked to stop, by its parent, its deadline, or its
//! engine going, so a guest that never looks whether to stop is stopped all the same; and it moves onto its kind's head
//! between its turns, its publish's group waiting while one is in flight (ADR-0054).
//!
//! The echo guest makes the blocking actors: a grinder, which sums rounds and spins for good when told to, a hasty
//! grinder whose type sets a deadline, a warden, the sync parent of a grinder, and a turncoat, sync in the echo's first
//! build and blocking in its second.
#![cfg(not(target_arch = "wasm32"))]

use aethereal_actor::{
    ActorName, ActorRef, Answered, Beginning, Bytes, Ended, Fault, How, Origin, Services, Standing, Turn, Unanswered,
    WaitsOn, actor,
};
use aethereal_chassis_headless::guest::Runtime;
use aethereal_chassis_headless::{Headless, Runners};
use aethereal_data::{Bound, KindId, Plain};
use aethereal_guest_echo as echo;
use aethereal_substrate::Engine;
use aethereal_substrate::harness::{Bench, Harness, Steps, Unheard};
use std::num::NonZeroUsize;
use std::sync::Arc;

/// The echo guest the build script built.
const ECHO: &[u8] = include_bytes!(env!("AETHEREAL_GUEST_ECHO"));

/// The echo guest's second build, with its `echo_v2` cfg: the second version of the guests the tests move.
const ECHO_V2: &[u8] = include_bytes!(env!("AETHEREAL_GUEST_ECHO_V2"));

/// What a minder is made from: the blob its grinder is spawned from.
#[derive(Bound)]
#[kind(name = "aether.test.minding")]
struct Minding {
    code: Bytes,
}

/// A word to a minder to stop its grinder's turn in flight.
#[derive(Plain)]
#[kind(name = "aether.test.stop")]
struct Stop;

/// A question to a minder: how has its grinder ended, if it has?
#[derive(Plain)]
#[kind(name = "aether.test.how_ended")]
struct HowEnded;

/// What a minder answers how its grinder ended with: the kind of the fault it failed with, oldest first.
#[derive(Debug, PartialEq, Eq, Plain)]
#[kind(name = "aether.test.endings")]
struct Endings {
    faults: Vec<KindId>,
}

/// A native parent of a guest's blocking grinder, which it spawns from the blob it is made with and watches, and whose
/// turn in flight it stops when it is told to (ADR-0072).
#[derive(Bound)]
#[kind(name = "aether.test.minder")]
struct Minder {
    grinder: ActorRef<echo::Grinder>,
    faults: Vec<KindId>,
}

#[actor(spawns(echo::Grinder))]
impl Minder {
    fn begin(minding: Minding, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        let Ok(grinder) = turn.spawn_from::<echo::Grinder>(Origin::Blob(&minding.code), &(), &echo::GrinderConfig)
        else {
            return Err(Fault::new(&Stop)?);
        };
        turn.watch(grinder);

        Ok(Self { grinder, faults: Vec::new() })
    }

    #[tell]
    fn stop(&mut self, _: Stop, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        turn.interrupt(self.grinder)?;

        Ok(())
    }

    #[ended]
    fn ended(&mut self, ended: Ended) -> Result<(), Fault> {
        if let How::Failed(fault) = ended.how() {
            self.faults.push(fault.kind());
        }

        Ok(())
    }

    #[request]
    fn how_ended(&mut self, _: HowEnded) -> Result<Endings, Fault> {
        Ok(Endings { faults: self.faults.clone() })
    }
}

/// An engine on one part that runs guests with wasmtime, the echo put into it as code, and its first build's sync echo
/// made a root from it, a sibling of the blocking guests on the same wasmtime engine.
fn engine_with_echo() -> Result<(Engine, Bytes), Unheard> {
    let mut engine =
        Engine::new(NonZeroUsize::MIN, 1024, 1 << 20, 1 << 23, 0).with_guests(Arc::new(Runtime::default())).ready();
    let Ok(code) = engine.put_code(ECHO.to_vec()) else {
        panic!("the echo guest is fit to run");
    };
    engine.add_root_from::<echo::Echo>(&code, &(), &echo::EchoConfig)?;

    Ok((engine, code))
}

/// A harness over a headless host on one worker, whose blocking turns run on a crew of one thread: so a turn that
/// never ended would hold the crew, and a later blocking turn would never run.
fn on_the_crew(mut engine: Engine) -> Result<Harness<Headless>, Unheard> {
    Runners::new(NonZeroUsize::MIN, Arc::new(Services::none())).run_for(&mut engine);

    Harness::over(Headless::new(engine, NonZeroUsize::MIN))
}

/// Waits until `actor`'s turn is in flight on the crew.
fn in_flight<A>(harness: &mut Harness<Headless>, actor: ActorRef<A>) -> Result<(), Unheard> {
    harness.wait_until(|harness| {
        let flights = Steps::engine(harness.host()).blocking_in_flight();

        Ok(flights.iter().any(|flight| flight.seat == actor.seated()).then_some(()))
    })
}

/// The number the echo answers a ping of `n` with, asked through `harness`, or why it did not answer.
fn ping<H: Steps>(
    harness: &mut Harness<H>,
    echo: ActorRef<echo::Echo>,
    n: u64,
) -> Result<Result<u64, Unanswered>, Unheard> {
    let asked = harness.ask(echo, &echo::Ping { n })?;

    harness.answer(asked).map(|answered| match answered {
        Answered::Yes(pong) => Ok(pong.n),
        Answered::No(why) => Err(why),
    })
}

/// What a grinder answers `rounds` rounds of work with, once its turn has been pumped, on a bench whose blocking turns
/// the test runs.
fn grind(
    harness: &mut Harness<Bench>,
    grinder: ActorRef<echo::Grinder>,
    rounds: u64,
) -> Result<Answered<echo::Ground>, Unheard> {
    let asked = harness.ask(grinder, &echo::Grind { rounds })?;
    harness.settle_blocking();

    harness.answer(asked)
}

#[test]
fn a_guest_s_blocking_turn_runs_apart_from_the_steps_in_an_instance_that_keeps_its_state() -> Result<(), Unheard> {
    // Catches a guest's blocking turn run inside the step its item came in, so a sync guest's answer waits for it; one
    // run in its part's instance, or in a fresh instance each turn, so what it summed is lost between turns; and the
    // call out its code reads its stop through left unlinked, or answering that it was asked to stop when it was not,
    // so its loop stops at once.
    let (mut engine, code) = engine_with_echo()?;
    engine.add_root_from::<echo::Grinder>(&code, &(), &echo::GrinderConfig)?;
    let mut harness = Harness::bare(engine)?;
    let (grinder, echo) = (harness.root::<echo::Grinder>(), harness.root::<echo::Echo>());

    let first = harness.ask(grinder, &echo::Grind { rounds: 1_000 })?;
    harness.settle();
    let in_flight = harness.host().engine().blocking_in_flight().len();
    let while_away = ping(&mut harness, echo, 7)?;
    harness.settle_blocking();
    let first = harness.answer(first)?;
    let second = grind(&mut harness, grinder, 24)?;

    assert_eq!(in_flight, 1, "the grinder's turn is away");
    assert_eq!(while_away, Ok(7), "the sync echo answers while it is away");
    let ground = |grinds, rounds| Answered::Yes(echo::Ground { version: 1, grinds, rounds, cancelled: false });
    assert_eq!((first, second), (ground(1, 1_000), ground(2, 1_024)), "its state is kept from turn to turn");
    Ok(())
}

#[test]
fn a_spinning_guest_its_parent_interrupts_is_trapped_ends_and_frees_its_thread() -> Result<(), Unheard> {
    // Catches a stop that only sets the flag a guest's code never reads, so it spins on and holds the crew's one thread
    // for good; a trap told apart from no other, so the guest is not ended as stopped; its requests, in flight and
    // queued, left waiting rather than answered as ended; and a stop that moves the engine's epoch and traps every
    // store on it, the sibling sync guest's among them.
    let (mut engine, code) = engine_with_echo()?;
    engine.add_root_from::<echo::Grinder>(&code, &(), &echo::GrinderConfig)?;
    let mut harness = on_the_crew(engine)?;
    harness.add_root::<Minder>(&(), Minding { code })?;
    let (minder, sibling, echo) = (harness.root::<Minder>(), harness.root::<echo::Grinder>(), harness.root());
    let grinder = harness.state(minder)?.grinder;
    let spun = harness.ask(grinder, &echo::Spin)?;
    in_flight(&mut harness, grinder)?;
    let queued = harness.ask(grinder, &echo::Grind { rounds: 1 })?;
    let while_spinning = ping(&mut harness, echo, 3)?;

    harness.tell(minder, &Stop)?;
    let (spun, queued) = (harness.answer(spun)?, harness.answer(queued)?);
    let ended = harness.ask(minder, &HowEnded)?;
    let ended = harness.answer(ended)?;
    let after = ping(&mut harness, echo, 4)?;
    let freed = harness.ask(sibling, &echo::Grind { rounds: 5 })?;
    let freed = harness.answer(freed)?;

    assert_eq!(while_spinning, Ok(3), "the sibling answers while the grinder spins");
    assert!(matches!(spun, Answered::No(Unanswered::Ended)), "its request in flight is answered as ended");
    assert!(matches!(queued, Answered::No(Unanswered::Ended)), "its queued request is answered as ended");
    let stopped = Endings { faults: vec![KindId::of::<aethereal_actor::Cancelled>()] };
    assert_eq!(ended, Answered::Yes(stopped), "it ended as its host stopped it");
    assert_eq!(after, Ok(4), "the sibling answers once it is stopped");
    let ground = echo::Ground { version: 1, grinds: 1, rounds: 5, cancelled: false };
    assert_eq!(freed, Answered::Yes(ground), "the crew's one thread is free for the next blocking turn");
    Ok(())
}

#[test]
fn a_spinning_guest_past_its_deadline_is_trapped_ends_and_frees_its_thread() -> Result<(), Unheard> {
    // Catches a deadline that ends the actor but leaves its code spinning on the crew's one thread, so no blocking
    // turn runs again; and its request left waiting rather than answered as ended.
    let (mut engine, code) = engine_with_echo()?;
    engine.add_root_from::<echo::Hasty>(&code, &(), &echo::GrinderConfig)?;
    engine.add_root_from::<echo::Grinder>(&code, &(), &echo::GrinderConfig)?;
    let mut harness = on_the_crew(engine)?;
    let (hasty, grinder) = (harness.root::<echo::Hasty>(), harness.root::<echo::Grinder>());

    let spun = harness.ask(hasty, &echo::Spin)?;
    let spun = harness.answer(spun)?;
    let freed = harness.ask(grinder, &echo::Grind { rounds: 2 })?;
    let freed = harness.answer(freed)?;

    assert!(matches!(spun, Answered::No(Unanswered::Ended)), "its request is answered as ended");
    let ground = echo::Ground { version: 1, grinds: 1, rounds: 2, cancelled: false };
    assert_eq!(freed, Answered::Yes(ground), "the crew's one thread is free for the next blocking turn");
    Ok(())
}

#[test]
fn an_engine_dropped_while_a_guest_spins_stops_it_and_its_host_goes() -> Result<(), Unheard> {
    // Catches an engine that goes without stopping a turn in flight, whose crew then waits on a thread that spins for
    // good as it is dropped: the test would never end.
    let (mut engine, code) = engine_with_echo()?;
    engine.add_root_from::<echo::Grinder>(&code, &(), &echo::GrinderConfig)?;
    let mut harness = on_the_crew(engine)?;
    let grinder = harness.root::<echo::Grinder>();
    let _spun = harness.ask(grinder, &echo::Spin)?;
    in_flight(&mut harness, grinder)?;

    drop(harness);

    Ok(())
}

/// The grinder `warden` stood up beneath itself, as it answers when it is asked.
fn guarded<H: Steps>(
    harness: &mut Harness<H>,
    warden: ActorRef<echo::Warden>,
) -> Result<ActorRef<echo::Grinder>, Unheard> {
    let asked = harness.ask(warden, &echo::FindGrinder)?;
    match harness.answer(asked)? {
        Answered::Yes(echo::Guarded { grinder }) => Ok(grinder),
        Answered::No(why) => panic!("the warden lives, and answers: {why:?}"),
    }
}

#[test]
fn a_guest_that_interrupts_its_blocking_child_ends_it_and_lives_on() -> Result<(), Unheard> {
    // Catches a guest's `turn.interrupt` its host refuses as mail the child does not list, which ends the guest and
    // everything it was asked; one let through that stops nothing, so the child spins on and holds the crew's one
    // thread; and a guest ended as it interrupts a child that has ended already.
    let (mut engine, code) = engine_with_echo()?;
    engine.add_root_from::<echo::Warden>(&code, &(), &echo::GrinderConfig)?;
    engine.add_root_from::<echo::Grinder>(&code, &(), &echo::GrinderConfig)?;
    let mut harness = on_the_crew(engine)?;
    let (warden, sibling) = (harness.root::<echo::Warden>(), harness.root::<echo::Grinder>());
    let grinder = guarded(&mut harness, warden)?;
    let spun = harness.ask(grinder, &echo::Spin)?;
    in_flight(&mut harness, grinder)?;

    harness.tell(warden, &echo::Halt { grinder })?;
    let spun = harness.answer(spun)?;
    let freed = harness.ask(sibling, &echo::Grind { rounds: 6 })?;
    let freed = harness.answer(freed)?;
    harness.tell(warden, &echo::Halt { grinder })?;
    let still_guarded = guarded(&mut harness, warden)?;

    assert!(matches!(spun, Answered::No(Unanswered::Ended)), "the request in flight is answered as ended");
    let ground = echo::Ground { version: 1, grinds: 1, rounds: 6, cancelled: false };
    assert_eq!(freed, Answered::Yes(ground), "the crew's one thread is free for the next blocking turn");
    assert_eq!(still_guarded.seated(), grinder.seated(), "the warden is the one that stood the grinder up");
    Ok(())
}

#[test]
fn a_guest_that_interrupts_a_blocking_actor_not_its_child_stops_nothing_and_lives_on() -> Result<(), Unheard> {
    // Catches a guest that stops another actor's child, which only its parent may; and one ended for asking, where a
    // native actor's ask is dropped with a warning (ADR-0072).
    let (mut engine, code) = engine_with_echo()?;
    engine.add_root_from::<echo::Warden>(&code, &(), &echo::GrinderConfig)?;
    engine.add_root_from::<echo::Grinder>(&code, &(), &echo::GrinderConfig)?;
    let mut harness = Harness::bare(engine)?;
    let (warden, stranger) = (harness.root::<echo::Warden>(), harness.root::<echo::Grinder>());
    let own = guarded(&mut harness, warden)?;
    let away = harness.ask(stranger, &echo::Grind { rounds: 8 })?;
    harness.settle();

    harness.tell(warden, &echo::Halt { grinder: stranger })?;
    harness.settle();
    let cancelled: Vec<bool> =
        harness.host().engine().blocking_in_flight().iter().map(|flight| flight.cancelled).collect();
    harness.settle_blocking();
    let ground = harness.answer(away)?;
    let still_guarded = guarded(&mut harness, warden)?;

    assert_eq!(cancelled, [false], "a stranger's interrupt stops nothing");
    let expected = echo::Ground { version: 1, grinds: 1, rounds: 8, cancelled: false };
    assert_eq!(ground, Answered::Yes(expected), "its turn in flight answers");
    assert_eq!(still_guarded.seated(), own.seated(), "the warden lives on");
    Ok(())
}

/// What a library is made from: the engine's one publisher.
#[derive(Bound)]
#[kind(name = "aether.test.shelves")]
struct Shelves {
    publisher: aethereal_actor::Given<aethereal_actor::Publisher>,
}

/// A word to the library to publish `blob`, a group of one, as the head of every kind it makes.
#[derive(Bound)]
#[kind(name = "aether.test.publish")]
struct Publish {
    blob: Bytes,
}

/// A native root that holds the engine's publisher and publishes what it is told to.
#[derive(Bound)]
#[kind(name = "aether.test.library")]
struct Library {
    publisher: aethereal_actor::Handle<aethereal_actor::Publisher>,
}

#[actor]
impl Library {
    fn begin(shelves: Shelves, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        Ok(Self { publisher: turn.take(shelves.publisher)? })
    }

    #[tell]
    fn publish(&mut self, publish: Publish, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Ok(_) = turn.publish(&self.publisher, &[publish.blob]) else {
            return Err(Fault::new(&Stop)?);
        };

        Ok(())
    }
}

/// A bench a move is tested on: its harness, a guest root, the library, and the echo's second build put as code.
struct Publishing<A> {
    harness: Harness<Bench>,
    guest: ActorRef<A>,
    library: ActorRef<Library>,
    second: Bytes,
}

/// A bench whose engine runs guests, with the echo's first build put as code and the guest root `A` made from it, the
/// library, and the echo's second build put as code.
fn publishing<A>() -> Result<Publishing<A>, Unheard>
where
    A: aethereal_actor::Root + aethereal_actor::Actor<Key = (), Config = echo::GrinderConfig>,
{
    let (mut engine, code) = engine_with_echo()?;
    let Ok(second) = engine.put_code(ECHO_V2.to_vec()) else {
        panic!("the echo guest's second build is fit to run");
    };
    engine.add_root_from::<A>(&code, &(), &echo::GrinderConfig)?;
    let Ok(publisher) = engine.publisher() else {
        panic!("the engine hands out its publisher once");
    };
    engine.add_root::<Library>(&(), Shelves { publisher })?;
    let mut harness = Harness::bare(engine)?;
    let (guest, library) = (harness.root::<A>(), harness.root::<Library>());

    Ok(Publishing { harness, guest, library, second })
}

/// Where the engine records the group of the publish numbered `publish`: the guest of it named, and where it stands.
fn group_standing(harness: &mut Harness<Bench>, publish: u64) -> Option<(ActorName, Standing)> {
    let found = harness.host().engine().moves();
    let group = found.behind.into_iter().find(|behind| behind.publish == publish)?;

    Some((group.actor, group.standing))
}

/// The name the engine records `actor` by.
fn name_of<A>(harness: &mut Harness<Bench>, actor: ActorRef<A>) -> ActorName {
    let Some(path) = harness.host().engine().table().name(actor.seated().id) else {
        panic!("the guest is live");
    };

    ActorName::Path(path)
}

#[test]
fn a_blocking_guest_published_onto_while_its_turn_is_away_moves_once_the_turn_lands() -> Result<(), Unheard> {
    // Catches a group that moves a blocking guest whose state is away with its turn, or never looks at it, so it runs
    // its old code for good; one recorded as waiting on no one, or on another guest; and a move made in its part's
    // instances rather than its own, which loses what it summed, or leaves its next turn on its old code.
    let Publishing { mut harness, guest: grinder, library, second } = publishing::<echo::Grinder>()?;
    let away = harness.ask(grinder, &echo::Grind { rounds: 10 })?;
    harness.settle();

    harness.tell(library, &Publish { blob: second })?;
    harness.settle();
    let while_away = group_standing(&mut harness, 1);
    harness.settle_blocking();
    let landed = harness.answer(away)?;
    let once_landed = group_standing(&mut harness, 1);
    let next = grind(&mut harness, grinder, 5)?;

    let waits_on = name_of(&mut harness, grinder);
    let standing =
        while_away.map(|(on, standing)| (on, matches!(standing, Standing::Waiting { on: WaitsOn::Later, .. })));
    assert_eq!(standing, Some((waits_on, true)), "its group waits on it while its turn is away");
    let ground = |version, grinds, rounds| Answered::Yes(echo::Ground { version, grinds, rounds, cancelled: false });
    assert_eq!(landed, ground(1, 1, 10), "the turn away ran its old code");
    assert_eq!(once_landed, None, "its group moved once the turn landed");
    assert_eq!(next, ground(2, 2, 15), "its next turn runs its new code on the state it kept");
    Ok(())
}

#[test]
fn a_guest_whose_new_code_changes_its_color_is_parked_on_its_old_code() -> Result<(), Unheard> {
    // Catches a sync guest moved onto blocking code in its seat, where nothing runs it apart from the steps, so its
    // seat and its code disagree on how it runs; and a refusal that ends it rather than leaving it on its old code.
    let Publishing { mut harness, guest: turncoat, library, second } = publishing::<echo::Turncoat>()?;

    harness.tell(library, &Publish { blob: second })?;
    harness.settle();
    let parked = group_standing(&mut harness, 1);
    let asked = harness.ask(turncoat, &echo::Allegiance)?;
    let still = harness.answer(asked)?;

    let reason = parked.and_then(|(_, standing)| match standing {
        Standing::Parked { reason } => Some(reason),
        Standing::Waiting { .. } => None,
    });
    let changed = reason.as_deref().is_some_and(|reason| reason.starts_with("blocking mode changed"));
    assert!(changed, "its group is parked as its color changed: {reason:?}");
    assert_eq!(still, Answered::Yes(echo::Version { version: 1 }), "it runs its old code");
    Ok(())
}

#[test]
fn a_blocking_guest_reads_blobs_held_in_state_across_turns_and_across_a_code_upgrade() -> Result<(), Unheard> {
    // Catches a blocking guest whose state blobs from begin, mail, or turn.put are missing from later snapshots,
    // dropped across a live upgrade commit, or leaked after being cleared.
    let (mut engine, code) = engine_with_echo()?;
    let Ok(second) = engine.put_code(ECHO_V2.to_vec()) else {
        panic!("the echo guest second build is fit to run");
    };
    let begin_bytes = b"guest begin blob";
    let mail_bytes = b"guest mail blob";
    let put_bytes = vec![0x5a; 48];
    let Ok(initial) = engine.put_blob(begin_bytes.to_vec()) else {
        panic!("begin blob fits in budget");
    };
    engine.add_root_from::<echo::Vault>(&code, &(), &echo::VaultConfig { initial })?;
    let Ok(publisher) = engine.publisher() else {
        panic!("the engine hands out its publisher once");
    };
    engine.add_root::<Library>(&(), Shelves { publisher })?;
    let mut harness = Harness::bare(engine)?;
    let (vault, library) = (harness.root::<echo::Vault>(), harness.root::<Library>());

    // Turn 1: read blob stored during begin() (Lives::Out::carried -> state_pins at seat).
    let read_one = harness.ask(vault, &echo::VaultRead)?;
    harness.settle_blocking();
    assert_eq!(
        harness.answer(read_one)?,
        Answered::Yes(echo::VaultContents {
            version: 1,
            initial: Some(aethereal_data::Digest::of(begin_bytes)),
            incoming: None,
            put_blob: None,
        }),
        "blocking guest reads blob pinned at begin()"
    );

    // Turn 2: stash blob from mail + turn.put a new blob; queue Turn 3 behind it so pending put path runs too.
    let incoming = harness.put(mail_bytes.to_vec())?;
    let stash = harness.ask(vault, &echo::VaultStash { incoming, put_byte: 0x5a, put_len: 48 })?;
    harness.settle();
    let read_queued = harness.ask(vault, &echo::VaultRead)?;
    harness.settle_blocking();
    let expected_v1 = Answered::Yes(echo::VaultContents {
        version: 1,
        initial: Some(aethereal_data::Digest::of(begin_bytes)),
        incoming: Some(aethereal_data::Digest::of(mail_bytes)),
        put_blob: Some(aethereal_data::Digest::of(&put_bytes)),
    });
    assert_eq!(harness.answer(stash)?, expected_v1, "stash turn reads all three blobs");
    assert_eq!(harness.answer(read_queued)?, expected_v1, "queued turn reads all three held blobs");

    // Upgrade guest from v1 -> v2 while holding all three blobs, then read them again.
    harness.tell(library, &Publish { blob: second })?;
    harness.settle();
    let read_v2 = harness.ask(vault, &echo::VaultRead)?;
    harness.settle_blocking();
    assert_eq!(
        harness.answer(read_v2)?,
        Answered::Yes(echo::VaultContents {
            version: 2,
            initial: Some(aethereal_data::Digest::of(begin_bytes)),
            incoming: Some(aethereal_data::Digest::of(mail_bytes)),
            put_blob: Some(aethereal_data::Digest::of(&put_bytes)),
        }),
        "upgraded blocking guest still reads all three held blobs"
    );

    // Clear all held blobs and verify blob count drops by all three.
    let (held_before, _) = harness.host().engine().blobs_held();
    let clear = harness.ask(vault, &echo::VaultClear)?;
    harness.settle_blocking();
    assert_eq!(
        harness.answer(clear)?,
        Answered::Yes(echo::VaultContents { version: 2, initial: None, incoming: None, put_blob: None })
    );
    harness.settle();
    let (held_after, _) = harness.host().engine().blobs_held();
    assert_eq!(held_before.saturating_sub(held_after), 3, "clearing releases all three blobs held by the guest");

    Ok(())
}
