//! The programs that drive the handler as a host does, listing the engine's tools and calling them, by name or through
//! a tool's spec, run by the crate's executor of tests (ADR-0064).

use crate::driving::programs;
use crate::tools::{
    CallToolEnv, CallToolRequest, ListToolsEnv, ListToolsRequest, ToolCallError, ToolOutcome, ToolsListed,
};
use aethereal_bloomery_program::{Effect, EffectCall, Env, FaultError, Program, ProgramName, Sampled, StartRequest};
use aethereal_data::{Kind, KindId, Plain, Str, text};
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

programs!(PROGRAMS, [List, Call, Measure, Snap, Mislabel, Garble], forged);

/// The call [`Mislabel`] or [`Garble`] asks: under another kind's key, beside the call's id; or of the call's own kind,
/// in bytes that do not read as one.
fn forged(request: &StartRequest) -> Option<EffectCall> {
    let call_id = KindId::of::<CallToolRequest>();
    if request.name == Mislabel::NAME {
        return Some(EffectCall { kind_key: ToolOutcome::KEY, kind_id: call_id, payload: request.input_bytes.clone() });
    }
    let is_garble = request.name == Garble::NAME;

    is_garble.then(|| EffectCall { kind_key: CallToolRequest::KEY, kind_id: call_id, payload: vec![0xff] })
}
