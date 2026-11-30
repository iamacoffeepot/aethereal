//! A spawn by name (ADR-0059: `turn.spawn_named`): a parent that lists a named protocol among what it spawns spawns a
//! guest published after it was built by its kind's name, from the kind's head, and holds it by a reference proven for
//! the protocol; the spawn relies on the child for the protocol, held by the parent (ADR-0054). A head whose type does not
//! fit the spawn is refused before any of its code runs. What each spawn was answered the parent keeps in its state,
//! and what the child is relied on for is read in the engine's record of its turns and in its table.
#![cfg(not(target_arch = "wasm32"))]

use aethereal_actor::{
    ActorRef, Answered, AnsweredWith, Beginning, Bytes, Fault, Given, Handle, ProtocolRef, Publisher, Refused,
    Reliance, Relied, Relying, Table, Turn, actor,
};
use aethereal_chassis_headless::guest::Runtime;
use aethereal_data::{ActorId, ActorPath, Bound, Kind, KindId, KindName, PathSegment, Plain};
use aethereal_guest_echo as echo;
use aethereal_substrate::Engine;
use aethereal_substrate::harness::{Bench, Harness, Steps, Turned, Unheard};
use std::num::NonZeroUsize;
use std::sync::Arc;

/// The echo guest the build script built.
const ECHO: &[u8] = include_bytes!(env!("AETHEREAL_GUEST_ECHO"));

/// How a board spawns the kind it is told to: under which protocol, under which key, and configured by which kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
enum Pinning {
    /// Under `Pings`, as a singleton, configured as an echo is.
    Alone,
    /// Under `Pings`, under this key, configured as an echo is.
    Keyed(u64),
    /// Under `Pings`, as a singleton, configured as an adder is.
    AddingBy,
    /// Under `Counts`, as a singleton, configured as an echo is.
    Counted,
    /// Under `Pings`, as a singleton, configured as an echo is, and then, in the same turn, the root echo proven by a
    /// cast to the tuple `(Ping,)`.
    BesideTheRoot,
}

/// A word to a board to spawn a child of the kind `kind` by its name, as `pinning` says.
#[derive(Plain)]
#[kind(name = "aether.test.pin")]
struct Pin {
    kind: KindName,
    pinning: Pinning,
}

/// What a spawn by name was answered, as an actor's state can hold it: [`Refused`] does not encode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
enum Pinned {
    Spawned,
    NoHead,
    Unplaced,
    Nonconforming,
    Config,
    /// Anything else, which these tests never expect.
    Other,
}

impl<T> From<&Result<T, Refused>> for Pinned {
    fn from(answer: &Result<T, Refused>) -> Self {
        match answer {
            Ok(_) => Self::Spawned,
            Err(Refused::NoHead) => Self::NoHead,
            Err(Refused::Unplaced) => Self::Unplaced,
            Err(Refused::Nonconforming) => Self::Nonconforming,
            Err(Refused::Config) => Self::Config,
            Err(_) => Self::Other,
        }
    }
}

/// What a board's ping to the child it spawned keeps: nothing.
#[derive(Plain)]
#[kind(name = "aether.test.pinging")]
struct Pinging;

/// A native root that spawns guests by their kind's name under the protocols an echo is reached through, keeping what
/// each spawn was answered, and asks each child it spawned under `Pings` a ping of seven, keeping each pong it is
/// answered with.
#[derive(Bound)]
#[kind(name = "aether.test.board")]
struct Board {
    pinned: Vec<Pinned>,
    ponged: Vec<u64>,
}

#[actor(spawns(echo::Pings, echo::Counts))]
impl Board {
    fn begin(board: Self) -> Result<Self, Fault> {
        Ok(board)
    }

    #[tell]
    fn pin(&mut self, Pin { kind, pinning }: Pin, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let config = echo::EchoConfig;
        let pinged = match pinning {
            Pinning::Alone => turn.spawn_named::<echo::Pings>(&kind, &(), &config),
            Pinning::Keyed(key) => turn.spawn_named(&kind, &key, &config),
            Pinning::AddingBy => turn.spawn_named(&kind, &(), &echo::AddBy { by: 0, deeper: 0 }),
            Pinning::Counted => {
                let counted = turn.spawn_named::<echo::Counts>(&kind, &(), &config);
                self.pinned.push(Pinned::from(&counted));

                return Ok(());
            }
            Pinning::BesideTheRoot => {
                let pinged = turn.spawn_named::<echo::Pings>(&kind, &(), &config);
                self.pinned.push(Pinned::from(&pinged));
                if let Some(root) = turn.resolve(&ActorPath::from_root(&PathSegment::new(echo::Echo::NAME, &()))) {
                    let _: Option<ProtocolRef<(echo::Ping,)>> = turn.cast(root);
                }

                return Ok(());
            }
        };
        self.pinned.push(Pinned::from(&pinged));
        if let Ok(pinged) = pinged {
            turn.to(pinged).ask(&echo::Ping { n: 7 }, &Pinging)?;
        }

        Ok(())
    }

    #[answer]
    fn pong(&mut self, (answered, _): (Answered<echo::Pong>, Pinging)) -> Result<(), Fault> {
        if let Answered::Yes(pong) = answered {
            self.ponged.push(pong.n);
        }

        Ok(())
    }
}

/// What the library is made from: the engine's one publisher.
#[derive(Bound)]
#[kind(name = "aether.test.shelves")]
struct Shelves {
    publisher: Given<Publisher>,
}

/// A word to the library to publish `blob`, a group of one, as the head of every kind it makes.
#[derive(Bound)]
#[kind(name = "aether.test.publish")]
struct Publish {
    blob: Bytes,
}

/// Why the library did not publish: the engine refused it.
#[derive(Plain)]
#[kind(name = "aether.test.unpublished")]
struct Unpublished;

/// A native root that holds the engine's publisher and publishes what it is told to.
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
        let Ok(_) = turn.publish(&self.publisher, &[publish.blob]) else {
            return Err(Fault::new(&Unpublished)?);
        };

        Ok(())
    }
}

/// An engine running guests, the echo guest put in it as code, with a board, a library, and an echo, each a root, and
/// a harness over it: with the echo's code.
fn program() -> Result<(Harness<Bench>, Bytes), Unheard> {
    let mut engine =
        Engine::new(NonZeroUsize::MIN, 1024, 1 << 20, 1 << 23, 0).with_guests(Arc::new(Runtime::default())).ready();
    let Ok(code) = engine.put_code(ECHO.to_vec()) else {
        panic!("the echo guest is fit to run");
    };
    engine.add_root::<Board>(&(), Board { pinned: Vec::new(), ponged: Vec::new() })?;
    let Ok(publisher) = engine.publisher() else {
        panic!("the engine hands out its publisher once");
    };
    engine.add_root::<Library>(&(), Shelves { publisher })?;
    engine.add_root_from::<echo::Echo>(&code, &(), &echo::EchoConfig)?;

    Ok((Harness::bare(engine)?, code))
}

/// The singleton of the kind `K` beneath the board, when one stands there.
fn pinned<K: Kind>(harness: &mut Harness<Bench>) -> Option<ActorRef<K>> {
    let board = ActorPath::from_root(&PathSegment::new(Board::NAME, &()));
    let Ok(child) = board.child(&PathSegment::new(K::NAME, &())) else {
        panic!("a child stands one segment beneath the board");
    };

    Table::resolve(harness.host().engine().table(), &child).map(ActorRef::found)
}

/// What the actor `actor` refers to is relied on for, as of the last step, when it is a live guest.
///
/// # Panics
///
/// When it is not.
fn relied_on<A>(harness: &mut Harness<Bench>, actor: ActorRef<A>) -> Vec<Reliance> {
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

#[test]
fn a_spawn_by_name_takes_its_kinds_head_and_relies_on_the_child_for_its_protocol() -> Result<(), Unheard> {
    // Catches a spawn by name that does not read the heads view, or is not refused while the kind has none; a reference
    // it answers that does not reach the child, or reaches it with an answer that does not come back; and a spawn that
    // writes no reliance, or loses the answer the protocol carries for its kind.
    let (mut harness, code) = program()?;
    let (board, library) = (harness.root::<Board>(), harness.root::<Library>());
    let pin = || Pin { kind: echo::Echo::NAME, pinning: Pinning::Alone };
    harness.tell(board, &pin())?;
    harness.settle();
    let unpublished = harness.state(board)?.pinned.clone();

    harness.tell(library, &Publish { blob: code })?;
    harness.settle();
    harness.tell(board, &pin())?;
    let turned = harness.settle_turns();

    let Some(echo) = pinned::<echo::Echo>(&mut harness) else {
        panic!("an echo stands beneath the board");
    };
    let pinged = Relying { kind: KindId::of::<echo::Ping>(), answer: AnsweredWith::kind(KindId::of::<echo::Pong>()) };
    assert_eq!(unpublished, vec![Pinned::NoHead]);
    let state = harness.state(board)?;
    assert_eq!(state.pinned, vec![Pinned::NoHead, Pinned::Spawned]);
    assert_eq!(state.ponged, vec![7]);
    assert_eq!(asked_by(&turned, board), vec![(echo.id(), pinged)]);
    assert_eq!(relied_on(&mut harness, echo), vec![Reliance { relying: pinged, holders: 1 }]);

    Ok(())
}

#[test]
fn a_spawn_by_name_whose_head_does_not_fit_is_refused_before_the_child_begins() -> Result<(), Unheard> {
    // Catches a child spawned by name where its parent does not place it, or under a key its type is not keyed by; one
    // whose type takes the protocol's kinds but answers one otherwise than the protocol carries it, which a check of
    // kinds alone would let stand, relied on for an answer its own code does not give; one handed a config of another
    // kind than its type is configured by; and a refused spawn that keeps the key it was refused under.
    let (mut harness, code) = program()?;
    let (board, library) = (harness.root::<Board>(), harness.root::<Library>());
    harness.tell(library, &Publish { blob: code })?;
    harness.settle();

    let refused = [
        (echo::Boomerang::NAME, Pinning::Alone),
        (echo::Echo::NAME, Pinning::Keyed(3)),
        (echo::Echo::NAME, Pinning::Counted),
        (echo::Echo::NAME, Pinning::AddingBy),
    ];
    for (kind, pinning) in refused {
        harness.tell(board, &Pin { kind, pinning })?;
    }
    let turned = harness.settle_turns();
    let stood = pinned::<echo::Echo>(&mut harness).is_some();
    harness.tell(board, &Pin { kind: echo::Echo::NAME, pinning: Pinning::Alone })?;
    harness.settle();

    let expected =
        [Pinned::Unplaced, Pinned::Unplaced, Pinned::Nonconforming, Pinned::Config, Pinned::Spawned].to_vec();
    assert_eq!(harness.state(board)?.pinned, expected);
    assert!(!stood, "no refused echo stands beneath the board");
    assert!(pinned::<echo::Boomerang>(&mut harness).is_none());
    assert_eq!(asked_by(&turned, board), vec![]);

    Ok(())
}

#[test]
fn a_child_spawned_by_name_is_held_through_a_pruning_in_the_turn_that_spawned_it() -> Result<(), Unheard> {
    // Catches a pruning of the parent's set, in the turn that spawned the child, that reads the child as ended because
    // the table, as the step began, does not hold it yet: the parent would let go of what it holds of a child that
    // lives, and the child's count would outlive the parent. The parent's first proof leaves its set at twice what it
    // last kept, none, so its next proof, of the root echo, prunes.
    let (mut harness, code) = program()?;
    let (board, library, root) = (harness.root::<Board>(), harness.root::<Library>(), harness.root::<echo::Echo>());
    harness.tell(library, &Publish { blob: code })?;
    harness.settle();

    harness.tell(board, &Pin { kind: echo::Echo::NAME, pinning: Pinning::BesideTheRoot })?;
    harness.settle();

    let Some(child) = pinned::<echo::Echo>(&mut harness) else {
        panic!("an echo stands beneath the board");
    };
    let pinged = Relying { kind: KindId::of::<echo::Ping>(), answer: AnsweredWith::kind(KindId::of::<echo::Pong>()) };
    let told_ping = Relying { kind: KindId::of::<echo::Ping>(), answer: AnsweredWith::NOTHING };
    assert_eq!(harness.holding(board), [(child.seated().id, pinged), (root.seated().id, told_ping)]);
    assert_eq!(relied_on(&mut harness, child), vec![Reliance { relying: pinged, holders: 1 }]);

    Ok(())
}
