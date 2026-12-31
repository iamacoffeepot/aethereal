//! The stand-in in a blocking actor's seat: what takes its items out of the steps, sends its turns apart one at a
//! time, and folds each back into the step it lands in (ADR-0072).

use super::cancel::CancelToken;
use super::snapshot::Snapshot;
use super::work::{BlockingDone, Leaving, Resident};
use super::{BlockingExpired, BlockingLanded, BlockingShard, MOST_BLOCKING_INBOX};
#[cfg(any(test, feature = "harness"))]
use aethereal_actor::PoolStats;
use aethereal_actor::{
    Above, BlobId, Broken, Bytes, Cancelled, Check, Closing, DeclaredRef, Fault, Instances, Interrupt, Item, Keeping,
    Landed, Level, Moving, Preparing, Relayed, Runs, Seated, Staged, Stored, Table, Time, Turning, Unstaged, Upgrade,
    pins,
};
use aethereal_data::{ActorPath, Digest, KindId, Plain};
#[cfg(any(test, feature = "harness"))]
use std::any::Any;
use std::collections::{BTreeMap, VecDeque};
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
    /// What the actor's type declares: of the code it runs now, which a move onto its kind's head changes (ADR-0054).
    declared: DeclaredRef,
    /// Whether the actor's code moves onto its kind's head, as a guest's does: fixed as it is seated, and known while
    /// its turn is in flight, as the actor is not here to ask (ADR-0054).
    moves: bool,
    me: Seated,
    path: ActorPath,
    above: Above,
    shard: Arc<BlockingShard>,
    state: State,
    /// What arrived while a turn was in flight, in the order it arrived: at most [`MOST_BLOCKING_INBOX`].
    inbox: VecDeque<Relayed>,
    /// Blobs currently pinned in the actor's own state, so every snapshot built for its turns can read them without
    /// rescanning its state or copying their bytes (ADR-0014, ADR-0072).
    held_blobs: BTreeMap<BlobId, HeldBlob>,
    /// The cache group of the crew's thread its last turn ran on, which the next is handed to first (ADR-0011).
    near: usize,
}

/// One blob currently pinned by the blocking actor's state, with its reference count inside that state and where its
/// bytes currently live.
struct HeldBlob {
    count: usize,
    source: HeldSource,
}

/// Where a held blob's bytes currently live.
enum HeldSource {
    /// Folded into the engine's blob store.
    InStore,
    /// Put by a just-landed blocking turn before the step folds it into the store.
    Pending { stored: Arc<Stored>, hash: Option<Digest> },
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
    /// The stand-in for `actor`, which keeps `keeping`, what its `begin` took among it, sitting in `me`'s seat at `path`
    /// beneath `above`, its turns handed out through `shard`.
    pub(in crate::engine) fn seat(
        mut actor: Box<dyn Runs>,
        keeping: Keeping,
        (me, path, above): (Seated, &ActorPath, Above),
        shard: &Arc<BlockingShard>,
    ) -> Self {
        let declared = actor.declared();
        let moves = actor.moving().is_some();
        let mut instances = shard.instances();
        let mut held_blobs = BTreeMap::new();
        actor.state_pins(&mut instances, &mut |id| {
            let entry = held_blobs.entry(id).or_insert(HeldBlob { count: 0, source: HeldSource::InStore });
            entry.count += 1;
        });
        let resident = Resident { actor, keeping, instances };

        Self {
            declared,
            moves,
            me,
            path: path.clone(),
            above,
            shard: Arc::clone(shard),
            state: State::Home(Box::new(resident)),
            inbox: VecDeque::new(),
            held_blobs,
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

    /// How many resources the actor keeps, its own or arriving for it, when it is home between its turns: none while a
    /// turn has them away (ADR-0010).
    #[cfg(any(test, feature = "harness"))]
    pub(in crate::engine) fn resident_resources(&self) -> usize {
        match &self.state {
            State::Home(resident) => resident.keeping.count(),
            State::Away(_) | State::Back(_) | State::Gone => 0,
        }
    }

    /// What the pool of the actor's buffers has done, when it is home between its turns: nothing while a turn has it away
    /// (ADR-0042).
    #[cfg(any(test, feature = "harness"))]
    pub fn resident_pool_stats(&self) -> PoolStats {
        match &self.state {
            State::Home(resident) => resident.keeping.pool_stats(),
            State::Away(_) | State::Back(_) | State::Gone => PoolStats::default(),
        }
    }

    /// Rebuilds [`Self::held_blobs`] from the resident actor's current state pins while home.
    fn refresh_held_blobs(&mut self) {
        self.held_blobs.clear();
        if let State::Home(resident) = &mut self.state {
            resident.actor.state_pins(&mut resident.instances, &mut |id| {
                let entry = self.held_blobs.entry(id).or_insert(HeldBlob { count: 0, source: HeldSource::InStore });
                entry.count += 1;
            });
        }
    }

    /// Applies `state_pins` and `held_puts` from a landed blocking turn to [`Self::held_blobs`].
    fn apply_state_pins(
        &mut self,
        state_pins: Vec<pins::Change>,
        held_puts: Vec<(BlobId, Arc<Stored>, Option<Digest>)>,
    ) {
        for (id, by) in state_pins {
            if by > 0 {
                let add = usize::try_from(by).unwrap_or(usize::MAX);
                let entry = self.held_blobs.entry(id).or_insert(HeldBlob { count: 0, source: HeldSource::InStore });
                entry.count = entry.count.saturating_add(add);
            } else if by < 0 {
                let sub = usize::try_from(by.unsigned_abs()).unwrap_or(usize::MAX);
                if let Some(entry) = self.held_blobs.get_mut(&id) {
                    debug_assert!(entry.count >= sub, "blocking relay held-blob count underflow for {id:?}");
                    entry.count = entry.count.saturating_sub(sub);
                    if entry.count == 0 {
                        self.held_blobs.remove(&id);
                    }
                }
            }
        }
        for (id, stored, hash) in held_puts {
            if let Some(entry) = self.held_blobs.get_mut(&id) {
                entry.source = HeldSource::Pending { stored, hash };
            }
        }
    }

    /// Adds every blob currently pinned in the actor's state into `snapshot`, dropping any pending handle once the
    /// store holds the blob so buffer recycling on sweep stays intact (ADR-0014, ADR-0042, ADR-0072).
    fn share_held(&mut self, table: &dyn Table, snapshot: &mut Snapshot) {
        for (&id, held) in &mut self.held_blobs {
            if let Some((stored, hash)) = table.shared(id) {
                held.source = HeldSource::InStore;
                snapshot.share_direct(id, stored, hash);
            } else if let HeldSource::Pending { stored, hash } = &held.source {
                snapshot.share_direct(id, Arc::clone(stored), *hash);
            }
        }
    }

    /// The snapshot of `table` the turn of `relayed` reads.
    fn snapshot(&mut self, table: &dyn Table, relayed: &Relayed) -> Snapshot {
        let me = (self.me, &self.path, &self.above, self.declared.clone());
        let mut snapshot = Snapshot::of(table, me, relayed.source(), |visit| relayed.each_pin(visit));
        self.share_held(table, &mut snapshot);

        snapshot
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
            kind: self.declared.id(),
            path: self.path.clone(),
            above: self.above.clone(),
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
            State::Home(mut resident) => {
                turning.hand_buffers(&mut resident.keeping);
                let sent = turning.sent();
                let table = turning.table();
                let me = (self.me, &self.path, &self.above, self.declared.clone());
                let mut snapshot = Snapshot::of(table, me, turning.source(), |visit| item.each_pin(visit));
                self.share_held(table, &mut snapshot);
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
    fn land(&mut self, done: BlockingDone, mut turning: Turning<'_>) -> Result<(), Fault> {
        let BlockingDone { mut resident, landing, .. } = done;
        turning.hand_buffers(&mut resident.keeping);
        let panicked = landing.panicked();
        let table = turning.table();
        let Landed { outcome, puts, sent, closes, state_pins, held_puts } = turning.land(landing);
        self.shard.give_back(puts);
        // A turn that panicked may have left its state torn, so it is dropped unread; one that failed, or closed its
        // actor, leaves it whole for its closing turn.
        if panicked {
            self.held_blobs.clear();
            self.state = State::Gone;
            return outcome;
        }
        if outcome.is_err() || closes {
            self.held_blobs.clear();
            self.state = State::Home(Box::new(resident));
            return outcome;
        }
        self.apply_state_pins(state_pins, held_puts);
        // The next item's snapshot is of the step its turn leaves in: this one's, with updated held blobs.
        if let Some(relayed) = self.inbox.pop_front() {
            let snapshot = self.snapshot(table, &relayed);
            self.leave(resident, relayed, snapshot, sent);
        } else {
            self.state = State::Home(Box::new(resident));
        }

        outcome
    }
}

impl Runs for Relay {
    fn declared(&self) -> DeclaredRef {
        self.declared.clone()
    }

    fn prepares(&self) -> bool {
        false
    }

    fn prepare(&mut self, _: Preparing<'_>) {}

    fn turn(&mut self, item: Item<'_>, turning: Turning<'_>) -> Result<(), Fault> {
        let own = match &item {
            Item::Mail(mail) => Own::of(mail.kind(), mail.sender_seated(), self.me, &self.above),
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
                    self.held_blobs.clear();
                    cancel.cancel();
                    Err(Fault::bare::<DeadlinePassed>())
                }
                state => {
                    self.state = state;
                    Ok(())
                }
            },
            Own::Interrupt => match mem::replace(&mut self.state, State::Gone) {
                State::Away(cancel) => {
                    self.held_blobs.clear();
                    cancel.cancel();
                    Err(Fault::bare::<Cancelled>())
                }
                State::Home(resident) => {
                    self.held_blobs.clear();
                    self.state = State::Home(resident);
                    Err(Fault::bare::<Cancelled>())
                }
                State::Back(done) => {
                    self.held_blobs.clear();
                    let BlockingDone { resident, landing, .. } = *done;
                    let puts = turning.discard(landing);
                    self.shard.give_back(puts);
                    drop(resident);
                    Err(Fault::bare::<Cancelled>())
                }
                State::Gone => Ok(()),
            },
            Own::Unasked => {
                let mut turning = turning;
                turning.logger().log(Level::Warn, format_args!("interrupt from an actor not its parent: dropped"));
                Ok(())
            }
        }
    }

    fn end(self: Box<Self>, closing: Closing<'_>) -> Result<(), Fault> {
        let Self { state, held_blobs, .. } = *self;
        drop(held_blobs);
        match state {
            // Its closing turn runs in its own instances, and reaches its own resources, as its turns did: both go with
            // it.
            State::Home(resident) => {
                let Resident { actor, mut keeping, mut instances } = *resident;
                actor.end(closing.lent(&mut instances, keeping.keeps()))
            }
            State::Away(cancel) => {
                cancel.cancel();
                Ok(())
            }
            State::Back(_) | State::Gone => Ok(()),
        }
    }

    fn discard(self: Box<Self>, _instances: &mut Instances) {
        let Self { state, held_blobs, .. } = *self;
        drop(held_blobs);
        match state {
            State::Home(resident) => {
                let Resident { actor, mut instances, .. } = *resident;
                actor.discard(&mut instances);
            }
            State::Away(cancel) => cancel.cancel(),
            State::Back(_) | State::Gone => {}
        }
    }

    /// The stand-in itself, when the actor's code moves, as a guest's does: it moves the actor between its turns, and
    /// holds its publish's group while a turn is away (ADR-0054, ADR-0072).
    fn moving(&mut self) -> Option<&mut dyn Moving> {
        if !self.moves {
            return None;
        }

        Some(self)
    }
}

/// A blocking guest moves onto its kind's head between its turns, in its own instances, never its part's: while a turn
/// is away its state is with the turn, so it answers that its group waits for it, and its group is asked again after
/// the next step, as the turn lands (ADR-0054, ADR-0072). The part's `instances` each call is lent are not its.
impl Moving for Relay {
    /// Behind while a turn is away or back to fold, as it cannot be asked then, so its group waits for it to land;
    /// never once it has gone.
    fn is_behind(&mut self, head: BlobId, _: &mut Instances) -> bool {
        match &mut self.state {
            State::Home(resident) => resident.moving(|moving, instances| moving.is_behind(head, instances), false),
            State::Away(_) | State::Back(_) => true,
            State::Gone => false,
        }
    }

    /// `Later` while a turn is away or back to fold, so its group waits on it.
    fn ask(&mut self, _: &mut Instances) -> Result<Upgrade, Broken> {
        match &mut self.state {
            State::Home(resident) => resident.moving(|moving, instances| moving.ask(instances), Ok(Upgrade::Later)),
            State::Away(_) | State::Back(_) | State::Gone => Ok(Upgrade::Later),
        }
    }

    /// Staged only when it is home: a group is staged in the same look its guests answered `Now` in, so one that left
    /// since is not, and its group is looked at again after the next step, nothing having ended.
    fn stage(&mut self, head: &Bytes, _: &mut Instances, check: Check<'_>) -> Result<Staged, Unstaged> {
        let away = Err(Unstaged::Broke(Broken { ended: Vec::new() }));
        let State::Home(resident) = &mut self.state else {
            return away;
        };
        let staged = resident.moving(|moving, instances| moving.stage(head, instances, check), away);
        // Staging moves a guest out of its instance into `Lives::Out`, which may carry multiple host pins per blob.
        self.refresh_held_blobs();

        staged
    }

    /// Its code, and what its type declares, are its new code's from now on.
    fn commit(&mut self, staged: Staged, _: &mut Instances) {
        let State::Home(resident) = &mut self.state else {
            return;
        };
        resident.moving(|moving, instances| moving.commit(staged, instances), ());
        self.declared = resident.actor.declared();
        self.refresh_held_blobs();
    }

    fn unstage(&mut self, staged: Staged, _: &mut Instances) {
        if let State::Home(resident) = &mut self.state {
            resident.moving(|moving, instances| moving.unstage(staged, instances), ());
        }
    }
}

impl Resident {
    /// What `run` answers of the actor's code as it moves, lent its own instances: `otherwise` when its code never
    /// moves.
    fn moving<R>(&mut self, run: impl FnOnce(&mut dyn Moving, &mut Instances) -> R, otherwise: R) -> R {
        let Self { actor, instances, .. } = self;

        actor.moving().map_or(otherwise, |moving| run(moving, instances))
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
    fn of(kind: KindId, source: Seated, me: Seated, above: &Above) -> Self {
        let parent = match above {
            Above::Actor(parent, _) | Above::Elsewhere(parent) => Some(*parent),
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
