//! Applying finished worker parcels and folding their effects into the engine's views.

use super::super::ask::Waiting;
use super::super::birth;
use super::super::buffers;
use super::super::fold::{self, Fold, Folding};
use super::super::gift;
use super::super::plan::Whole;
use super::super::{Done, Engine, MOST_ASIDE, Parcel, Seating, parity, part};
use crate::{BySeat, Context, Part, log};
use aethereal_actor::{Above, Effect, Keeping, Runs, SeatNumber, Seated, Seats, SentAs, Stood, Table, pins};
use aethereal_data::ActorPath;
use std::mem;
use std::num::NonZeroUsize;

impl Engine {
    /// Ends a step run by [`Engine::run_whole`] on the thread that calls it: takes in what its turns left, and folds
    /// each part some record reached where it lies, then puts the endings its watches hand on in the streams of the
    /// actors that watch.
    ///
    /// # Panics
    ///
    /// Panics when a turn makes an actor under an id the table already holds (ADR-0008).
    pub fn apply_whole(&mut self, whole: Whole) {
        let Whole { arena, puts, lists } = whole;
        for index in 0..self.packing.parts.len() {
            let part = self.packing.parts[index].0;
            self.stats.measure(part, &self.instances[part]);
            self.tune_aside(part);
        }
        self.take_in(lists, arena, puts);
        self.sweep_blobs();

        let mut forward = mem::take(&mut self.spare.forward);
        let mut touched = self.touched();
        for &part in &touched {
            let written = &self.arenas[parity(self.step)];
            let rows = &mut self.lists[self.writing.clone()];
            for row in rows.iter_mut() {
                let bucket = row.routes.births.bucket_mut(part);
                let born =
                    birth::seat_all(&mut self.seating[part], &mut self.actors[part], bucket, self.blocking.shard());
                self.seated[part] += born;
                self.actors_seated += born;
            }
            // Most steps lose nothing, and an empty list allocates nothing.
            let mut lost = Vec::new();
            for row in rows.iter_mut() {
                gift::arrive_all(&mut self.actors[part], row.routes.gifts.bucket_mut(part), &mut lost);
            }
            self.log.fold_records(lost.into_iter().map(|(by, name)| log::dropped(by, name)), written);
            self.table.fold_part(part, rows.iter_mut().map(|lists| &mut lists.routes.table));
            self.log.fold_part(part, rows.iter_mut().map(|lists| &mut lists.routes.log), written);
            self.stats.unsent_mut().fold_part(part, rows.iter_mut().map(|lists| &mut lists.routes.unsent), written);
            self.lives.fold_part(part, rows.iter_mut().map(|lists| &mut lists.routes.lives), written);
            self.streams.fold_part(part, rows.iter_mut().map(|lists| &mut lists.routes.streams), written);
            self.watches.fold_part(part, rows.iter_mut().map(|lists| &mut lists.routes.watches), written);
            self.stages.fold_part(part, rows.iter_mut().map(|lists| &mut lists.routes.stages), written);
            self.heads.fold_part(part, rows.iter_mut().map(|lists| &mut lists.routes.heads), written);
            self.watches.at_mut(part).settle(&mut forward);
            self.expected[part] = self.expect(part);
            self.waiting.push(part);
        }
        touched.clear();
        self.spare.touched = touched;
        self.table.apply_bindings(&mut self.bindings);
        self.hand_on(forward);
        self.apply_terminations();
        self.flight.finish_step(self.step, self.now, &self.table);
        self.move_groups();
        self.start_waiting();
        self.dispatch_blocking();
        self.arm();
        self.advance();
    }

    /// Ends a step on the thread that calls it: gathers what the workers left, folds every part, and settles
    /// (ADR-0011). [`Engine::gather`], [`Folding::fold`] on each fold, and [`Engine::settle`] do the same with the
    /// folds shared among workers.
    ///
    /// # Panics
    ///
    /// Panics when a turn makes an actor under an id the table already holds (ADR-0008).
    pub fn apply(&mut self, done: Vec<Done>) {
        let folds = self.gather(done.into_iter());
        let folding = self.folding();
        let folded: Vec<Fold> = folds.into_iter().map(|fold| folding.fold(fold)).collect();

        self.settle(folded);
    }

    /// Begins the end of a step: puts back the parts the workers ran, takes in how long their turns took, and takes out
    /// each part some worker routed a record to, with every worker's records for it and the children stood up in it,
    /// one fold for each worker that ran the step, each part in the fold of the worker that last ran it. A part no
    /// record reached is not touched.
    pub fn gather(&mut self, done: impl ExactSizeIterator<Item = Done>) -> Vec<Fold> {
        let running = done.len();
        let mut left = mem::take(&mut self.spare.left);
        for Done { lists, arena, puts, mut parcels } in done {
            while let Some(parcel) = parcels.pop() {
                self.put(parcel);
            }
            self.spare.parcels.push(parcels);
            left.push((lists, arena, puts));
        }
        // Taken in the order the workers were given, so a step's costs are merged in the same order every time.
        left.reverse();
        while let Some((lists, arena, puts)) = left.pop() {
            self.take_in(lists, arena, puts);
        }
        self.spare.left = left;
        self.sweep_blobs();

        self.packing.parts.clear();
        let mut touched = self.touched();
        for &part in &touched {
            let records: usize = self.lists[self.writing.clone()].iter().map(|lists| lists.routes.records(part)).sum();
            self.packing.parts.push((part, u64::try_from(records).unwrap_or(u64::MAX)));
            self.waiting.push(part);
        }
        touched.clear();
        self.spare.touched = touched;
        if self.packing.parts.is_empty() {
            return Vec::new();
        }
        self.packing.pack_at_home(running);

        let mut folds = Vec::with_capacity(running);
        for index in 0..running {
            let mut piles = self.spare.folds.pop().unwrap_or_default();
            for place in 0..self.packing.shares[index].1.len() {
                let part = self.packing.shares[index].1[place];
                piles.push(self.pile(part));
            }
            folds.push(Fold { parts: piles });
        }

        folds
    }

    /// The engine as the step's workers read it while they fold.
    #[must_use]
    pub fn folding(&self) -> Folding<'_> {
        Folding {
            costs: &self.costs,
            slice: self.slice,
            written: &self.arenas[parity(self.step)],
            blocking: self.blocking.shard(),
        }
    }

    /// Ends a step: puts back every part the workers folded, and puts the endings their watches handed on in the
    /// streams of the actors that watch.
    pub fn settle(&mut self, folds: impl IntoIterator<Item = Fold>) {
        let mut forward = mem::take(&mut self.spare.forward);
        for Fold { parts: mut piles } in folds {
            while let Some(mut pile) = piles.pop() {
                forward.append(&mut pile.forward);
                // A giver may sit in any part, so what was lost goes to the log once every part is back.
                self.log.fold_records(pile.lost.drain(..).map(|(by, name)| log::dropped(by, name)), &[]);
                self.seated[pile.part] += pile.born;
                self.actors_seated += pile.born;
                self.unpile(&mut pile);
                self.spare.piles.push(pile);
            }
            self.spare.folds.push(piles);
        }

        self.table.apply_bindings(&mut self.bindings);
        self.hand_on(forward);
        self.apply_terminations();
        self.flight.finish_step(self.step, self.now, &self.table);
        self.move_groups();
        self.start_waiting();
        self.dispatch_blocking();
        self.arm();
        self.advance();
    }

    /// The parts some writer routed a record to since the last fold, each once and in the order of their numbers: the
    /// parts a fold folds.
    pub(in crate::engine) fn touched(&mut self) -> Vec<usize> {
        let mut touched = mem::take(&mut self.spare.touched);
        for part in 0..self.seating.len() {
            let records: usize = self.lists[self.writing.clone()].iter().map(|lists| lists.routes.records(part)).sum();
            // A part that carried items over has them to run, whether or not anything else reached it.
            let carried = self.streams.at(part).has_items();
            if records > 0 || carried {
                touched.push(part);
            }
        }

        touched
    }

    /// Notes each part with nothing to run as idle a step, and trims the writers' buckets for each that gave back its
    /// room: a part that ran a burst once keeps no room for it while it idles.
    pub(in crate::engine) fn rest(&mut self) {
        for part in 0..self.seating.len() {
            let is_idle = !self.has_work(part);
            if is_idle && self.streams.at_mut(part).rest() {
                for lists in &mut self.lists {
                    lists.routes.streams.trim(part, 0);
                }
            }
        }
    }

    /// Takes part `part` of every view out, with every worker's records for it, to fold, into a spare pile.
    pub(in crate::engine) fn pile(&mut self, part: usize) -> fold::Pile {
        let parts = NonZeroUsize::new(self.seating.len()).unwrap_or(NonZeroUsize::MIN);
        let mut pile = self.spare.piles.pop().unwrap_or_else(|| fold::Pile::empty(parts));
        let empty = Seating { seated: BySeat::empty(parts) };
        let rows = &mut self.lists[self.writing.clone()];
        self.table.fill(part, rows.iter_mut().map(|lists| &mut lists.routes.table), &mut pile.table);
        self.log.fill(part, rows.iter_mut().map(|lists| &mut lists.routes.log), &mut pile.log);
        self.stats.unsent_mut().fill(part, rows.iter_mut().map(|lists| &mut lists.routes.unsent), &mut pile.unsent);
        self.lives.fill(part, rows.iter_mut().map(|lists| &mut lists.routes.lives), &mut pile.lives);
        self.streams.fill(part, rows.iter_mut().map(|lists| &mut lists.routes.streams), &mut pile.streams);
        self.watches.fill(part, rows.iter_mut().map(|lists| &mut lists.routes.watches), &mut pile.watches);
        self.stages.fill(part, rows.iter_mut().map(|lists| &mut lists.routes.stages), &mut pile.stages);
        self.heads.fill(part, rows.iter_mut().map(|lists| &mut lists.routes.heads), &mut pile.heads);
        pile.births.extend(rows.iter_mut().map(|lists| lists.routes.births.take(part)));
        pile.gifts.extend(rows.iter_mut().map(|lists| lists.routes.gifts.take(part)));
        pile.seating = mem::replace(&mut self.seating[part], empty);
        pile.actors = mem::replace(&mut self.actors[part], BySeat::empty(parts));
        pile.part = part;
        pile.expected = 0;
        pile.born = 0;

        pile
    }

    /// Puts back a folded part from `pile`, leaving it empty but for what its watches handed on.
    pub(in crate::engine) fn unpile(&mut self, pile: &mut fold::Pile) {
        let parts = NonZeroUsize::new(self.seating.len()).unwrap_or(NonZeroUsize::MIN);
        let part = pile.part;
        let rows = &mut self.lists[self.writing.clone()];
        self.table.empty(part, &mut pile.table, rows.iter_mut().map(|lists| &mut lists.routes.table));
        self.log.empty(part, &mut pile.log, rows.iter_mut().map(|lists| &mut lists.routes.log));
        self.stats.unsent_mut().empty(part, &mut pile.unsent, rows.iter_mut().map(|lists| &mut lists.routes.unsent));
        self.lives.empty(part, &mut pile.lives, rows.iter_mut().map(|lists| &mut lists.routes.lives));
        self.streams.empty(part, &mut pile.streams, rows.iter_mut().map(|lists| &mut lists.routes.streams));
        self.watches.empty(part, &mut pile.watches, rows.iter_mut().map(|lists| &mut lists.routes.watches));
        self.stages.empty(part, &mut pile.stages, rows.iter_mut().map(|lists| &mut lists.routes.stages));
        self.heads.empty(part, &mut pile.heads, rows.iter_mut().map(|lists| &mut lists.routes.heads));
        for (row, bucket) in rows.iter_mut().zip(pile.births.drain(..)) {
            row.routes.births.give_back(part, bucket);
        }
        for (row, bucket) in rows.iter_mut().zip(pile.gifts.drain(..)) {
            row.routes.gifts.give_back(part, bucket);
        }
        let empty = Seating { seated: BySeat::empty(parts) };
        self.seating[part] = mem::replace(&mut pile.seating, empty);
        self.actors[part] = mem::replace(&mut pile.actors, BySeat::empty(parts));
        self.expected[part] = pile.expected;
    }

    /// Puts back a part a worker ran.
    pub(in crate::engine) fn put(&mut self, parcel: Parcel) {
        let Parcel { part, streams, lives, seating, actors, instances, seats } = parcel;
        self.streams.put(part, streams);
        self.lives.put(part, lives);
        self.seating[part] = seating;
        self.actors[part] = actors;
        self.stats.measure(part, &instances);
        self.instances[part] = instances;
        self.seats[part] = seats;
        self.tune_aside(part);
    }

    /// Grows part `part`'s cross-part seat stash when its turns exhausted it during the step, capped at [`MOST_ASIDE`].
    /// Depends only on `part`'s own spawn overflow, so placement stays identical across any worker count (ADR-0013).
    fn tune_aside(&mut self, part: usize) {
        let overflow = self.seats[part].overflow();
        if overflow == 0 {
            return;
        }
        let needed = self.aside[part].saturating_add(overflow);
        self.aside[part] = needed.next_power_of_two().min(MOST_ASIDE);
    }

    /// Folds one turn's effects, emitted in `context`, into every view but the streams, and seats the children
    /// it stood up.
    pub(in crate::engine) fn fold_turn(&mut self, effects: &[Effect], stood: Vec<(Stood, Waiting)>, context: Context) {
        let written = &self.arenas[parity(self.step)];
        self.table.fold(effects, &context);
        self.log.fold(effects, &context, written);
        self.stats.unsent_mut().fold(effects, &context, written);
        self.lives.fold(effects, &context, written);

        // A child is stood up after the children its `begin` stood up, so it is seated first, from the back.
        for (child, waiting) in stood.into_iter().rev() {
            let (me, path, above, actor, keeping) = child.into_parts();
            self.seat(me, path, above, actor, keeping, waiting);
        }
    }

    /// Sums every change to blobs' pins the step made, those made where no worker's buffer was open and those jobs made
    /// as they ran among them, and frees each blob left with no pin (ADR-0014, ADR-0018). A freed blob's buffer goes
    /// back to the actor that put it while that actor sits, and is dropped otherwise (ADR-0042); one a cancelled job
    /// still reads is dropped by that job, once it lets go of it. The guests' host forgets a freed blob either way.
    pub(in crate::engine) fn sweep_blobs(&mut self) {
        pins::take_shared(self.number.0, &mut self.unbuffered);
        pins::take_queued(&self.job_pins, &mut self.unbuffered);
        self.blobs.change(&mut self.unbuffered);
        let (guests, actors, most_kept_bytes) = (&*self.guests, &mut self.actors, self.most_kept_bytes);
        self.blobs.sweep(|freed, buffer, maker| {
            guests.unload(freed);
            if let Some(buffer) = buffer {
                buffers::hand_back(actors, buffer, maker, most_kept_bytes);
            }
        });
    }

    /// Seats the actor `me` names, at `path`, in the seat it was given, and notes it in its parent's seat. It is run
    /// from the next step. A parent is seated before the children it stood up, so its seat is there to note them in.
    pub(in crate::engine) fn seat(
        &mut self,
        me: Seated,
        path: ActorPath,
        above: Above,
        actor: Box<dyn Runs>,
        keeping: Keeping,
        waiting: Waiting,
    ) {
        let part = self.part(me.seat);
        self.seated[part] += 1;
        self.actors_seated += 1;
        let shard = self.blocking.shard();
        let parent = match &above {
            Above::Actor(parent, _) => Some(*parent),
            Above::Chassis | Above::Elsewhere(_) => None,
        };
        birth::sit(
            &mut self.seating[part],
            &mut self.actors[part],
            (me, path, above),
            (actor, keeping, waiting),
            shard,
        );
        if let Some(parent) = parent {
            let parent_part = self.part(parent.seat);
            birth::note(&mut self.seating[parent_part], parent, me.id);
        }
    }

    /// The part `seat` falls in.
    pub(in crate::engine) fn part(&self, seat: SeatNumber) -> usize {
        part(seat, self.seating.len())
    }

    /// The type the actor `actor` names runs as, as the table holds it as the engine sends mail as that actor between
    /// steps: what a host brings it, a job's answer, a stage, or what the outside sends, each stamped with it as it is
    /// sent (ADR-0058). One the table no longer holds has ended, and its mail is stamped as the engine's own.
    pub(in crate::engine) fn sent_as(&self, actor: Seated) -> SentAs {
        Table::declared(&self.table, actor.id).map_or(SentAs::Engine, SentAs::Actor)
    }

    /// The part with the fewest actors, the first of them when several tie.
    pub(in crate::engine) fn emptiest(&self) -> usize {
        (0..self.seated.len()).min_by_key(|part| self.seated[*part]).unwrap_or_default()
    }

    /// How many actors a part may hold before its children go elsewhere: twice what an even spread would give each
    /// part, counting at least one (ADR-0013).
    pub(in crate::engine) fn full(&self) -> usize {
        let actors: usize = self.actors_seated;

        2 * (actors / self.seated.len()).max(1)
    }

    /// Takes back the seats lent to a root's `begin` by [`Self::lend_seats`].
    pub(in crate::engine) fn take_back_lent(&mut self, home: usize, mut seats: Seats) {
        let lent: Vec<u64> = seats.take_lent().collect();
        let others = (0..self.seats.len()).filter(|part| *part != home);
        for (part, next) in others.zip(lent) {
            self.seats[part].set_next(next);
        }
        seats.make_room(0);
        self.seats[home] = seats;
    }
}
