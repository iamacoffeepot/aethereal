//! The driver's root: a thin coordinator over the journal that caches compiled bundles, enforces admission limits,
//! spawns one [`ProgramRun`] child actor per invocation, and appends terminal batches in order (ADR-0064).

mod bundles;
mod journal;
mod run;

pub use run::{
    CancelRun, ProgramRun, RunConfig, RunFetching, RunFinished, RunLimits, RunRelaying, RunSleeping, SleepUntil,
    SleptAt,
};

use super::compiler::{Compiling, ProgramBundleCompiled, ProgramBundleCompiler};
use super::executor::{ProgramBundleCode, ProgramCompiler};
use super::mail::{BundleDescribed, Call, Called, DescribeBundle, EffectHandler, RegisterCapability};
use super::settings::{DriverBounds, DriverConfig};
use crate::{BundleManifest, ClockNow, ClockUntil, FaultReason, Memo, Mode, Pending, Requested};
use aethereal_actor::{
    ActorRef, Answered, Beginning, Bytes, Ended, Fault, Handle, Held, JobId, Later, Level, ProtocolRef, Sleep, Slept,
    Stop, Turn, Utf8, actor, path,
};
use aethereal_bloomery_journal::{
    Advanced, Appended, ArtifactRead, Batch, EntriesRead, ErasedRef, GetHead, HeadIs, Journal, Lane, Listen, Seq,
};
use aethereal_data::{Bound, Digest, KindId, KindKey, Plain, Str, text, to_bytes};
use alloc::collections::{BTreeMap, VecDeque};
use alloc::vec::Vec;
use core::mem;
use core::time::Duration;

/// Whether `kind_id` is one of the driver's clock's request kinds, which runs serve themselves.
pub(super) fn is_clock(kind_id: KindId) -> bool {
    kind_id == KindId::of::<ClockNow>() || kind_id == KindId::of::<ClockUntil>()
}

/// The driver: the singleton root that coordinates program invocations at `path::<Driver>(())` (ADR-0064).
#[derive(Bound)]
#[kind(name = "bloomery.program.driver")]
pub struct Driver {
    pub(super) config: DriverBounds,
    /// What compiles its bundles, a share of which each of its compilers keeps: none on a host that compiles none.
    pub(super) compiler: Option<Handle<ProgramCompiler>>,
    /// The key of the next compiler it stands up.
    pub(super) compilers: u64,
    pub(super) phase: Phase,
    pub(super) startup: Startup,
    pub(super) paging: Paging,
    pub(super) memo: Memo,
    pub(super) pending: Pending,
    /// Requests queued past the active-run bound, in request order.
    pub(super) queue: VecDeque<Seq>,
    /// Live [`ProgramRun`] children or runs waiting for their bundle to load/compile, keyed by request `Seq`.
    pub(super) active: BTreeMap<Seq, ActiveRun>,
    /// Registered effect handlers, snapshotted into each spawned [`ProgramRun`].
    pub(super) capabilities: BTreeMap<KindId, ProtocolRef<EffectHandler>>,
    /// Cached bundle manifests and compiled [`ProgramBundleCode`] handles by digest.
    pub(super) bundles: BTreeMap<Digest, Bundle>,
    /// Serialized journal appends, each for what it commits.
    pub(super) lane: Lane<Commit>,
    /// Callers awaiting terminal entries for a request `Seq`.
    pub(super) waiters: BTreeMap<Seq, Vec<Held<Called>>>,
    /// Pending `ClockUntil` sleep jobs delegated by blocking [`ProgramRun`] children.
    pub(super) sleeps: BTreeMap<u64, (JobId, Held<SleptAt>)>,
    /// Monotonic counter keying delegated sleep jobs.
    pub(super) next_sleep: u64,
}

/// State of an admitted invocation tracked by [`Driver`].
#[derive(Bound)]
pub(super) enum ActiveRun {
    /// Waiting for its bundle manifest and one-time compilation before spawning [`ProgramRun`].
    Preparing { requested: Requested },
    /// Spawned as a [`ProgramRun`] child actor on its own partition.
    Spawned { requested: Requested, child: ActorRef<ProgramRun> },
    /// Terminal batch handed to the journal append lane.
    Committing { requested: Requested },
}

impl ActiveRun {
    pub(super) const fn requested(&self) -> &Requested {
        match self {
            Self::Preparing { requested } | Self::Spawned { requested, .. } | Self::Committing { requested } => {
                requested
            }
        }
    }
}

/// One open [`Requested`] left unfinished before startup, queued for chunked recovery as `Interrupted`.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.program.recovering_request")]
pub(super) struct RecoveringRequest {
    pub(super) seq: Seq,
    pub(super) requested: Requested,
}

#[derive(Bound)]
pub(super) enum Phase {
    CatchingUp {
        calls: Vec<Asked>,
    },
    Recovering {
        calls: Vec<Asked>,
        /// Open requests from before startup not yet committed as `Interrupted`, in request order.
        remaining: VecDeque<RecoveringRequest>,
        /// Current batch size ceiling for recovery chunks; halved on `Appended::TooLarge`.
        chunk_size: u32,
    },
    Ready,
    Stopping,
}

#[derive(Bound)]
pub(super) struct Asked {
    pub(super) held: Held<Called>,
    pub(super) call: Call,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
pub(super) enum Startup {
    Asking,
    At(Seq),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
pub(super) enum Paging {
    Idle,
    Asked,
}

/// What a program's manifest declares for output verification and effect permissions.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.program.declares")]
pub struct Declares {
    pub kind_key: KindKey,
    pub kind_id: KindId,
    pub mode: Mode,
    pub effects: Vec<KindKey>,
}

impl Declares {
    /// Whether this program is allowed to invoke an effect whose request carries `kind_key`.
    pub(super) fn allows_effect(&self, kind_key: KindKey) -> bool {
        self.mode == Mode::Sampled && self.effects.contains(&kind_key)
    }
}

/// Cached state of one bundle digest.
#[derive(Bound)]
pub(super) enum Bundle {
    /// Reading the bundle blob from the journal to parse its manifest.
    Loading { describes: Vec<Held<BundleDescribed>>, runs: Vec<Seq> },
    /// Manifest parsed; compiling once on a blocking compiler.
    Compiling { manifest: BundleManifest, runs: Vec<Seq> },
    /// Manifest parsed, not yet compiled (only `DescribeBundle` was asked so far).
    Described { manifest: BundleManifest, wasm: Bytes },
    /// Compiled and ready to share into [`ProgramRun`] children.
    Ready { manifest: BundleManifest, code: Handle<ProgramBundleCode> },
    /// Bundle blob is not valid WebAssembly or its manifest does not read.
    Invalid { detail: Str },
    /// Manifest read, but compilation failed (or the host serves no executor).
    Uncompiled { manifest: BundleManifest, reason: FaultReason, detail: Str },
}

/// What an append on [`Driver`]'s journal lane commits, which it goes on with once the append lands.
#[derive(Bound)]
pub(super) enum Commit {
    Request { held: Held<Called> },
    Terminal { request: Seq, outcome: Outcome },
    Recovery { entries: Vec<RecoveringRequest> },
}

/// Terminal outcome of one invocation, carried from [`ProgramRun`] to [`Driver`].
#[derive(Bound)]
#[kind(name = "bloomery.program.outcome")]
pub enum Outcome {
    Transition { result: ErasedRef },
    Memoized { result: ErasedRef, of: Seq },
    Fault { reason: FaultReason, detail: Utf8 },
}

impl Outcome {
    pub(super) fn called(self, seq: Seq) -> Called {
        match self {
            Self::Transition { result } => Called::Transition { seq, result },
            Self::Memoized { result, of } => Called::Memoized { seq, result, of },
            Self::Fault { reason, detail } => Called::Fault { seq, reason, detail },
        }
    }
}

/// Why the driver stopped: the journal did not answer its head.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.program.unheaded")]
pub struct Unheaded;

/// Why the driver stopped: the log could not be read or folded.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.program.unfolded")]
pub struct Unfolded {
    pub seq: Seq,
}

/// Why the driver stopped: a batch did not fit the engine's blob budget.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.program.unput")]
pub struct Unput;

/// Context for the driver's initial `GetHead` ask.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.program.heading")]
pub struct Heading;

/// Context for the driver's `ReadEntries` paging ask.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.program.paging")]
pub struct PagingLog;

/// Context for the driver's `Append` ask.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.program.appending")]
pub struct Appending;

/// Context for the driver's bundle blob read ask.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.program.fetching")]
pub enum Fetching {
    Bundle { digest: Digest },
}

/// Context for a `ClockUntil` sleep job run on behalf of a blocking [`ProgramRun`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.program.driver_sleeping")]
pub struct DriverSleeping {
    pub number: u64,
}

#[actor(depends(Journal), spawns(ProgramRun, ProgramBundleCompiler))]
impl Driver {
    fn begin(DriverConfig { bounds, compiler }: DriverConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        let compiler = compiler.map(|compiler| turn.take(compiler)).transpose()?;
        turn.to(path::<Journal>(())).send(&Listen)?;
        turn.to(path::<Journal>(())).ask(&GetHead, &Heading)?;
        turn.subscribe::<Stop>();

        Ok(Self {
            config: bounds,
            compiler,
            compilers: 0,
            phase: Phase::CatchingUp { calls: Vec::new() },
            startup: Startup::Asking,
            paging: Paging::Idle,
            memo: Memo::new(),
            pending: Pending::new(),
            queue: VecDeque::new(),
            active: BTreeMap::new(),
            capabilities: BTreeMap::new(),
            bundles: BTreeMap::new(),
            lane: Lane::default(),
            waiters: BTreeMap::new(),
            sleeps: BTreeMap::new(),
            next_sleep: 0,
        })
    }

    #[request]
    fn call(&mut self, call: Call, turn: &mut Turn<'_, Self>) -> Result<Later<Called>, Fault> {
        let (held, later) = turn.hold();
        match &mut self.phase {
            Phase::CatchingUp { calls } | Phase::Recovering { calls, .. } => calls.push(Asked { held, call }),
            Phase::Ready => {
                self.request(held, &call, turn)?;
                self.pump(turn)?;
            }
            Phase::Stopping => turn.answer(held, &Called::Unavailable)?,
        }

        Ok(later)
    }

    #[request]
    fn describe_bundle(
        &mut self,
        DescribeBundle { bundle }: DescribeBundle,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Later<BundleDescribed>, Fault> {
        let (held, later) = turn.hold();
        self.describe(bundle.digest(), held, turn)?;
        self.pump(turn)?;

        Ok(later)
    }

    #[tell]
    fn advanced(&mut self, Advanced { head }: Advanced, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.lane.advanced(head);

        self.follow(turn)
    }

    #[tell]
    fn register_capability(
        &mut self,
        RegisterCapability { kind_id, handler }: RegisterCapability,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        if is_clock(kind_id) {
            turn.log(Level::Warn, format_args!("the driver's clock is its own, and is not registered"));
            return Ok(());
        }
        turn.watch(handler);
        self.capabilities.insert(kind_id, handler);

        Ok(())
    }

    #[request]
    fn sleep_until(
        &mut self,
        SleepUntil { deadline_millis }: SleepUntil,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Later<SleptAt>, Fault> {
        let (held, later) = turn.hold();
        if matches!(self.phase, Phase::Stopping) {
            return Ok(later);
        }
        let wall_millis = turn.wall_time().millis();
        if wall_millis >= deadline_millis {
            turn.answer(held, &SleptAt { wall_millis })?;
            return Ok(later);
        }
        let left_millis = deadline_millis.saturating_sub(wall_millis);
        let until = turn.now() + Duration::from_millis(left_millis);
        let number = self.next_sleep;
        self.next_sleep = self.next_sleep.wrapping_add(1);
        let job = turn.run(&Sleep { until }, &DriverSleeping { number })?;
        self.sleeps.insert(number, (job, held));

        Ok(later)
    }

    #[answer]
    fn driver_slept(
        &mut self,
        (answered, DriverSleeping { number }): (Answered<Slept>, DriverSleeping),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some((_, held)) = self.sleeps.remove(&number) else {
            return Ok(());
        };
        if matches!(answered, Answered::Yes(_)) {
            turn.answer(held, &SleptAt { wall_millis: turn.wall_time().millis() })?;
        }

        Ok(())
    }

    #[tell]
    fn finished(&mut self, finished: RunFinished, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if matches!(self.phase, Phase::Stopping) {
            return Ok(());
        }
        let Some(entry) = self.active.get_mut(&finished.request) else {
            return Ok(());
        };
        let requested = entry.requested().clone();
        *entry = ActiveRun::Committing { requested };
        let commit = Commit::Terminal { request: finished.request, outcome: finished.outcome };
        self.lane.push(finished.batch, commit);

        self.pump(turn)
    }

    #[ended]
    fn ended(&mut self, ended: Ended, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.capabilities.retain(|_, handler| handler.erase() != ended.actor());

        let crashed = self.active.iter().find_map(|(&seq, run)| match run {
            ActiveRun::Spawned { child, .. } if child.erase() == ended.actor() => Some(seq),
            ActiveRun::Preparing { .. } | ActiveRun::Spawned { .. } | ActiveRun::Committing { .. } => None,
        });
        if let Some(request) = crashed {
            let detail = text!("the program run actor ended unexpectedly: {:?}", ended.how());
            self.fault_active(request, FaultReason::Failed, detail, turn)?;
            self.pump(turn)?;
        }

        Ok(())
    }

    #[on]
    fn stop(&mut self, _: Stop, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let calls = match mem::replace(&mut self.phase, Phase::Stopping) {
            Phase::CatchingUp { calls } | Phase::Recovering { calls, .. } => calls,
            Phase::Ready | Phase::Stopping => Vec::new(),
        };
        for Asked { held, .. } in calls {
            turn.answer(held, &Called::Unavailable)?;
        }
        for held in mem::take(&mut self.waiters).into_values().flatten() {
            turn.answer(held, &Called::Unavailable)?;
        }
        for (job, _held) in mem::take(&mut self.sleeps).into_values() {
            turn.cancel(job);
        }
        for run in mem::take(&mut self.active).into_values() {
            if let ActiveRun::Spawned { child, .. } = run {
                turn.interrupt(child)?;
                turn.to(child).send(&CancelRun)?;
            }
        }
        self.queue.clear();

        Ok(())
    }

    #[answer]
    fn headed(
        &mut self,
        (answered, Heading): (Answered<HeadIs>, Heading),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Answered::Yes(HeadIs { head }) = answered else {
            turn.log(Level::Error, format_args!("the journal did not answer the driver its head"));
            return Err(Fault::new(&Unheaded)?);
        };
        self.startup = Startup::At(head);
        self.lane.advanced(head);

        self.follow(turn)
    }

    #[answer]
    fn paged(
        &mut self,
        (answered, PagingLog): (Answered<EntriesRead>, PagingLog),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        self.paging = Paging::Idle;
        let Answered::Yes(EntriesRead::Read { entries, head }) = answered else {
            turn.log(Level::Error, format_args!("the driver's read of the log failed"));
            return Err(Fault::new(&Unfolded { seq: self.memo.cursor() })?);
        };
        self.lane.advanced(head);
        self.fold(&entries, turn)?;

        self.follow(turn)
    }

    #[answer]
    fn appended(
        &mut self,
        (answered, Appending): (Answered<Appended>, Appending),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let appended = match answered {
            Answered::Yes(appended) => appended,
            Answered::No(_) => Appended::Failed,
        };

        self.landed(appended, turn)
    }

    #[answer]
    fn fetched(
        &mut self,
        (answered, Fetching::Bundle { digest }): (Answered<ArtifactRead>, Fetching),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let read = match answered {
            Answered::Yes(read) => read,
            Answered::No(_) => ArtifactRead::Failed,
        };
        self.bundle_read(digest, read, turn)?;

        self.pump(turn)
    }

    #[answer]
    fn compiled(
        &mut self,
        (answered, Compiling { digest }): (Answered<ProgramBundleCompiled>, Compiling),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        self.bundle_compiled(digest, answered, turn)?;

        self.pump(turn)
    }
}

/// `detail` cut to `most_bytes` on a character's boundary: a slice of the same text, so nothing is copied.
pub(super) fn cut(detail: Str, most_bytes: u32) -> Str {
    let limit = usize::try_from(most_bytes).unwrap_or(usize::MAX);
    if detail.len() <= limit {
        return detail;
    }

    detail.slice(0..detail.floor_char_boundary(limit))
}

/// `detail` put as a `Utf8` blob, written once into a buffer of the actor's pool.
pub(super) fn put_detail<A: aethereal_actor::Actor, M>(
    detail: &str,
    turn: &mut Turn<'_, A, aethereal_actor::Anyone, M>,
) -> Result<Utf8, Fault> {
    let (doing, pool) = turn.split();
    let mut buffer = pool.utf8(detail.len());
    buffer.push_str(detail);
    let Ok(utf8) = doing.put_utf8(buffer) else {
        return Err(Fault::new(&Unput)?);
    };

    Ok(utf8)
}

/// Packs `batch` as plain bytes in a blob.
pub(super) fn pack<A: aethereal_actor::Actor, M>(
    batch: &Batch,
    turn: &mut Turn<'_, A, aethereal_actor::Anyone, M>,
) -> Result<Bytes, Fault> {
    let Ok(bytes) = turn.put(to_bytes(batch)?) else {
        return Err(Fault::new(&Unput)?);
    };

    Ok(bytes)
}
