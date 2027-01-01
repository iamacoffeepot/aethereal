//! Planning a step and running a single-threaded step end to end.

use super::super::birth::Births;
use super::super::costs::toward;
use super::super::fold;
use super::super::gift::Gifts;
#[cfg(any(test, feature = "harness"))]
use super::super::outside;
use super::super::plan::{self, Plan, Share, Split, Whole, Workers};
use super::super::route::{Lists, Routes};
use super::super::{Engine, Parcel, ROOTS, Reading, Room, SLICE_SPLITS, Seating, parity};
use crate::watch::Notice;
use crate::{BySeat, Clock, Part};
use aethereal_actor::{Arena, Asked, Puts, Seats, Time, WallTime, pins};
use std::mem;
use std::num::NonZeroUsize;

impl Engine {
    /// Runs one step on the thread that calls it: plans it for one worker, runs it where its parts lie, and applies
    /// what it left (ADR-0011).
    ///
    /// # Panics
    ///
    /// Panics when a turn makes an actor under an id the table already holds (ADR-0008).
    pub fn step(&mut self, now: Time, wall_time: WallTime, clock: &impl Clock) {
        match self.plan(Workers::ONE, now, wall_time).into_split() {
            Split::Whole(whole) => {
                let left = self.run_whole(whole, clock);
                self.apply_whole(left);
            }
            Split::Shares(shares) => {
                let reading = self.reading();
                let done = shares.into_iter().map(|share| reading.run(share, clock)).collect();
                self.apply(done);
            }
        }
    }

    /// Runs a step planned for one worker on the thread that calls it, each part where it lies: what
    /// [`Reading::run`] does with the parts taken out. [`Engine::apply_whole`] applies what it left.
    pub fn run_whole(&mut self, whole: Whole, clock: &impl Clock) -> Whole {
        let Whole { arena, puts, mut lists } = whole;
        let mut tally = mem::take(&mut lists.tally);
        let mut asked =
            Asked::continuing(mem::take(&mut lists.buffers), arena, Seats::default(), puts, self.most_kept_bytes);
        pins::open(self.number.0, mem::take(&mut lists.pins));
        let mail = &self.arenas[parity(self.step + 1)];
        let reading = Reading {
            engine: self.number.0,
            table: &self.table,
            blobs: &self.blobs,
            mail,
            #[cfg(any(test, feature = "harness"))]
            recording: outside::Recording::of(self.recording, self.step),
            read_limit: self.read_limit,
            hops: self.hops,
            slice: self.slice,
            now: self.now,
            wall_time: self.wall_time,
            cycle: self.staging.cycle(),
            log: &self.log,
            stats: &self.stats,
            flight: &self.flight,
            heads: &self.heads,
            most_kept_bytes: self.most_kept_bytes,
        };
        for (part, _) in &self.packing.parts {
            let room = Room {
                streams: self.streams.at_mut(*part),
                lives: self.lives.at_mut(*part),
                seating: &mut self.seating[*part],
                actors: &mut self.actors[*part],
                instances: &mut self.instances[*part],
                seats: &mut self.seats[*part],
            };
            reading.run_part(room, clock, &mut tally, &mut asked, &mut lists);
        }
        let (buffers, _, arena, _, puts) = asked.into_parts();
        lists.buffers = buffers;
        lists.tally = tally;
        lists.pins = pins::close();

        Whole { arena, puts, lists }
    }

    /// Begins a step on `workers`: takes each part of the engine with something to run out of it, with the actors in
    /// the part and what they react to, and shares the parts among the workers that are to run, by what their turns are
    /// expected to cost (ADR-0011). A step for one worker takes nothing out: it is run whole, where its parts lie, by
    /// [`Engine::run_whole`]. Every request whose deadline has come by `now` is answered `Expired` first, so its asker
    /// handles that in the step (ADR-0041). Its turns read `now` and `wall_time` as the step's (ADR-0001, ADR-0018).
    pub fn plan(&mut self, workers: Workers, now: Time, wall_time: WallTime) -> Plan {
        self.expire(now);
        self.step += 1;
        let step = self.step;
        // What is folded from here until the next plan goes with this step (ADR-0053).
        self.log.shards_mut().for_each(|logs| logs.stamp(step));
        self.now = now;
        self.wall_time = wall_time;
        self.rest();
        // An actor kept to a slice runs long enough for what splitting the step costs to be a small part of it, and
        // leaves what it carries for another worker, so on one worker none is kept to one.
        let slice = workers.split.among(workers.max).saturating_mul(SLICE_SPLITS).max(SLICE_LEAST);
        let shares_work = workers.max > 1;
        self.slice = if shares_work {
            slice
        } else {
            u64::MAX
        };

        // The parts in the order of their numbers, as a step runs them.
        self.waiting.sort_unstable();
        self.waiting.dedup();
        self.packing.parts.clear();
        for index in 0..self.waiting.len() {
            let part = self.waiting[index];
            if self.has_work(part) {
                self.packing.parts.push((part, self.expected[part]));
            }
        }
        self.waiting.clear();
        for index in 0..self.packing.parts.len() {
            self.give_room(self.packing.parts[index].0);
        }
        let work = self.packing.parts.iter().map(|(_, cost)| cost).sum();
        let (delta, running, expected_nanos) = plan::plan(&self.packing.parts, self.recent, workers);
        self.recent = toward(self.recent, work);
        let running = running.max(1);
        self.writing = ROOTS + 1..ROOTS + 1 + running;

        // This step writes the arenas of its parity, which hold mail read two steps ago and no longer, each given an
        // equal share of the host's quota for mail. The seats children take are each part's own, given it above.
        let parity = parity(self.step);
        let share = self.mail_bytes / (2 * (ROOTS + 1 + workers.max.max(1)));
        for arena in &mut self.arenas[parity] {
            arena.clear(share);
        }
        // Each writer may put an equal share of what the budget for blobs has left (ADR-0014).
        let blob_share = self.blobs.room() / running;
        if running == 1 {
            let (arena, lists, puts) = self.writer(parity, 0, share, blob_share);

            return Plan { delta, split: Split::Whole(Whole { arena, puts, lists }), expected_nanos };
        }

        self.packing.pack(running);
        let mut shares = Vec::with_capacity(running);
        for place in 0..running {
            let (arena, lists, puts) = self.writer(parity, place, share, blob_share);
            let mut parcels = self.spare.parcels.pop().unwrap_or_default();
            for index in 0..self.packing.shares[place].1.len() {
                let part = self.packing.shares[place].1[index];
                parcels.push(self.parcel(part));
            }
            shares.push(Share { parcels, arena, puts, lists });
        }

        Plan { delta, split: Split::Shares(shares), expected_nanos }
    }

    /// The arena, lists, and puts of the writer in place `place`, for steps of `parity`, its arena given `share`
    /// bytes and its puts `blob_share`: taken out to fill.
    pub(in crate::engine) fn writer(
        &mut self,
        parity: usize,
        place: usize,
        share: usize,
        blob_share: usize,
    ) -> (Arena, Lists, Puts) {
        let slot = ROOTS + 1 + place;
        let arena = self.arena(parity, slot, share);
        let puts = self.puts(slot, blob_share);
        while self.lists.len() <= slot {
            let lists = self.lists();
            self.lists.push(lists);
        }
        // What is left in its place allocates nothing, and the lists come back to the same place, so each stays with
        // the worker that fills it.
        let mut lists = mem::take(&mut self.lists[slot]);
        lists.table_has_bindings = self.table.has_bindings();

        (arena, lists, puts)
    }

    /// Takes in what a writer left once the parts it ran are back: how long its turns took, its arena, and the seats
    /// it did not give out; and keeps its lists in their place. The children its turns stood up are seated when their
    /// parts are folded.
    pub(in crate::engine) fn take_in(&mut self, mut lists: Lists, arena: Arena, mut puts: Puts) {
        #[cfg(any(test, feature = "harness"))]
        self.turned.append(&mut lists.turned);
        self.costs.merge(&mut lists.tally);
        self.flight.stage(&mut lists.flight, self.step);
        self.blobs.take_in(&mut puts);
        self.blobs.change(&mut lists.pins);
        self.puts[arena.slot()] = puts;
        self.hopped.add(mem::take(&mut lists.fusing.hops));
        let slot = arena.slot();
        self.arenas[parity(self.step)][slot] = arena;
        for seat in lists.freed.drain(..) {
            let part = self.part(seat);
            self.seated[part] -= 1;
            self.actors_seated -= 1;
            self.seats[part].free(seat);
        }
        // The jobs are handed out once the step's parts are folded: a child stood up in the step, whose `begin` may
        // have run one, is live only from then (ADR-0018).
        self.waiting_jobs.extend(lists.jobs.drain(..));
        // Most steps cancel none.
        for job in lists.cancelled.drain(..) {
            self.stop_job(job);
        }
        if !lists.terminations.is_empty() {
            self.terminations.append(&mut lists.terminations);
        }
        if !lists.bindings.is_empty() {
            self.bindings.append(&mut lists.bindings);
        }
        self.deadlines.keep(&mut lists.expiring);
        self.lists[slot] = lists;
    }

    /// Puts each ending the watches handed on, `forward`, in the stream of the actor that watches, and keeps
    /// the list for its room.
    pub(in crate::engine) fn hand_on(&mut self, mut forward: Vec<Notice>) {
        while let Some(notice) = forward.pop() {
            let part = self.part(notice.to.seat);
            self.streams.shard_mut(notice.to.seat.number()).end(notice);
            self.expected[part] = self.expect(part);
            self.waiting.push(part);
        }
        self.spare.forward = forward;
    }

    /// The engine as the step's workers read it while they run their shares.
    #[must_use]
    pub fn reading(&self) -> Reading<'_> {
        let mail = &self.arenas[parity(self.step + 1)];

        Reading {
            engine: self.number.0,
            table: &self.table,
            blobs: &self.blobs,
            mail,
            #[cfg(any(test, feature = "harness"))]
            recording: outside::Recording::of(self.recording, self.step),
            read_limit: self.read_limit,
            hops: self.hops,
            slice: self.slice,
            now: self.now,
            wall_time: self.wall_time,
            cycle: self.staging.cycle(),
            log: &self.log,
            stats: &self.stats,
            flight: &self.flight,
            heads: &self.heads,
            most_kept_bytes: self.most_kept_bytes,
        }
    }

    /// Whether part `part` has anything to run: an item that has arrived, or a closing turn.
    pub(in crate::engine) fn has_work(&self, part: usize) -> bool {
        self.streams.at(part).has_items() || self.lives.at(part).has_ended()
    }

    /// What the turns waiting in part `part` are expected to cost, in nanoseconds.
    pub(in crate::engine) fn expect(&self, part: usize) -> u64 {
        fold::expected(self.streams.at(part), self.lives.at(part), &self.seating[part].seated, &self.costs, self.slice)
    }

    /// Takes part `part` out of the engine for a worker to run.
    pub(in crate::engine) fn parcel(&mut self, part: usize) -> Parcel {
        let parts = NonZeroUsize::new(self.seating.len()).unwrap_or(NonZeroUsize::MIN);
        let empty = Seating { seated: BySeat::empty(parts) };

        Parcel {
            part,
            streams: self.streams.take(part),
            lives: self.lives.take(part),
            seating: mem::replace(&mut self.seating[part], empty),
            actors: mem::replace(&mut self.actors[part], BySeat::empty(parts)),
            instances: mem::take(&mut self.instances[part]),
            seats: mem::take(&mut self.seats[part]),
        }
    }

    /// Empty lists for a worker, with a row of buckets for each view.
    pub(in crate::engine) fn lists(&self) -> Lists {
        let routes = Routes {
            table: self.table.routed(),
            log: self.log.routed(),
            unsent: self.stats.unsent().routed(),
            lives: self.lives.routed(),
            streams: self.streams.routed(),
            watches: self.watches.routed(),
            stages: self.stages.routed(),
            heads: self.heads.routed(),
            births: Births::of_parts(self.seating.len()),
            gifts: Gifts::of_parts(self.seating.len()),
        };

        Lists { routes, ..Lists::default() }
    }

    /// Where the writer numbered `slot` holds the blobs it puts, given `room` bytes to put, taken out to fill.
    pub(in crate::engine) fn puts(&mut self, slot: usize, room: usize) -> Puts {
        let engine = self.number.0;
        while self.puts.len() <= slot {
            self.puts.push(Puts::new(engine, self.puts.len(), 0));
        }
        let mut puts = mem::replace(&mut self.puts[slot], Puts::new(engine, slot, 0));
        puts.give_room(room);

        puts
    }

    /// The arena of the writer numbered `slot` for steps of `parity`, taken out to write to; made when it is the
    /// first, its slab given `bytes`.
    pub(in crate::engine) fn arena(&mut self, parity: usize, slot: usize, bytes: usize) -> Arena {
        let arenas = &mut self.arenas[parity];
        while arenas.len() <= slot {
            let mut arena = Arena::new(arenas.len());
            arena.clear(bytes);
            arenas.push(arena);
        }

        mem::replace(&mut arenas[slot], Arena::new(slot))
    }

    /// Gives part `part` its room for the step: how many children it may seat in its own seats. Its seats set aside in
    /// other parts are made up to [`ASIDE`], one in each part with room after it in turn, for its children past its
    /// room. What each part is given depends only on the parts, so a step seats the same children in the same seats
    /// on any number of workers (ADR-0013).
    pub(in crate::engine) fn give_room(&mut self, part: usize) {
        let full = self.full();
        let parts = self.seats.len();
        self.seats[part].make_room(full.saturating_sub(self.seated[part]));
        // Each other part in turn, from the one after: a whole turn round them that finds none with room stops.
        let others = parts - 1;
        let mut offset = 0;
        let mut misses = 0;
        let target = self.aside[part];
        while self.seats[part].aside() < target && misses < others {
            offset = offset % others + 1;
            let other = (part + offset) % parts;
            if self.seated[other] < full {
                let seat = self.seats[other].own();
                self.seats[part].set_aside(seat);
                misses = 0;
            } else {
                misses += 1;
            }
        }
    }

    /// The seats of part `home`, lent to a root's `begin` with every other part's new numbers.
    /// [`Self::take_back_lent`] takes them back.
    pub(in crate::engine) fn lend_seats(&mut self, home: usize) -> Seats {
        let room = self.full().saturating_sub(self.seated[home]);
        let mut seats = mem::take(&mut self.seats[home]);
        seats.make_room(room);
        let others: Vec<u64> =
            (0..self.seats.len()).filter(|part| *part != home).map(|part| self.seats[part].own_next()).collect();
        seats.lend(others);

        seats
    }
}

const SLICE_LEAST: u64 = 50_000;
