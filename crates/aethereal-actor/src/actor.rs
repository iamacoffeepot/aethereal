//! An actor: the calls the engine makes of it (ADR-0009, ADR-0013).

use crate::{
    Actors, Beginning, Cancels, Chain, ChildOf, Children, Closing, Declared, DeclaredRef, Depends, Due, Ending, Fault,
    HandledList, Holds, Instances, Item, Puts, Seated, Seats, Spawns, Table, Tie, TurnMode, Turning, Within,
};
use aethereal_data::{Decode, Encode, Kind, Plain};
use alloc::boxed::Box;
use core::any::Any;

/// An actor: a kind that is its own state, made from a config, handed what it must react to one item at a time,
/// and ended once (ADR-0009).
///
/// What an actor handles is a tuple of the things it has a
/// [`Handles`](crate::Handles) impl for, and what it reaches by typed path a
/// tuple of the actor types it depends on (ADR-0013, ADR-0059). Each send is
/// checked where it is written. A handler changes its own state and nothing else:
/// everything it wants of the engine it asks for through its turn, and nothing
/// it asks for happens during the turn.
///
/// An actor is `Send`: a native host may run it on any of its workers, one turn at a time (ADR-0011).
pub trait Actor: ChildOf + Encode<Within> + Decode<Within> + Send + Sized + 'static {
    /// What the actor is made from, [`NoConfig`] for nothing. It crosses from the actor that spawns this one.
    type Config: Kind + Encode<Actors> + Decode<Actors>;
    /// What the actor handles: kinds of mail, [`Ended`](crate::Ended) when it watches, and
    /// [`Others`](crate::Others) when it falls back. Items from one source come in the order that source caused
    /// them, so an actor handles what another sent it before it is shown that the other has ended.
    type Handles: HandledList<Self>;
    /// The actor types it reaches by typed path, as it begins, in a handler, or as it ends: a tuple of them, `()` for
    /// none. A typed path builds as a target when its root is the root of one of them (ADR-0059).
    type Depends: Depends;
    /// The actor types it spawns: a list of them, `()` for none. A spawn builds only for a type it lists, and the
    /// program's build check follows the list from each root, so what a child reaches is checked however deep it is
    /// spawned (ADR-0059).
    type Spawns: Spawns;
    /// The color of its turns: [`SyncTurn`](crate::SyncTurn), run inside the steps, or
    /// [`Blocking`](crate::Blocking), run apart from them on a snapshot of the step and folded into a later one
    /// (ADR-0072). Every handler of it takes a turn of this color. `#[actor]` writes it: `Blocking` under
    /// `#[actor(blocking)]`, and `SyncTurn` otherwise.
    type Mode: TurnMode;

    /// The most nanoseconds one of its blocking turns may run before the engine asks it to stop and, whatever it then
    /// returns, ends it: none for no deadline, and for every sync actor, whose turns the steps time (ADR-0072).
    /// `#[actor(blocking, deadline_millis = …)]` writes it.
    const DEADLINE_NANOS: Option<u64> = None;

    /// Makes the actor from `config`. It runs inside the turn of the parent that spawns it.
    fn begin(config: Self::Config, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault>;

    /// The actor's closing turn. It runs once, and the actor ends whatever it returns.
    fn end(self, turn: &mut Ending<'_, Self>) -> Result<(), Fault>;
}

/// The config of an actor made from nothing (ADR-0059).
///
/// `#[actor]` writes it as the [`Actor::Config`] of a `begin` that takes none. Whoever spawns such an actor hands it
/// this, and a root made from it has a section of settings with no fields (ADR-0028).
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.actor.no_config")]
#[settings]
pub struct NoConfig;

/// An actor the engine runs without naming its type: its items prepared in batches, then taken a turn at a time
/// (ADR-0009, ADR-0015).
///
/// **What it does.** For each batch of an actor's items, the engine calls [`Self::prepare`] once, showing it the
/// items, when [`Self::prepares`] says it computes ahead, then [`Self::turn`] for each of them in order, and routes what each turn asked for before it asks for the
/// next. [`Self::end`] runs the closing turn, which belongs to no batch.
///
/// **Why it is two calls.** The engine decides what follows a turn one item at a time: it routes the turn's mail,
/// fuses its first send, and ends the actor at a turn that fails or closes it (ADR-0011, ADR-0013). So it takes turns
/// one at a time. But an actor can be costly to enter: a guest's code runs in its instance, and every call into it
/// pays for the crossing (ADR-0015). So the actor is shown what is coming first, and may compute the turns of the
/// whole batch at once, ahead of being asked for them, or each when it is asked for.
///
/// **What the engine gives.** An implementation may rely on each of these:
///
/// 1. Every turn belongs to the batch prepared last. Once a batch is prepared, the actor is called for nothing but
///    the turns of it until the batch is done: no other `prepare`, and no `end`.
/// 2. Turns are asked for in the order `prepare` showed their items, each item once, and `turn` is handed the item
///    itself.
/// 3. Every prepared item's turn is asked for, unless one of the actor's own turns fails or asks to close it: then no
///    turn after that one is asked for, in this batch or any other. Nothing else cuts a batch short: the engine looks
///    at the clock for the actor's slice only between batches.
/// 4. A batch holds at least one item. A hop is a batch of one (ADR-0013).
///
/// **How to use it.** Only the engine calls these. An actor written in Rust implements [`Actor`], and every `Actor`
/// is a `Runs` that computes each turn when it is asked for, so it needs nothing more. A host implements `Runs` for
/// code the engine cannot see, as a guest's host does. One that computes ahead:
///
/// - computes in `prepare`, and hands each turn back from `turn`, into the [`Turning`] it is given. Everything a turn
///   asks of the engine is asked there. `prepare` asks nothing, but it is lent what a turn's code reads: the table
///   as the batch's turns see it, the children the actor has made, and the seats its children are given, so a turn
///   computed there is answered as it would be in its own turn. By (1) nothing changes them between the two, but the
///   batch's own turns, whose children the host keeps track of itself.
/// - hands each child it stood up in `prepare` to the engine in the turn that stood it up, and gives back, in a turn
///   of the batch, each seat it took and gave no child.
/// - stops computing after the first turn that fails or closes the actor, since by (3) no later turn is asked for,
///   and a turn computed but never asked for would have changed the actor for an item the engine did not run.
///
/// Code that runs in an instance, as a guest's does, owns none: it takes the instance it wants from the
/// [`Instances`] its part lends it in each [`Preparing`] and [`Turning`], and loads it there when the part has none
/// yet. The part's other actors of the same code take the same instance (ADR-0015).
pub trait Runs: Any + Send {
    /// What the actor's type declares (ADR-0013).
    fn declared(&self) -> DeclaredRef;

    /// Whether it computes its turns ahead, in [`Self::prepare`]: the engine reads it once, as the actor is seated, and
    /// shows a batch only to an actor that does.
    fn prepares(&self) -> bool;

    /// Shown the items of its next batch, in the order their turns will be asked for, before the first of them.
    ///
    /// The actor may compute all of their turns here, or leave each until [`Self::turn`] asks for it.
    fn prepare(&mut self, preparing: Preparing<'_>);

    /// The turn of `item`, the next of the batch prepared last: what the turn asks for goes into `turning`, and it
    /// answers with how the turn ended.
    ///
    /// An actor that computed the turn in [`Self::prepare`] hands it back here; one that did not computes it now.
    fn turn(&mut self, item: Item<'_>, turning: Turning<'_>) -> Result<(), Fault>;

    /// The actor's closing turn, which takes the actor.
    fn end(self: Box<Self>, closing: Closing<'_>) -> Result<(), Fault>;

    /// Drops this actor without running its closing turn, releasing any state and blob pins it holds in `instances`
    /// (ADR-0075). Native actors whose state lives inside `self` need no extra cleanup beyond dropping `self`.
    fn discard(self: Box<Self>, _instances: &mut Instances) {}

    /// What the engine reaches of it to move it onto its kind's head with its publish's group, between steps: none for
    /// code that never moves, as a native actor's is the program's own (ADR-0009, ADR-0054).
    #[cfg(feature = "std")]
    fn moving(&mut self) -> Option<&mut dyn crate::Moving> {
        None
    }

    /// Visits each blob pin currently held in this actor's own state, with multiplicity, so a blocking actor's
    /// stand-in knows which blobs its state already pins at birth or after a code upgrade (ADR-0014, ADR-0072).
    #[cfg(feature = "std")]
    fn state_pins(&self, _instances: &mut Instances, _visit: &mut dyn FnMut(crate::BlobId)) {}
}

/// The items of a batch, as [`Runs::prepare`] is shown them: as many as the engine takes turns of between two looks at
/// the clock, or fewer when fewer are waiting, and at least one (ADR-0011, ADR-0015).
pub trait Batch {
    /// Shows `visit` each of its items, in the order their turns will be asked for.
    fn each(&self, visit: &mut dyn FnMut(Peeked<'_>));
}

/// A batch as the engine opens it for an actor to prepare, before its first turn: its items, and the instances of the
/// actor's part, lent for the call (ADR-0015). What [`Runs::prepare`] is given, as a [`Turning`] is what
/// [`Runs::turn`] is.
pub struct Preparing<'a> {
    batch: &'a dyn Batch,
    instances: &'a mut Instances,
    reads: Reads<'a>,
    /// How many pieces of mail the actor had sent before the batch's first turn, and jobs it had run, which its turns
    /// count on from (ADR-0012, ADR-0018).
    sent: u64,
    /// What asks the batch's turn to stop: a blocking turn's, and none for a sync batch, whose path never reads it
    /// (ADR-0072).
    cancel: Option<&'a dyn Cancels>,
}

/// What a batch's turns read of the engine, the seats their children are given, and where the blobs they put go,
/// lent to [`Runs::prepare`] so a turn computed ahead is answered as it would be in its own turn (ADR-0015).
pub struct Reads<'a> {
    /// The table, as the batch's turns read it.
    pub table: &'a dyn Table,
    /// The children the actor has made.
    pub made: &'a dyn Children,
    /// The seats the batch's children are given.
    pub seats: &'a mut Seats,
    /// The puts of the worker, which a blob a turn computed ahead puts, or a child it spawns puts, goes into.
    pub puts: &'a mut Puts,
    /// What the actor holds of resources, which a child of other code a turn computed ahead spawns may be handed in
    /// its config (ADR-0010).
    pub holds: Holds<'a>,
    /// The most bytes of buffers each actor keeps, which a buffer a child begun apart drops unput is kept under
    /// (ADR-0042).
    pub most_kept_bytes: usize,
}

impl<'a> Preparing<'a> {
    /// The preparing of `batch`, by an actor lent its part's `instances` and what its turns read, `reads`, which had
    /// sent `sent` pieces of mail and jobs before it: for the engine.
    #[must_use]
    pub const fn new(batch: &'a dyn Batch, instances: &'a mut Instances, reads: Reads<'a>, sent: u64) -> Self {
        Self { batch, instances, reads, sent, cancel: None }
    }

    /// The same preparing, of a blocking turn's batch of one, which `cancel` asks to stop (ADR-0072).
    #[must_use]
    pub const fn cancelled_by(self, cancel: &'a dyn Cancels) -> Self {
        Self { cancel: Some(cancel), ..self }
    }

    /// What asks the batch's turn to stop: none for a sync batch. A host that runs the batch's code where it can stop it
    /// apart from the code, as one that traps a guest's instance, registers that stop with it, and answers its code's
    /// look at whether it was asked from it (ADR-0072).
    #[must_use]
    pub const fn cancels(&self) -> Option<&'a dyn Cancels> {
        self.cancel
    }

    /// Shows `visit` each item of the batch, in the order their turns will be asked for.
    pub fn each(&self, visit: &mut dyn FnMut(Peeked<'_>)) {
        self.batch.each(visit);
    }

    /// The batch, the instances of the part, what the batch's turns read, and how many pieces of mail and jobs the
    /// actor had sent before it, as a host prepares it: for code that runs in an instance, which it takes from them
    /// while it hands the batch's items in, and answers the reads of.
    #[must_use]
    pub fn hosted(self) -> (&'a dyn Batch, &'a mut Instances, Reads<'a>, u64) {
        (self.batch, self.instances, self.reads, self.sent)
    }
}

/// An item of a batch, looked at before its turn: what it is, who it comes from, where it stands in its chain, and what
/// it is to a request. Its mail says where the references in its bytes lie, for a host that hands them to code that
/// takes pins of its own (ADR-0014).
pub struct Peeked<'a> {
    pub item: Item<'a>,
    pub source: Seated,
    pub chain: Chain,
    /// What the item is to a request: one its turn answers, now or by holding it (ADR-0017).
    pub tie: Tie,
    /// When the request the item is stops being waited for: `Never` for an item that is no request (ADR-0041).
    pub due: Due,
}

impl<A: Actor> Runs for A {
    fn declared(&self) -> DeclaredRef {
        DeclaredRef::from_static(Declared::of::<A>())
    }

    /// An `Actor` computes each turn when it is asked for, so it is never shown a batch.
    fn prepares(&self) -> bool {
        false
    }

    fn prepare(&mut self, _: Preparing<'_>) {}

    fn turn(&mut self, item: Item<'_>, turning: Turning<'_>) -> Result<(), Fault> {
        A::Handles::dispatch(self, item, turning, Declared::of::<A>())
    }

    fn end(self: Box<Self>, closing: Closing<'_>) -> Result<(), Fault> {
        Actor::end(*self, &mut closing.declaring::<A>())
    }

    #[cfg(feature = "std")]
    fn state_pins(&self, _: &mut Instances, visit: &mut dyn FnMut(crate::BlobId)) {
        if let Ok(written) = crate::Written::of(self) {
            for pin in written.pins() {
                visit(pin.id());
            }
        }
    }
}
