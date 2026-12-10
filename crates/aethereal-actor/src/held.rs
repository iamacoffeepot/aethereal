//! Held requests: a request an actor answers in a later turn than the one that handled it, and what the engine keeps
//! of the debt until it is answered (ADR-0017).

use crate::{Due, Fault, Seated, Within};
use aethereal_data::{
    ActorId, Boundary, Decode, DecodeError, Element, Encode, EncodeError, Field, KindId, Plain, Reader, Schema, Shape,
    Writer,
};
use core::any;
use core::fmt;
use core::marker::PhantomData;
use core::mem;

/// A request this actor owes an answer of kind `A`, held from the turn that handled it to answer in a later one
/// (ADR-0017).
///
/// It is neither `Clone` nor `Copy`, and [`Turn::answer`](crate::Turn::answer) takes it by value, so it answers once.
/// It crosses [`Within`] and no other boundary, so it is kept in the actor's state or in what it keeps for a request
/// of its own, and is never mail. One that is dropped without an answer is answered by the engine, once the step that
/// dropped it is folded, that the request went unanswered.
///
/// It carries the request's deadline, [`due`](Self::due), for a holder that waits on something other than an ask of
/// its own (ADR-0041).
#[must_use = "a request held is answered, or the engine says it went unanswered"]
pub struct Held<A> {
    owed: Owed,
    /// When the request's asker stops waiting for its answer.
    due: Due,
    of: PhantomData<fn() -> A>,
}

/// A debt an actor holds: who holds it, who asked, and the asker's count of the request (ADR-0017).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Owed {
    pub holder: Seated,
    pub asker: Seated,
    pub request: u64,
}

/// What a turn did to the debts its actor holds, for the engine to file once the turn has run (ADR-0017).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Owes {
    /// It held the request it handled, to answer with a kind `answer` names.
    Holds { owed: Owed, answer: KindId },
    /// It answered a debt with a kind `answer` names.
    Answers { owed: Owed, answer: KindId },
}

impl Owes {
    /// The debt it answers, when it answers one.
    #[must_use]
    pub const fn answered(&self) -> Option<Owed> {
        match self {
            Self::Answers { owed, .. } => Some(*owed),
            Self::Holds { .. } => None,
        }
    }

    /// The kind the request it holds is to be answered with, when it holds one.
    #[must_use]
    pub const fn held(&self) -> Option<KindId> {
        match self {
            Self::Holds { answer, .. } => Some(*answer),
            Self::Answers { .. } => None,
        }
    }
}

impl<A> Held<A> {
    /// The debt `owed` names, of a request due as `due` says, held by one more value.
    pub(crate) const fn new(owed: Owed, due: Due) -> Self {
        Self { owed, due, of: PhantomData }
    }

    /// When the request's asker stops waiting for its answer: for a holder that waits on something other than an ask of
    /// its own, or asks for it from a later turn, `turn.to(target).within(held.due())` (ADR-0041). An ask made in the
    /// turn that held it inherits it already.
    #[must_use]
    pub const fn due(&self) -> Due {
        self.due
    }

    /// The debt it names.
    pub(crate) const fn owed(&self) -> Owed {
        self.owed
    }

    /// The debt it names, used up: a debt answered is no longer held.
    pub(crate) fn into_owed(self) -> Owed {
        let owed = self.owed;
        mem::forget(self);

        owed
    }
}

impl<A> Drop for Held<A> {
    fn drop(&mut self) {
        holders::change(self.owed, -1);
    }
}

impl<A> fmt::Debug for Held<A> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Held<{}>({:?})", any::type_name::<A>(), self.owed)
    }
}

/// A held request is its debt in bytes, and the request's deadline.
impl<A> Schema for Held<A> {
    const SHAPE: Shape = Shape::Struct {
        name: "Held",
        fields: &[
            Field { name: "holder", shape: u64::SHAPE },
            Field { name: "holder_seat", shape: u64::SHAPE },
            Field { name: "asker", shape: u64::SHAPE },
            Field { name: "asker_seat", shape: u64::SHAPE },
            Field { name: "request", shape: u64::SHAPE },
            Field { name: "due", shape: Due::SHAPE },
        ],
    };
}

/// A held debt owned by a [`Written`](crate::Written) buffer: increments its debt's holder count when recorded and
/// decrements it when dropped, so dropping or cloning `Written` keeps holder counts exact (ADR-0017).
#[derive(Debug, PartialEq, Eq)]
pub struct Debt(Owed);

impl Debt {
    /// Claims one holder count for `owed`.
    pub fn hold(owed: Owed) -> Self {
        holders::change(owed, 1);

        Self(owed)
    }

    /// Transfers ownership of this holder count across a guest boundary without decrementing it.
    #[cfg(feature = "guest")]
    pub fn transfer(self) {
        mem::forget(self);
    }
}

impl Clone for Debt {
    fn clone(&self) -> Self {
        Self::hold(self.0)
    }
}

impl Drop for Debt {
    fn drop(&mut self) {
        holders::change(self.0, -1);
    }
}

/// Bytes a held request is written into hold its debt as well, via `Debt` on [`Written`](crate::Written), so
/// dropping or cloning the bytes keeps the holder count exact and decoding from tracked bytes claims a count of its
/// own (ADR-0017).
impl<A> Encode<Within> for Held<A> {
    fn encode(&self, out: &mut Writer<'_, Within>) -> Result<(), EncodeError> {
        let Owed { holder, asker, request } = self.owed;
        holder.id.bits().encode(out)?;
        holder.seat.number().encode(out)?;
        asker.id.bits().encode(out)?;
        asker.seat.number().encode(out)?;
        request.encode(out)?;
        self.due.encode(out)?;
        out.offers().hold_debt(self.owed);

        Ok(())
    }
}

impl<A> Decode<Within> for Held<A> {
    fn decode(input: &mut Reader<'_, Within>) -> Result<Self, DecodeError> {
        let holder = seated(input)?;
        let asker = seated(input)?;
        let request = u64::decode(input)?;
        let due = Due::decode(input)?;
        let owed = Owed { holder, asker, request };
        input.offers().recount_debt(owed);

        Ok(Self::new(owed, due))
    }
}

impl<B: Boundary, A> Element<B> for Held<A> {}

/// An actor and its seat, read as a held request writes them.
fn seated(input: &mut Reader<'_, Within>) -> Result<Seated, DecodeError> {
    let id = ActorId::new(u64::decode(input)?);
    let seat = crate::SeatNumber::new(u64::decode(input)?);

    Ok(Seated { id, seat })
}

/// The reason of a turn that held a request where none is owed, the mail it handles being no request or one already
/// answered, or that answered a debt its actor does not hold of that kind (ADR-0017).
#[derive(Debug, PartialEq, Eq, Plain)]
#[kind(name = "aether.actor.not_owed")]
pub struct NotOwed;

impl From<NotOwed> for Fault {
    fn from(_: NotOwed) -> Self {
        Self::bare::<NotOwed>()
    }
}

/// How many values hold each debt, as they change on a worker: noted as values are made, written and dropped, and
/// taken by the engine after each part it runs, as [`pins`](crate::pins) are for blobs (ADR-0017).
#[cfg(feature = "std")]
pub mod holders {
    use super::Owed;
    use alloc::vec::Vec;
    use core::cell::RefCell;
    use core::mem;

    /// One change to how many values hold one debt.
    pub type Change = (Owed, i64);

    /// Whether this thread notes changes: only while the engine runs a share on it.
    enum Buffer {
        Closed,
        /// The changes noted since they were last taken.
        Open(Vec<Change>),
    }

    std::thread_local! {
        static OWN: RefCell<Buffer> = const { RefCell::new(Buffer::Closed) };
    }

    /// Notes that the debt `owed` names is held by `by` more values: by values made here, or, for a guest's host, by
    /// those its guest says its call made (ADR-0015). Nothing is noted where no engine runs: a debt dropped there is
    /// dropped with its engine.
    pub fn change(owed: Owed, by: i64) {
        // A thread being torn down has nothing left to note into.
        let _ = OWN.try_with(|own| {
            if let Buffer::Open(changes) = &mut *own.borrow_mut() {
                changes.push((owed, by));
            }
        });
    }

    /// Begins noting changes on this thread, into `room`, emptied and kept for its room.
    pub fn open(room: Vec<Change>) {
        debug_assert!(room.is_empty(), "changes are noted into an empty list");
        OWN.with(|own| *own.borrow_mut() = Buffer::Open(room));
    }

    /// Adds the changes noted since they were last taken to `into`, and goes on noting.
    pub fn take(into: &mut Vec<Change>) {
        OWN.with(|own| {
            // Most of the time nothing has changed since they were last taken.
            if let Buffer::Open(changes) = &mut *own.borrow_mut()
                && !changes.is_empty()
            {
                into.append(changes);
            }
        });
    }

    /// Stops noting changes on this thread, and answers with the list they were noted into, for its room.
    /// Runs `run` with the changes to debts' holders noted into a list of its own, and answers with what it returned and
    /// the changes: for a blocking turn, run on a thread of the host's crew apart from the steps, whose changes are
    /// noted again in the step it lands in (ADR-0072). Whatever list the thread had open is put back after.
    pub fn apart<R>(run: impl FnOnce() -> R) -> (R, Vec<Change>) {
        let had = OWN.with(|own| mem::replace(&mut *own.borrow_mut(), Buffer::Open(Vec::new())));
        let ran = run();
        let changes = OWN.with(|own| match mem::replace(&mut *own.borrow_mut(), had) {
            Buffer::Open(changes) => changes,
            Buffer::Closed => Vec::new(),
        });

        (ran, changes)
    }

    #[must_use]
    pub fn close() -> Vec<Change> {
        OWN.with(|own| match mem::replace(&mut *own.borrow_mut(), Buffer::Closed) {
            Buffer::Open(changes) => changes,
            Buffer::Closed => Vec::new(),
        })
    }
}

/// Without std no engine runs, and nothing is noted.
#[cfg(not(feature = "std"))]
mod holders {
    use super::Owed;

    pub(crate) const fn change(_: Owed, _: i64) {}
}
