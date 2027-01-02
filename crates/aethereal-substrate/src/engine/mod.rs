//! The engine: it runs turns in steps, and applies what they asked for (ADR-0009, ADR-0011).

mod ask;
mod batch;
mod birth;
mod blocking;
pub use blocking::{BlockingRunner, BlockingWork, CancelToken, DeadlinePassed, InlineBlocking, MOST_BLOCKING_INBOX};
mod bring;
mod buffers;
mod costs;
mod debts;
mod due;
mod fold;
mod fuse;
mod gift;
mod jobs;
pub use jobs::{Finish, Inline, Jobs, NoRoom, NoRunner, Panicked, Taken, Waits};
mod lifecycle;
mod made;
#[cfg(any(test, feature = "harness"))]
pub mod outside;
mod plan;
mod rehearsal;
mod roots;
mod route;
mod run;
mod setup;
mod since;
mod step;
mod terminate;
#[cfg(test)]
mod tests;
mod upgrade;
mod wake;

pub use bring::{Closed, Feed};
pub use costs::Tally;
pub use fold::{Fold, Folding};
pub use fuse::Hops;
pub use plan::{Plan, Share, Split, SplitCost, Whole, Workers};
pub use route::Lists;
pub use setup::Setup;

use crate::flight::FlightRecorder;
use crate::heads::Heads;
use crate::log;
use crate::stages::Stages;
use crate::stats::Stats;
use crate::stream::{self, Handed, Streams};
use crate::watch::{Notice, Watches};
use crate::{ActorTable, Blobs, BySeat, Folded, Lives, Log, Part, lives, rounded};
use aethereal_actor::pins::{self, Change};
use aethereal_actor::{
    Above, ActorName, Arena, Bytes, Cycling, Entry, Figures, Gift, Guests, Instances, JobType, Keeping, KeptLog, Links,
    MailId, Maker, NoGuests, Process, Puts, Refused, Runs, SeatNumber, Seated, Seats, Sleep, StallReport, Stored,
    Submitted, Time, Unfit, Utf8, WallTime,
};
use aethereal_data::Digest;
use aethereal_data::{ActorPath, KindId};
use ask::Waiting;
use costs::{Costs, ItemKind};
use crossbeam_queue::SegQueue;
use debts::Debts;
use due::{Alarm, Deadlines};
use lifecycle::Staging;
pub use lifecycle::{Halted, Lifecycle, Unbooted};
use made::Made;
use plan::Packing;
use std::collections::VecDeque;
use std::num::{NonZeroU32, NonZeroUsize};
use std::ops::Range;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

/// The engine: its actors, the views of them, and the steps their turns run in (ADR-0011).
///
/// A step runs every actor that has something to react to, one turn for each
/// item in its stream as the step began. When the turns have finished the
/// engine folds their effects into the views, each with the context it was
/// emitted in. What a step's turns sent is in the streams for a later step.
///
/// A step is planned, run, and applied. [`Engine::plan`] takes each actor
/// with something to run out of the engine and shares the actors among the
/// workers; each worker runs its share through [`Engine::reading`]; and
/// [`Engine::apply`] puts the actors back and folds what their turns asked
/// for. Every view folds the same in whatever order turns come, so it takes
/// each worker's turns as they are. [`Engine::step`]
/// does all three on the thread that calls it: the whole of a browser host's
/// engine (ADR-0001).
pub struct Engine {
    /// Which actors there are: the first view.
    table: ActorTable,
    /// What each actor has to react to.
    streams: Folded<Streams>,
    /// Who watches each actor, and which have ended.
    watches: Folded<Watches>,
    /// Who subscribes to each stage of the lifecycle, and whether an actor asked the program to stop (ADR-0020).
    stages: Folded<Stages>,
    /// The head of each kind code has been published for, each numbered (ADR-0054).
    heads: Folded<Heads>,
    /// Whether the engine's one publisher has been handed to a root yet (ADR-0054).
    publishing: Publishing,
    /// Where the program's lifecycle stands, and the stage whose chain it waits on (ADR-0020).
    staging: Staging,
    /// What each actor logged most recently.
    log: Folded<Log>,
    /// How the chassis reads the program's memory, each part's guests as last measured, and the bytes each actor
    /// that sends holds unsent, as it last said (ADR-0053).
    stats: Stats,
    /// Fixed-size circular turn ring and frozen stall snapshots for causal slowdown diagnosis.
    flight: FlightRecorder,
    /// How far each actor's life has gone: the mail it has sent, and whether it has ended.
    lives: Folded<Lives>,
    /// The seats of the actors the engine still runs, the live ones and the ended ones whose closing turn is still
    /// to run, in parts as the views keep them: part `p` holds every seat numbered `p` more than a multiple of the
    /// number of parts. An actor leaves its seat when its closing turn takes it.
    seating: Vec<Seating>,
    /// The actors themselves, in the same parts, kept apart from their seats, which the workers read while they run.
    actors: Vec<BySeat<Held>>,
    /// The parts that may have something to run in the next step: each part the last fold reached, and every part once
    /// a root is made. A part with something to run is always among them, so a step looks at no other.
    waiting: Vec<usize>,
    /// The instances each part's actors run their code in, which the engine carries with the part and never looks
    /// into (ADR-0015).
    instances: Vec<Instances>,
    /// The guests' code the engine runs, which each part's instances carry (ADR-0015): none for an engine made
    /// without it.
    guests: Arc<dyn Guests>,
    /// The native types the program keeps by name, which a guest may spawn, and each part's instances carry
    /// (ADR-0009): none for an engine made without them.
    links: Arc<Links>,
    /// The seats each part gives the children its turns spawn: its own free seats and new numbers, and those set
    /// aside for it in other parts (ADR-0013).
    seats: Vec<Seats>,
    /// How many seats in other parts each part keeps set aside: starts at [`ASIDE`] and grows up to [`MOST_ASIDE`]
    /// when a step's spawns exhaust it.
    aside: Vec<usize>,
    /// How many actors sit in each part.
    seated: Vec<usize>,
    /// How many actors sit in all the parts.
    actors_seated: usize,
    /// What the turns waiting in each part are expected to cost, in nanoseconds, as of the last fold.
    expected: Vec<u64>,
    /// What planning and gathering a step pack parts in.
    packing: Packing,
    /// What the steps hand out, emptied and kept from one step to the next for its room, so a step allocates none of
    /// it again.
    spare: Spare,
    /// Where mail is written: for each parity of step, an arena for each writer, the first for mail sent between
    /// steps.
    arenas: [Vec<Arena>; 2],
    /// What each worker fills in a step, by writer, emptied and kept from one step to the next for its room.
    lists: Vec<Lists>,
    /// The writers the last plan handed lists to: the only rows of `lists` that step's turns route records into.
    writing: Range<usize>,
    /// How long turns take, as measured so far.
    costs: Costs,
    /// The expected work of recent steps, in nanoseconds: a moving average weighted to the most recent.
    recent: u64,
    /// The number of the last step run. No step has run at zero.
    step: u64,
    /// The time the host passed in with the last step planned, which its turns read: [`Time::ZERO`] before the first
    /// (ADR-0011, ADR-0018).
    now: Time,
    /// The wall time the host passed in with the last step planned, which its turns read: [`WallTime::ZERO`] before
    /// the first (ADR-0001).
    wall_time: WallTime,
    /// The most bytes one read of a piece of mail may allocate.
    /// Whether its turns are recorded: from when a harness seats the outside (ADR-0036).
    #[cfg(any(test, feature = "harness"))]
    recording: bool,
    /// The turns recorded and not yet taken.
    #[cfg(any(test, feature = "harness"))]
    turned: Vec<outside::Turned>,
    /// The asks whether to move onto a kind's head recorded and not yet taken (ADR-0054).
    #[cfg(any(test, feature = "harness"))]
    asked_to_move: Vec<outside::AskedToMove>,
    /// Whether what it asks of the host's jobs is recorded: from when a test asks it to.
    #[cfg(any(test, feature = "harness"))]
    recording_jobs: bool,
    /// What it asked of the host's jobs while it recorded them, and not yet taken.
    #[cfg(any(test, feature = "harness"))]
    jobbed: Vec<outside::Jobbed>,
    read_limit: usize,
    /// The most fused hops one part runs in one step (ADR-0013).
    hops: usize,
    /// The most nanoseconds one actor's turns take in a step before the rest are carried over: none on one worker.
    slice: u64,
    /// How the sends made while a part could still fuse have fared, over every step so far.
    hopped: Hops,
    /// The host's quota for the bytes of mail in flight, shared equally among the arenas of every writer.
    mail_bytes: usize,
    /// The blobs the engine holds, with their pins (ADR-0014).
    blobs: Blobs,
    /// Where each writer holds the blobs its turns put, by its slot: kept from step to step, so each blob it puts
    /// has an id no other has had.
    puts: Vec<Puts>,
    /// The changes to pins made where no worker's buffer was open, taken at each sweep: kept for its room.
    unbuffered: Vec<Change>,
    /// The most bytes of buffers each actor keeps, freed from the blobs it put, to put in again (ADR-0042).
    most_kept_bytes: usize,
    /// The most steps a publish's group waits on mail or an ask its guests sent one another that its new code would
    /// drop, before it is parked (ADR-0054).
    most_flush_steps: NonZeroU32,
    /// The resources the chassis has handed in for the configs of roots it has not made yet (ADR-0010).
    handed: Vec<Gift>,
    /// The sources the chassis has made, to bring what it pushes onto their feeds in (ADR-0010).
    sources: Vec<bring::Bringing>,
    /// What runs the jobs turns run (ADR-0018): none until its host makes it.
    runner: jobs::Runner,
    /// The job types the program's guests may run, with [`Sleep`]: the code a guest's job is run with, found by its
    /// kind (ADR-0015, ADR-0018).
    guest_jobs: Vec<JobType>,
    /// The jobs that have run, pushed by whatever ran them, to bring in at the next bring.
    finished: Arc<SegQueue<jobs::Finished>>,
    /// The token each job in flight holds a copy of in its finish, so the copies beside this one count them.
    in_flight: Arc<()>,
    /// The jobs run past what the host lets be in flight, in the order run, handed out as those in flight finish.
    waiting_jobs: VecDeque<Submitted>,
    /// The changes to blobs' pins the jobs made as they ran, pushed by whatever ran them, summed with the next step's
    /// (ADR-0018).
    job_pins: pins::Queue,
    /// What every feed and every job handed out rings once what it brings is waiting, to wake the host (ADR-0010,
    /// ADR-0018).
    bell: wake::Bell,
    /// Parent-requested forced child terminations gathered from the step's turns, applied after views fold (ADR-0075).
    terminations: Vec<terminate::Termination>,
    /// Logical binding updates gathered from the step's turns, applied after concrete actor views fold (ADR-0076).
    bindings: Vec<crate::table::BindingChange>,
    /// The requests filed with a deadline, by when each is due (ADR-0041).
    deadlines: Deadlines,
    /// The wake the engine has asked of its host for the earliest of them (ADR-0041).
    alarm: Alarm,
    /// Its blocking actors' turns: what runs them apart from the steps, and those in flight (ADR-0072). Before its
    /// number, so each turn in flight is asked to stop before what it pins is forgotten.
    blocking: blocking::Blocking,
    /// Which engine of the process this is, in the id of each blob it holds. Last, so what the engine's actors held
    /// is let go of before the engine is forgotten.
    number: Number,
}

/// Why code put between steps was refused (ADR-0015).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CodeRefused {
    /// Its bytes would take the blobs past the host's budget.
    NoRoom,
    /// Its guests cannot run it.
    Unfit(Unfit),
}

/// Why the engine handed out no publisher: it makes one in its life, and has handed that one out (ADR-0054).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SecondPublisher;

/// Whether the engine has handed out its one publisher (ADR-0054).
enum Publishing {
    /// Not yet: the engine makes it as it hands it.
    Unhanded,
    /// To the config of a root, which holds the right from then on, or dropped it.
    Handed,
}

/// Which engine of the process an engine is: the engines a process makes are numbered in turn.
struct Number(u32);

/// The number the next engine the process makes takes.
///
/// An atomic rather than one-mail-at-a-time: one-mail-at-a-time serializes turns within one engine, whereas several
/// engines in a process may be constructed concurrently across threads and each needs a distinct number for its blob
/// and pin ids.
static ENGINES: AtomicU32 = AtomicU32::new(0);

impl Number {
    /// The next engine's number.
    ///
    /// # Panics
    ///
    /// Panics once a process has made `u32::MAX` engines.
    fn next() -> Self {
        let number = ENGINES.fetch_add(1, Ordering::Relaxed);
        assert!(number < u32::MAX, "no process makes u32::MAX engines");

        Self(number)
    }
}

impl Drop for Number {
    /// Forgets what was left for the engine's pins once its actors and blobs have gone.
    fn drop(&mut self) {
        pins::forget(self.0);
    }
}

/// One part of the engine's seats: the actors in them.
struct Seating {
    /// Each actor in a seat of this part.
    seated: BySeat<Sitting>,
}

/// An actor in its seat: what is fixed when it is seated, and the children it has made since.
struct Sitting {
    /// Where the actor stands.
    path: ActorPath,
    /// What stands above it.
    above: Above,
    /// Its kind: its type's id.
    kind: KindId,
    /// The children it has made, noted as each is seated: its own knowledge of the keys it has used (ADR-0008).
    made: Made,
    /// Whether it computes its turns ahead, and is shown each batch first, as it said when it was seated (ADR-0015).
    prepares: bool,
}

/// The actor of a seat, as the engine holds it, and what the engine keeps for it: what it owns, and what has arrived
/// for it with mail it has not handled (ADR-0010).
struct Held {
    actor: Holding,
    keeping: Keeping,
    /// The contexts of the requests it asked, waiting for their answers (ADR-0017).
    waiting: Waiting,
    /// The requests it held, until it answers them or lets them go (ADR-0017).
    debts: Debts,
}

/// Whether the engine holds the actor of a seat.
enum Holding {
    /// It does.
    Here(Box<dyn Runs>),
    /// It does not: the actor is out with a worker for the step.
    Away,
}

/// The engine as a step's workers read it while they run: the table, and the mail the last step sent (ADR-0011).
///
/// What a worker reads of its own actors, their seats, lives, and items, it
/// owns for the step, in the parts it was given.
pub struct Reading<'a> {
    /// Which engine of the process it reads, whose pins its turns change.
    engine: u32,
    table: &'a ActorTable,
    /// The blobs the store held as the step began.
    blobs: &'a Blobs,
    /// The arenas the last step's mail was written to, by writer.
    mail: &'a [Arena],
    /// Whether its turns are recorded, and the step they run in (ADR-0036).
    #[cfg(any(test, feature = "harness"))]
    recording: outside::Recording,
    read_limit: usize,
    /// The most fused hops one part runs in the step.
    hops: usize,
    /// The most nanoseconds one actor's turns take in the step before the rest of its items are carried over.
    slice: u64,
    /// The time the step carries (ADR-0018).
    now: Time,
    /// The wall time the step carries (ADR-0001).
    wall_time: WallTime,
    /// The stages of the chassis's cycle (ADR-0020).
    cycle: &'a [Cycling],
    /// The log as the step began, which turns read (ADR-0044).
    log: &'a Folded<Log>,
    /// What the engine keeps for its figures, as the step began (ADR-0053).
    stats: &'a Stats,
    /// The causal flight recorder as the step began.
    flight: &'a FlightRecorder,
    /// The heads as the step began, which a spawn from a head reads (ADR-0054).
    heads: &'a Folded<Heads>,
    /// The most bytes of buffers each actor keeps, which a buffer its turns drop unput is kept under (ADR-0042).
    most_kept_bytes: usize,
}

/// What a step hands out and takes back, kept empty between steps for its room.
#[derive(Default)]
struct Spare {
    /// Lists of the parts a worker runs.
    parcels: Vec<Vec<Parcel>>,
    /// Lists of the parts a worker folds.
    folds: Vec<Vec<fold::Pile>>,
    /// Parts to fold, each with a column of every view, emptied.
    piles: Vec<fold::Pile>,
    /// The endings the folded parts' watches hand on to the streams of the actors that watch.
    forward: Vec<Notice>,
    /// The parts some writer routed a record to in a step.
    touched: Vec<usize>,
    /// What each worker of a shared step left, while its parts are put back: empty between.
    left: Vec<(Lists, Arena, Puts)>,
}

/// One part of the engine as a worker owns it for a step: what has arrived for the actors seated in it, their lives,
/// their seats, and the actors themselves (ADR-0011).
///
/// A turn reads and changes only its own actor's part, so the parts a step
/// runs are taken out of the engine, each by one worker, and put back when it
/// is applied.
pub struct Parcel {
    /// Which part it is.
    part: usize,
    streams: stream::Shard,
    lives: lives::Shard,
    seating: Seating,
    actors: BySeat<Held>,
    instances: Instances,
    seats: Seats,
}

/// One part of the engine as its turns change it, where it lies: in a parcel a worker owns, or in the engine.
struct Room<'a> {
    streams: &'a mut stream::Shard,
    lives: &'a mut lives::Shard,
    seating: &'a mut Seating,
    actors: &'a mut BySeat<Held>,
    instances: &'a mut Instances,
    seats: &'a mut Seats,
}

/// What one worker's share of a step left: its turns and how long they took, and the parts it ran.
pub struct Done {
    lists: Lists,
    /// The arena the worker wrote its mail to, to keep for the step after next.
    arena: Arena,
    /// The blobs the worker's turns put, for the store to take in.
    puts: Puts,
    parcels: Vec<Parcel>,
}

/// What an actor runs in a step.
enum Work {
    /// One turn for each item its part of the streams handed out for this run, in order.
    Items(stream::Run),
    /// Its closing turn.
    Closing,
}

impl Engine {
    /// An engine with no actors, its views in `parts` parts [`rounded`] up to a power of two, whose turns read at
    /// most `read_limit` bytes into any one piece of mail, whose mail in flight is written to `mail_bytes` of
    /// arenas, shared equally among the writers, two arenas each, whose blobs hold at most `blob_bytes` (ADR-0014),
    /// and whose parts each run at most `hops` fused hops in a step (ADR-0013). With no hops, every piece of mail is
    /// handled in a later step. It is handed out as its [`Setup`], where its host makes the roots it starts with
    /// (ADR-0022).
    #[allow(clippy::new_ret_no_self, reason = "an engine is made as its setup, where its host makes its first roots")]
    pub fn new(parts: NonZeroUsize, read_limit: usize, mail_bytes: usize, blob_bytes: usize, hops: usize) -> Setup<()> {
        Setup::of(Self::empty(parts, read_limit, mail_bytes, blob_bytes, hops))
    }

    /// An engine with no actors, as [`new`](Self::new) makes it.
    fn empty(parts: NonZeroUsize, read_limit: usize, mail_bytes: usize, blob_bytes: usize, hops: usize) -> Self {
        let parts = rounded(parts);
        let number = Number::next();
        let bell = wake::Bell::new();

        Self {
            table: ActorTable::new(parts),
            streams: Folded::new(parts),
            watches: Folded::new(parts),
            stages: Folded::new(parts),
            heads: Folded::new(parts),
            publishing: Publishing::Unhanded,
            staging: Staging::new(),
            log: Folded::new(parts),
            stats: Stats::new(parts),
            flight: FlightRecorder::new(),
            lives: Folded::new(parts),
            seating: (0..parts.get()).map(|_| Seating { seated: BySeat::empty(parts) }).collect(),
            actors: (0..parts.get()).map(|_| BySeat::empty(parts)).collect(),
            waiting: Vec::new(),
            instances: (0..parts.get()).map(|_| Instances::default()).collect(),
            guests: Arc::new(NoGuests),
            links: Arc::default(),
            seats: (0..parts.get()).map(|part| Seats::of_part(new_seat(part), new_seat(parts.get()))).collect(),
            aside: vec![ASIDE; parts.get()],
            seated: vec![0; parts.get()],
            actors_seated: 0,
            expected: vec![0; parts.get()],
            packing: Packing::new(parts.get()),
            spare: Spare::default(),
            arenas: [Vec::new(), Vec::new()],
            lists: Vec::new(),
            writing: 0..0,
            costs: Costs::new(),
            recent: 0,
            step: 0,
            now: Time::ZERO,
            wall_time: WallTime::ZERO,
            #[cfg(any(test, feature = "harness"))]
            recording: false,
            #[cfg(any(test, feature = "harness"))]
            turned: Vec::new(),
            #[cfg(any(test, feature = "harness"))]
            asked_to_move: Vec::new(),
            #[cfg(any(test, feature = "harness"))]
            recording_jobs: false,
            #[cfg(any(test, feature = "harness"))]
            jobbed: Vec::new(),
            read_limit,
            hops,
            slice: u64::MAX,
            hopped: Hops::default(),
            mail_bytes,
            blobs: Blobs::new(number.0, blob_bytes),
            puts: Vec::new(),
            unbuffered: Vec::new(),
            most_kept_bytes: MOST_KEPT_BYTES,
            most_flush_steps: MOST_FLUSH_STEPS,
            handed: Vec::new(),
            sources: Vec::new(),
            runner: jobs::Runner::Unmade,
            guest_jobs: vec![JobType::of::<Sleep>()],
            finished: Arc::new(SegQueue::new()),
            in_flight: Arc::new(()),
            waiting_jobs: VecDeque::new(),
            job_pins: Arc::new(SegQueue::new()),
            blocking: blocking::Blocking::new(
                bell.clone(),
                blocking::Carried { guests: Arc::new(NoGuests), links: Arc::default(), read_limit },
            ),
            bell,
            terminations: Vec::new(),
            bindings: Vec::new(),
            deadlines: Deadlines::default(),
            alarm: Alarm::Unset,
            number,
        }
    }

    /// Minimum WebAssembly call stack limit (in bytes) requested by this engine's [`Guests`] runtime, or `0` when
    /// none is required (ADR-0015).
    #[must_use]
    pub fn guest_min_wasm_stack_bytes(&self) -> usize {
        self.guests.min_wasm_stack_bytes()
    }

    /// Shared [`Guests`] runtime backing this engine (ADR-0015, ADR-0077).
    #[must_use]
    pub fn guests(&self) -> Arc<dyn Guests> {
        Arc::clone(&self.guests)
    }

    /// The engine, running the guests' code `guests` holds (ADR-0015): set as the engine is made, before any actor.
    fn with_guests(mut self, guests: Arc<dyn Guests>) -> Self {
        self.guests = guests;
        self.carry();

        self
    }

    /// The engine, keeping the native types `links` by name, for a guest to spawn (ADR-0009): set as the engine is
    /// made, before any actor.
    fn with_links(mut self, links: Links) -> Self {
        self.links = Arc::new(links);
        self.carry();

        self
    }

    /// The engine, each of whose actors keeps at most `bytes` of buffers freed from the blobs it put (ADR-0042).
    const fn with_most_kept_bytes(mut self, bytes: usize) -> Self {
        self.most_kept_bytes = bytes;

        self
    }

    /// The engine, which parks a publish's group once it has waited `steps` steps on mail or an ask its guests sent
    /// one another that its new code would drop (ADR-0054).
    const fn with_most_flush_steps(mut self, steps: NonZeroU32) -> Self {
        self.most_flush_steps = steps;

        self
    }

    /// The engine, whose log keeps at most `most` entries for each actor (ADR-0044): set before any root is made.
    fn with_most_logged(mut self, most: usize) -> Self {
        self.log.shards_mut().for_each(|logs| logs.keep_at_most(most));

        self
    }

    /// The engine, whose log keeps at most `most` of every actor's most recent entries between its parts, each an
    /// equal share, and whose table remembers the names of as many ended actors in each part (ADR-0053): set before
    /// any root is made.
    fn with_most_recent(mut self, most: usize) -> Self {
        let parts = NonZeroUsize::new(self.log.shards().count()).unwrap_or(NonZeroUsize::MIN);
        let share = log::share(most, parts);
        self.log.shards_mut().for_each(|logs| logs.keep_recent_at_most(share));
        self.table.keep_ended_at_most(share);

        self
    }

    /// Gives each part instances that carry the engine's guests' code, the native types it keeps, and its read limit.
    fn carry(&mut self) {
        for instances in &mut self.instances {
            *instances = Instances::new(Arc::clone(&self.guests), Arc::clone(&self.links), self.read_limit);
        }
        let carried = blocking::Carried {
            guests: Arc::clone(&self.guests),
            links: Arc::clone(&self.links),
            read_limit: self.read_limit,
        };
        self.blocking.carry(carried);
    }

    /// The table of actors, as of the last step.
    #[must_use]
    pub const fn table(&self) -> &ActorTable {
        &self.table
    }

    /// What `actor` logged most recently, oldest first, as of the last step.
    ///
    /// It holds the fault of a turn that failed, and of a closing turn that did, so it is read after the actor has
    /// ended, by the seat it sat in: the table no longer holds it (ADR-0008). Nothing for an actor that has logged
    /// nothing, or whose seat another actor has taken and logged in since.
    pub fn log(&self, actor: Seated) -> impl Iterator<Item = &Entry> {
        self.log.shard(actor.seat.number()).get(actor).into_iter().flat_map(KeptLog::entries)
    }

    /// The number of the last step run, from one. Zero before the first.
    #[must_use]
    pub const fn step_number(&self) -> u64 {
        self.step
    }

    /// How the sends made while a part could still fuse have fared, over every step so far: how many were fused, and
    /// why each other went out as mail (ADR-0013).
    #[must_use]
    pub const fn hopped(&self) -> Hops {
        self.hopped
    }

    /// The most bytes a turn reads into any one piece of mail.
    #[must_use]
    pub const fn read_limit(&self) -> usize {
        self.read_limit
    }

    /// The most bytes the engine's blobs hold (ADR-0014).
    #[must_use]
    pub const fn blob_bytes(&self) -> usize {
        self.blobs.budget()
    }

    /// Whether a step would run no turn: no actor has anything to react to, and none has a closing turn to run.
    #[must_use]
    pub fn is_idle(&self) -> bool {
        !self.waiting.iter().any(|part| self.has_work(*part))
    }

    /// Whether the chain `root` begins has finished, between steps: no item of it waits in any actor's stream, carried
    /// over or not, and no actor it ended is still to run its closing turn (ADR-0012, ADR-0020). A request held, and
    /// the job an actor ran, keep it from finishing no more than they keep anything else: their answers come in
    /// chains of their own.
    ///
    /// It reads what the parts hold, not a count kept as turns run, so no item it misses can leave a chain open for
    /// good: what is held is all a step leaves of a chain. It is for the engine's own lifecycle alone, which no actor
    /// reads (ADR-0020).
    #[must_use]
    pub(crate) fn has_finished(&self, root: MailId) -> bool {
        let is_held = self.streams.shards().any(|part| part.holds_chain(root));
        let is_ending = self.lives.shards().any(|part| part.ends_in_chain(root));

        !is_held && !is_ending
    }

    /// Puts `bytes` as a blob, for the chassis, between steps, and answers with the first reference to it
    /// (ADR-0014): refused when they would take the blobs past the host's budget.
    pub fn put_blob(&mut self, bytes: Vec<u8>) -> Result<Bytes, Refused> {
        self.put_made(bytes, Maker::Chassis)
    }

    /// Puts `bytes` as a blob made by `maker`, between steps, and answers with the first reference to it: refused when
    /// they would take the blobs past the host's budget (ADR-0014, ADR-0042).
    fn put_made(&mut self, bytes: Vec<u8>, maker: Maker) -> Result<Bytes, Refused> {
        let room = self.blobs.room();
        let mut puts = self.puts(ROOTS, room);
        let put = puts.pinned(bytes, maker);
        self.blobs.take_in(&mut puts);
        self.puts[ROOTS] = puts;

        put
    }

    /// Puts `text` as a blob of text, for the chassis, between steps, and answers with the first reference to it, as
    /// [`Self::put_blob`] puts bytes: moved, and never checked again (ADR-0014, ADR-0062). Refused when it would take
    /// the blobs past the host's budget.
    pub fn put_text(&mut self, mut text: String) -> Result<Utf8, Refused> {
        let room = self.blobs.room();
        let mut puts = self.puts(ROOTS, room);
        let put = puts.pinned_utf8(&mut text, Maker::Chassis);
        self.blobs.take_in(&mut puts);
        self.puts[ROOTS] = puts;

        put
    }

    /// Puts `bytes` as a blob that is code, for the chassis, between steps, and answers with the first reference to it
    /// (ADR-0014, ADR-0015): refused when they would take the blobs past the host's budget, or are not code its guests
    /// can run, and then the blob goes at the next step's fold.
    ///
    /// # Errors
    ///
    /// Why the code was refused.
    pub fn put_code(&mut self, bytes: Vec<u8>) -> Result<Bytes, CodeRefused> {
        let unchecked = bytes.clone();
        let code = self.put_blob(bytes).map_err(|_| CodeRefused::NoRoom)?;
        self.guests.load(code.id(), &unchecked).map_err(CodeRefused::Unfit)?;

        Ok(code)
    }

    /// The bytes of the blob `blob` refers to, as the store holds them between steps.
    #[must_use]
    pub fn blob(&self, blob: &Bytes) -> Option<&[u8]> {
        self.blobs.read(blob.id())
    }

    /// The text of the blob `text` refers to, as the store holds it between steps, never checked again (ADR-0062).
    #[must_use]
    pub fn text(&self, text: &Utf8) -> Option<&str> {
        self.blobs.stored(text.id()).map(Stored::text)
    }

    /// The content hash of the blob `blob` refers to, as the store holds it between steps: the one kept, or one
    /// computed now and kept (ADR-0014). Nothing when this engine does not hold it.
    pub fn hash(&mut self, blob: &Bytes) -> Option<Digest> {
        self.blobs.hash_now(blob.id())
    }

    /// How many blobs the engine holds, and their bytes.
    #[must_use]
    pub fn blobs_held(&self) -> (usize, usize) {
        self.blobs.held()
    }

    /// Reads the program's memory with `read` from now on, for its figures: the chassis's own way of asking the
    /// operating system or the browser. Until it is set, the program's memory reads as unknown (ADR-0053).
    pub fn set_process(&mut self, read: fn() -> Process) {
        self.stats.set_process(read);
    }

    /// The engine's memory against its limits, as of the last step, read between steps as a turn reads it (ADR-0053).
    #[must_use]
    pub fn engine_stats(&self) -> Figures {
        let name = |id| self.table.name(id).map_or(ActorName::Unnamed(id), ActorName::Path);

        self.stats.figures(&self.blobs, name)
    }

    /// Sets the duration threshold in nanoseconds above which a turn or step freezes a causal stall snapshot.
    pub const fn set_stall_threshold_nanos(&mut self, threshold_nanos: u64) {
        self.flight.set_threshold_nanos(threshold_nanos);
    }

    /// Sets the freeze cooldown in nanoseconds between stall snapshots (within cooldown, only a strictly worse stall
    /// freezes a snapshot).
    pub const fn set_stall_cooldown_nanos(&mut self, cooldown_nanos: u64) {
        self.flight.set_cooldown_nanos(cooldown_nanos);
    }

    /// Recent slow turns and steps recorded by the causal flight recorder, as of the last step.
    #[must_use]
    pub fn recent_stalls(&self) -> StallReport {
        self.flight.report()
    }

    /// Log entries recorded for the actor at `path`, live or ended (ADR-0044).
    #[must_use]
    pub fn logged(&self, path: &ActorPath) -> aethereal_actor::Logged<'_> {
        let live = aethereal_actor::Table::resolve(&self.table, path);
        let kept = live.map_or_else(
            || crate::log::find(&self.log, crate::id::path_id(path)),
            |seated| self.log.shard(seated.seat.number()).get(seated),
        );

        kept.map_or(aethereal_actor::Logged::Nothing, aethereal_actor::Logged::Kept)
    }
}

/// The writer of the mail sent between steps, by the chassis: the first.
const ROOTS: usize = 0;

/// The most bytes of buffers each actor keeps unless the engine is set otherwise: 16 MiB (ADR-0042).
pub const MOST_KEPT_BYTES: usize = 16 << 20;

/// The most steps a publish's group waits on mail or an ask its guests sent one another that its new code would drop,
/// before it is parked, unless the engine is set otherwise: 64 (ADR-0054).
pub const MOST_FLUSH_STEPS: NonZeroU32 = NonZeroU32::MIN.saturating_add(63);

/// How many seats in other parts a part is given in each step it runs, for its children past its room.
const ASIDE: usize = 8;

/// The most seats in other parts one part keeps set aside after adapting to burst spawns.
const MOST_ASIDE: usize = 256;

/// How many requests' room an actor's table of the requests it holds, or waits on, keeps once it is emptied: as many
/// as a busy actor keeps out at once (each `savina` asker keeps 64), in a few kilobytes, so an actor that holds no
/// more never gives room back to take it again.
const REQUESTS_KEPT: usize = 64;

/// Which of the two arenas of each writer step `step` writes.
const fn parity(step: u64) -> usize {
    (step % 2) as usize
}

/// What a pending item is, as far as the cost of reacting to it goes.
const fn item_kind(handed: Handed<'_>) -> ItemKind {
    match handed {
        Handed::Mail { envelope, .. } => ItemKind::Mail(envelope.kind),
        Handed::Ended { .. } => ItemKind::Ended,
    }
}

/// Which of `parts` parts, a power of two, `seat` falls in.
const fn part(seat: SeatNumber, parts: usize) -> usize {
    seat.index() & parts.wrapping_sub(1)
}

/// The number of the seat at `index` in the list of seats.
const fn new_seat(index: usize) -> u64 {
    index as u64
}

/// How many turns an actor kept to a slice runs between looks at the clock: the most items a batch holds.
const SLICE_EVERY: u32 = 32;

/// How many slices of work a step takes to split an actor that ran over its time: sixteen.
const SLICE_SPLITS: u64 = 16;

/// How many carried items of one actor the plan walks to weigh them: a slice's worth for any but the cheapest items.
const CARRIED_WEIGHED: u64 = 4096;
