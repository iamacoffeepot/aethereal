//! Jobs: work that takes time, run by the host outside the steps, bytes in and bytes out (ADR-0018).
//!
//! A turn runs a job with [`Turn::run`](crate::Turn::run), keeping a context,
//! and is answered in a later step, as it is for a request it asked
//! (ADR-0017): the answer comes from the actor to itself, tied to the job, and
//! is handed to its handler of [`Answer<J::Done, C>`](crate::Answer) with
//! the context.

#[cfg(feature = "std")]
use crate::blob::{handed_ticket, text_prefix};
#[cfg(feature = "std")]
use crate::decoded::Refs;
use crate::{
    Actors, ActorsReader, ActorsWriter, BlobId, Fault, Kept, MailId, Seated, Spares, Stored, Time, Timer, Until,
    Unwritable, Within,
};
#[cfg(feature = "std")]
use crate::{
    Buffer, Bytes, CompiledCode, Given, Guests, NotHeld, Pool, Resource, Services, Unfit, Utf8, Utf8Buffer, pins,
};
use aethereal_data::{
    ActorId, Boundary, Budget, Decode, DecodeError, Digest, Element, Encode, EncodeError, Field, Kind, KindId, Reader,
    Schema, Shape, Writer,
};
use alloc::boxed::Box;
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::fmt;
use core::future::{self, Future};
use core::mem;
#[cfg(feature = "std")]
use core::ops::{Deref, DerefMut};
use core::pin::Pin;
use core::task::{Context, Poll};

/// Work the host runs outside the steps: bytes in, bytes out (ADR-0018). It touches no engine state while it runs, so
/// it runs wherever its host can run it. It may be given a resource its actor gave up, which it takes with
/// [`Running::take`](Working::take), and it may answer with a resource it took or made, which it hands with [`Running::hand`](Working::hand).
#[allow(async_fn_in_trait, reason = "a job's future is made and driven where it runs, and never moves between threads")]
pub trait Job: Kind + Encode<Actors> + Decode<Actors> + 'static {
    /// What it answers with.
    type Done: Kind + Encode<Actors> + Decode<Actors> + 'static;

    /// Where it runs.
    const RUNNER: Runner;

    /// Whether it fills buffers, and so is lent its actor's largest kept buffer when it is run (ADR-0042): it fills
    /// nothing unless it says so.
    const FILLS: Fills = Fills::Nothing;

    /// Runs it, driven by its host, never by the engine: a computation's future is ready the first time it is
    /// polled.
    ///
    /// # Errors
    ///
    /// The fault its runner answers the actor with, as [`Unanswered::Faulted`](crate::Unanswered::Faulted).
    async fn run(self, job: &mut Running) -> Result<Self::Done, Fault>;
}

/// Where a job runs (ADR-0018).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Runner {
    /// On threads for computing.
    Compute,
    /// On a reactor for waiting, so a job that waits on a socket holds no thread a computation could use.
    Io,
}

/// Whether a job fills buffers, as its type states: what the engine lends it from its actor's kept buffers when a turn
/// runs it (ADR-0042).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fills {
    /// It fills none, or none worth a kept one: it is lent nothing.
    Nothing,
    /// It fills buffers, as a read fills one with what it reads: it is lent the largest buffer its actor keeps, if it
    /// keeps any, to take with [`Running::buffer`], and one it does not take goes back to its actor with its answer.
    Buffers,
}

/// What a running job reads and makes beside its own bytes: what it works with, a [`Working`], which it reads and is
/// called as, and the buffers it was lent to fill, which hand out buffers as a turn's pool does. The two are borrowed
/// apart with [`Self::split`], so the job puts while it holds a buffer (ADR-0018, ADR-0042).
pub struct Running {
    working: Working,
    /// The buffers it was lent to fill and has not taken: the largest its actor kept, for a job that fills buffers,
    /// and none for one that fills none, or whose actor kept none. What is left goes back to its actor with its answer.
    buffers: Spares,
    /// The most bytes of buffers its actor keeps, which a buffer it drops unput is kept under, to go back with what it
    /// was lent.
    most_kept_bytes: usize,
}

/// What a running job works with: a share of each blob it refers to, the resources it was given, the blobs it puts,
/// and the resources it hands (ADR-0018). A job is called as this, and split into it and its buffers with
/// [`Running::split`].
pub struct Working {
    /// Each blob it refers to, once, ordered by id, so a read finds one by a binary search.
    blobs: Vec<Copied>,
    /// The engine that ran it, which the blobs it puts are numbered for.
    engine: u32,
    /// The bytes of each blob it has put, in the order put.
    put: Vec<Vec<u8>>,
    /// Each resource it has handed, in the order handed, under the ticket the job gave it.
    handed: Vec<Kept>,
    /// Each resource it was given and has not taken, under the ticket the engine keeps it by: dropped with the job, as
    /// a resource given in mail and not taken is dropped with that mail.
    given: Vec<Kept>,
    /// Its host's timer.
    timer: Arc<dyn Timer>,
    /// The services its host serves its jobs (ADR-0034).
    #[cfg(feature = "std")]
    services: Arc<Services>,
    /// The engine's guests host, for jobs that compile guest modules off the step thread (ADR-0015, ADR-0018).
    #[cfg(feature = "std")]
    guests: Arc<dyn Guests>,
}

#[cfg(feature = "std")]
impl Running {
    /// What the job works with, and the buffers it was lent as a pool, borrowed apart: a buffer the pool hands out
    /// borrows the buffers alone, so the job puts while it holds one (ADR-0042).
    pub fn split(&mut self) -> (&mut Working, Pool<'_>) {
        (&mut self.working, Pool::kept(&mut self.buffers, self.most_kept_bytes))
    }

    /// A buffer with room for at least `room` bytes, to fill and put: the one this job was lent when it is big enough
    /// and at most twice `room`, by the rule `turn.buffer` keeps, else a new one; dropped unput, it goes back to what
    /// the job holds of its actor's buffers, to go back to its actor with its answer. A job lent nothing, as one whose
    /// type fills nothing is, is always handed a new one (ADR-0042). It borrows the whole job: to put while it is held,
    /// take it from the pool [`Self::split`] lends apart.
    #[must_use]
    pub fn buffer(&mut self, room: usize) -> Buffer<'_> {
        self.split().1.buffer_kept(room)
    }

    /// A buffer of text with room for at least `room` bytes, from the buffers this job was lent, as
    /// [`Self::buffer`] hands out one of bytes (ADR-0062). It borrows the whole job: to put while it is held, take it
    /// from the pool [`Self::split`] lends apart.
    #[must_use]
    pub fn utf8(&mut self, room: usize) -> Utf8Buffer<'_> {
        self.split().1.utf8_kept(room)
    }

    /// Takes out the buffers this job was lent and has not taken, for code that learns the room it needs only as it
    /// fills, such as a storage's read, to take one by the same rule with [`Spares::take`]. The job gives back what is
    /// left with [`Self::give_back`], to go back to its actor with its answer; until then it holds none (ADR-0042).
    #[must_use]
    pub fn lent(&mut self) -> Spares {
        mem::take(&mut self.buffers)
    }

    /// Holds `lent` again, the buffers taken out with [`Self::lent`] that were left, to hand out or to go back to the
    /// job's actor with its answer (ADR-0042).
    pub fn give_back(&mut self, lent: Spares) {
        self.buffers.keep_all(lent, usize::MAX);
    }
}

#[cfg(feature = "std")]
impl Deref for Running {
    type Target = Working;

    fn deref(&self) -> &Working {
        &self.working
    }
}

#[cfg(feature = "std")]
impl DerefMut for Running {
    fn deref_mut(&mut self) -> &mut Working {
        &mut self.working
    }
}

#[cfg(feature = "std")]
impl Working {
    /// The bytes of the blob `blob` refers to: the engine's own buffer, shared as the job was handed out, or one the
    /// job put. Every reference a job holds was read out of its bytes or made by its puts, so a reference to any
    /// other, which no job can come to hold, reads as no bytes.
    #[must_use]
    pub fn read(&self, blob: &Bytes) -> &[u8] {
        let id = blob.id();
        if let Some(index) = id.made_index() {
            let put = usize::try_from(index).ok().and_then(|index| self.put.get(index));
            return put.map_or(&[], |bytes| &bytes[..]);
        }

        self.referred(id).map_or(&[], |copied| copied.stored.bytes())
    }

    /// The text of the blob `text` refers to, as [`Doing::read_utf8`](crate::Doing::read_utf8) reads it: text shared
    /// as the job was handed out, never checked again (ADR-0062). A job puts only bytes, so a reference to text among
    /// its own puts, or to a blob of bytes, was forged, and reads as the longest prefix of them that is UTF-8, as a
    /// read of text is never refused; a reference to any other blob reads as no text, as [`Self::read`] reads it as
    /// no bytes.
    #[must_use]
    pub fn read_utf8(&self, text: &Utf8) -> &str {
        let id = text.id();
        if id.made_index().is_some() {
            return text_prefix(self.read(text.as_bytes()));
        }

        self.referred(id).map_or("", |copied| copied.stored.text())
    }

    /// The engine's own buffer of the blob `blob` refers to, shared rather than borrowed, for code that hands the
    /// bytes on past the job's borrow, such as a run on another thread the job awaits: none for a blob the job put,
    /// whose bytes it reads with [`Self::read`], or one it does not refer to.
    ///
    /// The buffer stays the engine's: a blob is freed, and its bytes taken off the budget for blobs, at the step its
    /// last pin goes, whoever still shares its buffer, which is only handed back to its maker to put in again when
    /// nobody does (ADR-0014, ADR-0042). So a caller keeps what this answers for as long as the job runs, and never in
    /// a cache of its host's that outlives the job, where it would hold bytes the budget no longer counts.
    #[must_use]
    pub fn read_shared(&self, blob: &Bytes) -> Option<Arc<Stored>> {
        self.referred(blob.id()).map(|copied| Arc::clone(&copied.stored))
    }

    /// The content hash of the blob `blob` refers to, when the engine had one as the job was handed out, computed by
    /// a turn's [`hash`](crate::Doing::hash) of it: so a job that checks a blob against its digest hashes it only when
    /// nothing has yet (ADR-0014). None for a blob the job put, one nothing hashed, and one it does not refer to.
    #[must_use]
    pub fn hash(&self, blob: &Bytes) -> Option<Digest> {
        self.referred(blob.id()).and_then(|copied| copied.hash)
    }

    /// The blob `id` names among those the job refers to.
    fn referred(&self, id: BlobId) -> Option<&Copied> {
        let at = self.blobs.binary_search_by_key(&id, |copied| copied.id).ok()?;

        self.blobs.get(at)
    }

    /// Waits until `at` on the host's timer, the clock its steps' times are read from: for a job that waits for time,
    /// as [`Sleep`](crate::Sleep) does, or backs off before it tries again.
    pub fn until(&self, at: Time) -> Until<'_> {
        Until::new(at, &*self.timer)
    }

    /// The host's service of type `S`, such as `dyn Storage`, when the host serves one (ADR-0034): defined by the
    /// capability whose jobs need it, and served by the host's bootstrap of that capability.
    #[must_use]
    pub fn service<S: ?Sized + 'static>(&self) -> Option<&S> {
        self.services.get::<S>()
    }

    /// Compiles the guest module in `code` on this job's thread without committing it under any blob id
    /// (ADR-0015, ADR-0018).
    ///
    /// # Errors
    ///
    /// Why the guests' host refused it.
    pub fn compile_code(&self, code: &Bytes) -> Result<CompiledCode, Unfit> {
        self.guests.compile(self.read(code))
    }

    /// Puts `bytes` as a blob, which nobody changes from then on, and answers with a reference to it, to hold in what
    /// the job answers with. The engine puts it in its store when the job is answered, out of its budget for blobs,
    /// and writes the blob's own reference over this one where it lies in the answer; a blob that does not fit
    /// answers the job [`Faulted`](crate::Unanswered::Faulted). So no reference a job made reaches an actor before its
    /// blob is in the store.
    pub fn put(&mut self, bytes: impl Into<Vec<u8>>) -> Bytes {
        let index = u64::try_from(self.put.len()).unwrap_or(u64::MAX);
        self.put.push(bytes.into());

        Bytes::pin(BlobId::made(self.engine, index))
    }

    /// Takes the resource `given` names, which the turn that ran the job gave it, as the job's own: the actor gave it
    /// up as it ran the job, so while the job runs the resource is the job's alone. The job may hand it, or one it
    /// makes from it, back with [`Self::hand`]; one it does not hand is dropped with it (ADR-0018).
    ///
    /// # Errors
    ///
    /// A fault of [`NotHeld`] when `given` names no resource of type `R` this job was given and has not taken: one
    /// given to another job, one it took already, or one it handed itself.
    pub fn take<R: Resource>(&mut self, given: Given<R>) -> Result<R, Fault> {
        let ticket = given.into_ticket();
        let at = self.given.iter().position(|kept| kept.ticket() == ticket && kept.is::<R>());
        let kept = at.map(|at| self.given.remove(at)).ok_or_else(Fault::bare::<NotHeld>)?;

        kept.into_value::<R>().map_err(|_| Fault::bare::<NotHeld>())
    }

    /// Hands `value`, a resource the job made or took, and answers with it given, to hold in what the job answers with. The
    /// engine keeps it when the job is answered, and writes its own ticket over this one where it lies in the answer,
    /// so the actor answered takes it in the handler of the answer, as it takes a resource in any mail (ADR-0010). One
    /// the answer does not hold is dropped with the job, as is every one when the job is cancelled or faults.
    pub fn hand<R: Resource>(&mut self, value: R) -> Given<R> {
        let index = u64::try_from(self.handed.len()).unwrap_or(u64::MAX);
        let ticket = handed_ticket(index);
        self.handed.push(Kept::new(ticket, value));

        Given::new(ticket)
    }
}

/// What a job a host ran made: its result's bytes, written at [`Actors`], a pin on each blob it refers to, at where
/// its reference begins in them, the bytes of each blob it put, which the references among them to those blobs name by
/// the order they were put in, each resource it handed that its result holds, at where its ticket lies, the name of
/// each resource it was given and did not take (ADR-0018), and the buffers it was lent and did not take (ADR-0042).
#[cfg(feature = "std")]
#[derive(Debug)]
pub struct Produced {
    /// Its result's bytes.
    pub bytes: Vec<u8>,
    /// A pin on each blob its result refers to, kept in the order of where they lie.
    pub held: Vec<crate::Pinning>,
    /// The bytes of each blob it put, in the order put.
    pub put: Vec<Vec<u8>>,
    /// Each resource it handed that its result holds, with where its ticket lies in the result's bytes, in the order
    /// handed.
    pub handed: Vec<(u32, Kept)>,
    /// What each resource it was given and did not take is called: each was dropped with the job, for its actor's log
    /// to record, as a resource not taken from mail is.
    pub untaken: Vec<&'static str>,
    /// The buffers it was lent and did not take, to go back to the actor that ran it (ADR-0042).
    pub unused: Spares,
}

#[cfg(feature = "std")]
impl Produced {
    /// `done`, a job's result, which put no blob: written at [`Actors`] with the pins on the blobs it refers to.
    ///
    /// # Errors
    ///
    /// Why it could not be written: it holds a resource.
    pub fn of<K: Encode<Actors>>(done: &K) -> Result<Self, EncodeError> {
        let mut held = Vec::new();
        let mut out = Writer::<Actors>::appending(Vec::new(), ActorsWriter::new(&mut held));
        done.encode(&mut out)?;

        let (put, handed, untaken, unused) = (Vec::new(), Vec::new(), Vec::new(), Spares::new());

        Ok(Self { bytes: out.into_bytes(), held, put, handed, untaken, unused })
    }

    /// `done`, a job's result, written at [`Actors`] with the pins on the blobs it refers to, and with each of
    /// `handed`, what the job handed, that it holds. A resource handed and not held is dropped.
    ///
    /// # Errors
    ///
    /// Why it could not be written: it holds a resource the job did not hand, or one twice.
    fn handing<K: Encode<Actors>>(done: &K, handed: Vec<Kept>) -> Result<Self, EncodeError> {
        let mut held = Vec::new();
        let mut tickets = Vec::new();
        let writer = ActorsWriter::handed(&mut held, handed.len(), &mut tickets);
        let mut out = Writer::<Actors>::appending(Vec::new(), writer);
        done.encode(&mut out)?;
        let bytes = out.into_bytes();
        let written_at = |kept: &Kept| tickets.iter().find(|&&(_, ticket)| ticket == kept.ticket()).map(|&(at, _)| at);
        let handed = handed.into_iter().filter_map(|kept| written_at(&kept).map(|at| (at, kept))).collect();

        Ok(Self { bytes, held, put: Vec::new(), handed, untaken: Vec::new(), unused: Spares::new() })
    }
}

/// What a job is lent beside its bytes: a share of each blob it refers to, the buffers it fills, the resources it is
/// given, and where the changes to their pins it makes as it runs go (ADR-0018, ADR-0042).
#[cfg(feature = "std")]
pub struct Lending {
    /// A share of each blob it refers to, once each, ordered by id.
    pub blobs: Vec<Copied>,
    /// The buffers it is lent to fill: the largest its actor kept, for a job that fills buffers, and none otherwise.
    buffers: Spares,
    /// The resources its actor gave it, under the tickets its bytes name them by.
    given: Vec<Kept>,
    /// The engine that ran it.
    engine: u32,
    /// Where the changes to that engine's pins go while it runs.
    queue: pins::Queue,
    /// The most bytes of buffers its actor keeps, which a buffer it drops unput is kept under (ADR-0042).
    most_kept_bytes: usize,
    /// The engine's guests host (ADR-0015, ADR-0018).
    guests: Arc<dyn Guests>,
}

#[cfg(feature = "std")]
impl Lending {
    /// The shared blobs `blobs`, the buffers `buffers`, and the resources `given`, lent by the engine numbered
    /// `engine`, the changes to whose pins go onto `queue`, by an actor that keeps at most `most_kept_bytes` of
    /// buffers, with the engine's `guests` host. The blobs are ordered by id, as a job finds each by a binary search,
    /// and once each: the engine hands them so already, which leaves the sort nothing to move.
    #[must_use]
    pub fn new(
        engine: u32,
        mut blobs: Vec<Copied>,
        buffers: Spares,
        given: Vec<Kept>,
        queue: pins::Queue,
        most_kept_bytes: usize,
        guests: Arc<dyn Guests>,
    ) -> Self {
        blobs.sort_unstable_by_key(|copied| copied.id);
        blobs.dedup_by_key(|copied| copied.id);

        Self { blobs, buffers, given, engine, queue, most_kept_bytes, guests }
    }
}

/// A blob a job refers to, as its host is handed it: which it is, what it holds, and its hash when the engine has one
/// (ADR-0018, ADR-0062).
///
/// What it holds is the engine's own buffer, shared, never copied, as nobody changes a blob: bytes, or text, which
/// stays text, so the job reads it as text with no check. A host that runs the job where the engine's memory is not
/// shared, as a browser's Web Worker is, copies it across as it hands the job over.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Copied {
    /// The blob.
    pub id: BlobId,
    /// What it holds, in the engine's buffer.
    pub stored: Arc<Stored>,
    /// Its content hash, when something had asked for it before the job was handed out (ADR-0014).
    pub hash: Option<Digest>,
}

/// A job a turn ran: its mail's id, the actor that ran it and the count it took among what it sends (ADR-0018).
///
/// It means something only to the actor that ran it, as a watch's id does. It crosses [`Within`] and no other boundary,
/// so it is kept in the actor's state and its contexts, and never in mail.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct JobId(MailId);

impl Submitted {
    /// The job's id.
    #[must_use]
    pub const fn id(&self) -> JobId {
        JobId(MailId { sender: self.by.id, count: self.count })
    }
}

impl JobId {
    /// The job of `id`.
    #[must_use]
    pub const fn new(id: MailId) -> Self {
        Self(id)
    }

    /// Its mail's id.
    #[must_use]
    pub const fn mail(self) -> MailId {
        self.0
    }
}

/// A job's id is its mail's id in bytes.
impl Schema for JobId {
    const SHAPE: Shape = Shape::Struct {
        name: "JobId",
        fields: &[Field { name: "sender", shape: u64::SHAPE }, Field { name: "count", shape: u64::SHAPE }],
    };
}

impl Encode<Within> for JobId {
    fn encode(&self, out: &mut Writer<'_, Within>) -> Result<(), EncodeError> {
        let MailId { sender, count } = self.0;
        sender.bits().encode(out)?;
        count.encode(out)
    }
}

impl Decode<Within> for JobId {
    fn decode(input: &mut Reader<'_, Within>) -> Result<Self, DecodeError> {
        let sender = ActorId::new(u64::decode(input)?);
        let count = u64::decode(input)?;

        Ok(Self(MailId { sender, count }))
    }
}

impl<B: Boundary> Element<B> for JobId {}

/// Why a turn ran no job (ADR-0018).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unrun {
    /// The job could not be written: it holds a resource this turn did not give, or one it gave that something else
    /// carries, or a collection too long to count.
    Unwritten(EncodeError),
}

impl From<Unrun> for Fault {
    fn from(unrun: Unrun) -> Self {
        match unrun {
            Unrun::Unwritten(_) => Self::bare::<Unwritable>(),
        }
    }
}

/// A job a turn ran, as the engine takes it out to its host once the turn has run (ADR-0018).
#[derive(Debug)]
pub struct Submitted {
    /// The actor that ran it.
    pub by: Seated,
    /// The count it took among what the actor sends.
    pub count: u64,
    /// The code that runs it.
    pub code: JobCode,
    /// The kind it is answered with.
    pub answer: KindId,
    /// Its bytes, written at [`Actors`].
    pub bytes: Vec<u8>,
    /// Each blob it refers to, as often as it refers to it: kept by the context the actor keeps until it is answered.
    pub refers: Vec<BlobId>,
    /// The buffers it is lent to fill, taken from its actor's in the turn that ran it: the largest the actor kept, for
    /// a job whose type fills buffers, and none otherwise (ADR-0042).
    pub buffers: Spares,
    /// Each resource the turn that ran it gave it, which goes with it as a gift goes with mail, in the order its bytes
    /// hold them: none for most jobs, and always none for a guest's (ADR-0018).
    pub given: Vec<Kept>,
}

/// The code that runs a job a turn ran (ADR-0018).
#[derive(Debug, Clone, Copy)]
pub enum JobCode {
    /// A native turn's: the code of the type it ran, which it names as it runs it, so its host runs it with no lookup
    /// and runs every job a native turn runs.
    Native(JobType),
    /// A guest's: the kind of the job alone, as a guest cannot hand its host code. The engine runs it with the code of
    /// the job type of that kind the program lists for its guests, and answers it that no runner runs it when the
    /// program lists none (ADR-0015).
    Guest(KindId),
}

impl JobCode {
    /// The kind of the job.
    #[must_use]
    pub const fn kind(&self) -> KindId {
        match self {
            Self::Native(of) => of.kind(),
            Self::Guest(kind) => *kind,
        }
    }
}

/// What a job a host runs comes to: what it made, or its fault.
#[cfg(feature = "std")]
pub type Outcome = Result<Produced, Fault>;

/// A job's future, as its host drives it.
pub type Driven = Pin<Box<dyn Future<Output = Outcome>>>;

/// How a host runs a job of one type: from its bytes, what it is lent, the most bytes it is read within, the host's
/// timer, and the services it serves its jobs, to the future its host drives.
#[cfg(feature = "std")]
type Drive = fn(Vec<u8>, Lending, usize, Arc<dyn Timer>, Arc<Services>) -> Driven;

/// A job type, as a host runs it, whatever the type: what a native turn hands its host with each job it runs, and what
/// a program lists of each job type its guests may run (ADR-0015, ADR-0018).
#[cfg(feature = "std")]
#[derive(Clone, Copy)]
pub struct JobType {
    kind: KindId,
    runner: Runner,
    drive: Drive,
}

/// A job type shows its kind and where it runs: its code is a function's address.
#[cfg(feature = "std")]
impl fmt::Debug for JobType {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("JobType")
            .field("kind", &self.kind)
            .field("runner", &self.runner)
            .finish_non_exhaustive()
    }
}

#[cfg(feature = "std")]
impl JobType {
    /// The job type `J`.
    #[must_use]
    pub fn of<J: Job>() -> Self {
        Self { kind: KindId::of::<J>(), runner: J::RUNNER, drive: drive::<J> }
    }

    /// The kind of its jobs.
    #[must_use]
    pub const fn kind(&self) -> KindId {
        self.kind
    }

    /// Where its jobs run.
    #[must_use]
    pub const fn runner(&self) -> Runner {
        self.runner
    }

    /// The future that runs the job of `bytes`, which is lent `lent`, read within `limit` bytes, waits on `timer`, and
    /// reaches the host's `services`, where it is driven: so the job's value is read on the thread or worker that runs
    /// it, and never moves (ADR-0018, ADR-0034).
    #[must_use]
    pub fn drive(
        &self,
        bytes: Vec<u8>,
        lent: Lending,
        limit: usize,
        timer: Arc<dyn Timer>,
        services: Arc<Services>,
    ) -> Driven {
        (self.drive)(bytes, lent, limit, timer, services)
    }
}

/// The job types a program's guests may run, listed as a tuple, `(Fetch, Decode)`: the code the engine runs a guest's
/// job with, as a guest cannot hand its host code (ADR-0015, ADR-0029).
#[cfg(feature = "std")]
pub trait JobList {
    /// Each type listed, in order.
    fn types() -> Vec<JobType>;
}

#[cfg(feature = "std")]
impl JobList for () {
    fn types() -> Vec<JobType> {
        Vec::new()
    }
}

#[cfg(feature = "std")]
macro_rules! job_lists {
    ($( [$($job:ident)*] )*) => {$(
        impl<$($job: Job),*> JobList for ($($job,)*) {
            fn types() -> Vec<JobType> {
                alloc::vec![$(JobType::of::<$job>()),*]
            }
        }
    )*};
}

#[cfg(feature = "std")]
job_lists! {
    [A]
    [A B]
    [A B C]
    [A B C D]
    [A B C D E]
    [A B C D E F]
    [A B C D E F G]
    [A B C D E F G H]
    [A B C D E F G H I]
    [A B C D E F G H I J]
    [A B C D E F G H I J K]
    [A B C D E F G H I J K L]
}

/// The future that reads the job `J` of `bytes`, which is lent `lent`, within `limit` bytes, runs it on `timer` and
/// `services`, and
/// writes what it answers with. Each reference read out of the job is a pin of its own, and each change to a pin made as it is polled
/// or dropped goes onto the queue it was lent.
#[cfg(feature = "std")]
fn drive<J: Job>(
    bytes: Vec<u8>,
    lent: Lending,
    limit: usize,
    timer: Arc<dyn Timer>,
    services: Arc<Services>,
) -> Driven {
    let Lending { blobs, buffers, given, engine, queue, most_kept_bytes, guests } = lent;
    let running = Box::pin(async move {
        let mut budget = Budget::new(limit);
        let pins = crate::PinSource::job(&blobs);
        // A job runs no turn of an actor, so it holds no proof, and a protocol reference in it is refused (ADR-0054).
        let offers = ActorsReader::of(&pins, Refs::Refused);
        let job = J::decode(&mut Reader::<Actors>::new(&bytes, &mut budget, offers))?;
        let (put, handed) = (Vec::new(), Vec::new());
        let working = Working { blobs, engine, put, handed, given, timer, services, guests };
        let mut running = Running { working, buffers, most_kept_bytes };
        let done = job.run(&mut running).await?;
        let Running { working: Working { put, handed, given, .. }, buffers, .. } = running;
        let produced = Produced::handing(&done, handed)?;
        let untaken = given.iter().map(Kept::name).collect();

        Ok(Produced { put, untaken, unused: buffers, ..produced })
    });

    Box::pin(Queued { running, engine, queue })
}

/// A job's future, each poll and its drop run with the changes to its engine's pins going onto that engine's queue, so
/// a host's thread that runs it takes no lock to change one (ADR-0018).
#[cfg(feature = "std")]
struct Queued {
    running: Driven,
    engine: u32,
    queue: pins::Queue,
}

#[cfg(feature = "std")]
impl Future for Queued {
    type Output = Outcome;

    fn poll(mut self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<Outcome> {
        let Self { running, engine, queue } = &mut *self;

        pins::queued(*engine, queue, || running.as_mut().poll(context))
    }
}

/// A job dropped before it finished, cancelled or lost, drops what it held as it would have as it ran.
#[cfg(feature = "std")]
impl Drop for Queued {
    fn drop(&mut self) {
        let running = mem::replace(&mut self.running, Box::pin(future::pending()));
        pins::queued(self.engine, &self.queue, || drop(running));
    }
}

/// `value`, written at [`Actors`] into bytes of its own, and a pin on each blob it refers to, as often as it refers to
/// it: refused when it holds a resource. A job a turn runs is written by `lending_given`, which carries them.
///
/// # Errors
///
/// Why it could not be written.
#[cfg(feature = "std")]
pub fn lending<K: Encode<Actors>>(value: &K) -> Result<(Vec<u8>, Vec<Bytes>), EncodeError> {
    let mut held = Vec::new();
    let mut out = Writer::<Actors>::appending(Vec::new(), ActorsWriter::new(&mut held));
    value.encode(&mut out)?;
    let bytes = out.into_bytes();

    Ok((bytes, held.into_iter().map(|(_, pin)| pin).collect()))
}

/// A job a turn runs, written at [`Actors`]: its bytes, a pin on each blob it refers to, as often as it refers to it,
/// and the ticket of each resource it holds, in the order written, for the turn to give it (ADR-0018).
#[cfg(feature = "std")]
pub struct WrittenJob {
    pub bytes: Vec<u8>,
    pub lent: Vec<Bytes>,
    pub carried: Vec<u64>,
}

/// `job`, written at [`Actors`] into bytes of its own, with the pins and the tickets it holds.
///
/// # Errors
///
/// Why it could not be written.
#[cfg(feature = "std")]
pub fn lending_given<K: Encode<Actors>>(job: &K) -> Result<WrittenJob, EncodeError> {
    let mut held = Vec::new();
    let mut carried = Vec::new();
    let mut out = Writer::<Actors>::appending(Vec::new(), ActorsWriter::carrying(&mut held, &mut carried));
    job.encode(&mut out)?;
    let bytes = out.into_bytes();
    let lent = held.into_iter().map(|(_, pin)| pin).collect();

    Ok(WrittenJob { bytes, lent, carried })
}
