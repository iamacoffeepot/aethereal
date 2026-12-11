//! What drives a handler in its tests as a host does: a bundle of programs that ask its effects, an executor that runs
//! them natively, so each effect reaches the handler relayed by the driver itself, and the journal a test commits each
//! run's request to and reads what it came to from (ADR-0063, ADR-0064).

use aethereal_actor::Answered;
use aethereal_actor::Cancels;
use aethereal_bloomery_journal::{
    Append, Appended, ArtifactRead, Batch, Blob, Cause, EntriesRead, Entry, Journal, Journaled, ReadArtifact,
    ReadEntries, Ref, Seq,
};
use aethereal_bloomery_program::section::Declared;
use aethereal_bloomery_program::{
    CompiledProgramBundle, Driver, DriverSettings, EffectCall, ExecutionLimits, ExecutionStep, Executor, Fault,
    FaultReason, Program, ProgramBundleCode, ProgramCompiler, Requested, ResumeInput, Run, SECTION_NAME, StartRequest,
    Step, Suspended, SuspendedRun, Transition, unpack,
};
use aethereal_data::{Budget, Digest, Encode, EncodeError, Kind, Plain, Str, from_bytes, text, to_bytes};
use aethereal_substrate::InlineBlocking;
use aethereal_substrate::harness::{Bench, Harness, Jobbed, Steps, Unheard};
use std::sync::Arc;

/// The effect a program of a bundle asks under a forged kind, read from what it was started on: what lets a test
/// relay to a handler a call the program's own environment would not write. None runs the program as it is.
pub type Forge = fn(&StartRequest) -> Option<EffectCall>;

/// The programs of a test's bundle: what each declares, the section that declares them all, as [`programs!`] writes
/// it, and the calls the executor forges for some of them.
pub struct Programs {
    pub declared: &'static [&'static Declared],
    pub section: &'static [u8],
    pub forge: Forge,
}

/// The [`Programs`] of the programs `$programs`, whose forged calls `$forge` makes, as the static `$name`.
macro_rules! programs {
    ($name:ident, [$($programs:ty),* $(,)?], $forge:expr) => {
        pub static $name: $crate::driving::Programs = {
            const DECLARED: &[&aethereal_bloomery_program::section::Declared] =
                &[$(&aethereal_bloomery_program::section::Declared::of::<$programs>()),*];
            const ROOM: usize = aethereal_bloomery_program::section::room(DECLARED);
            const LEN: usize = aethereal_bloomery_program::section::len::<ROOM>(DECLARED);
            const SECTION: [u8; LEN] = aethereal_bloomery_program::section::bytes::<LEN, ROOM>(DECLARED);

            $crate::driving::Programs { declared: DECLARED, section: &SECTION, forge: $forge }
        };
    };
}
pub(crate) use programs;

impl Programs {
    /// The bundle, as a blob: a module of version 1 holding only the section that declares its programs.
    pub fn bundle(&self) -> Blob {
        let name = SECTION_NAME.as_bytes();
        let contents = [leb(name.len()), name.to_vec(), self.section.to_vec()].concat();

        Blob([b"\0asm\x01\0\0\0".to_vec(), vec![0], leb(contents.len()), contents].concat())
    }
}

/// `value` as an unsigned LEB128, as a module writes its sizes.
fn leb(value: usize) -> Vec<u8> {
    let mut bytes = Vec::new();
    let mut rest = value;
    loop {
        let low = u8::try_from(rest & 0x7f).unwrap_or(0);
        rest >>= 7;
        if rest == 0 {
            bytes.push(low);
            return bytes;
        }
        bytes.push(low | 0x80);
    }
}

/// An executor that runs a bundle's programs through a fresh [`Run`] at each step, replaying what each was started on
/// and resumed with: a `Run` is held on one thread, and a suspended run travels between threads. It keeps nothing, so
/// needs no bundle's bytes.
pub struct Replaying(pub &'static Programs);

/// A suspended run of one of a bundle's programs: which, what it was started on, and each answer it was resumed with
/// since.
struct Replay {
    program: &'static Declared,
    request: StartRequest,
    answers: Vec<ResumeInput>,
}

impl Replay {
    /// Replays the run, and answers with its step, suspending it again when it waits.
    fn step(self) -> ExecutionStep {
        let mut fresh = Run::new();
        let mut step = self.program.start(&mut fresh, self.request.input_ref, &self.request.input_bytes);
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
    fn resume(mut self: Box<Self>, input: ResumeInput, _: Option<&dyn Cancels>) -> ExecutionStep {
        self.answers.push(input);
        self.step()
    }
}

/// A run suspended at a forged effect, which its handler refuses, so it is never resumed.
struct Refused;

impl Suspended for Refused {
    fn resume(self: Box<Self>, _: ResumeInput, _: Option<&dyn Cancels>) -> ExecutionStep {
        ExecutionStep::Fault { reason: FaultReason::Failed, detail: text!("a refused effect was answered") }
    }
}

/// A bundle of `Programs`, compiled.
struct ReplayingBundle(&'static Programs);

impl CompiledProgramBundle for ReplayingBundle {
    fn start(&self, request: StartRequest, _: ExecutionLimits, _: Option<&dyn Cancels>) -> ExecutionStep {
        if let Some(call) = (self.0.forge)(&request) {
            return ExecutionStep::NeedEffect { run: SuspendedRun::new(Refused), call };
        }
        let Some(program) = self.0.declared.iter().copied().find(|program| program.name() == request.name) else {
            return ExecutionStep::Fault {
                reason: FaultReason::Failed,
                detail: text!("the bundle has no such program"),
            };
        };

        Replay { program, request, answers: Vec::new() }.step()
    }
}

impl Executor for Replaying {
    fn compile(&self, _: Digest, _: &[u8]) -> Result<ProgramBundleCode, Str> {
        Ok(ProgramBundleCode::new(ReplayingBundle(self.0)))
    }
}

/// Adds the driver, with the default settings, its bundles compiled by a [`Replaying`] executor of `programs` on
/// compilers whose blocking turns run inline between steps, as a browser's do (ADR-0072).
///
/// # Errors
///
/// Why the driver was refused as it began.
pub fn add_driver(harness: &mut Harness<Bench>, programs: &'static Programs) -> Result<(), Unheard> {
    let Ok(config) = DriverSettings::default().config() else {
        panic!("the default settings fit a driver");
    };
    let engine = Steps::engine(harness.host());
    engine.set_blocking(Arc::new(InlineBlocking));
    let compiler = engine.hand(ProgramCompiler::new(Arc::new(Replaying(programs))));

    harness.add_root::<Driver>(&(), config.with_compiler(compiler))
}

/// Settles the engine until no step hands out a job or brings in a blocking turn: so each job and each blocking turn
/// run inline, and all that follows from its answer, has run. Each finishes into the engine's feed, which only the
/// next step brings, so it steps once more past each settle, until that step hands out nothing, brings in nothing, and
/// leaves nothing to run.
pub fn settle(harness: &mut Harness<Bench>) {
    loop {
        harness.settle();
        let flying = Steps::engine(harness.host()).blocking_in_flight().len();
        harness.step();
        let engine = Steps::engine(harness.host());
        let started = engine.take_jobbed().into_iter().any(|jobbed| matches!(jobbed, Jobbed::Started { .. }));
        let is_still = engine.is_idle() && engine.blocking_in_flight().len() == flying;

        if !started && is_still {
            return;
        }
    }
}

/// Every entry of the log.
pub fn log(harness: &mut Harness<Bench>) -> Result<Vec<Entry>, Unheard> {
    let journal = harness.root::<Journal>();
    let asked = harness.ask(journal, &ReadEntries { since: Seq::ZERO, limit: 64 })?;
    let Answered::Yes(EntriesRead::Read { entries, .. }) = harness.answer(asked)? else {
        panic!("the journal reads its log");
    };
    let bytes = harness.read(&entries).map(<[u8]>::to_vec).unwrap_or_default();

    Ok(from_bytes::<Vec<Entry>>(&bytes, &mut Budget::new(1 << 20))?)
}

/// Commits a request to run `P` on `input`, beside the bundle of `programs`, and answers with the request's position.
pub fn run<P: Program<Input: Encode<Journaled>>>(
    harness: &mut Harness<Bench>,
    programs: &Programs,
    input: &P::Input,
) -> Result<Seq, Unheard> {
    run_staged::<P>(harness, programs, |batch| batch.stage(input))
}

/// Commits a request to run `P` on the input `stage` stages in its batch, with whatever else it stages there, beside
/// the bundle of `programs`, and answers with the request's position.
pub fn run_staged<P: Program<Input: Encode<Journaled>>>(
    harness: &mut Harness<Bench>,
    programs: &Programs,
    stage: impl FnOnce(&mut Batch) -> Result<Ref<P::Input>, EncodeError>,
) -> Result<Seq, Unheard> {
    let mut batch = Batch::new();
    let staged = batch.stage(&programs.bundle()).and_then(|bundle| Ok((bundle, stage(&mut batch)?)));
    let Ok((bundle, input)) = staged else {
        panic!("the bundle and the input stage");
    };
    assert_eq!(batch.event(&Requested::for_program::<P>(bundle, input), Cause::Seed), Ok(()));
    let expect_head = log(harness)?.last().map_or(Seq::ZERO, |entry| entry.seq);
    let batch = harness.put(to_bytes(&batch)?)?;
    let journal = harness.root::<Journal>();
    let asked = harness.ask(journal, &Append { expect_head, batch })?;
    let Answered::Yes(Appended::Committed { .. }) = harness.answer(asked)? else {
        panic!("the request commits");
    };

    Ok(log(harness)?.last().map_or(Seq::ZERO, |entry| entry.seq))
}

/// The event of `K` the request at `request` caused, once every run has settled.
pub fn caused<K: Kind + Plain>(harness: &mut Harness<Bench>, request: Seq) -> Result<Option<K>, Unheard> {
    settle(harness);
    let caused = log(harness)?
        .into_iter()
        .find(|entry| entry.kind_key == K::KEY && entry.cause == Cause::Entry(request))
        .map(|entry| from_bytes::<K>(&entry.payload, &mut Budget::new(1 << 16)))
        .transpose()?;

    Ok(caused)
}

/// What the run the request at `request` asked for made: its result, read back from the journal.
pub fn result<R: Kind + Plain>(harness: &mut Harness<Bench>, request: Seq) -> Result<R, Unheard> {
    let Some(transition) = caused::<Transition>(harness, request)? else {
        panic!("the run made its result");
    };
    let journal = harness.root::<Journal>();
    let asked = harness.ask(journal, &ReadArtifact { digest: transition.result.digest() })?;
    let Answered::Yes(ArtifactRead::Found { kind_key, payload, .. }) = harness.answer(asked)? else {
        panic!("the journal keeps the run's result");
    };
    assert_eq!(kind_key, R::KEY);
    let bytes = harness.read(&payload).map(<[u8]>::to_vec).unwrap_or_default();

    Ok(unpack::<R>(&bytes)?)
}

/// Why the run the request at `request` asked for failed.
pub fn fault(harness: &mut Harness<Bench>, request: Seq) -> Result<Fault, Unheard> {
    let Some(fault) = caused::<Fault>(harness, request)? else {
        panic!("the run failed");
    };

    Ok(fault)
}
