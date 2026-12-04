//! The driver's root: it follows the journal, runs each request it finds there through the host's executor, and
//! commits what each run came to (ADR-0064, §6).

mod lane;
mod runs;

mod effects;

use super::SuspendedRun;
use super::jobs::{Stepped, Stepping};
use super::mail::{BundleDescribed, Call, Called, DescribeBundle, EffectHandled, EffectHandler, RegisterCapability};
use super::settings::DriverConfig;
use crate::{BundleManifest, FaultReason, Memo, Mode, Pending, Requested};
use aethereal_actor::{
    Answered, Beginning, Bytes, Ended, Fault, Handle, Held, JobId, Later, Level, ProtocolRef, Slept, Stop, Turn, Utf8,
    actor, path,
};
use aethereal_data::{Bound, Budget, DecodeError, Digest, KindId, KindKey, Plain, Str, from_bytes, to_bytes};
use aethereal_journal::framing::BYTES_PER_WRITTEN;
use aethereal_journal::{
    Advanced, Appended, ArtifactRead, Batch, EntriesRead, ErasedRef, GetHead, HeadIs, Journal, Listen, Seq,
};
use alloc::collections::{BTreeMap, VecDeque};
use alloc::vec::Vec;
use core::mem;

/// The driver: the singleton root that runs programs for the engine, at `path::<Driver>(())` (ADR-0064).
///
/// It follows the [`Journal`]: as it begins it listens for the log's advances, reads the log from its start, and folds
/// it into a [`Memo`] and a [`Pending`], failing every request a stop or a restart left open as
/// [`Interrupted`](crate::FaultReason::Interrupted). From then on each [`Requested`] entry it reads is run, at most
/// `most_concurrent_runs` at once and the rest in the order they were made: its bundle's manifest read and kept, a pure
/// program's earlier result reused, and otherwise its module run through the host's
/// [`Executor`](crate::Executor) on the compute runner, its reads fanned out to the journal, and its output checked
/// with [`verify_output`](crate::verify_output) before it commits, as a [`Transition`](crate::Transition), a
/// [`Memoized`](crate::Memoized), or a [`Fault`](crate::Fault) caused by the request.
///
/// A sampled run that asks for an effect is served by the driver's own clock, [`ClockNow`](crate::ClockNow) and
/// [`ClockUntil`](crate::ClockUntil), or relayed to the [`EffectHandler`] registered for its kind with
/// [`RegisterCapability`], and resumed with the reply; an effect nothing serves, or any a pure program asks for, fails
/// its run as a [`DisallowedEffect`](crate::FaultReason::DisallowedEffect). A run that waits on its clock or a handler
/// is held suspended, at most `most_suspended_runs` at once, and is not among the `most_concurrent_runs` in flight, so
/// runs that wait do not keep others from running.
///
/// An actor asks it to [`Call`] a program, which it appends as a request and answers once that request's terminal
/// entry commits, and to [`DescribeBundle`], answered from the bundle's section without running it.
#[derive(Bound)]
#[kind(name = "aether.program.driver")]
pub struct Driver {
    config: DriverConfig,
    phase: Phase,
    /// The log's head as the driver last heard it.
    head: Seq,
    /// The log's head as the driver began, once the journal has answered it: what it recovers up to.
    startup: Startup,
    /// Its read of the log.
    paging: Paging,
    memo: Memo,
    pending: Pending,
    /// The requests waiting for a run, by their position, in the order they were made.
    queue: VecDeque<Seq>,
    /// The runs begun and not yet committed, each by its number: in flight, suspended on an effect, or waiting.
    runs: BTreeMap<u64, Running>,
    /// The runs in flight that wait for a place among the suspended, in the order they asked.
    blocked: VecDeque<u64>,
    /// The suspended runs whose effect was answered, waiting for a place in flight, in the order answered.
    woken: VecDeque<u64>,
    /// The handler of each effect's request kind registered, by the kind's id.
    capabilities: BTreeMap<KindId, ProtocolRef<EffectHandler>>,
    /// What it knows of each bundle it has read, by its digest.
    bundles: BTreeMap<Digest, Bundle>,
    /// The appends waiting for the lane, in the order made, and the one in it.
    commits: VecDeque<Commit>,
    lane: Lane,
    /// The calls waiting for their requests' terminal entries, by the requests' positions.
    waiters: BTreeMap<Seq, Vec<Held<Called>>>,
    /// The number of the next run.
    next: u64,
}

/// Where the driver is in its life.
#[derive(Bound)]
enum Phase {
    /// It reads the log up to the head it began at: calls asked meanwhile wait, in the order asked.
    CatchingUp { calls: Vec<Asked> },
    /// It appends the faults of the requests a stop left open: calls asked meanwhile wait.
    Recovering { calls: Vec<Asked> },
    /// It runs what it reads.
    Ready,
    /// The program is stopping: it starts nothing more, and lets go of what it holds.
    Stopping,
}

/// A call held while the driver catches up.
#[derive(Bound)]
struct Asked {
    held: Held<Called>,
    call: Call,
}

/// The log's head as the driver began.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
enum Startup {
    /// The journal has yet to answer it.
    Asking,
    /// It is this.
    At(Seq),
}

/// The driver's read of the log.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
enum Paging {
    Idle,
    Asked,
}

/// A run in flight: the request it answers, and where it stands.
#[derive(Bound)]
struct Running {
    request: Seq,
    requested: Requested,
    stage: Stage,
}

/// What a program's manifest declares that its run is held to: the kind it makes, which its output is checked against,
/// and its mode, which says whether it may ask for effects.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
struct Declares {
    kind_key: KindKey,
    kind_id: KindId,
    mode: Mode,
}

/// Where a run stands.
#[derive(Bound)]
enum Stage {
    /// Its bundle's manifest is being read.
    Bundle,
    /// Its input is being read.
    Input { result: Declares },
    /// Its start is asked of the executor, `wasm` saying whether the bundle's bytes were handed.
    Starting { result: Declares, input: Bytes, wasm: Handed },
    /// The bundle's bytes are being read, for the executor that holds no compiled module of it.
    Wasm { result: Declares, input: Bytes },
    /// It waits for its reads of `targets`, each answered into its slot, holding the run the executor suspended.
    Reading { result: Declares, run: Handle<SuspendedRun>, targets: Vec<ErasedRef>, slots: Vec<Slot> },
    /// It is resumed with what it read, or its effect's reply.
    Resuming { result: Declares },
    /// It asked for an effect that holds it suspended, and waits for a place among the suspended, in flight still.
    Blocked { result: Declares, run: Handle<SuspendedRun>, parking: Parking },
    /// It sleeps until the wall time `deadline_millis`, on the job `sleep`.
    Sleep { result: Declares, run: Handle<SuspendedRun>, deadline_millis: u64, sleep: JobId },
    /// Its effect is relayed to the handler registered for its kind.
    Relay { result: Declares, run: Handle<SuspendedRun> },
    /// Its effect was answered with `reply`, the plain bytes of an [`EffectResult`](crate::EffectResult), and it waits
    /// for a place in flight.
    Woken { result: Declares, run: Handle<SuspendedRun>, reply: Bytes },
    /// What it came to is being committed.
    Committing,
}

/// What a run's place counts against.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Place {
    /// The runs in flight, `most_concurrent_runs`.
    Flight,
    /// The runs held suspended on an effect, `most_suspended_runs`.
    Suspended,
    /// Neither: it waits for a place in flight.
    Waiting,
}

impl Stage {
    /// What its run's place counts against.
    const fn place(&self) -> Place {
        match self {
            Self::Sleep { .. } | Self::Relay { .. } => Place::Suspended,
            Self::Woken { .. } => Place::Waiting,
            Self::Bundle
            | Self::Input { .. }
            | Self::Starting { .. }
            | Self::Wasm { .. }
            | Self::Reading { .. }
            | Self::Resuming { .. }
            | Self::Blocked { .. }
            | Self::Committing => Place::Flight,
        }
    }
}

/// An effect that holds its run suspended until it is answered.
#[derive(Bound)]
enum Parking {
    /// The clock's wake at the wall time `deadline_millis`.
    Sleep { deadline_millis: u64 },
    /// An effect of the request kind `kind_id`, its call's plain bytes `call`, for the handler registered for it.
    Relay { kind_id: KindId, call: Bytes },
}

/// Whether a start handed the executor the bundle's bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
enum Handed {
    No,
    Yes,
}

/// One read of a run's round.
#[derive(Bound)]
enum Slot {
    Waiting,
    Found(Bytes),
    Missing,
}

/// What the driver knows of a bundle.
#[derive(Bound)]
enum Bundle {
    /// Its blob is being read, for these.
    Loading { waiters: Vec<Waiter> },
    /// Its manifest, kept as long as the driver runs: a bundle is its bytes, so it never changes.
    Known { manifest: BundleManifest },
    /// It is not a program module, which it never will be.
    Invalid { detail: Str },
}

/// What waits for a bundle's manifest.
#[derive(Bound)]
enum Waiter {
    /// The run of this number.
    Run(u64),
    /// A description asked.
    Describe(Held<BundleDescribed>),
}

/// What a read of a bundle came to, for what waited on it.
enum Resolved {
    Manifest(BundleManifest),
    Invalid(Str),
    Missing,
    Failed,
}

/// An append the driver makes, its batch packed as plain data.
#[derive(Bound)]
enum Commit {
    /// A call's request.
    Request { held: Held<Called>, batch: Bytes },
    /// What the run of this number, of the request at `request`, came to.
    Terminal { number: u64, request: Seq, batch: Bytes, outcome: Outcome },
    /// The faults of the requests a stop left open.
    Recovery { batch: Bytes },
}

/// What a run came to, as its terminal entry says it: a fault's detail put as text, for the calls it answers.
#[derive(Bound)]
enum Outcome {
    Transition { result: ErasedRef },
    Memoized { result: ErasedRef, of: Seq },
    Fault { reason: FaultReason, detail: Utf8 },
}

impl Outcome {
    /// How the call of the request it ends ended, its entry at `seq`.
    fn called(self, seq: Seq) -> Called {
        match self {
            Self::Transition { result } => Called::Transition { seq, result },
            Self::Memoized { result, of } => Called::Memoized { seq, result, of },
            Self::Fault { reason, detail } => Called::Fault { seq, reason, detail },
        }
    }
}

/// The driver's append in flight.
#[derive(Bound)]
enum Lane {
    Idle,
    Appending { commit: Commit },
}

/// Why the driver stopped: the journal did not answer it the log's head.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.program.unheaded")]
pub struct Unheaded;

/// Why the driver stopped: the log after `seq` could not be read, or its next entry does not fold, which a driver that
/// carried on past it would leave out of what it knows of every run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.program.unfolded")]
pub struct Unfolded {
    /// The position of the last entry folded.
    pub seq: Seq,
}

/// Why the driver stopped: a batch it made to commit did not fit the engine's budget for blobs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.program.unput")]
pub struct Unput;

/// What the driver keeps for its ask of the log's head.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.program.heading")]
pub struct Heading;

/// What the driver keeps for its read of the log.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.program.paging")]
pub struct PagingLog;

/// What the driver keeps for its append.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.program.appending")]
pub struct Appending;

/// What the driver keeps for the sleep of the run `number` on its clock.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.program.sleeping")]
pub struct Sleeping {
    pub number: u64,
}

/// What the driver keeps for the effect of the run `number` it relayed to a handler.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.program.relaying")]
pub struct Relaying {
    pub number: u64,
}

/// What the driver keeps for a read of an artifact: what it read it for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.program.fetching")]
pub enum Fetching {
    /// The manifest of the bundle `digest` names.
    Bundle { digest: Digest },
    /// The input of the run `number`.
    Input { number: u64 },
    /// The bundle's bytes, for the run `number`.
    Wasm { number: u64 },
    /// The `index`th read of the run `number`'s round.
    Read { number: u64, index: u32 },
}

#[actor(depends(Journal))]
impl Driver {
    /// Listens for the log's advances, asks its head, and subscribes to `Stop`.
    fn begin(config: DriverConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        turn.to(path::<Journal>(())).send(&Listen)?;
        turn.to(path::<Journal>(())).ask(&GetHead, &Heading)?;
        turn.subscribe::<Stop>();

        Ok(Self {
            config,
            phase: Phase::CatchingUp { calls: Vec::new() },
            head: Seq::ZERO,
            startup: Startup::Asking,
            paging: Paging::Idle,
            memo: Memo::new(),
            pending: Pending::new(),
            queue: VecDeque::new(),
            runs: BTreeMap::new(),
            blocked: VecDeque::new(),
            woken: VecDeque::new(),
            capabilities: BTreeMap::new(),
            bundles: BTreeMap::new(),
            commits: VecDeque::new(),
            lane: Lane::Idle,
            waiters: BTreeMap::new(),
            next: 0,
        })
    }

    #[request]
    fn call(&mut self, call: Call, turn: &mut Turn<'_, Self>) -> Result<Later<Called>, Fault> {
        let (held, later) = turn.hold();
        match &mut self.phase {
            Phase::CatchingUp { calls } | Phase::Recovering { calls } => calls.push(Asked { held, call }),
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
        self.want_bundle(bundle.digest(), Waiter::Describe(held), turn)?;
        self.pump(turn)?;

        Ok(later)
    }

    /// The log moved on: it is read up to its new head.
    #[tell]
    fn advanced(&mut self, Advanced { head }: Advanced, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.head = self.head.max(head);

        self.follow(turn)
    }

    /// Serves the effects of a request kind with a handler, which the driver watches: one of its own clock's kinds is
    /// refused.
    #[tell]
    fn register_capability(
        &mut self,
        RegisterCapability { kind_id, handler }: RegisterCapability,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        if effects::is_clock(kind_id) {
            turn.log(Level::Warn, format_args!("the driver's clock is its own, and is not registered"));
            return Ok(());
        }
        turn.watch(handler);
        self.capabilities.insert(kind_id, handler);

        Ok(())
    }

    /// A handler ended: the kinds it served are served no more. A run whose effect it held is answered that its ask
    /// was not, and fails.
    #[ended]
    fn ended(&mut self, ended: Ended) -> Result<(), Fault> {
        self.capabilities.retain(|_, handler| handler.erase() != ended.actor());

        Ok(())
    }

    /// The program is stopping: every run the driver holds suspended is let go, its sleep cancelled, and every call
    /// waiting is answered unavailable.
    #[on]
    fn stop(&mut self, _: Stop, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let calls = match mem::replace(&mut self.phase, Phase::Stopping) {
            Phase::CatchingUp { calls } | Phase::Recovering { calls } => calls,
            Phase::Ready | Phase::Stopping => Vec::new(),
        };
        for Asked { held, .. } in calls {
            turn.answer(held, &Called::Unavailable)?;
        }
        for held in mem::take(&mut self.waiters).into_values().flatten() {
            turn.answer(held, &Called::Unavailable)?;
        }
        for running in mem::take(&mut self.runs).into_values() {
            release(running.stage, turn)?;
        }
        self.blocked.clear();
        self.woken.clear();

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
        self.head = self.head.max(head);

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
        self.head = self.head.max(head);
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
        (answered, fetching): (Answered<ArtifactRead>, Fetching),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let read = match answered {
            Answered::Yes(read) => read,
            Answered::No(_) => ArtifactRead::Failed,
        };
        match fetching {
            Fetching::Bundle { digest } => self.bundle_read(digest, read, turn)?,
            Fetching::Input { number } => self.input_read(number, read, turn)?,
            Fetching::Wasm { number } => self.wasm_read(number, read, turn)?,
            Fetching::Read { number, index } => self.artifact_read(number, index, read, turn)?,
        }

        self.pump(turn)
    }

    #[answer]
    fn slept(
        &mut self,
        (answered, Sleeping { number }): (Answered<Slept>, Sleeping),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        self.woke(number, &answered, turn)?;

        self.pump(turn)
    }

    #[answer]
    fn handled(
        &mut self,
        (answered, Relaying { number }): (Answered<EffectHandled>, Relaying),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        self.relayed(number, answered, turn)?;

        self.pump(turn)
    }

    #[answer]
    fn stepped(
        &mut self,
        (answered, Stepping { number }): (Answered<Stepped>, Stepping),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        self.step(number, answered, turn)?;

        self.pump(turn)
    }
}

/// Lets go of the run `stage` holds suspended, when it holds one, cancelling its sleep: given and carried by no mail, it
/// is dropped as the turn ends, and with it all the run holds, as the driver's log records (ADR-0010).
fn release(stage: Stage, turn: &mut Turn<'_, Driver>) -> Result<(), Fault> {
    let run = match stage {
        Stage::Sleep { run, sleep, .. } => {
            turn.cancel(sleep);
            run
        }
        Stage::Reading { run, .. }
        | Stage::Blocked { run, .. }
        | Stage::Relay { run, .. }
        | Stage::Woken { run, .. } => run,
        Stage::Bundle
        | Stage::Input { .. }
        | Stage::Starting { .. }
        | Stage::Wasm { .. }
        | Stage::Resuming { .. }
        | Stage::Committing => return Ok(()),
    };
    let _dropped = turn.give(run)?;

    Ok(())
}

/// `batch`'s plain bytes, put as a blob: the driver stops when one does not fit the engine's budget for blobs.
fn pack(batch: &Batch, turn: &mut Turn<'_, Driver>) -> Result<Bytes, Fault> {
    let Ok(bytes) = turn.put(to_bytes(batch)?) else {
        return Err(Fault::new(&Unput)?);
    };

    Ok(bytes)
}

/// The `T` that the plain bytes `bytes` hold, within the budget a value read back from its bytes is allowed.
pub fn unpack<T: Plain>(bytes: &[u8]) -> Result<T, DecodeError> {
    from_bytes::<T>(bytes, &mut Budget::new(bytes.len().saturating_mul(BYTES_PER_WRITTEN)))
}
