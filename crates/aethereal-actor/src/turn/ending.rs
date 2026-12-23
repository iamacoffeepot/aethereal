//! What an actor asks of the engine in its closing turn (ADR-0009, ADR-0013).

use super::Logger;
use super::asked::{Above, Asked};
use super::refused::Refused;
use super::seat::{Owing, Seat, delegate_seat_common, delegate_seat_lookup};
use super::to::{Leaves, Toward, Vantage};
use crate::Actor;
use crate::Bytes;
use crate::{
    ActorRef, Actors, ChildOf, Declared, Due, ErasedActorRef, Fault, Given, Handle, Held, Instances, Keeps, Level,
    Listed, ParentOf, Parented, ProtocolRef, Reachable, Resource, Seated, Table, Time,
};
#[cfg(feature = "std")]
use aethereal_data::Digest;
use aethereal_data::{ActorPath, Encode, EncodeError, Kind, KindId, PathSegment};
use alloc::vec::Vec;
use core::fmt;
use core::marker::PhantomData;

/// Why an actor's closing turn runs (ADR-0009).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Why {
    /// The actor asked to close.
    Closed,
    /// A turn of the actor's own returned a fault. Its state is whatever that turn left.
    Faulted,
}

/// A closing turn as the engine opens it, before the actor's type is known: what [`Runs::end`](crate::Runs::end) is given.
pub struct Closing<'a> {
    pub(super) me: Seated,
    pub(super) path: &'a ActorPath,
    pub(super) above: &'a Above,
    pub(super) table: &'a dyn Table,
    pub(super) asked: &'a mut Asked,
    /// The instances of the actor's part, lent for the turn (ADR-0015).
    pub(super) instances: &'a mut Instances,
    pub(super) keeps: Keeps<'a>,
    pub(super) sent: u64,
    pub(super) why: Why,
}

impl<'a> Closing<'a> {
    /// The closing turn of the actor `me` names, at `path`, lent its part's `instances` and reaching what it keeps
    /// through `keeps`, which runs because of `why`, after the actor has sent `sent` pieces of mail.
    ///
    /// For the engine.
    #[allow(clippy::too_many_arguments, reason = "what a closing turn is opened with, each fixed by the engine")]
    #[must_use]
    pub const fn new(
        me: Seated,
        path: &'a ActorPath,
        above: &'a Above,
        table: &'a dyn Table,
        asked: &'a mut Asked,
        instances: &'a mut Instances,
        keeps: Keeps<'a>,
        sent: u64,
        why: Why,
    ) -> Self {
        Self { me, path, above, table, asked, instances, keeps, sent, why }
    }

    /// The same closing turn, lent `instances` in place of its part's and reaching what the actor keeps through `keeps`
    /// in place of its seat's: a blocking actor's, whose code runs in instances of its own and whose resources live
    /// with it, both kept from turn to turn, which its closing turn runs in and opens too (ADR-0010, ADR-0015, ADR-0072).
    #[must_use]
    pub fn lent<'b>(self, instances: &'b mut Instances, keeps: Keeps<'b>) -> Closing<'b>
    where
        'a: 'b,
    {
        let Self { me, path, above, table, asked, sent, why, .. } = self;

        Closing { me, path, above, table, asked, instances, keeps, sent, why }
    }

    /// The closing turn of an actor of type `A`.
    pub(crate) fn declaring<A: Actor>(self) -> Ending<'a, A> {
        let Self { me, path, above, table, asked, keeps, sent, why, .. } = self;
        // A closing turn runs no job and takes no buffer, so it reaches its actor's resources alone.
        let (keeps, held) = keeps.reach();
        let declared = Declared::of_ref::<A>();
        let seat = Seat {
            me,
            path,
            above,
            table,
            made: &(),
            asked,
            keeps,
            held,
            sent,
            sent_before: sent,
            declared,
            owing: Owing::NOTHING,
            due: Due::Never,
        };

        Ending { seat, why, of: PhantomData }
    }
}

/// What an actor asks of the engine in its closing turn (ADR-0009, ADR-0013).
///
/// It offers no spawn and no close. It is handling no mail, so it has no sender to send to. It answers what the actor
/// held, and asks nothing: the actor is gone by the time an answer could come.
pub struct Ending<'a, Me> {
    seat: Seat<'a>,
    why: Why,
    of: PhantomData<fn() -> Me>,
}

/// The target of a closing turn's sends, chosen once.
impl<'a, Me> Ending<'a, Me> {
    /// The actor `target` refers to, at the typed path it is, or the several references it holds, as the target of
    /// the sends that chain on what this answers, as the actor's last mail, as a turn's [`to`](super::Turn::to) is. It asks
    /// nothing: the actor is gone by the time an answer could come.
    ///
    /// ```compile_fail,E0599
    /// # use aethereal_actor::{Answered, Ending, Fault};
    /// # use aethereal_actor::{actor, path};
    /// # use aethereal_data::Plain;
    /// #
    /// # #[derive(Plain)]
    /// # #[kind(name = "aether.doc.hello")]
    /// # struct Hello;
    /// # #[derive(Plain)]
    /// # #[kind(name = "aether.doc.hi")]
    /// # struct Hi;
    /// # #[derive(Plain)]
    /// # #[kind(name = "aether.doc.waiting")]
    /// # struct Waiting;
    /// # #[derive(Plain)]
    /// # #[kind(name = "aether.doc.greeter")]
    /// # struct Greeter;
    /// # #[derive(Plain)]
    /// # #[kind(name = "aether.doc.visitor")]
    /// # struct Visitor;
    /// #
    /// # #[actor]
    /// # impl Greeter {
    /// #     fn begin(greeter: Greeter) -> Result<Self, Fault> {
    /// #         Ok(greeter)
    /// #     }
    /// #
    /// #     #[request]
    /// #     fn hello(&mut self, _: Hello) -> Result<Hi, Fault> {
    /// #         Ok(Hi)
    /// #     }
    /// # }
    /// #
    /// #[actor(depends(Greeter))]
    /// impl Visitor {
    ///     fn begin(visitor: Visitor) -> Result<Self, Fault> {
    ///         Ok(visitor)
    ///     }
    /// #
    /// #     #[answer]
    /// #     fn hi(&mut self, _: (Answered<Hi>, Waiting)) -> Result<(), Fault> {
    /// #         Ok(())
    /// #     }
    /// #
    ///     // An ending turn's target has no `ask`.
    ///     fn end(self, turn: &mut Ending<'_, Self>) -> Result<(), Fault> {
    ///         turn.to(path::<Greeter>(())).ask(&Hello, &Waiting)?;
    ///
    ///         Ok(())
    ///     }
    /// }
    /// ```
    pub fn to<R: Reachable<Me>>(&mut self, target: R) -> Toward<'_, 'a, Me, R::Through, R::At, Leaves> {
        let at = target.at(&Vantage::new(&self.seat));

        Toward::new(&mut self.seat, at)
    }
}

impl<Me> Ending<'_, Me> {
    /// The child of type `C` under `key` beneath the actor `parent` refers to, when one is live there, as a resolve
    /// sees it, or this actor stood it up in this turn (ADR-0022). It builds only when `C` may stand beneath the
    /// parent's type, as its parent says ([`ParentOf`]). A child is found while it is live, whether or not its parent
    /// is. `C` is inferred from where the reference goes, or named at the call, `turn.child::<Unit>(army, &7)`.
    #[must_use]
    pub fn child<C: ChildOf>(&self, parent: impl ParentOf<C>, key: &C::Key) -> Option<ActorRef<C>> {
        let segment = PathSegment::new(C::NAME, key);
        let found = self.seat.found_child(parent.seated().id, &segment, KindId::of::<C>())?;

        Some(ActorRef::new(found))
    }

    /// The actor this one stands beneath, typed by where its type stands: an [`ActorRef<P>`] beneath the one type
    /// `P`, an `Option<ActorRef<Self>>` beneath [`Recursive`](crate::Recursive), and an `Option<ErasedActorRef>`
    /// beneath [`Anywhere`](crate::Anywhere), none for a root (ADR-0022). It is the actor that spawned this one, live
    /// or not: mail to one that has ended is dropped. A root's turn has no `parent()`, as [`Beginning::parent`](super::Beginning::parent) shows.
    #[must_use]
    pub fn parent(&self) -> <Me::Parent as Parented<Me>>::Parent
    where
        Me: ChildOf,
        Me::Parent: Parented<Me>,
    {
        <Me::Parent as Parented<Me>>::parent(self.seat.above())
    }

    /// Why this closing turn runs.
    #[must_use]
    pub const fn why(&self) -> Why {
        self.why
    }

    /// The resource `handle` names, for a last use before it is dropped with this actor.
    ///
    /// # Errors
    ///
    /// [`NotHeld`](crate::NotHeld) when this actor holds no resource of type `R` under the handle's ticket, and
    /// [`KeepsNothing`](crate::KeepsNothing) in a guest's code.
    pub fn open<R: Resource>(&mut self, handle: &mut Handle<R>) -> Result<&mut R, Fault> {
        self.seat.open(handle)
    }

    /// Answers the request `held` holds with `mail`, as the actor's last mail: checked by the engine once the turn has
    /// run, as a later turn's answer is (ADR-0017). A request the actor still holds as it ends, and one this turn
    /// answers but fails after, is answered that the actor ended.
    ///
    /// # Errors
    ///
    /// Why `mail` could not be written. The request is then still unanswered, and its asker is told so, as of a held
    /// request dropped.
    pub fn answer<A: Kind + Encode<Actors>>(&mut self, held: Held<A>, mail: &A) -> Result<(), EncodeError> {
        let owed = held.owed();
        self.seat.answer(owed, mail)?;
        let _ = held.into_owed();

        Ok(())
    }

    /// Gives up the resource `handle` names, to send in this actor's last mail, so it outlives the actor. Dropped when
    /// no mail has it by the end of the turn.
    ///
    /// # Errors
    ///
    /// [`NotHeld`](crate::NotHeld) when this actor holds no resource of type `R` under the handle's ticket. A guest's
    /// code holds no values, so its give is a claim its host holds it to when it hands the turn back, and a false one
    /// fails the turn there with the same fault (ADR-0015).
    pub fn give<R: Resource>(&mut self, handle: Handle<R>) -> Result<Given<R>, Fault> {
        self.seat.give(handle)
    }

    delegate_seat_common!();
    delegate_seat_lookup!();
}
