//! The build driver's root, [`BuildDriver`]: it follows the journal from its first entry, keeping every step's answer
//! in its memo, and builds each request recorded after it began, one at a time, in the order requested.

mod base;
mod follow;
mod gather;
mod record;
mod steps;
mod toolchain;
mod warm;

use crate::host::BuildDriverSettings;
use crate::{Artifact, BuildMemo, BuildProgress, BuildRequested, Plan, SabiBlob, Step};
use aethereal_actor::{Answered, Beginning, Bytes, Fault, Top, Turn, actor};
use aethereal_bloomery_journal::{Advanced, Appended, ArtifactRead, EntriesRead, HeadIs, Journal, Lane, Seq};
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

/// What the driver keeps for a read of an artifact: either for an active build or for background toolchain pre-warming.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.build.fetching")]
pub enum Fetching {
    Build { build: Seq, digest: Digest },
    Warm { toolchain: Digest, digest: Digest },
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
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
struct Gathering {
    build: Seq,
    request: BuildRequested,
    /// Every artifact read, by its journal digest.
    read: BTreeMap<Digest, Artifact>,
    /// The artifacts asked for and not yet answered.
    asked: BTreeSet<Digest>,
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
    /// The artifacts asked for and not yet answered, each with what it is for.
    asked: BTreeMap<Digest, Vec<Purpose>>,
    /// How many steps it took from the memo.
    cached_steps: u32,
    /// How many steps it ran.
    ran_steps: u32,
    /// The engine's blob of each artifact of its own a run was laid out with, by its Sabi digest: put and hashed once,
    /// as a run first needs it, and laid out as it is for every later run of the build, then let go of with the build.
    /// The base layer's are the driver's, kept across builds ([`BaseCache`]).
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

/// The Bloomery build driver (ADR-0071): it builds each [`BuildRequested`] the journal records after it began, through
/// the WASI root, at `path::<BuildDriver>(())`.
///
/// It follows the journal from its first entry, folding every [`StepCompleted`](crate::StepCompleted) into its
/// [`BuildMemo`], so a restart forgets no step's answer, and every build's events into its [`BuildProgress`]. The
/// history up to the head it found as it began is only folded: a build requested there that never ended was stopped
/// with the engine, and is recorded failed once the history is read, rather than run again, so a build's end is decided
/// by the driver that began it, or by the restart that found it unfinished, once. A request recorded later is run once
/// the one before it ends: its toolchain, base layer, graph, and sources are read from the journal, and its plan's steps
/// handed out as they are ready, each taken from the memo when a run of its module on its input is recorded there and
/// otherwise run, up to `most_concurrent_steps` at once, laid out with exactly its input's closure. What a build read of
/// its toolchain and base layer is kept for the next build over the same ones, which reads none of it from the journal
/// again.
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

#[actor(parent = Top, depends(Journal, Wasi))]
impl BuildDriver {
    fn begin(settings: BuildDriverSettings, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        Self::handle_begin(settings, turn)
    }

    /// The log's head as the driver began: every entry up to it is history.
    #[answer]
    fn head_is(&mut self, head: (Answered<HeadIs>, Booting), turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.handle_head_is(head, turn)
    }

    /// The log moved on.
    #[tell]
    fn advanced(&mut self, advanced: Advanced, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.handle_advanced(advanced, turn)
    }

    /// A page of the log: each entry folded, and each build requested past the history queued.
    #[answer]
    fn paged(&mut self, page: (Answered<EntriesRead>, Paging), turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.handle_paged(page, turn)
    }

    /// An artifact a build or toolchain pre-warm asked for was read.
    #[answer]
    fn fetched(
        &mut self,
        (read, fetching): (Answered<ArtifactRead>, Fetching),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        match fetching {
            Fetching::Build { build, digest } => self.handle_fetched(read, build, digest, turn),
            Fetching::Warm { toolchain, digest } => self.handle_warmed(read, toolchain, digest, turn),
        }
    }

    /// A step's run ended.
    #[answer]
    fn ran(&mut self, ran: (Answered<WasiRan>, Running), turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.handle_ran(ran, turn)
    }

    /// The driver's append was answered.
    #[answer]
    fn appended(&mut self, append: (Answered<Appended>, Appending), turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.handle_appended(append, turn)
    }
}
