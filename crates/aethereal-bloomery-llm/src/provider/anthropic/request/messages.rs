//! The transcript as the Messages API reads it: each message's role and its blocks, media in Base64, reasoning and
//! opaque blocks echoed back only to the provider that wrote them.

use super::super::error::Unsendable;
use super::super::media::{Media, block_type};
use crate::provider::anthropic::ANTHROPIC_TAG;
use crate::{ContentBlock, MediaRef, Message, Role};
use aethereal_data::{JsonArray, JsonObject};

/// Where a turn's last cache breakpoint goes: the last block of the last user message that can hold one, a text, a
/// media, or a tool's result, so the transcript up to the newest prompt is cached for the next turn.
pub fn breakpoint(messages: &[Message]) -> Option<(usize, usize)> {
    let (at, message) = messages.iter().enumerate().rev().find(|(_, message)| message.role == Role::User)?;
    let block = message.content.iter().rposition(is_cacheable)?;

    Some((at, block))
}

/// Whether `block` can hold a cache breakpoint.
const fn is_cacheable(block: &ContentBlock) -> bool {
    matches!(block, ContentBlock::Text(_) | ContentBlock::Media(_) | ContentBlock::ToolResult { .. })
}

/// Whether `block` is sent: every block but reasoning and opaque blocks another provider wrote, and reasoning with no
/// signature, which the API would refuse.
fn is_sent(block: &ContentBlock) -> bool {
    match block {
        ContentBlock::Thinking { signature, tag, .. } => signature.is_some() && tag.as_str() == ANTHROPIC_TAG,
        ContentBlock::Opaque { tag, .. } => tag.as_str() == ANTHROPIC_TAG,
        _ => true,
    }
}

/// Writes `messages` onto `array` as the API's array, the block at `breakpoint` holding `cache_control`. A message
/// none of whose blocks is sent is left out, as the API refuses a message of no content.
pub fn write(
    messages: &[Message],
    breakpoint: Option<((usize, usize), &str)>,
    media: &Media,
    array: &mut JsonArray<'_>,
) -> Result<(), Unsendable> {
    for (at, message) in messages.iter().enumerate() {
        if !message.content.iter().any(is_sent) {
            continue;
        }

        let role = match message.role {
            Role::User => "user",
            Role::Assistant => "assistant",
        };
        array.try_object(|object| {
            object.text("role", role).try_array("content", |content| {
                for (place, block) in message.content.iter().enumerate().filter(|(_, block)| is_sent(block)) {
                    let cache_control =
                        breakpoint.filter(|(point, _)| *point == (at, place)).map(|(_, control)| control);
                    write_block(block, cache_control, media, content)?;
                }
                Ok(())
            })?;
            Ok(())
        })?;
    }

    Ok(())
}

/// Writes `block` onto `content`, holding `cache_control` when it is the breakpoint.
fn write_block(
    block: &ContentBlock,
    cache_control: Option<&str>,
    media: &Media,
    content: &mut JsonArray<'_>,
) -> Result<(), Unsendable> {
    if let ContentBlock::Opaque { data, .. } = block {
        content.json(data);
        return Ok(());
    }

    content.try_object(|object| {
        match block {
            ContentBlock::Text(text) => {
                object.text("type", "text").text("text", text);
            }
            ContentBlock::Media(attachment) => write_media(*attachment, media, object)?,
            ContentBlock::Thinking { text, signature, .. } => {
                object
                    .text("type", "thinking")
                    .text("thinking", text)
                    .text("signature", signature.as_deref().unwrap_or_default());
            }
            ContentBlock::ToolUse { id, name, input } => {
                object.text("type", "tool_use").text("id", id).text("name", name).json("input", input);
            }
            ContentBlock::ToolResult { tool_use_id, content, attachments, is_error } => {
                object.text("type", "tool_result").text("tool_use_id", tool_use_id);
                if attachments.is_empty() {
                    object.text("content", content);
                } else {
                    object.try_array("content", |blocks| {
                        if !content.is_empty() {
                            blocks.object(|text| {
                                text.text("type", "text").text("text", content);
                            });
                        }
                        for attachment in attachments {
                            blocks.try_object(|block| write_media(*attachment, media, block))?;
                        }
                        Ok(())
                    })?;
                }
                if *is_error {
                    object.boolean("is_error", true);
                }
            }
            ContentBlock::Opaque { .. } => {}
        }
        if let Some(control) = cache_control {
            object.raw("cache_control", control);
        }
        Ok(())
    })?;

    Ok(())
}

/// Writes the members of a media block: its type, and its bytes as a Base64 source.
fn write_media(attachment: MediaRef, media: &Media, object: &mut JsonObject<'_>) -> Result<(), Unsendable> {
    let kind = block_type(attachment.media_type)?;
    let bytes = media.bytes(attachment.data)?;
    object.text("type", kind).object("source", |source| {
        source.text("type", "base64").text("media_type", attachment.media_type.mime_str()).base64("data", bytes);
    });

    Ok(())
}
