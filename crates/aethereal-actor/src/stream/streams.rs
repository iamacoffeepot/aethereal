//! The asker's side of its streams: opening them, taking their parts, stopping them, and their answers (ADR-0017).

use super::{Enough, More, Number, Open, Part, Stream, Streamed};
use crate::{Answer, Answered, Due, Handles, Mailing, ProtocolRef, Receives, Turn, Unanswered};
use aethereal_data::{ActorId, Bound, EncodeError, Plain};
use alloc::collections::BTreeMap;
use core::num::NonZeroU32;

/// The streams of `S` an actor has opened and not yet had answered, each with the `C` it keeps for it (ADR-0017).
///
/// It numbers each stream it opens, and keeps each stream's receiver at most
/// `window` parts ahead of what the actor has taken: it grants that many as
/// the stream opens, and one more for each part taken. An actor keeps one for
/// each protocol it opens streams through, as it handles each answer kind with
/// one kind of context. It is a field of its holder's state.
#[derive(Bound)]
pub struct Streams<S: Stream, C> {
    window: u32,
    next: u64,
    open: BTreeMap<u64, Opened<S, C>>,
}

/// A part an actor took: the stream it belongs to, what it carries, and what the actor keeps for the stream.
pub struct Taken<'s, S: Stream, C> {
    /// The stream's number, to stop it by.
    pub number: Number,
    /// What the part carries.
    pub value: S::Part,
    /// What the actor keeps for the stream.
    pub kept: &'s mut C,
}

/// One stream opened: whom it was asked of, whether parts are still taken, and what the asker keeps for it.
#[derive(Bound)]
struct Opened<S: Stream, C> {
    receiver: ProtocolRef<Streamed<S>>,
    flow: Flow,
    kept: C,
}

/// Whether the asker still takes a stream's parts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
enum Flow {
    Flowing,
    Stopped,
}

impl<S: Stream, C> Opened<S, C> {
    /// Whether a part from `sender` is taken: it comes from the receiver, and the stream is not stopped.
    fn takes_from(&self, sender: ActorId) -> bool {
        let from_receiver = self.receiver.id() == sender;
        let flowing = self.flow == Flow::Flowing;

        from_receiver && flowing
    }
}

impl<S: Stream, C> Streams<S, C> {
    /// None open, each to be kept at most `window` parts ahead.
    #[must_use]
    pub const fn new(window: NonZeroU32) -> Self {
        Self { window: window.get(), next: 0, open: BTreeMap::new() }
    }

    /// Opens a stream of `S` asked of `receiver` with `request`, keeping `kept` for it, and grants the receiver its
    /// first `window` parts, from a turn or a `begin`. Answers the stream's number.
    ///
    /// Opens with [`Due::Never`], never inheriting a request's deadline from the turn that opens it (ADR-0041). Use
    /// [`open_within`](Self::open_within) when a stream carries a deadline of its own.
    ///
    /// It builds only when the actor handles the stream's parts and its answer, and the turn's or the `begin`'s sends
    /// list the request and the credit.
    ///
    /// # Errors
    ///
    /// Why the request or the credit could not be written. Nothing is opened.
    pub fn open<'a, T, A>(
        &mut self,
        turn: &mut T,
        receiver: ProtocolRef<Streamed<S>>,
        request: S::Open,
        kept: C,
    ) -> Result<Number, EncodeError>
    where
        T: Mailing<'a, A>,
        A: Handles<Part<S>> + Receives<Answer<S::Done, Number>>,
    {
        self.open_within(turn, receiver, request, kept, Due::Never)
    }

    /// Opens a stream of `S` as [`open`](Self::open) does, due by `due` (ADR-0041).
    ///
    /// If the deadline passes before the receiver ends the stream, the asker's answer handler receives
    /// [`Answered::No(Unanswered::Expired)`](Unanswered::Expired), and [`answered`](Self::answered) sends [`Enough`]
    /// so the receiver frees what it held for the stream.
    ///
    /// # Errors
    ///
    /// Why the request or the credit could not be written. Nothing is opened.
    pub fn open_within<'a, T, A>(
        &mut self,
        turn: &mut T,
        receiver: ProtocolRef<Streamed<S>>,
        request: S::Open,
        kept: C,
        due: impl Into<Due>,
    ) -> Result<Number, EncodeError>
    where
        T: Mailing<'a, A>,
        A: Handles<Part<S>> + Receives<Answer<S::Done, Number>>,
    {
        let number = Number::new(self.next);
        let credit = More::new::<S>(number.get(), self.window);

        turn.toward(receiver).within(due).ask(&Open::new(number.get(), request), &number)?.send(&credit)?;

        self.next += 1;
        self.open.insert(number.get(), Opened { receiver, flow: Flow::Flowing, kept });

        Ok(number)
    }

    /// What `part` carries, taken for its stream, granting the receiver one more part: none, and no credit, when the
    /// part is of no stream open, of one stopped, or from an actor that is not its receiver.
    ///
    /// # Errors
    ///
    /// Why the credit could not be written.
    pub fn part<A>(&mut self, turn: &mut Turn<'_, A>, part: Part<S>) -> Result<Option<Taken<'_, S, C>>, EncodeError> {
        let sender = turn.sender().id();
        let (number, value) = part.into_parts();
        let Some(opened) = self.open.get_mut(&number) else {
            return Ok(None);
        };
        if !opened.takes_from(sender) {
            return Ok(None);
        }

        turn.to(opened.receiver).send(&More::new::<S>(number, 1))?;

        Ok(Some(Taken { number: Number::new(number), value, kept: &mut opened.kept }))
    }

    /// What `part` carries, taken for its stream as [`part`](Self::part) takes it, but granting the receiver nothing
    /// for it: the actor grants it later, with [`grant`](Self::grant), once it can take more. Its receiver is kept
    /// that many parts nearer the window's end, and stops at it.
    pub fn part_held<A>(&mut self, turn: &Turn<'_, A>, part: Part<S>) -> Option<Taken<'_, S, C>> {
        let sender = turn.sender().id();
        let (number, value) = part.into_parts();
        let opened = self.open.get_mut(&number)?;
        if !opened.takes_from(sender) {
            return None;
        }

        Some(Taken { number: Number::new(number), value, kept: &mut opened.kept })
    }

    /// Grants the receiver of the stream `number` `parts` more: the parts the actor took with
    /// [`part_held`](Self::part_held) and now can take again. Answers false, and sends nothing, when the stream is not
    /// open or is stopped.
    ///
    /// # Errors
    ///
    /// Why the credit could not be written.
    pub fn grant<A>(&mut self, turn: &mut Turn<'_, A>, number: Number, parts: NonZeroU32) -> Result<bool, EncodeError> {
        let Some(opened) = self.open.get(&number.get()) else {
            return Ok(false);
        };
        if opened.flow == Flow::Stopped {
            return Ok(false);
        }

        turn.to(opened.receiver).send(&More::new::<S>(number.get(), parts.get()))?;

        Ok(true)
    }

    /// Stops the stream `number`: its receiver is told, and its parts that arrive after are passed over. Its answer
    /// still comes, and [`answered`](Self::answered) hands back what the actor kept. Answers false, and sends
    /// nothing, when the stream is not open or is stopped already.
    ///
    /// # Errors
    ///
    /// Why the stop could not be written. The stream is then not stopped.
    pub fn stop<A>(&mut self, turn: &mut Turn<'_, A>, number: Number) -> Result<bool, EncodeError> {
        let Some(opened) = self.open.get_mut(&number.get()) else {
            return Ok(false);
        };
        if opened.flow == Flow::Stopped {
            return Ok(false);
        }

        turn.to(opened.receiver).send(&Enough::new::<S>(number.get()))?;
        opened.flow = Flow::Stopped;

        Ok(true)
    }

    /// What the actor kept for the stream `number`, which its answer has ended: none when the stream is not open here.
    ///
    /// When `answered` is [`Answered::No(Unanswered::Expired)`](Unanswered::Expired) and the stream has not already
    /// been stopped, sends [`Enough`] to the receiver so its [`Serving`](super::Serving) frees what it held for the
    /// stream (ADR-0041).
    ///
    /// # Errors
    ///
    /// Why the stop on expiry could not be written. The stream is then left open here.
    pub fn answered<A>(
        &mut self,
        turn: &mut Turn<'_, A>,
        answered: &Answered<S::Done>,
        number: Number,
    ) -> Result<Option<C>, EncodeError> {
        let Some(opened) = self.open.get(&number.get()) else {
            return Ok(None);
        };
        let expired = matches!(answered, Answered::No(Unanswered::Expired));
        let flowing = opened.flow == Flow::Flowing;
        if expired && flowing {
            turn.to(opened.receiver).send(&Enough::new::<S>(number.get()))?;
        }

        Ok(self.open.remove(&number.get()).map(|opened| opened.kept))
    }

    /// How many streams are open.
    #[must_use]
    pub fn len(&self) -> usize {
        self.open.len()
    }

    /// Whether no stream is open.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.open.is_empty()
    }
}
