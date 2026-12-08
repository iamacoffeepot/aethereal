//! The engine's tools: the effects a sampled program asks to list the tools its engine holds, and to call one of them,
//! as any actor of the engine may ask its `Tools` root (ADR-0037, ADR-0053; ADR-0064, §7).
//!
//! The program lists them with a [`ListToolsRequest`], through [`ListToolsEnv::list_tools`], answered with the set as
//! it stands, [`ToolsListed`], and its revision. It calls one with a [`CallToolRequest`], through
//! [`CallToolEnv::call_tool`], its input the plain bytes of a value of the tool's input schema, answered with a
//! [`ToolOutcome`]: a value of its output schema, an image, or why the tool would not. A tool whose [`ToolSpec`] the
//! program names is called through [`CallToolEnv::call_typed`], its input and output typed as the spec says.
//!
//! The contract is plain data a module built for WebAssembly writes and reads, over `aethereal-tools`'s specs alone.
//! What serves it is the host's: behind the `tools` feature, `ToolsEffects`, which asks `Tools` on the engine's own
//! side.

#[cfg(feature = "tools")]
mod handler;

#[cfg(feature = "tools")]
pub use handler::{ToolsCalling, ToolsEffects, ToolsEffectsConfig, ToolsListing};

use aethereal_bloomery_program::{Effect, EffectError, Env, FaultError, ListsEffect, Sampled};
use aethereal_data::{EncodeError, Plain, SchemaNodes, Str, text, to_bytes};
use aethereal_tools::{Output, ToolImage, ToolOutput, ToolReplyError, ToolSpec};
use alloc::vec::Vec;
use core::error::Error;
use core::fmt;
use core::future::Future;

/// Asks the host for every tool its engine holds, answered with [`ToolsListed`] (ADR-0064, §7).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.effects.tools.list")]
pub struct ListToolsRequest;

/// One tool the engine holds: its name, what it does, the schema of the input it takes, and what it answers with.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.effects.tools.descriptor")]
pub struct ToolDescriptor {
    /// Its name, as a call names it.
    pub name: Str,
    /// What it does.
    pub description: Str,
    /// The schema of its input.
    pub input: SchemaNodes,
    /// What it answers with.
    pub output: Output,
}

/// Every tool the engine holds, in the order of their names, as the set of `revision`: a count the engine raises with
/// every change to what it holds, and never resets.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.effects.tools.listed")]
pub struct ToolsListed {
    pub revision: u64,
    pub tools: Vec<ToolDescriptor>,
}

impl Effect for ListToolsRequest {
    type Request = Self;
    type Reply = ToolsListed;
}

/// A call of the tool named `tool`, with `input` the plain bytes of a value of its input schema, answered with a
/// [`ToolOutcome`] (ADR-0064, §7).
///
/// `revision` is the set the input was written for, as [`ToolsListed`] read it: the engine refuses a call of a set it
/// has changed since, so a tool withdrawn and offered again under its name is never called with bytes written for the
/// schema it had before. None calls the set as the host last heard it, for a program that names the tool's schema
/// from its spec rather than from a list.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.effects.tools.call")]
pub struct CallToolRequest {
    pub tool: Str,
    pub revision: Option<u64>,
    pub input: Vec<u8>,
}

/// What a call came to.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.effects.tools.outcome")]
pub enum ToolOutcome {
    /// The plain bytes of a value of the tool's output schema.
    Output(Vec<u8>),
    /// A PNG, and `text` beside it: what cannot be read off the pixels (ADR-0043).
    Image { png: Vec<u8>, text: Str },
    /// The tool, or the engine, would not do it, and says why.
    Refused(Str),
}

impl ToolOutcome {
    /// What the call answered, read as the output `O`.
    ///
    /// # Errors
    ///
    /// [`ToolCallError::Refused`] when the tool would not do it, and [`ToolCallError::Reply`] when what it answered is
    /// not an `O`.
    pub fn into_output<O: ToolOutput>(self) -> Result<O, ToolCallError> {
        let read = match self {
            Self::Output(bytes) => O::from_value_bytes(&bytes),
            Self::Image { png, text } => O::from_image(ToolImage { png, text }),
            Self::Refused(why) => return Err(ToolCallError::Refused(why)),
        };

        read.map_err(ToolCallError::Reply)
    }
}

impl Effect for CallToolRequest {
    type Request = Self;
    type Reply = ToolOutcome;
}

/// Why a typed call did not answer with its tool's output.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ToolCallError {
    /// Its input does not encode.
    Encode(EncodeError),
    /// The effect was not answered with an outcome.
    Effect(EffectError),
    /// The tool, or the engine, would not do it, and says why.
    Refused(Str),
    /// What the tool answered is not its output.
    Reply(ToolReplyError),
}

impl fmt::Display for ToolCallError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Encode(error) => write!(f, "the tool's input does not encode: {error}"),
            Self::Effect(error) => write!(f, "{error}"),
            Self::Refused(why) => write!(f, "the tool refused: {why}"),
            Self::Reply(error) => write!(f, "{error}"),
        }
    }
}

impl Error for ToolCallError {}

impl From<ToolCallError> for FaultError {
    fn from(error: ToolCallError) -> Self {
        Self::new(text!("{error}"))
    }
}

/// How a sampled program declaring [`ListToolsRequest`] lists its engine's tools: the effect, through its environment.
pub trait ListToolsEnv<I> {
    /// Asks the host for every tool its engine holds, and the set's revision. The run is held suspended, and no
    /// thread, until the host answers.
    fn list_tools(&mut self) -> impl Future<Output = Result<ToolsListed, EffectError>>;
}

impl<E: ListsEffect<ListToolsRequest, I>, I> ListToolsEnv<I> for Env<Sampled<E>> {
    fn list_tools(&mut self) -> impl Future<Output = Result<ToolsListed, EffectError>> {
        self.effect::<ListToolsRequest, I>(&ListToolsRequest)
    }
}

/// How a sampled program declaring [`CallToolRequest`] calls one of its engine's tools: the effect, through its
/// environment.
pub trait CallToolEnv<I> {
    /// Asks the host to call the tool `request` names, and answers with what the call came to. The run is held
    /// suspended, and no thread, until the host answers.
    fn call_tool(&mut self, request: &CallToolRequest) -> impl Future<Output = Result<ToolOutcome, EffectError>>;

    /// Calls the tool `T` names with `input`, of the set the host last heard, and answers with its output read as
    /// `T` says. `T` is the tool's input, as a spec is implemented by its input type, so it is plain data as every
    /// input is: the bound says so where the compiler does not carry it from `Input = T`.
    fn call_typed<T: ToolSpec<Input = T> + Plain>(
        &mut self,
        input: &T,
    ) -> impl Future<Output = Result<T::Output, ToolCallError>>;
}

impl<E: ListsEffect<CallToolRequest, I>, I> CallToolEnv<I> for Env<Sampled<E>> {
    fn call_tool(&mut self, request: &CallToolRequest) -> impl Future<Output = Result<ToolOutcome, EffectError>> {
        self.effect::<CallToolRequest, I>(request)
    }

    fn call_typed<T: ToolSpec<Input = T> + Plain>(
        &mut self,
        input: &T,
    ) -> impl Future<Output = Result<T::Output, ToolCallError>> {
        let request =
            to_bytes(input).map(|input| CallToolRequest { tool: Str::from_static(T::NAME), revision: None, input });

        async move {
            let request = request.map_err(ToolCallError::Encode)?;
            let outcome = self.call_tool(&request).await.map_err(ToolCallError::Effect)?;

            outcome.into_output::<T::Output>()
        }
    }
}
