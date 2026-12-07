//! What the client and the agent tell each other as a connection begins, and how the agent is logged in to (ADR-0070).

use crate::machine::PROTOCOL_VERSION;
use aethereal_data::{Plain, Str, text};

/// Who the client is, as `initialize` tells the agent.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.acp.client_info")]
pub struct ClientInfo {
    pub name: Str,
    pub version: Str,
}

impl ClientInfo {
    /// This engine, at this crate's version.
    #[must_use]
    pub fn engine() -> Self {
        Self { name: text!("aethereal"), version: Str::from_static(env!("CARGO_PKG_VERSION")) }
    }
}

/// What the client offers the agent: each one false is a method of the client's the agent may not call.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Plain)]
#[kind(name = "aether.acp.client_capabilities")]
#[allow(clippy::struct_excessive_bools, reason = "each is one of ACP's capabilities, which the protocol states apart")]
pub struct ClientCapabilities {
    /// `fs/read_text_file`.
    pub fs_read: bool,
    /// `fs/write_text_file`.
    pub fs_write: bool,
    /// `terminal/*`.
    pub terminal: bool,
    /// The client can run an auth method of kind [`AuthMethodKind::Terminal`] in a terminal of its own.
    pub auth_terminal: bool,
}

/// What the agent says it can do.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Plain)]
#[kind(name = "aether.acp.agent_capabilities")]
#[allow(clippy::struct_excessive_bools, reason = "each is one of ACP's capabilities, which the protocol states apart")]
pub struct AgentCapabilities {
    /// It takes `session/load`.
    pub load_session: bool,
    /// A prompt may hold an image.
    pub prompt_image: bool,
    /// A prompt may hold audio.
    pub prompt_audio: bool,
    /// It connects to MCP servers over HTTP.
    pub mcp_http: bool,
    /// It connects to MCP servers over SSE.
    pub mcp_sse: bool,
}

/// What `initialize` asks: the protocol version the client speaks, who it is, and what it offers.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.acp.initialize_params")]
pub struct InitializeParams {
    pub protocol_version: u16,
    pub client_info: Option<ClientInfo>,
    pub client_capabilities: ClientCapabilities,
}

impl InitializeParams {
    /// The latest version the machine speaks, this engine as the client, offering `client_capabilities`.
    #[must_use]
    pub fn new(client_capabilities: ClientCapabilities) -> Self {
        Self { protocol_version: PROTOCOL_VERSION, client_info: Some(ClientInfo::engine()), client_capabilities }
    }
}

/// What `initialize` answers: the version the agent chose, what it can do, and how it may be logged in to.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.acp.initialize_result")]
pub struct InitializeResult {
    pub protocol_version: u16,
    pub agent_capabilities: AgentCapabilities,
    pub auth_methods: Vec<AuthMethod>,
}

/// One variable of an environment: one a terminal auth method runs with, or one an agent or an MCP server is started
/// with.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.acp.env_var")]
pub struct EnvVar {
    pub name: Str,
    pub value: Str,
}

/// One way the agent may be logged in to.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.acp.auth_method")]
pub struct AuthMethod {
    /// What `authenticate` names it by.
    pub id: Str,
    pub name: Str,
    pub description: Option<Str>,
    pub kind: AuthMethodKind,
}

/// How an auth method is run.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.acp.auth_method_kind")]
pub enum AuthMethodKind {
    /// The agent runs it itself, when asked to `authenticate` with it.
    Agent,
    /// The client runs the agent's own program again in a terminal, with these arguments and this environment, where
    /// a person logs in; only a client offering [`ClientCapabilities::auth_terminal`] can.
    Terminal { args: Vec<Str>, env: Vec<EnvVar> },
}

/// What `authenticate` asks: log in with the method named.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.acp.authenticate_params")]
pub struct AuthenticateParams {
    pub method_id: Str,
}
