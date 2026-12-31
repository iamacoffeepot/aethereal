//! The driver, on a desk whose jobs run inline over the journal's in-memory vault, but those the test holds back to let
//! go in its own time, and whose compilers' blocking turns the test pumps, over an executor that replays each run
//! through [`Run`] (ADR-0036, ADR-0064, ADR-0072).

mod effects;
mod lifecycle;
mod runs;

use super::*;
use crate::samples::{Clocked, Double, Doubled, Number, Numbers, Sum, SumAll, custom, module, staged};
use crate::section::{self, Declared};
use crate::{
    ClockNow, Effect as EffectOf, EffectCall, Env, FaultError, FaultReason, Memoized, Program, ProgramName, ProgramRef,
    Pure, Requested, ResumeInput, Run, SECTION_NAME, Sampled, StartRequest, Step, Transition,
};
use aethereal_actor::{Answered, Cancels, JobId, JobType, Service, Services, Time, Timer, WallTime};
use aethereal_bloomery_journal::memory::Memory;
use aethereal_bloomery_journal::{
    Append, Appended, Batch, Blob, Cause, EntriesRead, Entry, ErasedRef, Found, Journal, JournalSettings, KindSchema,
    ReadEntries, Ref, Seq, StagedArtifact, StagedEvent, Vault, VaultAppending, VaultDescribing, VaultFetching,
    VaultFuture, VaultKeeping, VaultOpening, VaultPaging, VaultStating, VaultStatingMany, VaultTracing,
};
use aethereal_data::{Budget, Digest, Kind, KindId, Plain, Str, from_bytes, text, to_bytes};
use aethereal_substrate::harness::Jobbed;
use aethereal_substrate::harness::{Harness, Steps, Unheard, desk};
use aethereal_substrate::{Bootstrap, Bootstrapping, EngineSettings, Host, Inline, Jobs, Taken, Unbuilt};
use alloc::boxed::Box;
use alloc::collections::VecDeque;
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;
use core::mem;
use core::task::{Context, Poll, Waker};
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

/// The driver begun as a host begins it, handed a compiler over the [`Replaying`] executor.
impl Bootstrap<Desk> for Driver {
    const SECTION: &'static str = "driver";
    type Settings = DriverSettings;
    type Needs = ();
    type Provides = ();

    async fn bootstrap(
        settings: DriverSettings,
        (): (),
        cx: &mut Bootstrapping<'_, Desk, Self>,
    ) -> Result<(), Unbuilt> {
        let config = settings.config().map_err(|unfit| Unbuilt::Failed(Box::new(unfit)))?;
        let compiler = cx.hand(ProgramCompiler::new(Arc::new(Replaying)));
        cx.begin(&(), config.with_compiler(compiler))?;

        Ok(())
    }
}

/// The wall time every step of a test carries.
const NOW: WallTime = WallTime::from_millis(1_700_000_000_000);

/// Stages a copy of the number it is handed that its result does not cite.
#[derive(Default)]
struct Orphan;

impl Program for Orphan {
    const NAME: ProgramName = ProgramName::new("orphan");

    type Mode = Sampled;
    type Input = Number;
    type Result = Doubled;

    async fn run(&self, input: &Number, env: &mut Env<Sampled>) -> Result<Doubled, FaultError> {
        env.stage(&Number { value: input.value + 1 })?;
        Ok(Doubled { value: input.value })
    }
}

/// The detail every run of [`Failing`] fails with: two-byte characters, so a cut at an odd byte falls inside one.
const FAILING_DETAIL: &str = "ééééé";

/// Fails, saying why in two-byte characters.
#[derive(Default)]
struct Failing;

impl Program for Failing {
    const NAME: ProgramName = ProgramName::new("failing");

    type Mode = Pure;
    type Input = Number;
    type Result = Doubled;

    async fn run(&self, _: &Number, _: &mut Env) -> Result<Doubled, FaultError> {
        Err(FaultError::new(Str::from_static(FAILING_DETAIL)))
    }
}

/// The bytes of the detail every run of [`Verbose`] fails with: more than a turn reads into one piece of mail, and
/// fewer than a fault's detail keeps by default.
const VERBOSE_BYTES: usize = 2500;

/// The detail every run of [`Verbose`] fails with: two-byte characters, `VERBOSE_BYTES` of them.
fn verbose_detail() -> Str {
    Str::from_owned("é".repeat(VERBOSE_BYTES / "é".len()))
}

/// Fails, saying why at length.
#[derive(Default)]
struct Verbose;

impl Program for Verbose {
    const NAME: ProgramName = ProgramName::new("verbose");

    type Mode = Pure;
    type Input = Number;
    type Result = Doubled;

    async fn run(&self, _: &Number, _: &mut Env) -> Result<Doubled, FaultError> {
        Err(FaultError::new(verbose_detail()))
    }
}

/// Declared to the driver as any program is: its run is the executor's [`Act::Forge`].
#[derive(Default)]
struct Forge;

impl Program for Forge {
    const NAME: ProgramName = ProgramName::new("forge");

    type Mode = Sampled;
    type Input = Number;
    type Result = Doubled;

    async fn run(&self, input: &Number, _: &mut Env<Sampled>) -> Result<Doubled, FaultError> {
        Ok(Doubled { value: input.value })
    }
}

/// Declared to the driver as any program is: its run is the executor's [`Act::Effect`].
#[derive(Default)]
struct Effect;

impl Program for Effect {
    const NAME: ProgramName = ProgramName::new("effect");

    type Mode = Sampled;
    type Input = Number;
    type Result = Doubled;

    async fn run(&self, input: &Number, _: &mut Env<Sampled>) -> Result<Doubled, FaultError> {
        Ok(Doubled { value: input.value })
    }
}

/// Declared pure to the driver: its run is the executor's [`Act::Smuggle`].
#[derive(Default)]
struct Smuggle;

impl Program for Smuggle {
    const NAME: ProgramName = ProgramName::new("smuggle");

    type Mode = Pure;
    type Input = Number;
    type Result = Doubled;

    async fn run(&self, input: &Number, _: &mut Env) -> Result<Doubled, FaultError> {
        Ok(Doubled { value: input.value })
    }
}

/// A capability's request: a number to answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "test.program.ping")]
struct Ping {
    value: u32,
}

/// A capability's reply: the number it answered.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "test.program.pong")]
struct Pong {
    value: u32,
}

impl EffectOf for Ping {
    type Request = Self;
    type Reply = Pong;
}

/// Asks the capability that serves [`Ping`] of its number, and makes what it answers.
#[derive(Default)]
struct Pinger;

impl Program for Pinger {
    const NAME: ProgramName = ProgramName::new("pinger");

    type Mode = Sampled<(Ping,)>;
    type Input = Number;
    type Result = Doubled;

    async fn run(&self, input: &Number, env: &mut Env<Self::Mode>) -> Result<Doubled, FaultError> {
        let Pong { value } = env.effect::<Ping, _>(&Ping { value: input.value }).await?;
        Ok(Doubled { value })
    }
}

/// Declared sampled with no effects: its run is the executor's [`Act::UndeclaredClock`], which resumes in place and
/// asks for [`ClockNow`], exercising both `try_inline_clock` and `handle_effect`.
#[derive(Default)]
struct UndeclaredClock;

impl Program for UndeclaredClock {
    const NAME: ProgramName = ProgramName::new("undeclared-clock");

    type Mode = Sampled;
    type Input = Number;
    type Result = Doubled;

    async fn run(&self, input: &Number, _: &mut Env<Self::Mode>) -> Result<Doubled, FaultError> {
        Ok(Doubled { value: input.value })
    }
}

/// Declared sampled with only [`ClockNow`]: its run is the executor's [`Act::UndeclaredPing`], which asks for [`Ping`]
/// even when a capability handler is registered for it.
#[derive(Default)]
struct UndeclaredPing;

impl Program for UndeclaredPing {
    const NAME: ProgramName = ProgramName::new("undeclared-ping");

    type Mode = Sampled<(ClockNow,)>;
    type Input = Number;
    type Result = Doubled;

    async fn run(&self, input: &Number, _: &mut Env<Self::Mode>) -> Result<Doubled, FaultError> {
        Ok(Doubled { value: input.value })
    }
}

/// Declared as `double` making a number, which the executor's `double` does not.
#[derive(Default)]
struct Misdeclared;

impl Program for Misdeclared {
    const NAME: ProgramName = ProgramName::new("double");

    type Mode = Pure;
    type Input = Number;
    type Result = Number;

    async fn run(&self, input: &Number, _: &mut Env) -> Result<Number, FaultError> {
        Ok(*input)
    }
}

/// The programs of the bundle the tests run.
const PROGRAMS: &[&Declared] = &[
    &Declared::of::<Double>(),
    &Declared::of::<SumAll>(),
    &Declared::of::<Orphan>(),
    &Declared::of::<Failing>(),
    &Declared::of::<Verbose>(),
    &Declared::of::<Forge>(),
    &Declared::of::<Effect>(),
    &Declared::of::<Smuggle>(),
    &Declared::of::<Clocked>(),
    &Declared::of::<Pinger>(),
    &Declared::of::<UndeclaredClock>(),
    &Declared::of::<UndeclaredPing>(),
];
const ROOM: usize = section::room(PROGRAMS);
const LEN: usize = section::len::<ROOM>(PROGRAMS);
const SECTION: [u8; LEN] = section::bytes::<LEN, ROOM>(PROGRAMS);

/// A bundle declaring `double` as making a number.
const MISDECLARED: &[&Declared] = &[&Declared::of::<Misdeclared>()];
const MISDECLARED_ROOM: usize = section::room(MISDECLARED);
const MISDECLARED_LEN: usize = section::len::<MISDECLARED_ROOM>(MISDECLARED);
const MISDECLARED_SECTION: [u8; MISDECLARED_LEN] = section::bytes::<MISDECLARED_LEN, MISDECLARED_ROOM>(MISDECLARED);

/// The tests' bundle, as a blob.
fn bundle() -> Blob {
    Blob(module(&[custom(SECTION_NAME, &SECTION)]))
}

/// The name of the section that marks a bundle whose compile panics.
const PANICS: &str = "test.panics";

/// The tests' bundle, marked so that compiling it panics.
fn panicking() -> Blob {
    Blob(module(&[custom(SECTION_NAME, &SECTION), custom(PANICS, &[])]))
}

/// The bundle that misdeclares `double`, as a blob.
fn misdeclared() -> Blob {
    Blob(module(&[custom(SECTION_NAME, &MISDECLARED_SECTION)]))
}

/// What the executor does for a program, by its name.
#[derive(Clone, Copy)]
enum Act {
    /// Runs it through [`Run`].
    Run(&'static Declared),
    /// Finishes at once with a batch that holds an event, which no program's run can stage.
    Forge,
    /// Asks for an effect nothing serves.
    Effect,
    /// Asks for the clock's time, though declared pure.
    Smuggle,
    /// Yields an empty read first so the driver enters `resume_and_drive`, then asks for `ClockNow` without declaring it.
    UndeclaredClock,
    /// Asks for `Ping` without declaring it in its manifest.
    UndeclaredPing,
}

/// The executor's act for the program `name`.
fn act(name: ProgramName) -> Option<Act> {
    match name.as_str() {
        "forge" => Some(Act::Forge),
        "effect" => Some(Act::Effect),
        "smuggle" => Some(Act::Smuggle),
        "undeclared-clock" => Some(Act::UndeclaredClock),
        "undeclared-ping" => Some(Act::UndeclaredPing),
        _ => PROGRAMS.iter().find(|declared| declared.name() == name).map(|&declared| Act::Run(declared)),
    }
}

/// An executor that compiles a bundle once it is handed its bytes, panicking on [`panicking`]'s, and suspends each run
/// as what it was started on and resumed with, replaying it through a fresh [`Run`] at each step: a `Run` is the
/// guest's, held on one thread, and a suspended run travels between threads.
struct Replaying;

/// A suspended run: what it was started on, and each answer it was resumed with since.
struct Replay {
    declared: &'static Declared,
    request: StartRequest,
    answers: Vec<ResumeInput>,
}

impl Replay {
    /// Replays the run, and answers with its step, suspending it again when it waits.
    fn step(self) -> ExecutionStep {
        let mut fresh = Run::new();
        let mut step = self.declared.start(&mut fresh, self.request.input_ref, &self.request.input_bytes);
        for answer in &self.answers {
            step = fresh.resume(answer.clone());
        }

        match step {
            Step::Read(targets) => ExecutionStep::NeedRead { run: SuspendedRun::new(self), targets },
            Step::Effect(call) => ExecutionStep::NeedEffect { run: SuspendedRun::new(self), call },
            Step::Done { result, batch } => ExecutionStep::Done { result, batch },
            Step::Fault(detail) => ExecutionStep::Fault { reason: FaultReason::Trapped, detail },
        }
    }
}

impl Suspended for Replay {
    fn resume(mut self: Box<Self>, input: ResumeInput, _: &dyn Cancels) -> ExecutionStep {
        self.answers.push(input);
        self.step()
    }
}

/// A run that asks for `ClockNow` on its first resume, exercising the inline clock fast path.
struct AskClockOnResume;

impl Suspended for AskClockOnResume {
    fn resume(self: Box<Self>, _: ResumeInput, _: &dyn Cancels) -> ExecutionStep {
        let call = EffectCall { kind_key: ClockNow::KEY, kind_id: KindId::of::<ClockNow>(), payload: Vec::new() };
        ExecutionStep::NeedEffect { run: SuspendedRun::new(Unanswerable), call }
    }
}

/// A run suspended at an effect, which nothing answers.
struct Unanswerable;

impl Suspended for Unanswerable {
    fn resume(self: Box<Self>, _: ResumeInput, _: &dyn Cancels) -> ExecutionStep {
        ExecutionStep::Fault { reason: FaultReason::Failed, detail: text!("an effect is never answered") }
    }
}

/// A compiled bundle for [`Replaying`], instantiating each program invocation through [`Replay`].
struct ReplayingBundle;

impl CompiledProgramBundle for ReplayingBundle {
    fn start(&self, request: StartRequest, _: ExecutionLimits, _: &dyn Cancels) -> ExecutionStep {
        let Some(act) = act(request.name) else {
            return ExecutionStep::Fault { reason: FaultReason::UnknownProgram, detail: text!("no such program") };
        };
        match act {
            Act::Run(declared) => Replay { declared, request, answers: Vec::new() }.step(),
            Act::Forge => forged(),
            Act::Effect => {
                let call = EffectCall { kind_key: Number::KEY, kind_id: KindId::of::<Number>(), payload: Vec::new() };
                ExecutionStep::NeedEffect { run: SuspendedRun::new(Unanswerable), call }
            }
            Act::Smuggle => {
                let call =
                    EffectCall { kind_key: ClockNow::KEY, kind_id: KindId::of::<ClockNow>(), payload: Vec::new() };
                ExecutionStep::NeedEffect { run: SuspendedRun::new(Unanswerable), call }
            }
            Act::UndeclaredClock => {
                ExecutionStep::NeedRead { run: SuspendedRun::new(AskClockOnResume), targets: Vec::new() }
            }
            Act::UndeclaredPing => {
                let Ok(payload) = to_bytes(&Ping { value: 1 }) else {
                    panic!("a ping encodes");
                };
                let call = EffectCall { kind_key: Ping::KEY, kind_id: KindId::of::<Ping>(), payload };
                ExecutionStep::NeedEffect { run: SuspendedRun::new(Unanswerable), call }
            }
        }
    }
}

impl Executor for Replaying {
    fn compile(&self, _: Digest, wasm: &[u8]) -> Result<ProgramBundleCode, Str> {
        assert!(wasm != panicking().0.as_slice(), "the bundle marked {PANICS} does not compile");

        Ok(ProgramBundleCode::new(ReplayingBundle))
    }
}

/// A finished run whose batch stages its result and holds an event too.
fn forged() -> ExecutionStep {
    let mut batch = Batch::new();
    let Ok(result) = batch.stage(&Doubled { value: 0 }) else {
        panic!("a doubled number stages");
    };
    assert_eq!(batch.event(&Number { value: 0 }, Cause::Seed), Ok(()));

    ExecutionStep::Done { result: result.erase(), batch }
}

/// The journal's in-memory vault, shared by the harnesses of a test as one disk outlives the engines that open it: it
/// answers a read of a digest it is to forget as missing, and makes the next append it is armed for lose the race to
/// another. What it holds is its own, behind the lock the seam needs, and read back through the journal.
struct Shared {
    memory: Arc<Memory>,
    forgets: Vec<Digest>,
    contention: Mutex<Contention>,
}

/// Whether the next append races another.
enum Contention {
    /// It does: this batch is appended first.
    Armed(Batch),
    /// It does not.
    Calm,
}

impl Shared {
    /// The vault `memory`, forgetting nothing.
    fn over(memory: &Arc<Memory>) -> Self {
        Self { memory: Arc::clone(memory), forgets: Vec::new(), contention: Mutex::new(Contention::Calm) }
    }

    /// It, answering a read of each of `forgets` as missing.
    fn forgetting(self, forgets: Vec<Digest>) -> Self {
        Self { forgets, ..self }
    }

    /// It, appending `rival` ahead of the next append made of it, which then finds its head moved.
    fn contended(self, rival: Batch) -> Self {
        Self { contention: Mutex::new(Contention::Armed(rival)), ..self }
    }
}

impl Vault for Shared {
    fn open(&self) -> VaultOpening<'_> {
        self.memory.open()
    }

    fn stage(&self, schema: KindSchema, payload: Vec<u8>, recorded_at_millis: u64) -> VaultKeeping<'_> {
        self.memory.stage(schema, payload, recorded_at_millis)
    }

    fn append(
        &self,
        expect_head: Seq,
        recorded_at_millis: u64,
        events: Vec<StagedEvent>,
        artifacts: Vec<StagedArtifact>,
        schemas: Vec<KindSchema>,
    ) -> VaultAppending<'_> {
        let contention =
            mem::replace(&mut *self.contention.lock().unwrap_or_else(PoisonError::into_inner), Contention::Calm);
        VaultFuture::pending(async move {
            if let Contention::Armed(rival) = contention {
                let (rival_artifacts, rival_events, rival_schemas) = rival.into_parts();
                self.memory
                    .append(expect_head, recorded_at_millis, rival_events, rival_artifacts, rival_schemas)
                    .await?;
            }
            self.memory.append(expect_head, recorded_at_millis, events, artifacts, schemas).await
        })
    }

    fn read_entries(&self, since: Seq, limit: u32) -> VaultPaging<'_> {
        self.memory.read_entries(since, limit)
    }

    fn read_artifact(&self, digest: Digest) -> VaultFetching<'_> {
        if self.forgets.contains(&digest) {
            return VaultFuture::ready(Ok(Found::Missing));
        }
        self.memory.read_artifact(digest)
    }

    fn stat_artifact(&self, digest: Digest) -> VaultStating<'_> {
        if self.forgets.contains(&digest) {
            return VaultFuture::ready(Ok(Found::Missing));
        }
        self.memory.stat_artifact(digest)
    }

    fn stat_artifacts(&self, digests: Vec<Digest>) -> VaultStatingMany<'_> {
        VaultFuture::pending(async move {
            let mut items = self.memory.stat_artifacts(digests.clone()).await?;
            for (item, digest) in items.iter_mut().zip(&digests) {
                if self.forgets.contains(digest) {
                    *item = Found::Missing;
                }
            }

            Ok(items)
        })
    }

    fn read_artifact_citations(&self, digest: Digest) -> VaultTracing<'_> {
        if self.forgets.contains(&digest) {
            return VaultFuture::ready(Ok(Found::Missing));
        }
        self.memory.read_artifact_citations(digest)
    }

    fn read_schema(&self, kind_id: KindId) -> VaultDescribing<'_> {
        self.memory.read_schema(kind_id)
    }
}

/// Runs every job inline as it is handed out, over a vault, but those of the kinds it holds, which it keeps in the
/// order handed until the test lets the first go. A runner is handed jobs through `&self`, so what it holds is behind a
/// lock of its own; how many it holds is reported only as the seam itself is the subject: how many runs the driver has
/// in flight at once.
struct Holding {
    inline: Inline,
    holds: Vec<KindId>,
    held: Mutex<VecDeque<(JobId, JobType, Taken)>>,
}

impl Holding {
    /// Runs jobs over `vault`, holding those of `holds`' kinds.
    fn over(vault: Shared, holds: Vec<KindId>) -> Self {
        let services = Service::<dyn Vault>::of(Arc::new(vault)).added_to(Services::none());

        Self { inline: Inline::new(Arc::new(services)), holds, held: Mutex::default() }
    }

    /// What it holds, whatever a thread that panicked holding it left.
    fn held(&self) -> MutexGuard<'_, VecDeque<(JobId, JobType, Taken)>> {
        self.held.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// How many jobs it holds.
    fn count(&self) -> usize {
        self.held().len()
    }

    /// Runs the job it was handed first of those it holds, a sleep, on a timer whose every time has come: so the
    /// sleep ends, as it does once the host's timer reaches its time.
    fn wake_first(&self) {
        let first = self.held().pop_front();
        let Some((_, of, Taken { bytes, lent, limit, finish })) = first else {
            panic!("a sleep is held");
        };
        let mut future = of.drive(bytes, lent, limit, Arc::new(Come), Arc::new(Services::none()));
        let Poll::Ready(outcome) = future.as_mut().poll(&mut Context::from_waker(Waker::noop())) else {
            panic!("a sleep ends once its time has come");
        };
        finish.done(outcome);
    }
}

/// A timer whose every time has come: a sleep on it ends as it is first polled. A fake handed through the timer's
/// seam, which reports nothing.
struct Come;

impl Timer for Come {
    fn now(&self) -> Time {
        Time::from_nanos(u64::MAX)
    }

    fn wake_at(&self, _: Time, _: Waker) {}
}

impl Jobs for Holding {
    fn start(&self, id: JobId, of: JobType, job: Taken) {
        if !self.holds.contains(&of.kind()) {
            self.inline.start(id, of, job);
            return;
        }
        self.held().push_back((id, of, job));
    }

    fn stop(&self, _: JobId) {}

    fn most(&self) -> usize {
        usize::MAX
    }
}

/// Bounds no test reaches but those that test them.
fn roomy() -> JournalSettings {
    JournalSettings {
        most_artifact_bytes: 1 << 16,
        most_batch_events: 64,
        most_read_entries: 64,
        ..JournalSettings::default()
    }
}

/// A harness running the journal and the driver with `settings` over `runner`, at [`NOW`], recording its jobs.
fn running(runner: Arc<Holding>, settings: DriverSettings) -> Result<Harness<Desk>, Unheard> {
    running_on(runner, settings, EngineSettings::default())
}

/// A harness running the journal and the driver with `settings` over `runner` on an engine sized as `engine` says, at
/// [`NOW`], recording its jobs.
fn running_on(
    runner: Arc<Holding>,
    settings: DriverSettings,
    engine: EngineSettings,
) -> Result<Harness<Desk>, Unheard> {
    let program = Desk::program()
        .with_engine(engine)
        .with_cycle::<()>()
        .root_with::<Journal>(roomy())
        .root_with::<Driver>(settings);
    let mut harness = Harness::of(program)?;
    harness.set_wall_time(NOW);
    Steps::engine(harness.host()).set_jobs(runner);
    Steps::engine(harness.host()).record_jobs();

    Ok(harness)
}

/// A harness running the journal and the driver over `vault`, holding nothing back.
fn over(vault: Shared) -> Result<Harness<Desk>, Unheard> {
    running(Arc::new(Holding::over(vault, Vec::new())), DriverSettings::default())
}

/// A harness running the journal and the driver over a fresh vault, forgetting nothing.
fn fresh() -> Result<Harness<Desk>, Unheard> {
    over(Shared::over(&Arc::new(Memory::default())))
}

/// What the journal answers an append of `batch` at the head as it is.
fn append(harness: &mut Harness<Desk>, batch: &Batch) -> Result<Appended, Unheard> {
    let journal = harness.root::<Journal>();
    let expect_head = log(harness)?.last().map_or(Seq::ZERO, |entry| entry.seq);
    let batch = harness.put(to_bytes(batch)?)?;
    let asked = harness.ask(journal, &Append { expect_head, batch })?;
    let Answered::Yes(appended) = harness.answer(asked)? else {
        panic!("the journal answers every append");
    };

    Ok(appended)
}

/// Appends `batch`, which commits.
fn commit(harness: &mut Harness<Desk>, batch: &Batch) -> Result<(), Unheard> {
    let appended = append(harness, batch)?;
    assert!(matches!(appended, Appended::Committed { .. }), "the batch commits, not {appended:?}");

    Ok(())
}

/// Every entry of the log.
fn log(harness: &mut Harness<Desk>) -> Result<Vec<Entry>, Unheard> {
    let journal = harness.root::<Journal>();
    let asked = harness.ask(journal, &ReadEntries { since: Seq::ZERO, limit: 64 })?;
    let Answered::Yes(EntriesRead::Read { entries, .. }) = harness.answer(asked)? else {
        panic!("the journal reads its log");
    };
    let bytes = harness.read(&entries).map(<[u8]>::to_vec).unwrap_or_default();

    Ok(from_bytes::<Vec<Entry>>(&bytes, &mut Budget::new(1 << 20))?)
}

/// The events of `K` in `entries`, each with its position and cause.
fn events<K: Kind + Plain>(entries: &[Entry]) -> Vec<(Seq, Cause, K)> {
    entries
        .iter()
        .filter(|entry| entry.kind_key == K::KEY)
        .filter_map(|entry| {
            let event = from_bytes::<K>(&entry.payload, &mut Budget::new(1 << 16)).ok()?;
            Some((entry.seq, entry.cause, event))
        })
        .collect()
}

/// What the driver answers a call of `program` on `input`, seeded.
fn call(harness: &mut Harness<Desk>, program: ProgramRef, input: ErasedRef) -> Result<Called, Unheard> {
    let driver = harness.root::<Driver>();
    let asked = harness.ask(driver, &Call { program, input, cause: Cause::Seed })?;
    settle(harness);
    let Answered::Yes(called) = harness.answer(asked)? else {
        panic!("the driver answers every call");
    };

    Ok(called)
}

/// Steps until nothing is left to run, pumping each compiler's blocking turn, and answers with the kind of each job the
/// engine handed out since this was last asked. The harness settles once no actor has work and no blocking turn waits,
/// but a job run inline as it is handed out finishes into the engine's feed, which only the next step brings: so it
/// settles again until a settle hands out no job, after which nothing waits in the feed.
fn settle(harness: &mut Harness<Desk>) -> Vec<KindId> {
    let mut started = Vec::new();
    loop {
        harness.settle_blocking();
        let jobbed: Vec<KindId> = Steps::engine(harness.host())
            .take_jobbed()
            .into_iter()
            .filter_map(|jobbed| match jobbed {
                Jobbed::Started { kind, .. } => Some(kind),
                Jobbed::Stopped(_) => None,
            })
            .collect();
        if jobbed.is_empty() {
            return started;
        }
        started.extend(jobbed);
    }
}

/// How many compilers the driver has stood up, each compiling one bundle once, as of the last step.
fn compilers(harness: &mut Harness<Desk>) -> Result<u64, Unheard> {
    let driver = harness.root::<Driver>();

    Ok(harness.state(driver)?.compilers)
}

/// How many of `jobs` are of `J`.
fn count<J: Kind>(jobs: &[KindId]) -> usize {
    jobs.iter().filter(|&&kind| kind == KindId::of::<J>()).count()
}

/// A batch staging the bundle `bundle` and the number `value`, and requesting `P` of it on that number, seeded: the
/// program and input returned beside it.
fn requesting<P: Program<Input = Number>>(bundle: &Blob, value: u32) -> (Batch, ProgramRef, Ref<Number>) {
    let mut batch = Batch::new();
    let staged = batch.stage(bundle).and_then(|bundle| Ok((bundle, batch.stage(&Number { value })?)));
    let Ok((bundle, input)) = staged else {
        panic!("a bundle and a number stage");
    };
    assert_eq!(batch.event(&Requested::for_program::<P>(bundle, input), Cause::Seed), Ok(()));

    (batch, ProgramRef::of::<P>(bundle), input)
}

/// A batch staging `bundle` and the number `value`, with a number as its event so it holds one: what a call runs on
/// once it commits.
fn seeding(bundle: &Blob, value: u32) -> (Batch, Ref<Blob>, Ref<Number>) {
    let mut batch = Batch::new();
    let staged = batch.stage(bundle).and_then(|bundle| Ok((bundle, batch.stage(&Number { value })?)));
    let Ok((bundle, input)) = staged else {
        panic!("a bundle and a number stage");
    };
    assert_eq!(batch.event(&Number { value }, Cause::Seed), Ok(()));

    (batch, bundle, input)
}

/// The doubled number `value`'s reference, as a batch stages it.
fn doubled_ref(value: u32) -> Ref<Doubled> {
    staged(&Doubled { value })
}

/// The sum `total` of `parts`' reference, as a batch stages it.
fn sum_ref(total: u32, parts: Vec<Ref<Number>>) -> Ref<Sum> {
    staged(&Sum { total, parts })
}

/// The numbers `refs`, as an input.
fn numbers(refs: Vec<Ref<Number>>) -> Numbers {
    Numbers { numbers: refs }
}

/// The fault events in `entries`.
fn faults(entries: &[Entry]) -> Vec<(Seq, Cause, crate::Fault)> {
    events::<crate::Fault>(entries)
}

/// The transitions in `entries`.
fn transitions(entries: &[Entry]) -> Vec<(Seq, Cause, Transition)> {
    events::<Transition>(entries)
}

/// The memoized entries in `entries`.
fn memoized(entries: &[Entry]) -> Vec<(Seq, Cause, Memoized)> {
    events::<Memoized>(entries)
}
