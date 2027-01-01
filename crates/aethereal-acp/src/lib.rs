//! The Agent Client Protocol client (ADR-0070): an engine speaks to a coding agent, as a client speaks to its server.
//!
//! The crate is two layers. Its core, always built, is the protocol's vocabulary, [`protocol`], [`AcpMachine`] (JSON-RPC
//! 2.0 ACP with no I/O), and [`ClaudeMachine`] (Claude CLI bidirectional `stream-json` with no I/O): each is handed
//! every frame the agent sent as text, answers with what the frame meant, and keeps the frames it has to send for
//! whoever writes them. [`NdjsonFramer`] cuts a byte stream into newline-delimited frames. The core depends on
//! `aethereal-data` alone, so any transport shares all of it.
//!
//! The feature `stdio`, on by default, adds the capability: one root, `Acp`, which starts an agent named by a
//! trusted profile of the host's settings as a program beneath `Processes` (ADR-0040), and speaks to it over its stdin
//! and stdout (ACP or Claude `stream-json`), or over a remote Streamable HTTP/SSE endpoint, through an
//! `AcpConnection`. A connection over any other byte stream that reads and writes as a TCP connection does is
//! attached the same way.
#![forbid(unsafe_code)]

mod claude;
mod machine;
mod ndjson;
pub mod protocol;
#[cfg(feature = "stdio")]
pub mod remote;
#[cfg(feature = "stdio")]
mod stdio;

pub use claude::{
    ClaudeMachine, ClaudeSessionTarget, build_cli_args, build_mcp_config_json, claude_capabilities,
    fallback_session_uuid, format_uuid_v4,
};
pub use machine::{AcpMachine, Answer, MachineEvent, PROTOCOL_VERSION, ProtocolError, RequestId, SUPPORTED_VERSIONS};
pub use ndjson::{DEFAULT_MAX_LINE_BYTES, FrameError, NdjsonFramer};
#[cfg(feature = "stdio")]
pub use remote::{
    ConnectingRemote, LoopbackBound, LoopbackRemoteAcp, LoopbackRemoteAcpStack, LoopbackRemoteConfig,
    LoopbackRemoteSnapshot, NamedRemoteProfile, OpenRemoteConnection, QueryLoopbackRemote, RemoteAgentProfile,
    RemoteChannel, RemoteEndpoint, RemoteEndpointError, RemoteScheme,
};
#[cfg(feature = "stdio")]
pub use stdio::{
    Acp, AcpConnection, AcpEvent, AcpEvents, AcpSettings, AcpStartError, AgentProfile, AgentProtocol, AnswerPermission,
    AttachTransport, Authenticate, Cancel, ClaudeLaunchMode, Close, ConnectionConfig, DisconnectReason, Initialize,
    Launch, LaunchOutcome, Launched, ListProfiles, LoadSession, MintingClaudeSession, NamedProfile, NewSession,
    OpenConnection, Opened, Plan, ProbeAgent, ProbeResult, Probing, ProfileList, Prompt, Sending,
    SetSessionConfigOption, Starting,
};
