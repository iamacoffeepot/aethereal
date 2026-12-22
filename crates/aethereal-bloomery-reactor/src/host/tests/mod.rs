//! The reactors' root and its views' runners, on a desk whose jobs run inline over the journal's in-memory vault, and
//! whose compilers' blocking turns run inline over executors that replay each view and reaction through the guest's own
//! runners, but those the test holds back to let go in its own time (ADR-0036, ADR-0065, ADR-0072).

mod barrier;
mod deploy;
mod faults;
mod reads;
mod rounds;
mod snapshots;
mod views;
mod warmup;

use super::*;
use crate::exchange::{from_bare, to_bare};
use crate::samples::{Note, Notes, Posted, Tally, Totaled, Totals, module, staged};
use crate::section::reactor::DeclaredReactor;
use crate::section::view::DeclaredView;
use crate::section::{reactor, view};
use crate::{
    AnyRequest, Artifact, Event, MovesHead, Queries, REACTOR_SECTION_NAME, Reactor, ReactorEnv, ReactorFault,
    ReactorFaultReason, ReactorName, ReactorRef, ReactorResume, ReactorRun, ReactorSet, ReactorStart,
    VIEW_SECTION_NAME, View, ViewEnv, ViewFault, ViewFaultReason, ViewFoldResume, ViewFoldStep, ViewName,
    ViewQueryCall, ViewQueryReply, ViewRef, ViewRun, produced_ref,
};
use aethereal_actor::{ActorRef, Answered, JobId, JobType, Service, Services, Table};
use aethereal_bloomery_journal::memory::Memory;
use aethereal_bloomery_journal::{
    Append, Appended, Batch, Blob, Cause, EntriesRead, Entry, Head, Journal, JournalSettings, Journaled, ReadEntries,
    Ref, Seq, Symbol, Vault,
};
use aethereal_bloomery_program::{FaultError, Memoized, ProgramName, ProgramRef, Transition, decode};
use aethereal_data::{
    Bare, Budget, Decode, Digest, Encode, Evolve, Kind, KindId, KindName, Plain, Str, from_bytes, text, to_bytes,
};
use aethereal_substrate::harness::{Asked, Harness, Jobbed, Steps, Unheard, desk};
use aethereal_substrate::{BlockingRunner, BlockingWork, Bootstrap, Bootstrapping, Host, Inline, Jobs, Taken, Unbuilt};
use alloc::boxed::Box;
use alloc::collections::{BTreeMap, VecDeque};
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

desk!(
    /// A desk that keeps nothing: its jobs are run by the runner the test sets on its engine.
    struct Desk(());
);

/// The journal begun as a host begins it, its vault served by the runner the test sets.
impl Bootstrap<Desk> for Journal {
    const SECTION: &'static str = "journal";
    type Settings = JournalSettings;
    type Needs = ();
    type Provides = ();

    async fn bootstrap(
        settings: JournalSettings,
        (): (),
        cx: &mut Bootstrapping<'_, Desk, Self>,
    ) -> Result<(), Unbuilt> {
        cx.begin(&(), settings.config())?;

        Ok(())
    }
}

/// The reactors' root begun as a host begins it, handed compilers over the [`Replaying`] executors.
impl Bootstrap<Desk> for Reactors {
    const SECTION: &'static str = "reactors";
    type Settings = ReactorSettings;
    type Needs = ();
    type Provides = ();

    async fn bootstrap(
        settings: ReactorSettings,
        (): (),
        cx: &mut Bootstrapping<'_, Desk, Self>,
    ) -> Result<(), Unbuilt> {
        let config = settings.config().map_err(|unfit| Unbuilt::Failed(Box::new(unfit)))?;
        let executors = Arc::new(Replaying::new());
        let views = cx.hand(ViewCompiler::new(Arc::clone(&executors) as Arc<dyn ViewExecutor>));
        let reactors = cx.hand(ReactorCompiler::new(executors));
        cx.begin(&(), config.with_compilers(views, reactors))?;

        Ok(())
    }
}

/// A number added to a sum.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain, Evolve)]
#[kind(name = "test.reactor.bump")]
pub struct Bump {
    pub by: u32,
}

/// A number a reactor answers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain, Evolve)]
#[kind(name = "test.reactor.ping")]
pub struct Ping {
    pub value: u32,
}

/// A reactor's answer to a [`Ping`]: its number, and the sum it saw.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain, Evolve)]
#[kind(name = "test.reactor.pong")]
pub struct Pong {
    pub value: u32,
    pub seen: u64,
}

/// A reactor's word that it ran, in its version.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain, Evolve)]
#[kind(name = "test.reactor.ack")]
pub struct Ack {
    pub version: u32,
}

/// An order to act on the notes `notes`, requesting a program of `bundle`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain, Evolve)]
#[kind(name = "test.reactor.order")]
pub struct Order {
    pub bundle: Ref<Blob>,
    pub notes: Ref<Notes>,
}

/// A sum's query.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "test.reactor.total")]
pub struct Total;

/// A sum's answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "test.reactor.totalled")]
pub struct Totalled {
    pub total: u64,
}

/// The view every version of the sum is.
const SUM: ViewName = ViewName::new("sum");

/// Folds each bump, times `SCALE`: each version of the sum scales by its own, so an answer says which version gave it.
#[derive(Default)]
pub struct Sum<const SCALE: u64> {
    total: u64,
}

impl<const SCALE: u64> View for Sum<SCALE> {
    const NAME: ViewName = SUM;
    // A bundle is its bytes: each version says what it does, so no two versions' bundles are one.
    const DOC: &'static str = match SCALE {
        1 => "Sums every bump.",
        10 => "Sums every bump, times ten.",
        100 => "Sums every bump, times a hundred.",
        _ => "Sums every bump, times a thousand.",
    };

    type Subscribes = (Event<Bump>,);
    type Query = Total;
    type Answer = Totalled;

    async fn fold(&mut self, entry: &Entry, _: &mut ViewEnv) -> Result<(), FaultError> {
        let Bump { by } = decoded::<Bump>(entry)?;
        self.total += u64::from(by) * SCALE;
        Ok(())
    }

    fn query(&self, _: &Total) -> Result<Totalled, FaultError> {
        Ok(Totalled { total: self.total })
    }
}

/// The bytes of the detail a long fault gives: more than a turn reads into one piece of mail, and fewer than a fault's
/// detail keeps by default.
const VERBOSE_BYTES: usize = 2500;

/// A detail of `VERBOSE_BYTES`, in two-byte characters.
fn verbose_detail() -> Str {
    Str::from_owned("é".repeat(VERBOSE_BYTES / "é".len()))
}

/// A sum that fails on its first bump, saying why at length.
#[derive(Default)]
pub struct Broken;

impl View for Broken {
    const NAME: ViewName = SUM;
    const DOC: &'static str = "Fails on every bump.";

    type Subscribes = (Event<Bump>,);
    type Query = Total;
    type Answer = Totalled;

    async fn fold(&mut self, _: &Entry, _: &mut ViewEnv) -> Result<(), FaultError> {
        Err(FaultError::new(verbose_detail()))
    }

    fn query(&self, _: &Total) -> Result<Totalled, FaultError> {
        Ok(Totalled { total: 0 })
    }
}

/// A query of the brittle view: one it answers, or one that breaks it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "test.reactor.probe")]
pub enum Probe {
    /// Read its sum.
    Read,
    /// Break it.
    Crack,
}

/// The view whose refusal of a query the executor makes a halt, as a trap in its module would be.
const BRITTLE: ViewName = ViewName::new("brittle");

/// Sums each bump, and refuses a [`Probe::Crack`]: its executor halts on that refusal.
#[derive(Default)]
pub struct Brittle {
    total: u64,
}

impl View for Brittle {
    const NAME: ViewName = BRITTLE;

    type Subscribes = (Event<Bump>,);
    type Query = Probe;
    type Answer = Totalled;

    async fn fold(&mut self, entry: &Entry, _: &mut ViewEnv) -> Result<(), FaultError> {
        let Bump { by } = decoded::<Bump>(entry)?;
        self.total += u64::from(by);
        Ok(())
    }

    fn query(&self, probe: &Probe) -> Result<Totalled, FaultError> {
        match probe {
            Probe::Read => Ok(Totalled { total: self.total }),
            Probe::Crack => Err(FaultError::new(text!("cracked"))),
        }
    }
}

/// The view a reactor moves to off the sum.
const MOVED: ViewName = ViewName::new("moved");

/// Sums each bump, times a thousand, under its own name: an answer says it came from it, not the sum.
#[derive(Default)]
pub struct Moved {
    total: u64,
}

impl View for Moved {
    const NAME: ViewName = MOVED;

    type Subscribes = (Event<Bump>,);
    type Query = Total;
    type Answer = Totalled;

    async fn fold(&mut self, entry: &Entry, _: &mut ViewEnv) -> Result<(), FaultError> {
        let Bump { by } = decoded::<Bump>(entry)?;
        self.total += u64::from(by) * 1000;
        Ok(())
    }

    fn query(&self, _: &Total) -> Result<Totalled, FaultError> {
        Ok(Totalled { total: self.total })
    }
}

/// The moved view, failing on its first bump.
#[derive(Default)]
pub struct Shattered;

impl View for Shattered {
    const NAME: ViewName = MOVED;
    const DOC: &'static str = "Fails on every bump, as the moved view.";

    type Subscribes = (Event<Bump>,);
    type Query = Total;
    type Answer = Totalled;

    async fn fold(&mut self, _: &Entry, _: &mut ViewEnv) -> Result<(), FaultError> {
        Err(FaultError::new(text!("shattered")))
    }

    fn query(&self, _: &Total) -> Result<Totalled, FaultError> {
        Ok(Totalled { total: 0 })
    }
}

/// A view no bundle declares: what a reactor queries that reads a view its set names but that does not run.
#[derive(Default)]
pub struct Ghost;

impl View for Ghost {
    const NAME: ViewName = ViewName::new("ghost");

    type Subscribes = ();
    type Query = Total;
    type Answer = Totalled;

    async fn fold(&mut self, _: &Entry, _: &mut ViewEnv) -> Result<(), FaultError> {
        Ok(())
    }

    fn query(&self, _: &Total) -> Result<Totalled, FaultError> {
        Ok(Totalled { total: 0 })
    }
}

/// Answers each ping with the sum it sees, plus `OFFSET`: each version adds its own, so a pong says which version made
/// it, and from which version of the sum.
#[derive(Default)]
pub struct Watch<const OFFSET: u64>;

impl<const OFFSET: u64> Reactor for Watch<OFFSET> {
    const NAME: ReactorName = ReactorName::new("watch");

    type Subscribes = (Event<Ping>,);
    type Reads = (Sum<1>,);
    type Emits = (Event<Pong>,);
    type Config = ();

    async fn react(&self, entry: &Entry, env: &mut ReactorEnv<Self::Reads, Self::Emits>) -> Result<(), FaultError> {
        let Ping { value } = decoded::<Ping>(entry)?;
        let Totalled { total } = env.query::<Sum<1>>(&Total).await?;
        Ok(env.emit(&Pong { value, seen: total + OFFSET })?)
    }
}

/// Acknowledges each ping in its version, reading no view.
#[derive(Default)]
pub struct Other<const VERSION: u32>;

impl<const VERSION: u32> Reactor for Other<VERSION> {
    const NAME: ReactorName = ReactorName::new("other");

    type Subscribes = (Event<Ping>,);
    type Reads = ();
    type Emits = (Event<Ack>,);
    type Config = ();

    async fn react(&self, _: &Entry, env: &mut ReactorEnv<Self::Reads, Self::Emits>) -> Result<(), FaultError> {
        Ok(env.emit(&Ack { version: VERSION })?)
    }
}

/// Answers each ping with the sum it sees: the first version of the mover, reading the sum.
#[derive(Default)]
pub struct MoverOne;

impl Reactor for MoverOne {
    const NAME: ReactorName = ReactorName::new("mover");

    type Subscribes = (Event<Ping>,);
    type Reads = (Sum<1>,);
    type Emits = (Event<Pong>,);
    type Config = ();

    async fn react(&self, entry: &Entry, env: &mut ReactorEnv<Self::Reads, Self::Emits>) -> Result<(), FaultError> {
        let Ping { value } = decoded::<Ping>(entry)?;
        let Totalled { total } = env.query::<Sum<1>>(&Total).await?;
        Ok(env.emit(&Pong { value, seen: total })?)
    }
}

/// Answers each ping with the moved view's sum: the second version of the mover, reading the moved view in place of
/// the sum.
#[derive(Default)]
pub struct MoverTwo;

impl Reactor for MoverTwo {
    const NAME: ReactorName = ReactorName::new("mover");

    type Subscribes = (Event<Ping>,);
    type Reads = (Moved,);
    type Emits = (Event<Pong>,);
    type Config = ();

    async fn react(&self, entry: &Entry, env: &mut ReactorEnv<Self::Reads, Self::Emits>) -> Result<(), FaultError> {
        let Ping { value } = decoded::<Ping>(entry)?;
        let Totalled { total } = env.query::<Moved>(&Total).await?;
        Ok(env.emit(&Pong { value, seen: total })?)
    }
}

/// The symbol of the head the busy reactor moves.
const LAST: Symbol = Symbol::new("busy/last");

/// Acts on each order: reads its notes, asks both views, and stages a note of their sum, which it emits a pong of,
/// requests a program on, and moves a head to.
#[derive(Default)]
pub struct Busy;

impl Reactor for Busy {
    const NAME: ReactorName = ReactorName::new("busy");

    type Subscribes = (Event<Order>,);
    type Reads = (Tally, Sum<1>);
    type Emits = (Event<Pong>, AnyRequest, MovesHead<Note>);
    type Config = ();

    async fn react(&self, entry: &Entry, env: &mut ReactorEnv<Self::Reads, Self::Emits>) -> Result<(), FaultError> {
        let Order { bundle, notes } = decoded::<Order>(entry)?;
        let notes = env.read(notes).await?;
        let tallied = env.query::<Tally>(&Totals).await?;
        let Totalled { total } = env.query::<Sum<1>>(&Total).await?;
        let seen = u64::from(tallied.total) + total;
        let count = u32::try_from(notes.notes.len()).unwrap_or(u32::MAX);
        let note = env.stage(&Note { text: count })?;
        env.emit(&Pong { value: count, seen })?;
        env.request_erased(ProgramRef { bundle, name: ProgramName::new("double") }, note.erase())?;
        Ok(env.move_head(Head::new(LAST), note)?)
    }
}

/// Answers each ping with another, one greater, which it answers again: a loop.
#[derive(Default)]
pub struct Looper;

impl Reactor for Looper {
    const NAME: ReactorName = ReactorName::new("loop");

    type Subscribes = (Event<Ping>,);
    type Reads = ();
    type Emits = (Event<Ping>,);
    type Config = ();

    async fn react(&self, entry: &Entry, env: &mut ReactorEnv<Self::Reads, Self::Emits>) -> Result<(), FaultError> {
        let Ping { value } = decoded::<Ping>(entry)?;
        Ok(env.emit(&Ping { value: value + 1 })?)
    }
}

/// Declared to the root with no reads: its reaction is the executor's, which queries `SUM` anyway to test host
/// enforcement of `UndeclaredView`.
#[derive(Default)]
pub struct Nosy;

impl Reactor for Nosy {
    const NAME: ReactorName = ReactorName::new("nosy");

    type Subscribes = (Event<Ping>,);
    type Reads = ();
    type Emits = ();
    type Config = ();

    async fn react(&self, _: &Entry, _: &mut ReactorEnv) -> Result<(), FaultError> {
        Ok(())
    }
}

/// Queries a view it reads that is not deployed.
#[derive(Default)]
pub struct Haunted;

impl Reactor for Haunted {
    const NAME: ReactorName = ReactorName::new("haunted");

    type Subscribes = (Event<Ping>,);
    type Reads = (Ghost,);
    type Emits = ();
    type Config = ();

    async fn react(&self, _: &Entry, env: &mut ReactorEnv<Self::Reads, Self::Emits>) -> Result<(), FaultError> {
        env.query::<Ghost>(&Total).await?;
        Ok(())
    }
}

/// Emits three acknowledgements.
#[derive(Default)]
pub struct Greedy;

impl Reactor for Greedy {
    const NAME: ReactorName = ReactorName::new("greedy");

    type Subscribes = (Event<Ping>,);
    type Reads = ();
    type Emits = (Event<Ack>,);
    type Config = ();

    async fn react(&self, _: &Entry, env: &mut ReactorEnv<Self::Reads, Self::Emits>) -> Result<(), FaultError> {
        for version in 0..3 {
            env.emit(&Ack { version })?;
        }
        Ok(())
    }
}

/// Stages a note no event cites.
#[derive(Default)]
pub struct Orphan;

impl Reactor for Orphan {
    const NAME: ReactorName = ReactorName::new("orphan");

    type Subscribes = (Event<Ping>,);
    type Reads = ();
    type Emits = (Event<Ack>,);
    type Config = ();

    async fn react(&self, _: &Entry, env: &mut ReactorEnv<Self::Reads, Self::Emits>) -> Result<(), FaultError> {
        env.stage(&Note { text: 1 })?;
        Ok(env.emit(&Ack { version: 0 })?)
    }
}

/// Declared to the root with no emits: its reaction is the executor's, which forges a `ReactorAdvanced` to test host
/// enforcement of `ReservedEvent`.
#[derive(Default)]
pub struct Forger;

impl Reactor for Forger {
    const NAME: ReactorName = ReactorName::new("forger");

    type Subscribes = (Event<Ping>,);
    type Reads = ();
    type Emits = ();
    type Config = ();

    async fn react(&self, _: &Entry, _: &mut ReactorEnv) -> Result<(), FaultError> {
        Ok(())
    }
}

/// Declared to the root with no emits: its reaction is the executor's, which emits an undeclared `Ack` to test host
/// enforcement of `UndeclaredEmission`.
#[derive(Default)]
pub struct Smuggler;

impl Reactor for Smuggler {
    const NAME: ReactorName = ReactorName::new("smuggler");

    type Subscribes = (Event<Ping>,);
    type Reads = ();
    type Emits = ();
    type Config = ();

    async fn react(&self, _: &Entry, _: &mut ReactorEnv) -> Result<(), FaultError> {
        Ok(())
    }
}

/// Static configuration artifact for [`Biased`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "test.reactor.bias_config")]
pub struct BiasConfig {
    pub bias: u64,
}

/// Subscribes to produced [`Note`] artifacts (both `Transition` and `Memoized`) and emits a [`Pong`] whose `seen` is
/// the note's text plus its pre-fetched [`BiasConfig::bias`].
#[derive(Default)]
pub struct Biased;

impl Reactor for Biased {
    const NAME: ReactorName = ReactorName::new("biased");

    type Subscribes = (Artifact<Note>,);
    type Reads = ();
    type Emits = (Event<Pong>,);
    type Config = BiasConfig;

    async fn react(
        &self,
        entry: &Entry,
        env: &mut ReactorEnv<Self::Reads, Self::Emits, Self::Config>,
    ) -> Result<(), FaultError> {
        let Some(note_ref) = produced_ref::<Note>(entry) else {
            return Ok(());
        };
        let note = env.read(note_ref).await?;
        let bias = env.config().bias;
        Ok(env.emit(&Pong { value: note.text, seen: u64::from(note.text) + bias })?)
    }
}

/// Fails, saying why at length.
#[derive(Default)]
pub struct Verbose;

impl Reactor for Verbose {
    const NAME: ReactorName = ReactorName::new("verbose");

    type Subscribes = (Event<Ping>,);
    type Reads = ();
    type Emits = ();
    type Config = ();

    async fn react(&self, _: &Entry, _: &mut ReactorEnv) -> Result<(), FaultError> {
        Err(FaultError::new(verbose_detail()))
    }
}

/// Declared to the root as any reactor is: its reaction is the executor's, which runs out of the resource its name
/// says, `R`.
#[derive(Default)]
pub struct Exhausted<const R: u8>;

/// The reactors whose reactions the executor fails, by the reason each stands for.
const STARVED: u8 = 0;
const BLOATED: u8 = 1;
const TRAPPED: u8 = 2;

impl<const R: u8> Reactor for Exhausted<R> {
    const NAME: ReactorName = match R {
        STARVED => ReactorName::new("starved"),
        BLOATED => ReactorName::new("bloated"),
        _ => ReactorName::new("trapped"),
    };

    type Subscribes = (Event<Ping>,);
    type Reads = ();
    type Emits = (Event<Ack>,);
    type Config = ();

    async fn react(&self, _: &Entry, env: &mut ReactorEnv<Self::Reads, Self::Emits>) -> Result<(), FaultError> {
        Ok(env.emit(&Ack { version: 0 })?)
    }
}

/// The reason the executor fails the reaction of the reactor `name` with, when it is one it fails.
fn exhausted(name: ReactorName) -> Option<ReactorFaultReason> {
    match name.as_str() {
        "starved" => Some(ReactorFaultReason::OutOfFuel),
        "bloated" => Some(ReactorFaultReason::OutOfMemory),
        "trapped" => Some(ReactorFaultReason::Trapped),
        _ => None,
    }
}

/// The event `K` of `entry`.
fn decoded<K: Kind + Decode<Journaled>>(entry: &Entry) -> Result<K, FaultError> {
    decode(&entry.payload).map_err(|error| FaultError::new(text!("{error}")))
}

/// A bundle's blob, and the views or reactors its code holds, as an executor runs them.
pub struct Bundle<D: 'static> {
    pub blob: Blob,
    pub declared: &'static [&'static D],
}

impl<D> Bundle<D> {
    /// The reference to its blob, as a batch stages it.
    pub fn reference(&self) -> Ref<Blob> {
        staged(&self.blob)
    }
}

/// A function answering the view bundle of `$view`s.
macro_rules! view_bundle {
    ($name:ident: $($view:ty),+) => {
        pub fn $name() -> Bundle<DeclaredView> {
            const VIEWS: &[&DeclaredView] = &[$(&DeclaredView::of::<$view>()),+];
            const ROOM: usize = view::room(VIEWS);
            const LEN: usize = view::len::<ROOM>(VIEWS);
            const SECTION: [u8; LEN] = view::bytes::<LEN, ROOM>(VIEWS);
            Bundle { blob: Blob(module(VIEW_SECTION_NAME, &SECTION)), declared: VIEWS }
        }
    };
}

/// A function answering the reactor bundle of `$reactor`s.
macro_rules! reactor_bundle {
    ($name:ident: $($reactor:ty),+) => {
        pub fn $name() -> Bundle<DeclaredReactor> {
            const REACTORS: &[&DeclaredReactor] = &[$(&DeclaredReactor::of::<$reactor>()),+];
            const ROOM: usize = reactor::room(REACTORS);
            const LEN: usize = reactor::len::<ROOM>(REACTORS);
            const SECTION: [u8; LEN] = reactor::bytes::<LEN, ROOM>(REACTORS);
            Bundle { blob: Blob(module(REACTOR_SECTION_NAME, &SECTION)), declared: REACTORS }
        }
    };
}

view_bundle!(views_one: Sum<1>, Tally);
view_bundle!(views_two: Sum<10>, Tally);
view_bundle!(views_three: Sum<100>, Tally);
view_bundle!(views_broken: Broken, Tally);
view_bundle!(views_brittle: Brittle);
view_bundle!(views_moved: Moved);
view_bundle!(views_shattered: Shattered);
view_bundle!(views_panicking: Sum<1000>, Tally);
/// Reads every note cited by a [`Posted`] event in one `read_all` round and emits their sum as [`Pong`].
#[derive(Default)]
struct SumNotes;

impl Reactor for SumNotes {
    const NAME: ReactorName = ReactorName::new("sum-notes");

    type Subscribes = (Event<Posted>,);
    type Reads = ();
    type Emits = (Event<Pong>,);
    type Config = ();

    async fn react(&self, entry: &Entry, env: &mut ReactorEnv<Self::Reads, Self::Emits>) -> Result<(), FaultError> {
        let posted = decode::<Posted>(&entry.payload).map_err(|error| FaultError::new(text!("{error}")))?;
        let notes = env.read(posted.notes).await?;
        let mut sum = 0_u64;
        let count = u32::try_from(notes.notes.len()).unwrap_or(u32::MAX);
        for read in env.read_all(&notes.notes).await {
            let note = read?;
            sum = sum.saturating_add(u64::from(note.text));
        }

        Ok(env.emit(&Pong { value: count, seen: sum })?)
    }
}

macro_rules! stage_event {
    ($ty:ident, $name:literal) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
        #[kind(name = $name)]
        struct $ty {
            value: u32,
        }
    };
}

stage_event!(Step0, "test.reactors.step0");
stage_event!(Step1, "test.reactors.step1");
stage_event!(Step2, "test.reactors.step2");
stage_event!(Step3, "test.reactors.step3");
stage_event!(Step4, "test.reactors.step4");
stage_event!(Step5, "test.reactors.step5");

macro_rules! relay_reactor {
    ($ty:ident, $name:literal, $in_ty:ty, $out_ty:ident) => {
        #[derive(Default)]
        struct $ty;

        impl Reactor for $ty {
            const NAME: ReactorName = ReactorName::new($name);

            type Subscribes = (Event<$in_ty>,);
            type Reads = ();
            type Emits = (Event<$out_ty>,);
            type Config = ();

            async fn react(
                &self,
                entry: &Entry,
                env: &mut ReactorEnv<Self::Reads, Self::Emits>,
            ) -> Result<(), FaultError> {
                let incoming = decode::<$in_ty>(&entry.payload).map_err(|error| FaultError::new(text!("{error}")))?;
                Ok(env.emit(&$out_ty { value: incoming.value + 1 })?)
            }
        }
    };
}

relay_reactor!(Relay0, "relay-0", Step0, Step1);
relay_reactor!(Relay1, "relay-1", Step1, Step2);
relay_reactor!(Relay2, "relay-2", Step2, Step3);
relay_reactor!(Relay3, "relay-3", Step3, Step4);
relay_reactor!(Relay4, "relay-4", Step4, Step5);
relay_reactor!(MutualA, "mutual-a", Step0, Step1);
relay_reactor!(MutualB, "mutual-b", Step1, Step0);

/// Emits `ping.value` [`Ack`] intents in a single reaction batch, exercising wide fan-outs.
#[derive(Default)]
struct Fanout;

impl Reactor for Fanout {
    const NAME: ReactorName = ReactorName::new("fanout");

    type Subscribes = (Event<Ping>,);
    type Reads = ();
    type Emits = (Event<Ack>,);
    type Config = ();

    async fn react(&self, entry: &Entry, env: &mut ReactorEnv<Self::Reads, Self::Emits>) -> Result<(), FaultError> {
        let ping = decode::<Ping>(&entry.payload).map_err(|error| FaultError::new(text!("{error}")))?;
        for index in 0..ping.value {
            env.emit(&Ack { version: index })?;
        }
        Ok(())
    }
}

reactor_bundle!(reactors_one:
    Watch<0>, Other<1>, Busy, Looper, Nosy, Haunted, Greedy, Orphan, Forger, Smuggler, Biased, Verbose, SumNotes,
    Relay0, Relay1, Relay2, Relay3, Relay4, MutualA, MutualB, Fanout,
    Exhausted<STARVED>, Exhausted<BLOATED>, Exhausted<TRAPPED>, MoverOne);
reactor_bundle!(reactors_two: Watch<1000>, Other<2>, MoverTwo);
reactor_bundle!(reactors_panicking: Other<3>);

/// Executors that know the tests' bundles by their digests, panicking as they compile [`views_panicking`] or
/// [`reactors_panicking`], and replay each view and reaction through the guest's own runners, a fresh one at each call:
/// a guest's runner is held on one thread, and a view or a suspended reaction travels between threads. What they know
/// is fixed as they are made, so they hold no lock.
struct Replaying {
    views: BTreeMap<Digest, &'static [&'static DeclaredView]>,
    reactors: BTreeMap<Digest, &'static [&'static DeclaredReactor]>,
    panics: [Digest; 2],
}

impl Replaying {
    /// Executors knowing every bundle of the tests.
    fn new() -> Self {
        let views = [
            views_one(),
            views_two(),
            views_three(),
            views_broken(),
            views_brittle(),
            views_moved(),
            views_shattered(),
        ]
        .into_iter()
        .map(|bundle| (bundle.reference().digest(), bundle.declared))
        .collect();
        let reactors = [reactors_one(), reactors_two()]
            .into_iter()
            .map(|bundle| (bundle.reference().digest(), bundle.declared))
            .collect();

        let panics = [views_panicking().reference().digest(), reactors_panicking().reference().digest()];

        Self { views, reactors, panics }
    }

    /// Panics when `bundle_digest` is a bundle that does not compile.
    fn panic_on(&self, bundle_digest: Digest) {
        assert!(!self.panics.contains(&bundle_digest), "the bundle does not compile");
    }
}

/// A view as each call has left it: what it was folded with and resumed with, replayed through a fresh runner.
struct Replayed {
    declared: &'static DeclaredView,
    calls: Vec<Call>,
}

/// One call that changed a view.
enum Call {
    Restore(Vec<u8>),
    Fold(Vec<Entry>),
    Resume(ViewFoldResume),
}

impl Replayed {
    /// The view, as its calls so far left it.
    fn rebuilt(&self) -> ViewRun {
        let mut run = self.declared.open();
        for call in &self.calls {
            match call {
                Call::Restore(bytes) => {
                    let _ = run.restore(bytes);
                }
                Call::Fold(entries) => {
                    let _ = run.fold_batch(entries.clone());
                }
                Call::Resume(input) => {
                    let _ = run.resume(input.clone());
                }
            }
        }
        run
    }

    /// The view's step on `call`, which it then keeps.
    fn call(&mut self, call: Call) -> LiveFold {
        let mut run = self.rebuilt();
        let step = match &call {
            Call::Restore(_) => ViewFoldStep::Done,
            Call::Fold(entries) => run.fold_batch(entries.clone()),
            Call::Resume(input) => run.resume(input.clone()),
        };
        self.calls.push(call);

        match step {
            ViewFoldStep::Read(targets) => LiveFold::Read(targets),
            ViewFoldStep::ReadSchema(kind_id) => LiveFold::ReadSchema(kind_id),
            ViewFoldStep::Done => LiveFold::Done,
            ViewFoldStep::Fault { entry, detail } => LiveFold::Fault { reason: ViewFaultReason::Failed, entry, detail },
        }
    }
}

impl LiveView for Replayed {
    fn fold_batch(&mut self, entries: Vec<Entry>, _: &dyn aethereal_actor::Cancels) -> LiveFold {
        self.call(Call::Fold(entries))
    }

    fn resume(&mut self, input: ViewFoldResume, _: &dyn aethereal_actor::Cancels) -> LiveFold {
        self.call(Call::Resume(input))
    }

    fn query(&mut self, query: &[u8], _: &dyn aethereal_actor::Cancels) -> LiveQuery {
        let reply = self.rebuilt().query(query);

        // The brittle view's refusal stands for a trap in its module: the call halts.
        match reply {
            ViewQueryReply::Fault(detail) if self.declared.name() == BRITTLE => {
                LiveQuery::Fault { reason: ViewFaultReason::Trapped, detail }
            }
            reply => LiveQuery::Reply(reply),
        }
    }

    fn snapshot(&mut self, _: &dyn aethereal_actor::Cancels) -> LiveSnapshot {
        self.rebuilt().snapshot().map_or(LiveSnapshot::Unavailable, LiveSnapshot::Snapshot)
    }

    fn restore(&mut self, bytes: &[u8], _: &dyn aethereal_actor::Cancels) -> Result<(), FaultError> {
        let mut run = self.rebuilt();
        run.restore(bytes)?;
        self.calls.push(Call::Restore(bytes.to_vec()));
        Ok(())
    }
}

struct ReplayingViews {
    views: &'static [&'static DeclaredView],
}

impl CompiledViewBundle for ReplayingViews {
    fn open(&self, name: ViewName, _: ViewLimits, _: &dyn aethereal_actor::Cancels) -> OpenedView {
        let Some(&declared) = self.views.iter().find(|view| view.name() == name) else {
            return OpenedView::Fault { reason: ViewFaultReason::UnknownView, detail: text!("no such view") };
        };

        OpenedView::Ready(ViewInstance::new(Replayed { declared, calls: Vec::new() }))
    }
}

impl ViewExecutor for Replaying {
    fn compile(&self, bundle_digest: Digest, _: &[u8]) -> Result<ViewBundleCode, Str> {
        self.panic_on(bundle_digest);
        let Some(&views) = self.views.get(&bundle_digest) else {
            return Err(text!("unknown view bundle"));
        };

        Ok(ViewBundleCode::new(ReplayingViews { views }))
    }
}

/// A suspended reaction: what it was started on, and each answer it was resumed with since.
struct Replay {
    declared: &'static DeclaredReactor,
    entry: Entry,
    config: Option<Vec<u8>>,
    answers: Vec<ReactorResume>,
}

impl Replay {
    /// Replays the reaction, and answers with its step, suspending it again when it waits.
    fn step(self) -> ReactorExecutionStep {
        let mut run = ReactorRun::new();
        let mut step = match self.config.as_deref() {
            None => self.declared.start(&mut run, self.entry.clone()),
            Some(bytes) => self.declared.start_configured(&mut run, self.entry.clone(), bytes),
        };
        for answer in &self.answers {
            step = run.resume(answer.clone());
        }

        ReactorExecutionStep::of_guest(step, move || SuspendedReaction::new(self))
    }
}

impl SuspendedReactor for Replay {
    fn resume(mut self: Box<Self>, input: &ReactorResume, _: &dyn aethereal_actor::Cancels) -> ReactorExecutionStep {
        self.answers.push(input.clone());
        self.step()
    }
}

/// A suspended reaction that is never resumed (used by forged-step tests).
struct Unresumed;

impl SuspendedReactor for Unresumed {
    fn resume(self: Box<Self>, _: &ReactorResume, _: &dyn aethereal_actor::Cancels) -> ReactorExecutionStep {
        ReactorExecutionStep::Fault { reason: ReactorFaultReason::Failed, detail: text!("unexpected resume") }
    }
}

struct ReplayingBundle {
    reactors: &'static [&'static DeclaredReactor],
}

impl CompiledReactorBundle for ReplayingBundle {
    fn start(
        &self,
        request: ReactorStart,
        _: ReactionLimits,
        _: &dyn aethereal_actor::Cancels,
    ) -> ReactorExecutionStep {
        if let Some(reason) = exhausted(request.name) {
            return ReactorExecutionStep::Fault { reason, detail: verbose_detail() };
        }
        if request.name == Nosy::NAME {
            let Ok(payload) = to_bare(&Total) else {
                panic!("total encodes");
            };
            let call = ViewQueryCall { view: SUM, kind_key: Total::KEY, kind_id: KindId::of::<Total>(), payload };
            return ReactorExecutionStep::Suspended {
                need: ReactorNeed::Query(vec![call]),
                run: SuspendedReaction::new(Unresumed),
            };
        }
        if request.name == Forger::NAME {
            let mut batch = Batch::new();
            let _ = batch.event(
                &crate::ReactorAdvanced { reactor: Forger::NAME, through: request.entry.seq },
                Cause::Entry(request.entry.seq),
            );
            return ReactorExecutionStep::Done { batch };
        }
        if request.name == Smuggler::NAME {
            let mut batch = Batch::new();
            let _ = batch.event(&Ack { version: 0 }, Cause::Entry(request.entry.seq));
            return ReactorExecutionStep::Done { batch };
        }
        let declared = self.reactors.iter().find(|reactor| reactor.name() == request.name);
        let Some(&declared) = declared else {
            return ReactorExecutionStep::Fault {
                reason: ReactorFaultReason::UnknownReactor,
                detail: text!("no such reactor"),
            };
        };

        Replay { declared, entry: request.entry, config: request.config, answers: Vec::new() }.step()
    }
}

impl ReactorExecutor for Replaying {
    fn compile(&self, bundle_digest: Digest, _: &[u8]) -> Result<ReactorBundleCode, Str> {
        self.panic_on(bundle_digest);
        let reactors = self.reactors.get(&bundle_digest).copied().unwrap_or(&[]);

        Ok(ReactorBundleCode::new(ReplayingBundle { reactors }))
    }
}

/// Runs every job inline as it is handed out, over a vault, and every blocking turn inline as it is handed out, but
/// those of actors of the kinds it holds, which it keeps in the order handed until the test lets them go. A runner is
/// handed turns through `&self`, so what it holds is behind a lock of its own; how many it holds is reported only as
/// the seam itself is the subject.
struct Holding {
    inline: Inline,
    holds: Vec<KindName>,
    held: Mutex<VecDeque<BlockingWork>>,
}

impl Holding {
    /// Runs jobs over `memory`, holding the blocking turns of actors of `holds`' kinds.
    fn over(memory: &Arc<Memory>, holds: Vec<KindName>) -> Self {
        let services = Service::<dyn Vault>::of(Arc::clone(memory) as Arc<dyn Vault>).added_to(Services::none());

        Self { inline: Inline::new(Arc::new(services)), holds, held: Mutex::default() }
    }

    /// What it holds, whatever a thread that panicked holding it left.
    fn held(&self) -> MutexGuard<'_, VecDeque<BlockingWork>> {
        self.held.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// How many turns it holds.
    fn count(&self) -> usize {
        self.held().len()
    }

    /// Runs every turn it holds, in the order handed.
    fn let_go_all(&self) {
        let held: Vec<_> = self.held().drain(..).collect();
        for work in held {
            work.run(0);
        }
    }
}

impl Jobs for Holding {
    fn start(&self, id: JobId, of: JobType, job: Taken) {
        self.inline.start(id, of, job);
    }

    fn stop(&self, _: JobId) {}

    fn most(&self) -> usize {
        usize::MAX
    }
}

impl BlockingRunner for Holding {
    fn run(&self, work: BlockingWork, near: usize) {
        if !self.holds.contains(work.path().last().kind()) {
            work.run(near);
            return;
        }
        self.held().push_back(work);
    }
}

/// A runner holding back every view's compiling until the test lets it go.
fn holding_opens(memory: &Arc<Memory>) -> Arc<Holding> {
    Arc::new(Holding::over(memory, vec![ViewBundleCompiler::NAME]))
}

/// Bounds no test reaches but those that test them.
fn roomy() -> JournalSettings {
    JournalSettings {
        most_artifact_bytes: 1 << 16,
        most_batch_events: 512,
        most_read_entries: 64,
        ..JournalSettings::default()
    }
}

/// A harness running the journal and the reactors with `settings` over `runner`, recording its jobs.
fn running(runner: Arc<Holding>, settings: ReactorSettings) -> Result<Harness<Desk>, Unheard> {
    let program = Desk::program().with_cycle::<()>().root_with::<Journal>(roomy()).root_with::<Reactors>(settings);
    let mut harness = Harness::of(program)?;
    Steps::engine(harness.host()).set_jobs(Arc::clone(&runner) as Arc<dyn Jobs>);
    Steps::engine(harness.host()).set_blocking(runner);
    Steps::engine(harness.host()).record_jobs();

    Ok(harness)
}

/// A harness running the journal and the reactors over `memory`, holding nothing back.
fn over(memory: &Arc<Memory>, settings: ReactorSettings) -> Result<Harness<Desk>, Unheard> {
    running(Arc::new(Holding::over(memory, Vec::new())), settings)
}

/// A harness running the journal and the reactors over a fresh vault, holding nothing back.
fn fresh() -> Result<Harness<Desk>, Unheard> {
    over(&Arc::new(Memory::default()), ReactorSettings::default())
}

/// Appends `batch` at the head as it is, which commits.
fn commit(harness: &mut Harness<Desk>, batch: &Batch) -> Result<(), Unheard> {
    let journal = harness.root::<Journal>();
    let expect_head = log(harness)?.last().map_or(Seq::ZERO, |entry| entry.seq);
    let batch = harness.put(to_bytes(batch)?)?;
    let asked = harness.ask(journal, &Append { expect_head, batch })?;
    let Answered::Yes(appended) = harness.answer(asked)? else {
        panic!("the journal answers every append");
    };
    assert!(matches!(appended, Appended::Committed { .. }), "the batch commits, not {appended:?}");

    Ok(())
}

/// Appends a batch of the seeded events `events`, and settles.
fn seed<K: Kind + Encode<Journaled>>(harness: &mut Harness<Desk>, events: &[K]) -> Result<(), Unheard> {
    let mut batch = Batch::new();
    for event in events {
        assert_eq!(batch.event(event, Cause::Seed), Ok(()));
    }
    commit(harness, &batch)?;
    settle(harness);

    Ok(())
}

/// Every entry of the log.
fn log(harness: &mut Harness<Desk>) -> Result<Vec<Entry>, Unheard> {
    let journal = harness.root::<Journal>();
    let mut entries: Vec<Entry> = Vec::new();
    loop {
        let since = entries.last().map_or(Seq::ZERO, |entry| entry.seq);
        let asked = harness.ask(journal, &ReadEntries { since, limit: 64 })?;
        let Answered::Yes(EntriesRead::Read { entries: page, .. }) = harness.answer(asked)? else {
            panic!("the journal reads its log");
        };
        let bytes = harness.read(&page).map(<[u8]>::to_vec).unwrap_or_default();
        let page = from_bytes::<Vec<Entry>>(&bytes, &mut Budget::new(1 << 20))?;
        if page.is_empty() {
            return Ok(entries);
        }
        entries.extend(page);
    }
}

/// The names of the resources logged as dropped by each [`Reaction`] that turned since the engine began recording
/// turns, as of the last step: what each gave and no mail carried, or was handed and did not take (ADR-0010).
fn dropped_by_reactions(harness: &mut Harness<Desk>) -> Vec<String> {
    let engine = Steps::engine(harness.host());
    let mut seats: Vec<_> = engine
        .take_turned()
        .into_iter()
        .filter(|turned| *turned.path.last().kind() == Reaction::NAME)
        .map(|turned| turned.actor)
        .collect();
    seats.sort_by_key(|seated| (seated.seat.number(), seated.id.bits()));
    seats.dedup();

    seats
        .into_iter()
        .flat_map(|seated| engine.log(seated))
        .filter_map(|entry| match entry {
            aethereal_actor::Entry::Dropped(name) => Some(name.to_string()),
            _ => None,
        })
        .collect()
}

/// The events of `K` in `entries`, each with its position and cause.
fn events<K: Kind + Decode<Journaled>>(entries: &[Entry]) -> Vec<(Seq, Cause, K)> {
    entries
        .iter()
        .filter(|entry| entry.kind_key == K::KEY)
        .filter_map(|entry| Some((entry.seq, entry.cause, decode::<K>(&entry.payload).ok()?)))
        .collect()
}

/// The pongs in the log, by their numbers and what they saw.
fn pongs(harness: &mut Harness<Desk>) -> Result<Vec<Pong>, Unheard> {
    Ok(events::<Pong>(&log(harness)?).into_iter().map(|(_, _, pong)| pong).collect())
}

/// The reactors' faults in the log.
fn reactor_faults(harness: &mut Harness<Desk>) -> Result<Vec<ReactorFault>, Unheard> {
    Ok(events::<ReactorFault>(&log(harness)?).into_iter().map(|(_, _, fault)| fault).collect())
}

/// The views' faults in the log.
fn view_faults(harness: &mut Harness<Desk>) -> Result<Vec<ViewFault>, Unheard> {
    Ok(events::<ViewFault>(&log(harness)?).into_iter().map(|(_, _, fault)| fault).collect())
}

/// Steps until nothing is left to run, and answers with the kind of each job the engine handed out since this was last
/// asked. A job or a blocking turn run inline finishes into the engine's feed, which only the next step brings: so it
/// settles and steps once more, again until that step hands out no job, brings in no turn, and leaves nothing to run.
fn settle(harness: &mut Harness<Desk>) -> Vec<KindId> {
    let mut started = Vec::new();
    loop {
        harness.settle();
        let flying = Steps::engine(harness.host()).blocking_in_flight().len();
        harness.step();
        let jobbed: Vec<KindId> = Steps::engine(harness.host())
            .take_jobbed()
            .into_iter()
            .filter_map(|jobbed| match jobbed {
                Jobbed::Started { kind, .. } => Some(kind),
                Jobbed::Stopped(_) => None,
            })
            .collect();
        let engine = Steps::engine(harness.host());
        let is_still = engine.is_idle() && engine.blocking_in_flight().len() == flying;

        if jobbed.is_empty() && is_still {
            return started;
        }
        started.extend(jobbed);
    }
}

/// How many times the runner of the view `name` has compiled a version's bundle, as of the last step.
fn compiles(harness: &mut Harness<Desk>, name: ViewName) -> Result<u64, Unheard> {
    let runner = runner(harness, name);

    Ok(harness.state(runner)?.compilers)
}

/// What to deploy: each view and reactor, by its name, from its bundle.
#[derive(Default)]
struct Deployment<'a> {
    views: Vec<(ViewName, &'a Bundle<DeclaredView>)>,
    reactors: Vec<(ReactorName, &'a Bundle<DeclaredReactor>, Option<aethereal_bloomery_journal::ErasedRef>)>,
    loop_budgets: Vec<(ReactorName, u32)>,
}

impl<'a> Deployment<'a> {
    /// It, with the view `name` of `bundle`.
    fn view(mut self, name: ViewName, bundle: &'a Bundle<DeclaredView>) -> Self {
        self.views.push((name, bundle));
        self
    }

    /// It, with the reactor `name` of `bundle`, with no static config.
    fn reactor(mut self, name: ReactorName, bundle: &'a Bundle<DeclaredReactor>) -> Self {
        self.reactors.push((name, bundle, None));
        self
    }

    /// It, with the reactor `name` of `bundle`, bound to static config `config`.
    fn reactor_configured(
        mut self,
        name: ReactorName,
        bundle: &'a Bundle<DeclaredReactor>,
        config: aethereal_bloomery_journal::ErasedRef,
    ) -> Self {
        self.reactors.push((name, bundle, Some(config)));
        self
    }

    /// Sets an explicit per-reactor loop re-entry budget in `ReactorSet::loop_budgets`.
    fn loop_budget(mut self, name: ReactorName, iterations: u32) -> Self {
        self.loop_budgets.push((name, iterations));
        self
    }

    /// Its set, and a batch staging its bundles and the set and moving the deployment's head to it.
    fn batch(&self) -> (Batch, Ref<ReactorSet>) {
        let mut batch = Batch::new();
        let mut set = ReactorSet::default();
        for (name, bundle) in &self.views {
            let Ok(bundle) = batch.stage(&bundle.blob) else {
                panic!("a bundle stages");
            };
            set.views.insert(*name, ViewRef { bundle, name: *name });
        }
        for (name, bundle, config) in &self.reactors {
            let Ok(bundle) = batch.stage(&bundle.blob) else {
                panic!("a bundle stages");
            };
            set.reactors.insert(*name, ReactorRef { bundle, name: *name, config: *config });
        }
        for &(name, budget) in &self.loop_budgets {
            set.loop_budgets.insert(name, budget);
        }
        let Ok(set) = batch.stage(&set) else {
            panic!("a set stages");
        };
        assert_eq!(batch.event(&active().move_to(set).into_event(), Cause::Seed), Ok(()));

        (batch, set)
    }
}

/// The head the tests deploy through: the settings' default.
fn active() -> Head<ReactorSet> {
    Head::new(Symbol::new("reactors/active"))
}

/// Deploys `deployment`, and settles: answers with its set.
fn deploy(harness: &mut Harness<Desk>, deployment: &Deployment<'_>) -> Result<Ref<ReactorSet>, Unheard> {
    let (batch, set) = deployment.batch();
    commit(harness, &batch)?;
    settle(harness);

    Ok(set)
}

/// Moves the deployment's head back to `set`, and settles.
fn roll_back(harness: &mut Harness<Desk>, set: Ref<ReactorSet>) -> Result<(), Unheard> {
    let mut batch = Batch::new();
    assert_eq!(batch.event(&active().move_to(set).into_event(), Cause::Seed), Ok(()));
    commit(harness, &batch)?;
    settle(harness);

    Ok(())
}

/// Asks the reactors' root the query `query` of the view `view`, its answer read later.
fn asking<Q: Encode<Bare>>(
    harness: &mut Harness<Desk>,
    view: ViewName,
    query: &Q,
) -> Result<Asked<ViewQueried>, Unheard> {
    let reactors = harness.root::<Reactors>();
    let query = harness.put(bare(query))?;
    harness.ask(reactors, &QueryView { view, query })
}

/// Asks the runner of the view `view` the query `query` directly at `/reactors/view/<view>`, its answer read later.
fn asking_direct<Q: Encode<Bare>>(
    harness: &mut Harness<Desk>,
    view: ViewName,
    query: &Q,
) -> Result<Asked<ViewQueried>, Unheard> {
    let runner = runner(harness, view);
    let query = harness.put(bare(query))?;
    harness.ask(runner, &QueryView { view, query })
}

/// What the reactors' root answers the query `query` of the view `view`: none when it is not deployed.
fn ask<Q: Encode<Bare>, A: Kind + Decode<Bare>>(
    harness: &mut Harness<Desk>,
    view: ViewName,
    query: &Q,
) -> Result<Option<A>, Unheard> {
    let asked = asking(harness, view, query)?;
    answered(harness, asked)
}

/// What the runner of the view `view` answers the query `query` asked directly at `/reactors/view/<view>`.
fn ask_direct<Q: Encode<Bare>, A: Kind + Decode<Bare>>(
    harness: &mut Harness<Desk>,
    view: ViewName,
    query: &Q,
) -> Result<Option<A>, Unheard> {
    let asked = asking_direct(harness, view, query)?;
    answered(harness, asked)
}

/// What the reactors' root answers a query of the sum's total.
fn total(harness: &mut Harness<Desk>) -> Result<Option<u64>, Unheard> {
    Ok(ask::<Total, Totalled>(harness, SUM, &Total)?.map(|totalled| totalled.total))
}

/// The sum's total a query of it asked as `asked` was given.
fn total_of(harness: &mut Harness<Desk>, asked: Asked<ViewQueried>) -> Result<Option<u64>, Unheard> {
    Ok(answered::<Totalled>(harness, asked)?.map(|totalled| totalled.total))
}

/// What a query asked as `asked` was answered, as it came.
fn queried(harness: &mut Harness<Desk>, asked: Asked<ViewQueried>) -> Result<ViewQueried, Unheard> {
    let Answered::Yes(queried) = harness.answer(asked)? else {
        panic!("every query is answered");
    };
    Ok(queried)
}

/// The answer a query asked as `asked` was given, read as an `A`, or none when its view is not deployed.
fn answered<A: Kind + Decode<Bare>>(
    harness: &mut Harness<Desk>,
    asked: Asked<ViewQueried>,
) -> Result<Option<A>, Unheard> {
    match queried(harness, asked)? {
        ViewQueried::Answer { kind_key, kind_id, payload } => {
            assert_eq!((kind_key, kind_id), (A::KEY, KindId::of::<A>()));
            let bytes = harness.read(&payload).map(<[u8]>::to_vec).unwrap_or_default();
            let Ok(answer) = from_bare::<A>(&bytes) else {
                panic!("the answer reads");
            };
            Ok(Some(answer))
        }
        ViewQueried::Fault { .. } => panic!("the views refuse no query"),
        ViewQueried::Faulted => panic!("the view asked has not failed"),
        ViewQueried::NotDeployed => Ok(None),
    }
}

/// The runner of the view `name`, beneath the reactors' root.
fn runner(harness: &mut Harness<Desk>, name: ViewName) -> ActorRef<ViewRunner> {
    let path = aethereal_actor::path::<ViewRunner>(name);
    let found = Steps::engine(harness.host()).table().found(path.names(), KindId::of::<ViewRunner>());
    let Some(seated) = found else {
        panic!("the view {name} has a runner");
    };

    ActorRef::found(seated)
}

/// `value`'s bare bytes: a view's query as it crosses into its module.
fn bare<T: Encode<Bare>>(value: &T) -> Vec<u8> {
    let Ok(bytes) = to_bare(value) else {
        panic!("a query encodes");
    };
    bytes
}

/// A batch seeding the notes `texts` as a list a posted entry cites.
fn posting(texts: &[u32]) -> Batch {
    let mut batch = Batch::new();
    let notes: Vec<Ref<Note>> = texts
        .iter()
        .map(|&text| {
            let Ok(note) = batch.stage(&Note { text }) else {
                panic!("a note stages");
            };
            note
        })
        .collect();
    let Ok(notes) = batch.stage(&Notes { notes }) else {
        panic!("notes stage");
    };
    assert_eq!(batch.event(&Posted { notes }, Cause::Seed), Ok(()));
    batch
}
