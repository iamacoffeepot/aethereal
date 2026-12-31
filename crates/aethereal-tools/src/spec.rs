//! What a tool is, apart from the worker that serves it (ADR-0037): its name, what it does, the input it takes, and
//! what it answers with. Plain data with no actor, so a program that only calls a tool, such as a Bloomery module built
//! for `wasm32-unknown-unknown`, names the tool's own types from the crate that owns it.

use aethereal_data::{Budget, DecodeError, Json, Plain, Schema, SchemaNodes, Str, from_bytes, to_json};
use alloc::vec::Vec;
use core::error::Error;
use core::{fmt, str};

/// How many bytes a tool's output read back from its plain bytes may allocate for each byte it is written in. A value
/// in memory is larger than its bytes by a factor its schema bounds, and an output's schema is any tool's: an element
/// written in one byte, as `None` or an enum's case with no fields, may stand for one of tens of bytes in memory, so
/// the factor is set above what an element of the engine's own outputs reaches.
const OUTPUT_BYTES_PER_WRITTEN: usize = 64;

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

/// What a tool may answer with: any plain value, answered as a value of its schema, or a [`ToolImage`]; and how its
/// caller reads it back from what a call answered.
pub trait ToolOutput: Sized {
    /// How the tool's sheet says it answers.
    fn output() -> Output;

    /// The output a call answered as a value of its schema, its plain bytes `bytes`.
    ///
    /// # Errors
    ///
    /// [`ToolReplyError::Decode`] when the bytes do not read as one in full, and [`ToolReplyError::UnexpectedValue`]
    /// for an output that is an image.
    fn from_value_bytes(bytes: &[u8]) -> Result<Self, ToolReplyError>;

    /// The output a call answered as an image.
    ///
    /// # Errors
    ///
    /// [`ToolReplyError::UnexpectedImage`] for an output that is a value of a schema.
    fn from_image(image: ToolImage) -> Result<Self, ToolReplyError>;
}

/// A plain value, answered as a value of its schema.
impl<T: Plain> ToolOutput for T {
    fn output() -> Output {
        Output::Value(SchemaNodes::of(&T::SHAPE))
    }

    fn from_value_bytes(bytes: &[u8]) -> Result<Self, ToolReplyError> {
        from_bytes::<T>(bytes, &mut Budget::new(bytes.len().saturating_mul(OUTPUT_BYTES_PER_WRITTEN)))
            .map_err(ToolReplyError::Decode)
    }

    fn from_image(_: ToolImage) -> Result<Self, ToolReplyError> {
        Err(ToolReplyError::UnexpectedImage)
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

    fn from_value_bytes(_: &[u8]) -> Result<Self, ToolReplyError> {
        Err(ToolReplyError::UnexpectedValue)
    }

    fn from_image(image: ToolImage) -> Result<Self, ToolReplyError> {
        Ok(image)
    }
}

/// What a tool that calls another's answers when that one answered a value: the value, as JSON of its output schema.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.tools.tool_answer")]
pub struct ToolAnswer {
    pub output: Json,
}

/// What a tool that calls another's answers, as the other did: a value, or an image as it is (ADR-0043).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ToolAnswered {
    Value(ToolAnswer),
    Image(ToolImage),
}

impl ToolOutput for ToolAnswered {
    fn output() -> Output {
        Output::ValueOrImage(SchemaNodes::of(&ToolAnswer::SHAPE))
    }

    fn from_value_bytes(bytes: &[u8]) -> Result<Self, ToolReplyError> {
        ToolAnswer::from_value_bytes(bytes).map(Self::Value)
    }

    fn from_image(image: ToolImage) -> Result<Self, ToolReplyError> {
        Ok(Self::Image(image))
    }
}

/// Why what a call answered is not its tool's output.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolReplyError {
    /// The value's bytes do not read as the output's schema in full.
    Decode(DecodeError),
    /// The call answered an image, and the tool answers a value of a schema.
    UnexpectedImage,
    /// The call answered a value of a schema, and the tool answers an image.
    UnexpectedValue,
}

impl fmt::Display for ToolReplyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Decode(error) => write!(f, "the tool's output does not read: {error}"),
            Self::UnexpectedImage => f.write_str("the tool answered an image where its output is a value"),
            Self::UnexpectedValue => f.write_str("the tool answered a value where its output is an image"),
        }
    }
}

impl Error for ToolReplyError {}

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
    /// JSON text, as its UTF-8 bytes: the call's output, of a worker whose tools are known only as it runs, so no
    /// schema is listed of it.
    Json,
    /// Either JSON text as its UTF-8 bytes or a PNG image with text beside it: for a dynamic tool whose result may
    /// carry media attachments.
    JsonOrImage,
}

impl Output {
    /// The value a call answered as `bytes`, as JSON; what reading and writing it holds is charged to `budget`. None
    /// when the bytes are not a value of this output, as no bytes are of an image's.
    #[must_use]
    pub fn json(&self, bytes: &[u8], budget: &mut Budget) -> Option<Json> {
        match self {
            Self::Value(schema) | Self::ValueOrImage(schema) => {
                to_json(schema, bytes, budget).and_then(|text| Json::parse(text, budget)).ok()
            }
            Self::Json | Self::JsonOrImage => {
                str::from_utf8(bytes).ok().and_then(|text| Json::parse(text, &mut Budget::for_json(text)).ok())
            }
            Self::Image => None,
        }
    }
}

/// What a tool answers that has nothing to tell but that it was done.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.tools.done")]
pub struct Done {}

#[cfg(test)]
mod tests {
    use super::*;
    use aethereal_data::{text, to_bytes};
    use alloc::vec;

    #[test]
    fn a_value_reads_back_whole_and_one_larger_in_memory_than_its_bytes_is_not_refused() {
        // Catches a budget scaled as the journal's types are, which refuses a legitimate output whose elements are
        // written in a byte and held in tens (a list of `None`), or an output of no bytes; and bytes left over read as
        // the output.
        let sparse: Vec<Option<Str>> = vec![None; 256];
        let Ok(bytes) = to_bytes(&sparse) else {
            panic!("a list encodes");
        };

        assert_eq!(<Vec<Option<Str>>>::from_value_bytes(&bytes), Ok(sparse));
        assert_eq!(Done::from_value_bytes(&[]), Ok(Done {}));
        assert!(matches!(Done::from_value_bytes(&[0]), Err(ToolReplyError::Decode(DecodeError::TrailingBytes { .. }))));
    }

    #[test]
    fn a_value_is_not_read_as_an_image_nor_an_image_as_a_value() {
        // Catches a caller handed an image where it reads a value, or the reverse, rather than told the tool answered
        // otherwise than its spec says.
        let image = ToolImage { png: vec![1, 2, 3], text: text!("a frame") };

        assert_eq!(Done::from_image(image.clone()), Err(ToolReplyError::UnexpectedImage));
        assert_eq!(ToolImage::from_value_bytes(&[]), Err(ToolReplyError::UnexpectedValue));
        assert_eq!(ToolImage::from_image(image.clone()), Ok(image));
    }
}
