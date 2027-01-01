//! A turn a host runs for an actor whose code runs where the engine cannot see it: a guest (ADR-0015).

use super::asked::SlotState;
use super::{Closing, Interrupt, Owing, Replying, Seat, Stood, Turning, Why};
use crate::records::Staging;
use crate::resource::{Reach, Resources};
use crate::{
    Above, Asked, Asking, Awaited, Chain, Claim, Claimed, Code, DeclaredRef, Due, Effect, ErasedActorRef, Fault, Gift,
    Giver, Instances, JobCode, JobId, Keeping, Level, Line, MailId, Mailed, NotHeld, NotOwed, Owed, Owes, Payload,
    ProtocolId, Puts, Reliant, Relying, Runs, SeatNumber, Seated, Seats, SentAs, Spares, Submitted, Table, Tie,
    Unreadable, What, Written, carry, take_claimed,
};
use aethereal_data::{ActorId, ActorPath, KeyName, Keyed, KindId, PathSegment, Plain, split_generation_key_name};
use alloc::boxed::Box;
use alloc::vec::Vec;
use core::convert::Infallible;

/// A turn as a host runs it: the guest's sends and lines are handed in after its code ran, each send checked as a
/// native send is at its call, against its receiver's type (ADR-0015, ADR-0059).
pub struct Hosted<'a> {
    seat: Seat<'a>,
    /// Whom the answer to a request reaches.
    source: Source,
    chain: Chain,
    /// The children the turn spawned, in the order it spawned them, whose `begin`s send and log as themselves.
    spawned: Vec<Spawned>,
    /// Where the pieces of mail handed in lie among what the turn asked for, for what the guest claims goes with one
    /// (ADR-0010).
    sent: Sent,
}

/// Where a hosted turn's pieces of mail lie in its mail buffer: one after another, from the first handed in, as
/// nothing else is added between them.
#[derive(Clone, Copy)]
enum Sent {
    /// None has been handed in.
    Nothing,
    /// The first lies at `from`, and `pieces` have been.
    From { from: usize, pieces: usize },
}

/// A child a hosted turn spawned: who it is, where it stands, what its type declares, who spawned it, and how many
/// pieces of mail its `begin` has sent.
struct Spawned {
    me: Seated,
    path: ActorPath,
    declared: DeclaredRef,
    by: Seated,
    sent: u64,
}

/// Who a hosted turn's sender is.
#[derive(Clone, Copy)]
enum Source {
    /// The actor's `begin`, which handles nothing.
    Begin,
    /// The source of the item handled.
    Item(Seated),
    /// The actor's closing turn, which handles nothing.
    End,
}

/// What a piece of mail a guest's code sent is to a request, as its code says: its host checks it (ADR-0017).
#[derive(Debug, PartialEq, Eq)]
pub enum Request {
    /// Nothing the code says: a tell.
    Not,
    /// It answers the request the turn handles, as the handler of the guest's code returned the answer: refused when
    /// the item is no request, or one the turn has answered or held (ADR-0017, ADR-0059).
    Replies,
    /// It asks a request, to be answered with a kind `answer` names, keeping `context`, with the pins its host made for
    /// it (ADR-0014), and due as `due` says: what the guest's code stated, or the deadline its library inherited for it
    /// from the request its turn handles, as a native turn's ask inherits (ADR-0041).
    Asks { answer: KindId, context: Written, due: Due },
    /// It answers the request of the count `request` its receiver asked, which the actor held.
    Answers { request: u64 },
}

/// The reason of a guest's turn that sent what its declaration does not allow (ADR-0013, ADR-0015).
#[derive(Debug, PartialEq, Eq, Plain)]
#[kind(name = "aether.actor.false_send")]
pub struct FalseSend;

/// Why a host does not hand its guest's turn a child the turn recorded spawning.
#[derive(Debug, PartialEq, Eq)]
pub enum Unspawned {
    /// The child's type does not stand beneath the spawner's, as its parent says, or the spawner's type does not list
    /// it among what it spawns: the turn broke its declaration, and fails with [`FalseSend`], as for a send past it
    /// (ADR-0022, ADR-0059).
    Unadmitted,
    /// The spawner is not who it says, the key is not of the type's keying, or the key is taken: the guest's records
    /// do not read back.
    Garbled,
}

/// The reason of a guest's turn that watched an actor though the watcher's type does not handle endings (ADR-0013,
/// ADR-0015).
#[derive(Debug, PartialEq, Eq, Plain)]
#[kind(name = "aether.actor.false_watch")]
pub struct FalseWatch;

/// The reason of a guest's turn that asked its host to rely on an actor for a protocol it proved itself, though the
/// actor is none the guest proves on its own, its own, its parent, or a child the turn spawned, or its type does not
/// list every kind of the protocol: what a guest's library would not have asked (ADR-0013, ADR-0054).
#[derive(Debug, PartialEq, Eq, Plain)]
#[kind(name = "aether.actor.false_rely")]
pub struct FalseRely;

/// The reason of a guest's turn that asked of the program's lifecycle what the asker's declaration does not list: a
/// stage it does not subscribe to, or a stop from a `begin` (ADR-0015, ADR-0020).
#[derive(Debug, PartialEq, Eq, Plain)]
#[kind(name = "aether.actor.false_stage")]
pub struct FalseStage;

/// The reason of a guest's call that trapped: every actor of its instance ends with it (ADR-0015).
#[derive(Debug, PartialEq, Eq, Plain)]
#[kind(name = "aether.actor.trapped")]
pub struct Trapped;

/// The reason of a blocking turn stopped by its parent (`turn.interrupt`), its deadline, or its engine going:
/// native and guest blocking turns alike end cleanly with this fault, dropping any in-flight instance or resources so
/// half-mutated state never survives (ADR-0015, ADR-0072).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.actor.cancelled")]
pub struct Cancelled;

impl From<Cancelled> for Fault {
    fn from(_: Cancelled) -> Self {
        Self::bare::<Cancelled>()
    }
}

/// The reason of a guest's call that wrote what does not read back: every actor of its instance ends with it
/// (ADR-0015).
#[derive(Debug, PartialEq, Eq, Plain)]
#[kind(name = "aether.actor.garbled")]
pub struct Garbled;

/// The reason of a guest's call that changed its references to a blob it was not given, or dropped more of them than
/// it held: every actor of its instance ends with it (ADR-0014, ADR-0015).
#[derive(Debug, PartialEq, Eq, Plain)]
#[kind(name = "aether.actor.forged")]
pub struct Forged;

/// Why a call into a guest broke, so that nothing runs in its instance again: its host drops the instance, and every
/// actor of it ends with this reason (ADR-0015).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Broke {
    /// The code trapped.
    Trapped,
    /// What the call wrote does not read back, or names what the call did not make.
    Garbled,
    /// The call changed its references to a blob it was not given, or dropped more of them than it held.
    Forged,
    /// The call was a blocking turn's, and its host stopped it as the turn was asked to stop (ADR-0072).
    Cancelled,
}

impl Broke {
    /// The fault every actor of the instance ends with.
    ///
    /// # Panics
    ///
    /// Never: each reason holds nothing, so it is always written.
    #[must_use]
    pub fn fault(self) -> Fault {
        let fault = match self {
            Self::Trapped => Fault::new(&Trapped),
            Self::Garbled => Fault::new(&Garbled),
            Self::Forged => Fault::new(&Forged),
            Self::Cancelled => Fault::new(&Cancelled),
        };
        let Ok(fault) = fault else {
            panic!("a reason that holds nothing is written");
        };

        fault
    }
}

impl<'a> Turning<'a> {
    /// The turn of an actor whose type declares `declared`, as a host runs it, and the instances of its part it was
    /// lent, for the host to take the instance its code runs in from.
    #[must_use]
    pub fn hosted(self, declared: &'a DeclaredRef) -> (Hosted<'a>, &'a mut Instances) {
        // A guest's host reads no stop of its own: what interrupts a guest's turn is its instance's (ADR-0072). Nor
        // does it read the mail's id: what came with the mail is in what it keeps already, by its stand-in when it is
        // a blocking actor's (ADR-0010).
        let Self {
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
            cancel: _,
            mail: _,
        } = self;

        let owing = Owing::Item(tie);
        // A guest puts by handing its bytes to its host, and its jobs are lent nothing, so its host's turn reaches the
        // actor's resources alone (ADR-0042).
        let (keeps, held) = keeps.reach();
        let seat =
            Seat { me, path, above, table, made, asked, keeps, held, sent, sent_before: sent, declared, owing, due };

        (Hosted { seat, source: Source::Item(source), chain, spawned: Vec::new(), sent: Sent::Nothing }, instances)
    }
}

impl<'a> Closing<'a> {
    /// The closing turn of an actor whose type declares `declared`, as a host runs it: the turn, why it runs, and the instances of its part, for the host to take the instance its
    /// code runs in from (ADR-0009, ADR-0015).
    #[must_use]
    pub fn hosted(self, declared: &'a DeclaredRef) -> (Hosted<'a>, Why, &'a mut Instances) {
        let Self { me, path, above, table, asked, instances, keeps, sent, why } = self;
        let (owing, due) = (Owing::NOTHING, Due::Never);
        let (keeps, held) = keeps.reach();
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
            owing,
            due,
        };
        let chain = Chain { root: MailId { sender: me.id, count: sent }, depth: 0 };
        let hosted = Hosted { seat, source: Source::End, chain, spawned: Vec::new(), sent: Sent::Nothing };

        (hosted, why, instances)
    }
}

impl<'a> Hosted<'a> {
    /// The `begin` of the actor `me` names, at `path`, beneath `above`, whose type declares `declared`, reading
    /// `table`, adding to `asked`, and keeping what it takes in `keeping`: for a host, which begins a root or a child of
    /// its guest's code.
    #[must_use]
    pub fn beginning(
        me: Seated,
        path: &'a ActorPath,
        above: &'a Above,
        table: &'a dyn Table,
        asked: &'a mut Asked,
        declared: &'a DeclaredRef,
        keeping: &'a mut Keeping,
    ) -> Self {
        let (keeps, held) = keeping.keeps().reach();
        let seat = Seat {
            me,
            path,
            above,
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
        let chain = Chain { root: MailId { sender: me.id, count: 0 }, depth: 0 };

        Self { seat, source: Source::Begin, chain, spawned: Vec::new(), sent: Sent::Nothing }
    }

    /// The actor whose turn this is.
    #[must_use]
    pub const fn me(&self) -> Seated {
        self.seat.me
    }

    /// The source of the item handled: nothing for a `begin`.
    #[must_use]
    pub const fn source(&self) -> Option<Seated> {
        match self.source {
            Source::Begin | Source::End => None,
            Source::Item(source) => Some(source),
        }
    }

    /// Where the item handled stands in its chain.
    #[must_use]
    pub const fn chain(&self) -> Chain {
        self.chain
    }

    /// How many pieces of mail the actor has sent, this turn's so far included.
    #[must_use]
    pub const fn sent(&self) -> u64 {
        self.seat.sent
    }

    /// Sends `bytes`, mail of `kind`, to the actor `to` names, by `by`: the actor whose turn this is, or a child it
    /// spawned, in its `begin`. The mail holds `held`, a pin on each blob its bytes refer to, each at where its
    /// reference begins in them, as a native send's does (ADR-0014). It is to a request what `request` says: one it
    /// asks is filed for the engine as a native turn's is (ADR-0017). Refused when no send the sender declares there
    /// reaches it.
    ///
    /// # Errors
    ///
    /// [`FalseSend`] when the sender's declaration does not allow it, the turn spawned no such child, or it asks or
    /// answers a request where the actor's turn does not, or asks one whose answer its type does not handle.
    #[inline]
    pub fn send(
        &mut self,
        by: Seated,
        to: Seated,
        kind: KindId,
        bytes: &[u8],
        request: Request,
        #[cfg(feature = "std")] held: &[crate::Pinning],
    ) -> Result<(), FalseSend> {
        // The mail is stamped with the type of whoever sent it, as its host knows it: the actor whose turn this is, or a
        // child it spawned, whose `begin` sent it (ADR-0058).
        let declared = if by == self.seat.me {
            self.seat.declared.clone()
        } else {
            self.spawned.iter().find(|child| child.me == by).ok_or(FalseSend)?.declared.clone()
        };
        // A reply or an answer to a held request goes to its asker, which is handed it as what became of its request:
        // the engine checks its kind against the request, and not against what the asker lists (ADR-0017). Any other
        // send is of a kind its receiver lists, as a native send's build checks (ADR-0059). An actor the table no
        // longer holds has ended, and its mail is dropped where it would be handed over. No receiver lists an
        // interrupt, as a blocking actor's stand-in reads it in its code's place (ADR-0072).
        let answers = matches!(request, Request::Replies | Request::Answers { .. });
        let takes =
            |receiver: DeclaredRef| receiver.lists(kind) || self.interrupts(by, kind, &request, receiver.is_blocking());
        let is_taken = answers || self.receiver(to.id).is_none_or(takes);
        if !is_taken {
            return Err(FalseSend);
        }
        // Most mail refers to no blob, and is written with nothing kept beside it.
        #[cfg(feature = "std")]
        let bytes = if held.is_empty() {
            self.write(bytes)
        } else {
            self.write_holding(bytes, held)
        };
        #[cfg(not(feature = "std"))]
        let bytes = self.write(bytes);
        let count = if by == self.seat.me {
            self.seat.sent += 1;
            self.seat.sent
        } else {
            let child = self.spawned.iter_mut().find(|child| child.me == by).ok_or(FalseSend)?;
            child.sent += 1;
            child.sent
        };
        // A request is the mail that asks it, so it is counted as that mail is.
        let (tie, due) = match request {
            Request::Not => (Tie::TELL, Due::Never),
            Request::Replies => (self.reply(by, to)?, Due::Never),
            Request::Asks { answer, context, due } => (self.ask(by, count, answer, context, due)?, due),
            Request::Answers { request } => (self.answer(by, to, kind, request)?, Due::Never),
        };
        let mailed = Mailed { by, sent_as: SentAs::Actor(declared), to, count, kind, bytes, tie, due };
        let pieces = self.seat.asked.buffers.mailed.len();
        self.seat.asked.buffers.mailed.push(mailed);
        self.sent = match self.sent {
            Sent::Nothing => Sent::From { from: pieces, pieces: 1 },
            Sent::From { from, pieces } => Sent::From { from, pieces: pieces + 1 },
        };

        Ok(())
    }

    /// Whether the mail of `kind` that `by` sends, which is to a request what `request` says, is an interrupt a native
    /// turn could have sent, to a receiver that is blocking or not: a tell from the actor's own turn of an item, of a
    /// sync type, to a blocking actor, as [`Turn::interrupt`](crate::Doing::interrupt) builds for no other. Whether the
    /// sender is the receiver's parent is the receiver's stand-in's to read, as it is natively: it drops an interrupt
    /// from any other actor with a warning (ADR-0072). Kept out of line, as only mail its receiver does not list is
    /// asked of.
    #[cold]
    #[inline(never)]
    fn interrupts(&self, by: Seated, kind: KindId, request: &Request, is_to_blocking: bool) -> bool {
        let is_interrupt = kind == KindId::of::<Interrupt>();
        let is_tell = matches!(request, Request::Not);
        let is_own_turn = by == self.seat.me && matches!(self.source, Source::Item(_));
        let is_sync = !self.seat.declared.is_blocking();

        is_interrupt && is_tell && is_own_turn && is_sync && is_to_blocking
    }

    /// Holds the guest to `claim`, what its code claims it did with a resource in this turn, or in the `begin` of a
    /// child it spawned in it: moves the resource as a native turn's call would have, the claims in the order made,
    /// after every send of the turn has been handed in, so a claim that a resource goes with a piece of mail names
    /// the `send`th of them (ADR-0010, ADR-0015).
    ///
    /// # Errors
    ///
    /// [`NotHeld`] when the claim is false: the claimant holds no such resource, none came to it so, or the mail it
    /// names was not sent by it.
    pub fn claim(&mut self, claim: Claim) -> Result<(), NotHeld> {
        let Claim { by, ticket, what } = claim;
        match what {
            Claimed::Took => {
                let Source::Item(source) = self.source else {
                    return Err(NotHeld);
                };
                let is_mine = by == self.seat.me;
                let took = is_mine && self.keeping_of(by).ok_or(NotHeld)?.take_claimed(ticket, source);
                if !took {
                    return Err(NotHeld);
                }
            }
            Claimed::TookConfig => {
                let giver = Giver::above(&self.above_of(by).ok_or(NotHeld)?);
                let kept = take_claimed(&mut self.seat.asked.buffers.gifts, giver, ticket).ok_or(NotHeld)?;
                self.keeping_of(by).ok_or(NotHeld)?.adopt(kept);
            }
            Claimed::Gave => {
                let kept = self.keeping_of(by).ok_or(NotHeld)?.give_up_claimed(ticket).ok_or(NotHeld)?;
                self.seat.asked.buffers.gifts.push(Gift::loose(by, kept));
            }
            Claimed::Carried { send } => {
                let mailed = self.sent_piece(send).ok_or(NotHeld)?;
                let (to, mail) = (mailed.to, MailId { sender: mailed.by.id, count: mailed.count });
                let is_theirs = mail.sender == by.id;
                if !is_theirs {
                    return Err(NotHeld);
                }
                carry(&mut self.seat.asked.buffers.gifts, &[ticket], by, to, mail).map_err(|_| NotHeld)?;
            }
            // Its host handed the resource to the child as it began it, before any claim was held to.
            Claimed::Configured => return Err(NotHeld),
        }

        Ok(())
    }

    /// What the answer by `by` to `to` that the handler of the guest's code returned is to a request: the answer to the
    /// item handled, when that is a request this turn has not answered or held (ADR-0017, ADR-0059). An answer by
    /// another than the actor, to another than the item's source, to an item that asked for none, and a second
    /// answer, are false sends: a native turn drops an answer to an item that asked for none and sends nothing.
    fn reply(&mut self, by: Seated, to: Seated) -> Result<Tie, FalseSend> {
        let is_mine = by == self.seat.me;
        let is_to_source = matches!(self.source, Source::Item(source) if source == to);
        let is_reply = is_mine && is_to_source;
        if !is_reply {
            return Err(FalseSend);
        }
        let Ok(Replying::Request(count)) = self.seat.owing.answers() else {
            return Err(FalseSend);
        };
        self.seat.owing = Owing::Answered;

        Ok(Tie::answers(count))
    }

    /// What the `count`th piece of mail `by` sends carries as the request it asks, to be answered with a kind `answer`
    /// names by `due`, filed with `context` beside `by`: refused unless it is the actor's own turn that handles an
    /// item, its `begin`, or the `begin` of a child the turn spawned, as only those ask, and the asker's type handles
    /// the answer (ADR-0017). Kept out of line: most mail asks nothing, and inlined it keeps the send from being
    /// inlined where each is read.
    #[cold]
    #[inline(never)]
    fn ask(&mut self, by: Seated, count: u64, answer: KindId, context: Written, due: Due) -> Result<Tie, FalseSend> {
        let is_mine = by == self.seat.me;
        let declared = if is_mine {
            self.seat.declared.clone()
        } else {
            self.spawned.iter().find(|child| child.me == by).ok_or(FalseSend)?.declared.clone()
        };
        let is_asking = !is_mine || matches!(self.source, Source::Item(_) | Source::Begin);
        let handles = declared.handles_answer(answer);
        let asks = is_asking && handles;
        if !asks {
            return Err(FalseSend);
        }
        self.seat.asked.asks.push((by, Awaited::Request(Asking { count, answer, context, lent: Vec::new(), due })));

        Ok(Tie::asks(count))
    }

    /// What the piece of mail `by` sends to `to`, of `kind`, carries as the answer to the request of the count
    /// `request` that `to` asked and the actor held: refused unless it is the actor's own turn that handles an item or
    /// its closing turn, as only such a turn answers. The engine checks that the actor holds the debt once the turn
    /// has run (ADR-0017).
    /// Kept out of line, as most mail answers nothing held.
    #[cold]
    #[inline(never)]
    fn answer(&mut self, by: Seated, to: Seated, kind: KindId, request: u64) -> Result<Tie, FalseSend> {
        let is_mine = by == self.seat.me;
        let is_handling = matches!(self.source, Source::Item(_) | Source::End);
        let answers = is_mine && is_handling;
        if !answers {
            return Err(FalseSend);
        }
        let owed = Owed { holder: by, asker: to, request };
        self.seat.asked.owes.push(Owes::Answers { owed, answer: kind });

        Ok(Tie::answers(request))
    }

    /// The count the next piece of mail `by` sends takes, or the next job it runs: the actor whose turn this is, or a
    /// child it spawned, in its `begin`. Nothing when the turn spawned no such child.
    #[must_use]
    pub fn next_count(&self, by: Seated) -> Option<u64> {
        if by == self.seat.me {
            return Some(self.seat.sent + 1);
        }
        let child = self.spawned.iter().find(|child| child.me == by)?;

        Some(child.sent + 1)
    }

    /// Runs the job of `kind` written as `bytes`, by `by`, the actor whose turn this is or a child it spawned, in its
    /// `begin`, keeping `context` until it is answered with a kind `answer` names: it takes the next count of what `by`
    /// sends, and is filed as a native turn's job is, with `lent`, a pin on each blob it refers to, as often as it
    /// refers to it (ADR-0018).
    ///
    /// # Errors
    ///
    /// [`FalseSend`] when the turn spawned no such child, it is the actor's closing turn, which runs no job, or the
    /// runner's type does not handle the answer: what a guest's library would not have built (ADR-0013).
    #[cfg(feature = "std")]
    pub fn run(
        &mut self,
        by: Seated,
        kind: KindId,
        answer: KindId,
        bytes: Vec<u8>,
        lent: Vec<crate::Bytes>,
        context: Written,
    ) -> Result<(), FalseSend> {
        let is_mine = by == self.seat.me;
        let declared = if is_mine {
            self.seat.declared.clone()
        } else {
            self.spawned.iter().find(|child| child.me == by).ok_or(FalseSend)?.declared.clone()
        };
        let is_closing = is_mine && matches!(self.source, Source::End);
        let handles = declared.handles_answer(answer);
        let runs = !is_closing && handles;
        if !runs {
            return Err(FalseSend);
        }
        let count = if is_mine {
            self.seat.sent += 1;
            self.seat.sent
        } else {
            let child = self.spawned.iter_mut().find(|child| child.me == by).ok_or(FalseSend)?;
            child.sent += 1;
            child.sent
        };
        let refers = lent.iter().map(crate::Bytes::id).collect();
        // A guest's job is lent no buffer: its turn does not know whether the type the program runs it with fills
        // buffers (ADR-0042).
        let code = JobCode::Guest(kind);
        let buffers = Spares::new();
        let given = Vec::new();
        self.seat.asked.buffers.jobs.push(Submitted { by, count, code, answer, bytes, refers, buffers, given });
        // A job is cancelled by its asker, and inherits no deadline (ADR-0041).
        self.seat.asked.asks.push((by, Awaited::Job(Asking { count, answer, context, lent, due: Due::Never })));

        Ok(())
    }

    /// Cancels the job `job`, as its guest's code cancelled it: when the actor whose turn this is ran it, or a child it
    /// spawned, as a native turn's cancel of a job another actor ran does nothing (ADR-0018).
    pub fn cancel(&mut self, job: JobId) {
        let sender = job.mail().sender;
        let is_mine = sender == self.seat.me.id;
        let is_child = self.spawned.iter().any(|child| child.me.id == sender);
        let is_own = is_mine || is_child;
        if is_own {
            self.seat.asked.buffers.cancelled.push(job);
        }
    }

    /// Holds the request the turn handles, as its guest's code held it, to be answered with a kind `answer` names in a
    /// later turn: before its sends are handed in, so an answer to it among them is refused (ADR-0017).
    ///
    /// # Errors
    ///
    /// [`NotOwed`] when the item is no request, or the turn is no turn of an item.
    pub fn hold(&mut self, answer: KindId) -> Result<(), NotOwed> {
        let Source::Item(source) = self.source else {
            return Err(NotOwed);
        };
        self.seat.hold(source, answer)?;

        Ok(())
    }

    /// The `send`th piece of mail handed in, counting from nought.
    fn sent_piece(&self, send: u32) -> Option<&Mailed> {
        let Sent::From { from, pieces } = self.sent else {
            return None;
        };
        let send = usize::try_from(send).ok()?;
        let is_sent = send < pieces;

        is_sent.then(|| &self.seat.asked.buffers.mailed[from + send])
    }

    /// What `by` keeps: the actor whose turn this is, or a child its guest's code stood up in it.
    fn keeping_of(&mut self, by: Seated) -> Option<&mut Resources> {
        if by == self.seat.me {
            return match &mut self.seat.keeps {
                Reach::Here(resources) => Some(&mut **resources),
                Reach::Claimed => None,
            };
        }

        self.seat.asked.stood.iter_mut().find(|child| child.me == by).map(|child| child.keeping.resources())
    }

    /// What stands above `by`: the actor whose turn this is, or a child its guest's code stood up in it.
    fn above_of(&self, by: Seated) -> Option<Above> {
        if by == self.seat.me {
            return Some(self.seat.above.clone());
        }

        self.seat.asked.stood.iter().find(|child| child.me == by).map(|child| child.above.clone())
    }

    /// Writes `bytes`, a piece of mail its guest wrote, into the turn's arena.
    fn write(&mut self, bytes: &[u8]) -> Payload {
        let written = self.seat.asked.arena.write(|mut out| {
            out.extend_from_slice(bytes);

            (out, Ok::<(), Infallible>(()))
        });
        let Ok(payload) = written;

        payload
    }

    /// Writes `bytes`, a piece of mail its guest wrote, into the turn's arena, kept with `held`, a pin on each blob
    /// they refer to, each at where its reference begins in them.
    #[cfg(feature = "std")]
    fn write_holding(&mut self, bytes: &[u8], held: &[crate::Pinning]) -> Payload {
        let written = self.seat.asked.arena.write_holding(|mut out, pins| {
            let base = u32::try_from(out.len()).unwrap_or(u32::MAX);
            out.extend_from_slice(bytes);
            pins.extend(held.iter().map(|(at, pin)| (base + at, pin.clone())));

            (out, Ok::<(), Infallible>(()))
        });
        let Ok(payload) = written;

        payload
    }

    /// Spawns, by `by`, the actor whose turn this is or a child it spawned, a child of the type `from` makes, under
    /// `key`, in `seat`, as a turn spawns one: the spawn is asked for, and the child is the turn's to stand up with
    /// [`Self::stand`] once its `begin` has run, or [`Self::take_in`] when its host ran that apart. Answers with the
    /// child.
    ///
    /// # Errors
    ///
    /// [`Unspawned::Unadmitted`] when the child's type does not stand beneath `by`'s, the turn's own actor or a
    /// child's `begin`'s, or `by`'s type does not list it among what it spawns, as a native spawn is checked where it
    /// is built (ADR-0059). [`Unspawned::Garbled`] when `by` is not who it says, the key is not of the type's keying,
    /// or the key is taken.
    pub fn spawn(
        &mut self,
        by: Seated,
        from: Code,
        key: Option<KeyName>,
        seat: SeatNumber,
    ) -> Result<Seated, Unspawned> {
        let declared = from.declared_ref();
        let (by_path, by_declared) = if by == self.seat.me {
            (self.seat.path.clone(), self.seat.declared.clone())
        } else {
            let child = self.spawned.iter().find(|child| child.me == by).ok_or(Unspawned::Garbled)?;
            (child.path.clone(), child.declared.clone())
        };

        let stands = declared.admits(by_declared.id());
        let listed = by_declared.spawns_target(&declared);
        let is_admitted = stands && listed;
        if !is_admitted {
            return Err(Unspawned::Unadmitted);
        }
        let (segment, bind_slot) = if declared.is_replaceable() {
            let Some(concrete_key) = key.as_ref() else {
                return Err(Unspawned::Garbled);
            };
            let is_singleton = declared.keyed() == Keyed::Singleton;
            let Some((logical_key, generation)) = split_generation_key_name(concrete_key, is_singleton) else {
                return Err(Unspawned::Garbled);
            };
            let logical_segment = match logical_key {
                None => PathSegment::new(declared.name().clone(), &()),
                Some(logical) => PathSegment::instanced(declared.name().clone(), logical),
            };
            let slot_id = self.seat.table.child(by.id, &logical_segment);
            let is_bound = match self.seat.asked.bound_slot(slot_id) {
                SlotState::Bound(_) => true,
                SlotState::Unbound => false,
                SlotState::Unchanged => self.seat.table.child_binding(slot_id).is_some(),
            };
            if is_bound {
                return Err(Unspawned::Garbled);
            }
            let concrete_segment = PathSegment::instanced(declared.name().clone(), concrete_key.clone());

            (concrete_segment, Some((logical_segment, slot_id, generation)))
        } else {
            let segment = match (&key, declared.keyed()) {
                (None, Keyed::Singleton) => PathSegment::new(declared.name().clone(), &()),
                (Some(key), Keyed::Instanced) => PathSegment::instanced(declared.name().clone(), key.clone()),
                _ => return Err(Unspawned::Garbled),
            };

            (segment, None)
        };
        let path = by_path.child(&segment).map_err(|_| Unspawned::Garbled)?;
        let id = self.seat.table.child(by.id, &segment);
        let is_live = self.seat.table.child_seat(id).is_some();
        let is_made = by == self.seat.me && self.seat.made.has_made(id);
        let is_stood = self.seat.asked.stood_seat(id).is_some();
        let is_spawned = self.spawned.iter().any(|child| child.me.id == id);
        let is_taken = is_live || is_made || is_stood || is_spawned;
        if is_taken {
            return Err(Unspawned::Garbled);
        }
        let what = match key {
            None => What::Spawn { from, seat },
            Some(key) => What::SpawnInstanced { from, key, seat },
        };
        self.seat.asked.buffers.effects.push(Effect::new(by, what));
        if let Some((slot, slot_id, generation)) = bind_slot {
            self.seat.asked.buffers.effects.push(Effect::new(by, What::Bind { slot: Box::new(slot), target: id }));
            self.seat.asked.record_bind(slot_id, id, generation + 1);
        }
        let me = Seated { id, seat };
        self.spawned.push(Spawned { me, path, declared, by, sent: 0 });

        Ok(me)
    }

    /// Stands up `me`, a child [`Self::spawn`] spawned whose `begin` succeeded, run by `runs`: the engine seats it
    /// with the turn's other children. Nothing when the turn spawned no such child.
    pub fn stand(&mut self, me: Seated, runs: Box<dyn Runs>) -> Option<()> {
        self.stand_keeping(me, runs, Keeping::default())
    }

    /// Stands up `me` as [`Self::stand`] does, keeping `keeping`, what its `begin` kept and took.
    fn stand_keeping(&mut self, me: Seated, runs: Box<dyn Runs>, mut keeping: Keeping) -> Option<()> {
        let child = self.spawned.iter().find(|child| child.me == me)?;
        let (path, declared, by) = (child.path.clone(), child.declared.clone(), child.by);
        let above_declared = if by == self.seat.me {
            self.seat.declared.clone()
        } else {
            self.spawned.iter().find(|above| above.me == by)?.declared.clone()
        };
        let above = Above::Actor(by, above_declared);
        self.seat.rely_depends_for(me, &declared, &mut keeping);
        self.seat.asked.stood_seats.insert(me.id.bits(), (me.seat, declared));
        self.seat.asked.stood.push(Stood { me, path, above, actor: runs, keeping });

        Some(())
    }

    /// Stands up `me`, a child [`Self::spawn`] spawned that is of other code than the turn's, run by `runs` and keeping
    /// `keeping`: its host began it apart while the turn's code waited on a call out, into `asked`, and what that
    /// `begin` asked for is taken into this turn's, ahead of the child (ADR-0015). Nothing when the turn spawned no such
    /// child.
    #[cfg(feature = "std")]
    pub fn take_in(&mut self, me: Seated, asked: Asked, runs: Box<dyn Runs>, keeping: Keeping) -> Option<()> {
        self.spawned.iter().find(|child| child.me == me)?;
        self.seat.asked.take_in(asked);

        self.stand_keeping(me, runs, keeping)
    }

    /// Keeps the lines a child's `begin` logged into `asked`, one its host ran apart that was refused or taken back:
    /// a refused child's lines are kept, as natively.
    pub fn take_lines(&mut self, asked: &Asked) {
        self.seat.asked.take_lines(asked);
    }

    /// Who spawned `me`, a child [`Self::spawn`] spawned in this turn, and what its type declares: nothing when the
    /// turn spawned no such child.
    #[must_use]
    pub fn spawned(&self, me: Seated) -> Option<(Seated, DeclaredRef)> {
        let child = self.spawned.iter().find(|child| child.me == me)?;

        Some((child.by, child.declared.clone()))
    }

    /// Watches the actor `of` names, by `by`: the actor whose turn this is, or a child it spawned, in its `begin`, as
    /// [`Turn::watch`](crate::Doing::watch) does. Whether `of` was live is read from the table and the children stood
    /// up in the step, as a native watch reads it, not taken from the guest.
    ///
    /// # Errors
    ///
    /// [`FalseWatch`] when the watcher's type does not handle endings, or the turn spawned no such child: what a
    /// guest's library would not have built (ADR-0013).
    pub fn watch(&mut self, by: Seated, of: Seated) -> Result<(), FalseWatch> {
        let declared = if by == self.seat.me {
            self.seat.declared.clone()
        } else {
            self.spawned.iter().find(|child| child.me == by).ok_or(FalseWatch)?.declared.clone()
        };
        if !declared.handles_endings() {
            return Err(FalseWatch);
        }
        let seen = self.seat.seen(of);
        let watch = What::Watch { of: ErasedActorRef::new(of), seen };
        self.seat.asked.buffers.effects.push(Effect::new(by, watch));

        Ok(())
    }

    /// Asks `asked` of the program's lifecycle, by `by`: the actor whose turn this is, or a child it spawned, in its
    /// `begin`, as [`Turn::subscribe`](crate::Doing::subscribe), [`Turn::unsubscribe`](crate::Doing::unsubscribe), and
    /// [`Turn::quit`](crate::Doing::quit) do (ADR-0020); or tells the engine what the actor whose turn this is holds
    /// unsent, as [`Turn::holds_unsent`](crate::Doing::holds_unsent) does (ADR-0053).
    ///
    /// # Errors
    ///
    /// [`FalseStage`] when what the asker's turn may do does not list a subscription to the stage, the turn spawned
    /// no such child, a stop is asked by a child's `begin` or the actor's own, or a child tells what it holds unsent:
    /// what a guest's library would not have built (ADR-0013).
    pub fn stage(&mut self, by: Seated, asked: Staging) -> Result<(), FalseStage> {
        let declared = if by == self.seat.me {
            self.seat.declared.clone()
        } else {
            self.spawned.iter().find(|child| child.me == by).ok_or(FalseStage)?.declared.clone()
        };
        let what = match asked {
            Staging::Subscribe(kind) => What::Subscribe(kind),
            Staging::Unsubscribe(kind) => What::Unsubscribe(kind),
            Staging::Quit => What::Quit,
            Staging::Unsent { bytes, most } => What::Unsent { bytes: u64::from(bytes), most: u64::from(most) },
            Staging::Terminate(child) => What::Terminate { child },
        };
        let is_allowed = match asked {
            Staging::Subscribe(kind) | Staging::Unsubscribe(kind) => declared.stages(kind),
            Staging::Quit | Staging::Terminate(_) => by == self.seat.me && self.may_close(),
            Staging::Unsent { .. } => by == self.seat.me,
        };
        if !is_allowed {
            return Err(FalseStage);
        }
        self.seat.asked.buffers.effects.push(Effect::new(by, what));

        Ok(())
    }

    /// What a call into the guest's code reads and adds to, made before the turn's records are handed in: the table,
    /// the seats its children are given, and the puts of its blobs.
    pub fn lent(&mut self) -> (&'a dyn Table, &mut Seats, &mut Puts) {
        let (seats, puts, _) = self.seat.asked.lent();

        (self.seat.table, seats, puts)
    }

    /// The most bytes of buffers each actor keeps, which a buffer a turn drops unput is kept under (ADR-0042).
    #[must_use]
    pub const fn most_kept_bytes(&self) -> usize {
        self.seat.asked.most_kept_bytes()
    }

    /// Gives back `seat`, one the turn's host took for a child that was never stood up.
    pub fn give_back(&mut self, seat: SeatNumber) {
        self.seat.asked.seats.give_back(seat);
    }

    /// Whether the turn may close its actor: a turn of an item may, and a `begin` may not.
    #[must_use]
    pub const fn may_close(&self) -> bool {
        matches!(self.source, Source::Item(_))
    }

    /// Closes this actor, as [`Turn::close`](crate::Doing::close) does.
    pub fn close(&mut self) {
        self.seat.ask(What::Close);
    }

    /// Relies, held by the actor `by`, on the actor `on` stands for for each of `relying`, the kinds and answers of the
    /// protocol of the id `protocol`, which a proof its host checked for this turn's guest read of the type `read`
    /// declares: adds to what the holder holds each it does not hold yet, asking for each, as a native proof does
    /// (ADR-0054). The holder is the turn's actor, or a child the turn stood up, whose `begin` ran in the turn's call; a
    /// child the turn spawned and dropped, as the turn failed, holds nothing.
    ///
    /// # Errors
    ///
    /// [`FalseRely`] when `by` is neither the turn's actor nor a child it spawned: nothing is relied on.
    pub fn rely(
        &mut self,
        (by, on): (ActorId, ActorId),
        (protocol, read): (ProtocolId, DeclaredRef),
        relying: impl IntoIterator<Item = Relying>,
    ) -> Result<(), FalseRely> {
        let me = self.seat.me;
        let is_spawned = self.spawned.iter().any(|child| child.me.id == by);
        let asked = &mut *self.seat.asked;
        // A child the turn spawned whose `begin` has not finished stands nowhere yet, and has not ended.
        let (table, stood, spawned) = (self.seat.table, &asked.stood_seats, &self.spawned);
        let ended = |id: ActorId| {
            let was_spawned = spawned.iter().any(|child| child.me.id == id);

            !was_spawned && super::has_ended(table, stood, id)
        };
        let effects = &mut asked.buffers.effects;
        if by == me.id {
            if let Reliant::Here(held) = &mut self.seat.held {
                held.rely((me, on), (protocol, read), relying, (&ended, effects));
            }
            return Ok(());
        }
        let stood = asked.stood.iter_mut().find(|stood| stood.me.id == by);
        match stood {
            Some(stood) => {
                stood.keeping.held_mut().rely((stood.me, on), (protocol, read), relying, (&ended, effects));
            }
            None if is_spawned => {}
            None => return Err(FalseRely),
        }

        Ok(())
    }

    /// Relies, held by the actor `by`, on the actor `on` stands for for the protocol `protocol`, whose kinds and their
    /// answers are `relying`, which this turn's guest proved itself: of an actor whose type it holds without its host, as
    /// a native turn proves one, as [`Self::rely`] does (ADR-0016, ADR-0054). Its host takes nothing of it on the
    /// guest's word: `on` must be the turn's actor, its parent, or a child the turn spawned, and its type must keep
    /// every reliance.
    ///
    /// # Errors
    ///
    /// [`FalseRely`] when `on` is none of those, its type does not keep a reliance of `relying`, or `by` is neither the
    /// turn's actor nor a child it spawned: nothing is relied on.
    pub fn rely_on_own(
        &mut self,
        (by, on): (ActorId, ActorId),
        protocol: ProtocolId,
        relying: impl Iterator<Item = Relying> + Clone,
    ) -> Result<(), FalseRely> {
        let declared = self.declared_here(on).ok_or(FalseRely)?;
        let kept = relying.clone().all(|relying| relying.kept_by(&declared));
        if !kept {
            return Err(FalseRely);
        }

        self.rely((by, on), (protocol, declared), relying)
    }

    /// Relies, held by the actor `by`, on the actor `on` stands for for the protocol `protocol`, whose kinds and their
    /// answers are `relying`, as [`Self::rely`] does, for a read made in this turn's call that its host took as kept
    /// before it knew `on`'s type: it had given `on` a seat in the call, so `on` is a child the turn spawned, or it
    /// never stood up, and the reference is to an actor that has ended, which relies on nothing (ADR-0008, ADR-0054).
    ///
    /// # Errors
    ///
    /// [`FalseRely`] when `on`'s type does not keep a reliance of `relying`, or `by` is neither the turn's actor nor a
    /// child it spawned: nothing is relied on.
    pub fn rely_on_deferred(
        &mut self,
        (by, on): (ActorId, ActorId),
        protocol: ProtocolId,
        relying: impl Iterator<Item = Relying> + Clone,
    ) -> Result<(), FalseRely> {
        let Some(declared) = self.declared_here(on) else {
            return Ok(());
        };
        let kept = relying.clone().all(|relying| relying.kept_by(&declared));
        if !kept {
            return Err(FalseRely);
        }

        self.rely((by, on), (protocol, declared), relying)
    }

    /// What the type of the actor `id` stands for declares, when this turn holds it without the table: its own actor,
    /// its parent, a child stood up in its batch, or a child it spawned.
    fn declared_here(&self, id: ActorId) -> Option<DeclaredRef> {
        let spawned = || self.spawned.iter().find(|child| child.me.id == id).map(|child| child.declared.clone());

        self.seat.declared_here(id).or_else(spawned)
    }

    /// What the type of the actor `id` stands for declares, for a send to it: as [`Self::declared_here`] holds it, or
    /// as the table does. Nothing when it has ended.
    fn receiver(&self, id: ActorId) -> Option<DeclaredRef> {
        self.declared_here(id).or_else(|| self.seat.table.declared(id))
    }

    /// Asks the engine to answer the item this turn handles `Unreadable` when it is a request, and otherwise to drop
    /// it, as the actor's log records with `reason`: the guest's library found its mail did not read, and ran no
    /// handler, as a native turn's mail that does not read is (ADR-0017). Nothing when the turn handles no item, as a
    /// `begin` and a closing turn do not.
    pub fn unread(&mut self, reason: Unreadable) -> Option<()> {
        let handles_item = matches!(self.source, Source::Item(_));
        if !handles_item {
            return None;
        }
        self.seat.ask(What::Unread(reason));

        Some(())
    }

    /// Logs `text` at `level`, as `by`: the actor whose turn this is, or a child it spawned, in its `begin`. Nothing
    /// when the turn spawned no such child.
    pub fn log(&mut self, by: Seated, level: Level, text: &str) -> Option<()> {
        let is_child = by != self.seat.me;
        if is_child {
            self.spawned.iter().find(|child| child.me == by)?;
        }
        if let Ok(text) = self.seat.asked.arena.write_text(text) {
            self.seat.asked.buffers.lines.push(Line { by, level, text });
        }

        Some(())
    }

    /// Ends each of `with` but this actor, the actors whose code ran in the instance a call of this turn broke, as a
    /// failed turn of its own would end it, for why it `broke`: what the call left in the memory they live in cannot be
    /// trusted (ADR-0015). The engine keeps what this asks for when the turn fails, as it keeps the turn's lines.
    pub fn broken(&mut self, broke: Broke, with: impl IntoIterator<Item = Seated>) {
        let fault = broke.fault();
        for other in with {
            let is_other = other != self.seat.me;
            if is_other {
                self.seat.asked.buffers.effects.push(Effect::new(other, What::Failed(fault.clone())));
            }
        }
    }
}
