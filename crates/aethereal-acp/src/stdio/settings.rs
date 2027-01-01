//! The ACP capability's settings: the agents the host trusts it to start, each a profile under a name (ADR-0070).

use crate::protocol::{AgentProfileName, ClientCapabilities, EnvVar};
use crate::remote::{NamedRemoteProfile, RemoteAgentProfile};
use aethereal_data::{Plain, Str, text};

/// Wire protocol spoken by a local stdio agent profile (ADR-0070).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Plain)]
#[kind(name = "aether.acp.agent_protocol")]
pub enum AgentProtocol {
    /// Agent Client Protocol (JSON-RPC 2.0 over newline-delimited stdio), e.g. `agy acp`.
    #[default]
    Acp,
    /// Claude Code CLI bidirectional newline-delimited `stream-json` over stdio.
    ClaudeStreamJson,
}

/// An agent the host trusts the capability to start: its program and arguments, the directory it runs in unless a
/// connection names one, the variables set over and removed from the host's environment, what the client offers it,
/// and the wire protocol it speaks. Only the host's settings make one: a caller names a profile, and never a program.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.acp.agent_profile")]
pub struct AgentProfile {
    /// The agent's program: a path, or a name looked up on the `PATH`.
    pub program: Str,
    pub args: Vec<Str>,
    /// The directory it runs in when a connection names none; the engine's own when this names none either.
    pub working_dir: Option<Str>,
    /// Variables set over the host's environment.
    pub env_set: Vec<EnvVar>,
    /// Variables removed from the host's environment, before those in `env_set` are set.
    pub env_remove: Vec<Str>,
    /// What the client offers the agent as it initializes.
    pub client_capabilities: ClientCapabilities,
    /// Wire dialect spoken over the agent's stdio pipes.
    pub protocol: AgentProtocol,
}

impl AgentProfile {
    /// The agent `agy`, run as `agy acp` in `working_dir`, offered none of the client's methods: it reads and writes
    /// files, and runs commands, itself.
    #[must_use]
    pub fn agy(working_dir: Option<Str>) -> Self {
        Self {
            program: text!("agy"),
            args: vec![text!("acp"), text!("--disable-telemetry"), text!("--include-default-customizations=false")],
            working_dir,
            env_set: Vec::new(),
            env_remove: Vec::new(),
            client_capabilities: ClientCapabilities::default(),
            protocol: AgentProtocol::Acp,
        }
    }

    /// Claude Code CLI (`claude`) speaking native bidirectional `stream-json`, with built-in tools stripped
    /// (`--tools ""`) so only scoped MCP tools provided per session via `--mcp-config` and `--strict-mcp-config` are
    /// exposed.
    #[must_use]
    pub fn claude(working_dir: Option<Str>) -> Self {
        Self {
            program: text!("claude"),
            args: vec![text!("--tools"), text!("")],
            working_dir,
            env_set: Vec::new(),
            env_remove: Vec::new(),
            client_capabilities: ClientCapabilities::default(),
            protocol: AgentProtocol::ClaudeStreamJson,
        }
    }
}

/// A profile under the name a connection asks for it by.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.acp.named_profile")]
pub struct NamedProfile {
    pub name: AgentProfileName,
    pub profile: AgentProfile,
}

/// The ACP capability's section, `acp`: the agents it may start, and the longest line it reads of one (ADR-0070).
#[derive(Plain, Debug, Clone, PartialEq, Eq)]
#[kind(name = "aether.acp.settings")]
#[settings]
pub struct AcpSettings {
    /// The agents it may start, each under its name; the first of a name is the one taken.
    pub profiles: Vec<NamedProfile>,
    /// Remote Streamable HTTP/WebSocket ACP agent profiles trusted by this host.
    pub remote_profiles: Vec<NamedRemoteProfile>,
    /// The most bytes of one line an agent writes, past which the line is dropped: room for an image in Base64.
    #[flag]
    pub max_line_bytes: u32,
}

impl Default for AcpSettings {
    fn default() -> Self {
        Self { profiles: Vec::new(), remote_profiles: Vec::new(), max_line_bytes: 16 * 1024 * 1024 }
    }
}

impl AcpSettings {
    /// These settings, with `profile` listed under `name` after those already listed.
    #[must_use]
    pub fn with_profile(mut self, name: AgentProfileName, profile: AgentProfile) -> Self {
        self.profiles.push(NamedProfile { name, profile });

        self
    }

    /// The local stdio profile listed under `name`: none when no profile is.
    #[must_use]
    pub fn profile(&self, name: &AgentProfileName) -> Option<&AgentProfile> {
        self.profiles.iter().find(|named| named.name == *name).map(|named| &named.profile)
    }

    /// The remote HTTP/WebSocket profile listed under `name`: none when none is configured.
    #[must_use]
    pub fn remote_profile(&self, name: &AgentProfileName) -> Option<&RemoteAgentProfile> {
        self.remote_profiles.iter().find(|named| named.name == *name).map(|named| &named.profile)
    }
}
