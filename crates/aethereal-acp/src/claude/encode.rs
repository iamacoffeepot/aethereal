//! Outgoing Claude CLI `stream-json` NDJSON frame builders (ADR-0070).

use crate::protocol::PromptContent;
use aethereal_data::{Json, JsonObject, Str};

/// Encodes a `control_request` with `subtype: "initialize"`.
#[must_use]
pub fn control_initialize(request_id: &str) -> Str {
    control_request(request_id, |request| {
        request.text("subtype", "initialize");
    })
}

/// Encodes a `control_request` with `subtype: "set_model"`.
#[must_use]
pub fn control_set_model(request_id: &str, model: &str) -> Str {
    control_request(request_id, |request| {
        request.text("subtype", "set_model").text("model", model);
    })
}

/// Encodes a `control_request` with `subtype: "set_permission_mode"`.
#[must_use]
pub fn control_set_permission_mode(request_id: &str, mode: &str) -> Str {
    control_request(request_id, |request| {
        request.text("subtype", "set_permission_mode").text("mode", mode);
    })
}

/// Encodes a `control_request` with `subtype: "set_max_thinking_tokens"`.
#[must_use]
pub fn control_set_max_thinking_tokens(request_id: &str, max_thinking_tokens: u64) -> Str {
    control_request(request_id, |request| {
        request.text("subtype", "set_max_thinking_tokens").number("max_thinking_tokens", max_thinking_tokens);
    })
}

/// Encodes a `control_request` with `subtype: "interrupt"`.
#[must_use]
pub fn control_interrupt(request_id: &str) -> Str {
    control_request(request_id, |request| {
        request.text("subtype", "interrupt");
    })
}

/// Encodes a `control_response` allowing a `can_use_tool` permission request, echoing `updated_input`.
#[must_use]
pub fn permission_allow(request_id: &str, updated_input: &Json) -> Str {
    JsonObject::build(|frame| {
        frame.text("type", "control_response").object("response", |outer| {
            outer.text("subtype", "success").text("request_id", request_id).object("response", |inner| {
                inner.text("behavior", "allow").json("updatedInput", updated_input);
            });
        });
    })
}

/// Encodes a `control_response` denying a `can_use_tool` permission request.
#[must_use]
pub fn permission_deny(request_id: &str, message: &str) -> Str {
    JsonObject::build(|frame| {
        frame.text("type", "control_response").object("response", |outer| {
            outer.text("subtype", "success").text("request_id", request_id).object("response", |inner| {
                inner.text("behavior", "deny").text("message", message);
            });
        });
    })
}

/// Encodes a `control_response` error answering an unsupported incoming `control_request` from Claude.
#[must_use]
pub fn control_error(request_id: &str, message: &str) -> Str {
    JsonObject::build(|frame| {
        frame.text("type", "control_response").object("response", |outer| {
            outer.text("subtype", "error").text("request_id", request_id).text("error", message);
        });
    })
}

/// Encodes a user turn prompt with text and Base64 image blocks in Claude `stream-json` format.
#[must_use]
pub fn user_prompt(content: &[PromptContent]) -> Str {
    JsonObject::build(|frame| {
        frame.text("type", "user").object("message", |message| {
            message.text("role", "user").array("content", |blocks| {
                for block in content {
                    blocks.object(|entry| match block {
                        PromptContent::Text(text) => {
                            entry.text("type", "text").text("text", text.as_str());
                        }
                        PromptContent::Image { data_base64, mime_type } => {
                            entry.text("type", "image").object("source", |source| {
                                source
                                    .text("type", "base64")
                                    .text("media_type", mime_type.as_str())
                                    .text("data", data_base64.as_str());
                            });
                        }
                    });
                }
            });
        });
    })
}

/// Maps ACP `thought_level` / `effort` values (or explicit token budgets) to Claude `max_thinking_tokens`.
#[must_use]
pub fn thought_level_to_tokens(value: &str) -> Option<u64> {
    let normalized = value.trim().to_ascii_lowercase();
    match normalized.as_str() {
        "off" | "none" | "disabled" => Some(0),
        "low" => Some(4_096),
        "medium" => Some(16_384),
        "high" => Some(32_768),
        "xhigh" | "max" => Some(65_536),
        other => other.parse::<u64>().ok(),
    }
}

/// Builds a top-level `control_request` frame.
fn control_request(request_id: &str, write: impl FnOnce(&mut JsonObject<'_>)) -> Str {
    JsonObject::build(|frame| {
        frame.text("type", "control_request").text("request_id", request_id).object("request", write);
    })
}
