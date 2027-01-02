//! The outside: the seat the host speaks through, which takes whatever it is handed onto a queue the host reads between
//! steps, and sends between steps as a source's events are brought (ADR-0036).

use super::{Engine, Holding, ROOTS, parity};
use crate::{Life, lives, table};
use aethereal_actor::{
    Actor, Actors, Asking, Awaited, Chain, Closing, Code, Declared, DeclaredRef, Due, Effect, Ended, Fault, Item,
    JobId, Mail, MailId, Mailed, Owed, PinSource, Pinning, PoolStats, Preparing, Refused, Relying, Runs, Seated,
    SenderType, SentAs, StateSchema, Tie, Tied, Turning, Unanswered, Upgrade, What, Why, Written, actor,
};
use aethereal_data::{ActorId, ActorPath, Decode, DecodeError, Encode, EncodeError, Kind, KindId, PathSegment, Plain};
use core::any::Any;
use crossbeam_queue::SegQueue;
use std::iter;
use std::mem;
use std::sync::Arc;

/// The outside's type, which declares that it handles nothing: what the table knows it by, and the sender a harness's
/// sends are checked as at their call (ADR-0059). Its code is `Taking`.
///
/// As a sender it is admitted by a guard whose `Sent` any sender can be, [`Anyone`](aethereal_actor::Anyone), and by
/// no guard that names a type of actor, or a protocol of any kind, as its type handles none: a test that hands a
/// guarded handler its mail stands up the type the guard admits (ADR-0058).
#[derive(Plain)]
#[kind(name = "aether.outside")]
pub struct Outside;

#[actor]
impl Outside {
    fn begin(seat: Self) -> Result<Self, Fault> {
        Ok(seat)
    }
}

/// What the table knows the outside by: a type that handles nothing, and that every kind may be cast to, as its code
/// takes whatever it is handed.
static DECLARED: Declared = Declared::taking_every_kind(
    Outside::NAME,
    KindId::of::<Outside>(),
    Outside::KEY,
    StateSchema::of::<Outside>(),
    KindId::of::<<Outside as Actor>::Config>(),
);

/// Host-side inbox receiving mail addressed to a quietly seated [`Outside`] actor.
#[derive(Clone)]
pub struct OutsideInbox(Arc<SegQueue<Arrival>>);

impl OutsideInbox {
    /// Pops the next arrival delivered to the outside seat, if any.
    #[must_use]
    pub fn pop(&self) -> Option<Arrival> {
        self.0.pop()
    }
}

/// What a piece of mail that reached the outside is to a request (ADR-0017).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reached {
    /// Mail that asks for nothing.
    Told,
    /// A request asked of the outside, which it holds.
    Asked(Owed),
    /// The answer to the outside's request of this count.
    Answered(u64),
    /// What the engine says of the outside's request of this count, which was not answered.
    Unanswered(u64),
}

/// A piece of mail, still written: one the outside took, with the pins its bytes hold, or one a turn record keeps,
/// with none.
///
/// A turn record keeps no pin, so recording a turn holds no blob in the engine's store: a test that never takes its
/// turns leaves the blob budget, the recycling of buffers, and the unloading of guests as they would be unrecorded. A
/// `Bytes` or `Utf8` read out of a recorded turn is [`DecodeError::Unheld`] (ADR-0036).
pub struct Arrival {
    kind: KindId,
    bytes: Vec<u8>,
    pins: Vec<Pinning>,
    sender: Seated,
    /// The type its sender sent it as, stamped at the send (ADR-0058).
    sent_as: SentAs,
    root: MailId,
    depth: u32,
    reached: Reached,
    limit: usize,
}

impl Arrival {
    /// `mail`, copied out with the pins its bytes hold, which is to a request what `reached` says.
    fn of(mail: Mail<'_>, reached: Reached, limit: usize) -> Self {
        let mut pins = Vec::new();
        mail.pinned().each(|at, pin| pins.push((at, pin.clone())));

        Self::holding(mail, pins, reached, limit)
    }

    /// `mail`, copied out without a pin on any blob its bytes refer to, which is to a request what `reached` says: for
    /// a turn record, which must hold nothing in the engine's store.
    fn recorded(mail: Mail<'_>, reached: Reached, limit: usize) -> Self {
        Self::holding(mail, Vec::new(), reached, limit)
    }

    /// `mail`, copied out holding `pins`, which is to a request what `reached` says.
    fn holding(mail: Mail<'_>, pins: Vec<Pinning>, reached: Reached, limit: usize) -> Self {
        let (kind, sender) = (mail.kind(), mail.sender_seated());
        let sent_as = mail.sender_type().stamped().cloned().unwrap_or(SentAs::Engine);
        let (root, depth, bytes) = (mail.root(), mail.depth(), mail.bytes().to_vec());

        Self { kind, bytes, pins, sender, sent_as, root, depth, reached, limit }
    }

    /// The id of its kind.
    #[must_use]
    pub const fn kind(&self) -> KindId {
        self.kind
    }

    /// What it is to a request.
    #[must_use]
    pub const fn reached(&self) -> Reached {
        self.reached
    }

    /// Its contents, read as `K`, as the mail an actor is handed reads.
    pub fn read<K: Kind + Decode<Actors>>(&self) -> Result<Option<K>, DecodeError> {
        let pins = PinSource::lying(&self.bytes, &self.pins);

        let chain = Chain { root: self.root, depth: self.depth };

        Mail::new(self.kind, &self.bytes, &pins, self.sender, SenderType::Stamped(&self.sent_as), chain, self.limit)
            .read()
    }
}

/// The outside's code: every piece of mail is taken as it came, and every request asked of it is held.
struct Taking {
    arrivals: Arc<SegQueue<Arrival>>,
    limit: usize,
}

impl Taking {
    /// Notes `mail`, which is to a request what `reached` says.
    fn take(&self, mail: Mail<'_>, reached: Reached) {
        self.arrivals.push(Arrival::of(mail, reached, self.limit));
    }
}

impl Runs for Taking {
    fn declared(&self) -> DeclaredRef {
        DeclaredRef::from_static(&DECLARED)
    }

    fn prepares(&self) -> bool {
        false
    }

    fn prepare(&mut self, _: Preparing<'_>) {}

    fn turn(&mut self, item: Item<'_>, turning: Turning<'_>) -> Result<(), Fault> {
        match item {
            Item::Mail(mail) => {
                let me = turning.me();
                let source = turning.source();
                let Tied::Asks(request) = turning.tie().read() else {
                    self.take(mail, Reached::Told);
                    return Ok(());
                };
                let declared = self.declared();
                let (mut hosted, _) = turning.hosted(&declared);
                // What it is answered with is the asker's to say, and read as it is answered: the debt's own kind is
                // read only for a turn that answers, and the outside answers between steps.
                hosted.hold(KindId::of::<Unanswered>())?;
                self.take(mail, Reached::Asked(Owed { holder: me, asker: source, request }));
            }
            Item::Answer { mail, asking } => self.take(mail, Reached::Answered(asking.count)),
            Item::Unanswered { mail, asking } => self.take(mail, Reached::Unanswered(asking.count)),
            // The outside watches nothing.
            Item::Ended(_) => {}
        }

        Ok(())
    }

    fn end(self: Box<Self>, _: Closing<'_>) -> Result<(), Fault> {
        Ok(())
    }
}

/// How a turn came to run (ADR-0013).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ran {
    /// Of an item that was waiting as its step began.
    Waiting,
    /// Of mail handed straight to its receiver within the step.
    Hop,
    /// As its actor's closing turn.
    Closing,
}

/// What a turn was handed.
pub enum Handed {
    /// A piece of mail.
    Mail(Arrival),
    /// The ending of an actor it watches.
    Ended(Ended),
    /// Nothing: a closing turn, and why it runs.
    Closing(Why),
}

/// One turn the engine ran, as it recorded it: nothing is sent or counted for it, and no blob its mail refers to is
/// pinned, so a turn runs the same whether it is recorded or not (ADR-0036).
pub struct Turned {
    pub actor: Seated,
    pub path: ActorPath,
    pub step: u64,
    /// How far down its chain what the turn handled lies.
    pub depth: u32,
    pub ran: Ran,
    pub handed: Handed,
    pub outcome: Result<(), Fault>,
    /// What the turn asked that a guest be relied on for, each with the guest, in the order asked: what its proofs
    /// relied on that their holders did not hold already (ADR-0054).
    pub relied: Vec<(ActorId, Relying)>,
}

/// An ask the engine made of an actor behind its kind's head, whether to move onto it, as it recorded it: before a
/// batch of the actor's turns, or once between steps as it had no mail when the head moved (ADR-0036, ADR-0054).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AskedToMove {
    pub actor: Seated,
    pub answer: Upgrade,
    /// The number of the publish that made the head it was asked about.
    pub publish: u64,
}

impl Turned {
    /// Whether it ran as a hop.
    #[must_use]
    pub fn is_hop(&self) -> bool {
        self.ran == Ran::Hop
    }

    /// Whether it failed.
    #[must_use]
    pub const fn failed(&self) -> bool {
        self.outcome.is_err()
    }
}

/// Whether a step's turns are recorded.
#[derive(Clone, Copy)]
pub enum Recording {
    Off,
    /// They are, and the step is this one.
    At(u64),
}

/// A turn's item, noted before it runs.
pub enum Noted {
    Unrecorded,
    Recorded { step: u64, depth: u32, handed: Handed },
}

impl Recording {
    /// The recording of the step `step`, when the engine `is_on`.
    pub(super) const fn of(is_on: bool, step: u64) -> Self {
        if is_on {
            Self::At(step)
        } else {
            Self::Off
        }
    }

    /// `item`, as the turn of `me` from `source`, tied as `tie`, is about to be handed it: its mail copied without a
    /// pin on any blob, so that the record holds nothing in the engine's store.
    pub(super) fn note(self, item: &Item<'_>, me: Seated, source: Seated, tie: Tie, depth: u32, limit: usize) -> Noted {
        let Self::At(step) = self else {
            return Noted::Unrecorded;
        };
        let handed = match item {
            Item::Mail(mail) => {
                let reached = match tie.read() {
                    Tied::Asks(request) => Reached::Asked(Owed { holder: me, asker: source, request }),
                    Tied::Tell | Tied::Answers(_) | Tied::Unanswered(_) => Reached::Told,
                };

                Handed::Mail(Arrival::recorded(*mail, reached, limit))
            }
            Item::Answer { mail, asking } => {
                Handed::Mail(Arrival::recorded(*mail, Reached::Answered(asking.count), limit))
            }
            Item::Unanswered { mail, asking } => {
                Handed::Mail(Arrival::recorded(*mail, Reached::Unanswered(asking.count), limit))
            }
            Item::Ended(ended) => Handed::Ended(ended.clone()),
        };

        Noted::Recorded { step, depth, handed }
    }

    /// Records that `actor` answered `answer`, asked whether to move with the group of the publish numbered `publish`:
    /// nothing when the step is not recorded (ADR-0054).
    pub(super) fn asked_to_move(self, actor: Seated, answer: Upgrade, publish: u64, asked: &mut Vec<AskedToMove>) {
        if let Self::At(_) = self {
            asked.push(AskedToMove { actor, answer, publish });
        }
    }

    /// Records the closing turn of `me`, at `path` and `depth`, which runs for `why`, ended as `outcome` says, and
    /// asked for `effects`.
    pub(super) fn closing(
        self,
        me: Seated,
        (path, depth): (&ActorPath, u32),
        why: Why,
        (outcome, effects): (&Result<(), Fault>, &[Effect]),
        turned: &mut Vec<Turned>,
    ) {
        if let Self::At(step) = self {
            let (ran, handed, outcome, path) = (Ran::Closing, Handed::Closing(why), outcome.clone(), path.clone());
            let relied = relied(effects);
            turned.push(Turned { actor: me, path, step, depth, ran, handed, outcome, relied });
        }
    }
}

/// What `effects` asked that a guest be relied on for, each with the guest, in the order asked (ADR-0054).
fn relied(effects: &[Effect]) -> Vec<(ActorId, Relying)> {
    let relied = effects.iter().filter_map(|effect| match effect.what() {
        What::Relied { on, relying } => Some((*on, *relying)),
        _ => None,
    });

    relied.collect()
}

impl Noted {
    /// Records the turn of `me`, at `path`, it was noted for, which ran as `ran`, ended as `outcome` says, and asked
    /// for `effects`.
    pub(super) fn finish(
        self,
        me: Seated,
        path: &ActorPath,
        ran: Ran,
        (outcome, effects): (&Result<(), Fault>, &[Effect]),
        turned: &mut Vec<Turned>,
    ) {
        if let Self::Recorded { step, depth, handed } = self {
            let (path, outcome, relied) = (path.clone(), outcome.clone(), relied(effects));
            turned.push(Turned { actor: me, path, step, depth, ran, handed, outcome, relied });
        }
    }
}

/// What the engine asked of its host's jobs for an actor, as it recorded it: nothing is sent or counted for it, so the
/// engine asks the same whether it records or not (ADR-0018, ADR-0036).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Jobbed {
    /// It handed the host the job `id`, of the kind `kind`, to run.
    Started { id: JobId, kind: KindId },
    /// It asked the host to stop the job `id`, which it had handed out.
    Stopped(JobId),
}

/// Why a reply from the outside was not sent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Unsent {
    /// It does not encode.
    Unwritten(EncodeError),
    /// The asker waits on an answer of the kind `wanted`.
    OtherAnswer { wanted: KindId, found: KindId },
}

impl Engine {
    /// Seats the outside without enabling per-turn recording, returning its seat and host-readable inbox.
    pub fn seat_outside_quiet(&mut self) -> Result<(Seated, OutsideInbox), Refused> {
        let (seated, arrivals) = self.seat_outside_raw()?;

        Ok((seated, OutsideInbox(arrivals)))
    }

    /// Seats the outside, and answers with who it is and the queue what it takes goes onto, and records every turn from
    /// now on. What the outside takes keeps the pins its bytes hold until the host lets it go; a turn record keeps none.
    pub fn seat_outside(&mut self) -> Result<(Seated, Arc<SegQueue<Arrival>>), Refused> {
        self.recording = true;
        self.seat_outside_raw()
    }

    fn seat_outside_raw(&mut self) -> Result<(Seated, Arc<SegQueue<Arrival>>), Refused> {
        let arrivals = Arc::new(SegQueue::new());
        let taking = Taking { arrivals: Arc::clone(&arrivals), limit: self.read_limit };
        let segment = PathSegment::new(Outside::NAME, &());
        let declared = &DECLARED;
        self.add_root_made(&segment, Code::Linked(declared), Vec::new(), |_, _, _, _, _, _| Ok(Box::new(taking)))?;
        let root_path = ActorPath::from_root(&segment);
        let seated = table::reach(&self.table, self.table.resolve_concrete(&root_path), &root_path, declared.key());

        Ok((seated, arrivals))
    }

    /// Records the turns of every step from now on, without seating the outside: for a test of the engine's mechanics,
    /// whose seats are its own to place.
    pub fn record_turns(&mut self) {
        self.recording = true;
    }

    /// Records what it asks of its host's jobs from now on, apart from its turns: for a test of how the engine hands out
    /// and stops jobs.
    pub fn record_jobs(&mut self) {
        self.recording_jobs = true;
    }

    /// Notes `jobbed`, when the engine records its jobs.
    pub(super) fn note_job(&mut self, jobbed: Jobbed) {
        if self.recording_jobs {
            self.jobbed.push(jobbed);
        }
    }

    /// Takes what the engine asked of its host's jobs, in order, since this was last asked: recorded from when it
    /// records its jobs (ADR-0036).
    pub fn take_jobbed(&mut self) -> Vec<Jobbed> {
        mem::take(&mut self.jobbed)
    }

    /// How many of the jobs it handed out the host holds the finish of: those neither answered nor dropped, as of now.
    #[must_use]
    pub fn jobs_in_flight(&self) -> usize {
        Arc::strong_count(&self.in_flight) - 1
    }

    /// How many pieces of mail the actor `seated` names has sent, as of the last step.
    #[must_use]
    pub fn sent(&self, seated: Seated) -> u64 {
        self.lives.shard(seated.seat.number()).life(seated).map_or(0, Life::sent)
    }

    /// Takes the turns recorded since this was last asked, each part's in the order they ran, the parts in order.
    pub fn take_turned(&mut self) -> Vec<Turned> {
        let mut turned = mem::take(&mut self.turned);
        turned.sort_by_key(|turn| (turn.step, self.part(turn.actor.seat)));

        turned
    }

    /// Takes the asks whether to move onto a kind's head recorded since this was last asked: each actor's in the order
    /// it was asked (ADR-0054).
    pub fn take_asked_to_move(&mut self) -> Vec<AskedToMove> {
        mem::take(&mut self.asked_to_move)
    }

    /// How many resources the actor `seated` names holds, its own or arriving for it, as of the last step: none when
    /// it has ended (ADR-0010). A blocking actor's own are counted while it is home between its turns, as they go with
    /// a turn in flight (ADR-0072).
    #[must_use]
    pub fn resources(&self, seated: Seated) -> usize {
        let Some(held) = self.actors[self.part(seated.seat)].get(seated) else {
            return 0;
        };
        let resident = match &held.actor {
            Holding::Here(actor) => {
                let actor: &dyn Any = actor.as_ref();
                actor.downcast_ref::<super::blocking::Relay>().map_or(0, super::blocking::Relay::resident_resources)
            }
            Holding::Away => 0,
        };

        held.keeping.count() + resident
    }

    /// What the pool of the buffers the actor `seated` names keeps has done since it was made, as of the last step:
    /// nothing when it has ended (ADR-0042). A blocking actor's own is read while it is home between its turns, as it
    /// goes with a turn in flight (ADR-0072), and a guest's code keeps a pool of its own in its memory, which is not
    /// read here (ADR-0062).
    #[must_use]
    pub fn pool_stats(&self, seated: Seated) -> PoolStats {
        let Some(held) = self.actors[self.part(seated.seat)].get(seated) else {
            return PoolStats::default();
        };
        let at_seat = held.keeping.pool_stats();
        let Holding::Here(actor) = &held.actor else {
            return at_seat;
        };
        let actor: &dyn Any = actor.as_ref();
        let resident = actor.downcast_ref::<super::blocking::Relay>().map(super::blocking::Relay::resident_pool_stats);

        at_seat.plus(resident.unwrap_or_default())
    }

    /// The state of the actor `seated` names, as of the last step, when one of type `T` sits there and its code is here:
    /// a blocking actor's when it is home between its turns (ADR-0072).
    #[must_use]
    pub fn state<T: 'static>(&self, seated: Seated) -> Option<&T> {
        let held = self.actors[self.part(seated.seat)].get(seated)?;
        let Holding::Here(actor) = &held.actor else {
            return None;
        };
        let actor: &dyn Any = actor.as_ref();
        if let Some(relay) = actor.downcast_ref::<super::blocking::Relay>() {
            return relay.resident();
        }

        actor.downcast_ref()
    }

    /// Sends `mail` from the outside `by` to `to`, tied as `tie` says of its count, the root of a chain of its own, and
    /// answers with its count. It is read in the next step, as what is brought is (ADR-0010, ADR-0012).
    pub fn send_outside<K: Kind + Encode<Actors>>(
        &mut self,
        by: Seated,
        to: Seated,
        mail: &K,
        tie: impl FnOnce(u64) -> Tie,
    ) -> Result<u64, EncodeError> {
        let parity = parity(self.step);
        let mut arena = self.arena(parity, ROOTS, 0);
        let bytes = arena.write_mail(mail);
        self.arenas[parity][ROOTS] = arena;
        let bytes = bytes?;
        let count = self.sent(by) + 1;
        self.lives.fold_records([lives::sent(by, count)], &[]);
        // The outside states no deadline (ADR-0041).
        let (sent_as, kind) = (self.sent_as(by), KindId::of::<K>());
        let mailed = Mailed { by, sent_as, to, count, kind, bytes, tie: tie(count), due: Due::Never };
        self.fold_brought(vec![mailed], Vec::new(), parity, |mailed| MailId {
            sender: mailed.by.id,
            count: mailed.count,
        });

        Ok(count)
    }

    /// Asks `mail` of `to` from the outside `by`, to be answered with a kind `answer` names, and answers with the
    /// request's count: filed beside the outside, as a turn's ask is (ADR-0017).
    pub fn ask_outside<K: Kind + Encode<Actors>>(
        &mut self,
        by: Seated,
        to: Seated,
        mail: &K,
        answer: KindId,
    ) -> Result<u64, EncodeError> {
        let count = self.send_outside(by, to, mail, Tie::asks)?;
        let part = self.part(by.seat);
        if let Some(held) = self.actors[part].get_mut(by) {
            let asking = Asking { count, answer, context: Written::default(), lent: Vec::new(), due: Due::Never };
            held.waiting.file(by, iter::once(Awaited::Request(asking)), &mut Vec::new());
        }

        Ok(count)
    }

    /// Answers the debt `owed` of the outside with `mail`: refused when its asker waits on another kind.
    pub fn answer_outside<K: Kind + Encode<Actors>>(&mut self, owed: Owed, mail: &K) -> Result<(), Unsent> {
        let found = KindId::of::<K>();
        let asker = self.actors[self.part(owed.asker.seat)].get(owed.asker);
        if let Some(wanted) = asker.and_then(|held| held.waiting.answer_of(owed.request))
            && wanted != found
        {
            return Err(Unsent::OtherAnswer { wanted, found });
        }
        self.send_outside(owed.holder, owed.asker, mail, |_| Tie::answers(owed.request)).map_err(Unsent::Unwritten)?;
        self.forgive(owed);

        Ok(())
    }

    /// Says to the asker of the debt `owed` of the outside what the engine would say of a request it never answered.
    pub fn unanswered_outside(&mut self, owed: Owed, why: Unanswered) -> Result<(), EncodeError> {
        self.send_outside(owed.holder, owed.asker, &why, |_| Tie::unanswered(owed.request))?;
        self.forgive(owed);

        Ok(())
    }

    /// Lets go of the debt `owed` of the outside, which has been said what became of it.
    fn forgive(&mut self, owed: Owed) {
        let part = self.part(owed.holder.seat);
        if let Some(held) = self.actors[part].get_mut(owed.holder) {
            // The one thing that holds it is what the host holds.
            let _ = held.debts.change(owed, -1);
        }
    }
}
