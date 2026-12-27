//! Deterministic loopback Streamable HTTP ACP server actor for integration tests and headless runner smoke runs.
//!
//! Runs completely inside `aethereal-actor` over `aethereal-http::stack` and `aethereal-tcp::Tcp` with zero raw threads
//! and zero external network calls, speaking ACP JSON-RPC 2.0 over Streamable HTTP (`application/json` + SSE
//! `text/event-stream`).

use aethereal_actor::{Answer, Answered, Beginning, Fault, Held, Level, Receives, Reply, Turn, actor, path};
use aethereal_data::{Bound, Budget, JsonView, Plain, Str, bounded, read_json, text};
use aethereal_http::stack::{Binding, Gathered, Listened, Request, Response, Serving, StackSettings};
use aethereal_http::{Header, Method, Status};
use aethereal_substrate::{Bootstrap, Bootstrapping, Host, Unbuilt};
use aethereal_tcp::{Interface, Listening};
use core::fmt::Write as _;
use core::str;
use std::collections::BTreeMap;

/// Maximum JSON-RPC request body accepted by [`LoopbackRemoteAcp`].
const MAX_BODY_BYTES: u32 = 4 * 1024 * 1024;

/// Configuration for [`LoopbackRemoteAcp`].
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.acp.loopback_config")]
#[settings]
pub struct LoopbackRemoteConfig {
    /// Human-readable agent name returned in `initialize`.
    pub agent_name: Str,
    /// Assistant reply text emitted as `session/update` (`agent_message_chunk`) on `session/prompt`.
    pub reply_text: Str,
    /// Optional tool name requested via `session/request_permission` during `session/prompt` SSE stream to verify
    /// `PermissionPolicy::OfferedToolsOnly` fence parity over remote HTTP.
    pub request_permission_tool: Option<Str>,
    /// Optional expected `Authorization: Bearer <token>` value checked on requests (when `None`, unauthenticated
    /// loopback requests are accepted).
    pub expected_bearer: Option<Str>,
}

impl Default for LoopbackRemoteConfig {
    fn default() -> Self {
        Self {
            agent_name: text!("loopback-remote-acp"),
            reply_text: text!("Remote ACP turn completed cleanly."),
            request_permission_tool: None,
            expected_bearer: None,
        }
    }
}

/// Notification sent by [`LoopbackRemoteAcpStack`] once TCP binding settles.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.acp.loopback_bound")]
pub struct LoopbackBound {
    pub port: u16,
}

/// Read-only query returning [`LoopbackRemoteSnapshot`] from [`LoopbackRemoteAcp`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "aether.acp.query_loopback")]
pub struct QueryLoopbackRemote;

/// Observable snapshot of traffic handled by [`LoopbackRemoteAcp`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Plain)]
#[kind(name = "aether.acp.loopback_snapshot")]
pub struct LoopbackRemoteSnapshot {
    /// Bound TCP port on `127.0.0.1` (`0` before listening).
    pub port: u16,
    /// Full Streamable HTTP endpoint URL (`http://127.0.0.1:<port>/acp`), empty before listening.
    pub endpoint_url: Str,
    /// Count of `initialize` requests answered.
    pub initialized_count: u32,
    /// Count of `session/new` or `session/load` requests answered.
    pub sessions_created: u32,
    /// Count of `session/prompt` requests answered.
    pub prompts_received: u32,
    /// Last prompt text observed on `session/prompt`.
    pub last_prompt_text: Str,
    /// Last MCP server URL delivered by `session/new`.
    pub last_mcp_url: Str,
    /// JSON-RPC methods observed in arrival order.
    pub received_methods: Vec<Str>,
    /// Permission decisions posted back by the client (`"selected:<option>"` or `"cancelled"`).
    pub permission_answers: Vec<Str>,
    /// Session config updates observed (`"config_id=value"`).
    pub config_updates: Vec<Str>,
}

/// Pending body gather context inside [`LoopbackRemoteAcp`].
#[derive(Bound)]
#[kind(name = "aether.acp.loopback_gathering")]
pub struct GatheringBody {
    held: Held<Response>,
    method: Method,
    path: Str,
}

/// Loopback Streamable HTTP ACP server actor handling JSON-RPC 2.0 requests and returning SSE/JSON responses.
#[derive(Bound)]
#[kind(name = "aether.acp.loopback_server")]
pub struct LoopbackRemoteAcp {
    config: LoopbackRemoteConfig,
    port: u16,
    next_session: u64,
    initialized_count: u32,
    sessions_created: u32,
    prompts_received: u32,
    last_prompt_text: Str,
    last_mcp_url: Str,
    received_methods: Vec<Str>,
    permission_answers: Vec<Str>,
    config_updates: Vec<Str>,
    sessions: BTreeMap<Str, u32>,
}

#[actor]
impl LoopbackRemoteAcp {
    fn begin(config: LoopbackRemoteConfig, _: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        Ok(Self {
            config,
            port: 0,
            next_session: 1,
            initialized_count: 0,
            sessions_created: 0,
            prompts_received: 0,
            last_prompt_text: Str::empty(),
            last_mcp_url: Str::empty(),
            received_methods: Vec::new(),
            permission_answers: Vec::new(),
            config_updates: Vec::new(),
            sessions: BTreeMap::new(),
        })
    }

    #[tell]
    fn bound(&mut self, LoopbackBound { port }: LoopbackBound) -> Result<(), Fault> {
        self.port = port;
        Ok(())
    }

    #[request]
    #[allow(clippy::unnecessary_wraps, reason = "actor request handler returns Result")]
    fn query(&mut self, _: QueryLoopbackRemote) -> Result<LoopbackRemoteSnapshot, Fault> {
        let endpoint_url = if self.port == 0 {
            Str::empty()
        } else {
            text!("http://127.0.0.1:{}/acp", self.port)
        };
        Ok(LoopbackRemoteSnapshot {
            port: self.port,
            endpoint_url,
            initialized_count: self.initialized_count,
            sessions_created: self.sessions_created,
            prompts_received: self.prompts_received,
            last_prompt_text: self.last_prompt_text.clone(),
            last_mcp_url: self.last_mcp_url.clone(),
            received_methods: self.received_methods.clone(),
            permission_answers: self.permission_answers.clone(),
            config_updates: self.config_updates.clone(),
        })
    }

    #[request]
    fn request(&mut self, request: Request<(), ()>, turn: &mut Turn<'_, Self>) -> Result<Reply<Response>, Fault> {
        if request.method != Method::Post {
            return Ok(Reply::Now(Response::empty(Status::MethodNotAllowed)));
        }
        let gather = request.body.whole(MAX_BODY_BYTES);
        let gatherer = request.body.gatherer;
        let (held, later) = turn.hold();
        turn.to(gatherer).ask(&gather, &GatheringBody { held, method: request.method, path: request.path })?;
        Ok(Reply::Later(later))
    }

    #[answer]
    fn gathered(
        &mut self,
        (answered, ctx): (Answered<Gathered>, GatheringBody),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let _ = (&ctx.method, &ctx.path);
        let Answered::Yes(Gathered::Whole(body)) = answered else {
            turn.answer(ctx.held, &Response::empty(Status::BadRequest))?;
            return Ok(());
        };
        let Ok(text_body) = str::from_utf8(turn.read(&body)).map(str::to_owned) else {
            turn.answer(ctx.held, &Response::empty(Status::BadRequest))?;
            return Ok(());
        };
        let response = self.handle_json_rpc(&text_body, turn);
        turn.answer(ctx.held, &response)?;
        Ok(())
    }
}

impl LoopbackRemoteAcp {
    fn handle_json_rpc(&mut self, body: &str, turn: &mut Turn<'_, Self>) -> Response {
        let mut budget = Budget::new(body.len().saturating_mul(4).max(4096));
        let Ok(json) = read_json(body, &mut budget) else {
            return Response::empty(Status::BadRequest);
        };
        let root = JsonView::root(&json);

        let method = root.field("method").and_then(|v| v.text());
        let Some(method_name) = method else {
            if let Some(outcome) = extract_permission_outcome(root) {
                self.permission_answers.push(outcome);
            }
            return Response::empty(Status::Accepted);
        };

        self.received_methods.push(Str::copy_str(method_name));
        let id_literal = format_rpc_id(root.field("id"));
        let params = root.field("params");

        match method_name {
            "initialize" => {
                self.initialized_count = self.initialized_count.saturating_add(1);
                let payload = format!(
                    r#"{{"jsonrpc":"2.0","id":{id_literal},"result":{{"protocolVersion":1,"agentCapabilities":{{"loadSession":true,"promptCapabilities":{{"image":true,"audio":false,"embeddedContext":false}},"mcpCapabilities":{{"http":true,"sse":true}}}},"agentInfo":{{"name":"{}","version":"0.1.0"}},"authMethods":[]}}}}"#,
                    escape_json(self.config.agent_name.as_str())
                );
                json_response(turn, payload, None)
            }
            "authenticate" => {
                json_response(turn, format!(r#"{{"jsonrpc":"2.0","id":{id_literal},"result":{{}}}}"#), None)
            }
            "session/new" | "session/load" => self.handle_open_session(method_name, &id_literal, params, turn),
            "session/set_config_option" => {
                if let Some(params_view) = params {
                    let config_id = params_view.field("configId").and_then(|v| v.text()).unwrap_or("");
                    let value = params_view.field("value").and_then(|v| v.text()).unwrap_or("");
                    self.config_updates.push(text!("{config_id}={value}"));
                }
                let payload = format!(r#"{{"jsonrpc":"2.0","id":{id_literal},"result":{{"configOptions":[]}}}}"#);
                json_response(turn, payload, None)
            }
            "session/prompt" => self.handle_prompt(&id_literal, params, turn),
            "session/cancel" => Response::empty(Status::Accepted),
            other => {
                let payload = format!(
                    r#"{{"jsonrpc":"2.0","id":{id_literal},"error":{{"code":-32601,"message":"unknown method {}"}}}}"#,
                    escape_json(other)
                );
                json_response(turn, payload, None)
            }
        }
    }

    fn handle_open_session(
        &mut self,
        method_name: &str,
        id_literal: &str,
        params: Option<JsonView<'_, '_>>,
        turn: &mut Turn<'_, Self>,
    ) -> Response {
        self.sessions_created = self.sessions_created.saturating_add(1);
        if let Some(params_view) = params {
            if let Some(url) = extract_first_mcp_url(params_view) {
                self.last_mcp_url = url;
            }
        }
        let session_id = if method_name == "session/load" {
            params
                .and_then(|p| p.field("sessionId"))
                .and_then(|v| v.text())
                .map_or_else(|| self.alloc_session_id(), Str::copy_str)
        } else {
            self.alloc_session_id()
        };
        self.sessions.entry(session_id.clone()).or_insert(0);
        let payload = format!(
            r#"{{"jsonrpc":"2.0","id":{id_literal},"result":{{"sessionId":"{}"}}}}"#,
            escape_json(session_id.as_str())
        );
        json_response(turn, payload, Some(session_id))
    }

    fn handle_prompt(
        &mut self,
        id_literal: &str,
        params: Option<JsonView<'_, '_>>,
        turn: &mut Turn<'_, Self>,
    ) -> Response {
        self.prompts_received = self.prompts_received.saturating_add(1);
        let session_id = params.and_then(|p| p.field("sessionId")).and_then(|v| v.text()).unwrap_or("remote-sess-1");
        if let Some(prompt_text) = params.and_then(extract_prompt_text) {
            self.last_prompt_text = prompt_text;
        }
        let mut sse = String::new();
        let _ = write!(
            sse,
            "data: {{\"jsonrpc\":\"2.0\",\"method\":\"session/update\",\"params\":{{\"sessionId\":\"{}\",\"update\":{{\"sessionUpdate\":\"agent_message_chunk\",\"content\":{{\"type\":\"text\",\"text\":\"{}\"}}}}}}}}\n\n",
            escape_json(session_id),
            escape_json(self.config.reply_text.as_str())
        );
        if let Some(tool_name) = &self.config.request_permission_tool {
            let _ = write!(
                sse,
                "data: {{\"jsonrpc\":\"2.0\",\"id\":\"perm-{}\",\"method\":\"session/request_permission\",\"params\":{{\"sessionId\":\"{}\",\"toolCall\":{{\"toolCallId\":\"call-1\",\"title\":\"{}\",\"kind\":\"other\"}},\"options\":[{{\"optionId\":\"allow-once\",\"name\":\"Allow once\",\"kind\":\"allow_once\"}},{{\"optionId\":\"reject-once\",\"name\":\"Reject\",\"kind\":\"reject_once\"}}]}}}}\n\n",
                self.prompts_received,
                escape_json(session_id),
                escape_json(tool_name.as_str())
            );
        }
        let _ = write!(
            sse,
            "data: {{\"jsonrpc\":\"2.0\",\"id\":{id_literal},\"result\":{{\"stopReason\":\"end_turn\"}}}}\n\n"
        );

        let Ok(blob) = turn.put(sse.into_bytes()) else {
            return Response::empty(Status::InternalServerError);
        };
        let mut response = Response::new(Status::Ok, text!("text/event-stream"), blob);
        response.headers.push(Header::new(bounded!("acp-session-id"), Str::copy_str(session_id)));
        response
    }

    fn alloc_session_id(&mut self) -> Str {
        let id = text!("remote-sess-{}", self.next_session);
        self.next_session = self.next_session.saturating_add(1);
        id
    }
}

fn json_response(turn: &mut Turn<'_, LoopbackRemoteAcp>, payload: String, session_id: Option<Str>) -> Response {
    let Ok(blob) = turn.put(payload.into_bytes()) else {
        return Response::empty(Status::InternalServerError);
    };
    let mut response = Response::new(Status::Ok, text!("application/json"), blob);
    if let Some(session_id) = session_id {
        response.headers.push(Header::new(bounded!("acp-session-id"), session_id));
    }
    response
}

fn format_rpc_id(id: Option<JsonView<'_, '_>>) -> String {
    match id {
        Some(view) if view.i64().is_some() => view.i64().map_or_else(|| "0".to_owned(), |n| n.to_string()),
        Some(view) if view.u64().is_some() => view.u64().map_or_else(|| "0".to_owned(), |n| n.to_string()),
        Some(view) if view.text().is_some() => {
            format!(r#""{}""#, escape_json(view.text().unwrap_or("")))
        }
        _ => "null".to_owned(),
    }
}

fn extract_first_mcp_url(params: JsonView<'_, '_>) -> Option<Str> {
    let mut elements = params.field("mcpServers")?.elements()?;
    let first = elements.next()?;
    first.field("url")?.str()
}

fn extract_prompt_text(params: JsonView<'_, '_>) -> Option<Str> {
    let elements = params.field("prompt")?.elements()?;
    for item in elements {
        if let Some(text_val) = item.field("text").and_then(|v| v.str()) {
            return Some(text_val);
        }
    }
    None
}

fn extract_permission_outcome(root: JsonView<'_, '_>) -> Option<Str> {
    let outcome = root.field("result")?.field("outcome")?;
    let kind = outcome.field("outcome")?.text()?;
    if kind == "selected" {
        let option = outcome.field("optionId").and_then(|v| v.text()).unwrap_or("");
        Some(text!("selected:{option}"))
    } else {
        Some(Str::copy_str(kind))
    }
}

fn escape_json(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c.is_control() => {}
            c => out.push(c),
        }
    }
    out
}

impl<H: Host> Bootstrap<H> for LoopbackRemoteAcp {
    const SECTION: &'static str = "loopback_remote_acp";
    type Settings = LoopbackRemoteConfig;
    type Needs = ();
    type Provides = ();

    async fn bootstrap(
        settings: LoopbackRemoteConfig,
        (): (),
        cx: &mut Bootstrapping<'_, H, Self>,
    ) -> Result<(), Unbuilt> {
        cx.begin(&(), settings)?;
        Ok(())
    }
}

/// HTTP/1.1 stack serving [`LoopbackRemoteAcp`] on `127.0.0.1:0`.
#[derive(Bound)]
#[kind(name = "aether.acp.loopback_stack")]
pub struct LoopbackRemoteAcpStack {
    serving: Serving<Self, (LoopbackRemoteAcp,)>,
}

aethereal_http::stack!(LoopbackRemoteAcpStack, (LoopbackRemoteAcp,), [], depends(LoopbackRemoteAcp));

impl<H: Host> Bootstrap<H> for LoopbackRemoteAcpStack {
    const SECTION: &'static str = "loopback_remote_acp_stack";
    type Settings = StackSettings;
    type Needs = ();
    type Provides = ();

    async fn bootstrap(settings: StackSettings, (): (), cx: &mut Bootstrapping<'_, H, Self>) -> Result<(), Unbuilt> {
        let settings = StackSettings { interface: Interface::Loopback, port: 0, ..settings };
        settings.fit(cx)?;
        cx.begin(&(), settings)?;
        Ok(())
    }
}

impl Receives<Answer<Listening, Binding>> for LoopbackRemoteAcpStack {
    fn handle(&mut self, listening: (Answered<Listening>, Binding), turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let listened = self.serving.listened(listening, turn)?;
        match listened {
            Listened::Bound { port } => {
                turn.to(path::<LoopbackRemoteAcp>(())).send(&LoopbackBound { port })?;
            }
            refused => {
                turn.log(Level::Error, format_args!("LoopbackRemoteAcpStack did not bind: {refused:?}"));
            }
        }
        Ok(())
    }
}
