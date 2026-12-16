//! The build driver's root, [`BuildDriver`]: a blocking actor (ADR-0072) that follows the journal from its first
//! entry, keeping every step's answer in its memo, and builds each request recorded after it began, one at a time, in
//! the order requested, off the step barrier.

mod base;
mod follow;
mod gather;
mod record;
mod steps;
mod toolchain;
mod warm;

use crate::host::BuildDriverSettings;
use crate::{Artifact, BuildMemo, BuildProgress, BuildRequested, Plan, SabiBlob, Step};
use aethereal_actor::{Answered, Beginning, BlockingTurn, Bytes, Fault, Top, actor};
use aethereal_bloomery_journal::{Advanced, Appended, ArtifactsRead, EntriesRead, HeadIs, Journal, Lane, Seq};
use aethereal_data::{Bound, Digest, Plain};
use aethereal_substrate::Bootstrap;
use aethereal_wasi::{Wasi, WasiRan};
use base::BaseCache;
use record::Commit;
use std::boxed::Box;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::vec::Vec;
use toolchain::ToolchainCache;
use warm::WarmState;

/// Maximum number of artifact digests requested in one batched `Journal::ReadArtifacts` ask.
pub(super) const MOST_ARTIFACT_BATCH: usize = 64;

/// Maximum number of batched `Journal::ReadArtifacts` asks kept in flight at once, bounding both
/// the blocking inbox depth (ADR-0072) and concurrent blob memory in flight.
const MOST_CONCURRENT_BATCHES: u32 = 4;

/// What the driver keeps for its ask of the log's head as it begins: nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.build.booting")]
pub struct Booting;

/// What the driver keeps for a page of the log it asked for: nothing, as it asks one at a time.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.build.paging")]
pub struct Paging;

/// What the driver keeps for an append: nothing, as its lane has one out at a time.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.build.appending")]
pub struct Appending;

/// What the driver keeps for a batched read of artifacts: either for an active build or for background toolchain
/// pre-warming.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.build.fetching")]
pub enum Fetching {
    Build { build: Seq, digests: Vec<Digest> },
    Warm { toolchain: Digest, digests: Vec<Digest> },
}

/// What the driver keeps for a step's run: the build that asked, and the step.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.build.running")]
pub struct Running {
    build: Seq,
    step: u32,
}

/// How far the driver has followed the log.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
enum Following {
    /// It has asked the log's head, which every entry up to is history.
    Booting,
    /// It reads the history up to `startup`: a build requested there is not run, and is recorded failed once read
    /// if it never ended.
    CatchingUp { startup: Seq },
    /// Every build requested from here is run.
    Live,
}

/// Whether a page of the log is out.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
enum Page {
    Idle,
    Asked,
}

/// A request waiting for the build before it to end.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
struct Queued {
    build: Seq,
    request: BuildRequested,
}

/// Bounded-concurrency queue of artifact digests awaiting batched `Journal::ReadArtifacts` reads.
#[derive(Debug, Clone, Default, PartialEq, Eq, Bound)]
pub(super) struct FetchQueue {
    pending: VecDeque<Digest>,
    in_flight: u32,
}

impl FetchQueue {
    /// Enqueues `digest` for the next batched read.
    pub(super) fn push(&mut self, digest: Digest) {
        self.pending.push_back(digest);
    }

    /// Pops up to [`MOST_ARTIFACT_BATCH`] digests when fewer than [`MOST_CONCURRENT_BATCHES`] batches are in flight.
    pub(super) fn next_batch(&mut self) -> Option<Vec<Digest>> {
        let at_cap = self.in_flight >= MOST_CONCURRENT_BATCHES;
        let empty = self.pending.is_empty();
        if at_cap || empty {
            return None;
        }
        let count = self.pending.len().min(MOST_ARTIFACT_BATCH);
        let digests = self.pending.drain(..count).collect();
        self.in_flight = self.in_flight.saturating_add(1);

        Some(digests)
    }

    /// Records that one in-flight batch finished.
    pub(super) fn finished_batch(&mut self) {
        self.in_flight = self.in_flight.saturating_sub(1);
    }
}

/// The build the driver works on.
#[derive(Debug, Clone, PartialEq, Eq, Bound)]
enum Active {
    /// None.
    Idle,
    /// It reads what the request names.
    Gathering(Box<Gathering>),
    /// It runs the plan's steps.
    Building(Box<Building>),
}

/// A build whose inputs are read.
#[derive(Debug, Clone, PartialEq, Eq, Bound)]
struct Gathering {
    build: Seq,
    request: BuildRequested,
    /// Every artifact read, by its journal digest.
    read: BTreeMap<Digest, Artifact>,
    /// The artifacts queued or asked for and not yet answered.
    asked: BTreeSet<Digest>,
    /// Pending and in-flight batched reads.
    fetches: FetchQueue,
}

/// What an artifact read while building is for.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
enum Purpose {
    /// A framed Sabi artifact the plan needs, filled into its store under this digest.
    Fill { sabi_digest: Digest },
    /// The result the memo keeps for this step, which answers it with the artifacts it staged.
    Cached { step: u32, staged: Vec<SabiBlob> },
}

/// What a step's run left, held until the plan reads its result and takes it.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
struct Ran {
    result: Vec<u8>,
    staged: Vec<(Digest, Vec<u8>)>,
}

/// A build whose plan runs.
#[derive(Debug, Clone, PartialEq, Eq, Bound)]
struct Building {
    build: Seq,
    request: BuildRequested,
    plan: Plan,
    /// Every step the plan handed out, by its number.
    steps: BTreeMap<u32, Step>,
    /// The steps to run that have not started, in the order handed out: each waits for its input's closure to be read
    /// and for a free run.
    waiting: VecDeque<u32>,
    /// The steps whose runs are in flight.
    running: BTreeSet<u32>,
    /// What each step that ran left, until the plan takes it.
    ran: BTreeMap<u32, Ran>,
    /// The artifacts queued or asked for and not yet answered, by their journal digest, with every purpose waiting on
    /// each.
    asked: BTreeMap<Digest, Vec<Purpose>>,
    /// Pending and in-flight batched reads.
    fetches: FetchQueue,
    /// How many steps were answered from the memo.
    cached_steps: u32,
    /// How many steps were run through the WASI root.
    ran_steps: u32,
    /// The engine's blob of each artifact of the build itself a run has been laid out with, by its Sabi digest, put
    /// and hashed once (ADR-0018): a later step of the build refers to the same blob, and every handle is dropped when
    /// the build ends.
    handles: BTreeMap<Digest, Bytes>,
}

impl Building {
    /// The engine's blob of the build's own artifact `sabi_digest`, when a run was laid out with it.
    fn handle(&self, sabi_digest: Digest) -> Option<&Bytes> {
        self.handles.get(&sabi_digest)
    }

    /// Keeps `handle`, the engine's blob of the build's own artifact `sabi_digest`, put and hashed for a run, for every
    /// later run of the build.
    fn hold(&mut self, sabi_digest: Digest, handle: Bytes) {
        self.handles.entry(sabi_digest).or_insert(handle);
    }
}

/// The Bloomery build driver (ADR-0071, ADR-0072): a blocking root at `path::<BuildDriver>(())` that builds each
/// [`BuildRequested`] the journal records after it began, through the WASI root, off the step barrier.
///
/// It follows the journal from its first entry, folding every [`StepCompleted`](crate::StepCompleted) into its
/// [`BuildMemo`], so a restart forgets no step's answer, and every build's events into its [`BuildProgress`]. The
/// history up to the head it found as it began is only folded: a build requested there that never ended was stopped
/// with the engine, and is recorded failed once the history is read, rather than run again, so a build's end is decided
/// by the driver that began it, or by the restart that found it unfinished, once. A request recorded later is run once
/// the one before it ends: its toolchain, base layer, graph, and sources are read from the journal in bounded
/// `ReadArtifacts` batches, and its plan's steps handed out as they are ready, each taken from the memo when a run of
/// its module on its input is recorded there and otherwise run, up to `most_concurrent_steps` at once, laid out with
/// exactly its input's closure. What a build read of its toolchain and base layer is kept for the next build over the
/// same ones, which reads none of it from the journal again.
#[derive(Bound, Bootstrap)]
#[kind(name = "bloomery.build")]
pub struct BuildDriver {
    settings: BuildDriverSettings,
    following: Following,
    cursor: Seq,
    page: Page,
    memo: BuildMemo,
    progress: BuildProgress,
    lane: Lane<Commit>,
    queue: VecDeque<Queued>,
    active: Active,
    /// The latest build's toolchain, its programs put in the engine, handed to each later build over it, which reads
    /// none of it from the journal again.
    toolchain: ToolchainCache,
    /// The artifacts of the latest build's base layer read so far, handed to each later build over it.
    base: BaseCache,
    /// Latest `build/toolchain` head seen in the journal, pre-loaded and pre-warmed once the driver is live.
    latest_toolchain: Option<Digest>,
    /// Background reads currently pre-warming [`Self::latest_toolchain`].
    warming: WarmState,
}

#[actor(blocking, parent = Top, depends(Journal, Wasi))]
impl BuildDriver {
    fn begin(settings: BuildDriverSettings, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        Self::handle_begin(settings, turn)
    }

    /// The log's head as the driver began: every entry up to it is history.
    #[answer]
    fn head_is(&mut self, head: (Answered<HeadIs>, Booting), turn: &mut BlockingTurn<'_, Self>) -> Result<(), Fault> {
        self.handle_head_is(head, turn)
    }

    /// The log moved on.
    #[tell]
    fn advanced(&mut self, advanced: Advanced, turn: &mut BlockingTurn<'_, Self>) -> Result<(), Fault> {
        self.handle_advanced(advanced, turn)
    }

    /// A page of the log: each entry folded, and each build requested past the history queued.
    #[answer]
    fn paged(&mut self, page: (Answered<EntriesRead>, Paging), turn: &mut BlockingTurn<'_, Self>) -> Result<(), Fault> {
        self.handle_paged(page, turn)
    }

    /// A batch of artifacts a build or toolchain pre-warm asked for was read.
    #[answer]
    fn fetched(
        &mut self,
        (read, fetching): (Answered<ArtifactsRead>, Fetching),
        turn: &mut BlockingTurn<'_, Self>,
    ) -> Result<(), Fault> {
        match fetching {
            Fetching::Build { build, digests } => self.handle_fetched(read, build, digests, turn),
            Fetching::Warm { toolchain, digests } => self.handle_warmed(read, toolchain, digests, turn),
        }
    }

    /// A step's run ended.
    #[answer]
    fn ran(&mut self, ran: (Answered<WasiRan>, Running), turn: &mut BlockingTurn<'_, Self>) -> Result<(), Fault> {
        self.handle_ran(ran, turn)
    }

    /// An append of the driver's landed.
    #[answer]
    fn appended(
        &mut self,
        appended: (Answered<Appended>, Appending),
        turn: &mut BlockingTurn<'_, Self>,
    ) -> Result<(), Fault> {
        self.handle_appended(appended, turn)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use aethereal_actor::Declared;

    #[test]
    fn build_driver_is_declared_blocking_and_fetch_queue_bounds_batches() {
        // Catches `BuildDriver` slipping back to a sync actor on the step barrier or `FetchQueue` exceeding its
        // per-batch size or concurrent-batch cap (which would overflow `MOST_BLOCKING_INBOX` on large builds).
        assert!(Declared::of::<BuildDriver>().is_blocking());

        let total = MOST_ARTIFACT_BATCH * usize::try_from(MOST_CONCURRENT_BATCHES).unwrap_or(1) + 44;
        let expected: Vec<Digest> = (0..total).map(|index| Digest::of(&index.to_le_bytes())).collect();
        let mut queue = FetchQueue::default();
        for &digest in &expected {
            queue.push(digest);
        }

        let mut popped = Vec::with_capacity(total);
        for _ in 0..MOST_CONCURRENT_BATCHES {
            let batch = queue.next_batch().expect("queue yields a batch while below concurrency cap");
            assert!(batch.len() <= MOST_ARTIFACT_BATCH);
            popped.extend(batch);
        }
        assert!(queue.next_batch().is_none(), "queue stops once MOST_CONCURRENT_BATCHES are in flight");

        while popped.len() < total {
            queue.finished_batch();
            if let Some(batch) = queue.next_batch() {
                assert!(batch.len() <= MOST_ARTIFACT_BATCH);
                popped.extend(batch);
            }
        }
        assert_eq!(popped, expected);
    }
}
