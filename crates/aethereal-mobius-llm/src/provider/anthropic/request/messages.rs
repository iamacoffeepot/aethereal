//! The transcript as the Messages API reads it: each message's role and its blocks, media in Base64, reasoning and
//! opaque blocks echoed back only to the provider that wrote them.

use super::super::error::Unsendable;
use super::super::media::{Media, block_type};
use super::super::wire::List;
use crate::provider::anthropic::ANTHROPIC_TAG;
use crate::{ContentBlock, MediaRef, Message, Role};
use aethereal_data::base64;
use alloc::string::String;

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

/// Writes `messages` onto `out` as the API's array, the block at `breakpoint` holding `cache_control`. A message none
/// of whose blocks is sent is left out, as the API refuses a message of no content.
pub fn write(
    messages: &[Message],
    breakpoint: Option<((usize, usize), &str)>,
    media: &Media,
    out: &mut String,
) -> Result<(), Unsendable> {
    let mut array = List::array(out);
    for (at, message) in messages.iter().enumerate() {
        if !message.content.iter().any(is_sent) {
            continue;
        }

        let role = match message.role {
            Role::User => "user",
            Role::Assistant => "assistant",
        };
        let mut object = List::object(array.element());
        object.string("role", role);
        let mut content = List::array(object.member("content"));
        for (place, block) in message.content.iter().enumerate().filter(|(_, block)| is_sent(block)) {
            let cache_control = breakpoint.filter(|(point, _)| *point == (at, place)).map(|(_, control)| control);
            write_block(block, cache_control, media, content.element())?;
        }
        content.close();
        object.close();
    }
    array.close();

    Ok(())
}

/// Writes `block`, holding `cache_control` when it is the breakpoint.
fn write_block(
    block: &ContentBlock,
    cache_control: Option<&str>,
    media: &Media,
    out: &mut String,
) -> Result<(), Unsendable> {
    if let ContentBlock::Opaque { data, .. } = block {
        out.push_str(data.as_str());
        return Ok(());
    }

    let mut object = List::object(out);
    match block {
        ContentBlock::Text(text) => {
            object.string("type", "text");
            object.string("text", text);
        }
        ContentBlock::Media(attachment) => write_media(*attachment, media, &mut object)?,
        ContentBlock::Thinking { text, signature, .. } => {
            object.string("type", "thinking");
            object.string("thinking", text);
            object.string("signature", signature.as_deref().unwrap_or_default());
        }
        ContentBlock::ToolUse { id, name, input } => {
            object.string("type", "tool_use");
            object.string("id", id);
            object.string("name", name);
            object.raw("input", input.as_str());
        }
        ContentBlock::ToolResult { tool_use_id, content, attachments, is_error } => {
            object.string("type", "tool_result");
            object.string("tool_use_id", tool_use_id);
            if attachments.is_empty() {
                object.string("content", content);
            } else {
                let mut blocks = List::array(object.member("content"));
                if !content.is_empty() {
                    let mut text = List::object(blocks.element());
                    text.string("type", "text");
                    text.string("text", content);
                    text.close();
                }
                for attachment in attachments {
                    let mut block = List::object(blocks.element());
                    write_media(*attachment, media, &mut block)?;
                    block.close();
                }
                blocks.close();
            }
            if *is_error {
                object.raw("is_error", "true");
            }
        }
        ContentBlock::Opaque { .. } => {}
    }
    if let Some(control) = cache_control {
        object.raw("cache_control", control);
    }
    object.close();

    Ok(())
}

/// Writes the members of a media block: its type, and its bytes as a Base64 source.
fn write_media(attachment: MediaRef, media: &Media, object: &mut List<'_>) -> Result<(), Unsendable> {
    object.string("type", block_type(attachment.media_type)?);
    let mut source = List::object(object.member("source"));
    source.string("type", "base64");
    source.string("media_type", attachment.media_type.mime_str());
    let bytes = media.bytes(attachment.data)?;
    let data = source.member("data");
    // Base64's alphabet holds nothing JSON escapes, so the bytes are encoded straight into the body between quotes.
    data.push('"');
    base64::encode(bytes, data);
    data.push('"');
    source.close();

    Ok(())
}
