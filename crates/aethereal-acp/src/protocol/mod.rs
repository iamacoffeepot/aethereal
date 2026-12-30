//! ACP's vocabulary as typed values (ADR-0070): what the client asks, what the agent answers, and what the agent tells
//! or asks of the client as a turn runs. Each is plain data, so it crosses mail as it is; the machine writes each to
//! and reads each from ACP's JSON.

mod answers;
mod handshake;
mod permission;
mod profile_name;
mod prompt;
mod session;
mod update;

pub use answers::{
    AUTH_REQUIRED, Authenticated, ConfigOptionSet, Initialized, Prompted, RequestFailure, RpcError, SessionOpened,
};
pub use handshake::{
    AgentCapabilities, AuthMethod, AuthMethodKind, AuthenticateParams, ClientCapabilities, ClientInfo, EnvVar,
    InitializeParams, InitializeResult,
};
pub use permission::{PermissionDecision, PermissionOption, PermissionRequest, RpcId};
pub use profile_name::{AgentProfileName, InvalidProfileName, PROFILE_NAME_BYTES};
pub use prompt::{AcpStopReason, AcpUsage, CancelParams, PromptContent, PromptOutcome, PromptParams};
pub use session::{
    LoadSessionParams, McpHeader, McpServer, NewSessionParams, SessionCreated, SetSessionConfigOptionParams,
    ToolLoading,
};
pub use update::{PlanEntry, SessionUpdate};
