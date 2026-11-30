//! A publish's group (ADR-0054): the echo's two builds and the peer's module, a third build of the echo's crate that
//! makes the peer alone, published by a library root. A group moves the head of every kind its modules make under one
//! number, and is refused while a module outside it with a guest running was built with a kind it drops, or with
//! another layout of a kind its modules are built with. What the library was answered it answers in typed mail, and
//! the heads are read in the engine's.
#![cfg(not(target_arch = "wasm32"))]

use aethereal_actor::{
    Answered, Beginning, BlobHash, BlobId, Bytes, Dependent, Fault, Given, Guests, Handle, Publisher, Refused, Turn,
    actor,
};
use aethereal_chassis_headless::guest::Runtime;
use aethereal_data::{Bound, Kind, KindId, KindName, Plain};
use aethereal_guest_echo as echo;
use aethereal_substrate::Engine;
use aethereal_substrate::harness::{Bench, Harness, Steps, Unheard};
use std::num::NonZeroUsize;
use std::sync::Arc;

/// The echo guest the build script built.
const ECHO: &[u8] = include_bytes!(env!("AETHEREAL_GUEST_ECHO"));

/// The echo guest's second build, whose dropper takes no pings and whose mover, stubborn and breaker change their
/// states' layouts.
const ECHO_V2: &[u8] = include_bytes!(env!("AETHEREAL_GUEST_ECHO_V2"));

/// The build of the echo's crate that makes the peer alone, with the second build's kinds.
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
    /// Modules outside it with guests running depend on it.
    Dependents { modules: Vec<Depending> },
    /// Anything else, which these tests never expect.
    Other,
}

/// A module that depends on a group, as [`Dependent`] names it: the hash of its bytes, and its kinds.
#[derive(Debug, PartialEq, Eq, Plain)]
struct Depending {
    module: [u8; 32],
    kinds: Vec<KindId>,
}

impl From<Dependent> for Depending {
    fn from(dependent: Dependent) -> Self {
        Self { module: dependent.module.bytes(), kinds: dependent.kinds }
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
                GroupPublished::Dependents { modules: dependents.into_iter().map(Depending::from).collect() }
            }
            Err(_) => GroupPublished::Other,
        };

        Ok(published)
    }
}

/// The modules a program holds as code: the echo's two builds and the peer's.
struct Modules {
    first: Bytes,
    second: Bytes,
    peer: Bytes,
}

/// An engine of one part that runs guests with wasmtime, `runtime`, with the echo's builds and the peer's put as code,
/// before any root is made.
fn engine(runtime: &Arc<Runtime>) -> (Engine, Modules) {
    let guests = Arc::clone(runtime) as Arc<dyn Guests>;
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

#[test]
fn a_group_moves_the_head_of_every_kind_its_modules_make_under_one_number() -> Result<(), Unheard> {
    // Catches a group numbered once for each kind or each blob, a blob of the group whose kinds do not move, and a
    // module of the group whose guests run read as one outside it: the peer's, built with the pings the dropper's
    // second build drops, which is in the group with its guest.
    let runtime = Arc::new(Runtime::default());
    let (mut engine, Modules { first, second, peer }) = engine(&runtime);
    let config = echo::MoverConfig { holds: false };
    engine.add_root_from::<echo::Dropper>(&first, &1, &config)?;
    engine.add_root_from::<echo::Peer>(&peer, &(), &config)?;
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
    let runtime = Arc::new(Runtime::default());
    let (engine, Modules { first, second, .. }) = engine(&runtime);
    let mut harness = harness(engine)?;

    let published = publish(&mut harness, &[&first, &second])?;
    harness.settle();

    assert_eq!(published, GroupPublished::Twice { kind: echo::Echo::NAME });
    assert_eq!(head(&mut harness, &echo::Echo::NAME), None);
    Ok(())
}

#[test]
fn a_module_outside_the_group_built_with_a_kind_it_drops_refuses_it_while_its_guests_run() -> Result<(), Unheard> {
    // Catches a group that drops a kind published while a module outside it with a guest running was built with that
    // kind; the module of a guest the group moves named as one outside it, as the echo's first build would be for its
    // dropper; and a module whose guests have ended still refusing it.
    let runtime = Arc::new(Runtime::default());
    let (mut engine, Modules { first, second, peer }) = engine(&runtime);
    let config = echo::MoverConfig { holds: false };
    engine.add_root_from::<echo::Dropper>(&first, &1, &config)?;
    engine.add_root_from::<echo::Peer>(&peer, &(), &config)?;
    let mut harness = harness(engine)?;
    let peer_guest = harness.root::<echo::Peer>();

    let refused = publish(&mut harness, &[&second])?;
    harness.tell(peer_guest, &echo::Shut)?;
    harness.settle();
    let published = publish(&mut harness, &[&second])?;

    let pings = Depending { module: BlobHash::of(ECHO_PEER).bytes(), kinds: vec![KindId::of::<echo::Ping>()] };
    assert_eq!(refused, GroupPublished::Dependents { modules: vec![pings] }, "the peer's module, for pings alone");
    assert_eq!(published, GroupPublished::Numbered { number: 1 }, "published once the peer has ended");
    Ok(())
}

#[test]
fn a_module_outside_the_group_built_with_another_layout_of_a_kind_its_modules_are_built_with_refuses_it()
-> Result<(), Unheard> {
    // Catches a group published while a module outside it with a guest running was built with another layout of a
    // named kind the group's modules are built with, though no guest the group moves runs; and a check that names
    // more of that module's kinds than those whose layouts differ.
    let runtime = Arc::new(Runtime::default());
    let (mut engine, Modules { first, second, peer }) = engine(&runtime);
    engine.add_root_from::<echo::Peer>(&peer, &(), &echo::MoverConfig { holds: false })?;
    let mut harness = harness(engine)?;

    let refused = publish(&mut harness, &[&first])?;

    // The peer was built with the second build's layouts, and those of these kinds' states change in it.
    let changed = [echo::Mover::KEY, echo::Stubborn::KEY, echo::Breaker::KEY];
    let Some(second) = runtime.module(second.id()) else {
        panic!("the echo's second build is a module the runtime holds");
    };
    let mut kinds: Vec<KindId> =
        second.built_with.listed().filter(|(key, _)| changed.contains(key)).map(|(_, id)| id).collect();
    kinds.sort();
    let layouts = Depending { module: BlobHash::of(ECHO_PEER).bytes(), kinds };
    assert_eq!(refused, GroupPublished::Dependents { modules: vec![layouts] });
    Ok(())
}
