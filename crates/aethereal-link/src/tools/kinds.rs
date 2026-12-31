//! What the agent writes to the hub's tools, and what it reads back, where the link's own kinds will not do
//! (ADR-0037, ADR-0038): `list_engines` takes and answers the link's own `ListEngines` and `EngineList`, `mint_token`
//! its `MintToken` and `Minted`, `spawn_engine` its `SpawnEngine`, `terminate_engine` its `TerminateEngine`, and
//! `place_modules` its `PlaceModules` (ADR-0040).

use crate::{PlaceModules, SpawnEngine};
use aethereal_data::{FilePath, Json, Plain, Schema, SchemaNodes, Str};
use aethereal_tools::{Output, ToolImage, ToolOutput, ToolReplyError, ToolSpec};

/// Which of an engine's tools `describe_engine` shows, and how much of each.
#[derive(Debug, Clone, PartialEq, Eq, Plain, ToolSpec)]
#[kind(name = "aether.link.describe_tools")]
#[tool(
    name = "describe_engine",
    output = EngineDescription,
    doc = "Describes an engine's tools. Ask with `\"show\": \"Names\"` first, or leave `show` out, for every \
           tool's name and the first sentence of what it does; then with `\"show\": {\"Sheets\": [...]}`, naming \
           the tools you will call, for each one's full description and its input and output as JSON Schema. A \
           name the engine has no tool of is refused, and so is an engine a session neither started nor was \
           granted.",
)]
pub struct DescribeTools {
    /// The engine to describe, by its id.
    #[flag(position)]
    pub engine: u32,
    /// `names`, for every tool by its name and what it does; or `sheets:<tools>`, for the full sheets of
    /// the tools named: none for `names`.
    #[flag(short = 's')]
    pub show: Option<ToolsShown>,
}

/// What `describe_engine` shows of an engine's tools.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.link.tools_shown")]
pub enum ToolsShown {
    /// Every tool, by its name and the first sentence of its description.
    Names,
    /// The full sheets of the tools named, each of which the engine must have.
    Sheets(Vec<Str>),
}

/// An engine's tools, as it last sent them, written for the agent as `describe_engine` was asked to show them.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.link.engine_description")]
pub struct EngineDescription {
    pub tools: DescribedTools,
}

/// An engine's tools as `describe_engine` shows them: each by its name, or the sheets asked for in full.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.link.described_tools")]
pub enum DescribedTools {
    /// Every tool, by its name and the first sentence of its description.
    Names(Vec<ToolSummary>),
    /// The sheets asked for, in the order the engine lists them.
    Sheets(Vec<JsonSheet>),
}

/// A tool as `describe_engine` lists it by name: its name and the first sentence of its description, without its
/// schemas.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.link.tool_summary")]
pub struct ToolSummary {
    pub name: Str,
    pub description: Str,
}

/// A tool's sheet with its input and output written as JSON Schema: a `ToolSheet`'s schemas have no JSON form of
/// their own.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.link.json_sheet")]
pub struct JsonSheet {
    pub name: Str,
    pub description: Str,
    pub input: Json,
    pub output: Json,
}

/// A call of an engine's tool: the engine, its tool, and the tool's input as JSON of its input schema.
#[derive(Debug, Clone, PartialEq, Eq, Plain, ToolSpec)]
#[kind(name = "aether.link.engine_call")]
#[tool(
    name = "call_tool",
    output = EngineAnswered,
    doc = "Calls an engine's tool and answers its output. The input is of the tool's input schema, and the \
           answer is its output, or the image and text it answers when its output is `\"image\"`. Describe the \
           engine again when a call is refused because its tools changed. A session may call only the engines \
           it started or was granted access to.",
)]
pub struct EngineCall {
    /// The engine, by its id.
    #[flag(position)]
    pub engine: u32,
    /// The tool to call.
    #[flag(position)]
    pub tool: Str,
    /// The tool's input, as JSON of its input schema.
    #[flag(position)]
    pub input: Json,
}

/// What an engine's tool answered, as JSON of its output schema.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.link.engine_answer")]
pub struct EngineAnswer {
    pub output: Json,
}

/// What `call_tool` answers, as the engine's tool did: a value, or an image as it is (ADR-0043).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EngineAnswered {
    Value(EngineAnswer),
    Image(ToolImage),
}

impl ToolOutput for EngineAnswered {
    fn output() -> Output {
        Output::ValueOrImage(SchemaNodes::of(&EngineAnswer::SHAPE))
    }

    fn from_value_bytes(bytes: &[u8]) -> Result<Self, ToolReplyError> {
        EngineAnswer::from_value_bytes(bytes).map(Self::Value)
    }

    fn from_image(image: ToolImage) -> Result<Self, ToolReplyError> {
        Ok(Self::Image(image))
    }
}

/// An engine the hub spawned, linked: its id, as `list_engines` shows it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.link.spawned_engine")]
pub struct SpawnedEngine {
    pub engine: u32,
}

/// Written here, as its output is the tools' own.
impl ToolSpec for SpawnEngine {
    const NAME: &'static str = "spawn_engine";
    const DOC: &'static str = "Spawns an engine from a binary checked into the store. The binary is named by a name or by \
        its 64-digit hash, and the engine is started with `args` (none when left out) and then the arguments \
        that link it to this hub. Answers the engine's id once it has linked; refused if nothing is stored \
        by that binary, the hub would not start it, it exited before linking (with its exit status and the \
        head and tail of its stderr, bounded), or it did not link in time, when it is stopped.";
    type Input = Self;
    type Output = SpawnedEngine;
}

/// The paths `place_modules` placed in the engine's `Code`, each `<hash>.wasm` in the order asked, ready to pass to
/// the engine's own `publish`.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.link.placed_modules")]
pub struct PlacedModules {
    pub paths: Vec<FilePath>,
}

/// Written here, as its output is the tools' own.
impl ToolSpec for PlaceModules {
    const NAME: &'static str = "place_modules";
    const DOC: &'static str = "Places guest modules checked into the store in the `Code` of an engine this hub spawned, \
        each as `<hash>.wasm`, so the engine's own `publish` can take the returned paths directly. Each module is a \
        stored binary, by a name or its 64-digit hash. Answers the paths placed in `Code`, in the order \
        asked. Refused, placing nothing, for a module not stored or an engine the hub did not spawn, and \
        when a session neither started nor was granted it.";
    type Input = Self;
    type Output = PlacedModules;
}
