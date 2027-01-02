//! Incoming Claude CLI `stream-json` NDJSON frame decoding (ADR-0070).

use crate::machine::ProtocolError;
use crate::protocol::{AUTH_REQUIRED, AcpStopReason, AcpUsage};
use aethereal_data::{Budget, Json, JsonView, Str, read_json, text};

/// An optional wire string decoded as an explicit enum rather than `Option<Str>`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum WireText {
    #[default]
    Absent,
    Present(Str),
}

impl WireText {
    /// Converts to `Option<Str>` strictly at the external ACP protocol struct boundary.
    #[must_use]
    pub fn into_option(self) -> Option<Str> {
        match self {
            Self::Absent => None,
            Self::Present(value) => Some(value),
        }
    }
}

/// Optional JSON payload carried by a tool block or result.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum WireJson {
    #[default]
    Absent,
    Present(Json),
}

impl WireJson {
    /// Converts to `Option<Json>` strictly at the external ACP protocol struct boundary.
    #[must_use]
    pub fn into_option(self) -> Option<Json> {
        match self {
            Self::Absent => None,
            Self::Present(value) => Some(value),
        }
    }
}

/// Optional token usage carried by a Claude `result` frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum WireUsage {
    #[default]
    Absent,
    Present(AcpUsage),
}

impl WireUsage {
    /// Converts to `Option<AcpUsage>` strictly at the external ACP protocol struct boundary.
    #[must_use]
    pub const fn into_option(self) -> Option<AcpUsage> {
        match self {
            Self::Absent => None,
            Self::Present(usage) => Some(usage),
        }
    }
}

/// Model catalog, permission mode, and auth state returned by a Claude `initialize` control response.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClaudeInitInfo {
    pub current_model: WireText,
    pub available_models: Vec<Str>,
    pub current_mode: WireText,
    pub available_modes: Vec<Str>,
    pub auth_required: bool,
}

/// One content block inside an `assistant` message frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AssistantBlock {
    Text(Str),
    Thinking(Str),
    ToolUse { id: Str, name: Str, input: Json },
}

/// One `tool_result` block inside a `user` message frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolResultBlock {
    pub tool_use_id: Str,
    pub is_error: bool,
    pub output: WireJson,
}

/// Final outcome decoded from a Claude `result` frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ResultOutcome {
    Stopped {
        stop_reason: AcpStopReason,
        usage: WireUsage,
        last_iteration_context_tokens: u64,
        context_limit_tokens: u64,
    },
    Failed {
        code: i32,
        message: Str,
        usage: WireUsage,
        last_iteration_context_tokens: u64,
        context_limit_tokens: u64,
    },
}

/// One decoded Claude CLI `stream-json` NDJSON frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ClaudeFrame {
    /// Successful `control_response` answering a client `control_request`.
    ControlSuccess { request_id: Str, init: ClaudeInitInfo },
    /// Failed `control_response` answering a client `control_request`.
    ControlError { request_id: Str, message: Str },
    /// Incoming `control_request` asking the client whether a tool call may proceed.
    CanUseTool { request_id: Str, tool_name: Str, tool_use_id: WireText, input: Json },
    /// Incoming `control_request` whose subtype this client does not handle.
    UnsupportedControlRequest { request_id: Str, subtype: Str },
    /// `system` frame with `subtype: "init"` reporting the live session identifier and metadata.
    SystemInit { session_id: WireText, model: WireText, permission_mode: WireText },
    /// Start of a new streamed assistant message (`stream_event` / `message_start`).
    MessageStart { usage: WireUsage, single_call_context_tokens: u64 },
    /// Streamed message delta carrying updated single-call usage (`stream_event` / `message_delta`).
    MessageDelta { usage: WireUsage, single_call_context_tokens: u64 },
    /// Streamed assistant text delta (`stream_event` / `content_block_delta` / `text_delta`).
    TextDelta { session_id: WireText, text: Str },
    /// Streamed assistant thinking delta (`stream_event` / `content_block_delta` / `thinking_delta`).
    ThinkingDelta { session_id: WireText, text: Str },
    /// Complete assistant message frame (used for `tool_use` blocks, non-streamed fallback, and single-call usage).
    AssistantMessage {
        session_id: WireText,
        blocks: Vec<AssistantBlock>,
        usage: WireUsage,
        single_call_context_tokens: u64,
    },
    /// User frame carrying completed `tool_result` blocks emitted by Claude after tool execution.
    UserToolResults { session_id: WireText, results: Vec<ToolResultBlock> },
    /// Terminal turn result frame with stop reason, error status, and token usage.
    TurnResult { session_id: WireText, outcome: ResultOutcome },
    /// Known non-actionable frame (`rate_limit_event`, `system/status`, `keep_alive`, etc.).
    Ignored,
}

/// Decodes one Claude `stream-json` NDJSON line into a typed [`ClaudeFrame`].
///
/// # Errors
///
/// Returns [`ProtocolError::Malformed`] when `line` is not a valid JSON object or lacks a string `type` member.
pub fn decode_frame(line: &str) -> Result<ClaudeFrame, ProtocolError> {
    let tree = read_json(line, &mut Budget::for_json(line))
        .map_err(|_| ProtocolError::Malformed { detail: text!("not JSON") })?;
    let root = JsonView::root(&tree);
    if root.members().is_none() {
        return Err(ProtocolError::Malformed { detail: text!("not an object") });
    }
    let Some(frame_type) = root.field("type").and_then(|value| value.text()) else {
        return Err(ProtocolError::Malformed { detail: text!("claude frame has no string type") });
    };

    match frame_type {
        "control_response" => decode_control_response(root),
        "control_request" => decode_control_request(root),
        "system" => Ok(decode_system(root)),
        "stream_event" => Ok(decode_stream_event(root)),
        "assistant" => Ok(decode_assistant(root)),
        "user" => Ok(decode_user(root)),
        "result" => Ok(decode_result(root)),
        _ => Ok(ClaudeFrame::Ignored),
    }
}

/// Decodes a `control_response` frame from Claude.
fn decode_control_response(root: JsonView<'_, '_>) -> Result<ClaudeFrame, ProtocolError> {
    let Some(response) = root.field("response") else {
        return Err(ProtocolError::Malformed { detail: text!("control_response has no response object") });
    };
    let Some(request_id) = text_of(response, "request_id") else {
        return Err(ProtocolError::Malformed { detail: text!("control_response has no request_id") });
    };
    let subtype = response.field("subtype").and_then(|value| value.text()).unwrap_or("success");
    if subtype == "error" {
        let message = text_of(response, "error").unwrap_or_else(|| text!("claude control request failed"));
        return Ok(ClaudeFrame::ControlError { request_id, message });
    }
    let init = response.field("response").map_or_else(empty_init_info, decode_init_info);

    Ok(ClaudeFrame::ControlSuccess { request_id, init })
}

/// Decodes the payload of a successful `initialize` control response.
fn decode_init_info(body: JsonView<'_, '_>) -> ClaudeInitInfo {
    let mut current_model = WireText::Absent;
    let mut available_models = Vec::new();
    let mut fallback_default = WireText::Absent;

    if let Some(models) = body.field("models").and_then(|value| value.elements()) {
        for item in models {
            let value = text_of(item, "value").or_else(|| text_of(item, "id"));
            let resolved = text_of(item, "resolvedModel");
            let Some(value) = value else {
                continue;
            };
            if value.as_str() == "default" {
                if let Some(resolved_model) = resolved {
                    current_model = WireText::Present(resolved_model);
                } else {
                    fallback_default = WireText::Present(value);
                }
                continue;
            }
            if !available_models.contains(&value) {
                available_models.push(value);
            }
        }
    }
    if available_models.is_empty() {
        if let WireText::Present(default_id) = fallback_default {
            available_models.push(default_id);
        }
    }
    if current_model == WireText::Absent {
        if let Some(first) = available_models.first() {
            current_model = WireText::Present(first.clone());
        }
    }

    let current_mode = wire_text_of(body, "current_permission_mode");
    let available_modes = claude_permission_modes();
    let auth_required = body
        .field("account")
        .and_then(|account| account.field("loggedIn"))
        .and_then(|logged| logged.boolean())
        .is_some_and(|logged| !logged);

    ClaudeInitInfo { current_model, available_models, current_mode, available_modes, auth_required }
}

/// Decodes an incoming `control_request` sent by Claude to the client.
fn decode_control_request(root: JsonView<'_, '_>) -> Result<ClaudeFrame, ProtocolError> {
    let Some(request_id) = text_of(root, "request_id") else {
        return Err(ProtocolError::Malformed { detail: text!("control_request has no request_id") });
    };
    let Some(request) = root.field("request") else {
        return Err(ProtocolError::Malformed { detail: text!("control_request has no request object") });
    };
    let Some(subtype) = text_of(request, "subtype") else {
        return Err(ProtocolError::Malformed { detail: text!("control_request has no subtype") });
    };
    if subtype.as_str() != "can_use_tool" {
        return Ok(ClaudeFrame::UnsupportedControlRequest { request_id, subtype });
    }
    let tool_name = text_of(request, "tool_name").unwrap_or_else(|| text!("unknown_tool"));
    let tool_use_id = wire_text_of(request, "tool_use_id");
    let input = request.field("input").map_or_else(empty_json_object, |value| value.json());

    Ok(ClaudeFrame::CanUseTool { request_id, tool_name, tool_use_id, input })
}

/// Decodes a `system` frame (`subtype: "init"` carries session metadata; other subtypes are ignored).
fn decode_system(root: JsonView<'_, '_>) -> ClaudeFrame {
    let subtype = root.field("subtype").and_then(|value| value.text());
    if subtype != Some("init") {
        return ClaudeFrame::Ignored;
    }

    ClaudeFrame::SystemInit {
        session_id: wire_text_of(root, "session_id"),
        model: wire_text_of(root, "model"),
        permission_mode: wire_text_of(root, "permissionMode"),
    }
}

/// Decodes a `stream_event` wrapper carrying Anthropic SSE delta events.
fn decode_stream_event(root: JsonView<'_, '_>) -> ClaudeFrame {
    let session_id = wire_text_of(root, "session_id");
    let Some(event) = root.field("event") else {
        return ClaudeFrame::Ignored;
    };
    let Some(event_type) = event.field("type").and_then(|value| value.text()) else {
        return ClaudeFrame::Ignored;
    };

    match event_type {
        "message_start" => {
            let msg = event.field("message");
            let usage = msg.map_or(WireUsage::Absent, decode_usage);
            let single_call_context_tokens = msg.map_or(0, decode_last_iteration_context);
            ClaudeFrame::MessageStart { usage, single_call_context_tokens }
        }
        "message_delta" => ClaudeFrame::MessageDelta {
            usage: decode_usage(event),
            single_call_context_tokens: decode_last_iteration_context(event),
        },
        "content_block_delta" => decode_content_block_delta(session_id, event),
        _ => ClaudeFrame::Ignored,
    }
}

/// Decodes a `content_block_delta` inside `stream_event`.
fn decode_content_block_delta(session_id: WireText, event: JsonView<'_, '_>) -> ClaudeFrame {
    let Some(delta) = event.field("delta") else {
        return ClaudeFrame::Ignored;
    };
    let Some(delta_type) = delta.field("type").and_then(|value| value.text()) else {
        return ClaudeFrame::Ignored;
    };

    match delta_type {
        "text_delta" => {
            let Some(text) = text_of(delta, "text") else {
                return ClaudeFrame::Ignored;
            };
            ClaudeFrame::TextDelta { session_id, text }
        }
        "thinking_delta" => {
            let Some(text) = text_of(delta, "thinking") else {
                return ClaudeFrame::Ignored;
            };
            ClaudeFrame::ThinkingDelta { session_id, text }
        }
        _ => ClaudeFrame::Ignored,
    }
}

/// Decodes an `assistant` message frame into its text, thinking, `tool_use` blocks, and single-call usage.
fn decode_assistant(root: JsonView<'_, '_>) -> ClaudeFrame {
    let session_id = wire_text_of(root, "session_id");
    let Some(message) = root.field("message") else {
        return ClaudeFrame::Ignored;
    };
    let usage = decode_usage(message);
    let single_call_context_tokens = decode_last_iteration_context(message);
    let Some(content) = message.field("content").and_then(|c| c.elements()) else {
        return ClaudeFrame::Ignored;
    };

    let mut blocks = Vec::new();
    for block in content {
        let Some(block_type) = block.field("type").and_then(|value| value.text()) else {
            continue;
        };
        match block_type {
            "text" => {
                if let Some(text) = text_of(block, "text") {
                    blocks.push(AssistantBlock::Text(text));
                }
            }
            "thinking" => {
                if let Some(thinking) = text_of(block, "thinking") {
                    blocks.push(AssistantBlock::Thinking(thinking));
                }
            }
            "tool_use" => {
                let Some(id) = text_of(block, "id") else {
                    continue;
                };
                let name = text_of(block, "name").unwrap_or_else(|| text!("tool"));
                let input = block.field("input").map_or_else(empty_json_object, |value| value.json());
                blocks.push(AssistantBlock::ToolUse { id, name, input });
            }
            _ => {}
        }
    }

    ClaudeFrame::AssistantMessage { session_id, blocks, usage, single_call_context_tokens }
}

/// Decodes a `user` frame containing `tool_result` blocks emitted after Claude executes tools.
fn decode_user(root: JsonView<'_, '_>) -> ClaudeFrame {
    let session_id = wire_text_of(root, "session_id");
    let Some(content) = root.field("message").and_then(|msg| msg.field("content")).and_then(|c| c.elements()) else {
        return ClaudeFrame::Ignored;
    };

    let mut results = Vec::new();
    for block in content {
        let block_type = block.field("type").and_then(|value| value.text());
        if block_type != Some("tool_result") {
            continue;
        }
        let Some(tool_use_id) = text_of(block, "tool_use_id") else {
            continue;
        };
        let is_error = block.field("is_error").and_then(|value| value.boolean()).unwrap_or(false);
        let output = block
            .field("content")
            .filter(|value| !value.is_null())
            .map_or(WireJson::Absent, |value| WireJson::Present(value.json()));
        results.push(ToolResultBlock { tool_use_id, is_error, output });
    }
    if results.is_empty() {
        return ClaudeFrame::Ignored;
    }

    ClaudeFrame::UserToolResults { session_id, results }
}

/// Decodes a terminal `result` frame with stop reason, error details, and token usage.
fn decode_result(root: JsonView<'_, '_>) -> ClaudeFrame {
    let session_id = wire_text_of(root, "session_id");
    let subtype = root.field("subtype").and_then(|value| value.text()).unwrap_or("success");
    let is_error = root.field("is_error").and_then(|value| value.boolean()).unwrap_or(false);
    let stop_reason_raw = root.field("stop_reason").and_then(|value| value.text());
    let usage = decode_usage(root);
    let last_iteration_context_tokens = decode_last_iteration_context(root);
    let context_limit_tokens = extract_context_window(root);

    let outcome = if subtype == "interrupted" || stop_reason_raw == Some("cancelled") {
        ResultOutcome::Stopped {
            stop_reason: AcpStopReason::Cancelled,
            usage,
            last_iteration_context_tokens,
            context_limit_tokens,
        }
    } else if subtype == "error_max_turns" {
        ResultOutcome::Stopped {
            stop_reason: AcpStopReason::MaxTurnRequests,
            usage,
            last_iteration_context_tokens,
            context_limit_tokens,
        }
    } else if is_error || subtype.starts_with("error") {
        let message = extract_result_error(root, subtype);
        let code = if looks_like_auth_error(message.as_str()) {
            AUTH_REQUIRED
        } else {
            -32001
        };
        ResultOutcome::Failed { code, message, usage, last_iteration_context_tokens, context_limit_tokens }
    } else {
        let stop_reason = map_stop_reason(stop_reason_raw);
        ResultOutcome::Stopped { stop_reason, usage, last_iteration_context_tokens, context_limit_tokens }
    };

    ClaudeFrame::TurnResult { session_id, outcome }
}

/// Extracts token counts from Claude's `usage` and optional `modelUsage` objects.
fn decode_usage(root: JsonView<'_, '_>) -> WireUsage {
    let Some(usage) = root.field("usage").filter(|value| value.members().is_some()) else {
        return WireUsage::Absent;
    };

    let input_tokens = whole_field(usage, "input_tokens");
    let output_tokens = whole_field(usage, "output_tokens");
    let cached_read_tokens = whole_field(usage, "cache_read_input_tokens");
    let cached_write_tokens = whole_field(usage, "cache_creation_input_tokens");
    let mut thought_tokens =
        usage.field("output_tokens_details").map_or(0, |details| whole_field(details, "thinking_tokens"));
    if thought_tokens == 0 {
        thought_tokens = sum_model_usage_thinking(root);
    }
    let explicit_total = whole_field(usage, "total_tokens");
    let total_tokens = if explicit_total > 0 {
        explicit_total
    } else {
        input_tokens
            .saturating_add(output_tokens)
            .saturating_add(cached_read_tokens)
            .saturating_add(cached_write_tokens)
    };

    WireUsage::Present(AcpUsage {
        input_tokens,
        output_tokens,
        cached_read_tokens,
        cached_write_tokens,
        thought_tokens,
        total_tokens,
    })
}

/// Extracts the single-request context window occupancy from the final entry in `usage.iterations` when present.
fn decode_last_iteration_context(root: JsonView<'_, '_>) -> u64 {
    let Some(usage) = root.field("usage").filter(|value| value.members().is_some()) else {
        return 0;
    };
    let Some(iterations) = usage.field("iterations").and_then(|value| value.elements()) else {
        return 0;
    };
    let Some(last) = iterations.last() else {
        return 0;
    };
    whole_field(last, "input_tokens")
        .saturating_add(whole_field(last, "cache_read_input_tokens"))
        .saturating_add(whole_field(last, "cache_creation_input_tokens"))
        .saturating_add(whole_field(last, "output_tokens"))
}

/// Extracts the largest `contextWindow` reported across Claude's `modelUsage` entries (`0` when absent).
fn extract_context_window(root: JsonView<'_, '_>) -> u64 {
    let Some(models) = root.field("modelUsage").and_then(|value| value.members()) else {
        return 0;
    };
    models.fold(0u64, |acc, (_, entry)| {
        let window = whole_field(entry, "contextWindow").max(whole_field(entry, "context_window"));
        acc.max(window)
    })
}

/// Sums `thinkingTokens` across entries in Claude's `modelUsage` map when present.
fn sum_model_usage_thinking(root: JsonView<'_, '_>) -> u64 {
    let Some(models) = root.field("modelUsage").and_then(|value| value.members()) else {
        return 0;
    };

    models.fold(0u64, |acc, (_, entry)| acc.saturating_add(whole_field(entry, "thinkingTokens")))
}

/// Maps Anthropic `stop_reason` wire strings to [`AcpStopReason`].
fn map_stop_reason(raw: Option<&str>) -> AcpStopReason {
    match raw {
        Some("max_tokens") => AcpStopReason::MaxTokens,
        Some("refusal") => AcpStopReason::Refusal,
        Some("cancelled") => AcpStopReason::Cancelled,
        Some("max_turn_requests") => AcpStopReason::MaxTurnRequests,
        _ => AcpStopReason::EndTurn,
    }
}

/// Extracts a human-readable error message from a failed Claude `result` frame.
fn extract_result_error(root: JsonView<'_, '_>, subtype: &str) -> Str {
    if let Some(errors) = root.field("errors").and_then(|value| value.elements()) {
        let joined: Vec<&str> = errors.filter_map(|entry| entry.text()).collect();
        if !joined.is_empty() {
            return Str::from_owned(joined.join("; "));
        }
    }
    if let Some(result) = text_of(root, "result") {
        if !result.is_empty() {
            return result;
        }
    }

    text!("claude turn failed: {subtype}")
}

/// Whether an error string indicates missing or expired Claude authentication.
fn looks_like_auth_error(message: &str) -> bool {
    let lower = message.to_ascii_lowercase();

    lower.contains("not logged in")
        || lower.contains("invalid api key")
        || lower.contains("authentication")
        || lower.contains("unauthorized")
        || lower.contains("login required")
}

/// Standard permission modes supported by Claude CLI (`--permission-mode` / `set_permission_mode`).
fn claude_permission_modes() -> Vec<Str> {
    vec![
        text!("default"),
        text!("acceptEdits"),
        text!("auto"),
        text!("plan"),
        text!("dontAsk"),
        text!("bypassPermissions"),
    ]
}

/// Empty initialization metadata used when a `control_response` carries no `response` object.
fn empty_init_info() -> ClaudeInitInfo {
    ClaudeInitInfo {
        current_model: WireText::Absent,
        available_models: Vec::new(),
        current_mode: WireText::Absent,
        available_modes: claude_permission_modes(),
        auth_required: false,
    }
}

/// Empty JSON object `{}` used as default tool input when none is provided.
fn empty_json_object() -> Json {
    let empty = "{}";
    Json::parse(empty, &mut Budget::for_json(empty)).unwrap_or_else(|_| unreachable!("`{{}}` is valid JSON"))
}

/// Extracts string member `name` from `within`.
fn text_of(within: JsonView<'_, '_>, name: &str) -> Option<Str> {
    within.field(name)?.str()
}

/// Extracts string member `name` as [`WireText`].
fn wire_text_of(within: JsonView<'_, '_>, name: &str) -> WireText {
    text_of(within, name).map_or(WireText::Absent, WireText::Present)
}

/// Extracts unsigned integer member `name` from `within`, defaulting to 0.
fn whole_field(within: JsonView<'_, '_>, name: &str) -> u64 {
    let Some(value) = within.field(name) else {
        return 0;
    };

    value.u64().or_else(|| value.text()?.parse().ok()).unwrap_or(0)
}
