//! A session: opened new or loaded, in a working directory, with the MCP servers the agent is to connect to (ADR-0070).

use super::EnvVar;
use aethereal_data::{Plain, Str};

/// One header an MCP server over HTTP is sent, as a bearer token is.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.acp.mcp_header")]
pub struct McpHeader {
    pub name: Str,
    pub value: Str,
}

/// When an agent is shown the tools of an MCP server, each with the schema of its arguments. An agent that knows no such
/// choice does as it always does.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.acp.tool_loading")]
pub enum ToolLoading {
    /// As the agent chooses, which may be by name alone, each schema read only once the agent looks for it.
    AgentChoice,
    /// As the session opens, so the agent calls a tool without looking its schema up first: for a few tools used often,
    /// as every schema takes its part of the agent's context.
    Upfront,
}

/// An MCP server the agent connects to for a session.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.acp.mcp_server")]
pub enum McpServer {
    /// One the agent reaches over HTTP, sending it `headers`, its tools shown as `loading` says; only an agent whose
    /// capabilities say `mcp_http` takes it.
    Http { name: Str, url: Str, headers: Vec<McpHeader>, loading: ToolLoading },
    /// One the agent starts itself, as a program it speaks to over its stdio.
    Stdio { name: Str, command: Str, args: Vec<Str>, env: Vec<EnvVar> },
}

/// What `session/new` asks: a session working in `cwd`, an absolute path, with these MCP servers.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.acp.new_session_params")]
pub struct NewSessionParams {
    pub cwd: Str,
    pub mcp_servers: Vec<McpServer>,
}

/// What `session/load` asks: the session `session_id` again, working in `cwd`, with these MCP servers. Only an agent
/// whose capabilities say `load_session` takes it.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.acp.load_session_params")]
pub struct LoadSessionParams {
    pub session_id: Str,
    pub cwd: Str,
    pub mcp_servers: Vec<McpServer>,
}

/// A session opened, new or loaded: its id, and the modes and models it offers, each by its id, with the one it is in
/// when it says.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.acp.session_created")]
pub struct SessionCreated {
    pub session_id: Str,
    pub current_mode: Option<Str>,
    pub available_modes: Vec<Str>,
    pub current_model: Option<Str>,
    pub available_models: Vec<Str>,
}

/// What `session/set_config_option` asks: sets one config option (`thought_level`, `model`, `mode`) on an open session.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.acp.set_session_config_option_params")]
pub struct SetSessionConfigOptionParams {
    pub session_id: Str,
    pub config_id: Str,
    pub value: Str,
}
