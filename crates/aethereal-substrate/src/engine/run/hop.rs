//! Running fused hops within a step and finishing each turn (ADR-0013).

use super::super::ask::{self, Answering};
use super::super::batch;
use super::super::costs::{CostKey, ItemKind, Tally};
use super::super::fuse::Fusing;
use super::super::fuse::{BindingChange, Hand, Hop, Stepped};
#[cfg(any(test, feature = "harness"))]
use super::super::outside;
use super::super::route::{Lists, Ran, Seen, senders};
use super::super::since::Sees;
use super::super::{Holding, Reading, Room, Seating};
use super::{Origin, hand, is_send_by, send_into, tied};
use crate::child_id;
use crate::flight::{TurnItem, TurnRecord};
use crate::{Clock, Context, lives};
use aethereal_actor::{Asked, Chain, Holds, Mail, Mailed, PinSource, Preparing, Reads, Seated, SenderType, Turning};
use std::mem;

impl Reading<'_> {
    /// Runs the turn of `hop`, a piece of mail handed straight to its receiver in `room`, measured into `tally`, what
    /// it asks for added to `asked` and routed into `lists` (ADR-0013). Nothing when the receiver is gone or has
    /// ended: the hop is dropped, as mail to it would be.
    #[allow(clippy::too_many_arguments, reason = "a worker's own lists, lent one by one so the parcel can be split")]
    #[allow(
        clippy::too_many_lines,
        reason = "one hop's turn, from its receiver's batch to its routing, sharing locals"
    )]
    pub(super) fn hop(
        &self,
        room: &mut Room<'_>,
        hop: &Hop,
        clock: &impl Clock,
        tally: &mut Tally,
        asked: &mut Asked,
        lists: &mut Lists,
    ) {
        let Room { lives, seating, actors, instances, .. } = room;
        let me = hop.to;
        let unhanded = Context { root: hop.root, depth: hop.depth + 1 };
        let (Some(seat), Some(life), Some(held)) = (seating.seated.get(me), lives.life(me), actors.get_mut(me)) else {
            lists.ended_before(asked, me, hop.from, hop.tie, unhanded);
            return;
        };
        let mut stepped = lists.fusing.stepped(me, life.sent());
        let is_live = life.is_live() && !stepped.ended;
        if !is_live {
            lists.ended_before(asked, me, hop.from, hop.tie, unhanded);
            return;
        }
        let Holding::Here(mut actor) = mem::replace(&mut held.actor, Holding::Away) else {
            return;
        };
        let (keeping, waiting, debts) = (&mut held.keeping, &mut held.waiting, &mut held.debts);
        let table = self.since(&lists.fusing, Sees::Run(hop.run));
        if seat.prepares {
            let (seats, puts, arena, gifts) = asked.lent_gifts();
            let holds = Holds { keeping: &mut *keeping, gifts };
            let reads =
                Reads { table: &table, made: &seat.made, seats, puts, holds, most_kept_bytes: self.most_kept_bytes };
            let batch = batch::OneHop { reading: self, waits: waiting, hop, lists, arena };
            actor.prepare(Preparing::new(&batch, instances, reads, stepped.sent));
        }
        let sent_before = stepped.sent;
        let key = CostKey { actor: seat.kind, item: ItemKind::Mail(hop.kind) };
        // Timed whole, as a turn of a waiting item is.
        let (ran_hop, duration_nanos) = tally.measure(key, clock, || {
            asked.next_turn();
            let handled = {
                let table = self.since(&lists.fusing, Sees::Run(hop.run));
                let bytes = lists.fusing.bytes(hop);
                let answering = waiting.answering(hop.tie);
                // An answer to nothing it waits on runs no turn.
                if matches!(answering, Answering::Stray) {
                    return false;
                }
                // The hop's pins lie in the arena the turn writes into, so those it holds are copied out first.
                let mut held = Vec::new();
                asked.arena().pin_copied(hop.sent, 0, &mut held);
                let pins = PinSource::lying(bytes, &held);
                let chain = Chain { root: hop.root, depth: hop.depth };
                let sender_type = SenderType::Stamped(&hop.sent_as);
                let mail = Mail::new(hop.kind, bytes, &pins, hop.from, sender_type, chain, self.read_limit);
                let item = ask::item(mail, answering);
                let turning = Turning::new(
                    me,
                    &seat.path,
                    &seat.above,
                    &table,
                    &seat.made,
                    asked,
                    instances,
                    keeping.keeps(),
                    sent_before,
                    hop.from,
                    chain,
                    hop.tie,
                    hop.due,
                );

                #[cfg(any(test, feature = "harness"))]
                let noted = self.recording.note(&item, me, hop.from, hop.tie, chain.depth, self.read_limit);
                let mut outcome = actor.turn(item, turning);
                let is_tied = !hop.tie.is_tell() || asked.is_tied();
                if is_tied {
                    let chain = Context { root: hop.root, depth: hop.depth + 1 };
                    let filed = (&mut *waiting, &mut *debts, &mut lists.expiring);
                    tied(me, (hop.from, hop.tie, chain, sent_before), filed, asked, &mut outcome);
                }
                #[cfg(any(test, feature = "harness"))]
                noted.finish(me, &seat.path, outside::Ran::Hop, (&outcome, asked.effects()), &mut lists.turned);

                outcome
            };
            let context = Context { root: hop.root, depth: hop.depth + 1 };
            let ran = Ran::of(me, handled, asked, context);
            Self::finish(me, ran, Origin::Hop(hop.run), seating, lives, asked, lists, &mut stepped);

            true
        });
        if ran_hop {
            let sent_count = u32::try_from(stepped.sent.saturating_sub(sent_before)).unwrap_or(u32::MAX);
            lists.flight.push(TurnRecord {
                step: 0,
                depth: hop.depth,
                to: me.id,
                from: hop.from.id,
                item: TurnItem::Mail(hop.kind),
                root: hop.root,
                mail_count: hop.count,
                payload_bytes: u32::try_from(hop.len).unwrap_or(u32::MAX),
                duration_nanos,
                sent_count,
                fused: true,
            });
        }

        lists.fusing.keep(me, stepped);
        held.actor = Holding::Here(actor);
    }

    /// Routes the finished turn `ran` of the actor `me` names into `lists`, and notes in `stepped` what it did: the
    /// mail it sent and whether it ended (ADR-0013).
    ///
    /// Its first send becomes the part's next hop when the part takes one, the actor has spilled no mail to its part,
    /// and the receiver sits in `seating` and is live in `lives`. A turn of a hop, and the turn that made the part's
    /// first hop, are its run, so what they stood up and ended is noted in the run.
    #[allow(clippy::too_many_arguments, reason = "a worker's own lists, lent one by one so the parcel can be split")]
    #[allow(clippy::inline_always, reason = "once for every turn: a call here costs a tenth of a turn, measured")]
    #[inline(always)]
    pub(super) fn finish(
        me: Seated,
        ran: Ran,
        origin: Origin,
        seating: &Seating,
        lives: &lives::Shard,
        asked: &mut Asked,
        lists: &mut Lists,
        stepped: &mut Stepped,
    ) {
        // Most turns stand up no child. What a child sent from its `begin` is put once the turn is routed, behind the
        // spawn that makes its life: the view drops a count for an actor it does not hold.
        let begun_sent = if ran.stood.is_empty() {
            Vec::new()
        } else {
            let buffers = asked.buffers_mut();

            senders(&buffers.mailed, &buffers.jobs).into_iter().filter(|(actor, _)| actor.id != me.id).collect()
        };
        if !ran.stood.is_empty() {
            let stood = ran
                .stood
                .iter()
                .map(|child| (child.id().bits(), (child.path().clone(), child.seated().seat, child.declared())));
            lists.fusing.stood.extend(stood);
        }

        let mut run = match origin {
            Origin::Waiting => None,
            Origin::Hop(run) => Some(run),
        };
        // Once the budget is spent no hop is made, so nothing that decides one need be looked at.
        if lists.fusing.may_hop() {
            let buffers = asked.buffers_mut();
            let gives = !buffers.gifts.is_empty();
            let mailed = &buffers.mailed;
            let mut sends = (0..mailed.len()).filter(|index| is_send_by(&mailed[*index], me));
            // A turn that gives fuses nothing: what it gives reaches its receiver as the receiver's part is folded,
            // after the mail that carries it (ADR-0010).
            let first = if gives {
                None
            } else {
                sends.next()
            };
            let burst = sends.count();
            if let Some(index) = first {
                let Mailed { sent_as, to, count, kind, bytes, tie, due, .. } = mailed[index].clone();
                let hand = hand(to, *stepped, seating, lives, &lists.fusing);
                lists.fusing.hops.count(hand);
                let pieces = bytes.pieces();
                let is_run = pieces > 1;
                lists.fusing.hops.burst += u64::try_from(burst).unwrap_or(u64::MAX) + u64::from(pieces) - 1;
                if hand == Hand::Fuse {
                    let first = if is_run {
                        bytes.piece(0, bytes.each())
                    } else {
                        bytes
                    };
                    let (at, len) = lists.fusing.keep_bytes(asked.arena().read(first).unwrap_or_default());
                    let mailed = &mut asked.buffers_mut().mailed;
                    // Of a run, the first piece is fused and the rest stays mail. The fused send is most often the
                    // turn's last piece of mail, and nothing is moved for it.
                    if is_run && let Some(rest) = bytes.rest() {
                        mailed[index].count += 1;
                        mailed[index].bytes = rest;
                    } else if index + 1 == mailed.len() {
                        mailed.pop();
                    } else {
                        mailed.remove(index);
                    }
                    let context = ran.context;
                    // A fused send from a waiting item begins a run; one from a hop goes on with the hop's.
                    let chain = *run.get_or_insert_with(|| lists.fusing.begin_run());
                    let hop = Hop {
                        to,
                        from: me,
                        sent_as,
                        count,
                        tie,
                        due,
                        root: context.root,
                        depth: context.depth,
                        kind,
                        run: chain,
                        at,
                        len,
                        sent: first,
                    };
                    lists.fusing.wait(hop);
                    stepped.sent = stepped.sent.max(count);
                }
            }
            if !stepped.spilled {
                let mailed = &asked.buffers_mut().mailed;
                stepped.spilled = mailed.iter().any(|mailed| send_into(mailed, me, seating));
            }
        }

        if asked.has_binding_changes() {
            record_binding_changes(asked, run, &mut lists.fusing);
        }
        if let Some(run) = run
            && !ran.stood.is_empty()
        {
            let stood = ran.stood.iter().map(|child| (child.seated(), child.path().clone()));
            lists.fusing.run_mut(run).stand(stood);
        }
        // Most turns of a busy actor ask for nothing, and then there is nothing to route.
        let asked_nothing = asked.asked_nothing() && ran.stood.is_empty();
        let seen = if asked_nothing {
            Seen::default()
        } else {
            lists.route(ran, asked, me.id)
        };
        for (child, sent) in begun_sent {
            let (key, record) = lives::sent(child, sent);
            lists.routes.lives.put(key, record);
        }
        stepped.sent = seen.sent.map_or(stepped.sent, |sent| sent.max(stepped.sent));
        if seen.ends {
            stepped.ended = true;
            if let Some(run) = run {
                lists.fusing.run_mut(run).end(me.id);
            }
        }
    }
}

/// Records rare in-step logical slot bindings and generation counters into `fusing` out of line from `Self::finish`
/// (ADR-0076).
#[cold]
#[inline(never)]
fn record_binding_changes(asked: &Asked, run: Option<usize>, fusing: &mut Fusing) {
    for (slot_id, next_gen) in asked.advanced_generations() {
        fusing.record_generation(slot_id, next_gen);
    }
    for effect in asked.effects() {
        match effect.what() {
            aethereal_actor::What::Bind { slot, target } => {
                let slot_id = child_id(effect.by(), slot);
                fusing.record_bind(slot_id, BindingChange::Bound(*target), run);
            }
            aethereal_actor::What::Unbind { slot } => {
                let slot_id = child_id(effect.by(), slot);
                fusing.record_bind(slot_id, BindingChange::Unbound, run);
            }
            _ => {}
        }
    }
}
