//! Blocking actors: the shard of the engine that hands their turns to its host's crew, apart from the steps, and
//! brings each back between steps to fold into the step it lands in (ADR-0072).
//!
//! A blocking actor's seat holds a [`Relay`] in place of the actor, so the steps run it as any other: its mail,
//! asks, answers, watches, and generations go through the views unchanged, and a sync actor's turn pays nothing for
//! there being blocking actors at all.

mod cancel;
mod fair;
mod relay;
mod snapshot;
#[cfg(test)]
mod tests;
mod work;

pub use cancel::CancelToken;
pub use relay::DeadlinePassed;
pub(in crate::engine) use relay::Relay;
pub use work::BlockingWork;

use super::wake::Bell;
use super::{Engine, Holding, ROOTS, parity};
use crate::lives;
use aethereal_actor::{
    Due, Guests, InFlightBlocking, Instances, Links, MailId, Mailed, Puts, Seated, Tie, Time, WaitingAsk, pins,
};
use aethereal_data::{ActorPath, KindId, Plain};
use crossbeam_queue::SegQueue;
use fair::FairQueue;
use std::any::Any;
use std::collections::VecDeque;
use std::mem;
use std::sync::Arc;
use work::{BlockingDone, Leaving};

/// The most items one blocking actor queues behind its turn in flight: what arrives past them is dropped, and a
/// request among them answered as unreplied, so a stuck actor holds a bounded share of the engine (ADR-0072).
pub const MOST_BLOCKING_INBOX: usize = 256;

/// What runs blocking actors' turns, which each host implements: its shared crew of threads natively, or inline
/// between steps where there is one thread (ADR-0072).
pub trait BlockingRunner: Send + Sync {
    /// Runs `work`, handed first to a thread of the cache group numbered `near`, where the actor's last turn ran, and
    /// to any other when none of those is free (ADR-0011). It calls [`BlockingWork::run`] once, on whatever thread.
    fn run(&self, work: BlockingWork, near: usize);

    /// Base worker concurrency of this runner, when bounded by a thread crew (ADR-0072).
    ///
    /// Returning `None` (the default, for inline or test runners) dispatches every queued turn without engine-side
    /// concurrency throttling.
    fn concurrency(&self) -> Option<usize> {
        None
    }

    /// Runs `work` on a guarded elastic overflow worker when all base workers are occupied by other actor kinds
    /// (ADR-0072). Defaults to [`Self::run`].
    fn run_overflow(&self, work: BlockingWork, near: usize) {
        self.run(work, near);
    }
}

/// Runs each blocking turn inline, as the engine hands it out between steps: for a host with one thread, as a browser's
/// is, where the turn holds up the steps while it runs (ADR-0001, ADR-0072).
pub struct InlineBlocking;

impl BlockingRunner for InlineBlocking {
    fn run(&self, work: BlockingWork, _: usize) {
        work.run(0);
    }
}

/// The engine's word to a blocking actor's stand-in that its turn is back, to fold in: mail from the actor to itself,
/// which its code is never handed (ADR-0072).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.engine.blocking_landed")]
pub(super) struct BlockingLanded;

/// The engine's word to a blocking actor's stand-in that its turn has run past its type's deadline: mail from the
/// actor to itself, which its code is never handed (ADR-0072).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.engine.blocking_expired")]
pub(super) struct BlockingExpired;

/// What the stand-ins in blocking actors' seats, the engine, and the threads that run blocking turns share: the turns
/// that left in a step, those that have run, and the puts their actors handed back, each a queue no one waits on.
pub(in crate::engine) struct BlockingShard {
    /// The turns that left their seats in a step, for the engine to hand out once it has applied it.
    leaving: SegQueue<Leaving>,
    /// The turns that have run, pushed by whatever ran them, to bring in at the next bring.
    done: SegQueue<Box<BlockingDone>>,
    /// The puts blocking turns wrote their blobs through, emptied as each turn was folded, for the next turn to take.
    puts: SegQueue<Puts>,
    /// What wakes the host once a turn has run (ADR-0018).
    bell: Bell,
    /// What each blocking actor's own instances carry, as each part's do: the engine's guests' code, the native types it
    /// keeps, and its read limit (ADR-0015).
    carried: Carried,
}

/// What the instances of a blocking actor carry, as each part's do (ADR-0015).
pub(in crate::engine) struct Carried {
    pub(in crate::engine) guests: Arc<dyn Guests>,
    pub(in crate::engine) links: Arc<Links>,
    pub(in crate::engine) read_limit: usize,
}

impl BlockingShard {
    /// A turn leaving its seat in a step.
    fn leave(&self, leaving: Leaving) {
        self.leaving.push(leaving);
    }

    /// A turn that has run: pushed for the next bring, and the host woken.
    fn finish(&self, done: BlockingDone) {
        self.done.push(Box::new(done));
        self.bell.ring();
    }

    /// Puts a blocking turn wrote through, emptied, for another to take.
    fn give_back(&self, puts: Puts) {
        self.puts.push(puts);
    }

    /// Instances of a blocking actor's own, with nothing loaded yet: what its code runs in from turn to turn, apart
    /// from every part's (ADR-0015, ADR-0072).
    fn instances(&self) -> Instances {
        let Carried { guests, links, read_limit } = &self.carried;

        Instances::new(Arc::clone(guests), Arc::clone(links), *read_limit)
    }
}

/// The engine's blocking shard: what its stand-ins share, what runs their turns, and the turns in flight (ADR-0072).
pub(super) struct Blocking {
    shard: Arc<BlockingShard>,
    runner: Runner,
    /// Each turn handed out and not yet brought back, in the order handed out.
    flights: Vec<Flight>,
    /// Waiting turns ordered by virtual worker time (`vtime`) and guarded elastic overflow eligibility (ADR-0072).
    fair: FairQueue,
    /// Puts free for the next turn, each its own writer's, kept from turn to turn, so each blob it puts has an id no
    /// other has had.
    spare: Vec<Puts>,
    /// How many writers of blocking turns have been made.
    writers: usize,
}

/// What runs an engine's blocking turns.
enum Runner {
    /// Its harness, which runs each when a test pumps it, on the test's thread: until the host sets a runner.
    Pumped(VecDeque<BlockingWork>),
    /// What the host set.
    Made(Arc<dyn BlockingRunner>),
}

/// A blocking turn handed out, as the engine follows it.
struct Flight {
    me: Seated,
    kind: KindId,
    path: ActorPath,
    started_at: Time,
    dispatched_at: Time,
    deadline: Option<Time>,
    cancel: Arc<CancelToken>,
    is_overflow: bool,
}

/// The first writer of blocking turns: past every writer of the steps, which number one more than the workers.
const FIRST_WRITER: usize = 1 << 15;

/// The last writer of blocking turns: one before the writer jobs' blobs are numbered under.
const LAST_WRITER: usize = (1 << 16) - 2;

impl Blocking {
    /// A blocking shard that wakes the host through `bell`, whose turns wait for a test to pump them until the host
    /// sets a runner.
    pub(super) fn new(bell: Bell, carried: Carried) -> Self {
        let shard =
            BlockingShard { leaving: SegQueue::new(), done: SegQueue::new(), puts: SegQueue::new(), bell, carried };

        Self {
            shard: Arc::new(shard),
            runner: Runner::Pumped(VecDeque::new()),
            flights: Vec::new(),
            fair: FairQueue::default(),
            spare: Vec::new(),
            writers: 0,
        }
    }

    /// Drops any in-flight tracking entry for a terminated blocking actor (ADR-0075).
    pub(super) fn forget_flight(&mut self, actor: Seated) {
        self.flights.retain(|flight| flight.me != actor);
    }

    /// What its stand-ins hand their turns out through.
    pub(super) const fn shard(&self) -> &Arc<BlockingShard> {
        &self.shard
    }

    /// The same shard, whose blocking actors' instances carry `carried` from now on: set as the engine is made, before
    /// any actor, as each part's instances are (ADR-0015).
    pub(super) fn carry(&mut self, carried: Carried) {
        let bell = self.shard.bell.clone();
        let shard =
            BlockingShard { leaving: SegQueue::new(), done: SegQueue::new(), puts: SegQueue::new(), bell, carried };
        self.shard = Arc::new(shard);
    }

    /// The puts of a writer free for a blocking turn, in the engine numbered `engine`: none while every writer is in
    /// flight.
    fn take_puts(&mut self, engine: u32) -> Option<Puts> {
        while let Some(puts) = self.shard.puts.pop() {
            self.spare.push(puts);
        }
        if let Some(puts) = self.spare.pop() {
            return Some(puts);
        }
        let writer = FIRST_WRITER + self.writers;
        if writer > LAST_WRITER {
            return None;
        }
        self.writers += 1;

        Some(Puts::new(engine, writer, 0))
    }
}

impl Drop for Blocking {
    /// Asks every turn in flight to stop, as the engine goes: whatever they push after is dropped with the shard.
    fn drop(&mut self) {
        for flight in &self.flights {
            flight.cancel.cancel();
        }
    }
}

impl Engine {
    /// Runs this engine's blocking turns on `runner` from now on, and hands it those waiting for a pump (ADR-0072). A
    /// host sets it once, as it makes its runners; until it does, each waits for its harness to pump it.
    /// Whether a blocking turn has finished and waits in the shard feed for the next bring (ADR-0072).
    #[cfg(any(test, feature = "harness"))]
    #[must_use]
    pub(crate) fn has_finished_blocking(&self) -> bool {
        !self.blocking.shard.done.is_empty()
    }

    pub fn set_blocking(&mut self, runner: Arc<dyn BlockingRunner>) {
        let Runner::Pumped(pumped) = mem::replace(&mut self.blocking.runner, Runner::Made(runner)) else {
            return;
        };
        if let Runner::Made(runner) = &self.blocking.runner {
            // A pumped turn is the first its actor has run on the host's crew, so any group will do.
            for work in pumped {
                runner.run(work, 0);
            }
        }
    }

    /// Hands out blocking turns between steps using virtual-time fair scheduling and guarded elastic overflow
    /// (ADR-0072).
    pub(super) fn dispatch_blocking(&mut self) {
        let ready = self.blocking.shard.leaving.len();
        // Most steps send no blocking turn away.
        if ready == 0 && self.blocking.fair.is_empty() {
            return;
        }
        let now = self.now;
        for _ in 0..ready {
            if let Some(leaving) = self.blocking.shard.leaving.pop() {
                self.blocking.fair.push(leaving, &self.blocking.flights);
            }
        }

        let base_cap = match &self.blocking.runner {
            Runner::Pumped(_) => None,
            Runner::Made(runner) => runner.concurrency(),
        };

        // 1. Fill base crew slots in lowest-`vtime` order across waiting kinds.
        while !self.blocking.fair.is_empty() {
            if let Some(cap) = base_cap {
                let base_in_flight = self.blocking.flights.iter().filter(|flight| !flight.is_overflow).count();
                if base_in_flight >= cap {
                    break;
                }
            }
            let Some(leaving) = self.blocking.fair.pop_base(&self.blocking.flights, now) else {
                break;
            };
            if !self.launch_blocking(leaving, false, now) {
                return;
            }
        }

        // 2. When all base workers are busy, dispatch locked-out kinds (`in_flight == 0`) to guarded overflow slots
        // once base workers have stalled or the locked-out turn has waited past `STALL_THRESHOLD_NANOS`.
        if let Some(cap) = base_cap {
            while !self.blocking.fair.is_empty() {
                let overflow_in_flight = self.blocking.flights.iter().filter(|flight| flight.is_overflow).count();
                if overflow_in_flight >= cap {
                    break;
                }
                let Some(leaving) = self.blocking.fair.pop_guarded_overflow(&self.blocking.flights, now) else {
                    break;
                };
                if !self.launch_blocking(leaving, true, now) {
                    return;
                }
            }
        }

        self.arm();
    }

    /// Hands `leaving` to the blocking runner (base or overflow slot), returning `false` if no `Puts` writer is free.
    fn launch_blocking(&mut self, leaving: Leaving, is_overflow: bool, now: Time) -> bool {
        let Some(mut puts) = self.blocking.take_puts(self.number.0) else {
            self.blocking.fair.push_front(leaving);
            return false;
        };
        puts.give_room(self.blobs.room());
        self.blocking.fair.mark_dispatched(leaving.kind);
        self.blocking.flights.push(Flight {
            me: leaving.me,
            kind: leaving.kind,
            path: leaving.path.clone(),
            started_at: leaving.started_at,
            dispatched_at: now,
            deadline: leaving.deadline,
            cancel: Arc::clone(&leaving.cancel),
            is_overflow,
        });
        let near = leaving.near;
        let shard = Arc::clone(&self.blocking.shard);
        let work = BlockingWork::new(leaving, puts, (self.number.0, self.most_kept_bytes), shard);
        match &mut self.blocking.runner {
            Runner::Pumped(pumped) => pumped.push_back(work),
            Runner::Made(runner) if is_overflow => runner.run_overflow(work, near),
            Runner::Made(runner) => runner.run(work, near),
        }

        true
    }

    /// Brings in each blocking turn that ran before this bring began, between steps: handed to its actor's stand-in,
    /// with mail from the actor to itself for the stand-in to fold it in, in the next step, as a turn of its own
    /// (ADR-0072). A turn whose actor has gone, or that ran past its deadline, is dropped, and what it changed of the
    /// pins on blobs noted as a job's is.
    pub(super) fn bring_blocking(&mut self) {
        let ready = self.blocking.shard.done.len();
        // Most brings find no blocking turn back.
        if ready == 0 {
            return;
        }
        let parity = parity(self.step);
        let mut arena = self.arena(parity, ROOTS, 0);
        let mut mailed = Vec::new();
        let shard = Arc::clone(&self.blocking.shard);
        for done in (0..ready).map_while(|_| shard.done.pop()) {
            let me = done.me;
            if let Some(pos) = self.blocking.flights.iter().position(|flight| flight.me == me) {
                let flight = self.blocking.flights.remove(pos);
                let elapsed =
                    done.elapsed_nanos.unwrap_or_else(|| self.now.nanos().saturating_sub(flight.dispatched_at.nanos()));
                self.blocking.fair.charge(flight.kind, elapsed);
            }
            let Some(sent) = self.lives.shard(me.seat.number()).life(me).map(|life| life.sent() + 1) else {
                self.orphan(done);
                continue;
            };
            let Some(relay) = self.relay_mut(me) else {
                self.orphan(done);
                continue;
            };
            if let Err(done) = relay.bring_back(done) {
                self.orphan(done);
                continue;
            }
            let Ok(bytes) = arena.write_mail(&BlockingLanded) else {
                unreachable!("the word that a turn is back holds nothing, and refers to nothing");
            };
            self.lives.fold_records([lives::sent(me, sent)], &[]);
            let sent_as = self.sent_as(me);
            let kind = KindId::of::<BlockingLanded>();
            let (tie, due) = (Tie::TELL, Due::Never);
            mailed.push(Mailed { by: me, sent_as, to: me, count: sent, kind, bytes, tie, due });
        }
        self.arenas[parity][ROOTS] = arena;
        // Each is the first of its chain: what its turn sends goes on from there.
        self.fold_brought(mailed, Vec::new(), parity, |mailed| MailId { sender: mailed.by.id, count: mailed.count });
        self.dispatch_blocking();
    }

    /// Drops `done`, a blocking turn no stand-in takes back, noting what it changed of the pins on blobs as a job's
    /// changes are, and giving back the puts it wrote through.
    fn orphan(&mut self, done: Box<BlockingDone>) {
        let BlockingDone { resident, landing, .. } = *done;
        let (changes, puts) = landing.into_leftovers();
        for change in changes {
            self.job_pins.push(change);
        }
        self.blocking.spare.push(puts);
        // The actor's state may hold pins too, let go of here.
        let ((), changes) = pins::apart(self.number.0, || drop(resident));
        for change in changes {
            self.job_pins.push(change);
        }
    }

    /// The stand-in in the seat of the blocking actor `me`, between steps.
    fn relay_mut(&mut self, me: Seated) -> Option<&mut Relay> {
        let part = self.part(me.seat);
        let Holding::Here(actor) = &mut self.actors[part].get_mut(me)?.actor else {
            return None;
        };
        let actor: &mut dyn Any = actor.as_mut();

        actor.downcast_mut()
    }

    /// The stand-in in the seat of the blocking actor `me`, between steps.
    pub(super) fn relay(&self, me: Seated) -> Option<&Relay> {
        let Holding::Here(actor) = &self.actors[self.part(me.seat)].get(me)?.actor else {
            return None;
        };
        let actor: &dyn Any = actor.as_ref();

        actor.downcast_ref()
    }

    /// The earliest deadline or guarded overflow wake of a blocking turn, for the engine to arm its wake (ADR-0072).
    pub(super) fn earliest_blocking(&self) -> Option<Time> {
        let deadline = self.blocking.flights.iter().filter_map(|flight| flight.deadline).min();
        let overflow = match &self.blocking.runner {
            Runner::Pumped(_) => None,
            Runner::Made(runner) => runner
                .concurrency()
                .and_then(|cap| self.blocking.fair.earliest_overflow_wake(&self.blocking.flights, cap)),
        };

        match (deadline, overflow) {
            (Some(left), Some(right)) => Some(left.min(right)),
            (Some(at), None) | (None, Some(at)) => Some(at),
            (None, None) => None,
        }
    }

    /// Asks each blocking turn in flight whose deadline has come by `now` to stop, ending its actor with
    /// [`DeadlinePassed`], and dispatches any locked-out waiting kind whose overflow stall threshold has come
    /// (ADR-0072).
    pub(super) fn expire_blocking(&mut self, now: Time) {
        let has_deadline = self.blocking.flights.iter().any(|flight| flight.deadline.is_some_and(|at| at <= now));
        if has_deadline {
            let parity = parity(self.step);
            let mut arena = self.arena(parity, ROOTS, 0);
            let mut mailed = Vec::new();
            let (expired, flights) = mem::take(&mut self.blocking.flights)
                .into_iter()
                .partition(|flight| flight.deadline.is_some_and(|at| at <= now));
            self.blocking.flights = flights;
            let expired: Vec<Flight> = expired;
            for Flight { me, kind, dispatched_at, cancel, .. } in expired {
                self.blocking.fair.charge(kind, now.nanos().saturating_sub(dispatched_at.nanos()));
                cancel.cancel();
                let Some(sent) = self.lives.shard(me.seat.number()).life(me).map(|life| life.sent() + 1) else {
                    continue;
                };
                let Ok(bytes) = arena.write_mail(&BlockingExpired) else {
                    unreachable!("the word that a turn ran past its deadline holds nothing, and refers to nothing");
                };
                self.lives.fold_records([lives::sent(me, sent)], &[]);
                let sent_as = self.sent_as(me);
                let kind = KindId::of::<BlockingExpired>();
                let (tie, due) = (Tie::TELL, Due::Never);
                mailed.push(Mailed { by: me, sent_as, to: me, count: sent, kind, bytes, tie, due });
            }
            self.arenas[parity][ROOTS] = arena;
            self.fold_brought(mailed, Vec::new(), parity, |mailed| MailId {
                sender: mailed.by.id,
                count: mailed.count,
            });
        }

        if !self.blocking.fair.is_empty() {
            // Ensure `dispatch_blocking` sees `now` when called from `plan()` before `self.now` is updated.
            let prev = self.now;
            if now > self.now {
                self.now = now;
            }
            self.dispatch_blocking();
            self.now = prev;
        }
    }

    /// Each blocking turn in flight, between steps, in the order handed out (ADR-0072).
    #[must_use]
    pub fn blocking_in_flight(&self) -> Vec<InFlightBlocking> {
        self.blocking
            .flights
            .iter()
            .map(|flight| InFlightBlocking {
                actor: flight.path.clone(),
                seat: flight.me,
                started_at: flight.started_at,
                elapsed_nanos: self.now.nanos().saturating_sub(flight.started_at.nanos()),
                deadline: flight.deadline,
                inbox_depth: self.relay(flight.me).map_or(0, Relay::inbox_depth),
                cancelled: flight.cancel.is_cancelled(),
            })
            .collect()
    }

    /// Each request an actor holds that its asker waits on, between steps: the edges of the graph of who waits on whom,
    /// for a tool or a test to find where a stall began (ADR-0017, ADR-0072). A blocking actor holds each request it
    /// is asked from the step it arrives in, whether its turn of it is in flight or queued.
    #[must_use]
    pub fn waiting_asks(&self) -> Vec<WaitingAsk> {
        let mut edges = Vec::new();
        for (part, actors) in self.actors.iter().enumerate() {
            for (held_by, held) in actors.seated(part) {
                let Some(target) = self.table.name(held_by.id) else {
                    continue;
                };
                for debt in held.debts.each() {
                    let Some(asker) = self.table.name(debt.asker.id) else {
                        continue;
                    };
                    edges.push(WaitingAsk { asker, target: target.clone(), request: debt.request, held_by });
                }
            }
        }
        edges.sort_by_key(|edge| (edge.held_by.id.bits(), edge.request));

        edges
    }

    /// How many blocking turns wait for the harness to pump them: none once the host has set a runner.
    #[must_use]
    pub fn blocking_queued(&self) -> usize {
        match &self.blocking.runner {
            Runner::Pumped(pumped) => pumped.len(),
            Runner::Made(_) => 0,
        }
    }

    /// Runs the first blocking turn waiting for a pump on this thread, between steps, for it to be brought in at the
    /// next bring: answers whether there was one (ADR-0072).
    pub fn pump_one_blocking(&mut self) -> bool {
        let Runner::Pumped(pumped) = &mut self.blocking.runner else {
            return false;
        };
        let Some(work) = pumped.pop_front() else {
            return false;
        };
        work.run(0);

        true
    }

    /// Runs every blocking turn waiting for a pump on this thread, in the order handed out, and answers with how many
    /// ran: those they send away in turn wait for the next pump, once the steps have folded them in.
    pub fn pump_blocking(&mut self) -> usize {
        let mut ran = 0;
        while self.pump_one_blocking() {
            ran += 1;
        }

        ran
    }
}
