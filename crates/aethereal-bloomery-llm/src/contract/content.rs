//! The transcript: messages, their content blocks, and media attachments (ADR-0069, §3).

use crate::ToolName;
use aethereal_bloomery_journal::{Blob, Ref};
use aethereal_data::{Json, Plain, Str};
use alloc::vec::Vec;

/// Who said a message.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.llm.role")]
pub enum Role {
    /// The user, and the results of the tools the assistant called.
    User,
    /// The model.
    Assistant,
}

/// The media types a binary [`Blob`] attachment may be.
///
/// New variants may be appended later; records already kept stay readable under their stored kind schema and id
/// (ADR-0006, ADR-0063).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.llm.media_type")]
pub enum MediaType {
    /// `image/png`.
    ImagePng,
    /// `image/jpeg`.
    ImageJpeg,
    /// `image/webp`.
    ImageWebp,
    /// `image/gif`.
    ImageGif,
    /// `application/pdf`.
    ApplicationPdf,
    /// `audio/wav`.
    AudioWav,
    /// `audio/mpeg`.
    AudioMp3,
    /// `audio/ogg`.
    AudioOgg,
    /// `video/mp4`.
    VideoMp4,
    /// `video/webm`.
    VideoWebm,
}

impl MediaType {
    /// Its MIME type, as a provider's API names it.
    #[must_use]
    pub const fn mime_str(&self) -> &'static str {
        match self {
            Self::ImagePng => "image/png",
            Self::ImageJpeg => "image/jpeg",
            Self::ImageWebp => "image/webp",
            Self::ImageGif => "image/gif",
            Self::ApplicationPdf => "application/pdf",
            Self::AudioWav => "audio/wav",
            Self::AudioMp3 => "audio/mpeg",
            Self::AudioOgg => "audio/ogg",
            Self::VideoMp4 => "video/mp4",
            Self::VideoWebm => "video/webm",
        }
    }
}

/// A binary media attachment (an image, audio, a PDF, video), kept once as a [`Blob`] in the journal rather than
/// written into the transcript as Base64: a message holding one cites the blob, so the journal checks it is kept.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.llm.media_ref")]
pub struct MediaRef {
    /// What the bytes are.
    pub media_type: MediaType,
    /// The bytes.
    pub data: Ref<Blob>,
}

/// A tool result that pairs text for the model with binary media attachments kept as [`Blob`]s in the journal
/// (ADR-0069, §4).
///
/// When an unbound tool program produces `MediaResult`, `decode_tool_result` surfaces `text` as the tool result's
/// content (truncated to `max_tool_result_bytes`) and preserves `attachments` in `ToolCallSettled`, so direct LLM
/// providers send the media blocks natively and ACP/MCP sessions answer with image content.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.llm.media_result")]
pub struct MediaResult {
    /// Text beside the media, as the model reads it.
    pub text: Str,
    /// Media the tool made, each kept once as a [`Blob`] in the journal.
    pub attachments: Vec<MediaRef>,
}

/// One block of a message's content.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.llm.content_block")]
pub enum ContentBlock {
    /// Text.
    Text(Str),
    /// A binary media attachment, fetched and Base64-encoded only at the provider's HTTPS edge.
    Media(MediaRef),
    /// A readable reasoning block, with the provider's signature echoed back verbatim on the next turns of a tool loop.
    Thinking {
        /// The reasoning, as the model wrote it.
        text: Str,
        /// The provider's signature over it, when it gave one.
        signature: Option<Str>,
        /// The provider's name for the block, so another provider ignores it.
        tag: Str,
    },
    /// A call the model made to a tool.
    ToolUse {
        /// The provider's identifier for the call, which its result names.
        id: Str,
        /// The tool called.
        name: ToolName,
        /// The arguments, a JSON object.
        input: Json,
    },
    /// The result of a tool call.
    ToolResult {
        /// The call's identifier.
        tool_use_id: Str,
        /// What the tool made, as the model reads it.
        content: Str,
        /// Media the tool made.
        attachments: Vec<MediaRef>,
        /// Whether the call failed.
        is_error: bool,
    },
    /// A block the provider alone reads (redacted reasoning, encrypted reasoning, a vendor's future block), kept
    /// untouched and echoed back; a provider ignores one whose `tag` it does not know.
    Opaque {
        /// The provider's name for the block.
        tag: Str,
        /// The block, as the provider wrote it.
        data: Json,
    },
}

/// One message of the transcript.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.llm.message")]
pub struct Message {
    /// Who said it.
    pub role: Role,
    /// What was said, in order.
    pub content: Vec<ContentBlock>,
}
