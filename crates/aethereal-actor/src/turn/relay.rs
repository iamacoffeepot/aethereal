//! What carries a blocking actor's turn out of the step its item was handed in, runs it apart from the steps, and
//! folds what it asked for into the step it lands in (ADR-0072).
//!
//! ```text
//! step N:   item ──> Turning::relay ──> Relayed (bytes copied, pins kept, request held, resources carried)
//! apart:    Relayed::turn(actor, Apart) ──> Landing (what the turn asked for, in its own arena)
//! step N+k: Turning::land(Landing) ──> the turn's mail, asks, answers, gifts, and lines, folded as one turn's
//! ```
//!
//! A blocking actor's seat holds a stand-in that runs these, so its mail reaches it as every actor's does: through its
//! stream, ordered by its senders, with every request it is asked filed beside it as a debt until it is answered, and
//! every resource given with it arriving where the actor keeps its own, for the turn of that mail to take (ADR-0010).

use super::{Chain, Logger, Turning};
use crate::{
    Above, Arena, Asked, Asking, Batch, BlobId, Cancelled, Cancels, Due, Ended, Fault, Gift, Holds, Instances, Item,
    Keeping, Keeps, Kept, Mail, MailId, Mailed, Owed, Owes, Peeked, PinSource, Pinning, Preparing, Puts, Reads, Runs,
    Seated, Seats, SenderType, SentAs, Stored, Table, Tie, Tied, Unanswered, What, holders, pins,
};
use aethereal_data::{ActorPath, Digest, KindId, Plain};
use alloc::collections::BTreeMap;
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::mem;
use std::panic::{self, AssertUnwindSafe};

/// The kind every request a blocking actor is asked is held to be answered with, by the stand-in in its seat: the
/// actor's code answers it with a kind of its own, which its handler's type checked where it was written (ADR-0072).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.actor.relaying")]
pub struct Relaying;

/// The reason of a blocking turn whose code panicked: its actor ends, and its state, which the panic may have left torn,
/// is dropped unread (ADR-0072).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.actor.turn_panicked")]
pub struct TurnPanicked;

/// An item a blocking actor's stand-in took out of the step it arrived in: its bytes copied out of the step's arena,
/// with a pin of its own on each blob they refer to, so they are read wherever and whenever the turn runs, and nothing
/// of the step is borrowed (ADR-0014, ADR-0072).
pub struct Relayed {
    carried: Carried,
    source: Seated,
    chain: Chain,
    tie: Tie,
    due: Due,
    /// The id of the mail the item is, when it is mail from a stream: what the resources given with it arrive under.
    mail: Option<MailId>,
    /// Each resource given with the item, by the actor that gave it, taken out of the seat it arrived at: it arrives
    /// where the actor keeps its own as its turn begins, for that turn to take (ADR-0010).
    arrived: Vec<(Seated, Kept)>,
}

/// What an item carries.
enum Carried {
    /// Mail: its bytes, and what it answers, when it does.
    Mail { mail: Copied, answering: Answering },
    /// The ending of an actor this one watches.
    Ended(Ended),
}

/// A piece of mail's bytes, copied out of the step, with what its handler reads of it.
struct Copied {
    kind: KindId,
    bytes: Vec<u8>,
    /// A pin on each blob the bytes refer to, each at where its reference begins in them, in that order.
    pins: Vec<Pinning>,
    sent_as: SentAs,
    /// The most bytes a read of it may allocate.
    limit: usize,
}

/// What a piece of mail answers, as the engine handed it.
enum Answering {
    /// Nothing: it goes as it came.
    Not,
    /// A request the actor asked, with what it kept of it.
    Answer(Asking),
    /// A request the actor asked that went unanswered, with what it kept of it.
    Unanswered(Asking),
}

/// Where a blocking turn runs, apart from the steps: who the actor is and where it stands, the snapshot of the table
/// it reads, what it keeps, the instances its code runs in, how many pieces of mail it had sent, what its parent or its
/// deadline asks it to stop through, and the arena and puts its mail and blobs are written to (ADR-0072).
pub struct Apart<'a> {
    pub me: Seated,
    pub path: &'a ActorPath,
    pub above: &'a Above,
    /// A snapshot of the table as the step its item was handed in began: nothing of the live engine.
    pub table: &'a dyn Table,
    pub keeping: &'a mut Keeping,
    /// The actor's own instances, kept with it from turn to turn: a guest's code runs in an instance of them that no
    /// other actor shares, and that goes with the actor when it ends (ADR-0015).
    pub instances: &'a mut Instances,
    pub sent: u64,
    pub cancel: &'a dyn Cancels,
    /// Which engine of the process the actor's blobs are pinned in.
    pub engine: u32,
    pub arena: Arena,
    /// The actor's own puts, kept from turn to turn, so each blob it puts has an id no other has had.
    pub puts: Puts,
    pub most_kept_bytes: usize,
}

/// What one blocking turn asked for, in its own arena, and how it ended: what its stand-in folds into the step it lands
/// in (ADR-0072).
pub struct Landing {
    asked: Asked,
    ended: Exit,
    /// How many pieces of mail the actor had sent before the turn, which its counts went on from.
    sent_before: u64,
    /// Whom the item came from, and what it was to a request.
    source: Seated,
    tie: Tie,
    /// The changes to blobs' pins, and to how many values hold each debt, the turn made where it ran, for the step it
    /// lands in to note as its own (ADR-0014, ADR-0017).
    pins: Vec<pins::Change>,
    /// Net pin deltas retained inside the blocking actor's own state across the turn, excluding pins that arrived on
    /// the relayed item or left in outgoing mail, asks, or effects (ADR-0014, ADR-0072).
    state_pins: Vec<pins::Change>,
    holders: Vec<holders::Change>,
}

/// What folding a blocking turn into the turn it lands in came to: how that turn ends, the actor's own puts, emptied
/// into it, to keep for its next blocking turn, how many pieces of mail the actor has sent once it is folded, whether
/// the blocking turn closed its actor, the net blob-pin changes retained in its state, and shared handles to any blobs
/// the turn itself put and kept in its state before the step folds them into the store (ADR-0014, ADR-0072).
pub struct Landed {
    pub outcome: Result<(), Fault>,
    pub puts: Puts,
    pub sent: u64,
    pub closes: bool,
    pub state_pins: Vec<pins::Change>,
    pub held_puts: Vec<(BlobId, Arc<Stored>, Option<Digest>)>,
}

/// How a blocking turn ended.
enum Exit {
    /// It returned.
    Returned(Result<(), Fault>),
    /// Its code panicked.
    Panicked,
}

impl<'a> Turning<'a> {
    /// A logger of the actor whose turn it is: for the stand-in in a blocking actor's seat, which logs what it does with
    /// an item it does not relay (ADR-0072).
    pub const fn logger(&mut self) -> Logger<'_> {
        Logger { me: self.me, asked: self.asked }
    }

    /// The table the turn reads: what a blocking turn's snapshot is taken from (ADR-0072).
    #[must_use]
    pub const fn table(&self) -> &'a dyn Table {
        self.table
    }

    /// What stands above the actor whose turn it is.
    #[must_use]
    pub fn above(&self) -> Above {
        self.above.clone()
    }

    /// How many pieces of mail the actor had sent before this turn.
    #[must_use]
    pub const fn sent(&self) -> u64 {
        self.sent
    }

    /// The instances of the actor's part, lent for the turn (ADR-0015).
    pub const fn instances(&mut self) -> &mut Instances {
        self.instances
    }

    /// Moves the buffers handed back at this seat, of blobs the blocking actor whose seat this is put and that have been
    /// freed since, into `keeping`, where the actor keeps its own, for its next turn to take (ADR-0042, ADR-0072).
    pub fn hand_buffers(&mut self, keeping: &mut Keeping) {
        let (Keeps::Here(_, spares, _) | Keeps::Claimed(spares)) = &mut self.keeps;
        keeping.keep_buffers(mem::take(*spares), self.asked.most_kept_bytes);
    }

    /// Takes `item`, this turn's, out of the step for the blocking actor whose seat this is: its bytes copied with pins
    /// of their own, and, when it is a request, the request held, to be answered when the actor's turn of it lands or
    /// by the engine once the actor ends (ADR-0017, ADR-0072).
    #[must_use]
    pub fn relay(self, item: Item<'_>) -> Relayed {
        let Self { me, asked, keeps, source, chain, tie, due, mail, .. } = self;
        // What came with the mail arrived at the seat, where the stand-in keeps nothing of its own: it goes with the
        // item, to where the actor keeps its resources (ADR-0010).
        let arrived = match (mail, keeps) {
            (Some(mail), Keeps::Here(resources, ..)) => resources.take_arriving_for(mail),
            (None, _) | (_, Keeps::Claimed(_)) => Vec::new(),
        };
        if let Tied::Asks(request) = tie.read() {
            let owed = Owed { holder: me, asker: source, request };
            asked.owes.push(Owes::Holds { owed, answer: KindId::of::<Relaying>() });
        }
        let carried = match item {
            Item::Mail(mail) => Carried::Mail { mail: Copied::of(&mail), answering: Answering::Not },
            Item::Answer { mail, asking } => {
                Carried::Mail { mail: Copied::of(&mail), answering: Answering::Answer(asking.clone()) }
            }
            Item::Unanswered { mail, asking } => {
                Carried::Mail { mail: Copied::of(&mail), answering: Answering::Unanswered(asking.clone()) }
            }
            Item::Ended(ended) => Carried::Ended(ended),
        };

        Relayed { carried, source, chain, tie, due, mail, arrived }
    }

    /// Folds `landing`, what a blocking turn of the actor whose seat this is asked for, into this turn, the one it lands
    /// in: its lines, its mail and asks, counted on from what the actor has sent since the turn left, and what became of
    /// the request it handled, so the step folds them as this turn's (ADR-0072). A turn that failed or panicked keeps
    /// only its lines, and this turn fails with its fault, which ends the actor.
    ///
    /// Its outcome is the blocking turn's fault, or [`TurnPanicked`], when it failed.
    /// Discards `landing` without committing any of its mail, puts, asks, gifts, or effects, recording its blob-pin
    /// and debt-holder deltas into this step and returning its emptied [`Puts`] writer for reuse (ADR-0072).
    #[must_use]
    pub fn discard(self, landing: Landing) -> Puts {
        let Landing { asked, pins, holders, .. } = landing;
        note_changes(pins, holders);
        let (_, _, _, _, mut puts) = asked.into_parts();
        // Its blobs were put for a turn that is discarded, so the store never takes them in.
        puts.take().for_each(drop);

        puts
    }

    #[must_use]
    pub fn land(self, landing: Landing) -> Landed {
        let Landing { ended, .. } = &landing;
        let fault = match ended {
            Exit::Returned(Ok(())) => None,
            Exit::Returned(Err(fault)) => Some(fault.clone()),
            Exit::Panicked => Some(Fault::bare::<TurnPanicked>()),
        };
        match fault {
            Some(fault) => self.land_ended(landing, fault),
            None => self.land_returned(landing),
        }
    }

    /// Folds `landing` as a turn that ended its actor with `fault`, whatever it returned: its lines, and the changes it
    /// made to pins and holders, which happened however it ended. Its outcome is the fault, for this turn to fail with.
    #[must_use]
    pub fn land_ended(self, landing: Landing, fault: Fault) -> Landed {
        let Self { me, asked, sent, .. } = self;
        let Landing { asked: mut apart, pins, holders, .. } = landing;
        note_changes(pins, holders);
        asked.take_lines_by(&apart, me);
        // What the turn gave goes with no mail, as none of it is sent: each is dropped as its log records, as a sync
        // turn's are when it fails (ADR-0010).
        for mut gift in apart.buffers.gifts.drain(..) {
            gift.on = crate::Carried::Nowhere;
            asked.buffers.gifts.push(gift);
        }
        let puts = hand_back_puts(asked, apart);

        Landed { outcome: Err(fault), puts, sent, closes: false, state_pins: Vec::new(), held_puts: Vec::new() }
    }

    /// Folds `landing`, a turn that returned `Ok`, into this one.
    fn land_returned(self, landing: Landing) -> Landed {
        let Self { me, asked, sent, .. } = self;
        let Landing { asked: mut apart, sent_before, source, tie, pins, state_pins, holders, .. } = landing;
        note_changes(pins, holders);
        // Each count the turn took goes on from what the actor has sent since it left: what the engine sent as it, to
        // bring the turn in, among it.
        let offset = sent - sent_before;
        let request = match tie.read() {
            Tied::Asks(request) => Some(Request::of(&apart, me, source, request)),
            Tied::Tell | Tied::Answers(_) | Tied::Unanswered(_) => None,
        };
        asked.take_lines_by(&apart, me);
        let mailed: Vec<Mailed> = apart.buffers.mailed.drain(..).collect();
        for mut mailed in mailed {
            mailed.count += offset;
            if let Tied::Asks(count) = mailed.tie.read() {
                mailed.tie = Tie::asks(count + offset);
            }
            asked.copy_mail(&apart.arena, &mailed);
        }
        for (by, mut awaited) in apart.asks.drain(..) {
            awaited.asking_mut().count += offset;
            asked.asks.push((by, awaited));
        }
        // Each resource goes with the mail it was carried with, counted on as that mail is; one carried with none is
        // dropped as the fold reads it, as its giver's log records (ADR-0010).
        for mut gift in apart.buffers.gifts.drain(..) {
            if let crate::Carried::To { mail: MailId { count, .. }, .. } = &mut gift.on {
                *count += offset;
            }
            asked.buffers.gifts.push(gift);
        }
        // Each request the actor holds is held by its stand-in already, under the one kind every answer to it settles.
        for owes in apart.owes.drain(..) {
            if let Owes::Answers { owed, .. } = owes {
                asked.owes.push(Owes::Answers { owed, answer: KindId::of::<Relaying>() });
            }
        }
        let closes = apart.buffers.effects.iter().any(|effect| effect.by() == me.id && *effect.what() == What::Close);
        asked.buffers.effects.append(&mut apart.buffers.effects);
        if let Some(request) = request {
            request.settle(asked, me, source);
        }
        let mut held_puts = Vec::new();
        for &(id, by) in &state_pins {
            if by > 0
                && let Some((stored, hash)) = apart.puts.shared(id)
            {
                held_puts.push((id, stored, hash));
            }
        }
        let puts = hand_back_puts(asked, apart);
        let sent = asked.last_sent(me).unwrap_or(sent);

        Landed { outcome: Ok(()), puts, sent, closes, state_pins, held_puts }
    }
}

/// What a blocking turn did with the request it handled.
enum Request {
    /// It answered it, now: the debt its stand-in holds is settled with the answer.
    Answered(u64),
    /// It held it, to answer in a later turn: its stand-in's debt stands.
    Held,
    /// It neither answered nor held it: its asker is told so, as `why` says, and the debt settled.
    Unanswered(u64, Unanswered),
}

impl Request {
    /// What the turn of `me`, which asked for what `apart` holds, did with the request `request` of `source`.
    fn of(apart: &Asked, me: Seated, source: Seated, request: u64) -> Self {
        let owed = Owed { holder: me, asker: source, request };
        // A handler returning `Later` that calls `turn.hold()` and `turn.answer(held, ..)` in the same turn already
        // emits `Owes::Answers` in `apart.owes`; avoid settling the stand-in's debt a second time.
        let answered_held =
            apart.owes.iter().any(|owes| matches!(owes, Owes::Answers { owed: ans, .. } if *ans == owed));
        let replied =
            apart.buffers.mailed.iter().any(|mailed| mailed.by.id == me.id && mailed.answers(source, request));
        let held = apart.owes.iter().any(|owes| matches!(owes, Owes::Holds { owed: held, .. } if *held == owed));
        if answered_held || held {
            Self::Held
        } else if replied {
            Self::Answered(request)
        } else if apart.was_unread(me) {
            Self::Unanswered(request, Unanswered::Unreadable)
        } else {
            Self::Unanswered(request, Unanswered::Unreplied)
        }
    }

    /// Settles the stand-in's debt for the request in `asked`, the turn it lands in, as what the actor `me` did with it
    /// says, its asker `source`.
    fn settle(self, asked: &mut Asked, me: Seated, source: Seated) {
        let answer = KindId::of::<Relaying>();
        match self {
            Self::Answered(request) => {
                let owed = Owed { holder: me, asker: source, request };
                asked.owes.push(Owes::Answers { owed, answer });
            }
            Self::Held => {}
            Self::Unanswered(request, why) => {
                let count = asked.last_sent(me).unwrap_or(0) + 1;
                let mailed = asked.unanswered(me, source, count, request, why);
                asked.buffers.mailed.push(mailed);
                let owed = Owed { holder: me, asker: source, request };
                asked.owes.push(Owes::Answers { owed, answer });
            }
        }
    }
}

/// Notes `pins` and `holders`, the changes a blocking turn made where it ran, in the buffers of the thread its turn
/// lands on, as if made there (ADR-0014, ADR-0017).
fn note_changes(pins: Vec<pins::Change>, holders: Vec<holders::Change>) {
    for (id, by) in pins {
        pins::change(id, by);
    }
    for (owed, by) in holders {
        holders::change(owed, by);
    }
}

/// Hands the blobs `apart`, a blocking turn's asks, put to `asked`, the turn it lands in, for the store to take in at
/// the step's fold under the ids they were put with, and answers with the actor's own puts, emptied.
fn hand_back_puts(asked: &mut Asked, apart: Asked) -> Puts {
    let (_, _, _, _, mut puts) = apart.into_parts();
    puts.hand_over(&mut asked.puts);

    puts
}

impl Copied {
    /// `mail`'s bytes, copied, with a pin of their own on each blob they refer to.
    fn of(mail: &Mail<'_>) -> Self {
        let mut pins = Vec::new();
        mail.pinned().each(|at, pin| pins.push((at, pin.clone())));

        Self {
            kind: mail.kind(),
            bytes: mail.bytes().to_vec(),
            pins,
            sent_as: mail.sender_type().stamped().cloned().unwrap_or(SentAs::Engine),
            limit: mail.limit(),
        }
    }
}

impl Relayed {
    /// The actor the item came from.
    #[must_use]
    pub const fn source(&self) -> Seated {
        self.source
    }

    /// Whether the item is a request, which the stand-in holds until the turn of it lands.
    #[must_use]
    pub const fn is_request(&self) -> bool {
        matches!(self.tie.read(), Tied::Asks(_))
    }

    /// The pins the item holds on blobs, each blob's bytes for the turn to read, as `shared` finds them: both the
    /// mail's own pins and, for an answer or unanswered reply, the pins held by the request's context and lent blobs
    /// (ADR-0014, ADR-0072).
    pub fn each_pin(&self, mut visit: impl FnMut(&crate::Bytes)) {
        if let Carried::Mail { mail, answering } = &self.carried {
            for (_, pin) in &mail.pins {
                visit(pin);
            }
            if let Answering::Answer(asking) | Answering::Unanswered(asking) = answering {
                for pin in asking.context.pins() {
                    visit(pin);
                }
                for pin in &asking.lent {
                    visit(pin);
                }
            }
        }
    }

    /// The turn of the item by `actor`, run apart from the steps as `apart` says, whatever thread it is on: the turn's
    /// code panicking is caught, and its actor's state is then dropped by whoever reads the landing, as it may be torn
    /// (ADR-0072). The item's copy is let go of here, so what that changes of its pins comes back with the rest.
    #[must_use]
    pub fn turn(mut self, actor: &mut dyn Runs, apart: Apart<'_>) -> Landing {
        let Apart { me, path, above, table, keeping, instances, sent, cancel, engine, arena, puts, most_kept_bytes } =
            apart;
        let Self { source, tie, .. } = self;
        let arrived = mem::take(&mut self.arrived);
        let mut state_deltas: BTreeMap<BlobId, i64> = BTreeMap::new();
        self.each_pin(|pin| {
            let delta = state_deltas.entry(pin.id()).or_default();
            *delta += 1;
        });
        let mut asked = Asked::writing(arena, Seats::default(), puts, most_kept_bytes);
        let ((ended, pins), holders) = holders::apart(|| {
            pins::apart(engine, || {
                let lent = (keeping, instances, cancel);
                let ran = self.run(actor, (me, path, above, table, sent), lent, arrived, &mut asked);
                drop(self);

                ran
            })
        });
        debug_assert!(asked.stood.is_empty(), "a blocking turn spawns no children");
        debug_assert!(asked.buffers.jobs.is_empty(), "a blocking turn runs no jobs");
        for &(id, by) in &pins {
            let delta = state_deltas.entry(id).or_default();
            *delta += by;
        }
        asked.each_pin(|pin| {
            let delta = state_deltas.entry(pin.id()).or_default();
            *delta -= 1;
        });
        let state_pins: Vec<pins::Change> = state_deltas.into_iter().filter(|&(_, by)| by != 0).collect();

        Landing { asked, ended, sent_before: sent, source, tie, pins, state_pins, holders }
    }

    /// Runs the turn of the item by `actor`, adding what it asks for to `asked`: shown it first as a batch of one when
    /// it computes its turns ahead, as a guest's host does, lent the actor's own instances and what stops the turn.
    /// What `arrived` with the item arrives where the actor keeps its resources as the turn begins, and what the turn
    /// did not take is handed back however it ended, to be dropped as the actor's log records (ADR-0010).
    fn run(
        &self,
        actor: &mut dyn Runs,
        (me, path, above, table, sent): (Seated, &ActorPath, &Above, &dyn Table, u64),
        (keeping, instances, cancel): (&mut Keeping, &mut Instances, &dyn Cancels),
        arrived: Vec<(Seated, Kept)>,
        asked: &mut Asked,
    ) -> Exit {
        if cancel.is_cancelled() {
            drop(arrived);
            return Exit::Returned(Err(Cancelled.into()));
        }
        let Self { carried, source, chain, tie, due, mail, .. } = self;
        if let Some(mail) = *mail {
            for (by, kept) in arrived {
                keeping.arrive(by, mail, kept);
            }
        }
        let ran = panic::catch_unwind(AssertUnwindSafe(|| {
            let pins;
            let item = match carried {
                Carried::Ended(ended) => Item::Ended(ended.clone()),
                Carried::Mail { mail, answering } => {
                    pins = PinSource::lying(&mail.bytes, &mail.pins);
                    let sent = Mail::new(
                        mail.kind,
                        &mail.bytes,
                        &pins,
                        *source,
                        SenderType::Stamped(&mail.sent_as),
                        *chain,
                        mail.limit,
                    );
                    match answering {
                        Answering::Not => Item::Mail(sent),
                        Answering::Answer(asking) => Item::Answer { mail: sent, asking },
                        Answering::Unanswered(asking) => Item::Unanswered { mail: sent, asking },
                    }
                }
            };
            if actor.prepares() {
                let batch = One { item: item.clone(), source: *source, chain: *chain, tie: *tie, due: *due };
                let most_kept_bytes = asked.most_kept_bytes();
                let (seats, puts, _, gifts) = asked.lent_gifts();
                let holds = Holds { keeping: &mut *keeping, gifts };
                let reads = Reads { table, made: &(), seats, puts, holds, most_kept_bytes };
                actor.prepare(Preparing::new(&batch, &mut *instances, reads, sent).cancelled_by(cancel));
            }
            let turning = Turning::new(
                me,
                path,
                above,
                table,
                &(),
                asked,
                instances,
                keeping.keeps(),
                sent,
                *source,
                *chain,
                *tie,
                *due,
            )
            .cancelled_by(cancel);

            actor.turn(item, turning)
        }));
        // What the turn did not take goes back to the fold, as given by the actor with no mail, so the fold drops it
        // as it drops what a sync turn did not take, the actor's log recording each (ADR-0010).
        if let Some(mail) = *mail {
            let untaken = keeping.resources().take_arriving_for(mail);
            asked.buffers.gifts.extend(untaken.into_iter().map(|(_, kept)| Gift::loose(me, kept)));
        }

        ran.map_or(Exit::Panicked, Exit::Returned)
    }
}

/// The one item of a blocking turn, as an actor that computes its turns ahead is shown it: a batch of one (ADR-0015,
/// ADR-0072).
struct One<'a> {
    item: Item<'a>,
    source: Seated,
    chain: Chain,
    tie: Tie,
    due: Due,
}

impl Batch for One<'_> {
    fn each(&self, visit: &mut dyn FnMut(Peeked<'_>)) {
        let Self { item, source, chain, tie, due } = self;
        visit(Peeked { item: item.clone(), source: *source, chain: *chain, tie: *tie, due: *due });
    }
}

impl Landing {
    /// Whether the turn's code panicked: its actor's state may be torn, and is dropped unread (ADR-0072).
    #[must_use]
    pub const fn panicked(&self) -> bool {
        matches!(self.ended, Exit::Panicked)
    }

    /// The changes to blobs' pins the turn made where it ran, for an engine whose actor has gone by the time the turn
    /// is brought in to note as a job's are, and the puts it wrote through, emptied, for another turn to take: the rest
    /// of what it asked for is dropped (ADR-0014, ADR-0072).
    #[must_use]
    pub fn into_leftovers(self) -> (Vec<pins::Change>, Puts) {
        let Self { asked, pins, .. } = self;
        let (_, _, _, _, mut puts) = asked.into_parts();
        // Its blobs were put for a turn that is dropped, so the store never takes them in.
        puts.take().for_each(drop);

        (pins, puts)
    }
}

impl Asked {
    /// Visits every blob pin held by what this turn asked for: outgoing mail, ask contexts and lent blobs, and
    /// published heads (ADR-0014, ADR-0072).
    fn each_pin(&self, mut visit: impl FnMut(&crate::Bytes)) {
        self.arena.each_pin(&mut visit);
        for (_, awaited) in &self.asks {
            let asking = awaited.asking();
            for pin in asking.context.pins() {
                visit(pin);
            }
            for pin in &asking.lent {
                visit(pin);
            }
        }
        for effect in &self.buffers.effects {
            if let What::Publish { heads, .. } = effect.what() {
                for (_, blob) in heads {
                    visit(blob);
                }
            }
        }
    }

    /// Copies the lines `by` logged in `other` into this arena, after this turn's own.
    fn take_lines_by(&mut self, other: &Self, by: Seated) {
        for line in other.buffers.lines.iter().filter(|line| line.by.id == by.id) {
            if let Ok(text) = self.arena.write_text(other.text(line)) {
                self.buffers.lines.push(crate::Line { text, ..*line });
            }
        }
    }
}
