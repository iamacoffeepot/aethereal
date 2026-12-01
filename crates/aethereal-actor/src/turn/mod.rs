//! A turn: what an actor asks of the engine while it handles one item (ADR-0009).

mod hosted;
#[cfg(feature = "std")]
mod origin;
mod read;
mod refused;
mod spawn;
#[cfg(test)]
mod tests;
mod to;

pub use hosted::{
    Broke, FalseRely, FalseSend, FalseStage, FalseWatch, Forged, Garbled, Hosted, Request, Trapped, Unspawned,
};
#[cfg(feature = "std")]
pub use origin::Origin;
pub use read::StoodUp;
pub use refused::{Dependent, Refused};
pub use spawn::Spawn;
pub use to::{Leaves, Lives, Toward, Vantage};

use crate::Submitted;
use crate::decoded::Decoded;
#[cfg(feature = "std")]
use crate::group::Group;
use crate::guard::{Anyone, Guard, Sender, SenderType};
#[cfg(feature = "std")]
#[cfg(feature = "std")]
use crate::job::{WrittenJob, lending_given};
use crate::resource;
use crate::resource::Reach;
use crate::{
    Actor, ActorRef, Actors, ActorsWriter, Arena, Asking, Awaited, ChildOf, Children, Claim, Claimed, Code, Declared,
    DependsOn, Due, Effect, Ended, EngineStats, ErasedActorRef, Fault, Gift, Given, Giver, Handle, Held, Instances,
    Keeping, Keeps, Later, Level, Line, Listed, Listing, Logged, MailId, Mailed, Moves, NotOwed, On, Owed, Owes,
    ParentOf, Parented, Path, PathTo, Payload, ProtocolRef, Proving, Puts, Reachable, Receives, Recent, Reliant,
    Resource, Runs, SeatNumber, Seated, Seats, Seen, SentAs, Stage, Table, Tie, Tied, Time, Unanswered, Unreadable,
    Untaken, Watchable, What, Within, Written,
};
use crate::{Answer, Job, JobId, Unrun};
#[cfg(feature = "std")]
use crate::{Birth, BlobHash, Bytes, Config, Guests, Maker, NoDefers, Publisher, Unfit, config_bytes};
#[cfg(feature = "std")]
use crate::{Buffer, JobCode, JobType, Kept, Pool};
#[cfg(feature = "std")]
use aethereal_data::ActorKey;
use aethereal_data::{
    ActorId, ActorPath, Decode, Encode, EncodeError, Kind, KindId, KindName, PathSegment, PathTooDeep, Writer,
};
use alloc::boxed::Box;
use alloc::collections::BTreeMap;
use alloc::vec::Vec;
#[cfg(feature = "std")]
use core::convert::Infallible;
use core::fmt;
use core::marker::PhantomData;
use core::mem;
use core::ops::{Deref, DerefMut};
use core::str;

/// What one turn has asked for, in the lists it fills as it runs: the mail it sent, the lines it logged, its effects,
/// and the resources it gave, in the order it asked for each; and the children it stood up (ADR-0009, ADR-0010).
///
/// The engine makes one for a turn and takes it back when the turn returns.
/// Nothing in it has happened yet: the engine alone applies what is asked.
pub struct Asked {
    buffers: Buffers,
    stood: Vec<Stood>,
    /// The seats of the children in `stood`, and what their types declare, under the bits of their ids, to find
    /// whether one stands at a key, where it sits, and what it is in a lookup.
    stood_seats: BTreeMap<u64, (SeatNumber, &'static Declared)>,
    /// Where the bytes of the mail the turn sends, and the text of the lines it logs, are written.
    arena: Arena,
    /// The seats the children the turn spawns are given.
    seats: Seats,
    /// The blobs its worker has put in the step, and the room it has left to put more (ADR-0014).
    puts: Puts,
    /// The tickets of the resources the mail being written holds, noted as it is written: empty between sends.
    carrying: Vec<u64>,
    /// The protocol references the last value read in a turn held, noted as it was read, for its reader to prove once
    /// it was read: cleared as each such read begins, and kept for its room (ADR-0054).
    noted: Vec<Decoded>,
    /// What a guest's code claimed of its resources, in the order it claimed it, for its host to hold it to: always
    /// empty in native code, whose resources move as it asks (ADR-0015).
    claims: Vec<Claim>,
    /// The requests the turn running asked and the jobs it ran, each by the actor that asked it, the turn's own or a
    /// child's `begin`, with the context each keeps, for the engine to file beside its asker once the turn has run
    /// (ADR-0017, ADR-0018): empty between turns.
    asks: Vec<(Seated, Awaited)>,
    /// What the turn running did to the debts its actor holds, in the order it did it, for the engine to file once the
    /// turn has run (ADR-0017): empty between turns.
    owes: Vec<Owes>,
    /// How many publishes the turns that fill it have asked: kept over a worker's whole share of a step, so each is
    /// numbered on from the last the heads view had folded as the step began (ADR-0054).
    published: u64,
    /// The most bytes of buffers each actor keeps, the engine's setting: what a buffer a turn gives back is kept under,
    /// as a freed blob's is (ADR-0042).
    most_kept_bytes: usize,
}

/// The buffers of what turns ask for: kept by a worker over its share of a step, and filled by each turn in turn.
#[derive(Default)]
pub struct Buffers {
    /// The mail sent, in the order sent.
    pub mailed: Vec<Mailed>,
    /// The lines logged, in the order logged.
    pub lines: Vec<Line>,
    /// Everything else asked for: the effects on the lives of actors, in the order asked for.
    pub effects: Vec<Effect>,
    /// The resources given, each with where it is carried, in the order given (ADR-0010).
    pub gifts: Vec<Gift>,
    /// The jobs run, in the order run, for the engine to take out to its host (ADR-0018).
    pub jobs: Vec<Submitted>,
    /// The jobs cancelled, in the order cancelled, for the engine to ask its host to stop (ADR-0018).
    pub cancelled: Vec<JobId>,
}

/// How long each of the buffers was at some moment: where what was asked after it begins.
#[derive(Clone, Copy)]
struct Marks {
    mailed: usize,
    effects: usize,
    jobs: usize,
}

impl Buffers {
    /// The count of the last piece of mail `by` sent, or job it ran, which takes a count among what it sends
    /// (ADR-0018), when it sent or ran any.
    #[must_use]
    pub fn last_sent(&self, by: Seated) -> Option<u64> {
        let sent = self.mailed.iter().filter(|mailed| mailed.by.id == by.id);
        let mailed = sent.map(|mailed| mailed.count + u64::from(mailed.bytes.pieces()) - 1).max();
        let ran = self.jobs.iter().filter(|job| job.by.id == by.id).map(|job| job.count).max();

        mailed.max(ran)
    }

    /// How long the buffers a failed `begin` takes back from are.
    fn marks(&self) -> Marks {
        Marks { mailed: self.mailed.len(), effects: self.effects.len(), jobs: self.jobs.len() }
    }

    /// Whether every buffer is empty.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        let no_mail = self.mailed.is_empty();
        let no_lines = self.lines.is_empty();
        let no_effects = self.effects.is_empty();
        let no_gifts = self.gifts.is_empty();
        let no_jobs = self.jobs.is_empty();
        let no_cancels = self.cancelled.is_empty();

        no_mail && no_lines && no_effects && no_gifts && no_jobs && no_cancels
    }
}

impl Asked {
    /// Nothing asked for yet, with mail written to an arena of its own, children seated as in an engine kept in one
    /// part, and blobs put and buffers kept with no bound on their bytes, for no engine: none numbers itself
    /// `u32::MAX`.
    #[must_use]
    pub fn new() -> Self {
        Self::writing(Arena::default(), Seats::one_part(), Puts::new(u32::MAX, 0, usize::MAX), usize::MAX)
    }

    /// Nothing asked for yet, with mail written to `arena`, after what it already holds, children seated from
    /// `seats`, blobs put into `puts`, and each actor keeping at most `most_kept_bytes` of buffers.
    #[must_use]
    pub fn writing(arena: Arena, seats: Seats, puts: Puts, most_kept_bytes: usize) -> Self {
        Self::continuing(Buffers::default(), arena, seats, puts, most_kept_bytes)
    }

    /// Nothing asked for yet, in `buffers`, emptied and kept for their room, with mail written to `arena`, after what
    /// it already holds, children seated from `seats`, blobs put into `puts`, after what it already holds, and each
    /// actor keeping at most `most_kept_bytes` of buffers.
    #[must_use]
    pub fn continuing(buffers: Buffers, arena: Arena, seats: Seats, puts: Puts, most_kept_bytes: usize) -> Self {
        debug_assert!(buffers.is_empty(), "a turn begins with its buffers emptied");

        let (carrying, claims, asks, owes) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
        let (stood, stood_seats, noted) = (Vec::new(), BTreeMap::new(), Vec::new());

        let published = 0;

        Self {
            buffers,
            stood,
            stood_seats,
            arena,
            seats,
            puts,
            carrying,
            noted,
            claims,
            asks,
            owes,
            published,
            most_kept_bytes,
        }
    }

    /// Begins the next turn, once what the last asked for has been taken out of the buffers. The children the last
    /// turn stood up have been taken with [`Self::take_stood`].
    ///
    /// The engine keeps one of these for a worker's whole share of a step, and not one for each turn, so a turn
    /// moves nothing in or out, and every buffer holds only what the turn running asked for.
    pub fn next_turn(&mut self) {
        debug_assert!(self.buffers.is_empty(), "a turn begins with its buffers emptied");
        debug_assert!(self.asks.is_empty(), "a turn begins with every request asked before it filed or dropped");
        // Most turns stand up no child, and clearing even an empty map walks it.
        if !self.stood_seats.is_empty() {
            self.stood_seats.clear();
        }
    }

    /// Empties everything asked for, the arena's bytes among it, keeping the room of each: for a guest, whose host has
    /// read what it asked for after each call (ADR-0015).
    #[cfg(feature = "guest")]
    pub(crate) fn empty(&mut self) {
        self.buffers.mailed.clear();
        self.buffers.lines.clear();
        self.buffers.effects.clear();
        self.buffers.gifts.clear();
        self.buffers.jobs.clear();
        self.buffers.cancelled.clear();
        self.claims.clear();
        self.stood.clear();
        self.stood_seats.clear();
        self.asks.clear();
        self.owes.clear();
        self.arena.clear(0);
    }

    /// Lets go of the pins the mail written holds, keeping the mail: for a guest, whose host pins what its mail refers
    /// to itself (ADR-0015).
    #[cfg(feature = "guest")]
    pub(crate) fn let_go_of_pins(&mut self) {
        self.arena.let_go();
    }

    /// How many children have been stood up since the buffers were last emptied: for a guest, whose turns of a batch
    /// all add to them (ADR-0015).
    #[cfg(feature = "guest")]
    pub(crate) fn stood_count(&self) -> usize {
        self.stood.len()
    }

    /// Whether this turn has asked for nothing in any buffer.
    #[must_use]
    pub fn asked_nothing(&self) -> bool {
        self.buffers.is_empty()
    }

    /// Whether the turn running has asked anything (ADR-0017).
    #[must_use]
    pub fn has_asked(&self) -> bool {
        !self.asks.is_empty()
    }

    /// Whether the turn running asked a request, held one, answered a held one (ADR-0017), or cancelled a job
    /// (ADR-0018).
    #[must_use]
    pub fn is_tied(&self) -> bool {
        let has_asked = !self.asks.is_empty();
        let has_owes = !self.owes.is_empty();
        let has_cancelled = !self.buffers.cancelled.is_empty();

        has_asked || has_owes || has_cancelled
    }

    /// Whether the turn running held a request or answered a held one (ADR-0017).
    #[must_use]
    pub fn has_owes(&self) -> bool {
        !self.owes.is_empty()
    }

    /// What the turn running did to the debts its actor holds, in the order it did it (ADR-0017).
    #[must_use]
    pub fn owes(&self) -> &[Owes] {
        &self.owes
    }

    /// Takes what the turn running did to the debts its actor holds, in the order it did it: for the engine, which
    /// files it once the turn has run, and drops it when the turn failed (ADR-0017).
    pub fn take_owes(&mut self) -> impl Iterator<Item = Owes> + '_ {
        self.owes.drain(..)
    }

    /// The requests the turns of a guest's call asked and the jobs they ran, and those of the `begin`s of the children
    /// they stood up, each by its asker with its context, in the order asked: for its host to file beside the mail that
    /// asks each, or the job (ADR-0015, ADR-0017, ADR-0018).
    #[cfg(feature = "guest")]
    pub(crate) fn asks_mut(&mut self) -> &mut [(Seated, Awaited)] {
        &mut self.asks
    }

    /// Takes every request the turn running asked and job it ran, and those of the `begin`s of the children it stood
    /// up, each with its context: for the engine, which drops them when the turn failed (ADR-0017, ADR-0018).
    pub fn take_asks(&mut self) -> impl Iterator<Item = Awaited> + '_ {
        self.asks.drain(..).map(|(_, awaited)| awaited)
    }

    /// Takes the requests the actor `by` asked and the jobs it ran, each with its context, in the order asked: for the
    /// engine, which files them beside `by` once the turn has run, the turn's own actor's and each child's it stood
    /// up, whose `begin` asked them (ADR-0017, ADR-0018).
    pub fn take_asks_by(&mut self, by: Seated) -> impl Iterator<Item = Awaited> + '_ {
        self.asks.extract_if(.., move |(asker, _)| *asker == by).map(|(_, awaited)| awaited)
    }

    /// What the engine says to `to` of its request of the count `request`, which `by` did not answer, as `why`: mail of
    /// kind [`Unanswered`], the `count`th `by` is counted as sending, written to this arena and not yet sent
    /// (ADR-0017). The engine says it, so it is stamped as sent by no actor's code: `by` may have ended, or never been.
    #[must_use]
    pub fn unanswered(&mut self, by: Seated, to: Seated, count: u64, request: u64, why: Unanswered) -> Mailed {
        let Ok(bytes) = self.arena.write_mail(&why) else {
            unreachable!("a reason why a request was not answered is a byte, and refers to nothing");
        };
        let (kind, tie) = (KindId::of::<Unanswered>(), Tie::unanswered(request));

        Mailed { by, sent_as: SentAs::Engine, to, count, kind, bytes, tie, due: Due::Never }
    }

    /// Whether `by`, which had sent `sent` pieces of mail before the turn running, has answered the request of the
    /// count `request` of the actor `asker` in that turn, or held it (ADR-0017). The buffers hold earlier turns' mail
    /// too, which a count above `sent` leaves out.
    #[must_use]
    pub fn has_answered(&self, by: Seated, sent: u64, asker: Seated, request: u64) -> bool {
        let sent_in_turn = |mailed: &&Mailed| mailed.by.id == by.id && mailed.count > sent;
        let replied = self.buffers.mailed.iter().filter(sent_in_turn).any(|mailed| mailed.answers(asker, request));
        let owed = Owed { holder: by, asker, request };
        let held = self.owes.iter().any(|owes| matches!(owes, Owes::Holds { owed: held, .. } if *held == owed));

        replied || held
    }

    /// Whether the mail `by`'s turn running was handed did not read, so its handler did not run (ADR-0017).
    #[must_use]
    pub fn was_unread(&self, by: Seated) -> bool {
        self.buffers.effects.iter().any(|effect| effect.is_unread_by(by))
    }

    /// The count of the last piece of mail `by` sent in the turn running, or job it ran, which takes a count among
    /// what it sends (ADR-0018), when it sent or ran any.
    #[must_use]
    pub fn last_sent(&self, by: Seated) -> Option<u64> {
        self.buffers.last_sent(by)
    }

    /// Takes the children this turn stood up, each in the order its `begin` finished.
    pub fn take_stood(&mut self) -> Vec<Stood> {
        mem::take(&mut self.stood)
    }

    /// Every list, earlier turns' entries first.
    #[must_use]
    pub const fn buffers(&self) -> &Buffers {
        &self.buffers
    }

    /// Every list, earlier turns' entries first, for the engine to add its own to, route, and empty.
    pub fn buffers_mut(&mut self) -> &mut Buffers {
        &mut self.buffers
    }

    /// The seats children are given, for the engine to give back those of children that did not stay.
    pub fn seats_mut(&mut self) -> &mut Seats {
        &mut self.seats
    }

    /// The seats children are given, the blobs' puts, and the arena mail is written to, lent together: to a batch
    /// prepared ahead, whose turns' children and blobs its host asks for in calls out, and whose hop's pins lie in
    /// the arena (ADR-0015), and to a child its host begins apart.
    /// The most bytes of buffers each actor keeps, which a buffer a turn drops unput is kept under (ADR-0042).
    #[must_use]
    pub const fn most_kept_bytes(&self) -> usize {
        self.most_kept_bytes
    }

    pub fn lent(&mut self) -> (&mut Seats, &mut Puts, &Arena) {
        (&mut self.seats, &mut self.puts, &self.arena)
    }

    /// The seats children are given, the blobs' puts, and the resources the turn has given, lent together: to a batch
    /// prepared ahead, or a child begun apart, whose host may hand one of those resources to a child of other code
    /// (ADR-0010, ADR-0015).
    pub fn lent_gifts(&mut self) -> (&mut Seats, &mut Puts, &Arena, &mut Vec<Gift>) {
        (&mut self.seats, &mut self.puts, &self.arena, &mut self.buffers.gifts)
    }

    /// The seats children are given, the blobs' puts, the resources the turn has given, and the children it stood up,
    /// lent together to a child of a guest's code its host begins for the turn: the host proves each reference the
    /// child's `begin` reads against the children stood up before it, as a native read does (ADR-0010, ADR-0015,
    /// ADR-0054).
    pub fn lent_to_child(&mut self) -> (&mut Seats, &mut Puts, &mut Vec<Gift>, StoodUp<'_>) {
        (&mut self.seats, &mut self.puts, &mut self.buffers.gifts, StoodUp::of(&self.stood_seats))
    }

    /// What a guest's code claimed of its resources since what it asked for was last emptied, in the order claimed:
    /// for its library, which writes them for its host (ADR-0015).
    #[must_use]
    pub fn claims(&self) -> &[Claim] {
        &self.claims
    }

    /// Takes in what `other` asked for: a child's `begin` its host ran apart from the turn that spawned it, while the
    /// turn's code waited on a call out (ADR-0015). Its mail and lines are copied into this arena, each piece of mail
    /// with pins of its own, and its effects and the children it stood up follow this turn's own.
    #[cfg(feature = "std")]
    pub fn take_in(&mut self, other: Self) {
        self.take_lines(&other);
        let Self { buffers, stood, stood_seats, arena, asks, .. } = other;
        for mailed in buffers.mailed {
            self.copy_mail(&arena, mailed);
        }
        self.asks.extend(asks);
        self.buffers.effects.extend(buffers.effects);
        self.buffers.gifts.extend(buffers.gifts);
        self.buffers.jobs.extend(buffers.jobs);
        self.buffers.cancelled.extend(buffers.cancelled);
        self.stood.extend(stood);
        self.stood_seats.extend(stood_seats);
    }

    /// Copies the lines `other` logged into this arena, after this turn's own: what a child's `begin` its host ran
    /// apart leaves when it was refused, as a refused child's lines are kept.
    pub fn take_lines(&mut self, other: &Self) {
        for line in &other.buffers.lines {
            if let Ok(text) = self.arena.write_text(other.text(line)) {
                self.buffers.lines.push(Line { text, ..*line });
            }
        }
    }

    /// Copies `mailed`, whose bytes lie in `from`, into this arena, piece by piece, each holding pins of its own on
    /// the blobs it refers to.
    #[cfg(feature = "std")]
    fn copy_mail(&mut self, from: &Arena, mailed: Mailed) {
        for (index, piece) in (0_u64..).zip(mailed.bytes.each_piece()) {
            let Some(bytes) = from.read(piece) else {
                continue;
            };
            let copied = self.arena.write_holding(|mut out, held| {
                let base = u32::try_from(out.len()).unwrap_or(u32::MAX);
                out.extend_from_slice(bytes);
                from.pin_copied(piece, base, held);

                (out, Ok::<(), Infallible>(()))
            });
            let Ok(copied) = copied;
            let count = mailed.count + index;
            self.buffers.mailed.push(Mailed { count, bytes: copied, ..mailed });
        }
    }

    /// The arena the turn's mail and lines were written to.
    #[must_use]
    pub const fn arena(&self) -> &Arena {
        &self.arena
    }

    /// The mail this turn sent, in the order sent.
    #[must_use]
    pub fn mailed(&self) -> &[Mailed] {
        &self.buffers.mailed
    }

    /// The jobs this turn ran, in the order run (ADR-0018).
    #[must_use]
    pub fn jobs(&self) -> &[Submitted] {
        &self.buffers.jobs
    }

    /// The jobs this turn cancelled, in the order cancelled (ADR-0018).
    #[must_use]
    pub fn cancelled(&self) -> &[JobId] {
        &self.buffers.cancelled
    }

    /// The lines this turn logged, in the order logged.
    #[must_use]
    pub fn lines(&self) -> &[Line] {
        &self.buffers.lines
    }

    /// The text of `line`, one this arena holds.
    #[must_use]
    pub fn text(&self, line: &Line) -> &str {
        let bytes = self.arena.read(line.text).unwrap_or_default();

        str::from_utf8(bytes).unwrap_or_default()
    }

    /// This turn's other effects, in the order they were asked for.
    #[must_use]
    pub fn effects(&self) -> &[Effect] {
        &self.buffers.effects
    }

    /// The buffers, the children stood up, each child in the order its `begin` finished, the arena the mail was
    /// written to, the seats not given out, and the blobs put.
    #[must_use]
    pub fn into_parts(self) -> (Buffers, Vec<Stood>, Arena, Seats, Puts) {
        (self.buffers, self.stood, self.arena, self.seats, self.puts)
    }

    /// The seat of the child stood up in this turn under the id `id`, when there is one.
    fn stood_seat(&self, id: ActorId) -> Option<SeatNumber> {
        self.stood_seats.get(&id.bits()).map(|(seat, _)| *seat)
    }

    /// What the type of the child stood up in this turn under the id `id` declares, when there is one.
    fn stood_declared(&self, id: ActorId) -> Option<&'static Declared> {
        StoodUp::of(&self.stood_seats).declared(id)
    }
}

impl Default for Asked {
    /// As [`Asked::new`].
    fn default() -> Self {
        Self::new()
    }
}

/// Whether the actor `id` stands for has ended, as a turn reads `table` and the children it stood up, `stood`: the
/// table did not hold it as the step began, nor was it stood up since. What a watch sees as ended, and a holder drops
/// its proofs of (ADR-0008, ADR-0054).
fn has_ended(table: &dyn Table, stood: &BTreeMap<u64, (SeatNumber, &'static Declared)>, id: ActorId) -> bool {
    let is_stood = stood.contains_key(&id.bits());

    !is_stood && !table.held(id)
}

/// A child stood up in a turn and held aside until the engine applies its spawn (ADR-0009).
///
/// Until then it exists for no one but its parent.
pub struct Stood {
    me: Seated,
    path: ActorPath,
    above: Above,
    actor: Box<dyn Runs>,
    /// What its `begin` kept and took (ADR-0010).
    keeping: Keeping,
}

/// What stands directly above an actor: the actor [`Turn::parent`](Doing::parent) answers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Above {
    /// Nothing: the actor is a root, made for the chassis.
    Chassis,
    /// The actor that spawned it, its seat, and what its type declares, which a child's `begin` cannot read from the
    /// table while its parent is still being stood up.
    Actor(Seated, &'static Declared),
    /// The actor that spawned it, and its seat, of a type the code running this one does not hold: a parent of other
    /// code, as a guest sees it. Its sends to it are checked by its host (ADR-0015).
    Elsewhere(Seated),
}

impl Stood {
    /// The child's id.
    #[must_use]
    pub const fn id(&self) -> ActorId {
        self.me.id
    }

    /// The child, and the seat it was given.
    #[must_use]
    pub const fn seated(&self) -> Seated {
        self.me
    }

    /// Where the child stands.
    #[must_use]
    pub const fn path(&self) -> &ActorPath {
        &self.path
    }

    /// The actor that stood the child up.
    #[must_use]
    pub const fn above(&self) -> Above {
        self.above
    }

    /// What the child's type declares (ADR-0013).
    #[must_use]
    pub fn declared(&self) -> &'static Declared {
        self.actor.declared()
    }

    /// The child itself, for the engine to run.
    #[must_use]
    pub fn into_actor(self) -> Box<dyn Runs> {
        self.actor
    }

    /// The child taken apart, for the engine to seat it: who it is and where it sits, its path, what stands above
    /// it, the child itself, and what it keeps.
    #[must_use]
    pub fn into_parts(self) -> (Seated, ActorPath, Above, Box<dyn Runs>, Keeping) {
        (self.me, self.path, self.above, self.actor, self.keeping)
    }
}

/// Whose turn it is, and what every kind of turn works with.
struct Seat<'a> {
    /// The actor, and its seat.
    me: Seated,
    path: &'a ActorPath,
    /// What stands above the actor, kept when it was stood up, so a send to its parent reads no path.
    above: Above,
    table: &'a dyn Table,
    /// The children the actor made before this turn's step, whose keys it may not use again.
    made: &'a dyn Children,
    asked: &'a mut Asked,
    /// The resources the actor keeps, which its resource calls reach (ADR-0010).
    keeps: Reach<'a>,
    /// What the actor holds of the proofs it made, which each proof it makes reads and adds to (ADR-0054).
    held: Reliant<'a>,
    /// How many pieces of mail this actor has sent, this turn's included, and jobs it has run, which each take a
    /// count among what it sends (ADR-0018).
    sent: u64,
    /// How many it had sent as the turn began. Mail it sent before is no turn's of this one, which joins none of it into
    /// a run: a guest's turns of a batch all add to the same buffers, counted on from each other (ADR-0015).
    sent_before: u64,
    /// What the actor's type declares (ADR-0013).
    declared: &'static Declared,
    /// What the turn owes the source of the item it handles (ADR-0017).
    owing: Owing,
    /// When the request the turn handles is due, which an ask that states no deadline of its own inherits: `Never`
    /// when the item is no request, and for a `begin` or a closing turn, which handle none (ADR-0041).
    due: Due,
}

/// The type a refused sender sent its mail as, as the refusal's line names it (ADR-0058).
enum SentType {
    /// An actor of the type of this name sent it.
    Of(&'static KindName),
    /// The engine said it, where no actor's code sent it.
    Engine,
    /// A guest refused it, whose host holds the stamp, of a type the guest does not hold (ADR-0015).
    #[cfg(feature = "guest")]
    Unknown,
}

/// The type the engine stamped, by its declaration's name.
impl From<SentAs> for SentType {
    fn from(sent_as: SentAs) -> Self {
        match sent_as {
            SentAs::Actor(declared) => Self::Of(declared.name()),
            SentAs::Engine => Self::Engine,
        }
    }
}

impl fmt::Display for SentType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Of(name) => write!(f, "of {name}"),
            Self::Engine => f.write_str("sent by the engine"),
            #[cfg(feature = "guest")]
            Self::Unknown => f.write_str("of an unknown type"),
        }
    }
}

/// What a seat lent for a guarded turn's code written for any sender counted, which the seat it was lent from takes
/// back: how much it sent, and what it owes the source.
#[derive(Clone, Copy)]
struct Counted {
    sent: u64,
    owing: Owing,
}

/// What a turn owes the source of the item it handles (ADR-0017).
///
/// It is read only when the turn answers or holds, so a turn that does neither reads nothing of it.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Owing {
    /// What the item is to a request, as its mail says: an answer when it asks one.
    Item(Tie),
    /// Nothing more: it has answered the request, or held it.
    Answered,
    /// It held what it did not owe: its item no request, or one it had answered or held. The turn fails with
    /// [`NotOwed`] once its handler returns.
    Misheld,
}

impl Owing {
    /// What a turn that owes nothing owes.
    pub const NOTHING: Self = Self::Item(Tie::TELL);

    /// The count of the request the turn holds: refused when the item is no request, or it is answered or held.
    fn held(self) -> Result<u64, NotOwed> {
        let Self::Item(tie) = self else {
            return Err(NotOwed);
        };
        let Tied::Asks(request) = tie.read() else {
            return Err(NotOwed);
        };

        Ok(request)
    }

    /// The count of the request an answer answers: refused once the request is answered or held, and none when the
    /// item asked for no answer, as a request's kind told does.
    fn answers(self) -> Result<Replying, EncodeError> {
        let Self::Item(tie) = self else {
            return Err(EncodeError::Answered);
        };
        let answers = match tie.read() {
            Tied::Asks(count) => Replying::Request(count),
            Tied::Tell | Tied::Answers(_) | Tied::Unanswered(_) => Replying::Nothing,
        };

        Ok(answers)
    }
}

/// What an answer a turn's handler returns answers.
#[derive(Clone, Copy)]
enum Replying {
    /// The request of this count, which the item asked.
    Request(u64),
    /// Nothing asked for it: it is dropped.
    Nothing,
}

impl Seat<'_> {
    /// The same seat, lent for a shorter while: what is asked through it is asked of this one, and what it counts is
    /// taken back by [`Self::restore`].
    fn reborrow(&mut self) -> Seat<'_> {
        Seat {
            me: self.me,
            path: self.path,
            above: self.above,
            table: self.table,
            made: self.made,
            asked: &mut *self.asked,
            keeps: self.keeps.reborrow(),
            held: self.held.reborrow(),
            sent: self.sent,
            sent_before: self.sent_before,
            declared: self.declared,
            owing: self.owing,
            due: self.due,
        }
    }

    /// What this seat, lent by [`Self::reborrow`], counted: how much it sent, and what it owes the source. Every field is
    /// named, so one added is decided here.
    fn counted(self) -> Counted {
        let Seat {
            me: _,
            path: _,
            above: _,
            table: _,
            made: _,
            asked: _,
            keeps: _,
            held: _,
            sent,
            sent_before: _,
            declared: _,
            owing,
            due: _,
        } = self;

        Counted { sent, owing }
    }

    /// Takes back what the seat it lent counted.
    const fn restore(&mut self, counted: Counted) {
        self.sent = counted.sent;
        self.owing = counted.owing;
    }

    /// Adds the effect by which this actor asks for `what`.
    fn ask(&mut self, what: What) {
        self.asked.buffers.effects.push(Effect::new(self.me, what));
    }

    /// A reference to this actor.
    const fn me(&self) -> ErasedActorRef {
        ErasedActorRef::new(self.me)
    }

    /// A reference to the live actor `path` names.
    fn resolve(&self, path: &ActorPath) -> Option<ErasedActorRef> {
        self.table.resolve(path).map(ErasedActorRef::new)
    }

    /// The live actor `path` names, when its type is the one `kind` names: none when nothing live stands there, or an
    /// actor of another type does.
    fn found(&self, path: &ActorPath, kind: KindId) -> Option<Seated> {
        let seated = self.table.resolve(path)?;
        let declared = self.declared_at(seated.id).or_else(|| self.table.declared(seated.id));
        let is_kind = declared.is_some_and(|declared| declared.id() == kind);

        is_kind.then_some(seated)
    }

    /// What the actor `path` names has logged, live or ended (ADR-0044).
    fn logged(&self, path: &ActorPath) -> Logged<'_> {
        self.table.logged(path)
    }

    /// What every actor has logged most recently from the step `since` on (ADR-0053).
    fn recent(&self, since: u64) -> Recent<'_> {
        self.table.recent(since)
    }

    /// The engine's memory against its limits (ADR-0053).
    fn engine_stats(&self) -> EngineStats {
        self.table.engine_stats()
    }

    /// Each kind's head with what its publish has moved, and each guest behind its kind's head (ADR-0054).
    fn moves(&self) -> Moves {
        self.table.moves()
    }

    /// Whether the declaration of the type of the actor `id` stands for lists every one of `kinds`: not when one is
    /// missing, or the table holds no such actor (ADR-0016). A type this turn cannot read itself is read by the table.
    fn lists(&self, id: ActorId, kinds: &[KindId]) -> bool {
        self.declared_at(id).map_or_else(|| self.table.lists(id, kinds), |declared| declared.lists_all(kinds))
    }

    /// The reference, to `P`, when the declaration of its actor's type keeps every kind of `P`, with the answer `P`
    /// carries for it: none when one is missing or answered otherwise, or the table holds no such actor (ADR-0016). A
    /// cast that answers is a proof, and relies on its actor for what `P` takes, which this actor holds (ADR-0054).
    #[inline]
    fn cast<P: Listed>(&mut self, reference: ErasedActorRef) -> Option<ProtocolRef<P>> {
        let on = reference.seated();
        let proves = self.proves(reference.id(), P::PROVING);

        proves.then(|| ProtocolRef::new(on))
    }

    /// Whether the declaration of the type of the actor `on` stands for keeps every kind of the protocol `proving`
    /// reads; when it does, relies on `on` for the protocol (ADR-0016, ADR-0054). A type this turn cannot read itself
    /// is read from the table.
    #[allow(clippy::inline_always, reason = "once for every cast, where the protocol's kinds are constants to fold")]
    #[inline(always)]
    fn proves(&mut self, on: ActorId, proving: &Proving) -> bool {
        match self.declared_here(on) {
            Some(declared) => self.proves_kept(on, declared, proving),
            None => self.proves_from_table(on, proving),
        }
    }

    /// As [`Self::proves`], of an actor whose type this turn does not hold, which the table reads as the step began. A
    /// table that holds no other actor's type, a guest's, asks its host, which checks the proof and holds it for the
    /// guest.
    #[allow(clippy::inline_always, reason = "once for every cast, where the protocol's kinds are constants to fold")]
    #[inline(always)]
    fn proves_from_table(&mut self, on: ActorId, proving: &Proving) -> bool {
        let Some(declared) = self.table.declared(on) else {
            return self.proves_elsewhere(on, proving);
        };

        // A native actor never moves, so its type is all a proof of it reads, and the field that says it is native is
        // the one a proof of it reads first; most proofs are of one.
        match declared.listing(proving) {
            Listing::Fixed(kept) => kept,
            Listing::Moves => self.proves_guest(on, declared, proving),
        }
    }

    /// As [`Self::proves`], where the table finds no type for `on`: a guest's table, which holds no other actor's
    /// type, asks its host, which checks the proof and holds it for its guest, and a native turn's finds no such actor
    /// live. Kept out of line, as a native turn's table finds the type of every live actor, so a native cast keeps
    /// nothing live for this call.
    #[cold]
    #[inline(never)]
    fn proves_elsewhere(&self, on: ActorId, proving: &Proving) -> bool {
        self.table.proves(self.me, on, proving).is_kept()
    }

    /// As [`Self::proves`], of a guest the table holds, whose type as the step began `declared` declares: one this
    /// actor proved the protocol of before, of that type, keeps it, as a guest moves only onto code that keeps what it
    /// is relied on for (ADR-0054).
    #[allow(clippy::inline_always, reason = "once for every cast of a guest, the most of which find it proven")]
    #[inline(always)]
    fn proves_guest(&mut self, on: ActorId, declared: &'static Declared, proving: &Proving) -> bool {
        let is_proven = match &self.held {
            Reliant::Here(held) => held.proven(on, proving, declared),
            Reliant::Hosted => false,
        };
        if is_proven {
            return true;
        }

        self.proves_kept(on, declared, proving)
    }

    /// Whether the type `declared` declares, the actor `on` stands for's, keeps every kind of the protocol `proving`
    /// reads; when it does, relies on `on` for the protocol. Kept out of line: of a guest, it is a proof this actor has
    /// not made before, rare beside one it has; and most casts are of actors the table holds.
    #[inline(never)]
    fn proves_kept(&mut self, on: ActorId, declared: &'static Declared, proving: &Proving) -> bool {
        let kept = proving.kept_by(declared);
        if kept {
            self.rely(on, proving, declared);
        }

        kept
    }

    /// Relies on the actor `on` stands for for the protocol `proving` reads, which this turn proved of it, reading its
    /// type as `read`: holds what it did not hold yet, asking for each, or, in a guest's code, asks its host, which
    /// checks the proof again and holds it for the guest. Nothing of a native actor (ADR-0054).
    fn rely(&mut self, on: ActorId, proving: &Proving, read: &'static Declared) {
        let (table, stood) = (self.table, &self.asked.stood_seats);
        let ended = |id: ActorId| has_ended(table, stood, id);
        let effects = &mut self.asked.buffers.effects;
        match &mut self.held {
            // A proof this actor made before, of the same type, writes nothing.
            Reliant::Here(held) if held.proven(on, proving, read) => {}
            Reliant::Here(held) => {
                let relying = proving.relying().iter().copied();
                held.rely((self.me, on), (proving.id(), read), relying, (&ended, effects));
            }
            Reliant::Hosted => self.table.rely(self.me, on, (proving, read), effects),
        }
    }

    /// A handle that logs as this actor and does nothing else.
    const fn logger(&mut self) -> Logger<'_> {
        Logger { me: self.me, asked: self.asked }
    }

    /// Puts `bytes` as a blob made by this actor, whose buffer comes back to it once the blob is freed, and answers
    /// with the first pin on it: refused when they would take this worker past its share of the budget for blobs
    /// (ADR-0014, ADR-0042).
    #[cfg(feature = "std")]
    fn put(&mut self, bytes: impl Into<Vec<u8>>) -> Result<Bytes, Refused> {
        self.asked.puts.pinned(bytes.into(), Maker::Actor(self.me))
    }

    /// The bytes of the blob `blob` pins: put by this worker in this step, or in the store.
    ///
    /// # Panics
    ///
    /// Panics when neither holds it, which a pin rules out.
    #[cfg(feature = "std")]
    fn read(&self, blob: &Bytes) -> &[u8] {
        let id = blob.id();
        let Some(bytes) = self.asked.puts.read(id).or_else(|| self.table.blob(id)) else {
            panic!("blob store: the blob {id:?} is pinned and not held");
        };

        bytes
    }

    /// The content hash of the blob `blob` pins: the one the store kept, or one computed now and noted for the store
    /// to keep at the fold (ADR-0014).
    #[cfg(feature = "std")]
    fn hash(&mut self, blob: &Bytes) -> BlobHash {
        let id = blob.id();
        if let Some(kept) = self.table.blob_hash(id) {
            return kept;
        }
        let hash = BlobHash::of(self.read(blob));
        self.asked.puts.hashed(id, hash);

        hash
    }

    /// Adds the effect that watches the actor `of` refers to, with how this turn sees it: live when the table held
    /// it as the step began or it was stood up since, and ended otherwise, since a reference's actor existed
    /// (ADR-0008). The turn's declaration lists the watch, and its type handles endings, as it built (ADR-0013).
    fn watch(&mut self, of: ErasedActorRef) {
        let seen = self.seen(of.seated());
        self.ask(What::Watch { of, seen });
    }

    /// How this turn sees `of`, an actor it watches: live when the table held it as the step began or a turn of the
    /// step stood it up, and ended otherwise, as an actor in no seat always is (ADR-0008, ADR-0022).
    fn seen(&self, of: Seated) -> Seen {
        let ended = has_ended(self.table, &self.asked.stood_seats, of.id);
        let is_seated = of.seat != SeatNumber::NOWHERE;
        let is_live = !ended && is_seated;

        if is_live {
            Seen::Live
        } else {
            Seen::Ended
        }
    }

    /// The receiver and kind of this turn's last mail, when this actor sent it.
    fn last_send(&self) -> Option<(Seated, KindId)> {
        let last = self.asked.buffers.mailed.last()?;
        let is_mine = last.by.id == self.me.id;
        let is_this_turns = last.count > self.sent_before;
        let is_own = is_mine && is_this_turns;

        is_own.then_some((last.to, last.kind))
    }

    /// Encodes `mail` and adds the effect that sends it to the actor `to`, which this actor reaches as it is: one a
    /// typed reference proves, or the sender.
    fn write<K: Kind + Encode<Actors>>(&mut self, to: Seated, mail: &K) -> Result<(), EncodeError> {
        // Mail of one kind sent back to back to one receiver is one run.
        let is_like_last = self.last_send().is_some_and(|(last, kind)| last == to && kind == KindId::of::<K>());

        self.write_after(to, mail, is_like_last, Tie::TELL, Due::Never)
    }

    /// Answers `mail` to `to`, the source of the item handled, as its handler returned it: the answer to it, when it
    /// is a request this turn has not answered or held, and refused when it has. An answer to mail that asked for
    /// none is dropped, as nothing waits for it (ADR-0017, ADR-0059).
    fn reply<K: Kind + Encode<Actors>>(&mut self, to: Seated, mail: &K) -> Result<(), EncodeError> {
        let Replying::Request(count) = self.owing.answers()? else {
            return Ok(());
        };
        // An answer is a piece of its own, never part of a run.
        self.write_after(to, mail, false, Tie::answers(count), Due::Never)?;
        self.owing = Owing::Answered;

        Ok(())
    }

    /// Asks `mail` of `to`, keeping `context` until it is answered with a kind `answer` names or `due` comes: a
    /// request, filed by the engine once the turn has run, with a pin on each blob the context refers to (ADR-0014,
    /// ADR-0017, ADR-0041).
    fn request<K: Kind + Encode<Actors>, C: Encode<Within>>(
        &mut self,
        to: Seated,
        mail: &K,
        answer: KindId,
        context: &C,
        due: Due,
    ) -> Result<(), EncodeError> {
        let context = Written::of(context)?;
        let count = self.sent + 1;
        self.write_after(to, mail, false, Tie::asks(count), due)?;
        self.asked.asks.push((self.me, Awaited::Request(Asking { count, answer, context, lent: Vec::new(), due })));

        Ok(())
    }

    /// Runs `job`, keeping `context` until it is answered with a `J::Done` (ADR-0018): it takes the next count of what
    /// this actor sends, as a piece of mail would, which with the actor is the job's id. Each resource the job holds,
    /// one this turn gave, goes with it, as a gift goes with mail. A job whose type fills buffers is lent the largest
    /// buffer this actor keeps, out of `pool` (ADR-0042). In a guest's code, its host reads the job from its records and files it as
    /// it is filed here (ADR-0015).
    #[cfg(feature = "std")]
    fn run<J: Job, C: Encode<Within>>(&mut self, job: &J, context: &C, pool: &mut Pool<'_>) -> Result<JobId, Unrun> {
        let WrittenJob { bytes, lent, carried } = lending_given(job).map_err(Unrun::Unwritten)?;
        let context = Written::of(context).map_err(Unrun::Unwritten)?;
        let given = self.give_to_job(&carried).map_err(Unrun::Unwritten)?;
        let buffers = pool.lend(J::FILLS);
        self.sent += 1;
        let count = self.sent;
        let id = JobId::new(MailId { sender: self.me.id, count });
        let answer = KindId::of::<J::Done>();
        let refers = lent.iter().map(Bytes::id).collect();
        let code = JobCode::Native(JobType::of::<J>());
        let submitted = Submitted { by: self.me, count, code, answer, bytes, refers, buffers, given };
        self.asked.buffers.jobs.push(submitted);
        // A job is cancelled by its asker, and inherits no deadline (ADR-0041).
        self.asked.asks.push((self.me, Awaited::Job(Asking { count, answer, context, lent, due: Due::Never })));

        Ok(id)
    }

    /// Takes out each resource `carried` names, which a job this turn runs holds, to go with the job: each must be one
    /// this turn gave and nothing carries. A guest's job is given none: its host runs it from its kind alone, with no
    /// resource beside its bytes (ADR-0015, ADR-0018).
    #[cfg(feature = "std")]
    fn give_to_job(&mut self, carried: &[u64]) -> Result<Vec<Kept>, EncodeError> {
        // Most jobs are given no resource.
        if carried.is_empty() {
            return Ok(Vec::new());
        }
        match self.keeps {
            Reach::Here(..) => resource::carry_to_job(&mut self.asked.buffers.gifts, carried, self.me),
            Reach::Claimed => Err(EncodeError::NotCarried { name: "Given" }),
        }
    }

    /// Cancels the job `job`, when this actor ran it (ADR-0018).
    fn cancel(&mut self, job: JobId) {
        let is_own = job.mail().sender == self.me.id;
        if is_own {
            self.asked.buffers.cancelled.push(job);
        }
    }

    /// Holds the request the turn handles, from `source`, to be answered with a kind `answer` names in a later turn
    /// (ADR-0017): refused when the turn owes it no answer.
    fn hold(&mut self, source: Seated, answer: KindId) -> Result<Owed, NotOwed> {
        let request = self.owing.held()?;
        self.owing = Owing::Answered;
        let owed = Owed { holder: self.me, asker: source, request };
        self.asked.owes.push(Owes::Holds { owed, answer });

        Ok(owed)
    }

    /// Notes that the turn held what it did not owe, so it fails once its handler returns, and answers the debt the
    /// held request it is handed names: the request of the count nought, which no actor sends, so letting it go lets
    /// go of no debt (ADR-0017).
    #[cold]
    #[inline(never)]
    fn misheld(&mut self, source: Seated) -> Owed {
        self.owing = Owing::Misheld;

        Owed { holder: self.me, asker: source, request: 0 }
    }

    /// Answers the debt `owed` with `mail`: on the chain of this turn, checked by the engine once the turn has run to
    /// be one its actor holds, of the kind of `mail` (ADR-0017).
    fn answer<K: Kind + Encode<Actors>>(&mut self, owed: Owed, mail: &K) -> Result<(), EncodeError> {
        self.write_after(owed.asker, mail, false, Tie::answers(owed.request), Due::Never)?;
        self.asked.owes.push(Owes::Answers { owed, answer: KindId::of::<K>() });

        Ok(())
    }

    /// As [`Self::write`], knowing whether `to` and the kind are those of the turn's last send, tied as `tie` says and
    /// due as `due` says.
    fn write_after<K: Kind + Encode<Actors>>(
        &mut self,
        to: Seated,
        mail: &K,
        is_like_last: bool,
        tie: Tie,
        due: Due,
    ) -> Result<(), EncodeError> {
        let bytes = self.encode(mail)?;
        self.carry(to)?;
        self.sent += 1;
        let kind = KindId::of::<K>();
        // Mail of one kind to one receiver, sent back to back by sends the turn named or through a reference, is one run:
        // one effect, one item in its stream.
        if is_like_last
            && let Some(last) = self.asked.buffers.mailed.last_mut()
            && last.count + u64::from(last.bytes.pieces()) == self.sent
            && last.tie.is_tell()
            && let Some(joined) = last.bytes.joined(bytes)
        {
            last.bytes = joined;
            return Ok(());
        }
        let sent_as = SentAs::Actor(self.declared);
        self.asked.buffers.mailed.push(Mailed { by: self.me, sent_as, to, count: self.sent, kind, bytes, tie, due });

        Ok(())
    }

    /// Encodes `mail` once and sends it to each of `to`, which this actor reaches as each is: one a typed reference
    /// proves. Each is its own piece of mail, with its own count, in the order `to` gives, as if each were sent alone;
    /// all of them read the one copy of its bytes, and of the pins it holds.
    fn write_to_all<K: Kind + Encode<Actors>>(
        &mut self,
        to: impl ExactSizeIterator<Item = Seated>,
        mail: &K,
    ) -> Result<(), EncodeError> {
        // Nothing is written for no one.
        if to.len() == 0 {
            return Ok(());
        }
        let bytes = self.encode(mail)?;
        // One resource has one owner, so it goes to no more than one receiver (ADR-0010).
        if !self.asked.carrying.is_empty() {
            self.asked.carrying.clear();
            return Err(EncodeError::NotCarried { name: "Given" });
        }
        let (kind, sent_as) = (KindId::of::<K>(), SentAs::Actor(self.declared));
        for to in to {
            self.sent += 1;
            let (count, tie, due) = (self.sent, Tie::TELL, Due::Never);
            self.asked.buffers.mailed.push(Mailed { by: self.me, sent_as, to, count, kind, bytes, tie, due });
        }

        Ok(())
    }

    /// Writes `mail` into the worker's arena, with the pins on the blobs it refers to, and answers where it lies. The
    /// tickets of the resources it holds are noted, for [`Self::carry`].
    fn encode<K: Kind + Encode<Actors>>(&mut self, mail: &K) -> Result<Payload, EncodeError> {
        #[cfg(feature = "std")]
        let carrying = &mut self.asked.carrying;
        #[cfg(feature = "std")]
        let bytes = self.asked.arena.write_holding(|bytes, held| {
            let mut out = Writer::<Actors>::appending(bytes, ActorsWriter::carrying(held, carrying));
            let written = mail.encode(&mut out);

            (out.into_bytes(), written)
        });
        #[cfg(not(feature = "std"))]
        let bytes = self.asked.arena.write(|bytes| {
            let mut out = Writer::<Actors>::appending(bytes, ActorsWriter::new());
            let written = mail.encode(&mut out);

            (out.into_bytes(), written)
        });
        // Mail that did not write carries nothing it began to write.
        if bytes.is_err() {
            self.asked.carrying.clear();
        }

        bytes
    }

    /// Carries each resource the mail just written holds to `to`, with that mail, the next this actor sends: refused
    /// when one is not a resource this turn gave and no other mail carries (ADR-0010).
    #[inline]
    fn carry(&mut self, to: Seated) -> Result<(), EncodeError> {
        // Most mail carries no resource.
        if self.asked.carrying.is_empty() {
            return Ok(());
        }
        let carried = match self.keeps {
            Reach::Here(..) => {
                let mail = MailId { sender: self.me.id, count: self.sent + 1 };
                resource::carry(&mut self.asked.buffers.gifts, &self.asked.carrying, self.me, to, mail)
            }
            // A guest's sends are counted by its host, so what it claims names the send by its place in the call.
            Reach::Claimed => {
                let send = self.asked.buffers.mailed.iter().map(|mailed| mailed.bytes.pieces()).sum();
                self.claim_carried(Claimed::Carried { send })
            }
        };
        self.asked.carrying.clear();

        carried
    }

    /// Claims each resource the bytes just written hold as gone with `what`: refused, claiming none, when one is not a
    /// resource this guest's turn claimed as given and nothing has carried or taken since (ADR-0015).
    fn claim_carried(&mut self, what: Claimed) -> Result<(), EncodeError> {
        let claims = &self.asked.claims;
        let every = self.asked.carrying.iter().all(|ticket| resource::is_loose_claim(claims, self.me, *ticket));
        if !every {
            return Err(EncodeError::NotCarried { name: "Given" });
        }
        let me = self.me;
        self.asked.claims.extend(self.asked.carrying.iter().map(|&ticket| Claim { by: me, ticket, what }));

        Ok(())
    }

    /// Hands the resources `carried` names to the config of a child of other code: each must be one this turn gave and
    /// nothing carries. Natively they stay this actor's gifts for the child to take; a guest claims them as given in
    /// the config, and its host hands them to the child as it begins it (ADR-0015).
    #[cfg(feature = "std")]
    fn hand_config(&mut self, carried: &[u64]) -> Result<(), EncodeError> {
        // Most configs hold no resource.
        if carried.is_empty() {
            return Ok(());
        }
        match self.keeps {
            Reach::Here(..) => {
                let by = Giver::Actor(self.me);
                let gifts = &self.asked.buffers.gifts;
                let every = carried.iter().all(|ticket| gifts.iter().any(|gift| gift.is_loose(by, *ticket)));
                if every {
                    Ok(())
                } else {
                    Err(EncodeError::NotCarried { name: "Given" })
                }
            }
            Reach::Claimed => {
                self.asked.carrying.clear();
                self.asked.carrying.extend_from_slice(carried);
                let claimed = self.claim_carried(Claimed::Configured);
                self.asked.carrying.clear();

                claimed
            }
        }
    }

    /// Keeps `value` as this actor's own, under a ticket no other resource has had, and answers with the handle to it
    /// (ADR-0010).
    fn keep<R: Resource>(&mut self, value: R) -> Result<Handle<R>, Fault> {
        let ticket = self.asked.puts.ticket();

        self.keeps.keep(ticket, value)
    }

    /// The resource `handle` names, this actor's own.
    fn open<R: Resource>(&mut self, handle: &Handle<R>) -> Result<&mut R, Fault> {
        self.keeps.open(handle)
    }

    /// The resource `handle` names, this actor's own, shared.
    fn resource<R: Resource>(&self, handle: &Handle<R>) -> Result<&R, Fault> {
        self.keeps.resource(handle)
    }

    /// Gives up the resource `handle` names, and answers with what names it on its way: dropped at the end of the
    /// turn unless mail carries it, or a child this turn stands up takes it from its config.
    fn give<R: Resource>(&mut self, handle: Handle<R>) -> Result<Given<R>, Fault> {
        self.keeps.give(self.me, handle, &mut self.asked.buffers.gifts, &mut self.asked.claims)
    }

    /// Takes the resource `given` names, which came with the mail being handled, from `source`, as this actor's own.
    fn take_arrived<R: Resource>(&mut self, given: Given<R>, source: Seated) -> Result<Handle<R>, Fault> {
        self.keeps.take_arrived(self.me, given, source, &mut self.asked.claims)
    }

    /// Takes the resource `given` names, which this actor's config holds, as its own: given by the actor above it, or
    /// by the chassis to a root.
    fn take_config<R: Resource>(&mut self, given: Given<R>) -> Result<Handle<R>, Fault> {
        let by = Giver::above(self.above);

        self.keeps.take_config(self.me, given, by, &mut self.asked.buffers.gifts, &mut self.asked.claims)
    }

    /// What the type of the actor `id` stands for declares: this actor, its parent, a child this turn stood up, or one
    /// the table holds. An actor's own `begin`, and its parent's, may run before the table holds either.
    fn declared_at(&self, id: ActorId) -> Option<&'static Declared> {
        self.declared_here(id).or_else(|| self.table.declared(id))
    }

    /// What the type of the actor `id` stands for declares, when this turn holds it without the table: this actor,
    /// its parent, or a child this turn stood up.
    fn declared_here(&self, id: ActorId) -> Option<&'static Declared> {
        let is_me = id == self.me.id;
        if is_me {
            return Some(self.declared);
        }
        if let Above::Actor(parent, declared) = self.above {
            let is_parent = id == parent.id;
            if is_parent {
                return Some(declared);
            }
        }

        self.asked.stood_declared(id)
    }

    /// The type a guest's refused sender sent its mail as, `sent_as`, its host's stamp, as the refusal names it. A guest
    /// holds no other actor's type, and its host answers only whether the stamp is a type the guest names: so it names
    /// the stamp by the types it holds, its own and its parent's, and never by what the table holds of the sender now
    /// (ADR-0015, ADR-0058).
    #[cfg(feature = "guest")]
    fn hosted_type(&self, sent_as: SenderType) -> SentType {
        let parent = match self.above {
            Above::Actor(_, declared) => Some(declared),
            Above::Chassis | Above::Elsewhere(_) => None,
        };
        let mut held = [Some(self.declared), parent].into_iter().flatten();

        held.find(|declared| sent_as.is(declared.id()))
            .map_or(SentType::Unknown, |declared| SentType::Of(declared.name()))
    }

    /// The actor this one stands beneath, and its seat, live or not: none for a root.
    const fn above(&self) -> Option<Seated> {
        match self.above {
            Above::Chassis => None,
            Above::Actor(parent, _) | Above::Elsewhere(parent) => Some(parent),
        }
    }

    /// The child `segment` names beneath this actor, and its seat, when it was made: stood up in this turn, or
    /// before.
    fn child(&self, segment: &PathSegment) -> Option<Seated> {
        let id = self.table.child(self.me.id, segment);
        let seat = self.asked.stood_seat(id).or_else(|| self.table.child_seat(id))?;

        Some(Seated { id, seat })
    }

    /// The child `segment` names beneath the actor `parent`, and its seat, when one of kind `kind` is live there, or
    /// this actor stood it up in this turn (ADR-0022). A guest asks its host once, and once more for a child of its own
    /// that its host does not hold, to look among those this turn stood up.
    fn found_child(&self, parent: ActorId, segment: &PathSegment, kind: KindId) -> Option<Seated> {
        let found = self.table.reach_child(parent, segment, kind);
        let is_mine = parent == self.me.id;
        if found.is_some() || !is_mine {
            return found;
        }
        let id = self.table.child(parent, segment);
        let seat = self.asked.stood_seat(id)?;
        let is_kind = self.asked.stood_declared(id).is_some_and(|declared| declared.id() == kind);

        is_kind.then_some(Seated { id, seat })
    }

    /// Stands up a child of type `C` under `key`: adds its spawn effect, then runs its `begin` here, lent `instances`.
    /// A guest begins only its own types here, and asks its host to begin a child of any other (ADR-0015).
    fn spawn<C: ChildOf>(
        &mut self,
        instances: &mut Instances,
        key: &C::Key,
        config: C::Config,
    ) -> Result<ActorRef<C>, Refused> {
        let segment = PathSegment::new(C::NAME, key);
        let (path, id) = self.free_child(&segment)?;
        let declared = Declared::of::<C>();
        self.staged(declared)?;
        self.reaching(declared)?;
        #[cfg(feature = "std")]
        if !instances.is_own(declared) {
            let guests = instances.guests();
            let config = config_bytes(&config).map_err(|_| Refused::NotMade)?;
            let from = Code::Linked(declared);

            let child = self.spawn_other(instances, id, &segment, path, from, &config, |config, birth| {
                guests.begin_linked(declared, config, birth)
            })?;

            return Ok(ActorRef::new(child));
        }
        let (me, before) = self.ask_spawn(id, &segment, Code::Linked(declared));

        let stood_before = self.asked.stood.len();
        let above = Above::Actor(self.me, self.declared);
        let table = self.table;
        let asked = &mut *self.asked;
        let mut keeping = Keeping::default();
        // A child begun in a guest's code claims what it keeps, as its parent does (ADR-0015).
        let keeps = match self.keeps {
            Reach::Here(..) => keeping.keeps(),
            Reach::Claimed => Keeps::Claimed,
        };
        let (keeps, pool, held) = keeps.split(asked.most_kept_bytes);
        let child = Seat {
            me,
            path: &path,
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
        let began = C::begin(config, &mut Beginning { seat: child, instances, pool, of: PhantomData });
        match began {
            Ok(actor) => {
                self.stand(me, path, above, declared, Box::new(actor), keeping);

                Ok(ActorRef::new(me))
            }
            Err(fault) => {
                self.take_back(before, stood_before, me.seat);

                Err(Refused::Began(fault))
            }
        }
    }

    /// Stands up a child of type `C` under `key` whose code is the blob `origin` names: the head the heads view shows
    /// for `C`'s kind, or a blob this actor holds. Adds its spawn effect, then has the blob's host run its `begin` here,
    /// in its part's instance of the blob, lent `instances` (ADR-0009, ADR-0015, ADR-0054). Refused when `C`'s kind has
    /// no head, or the blob makes no actor of `C`'s type, as `C` declares it.
    #[cfg(feature = "std")]
    fn spawn_from<C: ChildOf>(
        &mut self,
        instances: &mut Instances,
        origin: Origin<'_>,
        key: &C::Key,
        config: &C::Config,
    ) -> Result<ActorRef<C>, Refused> {
        let segment = PathSegment::new(C::NAME, key);
        let (path, id) = self.free_child(&segment)?;
        let declared = Declared::of::<C>();
        self.staged(declared)?;
        self.reaching(declared)?;
        let head;
        let code = match origin {
            Origin::Head => {
                head = self.table.head(declared.name()).ok_or(Refused::NoHead)?;
                &head
            }
            Origin::Blob(code) => code,
        };
        let guests = instances.guests();
        let made = guests.made(code.id(), declared).ok_or(Refused::NotMade)?;
        let config = config_bytes(config).map_err(|_| Refused::NotMade)?;

        let child = self.spawn_other(instances, id, &segment, path, Code::Blob(made), &config, |config, birth| {
            guests.begin(code, made, config, birth)
        })?;

        Ok(ActorRef::new(child))
    }

    /// Stands up a child of the kind named `kind` under `key`, from the head the heads view shows for the kind, held
    /// by a reference proven for `P`: adds its spawn effect, then has the head's host run its `begin` here, lent
    /// `instances`, and relies on the child for `P`, held by this actor (ADR-0054, ADR-0059). Refused, before any of the
    /// child's code runs, when the kind has no head; when the head's type does not stand beneath this actor's, or
    /// under a key of `key`'s keying; when it does not keep what a reference proven for `P` relies on it for; when it
    /// is not configured by `config`'s kind; and as a spawn from a blob is.
    #[cfg(feature = "std")]
    fn spawn_named<P: Listed, K: ActorKey, C: Kind + Encode<Actors>>(
        &mut self,
        instances: &mut Instances,
        kind: &KindName,
        key: &K,
        config: &C,
    ) -> Result<ProtocolRef<P>, Refused> {
        let segment = PathSegment::new(kind.clone(), key);
        let (path, id) = self.free_child(&segment)?;
        let head = self.table.head(kind).ok_or(Refused::NoHead)?;
        let guests = instances.guests();
        let made = guests.named(head.id(), kind).ok_or(Refused::NotMade)?;
        let declared = made.declared;

        // This actor's type names no type of the child's, so where it stands and how it is keyed are read from the head's
        // declaration, as a guest's host reads a guest's spawn (ADR-0022).
        let stands = declared.admits(self.declared.id());
        let is_keyed_alike = declared.keyed() == K::KEYED;
        let is_placed = stands && is_keyed_alike;
        if !is_placed {
            return Err(Refused::Unplaced);
        }

        // What the reference is proven for is what the child is relied on for, which its own code must keep too.
        if !P::PROVING.kept_by(declared) {
            return Err(Refused::Nonconforming);
        }
        if declared.config() != KindId::of::<C>() {
            return Err(Refused::Config);
        }
        self.staged(declared)?;
        self.reaching(declared)?;
        let config = config_bytes(config).map_err(|_| Refused::NotMade)?;

        let child = self.spawn_other(instances, id, &segment, path, Code::Blob(made), &config, |config, birth| {
            guests.begin(&head, made, config, birth)
        })?;
        self.rely(child.id, P::PROVING, declared);

        Ok(ProtocolRef::new(child))
    }

    /// Asks that the head of every kind the modules of `blobs` make be the blob that makes it, as one publish, with the
    /// engine's one publisher, which this actor holds under `publisher`, and answers with the number the engine gives
    /// the publish (ADR-0009, ADR-0054). Refused, asking nothing, when this actor holds no publisher there, the group is
    /// not one whose heads can be chosen, or live actors outside it rely on a guest it moves for a kind it drops.
    ///
    /// The number is given here, once, and the heads view takes it as it folds the publish. Every publish of a step is
    /// asked by the one actor that holds the engine's one publisher, in one worker's share, so its number is the heads
    /// view's last as the step began, plus the publishes the share has asked, this one among them.
    #[cfg(feature = "std")]
    fn publish(&mut self, guests: &dyn Guests, publisher: &Handle<Publisher>, blobs: &[Bytes]) -> Result<u64, Refused> {
        self.resource(publisher).map_err(|_| Refused::NotPublisher)?;
        let group = Group::of(guests, blobs)?;
        group.admit(self.table)?;
        self.asked.published += 1;
        let number = self.table.published() + self.asked.published;
        self.ask(What::Publish { heads: group.into_heads(), number });

        Ok(number)
    }

    /// Stands up the child `id`, which `segment` names beneath this actor at `path`, from `from`, code the turn does
    /// not run, made from `config`: adds its spawn effect, then has `begin` begin it where its code runs from the
    /// config's bytes, lent `instances`, and answers with it. The child is taken back when its `begin` was refused.
    #[cfg(feature = "std")]
    #[allow(clippy::too_many_arguments, reason = "the child, what it is made from, and what begins it, each its own")]
    fn spawn_other(
        &mut self,
        instances: &mut Instances,
        id: ActorId,
        segment: &PathSegment,
        path: ActorPath,
        from: Code,
        config: &Config,
        begin: impl FnOnce(&[u8], Birth<'_>) -> Result<Box<dyn Runs>, Refused>,
    ) -> Result<Seated, Refused> {
        let declared = from.declared();
        let claims_before = self.asked.claims.len();
        self.hand_config(&config.carried).map_err(|_| Refused::NotMade)?;
        let (me, before) = self.ask_spawn(id, segment, from);

        let stood_before = self.asked.stood.len();
        let above = Above::Actor(self.me, self.declared);
        let (refers, carried) = (&config.held, &config.carried);
        let mut keeping = Keeping::default();
        let birth = Birth {
            me,
            path: &path,
            above,
            table: self.table,
            asked: &mut *self.asked,
            instances,
            refers,
            keeping: &mut keeping,
            carried,
            defers: &mut NoDefers,
        };
        match begin(&config.bytes, birth) {
            Ok(actor) => {
                self.stand(me, path, above, declared, actor, keeping);

                Ok(me)
            }
            Err(refused) => {
                self.take_back(before, stood_before, me.seat);
                // A child refused took nothing, so what a guest claimed went in its config is its own to give again.
                self.asked.claims.truncate(claims_before);

                Err(refused)
            }
        }
    }

    /// Refuses a child of the type `declared` when it subscribes to a stage the engine's lifecycle does not run, before
    /// any of its code runs (ADR-0020).
    fn staged(&self, declared: &Declared) -> Result<(), Refused> {
        let unstaged = declared.unstaged(|stage| self.table.runs_stage(stage));

        unstaged.map_or(Ok(()), |stage| Err(Refused::Unstaged(stage)))
    }

    /// Refuses a child of the type `declared` when a typed path of singletons it reaches holds no live actor of the
    /// path's type, before any of its code runs (ADR-0022). This actor counts as live to it, though the `begin` that
    /// spawns it may still be running.
    fn reaching(&self, declared: &Declared) -> Result<(), Refused> {
        let live = |path: &ActorPath, kind: KindId| {
            let is_me = path == self.path && kind == self.declared.id();

            is_me || self.table.holds(path, kind)
        };

        declared.missing(live).map_or(Ok(()), |segment| Err(Refused::Missing(segment.name.clone())))
    }

    /// The path and id of the child `segment` names beneath this actor, when its key is free: when this actor has
    /// made no child there, none its seat keeps from earlier steps, none live, and none stood up earlier in the step
    /// or in this turn (ADR-0008).
    fn free_child(&self, segment: &PathSegment) -> Result<(ActorPath, ActorId), Refused> {
        let path = self.path.child(segment).map_err(|PathTooDeep| Refused::TooDeep)?;
        let id = self.table.child(self.me.id, segment);
        let is_made = self.made.has_made(id);
        let is_live = self.table.child_seat(id).is_some();
        let is_stood = self.asked.stood_seat(id).is_some();
        let is_taken = is_made || is_live || is_stood;
        if is_taken {
            return Err(Refused::KeyTaken);
        }

        Ok((path, id))
    }

    /// Asks for the spawn of the child `id`, which `segment` names beneath this actor, from `from`, in a seat taken
    /// for it: answers with the child, and where the buffers stood before.
    fn ask_spawn(&mut self, id: ActorId, segment: &PathSegment, from: Code) -> (Seated, Marks) {
        let seat = self.asked.seats.take();
        let before = self.asked.buffers.marks();
        let spawn = segment.key().map_or(What::Spawn { from, seat }, |key| What::SpawnInstanced {
            from,
            key: key.clone(),
            seat,
        });
        self.ask(spawn);

        (Seated { id, seat }, before)
    }

    /// Stands up the child `me`, at `path`, beneath `above`, of the type `declared`, run by `actor` and keeping
    /// `keeping`, once its `begin` succeeded.
    fn stand(
        &mut self,
        me: Seated,
        path: ActorPath,
        above: Above,
        declared: &'static Declared,
        actor: Box<dyn Runs>,
        keeping: Keeping,
    ) {
        self.asked.stood_seats.insert(me.id.bits(), (me.seat, declared));
        self.asked.stood.push(Stood { me, path, above, actor, keeping });
    }

    /// Takes back a child that never began, in `seat`, and every child it stood up from the `stood_before`th: their
    /// seats are given back, and what they asked for since `before`, the spawn of the child among it, is taken back
    /// but for the lines they logged. What they gave is dropped with them, as what they kept and took is (ADR-0010).
    fn take_back(&mut self, before: Marks, stood_before: usize, seat: SeatNumber) {
        self.asked.buffers.mailed.truncate(before.mailed);
        self.asked.buffers.effects.truncate(before.effects);
        self.asked.buffers.jobs.truncate(before.jobs);
        let mut gone = Vec::from([seat]);
        for below in self.asked.stood.drain(stood_before..) {
            self.asked.stood_seats.remove(&below.me.id.bits());
            self.asked.seats.give_back(below.me.seat);
            gone.push(below.me.seat);
        }
        self.asked.buffers.gifts.retain(|gift| match gift.by {
            Giver::Actor(by) => !gone.contains(&by.seat),
            Giver::Chassis => true,
        });
        self.asked.claims.retain(|claim| !gone.contains(&claim.by.seat));
        self.asked.asks.retain(|(by, _)| !gone.contains(&by.seat));
        self.asked.seats.give_back(seat);
    }
}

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

/// A turn as the engine opens it, before the handler it runs is known: what [`Runs::turn`] is given.
pub struct Turning<'a> {
    me: Seated,
    path: &'a ActorPath,
    above: Above,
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
        above: Above,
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
        Self { me, path, above, table, made, asked, instances, keeps, sent, source, chain, tie, due }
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
    pub(crate) fn sender(&mut self, declared: &'static Declared, sender_type: SenderType) -> Sender<'_> {
        let relying = (self.keeps.reliant(), &mut self.asked.buffers.effects, self.table);

        Sender::new(self.source, sender_type, self.me, declared, self.above, self.made, relying)
    }

    /// The turn of the handler of `A`, whose type declares `declared`, and whose guard `F` checked the sender as
    /// `from`.
    pub(crate) fn declaring<A: Actor, F: Guard<A>>(self, declared: &'static Declared, from: F::Sent) -> Turn<'a, A, F> {
        let Self { me, path, above, table, made, asked, instances, keeps, sent, source, chain, tie, due } = self;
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
            declared,
            owing: Owing::Item(tie),
            due,
        };

        Turn { doing: Doing { seat, instances, source, from, chain, of: PhantomData }, pool }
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
pub struct Turn<'a, Me, F: Guard<Me> = Anyone> {
    doing: Doing<'a, Me, F>,
    pool: Pool<'a>,
}

impl<'a, Me, F: Guard<Me>> Turn<'a, Me, F> {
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
    pub const fn split(&mut self) -> (&mut Doing<'a, Me, F>, &mut Pool<'a>) {
        (&mut self.doing, &mut self.pool)
    }

    /// Runs `run` on the same turn with its guard set aside, as the turn of a handler that takes its kind from
    /// [`Anyone`]: code written for any sender, such as a screen's methods, which a guarded handler calls. What `run`
    /// asks is asked of this turn, and the sender it reads is the same, as it came, for the guard checked it already
    /// (ADR-0058).
    pub fn unguarded<R>(&mut self, run: impl FnOnce(&mut Turn<'_, Me>) -> R) -> R {
        let Self { doing, pool } = self;
        let Doing { seat, instances, source, from: _, chain, of } = doing;
        let mut lent = Turn {
            doing: Doing {
                seat: seat.reborrow(),
                instances,
                source: *source,
                from: ErasedActorRef::new(*source),
                chain: *chain,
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
}

impl<'a, Me, F: Guard<Me>> Deref for Turn<'a, Me, F> {
    type Target = Doing<'a, Me, F>;

    fn deref(&self) -> &Doing<'a, Me, F> {
        &self.doing
    }
}

impl<'a, Me, F: Guard<Me>> DerefMut for Turn<'a, Me, F> {
    fn deref_mut(&mut self) -> &mut Doing<'a, Me, F> {
        &mut self.doing
    }
}

/// What a turn does: every ask and read of a [`Turn`] but those of its buffers, which its [`Pool`] answers. A turn
/// is called as this, and is split into it and its pool with [`Turn::split`] (ADR-0042).
pub struct Doing<'a, Me, F: Guard<Me> = Anyone> {
    seat: Seat<'a>,
    /// The instances of the actor's part, which a child spawned from a blob begins in (ADR-0015).
    instances: &'a mut Instances,
    /// The actor the item being handled comes from: whom the answer to a request reaches.
    source: Seated,
    /// The source as the handler's guard checked it (ADR-0058).
    from: F::Sent,
    chain: Chain,
    of: PhantomData<fn() -> Me>,
}

/// The target of a turn's sends and asks, chosen once.
impl<'a, Me, F: Guard<Me>> Doing<'a, Me, F> {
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

impl<Me, F: Guard<Me>> Doing<'_, Me, F> {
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
        let found = self.seat.found_child(parent.seated().id, &segment, KindId::of::<C>())?;

        Some(ActorRef::new(found))
    }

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

    /// Cancels the job `job` this actor ran: once the turn has run, the context it kept is let go of, so no turn is
    /// handed the job's answer, whether or not it has finished, and the engine asks the host to stop it, which it does
    /// if it can (ADR-0018). Cancelling a job that is no longer in flight, or that another actor ran, does nothing. A
    /// turn that fails cancels nothing.
    pub fn cancel(&mut self, job: JobId) {
        self.seat.cancel(job);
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

    /// Keeps `value`, a resource this actor made, as its own, and answers with the handle to it (ADR-0010). Keeping
    /// is not an effect: it holds whether or not the turn goes on to fail.
    ///
    /// # Errors
    ///
    /// [`KeepsNothing`](crate::KeepsNothing) in a guest's code, which keeps nothing it makes.
    pub fn keep<R: Resource>(&mut self, value: R) -> Result<Handle<R>, Fault> {
        self.seat.keep(value)
    }

    /// The resource `handle` names, for this turn to use directly: only this actor holds the handle. It borrows the
    /// turn whole, so nothing the turn reads, such as a blob, may be held beside it: a resource used through a shared
    /// reference is reached with [`Self::resource`] instead.
    ///
    /// # Errors
    ///
    /// [`NotHeld`](crate::NotHeld) when this actor holds no resource of type `R` under the handle's ticket, and
    /// [`KeepsNothing`](crate::KeepsNothing) in a guest's code.
    pub fn open<R: Resource>(&mut self, handle: &mut Handle<R>) -> Result<&mut R, Fault> {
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
        self.seat.resource(handle)
    }

    /// Gives up the resource `handle` names, and answers with what names it on its way to a new owner, to send in
    /// mail. The resource goes with the one piece of mail that holds it, and when none does by the end of the turn,
    /// or the turn fails, it is dropped.
    ///
    /// # Errors
    ///
    /// [`NotHeld`](crate::NotHeld) when this actor holds no resource of type `R` under the handle's ticket. A guest's
    /// code holds no values, so its give is a claim its host holds it to when it hands the turn back, and a false one
    /// fails the turn there with the same fault (ADR-0015).
    pub fn give<R: Resource>(&mut self, handle: Handle<R>) -> Result<Given<R>, Fault> {
        self.seat.give(handle)
    }

    /// Takes the resource `given` names as this actor's own, and answers with the handle to it. It is taken in the
    /// turn of the mail it came with; what that turn does not take is dropped, and recorded in this actor's log.
    ///
    /// # Errors
    ///
    /// [`NotHeld`](crate::NotHeld) when no resource of type `R` came under that ticket with the mail being handled,
    /// or it was taken already. In a guest's code the take is a claim its host holds it to, as a give is.
    pub fn take<R: Resource>(&mut self, given: Given<R>) -> Result<Handle<R>, Fault> {
        self.seat.take_arrived(given, self.source)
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

    /// Logs `text` at `level`. The line is kept when this turn fails.
    ///
    /// The text is written as `Display` shows it straight into the worker's arena, so a line built with
    /// `format_args!` allocates nothing.
    pub fn log(&mut self, level: Level, text: impl fmt::Display) {
        self.seat.logger().log(level, text);
    }

    /// A handle that logs as this actor and does nothing else: for a helper that logs and should not send.
    pub const fn logger(&mut self) -> Logger<'_> {
        self.seat.logger()
    }

    /// Puts `bytes` as a blob, which nobody changes from then on, and answers with the first reference to it
    /// (ADR-0014). It is refused when the bytes would take this worker past its share of the budget for blobs, which
    /// counts the buffer's capacity: the buffer is kept whole, to come back to this actor (ADR-0042).
    #[cfg(feature = "std")]
    pub fn put(&mut self, bytes: impl Into<Vec<u8>>) -> Result<Bytes, Refused> {
        self.seat.put(bytes)
    }

    /// The bytes of the blob `blob` refers to.
    #[cfg(feature = "std")]
    #[must_use]
    pub fn read(&self, blob: &Bytes) -> &[u8] {
        self.seat.read(blob)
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

    /// The content hash of the blob `blob` refers to: BLAKE3 over its bytes, computed the first time it is asked for
    /// and kept with the blob from the step's fold on.
    #[cfg(feature = "std")]
    pub fn hash(&mut self, blob: &Bytes) -> BlobHash {
        self.seat.hash(blob)
    }

    /// The time this turn's step carries, the host's as it began the step: the same for every turn of the step
    /// (ADR-0011, ADR-0018).
    #[must_use]
    pub fn now(&self) -> Time {
        self.seat.table.now()
    }

    /// A reference to this actor, typed by its type: what it hands others to send to it, or looks beneath for a child
    /// of its own (ADR-0022).
    #[must_use]
    pub const fn me(&self) -> ActorRef<Me> {
        ActorRef::new(self.seat.me().seated())
    }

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
    pub(crate) fn refuse<K: Kind>(&mut self, sent_as: SenderType) {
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

    /// The id of the child `segment` names beneath the actor `parent` refers to, whether one stands there or not: what
    /// a receiver keeps something of a child by when the child's parent names it in mail, as the renderer keeps the
    /// list of a child a draw list calls (ADR-0055). Only the engine computes an id, so the table answers it.
    #[must_use]
    pub fn child_id(&self, parent: ErasedActorRef, segment: &PathSegment) -> ActorId {
        self.seat.table.child(parent.id(), segment)
    }

    /// Where in its chain the item being handled came (ADR-0012).
    #[must_use]
    pub const fn chain(&self) -> Chain {
        self.chain
    }

    /// A reference to the live actor `path` names, as of the step's start.
    #[must_use]
    pub fn resolve(&self, path: &ActorPath) -> Option<ErasedActorRef> {
        self.seat.resolve(path)
    }

    /// A reference to the live actor the typed path `path` names, as of the step's start, proven of its type: none
    /// when nothing live stands there, or an actor of another type does. A tool reaches a root it lists by its type
    /// so (ADR-0050).
    #[must_use]
    pub fn found<L: ChildOf + PathTo, I>(&self, path: &Path<L>) -> Option<ActorRef<L>>
    where
        Me: DependsOn<L, I>,
    {
        self.seat.found(path.names(), KindId::of::<L>()).map(ActorRef::new)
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

    /// Each kind's head, with the publish that made it and how many actors have moved onto it and what their old
    /// states lacked, and each publish's group that waits or is parked, by the live guest it waits on or that parked
    /// it, as the heads view stood when the step began (ADR-0054). A guest reads [`Moves::Unread`], as it reads no log.
    #[must_use]
    pub fn moves(&self) -> Moves {
        self.seat.moves()
    }

    /// The actor `reference` refers to, as a reference to `P`, a tuple of kinds or a named protocol, when its type
    /// keeps every kind of `P`, answered as `P` carries it: none when one is missing or answered otherwise (ADR-0016).
    /// It is read once, here, and the reference it answers with is not checked again. A cast of a guest relies on it
    /// for what `P` takes, held by this actor until it ends (ADR-0054).
    #[must_use]
    pub fn cast<P: Listed>(&mut self, reference: impl Into<ErasedActorRef>) -> Option<ProtocolRef<P>> {
        self.seat.cast(reference.into())
    }
}

/// What an actor asks of the engine in its `begin`: a first turn, which offers less than a turn
/// (ADR-0009, ADR-0013).
///
/// It offers no close: an actor does not end in the turn that makes it. It is handling no mail, so it has no
/// sender to send to.
pub struct Beginning<'a, Me> {
    seat: Seat<'a>,
    /// The instances of the actor's part, which a child spawned from a blob begins in (ADR-0015).
    instances: &'a mut Instances,
    /// The buffers the actor keeps, which a job it runs that fills buffers is lent from (ADR-0042).
    pool: Pool<'a>,
    of: PhantomData<fn() -> Me>,
}

impl<'a, Me: ChildOf> Beginning<'a, Me> {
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
        let declared = Declared::of::<Me>();
        let (keeps, pool, held) = keeps.split(asked.most_kept_bytes);
        let seat = Seat {
            me,
            path,
            above: Above::Chassis,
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
        above: Above,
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

/// What sends and asks as a turn does: a turn, or a `begin`, whose mail goes with the mail of the turn it runs in
/// (ADR-0017: "a `begin` asks as a turn does"). What a library sends for an actor, such as the request and credit that
/// open a stream, it sends through this, so the actor may send it from either.
pub trait Mailing<'a, Me> {
    /// The actor `target` refers to, as the target of the sends and asks that chain on what this answers, as
    /// [`Turn::to`] and [`Beginning::to`] are.
    fn toward<R: Reachable<Me>>(&mut self, target: R) -> Toward<'_, 'a, Me, R::Through, R::At, Lives>;
}

impl<'a, Me, F: Guard<Me>> Mailing<'a, Me> for Doing<'a, Me, F> {
    fn toward<R: Reachable<Me>>(&mut self, target: R) -> Toward<'_, 'a, Me, R::Through, R::At, Lives> {
        self.to(target)
    }
}

impl<'a, Me, F: Guard<Me>> Mailing<'a, Me> for Turn<'a, Me, F> {
    fn toward<R: Reachable<Me>>(&mut self, target: R) -> Toward<'_, 'a, Me, R::Through, R::At, Lives> {
        self.doing.to(target)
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
    /// the sends and asks that chain on what this answers, as a turn's [`to`](Turn::to) is. Its mail goes with the mail
    /// of the turn this `begin` runs in, and what it asks is answered in a turn after this `begin`; a `begin` that
    /// fails sends and asks nothing.
    pub fn to<R: Reachable<Me>>(&mut self, target: R) -> Toward<'_, 'a, Me, R::Through, R::At, Lives> {
        let at = target.at(&Vantage::new(&self.seat));

        Toward::new(&mut self.seat, at)
    }
}

impl<Me> Beginning<'_, Me> {
    /// A reference to the live actor the typed path `path` names, as this `begin` sees the engine, proven of its type:
    /// none when nothing live stands there, or an actor of another type does, as a turn's [`found`](Doing::found)
    /// answers. A stack's `begin` keeps each root it reaches so (ADR-0035). A host makes its roots one at a time, in
    /// its setup's order, each begun and live before the next is made, so a root finds a root its setup makes before
    /// it and none for one made after it (ADR-0022).
    #[must_use]
    pub fn found<L: ChildOf + PathTo, I>(&self, path: &Path<L>) -> Option<ActorRef<L>>
    where
        Me: DependsOn<L, I>,
    {
        self.seat.found(path.names(), KindId::of::<L>()).map(ActorRef::new)
    }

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

    /// Logs `text` at `level`. The line is kept when this turn fails.
    ///
    /// The text is written as `Display` shows it straight into the worker's arena, so a line built with
    /// `format_args!` allocates nothing.
    pub fn log(&mut self, level: Level, text: impl fmt::Display) {
        self.seat.logger().log(level, text);
    }

    /// A handle that logs as this actor and does nothing else: for a helper that logs and should not send.
    pub const fn logger(&mut self) -> Logger<'_> {
        self.seat.logger()
    }

    /// Puts `bytes` as a blob, which nobody changes from then on, and answers with the first reference to it
    /// (ADR-0014). It is refused when the bytes would take this worker past its share of the budget for blobs, which
    /// counts the buffer's capacity: the buffer is kept whole, to come back to this actor (ADR-0042).
    #[cfg(feature = "std")]
    pub fn put(&mut self, bytes: impl Into<Vec<u8>>) -> Result<Bytes, Refused> {
        self.seat.put(bytes)
    }

    /// The bytes of the blob `blob` refers to.
    #[cfg(feature = "std")]
    #[must_use]
    pub fn read(&self, blob: &Bytes) -> &[u8] {
        self.seat.read(blob)
    }

    /// The content hash of the blob `blob` refers to: BLAKE3 over its bytes, computed the first time it is asked for
    /// and kept with the blob from the step's fold on.
    #[cfg(feature = "std")]
    pub fn hash(&mut self, blob: &Bytes) -> BlobHash {
        self.seat.hash(blob)
    }

    /// The time this turn's step carries, the host's as it began the step: the same for every turn of the step
    /// (ADR-0011, ADR-0018).
    #[must_use]
    pub fn now(&self) -> Time {
        self.seat.table.now()
    }

    /// A reference to this actor, typed by its type: what it hands others to send to it, or looks beneath for a child
    /// of its own (ADR-0022).
    #[must_use]
    pub const fn me(&self) -> ActorRef<Me> {
        ActorRef::new(self.seat.me().seated())
    }

    /// A reference to the live actor `path` names, as of the step's start.
    #[must_use]
    pub fn resolve(&self, path: &ActorPath) -> Option<ErasedActorRef> {
        self.seat.resolve(path)
    }

    /// The actor `reference` refers to, as a reference to `P`, a tuple of kinds or a named protocol, when its type
    /// keeps every kind of `P`, answered as `P` carries it: none when one is missing or answered otherwise (ADR-0016).
    /// It is read once, here, and the reference it answers with is not checked again. A cast of a guest relies on it
    /// for what `P` takes, held by this actor until it ends (ADR-0054).
    #[must_use]
    pub fn cast<P: Listed>(&mut self, reference: impl Into<ErasedActorRef>) -> Option<ProtocolRef<P>> {
        self.seat.cast(reference.into())
    }
}

/// Why an actor's closing turn runs (ADR-0009).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Why {
    /// The actor asked to close.
    Closed,
    /// A turn of the actor's own returned a fault. Its state is whatever that turn left.
    Faulted,
}

/// A closing turn as the engine opens it, before the actor's type is known: what [`Runs::end`] is given.
pub struct Closing<'a> {
    me: Seated,
    path: &'a ActorPath,
    above: Above,
    table: &'a dyn Table,
    asked: &'a mut Asked,
    /// The instances of the actor's part, lent for the turn (ADR-0015).
    instances: &'a mut Instances,
    keeps: Keeps<'a>,
    sent: u64,
    why: Why,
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
        above: Above,
        table: &'a dyn Table,
        asked: &'a mut Asked,
        instances: &'a mut Instances,
        keeps: Keeps<'a>,
        sent: u64,
        why: Why,
    ) -> Self {
        Self { me, path, above, table, asked, instances, keeps, sent, why }
    }

    /// The closing turn of an actor of type `A`.
    pub(crate) fn declaring<A: ChildOf>(self) -> Ending<'a, A> {
        let Self { me, path, above, table, asked, keeps, sent, why, .. } = self;
        // A closing turn runs no job and takes no buffer, so it reaches its actor's resources alone.
        let (keeps, held) = keeps.reach();
        let declared = Declared::of::<A>();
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
    /// the sends that chain on what this answers, as the actor's last mail, as a turn's [`to`](Turn::to) is. It asks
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
    /// or not: mail to one that has ended is dropped. A root's turn has no `parent()`, as [`Beginning::parent`] shows.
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

    /// Logs `text` at `level`. The line is kept when this turn fails.
    ///
    /// The text is written as `Display` shows it straight into the worker's arena, so a line built with
    /// `format_args!` allocates nothing.
    pub fn log(&mut self, level: Level, text: impl fmt::Display) {
        self.seat.logger().log(level, text);
    }

    /// A handle that logs as this actor and does nothing else: for a helper that logs and should not send.
    pub const fn logger(&mut self) -> Logger<'_> {
        self.seat.logger()
    }

    /// Puts `bytes` as a blob, which nobody changes from then on, and answers with the first reference to it
    /// (ADR-0014). It is refused when the bytes would take this worker past its share of the budget for blobs, which
    /// counts the buffer's capacity: the buffer is kept whole, to come back to this actor (ADR-0042).
    #[cfg(feature = "std")]
    pub fn put(&mut self, bytes: impl Into<Vec<u8>>) -> Result<Bytes, Refused> {
        self.seat.put(bytes)
    }

    /// The bytes of the blob `blob` refers to.
    #[cfg(feature = "std")]
    #[must_use]
    pub fn read(&self, blob: &Bytes) -> &[u8] {
        self.seat.read(blob)
    }

    /// The content hash of the blob `blob` refers to: BLAKE3 over its bytes, computed the first time it is asked for
    /// and kept with the blob from the step's fold on.
    #[cfg(feature = "std")]
    pub fn hash(&mut self, blob: &Bytes) -> BlobHash {
        self.seat.hash(blob)
    }

    /// The time this turn's step carries, the host's as it began the step: the same for every turn of the step
    /// (ADR-0011, ADR-0018).
    #[must_use]
    pub fn now(&self) -> Time {
        self.seat.table.now()
    }

    /// A reference to this actor, typed by its type: what it hands others to send to it, or looks beneath for a child
    /// of its own (ADR-0022).
    #[must_use]
    pub const fn me(&self) -> ActorRef<Me> {
        ActorRef::new(self.seat.me().seated())
    }

    /// A reference to the live actor `path` names, as of the step's start.
    #[must_use]
    pub fn resolve(&self, path: &ActorPath) -> Option<ErasedActorRef> {
        self.seat.resolve(path)
    }

    /// The actor `reference` refers to, as a reference to `P`, a tuple of kinds or a named protocol, when its type
    /// keeps every kind of `P`, answered as `P` carries it: none when one is missing or answered otherwise (ADR-0016).
    /// It is read once, here, and the reference it answers with is not checked again. A cast of a guest relies on it
    /// for what `P` takes, held by this actor until it ends (ADR-0054).
    #[must_use]
    pub fn cast<P: Listed>(&mut self, reference: impl Into<ErasedActorRef>) -> Option<ProtocolRef<P>> {
        self.seat.cast(reference.into())
    }
}
