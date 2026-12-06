//! What drives the handler as a host does: programs that list the engine's tools and call them, by name or through a
//! tool's spec, the bundle that declares them, and an executor that runs them natively, so each effect reaches the
//! handler relayed by the driver itself (ADR-0064).

use crate::tools::{
    CallToolEnv, CallToolRequest, ListToolsEnv, ListToolsRequest, ToolCallError, ToolOutcome, ToolsListed,
};
use aethereal_data::{Digest, Kind, KindId, Plain, Str, text};
use aethereal_mobius_journal::Blob;
use aethereal_mobius_program::section::{self, Declared};
use aethereal_mobius_program::{
    CompiledProgramBundle, Effect, EffectCall, Env, ExecutionLimits, ExecutionStep, Executor, FaultError, FaultReason,
    Program, ProgramBundleCode, ProgramName, ResumeInput, Run, SECTION_NAME, Sampled, StartRequest, Step, Suspended,
    SuspendedRun,
};
use aethereal_tools::{ToolImage, ToolReplyError, ToolSpec};

/// The input of the tests' tool `measure`: a text whose length it answers.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "test.tools.say")]
pub struct Say {
    pub text: Str,
}

/// What `measure` answers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "test.tools.said")]
pub struct Said {
    pub length: u32,
}

impl ToolSpec for Say {
    const NAME: &'static str = "measure";
    const DOC: &'static str = "Says how long a text is.";
    type Input = Self;
    type Output = Said;
}

/// The input of the tests' tool `snap`: the frame it pictures.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "test.tools.frame")]
pub struct Frame {
    pub number: u32,
}

impl ToolSpec for Frame {
    const NAME: &'static str = "snap";
    const DOC: &'static str = "Pictures a frame.";
    type Input = Self;
    type Output = ToolImage;
}

/// What a typed call came to, as a run's result: its output, or why there is none.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "test.tools.typed")]
pub enum Typed {
    Said(Said),
    Image { png: Vec<u8>, text: Str },
    Refused(Str),
    UnexpectedImage,
    UnexpectedValue,
    Undecodable,
}

impl Typed {
    /// What `called` came to, its output made a result by `output`: a fault for a call the effect did not answer.
    fn of<O>(called: Result<O, ToolCallError>, output: impl FnOnce(O) -> Self) -> Result<Self, FaultError> {
        match called {
            Ok(value) => Ok(output(value)),
            Err(ToolCallError::Refused(why)) => Ok(Self::Refused(why)),
            Err(ToolCallError::Reply(ToolReplyError::UnexpectedImage)) => Ok(Self::UnexpectedImage),
            Err(ToolCallError::Reply(ToolReplyError::UnexpectedValue)) => Ok(Self::UnexpectedValue),
            Err(ToolCallError::Reply(ToolReplyError::Decode(_))) => Ok(Self::Undecodable),
            Err(error) => Err(error.into()),
        }
    }
}

/// Lists the engine's tools, and makes the set.
#[derive(Default)]
pub struct List;

impl Program for List {
    const NAME: ProgramName = ProgramName::new("list");

    type Mode = Sampled<(ListToolsRequest,)>;
    type Input = ListToolsRequest;
    type Result = ToolsListed;

    async fn run(&self, _: &ListToolsRequest, env: &mut Env<Self::Mode>) -> Result<ToolsListed, FaultError> {
        Ok(env.list_tools().await?)
    }
}

/// Calls the tool the request it is handed names, and makes what the call came to.
#[derive(Default)]
pub struct Call;

impl Program for Call {
    const NAME: ProgramName = ProgramName::new("call");

    type Mode = Sampled<(CallToolRequest,)>;
    type Input = CallToolRequest;
    type Result = ToolOutcome;

    async fn run(&self, request: &CallToolRequest, env: &mut Env<Self::Mode>) -> Result<ToolOutcome, FaultError> {
        Ok(env.call_tool(request).await?)
    }
}

/// Calls `measure` through its spec, and makes what the call came to.
#[derive(Default)]
pub struct Measure;

impl Program for Measure {
    const NAME: ProgramName = ProgramName::new("measure");

    type Mode = Sampled<(CallToolRequest,)>;
    type Input = Say;
    type Result = Typed;

    async fn run(&self, say: &Say, env: &mut Env<Self::Mode>) -> Result<Typed, FaultError> {
        Typed::of(env.call_typed(say).await, Typed::Said)
    }
}

/// Calls `snap` through its spec, and makes what the call came to.
#[derive(Default)]
pub struct Snap;

impl Program for Snap {
    const NAME: ProgramName = ProgramName::new("snap");

    type Mode = Sampled<(CallToolRequest,)>;
    type Input = Frame;
    type Result = Typed;

    async fn run(&self, frame: &Frame, env: &mut Env<Self::Mode>) -> Result<Typed, FaultError> {
        Typed::of(env.call_typed(frame).await, |ToolImage { png, text }| Typed::Image { png, text })
    }
}

/// A mislabeled effect whose request carries [`ToolOutcome`]'s key, so the driver relays [`Mislabel`]'s call to the
/// tools' handler and lets the handler itself refuse the mismatched key.
pub struct Mislabeled;

impl Effect for Mislabeled {
    type Request = ToolOutcome;
    type Reply = ToolOutcome;
}

/// Declared to the driver as any program is: its run is the executor's, which asks for a call under another kind's
/// key, beside the call's id, so the driver relays it to the handler.
#[derive(Default)]
pub struct Mislabel;

impl Program for Mislabel {
    const NAME: ProgramName = ProgramName::new("mislabel");

    type Mode = Sampled<(Mislabeled,)>;
    type Input = CallToolRequest;
    type Result = ToolOutcome;

    async fn run(&self, _: &CallToolRequest, _: &mut Env<Self::Mode>) -> Result<ToolOutcome, FaultError> {
        Err(FaultError::new(text!("the executor runs it")))
    }
}

/// Declared to the driver as any program is: its run is the executor's, which asks for a call of the call's own kind
/// whose bytes do not read as one.
#[derive(Default)]
pub struct Garble;

impl Program for Garble {
    const NAME: ProgramName = ProgramName::new("garble");

    type Mode = Sampled<(CallToolRequest,)>;
    type Input = CallToolRequest;
    type Result = ToolOutcome;

    async fn run(&self, _: &CallToolRequest, _: &mut Env<Self::Mode>) -> Result<ToolOutcome, FaultError> {
        Err(FaultError::new(text!("the executor runs it")))
    }
}

/// The programs of the bundle the tests run.
const PROGRAMS: &[&Declared] = &[
    &Declared::of::<List>(),
    &Declared::of::<Call>(),
    &Declared::of::<Measure>(),
    &Declared::of::<Snap>(),
    &Declared::of::<Mislabel>(),
    &Declared::of::<Garble>(),
];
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

/// An executor that runs the bundle's programs through a fresh [`Run`] at each step, replaying what each was started
/// on and resumed with: a `Run` is held on one thread, and a suspended run travels between threads. It keeps nothing,
/// so needs no bundle's bytes.
pub struct Replaying;

/// A suspended run of one of the bundle's programs: which, what it was started on, and each answer it was resumed with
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
    fn resume(mut self: Box<Self>, input: ResumeInput) -> ExecutionStep {
        self.answers.push(input);
        self.step()
    }
}

/// A run suspended at an effect its handler refuses, so it is never resumed.
struct Refused;

impl Suspended for Refused {
    fn resume(self: Box<Self>, _: ResumeInput) -> ExecutionStep {
        ExecutionStep::Fault { reason: FaultReason::Failed, detail: text!("a refused effect was answered") }
    }
}

struct ReplayingBundle;

impl CompiledProgramBundle for ReplayingBundle {
    fn start(&self, request: StartRequest, _: ExecutionLimits) -> ExecutionStep {
        let call_id = KindId::of::<CallToolRequest>();
        let forged = if request.name == Mislabel::NAME {
            Some(EffectCall { kind_key: ToolOutcome::KEY, kind_id: call_id, payload: request.input_bytes.clone() })
        } else if request.name == Garble::NAME {
            Some(EffectCall { kind_key: CallToolRequest::KEY, kind_id: call_id, payload: vec![0xff] })
        } else {
            None
        };
        if let Some(call) = forged {
            return ExecutionStep::NeedEffect { run: SuspendedRun::new(Refused), call };
        }
        let Some(program) = PROGRAMS.iter().copied().find(|program| program.name() == request.name) else {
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
        Ok(ProgramBundleCode::new(ReplayingBundle))
    }
}
