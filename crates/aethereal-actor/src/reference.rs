//! A reference to an actor the engine has established exists (ADR-0008).

use crate::{
    Admits, ChildOf, Conforms, Covers, DependsOn, DependsOnProtocol, Handled, Listed, Lists, Path, PathTo,
    ProtocolPath, Proves, Refers, SeatNumber, Seated, Table, Takes, Vantage,
};
use aethereal_data::{
    ActorId, Boundary, Decode, DecodeError, Element, Encode, EncodeError, Field, Kind, Reader, Schema, Shape, Writer,
};
use alloc::vec::Vec;
use core::fmt;
use core::hash::{Hash, Hasher};
use core::marker::PhantomData;

/// A reference to an actor the engine has established exists, and the seat it sits in (ADR-0008, ADR-0011).
///
/// The seat is carried so that whatever is kept for the actor is found by its
/// number, in the order the engine keeps its actors, with no lookup by id. It
/// is written beside the id where the reference crosses a boundary.
///
/// An actor comes to hold a reference by being handed one in mail, by being
/// told the sender of mail, or by asking the engine to resolve a path. It says
/// the actor existed when the reference was made, and not that the actor is
/// still there.
///
/// A reference is a bound value: it crosses [`Actors`](crate::Actors) and
/// [`Within`](crate::Within). It was proven when it was made, so it is read
/// back as it was written, with nothing looked up. Bytes written by hand for
/// an id that was never made are not caught there: a send to such a reference
/// is not delivered. It does not cross `Bare`:
///
/// ```compile_fail
/// use aethereal_actor::ErasedActorRef;
/// use aethereal_data::{Bare, Encode, Writer};
///
/// fn write(reference: &ErasedActorRef) {
///     let mut out = Writer::<Bare>::new(());
///     let written = reference.encode(&mut out);
/// }
/// ```
///
/// A type that holds one is not plain data:
///
/// ```compile_fail
/// use aethereal_actor::ErasedActorRef;
/// use aethereal_data::Plain;
///
/// #[derive(Plain)]
/// struct Subscribe {
///     to: ErasedActorRef,
/// }
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ErasedActorRef {
    seated: Seated,
}

impl ErasedActorRef {
    /// The reference to the actor `seated` names, which the caller has established exists.
    pub(crate) const fn new(seated: Seated) -> Self {
        Self { seated }
    }

    /// The id of the actor referred to.
    #[must_use]
    pub const fn id(self) -> ActorId {
        self.seated.id
    }

    /// The seat of the actor referred to, which it sits in or sat in.
    #[must_use]
    pub const fn seat(self) -> SeatNumber {
        self.seated.seat
    }

    /// The actor referred to, and its seat.
    #[must_use]
    pub const fn seated(self) -> Seated {
        self.seated
    }
}

/// A reference is its actor's id and seat in bytes, read back as they were written.
impl Schema for ErasedActorRef {
    const SHAPE: Shape = Shape::Struct {
        name: "ErasedActorRef",
        fields: &[Field { name: "id", shape: ActorId::SHAPE }, Field { name: "seat", shape: u64::SHAPE }],
    };
}

impl<B: Boundary> Encode<B> for ErasedActorRef
where
    for<'a> B::WriterOffers<'a>: Refers,
{
    fn encode(&self, out: &mut Writer<'_, B>) -> Result<(), EncodeError> {
        self.seated.id.encode(out)?;
        self.seated.seat.number().encode(out)
    }
}

/// A reference was proven when it was made, so the bytes are read with nothing looked up (ADR-0008).
impl<B: Boundary> Decode<B> for ErasedActorRef
where
    for<'a> B::ReaderOffers<'a>: Refers,
{
    fn decode(input: &mut Reader<'_, B>) -> Result<Self, DecodeError> {
        let id = ActorId::decode(input)?;
        let seat = SeatNumber::new(u64::decode(input)?);

        Ok(Self::new(Seated { id, seat }))
    }
}

impl<B: Boundary> Element<B> for ErasedActorRef {}

/// A reference to an actor of type `T` the engine has established exists: the reference an actor holds, the
/// [`ErasedActorRef`] being for the few that cannot name the type (ADR-0008).
///
/// Only the engine makes one, when it makes the actor, so a reference proves
/// its actor's type for as long as it exists, and a send through it is not
/// checked against the receiver's declaration (ADR-0013). It crosses what an
/// [`ErasedActorRef`] crosses, the same way: between actors in one engine and
/// into an actor's own state, never out of the engine.
///
/// A codec written by hand could put any id where a reference is read. Nothing
/// stops that, as it would cost every reference it reads: kinds that carry a
/// reference derive their codecs.
pub struct ActorRef<T> {
    seated: Seated,
    of: PhantomData<fn() -> T>,
}

impl<T> ActorRef<T> {
    /// The reference to the actor of type `T` that `seated` names, which the caller has established exists.
    pub(crate) const fn new(seated: Seated) -> Self {
        Self { seated, of: PhantomData }
    }

    /// The reference to the actor of type `T` the engine found at `seated`: for a host, outside any turn (ADR-0036).
    #[must_use]
    pub const fn found(seated: Seated) -> Self {
        Self::new(seated)
    }

    /// The id of the actor referred to.
    #[must_use]
    pub const fn id(self) -> ActorId {
        self.seated.id
    }

    /// The actor referred to, and its seat.
    #[must_use]
    pub const fn seated(self) -> Seated {
        self.seated
    }

    /// The same reference, without its type.
    #[must_use]
    pub const fn erase(self) -> ErasedActorRef {
        ErasedActorRef::new(self.seated)
    }

    /// The same reference, to the protocol `P`, which its type [`Conforms`] to: `reference.protocol()` where the
    /// protocol is named by the type it is given to (ADR-0016). The compiler checks it, and nothing is read when it runs.
    #[must_use]
    pub const fn protocol<P>(self) -> ProtocolRef<P>
    where
        T: Conforms<P>,
    {
        ProtocolRef::new(self.seated)
    }
}

impl<T> Clone for ActorRef<T> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<T> Copy for ActorRef<T> {}

impl<T> PartialEq for ActorRef<T> {
    fn eq(&self, other: &Self) -> bool {
        self.seated == other.seated
    }
}

impl<T> Eq for ActorRef<T> {}

impl<T> Hash for ActorRef<T> {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.seated.hash(state);
    }
}

impl<T> fmt::Debug for ActorRef<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("ActorRef").field(&self.seated).finish()
    }
}

impl<T> From<ActorRef<T>> for ErasedActorRef {
    fn from(reference: ActorRef<T>) -> Self {
        reference.erase()
    }
}

/// Written and read as an [`ErasedActorRef`] is: its type is the type of the field it is read into.
impl<T> Schema for ActorRef<T> {
    const SHAPE: Shape = ErasedActorRef::SHAPE;
}

impl<B: Boundary, T> Encode<B> for ActorRef<T>
where
    for<'a> B::WriterOffers<'a>: Refers,
{
    fn encode(&self, out: &mut Writer<'_, B>) -> Result<(), EncodeError> {
        self.erase().encode(out)
    }
}

impl<B: Boundary, T> Decode<B> for ActorRef<T>
where
    for<'a> B::ReaderOffers<'a>: Refers,
{
    fn decode(input: &mut Reader<'_, B>) -> Result<Self, DecodeError> {
        ErasedActorRef::decode(input).map(|reference| Self::new(reference.seated()))
    }
}

impl<B: Boundary, T> Element<B> for ActorRef<T> {}

/// A reference to an actor whose type takes every kind of the protocol `P`, whatever that type is: what one list
/// of listeners of many types holds (ADR-0016).
///
/// It is proven when it is made, as an [`ActorRef`] is, and nothing checks it
/// again. It is made from an `ActorRef<T>` whose `T` [`Conforms`] to `P`, by
/// its `protocol`, which the compiler checks; from an [`ErasedActorRef`] by a turn's `cast`,
/// which reads the declaration of the actor's type once; or by narrowing one
/// to a protocol it [`Covers`]. It crosses what an `ActorRef` crosses, the same
/// way.
///
/// It is made only from a type that handles every kind:
///
/// ```compile_fail
/// use aethereal_actor::{Actor, ActorRef, ProtocolRef};
/// use aethereal_data::Plain;
///
/// #[derive(Plain)]
/// #[kind(name = "aether.example.poke")]
/// struct Poke;
///
/// fn listen<T: Actor>(reference: ActorRef<T>) -> ProtocolRef<(Poke,)> {
///     reference.protocol()
/// }
/// ```
pub struct ProtocolRef<P> {
    seated: Seated,
    of: PhantomData<fn() -> P>,
}

impl<P> ProtocolRef<P> {
    /// The reference to the actor `seated` names, whose type the caller has established takes every kind of `P`.
    pub(crate) const fn new(seated: Seated) -> Self {
        Self { seated, of: PhantomData }
    }

    /// The reference to the actor at `seated`, which takes `P`: for a host, outside any turn (ADR-0036).
    #[must_use]
    pub const fn found(seated: Seated) -> Self {
        Self::new(seated)
    }

    /// The id of the actor referred to.
    #[must_use]
    pub const fn id(self) -> ActorId {
        self.seated.id
    }

    /// The actor referred to, and its seat.
    #[must_use]
    pub const fn seated(self) -> Seated {
        self.seated
    }

    /// The same reference, without its protocol.
    #[must_use]
    pub const fn erase(self) -> ErasedActorRef {
        ErasedActorRef::new(self.seated)
    }

    /// The same reference, to the protocol `Q`, which takes no kind `P` does not: `(A, B)` narrows to `(B, A)` and to
    /// `(A,)`. Nothing is read when it runs.
    ///
    /// It builds only when every kind of `Q` is one of `P`'s:
    ///
    /// ```compile_fail
    /// use aethereal_actor::ProtocolRef;
    /// use aethereal_data::Plain;
    ///
    /// #[derive(Plain)]
    /// #[kind(name = "aether.example.poke")]
    /// struct Poke;
    ///
    /// #[derive(Plain)]
    /// #[kind(name = "aether.example.shut")]
    /// struct Shut;
    ///
    /// fn widen(reference: ProtocolRef<(Poke,)>) -> ProtocolRef<(Poke, Shut)> {
    ///     reference.narrow()
    /// }
    /// ```
    #[must_use]
    pub const fn narrow<Q, Is>(self) -> ProtocolRef<Q>
    where
        P: Listed,
        P::Kinds: Covers<Q, Is>,
    {
        ProtocolRef::new(self.seated)
    }
}

impl<P> Clone for ProtocolRef<P> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<P> Copy for ProtocolRef<P> {}

impl<P> PartialEq for ProtocolRef<P> {
    fn eq(&self, other: &Self) -> bool {
        self.seated == other.seated
    }
}

impl<P> Eq for ProtocolRef<P> {}

impl<P> Hash for ProtocolRef<P> {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.seated.hash(state);
    }
}

impl<P> fmt::Debug for ProtocolRef<P> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("ProtocolRef").field(&self.seated).finish()
    }
}

impl<P> From<ProtocolRef<P>> for ErasedActorRef {
    fn from(reference: ProtocolRef<P>) -> Self {
        reference.erase()
    }
}

/// Written and read as an [`ErasedActorRef`] is, and laid out with the protocol it names: its kinds, as a set, each by its
/// key beside the key of what it is answered with, so a kind or a state that holds one has another layout when the
/// kinds `P` names change (ADR-0006, ADR-0016). The layout names a kind by its key, which leaves its layout out, so a
/// reference is proven again where it is read, with the reader's full kind ids (ADR-0054).
impl<P: Listed> Schema for ProtocolRef<P> {
    const SHAPE: Shape = Shape::Reference { written: &ErasedActorRef::SHAPE, protocol: P::PROTOCOL };
}

impl<B: Boundary, P> Encode<B> for ProtocolRef<P>
where
    for<'a> B::WriterOffers<'a>: Refers,
{
    fn encode(&self, out: &mut Writer<'_, B>) -> Result<(), EncodeError> {
        self.erase().encode(out)
    }
}

/// Read as an [`ErasedActorRef`] is, and proven where it is read, as it was where it was made: its reader notes it, and
/// the actor that reads it checks it against the table once the value that holds it is read, or, in a guest's code,
/// asks its host to check it as it is read, with `P`'s full kind ids from the guest's own build; and the reader holds
/// what the proof relies on. A reference to an actor whose type does not keep every kind of `P`, with the answer `P` carries for it,
/// does not read; one to an actor that has ended reads as one, as every reference to an ended actor does (ADR-0008,
/// ADR-0054).
impl<B: Boundary, P: Listed> Decode<B> for ProtocolRef<P>
where
    for<'a> B::ReaderOffers<'a>: Proves,
{
    fn decode(input: &mut Reader<'_, B>) -> Result<Self, DecodeError> {
        let on = ErasedActorRef::decode(input)?.seated();
        input.offers().prove(on, P::PROVING)?;

        Ok(Self::new(on))
    }
}

impl<B: Boundary, P> Element<B> for ProtocolRef<P> {}

/// What mail of kind `K` from an actor of type `Me` may be sent through, at `I`, which the compiler infers: a
/// reference to a type that handles `K`, a reference to a protocol `K` is one of the kinds of, or a typed path to a
/// type that handles `K`, beneath a root of a type `Me` depends on (ADR-0016, ADR-0022, ADR-0059). Each send is
/// checked at its call, and nothing is read when it runs.
///
/// A send of a kind the receiver's type does not handle does not build:
///
/// ```compile_fail
/// use aethereal_actor::{Fault, Turn, actor};
/// use aethereal_data::Plain;
///
/// #[derive(Plain)]
/// #[kind(name = "aether.example.poke")]
/// struct Poke;
///
/// #[derive(Plain)]
/// #[kind(name = "aether.example.knock")]
/// struct Knock;
///
/// #[derive(Plain)]
/// #[kind(name = "aether.example.shut")]
/// struct Shut;
///
/// #[derive(Plain)]
/// #[kind(name = "aether.example.door")]
/// struct Door;
///
/// #[actor]
/// impl Door {
///     fn begin(door: Door) -> Result<Self, Fault> {
///         Ok(door)
///     }
///
///     #[tell]
///     fn poke(&mut self, _: Poke, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
///         // A door handles no `Shut`.
///         turn.to(turn.me()).send(&Shut)?;
///
///         Ok(())
///     }
///
///     #[tell]
///     fn knock(&mut self, _: Knock) -> Result<(), Fault> {
///         Ok(())
///     }
/// }
/// ```
///
/// Nor does a send through a protocol reference of a kind the protocol does not hold:
///
/// ```compile_fail
/// use aethereal_actor::{ProtocolRef, Turn};
/// use aethereal_data::Plain;
///
/// #[derive(Plain)]
/// #[kind(name = "aether.example.poke")]
/// struct Poke;
///
/// #[derive(Plain)]
/// #[kind(name = "aether.example.knock")]
/// struct Knock;
///
/// #[derive(Plain)]
/// #[kind(name = "aether.example.shut")]
/// struct Shut;
///
/// fn shut<A>(turn: &mut Turn<'_, A>, listener: ProtocolRef<(Poke, Knock)>) {
///     let sent = turn.to(listener).send(&Shut);
/// }
/// ```
#[diagnostic::on_unimplemented(
    message = "`{K}` may not be sent through `{Self}`",
    label = "sent here",
    note = "a send builds through a reference or a typed path to a type that handles `{K}`, or a reference to a \
            protocol that holds it"
)]
pub trait Reaches<Me, K, I> {}

/// A reference names its receiver's type, so a send through it is checked against the receiver's guard too: the guard
/// admits an actor of type `Me`, as its `Sent` type says (ADR-0059).
impl<Me, T: Takes<K>, K: Kind + Handled, I> Reaches<Me, K, I> for ActorRef<T> where T::From: Admits<T, Me, I> {}

impl<Me, P: Listed, K: Kind, I> Reaches<Me, K, I> for ProtocolRef<P> where P::Kinds: Lists<K, I> {}

/// A reference, which reaches its actor with no lookup: what a send to many at once takes, written once for all.
pub trait Proven: Copy {
    /// The actor referred to, and its seat.
    fn seated(self) -> Seated;
}

impl<T> Proven for ActorRef<T> {
    fn seated(self) -> Seated {
        self.seated
    }
}

impl<P> Proven for ProtocolRef<P> {
    fn seated(self) -> Seated {
        self.seated
    }
}

/// A path is checked at each send, as it proves nothing: the actor found there must be of `L`'s type, and a place
/// that holds another is as one that holds none, as two types of one name share an id (ADR-0022). Mail to a place
/// that holds none is mailed to no seat, where the engine drops it as it drops mail to an actor that has gone. Its root
/// is the root of a type the sender depends on, at `I`, and the receiver's guard admits the sender's type, at `J`
/// (ADR-0059).
impl<Me, L, K, I, J> Reaches<Me, K, (I, J)> for Path<L>
where
    Me: DependsOn<L, I>,
    L: PathTo + Takes<K>,
    L::From: Admits<L, Me, J>,
    K: Kind + Handled,
{
}

/// A narrowed typed path reaches only kinds listed in `P`, from an actor depending on `L: P` (or `L`), whose
/// receiver's guard admits the sender's type (ADR-0016, ADR-0022, ADR-0059).
impl<Me, L, P, K, I, J, M> Reaches<Me, K, (I, J, M)> for ProtocolPath<L, P>
where
    Me: DependsOnProtocol<L, P, I>,
    L: PathTo + Takes<K>,
    L::From: Admits<L, Me, J>,
    P: Listed,
    P::Kinds: Lists<K, M>,
    K: Kind,
{
}

/// What a turn's `to` takes, from an actor of type `Me`: one actor, through a reference, at a typed path, or at a
/// place relative to the sender ([`parent`](crate::parent), [`child`](crate::child)), or several references at once,
/// each found once, as the target is made (ADR-0016, ADR-0022).
pub trait Reachable<Me> {
    /// What the mail goes through, which each send is checked against at its call: the reference or path itself, or
    /// the type of each of several references.
    type Through;
    /// Where the target was found: one actor and its seat, or the references themselves.
    type At;

    /// Where it is, seen from where the sender stands, `from`: for a path or a place, the place in
    /// [`SeatNumber::NOWHERE`] when it holds no live actor of its type, where mail is dropped and a request is
    /// answered as by an actor that has gone. A reference is found without reading the table.
    fn at(self, from: &Vantage<'_, '_>) -> Self::At;
}

impl<Me, T> Reachable<Me> for ActorRef<T> {
    type Through = Self;
    type At = Seated;

    fn at(self, _: &Vantage<'_, '_>) -> Seated {
        self.seated
    }
}

impl<Me, P> Reachable<Me> for ProtocolRef<P> {
    type Through = Self;
    type At = Seated;

    fn at(self, _: &Vantage<'_, '_>) -> Seated {
        self.seated
    }
}

/// A path is found once, as the target is made: every send and ask through it goes to the actor found then.
impl<Me, L: ChildOf + PathTo> Reachable<Me> for Path<L> {
    type Through = Self;
    type At = Seated;

    fn at(self, from: &Vantage<'_, '_>) -> Seated {
        if L::REPLACEABLE {
            from.table().reach_binding(self.names(), L::KEY)
        } else {
            from.table().reach(self.names(), L::KEY)
        }
    }
}

/// A narrowed typed path is found once, as the target is made, resolving by `L`'s [`KindKey`](aethereal_data::KindKey).
impl<Me, L: ChildOf + PathTo, P: Listed> Reachable<Me> for ProtocolPath<L, P> {
    type Through = Self;
    type At = Seated;

    fn at(self, from: &Vantage<'_, '_>) -> Seated {
        if L::REPLACEABLE {
            from.table().reach_binding(self.names(), L::KEY)
        } else {
            from.table().reach(self.names(), L::KEY)
        }
    }
}

/// A typed path that `turn.found` resolves to a reference when live and conforming: [`Path<L>`] yields
/// [`ActorRef<L>`], and [`ProtocolPath<L, P>`] yields [`ProtocolRef<P>`] (ADR-0016, ADR-0022).
pub trait Findable<Me, I> {
    /// The reference handed back when the actor at the path is live and conforms.
    type Found;

    /// Finds the actor from `from`, checking its key and frozen protocol reliances.
    fn find(&self, from: &Vantage<'_, '_>) -> Option<Self::Found>;
}

impl<Me, L: ChildOf + PathTo, I> Findable<Me, I> for Path<L>
where
    Me: DependsOn<L, I>,
{
    type Found = ActorRef<L>;

    fn find(&self, from: &Vantage<'_, '_>) -> Option<ActorRef<L>> {
        from.found(self.names(), L::KEY, L::RELYING, L::REPLACEABLE).map(ActorRef::new)
    }
}

impl<Me, L: ChildOf + PathTo, P: Listed, I> Findable<Me, I> for ProtocolPath<L, P>
where
    Me: DependsOnProtocol<L, P, I>,
{
    type Found = ProtocolRef<P>;

    fn find(&self, from: &Vantage<'_, '_>) -> Option<ProtocolRef<P>> {
        from.found(self.names(), L::KEY, P::RELYING, L::REPLACEABLE).map(ProtocolRef::new)
    }
}

impl<'r, Me, R: Proven> Reachable<Me> for &'r [R] {
    type Through = R;
    type At = &'r [R];

    fn at(self, _: &Vantage<'_, '_>) -> &'r [R] {
        self
    }
}

impl<'r, Me, R: Proven, const N: usize> Reachable<Me> for &'r [R; N] {
    type Through = R;
    type At = &'r [R];

    fn at(self, _: &Vantage<'_, '_>) -> &'r [R] {
        self
    }
}

impl<'r, Me, R: Proven> Reachable<Me> for &'r Vec<R> {
    type Through = R;
    type At = &'r [R];

    fn at(self, _: &Vantage<'_, '_>) -> &'r [R] {
        self
    }
}

/// What a turn watches: the actor a reference refers to, or the one at a typed path as it is watched, checked as a
/// send at it is (ADR-0022).
pub trait Watchable {
    /// The actor watched, read from `table` when it is a path: the place in [`SeatNumber::NOWHERE`] when it holds no
    /// live actor of its type, which is shown as ended.
    fn watched(self, table: &dyn Table) -> ErasedActorRef;
}

impl Watchable for ErasedActorRef {
    fn watched(self, _: &dyn Table) -> ErasedActorRef {
        self
    }
}

impl<T> Watchable for ActorRef<T> {
    fn watched(self, _: &dyn Table) -> ErasedActorRef {
        self.into()
    }
}

impl<P> Watchable for ProtocolRef<P> {
    fn watched(self, _: &dyn Table) -> ErasedActorRef {
        self.into()
    }
}

impl<L: ChildOf + PathTo> Watchable for Path<L> {
    fn watched(self, table: &dyn Table) -> ErasedActorRef {
        let reached = if L::REPLACEABLE {
            table.reach_binding(self.names(), L::KEY)
        } else {
            table.reach(self.names(), L::KEY)
        };

        ErasedActorRef::new(reached)
    }
}

impl<L: ChildOf + PathTo, P: Listed> Watchable for ProtocolPath<L, P> {
    fn watched(self, table: &dyn Table) -> ErasedActorRef {
        let reached = if L::REPLACEABLE {
            table.reach_binding(self.names(), L::KEY)
        } else {
            table.reach(self.names(), L::KEY)
        };

        ErasedActorRef::new(reached)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::decoded::{Decoded, Refs};
    use crate::{Actors, ActorsReader, ActorsWriter, Written};
    use aethereal_data::{Bound, Budget};
    use alloc::vec::Vec;

    /// A reference to the actor `bits` names, in seat `seat`.
    const fn reference(bits: u64, seat: u64) -> ErasedActorRef {
        ErasedActorRef::new(Seated { id: ActorId::new(bits), seat: SeatNumber::new(seat) })
    }

    /// A kind that holds references beside plain data.
    #[derive(Bound, Debug, PartialEq)]
    struct Subscribe {
        topic: u32,
        to: ErasedActorRef,
        typed: ActorRef<()>,
        protocol: ProtocolRef<()>,
    }

    #[test]
    fn reference_is_read_back_with_its_seat() {
        // Catches a codec that drops the seat, or swaps it with the id, and a derived codec that loses a reference's
        // place among plain fields, at either boundary a reference crosses; and a protocol reference read without being
        // noted for its reader to prove, at either boundary (ADR-0054).
        let sent = Subscribe {
            topic: 7,
            to: reference(41, 3),
            typed: ActorRef::new(reference(42, 9).seated()),
            protocol: ProtocolRef::new(reference(43, 5).seated()),
        };

        let mut held = Vec::new();
        let mut out = Writer::<Actors>::new(ActorsWriter::new(&mut held));
        assert_eq!(sent.encode(&mut out), Ok(()));
        let bytes = out.into_bytes();
        let mut budget = Budget::new(64);
        let pins = crate::PinSource::lying(&bytes, &held);
        let mut mailed = Vec::new();
        let mut reader = Reader::<Actors>::new(&bytes, &mut budget, ActorsReader::of(&pins, Refs::Noted(&mut mailed)));
        assert_eq!(Subscribe::decode(&mut reader).as_ref(), Ok(&sent));

        let mut kept = Vec::new();
        let read = Written::of(&sent).map(|written| written.read_with::<Subscribe>(64, Refs::Noted(&mut kept)));
        let noted = |noted: &[Decoded]| noted.iter().map(|decoded| decoded.on).collect::<Vec<_>>();
        assert_eq!(read, Ok(Ok(sent)));
        assert_eq!(noted(&mailed), [reference(43, 5).seated()]);
        assert_eq!(noted(&kept), [reference(43, 5).seated()]);
    }
}
