//! What a tool is, apart from the worker that serves it (ADR-0037): its name, what it does, the input it takes, and
//! what it answers with. Plain data with no actor, so a program that only calls a tool, such as a Mobius module built
//! for `wasm32-unknown-unknown`, names the tool's own types from the crate that owns it.

use aethereal_data::{Plain, SchemaNodes, Str};
use alloc::vec::Vec;

/// One tool, as its caller and its worker both name it: the single place its name and description are written.
///
/// It is implemented by the tool's input type, so `<PinScreen as ToolSpec>::NAME` names the tool `PinScreen` asks
/// for. A worker builds its sheet from it with `ToolSheet::of_spec`, or `ToolSheet::json_spec` for an input typed as
/// one JSON word, and answers a call whose tool is [`ToolSpec::NAME`].
pub trait ToolSpec {
    /// The tool's name, as a call names it.
    const NAME: &'static str;
    /// What the tool does, for the agent to read.
    const DOC: &'static str;
    /// What a call of it takes.
    type Input: Plain;
    /// What it answers with: a plain value, or a [`ToolImage`].
    type Output: ToolOutput;
}

/// What a tool may answer with: any plain value, answered as a value of its schema, or a [`ToolImage`].
pub trait ToolOutput {
    /// How the tool's sheet says it answers.
    fn output() -> Output;
}

/// A plain value, answered as a value of its schema.
impl<T: Plain> ToolOutput for T {
    fn output() -> Output {
        Output::Value(SchemaNodes::of(&T::SHAPE))
    }
}

/// What a tool answering with an image answers (ADR-0043): a PNG, and `text` for the agent to read beside it, what it
/// cannot read off the pixels.
///
/// It is not plain data: it crosses as a call's image, its PNG in a blob, never as a value of a schema.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolImage {
    pub png: Vec<u8>,
    pub text: Str,
}

/// An image, answered as an image.
impl ToolOutput for ToolImage {
    fn output() -> Output {
        Output::Image
    }
}

/// What a tool answers with (ADR-0043).
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.tools.output")]
pub enum Output {
    /// A value of the schema: the call's output.
    Value(SchemaNodes),
    /// An image: the call's PNG, with text beside it.
    Image,
    /// Either: a value of the schema or an image, as the hub's `call_tool` answers what an engine's tool answered.
    ValueOrImage(SchemaNodes),
}

/// What a tool answers that has nothing to tell but that it was done.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.tools.done")]
pub struct Done {}
