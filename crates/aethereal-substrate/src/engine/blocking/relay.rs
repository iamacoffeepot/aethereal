//! The stand-in in a blocking actor's seat: what takes its items out of the steps, sends its turns apart one at a
//! time, and folds each back into the step it lands in (ADR-0072).

use super::cancel::CancelToken;
use super::snapshot::Snapshot;
use super::work::{BlockingDone, Leaving, Resident};
use super::{BlockingExpired, BlockingLanded, BlockingShard, MOST_BLOCKING_INBOX};
use aethereal_actor::{
    Above, Closing, Declared, Fault, Interrupt, Item, Keeping, Landed, Level, Preparing, Relayed, Runs, Seated, Table,
    Time, Turning,
};
use aethereal_data::{ActorPath, KindId, Plain};
#[cfg(any(test, feature = "harness"))]
use std::any::Any;
use std::collections::VecDeque;
use std::mem;
use std::sync::Arc;

/// The reason a blocking actor ends with when its turn runs past the deadline its type sets: the turn is asked to stop,
/// and the actor's state, which it may have left torn, is dropped unread (ADR-0072).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.engine.deadline_passed")]
pub struct DeadlinePassed;

/// What sits in a blocking actor's seat in place of the actor: it takes each item out of the step it arrives in,
/// hands the actor's turns to the host's crew one at a time, queues what arrives while one is in flight, and folds each
/// back in as a turn of its own (ADR-0072).
///
/// Mail reaches the actor as every actor's does, through its stream, its senders' order kept, and every request it is
/// asked is held here as a debt until its turn answers it, or the engine answers it for an actor that has ended.
pub(in crate::engine) struct Relay {
    declared: &'static Declared,
    me: Seated,
    path: ActorPath,
    above: Above,
    shard: Arc<BlockingShard>,
    state: State,
    /// What arrived while a turn was in flight, in the order it arrived: at most [`MOST_BLOCKING_INBOX`].
    inbox: VecDeque<Relayed>,
    /// The cache group of the crew's thread its last turn ran on, which the next is handed to first (ADR-0011).
    near: usize,
}

/// Where a blocking actor is.
enum State {
    /// In its seat, with no turn in flight.
    Home(Box<Resident>),
    /// Away, with a turn in flight that the token stops.
    Away(Arc<CancelToken>),
    /// Back from its turn, which waits to be folded in: the engine brought it in between steps.
    Back(Box<BlockingDone>),
    /// Gone: a turn of it panicked or ran past its deadline, and its state was dropped unread.
    Gone,
}

impl Relay {
    /// The stand-in for `actor`, sitting in `me`'s seat at `path` beneath `above`, its turns handed out through
    /// `shard`.
    pub(in crate::engine) fn seat(
        actor: Box<dyn Runs>,
        (me, path, above): (Seated, &ActorPath, Above),
        shard: &Arc<BlockingShard>,
    ) -> Self {
        let declared = actor.declared();
        let resident = Resident { actor, keeping: Keeping::default() };

        Self {
            declared,
            me,
            path: path.clone(),
            above,
            shard: Arc::clone(shard),
            state: State::Home(Box::new(resident)),
            inbox: VecDeque::new(),
            near: 0,
        }
    }

    /// Takes in `done`, the actor's turn, brought in between steps, to fold in the turn of the mail the engine brings it
    /// in with: handed back when no turn of it is away, as for an actor its deadline ended.
    pub(super) fn bring_back(&mut self, done: Box<BlockingDone>) -> Result<(), Box<BlockingDone>> {
        if !matches!(self.state, State::Away(_)) {
            return Err(done);
        }
        self.near = done.ran_on_group;
        self.state = State::Back(done);

        Ok(())
    }

    /// How many items wait behind its turn in flight.
    pub(in crate::engine) fn inbox_depth(&self) -> usize {
        self.inbox.len()
    }

    /// The actor's state, as `T`, when it is home between its turns.
    #[cfg(any(test, feature = "harness"))]
    pub(in crate::engine) fn resident<T: 'static>(&self) -> Option<&T> {
        let State::Home(resident) = &self.state else {
            return None;
        };
        let actor: &dyn Any = resident.actor.as_ref();

        actor.downcast_ref()
    }

    /// The snapshot of `table` the turn of `relayed` reads.
    fn snapshot(&self, table: &dyn Table, relayed: &Relayed) -> Snapshot {
        let me = (self.me, &self.path, self.above, self.declared);

        Snapshot::of(table, me, relayed.source(), |visit| relayed.each_pin(visit))
    }

    /// Sends the actor, `resident`, away with its turn of `relayed`, which reads `snapshot`, the actor having sent
    /// `sent` pieces of mail.
    fn leave(&mut self, resident: Resident, relayed: Relayed, snapshot: Snapshot, sent: u64) {
        let cancel = Arc::new(CancelToken::new());
        let started_at = snapshot.now();
        let deadline =
            self.declared.deadline_nanos().map(|nanos| Time::from_nanos(started_at.nanos().saturating_add(nanos)));
        self.state = State::Away(Arc::clone(&cancel));
        self.shard.leave(Leaving {
            relayed,
            resident,
            snapshot,
            cancel,
            me: self.me,
            path: self.path.clone(),
            above: self.above,
            sent,
            started_at,
            deadline,
            near: self.near,
        });
    }

    /// Takes in `item`, which is the actor's own: sent away now when the actor is home, queued behind its turn in flight,
    /// or, past [`MOST_BLOCKING_INBOX`], dropped, a request among them left for the engine to answer as unreplied. What
    /// reaches an actor that has gone is dropped as well, its request answered once it has ended.
    fn take_in(&mut self, item: Item<'_>, mut turning: Turning<'_>) {
        match mem::replace(&mut self.state, State::Gone) {
            State::Home(resident) => {
                let sent = turning.sent();
                let me = (self.me, &self.path, self.above, self.declared);
                let pinned = item.pinned();
                let snapshot =
                    Snapshot::of(turning.table(), me, turning.source(), |visit| pinned.each(|_, pin| visit(pin)));
                let relayed = turning.relay(item);
                self.leave(*resident, relayed, snapshot, sent);
            }
            State::Gone => {}
            away if self.inbox.len() >= MOST_BLOCKING_INBOX => {
                self.state = away;
                turning.logger().log(
                    Level::Warn,
                    format_args!("blocking inbox full at {MOST_BLOCKING_INBOX} items: dropped one, answered unreplied"),
                );
            }
            away => {
                self.state = away;
                self.inbox.push_back(turning.relay(item));
            }
        }
    }

    /// Folds the actor's turn, back between steps, into `turning`, and sends it away with the next item waiting, if
    /// any: answers with how the turn ended, a fault ending the actor.
    fn land(&mut self, done: BlockingDone, turning: Turning<'_>) -> Result<(), Fault> {
        let BlockingDone { resident, landing, .. } = done;
        let panicked = landing.panicked();
        // The next item's snapshot is of the step its turn leaves in: this one's.
        let next = self.inbox.pop_front().map(|relayed| {
            let snapshot = self.snapshot(turning.table(), &relayed);

            (relayed, snapshot)
        });
        let Landed { outcome, puts, sent, closes } = turning.land(landing);
        self.shard.give_back(puts);
        // A turn that panicked may have left its state torn, so it is dropped unread; one that failed, or closed its
        // actor, leaves it whole for its closing turn.
        if panicked {
            self.state = State::Gone;
            return outcome;
        }
        match (next, outcome.is_ok() && !closes) {
            (Some((relayed, snapshot)), true) => self.leave(resident, relayed, snapshot, sent),
            (next, _) => {
                self.state = State::Home(Box::new(resident));
                // What waited behind a turn that ended its actor is dropped, its request answered once it has ended.
                drop(next);
            }
        }

        outcome
    }
}

impl Runs for Relay {
    fn declared(&self) -> &'static Declared {
        self.declared
    }

    fn prepares(&self) -> bool {
        false
    }

    fn prepare(&mut self, _: Preparing<'_>) {}

    fn turn(&mut self, item: Item<'_>, turning: Turning<'_>) -> Result<(), Fault> {
        let own = match &item {
            Item::Mail(mail) => Own::of(mail.kind(), mail.sender_seated(), self.me, self.above),
            Item::Ended(_) | Item::Answer { .. } | Item::Unanswered { .. } => Own::Actor,
        };
        match own {
            Own::Actor => {
                self.take_in(item, turning);
                Ok(())
            }
            Own::Landed => match mem::replace(&mut self.state, State::Gone) {
                State::Back(done) => self.land(*done, turning),
                state => {
                    self.state = state;
                    Ok(())
                }
            },
            Own::Expired => match mem::replace(&mut self.state, State::Gone) {
                State::Away(cancel) => {
                    cancel.cancel();
                    Err(Fault::of_parts(KindId::of::<DeadlinePassed>(), Vec::new()))
                }
                state => {
                    self.state = state;
                    Ok(())
                }
            },
            Own::Interrupt => {
                if let State::Away(cancel) = &self.state {
                    cancel.cancel();
                }
                Ok(())
            }
            Own::Unasked => {
                let mut turning = turning;
                turning.logger().log(Level::Warn, format_args!("interrupt from an actor not its parent: dropped"));
                Ok(())
            }
        }
    }

    fn end(self: Box<Self>, closing: Closing<'_>) -> Result<(), Fault> {
        let Self { state, .. } = *self;
        match state {
            State::Home(resident) => resident.actor.end(closing),
            State::Away(cancel) => {
                cancel.cancel();
                Ok(())
            }
            State::Back(_) | State::Gone => Ok(()),
        }
    }
}

/// What a piece of mail to a blocking actor's seat is to its stand-in.
enum Own {
    /// The actor's own, for its code.
    Actor,
    /// The engine's word that its turn is back, sent as the actor to itself.
    Landed,
    /// The engine's word that its turn ran past its deadline, sent as the actor to itself.
    Expired,
    /// Its parent's ask that its turn in flight stop.
    Interrupt,
    /// An ask that its turn stop from an actor that is not its parent, which none but its parent may ask.
    Unasked,
}

impl Own {
    /// What mail of `kind` from `source` is to the stand-in of `me`, beneath `above`.
    fn of(kind: KindId, source: Seated, me: Seated, above: Above) -> Self {
        let parent = match above {
            Above::Actor(parent, _) | Above::Elsewhere(parent) => Some(parent),
            Above::Chassis => None,
        };
        let is_own = source == me;
        if is_own && kind == KindId::of::<BlockingLanded>() {
            Self::Landed
        } else if is_own && kind == KindId::of::<BlockingExpired>() {
            Self::Expired
        } else if kind == KindId::of::<Interrupt>() && parent == Some(source) {
            Self::Interrupt
        } else if kind == KindId::of::<Interrupt>() {
            Self::Unasked
        } else {
            Self::Actor
        }
    }
}
