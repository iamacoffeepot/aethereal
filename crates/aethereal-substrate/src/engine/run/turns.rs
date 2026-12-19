//! Running an actor's queued turns for a step.

use super::super::ask::Answering;
use super::super::batch;
use super::super::costs::{CostKey, Tally};
use super::super::fuse::Stepped;
#[cfg(any(test, feature = "harness"))]
use super::super::outside;
use super::super::route::{Lists, Ran};
use super::super::since::Sees;
use super::super::{Holding, Reading, Room, SLICE_EVERY, Work, item_kind};
use super::{Origin, Slice, tied};
use crate::flight::{TurnItem, TurnRecord};
use crate::stream::Handed;
use crate::{Clock, State, lives};
use aethereal_actor::{Asked, Chain, Holds, Item, PinSource, Preparing, Reads, Seated, Turning, Unanswered};
use std::mem;

impl Reading<'_> {
    /// The turns of the actor `me` names in `parcel` that `work` asks for, each measured into `tally`, what they
    /// ask for added to `asked` and routed into `lists`. The actor is taken out of its seat while its turns
    /// run, and put back, or its seat freed once its closing turn has run. Nothing when another actor sits there.
    #[allow(clippy::too_many_arguments, reason = "a worker's own lists, lent one by one so the parcel can be split")]
    #[allow(
        clippy::too_many_lines,
        reason = "one actor's turns in a step, each sharing the run's locals with the next"
    )]
    pub(super) fn turns(
        &self,
        room: &mut Room<'_>,
        me: Seated,
        work: Work,
        clock: &impl Clock,
        tally: &mut Tally,
        asked: &mut Asked,
        lists: &mut Lists,
    ) {
        let Room { streams, lives, seating, actors, instances, .. } = room;
        let (Some(seat), Some(life), Some(held)) = (seating.seated.get(me), lives.life(me), actors.get_mut(me)) else {
            return;
        };
        let Holding::Here(mut actor) = mem::replace(&mut held.actor, Holding::Away) else {
            return;
        };
        let (keeping, waiting, debts) = (&mut held.keeping, &mut held.waiting, &mut held.debts);
        let kind = seat.kind;

        match (work, life.state()) {
            (Work::Closing, State::Ending(ending)) => {
                self.closing(
                    actor,
                    me,
                    seat,
                    life.sent(),
                    ending,
                    clock,
                    tally,
                    asked,
                    instances,
                    keeping,
                    waiting,
                    debts,
                    lists,
                );
                lists.lose_arriving(keeping);
                // What it held and never answered is answered for it: it has ended.
                for debt in debts.take_all() {
                    lists.unanswered(asked, me, debt.asker, debt.request, Unanswered::Ended, debt.chain);
                }
                // Whatever reaches an actor that has gone is dropped when the engine would hand it over.
                seating.seated.remove(me);
                lists.freed.push(me.seat);
                actors.remove(me);
            }
            (Work::Items(run), State::Live) => {
                let sent_before = life.sent();
                let fresh = Stepped { sent: sent_before, spilled: false, ended: false };
                let mut stepped = if lists.fusing.is_open() {
                    lists.fusing.stepped(me, sent_before)
                } else {
                    fresh
                };
                // An actor that sends is kept to its slice, the rest of its items carried over, so what it sends
                // runs on other workers while it goes on; one that sends nothing would only take more steps. Its
                // items are prepared in batches, each the turns between two looks at the clock, so the slice ends
                // only where a batch does.
                let mut slice = Slice::new(self.slice);
                let mut pieces = streams.items(&run);
                let carried = streams.carried();
                let pins = PinSource::step(self.mail, carried, streams.carried_pins());
                let mut is_spent = false;
                while let Some(handed) = pieces.next() {
                    // A batch is prepared once its first item is in hand, so it holds at least one.
                    let begins_batch = slice.taken.is_multiple_of(SLICE_EVERY);
                    let is_prepared = begins_batch && seat.prepares;
                    if is_prepared {
                        let batch = batch::Waiting {
                            reading: self,
                            waits: waiting,
                            first: handed,
                            rest: &pieces,
                            carried,
                            pins: &pins,
                        };
                        let table = self.since(&lists.fusing.stood, Sees::Step);
                        let (seats, puts, _, gifts) = asked.lent_gifts();
                        let holds = Holds { keeping: &mut *keeping, gifts };
                        let reads = Reads {
                            table: &table,
                            made: &seat.made,
                            seats,
                            puts,
                            holds,
                            most_kept_bytes: self.most_kept_bytes,
                        };
                        actor.prepare(Preparing::new(&batch, instances, reads, stepped.sent));
                    }
                    // A turn is timed whole, from the item handed to what it asked for routed: what it costs the
                    // worker, beyond what the actor's code takes.
                    let sent_at_turn_start = stepped.sent;
                    let (recorded, duration_nanos) =
                        tally.measure(CostKey { actor: kind, item: item_kind(handed) }, clock, || {
                            let table = self.since(&lists.fusing.stood, Sees::Step);
                            asked.next_turn();
                            let source = handed.source();
                            let tie = handed.tie();
                            let answering = waiting.answering(tie);
                            // An answer to nothing it waits on runs no turn, so nothing takes what it carries (ADR-0010).
                            if matches!(answering, Answering::Stray) {
                                lists.drop_untaken(me, keeping, handed);
                                return None;
                            }
                            let (item, context) = batch::read(handed, self, carried, &pins, answering);
                            let payload_bytes = match &item {
                                Item::Mail(mail) | Item::Answer { mail, .. } | Item::Unanswered { mail, .. } => {
                                    u32::try_from(mail.bytes().len()).unwrap_or(u32::MAX)
                                }
                                Item::Ended(_) => 0,
                            };
                            let (flight_item, mail_count) = match handed {
                                Handed::Mail { id, envelope, .. } => (TurnItem::Mail(envelope.kind), id.count),
                                Handed::Ended { .. } => (TurnItem::Ended, 0),
                            };
                            // The item sits one above what the turn sends in its chain.
                            let chain = Chain { root: context.root, depth: context.depth - 1 };
                            let mut turning = Turning::new(
                                me,
                                &seat.path,
                                seat.above,
                                &table,
                                &seat.made,
                                asked,
                                instances,
                                keeping.keeps(),
                                stepped.sent,
                                source,
                                chain,
                                tie,
                                handed.due(),
                            );
                            if let Handed::Mail { id, .. } = handed {
                                turning = turning.with_mail(id);
                            }
                            #[cfg(any(test, feature = "harness"))]
                            let noted = self.recording.note(&item, me, source, tie, chain.depth, self.read_limit);
                            let mut outcome = actor.turn(item, turning);
                            // Most turns are of plain mail, and ask and hold nothing.
                            let is_tied = !tie.is_tell() || asked.is_tied();
                            if is_tied {
                                let filed = (&mut *waiting, &mut *debts, &mut lists.expiring);
                                tied(me, (source, tie, context, stepped.sent), filed, asked, &mut outcome);
                            }
                            #[cfg(any(test, feature = "harness"))]
                            noted.finish(
                                me,
                                &seat.path,
                                outside::Ran::Waiting,
                                (&outcome, asked.effects()),
                                &mut lists.turned,
                            );
                            lists.drop_untaken(me, keeping, handed);
                            let ran = Ran::of(me, outcome, asked, context);

                            Self::finish(me, ran, Origin::Waiting, seating, lives, asked, lists, &mut stepped);

                            Some((source.id, flight_item, chain, mail_count, payload_bytes))
                        });
                    if let Some((from, item, chain, mail_count, payload_bytes)) = recorded {
                        let sent_count =
                            u32::try_from(stepped.sent.saturating_sub(sent_at_turn_start)).unwrap_or(u32::MAX);
                        lists.flight.push(TurnRecord {
                            step: 0,
                            depth: chain.depth,
                            to: me.id,
                            to_kind: kind,
                            from,
                            item,
                            root: chain.root,
                            mail_count,
                            payload_bytes,
                            duration_nanos,
                            sent_count,
                            fused: false,
                        });
                    }
                    if stepped.ended {
                        break;
                    }
                    let has_sent = stepped.sent > sent_before;
                    is_spent = slice.is_spent(clock) && has_sent;
                    if is_spent {
                        break;
                    }
                }
                // What it was handed behind the turn that ended it is never handed to it.
                if stepped.ended {
                    lists.unhanded_all(asked, me, pieces);
                }
                if is_spent && !stepped.ended {
                    streams.carry(&run, slice.taken, self.mail);
                    lists.fusing.carry(me.id.bits());
                }
                // An actor its part may still fuse to is kept, and what it sent is noted once the part has run.
                if lists.fusing.is_open() {
                    lists.fusing.keep(me, stepped);
                } else if stepped.sent > sent_before {
                    let (key, record) = lives::sent(me, stepped.sent);
                    lists.routes.lives.put(key, record);
                }
                held.actor = Holding::Here(actor);
            }
            // A plan gives a closing turn only to an actor that has ended, and items only to a live one.
            _ => held.actor = Holding::Here(actor),
        }
    }
}
