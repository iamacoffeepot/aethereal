//! A turn: what an actor asks of the engine while it handles one item (ADR-0009).

mod asked;
mod beginning;
mod ending;
mod hosted;
mod mode;
#[cfg(feature = "std")]
mod origin;
mod read;
mod refused;
#[cfg(feature = "std")]
mod relay;
mod seat;
mod spawn;
#[cfg(test)]
mod tests;
mod to;

pub use asked::{Above, Asked, Buffers, Stood};
pub use beginning::Beginning;
pub use ending::{Closing, Ending, Why};
pub use hosted::{
    Broke, Cancelled, FalseRely, FalseSend, FalseStage, FalseWatch, Forged, Garbled, Hosted, Request, Trapped,
    Unspawned,
};
pub use mode::{Blocking, BlockingTurn, Interrupt, SyncTurn, TurnMode};
#[cfg(feature = "std")]
pub use origin::Origin;
pub use read::StoodUp;
pub use refused::{Dependent, Refused};
#[cfg(feature = "std")]
pub use relay::{Apart, Landed, Landing, Relayed, Relaying, TurnPanicked};
#[cfg(feature = "std")]
pub use seat::PublishedHead;
pub use spawn::Spawn;
pub use to::{Leaves, Lives, Toward, Vantage};

use crate::guard::{Anyone, Guard, Sender, SenderType};
use crate::{
    Actor, ActorRef, Actors, Askable, ChildOf, Children, Declared, Due, Effect, Ended, EngineStats, ErasedActorRef,
    Fault, Findable, Forwarded, Given, Handle, Held, Instances, Keeps, Later, Level, Line, Listed, Logged, MailId,
    Moves, NotOwed, On, ParentOf, Parented, ProtocolRef, Reachable, Receives, Recent, RecentStalls, Resource, Seated,
    Stage, Table, Tie, Time, Unreadable, Untaken, Watchable, What, Within,
};
use crate::{Answer, Cancels, Job, JobId, Uncancellable, Unrun};
#[cfg(feature = "std")]
use crate::{BlobId, Buffer, LiveGuest, Pool, Relying, Stored};
use crate::{Bytes, CompiledCode, Publisher, Unfit};
#[cfg(feature = "std")]
use aethereal_data::Digest;
use aethereal_data::{ActorId, ActorPath, Decode, Encode, EncodeError, Kind, KindId, KindName, PathSegment};
#[cfg(feature = "std")]
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::fmt;
use core::marker::PhantomData;
use core::ops::{Deref, DerefMut};

use asked::has_ended;
use seat::{Owing, Replying, Seat, SentType, delegate_seat_common, delegate_seat_lookup};

/// What logs as one actor in its turn, and does nothing else (ADR-0009): lent by a turn to a helper that logs.
pub struct Logger<'t> {
    me: Seated,
    asked: &'t mut Asked,
}

impl Logger<'_> {
    /// Logs `text` at `level`, as the turn that lent this does. The line is kept when the turn fails. A text whose
    /// `Display` fails logs nothing.
    pub fn log(&mut self, level: Level, text: impl fmt::Display) {
        if let Ok(text) = self.asked.arena.write_text(text) {
            self.asked.buffers.lines.push(Line { by: self.me, level, text });
        }
    }
}

/// Where in its chain the item a turn handles came: the chain's first mail, and how far down it the item is
/// (ADR-0012).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Chain {
    /// The first mail of the chain.
    pub root: MailId,
    /// How far down the chain the item is. Mail the turn sends is one deeper.
    pub depth: u32,
}

/// A turn as the engine opens it, before the handler it runs is known: what [`Runs::turn`](crate::Runs::turn) is given.
pub struct Turning<'a> {
    me: Seated,
    path: &'a ActorPath,
    above: &'a Above,
    table: &'a dyn Table,
    made: &'a dyn Children,
    asked: &'a mut Asked,
    /// The instances of the actor's part, lent for the turn (ADR-0015).
    instances: &'a mut Instances,
    keeps: Keeps<'a>,
    sent: u64,
    source: Seated,
    chain: Chain,
    /// What the item is to a request (ADR-0017).
    tie: Tie,
    /// When the request the item is stops being waited for: `Never` for an item that is no request (ADR-0041).
    due: Due,
    /// What asks the turn to stop, set apart from it by its actor's parent or its deadline: a blocking turn's, and none
    /// for a sync one, whose path never reads it (ADR-0072).
    cancel: Option<&'a dyn Cancels>,
    /// The id of the mail the item is, when the engine handed it from a stream: what a blocking actor's stand-in finds
    /// the resources that came with it by, to carry them to the turn that handles it (ADR-0010, ADR-0072).
    mail: Option<MailId>,
}

impl<'a> Turning<'a> {
    /// The turn of the actor `me` names, at `path`, reading `table`, adding to `asked`, lent its part's `instances`
    /// and reaching what it keeps through `keeps`, which handles an item from the actor `source` names, at `chain`,
    /// and has sent `sent` pieces of mail before it, the item being to a request what `tie` says, and that request due
    /// as `due` says.
    ///
    /// For the engine. `table` answers for the step's start and for what this actor has spawned since.
    #[allow(clippy::too_many_arguments, reason = "what a turn is opened with, each fixed by the engine")]
    #[must_use]
    pub const fn new(
        me: Seated,
        path: &'a ActorPath,
        above: &'a Above,
        table: &'a dyn Table,
        made: &'a dyn Children,
        asked: &'a mut Asked,
        instances: &'a mut Instances,
        keeps: Keeps<'a>,
        sent: u64,
        source: Seated,
        chain: Chain,
        tie: Tie,
        due: Due,
    ) -> Self {
        Self {
            me,
            path,
            above,
            table,
            made,
            asked,
            instances,
            keeps,
            sent,
            source,
            chain,
            tie,
            due,
            cancel: None,
            mail: None,
        }
    }

    /// The same turn, of the mail `mail` names: what a blocking actor's stand-in carries the resources that came with
    /// it by (ADR-0010, ADR-0072).
    #[must_use]
    pub const fn with_mail(self, mail: MailId) -> Self {
        Self { mail: Some(mail), ..self }
    }

    /// The same turn, which `cancel` asks to stop: a blocking turn's, whose engine asks it apart from it (ADR-0072).
    #[must_use]
    pub const fn cancelled_by(self, cancel: &'a dyn Cancels) -> Self {
        Self { cancel: Some(cancel), ..self }
    }

    /// What asks the turn to stop: none for a sync turn. A host that runs the turn's code where it can stop it apart
    /// from the code, as one that traps a guest's instance, reads it and registers that stop with it (ADR-0072).
    #[must_use]
    pub const fn cancels(&self) -> Option<&'a dyn Cancels> {
        self.cancel
    }

    /// The source of the item the turn handles.
    #[must_use]
    pub const fn source(&self) -> Seated {
        self.source
    }

    /// Where the item the turn handles stands in its chain.
    #[must_use]
    pub const fn chain(&self) -> Chain {
        self.chain
    }

    /// The actor whose turn it is.
    #[must_use]
    pub const fn me(&self) -> Seated {
        self.me
    }

    /// What the item the turn handles is to a request (ADR-0017).
    #[must_use]
    pub const fn tie(&self) -> Tie {
        self.tie
    }

    /// The turn of an item that was not handed to its handler, as `untaken` says why: one whose mail did not read
    /// does not fail, and asks the engine to answer it `Unreadable` when it is a request and otherwise drop it, as the
    /// actor's log records; one whose kept part did not read fails (ADR-0017). Out of line, as most items read.
    #[cold]
    #[inline(never)]
    pub(crate) fn untaken(self, untaken: Untaken) -> Result<(), Fault> {
        match untaken {
            Untaken::Unread(reason) => {
                self.asked.buffers.effects.push(Effect::new(self.me, What::Unread(reason)));

                Ok(())
            }
            Untaken::Failed(fault) => Err(fault),
        }
    }

    /// The source of the item the turn handles, which sent it as `sender_type`, as the guard of a handler of an actor
    /// whose type declares `declared` reads it (ADR-0058). A guard reads only what was fixed when the mail was sent,
    /// and what is fixed of the receiver: what the receiver holds of its proofs is read only to rely on a sender a
    /// guard proves (ADR-0054).
    pub(crate) fn sender<'t>(&'t mut self, declared: &'t Declared, sender_type: SenderType<'t>) -> Sender<'t> {
        let relying = (self.keeps.reliant(), &mut self.asked.buffers.effects, self.table);

        Sender::new(self.source, sender_type, self.me, declared, self.above, self.made, relying)
    }

    /// The turn of the handler of `A`, whose type declares `declared`, and whose guard `F` checked the sender as
    /// `from`.
    pub(crate) fn declaring<A: Actor, F: Guard<A>>(
        self,
        _declared: &'static Declared,
        from: F::Sent,
    ) -> Turn<'a, A, F, A::Mode> {
        let Self {
            me, path, above, table, made, asked, instances, keeps, sent, source, chain, tie, due, cancel, ..
        } = self;
        let (keeps, pool, held) = keeps.split(asked.most_kept_bytes);
        let seat = Seat {
            me,
            path,
            above,
            table,
            made,
            asked,
            keeps,
            held,
            sent,
            sent_before: sent,
            declared: Declared::of_ref::<A>(),
            owing: Owing::Item(tie),
            due,
        };

        let of = PhantomData;

        Turn { doing: Doing { seat, instances, source, from, chain, cancel, of }, pool }
    }
}

/// What an actor of type `Me` asks of the engine while it handles one item, through a handler whose guard `F` checked
/// the sender (ADR-0009, ADR-0013, ADR-0058). Each send it makes is checked at its call (ADR-0059).
///
/// Each ask adds an effect to the turn's buffer of its class, and nothing asked for happens
/// until the turn has returned `Ok`. Each read answers from the table of
/// actors as it stood when the turn's step began.
///
/// It is two parts, borrowed apart with [`Self::split`] as a slice is with `split_at_mut`: what the turn does, a
/// [`Doing`], which it reads and is called as, and the buffers its actor keeps, a [`Pool`], which hands out buffers to
/// fill and put (ADR-0042). A buffer borrows the pool and not the turn, so the turn sends, reads, and puts while one is
/// held.
///
/// Its color `M` is its actor's: [`SyncTurn`], the default, for a turn run inside a step, and [`Blocking`] for one run
/// apart from the steps, whose type has no method that reads the live table or stands something up beside the steps
/// (ADR-0072). What a blocking turn may not do does not build:
///
/// ```compile_fail,E0599
/// use aethereal_actor::{BlockingTurn, Fault, actor};
/// use aethereal_data::Plain;
///
/// #[derive(Plain)]
/// #[kind(name = "aether.doc.squeeze")]
/// struct Squeeze;
///
/// #[derive(Plain)]
/// #[kind(name = "aether.doc.press")]
/// struct Press;
///
/// #[actor(blocking)]
/// impl Press {
///     fn begin(press: Press) -> Result<Self, Fault> {
///         Ok(press)
///     }
///
///     #[tell]
///     fn squeeze(&mut self, _: Squeeze, turn: &mut BlockingTurn<'_, Self>) -> Result<(), Fault> {
///         // A blocking turn reads no live table.
///         let _ = turn.resolve(turn.path());
///
///         Ok(())
///     }
/// }
/// ```
pub struct Turn<'a, Me, F: Guard<Me> = Anyone, M = SyncTurn> {
    doing: Doing<'a, Me, F, M>,
    pool: Pool<'a>,
}

impl<'a, Me, F: Guard<Me>, M> Turn<'a, Me, F, M> {
    /// What the turn does, and the buffers its actor keeps, borrowed apart: a buffer the pool hands out borrows the
    /// pool alone, so what the turn does stays free to use, and put it, while the buffer is held (ADR-0042).
    ///
    /// ```
    /// use aethereal_actor::{Bytes, Fault, Turn, actor};
    /// use aethereal_data::Plain;
    ///
    /// #[derive(Plain)]
    /// #[kind(name = "aether.doc.greet")]
    /// struct Greet;
    ///
    /// # #[derive(aethereal_data::Bound)]
    /// # #[kind(name = "aether.doc.greeter")]
    /// struct Greeter {
    ///     greeting: Vec<Bytes>,
    /// }
    ///
    /// #[actor]
    /// impl Greeter {
    /// #     fn begin(_: Greet) -> Result<Self, Fault> { Ok(Self { greeting: Vec::new() }) }
    /// #
    ///     #[tell]
    ///     fn greet(&mut self, _: Greet, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
    ///         let (turn, pool) = turn.split();
    ///         let mut buffer = pool.buffer(5);
    ///         buffer.extend_from_slice(b"hello");
    ///         if let Ok(greeting) = turn.put(buffer) {
    ///             self.greeting.push(greeting);
    ///         }
    ///
    ///         Ok(())
    ///     }
    /// }
    /// ```
    pub const fn split(&mut self) -> (&mut Doing<'a, Me, F, M>, &mut Pool<'a>) {
        (&mut self.doing, &mut self.pool)
    }

    /// Runs `run` on the same turn with its guard set aside, as the turn of a handler that takes its kind from
    /// [`Anyone`]: code written for any sender, such as a screen's methods, which a guarded handler calls. What `run`
    /// asks is asked of this turn, and the sender it reads is the same, as it came, for the guard checked it already
    /// (ADR-0058).
    pub fn unguarded<R>(&mut self, run: impl FnOnce(&mut Turn<'_, Me, Anyone, M>) -> R) -> R {
        let Self { doing, pool } = self;
        let Doing { seat, instances, source, from: _, chain, cancel, of } = doing;
        let mut lent = Turn {
            doing: Doing {
                seat: seat.reborrow(),
                instances,
                source: *source,
                from: ErasedActorRef::new(*source),
                chain: *chain,
                cancel: *cancel,
                of: *of,
            },
            pool: pool.reborrow(),
        };
        let ran = run(&mut lent);
        let counted = lent.doing.seat.counted();
        seat.restore(counted);

        ran
    }

    /// A buffer with room for at least `room` bytes from the turn's [`Pool`], as [`Pool::buffer`] hands one out. It
    /// borrows the whole turn: to send, read, or put while it is held, take it from the pool [`Self::split`] lends
    /// apart instead (ADR-0042).
    #[must_use]
    pub fn buffer(&mut self, room: usize) -> Buffer<'_> {
        self.pool.buffer(room)
    }

    /// The actor `target` refers to, as [`Doing::to`] answers, called on the turn whole so a target the turn reads
    /// itself is read in the call, as in `turn.to(turn.me())`.
    pub fn to<R: Reachable<Me>>(&mut self, target: R) -> Toward<'_, 'a, Me, R::Through, R::At, Lives> {
        self.doing.to(target)
    }

    /// Whether this turn's actor has been asked to stop: by its parent, through [`Doing::interrupt`], or by its
    /// deadline, as the engine reads it (ADR-0072). Both end the blocking actor and discard any late landing, while
    /// fallible `BlockingTurn` resource operations fail fast with [`Cancelled`]; a tight CPU loop may also poll
    /// `is_cancelled()` to free its crew thread sooner. Never set for a sync turn, which nothing interrupts.
    #[must_use]
    pub fn is_cancelled(&self) -> bool {
        self.doing.cancel.is_some_and(Cancels::is_cancelled)
    }

    /// Answers the request `held` with `mail`, as [`Doing::answer`] does, called on the turn whole so the mail may be
    /// built from what the turn reads.
    ///
    /// An answer of another kind than the one the request was held to be answered with does not build:
    ///
    /// ```compile_fail,E0308
    /// use aethereal_actor::{Held, Turn};
    /// use aethereal_data::{EncodeError, Plain};
    ///
    /// #[derive(Plain)]
    /// #[kind(name = "aether.doc.tile_is")]
    /// struct TileIs;
    ///
    /// #[derive(Plain)]
    /// #[kind(name = "aether.doc.no_tile")]
    /// struct NoTile;
    ///
    /// fn answer<Me>(turn: &mut Turn<'_, Me>, held: Held<TileIs>) -> Result<(), EncodeError> {
    ///     turn.answer(held, &NoTile)
    /// }
    /// ```
    ///
    /// # Errors
    ///
    /// As [`Doing::answer`].
    pub fn answer<A: Kind + Encode<Actors>>(&mut self, held: Held<A>, mail: &A) -> Result<(), EncodeError> {
        self.doing.answer(held, mail)
    }
}

/// What only a sync turn does: run a job, which stands work up beside the steps (ADR-0018, ADR-0072).
impl<Me, F: Guard<Me>> Turn<'_, Me, F, SyncTurn> {
    /// Runs `job` outside the steps, on its host, keeping `context` until it is answered: the actor is handed what
    /// became of it with the context, as [`Answer<J::Done, C>`](crate::Answer), in a later step, as for a request it
    /// asked (ADR-0018). The job's id is its mail's: it takes the next count of what this actor sends.
    ///
    /// It builds only when the actor handles [`Answer<J::Done, C>`](crate::Answer):
    ///
    /// ```compile_fail,E0277
    /// use aethereal_actor::{Fault, Sleep, Turn, actor};
    /// use aethereal_data::Plain;
    ///
    /// #[derive(Plain)]
    /// #[kind(name = "aether.doc.nap")]
    /// struct Nap;
    ///
    /// #[derive(Plain)]
    /// #[kind(name = "aether.doc.napper")]
    /// struct Napper;
    ///
    /// // Handles no `Answer<Slept, Nap>`.
    /// #[actor]
    /// impl Napper {
    ///     fn begin(napper: Napper) -> Result<Self, Fault> {
    ///         Ok(napper)
    ///     }
    ///
    ///     #[tell]
    ///     fn nap(&mut self, nap: Nap, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
    ///         let until = turn.now();
    ///         turn.run(&Sleep { until }, &nap)?;
    ///
    ///         Ok(())
    ///     }
    /// }
    /// ```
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
        self.doing.seat.run(job, context, &mut self.pool)
    }

    /// Holds the request this turn handles and runs `job` for it, as [`Doing::forward`] asks an actor for it: the asker
    /// is answered as the job is, or with `unanswered` when the job answers nothing (ADR-0017, ADR-0018).
    ///
    /// # Errors
    ///
    /// As [`Self::run`].
    #[cfg(feature = "std")]
    pub fn forward_to_job<J>(&mut self, job: &J, unanswered: J::Done) -> Result<Later<J::Done>, Unrun>
    where
        J: Job,
        J::Done: Encode<Within> + Decode<Within> + 'static,
        Me: Receives<Answer<J::Done, Forwarded<J::Done>>>,
    {
        let (held, later) = self.hold();
        self.run(job, &Forwarded::new(held, unanswered, ()))?;

        Ok(later)
    }
}

impl<'a, Me, F: Guard<Me>, M> Deref for Turn<'a, Me, F, M> {
    type Target = Doing<'a, Me, F, M>;

    fn deref(&self) -> &Doing<'a, Me, F, M> {
        &self.doing
    }
}

impl<'a, Me, F: Guard<Me>, M> DerefMut for Turn<'a, Me, F, M> {
    fn deref_mut(&mut self) -> &mut Doing<'a, Me, F, M> {
        &mut self.doing
    }
}

/// What a turn does: every ask and read of a [`Turn`] but those of its buffers, which its [`Pool`] answers. A turn
/// is called as this, and is split into it and its pool with [`Turn::split`] (ADR-0042). Its color `M` is its turn's
/// (ADR-0072).
pub struct Doing<'a, Me, F: Guard<Me> = Anyone, M = SyncTurn> {
    seat: Seat<'a>,
    /// The instances of the actor's part, which a child spawned from a blob begins in (ADR-0015).
    instances: &'a mut Instances,
    /// The actor the item being handled comes from: whom the answer to a request reaches.
    source: Seated,
    /// The source as the handler's guard checked it (ADR-0058).
    from: F::Sent,
    chain: Chain,
    /// What asks the turn to stop, its actor's parent or its deadline: none for a sync turn (ADR-0072).
    cancel: Option<&'a dyn Cancels>,
    of: PhantomData<fn() -> (Me, M)>,
}

/// The target of a turn's sends and asks, chosen once.
impl<'a, Me, F: Guard<Me>, M> Doing<'a, Me, F, M> {
    /// The actor `target` refers to, at the typed path it is, or the several references it holds, as the target of
    /// the sends and asks that chain on what this answers (ADR-0016, ADR-0022). A path is found here, once, as a
    /// resolve sees it: each send and ask through it goes to the actor found then, and to none when the path held no
    /// live actor of its type.
    ///
    /// ```
    /// use aethereal_actor::{Fault, Turn, actor};
    /// use aethereal_data::Plain;
    ///
    /// #[derive(Plain)]
    /// #[kind(name = "aether.doc.knock")]
    /// struct Knock;
    ///
    /// #[derive(Plain)]
    /// #[kind(name = "aether.doc.door")]
    /// struct Door;
    ///
    /// #[actor]
    /// impl Door {
    ///     fn begin(door: Door) -> Result<Self, Fault> {
    ///         Ok(door)
    ///     }
    ///
    ///     #[tell]
    ///     fn knock(&mut self, _: Knock, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
    ///         turn.to(turn.me()).send(&Knock)?.send(&Knock)?;
    ///
    ///         Ok(())
    ///     }
    /// }
    /// ```
    pub fn to<R: Reachable<Me>>(&mut self, target: R) -> Toward<'_, 'a, Me, R::Through, R::At, Lives> {
        let at = target.at(&Vantage::new(&self.seat));

        Toward::new(&mut self.seat, at)
    }
}

impl<Me, F: Guard<Me>, M> Doing<'_, Me, F, M> {
    /// The actor this one stands beneath, typed by where its type stands: an [`ActorRef<P>`] beneath the one type
    /// `P`, an `Option<ActorRef<Self>>` beneath [`Recursive`](crate::Recursive), and an `Option<ErasedActorRef>`
    /// beneath [`Anywhere`](crate::Anywhere), none for a root (ADR-0022). It is the actor that spawned this one, live
    /// or not: mail to one that has ended is dropped. A root's turn has no `parent()`, as [`Beginning::parent`] shows.
    #[must_use]
    pub fn parent(&self) -> <Me::Parent as Parented<Me>>::Parent
    where
        Me: ChildOf,
        Me::Parent: Parented<Me>,
    {
        <Me::Parent as Parented<Me>>::parent(self.seat.above())
    }

    /// Answers `mail`, the answer its handler returned, to the source of the item being handled: what the engine does
    /// as the handler returns (ADR-0059).
    pub(crate) fn answer_now<K: Kind + Encode<Actors>>(&mut self, mail: &K) -> Result<(), EncodeError> {
        self.seat.reply(self.source, mail)
    }

    /// How the turn ends, once its handler has returned and its answer is sent: it fails with [`NotOwed`] when it held
    /// what it did not owe (ADR-0017).
    #[allow(clippy::inline_always, reason = "once for every turn, after the call to the handler")]
    #[inline(always)]
    pub(crate) fn settled(&self) -> Result<(), Fault> {
        if self.seat.owing == Owing::Misheld {
            return Err(Fault::bare::<NotOwed>());
        }

        Ok(())
    }

    /// Holds the request this turn handles, to answer with an `A` in a later turn through [`answer`](Self::answer)
    /// and the [`Held<A>`] it answers, beside the [`Later<A>`] the request's handler returns (ADR-0017, ADR-0059). The
    /// turn then owes the request nothing now, and an answer returned now is refused.
    ///
    /// It cannot fail. A turn that holds what it does not owe, its item no request, or one it has held or answered,
    /// fails with [`NotOwed`] once its handler returns, and the `Held` it is handed names no debt.
    pub fn hold<A: Kind>(&mut self) -> (Held<A>, Later<A>) {
        let source = self.source;
        let owed = match self.seat.hold(source, KindId::of::<A>()) {
            Ok(owed) => owed,
            Err(NotOwed) => self.seat.misheld(source),
        };

        (Held::new(owed, self.seat.due), Later::new())
    }

    /// Holds the request this turn handles and asks `mail` of `target` for it, whose answer is the request's own: the
    /// asker is answered as `target` answers, or with `unanswered` when it answers nothing (ADR-0017). The handler
    /// returns the [`Later`] this answers, and the actor's `#[answer]` of `A` hands the answer on with
    /// [`Forwarded::answer`].
    ///
    /// It is due when the request is, and builds as an ask of `target` does, for an actor that handles the answer with
    /// [`Forwarded<A>`]. An actor that asks in a later turn than the one that held the request, or that keeps something
    /// beside it, asks with a [`Forwarded`] it makes itself.
    ///
    /// # Errors
    ///
    /// Why `mail` or `unanswered` could not be written.
    pub fn forward<R, K, A, I>(&mut self, target: R, mail: &K, unanswered: A) -> Result<Later<A>, EncodeError>
    where
        R: Reachable<Me, At = Seated>,
        R::Through: Askable<Me, K, Forwarded<A>, I, Answer = A>,
        K: Kind + Encode<Actors>,
        A: Kind + Encode<Within>,
    {
        let (held, later) = self.hold();
        self.to(target).ask(mail, &Forwarded::new(held, unanswered, ()))?;

        Ok(later)
    }

    /// Answers the request `held` holds with `mail`, on this turn's chain (ADR-0017). Its asker held it to be answered
    /// with an `A`.
    ///
    /// The turn fails, with [`NotOwed`], when this actor holds no such debt: a held request read back from bytes that
    /// name another's, or one already answered.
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

    /// Keeps `value`, a resource this actor made, as its own, and answers with the handle to it (ADR-0010). Keeping
    /// is not an effect: it holds whether or not the turn goes on to fail.
    ///
    /// # Errors
    ///
    /// [`KeepsNothing`](crate::KeepsNothing) in a guest's code, which keeps nothing it makes.
    pub fn keep<R: Resource>(&mut self, value: R) -> Result<Handle<R>, Fault> {
        self.ensure_running()?;
        self.seat.keep(value)
    }

    /// The resource `handle` names, for this turn to use directly: only this actor holds the handle. It borrows the
    /// turn whole, so nothing the turn reads, such as a blob, may be held beside it: a resource used through a shared
    /// reference is reached with [`Self::resource`] instead.
    ///
    /// # Errors
    ///
    /// [`Cancelled`] when this blocking turn has been interrupted, [`NotHeld`](crate::NotHeld) when this actor holds
    /// no resource of type `R` under the handle's ticket, and [`KeepsNothing`](crate::KeepsNothing) in a guest's code.
    pub fn open<R: Resource>(&mut self, handle: &mut Handle<R>) -> Result<&mut R, Fault> {
        self.ensure_running()?;
        self.seat.open(handle)
    }

    /// The resource `handle` names, shared, as [`Self::open`] answers it: for a resource used through a shared
    /// reference, such as a socket, which the kernel writes and reads through `&` (`Write for &TcpStream`). A shared
    /// borrow of the turn, it may be held beside what the turn reads, so a connection writes blobs' bytes straight to
    /// its socket (ADR-0010, ADR-0042).
    ///
    /// # Errors
    ///
    /// As [`Self::open`].
    pub fn resource<R: Resource>(&self, handle: &Handle<R>) -> Result<&R, Fault> {
        self.ensure_running()?;
        self.seat.resource(handle)
    }

    /// Gives up the resource `handle` names, and answers with what names it on its way to a new owner, to send in
    /// mail. The resource goes with the one piece of mail that holds it, and when none does by the end of the turn,
    /// or the turn fails, it is dropped, as its log records. A blocking turn gives as a sync one does: what it gives
    /// goes with the mail that holds it once the turn lands (ADR-0010, ADR-0072).
    ///
    /// # Errors
    ///
    /// [`Cancelled`] when this blocking turn has been interrupted, or [`NotHeld`](crate::NotHeld) when this actor
    /// holds no resource of type `R` under the handle's ticket. A guest's code holds no values, so its give is a claim
    /// its host holds it to when it hands the turn back, and a false one fails the turn there with the same fault
    /// (ADR-0015).
    pub fn give<R: Resource>(&mut self, handle: Handle<R>) -> Result<Given<R>, Fault> {
        self.ensure_running()?;
        self.seat.give(handle)
    }

    /// Takes the resource `given` names as this actor's own, and answers with the handle to it. It is taken in the
    /// turn of the mail it came with; what that turn does not take is dropped, and recorded in this actor's log.
    ///
    /// # Errors
    ///
    /// [`Cancelled`] when this blocking turn has been interrupted, or [`NotHeld`](crate::NotHeld) when no resource of
    /// type `R` came under that ticket with the mail being handled, or it was taken already. In a guest's code the
    /// take is a claim its host holds it to, as a give is.
    pub fn take<R: Resource>(&mut self, given: Given<R>) -> Result<Handle<R>, Fault> {
        self.ensure_running()?;
        self.seat.take_arrived(given, self.source)
    }

    /// Fails fast with [`Cancelled`] once this blocking turn's parent or deadline has asked it to stop (ADR-0072).
    fn ensure_running(&self) -> Result<(), Fault> {
        if self.cancel.is_some_and(Cancels::is_cancelled) {
            return Err(Cancelled.into());
        }

        Ok(())
    }

    /// Closes this actor. Its closing turn runs in the next step.
    pub fn close(&mut self) {
        self.seat.ask(What::Close);
    }

    /// Asks the program to stop: the engine lets a cycle under way finish, then runs its last stage, `Stop`
    /// (ADR-0020). Any actor may ask, and asking again changes nothing.
    pub fn quit(&mut self) {
        self.seat.ask(What::Quit);
    }

    /// Tells the engine this actor holds `bytes` unsent, of the most it may hold, `most`, as a connection holds what
    /// its socket has not taken yet: the engine names the actors holding the most, and the most any one holds is its
    /// backlog (ADR-0053). What it said last stands until it says again or ends, and zero takes it off the list.
    pub fn holds_unsent(&mut self, bytes: u64, most: u64) {
        self.seat.ask(What::Unsent { bytes, most });
    }

    delegate_seat_common!();

    /// The source of the item being handled: the sender of mail, or the actor that ended.
    #[must_use]
    pub const fn sender(&self) -> ErasedActorRef {
        ErasedActorRef::new(self.source)
    }

    /// The sender of the mail being handled, as the handler's guard checked it: an [`ErasedActorRef`] for
    /// [`Anyone`], which checks nothing, and the reference the guard proved for any other (ADR-0058).
    #[must_use]
    pub const fn from(&self) -> &F::Sent {
        &self.from
    }

    /// Refuses `mail`, whose sender the handler's guard did not admit: logs it, naming the type its sender sent it as,
    /// `sent_as`, and the actor it is, and asks the engine to answer it [`Unanswered::Unreadable`] when it is a request
    /// and otherwise to drop it, as the actor's log records with [`Unreadable::Refused`] (ADR-0058). What the default
    /// [`refused`](crate::Handles::refused) does.
    #[cold]
    #[inline(never)]
    pub(crate) fn refuse<K: Kind>(&mut self, sent_as: SenderType<'_>) {
        let sender = self.source;
        let kind = &K::NAME;
        // Read from the stamp the guard read, never the table, so a sender that has ended or moved onto new code since
        // it sent is named as it sent (ADR-0058).
        let of = match sent_as {
            SenderType::Stamped(stamp) => SentType::from(stamp),
            #[cfg(feature = "guest")]
            SenderType::Hosted { .. } => self.seat.hosted_type(sent_as),
        };

        // A table that names no path, as a guest's does, leaves the sender named by its id and seat.
        match self.seat.table.path_of(sender.id) {
            Some(path) => self.log(Level::Warn, format_args!("refused {kind} from {path}, {of}")),
            None => self.log(Level::Warn, format_args!("refused {kind} from {sender:?}, {of}")),
        }
        self.seat.ask(What::Unread(Unreadable::Refused));
    }

    /// Where in its chain the item being handled came (ADR-0012).
    #[must_use]
    pub const fn chain(&self) -> Chain {
        self.chain
    }
}

/// What only a sync turn does: read the live table and the engine's views, or stand something up beside the steps,
/// which a blocking turn, run apart from the steps on a snapshot, never does (ADR-0072).
impl<Me, F: Guard<Me>> Doing<'_, Me, F, SyncTurn> {
    delegate_seat_lookup!();

    /// Forcibly ends `child`, a direct live child of this actor, and its live subtree, without running their closing
    /// turns (ADR-0075).
    ///
    /// Answers `true` when `child` is a direct live child of this actor and its termination was asked, or `false`
    /// (asking nothing) in a guest or when `child` is not a direct live child (for example a root, another actor's
    /// child, or already ended). Between steps, pending asks owed by each terminated actor are answered
    /// [`Unanswered::Ended`](crate::Unanswered::Ended), its blobs, resources, jobs, and reliances are released, and its
    /// watchers receive [`Ended`](crate::Ended) with [`Terminated`](crate::Terminated).
    pub fn terminate_child(&mut self, child: impl Into<ErasedActorRef>) -> bool {
        self.seat.terminate_child(child.into())
    }

    /// Asks `child`, a blocking actor this one spawned, to stop the turn it has in flight: its next look at
    /// [`is_cancelled`](Turn::is_cancelled) answers `true`, and a host that can stop its code apart from it does
    /// (ADR-0072). The ask goes as mail, after what this turn sent it before, and only the child's parent is heeded: the
    /// child logs one from any other actor and stops nothing. A child with no turn in flight, or one that has ended,
    /// has nothing to stop. Its turn that returns `Ok` keeps it for its next item.
    ///
    /// # Errors
    ///
    /// Why the ask could not be written, as for any send.
    pub fn interrupt<C: Actor<Mode = Blocking>>(&mut self, child: ActorRef<C>) -> Result<(), EncodeError> {
        self.seat.write_after(child.seated(), &Interrupt, false, Tie::TELL, Due::Never)
    }

    /// The child of type `C` under `key` beneath the actor `parent` refers to, when one is live there, as a resolve
    /// sees it, or this actor stood it up in this turn (ADR-0022). It builds only when `C` may stand beneath the
    /// parent's type, as its parent says ([`ParentOf`]). A child is found while it is live, whether or not its parent
    /// is. `C` is inferred from where the reference goes, or named at the call, `turn.child::<Unit>(army, &7)`.
    ///
    /// Looking for a child beneath a type it does not stand beneath does not build:
    ///
    /// ```compile_fail,E0277
    /// use aethereal_actor::{ActorRef, Fault, Turn, actor};
    /// use aethereal_data::Plain;
    ///
    /// #[derive(Plain)]
    /// #[kind(name = "aether.doc.army")]
    /// struct Army;
    ///
    /// #[actor]
    /// impl Army {
    ///     fn begin(army: Army) -> Result<Self, Fault> {
    ///         Ok(army)
    ///     }
    /// }
    ///
    /// // Stands beneath itself, not an `Army`.
    /// #[derive(Plain)]
    /// #[kind(name = "aether.doc.lens")]
    /// struct Lens;
    ///
    /// #[actor(parent = Lens)]
    /// impl Lens {
    ///     fn begin(lens: Lens) -> Result<Self, Fault> {
    ///         Ok(lens)
    ///     }
    /// }
    ///
    /// fn lens(turn: &Turn<'_, Army>, army: ActorRef<Army>) -> Option<ActorRef<Lens>> {
    ///     turn.child::<Lens>(army, &())
    /// }
    /// ```
    #[must_use]
    pub fn child<C: ChildOf>(&self, parent: impl ParentOf<C>, key: &C::Key) -> Option<ActorRef<C>> {
        let segment = PathSegment::new(C::NAME, key);
        let found = self.seat.found_child(parent.seated().id, &segment, C::KEY, C::REPLACEABLE)?;

        Some(ActorRef::new(found))
    }

    /// Watches the actor `of` refers to, or the one at the typed path it is: when it ends, this actor is handed its
    /// ending, once, as an item.
    ///
    /// Watching an actor already watched changes nothing. A path is resolved as it is watched, and a place that holds
    /// no live actor of its type is watched as an actor that has ended, whose ending is handed on at once (ADR-0022).
    ///
    /// It builds only when the actor's type handles [`Ended`](crate::Ended), as the ending is handed to its handler
    /// (ADR-0013):
    ///
    /// ```compile_fail,E0277
    /// use aethereal_actor::{Fault, Turn, actor};
    /// use aethereal_data::Plain;
    ///
    /// #[derive(Plain)]
    /// #[kind(name = "aether.doc.look")]
    /// struct Look;
    ///
    /// #[derive(Plain)]
    /// #[kind(name = "aether.doc.watcher")]
    /// struct Watcher;
    ///
    /// #[actor]
    /// impl Watcher {
    ///     fn begin(watcher: Watcher) -> Result<Self, Fault> {
    ///         Ok(watcher)
    ///     }
    ///
    ///     #[tell]
    ///     fn look(&mut self, _: Look, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
    ///         let me = turn.me();
    ///         turn.watch(me);
    ///
    ///         Ok(())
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
    /// use aethereal_actor::{Beginning, Fault, Tick, Turn, actor};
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
    ///         Ok(clock)
    ///     }
    ///
    ///     #[tell]
    ///     fn wind(&mut self, _: Wind, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
    ///         turn.subscribe::<Tick>();
    ///
    ///         Ok(())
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

    /// Cancels the job `job` this actor ran: once the turn has run, the context it kept is let go of, so no turn is
    /// handed the job's answer, whether or not it has finished, and the engine asks the host to stop it, which it does
    /// if it can (ADR-0018). Cancelling a job that is no longer in flight, or that another actor ran, does nothing. A
    /// turn that fails cancels nothing.
    pub fn cancel(&mut self, job: JobId) {
        self.seat.cancel(job);
    }

    /// Publishes `blobs` as one group, with the engine's one publisher, which this actor holds under `publisher`: the
    /// head of every kind their modules make is the blob that makes it, under one number, which this answers with
    /// (ADR-0009, ADR-0054). The heads move as the step's effects are folded, under that number, so a spawn from a head
    /// sees it from the next step on, as does `moves`. The group is checked against the table and the modules as the step
    /// began.
    ///
    /// # Errors
    ///
    /// Each asks nothing: [`Refused::NotPublisher`] when this actor holds no publisher under `publisher`, as a guest's
    /// code never does; [`Refused::NotMade`] when the group has no blob, or one is no code or makes no actor type;
    /// [`Refused::Twice`] when two of its modules make one kind; and [`Refused::Dependents`] while a guest behind a head
    /// it moves is relied on, for a kind the group drops, by a live actor outside the group, native or a guest of
    /// another kind. A group drops a kind when a running guest's type it replaces handled the kind and its new code
    /// does not, or answers it with a kind the old code did not; the guests of the group's kinds move with it, so what
    /// they rely on one another for never refuses it.
    #[cfg(feature = "std")]
    pub fn publish(&mut self, publisher: &Handle<Publisher>, blobs: &[Bytes]) -> Result<u64, Refused> {
        let guests = self.instances.guests();

        self.seat.publish(&*guests, publisher, blobs)
    }

    /// Takes the blob `code` refers to in as code the engine's guests run, as the chassis's `put_code` does, and
    /// answers with the kinds of the actor types it makes, each once, sorted: what a library publishes it as the head
    /// of (ADR-0015, ADR-0054). Its bytes are compiled here, in the turn.
    ///
    /// # Errors
    ///
    /// Why the guests' host refused it: [`Unfit::NoRuntime`] where the engine runs no guests, as in a guest's code.
    #[cfg(feature = "std")]
    pub fn load_code(&mut self, code: &Bytes) -> Result<Vec<KindName>, Unfit> {
        let guests = self.instances.guests();
        guests.load(code.id(), self.seat.read(code))?;

        Ok(guests.kinds(code.id()))
    }

    /// Takes `compiled`, a module compiled apart from the steps for `code` by a blocking turn's
    /// [`compile_code`](Doing::compile_code), out of this actor's keeping, commits it into the guests' host under
    /// `code`'s id without compiling again, and answers with the kinds of the actor types it makes, each once, sorted
    /// (ADR-0015, ADR-0054, ADR-0072).
    ///
    /// # Errors
    ///
    /// [`Fault`] when `compiled` does not name a [`CompiledCode`] this actor owns; `Ok(Err(Unfit))` when the guests'
    /// host refuses the module.
    #[cfg(feature = "std")]
    pub fn commit_code(
        &mut self,
        code: &Bytes,
        compiled: Handle<CompiledCode>,
    ) -> Result<Result<Vec<KindName>, Unfit>, Fault> {
        let compiled = self.seat.remove(compiled)?;
        let guests = self.instances.guests();
        let committed = guests.commit(code.id(), self.seat.read(code), compiled);
        let kinds = committed.map(|()| guests.kinds(code.id()));

        Ok(kinds)
    }

    /// Drops `compiled`, a [`CompiledCode`] this actor owns, removing it from its keeping without committing it into
    /// the guests' host (ADR-0015, ADR-0018).
    ///
    /// # Errors
    ///
    /// [`Fault`] when `compiled` does not name a [`CompiledCode`] this actor owns.
    #[cfg(feature = "std")]
    pub fn discard_code(&mut self, compiled: Handle<CompiledCode>) -> Result<(), Fault> {
        let _ = self.seat.remove(compiled)?;

        Ok(())
    }

    /// The id of the child `segment` names beneath the actor `parent` refers to, whether one stands there or not: what
    /// a receiver keeps something of a child by when the child's parent names it in mail, as the renderer keeps the
    /// list of a child a draw list calls (ADR-0055). Only the engine computes an id, so the table answers it.
    #[must_use]
    pub fn child_id(&self, parent: ErasedActorRef, segment: &PathSegment) -> ActorId {
        self.seat.table.child(parent.id(), segment)
    }

    /// The path of the live actor `actor` names, as of the step's start: none when the actor has ended or the table
    /// carries no paths (such as inside a WASM guest).
    #[must_use]
    pub fn path_of(&self, actor: ErasedActorRef) -> Option<ActorPath> {
        self.seat.table.path_of(actor.id())
    }

    /// A reference to the live actor the typed path `path` names, as of the step's start, proven of its type: none
    /// when nothing live stands there, or an actor of another type does. A tool reaches a root it lists by its type
    /// so (ADR-0050).
    #[must_use]
    pub fn found<P: Findable<Me, I>, I>(&self, path: &P) -> Option<P::Found> {
        path.find(&Vantage::new(&self.seat))
    }

    /// What the actor `path` names has logged, live or ended, as the log view stood when the step began (ADR-0044).
    #[must_use]
    pub fn logged(&self, path: &ActorPath) -> Logged<'_> {
        self.seat.logged(path)
    }

    /// What every actor, live or ended, has logged most recently from the step `since` on, as the log view stood
    /// when the step began, each entry named by its actor's path where the table remembers it: merged by step, oldest
    /// first, with the step to read on from and how many entries had left the view before the read (ADR-0053). A
    /// guest reads nothing, as it reads no log.
    #[must_use]
    pub fn recent(&self, since: u64) -> Recent<'_> {
        self.seat.recent(since)
    }

    /// The engine's memory against its limits, as it stood when the step began: the program's resident memory as its
    /// chassis reads it, the blob store's bytes, every guest's memory added up, and the largest guests and the actors
    /// holding the most bytes unsent, each named by its actor's path (ADR-0053). A guest reads
    /// [`EngineStats::Unread`], as it reads no log.
    #[must_use]
    pub fn engine_stats(&self) -> EngineStats {
        self.seat.engine_stats()
    }

    /// Recent slow turns and steps recorded by the engine's causal flight recorder, as they stood when the step began.
    /// A guest reads [`RecentStalls::Unread`].
    #[must_use]
    pub fn recent_stalls(&self) -> RecentStalls {
        self.seat.recent_stalls()
    }

    /// Each kind's head, with the publish that made it and how many actors have moved onto it and what their old
    /// states lacked, and each publish's group that waits or is parked, by the live guest it waits on or that parked
    /// it, as the heads view stood when the step began (ADR-0054). A guest reads [`Moves::Unread`], as it reads no log.
    #[must_use]
    pub fn moves(&self) -> Moves {
        self.seat.moves()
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
}

/// What only a blocking turn does: compile code in the turn, hand a host's stop the turn's own, and share the buffer of a
/// blob its item pins, each of which would hold up a step or read nothing in a sync turn (ADR-0072).
impl<'a, Me, F: Guard<Me>> Doing<'a, Me, F, Blocking> {
    /// Compiles the guest module `code` refers to with the guests' host, without taking it in under any blob's id:
    /// what a compiler of the library does apart from the steps, keeping the answer as a resource to hand to the
    /// actor that commits it (ADR-0015, ADR-0054, ADR-0072).
    ///
    /// # Errors
    ///
    /// Why the guests' host refused it: [`Unfit::NoRuntime`] where the engine runs no guests.
    #[cfg(feature = "std")]
    pub fn compile_code(&self, code: &Bytes) -> Result<CompiledCode, Unfit> {
        self.instances.guests().compile(self.seat.read(code))
    }

    /// What asks this turn to stop, for runtimes that execute code apart from `Turn` (such as Wasmtime or WASI):
    /// registers a one-shot stop hook via [`Cancels::on_cancel`], which fires as soon as the parent interrupts this
    /// actor or its deadline expires, or immediately if already cancelled (ADR-0072).
    #[must_use]
    pub fn cancel_hook(&self) -> &'a dyn Cancels {
        self.cancel.unwrap_or(&Uncancellable)
    }

    /// The engine's own buffer of the blob `blob` refers to, shared rather than borrowed, for code that hands the bytes
    /// on past the turn's borrow, such as a runtime that reads them as the turn waits on it: none for a blob the item
    /// does not pin, or one the turn put (ADR-0014, ADR-0072). The buffer stays the engine's, so a caller keeps it no
    /// longer than the turn.
    #[cfg(feature = "std")]
    #[must_use]
    pub fn read_shared(&self, blob: &Bytes) -> Option<Arc<Stored>> {
        self.seat.table.shared(blob.id()).map(|(stored, _)| stored)
    }
}

/// What sends and asks as a turn does: a turn, or a `begin`, whose mail goes with the mail of the turn it runs in
/// (ADR-0017: "a `begin` asks as a turn does"). What a library sends for an actor, such as the request and credit that
/// open a stream, it sends through this, so the actor may send it from either.
pub trait Mailing<'a, Me> {
    /// The actor `target` refers to, as the target of the sends and asks that chain on what this answers, as
    /// [`Turn::to`] and [`Beginning::to`] are.
    fn toward<R: Reachable<Me>>(&mut self, target: R) -> Toward<'_, 'a, Me, R::Through, R::At, Lives>;
}

impl<'a, Me, F: Guard<Me>, M> Mailing<'a, Me> for Doing<'a, Me, F, M> {
    fn toward<R: Reachable<Me>>(&mut self, target: R) -> Toward<'_, 'a, Me, R::Through, R::At, Lives> {
        self.to(target)
    }
}

impl<'a, Me, F: Guard<Me>, M> Mailing<'a, Me> for Turn<'a, Me, F, M> {
    fn toward<R: Reachable<Me>>(&mut self, target: R) -> Toward<'_, 'a, Me, R::Through, R::At, Lives> {
        self.doing.to(target)
    }
}
