//! Running an actor's closing turn.

use super::super::ask::Waiting;
use super::super::costs::{CostKey, ItemKind, Tally};
use super::super::debts::Debts;
use super::super::route::{Lists, Ran};
use super::super::since::Sees;
use super::super::{Reading, Sitting};
use super::{is_send_by, keep_lines, why};
use crate::flight::{TurnItem, TurnRecord};
use crate::{Clock, Context};
use aethereal_actor::{Asked, Closing, Effect, How, Instances, Keeping, Runs, Seated, What};

impl Reading<'_> {
    /// The closing turn of the actor `me` names, sitting as `sitting` says, which has sent `sent` pieces of mail and
    /// whose life ended as `ending` says: measured into `tally`, what it asks for added to `asked` and routed into
    /// `lists`, with each job it still waits on in `waiting` cancelled, and the debts it answered taken out of `debts`.
    #[allow(clippy::too_many_arguments, reason = "a worker's own lists, lent one by one so the parcel can be split")]
    pub(super) fn closing(
        &self,
        actor: Box<dyn Runs>,
        me: Seated,
        sitting: &Sitting,
        sent: u64,
        ending: &(How, Context),
        clock: &impl Clock,
        tally: &mut Tally,
        asked: &mut Asked,
        instances: &mut Instances,
        keeping: &mut Keeping,
        waiting: &Waiting,
        debts: &mut Debts,
        lists: &mut Lists,
    ) {
        let (how, context) = ending;
        // Timed whole, as a turn of a waiting item is.
        let (sent_count, duration_nanos) =
            tally.measure(CostKey { actor: sitting.kind, item: ItemKind::Closing }, clock, || {
                asked.next_turn();
                let why = why(how);
                let (path, above, keeps) = (&sitting.path, sitting.above, keeping.keeps());
                // A closing turn reads the step as any turn of it does: its blobs and its time.
                let table = self.since(&lists.fusing.stood, Sees::Step);
                let closing = Closing::new(me, path, above, &table, asked, instances, keeps, sent, why);
                let mut ended = actor.end(closing);
                // Most closing turns answer nothing they held.
                if asked.has_owes() {
                    debts.settle_closing(me, *context, asked, &mut ended);
                }
                #[cfg(any(test, feature = "harness"))]
                self.recording.closing(
                    me,
                    (&sitting.path, context.depth),
                    why,
                    (&ended, asked.effects()),
                    &mut lists.turned,
                );
                let buffers = asked.buffers_mut();
                // A closing turn that fails asks for nothing: only its log lines are kept, and the engine adds
                // its fault to them (ADR-0009). Either way the engine adds that the actor's life is over, after
                // what the turn sent.
                if let Err(fault) = ended {
                    keep_lines(buffers, me);
                    buffers.effects.push(Effect::new(me, What::EndFailed(fault)));
                }
                // Every reliance it held is let go of as its life ends, those its closing turn took among them (ADR-0054).
                keeping.release(me, &mut buffers.effects);
                buffers.effects.push(Effect::new(me, What::Ended(how.clone())));
                // Its jobs are cancelled whether its closing turn failed or not: their contexts go with it (ADR-0018).
                waiting.cancel_jobs(me, &mut buffers.cancelled);
                let sends = buffers.mailed.iter().filter(|mailed| is_send_by(mailed, me)).count();
                if lists.fusing.may_hop() {
                    lists.fusing.hops.closing += u64::try_from(sends).unwrap_or(u64::MAX);
                }

                let ran = Ran { stood: Vec::new(), context: *context };
                lists.route(ran, asked, me.id);

                u32::try_from(sends).unwrap_or(u32::MAX)
            });
        lists.flight.push(TurnRecord {
            step: 0,
            depth: context.depth,
            to: me.id,
            to_kind: sitting.kind,
            from: me.id,
            item: TurnItem::Closing,
            root: context.root,
            mail_count: 0,
            payload_bytes: 0,
            duration_nanos,
            sent_count,
            fused: false,
        });
    }
}
