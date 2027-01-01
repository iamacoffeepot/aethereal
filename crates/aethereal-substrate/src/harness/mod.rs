//! A harness: a host and its outside, which a test owns and steps, asking and being asked as any actor is (ADR-0036).

mod desk;
#[cfg(test)]
mod tests;

pub use crate::engine::outside::{Arrival, AskedToMove, Handed, Jobbed, Outside, Ran, Turned};
pub use desk::{Benched, Desk, DeskRunning, desk};

use crate::engine::outside::{Reached, Unsent};
use crate::program::{Bootstraps, Builds, Program, ProgramError};
use crate::{Clock, Engine};
use aethereal_actor::{
    Actor, ActorRef, Actors, Admits, Answered, Bytes, Carries, Declared, ErasedActorRef, Fits, Handled, Handles,
    Ordered, Owed, PoolStats, Protocol, ProtocolRef, Proven, Reaches, Refused, Relied, Relying, Root, Seated, Table,
    Tie, Time, Unanswered, Utf8, WallTime,
};
use aethereal_data::{ActorId, ActorPath, Decode, DecodeError, Encode, EncodeError, Kind, KindId, PathSegment};
use core::any;
use core::marker::PhantomData;
use core::sync::atomic::{AtomicU64, Ordering};
use core::time::Duration;
use crossbeam_queue::SegQueue;
use std::collections::VecDeque;
use std::sync::Arc;
use std::thread;
use std::time::Instant;

/// How long a harness's waiting verbs go on before they refuse.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Budget {
    /// A count of steps: for a run the test alone moves, the same every time.
    Steps(u64),
    /// Real time: for a host whose own threads do work the test waits on.
    Real(Duration),
    /// No timeout: waits until the expected arrival lands.
    Unlimited,
}

/// A host a harness steps (ADR-0036).
pub trait Steps {
    /// How long a waiting verb goes on over this host by default.
    const BUDGET: Budget;

    /// The engine, between steps.
    fn engine(&mut self) -> &mut Engine;

    /// Brings in what is waiting, and runs one step.
    fn run_step(&mut self);

    /// Waits while the engine is idle during a real-time or unlimited wait, for at most `remaining` (or until woken
    /// when `None`). Defaults to yielding the current thread.
    fn park_idle(&mut self, _remaining: Option<Duration>) {
        thread::yield_now();
    }
}

/// A clock that never moves, so every turn is measured as taking no time: for a test that steps an engine itself, and is
/// about what its turns leave rather than how long they take.
#[derive(Debug, Clone, Copy)]
pub struct Stopped;

impl Clock for Stopped {
    fn nanos(&self) -> u64 {
        0
    }
}

/// The clock a bench's turns are timed by, which moves `turn_nanos` each time it is read: the engine reads it once as a
/// turn begins and once as it ends, so every turn is measured as that long.
///
/// A [`Clock`] is `Sync` and read through `&self`, so the time it moves is an atomic: a bench reads it on the test's
/// thread alone.
struct TurnClock {
    nanos: AtomicU64,
    turn_nanos: u64,
}

impl TurnClock {
    /// A clock that never moves, so every turn is measured as taking no time.
    const fn stopped() -> Self {
        Self { nanos: AtomicU64::new(0), turn_nanos: 0 }
    }
}

impl Clock for TurnClock {
    fn nanos(&self) -> u64 {
        self.nanos.fetch_add(self.turn_nanos, Ordering::Relaxed)
    }
}

/// A bare engine, stepped on the test's thread at a time and a wall time the test moves, its turns as long as the test
/// says: the harness reads no clock.
pub struct Bench {
    engine: Engine,
    now: Time,
    wall_time: WallTime,
    turn_clock: TurnClock,
}

impl Bench {
    /// A bench over `engine`, at time nought and the Unix epoch, its turns taking no time.
    pub(crate) const fn new(engine: Engine) -> Self {
        Self { engine, now: Time::ZERO, wall_time: WallTime::ZERO, turn_clock: TurnClock::stopped() }
    }
}

impl Steps for Bench {
    const BUDGET: Budget = Budget::Steps(1 << 12);

    fn engine(&mut self) -> &mut Engine {
        &mut self.engine
    }

    fn run_step(&mut self) {
        self.engine.bring();
        self.engine.step(self.now, self.wall_time, &self.turn_clock);
    }
}

/// Why a harness's verb came to nothing. It names what it wanted, so a test that fails reads where it stood.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Unheard {
    /// The program did not start.
    Program(String),
    /// The engine refused to seat the outside, or a root.
    Refused(Refused),
    /// What was sent does not encode.
    Unwritten(EncodeError),
    /// What arrived does not decode as what was asked for.
    Unread(DecodeError),
    /// The budget was spent with nothing of `wanted` arrived, after `steps` steps, and `waiting` pieces of mail left.
    Spent { wanted: &'static str, steps: u64, waiting: usize },
    /// Mail of `found` is what came where mail of `wanted` was spent on.
    OtherKind { wanted: KindId, found: KindId },
    /// The actor has no state here: it has ended, or its state lies in a guest's instance.
    NoState,
    /// The turn was handed no mail.
    NoMail,
    /// The asker waits on an answer of `wanted`, and was answered with `found`.
    OtherAnswer { wanted: KindId, found: KindId },
}

impl From<Refused> for Unheard {
    fn from(refused: Refused) -> Self {
        Self::Refused(refused)
    }
}

impl From<EncodeError> for Unheard {
    fn from(error: EncodeError) -> Self {
        Self::Unwritten(error)
    }
}

impl From<DecodeError> for Unheard {
    fn from(error: DecodeError) -> Self {
        Self::Unread(error)
    }
}

/// A request the outside asked, typed by what it is answered with.
#[must_use = "a request asked is read with `Harness::answer`"]
pub struct Asked<O> {
    count: u64,
    of: PhantomData<fn() -> O>,
}

/// A request asked of the outside, which waits on [`Harness::reply`] or [`Harness::unanswered`]: its contents are
/// [`Self::request`]. One the test never answers waits, since the outside never ends.
#[must_use = "a request asked of the outside is answered, or its asker waits"]
pub struct Requested<K> {
    /// What was asked.
    pub request: K,
    owed: Owed,
}

/// What a harness can ask: a reference whose target answers the kind `K` with one kind (ADR-0016), and, for a reference
/// that names its type, whose handler's guard admits the [`Outside`] (ADR-0059).
pub trait Askable<K: Kind>: Proven {
    /// The one kind it is answered with.
    type Answer: Kind;
}

impl<T, K, A> Askable<K> for ActorRef<T>
where
    T: Actor + Handles<K> + Carries<K, Answers = (A,)>,
    T::From: Admits<T, Outside, ()>,
    K: Kind + Handled,
    A: Kind,
{
    type Answer = A;
}

impl<P, K, A> Askable<K> for ProtocolRef<P>
where
    P: Protocol + Carries<K, Answers = (A,)>,
    K: Kind,
    A: Kind,
{
    type Answer = A;
}

/// What a wait has spent of its budget.
struct Waited {
    began: Instant,
    steps: u64,
}

impl Waited {
    /// A wait beginning now.
    fn begun() -> Self {
        #[allow(clippy::disallowed_methods)] // A wait on a host's own threads runs on real time.
        let began = Instant::now();

        Self { began, steps: 0 }
    }
}

/// `Harness::answers` takes a shape of tickets and gives back the same shape of answers: an [`Asked`], a tuple of what is
/// [`Tickets`], or a `Vec` of `Asked` of one type.
pub trait Tickets {
    /// What each comes to, in the same shape.
    type Answers;

    /// Shows `visit` each request's count, and the name of what it is answered with.
    fn each(&self, visit: &mut dyn FnMut(u64, &'static str));

    /// Reads each, every one of which has arrived.
    ///
    /// # Errors
    ///
    /// Why what came does not read.
    fn read<H: Steps>(self, harness: &mut Harness<H>) -> Result<Self::Answers, Unheard>;
}

impl<O: Kind + Decode<Actors>> Tickets for Asked<O> {
    type Answers = Answered<O>;

    fn each(&self, visit: &mut dyn FnMut(u64, &'static str)) {
        visit(self.count, any::type_name::<O>());
    }

    fn read<H: Steps>(self, harness: &mut Harness<H>) -> Result<Answered<O>, Unheard> {
        harness.answer(self)
    }
}

impl<O: Kind + Decode<Actors>> Tickets for Vec<Asked<O>> {
    type Answers = Vec<Answered<O>>;

    fn each(&self, visit: &mut dyn FnMut(u64, &'static str)) {
        for asked in self {
            asked.each(visit);
        }
    }

    fn read<H: Steps>(self, harness: &mut Harness<H>) -> Result<Vec<Answered<O>>, Unheard> {
        self.into_iter().map(|asked| harness.answer(asked)).collect()
    }
}

macro_rules! tickets {
    ($($ticket:ident),+) => {
        impl<$($ticket: Tickets),+> Tickets for ($($ticket,)+) {
            type Answers = ($($ticket::Answers,)+);

            #[allow(non_snake_case, reason = "each binding is named for its type")]
            fn each(&self, visit: &mut dyn FnMut(u64, &'static str)) {
                let ($($ticket,)+) = self;
                $($ticket.each(visit);)+
            }

            #[allow(non_snake_case, reason = "each binding is named for its type")]
            fn read<H: Steps>(self, harness: &mut Harness<H>) -> Result<Self::Answers, Unheard> {
                let ($($ticket,)+) = self;

                Ok(($($ticket.read(harness)?,)+))
            }
        }
    };
}

tickets!(A, B);
tickets!(A, B, C);
tickets!(A, B, C, D);
tickets!(A, B, C, D, E);
tickets!(A, B, C, D, E, F);

/// A host and its outside (ADR-0036).
pub struct Harness<H> {
    host: H,
    outside: Seated,
    arrivals: Arc<SegQueue<Arrival>>,
    /// What arrived and no verb has taken, in the order it arrived.
    queue: VecDeque<Arrival>,
    /// How long waiting verbs keep stepping before refusing; defaults to `H::BUDGET`.
    budget: Budget,
}

impl Harness<Bench> {
    /// A harness over the bare engine `engine`, at time nought and the Unix epoch.
    ///
    /// # Errors
    ///
    /// Why the engine refused to seat the outside.
    pub fn bare(engine: Engine) -> Result<Self, Unheard> {
        Self::over(Bench::new(engine))
    }
}

impl<H: Benched> Harness<H> {
    /// Moves the test's clock on by `by`, and says a cycle is due at the time it reaches (ADR-0020).
    pub fn advance(&mut self, by: Duration) {
        let nanos = u64::try_from(by.as_nanos()).unwrap_or(u64::MAX);
        let bench = self.host.bench();
        bench.now = Time::from_nanos(bench.now.nanos().saturating_add(nanos));
        let now = bench.now;
        bench.engine.cycle(now);
    }

    /// Sets the wall time every later step carries to `wall_time`, until it is set again: the Unix epoch until it is
    /// first set (ADR-0001).
    pub fn set_wall_time(&mut self, wall_time: WallTime) {
        self.host.bench().wall_time = wall_time;
    }

    /// Has every turn of every later step measured as taking `length`, until it is set again: no time until it is
    /// first set. It is what the engine's own figures of how long turns take are made from, such as the stalls it
    /// records, and moves neither the time nor the wall time a turn reads (ADR-0001, ADR-0011).
    pub fn set_turn_length(&mut self, length: Duration) {
        self.host.bench().turn_clock.turn_nanos = u64::try_from(length.as_nanos()).unwrap_or(u64::MAX);
    }

    /// Steps until the engine has nothing to run, and answers with every turn that ran, but those of the outside, step
    /// by step. Only over a bench, a bare engine or a desk's, which nothing moves between steps: a host's own threads
    /// may bring work to an idle engine, so there idle is no end.
    pub fn settle_turns(&mut self) -> Vec<Turned> {
        let _ = self.host.engine().take_turned();
        self.settle();

        self.turns()
    }
}

impl<H: Steps + Builds> Harness<H> {
    /// A harness over the program `program`, built and started.
    ///
    /// # Errors
    ///
    /// Why the program did not start, or the engine refused to seat the outside.
    pub fn of<R, B, I: 'static, O, W>(program: Program<H, R, (), B>) -> Result<Self, Unheard>
    where
        R: Ordered<O> + Fits<W> + 'static,
        B: Bootstraps<H, I> + 'static,
    {
        program.build().map_err(|error: ProgramError| Unheard::Program(error.to_string())).and_then(Self::over)
    }
}

impl<H: Steps> Harness<H> {
    /// `host`, its engine started, with the outside seated.
    ///
    /// # Errors
    ///
    /// Why the engine refused to seat the outside.
    pub fn over(mut host: H) -> Result<Self, Unheard> {
        let (outside, arrivals) = host.engine().seat_outside()?;
        host.engine().start();

        Ok(Self { host, outside, arrivals, queue: VecDeque::new(), budget: H::BUDGET })
    }

    /// The current budget used by waiting verbs on this harness.
    #[must_use]
    pub const fn budget(&self) -> Budget {
        self.budget
    }

    /// Overrides the budget used by subsequent waiting verbs on this harness.
    pub const fn set_budget(&mut self, budget: Budget) {
        self.budget = budget;
    }

    /// This harness configured with `budget` for its waiting verbs.
    #[must_use]
    pub const fn with_budget(mut self, budget: Budget) -> Self {
        self.budget = budget;

        self
    }

    /// The host, to reach what only it holds.
    pub const fn host(&mut self) -> &mut H {
        &mut self.host
    }

    /// The root of type `T`, which is a singleton.
    ///
    /// # Panics
    ///
    /// Panics when the program has no such root: a test that names one the program it built does not hold.
    pub fn root<T: Actor<Key = ()> + Root>(&mut self) -> ActorRef<T> {
        self.keyed(&())
    }

    /// The root of type `T` keyed `key`.
    ///
    /// # Panics
    ///
    /// Panics when no such root stands.
    pub fn keyed<T: Actor + Root>(&mut self, key: &T::Key) -> ActorRef<T> {
        let path = ActorPath::from_root(&PathSegment::new(T::NAME, key));
        let Some(seated) = self.host.engine().table().found(&path, Declared::of::<T>().key()) else {
            panic!("the program has no root {path}");
        };

        ActorRef::found(seated)
    }

    /// Makes the root `T` from `config`, between steps: for a test's own actor, whose config may hold a
    /// [`Self::protocol`].
    ///
    /// # Errors
    ///
    /// Why the engine refused it.
    pub fn add_root<T: Root + Actor>(&mut self, key: &T::Key, config: T::Config) -> Result<(), Unheard> {
        self.host.engine().add_root::<T>(key, config)?;

        Ok(())
    }

    /// A reference to the outside as the protocol `P`, true because the outside takes every kind.
    #[must_use]
    pub const fn protocol<P>(&self) -> ProtocolRef<P> {
        ProtocolRef::found(self.outside)
    }

    /// Puts `bytes` as a blob, between steps, as the chassis does: for the bytes the test's mail holds, which cross
    /// between actors only as a blob (ADR-0014, ADR-0042).
    ///
    /// # Errors
    ///
    /// [`Unheard::Refused`] when they would take the blobs past the host's budget.
    pub fn put(&mut self, bytes: Vec<u8>) -> Result<Bytes, Unheard> {
        Ok(self.host.engine().put_blob(bytes)?)
    }

    /// Puts `text` as a blob of text, between steps, as the chassis does: for the text the test's mail holds, which
    /// crosses between actors only as a blob (ADR-0014, ADR-0062).
    ///
    /// # Errors
    ///
    /// [`Unheard::Refused`] when it would take the blobs past the host's budget.
    pub fn put_utf8(&mut self, text: String) -> Result<Utf8, Unheard> {
        Ok(self.host.engine().put_text(text)?)
    }

    /// The bytes of the blob `blob` refers to, as the store holds them between steps: none when it holds no such
    /// blob.
    pub fn read(&mut self, blob: &Bytes) -> Option<&[u8]> {
        self.host.engine().blob(blob)
    }

    /// Asks `kind` of `target`, and answers with what [`Self::answer`] reads its answer through.
    ///
    /// # Errors
    ///
    /// Why it does not encode.
    pub fn ask<R, K>(&mut self, target: R, kind: &K) -> Result<Asked<R::Answer>, Unheard>
    where
        R: Askable<K>,
        K: Kind + Encode<Actors>,
    {
        let answer = KindId::of::<R::Answer>();
        let count = self.host.engine().ask_outside(self.outside, target.seated(), kind, answer)?;

        Ok(Asked { count, of: PhantomData })
    }

    /// Sends `kind` to `target`, asking for nothing. It builds as a send from the [`Outside`] does: to a reference
    /// that names its type only when the handler's guard admits any sender (ADR-0059).
    ///
    /// # Errors
    ///
    /// Why it does not encode.
    pub fn tell<R, K, I>(&mut self, target: R, kind: &K) -> Result<(), Unheard>
    where
        R: Proven + Reaches<Outside, K, I>,
        K: Kind + Encode<Actors>,
    {
        self.host.engine().send_outside(self.outside, target.seated(), kind, |_| Tie::TELL)?;

        Ok(())
    }

    /// Whether what became of `asked` has already arrived, without stepping or taking it.
    pub fn is_answered<O>(&mut self, asked: &Asked<O>) -> bool {
        self.drain();

        self.queue.iter().any(settles(asked.count))
    }

    /// Steps until what became of `asked` has arrived, and reads it as its asker would.
    ///
    /// # Errors
    ///
    /// [`Unheard::Spent`] when nothing came, and why what came does not read as `O`.
    #[allow(clippy::needless_pass_by_value, reason = "an answer is read once, so it is taken")]
    pub fn answer<O: Kind + Decode<Actors>>(&mut self, asked: Asked<O>) -> Result<Answered<O>, Unheard> {
        let found = self.wait(&mut Waited::begun(), any::type_name::<O>(), settles(asked.count))?;

        self.read_answer(found)
    }

    /// Steps until what became of each of `asked` has arrived, and reads each as [`Self::answer`] does, in the shape
    /// they were given in: a tuple of tickets answers a tuple of answers, each of its own type, and a `Vec` of tickets of
    /// one type a `Vec` of answers. The budget covers the whole wait.
    ///
    /// # Errors
    ///
    /// [`Unheard::Spent`] naming the first that has not come, and why what came does not read.
    #[allow(clippy::needless_pass_by_value, reason = "an answer is read once, so its ticket is taken")]
    pub fn answers<T: Tickets>(&mut self, asked: T) -> Result<T::Answers, Unheard> {
        let mut spent = Waited::begun();
        let mut wanted = Vec::new();
        asked.each(&mut |count, name| wanted.push((count, name)));
        for (count, name) in wanted {
            self.wait(&mut spent, name, settles(count))?;
        }

        asked.read(self)
    }

    /// The answer at `at` in the queue, taken and read as `O`.
    fn read_answer<O: Kind + Decode<Actors>>(&mut self, at: usize) -> Result<Answered<O>, Unheard> {
        let Some(arrival) = self.queue.remove(at) else {
            unreachable!("what was found is still there");
        };
        if let Reached::Unanswered(_) = arrival.reached() {
            return read_as::<Unanswered>(&arrival).map(Answered::No);
        }

        read_as(&arrival).map(Answered::Yes)
    }

    /// Steps until mail of kind `K` asked of the outside has arrived, and answers with it.
    ///
    /// # Errors
    ///
    /// [`Unheard::OtherKind`] when another request came and none of `K`, and [`Unheard::Spent`] when none did.
    pub fn asked<K: Kind + Decode<Actors>>(&mut self) -> Result<Requested<K>, Unheard> {
        let is_request = |arrival: &Arrival| matches!(arrival.reached(), Reached::Asked(_));
        let taken = self.take::<K>(is_request)?;
        let Reached::Asked(owed) = taken.reached() else {
            unreachable!("only a request is taken");
        };
        let request = read_as(&taken)?;

        Ok(Requested { request, owed })
    }

    /// Steps until mail of kind `K` told to the outside has arrived, and reads it.
    ///
    /// # Errors
    ///
    /// [`Unheard::OtherKind`] when other mail came and none of `K`, and [`Unheard::Spent`] when none did.
    pub fn heard<K: Kind + Decode<Actors>>(&mut self) -> Result<K, Unheard> {
        let is_told = |arrival: &Arrival| arrival.reached() == Reached::Told;

        read_as(&self.take::<K>(is_told)?)
    }

    /// Answers `requested` with `answer`.
    ///
    /// # Errors
    ///
    /// [`Unheard::OtherAnswer`] when the asker waits on another kind, and why it does not encode.
    #[allow(clippy::needless_pass_by_value, reason = "a request is answered once, so it is taken")]
    pub fn reply<K, A: Kind + Encode<Actors>>(&mut self, requested: Requested<K>, answer: &A) -> Result<(), Unheard> {
        self.host.engine().answer_outside(requested.owed, answer).map_err(|unsent| match unsent {
            Unsent::Unwritten(error) => Unheard::Unwritten(error),
            Unsent::OtherAnswer { wanted, found } => Unheard::OtherAnswer { wanted, found },
        })
    }

    /// Lets `requested` go, its asker told `why`: as a receiver that ended, failed, or stayed silent would leave it.
    ///
    /// # Errors
    ///
    /// Never, in practice: a reason is one byte.
    #[allow(clippy::needless_pass_by_value, reason = "a request is let go of once, so it is taken")]
    pub fn unanswered<K>(&mut self, requested: Requested<K>, why: Unanswered) -> Result<(), Unheard> {
        self.host.engine().unanswered_outside(requested.owed, why)?;

        Ok(())
    }

    /// The ids of the kinds of what has arrived and no verb has taken, in the order it arrived, emptying it: so a test
    /// can assert that nothing else came.
    pub fn rest(&mut self) -> Vec<KindId> {
        self.drain();

        self.queue.drain(..).map(|arrival| arrival.kind()).collect()
    }

    /// What has arrived and no verb has taken, whole, in the order it arrived, emptying it: for a test that reads the
    /// order of mail of several kinds, as answers among events, which a verb that takes one kind would lose.
    pub fn arrived(&mut self) -> Vec<Arrival> {
        self.drain();

        self.queue.drain(..).collect()
    }

    /// Runs one step.
    pub fn step(&mut self) {
        self.host.run_step();
        self.drain();
    }

    /// Runs one step, and answers with the turns it ran, but those of the outside.
    pub fn step_turns(&mut self) -> Vec<Turned> {
        let _ = self.host.engine().take_turned();
        self.step();

        self.turns()
    }

    /// The turns recorded since they were last taken, but those of the outside.
    fn turns(&mut self) -> Vec<Turned> {
        let outside = self.outside;
        let mut turned = self.host.engine().take_turned();
        turned.retain(|turn| turn.actor != outside);

        turned
    }

    /// What the actor `actor` refers to is relied on for, as of the last step: nothing of a native actor, a live
    /// guest's reliances, and [`Relied::unheld`], nothing, for one that has ended (ADR-0054).
    pub fn relied(&mut self, actor: impl Into<ErasedActorRef>) -> Relied<'_> {
        let id = actor.into().id();

        self.host.engine().table().reliances(id)
    }

    /// What the actor `actor` refers to relies on each guest for, as of the last step: each guest with each reliance
    /// it holds, in the order the table folded them, and nothing for one that relies on none or has ended (ADR-0054).
    pub fn holding(&mut self, actor: impl Into<ErasedActorRef>) -> &[(ActorId, Relying)] {
        let id = actor.into().id();

        self.host.engine().table().holding(id)
    }

    /// How many resources the actor `actor` refers to holds, its own or arriving for it, as of the last step: none when
    /// it has ended (ADR-0010).
    pub fn resources(&mut self, actor: impl Into<ErasedActorRef>) -> usize {
        let seated = actor.into().seated();

        self.host.engine().resources(seated)
    }

    /// What the pool of the buffers the actor `actor` refers to keeps has done since it was made, as of the last step:
    /// how many buffers it allocated, handed out again, and was handed back, and nothing when it has ended (ADR-0042). A
    /// blocking actor's is read whole once its turns have settled (ADR-0072).
    pub fn pool_stats(&mut self, actor: impl Into<ErasedActorRef>) -> PoolStats {
        let seated = actor.into().seated();

        self.host.engine().pool_stats(seated)
    }

    /// The state of the actor `actor` refers to, as of the last step.
    ///
    /// # Errors
    ///
    /// [`Unheard::NoState`] when it has ended, or its state lies in a guest's instance.
    pub fn state<T: 'static>(&mut self, actor: ActorRef<T>) -> Result<&T, Unheard> {
        self.host.engine().state(actor.seated()).ok_or(Unheard::NoState)
    }

    /// Runs the first blocking turn waiting for a pump on this thread, for the next step's bring to fold it in:
    /// answers whether there was one (ADR-0072).
    pub fn pump_one_blocking(&mut self) -> bool {
        self.host.engine().pump_one_blocking()
    }

    /// Steps until the engine has nothing to run, then runs every blocking turn waiting for a pump on this thread and
    /// steps again, until no turn waits: what an engine with an idle crew comes to (ADR-0072).
    pub fn settle_blocking(&mut self) {
        self.settle();
        while self.host.engine().pump_blocking() > 0 {
            self.settle();
        }
    }

    /// Steps until the engine has nothing to run and no finished blocking turn waits to be brought in.
    pub fn settle(&mut self) {
        self.step();
        while !self.host.engine().is_idle() || self.host.engine().has_finished_blocking() {
            self.step();
        }
    }

    /// The first mail of `K` that `is_it`, once it has arrived.
    fn take<K: Kind>(&mut self, is_it: impl Fn(&Arrival) -> bool) -> Result<Arrival, Unheard> {
        let kind = KindId::of::<K>();
        let is_kind = |arrival: &Arrival| is_it(arrival) && arrival.kind() == kind;
        let found = self.wait(&mut Waited::begun(), any::type_name::<K>(), is_kind);
        let at = match found {
            Ok(at) => at,
            Err(spent) => {
                let other = self.queue.iter().find(|arrival| is_it(arrival));
                let refusal = other.map_or(spent, |arrival| Unheard::OtherKind { wanted: kind, found: arrival.kind() });

                return Err(refusal);
            }
        };
        let Some(arrival) = self.queue.remove(at) else {
            unreachable!("what was found is still there");
        };

        Ok(arrival)
    }

    /// Steps until an arrival `is_it`, and answers with where it lies in the queue, counting what it spends in `spent`.
    fn wait(
        &mut self,
        spent: &mut Waited,
        wanted: &'static str,
        is_it: impl Fn(&Arrival) -> bool,
    ) -> Result<usize, Unheard> {
        loop {
            self.drain();
            if let Some(at) = self.queue.iter().position(&is_it) {
                return Ok(at);
            }
            self.step_waiting(spent, wanted)?;
        }
    }

    /// Steps until `check` answers with a value, and answers with it: for what a test reads by asking or from state,
    /// such as a log that grows or a view that changes, rather than an arrival. `check` runs first, so a wait already
    /// met spends no step, and again after each step; over a host whose own threads do work it parks on the engine's
    /// waker while the engine is idle, rather than asking again and again. The budget covers the whole wait; under a
    /// count of steps, the steps `check` takes in the verbs it calls are counted by those verbs, not by this wait.
    ///
    /// # Errors
    ///
    /// What `check` refused with, as soon as it does, and [`Unheard::Spent`] when the budget was spent first.
    pub fn wait_until<T>(
        &mut self,
        mut check: impl FnMut(&mut Self) -> Result<Option<T>, Unheard>,
    ) -> Result<T, Unheard> {
        let mut spent = Waited::begun();
        loop {
            self.drain();
            if let Some(value) = check(self)? {
                return Ok(value);
            }
            self.step_waiting(&mut spent, any::type_name::<T>())?;
        }
    }

    /// Runs one step of a wait for `wanted`, counted in `spent`, once the engine has work: over a host whose own
    /// threads do work, an idle engine parks on its waker first. One step at a time, never until idle, so the waiter
    /// looks between every two, and an engine that never goes idle cannot keep it from looking.
    ///
    /// # Errors
    ///
    /// [`Unheard::Spent`] when the budget is spent.
    fn step_waiting(&mut self, spent: &mut Waited, wanted: &'static str) -> Result<(), Unheard> {
        let remaining = match self.budget {
            Budget::Steps(most) if spent.steps >= most => {
                return Err(Unheard::Spent { wanted, steps: spent.steps, waiting: self.queue.len() });
            }
            Budget::Steps(_) | Budget::Unlimited => None,
            Budget::Real(most) => {
                let elapsed = spent.began.elapsed();
                if elapsed >= most {
                    return Err(Unheard::Spent { wanted, steps: spent.steps, waiting: self.queue.len() });
                }
                Some(most.saturating_sub(elapsed))
            }
        };

        // A count of steps is a run the test alone moves, so nothing could wake an idle engine and the step is taken.
        let waits_real_time = matches!(self.budget, Budget::Real(_) | Budget::Unlimited);
        let is_idle = self.host.engine().is_idle();
        if waits_real_time && is_idle {
            self.host.park_idle(remaining);
        }
        self.host.run_step();
        spent.steps += 1;

        Ok(())
    }

    /// Moves what has arrived into the queue.
    fn drain(&mut self) {
        while let Some(arrival) = self.arrivals.pop() {
            self.queue.push_back(arrival);
        }
    }
}

impl Turned {
    /// The mail it was handed, read as `K`.
    ///
    /// # Errors
    ///
    /// [`Unheard::NoMail`] when it was handed none, [`Unheard::OtherKind`] when the mail is of another kind, and why it
    /// does not decode.
    pub fn read<K: Kind + Decode<Actors>>(&self) -> Result<K, Unheard> {
        let Handed::Mail(arrival) = &self.handed else {
            return Err(Unheard::NoMail);
        };

        read_as(arrival)
    }
}

/// Whether an arrival says what became of the request of the count `count`.
const fn settles(count: u64) -> impl Fn(&Arrival) -> bool {
    move |arrival| matches!(arrival.reached(), Reached::Answered(of) | Reached::Unanswered(of) if of == count)
}

/// `arrival`, known to be of kind `K`, read.
fn read_as<K: Kind + Decode<Actors>>(arrival: &Arrival) -> Result<K, Unheard> {
    arrival.read::<K>()?.ok_or_else(|| Unheard::OtherKind { wanted: KindId::of::<K>(), found: arrival.kind() })
}
