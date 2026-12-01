//! A publish's group (ADR-0054): the echo's two builds and the peer's module, a third build of the echo's crate that
//! makes the peer alone, published by a library root. A group moves the head of every kind its modules make under one
//! number, and is refused while a guest behind a head it moves is relied on, for what its type's new code does not
//! keep, by a live holder outside it: a peer, a guest of a kind the group does not make, or a native holder, which is
//! never in a group. What the library was answered it answers in typed mail, and the heads are read in the engine's.
#![cfg(not(target_arch = "wasm32"))]

use aethereal_actor::{
    ActorRef, Answered, Beginning, BlobId, Bytes, Dependent, Fault, Given, Guests, Handle, ProtocolRef, Publisher,
    Refused, Table, Turn, actor,
};
use aethereal_chassis_headless::guest::Runtime;
use aethereal_data::{ActorPath, Bound, Kind, KindId, KindName, PathSegment, Plain};
use aethereal_guest_echo as echo;
use aethereal_substrate::Engine;
use aethereal_substrate::harness::{Askable, Bench, Harness, Steps, Unheard};
use std::num::NonZeroUsize;
use std::sync::Arc;

/// The echo guest the build script built.
const ECHO: &[u8] = include_bytes!(env!("AETHEREAL_GUEST_ECHO"));

/// The echo guest's second build, whose dropper takes no pings and whose tallier answers a tally with a report, is
/// told a score, and answers a mark with a pong.
const ECHO_V2: &[u8] = include_bytes!(env!("AETHEREAL_GUEST_ECHO_V2"));

/// The build of the echo's crate that makes the peer alone.
const ECHO_PEER: &[u8] = include_bytes!(env!("AETHEREAL_GUEST_ECHO_PEER"));

/// What the library is made from: the engine's one publisher.
#[derive(Bound)]
#[kind(name = "aether.test.shelves")]
struct Shelves {
    publisher: Given<Publisher>,
}

/// A request to the library to publish `blobs` as one group.
#[derive(Bound)]
#[kind(name = "aether.test.publish_group")]
struct PublishGroup {
    blobs: Vec<Bytes>,
}

/// What the library was answered as it published a group.
#[derive(Debug, PartialEq, Eq, Plain)]
#[kind(name = "aether.test.group_published")]
enum GroupPublished {
    /// It was published, under this number.
    Numbered { number: u64 },
    /// Two of its modules make the kind of this name.
    Twice { kind: KindName },
    /// Live actors outside it rely on guests it moves for what their new code does not keep.
    Dependents { holders: Vec<Depending> },
    /// Anything else, which these tests never expect.
    Other,
}

/// An actor that keeps a group from being published, as [`Dependent`] names it: its path, and its kinds.
#[derive(Debug, PartialEq, Eq, Plain)]
struct Depending {
    holder: ActorPath,
    kinds: Vec<KindId>,
}

impl From<Dependent> for Depending {
    fn from(dependent: Dependent) -> Self {
        Self { holder: dependent.holder, kinds: dependent.kinds }
    }
}

/// A native root that holds the engine's publisher and publishes the groups it is asked to.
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

    #[request]
    fn publish_group(&mut self, group: PublishGroup, turn: &mut Turn<'_, Self>) -> Result<GroupPublished, Fault> {
        let published = match turn.publish(&self.publisher, &group.blobs) {
            Ok(number) => GroupPublished::Numbered { number },
            Err(Refused::Twice(kind)) => GroupPublished::Twice { kind },
            Err(Refused::Dependents(dependents)) => {
                GroupPublished::Dependents { holders: dependents.into_iter().map(Depending::from).collect() }
            }
            Err(_) => GroupPublished::Other,
        };

        Ok(published)
    }
}

/// A word to a holder to prove the actor at `at`, by a cast to `through`.
#[derive(Plain)]
#[kind(name = "aether.test.hold")]
struct Hold {
    at: ActorPath,
    through: Through,
}

/// A protocol a holder casts to.
#[derive(Plain)]
enum Through {
    /// The tuple `(Ping,)`: a ping, told.
    Pings,
    /// [`echo::Tallies`]: a tally, answered with a pong.
    Tallies,
    /// [`echo::Scores`]: a score, answered with a pong.
    Scores,
    /// The tuple `(Mark,)`: a mark, told.
    Marks,
}

/// A word to a holder to close.
#[derive(Plain)]
#[kind(name = "aether.test.close")]
struct Close;

/// A native root that proves the actor each word to it names, and closes when told: what it proved it holds until it
/// ends.
#[derive(Plain)]
#[kind(name = "aether.test.holder")]
struct Holder;

#[actor]
impl Holder {
    fn begin(holder: Self) -> Result<Self, Fault> {
        Ok(holder)
    }

    #[tell]
    fn hold(&mut self, hold: Hold, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Some(found) = turn.resolve(&hold.at) else {
            return Ok(());
        };
        let _ = match hold.through {
            Through::Pings => turn.cast::<(echo::Ping,)>(found).is_some(),
            Through::Tallies => turn.cast::<echo::Tallies>(found).is_some(),
            Through::Scores => turn.cast::<echo::Scores>(found).is_some(),
            Through::Marks => turn.cast::<(echo::Mark,)>(found).is_some(),
        };

        Ok(())
    }

    #[tell]
    fn close(&mut self, _: Close, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        turn.close();

        Ok(())
    }
}

/// The modules a program holds as code: the echo's two builds and the peer's.
struct Modules {
    first: Bytes,
    second: Bytes,
    peer: Bytes,
}

/// An engine of one part that runs guests with wasmtime, with the echo's builds and the peer's put as code, before any
/// root is made.
fn engine() -> (Engine, Modules) {
    let guests = Arc::new(Runtime::default()) as Arc<dyn Guests>;
    let mut engine = Engine::new(NonZeroUsize::MIN, 1024, 1 << 20, 1 << 23, 0).with_guests(guests).ready();
    let put = [ECHO, ECHO_V2, ECHO_PEER].map(|bytes| engine.put_code(bytes.to_vec()));
    let [Ok(first), Ok(second), Ok(peer)] = put else {
        panic!("the echo's builds and the peer's are fit to run");
    };

    (engine, Modules { first, second, peer })
}

/// A harness over `engine`, with the library made in it, holding the engine's publisher.
fn harness(mut engine: Engine) -> Result<Harness<Bench>, Unheard> {
    let Ok(publisher) = engine.publisher() else {
        panic!("the engine hands out its publisher once");
    };
    engine.add_root::<Library>(&(), Shelves { publisher })?;

    Harness::bare(engine)
}

/// What the library is answered as it publishes `blobs` as one group.
fn publish(harness: &mut Harness<Bench>, blobs: &[&Bytes]) -> Result<GroupPublished, Unheard> {
    let library = harness.root::<Library>();
    let blobs = blobs.iter().copied().cloned().collect();
    let asked = harness.ask(library, &PublishGroup { blobs })?;
    let published = match harness.answer(asked)? {
        Answered::Yes(published) => published,
        Answered::No(why) => panic!("the library answers each publish: {why:?}"),
    };

    Ok(published)
}

/// The blob and the publish number of the head of the kind `kind`, as of the last step.
fn head(harness: &mut Harness<Bench>, kind: &KindName) -> Option<(BlobId, u64)> {
    harness.host().engine().head(kind).map(|head| (head.blob().id(), head.number()))
}

/// The path of the root of the type `K` under `key`.
fn root_path<K: Kind>(key: u64) -> ActorPath {
    ActorPath::from_root(&PathSegment::new(K::NAME, &key))
}

/// The path of the root singleton of the type `K`.
fn singleton_path<K: Kind>() -> ActorPath {
    ActorPath::from_root(&PathSegment::new(K::NAME, &()))
}

/// The live actor of the type `A` at `path`.
fn found<A>(harness: &mut Harness<Bench>, path: &ActorPath) -> ActorRef<A> {
    let Some(seated) = Table::resolve(harness.host().engine().table(), path) else {
        panic!("the program has an actor at {path}");
    };

    ActorRef::found(seated)
}

/// Has the peer under `key` rely on the dropper under 1 for pings: by a cast, or by reading a reference to it in a word
/// it is asked to deliver.
fn rely(harness: &mut Harness<Bench>, key: u64, by: Relied) -> Result<(), Unheard> {
    let peer = found::<echo::Peer>(harness, &root_path::<echo::Peer>(key));
    match by {
        Relied::Cast => {
            harness.tell(peer, &echo::Rely)?;
            harness.settle();
        }
        Relied::Read => {
            let dropper = found::<echo::Dropper>(harness, &root_path::<echo::Dropper>(1));
            let asked = harness.ask(peer, &echo::Deliver { to: ProtocolRef::found(dropper.seated()) })?;
            harness.answer(asked)?;
        }
    }

    Ok(())
}

/// How a peer comes to rely on the dropper.
#[derive(Clone, Copy)]
enum Relied {
    /// By a cast of its own.
    Cast,
    /// By reading a reference to it that no one proved, as a guest could write one.
    Read,
}

/// A peer under each of `keys`, made from `peer` for the dropper under 1.
fn peers(engine: &mut Engine, peer: &Bytes, keys: &[u64]) -> Result<(), Unheard> {
    for key in keys {
        engine.add_root_from::<echo::Peer>(peer, key, &echo::RelyingOn { at: root_path::<echo::Dropper>(1) })?;
    }

    Ok(())
}

/// The dropper under 1, of the code `code`.
fn dropper(engine: &mut Engine, code: &Bytes) -> Result<(), Unheard> {
    engine.add_root_from::<echo::Dropper>(code, &1, &echo::MoverConfig { holds: false })?;

    Ok(())
}

/// The version of the code that answered a probe of `guest`, once it has, or none when it did not answer.
fn probed<A>(harness: &mut Harness<Bench>, guest: ActorRef<A>) -> Result<Option<u64>, Unheard>
where
    ActorRef<A>: Askable<echo::Probe, Answer = echo::Report>,
{
    let asked = harness.ask(guest, &echo::Probe)?;
    let version = match harness.answer(asked)? {
        Answered::Yes(report) => Some(report.version),
        Answered::No(_) => None,
    };

    Ok(version)
}

/// That the actor at `holder` relies, for `kinds`, on a guest a group moves, and keeps it from being published.
fn depending(holder: ActorPath, kinds: &[KindId]) -> Depending {
    Depending { holder, kinds: kinds.to_vec() }
}

#[test]
fn a_group_moves_the_head_of_every_kind_its_modules_make_under_one_number() -> Result<(), Unheard> {
    // Catches a group numbered once for each kind or each blob, and a blob of the group whose kinds do not move.
    let (mut engine, Modules { first, second, peer }) = engine();
    dropper(&mut engine, &first)?;
    peers(&mut engine, &peer, &[1])?;
    let mut harness = harness(engine)?;

    let published = publish(&mut harness, &[&second, &peer])?;
    harness.settle();

    assert_eq!(published, GroupPublished::Numbered { number: 1 });
    let heads = [echo::Dropper::NAME, echo::Mover::NAME, echo::Peer::NAME].map(|kind| head(&mut harness, &kind));
    let expected = [Some((second.id(), 1)), Some((second.id(), 1)), Some((peer.id(), 1))];
    assert_eq!(heads, expected, "every kind of each module of the group, under its one number");
    Ok(())
}

#[test]
fn a_group_of_two_modules_that_make_one_kind_is_refused_and_moves_no_head() -> Result<(), Unheard> {
    // Catches one of two modules that make a kind chosen as its head over the other, and a refused group that moves
    // the heads of the kinds only one of them makes.
    let (engine, Modules { first, second, .. }) = engine();
    let mut harness = harness(engine)?;

    let published = publish(&mut harness, &[&first, &second])?;
    harness.settle();

    assert_eq!(published, GroupPublished::Twice { kind: echo::Echo::NAME });
    assert_eq!(head(&mut harness, &echo::Echo::NAME), None);
    Ok(())
}

#[test]
fn a_holder_outside_the_group_that_relies_on_a_kind_it_drops_refuses_it_naming_the_holder_and_the_kind()
-> Result<(), Unheard> {
    // Catches a reliance a holder outside the group took by a cast, or by reading a reference from mail, left out of
    // the check, so a guest would move off a kind a live actor holds a reference proven for; a refusal that names a
    // module, or a guest relied on, rather than each holder; and a refused group that moves a head.
    let (mut engine, Modules { first, second, peer }) = engine();
    dropper(&mut engine, &first)?;
    peers(&mut engine, &peer, &[1, 2])?;
    let mut harness = harness(engine)?;
    rely(&mut harness, 1, Relied::Cast)?;
    rely(&mut harness, 2, Relied::Read)?;

    let refused = publish(&mut harness, &[&second])?;
    harness.settle();

    let pings = [KindId::of::<echo::Ping>()];
    let holders = [1, 2].map(|key| depending(root_path::<echo::Peer>(key), &pings)).into();
    assert_eq!(refused, GroupPublished::Dependents { holders });
    assert_eq!(head(&mut harness, &echo::Dropper::NAME), None);
    Ok(())
}

#[test]
fn holders_inside_the_group_that_rely_on_a_kind_it_drops_neither_refuse_it_nor_park_it() -> Result<(), Unheard> {
    // Catches a check that takes every holder of a reliance for one outside the group, which would refuse a group
    // whose own guests rely on one another, whose references are checked as they move with it, or park it between
    // steps once published: a courier and a relier of a kind the group makes, each behind its new head.
    let (mut engine, Modules { first, second, .. }) = engine();
    dropper(&mut engine, &first)?;
    let at = root_path::<echo::Dropper>(1);
    engine.add_root_from::<echo::Courier>(&first, &(), &echo::EchoConfig)?;
    engine.add_root_from::<echo::Relier>(&first, &(), &echo::RelyingOn { at })?;
    let mut harness = harness(engine)?;
    let (courier, relier) = (harness.root::<echo::Courier>(), harness.root::<echo::Relier>());
    let dropper = found::<echo::Dropper>(&mut harness, &root_path::<echo::Dropper>(1));
    let asked = harness.ask(courier, &echo::Deliver { to: ProtocolRef::found(dropper.seated()) })?;
    harness.answer(asked)?;
    harness.tell(relier, &echo::Prove { by: echo::Proof::Told })?;
    harness.settle();

    let published = publish(&mut harness, &[&second])?;
    harness.settle();
    let version = probed(&mut harness, dropper)?;

    assert_eq!(published, GroupPublished::Numbered { number: 1 });
    assert_eq!(version, Some(2), "the dropper moved, relied on for pings only by guests of its group");
    Ok(())
}

#[test]
fn a_guest_that_already_runs_a_blob_the_group_publishes_is_a_holder_outside_it_and_refuses_it() -> Result<(), Unheard> {
    // Catches a guest of a kind the group makes counted inside it though it runs the blob the group makes that kind's
    // head: it does not move, so nothing checks its references again, and the publish would go through and the move
    // park on it, or, at the move, leave it a reference to a guest that no longer takes what it was proven for.
    let (mut engine, Modules { first, second, peer }) = engine();
    dropper(&mut engine, &first)?;
    peers(&mut engine, &peer, &[1])?;
    let mut harness = harness(engine)?;
    rely(&mut harness, 1, Relied::Cast)?;

    let refused = publish(&mut harness, &[&second, &peer])?;
    harness.settle();

    let holders = vec![depending(root_path::<echo::Peer>(1), &[KindId::of::<echo::Ping>()])];
    assert_eq!(refused, GroupPublished::Dependents { holders }, "the peer, already on its new head");
    assert_eq!(head(&mut harness, &echo::Dropper::NAME), None);
    Ok(())
}

#[test]
fn a_native_holder_refuses_a_group_that_drops_a_kind_it_relies_on_until_it_ends() -> Result<(), Unheard> {
    // Catches a native holder left out of the check, as no group could take it in, and a holder that ended still
    // counted, so a group would wait on it forever.
    let (mut engine, Modules { first, second, .. }) = engine();
    dropper(&mut engine, &first)?;
    engine.add_root::<Holder>(&(), Holder)?;
    let mut harness = harness(engine)?;
    let holder = harness.root::<Holder>();
    harness.tell(holder, &Hold { at: root_path::<echo::Dropper>(1), through: Through::Pings })?;
    harness.settle();

    let refused = publish(&mut harness, &[&second])?;
    harness.tell(holder, &Close)?;
    harness.settle();
    let published = publish(&mut harness, &[&second])?;

    let holders = vec![depending(singleton_path::<Holder>(), &[KindId::of::<echo::Ping>()])];
    assert_eq!(refused, GroupPublished::Dependents { holders });
    assert_eq!(published, GroupPublished::Numbered { number: 1 }, "published once the holder has ended");
    Ok(())
}

#[test]
fn a_holder_that_has_ended_no_longer_refuses_a_group() -> Result<(), Unheard> {
    // Catches a count that loses its holders at the first one's end, or keeps an ended holder's, and a refusal that
    // names a holder that has ended.
    let (mut engine, Modules { first, second, peer }) = engine();
    dropper(&mut engine, &first)?;
    peers(&mut engine, &peer, &[1, 2])?;
    let mut harness = harness(engine)?;
    rely(&mut harness, 1, Relied::Cast)?;
    rely(&mut harness, 2, Relied::Cast)?;
    let (one, other) = [1, 2].map(|key| found::<echo::Peer>(&mut harness, &root_path::<echo::Peer>(key))).into();

    harness.tell(one, &echo::Shut)?;
    harness.settle();
    let refused = publish(&mut harness, &[&second])?;
    harness.tell(other, &echo::Shut)?;
    harness.settle();
    let published = publish(&mut harness, &[&second])?;

    let holders = vec![depending(root_path::<echo::Peer>(2), &[KindId::of::<echo::Ping>()])];
    assert_eq!(refused, GroupPublished::Dependents { holders }, "the peer that lives, alone");
    assert_eq!(published, GroupPublished::Numbered { number: 1 }, "published once both have ended");
    Ok(())
}

/// A harness over a program of the tallier, made from `first`, and a native holder that has proved it through
/// `through`.
fn tallied(engine: Engine, first: &Bytes, through: Through) -> Result<Harness<Bench>, Unheard> {
    let mut engine = engine;
    engine.add_root_from::<echo::Tallier>(first, &(), &echo::MoverConfig { holds: false })?;
    engine.add_root::<Holder>(&(), Holder)?;
    let mut harness = harness(engine)?;
    let holder = harness.root::<Holder>();
    harness.tell(holder, &Hold { at: singleton_path::<echo::Tallier>(), through })?;
    harness.settle();

    Ok(harness)
}

#[test]
fn a_group_whose_new_code_answers_a_kind_with_another_kind_does_not_keep_it() -> Result<(), Unheard> {
    // Catches a check that counts a reliance unkept only when the new code no longer handles its kind, so a holder that
    // relies on the first answer would ask a guest that answers with a kind it does not read.
    let (engine, Modules { first, second, .. }) = engine();
    let mut harness = tallied(engine, &first, Through::Tallies)?;

    let refused = publish(&mut harness, &[&second])?;

    let holders = vec![depending(singleton_path::<Holder>(), &[KindId::of::<echo::Tally>()])];
    assert_eq!(refused, GroupPublished::Dependents { holders });
    Ok(())
}

#[test]
fn a_group_whose_new_code_is_told_a_kind_its_old_code_answered_does_not_keep_it() -> Result<(), Unheard> {
    // Catches a check that takes a handler that answers nothing for one that keeps any answer, so the publish would go
    // through and the move park on the holder, which relies on the answer, after the head had moved.
    let (engine, Modules { first, second, .. }) = engine();
    let mut harness = tallied(engine, &first, Through::Scores)?;

    let refused = publish(&mut harness, &[&second])?;

    let holders = vec![depending(singleton_path::<Holder>(), &[KindId::of::<echo::Score>()])];
    assert_eq!(refused, GroupPublished::Dependents { holders });
    Ok(())
}

#[test]
fn a_group_whose_new_code_answers_a_kind_its_old_code_was_told_keeps_it_and_moves() -> Result<(), Unheard> {
    // Catches a check that counts any change of answer as unkept, so a publish would be refused though the move keeps
    // the holder's reliance: a told reliance asks only that the kind be handled, and a sender that does not await an
    // answer is never handed one it cannot read.
    let (engine, Modules { first, second, .. }) = engine();
    let mut harness = tallied(engine, &first, Through::Marks)?;

    let published = publish(&mut harness, &[&second])?;
    harness.settle();
    let tallier = found::<echo::Tallier>(&mut harness, &singleton_path::<echo::Tallier>());
    let version = probed(&mut harness, tallier)?;

    assert_eq!(published, GroupPublished::Numbered { number: 1 });
    assert_eq!(version, Some(2), "the tallier moved onto its new code, not parked");
    Ok(())
}
