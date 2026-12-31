//! Applying parent-requested forced child terminations between steps (ADR-0075).

use super::ask;
use super::{Engine, Holding, ROOTS, parity};
use crate::{Context, log, stream};
use aethereal_actor::{Due, Effect, Fault, How, Mailed, Seated, SentAs, Terminated, Tie, Unanswered, What, holders};
use aethereal_data::{ActorId, KindId};
use std::collections::VecDeque;
use std::mem;

/// A parent's request to forcibly terminate a direct live child actor, collected from step effects.
#[derive(Debug, Clone, Copy)]
pub(super) struct Termination {
    pub(super) by: Seated,
    pub(super) child: ActorId,
    pub(super) context: Context,
}

impl Engine {
    /// Applies every parent-only [`What::Terminate`] asked during the step, between steps after the step's views have
    /// folded (ADR-0075).
    ///
    /// For each request where `by` is the live direct parent of `child`, forcibly tears down `child` and its live
    /// subtree without running their closing turns: discards actor state (dropping WASM guest handles and cancelling
    /// in-flight blocking turns), answers all held debts with [`Unanswered::Ended`], cancels jobs, drops arriving
    /// resources, releases reliances, frees seats, removes them from views, and notifies watchers.
    pub(in crate::engine) fn apply_terminations(&mut self) {
        if self.terminations.is_empty() {
            return;
        }
        let requests = mem::take(&mut self.terminations);
        let parity = parity(self.step);
        let mut arena = self.arena(parity, ROOTS, 0);
        let mut unanswered: Vec<(Mailed, Context)> = Vec::new();
        let mut dropped_gifts: Vec<(Seated, &'static str)> = Vec::new();
        let mut cancelled_jobs = Vec::new();
        let mut forward = mem::take(&mut self.spare.forward);
        let mut any_terminated = false;

        for Termination { by, child, context } in requests {
            if self.table.parent(child) != Some(by.id) {
                continue;
            }
            let subtree = self.collect_live_subtree(child);
            if subtree.is_empty() {
                continue;
            }
            any_terminated = true;

            let fault = Fault::bare::<Terminated>();
            let how = How::Failed(fault.clone());

            for target in subtree {
                let part = self.part(target.seat);
                let mut unrelied = Vec::new();
                if let Some(held) = self.actors[part].take(target) {
                    let mut keeping = held.keeping;
                    let mut debts = held.debts;
                    keeping.release(target, &mut unrelied);
                    held.waiting.cancel_jobs(target, &mut cancelled_jobs);
                    for (giver, kept) in keeping.take_arriving() {
                        dropped_gifts.push((giver, kept.name()));
                    }
                    for debt in debts.take_all() {
                        let Ok(bytes) = arena.write_mail(&Unanswered::Ended) else {
                            unreachable!("a reason why a request was not answered is a byte, and refers to nothing");
                        };
                        let mailed = Mailed {
                            by: target,
                            sent_as: SentAs::Engine,
                            to: debt.asker,
                            count: ask::ended_order(debt.request),
                            kind: KindId::of::<Unanswered>(),
                            bytes,
                            tie: Tie::unanswered(debt.request),
                            due: Due::Never,
                        };
                        unanswered.push((mailed, debt.chain));
                    }
                    holders::open(Vec::new());
                    if let Holding::Here(actor) = held.actor {
                        actor.discard(&mut self.instances[part]);
                    }
                    drop(keeping);
                    let _ = holders::close();
                }

                self.waiting_jobs.retain(|submitted| submitted.by != target);
                self.blocking.forget_flight(target);
                self.stats.measure(part, &self.instances[part]);

                if self.seating[part].seated.take(target).is_some() {
                    self.seated[part] -= 1;
                    self.actors_seated -= 1;
                    self.seats[part].free(target.seat);
                }

                let failed = Effect::new(target, What::Failed(fault.clone()));
                let ended = Effect::new(target, What::Ended(how.clone()));
                self.table.fold(std::slice::from_ref(&failed), &context);
                if !unrelied.is_empty() {
                    self.table.fold(&unrelied, &context);
                }
                self.log.fold(&[failed], &context, &[]);
                self.stats.unsent_mut().fold(std::slice::from_ref(&ended), &context, &[]);
                self.lives.fold(std::slice::from_ref(&ended), &context, &[]);
                self.watches.fold(&[ended], &context, &[]);

                // If mail for `target` was already queued in its part's stream, ensure the next step runs that part
                // so any pending requests are answered `Unanswered::Ended`.
                if self.streams.at(part).has_items() {
                    self.expected[part] = self.expect(part);
                    self.waiting.push(part);
                }
            }
        }

        self.arenas[parity][ROOTS] = arena;

        if !any_terminated {
            self.spare.forward = forward;
            return;
        }

        if !dropped_gifts.is_empty() {
            self.log.fold_records(dropped_gifts.into_iter().map(|(by, name)| log::dropped(by, name)), &[]);
        }
        for job in cancelled_jobs {
            self.stop_job(job);
        }
        if !unanswered.is_empty() {
            let written = &self.arenas[parity];
            let mut parts: Vec<usize> = unanswered.iter().map(|(mailed, _)| self.part(mailed.to.seat)).collect();
            let entries = unanswered.into_iter().map(|(mailed, chain)| stream::entry(mailed, &chain));
            self.streams.fold_records(entries, written);
            parts.sort_unstable();
            parts.dedup();
            for part in parts {
                self.expected[part] = self.expect(part);
                self.waiting.push(part);
            }
        }

        for shard in self.watches.shards_mut() {
            shard.settle(&mut forward);
        }
        self.hand_on(forward);
        self.sweep_blobs();
    }

    /// Breadth-first traversal of the live subtree rooted at `root`, ordered deterministically by child id bits.
    fn collect_live_subtree(&self, root: ActorId) -> Vec<Seated> {
        let mut queue = VecDeque::from([root]);
        let mut subtree = Vec::new();
        while let Some(id) = queue.pop_front() {
            let Some(seat) = self.table.seat(id) else {
                continue;
            };
            let seated = Seated { id, seat };
            subtree.push(seated);
            let part = self.part(seat);
            if let Some(sitting) = self.seating[part].seated.get(seated) {
                let mut children = Vec::new();
                sitting.made.extend_into(&mut children);
                children.sort_unstable_by_key(|child| child.bits());
                queue.extend(children);
            }
        }

        subtree
    }
}
