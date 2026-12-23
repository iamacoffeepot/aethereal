//! One blocking turn as the engine hands it to its host's crew, and what comes back once it has run (ADR-0072).

use super::BlockingShard;
use super::cancel::CancelToken;
use super::snapshot::Snapshot;
use crate::Clock;
use aethereal_actor::{Above, Apart, Arena, Instances, Keeping, Landing, Puts, Relayed, Runs, Seated, Time};
use aethereal_data::{ActorPath, KindId};
use std::sync::Arc;

/// One blocking turn, whole: the actor, its item, and the snapshot of the step its item was handed in, owning all it
/// reads, so any thread may run it while the steps go on without it (ADR-0072). A
/// [`BlockingRunner`](super::BlockingRunner) is handed it and calls [`Self::run`] once.
pub struct BlockingWork {
    leaving: Leaving,
    puts: Puts,
    /// Which engine of the process the actor's blobs are pinned in.
    engine: u32,
    most_kept_bytes: usize,
    shard: Arc<BlockingShard>,
}

/// A blocking actor where it lives between its turns: its code and state, the buffers it keeps, and the instances its
/// code runs in, its own, so a guest's blocking actor runs in an instance no other actor shares, kept warm from turn to
/// turn and dropped with it (ADR-0015, ADR-0042, ADR-0072). A native actor loads nothing into them.
pub(super) struct Resident {
    pub(super) actor: Box<dyn Runs>,
    pub(super) keeping: Keeping,
    pub(super) instances: Instances,
}

/// A blocking turn that has run, as the shard's feed holds it until the next bring: the actor, what the turn asked
/// for, and the cache group of the crew's thread it ran on, which the actor's next turn is handed to first (ADR-0011,
/// ADR-0072).
pub(super) struct BlockingDone {
    pub(super) me: Seated,
    pub(super) resident: Resident,
    pub(super) landing: Landing,
    pub(super) ran_on_group: usize,
    /// Actual worker execution time in nanoseconds when measured by the host's clock.
    pub(super) elapsed_nanos: Option<u64>,
}

/// A blocking turn as it leaves its seat in a step, for the engine to hand to its host between steps.
pub(super) struct Leaving {
    pub(super) relayed: Relayed,
    pub(super) resident: Resident,
    pub(super) snapshot: Snapshot,
    pub(super) cancel: Arc<CancelToken>,
    pub(super) me: Seated,
    pub(super) kind: KindId,
    pub(super) path: ActorPath,
    pub(super) above: Above,
    /// How many pieces of mail the actor had sent as the turn left.
    pub(super) sent: u64,
    /// The time of the step it left in, and when its type's deadline ends it: none for a type that sets none.
    pub(super) started_at: Time,
    pub(super) deadline: Option<Time>,
    /// The cache group of the crew's thread the actor's last turn ran on, nought before its first (ADR-0011).
    pub(super) near: usize,
}

impl BlockingWork {
    /// The turn `leaving` describes, putting its blobs through `puts`, in the engine numbered `engine` whose actors
    /// keep at most `most_kept_bytes` of buffers, its outcome pushed onto `shard`.
    pub(super) const fn new(
        leaving: Leaving,
        puts: Puts,
        (engine, most_kept_bytes): (u32, usize),
        shard: Arc<BlockingShard>,
    ) -> Self {
        Self { leaving, puts, engine, most_kept_bytes, shard }
    }

    /// The token that stops the turn: what a host that can stop the turn's code from outside it registers its own stop
    /// with, through [`CancelToken::on_cancel`] (ADR-0072).
    #[must_use]
    pub const fn cancel_token(&self) -> &Arc<CancelToken> {
        &self.leaving.cancel
    }

    /// The actor whose turn it is.
    #[must_use]
    pub const fn actor(&self) -> Seated {
        self.leaving.me
    }

    /// The path of the actor whose turn it is: for a runner that hands turns out by what their actors are.
    #[must_use]
    pub const fn path(&self) -> &ActorPath {
        &self.leaving.path
    }

    /// Runs the turn on this thread, which belongs to the cache group numbered `ran_on_group` on the host, nought where
    /// it has none. A panic of its code is caught, and its actor ended for it once the turn is brought in. What the
    /// turn asked for is pushed onto the engine's feed of blocking turns, and the host woken, as a job's outcome is
    /// (ADR-0018, ADR-0072).
    pub fn run(self, ran_on_group: usize) {
        self.execute(ran_on_group, || None);
    }

    /// Runs the turn on this thread and records its actual execution time from `clock` for virtual-time fair
    /// scheduling (ADR-0072).
    pub fn run_with_clock(self, ran_on_group: usize, clock: &impl Clock) {
        let began = clock.nanos();
        self.execute(ran_on_group, || Some(clock.nanos().saturating_sub(began)));
    }

    /// Shared execution path for [`Self::run`] and [`Self::run_with_clock`].
    fn execute(self, ran_on_group: usize, elapsed: impl FnOnce() -> Option<u64>) {
        let Self { leaving, puts, engine, most_kept_bytes, shard } = self;
        let Leaving { relayed, mut resident, snapshot, cancel, me, path, above, sent, .. } = leaving;
        let apart = Apart {
            me,
            path: &path,
            above: &above,
            table: &snapshot,
            keeping: &mut resident.keeping,
            instances: &mut resident.instances,
            sent,
            cancel: &*cancel,
            engine,
            arena: Arena::new(0),
            puts,
            most_kept_bytes,
        };
        let landing = relayed.turn(&mut *resident.actor, apart);
        let elapsed_nanos = elapsed();
        shard.finish(BlockingDone { me, resident, landing, ran_on_group, elapsed_nanos });
    }
}
