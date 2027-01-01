//! What each request of the client's came to: its result, or why there is none (ADR-0070).

use super::{InitializeResult, PromptOutcome, SessionCreated};
use aethereal_data::{Json, Plain, Str};
use core::fmt;

/// JSON-RPC's code for an agent that wants to be logged in to before it goes on, ACP's `auth_required`.
pub const AUTH_REQUIRED: i32 = -32000;

/// An error the agent answered a request with.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.acp.rpc_error")]
pub struct RpcError {
    pub code: i32,
    pub message: Str,
    pub data: Option<Json>,
}

impl RpcError {
    /// Whether the agent wants to be logged in to, with one of its auth methods, before it takes the request.
    #[must_use]
    pub const fn is_auth_required(&self) -> bool {
        self.code == AUTH_REQUIRED
    }
}

/// Why a request came to no result.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.acp.request_failure")]
pub enum RequestFailure {
    /// The agent answered with an error.
    Rpc(RpcError),
    /// The agent chose a protocol version the machine does not speak.
    UnsupportedVersion { version: u64 },
    /// The agent's result does not read as ACP's, as `detail` says.
    Malformed { detail: Str },
    /// The connection ended before the agent answered.
    Disconnected,
}

/// What the request came to, for a reader.
impl fmt::Display for RequestFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Rpc(error) => write!(f, "error {}: {}", error.code, error.message),
            Self::UnsupportedVersion { version } => write!(f, "it speaks protocol version {version}"),
            Self::Malformed { detail } => write!(f, "its answer was malformed: {detail}"),
            Self::Disconnected => f.write_str("its connection ended"),
        }
    }
}

/// What `initialize` came to.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.acp.initialized")]
pub enum Initialized {
    Ready(InitializeResult),
    Failed(RequestFailure),
}

/// What `authenticate` came to.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.acp.authenticated")]
pub enum Authenticated {
    Done,
    Failed(RequestFailure),
}

/// What `session/new` or `session/load` came to.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.acp.session_opened")]
pub enum SessionOpened {
    Ready(SessionCreated),
    Failed(RequestFailure),
}

/// What `session/prompt` came to.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.acp.prompted")]
pub enum Prompted {
    Done(PromptOutcome),
    Failed(RequestFailure),
}

/// What `session/set_config_option` came to.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.acp.config_option_set")]
pub enum ConfigOptionSet {
    Done,
    Failed(RequestFailure),
}
