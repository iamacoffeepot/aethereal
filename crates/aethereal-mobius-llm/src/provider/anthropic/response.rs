//! What the host answered, as a turn's result: a `200`'s message read into the transcript's blocks, its stop reason,
//! and its usage normalized; an error status classed as the session takes it (ADR-0069, §3, §9).

use super::ANTHROPIC_TAG;
use super::error::{ApiError, retry_after_millis, unanswered};
use super::wire::budget_for;
use crate::{ContentBlock, LlmTurnResult, Message, Role, StopReason, TokenUsage, ToolName};
use aethereal_data::{Json, JsonTree, JsonValue, Str, read_json};
use aethereal_mobius_effects::https::{HttpsOutcome, HttpsReply};
use aethereal_mobius_program::FaultError;
use alloc::format;
use core::{fmt, str};

/// What `outcome` comes to.
///
/// A `200` is the model's message. `408`, `429`, and every `5xx` (the API's `529` overload among them) may pass, after
/// the time the response's headers ask. A `400` or `413` saying the prompt is too long is an overflow of the context
/// window; every other `4xx` is a lasting refusal.
///
/// # Errors
///
/// A `200` that is not a message, a status the API never answers a message with (a redirect, `204`), and a request the
/// host would not write: none a retry would mend.
pub fn read(outcome: HttpsOutcome) -> Result<LlmTurnResult, FaultError> {
    let reply = match outcome {
        HttpsOutcome::Ok(reply) => reply,
        HttpsOutcome::Err(error) => return unanswered(&error),
    };

    let HttpsReply { status, headers, body } = reply;
    if status == 200 {
        return message(&body);
    }

    let error = ApiError::read(&body);
    let detail = error.detail(status);
    let result = match status {
        408 | 429 | 500..=599 => {
            LlmTurnResult::RateLimited { retry_after_millis: retry_after_millis(&headers), detail }
        }
        400 | 413 if error.is_context_overflow() => LlmTurnResult::ContextLengthExceeded { detail },
        400..=499 => LlmTurnResult::Rejected { status_code: status, detail },
        _ => return Err(FaultError::new(format!("the Messages API answered with status {status}"))),
    };

    Ok(result)
}

/// The fault of a `200` whose body is not a message, saying why.
fn malformed(why: impl fmt::Display) -> FaultError {
    FaultError::new(format!("the Messages API answered with what is not a message: {why}"))
}

/// The model's turn a `200`'s `body` states: its message, its stop reason, and its usage.
///
/// # Errors
///
/// A body that is not a message: not JSON, with no `content` array, a block with no `type`, a tool's call with no
/// identifier, name, or object of arguments, or a stop reason missing or unknown.
pub fn message(body: &[u8]) -> Result<LlmTurnResult, FaultError> {
    let text = str::from_utf8(body).map_err(|_| malformed("it is not UTF-8"))?;
    let tree = read_json(text, &mut budget_for(text)).map_err(malformed)?;
    let root = tree.root();
    if !matches!(root, JsonValue::Object(_)) {
        return Err(malformed("it is not an object"));
    }

    let Some(JsonValue::Array(blocks)) = member(&tree, root, "content") else {
        return Err(malformed("it has no `content` array"));
    };
    let content = tree.elements(*blocks).iter().map(|block| content_block(&tree, block)).collect::<Result<_, _>>()?;
    let Some(JsonValue::String(reason)) = member(&tree, root, "stop_reason") else {
        return Err(malformed("it has no stop reason"));
    };
    let stop_reason = stop_reason(reason)?;
    let usage = match member(&tree, root, "usage") {
        Some(usage @ JsonValue::Object(_)) => Some(TokenUsage {
            uncached_input_tokens: count(&tree, usage, "input_tokens")?,
            cache_read_input_tokens: count(&tree, usage, "cache_read_input_tokens")?,
            cache_creation_input_tokens: count(&tree, usage, "cache_creation_input_tokens")?,
            output_tokens: count(&tree, usage, "output_tokens")?,
            thinking_tokens: 0,
        }),
        Some(JsonValue::Null) | None => None,
        Some(_) => return Err(malformed("its usage is not an object")),
    };
    let assistant_message = Message { role: Role::Assistant, content };

    Ok(LlmTurnResult::Completed { assistant_message, stop_reason, usage })
}

/// The stop reason the API names `reason`: a server tool's turn paused ends the turn, as the session asks again with
/// a new prompt, and a full context window is out of tokens.
fn stop_reason(reason: &str) -> Result<StopReason, FaultError> {
    match reason {
        "end_turn" | "stop_sequence" | "pause_turn" => Ok(StopReason::EndTurn),
        "tool_use" => Ok(StopReason::ToolUse),
        "max_tokens" | "model_context_window_exceeded" => Ok(StopReason::MaxTokens),
        "refusal" => Ok(StopReason::Refusal),
        _ => Err(malformed(format_args!("its stop reason {reason:?} is unknown"))),
    }
}

/// The member `name` of `object`, a part of `tree`: none when it is missing or `object` is no object.
fn member<'tree, 'json>(
    tree: &'tree JsonTree<'json>,
    object: &JsonValue<'json>,
    name: &str,
) -> Option<&'tree JsonValue<'json>> {
    let JsonValue::Object(members) = object else {
        return None;
    };

    tree.member(*members, name)
}

/// The string member `name` of `object`, a part of `tree`: none when it is missing or not a string.
fn string<'tree, 'json>(tree: &'tree JsonTree<'json>, object: &JsonValue<'json>, name: &str) -> Option<&'tree str> {
    match member(tree, object, name) {
        Some(JsonValue::String(text)) => Some(text.as_str()),
        _ => None,
    }
}

/// The block of the transcript the API's content block `block` is.
///
/// Text, reasoning, and a tool's call are read into their own blocks; any other (redacted reasoning, a server tool's
/// call or result, a block the API adds later) is kept whole as an opaque block of [`ANTHROPIC_TAG`], to be echoed
/// back as it was written.
fn content_block(tree: &JsonTree<'_>, block: &JsonValue<'_>) -> Result<ContentBlock, FaultError> {
    let Some(kind) = string(tree, block, "type") else {
        return Err(malformed("a content block has no type"));
    };

    let read = match kind {
        "text" => {
            let text = string(tree, block, "text").ok_or_else(|| malformed("a text block has no text"))?;
            ContentBlock::Text(Str::copy_str(text))
        }
        "thinking" => {
            let text = string(tree, block, "thinking").ok_or_else(|| malformed("a thinking block has no thinking"))?;
            let signature = string(tree, block, "signature").map(Str::copy_str);
            ContentBlock::Thinking { text: Str::copy_str(text), signature, tag: Str::from_static(ANTHROPIC_TAG) }
        }
        "tool_use" => {
            let id = string(tree, block, "id").ok_or_else(|| malformed("a tool's call has no id"))?;
            let name = string(tree, block, "name").ok_or_else(|| malformed("a tool's call has no name"))?;
            let name =
                ToolName::parse(name).map_err(|error| malformed(format_args!("a tool's name {name:?}: {error}")))?;
            let Some(input @ JsonValue::Object(_)) = member(tree, block, "input") else {
                return Err(malformed("a tool's call has no object of arguments"));
            };
            ContentBlock::ToolUse { id: Str::copy_str(id), name, input: Json::of_value(tree, input) }
        }
        _ => ContentBlock::Opaque { tag: Str::from_static(ANTHROPIC_TAG), data: Json::of_value(tree, block) },
    };

    Ok(read)
}

/// The count of tokens the usage object `usage` names `name`: none counted when it is missing or `null`.
fn count(tree: &JsonTree<'_>, usage: &JsonValue<'_>, name: &str) -> Result<u64, FaultError> {
    match member(tree, usage, name) {
        None | Some(JsonValue::Null) => Ok(0),
        Some(JsonValue::Number(digits)) => {
            digits.parse().map_err(|_| malformed(format_args!("its count {name} is {digits}, not a count")))
        }
        Some(_) => Err(malformed(format_args!("its count {name} is not a number"))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use aethereal_data::{Budget, text};
    use aethereal_mobius_effects::https::{HttpsError, HttpsHeader};
    use alloc::vec::Vec;

    /// The outcome of a response of `status` with `headers` and `body`.
    fn reply(status: u16, headers: &[(&'static str, &'static str)], body: &str) -> HttpsOutcome {
        let headers = headers
            .iter()
            .map(|(name, value)| HttpsHeader::new(Str::from_static(name), Str::from_static(value)))
            .collect();
        HttpsOutcome::Ok(HttpsReply { status, headers, body: body.as_bytes().to_vec() })
    }

    /// The JSON `text`.
    fn json(text: &str) -> Json {
        let Ok(json) = Json::parse(text, &mut Budget::new(1 << 12)) else {
            panic!("{text} is JSON");
        };
        json
    }

    /// The message a `200` of `body` reads as: its blocks, stop reason, and usage.
    fn completed(body: &str) -> (Vec<ContentBlock>, StopReason, Option<TokenUsage>) {
        let read = read(reply(200, &[], body));
        let Ok(LlmTurnResult::Completed { assistant_message, stop_reason, usage }) = read else {
            panic!("the body is a message, not {read:?}");
        };
        assert_eq!(assistant_message.role, Role::Assistant);
        (assistant_message.content, stop_reason, usage)
    }

    #[test]
    fn a_message_reads_into_the_transcript_blocks() {
        // Catches reasoning read without its signature or tag, so it cannot be echoed back; a tool's arguments
        // re-encoded as a string; redacted reasoning or a block the API adds later dropped rather than kept whole; and
        // usage counted with cache reads or writes left out.
        let body = r#"{
            "id": "msg_1", "type": "message", "role": "assistant", "model": "m",
            "content": [
                {"type": "thinking", "thinking": "plan", "signature": "c2ln"},
                {"type": "redacted_thinking", "data": "opaque=="},
                {"type": "text", "text": "Reading."},
                {"type": "tool_use", "id": "toolu_1", "name": "read_file", "input": {"path": "a.txt"}}
            ],
            "stop_reason": "tool_use", "stop_sequence": null,
            "usage": {"input_tokens": 12, "cache_read_input_tokens": 300, "cache_creation_input_tokens": 50,
                      "output_tokens": 7}
        }"#;
        let (content, stop_reason, usage) = completed(body);
        let Ok(name) = ToolName::parse("read_file") else {
            panic!("the name conforms");
        };
        assert_eq!(
            content,
            [
                ContentBlock::Thinking {
                    text: text!("plan"),
                    signature: Some(text!("c2ln")),
                    tag: Str::from_static(ANTHROPIC_TAG),
                },
                ContentBlock::Opaque {
                    tag: Str::from_static(ANTHROPIC_TAG),
                    data: json(r#"{"data":"opaque==","type":"redacted_thinking"}"#),
                },
                ContentBlock::Text(text!("Reading.")),
                ContentBlock::ToolUse { id: text!("toolu_1"), name, input: json(r#"{"path":"a.txt"}"#) },
            ]
        );
        assert_eq!(stop_reason, StopReason::ToolUse);
        assert_eq!(
            usage,
            Some(TokenUsage {
                uncached_input_tokens: 12,
                cache_read_input_tokens: 300,
                cache_creation_input_tokens: 50,
                output_tokens: 7,
                thinking_tokens: 0,
            })
        );
    }

    #[test]
    fn every_stop_reason_maps_and_missing_cache_counts_are_none() {
        // Catches a stop reason the API documents taken as unknown, a pause or a full context window ending the
        // session as a fault, and cache counts the API leaves out or writes `null` refused.
        for (reason, mapped) in [
            ("end_turn", StopReason::EndTurn),
            ("stop_sequence", StopReason::EndTurn),
            ("pause_turn", StopReason::EndTurn),
            ("tool_use", StopReason::ToolUse),
            ("max_tokens", StopReason::MaxTokens),
            ("model_context_window_exceeded", StopReason::MaxTokens),
            ("refusal", StopReason::Refusal),
        ] {
            let body = alloc::format!(
                r#"{{"content":[],"stop_reason":"{reason}","usage":{{"input_tokens":1,"output_tokens":2,"cache_read_input_tokens":null}}}}"#
            );
            let (_, stop_reason, usage) = completed(&body);
            assert_eq!(stop_reason, mapped, "{reason}");
            let expected = TokenUsage { uncached_input_tokens: 1, output_tokens: 2, ..TokenUsage::default() };
            assert_eq!(usage, Some(expected));
        }
        assert_eq!(completed(r#"{"content":[],"stop_reason":"end_turn"}"#).2, None);
    }

    #[test]
    fn a_body_that_is_not_a_message_is_a_fault() {
        // Catches a malformed `200` taken as an empty answer, which would end the turn as if the model had spoken, and
        // a call with a name no tool could have or arguments that are not an object passed on to the session.
        for body in [
            "not json",
            "[]",
            r#"{"stop_reason":"end_turn"}"#,
            r#"{"content":[],"stop_reason":"thinking_hard"}"#,
            r#"{"content":[]}"#,
            r#"{"content":[{"text":"no type"}],"stop_reason":"end_turn"}"#,
            r#"{"content":[{"type":"text"}],"stop_reason":"end_turn"}"#,
            r#"{"content":[{"type":"tool_use","id":"t","name":"bad name","input":{}}],"stop_reason":"tool_use"}"#,
            r#"{"content":[{"type":"tool_use","id":"t","name":"read","input":"{}"}],"stop_reason":"tool_use"}"#,
            r#"{"content":[],"stop_reason":"end_turn","usage":{"input_tokens":-1}}"#,
            r#"{"content":[],"stop_reason":"end_turn","usage":7}"#,
        ] {
            assert!(read(reply(200, &[], body)).is_err(), "{body}");
        }
    }

    #[test]
    fn error_statuses_are_classed_as_the_session_takes_them() {
        // Catches an overload or a server error ending the session, a rate limit's wait lost, an overlong prompt
        // taken as a lasting refusal rather than compacted, a bad key retried forever, and a redirect taken as anything
        // but a fault.
        let error = |kind: &str, message: &str| {
            alloc::format!(r#"{{"type":"error","error":{{"type":"{kind}","message":"{message}"}}}}"#)
        };
        let limited = read(reply(429, &[("retry-after", "3")], &error("rate_limit_error", "slow down")));
        assert_eq!(
            limited,
            Ok(LlmTurnResult::RateLimited {
                retry_after_millis: Some(3000),
                detail: text!("429 rate_limit_error: slow down"),
            })
        );
        for status in [408, 500, 502, 529] {
            let passing = read(reply(status, &[], "busy"));
            assert!(matches!(passing, Ok(LlmTurnResult::RateLimited { retry_after_millis: None, .. })), "{status}");
        }

        let long = error("invalid_request_error", "prompt is too long: 250000 tokens > 200000 maximum");
        assert!(matches!(read(reply(400, &[], &long)), Ok(LlmTurnResult::ContextLengthExceeded { .. })));
        let large = error("request_too_large", "Request exceeds the maximum allowed number of bytes.");
        assert!(matches!(read(reply(413, &[], &large)), Ok(LlmTurnResult::ContextLengthExceeded { .. })));
        let bad = error("invalid_request_error", "messages: roles must alternate");
        assert!(matches!(read(reply(400, &[], &bad)), Ok(LlmTurnResult::Rejected { status_code: 400, .. })));
        for status in [401, 403, 404] {
            let refused = read(reply(status, &[], &error("authentication_error", "invalid x-api-key")));
            assert!(matches!(refused, Ok(LlmTurnResult::Rejected { status_code, .. }) if status_code == status));
        }

        for status in [101, 204, 302] {
            assert!(read(reply(status, &[], "")).is_err(), "{status}");
        }
        let unreached = read(HttpsOutcome::Err(HttpsError::Unreached { detail: text!("no route") }));
        assert!(matches!(unreached, Ok(LlmTurnResult::RateLimited { .. })));
    }
}
