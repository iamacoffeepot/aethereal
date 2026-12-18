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

/// An MCP server the agent connects to for a session.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.acp.mcp_server")]
pub enum McpServer {
    /// One the agent reaches over HTTP, sending it `headers`; only an agent whose capabilities say `mcp_http` takes it.
    Http { name: Str, url: Str, headers: Vec<McpHeader> },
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
