//! What drives the handler as a host does: programs that ask for an HTTPS request, the bundle that declares them, and
//! an executor that runs them natively, so each effect reaches the handler relayed by the driver itself (ADR-0064).

use crate::https::{HttpsEnv, HttpsOutcome, HttpsRequest};
use aethereal_data::{Digest, Kind, KindId, Str, text};
use aethereal_mobius_journal::Blob;
use aethereal_mobius_program::section::{self, Declared};
use aethereal_mobius_program::{
    CompiledProgramBundle, Effect, EffectCall, Env, ExecutionLimits, ExecutionStep, Executor, FaultError, FaultReason,
    Program, ProgramBundleCode, ProgramName, ResumeInput, Run, SECTION_NAME, Sampled, StartRequest, Step, Suspended,
    SuspendedRun,
};

/// Fetches the request it is handed, and makes what it came to.
#[derive(Default)]
pub struct Fetch;

impl Program for Fetch {
    const NAME: ProgramName = ProgramName::new("fetch");

    type Mode = Sampled<(HttpsRequest,)>;
    type Input = HttpsRequest;
    type Result = HttpsOutcome;

    async fn run(&self, request: &HttpsRequest, env: &mut Env<Self::Mode>) -> Result<HttpsOutcome, FaultError> {
        Ok(env.https_fetch(request).await?)
    }
}

/// A mislabeled effect whose request carries [`HttpsOutcome`]'s key, so the driver relays [`Mislabel`]'s call to the
/// HTTPS handler and lets the handler itself refuse the mismatched key.
pub struct Mislabeled;

impl Effect for Mislabeled {
    type Request = HttpsOutcome;
    type Reply = HttpsOutcome;
}

/// Declared to the driver as any program is: its run is the executor's, which asks for the request it is handed
/// under another kind's key, beside the HTTPS request's id, so the driver relays it to the handler.
#[derive(Default)]
pub struct Mislabel;

impl Program for Mislabel {
    const NAME: ProgramName = ProgramName::new("mislabel");

    type Mode = Sampled<(Mislabeled,)>;
    type Input = HttpsRequest;
    type Result = HttpsOutcome;

    async fn run(&self, _: &HttpsRequest, _: &mut Env<Self::Mode>) -> Result<HttpsOutcome, FaultError> {
        Err(FaultError::new(text!("the executor runs it")))
    }
}

/// The programs of the bundle the tests run.
const PROGRAMS: &[&Declared] = &[&Declared::of::<Fetch>(), &Declared::of::<Mislabel>()];
const ROOM: usize = section::room(PROGRAMS);
const LEN: usize = section::len::<ROOM>(PROGRAMS);
const SECTION: [u8; LEN] = section::bytes::<LEN, ROOM>(PROGRAMS);

/// The tests' bundle, as a blob: a module of version 1 holding only the section that declares its programs.
pub fn bundle() -> Blob {
    let name = SECTION_NAME.as_bytes();
    let contents = [leb(name.len()), name.to_vec(), SECTION.to_vec()].concat();

    Blob([b"\0asm\x01\0\0\0".to_vec(), vec![0], leb(contents.len()), contents].concat())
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

/// An executor that runs [`Fetch`] through a fresh [`Run`] at each step, replaying what it was started on and resumed
/// with: a `Run` is held on one thread, and a suspended run travels between threads. It keeps nothing, so needs no
/// bundle's bytes.
pub struct Replaying;

/// A suspended run of [`Fetch`]: what it was started on, and each answer it was resumed with since.
struct Replay {
    request: StartRequest,
    answers: Vec<ResumeInput>,
}

impl Replay {
    /// Replays the run, and answers with its step, suspending it again when it waits.
    fn step(self) -> ExecutionStep {
        let mut fresh = Run::new();
        let mut step = Declared::of::<Fetch>().start(&mut fresh, self.request.input_ref, &self.request.input_bytes);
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
    fn resume(mut self: Box<Self>, input: ResumeInput) -> ExecutionStep {
        self.answers.push(input);
        self.step()
    }
}

/// A run of [`Mislabel`] suspended at its effect, which the handler refuses, so it is never resumed.
struct Refused;

impl Suspended for Refused {
    fn resume(self: Box<Self>, _: ResumeInput) -> ExecutionStep {
        ExecutionStep::Fault { reason: FaultReason::Failed, detail: text!("a refused effect was answered") }
    }
}

struct ReplayingBundle;

impl CompiledProgramBundle for ReplayingBundle {
    fn start(&self, request: StartRequest, _: ExecutionLimits) -> ExecutionStep {
        if request.name == Mislabel::NAME {
            let call = EffectCall {
                kind_key: HttpsOutcome::KEY,
                kind_id: KindId::of::<HttpsRequest>(),
                payload: request.input_bytes,
            };
            return ExecutionStep::NeedEffect { run: SuspendedRun::new(Refused), call };
        }

        Replay { request, answers: Vec::new() }.step()
    }
}

impl Executor for Replaying {
    fn compile(&self, _: Digest, _: &[u8]) -> Result<ProgramBundleCode, Str> {
        Ok(ProgramBundleCode::new(ReplayingBundle))
    }
}
