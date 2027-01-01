//! Routing finished turns' effects, jobs, and unanswered requests into worker buckets.

use super::ask::{self};
use super::birth::{self, Births};
use super::costs::Tally;
use super::debts;
use super::due::Expiring;
use super::fuse::Fusing;
use super::gift::{Arrival, Gifts};
#[cfg(any(test, feature = "harness"))]
use super::outside;
use super::run::{ending, keep_lines};
use super::terminate::Termination;
use super::{Held, Parcel, Room};
use crate::flight::TurnRecord;
use crate::heads::Heads;
use crate::id::child_id;
use crate::stages::Stages;
use crate::stream::{self, Handed, Pieces, Streams};
use crate::table::{Actors, BindingChange};
use crate::unsent::Unsent;
use crate::watch::Watches;
use crate::{BySeat, Context, Lives, Log, Routed, log};
use aethereal_actor::pins::Change;
use aethereal_actor::{
    Asked, Buffers, Carried, Effect, Fault, Gift, Giver, JobId, Keeping, Mailed, SeatNumber, Seated, Stood, Submitted,
    Tie, Tied, Unanswered, What, holders,
};
use aethereal_data::ActorId;
use std::mem;

/// What a worker fills in a step: its row of buckets for each view and for the children its turns stood up, each
/// actor it ran, and the seats it gives the children. The engine empties it and hands it back the next step, so nothing in
/// it is allocated again.
#[derive(Default)]
pub struct Lists {
    /// What the turn running asks for, routed into the buckets when it finishes.
    pub(super) buffers: Buffers,
    pub(super) routes: Routes,
    /// The seats of the actors whose closing turns ran, empty once the step is applied: no seat is given again in the
    /// step that freed it, while its actor's last records are still to fold.
    pub(super) freed: Vec<SeatNumber>,
    /// How long the turns took, by what they were.
    pub(super) tally: Tally,
    /// Each actor with items in the part running, as it was handed them: kept for its room.
    pub(super) runs: Vec<stream::Run>,
    /// What the part running keeps of its step while it fuses chains of mail.
    pub(super) fusing: Fusing,
    /// The jobs the worker's turns ran, handed to the host once the step's turns are taken in (ADR-0018).
    pub(super) jobs: Vec<Submitted>,
    /// The jobs the worker's turns cancelled, which the host is asked to stop once the step's turns are taken in, after
    /// those it is handed (ADR-0018).
    pub(super) cancelled: Vec<JobId>,
    /// Parent-requested forced child terminations collected from this worker's turns (ADR-0075).
    pub(super) terminations: Vec<Termination>,
    /// Logical binding updates collected from this worker's turns (ADR-0076).
    pub(super) bindings: Vec<BindingChange>,
    /// Whether the actor table held any live logical bindings at the start of this step (ADR-0076).
    pub(super) table_has_bindings: bool,
    /// The changes to blobs' pins its turns made, noted on the worker's thread as they ran (ADR-0014).
    pub(super) pins: Vec<Change>,
    /// The changes to how many values hold each debt the part running's turns made, noted on the worker's thread as
    /// they ran, and settled once the part has run (ADR-0017).
    pub(super) holders: Vec<holders::Change>,
    /// The requests its turns, and the `begin`s of the children they stood up, filed with a deadline, which the engine
    /// keeps by when each is due once the step's turns are taken in (ADR-0041).
    pub(super) expiring: Vec<Expiring>,
    /// Compact numeric turn records collected by this worker for the causal flight recorder.
    pub(super) flight: Vec<TurnRecord>,
    /// The turns the worker ran, recorded for a harness (ADR-0036).
    #[cfg(any(test, feature = "harness"))]
    pub(super) turned: Vec<outside::Turned>,
}

/// One writer's row of buckets for each view, and for the children its turns stood up, to seat.
#[derive(Default)]
pub(super) struct Routes {
    pub(super) table: Routed<Actors>,
    pub(super) log: Routed<Log>,
    pub(super) unsent: Routed<Unsent>,
    pub(super) lives: Routed<Lives>,
    pub(super) streams: Routed<Streams>,
    pub(super) watches: Routed<Watches>,
    pub(super) stages: Routed<Stages>,
    pub(super) heads: Routed<Heads>,
    pub(super) births: Births,
    /// The resources given with the mail its turns sent, to hand to their receivers (ADR-0010).
    pub(super) gifts: Gifts,
}

/// One finished turn, as its worker routes it.
pub(super) struct Ran {
    /// The children it stood up.
    pub(super) stood: Vec<Stood>,
    /// The context its effects were emitted in.
    pub(super) context: Context,
}

impl Parcel {
    /// The part, for its turns to change.
    pub(super) fn room(&mut self) -> Room<'_> {
        Room {
            streams: &mut self.streams,
            lives: &mut self.lives,
            seating: &mut self.seating,
            actors: &mut self.actors,
            instances: &mut self.instances,
            seats: &mut self.seats,
        }
    }
}

impl Lists {
    /// Routes a finished turn's effects into this worker's row of buckets for each view, taking them out of the
    /// list, routes the children the turn stood up to the parts that seat them, and answers with what it saw of the
    /// actor `me`.
    ///
    /// Each effect is routed into every view that keeps anything of it in one pass: the other views borrow it, then
    /// the streams take it by value. A turn that stood up a child whose `begin` failed is routed without what that
    /// child left.
    #[allow(clippy::inline_always, reason = "once for every turn: a call here costs a tenth of a turn, measured")]
    #[inline(always)]
    pub(super) fn route(&mut self, ran: Ran, asked: &mut Asked, me: ActorId) -> Seen {
        let Ran { stood, context } = ran;
        let routes = &mut self.routes;
        let buffers = asked.buffers_mut();
        let mut seen = Seen::default();
        // Each buffer goes to the views that read it: the lines to the log, ahead of the fault a failed turn ends
        // with; the effects to every view that keeps something of them; the mail to the streams alone.
        for line in buffers.lines.drain(..) {
            let (key, record) = log::line(line);
            routes.log.put(key, record);
        }
        if !buffers.effects.is_empty() {
            for effect in buffers.effects.drain(..) {
                seen.see(&effect, me);
                match effect.what() {
                    What::Terminate { child } => {
                        self.terminations.push(Termination { by: effect.seated(), child: *child, context });
                    }
                    What::Bind { .. } | What::Unbind { .. } => route_binding_effect(&mut self.bindings, &effect),
                    What::Close | What::Failed(_) if self.table_has_bindings || !self.bindings.is_empty() => {
                        route_binding_ended(&mut self.bindings, effect.by());
                    }
                    _ => {}
                }
                routes.route(&effect, &context);
            }
        }
        for mailed in buffers.mailed.drain(..) {
            seen.sent(&mailed, me);
            let (key, entry) = stream::entry(mailed, &context);
            routes.streams.put(key, entry);
        }
        // Most turns run no job, and cancel none.
        if !buffers.jobs.is_empty() {
            take_jobs(&mut buffers.jobs, &mut self.jobs, &mut seen, me);
        }
        if !buffers.cancelled.is_empty() {
            self.cancelled.append(&mut buffers.cancelled);
        }
        // Most turns give nothing, and draining nothing still costs a turn. What one gave goes with its mail, or is
        // dropped as its giver's log records.
        if !buffers.gifts.is_empty() {
            for Gift { by, on, kept } in buffers.gifts.drain(..) {
                match (by, on) {
                    (Giver::Actor(by), Carried::To { to, mail }) => routes.gifts.put(Arrival { to, by, mail, kept }),
                    (Giver::Actor(by), Carried::Nowhere) => {
                        let (key, record) = log::dropped(by, kept.name());
                        routes.log.put(key, record);
                    }
                    // Only a root's `begin` is given what the chassis handed in, and it is folded between steps.
                    (Giver::Chassis, _) => {}
                }
            }
        }

        // Most turns stand up no child.
        if !stood.is_empty() {
            if asked.has_binding_changes() {
                self.route_generations(asked);
            }
            self.routes.births.stand(birth::waiting(stood, asked, &mut self.expiring));
        }
        seen
    }
}

impl Lists {
    /// Records monotonic generation increments from replaceable spawns out of line (ADR-0076).
    #[cold]
    #[inline(never)]
    fn route_generations(&mut self, asked: &Asked) {
        for (slot_id, next_generation) in asked.advanced_generations() {
            self.bindings.push(BindingChange::AdvanceGeneration { slot_id, next_generation });
        }
    }

    /// Drops what came for the actor `me`, which keeps `keeping`, with `handed` and its turn did not take, or with an
    /// answer it passed over, which runs no turn, as the actor's log records (ADR-0010).
    #[inline]
    pub(super) fn drop_untaken(&mut self, me: Seated, keeping: &mut Keeping, handed: Handed<'_>) {
        // Most actors keep nothing at all.
        if keeping.is_empty() {
            return;
        }
        if let Handed::Mail { id, .. } = handed {
            for name in keeping.drop_untaken(id) {
                let (key, record) = log::dropped(me, name);
                self.routes.log.put(key, record);
            }
        }
    }

    /// Says to the asker of each of `items` that is a request that `to` had ended or was gone when it was to be handed
    /// to it (ADR-0017). Out of the loop that hands items, which it would cost to read them here as well.
    #[cold]
    #[inline(never)]
    pub(super) fn unhanded_all(&mut self, asked: &mut Asked, to: Seated, items: Pieces<'_>) {
        for handed in items {
            self.unhanded(asked, to, handed);
        }
    }

    /// Says of `handed`, an item for `to` that is never handed to it, what [`Self::unhanded_all`] says of each of its
    /// items.
    #[cold]
    pub(super) fn unhanded(&mut self, asked: &mut Asked, to: Seated, handed: Handed<'_>) {
        if let Handed::Mail { envelope, .. } = handed {
            let context = Context { root: envelope.root, depth: envelope.depth + 1 };
            self.ended_before(asked, to, handed.source(), handed.tie(), context);
        }
    }

    /// Says to `from`, when mail tied as `tie` is its request, that `to` had ended or was gone when it was to be
    /// handed to it: in `context`, the request's chain, as a reply would be (ADR-0017).
    #[cold]
    pub(super) fn ended_before(&mut self, asked: &mut Asked, to: Seated, from: Seated, tie: Tie, context: Context) {
        let Tied::Asks(request) = tie.read() else {
            return;
        };
        self.unanswered(asked, to, from, request, Unanswered::Ended, context);
    }

    /// Says to `to`, from `by`, that its request of the count `request` went unanswered, as `why`: in `context`, the
    /// request's chain, after all `by` sent (ADR-0017).
    pub(super) fn unanswered(
        &mut self,
        asked: &mut Asked,
        by: Seated,
        to: Seated,
        request: u64,
        why: Unanswered,
        context: Context,
    ) {
        let mailed = asked.unanswered(by, to, ask::ended_order(request), request, why);
        let (key, entry) = stream::entry(mailed, &context);
        self.routes.streams.put(key, entry);
    }

    /// Settles `changes`, the changes to how many values hold each debt the turns of a part made, against the debts
    /// of `actors`, the part's, and empties it: each asker of a debt no value holds any longer is told it went
    /// unanswered (ADR-0017).
    #[cold]
    #[inline(never)]
    pub(super) fn let_go(&mut self, asked: &mut Asked, actors: &mut BySeat<Held>, changes: &mut Vec<holders::Change>) {
        debts::sum(changes);
        for (owed, by) in changes.drain(..) {
            let Some(held) = actors.get_mut(owed.holder) else {
                continue;
            };
            if let Some(debt) = held.debts.change(owed, by) {
                self.unanswered(asked, owed.holder, debt.asker, debt.request, Unanswered::Unreplied, debt.chain);
            }
        }
    }

    /// Drops what arrived for an actor that keeps `keeping` with mail it never handled, as it leaves its seat: that
    /// mail was not delivered, which each giver's log records. What it owned is dropped with it (ADR-0010).
    pub(super) fn lose_arriving(&mut self, keeping: &mut Keeping) {
        for (by, kept) in keeping.take_arriving() {
            let (key, record) = log::dropped(by, kept.name());
            self.routes.log.put(key, record);
        }
    }
}

impl Routes {
    /// How many records this row holds for part `part`, across the views.
    pub(super) fn records(&self, part: usize) -> usize {
        let views =
            self.table.records(part) + self.log.records(part) + self.unsent.records(part) + self.lives.records(part);
        let gives = self.births.records(part) + self.gifts.records(part);

        let lifecycle = self.watches.records(part) + self.stages.records(part);
        let code = self.heads.records(part);

        views + self.streams.records(part) + lifecycle + code + gives
    }

    /// Routes one effect, emitted in `context`, into every view's bucket but the streams'.
    pub(super) fn route(&mut self, effect: &Effect, context: &Context) {
        self.table.route(effect, context);
        self.log.route(effect, context);
        self.unsent.route(effect, context);
        self.lives.route(effect, context);
        self.watches.route(effect, context);
        self.stages.route(effect, context);
        self.heads.route(effect, context);
    }
}

impl Ran {
    /// The turn of the actor `me` names that returned `outcome`, having asked for what is in `asked` since its turn began,
    /// in `context`.
    ///
    /// A turn that fails changes nothing outside its actor: what it asked for is dropped but for its log lines and the
    /// reliances it took, which its actor holds until its end lets go of them (ADR-0054), and the engine writes the one
    /// effect that says the actor ended (ADR-0009), and says to the asker of the request it handled, if it was one,
    /// that it failed (ADR-0017). The seats of the children it stood up are given back.
    #[allow(clippy::inline_always, reason = "once for every turn: a call here costs a tenth of a turn, measured")]
    #[inline(always)]
    pub(super) fn of(me: Seated, outcome: Result<(), Fault>, asked: &mut Asked, context: Context) -> Self {
        let mut stood = asked.take_stood();
        if let Err(fault) = outcome {
            keep_lines(asked.buffers_mut(), me);
            asked.clear_slots();
            asked.buffers_mut().effects.push(Effect::new(me, What::Failed(fault)));
            for child in mem::take(&mut stood) {
                asked.seats_mut().give_back(child.seated().seat);
            }
        }

        Self { stood, context }
    }
}

/// Moves the jobs a turn ran, `ran`, into `jobs`, to hand to the host once the step's turns are taken in, noting in
/// `seen` the count each of the actor `me`'s took among what it sends (ADR-0018). Out of the loop of turns, which most
/// turns run no job in.
#[cold]
#[inline(never)]
fn take_jobs(ran: &mut Vec<Submitted>, jobs: &mut Vec<Submitted>, seen: &mut Seen, me: ActorId) {
    for job in ran.drain(..) {
        seen.ran(&job, me);
        jobs.push(job);
    }
}

/// Each actor that sent mail among `mailed` or ran a job among `jobs`, which takes a count among what it sends
/// (ADR-0018), with the count of the last.
pub(super) fn senders(mailed: &[Mailed], jobs: &[Submitted]) -> Vec<(Seated, u64)> {
    let mut senders: Vec<(Seated, u64)> = Vec::new();
    for &Mailed { by, count, bytes, .. } in mailed {
        sent(&mut senders, by, count + u64::from(bytes.pieces()) - 1);
    }
    // Most `begin`s run no job.
    for job in jobs {
        sent(&mut senders, job.by, job.count);
    }

    senders
}

/// Notes in `senders` that `by` sent as far as `count`.
fn sent(senders: &mut Vec<(Seated, u64)>, by: Seated, count: u64) {
    match senders.iter_mut().find(|(actor, _)| *actor == by) {
        Some((_, last)) => *last = (*last).max(count),
        None => senders.push((by, count)),
    }
}

/// What routing a turn's effects saw of the actor whose turn it was.
#[derive(Default)]
pub(super) struct Seen {
    /// The count of the last mail it sent, when it sent any.
    pub(super) sent: Option<u64>,
    /// Whether it ended.
    pub(super) ends: bool,
}

impl Seen {
    /// Notes `effect`, when it is by the actor `me`.
    pub(super) fn see(&mut self, effect: &Effect, me: ActorId) {
        let is_own = effect.by() == me;
        if is_own {
            self.ends |= ending(effect, me).is_some();
        }
    }

    /// Notes `job`, when the actor `me` ran it: it takes a count among what `me` sends (ADR-0018).
    pub(super) fn ran(&mut self, job: &Submitted, me: ActorId) {
        let is_own = job.by.id == me;
        if is_own {
            self.sent = Some(self.sent.map_or(job.count, |sent| sent.max(job.count)));
        }
    }

    /// Notes `mailed`, when the actor `me` sent it.
    pub(super) fn sent(&mut self, mailed: &Mailed, me: ActorId) {
        let is_own = mailed.by.id == me;
        if is_own {
            let last = mailed.count + u64::from(mailed.bytes.pieces()) - 1;
            self.sent = Some(self.sent.map_or(last, |sent| sent.max(last)));
        }
    }
}

/// Records a rare `What::Bind` or `What::Unbind` effect out of line to keep `Lists::route` compact (ADR-0076).
#[cold]
#[inline(never)]
fn route_binding_effect(bindings: &mut Vec<BindingChange>, effect: &Effect) {
    let by = effect.by();
    match effect.what() {
        What::Bind { slot, target } => {
            bindings.push(BindingChange::Bind { slot_id: child_id(by, slot), owner: by, target: *target });
        }
        What::Unbind { slot } => {
            bindings.push(BindingChange::Unbind { slot_id: child_id(by, slot), owner: by });
        }
        _ => {}
    }
}

/// Records a binding auto-clear when an actor ends while bindings are active (ADR-0076).
#[cold]
#[inline(never)]
fn route_binding_ended(bindings: &mut Vec<BindingChange>, by: ActorId) {
    bindings.push(BindingChange::Ended(by));
}
