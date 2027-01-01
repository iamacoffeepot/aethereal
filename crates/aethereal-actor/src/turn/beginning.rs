//! What an actor asks of the engine in its `begin` turn (ADR-0009, ADR-0013).

#[cfg(feature = "std")]
use super::PublishedHead;
use super::asked::{Above, Asked};
use super::refused::Refused;
use super::seat::{Owing, Seat, delegate_seat_common, delegate_seat_lookup};
use super::to::{Lives, Toward, Vantage};
use super::{Logger, Mailing};
use crate::Actor;
use crate::{
    ActorRef, Answer, ChildOf, Declared, Due, Ended, ErasedActorRef, Fault, Findable, Given, Handle, Instances, Job,
    JobId, Keeps, Level, Listed, On, ParentOf, Parented, ProtocolRef, Reachable, Receives, Resource, Seated, Stage,
    Table, Time, Unrun, Watchable, What, Within,
};
#[cfg(feature = "std")]
use crate::{BlobId, LiveGuest, Relying};
use crate::{Buffer, Bytes, Pool, Publisher};
#[cfg(feature = "std")]
use aethereal_data::Digest;
#[cfg(feature = "std")]
use aethereal_data::{ActorId, KindName};
use aethereal_data::{ActorPath, Decode, Encode, Kind, KindId, PathSegment};
use alloc::vec::Vec;
use core::fmt;
use core::marker::PhantomData;

/// What an actor asks of the engine in its `begin`: a first turn, which offers less than a turn
/// (ADR-0009, ADR-0013).
///
/// It offers no close: an actor does not end in the turn that makes it. It is handling no mail, so it has no
/// sender to send to.
pub struct Beginning<'a, Me> {
    pub(super) seat: Seat<'a>,
    /// The instances of the actor's part, which a child spawned from a blob begins in (ADR-0015).
    pub(super) instances: &'a mut Instances,
    /// The buffers the actor keeps, which a job it runs that fills buffers is lent from (ADR-0042).
    pub(super) pool: Pool<'a>,
    pub(super) of: PhantomData<fn() -> Me>,
}

impl<'a, Me: Actor> Beginning<'a, Me> {
    /// The `begin` of the root of type `Me` that `me` names, at `path`, reading `table`, adding to `asked`, lent its
    /// part's `instances`, and keeping what it keeps in `keeps`.
    ///
    /// For the engine, which makes a root for the chassis. A child's is made by the turn that spawns it, but for a
    /// guest's, which [`Self::beneath`] makes.
    #[must_use]
    pub fn new(
        me: Seated,
        path: &'a ActorPath,
        table: &'a dyn Table,
        asked: &'a mut Asked,
        instances: &'a mut Instances,
        keeps: Keeps<'a>,
    ) -> Self {
        let declared = Declared::of_ref::<Me>();
        let (keeps, pool, held) = keeps.split(asked.most_kept_bytes);
        let seat = Seat {
            me,
            path,
            above: &Above::CHASSIS,
            table,
            made: &(),
            asked,
            keeps,
            held,
            sent: 0,
            sent_before: 0,
            declared,
            owing: Owing::NOTHING,
            due: Due::Never,
        };

        Self { seat, instances, pool, of: PhantomData }
    }

    /// The `begin` of an actor of type `Me` that `me` names, at `path`, beneath `above`, reading `table`, adding to
    /// `asked`, lent `instances`, and keeping what it keeps in `keeps`: for a guest's library, which begins an actor
    /// its host stood up from the guest's blob, beneath a parent of any code or none, and for a guest's host, which
    /// begins a native child of a guest (ADR-0015).
    #[must_use]
    pub fn beneath(
        me: Seated,
        path: &'a ActorPath,
        above: &'a Above,
        table: &'a dyn Table,
        asked: &'a mut Asked,
        instances: &'a mut Instances,
        keeps: Keeps<'a>,
    ) -> Self {
        let mut beginning = Self::new(me, path, table, asked, instances, keeps);
        beginning.seat.above = above;

        beginning
    }
}

impl<'a, Me> Mailing<'a, Me> for Beginning<'a, Me> {
    fn toward<R: Reachable<Me>>(&mut self, target: R) -> Toward<'_, 'a, Me, R::Through, R::At, Lives> {
        self.to(target)
    }
}

/// The target of a `begin`'s sends and asks, chosen once.
impl<'a, Me> Beginning<'a, Me> {
    /// A buffer with room for at least `room` bytes from the buffers the actor keeps, as [`Pool::buffer`] hands one
    /// out (ADR-0042). It borrows the whole `begin`: a buffer to put is taken out of it with `Vec::from` first.
    #[must_use]
    pub fn buffer(&mut self, room: usize) -> Buffer<'_> {
        self.pool.buffer(room)
    }

    /// The actor `target` refers to, at the typed path it is, or the several references it holds, as the target of
    /// the sends and asks that chain on what this answers, as a turn's [`to`](super::Turn::to) is. Its mail goes with the mail
    /// of the turn this `begin` runs in, and what it asks is answered in a turn after this `begin`; a `begin` that
    /// fails sends and asks nothing.
    pub fn to<R: Reachable<Me>>(&mut self, target: R) -> Toward<'_, 'a, Me, R::Through, R::At, Lives> {
        let at = target.at(&Vantage::new(&self.seat));

        Toward::new(&mut self.seat, at)
    }
}

impl<Me> Beginning<'_, Me> {
    /// A reference to the live actor the typed path `path` names, as this `begin` sees the engine, proven of its type:
    /// none when nothing live stands there, or an actor of another type does, as a turn's [`found`](super::Doing::found)
    /// answers. A stack's `begin` keeps each root it reaches so (ADR-0035). A host makes its roots one at a time, in
    /// its setup's order, each begun and live before the next is made, so a root finds a root its setup makes before
    /// it and none for one made after it (ADR-0022).
    #[must_use]
    pub fn found<P: Findable<Me, I>, I>(&self, path: &P) -> Option<P::Found> {
        path.find(&Vantage::new(&self.seat))
    }

    /// The child of type `C` under `key` beneath the actor `parent` refers to, when one is live there, as a resolve
    /// sees it, or this actor stood it up in this turn (ADR-0022). It builds only when `C` may stand beneath the
    /// parent's type, as its parent says ([`ParentOf`]). A child is found while it is live, whether or not its parent
    /// is. `C` is inferred from where the reference goes, or named at the call, `turn.child::<Unit>(army, &7)`.
    #[must_use]
    pub fn child<C: ChildOf>(&self, parent: impl ParentOf<C>, key: &C::Key) -> Option<ActorRef<C>> {
        let segment = PathSegment::new(C::NAME, key);
        let found = self.seat.found_child(parent.seated().id, &segment, C::KEY, C::REPLACEABLE)?;

        Some(ActorRef::new(found))
    }

    /// The actor this one stands beneath, typed by where its type stands: an [`ActorRef<P>`] beneath the one type
    /// `P`, an `Option<ActorRef<Self>>` beneath [`Recursive`](crate::Recursive), and an `Option<ErasedActorRef>`
    /// beneath [`Anywhere`](crate::Anywhere), none for a root (ADR-0022). It is the actor that spawned this one, live
    /// or not: mail to one that has ended is dropped. A root's turn has no `parent()`:
    ///
    /// ```compile_fail,E0599
    /// use aethereal_actor::{Beginning, Fault, actor};
    /// use aethereal_data::Plain;
    ///
    /// #[derive(Plain)]
    /// #[kind(name = "aether.doc.fort")]
    /// struct Fort;
    ///
    /// #[actor]
    /// impl Fort {
    ///     fn begin(fort: Fort, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
    ///         let parent = turn.parent();
    ///
    ///         Ok(fort)
    ///     }
    /// }
    /// ```
    #[must_use]
    pub fn parent(&self) -> <Me::Parent as Parented<Me>>::Parent
    where
        Me: ChildOf,
        Me::Parent: Parented<Me>,
    {
        <Me::Parent as Parented<Me>>::parent(self.seat.above())
    }

    /// Runs `job` outside the steps, on its host, keeping `context` until it is answered, as a turn's job is: in a
    /// turn after this `begin` (ADR-0018). A `begin` that fails runs nothing.
    ///
    /// It builds only when the actor handles [`Answer<J::Done, C>`](crate::Answer), as a turn's `run` does.
    ///
    /// # Errors
    ///
    /// [`Unrun`] when the job or its context could not be written.
    #[cfg(feature = "std")]
    pub fn run<J, C>(&mut self, job: &J, context: &C) -> Result<JobId, Unrun>
    where
        J: Job,
        C: Kind + Encode<Within> + Decode<Within> + 'static,
        Me: Receives<Answer<J::Done, C>>,
    {
        self.seat.run(job, context, &mut self.pool)
    }

    /// Keeps `value`, a resource this actor made, as its own, and answers with the handle to it (ADR-0010). If this
    /// `begin` then fails, the actor was never live, and what it kept is dropped with it.
    ///
    /// # Errors
    ///
    /// [`KeepsNothing`](crate::KeepsNothing) in a guest's code, which keeps nothing it makes.
    pub fn keep<R: Resource>(&mut self, value: R) -> Result<Handle<R>, Fault> {
        self.seat.keep(value)
    }

    /// The resource `handle` names, for this turn to use directly.
    ///
    /// # Errors
    ///
    /// [`NotHeld`](crate::NotHeld) when this actor holds no resource of type `R` under the handle's ticket, and
    /// [`KeepsNothing`](crate::KeepsNothing) in a guest's code.
    pub fn open<R: Resource>(&mut self, handle: &mut Handle<R>) -> Result<&mut R, Fault> {
        self.seat.open(handle)
    }

    /// Gives up the resource `handle` names, and answers with what names it on its way: to send in mail, or to put
    /// in the config of a child this `begin` stands up. Dropped when neither has it by the end of the turn.
    ///
    /// # Errors
    ///
    /// [`NotHeld`](crate::NotHeld) when this actor holds no resource of type `R` under the handle's ticket. A guest's
    /// code holds no values, so its give is a claim its host holds it to when it hands the turn back, and a false one
    /// fails the turn there with the same fault (ADR-0015).
    pub fn give<R: Resource>(&mut self, handle: Handle<R>) -> Result<Given<R>, Fault> {
        self.seat.give(handle)
    }

    /// Takes the resource `given` names, from this actor's config, as its own, and answers with the handle to it.
    /// What the config holds and this `begin` does not take is dropped.
    ///
    /// # Errors
    ///
    /// [`NotHeld`](crate::NotHeld) when the actor above this one, or the chassis for a root, gave no resource of type
    /// `R` under that ticket in this turn, or it was taken already. In a guest's code the take is a claim its host
    /// holds it to, as a give is.
    pub fn take<R: Resource>(&mut self, given: Given<R>) -> Result<Handle<R>, Fault> {
        self.seat.take_config(given)
    }

    /// Publishes `blobs` as one group, and answers with the number the engine gives the publish, as a turn's
    /// `publish` does: for the root that is handed the engine's one publisher, which publishes as it begins (ADR-0054).
    ///
    /// # Errors
    ///
    /// As a turn's `publish`.
    #[cfg(feature = "std")]
    pub fn publish(&mut self, publisher: &Handle<Publisher>, blobs: &[Bytes]) -> Result<u64, Refused> {
        let guests = self.instances.guests();

        self.seat.publish(&*guests, publisher, blobs)
    }

    /// Watches the actor `of` refers to, or the one at the typed path it is, as a turn's `watch` does: when it ends,
    /// this actor is handed its ending, once, as an item. It builds only when the actor's type handles
    /// [`Ended`](crate::Ended):
    ///
    /// ```compile_fail,E0277
    /// use aethereal_actor::{Beginning, Fault, actor};
    /// use aethereal_data::{Bound, Plain};
    ///
    /// #[derive(Plain)]
    /// #[kind(name = "aether.doc.nothing")]
    /// struct Nothing;
    ///
    /// #[derive(Bound)]
    /// #[kind(name = "aether.doc.watcher")]
    /// struct Watcher;
    ///
    /// #[actor]
    /// impl Watcher {
    ///     fn begin(_: Nothing, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
    ///         let me = turn.me();
    ///         turn.watch(me);
    ///
    ///         Ok(Self)
    ///     }
    /// }
    /// ```
    pub fn watch<W: Watchable>(&mut self, of: W)
    where
        Me: Receives<Ended>,
    {
        let of = of.watched(self.seat.table);
        self.seat.watch(of);
    }

    /// Subscribes this actor to the stage `K` of the program's lifecycle: the engine sends it `K` each time that stage
    /// runs, from the step after this one's fold (ADR-0020). Subscribing again changes nothing.
    ///
    /// It builds only when the actor's type handles [`On<K>`](crate::On):
    ///
    /// ```compile_fail,E0277
    /// use aethereal_actor::{Beginning, Fault, Tick, actor};
    /// use aethereal_data::Plain;
    ///
    /// #[derive(Plain)]
    /// #[kind(name = "aether.doc.wind")]
    /// struct Wind;
    ///
    /// #[derive(Plain)]
    /// #[kind(name = "aether.doc.clock")]
    /// struct Clock;
    ///
    /// // Handles no `On<Tick>`.
    /// #[actor]
    /// impl Clock {
    ///     fn begin(clock: Clock, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
    ///         turn.subscribe::<Tick>();
    ///
    ///         Ok(clock)
    ///     }
    /// }
    /// ```
    pub fn subscribe<K: Stage>(&mut self)
    where
        Me: Receives<On<K>>,
    {
        self.seat.ask(What::Subscribe(KindId::of::<K>()));
    }

    /// Unsubscribes this actor from the stage `K`: the engine no longer sends it `K`. Unsubscribing an actor that is
    /// not subscribed changes nothing.
    pub fn unsubscribe<K: Stage>(&mut self)
    where
        Me: Receives<On<K>>,
    {
        self.seat.ask(What::Unsubscribe(KindId::of::<K>()));
    }

    /// Every live actor currently relying on `target`, paired with its path when known, sorted deterministically by path
    /// then id (ADR-0054, ADR-0075).
    #[cfg(feature = "std")]
    #[must_use]
    pub fn holders_of(&self, target: ActorId) -> Vec<(ActorId, Option<ActorPath>)> {
        self.seat.holders_of(target)
    }

    /// Visits every live actor that relies on any guest, with what it relies on each guest for, as the table stood when
    /// the step began (ADR-0054, ADR-0075).
    #[cfg(feature = "std")]
    pub fn holders(&self, each: impl FnMut(ActorId, &[(ActorId, Relying)])) {
        self.seat.holders(each);
    }

    /// Visits every live guest of `kind` as the table stood when the step began (ADR-0054, ADR-0075).
    #[cfg(feature = "std")]
    pub fn guests_of(&self, kind: &KindName, each: impl FnMut(LiveGuest<'_>)) {
        self.seat.guests_of(kind, each);
    }

    /// The published head of `kind` as the step began, including its pinned blob, BLAKE3 hash, and declaration
    /// (ADR-0054, ADR-0075).
    #[cfg(feature = "std")]
    #[must_use]
    pub fn head(&self, kind: &KindName) -> Option<PublishedHead> {
        self.seat.head(self.instances, kind)
    }

    /// The content hash of the blob `id` names when the store held it as the step began (ADR-0014, ADR-0075).
    #[cfg(feature = "std")]
    #[must_use]
    pub fn blob_hash(&self, id: BlobId) -> Option<Digest> {
        self.seat.blob_hash(id)
    }

    delegate_seat_common!();
    delegate_seat_lookup!();
}
