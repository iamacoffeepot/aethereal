//! What the agent's frames say, read from ACP's JSON into the protocol's values. A member ACP lets an agent leave out
//! reads as its default; one the protocol needs, missing or of the wrong type, makes the message malformed.

use super::{Answer, Pending, ProtocolError, RequestId, SUPPORTED_VERSIONS, malformed};
use crate::protocol::{
    AcpStopReason, AcpUsage, AgentCapabilities, AuthMethod, AuthMethodKind, Authenticated, ConfigOptionSet, EnvVar,
    InitializeResult, Initialized, PermissionOption, PermissionRequest, PlanEntry, PromptOutcome, Prompted,
    RequestFailure, RpcError, RpcId, SessionCreated, SessionOpened, SessionUpdate,
};
use aethereal_data::{Json, JsonView, Str, text};

/// JSON-RPC's code for an error the agent sent with no code that reads.
const INTERNAL_ERROR: i32 = -32603;

/// The id of the agent's request, when it is an integer or a string.
pub fn rpc_id(id: JsonView<'_, '_>) -> Option<RpcId> {
    if let Some(text) = id.text() {
        return Some(RpcId::Text(Str::copy_str(text)));
    }

    id.i64().map(RpcId::Number)
}

/// The client's request a response's id names: the integer it was written as, or that integer written as a string,
/// as some agents echo an id.
pub fn request_id(id: JsonView<'_, '_>) -> Option<RequestId> {
    whole(id).map(RequestId)
}

/// What the response `message` to the request `pending` came to: its error, or its result read as that request's.
pub fn answer(pending: &Pending, message: JsonView<'_, '_>) -> Answer {
    if let Some(error) = message.field("error") {
        return failed(pending, RequestFailure::Rpc(rpc_error(error)));
    }
    let Some(result) = message.field("result") else {
        return failed(pending, RequestFailure::Malformed { detail: text!("a response with no result or error") });
    };
    let read = match pending {
        Pending::Initialize => initialized(result).map(Answer::Initialize),
        Pending::Authenticate => Ok(Answer::Authenticate(Authenticated::Done)),
        Pending::NewSession => session(result, None).map(|created| Answer::NewSession(SessionOpened::Ready(created))),
        Pending::LoadSession { session_id } => {
            session(result, Some(session_id)).map(|created| Answer::LoadSession(SessionOpened::Ready(created)))
        }
        Pending::SetConfigOption => Ok(Answer::SetConfigOption(ConfigOptionSet::Done)),
        Pending::Prompt => prompted(result).map(|outcome| Answer::Prompt(Prompted::Done(outcome))),
    };

    read.unwrap_or_else(|detail| failed(pending, RequestFailure::Malformed { detail }))
}

/// The answer of the request `pending` that came to no result, as `failure` says.
fn failed(pending: &Pending, failure: RequestFailure) -> Answer {
    match pending {
        Pending::Initialize => Answer::Initialize(Initialized::Failed(failure)),
        Pending::Authenticate => Answer::Authenticate(Authenticated::Failed(failure)),
        Pending::NewSession => Answer::NewSession(SessionOpened::Failed(failure)),
        Pending::LoadSession { .. } => Answer::LoadSession(SessionOpened::Failed(failure)),
        Pending::SetConfigOption => Answer::SetConfigOption(ConfigOptionSet::Failed(failure)),
        Pending::Prompt => Answer::Prompt(Prompted::Failed(failure)),
    }
}

/// The error `error` says: its code, its message, and its data when it has any.
fn rpc_error(error: JsonView<'_, '_>) -> RpcError {
    let code = error.field("code").and_then(|code| code.i32());

    RpcError {
        code: code.unwrap_or(INTERNAL_ERROR),
        message: text_of(error, "message").unwrap_or_default(),
        data: json_of(error, "data"),
    }
}

/// What `initialize`'s result says: the agent's chosen version, refused when the machine does not speak it, what it
/// can do, and its auth methods.
fn initialized(result: JsonView<'_, '_>) -> Result<Initialized, Str> {
    let version = result.field("protocolVersion").and_then(version).ok_or(text!("no protocol version"))?;
    let spoken = u16::try_from(version).ok().filter(|version| SUPPORTED_VERSIONS.contains(version));
    let Some(protocol_version) = spoken else {
        return Ok(Initialized::Failed(RequestFailure::UnsupportedVersion { version }));
    };
    let agent_capabilities = result.field("agentCapabilities").map(capabilities).unwrap_or_default();
    let auth_methods = result
        .field("authMethods")
        .map(|methods| methods.elements().into_iter().flatten().filter_map(auth_method).collect());

    Ok(Initialized::Ready(InitializeResult {
        protocol_version,
        agent_capabilities,
        auth_methods: auth_methods.unwrap_or_default(),
    }))
}

/// A protocol version, written as an integer, as ACP does, or as one in a string.
fn version(written: JsonView<'_, '_>) -> Option<u64> {
    whole(written)
}

/// A whole number, written as one or as one in a string.
fn whole(written: JsonView<'_, '_>) -> Option<u64> {
    written.u64().or_else(|| written.text()?.parse().ok())
}

/// What an agent's capabilities say; each it leaves out it does not have.
fn capabilities(agent: JsonView<'_, '_>) -> AgentCapabilities {
    let prompt = agent.field("promptCapabilities");
    let mcp = agent.field("mcpCapabilities");

    AgentCapabilities {
        load_session: flag(agent, "loadSession"),
        prompt_image: prompt.is_some_and(|prompt| flag(prompt, "image")),
        prompt_audio: prompt.is_some_and(|prompt| flag(prompt, "audio")),
        mcp_http: mcp.is_some_and(|mcp| flag(mcp, "http")),
        mcp_sse: mcp.is_some_and(|mcp| flag(mcp, "sse")),
    }
}

/// One auth method, when it has an id: run in a terminal when its `type` says `terminal`, or when it carries the
/// `terminal-auth` extension's arguments in its `_meta`; run by the agent otherwise.
fn auth_method(method: JsonView<'_, '_>) -> Option<AuthMethod> {
    let id = text_of(method, "id")?;
    let terminal_meta =
        method.field("_meta").and_then(|meta| meta.field("terminal-auth")).filter(|meta| meta.members().is_some());
    let typed_terminal = method.field("type").and_then(|value| value.text()) == Some("terminal");
    let terminal_source = if typed_terminal {
        Some(method)
    } else {
        terminal_meta
    };
    let kind = terminal_source.map_or(AuthMethodKind::Agent, |source| AuthMethodKind::Terminal {
        args: texts_of(source, "args"),
        env: variables(source.field("env")),
    });

    Some(AuthMethod {
        name: text_of(method, "name").unwrap_or_else(|| id.clone()),
        id,
        description: text_of(method, "description"),
        kind,
    })
}

/// The variables `env` holds: an object of names to values, or an array of objects each of a name and a value.
fn variables(env: Option<JsonView<'_, '_>>) -> Vec<EnvVar> {
    let Some(env) = env else {
        return Vec::new();
    };
    let named = env.members().into_iter().flatten().filter_map(|(name, value)| {
        value.text().map(|value| EnvVar { name: Str::copy_str(name), value: Str::copy_str(value) })
    });
    let listed =
        env.elements().into_iter().flatten().filter_map(|variable| {
            Some(EnvVar { name: text_of(variable, "name")?, value: text_of(variable, "value")? })
        });

    named.chain(listed).collect()
}

/// What `session/new`'s or `session/load`'s result says: the session's id, read from the result, or, for a load, the
/// one it asked for; and its modes and models.
fn session(result: JsonView<'_, '_>, loaded: Option<&Str>) -> Result<SessionCreated, Str> {
    let session_id = text_of(result, "sessionId").or_else(|| loaded.cloned()).ok_or(text!("no session id"))?;
    let modes = result.field("modes");
    let models_offered = result.field("models");

    Ok(SessionCreated {
        session_id,
        current_mode: modes.and_then(|modes| text_of(modes, "currentModeId")),
        available_modes: modes.map(|modes| ids(modes, "availableModes", "id")).unwrap_or_default(),
        current_model: models_offered.and_then(|models| text_of(models, "currentModelId")),
        available_models: models_offered.map(|models| ids(models, "availableModels", "modelId")).unwrap_or_default(),
    })
}

/// The id, the member `id` names, of each object of the array `list`.
fn ids(within: JsonView<'_, '_>, list: &str, id: &str) -> Vec<Str> {
    let Some(list) = within.field(list) else {
        return Vec::new();
    };

    list.elements().into_iter().flatten().filter_map(|each| text_of(each, id)).collect()
}

/// What `session/prompt`'s result says: why its turn stopped, and any token usage reported alongside it.
fn prompted(result: JsonView<'_, '_>) -> Result<PromptOutcome, Str> {
    let named = result.field("stopReason").and_then(|value| value.text()).ok_or(text!("no stop reason"))?;
    let stop_reason = AcpStopReason::of_wire(named).ok_or_else(|| text!("an unknown stop reason, {named}"))?;
    let usage = result.field("usage").filter(|value| value.members().is_some()).map(usage_counts);
    let context_tokens =
        result.field("contextTokens").or_else(|| result.field("context_tokens")).and_then(whole).unwrap_or(0);
    let context_limit_tokens = result
        .field("contextWindow")
        .or_else(|| result.field("context_window"))
        .or_else(|| result.field("contextLimitTokens"))
        .or_else(|| result.field("context_limit_tokens"))
        .and_then(whole)
        .unwrap_or(0);

    Ok(PromptOutcome { stop_reason, usage, context_tokens, context_limit_tokens })
}

/// Token counts read from an ACP `usage` object (accepting both `camelCase` and `snake_case` keys).
fn usage_counts(within: JsonView<'_, '_>) -> AcpUsage {
    let count =
        |camel: &str, snake: &str| within.field(camel).or_else(|| within.field(snake)).and_then(whole).unwrap_or(0);

    AcpUsage {
        input_tokens: count("inputTokens", "input_tokens"),
        output_tokens: count("outputTokens", "output_tokens"),
        cached_read_tokens: count("cachedReadTokens", "cached_read_tokens"),
        cached_write_tokens: count("cachedWriteTokens", "cached_write_tokens"),
        thought_tokens: count("thoughtTokens", "thought_tokens"),
        total_tokens: count("totalTokens", "total_tokens"),
    }
}

/// The update `params` of `session/update` tells. A chunk of content that is not text, and an update of a kind not
/// read here, is handed on whole.
pub fn update(params: JsonView<'_, '_>) -> Result<SessionUpdate, ProtocolError> {
    let session_id = text_of(params, "sessionId").ok_or_else(|| malformed(text!("an update with no session")))?;
    let update = params.field("update").filter(|update| update.members().is_some());
    let Some(update) = update else {
        return Err(malformed(text!("an update with no update")));
    };
    let kind = update.field("sessionUpdate").and_then(|value| value.text()).unwrap_or_default();
    let chunk =
        update.field("content").filter(|content| content.field("type").and_then(|value| value.text()) == Some("text"));
    let chunk = chunk.and_then(|content| text_of(content, "text"));
    let tool_call_id = text_of(update, "toolCallId");

    let read = match (kind, chunk, tool_call_id) {
        ("agent_message_chunk", Some(text), _) => SessionUpdate::AgentMessageChunk { session_id, text },
        ("agent_thought_chunk", Some(text), _) => SessionUpdate::AgentThoughtChunk { session_id, text },
        ("tool_call", _, Some(tool_call_id)) => {
            let (name, raw_input) = tool_identity(update);
            SessionUpdate::ToolCall {
                session_id,
                tool_call_id,
                name,
                title: text_of(update, "title").unwrap_or_default(),
                kind: text_of(update, "kind"),
                status: text_of(update, "status"),
                raw_input,
            }
        }
        ("tool_call_update", _, Some(tool_call_id)) => SessionUpdate::ToolCallUpdate {
            session_id,
            tool_call_id,
            name: tool_identity(update).0,
            title: text_of(update, "title"),
            status: text_of(update, "status"),
            raw_output: json_of(update, "rawOutput"),
        },
        ("plan", _, _) => SessionUpdate::Plan { session_id, entries: plan(update) },
        ("current_mode_update", _, _) => match text_of(update, "currentModeId") {
            Some(mode_id) => SessionUpdate::CurrentModeUpdate { session_id, mode_id },
            None => SessionUpdate::Other { session_id, raw: update.json() },
        },
        _ => SessionUpdate::Other { session_id, raw: update.json() },
    };

    Ok(read)
}

/// The entries of a plan update.
fn plan(update: JsonView<'_, '_>) -> Vec<PlanEntry> {
    let Some(entries) = update.field("entries") else {
        return Vec::new();
    };

    entries
        .elements()
        .into_iter()
        .flatten()
        .map(|entry| PlanEntry {
            content: text_of(entry, "content").unwrap_or_default(),
            priority: text_of(entry, "priority").unwrap_or_default(),
            status: text_of(entry, "status").unwrap_or_default(),
        })
        .collect()
}

/// The permission request `params` of `session/request_permission` asks, under the id `request_id`.
pub fn permission(request_id: RpcId, params: JsonView<'_, '_>) -> Result<PermissionRequest, ProtocolError> {
    let session_id =
        text_of(params, "sessionId").ok_or_else(|| malformed(text!("a permission request with no session")))?;
    let tool_call = params.field("toolCall");
    let (name, raw_input) = tool_call.map_or((None, None), tool_identity);
    let options =
        params.field("options").map(|options| options.elements().into_iter().flatten().filter_map(option).collect());

    Ok(PermissionRequest {
        request_id,
        session_id,
        tool_call_id: tool_call.and_then(|call| text_of(call, "toolCallId")),
        name,
        title: tool_call.and_then(|call| text_of(call, "title")),
        raw_input,
        options: options.unwrap_or_default(),
    })
}

/// The programmatic tool name and input of a `tool_call`, `tool_call_update`, or `session/request_permission`
/// `toolCall` object.
///
/// Agents that dispatch MCP calls through a generic wrapper (`name: "call_mcp_tool"`, with `ServerName`, `ToolName`,
/// and `Arguments` in `rawInput` or `args`, as `agy acp` sends) are normalized to `mcp__<server>__<tool>` with their
/// inner `Arguments`, so permission policies and UI labels identify the target MCP server and tool directly. Fails
/// closed (leaving the raw name untouched) when `ServerName` or `ToolName` is missing, empty, or contains namespace
/// delimiters (`__`, `/`, or whitespace).
fn tool_identity(call: JsonView<'_, '_>) -> (Option<Str>, Option<Json>) {
    let name = text_of(call, "name");
    let raw_input = json_of(call, "rawInput");
    if name.as_deref() != Some("call_mcp_tool") {
        return (name, raw_input);
    }
    let Some(envelope) = call.field("rawInput").or_else(|| call.field("args")) else {
        return (name, raw_input);
    };
    let Some(server) = text_of(envelope, "ServerName") else {
        return (name, raw_input);
    };
    let Some(tool) = text_of(envelope, "ToolName") else {
        return (name, raw_input);
    };
    let valid_server = !server.is_empty()
        && !server.contains("__")
        && !server.contains('/')
        && !server.chars().any(char::is_whitespace);
    let valid_tool = !tool.is_empty() && !tool.chars().any(char::is_whitespace);
    if !(valid_server && valid_tool) {
        return (name, raw_input);
    }
    let unwrapped_input = json_of(envelope, "Arguments").or(raw_input);

    (Some(text!("mcp__{server}__{tool}")), unwrapped_input)
}

/// One option of a permission request, when it has an id.
fn option(option: JsonView<'_, '_>) -> Option<PermissionOption> {
    let option_id = text_of(option, "optionId")?;

    Some(PermissionOption {
        name: text_of(option, "name").unwrap_or_else(|| option_id.clone()),
        option_id,
        kind: text_of(option, "kind"),
    })
}

/// The member `name`'s text, kept: none when it is missing or no string.
fn text_of(within: JsonView<'_, '_>, name: &str) -> Option<Str> {
    within.field(name)?.str()
}

/// The member `name`'s boolean: false when it is missing or no boolean, as ACP leaves a capability out to deny it.
fn flag(within: JsonView<'_, '_>, name: &str) -> bool {
    within.field(name).and_then(|value| value.boolean()).unwrap_or(false)
}

/// The member `name` as JSON of its own: none when it is missing or `null`.
fn json_of(within: JsonView<'_, '_>, name: &str) -> Option<Json> {
    within.field(name).filter(|value| !value.is_null()).map(|value| value.json())
}

/// The text of each string among the elements of the member `name`.
fn texts_of(within: JsonView<'_, '_>, name: &str) -> Vec<Str> {
    let elements = within.field(name).and_then(|value| value.elements());

    elements.into_iter().flatten().filter_map(|element| element.str()).collect()
}
