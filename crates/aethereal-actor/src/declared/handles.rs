//! What an actor handles: one handler for each thing it lists, and the engine's call to the right one (ADR-0013).

use super::{Carries, Declared, Handler, Kinds, Role};
use crate::AnsweredWith;
use crate::answering::{Answering, Refusal, Token};
use crate::boundary::Tickets;
use crate::decoded::Refs;
use crate::guard::{Anyone, Checks, SenderType};
use crate::{
    Actor, Actors, Answer, ChildOf, Ended, ErasedActorRef, Fault, Item, Mail, On, Stage, Turn, Turning, Unreadable,
    Within, Written,
};
use aethereal_data::{Decode, DecodeError, Kind, KindId};
use core::marker::PhantomData;
use core::mem;

/// An actor of this type takes mail of the kind `K`, from whoever its guard admits: what a sender reaches it by, by
/// its type, at a typed path or through a reference, whether or not this build runs it (ADR-0013, ADR-0058, ADR-0059).
///
/// `From` is its guard, which every send is checked against where it is written; its answer to `K` is its
/// [`Carries`]. A type that runs is a [`Handles<K>`](Handles) beside it, the handler of what it takes; a type only
/// addressed in this build, whose actor its host runs, as a guest names the host's roots, is a `Takes<K>` alone, and is
/// sent to, asked, and listed in a `depends` as the one that runs is, but never spawned.
///
/// A type `#[actor(run(with = "…"))]` writes is a `Takes<K>` of each `#[tell]` and `#[request]` in every build, and
/// an [`Actor`] only where the feature is on. Without it, it is depended on, sent to, and asked, at a typed path and
/// through a reference, as the actor that runs is:
///
/// ```
/// # use aethereal_actor::{Answered, Beginning, Fault, Turn, actor, path};
/// # use aethereal_data::Plain;
/// #
/// # #[derive(Plain)]
/// # #[kind(name = "aether.doc.draw")]
/// # pub struct Draw;
/// #
/// # #[derive(Plain)]
/// # #[kind(name = "aether.doc.measure")]
/// # pub struct Measure;
/// #
/// # #[derive(Plain)]
/// # #[kind(name = "aether.doc.measured")]
/// # pub struct Measured;
/// #
/// # #[derive(Plain)]
/// # #[kind(name = "aether.doc.measuring")]
/// # pub struct Measuring;
/// #
/// /// The host's renderer: this build only addresses it.
/// #[derive(Plain)]
/// #[kind(name = "aether.doc.renderer")]
/// pub struct Renderer;
///
/// #[actor(run(with = "host"))]
/// impl Renderer {
///     fn begin(renderer: Renderer) -> Result<Self, Fault> {
///         Ok(renderer)
///     }
///
///     #[tell]
///     fn draw(&mut self, _: Draw) -> Result<(), Fault> {
///         Ok(())
///     }
///
///     #[request]
///     fn measure(&mut self, _: Measure) -> Result<Measured, Fault> {
///         Ok(Measured)
///     }
/// }
///
/// #[derive(Plain)]
/// #[kind(name = "aether.doc.painter")]
/// pub struct Painter;
///
/// #[actor(depends(Renderer))]
/// impl Painter {
///     fn begin(painter: Painter, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
///         turn.to(path::<Renderer>(())).send(&Draw)?;
///         turn.to(path::<Renderer>(())).ask(&Measure, &Measuring)?;
///         if let Some(renderer) = turn.found(&path::<Renderer>(())) {
///             turn.to(renderer).send(&Draw)?;
///             turn.to(renderer).ask(&Measure, &Measuring)?;
///         }
///
///         Ok(painter)
///     }
///
///     #[answer]
///     fn measured(&mut self, _: (Answered<Measured>, Measuring)) -> Result<(), Fault> {
///         Ok(())
///     }
/// }
///
/// fn is_not_an_actor<T: aethereal_actor::Takes<Draw> + aethereal_actor::ChildOf<Key = ()>>() {}
///
/// is_not_an_actor::<Renderer>();
/// ```
///
/// It is never spawned, where the feature is off: a spawn of it does not build, as nothing there could begin it.
///
/// ```compile_fail,E0277
/// # use aethereal_actor::{Answered, Beginning, Fault, Turn, actor, path};
/// # use aethereal_data::Plain;
/// #
/// # #[derive(Plain)]
/// # #[kind(name = "aether.doc.draw")]
/// # pub struct Draw;
/// #
/// # #[derive(Plain)]
/// # #[kind(name = "aether.doc.measure")]
/// # pub struct Measure;
/// #
/// # #[derive(Plain)]
/// # #[kind(name = "aether.doc.measured")]
/// # pub struct Measured;
/// #
/// # #[derive(Plain)]
/// # #[kind(name = "aether.doc.measuring")]
/// # pub struct Measuring;
/// #
/// /// The host's renderer: this build only addresses it.
/// #[derive(Plain)]
/// #[kind(name = "aether.doc.renderer")]
/// pub struct Renderer;
///
/// #[actor(run(with = "host"))]
/// impl Renderer {
///     fn begin(renderer: Renderer) -> Result<Self, Fault> {
///         Ok(renderer)
///     }
///
///     #[tell]
///     fn draw(&mut self, _: Draw) -> Result<(), Fault> {
///         Ok(())
///     }
///
///     #[request]
///     fn measure(&mut self, _: Measure) -> Result<Measured, Fault> {
///         Ok(Measured)
///     }
/// }
///
/// #[derive(Plain)]
/// #[kind(name = "aether.doc.painter")]
/// pub struct Painter;
///
/// #[actor(spawns(Renderer))]
/// impl Painter {
///     fn begin(painter: Painter, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
///         let _ = turn.spawn::<Renderer>(&(), Renderer);
///
///         Ok(painter)
///     }
/// }
/// ```
///
/// Nor is it a root a program begins:
///
/// ```compile_fail,E0277
/// # use aethereal_actor::{Answered, Beginning, Fault, Turn, actor, path};
/// # use aethereal_data::Plain;
/// #
/// # #[derive(Plain)]
/// # #[kind(name = "aether.doc.draw")]
/// # pub struct Draw;
/// #
/// # #[derive(Plain)]
/// # #[kind(name = "aether.doc.measure")]
/// # pub struct Measure;
/// #
/// # #[derive(Plain)]
/// # #[kind(name = "aether.doc.measured")]
/// # pub struct Measured;
/// #
/// # #[derive(Plain)]
/// # #[kind(name = "aether.doc.measuring")]
/// # pub struct Measuring;
/// #
/// /// The host's renderer: this build only addresses it.
/// #[derive(Plain)]
/// #[kind(name = "aether.doc.renderer")]
/// pub struct Renderer;
///
/// #[actor(run(with = "host"))]
/// impl Renderer {
///     fn begin(renderer: Renderer) -> Result<Self, Fault> {
///         Ok(renderer)
///     }
///
///     #[tell]
///     fn draw(&mut self, _: Draw) -> Result<(), Fault> {
///         Ok(())
///     }
///
///     #[request]
///     fn measure(&mut self, _: Measure) -> Result<Measured, Fault> {
///         Ok(Measured)
///     }
/// }
///
/// fn runs<A: aethereal_actor::Actor>() {}
///
/// runs::<Renderer>();
/// ```
///
/// And `run` names its feature, as which builds run an actor is the crate's to say:
///
/// ```compile_fail
/// # use aethereal_actor::{Fault, actor};
/// # use aethereal_data::Plain;
/// #
/// # #[derive(Plain)]
/// # #[kind(name = "aether.doc.renderer")]
/// # pub struct Renderer;
/// #
/// #[actor(run)]
/// impl Renderer {
///     fn begin(renderer: Renderer) -> Result<Self, Fault> {
///         Ok(renderer)
///     }
/// }
/// ```
#[diagnostic::on_unimplemented(
    message = "`{Self}` takes no `{K}`",
    label = "an actor of type `{Self}` is to take `{K}` here",
    note = "a send builds to a type that takes `{K}`: an `#[actor]` block with a `#[tell]` or a `#[request]` of it"
)]
pub trait Takes<K: Kind>: ChildOf + Carries<K> {
    /// Who may send it `K`: a guard, which hands the handler the sender it checked.
    type From: Checks<Self, K>;
}

/// The actor handles mail of the kind `K`, from whoever its guard admits (ADR-0013, ADR-0058).
///
/// Its guard is what it [`Takes`]: who may send it `K`, asked before the handler runs. What its guard refuses goes to
/// [`refused`](Self::refused). What the handler sends is checked at each send, against what it sends through.
///
/// `Returns` is how it answers, as the actor's answer to `K`, its [`Carries`](crate::Carries), says: `()` for a tell, the
/// answer `A` sent now, a [`Later<A>`](crate::Later) its hold made, or a [`Reply<A>`](crate::Reply), either
/// (ADR-0059). The engine sends what it answers now once it returns `Ok`, and the turn has no other way to answer.
/// An answer to mail that asked for none, a request's kind told, is dropped.
///
/// A handler that returns another kind than its `Returns` names does not build:
///
/// ```compile_fail,E0053
/// # use aethereal_actor::{Actor, Anyone, Beginning, Carries, ChildOf, Ending, Fault, Handles, Takes, Top, Turn};
/// # use aethereal_data::Plain;
/// #
/// # #[derive(Plain)]
/// # #[kind(name = "aether.example.which_tile")]
/// # struct WhichTile;
/// #
/// # #[derive(Plain)]
/// # #[kind(name = "aether.example.tile_is")]
/// # struct TileIs;
/// #
/// # #[derive(Plain)]
/// # #[kind(name = "aether.example.no_tile")]
/// # struct NoTile;
/// #
/// # #[derive(Plain)]
/// # #[kind(name = "aether.example.board")]
/// # struct Board;
/// #
/// # impl ChildOf for Board {
/// #     type Key = ();
/// #     type Parent = Top;
/// #     type Life = aethereal_actor::Permanent;
/// # }
/// #
/// # impl Actor for Board {
/// #     type Config = Board;
/// #     type Handles = (WhichTile,);
/// #     type Depends = ();
/// #     type Spawns = ();
/// #     type Mode = aethereal_actor::SyncTurn;
/// #
/// #     fn begin(board: Board, _: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
/// #         Ok(board)
/// #     }
/// #
/// #     fn end(self, _: &mut Ending<'_, Self>) -> Result<(), Fault> {
/// #         Ok(())
/// #     }
/// # }
/// #
/// # impl Takes<WhichTile> for Board {
/// #     type From = Anyone;
/// # }
/// #
/// # impl Carries<WhichTile> for Board {
/// #     type Answers = (TileIs,);
/// # }
/// #
/// impl Handles<WhichTile> for Board {
///     type Returns = TileIs;
///
///     fn handle(&mut self, _: WhichTile, _: &mut Turn<'_, Self>) -> Result<NoTile, Fault> {
///         Ok(NoTile)
///     }
/// }
/// ```
#[diagnostic::on_unimplemented(
    message = "`{Self}` has no handler of `{K}`",
    label = "an actor of type `{Self}` is to handle `{K}` here",
    note = "a send builds to a type that lists `{K}` in its `Handles` and has an `impl Handles<{K}>`, and a guard \
            `Speaks<P>` admits a sender whose type has one for each kind of `P`"
)]
pub trait Handles<K: Kind>: Actor + Takes<K> {
    /// How it answers `K`: `()`, `A`, `Later<A>`, or `Reply<A>`, as its [`Carries`] says.
    type Returns: Answering<Answers = <Self as Carries<K>>::Answers>;

    /// Handles one piece of mail: a turn of its own, which holds the sender its guard checked. It returns its answer,
    /// which the engine sends.
    fn handle(
        &mut self,
        mail: K,
        turn: &mut Turn<'_, Self, <Self as Takes<K>>::From, <Self as Actor>::Mode>,
    ) -> Result<Self::Returns, Fault>;

    /// Mail of `K` from a sender `From` refused: by default [`Refusal::Logged`], logged, naming the sender and the type
    /// it sent `K` as, a request answered [`Unanswered::Unreadable`](crate::Unanswered::Unreadable), and other mail
    /// dropped; or an answer in the handler's form, [`Refusal::Answers`], which the engine sends as it sends the
    /// handler's. Its turn holds the sender as an [`ErasedActorRef`], as the guard checked nothing to hand on.
    fn refused(
        &mut self,
        _mail: K,
        _turn: &mut Turn<'_, Self, Anyone, <Self as Actor>::Mode>,
    ) -> Result<Refusal<Self::Returns>, Fault> {
        Ok(Refusal::Logged)
    }
}

/// The actor takes `H`, which is not mail of a kind it lists: an answer, an ending, a stage, or its fallback (ADR-0013,
/// ADR-0058). No sender chooses these, so none has a guard.
pub trait Receives<H: Received>: Actor {
    /// Handles one item: a turn of its own.
    fn handle(
        &mut self,
        item: H::Item<'_>,
        turn: &mut Turn<'_, Self, Anyone, <Self as Actor>::Mode>,
    ) -> Result<(), Fault>;
}

/// Mail of any kind its receiver does not list: the receiver's fallback, which is handed the mail as it came
/// (ADR-0013).
pub struct Others;

/// Something an actor can handle: a kind of mail, [`Ended`], [`On`] a stage, an [`Answer`], or [`Others`]
/// (ADR-0013).
pub trait Handled: 'static {
    /// What it is, as the engine reads it.
    const ROLE: Role;
    /// What its handler is handed.
    type Item<'a>;

    /// What the handler is handed for `item`, which is of this role, read in `turning`, which proves each protocol
    /// reference it reads as its actor reads it (ADR-0054): or why it is handed nothing.
    fn take<'i>(item: Item<'i>, turning: &mut Turning<'_>) -> Result<Self::Item<'i>, Untaken>;

    /// Reads `context`, which a request kept, as this handler reads it with what became of the request, allocating at
    /// most `limit` bytes, each protocol reference in it done with as `refs` says and the ticket of each handle as
    /// `tickets` says: what a moved guest's new code reads of an ask it still waits on (ADR-0054). Refused but for the
    /// handler of an answer, the one a context is handed to.
    ///
    /// # Errors
    ///
    /// Why it does not read.
    fn reread_context(_context: &Written, _limit: usize, _: (Refs<'_>, Tickets<'_>)) -> Result<(), DecodeError> {
        Err(unanswered_context())
    }
}

/// The refusal of a context read by a handler that is not handed one: only the handler of an answer is (ADR-0017).
#[cold]
#[inline(never)]
const fn unanswered_context() -> DecodeError {
    DecodeError::Refused {
        name: "Context",
        rule: "a context is read by the handler of the answer its request asked for",
    }
}

/// What an actor takes that is not mail of a kind it lists, and which no sender chooses, so its handler has no guard:
/// an answer, an ending, a stage, or a fallback (ADR-0058).
pub trait Received: Handled {}

impl Received for Ended {}

impl Received for Others {}

impl<K: Stage> Received for On<K> {}

impl<A: Kind + Decode<Actors> + 'static, C: Kind + Decode<Within> + 'static> Received for Answer<A, C> {}

/// What an actor of type `A` handles, reached through the trait for its role: [`Handles`] for mail of a kind,
/// [`Receives`] for the rest (ADR-0058).
pub trait Reached<A: Actor>: Handled {
    /// The handler of `A` for it, as the engine reads it: what it handles, with the kind it answers with, or the kind
    /// of context an answer is handed with (ADR-0054, ADR-0059).
    const HANDLER: Handler;

    /// Hands `item` to the handler of `A` for it, in a turn of an actor whose type declares `declared`: or, when it is
    /// not to be handed, ends the turn as why says (ADR-0017).
    fn hand(actor: &mut A, item: Item<'_>, turning: Turning<'_>, declared: &'static Declared) -> Result<(), Fault>;
}

impl<A: Handles<K>, K: Kind + Decode<Actors> + 'static> Reached<A> for K {
    const HANDLER: Handler = Handler::Kind {
        kind: KindId::of::<K>(),
        name: K::NAME,
        answer: AnsweredWith::of(<<A as Carries<K>>::Answers as Kinds>::KINDS),
    };

    #[allow(clippy::inline_always, reason = "once for every turn, in place of the call to the handler it wraps")]
    #[inline(always)]
    fn hand(actor: &mut A, item: Item<'_>, mut turning: Turning<'_>, declared: &'static Declared) -> Result<(), Fault> {
        let Item::Mail(sent) = item else {
            unreachable!("only mail of its kind is handed to a kind's handler");
        };
        let mail = match K::take(item, &mut turning) {
            Ok(mail) => mail,
            Err(untaken) => return turning.untaken(untaken),
        };
        // The guard reads the type the sender sent the mail as, stamped at the send, and nothing the engine holds of
        // the sender now, as does a refusal that names it (ADR-0058).
        let sent_as = sent.sender_type();
        let sender = turning.sender(declared, sent_as);
        let admitted = <<A as Takes<K>>::From as Checks<A, K>>::admits(actor, &mail, &sender);

        match admitted {
            Some(from) => {
                let mut turn = turning.declaring::<A, <A as Takes<K>>::From>(declared, from);
                A::handle(actor, mail, &mut turn)?.send(&mut turn, Token::new())?;

                turn.settled()
            }
            None => refuse(actor, mail, turning, declared, sent_as),
        }
    }
}

/// Hands `mail`, which the guard of `A`'s handler of `K` refused, to the handler's `refused`, in a turn that holds the
/// sender as it came, which sent it as `sent_as`. Out of line, as most mail is admitted.
#[cold]
#[inline(never)]
fn refuse<A: Handles<K>, K: Kind>(
    actor: &mut A,
    mail: K,
    turning: Turning<'_>,
    declared: &'static Declared,
    sent_as: SenderType<'_>,
) -> Result<(), Fault> {
    let sender = ErasedActorRef::new(turning.source());
    let mut turn = turning.declaring::<A, Anyone>(declared, sender);
    match A::refused(actor, mail, &mut turn)? {
        Refusal::Answers(answer) => answer.send(&mut turn, Token::new())?,
        Refusal::Logged => turn.refuse::<K>(sent_as),
    }

    turn.settled()
}

macro_rules! received {
    ($( [$($generics:tt)*] $handled:ty => $handler:expr; )*) => {$(
        impl<A: Receives<$handled>, $($generics)*> Reached<A> for $handled {
            const HANDLER: Handler = $handler;

            #[allow(
                clippy::inline_always,
                reason = "once for every turn, in place of the call to the handler it wraps"
            )]
            #[inline(always)]
            fn hand(
                actor: &mut A,
                item: Item<'_>,
                mut turning: Turning<'_>,
                declared: &'static Declared,
            ) -> Result<(), Fault> {
                match <$handled as Handled>::take(item, &mut turning) {
                    Ok(taken) => {
                        let sender = ErasedActorRef::new(turning.source());
                        let mut turn = turning.declaring::<A, Anyone>(declared, sender);
                        <A as Receives<$handled>>::handle(actor, taken, &mut turn)?;

                        turn.settled()
                    }
                    Err(untaken) => turning.untaken(untaken),
                }
            }
        }
    )*};
}

received! {
    [] Ended => Handler::Ended;
    [] Others => Handler::Others;
    [K: Stage] On<K> => Handler::Stage { kind: KindId::of::<K>(), name: K::NAME };
    [R: Kind + Decode<Actors> + 'static, C: Kind + Decode<Within> + 'static] Answer<R, C> =>
        Handler::Answer { kind: KindId::of::<R>(), name: R::NAME, context: KindId::of::<C>() };
}

/// Why an item was not handed to its handler (ADR-0017).
#[derive(Debug)]
pub enum Untaken {
    /// Its mail did not read as its kind, for this reason: its sender's fault, so the handler does not run and the
    /// turn does not fail. The engine answers a request [`Unanswered::Unreadable`](crate::Unanswered::Unreadable), and
    /// drops other mail, and the receiver's log records why.
    Unread(Unreadable),
    /// What the engine kept for it did not read, which its receiver wrote: the turn fails with this fault.
    Failed(Fault),
}

impl Untaken {
    /// An item whose mail did not read, as `error` says. Out of line, as most mail reads.
    #[cold]
    #[inline(never)]
    pub(crate) fn unread(error: DecodeError) -> Self {
        Self::Unread(error.into())
    }

    /// An item whose kept part did not read, as `error` says. Out of line, as what is kept reads.
    #[cold]
    #[inline(never)]
    pub(crate) fn failed(error: DecodeError) -> Self {
        Self::Failed(error.into())
    }
}

impl<K: Kind + Decode<Actors> + 'static> Handled for K {
    const ROLE: Role = Role::Kind(KindId::of::<K>());
    type Item<'a> = K;

    fn take(item: Item<'_>, turning: &mut Turning<'_>) -> Result<K, Untaken> {
        let Item::Mail(mail) = item else {
            unreachable!("only mail of its kind is handed to a kind's handler");
        };

        turning.proven(|refs| mail.contents(refs)).map_err(Untaken::unread)
    }
}

impl Handled for Ended {
    const ROLE: Role = Role::Ended;
    type Item<'a> = Self;

    fn take(item: Item<'_>, _: &mut Turning<'_>) -> Result<Self, Untaken> {
        let Item::Ended(ended) = item else {
            unreachable!("only an ending is handed to the handler of endings");
        };

        Ok(ended)
    }
}

impl Handled for Others {
    const ROLE: Role = Role::Others;
    type Item<'a> = Mail<'a>;

    fn take<'i>(item: Item<'i>, _: &mut Turning<'_>) -> Result<Mail<'i>, Untaken> {
        let Item::Mail(mail) = item else {
            unreachable!("only mail is handed to a fallback");
        };

        Ok(mail)
    }
}

/// Everything an actor of type `A` handles: a tuple of [`Handled`], each with its [`Handles`] or [`Receives`] impl
/// (ADR-0013).
///
/// A tuple holds up to 64: an actor that handles more is several actors.
pub trait HandledList<A: Actor>: 'static {
    /// Each thing handled, as the engine reads them.
    const HANDLERS: &'static [Handler];

    /// Tells each library whose handlers are in the list, through its [`Watches`], that a turn handling an item of
    /// `role` is about to run, whichever library or block wrote the handler. A list with no [`Watched`] in it does
    /// nothing.
    #[inline]
    fn before(_: &mut A, _: Role) {}

    /// Runs the turn that handles `item`: [`Self::before`], then [`Self::dispatch`].
    ///
    /// # Errors
    ///
    /// The fault the handler returned.
    #[inline]
    fn turn(actor: &mut A, item: Item<'_>, turning: Turning<'_>, declared: &'static Declared) -> Result<(), Fault> {
        Self::before(actor, role(&item));

        Self::dispatch(actor, item, turning, declared)
    }

    /// Hands `item` to the handler for it: the one for its kind or for endings, else the fallback for mail, in a turn
    /// of an actor whose type declares `declared`.
    ///
    /// # Panics
    ///
    /// Panics when `A` has no handler for `item`: its sender declared a send that `A` does not take (ADR-0013).
    fn dispatch(actor: &mut A, item: Item<'_>, turning: Turning<'_>, declared: &'static Declared) -> Result<(), Fault>;

    /// Reads `context`, which a request answered with `answer` kept, as the handler of that answer reads it, as
    /// [`Handled::reread_context`] does (ADR-0054).
    ///
    /// # Errors
    ///
    /// Why it does not read, and a refusal when `A` has no handler of the answer.
    fn reread_context(
        answer: KindId,
        context: &Written,
        limit: usize,
        reading: (Refs<'_>, Tickets<'_>),
    ) -> Result<(), DecodeError>;
}

/// What `item` is, as its receiver's handlers are listed.
fn role(item: &Item<'_>) -> Role {
    match item {
        Item::Mail(mail) => Role::Kind(mail.kind()),
        Item::Ended(_) => Role::Ended,
        // An answer is handed to the handler of the kind its request was asked for, whatever kind it came as, which
        // reads one of another kind as unreadable (ADR-0017).
        Item::Answer { asking, .. } | Item::Unanswered { asking, .. } => Role::Answer(asking.answer),
    }
}

/// Whether the handler listed for `listed` takes an item of `role`: its own, or, for a stage's handler, mail of the
/// stage's kind, as the engine sends a stage (ADR-0020).
fn takes(listed: Role, role: Role) -> bool {
    let is_own = listed == role;
    let is_stage = matches!((listed, role), (Role::Stage(stage), Role::Kind(kind)) if stage == kind);

    is_own || is_stage
}

/// Stops the engine: an actor of type `A` was handed an item it has no handler for.
fn unhandled<A: Actor>(role: Role) -> ! {
    panic!("false declaration: {role:?} was sent to an actor of type {}, which does not take it", A::NAME);
}

macro_rules! tuples {
    ($( [$($name:ident)*] )*) => {$(
        impl<A: Actor, $($name: Reached<A>),*> HandledList<A> for ($($name,)*) {
            const HANDLERS: &'static [Handler] = &[$(<$name as Reached<A>>::HANDLER),*];

            fn dispatch(
                actor: &mut A,
                item: Item<'_>,
                turning: Turning<'_>,
                declared: &'static Declared,
            ) -> Result<(), Fault> {
                let role = role(&item);
                $(
                    if takes($name::ROLE, role) {
                        return $name::hand(actor, item, turning, declared);
                    }
                )*
                let is_mail = matches!(item, Item::Mail(_));
                $(
                    let falls_back = $name::ROLE == Role::Others;
                    if is_mail && falls_back {
                        return $name::hand(actor, item, turning, declared);
                    }
                )*

                unhandled::<A>(role)
            }

            fn reread_context(
                answer: KindId,
                context: &Written,
                limit: usize,
                reading: (Refs<'_>, Tickets<'_>),
            ) -> Result<(), DecodeError> {
                $(
                    if $name::ROLE == Role::Answer(answer) {
                        return $name::reread_context(context, limit, reading);
                    }
                )*

                Err(unanswered_context())
            }
        }
    )*};
}

tuples! {
    [B]
    [B C]
    [B C D]
    [B C D E]
    [B C D E F]
    [B C D E F G]
    [B C D E F G H]
    [B C D E F G H I]
    [B C D E F G H I J]
    [B C D E F G H I J K]
    [B C D E F G H I J K L]
    [B C D E F G H I J K L M]
    [B C D E F G H I J K L M N]
    [B C D E F G H I J K L M N O]
    [B C D E F G H I J K L M N O P]
    [B C D E F G H I J K L M N O P Q]
    [B C D E F G H I J K L M N O P Q T17]
    [B C D E F G H I J K L M N O P Q T17 T18]
    [B C D E F G H I J K L M N O P Q T17 T18 T19]
    [B C D E F G H I J K L M N O P Q T17 T18 T19 T20]
    [B C D E F G H I J K L M N O P Q T17 T18 T19 T20 T21]
    [B C D E F G H I J K L M N O P Q T17 T18 T19 T20 T21 T22]
    [B C D E F G H I J K L M N O P Q T17 T18 T19 T20 T21 T22 T23]
    [B C D E F G H I J K L M N O P Q T17 T18 T19 T20 T21 T22 T23 T24]
    [B C D E F G H I J K L M N O P Q T17 T18 T19 T20 T21 T22 T23 T24 T25]
    [B C D E F G H I J K L M N O P Q T17 T18 T19 T20 T21 T22 T23 T24 T25 T26]
    [B C D E F G H I J K L M N O P Q T17 T18 T19 T20 T21 T22 T23 T24 T25 T26 T27]
    [B C D E F G H I J K L M N O P Q T17 T18 T19 T20 T21 T22 T23 T24 T25 T26 T27 T28]
    [B C D E F G H I J K L M N O P Q T17 T18 T19 T20 T21 T22 T23 T24 T25 T26 T27 T28 T29]
    [B C D E F G H I J K L M N O P Q T17 T18 T19 T20 T21 T22 T23 T24 T25 T26 T27 T28 T29 T30]
    [B C D E F G H I J K L M N O P Q T17 T18 T19 T20 T21 T22 T23 T24 T25 T26 T27 T28 T29 T30 T31]
    [B C D E F G H I J K L M N O P Q T17 T18 T19 T20 T21 T22 T23 T24 T25 T26 T27 T28 T29 T30 T31 T32]
    [B C D E F G H I J K L M N O P Q T17 T18 T19 T20 T21 T22 T23 T24 T25 T26 T27 T28 T29 T30 T31 T32 T33]
    [B C D E F G H I J K L M N O P Q T17 T18 T19 T20 T21 T22 T23 T24 T25 T26 T27 T28 T29 T30 T31 T32 T33 T34]
    [B C D E F G H I J K L M N O P Q T17 T18 T19 T20 T21 T22 T23 T24 T25 T26 T27 T28 T29 T30 T31 T32 T33 T34 T35]
    [B C D E F G H I J K L M N O P Q T17 T18 T19 T20 T21 T22 T23 T24 T25 T26 T27 T28 T29 T30 T31 T32 T33 T34 T35 T36]
    [B C D E F G H I J K L M N O P Q T17 T18 T19 T20 T21 T22 T23 T24 T25 T26 T27 T28 T29 T30 T31 T32 T33 T34 T35 T36 T37]
    [B C D E F G H I J K L M N O P Q T17 T18 T19 T20 T21 T22 T23 T24 T25 T26 T27 T28 T29 T30 T31 T32 T33 T34 T35 T36 T37 T38]
    [B C D E F G H I J K L M N O P Q T17 T18 T19 T20 T21 T22 T23 T24 T25 T26 T27 T28 T29 T30 T31 T32 T33 T34 T35 T36 T37 T38 T39]
    [B C D E F G H I J K L M N O P Q T17 T18 T19 T20 T21 T22 T23 T24 T25 T26 T27 T28 T29 T30 T31 T32 T33 T34 T35 T36 T37 T38 T39 T40]
    [B C D E F G H I J K L M N O P Q T17 T18 T19 T20 T21 T22 T23 T24 T25 T26 T27 T28 T29 T30 T31 T32 T33 T34 T35 T36 T37 T38 T39 T40 T41]
    [B C D E F G H I J K L M N O P Q T17 T18 T19 T20 T21 T22 T23 T24 T25 T26 T27 T28 T29 T30 T31 T32 T33 T34 T35 T36 T37 T38 T39 T40 T41 T42]
    [B C D E F G H I J K L M N O P Q T17 T18 T19 T20 T21 T22 T23 T24 T25 T26 T27 T28 T29 T30 T31 T32 T33 T34 T35 T36 T37 T38 T39 T40 T41 T42 T43]
    [B C D E F G H I J K L M N O P Q T17 T18 T19 T20 T21 T22 T23 T24 T25 T26 T27 T28 T29 T30 T31 T32 T33 T34 T35 T36 T37 T38 T39 T40 T41 T42 T43 T44]
    [B C D E F G H I J K L M N O P Q T17 T18 T19 T20 T21 T22 T23 T24 T25 T26 T27 T28 T29 T30 T31 T32 T33 T34 T35 T36 T37 T38 T39 T40 T41 T42 T43 T44 T45]
    [B C D E F G H I J K L M N O P Q T17 T18 T19 T20 T21 T22 T23 T24 T25 T26 T27 T28 T29 T30 T31 T32 T33 T34 T35 T36 T37 T38 T39 T40 T41 T42 T43 T44 T45 T46]
    [B C D E F G H I J K L M N O P Q T17 T18 T19 T20 T21 T22 T23 T24 T25 T26 T27 T28 T29 T30 T31 T32 T33 T34 T35 T36 T37 T38 T39 T40 T41 T42 T43 T44 T45 T46 T47]
    [B C D E F G H I J K L M N O P Q T17 T18 T19 T20 T21 T22 T23 T24 T25 T26 T27 T28 T29 T30 T31 T32 T33 T34 T35 T36 T37 T38 T39 T40 T41 T42 T43 T44 T45 T46 T47 T48]
    [B C D E F G H I J K L M N O P Q T17 T18 T19 T20 T21 T22 T23 T24 T25 T26 T27 T28 T29 T30 T31 T32 T33 T34 T35 T36 T37 T38 T39 T40 T41 T42 T43 T44 T45 T46 T47 T48 T49]
    [B C D E F G H I J K L M N O P Q T17 T18 T19 T20 T21 T22 T23 T24 T25 T26 T27 T28 T29 T30 T31 T32 T33 T34 T35 T36 T37 T38 T39 T40 T41 T42 T43 T44 T45 T46 T47 T48 T49 T50]
    [B C D E F G H I J K L M N O P Q T17 T18 T19 T20 T21 T22 T23 T24 T25 T26 T27 T28 T29 T30 T31 T32 T33 T34 T35 T36 T37 T38 T39 T40 T41 T42 T43 T44 T45 T46 T47 T48 T49 T50 T51]
    [B C D E F G H I J K L M N O P Q T17 T18 T19 T20 T21 T22 T23 T24 T25 T26 T27 T28 T29 T30 T31 T32 T33 T34 T35 T36 T37 T38 T39 T40 T41 T42 T43 T44 T45 T46 T47 T48 T49 T50 T51 T52]
    [B C D E F G H I J K L M N O P Q T17 T18 T19 T20 T21 T22 T23 T24 T25 T26 T27 T28 T29 T30 T31 T32 T33 T34 T35 T36 T37 T38 T39 T40 T41 T42 T43 T44 T45 T46 T47 T48 T49 T50 T51 T52 T53]
    [B C D E F G H I J K L M N O P Q T17 T18 T19 T20 T21 T22 T23 T24 T25 T26 T27 T28 T29 T30 T31 T32 T33 T34 T35 T36 T37 T38 T39 T40 T41 T42 T43 T44 T45 T46 T47 T48 T49 T50 T51 T52 T53 T54]
    [B C D E F G H I J K L M N O P Q T17 T18 T19 T20 T21 T22 T23 T24 T25 T26 T27 T28 T29 T30 T31 T32 T33 T34 T35 T36 T37 T38 T39 T40 T41 T42 T43 T44 T45 T46 T47 T48 T49 T50 T51 T52 T53 T54 T55]
    [B C D E F G H I J K L M N O P Q T17 T18 T19 T20 T21 T22 T23 T24 T25 T26 T27 T28 T29 T30 T31 T32 T33 T34 T35 T36 T37 T38 T39 T40 T41 T42 T43 T44 T45 T46 T47 T48 T49 T50 T51 T52 T53 T54 T55 T56]
    [B C D E F G H I J K L M N O P Q T17 T18 T19 T20 T21 T22 T23 T24 T25 T26 T27 T28 T29 T30 T31 T32 T33 T34 T35 T36 T37 T38 T39 T40 T41 T42 T43 T44 T45 T46 T47 T48 T49 T50 T51 T52 T53 T54 T55 T56 T57]
    [B C D E F G H I J K L M N O P Q T17 T18 T19 T20 T21 T22 T23 T24 T25 T26 T27 T28 T29 T30 T31 T32 T33 T34 T35 T36 T37 T38 T39 T40 T41 T42 T43 T44 T45 T46 T47 T48 T49 T50 T51 T52 T53 T54 T55 T56 T57 T58]
    [B C D E F G H I J K L M N O P Q T17 T18 T19 T20 T21 T22 T23 T24 T25 T26 T27 T28 T29 T30 T31 T32 T33 T34 T35 T36 T37 T38 T39 T40 T41 T42 T43 T44 T45 T46 T47 T48 T49 T50 T51 T52 T53 T54 T55 T56 T57 T58 T59]
    [B C D E F G H I J K L M N O P Q T17 T18 T19 T20 T21 T22 T23 T24 T25 T26 T27 T28 T29 T30 T31 T32 T33 T34 T35 T36 T37 T38 T39 T40 T41 T42 T43 T44 T45 T46 T47 T48 T49 T50 T51 T52 T53 T54 T55 T56 T57 T58 T59 T60]
    [B C D E F G H I J K L M N O P Q T17 T18 T19 T20 T21 T22 T23 T24 T25 T26 T27 T28 T29 T30 T31 T32 T33 T34 T35 T36 T37 T38 T39 T40 T41 T42 T43 T44 T45 T46 T47 T48 T49 T50 T51 T52 T53 T54 T55 T56 T57 T58 T59 T60 T61]
    [B C D E F G H I J K L M N O P Q T17 T18 T19 T20 T21 T22 T23 T24 T25 T26 T27 T28 T29 T30 T31 T32 T33 T34 T35 T36 T37 T38 T39 T40 T41 T42 T43 T44 T45 T46 T47 T48 T49 T50 T51 T52 T53 T54 T55 T56 T57 T58 T59 T60 T61 T62]
    [B C D E F G H I J K L M N O P Q T17 T18 T19 T20 T21 T22 T23 T24 T25 T26 T27 T28 T29 T30 T31 T32 T33 T34 T35 T36 T37 T38 T39 T40 T41 T42 T43 T44 T45 T46 T47 T48 T49 T50 T51 T52 T53 T54 T55 T56 T57 T58 T59 T60 T61 T62 T63]
    [B C D E F G H I J K L M N O P Q T17 T18 T19 T20 T21 T22 T23 T24 T25 T26 T27 T28 T29 T30 T31 T32 T33 T34 T35 T36 T37 T38 T39 T40 T41 T42 T43 T44 T45 T46 T47 T48 T49 T50 T51 T52 T53 T54 T55 T56 T57 T58 T59 T60 T61 T62 T63 T64]
    [B C D E F G H I J K L M N O P Q T17 T18 T19 T20 T21 T22 T23 T24 T25 T26 T27 T28 T29 T30 T31 T32 T33 T34 T35 T36 T37 T38 T39 T40 T41 T42 T43 T44 T45 T46 T47 T48 T49 T50 T51 T52 T53 T54 T55 T56 T57 T58 T59 T60 T61 T62 T63 T64 T65]
    [B C D E F G H I J K L M N O P Q T17 T18 T19 T20 T21 T22 T23 T24 T25 T26 T27 T28 T29 T30 T31 T32 T33 T34 T35 T36 T37 T38 T39 T40 T41 T42 T43 T44 T45 T46 T47 T48 T49 T50 T51 T52 T53 T54 T55 T56 T57 T58 T59 T60 T61 T62 T63 T64 T65 T66]
    [B C D E F G H I J K L M N O P Q T17 T18 T19 T20 T21 T22 T23 T24 T25 T26 T27 T28 T29 T30 T31 T32 T33 T34 T35 T36 T37 T38 T39 T40 T41 T42 T43 T44 T45 T46 T47 T48 T49 T50 T51 T52 T53 T54 T55 T56 T57 T58 T59 T60 T61 T62 T63 T64 T65 T66 T67]
    [B C D E F G H I J K L M N O P Q T17 T18 T19 T20 T21 T22 T23 T24 T25 T26 T27 T28 T29 T30 T31 T32 T33 T34 T35 T36 T37 T38 T39 T40 T41 T42 T43 T44 T45 T46 T47 T48 T49 T50 T51 T52 T53 T54 T55 T56 T57 T58 T59 T60 T61 T62 T63 T64 T65 T66 T67 T68]
    [B C D E F G H I J K L M N O P Q T17 T18 T19 T20 T21 T22 T23 T24 T25 T26 T27 T28 T29 T30 T31 T32 T33 T34 T35 T36 T37 T38 T39 T40 T41 T42 T43 T44 T45 T46 T47 T48 T49 T50 T51 T52 T53 T54 T55 T56 T57 T58 T59 T60 T61 T62 T63 T64 T65 T66 T67 T68 T69]
    [B C D E F G H I J K L M N O P Q T17 T18 T19 T20 T21 T22 T23 T24 T25 T26 T27 T28 T29 T30 T31 T32 T33 T34 T35 T36 T37 T38 T39 T40 T41 T42 T43 T44 T45 T46 T47 T48 T49 T50 T51 T52 T53 T54 T55 T56 T57 T58 T59 T60 T61 T62 T63 T64 T65 T66 T67 T68 T69 T70]
    [B C D E F G H I J K L M N O P Q T17 T18 T19 T20 T21 T22 T23 T24 T25 T26 T27 T28 T29 T30 T31 T32 T33 T34 T35 T36 T37 T38 T39 T40 T41 T42 T43 T44 T45 T46 T47 T48 T49 T50 T51 T52 T53 T54 T55 T56 T57 T58 T59 T60 T61 T62 T63 T64 T65 T66 T67 T68 T69 T70 T71]
    [B C D E F G H I J K L M N O P Q T17 T18 T19 T20 T21 T22 T23 T24 T25 T26 T27 T28 T29 T30 T31 T32 T33 T34 T35 T36 T37 T38 T39 T40 T41 T42 T43 T44 T45 T46 T47 T48 T49 T50 T51 T52 T53 T54 T55 T56 T57 T58 T59 T60 T61 T62 T63 T64 T65 T66 T67 T68 T69 T70 T71 T72]
    [B C D E F G H I J K L M N O P Q T17 T18 T19 T20 T21 T22 T23 T24 T25 T26 T27 T28 T29 T30 T31 T32 T33 T34 T35 T36 T37 T38 T39 T40 T41 T42 T43 T44 T45 T46 T47 T48 T49 T50 T51 T52 T53 T54 T55 T56 T57 T58 T59 T60 T61 T62 T63 T64 T65 T66 T67 T68 T69 T70 T71 T72 T73]
    [B C D E F G H I J K L M N O P Q T17 T18 T19 T20 T21 T22 T23 T24 T25 T26 T27 T28 T29 T30 T31 T32 T33 T34 T35 T36 T37 T38 T39 T40 T41 T42 T43 T44 T45 T46 T47 T48 T49 T50 T51 T52 T53 T54 T55 T56 T57 T58 T59 T60 T61 T62 T63 T64 T65 T66 T67 T68 T69 T70 T71 T72 T73 T74]
    [B C D E F G H I J K L M N O P Q T17 T18 T19 T20 T21 T22 T23 T24 T25 T26 T27 T28 T29 T30 T31 T32 T33 T34 T35 T36 T37 T38 T39 T40 T41 T42 T43 T44 T45 T46 T47 T48 T49 T50 T51 T52 T53 T54 T55 T56 T57 T58 T59 T60 T61 T62 T63 T64 T65 T66 T67 T68 T69 T70 T71 T72 T73 T74 T75]
    [B C D E F G H I J K L M N O P Q T17 T18 T19 T20 T21 T22 T23 T24 T25 T26 T27 T28 T29 T30 T31 T32 T33 T34 T35 T36 T37 T38 T39 T40 T41 T42 T43 T44 T45 T46 T47 T48 T49 T50 T51 T52 T53 T54 T55 T56 T57 T58 T59 T60 T61 T62 T63 T64 T65 T66 T67 T68 T69 T70 T71 T72 T73 T74 T75 T76]
    [B C D E F G H I J K L M N O P Q T17 T18 T19 T20 T21 T22 T23 T24 T25 T26 T27 T28 T29 T30 T31 T32 T33 T34 T35 T36 T37 T38 T39 T40 T41 T42 T43 T44 T45 T46 T47 T48 T49 T50 T51 T52 T53 T54 T55 T56 T57 T58 T59 T60 T61 T62 T63 T64 T65 T66 T67 T68 T69 T70 T71 T72 T73 T74 T75 T76 T77]
    [B C D E F G H I J K L M N O P Q T17 T18 T19 T20 T21 T22 T23 T24 T25 T26 T27 T28 T29 T30 T31 T32 T33 T34 T35 T36 T37 T38 T39 T40 T41 T42 T43 T44 T45 T46 T47 T48 T49 T50 T51 T52 T53 T54 T55 T56 T57 T58 T59 T60 T61 T62 T63 T64 T65 T66 T67 T68 T69 T70 T71 T72 T73 T74 T75 T76 T77 T78]
    [B C D E F G H I J K L M N O P Q T17 T18 T19 T20 T21 T22 T23 T24 T25 T26 T27 T28 T29 T30 T31 T32 T33 T34 T35 T36 T37 T38 T39 T40 T41 T42 T43 T44 T45 T46 T47 T48 T49 T50 T51 T52 T53 T54 T55 T56 T57 T58 T59 T60 T61 T62 T63 T64 T65 T66 T67 T68 T69 T70 T71 T72 T73 T74 T75 T76 T77 T78 T79]
    [B C D E F G H I J K L M N O P Q T17 T18 T19 T20 T21 T22 T23 T24 T25 T26 T27 T28 T29 T30 T31 T32 T33 T34 T35 T36 T37 T38 T39 T40 T41 T42 T43 T44 T45 T46 T47 T48 T49 T50 T51 T52 T53 T54 T55 T56 T57 T58 T59 T60 T61 T62 T63 T64 T65 T66 T67 T68 T69 T70 T71 T72 T73 T74 T75 T76 T77 T78 T79 T80]
}

impl<A: Actor> HandledList<A> for () {
    const HANDLERS: &'static [Handler] = &[];

    fn dispatch(_: &mut A, item: Item<'_>, _: Turning<'_>, _: &'static Declared) -> Result<(), Fault> {
        unhandled::<A>(role(&item))
    }

    fn reread_context(_: KindId, _: &Written, _: usize, _: (Refs<'_>, Tickets<'_>)) -> Result<(), DecodeError> {
        Err(unanswered_context())
    }
}

/// What a library does before every turn of an actor that takes it in, to keep what it holds of the actor true of the
/// turns it does not handle itself (ADR-0059).
pub trait Watches<A: Actor>: 'static {
    /// A turn of `actor` handling an item of `role` is about to run. A stage's item is mail of the stage's kind, a
    /// [`Role::Kind`], as the engine sends it (ADR-0020).
    fn before(actor: &mut A, role: Role);
}

/// The handler list `L`, whose library's `W` is told of every turn of the actor (ADR-0059).
///
/// A library's `handles!` answers it in place of a bare tuple. In a list joined with others by [`Both`], `W` is told of
/// the turns the others' handlers take too.
pub struct Watched<W, L>(PhantomData<fn() -> (W, L)>);

impl<A: Actor, W: Watches<A>, L: HandledList<A>> HandledList<A> for Watched<W, L> {
    const HANDLERS: &'static [Handler] = L::HANDLERS;

    #[inline]
    fn before(actor: &mut A, role: Role) {
        W::before(actor, role);
        L::before(actor, role);
    }

    fn dispatch(actor: &mut A, item: Item<'_>, turning: Turning<'_>, declared: &'static Declared) -> Result<(), Fault> {
        L::dispatch(actor, item, turning, declared)
    }

    fn reread_context(
        answer: KindId,
        context: &Written,
        limit: usize,
        reading: (Refs<'_>, Tickets<'_>),
    ) -> Result<(), DecodeError> {
        L::reread_context(answer, context, limit, reading)
    }
}

/// Two handler lists joined into one: what `#[actor(with(a, b, …))]` writes when an actor takes in more than one
/// library's handlers beside its own (ADR-0059).
pub struct Both<L, R>(PhantomData<fn() -> (L, R)>);

/// The most handlers a joined list holds across combined libraries and an actor's own handlers.
const MOST_HANDLERS: usize = 128;

/// Static joined handler slice built at compile time for [`Both`].
struct JoinedHandlers {
    entries: [Handler; MOST_HANDLERS],
    len: usize,
}

impl JoinedHandlers {
    const fn of(left: &[Handler], right: &[Handler]) -> Self {
        let mut entries = [const { Handler::Ended }; MOST_HANDLERS];
        let mut len = 0;

        let mut at = 0;
        while at < left.len() {
            assert!(len < MOST_HANDLERS, "a handler list holds at most 128 entries across all libraries");
            let prev = mem::replace(&mut entries[len], left[at].copy_static());
            mem::forget(prev);
            len += 1;
            at += 1;
        }

        let mut at = 0;
        while at < right.len() {
            assert!(len < MOST_HANDLERS, "a handler list holds at most 128 entries across all libraries");
            let prev = mem::replace(&mut entries[len], right[at].copy_static());
            mem::forget(prev);
            len += 1;
            at += 1;
        }

        Self { entries, len }
    }

    const fn entries(&'static self) -> &'static [Handler] {
        self.entries.split_at(self.len).0
    }
}

/// Compile-time holder joining `L` and `R`'s handler slices for `A`.
struct BothHandlers<A, L, R>(PhantomData<fn() -> A>, PhantomData<fn() -> (L, R)>);

impl<A: Actor, L: HandledList<A>, R: HandledList<A>> BothHandlers<A, L, R> {
    const JOINED: &'static JoinedHandlers = &JoinedHandlers::of(L::HANDLERS, R::HANDLERS);
}

fn handles_exact(handlers: &[Handler], item_role: Role) -> bool {
    handlers.iter().any(|handler| {
        let listed = handler.role();
        listed != Role::Others && takes(listed, item_role)
    })
}

fn has_others(handlers: &[Handler]) -> bool {
    handlers.iter().any(|handler| handler.role() == Role::Others)
}

fn has_answer(handlers: &[Handler], answer: KindId) -> bool {
    handlers.iter().any(|handler| handler.role() == Role::Answer(answer))
}

impl<A: Actor, L: HandledList<A>, R: HandledList<A>> HandledList<A> for Both<L, R> {
    const HANDLERS: &'static [Handler] = BothHandlers::<A, L, R>::JOINED.entries();

    #[inline]
    fn before(actor: &mut A, role: Role) {
        L::before(actor, role);
        R::before(actor, role);
    }

    fn dispatch(actor: &mut A, item: Item<'_>, turning: Turning<'_>, declared: &'static Declared) -> Result<(), Fault> {
        let item_role = role(&item);
        if handles_exact(L::HANDLERS, item_role) {
            return L::dispatch(actor, item, turning, declared);
        }
        if handles_exact(R::HANDLERS, item_role) {
            return R::dispatch(actor, item, turning, declared);
        }
        if matches!(item, Item::Mail(_)) {
            if has_others(L::HANDLERS) {
                return L::dispatch(actor, item, turning, declared);
            }
            if has_others(R::HANDLERS) {
                return R::dispatch(actor, item, turning, declared);
            }
        }

        unhandled::<A>(item_role)
    }

    fn reread_context(
        answer: KindId,
        context: &Written,
        limit: usize,
        reading: (Refs<'_>, Tickets<'_>),
    ) -> Result<(), DecodeError> {
        if has_answer(L::HANDLERS, answer) {
            return L::reread_context(answer, context, limit, reading);
        }
        if has_answer(R::HANDLERS, answer) {
            return R::reread_context(answer, context, limit, reading);
        }

        Err(unanswered_context())
    }
}
