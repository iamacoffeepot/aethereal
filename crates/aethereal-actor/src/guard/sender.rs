//! The source of the item being handled, as a guard reads it (ADR-0058).

#[cfg(feature = "guest")]
use crate::guest::{Calls, sent_is, sent_proves};
use crate::{
    Above, ActorRef, ChildOf, Children, Declared, DeclaredRef, Effect, ErasedActorRef, Listed, Listing, ProtocolRef,
    Proving, Reliant, Seated, SentAs, Table,
};
use aethereal_data::KindId;
use alloc::vec::Vec;
use core::cell::RefCell;

/// The source of the item being handled, as the receiver's turn reads it: nothing is read until a guard asks
/// (ADR-0058).
///
/// It holds only what was fixed when the mail was sent, the sender's seat and the type it sent as, and what is fixed
/// of the receiver: its own seat and type, what stands above it, and the children it has made, live or ended. It reads
/// the table only to drop what the receiver holds of guests that have ended, as a proof adds to it, so no check here
/// reads what the engine holds of the sender now, which can change between the send and the delivery: a sender that
/// ended after it sent, from its closing turn among others, or moved onto new code, is checked as it was when it sent
/// (ADR-0020, ADR-0054). Each check answers the reference a guard hands on, typed, so a guard never casts.
///
/// A check that proves the sender takes a protocol relies on it for what the protocol takes, as a cast does: that
/// alone reads what the receiver holds of its proofs, and only to ask whether it relies on the sender for it already,
/// never to decide what the guard admits (ADR-0054).
pub struct Sender<'t> {
    source: Seated,
    /// The type the sender sent the mail as, stamped at the send.
    sent_as: SenderType<'t>,
    /// The receiver, and what its type declares.
    me: Seated,
    declared: &'t Declared,
    above: &'t Above,
    /// The children the receiver made before this step, live or ended.
    made: &'t dyn Children,
    /// What the receiver holds of its proofs, which says whether it relies on the sender already, and the receiving
    /// turn's effects, which a proof of the sender adds what it relies on to. A guard reads the sender shared, through
    /// `&Sender`, so the one borrow of them a proof takes is checked as it is taken; nothing else borrows them while
    /// the guard runs.
    relying: RefCell<(Reliant<'t>, &'t mut Vec<Effect>)>,
    /// The table as the receiver's turn reads it, read only for whether a guest the receiver holds a proof of has
    /// ended, as a proof of the sender adds to what it holds (ADR-0054). The guard runs before the handler, so the
    /// turn has stood up no child the table does not show.
    table: &'t dyn Table,
}

/// The type the sender of a piece of mail sent it as, as a guard reads it: stamped on the mail at the send (ADR-0058).
#[derive(Clone, Copy)]
pub enum SenderType<'a> {
    /// As the engine stamped it.
    Stamped(&'a SentAs),
    /// As the host of a guest holds the stamp of the `item`th item of the batch it handed the guest's code, which the
    /// guest asks it about through `calls`: the guest holds no other actor's type (ADR-0015).
    #[cfg(feature = "guest")]
    Hosted { item: u32, calls: &'static Calls },
}

impl<'a> SenderType<'a> {
    /// The engine's own stamp, with no actor type.
    pub const ENGINE: Self = Self::Stamped(&SentAs::ENGINE);

    /// Whether it is the actor type whose id is `actor_type`.
    #[must_use]
    pub fn is(self, actor_type: KindId) -> bool {
        match self {
            Self::Stamped(sent_as) => sent_as.is(actor_type),
            #[cfg(feature = "guest")]
            Self::Hosted { item, calls } => sent_is(calls, item, actor_type),
        }
    }

    /// Whether it is the actor type whose id is `actor_type`, as the program's own code declares it
    /// ([`SentAs::is_native_actor`]).
    ///
    /// A guest's stamp held by its host is never: a guest has no call to ask its host this, so a guest's guard that
    /// admits only native senders admits none, refusing rather than admitting what it cannot tell apart from a guest
    /// that names a native type's id.
    #[must_use]
    pub fn is_native_actor(self, actor_type: KindId) -> bool {
        match self {
            Self::Stamped(sent_as) => sent_as.is_native_actor(actor_type),
            #[cfg(feature = "guest")]
            Self::Hosted { .. } => false,
        }
    }

    /// The engine's stamp, when it is one: none for a stamp only a guest's host holds, which a guest asks it about
    /// (ADR-0015).
    #[must_use]
    pub const fn stamped(self) -> Option<&'a SentAs> {
        match self {
            Self::Stamped(sent_as) => Some(sent_as),
            #[cfg(feature = "guest")]
            Self::Hosted { .. } => None,
        }
    }
}

impl<'t> Sender<'t> {
    /// The sender `source` names, which sent the mail as `sent_as`, of mail handed to the actor `me` names, whose
    /// type declares `declared`, which stands beneath `above`, and has made the children `made` holds; a proof of it
    /// reads and adds to what the receiver holds of its proofs, `held`, and asks for what it relies on in `effects`.
    #[allow(clippy::too_many_arguments, reason = "what a sender is read with, each fixed by the receiving turn")]
    pub(crate) const fn new(
        source: Seated,
        sent_as: SenderType<'t>,
        me: Seated,
        declared: &'t Declared,
        above: &'t Above,
        made: &'t dyn Children,
        (held, effects, table): (Reliant<'t>, &'t mut Vec<Effect>, &'t dyn Table),
    ) -> Self {
        Self { source, sent_as, me, declared, above, made, relying: RefCell::new((held, effects)), table }
    }

    /// Who it is.
    #[must_use]
    pub const fn reference(&self) -> ErasedActorRef {
        ErasedActorRef::new(self.source)
    }

    /// Whether it sent the mail as an actor of the type whose id is `actor_type`, as the program's own code declares
    /// it: the check of a guard whose types are read at run time, such as a list of the types it admits.
    ///
    /// A type's id is made from its name and its state's layout (ADR-0006), so a guest's section may name the id of a
    /// type the program builds in, and [`Self::actor`] admits it as that type. This never does: it admits only a type
    /// the program declares, never a guest's, which its host stamps as one when it reads the guest's section, nor the
    /// outside (ADR-0036), nor the engine. A guest's own guard reads it as never, as [`SenderType::is_native_actor`]
    /// says.
    #[must_use]
    pub fn is_native_actor(&self, actor_type: KindId) -> bool {
        self.sent_as.is_native_actor(actor_type)
    }

    /// It, when it sent the mail as an actor of type `T`.
    #[must_use]
    pub fn actor<T: ChildOf>(&self) -> Option<ActorRef<T>> {
        self.sent_as.is(KindId::of::<T>()).then(|| ActorRef::new(self.source))
    }

    /// It, when it sent the mail as an actor of type `T` as the program's own code declares it: the check of
    /// [`NativeActor`](super::NativeActor).
    ///
    /// Where [`Self::actor`] compares the type's id alone, this admits only what [`Self::is_native_actor`] does: never
    /// a guest whose section declares `T`'s name and state's layout, so its id, nor the outside stamped with that id
    /// (ADR-0036), nor mail the engine sent. A guest's own guard answers it `None` for every sender.
    #[must_use]
    pub fn native_actor<T: ChildOf>(&self) -> Option<ActorRef<T>> {
        self.is_native_actor(KindId::of::<T>()).then(|| ActorRef::new(self.source))
    }

    /// It, when the type it sent the mail as keeps every kind of `P`, with the answer `P` carries for it, as a cast
    /// reads it (ADR-0016). A proof that answers relies on the sender for what `P` takes, as a cast does (ADR-0054).
    #[must_use]
    pub fn speaking<P: Listed>(&self) -> Option<ProtocolRef<P>> {
        let proves = match self.sent_as {
            SenderType::Stamped(sent_as) => self.proves(sent_as, P::PROVING),
            // The guest's host holds the stamp, and what the guest holds of its proofs, and does both in one call.
            #[cfg(feature = "guest")]
            SenderType::Hosted { item, calls } => sent_proves(calls, item, self.source.id, P::RELYING),
        };

        proves.then(|| ProtocolRef::new(self.source))
    }

    /// It, when it is the receiver's own seat, and the receiver is of type `A`.
    #[must_use]
    pub fn receiver<A: ChildOf>(&self) -> Option<ActorRef<A>> {
        let is_me = self.source == self.me;
        let is_type = self.declared.id() == KindId::of::<A>();
        let is_receiver = is_me && is_type;

        is_receiver.then(|| ActorRef::new(self.source))
    }

    /// It, when it is the actor directly above the receiver, and sent the mail as one of type `P`.
    #[must_use]
    pub fn parent<P: ChildOf>(&self) -> Option<ActorRef<P>> {
        let is_parent = self.parent_seat() == Some(self.source);
        let is_type = self.sent_as.is(KindId::of::<P>());
        let is_admitted = is_parent && is_type;

        is_admitted.then(|| ActorRef::new(self.source))
    }

    /// It, when it is directly beneath the receiver, a child the receiver made before this step, and sent the mail as
    /// one of type `T`.
    #[must_use]
    pub fn child<T: ChildOf>(&self) -> Option<ActorRef<T>> {
        let is_child = self.made.has_made(self.source.id);
        let is_type = self.sent_as.is(KindId::of::<T>());
        let is_admitted = is_child && is_type;

        is_admitted.then(|| ActorRef::new(self.source))
    }

    /// Whether the type the sender sent the mail as, `sent_as`, keeps every kind of the protocol `proving` reads; when
    /// it does, relies on the sender for the protocol, held by the receiver, as a cast relies on its actor (ADR-0054).
    /// The stamp alone decides: a sender relied on for the protocol keeps it now, but may have sent the mail from code
    /// that did not.
    ///
    /// Only native code reads the engine's stamp, and holds its proofs itself; a guest's guard proves through its host,
    /// which holds them for it.
    #[allow(clippy::inline_always, reason = "once for every guard that proves a sender, with the kinds to fold")]
    #[inline(always)]
    fn proves(&self, sent_as: &SentAs, proving: &Proving) -> bool {
        let SentAs::Actor(declared) = sent_as else {
            return false;
        };

        // A native sender never moves, so its stamp is all a proof of it reads, and most are native.
        match declared.listing(proving) {
            Listing::Fixed(kept) => kept,
            Listing::Moves => self.proves_guest(declared, proving),
        }
    }

    /// As [`Self::proves`], of a guest sender that sent the mail as `declared`: kept out of line, as most senders are
    /// native. What the receiver holds, and the turn's effects, are borrowed only here.
    #[inline(never)]
    fn proves_guest(&self, declared: &DeclaredRef, proving: &Proving) -> bool {
        let kept = proving.kept_by(declared);
        if !kept {
            return false;
        }
        let mut relying = self.relying.borrow_mut();
        let (held, effects) = &mut *relying;
        let on = self.source.id;
        // A proof the receiver made before of the same stamp writes nothing.
        if let Reliant::Here(held) = held
            && !held.proven(on, proving, declared)
        {
            let relying = proving.relying().iter().copied();
            let table = self.table;
            held.rely((self.me, on), (proving.id(), declared.clone()), relying, (&|id| !table.held(id), effects));
        }

        true
    }

    /// The receiver's parent, and its seat: none for a root.
    const fn parent_seat(&self) -> Option<Seated> {
        match self.above {
            Above::Chassis => None,
            Above::Actor(parent, _) | Above::Elsewhere(parent) => Some(*parent),
        }
    }
}
