//! Running one worker's share of a step: turns, closing turns, and fused hops (ADR-0011, ADR-0013).

mod closing;
mod hop;
mod turns;

use super::ask::{self, Waiting};
use super::costs::Tally;
use super::debts::Debts;
use super::due::Expiring;
use super::fuse::{Fusing, Hand, Hop, Stepped};
use super::plan::Share;
use super::route::Lists;
use super::since::{Sees, Since};
use super::{Done, Reading, Room, SLICE_EVERY, Seating, Work};
use crate::{ByActor, Clock, Context, Envelope, Tying, lives};
use aethereal_actor::{
    Asked, Buffers, Carried, DeclaredRef, Effect, Fault, Gift, Giver, How, Mailed, SeatNumber, Seated, Seats, Tie,
    Tied, What, Why, holders, pins,
};
use aethereal_data::{ActorId, ActorPath};
use std::mem;

impl Reading<'_> {
    /// What actors read from the engine while running a turn or hop, with the step's stood actors and `sees`.
    pub(super) fn since<'b>(
        &'b self,
        stood: &'b ByActor<(ActorPath, SeatNumber, DeclaredRef)>,
        sees: Sees<'b>,
    ) -> Since<'b> {
        Since {
            table: self.table,
            stood,
            sees,
            blobs: self.blobs,
            now: self.now,
            wall_time: self.wall_time,
            cycle: self.cycle,
            log: self.log,
            stats: self.stats,
            flight: self.flight,
            heads: self.heads,
        }
    }

    /// Runs a worker's share of a step: in each of its parts, one turn for each item an actor there was handed, and
    /// each closing turn to run, timing each turn by `clock`.
    ///
    /// An actor that closes or fails handles nothing more, so what it was handed behind that turn is dropped.
    pub fn run(&self, share: Share, clock: &impl Clock) -> Done {
        let Share { mut parcels, arena, puts, mut lists } = share;
        let mut tally = mem::take(&mut lists.tally);
        // One list of what turns ask for, over the share: each turn adds to it, and its effects are routed out of it
        // as it finishes.
        let mut asked =
            Asked::continuing(mem::take(&mut lists.buffers), arena, Seats::default(), puts, self.most_kept_bytes);
        pins::open(self.engine, mem::take(&mut lists.pins));
        for parcel in &mut parcels {
            self.run_part(parcel.room(), clock, &mut tally, &mut asked, &mut lists);
        }
        let (buffers, _, arena, _, puts) = asked.into_parts();
        lists.buffers = buffers;
        lists.tally = tally;
        lists.pins = pins::close();

        Done { lists, arena, puts, parcels }
    }

    /// Runs one part: hands out what has arrived, then runs every actor with items, in the order of the seats, and
    /// every actor whose closing turn is to run. Items for an actor that is not live are never handed to it: one
    /// never made, one gone, or one that has ended, which runs its closing turn instead.
    pub(super) fn run_part(
        &self,
        mut room: Room<'_>,
        clock: &impl Clock,
        tally: &mut Tally,
        asked: &mut Asked,
        lists: &mut Lists,
    ) {
        lists.fusing.begin(self.hops);
        holders::open(mem::take(&mut lists.holders));
        mem::swap(asked.seats_mut(), room.seats);
        let mut runs = mem::take(&mut lists.runs);
        room.streams.hand(&mut runs);
        for run in &runs {
            let me = Seated { id: ActorId::new(run.bits), seat: SeatNumber::new(run.seat) };
            let is_live = room.lives.life(me).is_some_and(lives::Life::is_live);
            if is_live {
                self.turns(&mut room, me, Work::Items(*run), clock, tally, asked, lists);
            } else {
                lists.unhanded_all(asked, me, room.streams.items(run));
            }
        }
        runs.clear();
        lists.runs = runs;

        for me in room.lives.take_ended() {
            self.turns(&mut room, me, Work::Closing, clock, tally, asked, lists);
        }

        // Every item that was waiting has run, so a hop overtakes nothing its sender sent in an earlier step. The hops
        // run in the order they were made, so two from one sender to one receiver are handled in the order sent.
        while let Some(hop) = lists.fusing.next() {
            // A hop to an actor that was cut off in the step would overtake what it carries, so it is carried
            // after that.
            if lists.fusing.carries(hop.to.id) {
                let Hop { to, from, ref sent_as, count, root, depth, kind, tie, due, .. } = hop;
                let tying = Tying::of(tie, due);
                let envelope = |bytes| Envelope {
                    sender_seat: from.seat,
                    sent_as: sent_as.clone(),
                    root,
                    depth,
                    kind,
                    bytes,
                    tying,
                };
                room.streams.carry_hop(
                    to,
                    (from.id.bits(), count),
                    envelope,
                    lists.fusing.bytes(&hop),
                    (asked.arena(), hop.sent),
                );
                continue;
            }
            self.hop(&mut room, &hop, clock, tally, asked, lists);
        }
        // What each actor kept as the part ran sent is noted once, however many turns it took.
        for (me, stepped) in lists.fusing.kept() {
            let was = room.lives.life(me).map_or(0, lives::Life::sent);
            if stepped.sent > was {
                let (key, record) = lives::sent(me, stepped.sent);
                lists.routes.lives.put(key, record);
            }
        }
        mem::swap(asked.seats_mut(), room.seats);
        let mut changes = holders::close();
        // Most parts hold nothing.
        if !changes.is_empty() {
            lists.let_go(asked, room.actors, &mut changes);
        }
        lists.holders = changes;
    }
}

/// What a turn ran for: an item that was waiting as the step began, or a hop made in the step (ADR-0013).
#[derive(Clone, Copy)]
enum Origin {
    Waiting,
    /// A hop of the run numbered so in its part's step.
    Hop(usize),
}

/// What becomes of the first send of a turn, by an actor that has done `stepped` in the step, to `to`, while its
/// part may still fuse: it is fused when `to` sits in the part, in `seating`, live in `lives` and not ended in the
/// step nor cut off at its slice, and its sender has sent no mail as mail into its part in the step (ADR-0013). What `to` is decides first, so
/// a send the spill rule held back is one that could have been fused without it.
///
/// Each rule is looked at only once the ones before it have passed, so a send to another part costs no lookup of
/// what was done in the step.
fn hand(to: Seated, stepped: Stepped, seating: &Seating, lives: &lives::Shard, fusing: &Fusing) -> Hand {
    let was_stood = !fusing.stood.is_empty() && fusing.stood.contains_key(&to.id.bits());
    if was_stood {
        return Hand::Unseated;
    }
    let is_seated = seating.seated.get(to).is_some();
    if !is_seated {
        return Hand::Elsewhere;
    }
    let is_live = lives.life(to).is_some_and(lives::Life::is_live);
    let is_over = !is_live || fusing.stepped(to, 0).ended;
    if is_over {
        return Hand::Ended;
    }

    if stepped.spilled || fusing.carries(to.id) {
        Hand::Spilled
    } else {
        Hand::Fuse
    }
}

/// Settles what the turn of the actor `me` leaves of requests: it handled mail tied as `tie` from `source`, at
/// `chain`, having sent `sent` pieces of mail before it, and ended as `outcome` says. What it held and answered is
/// filed in `debts`, the request it handled is answered for it when it did not answer it, the context of the answer
/// it handled is let go of from `waiting`, and what it asked is filed there, each with a deadline added to `expiring`
/// (ADR-0017, ADR-0041). Out of the loop of turns, which most turns leave nothing of requests to.
#[cold]
#[inline(never)]
fn tied(
    me: Seated,
    (source, tie, chain, sent): (Seated, Tie, Context, u64),
    (waiting, debts, expiring): (&mut Waiting, &mut Debts, &mut Vec<Expiring>),
    asked: &mut Asked,
    outcome: &mut Result<(), Fault>,
) {
    if asked.has_owes() {
        debts.settle(me, (source, tie, chain, sent), asked, outcome);
    } else if !tie.is_tell() {
        ask::owed(me, source, tie, outcome, sent, asked);
    }
    waiting.settle(me, tie, asked, outcome, expiring);
}

/// Whether `mailed` is mail the actor `me` sent.
fn is_send_by(mailed: &Mailed, me: Seated) -> bool {
    mailed.by.id == me.id
}

/// Whether `mailed` is mail the actor `me` sent to an actor seated in `seating`, its own part.
fn send_into(mailed: &Mailed, me: Seated, seating: &Seating) -> bool {
    let is_own = mailed.by.id == me.id;

    is_own && seating.seated.get(mailed.to).is_some()
}

/// Drops all the turn of the actor `me` names asked for but the lines it logged and the failures of other actors its
/// host reported, which only a hosted turn whose instance trapped writes: what is kept of a turn that failed
/// (ADR-0009, ADR-0015). What it gave goes with no mail, so it is dropped as its log records, and what the children
/// it stood up gave is dropped with them, since they were never live (ADR-0010).
pub(super) fn keep_lines(buffers: &mut Buffers, me: Seated) {
    // What the engine says of the request the turn handled is the engine's, and is sent (ADR-0017).
    buffers.mailed.retain(|mailed| matches!(mailed.tie.read(), Tied::Unanswered(_)));
    buffers.effects.retain(|effect| is_kept_on_failure(effect, me));
    buffers.gifts.retain(|gift| gift.by == Giver::Actor(me));
    // A turn that fails runs no job, and cancels none (ADR-0018): what it gave a job is dropped as what it gave mail is.
    for job in buffers.jobs.drain(..) {
        let is_mine = job.by == me;
        if is_mine {
            buffers.gifts.extend(job.given.into_iter().map(|kept| Gift::loose(me, kept)));
        }
    }
    buffers.cancelled.clear();
    for gift in &mut buffers.gifts {
        gift.on = Carried::Nowhere;
    }
}

/// Whether `effect`, asked in a turn of `me` that failed, is kept: the failure of an actor other than `me` that its host
/// reported, or a reliance `me` took, which it holds until its end lets go of it (ADR-0054).
fn is_kept_on_failure(effect: &Effect, me: Seated) -> bool {
    let is_own = effect.by() == me.id;
    match effect.what() {
        What::Failed(_) => !is_own,
        What::Relied { .. } | What::Holding { .. } => is_own,
        _ => false,
    }
}

/// How the actor `id` stands for ends, when `effect` is that actor's own ending.
pub(super) fn ending(effect: &Effect, id: ActorId) -> Option<How> {
    let is_own = effect.by() == id;
    match effect.what() {
        What::Close if is_own => Some(How::Closed),
        What::Failed(fault) if is_own => Some(How::Failed(fault.clone())),
        _ => None,
    }
}

/// Why a closing turn runs, for an actor that ended `how`.
const fn why(how: &How) -> Why {
    match how {
        How::Failed(_) => Why::Faulted,
        How::Closed | How::Earlier => Why::Closed,
    }
}

/// How far one actor has gone into its slice of a step: how many turns it has taken, and when its slice began.
struct Slice {
    /// The most nanoseconds its turns take: none past `u64::MAX`, which keeps it to no slice.
    nanos: u64,
    taken: u32,
    began: u64,
}

impl Slice {
    /// An actor's slice of `nanos` nanoseconds, before it has taken a turn.
    const fn new(nanos: u64) -> Self {
        Self { nanos, taken: 0, began: 0 }
    }

    /// Counts a turn taken, and answers whether the actor has run past its slice. The clock is read every
    /// [`SLICE_EVERY`] turns, at the end of a batch, and the slice timed from the first read, so an actor with few
    /// items reads it never.
    fn is_spent(&mut self, clock: &impl Clock) -> bool {
        self.taken += 1;
        let is_kept = self.nanos != u64::MAX;
        let is_checked = is_kept && self.taken.is_multiple_of(SLICE_EVERY);
        if !is_checked {
            return false;
        }
        let now = clock.nanos();
        if self.taken == SLICE_EVERY {
            self.began = now;
        }

        now.saturating_sub(self.began) >= self.nanos
    }
}
