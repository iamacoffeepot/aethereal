//! The ACP capability over a byte stream (ADR-0070): the root, [`Acp`], that starts an agent a trusted profile names as
//! a program beneath `Processes` (ADR-0040), or attaches to a stream it is handed, and an [`AcpConnection`] beneath it
//! for each agent, which pumps ACP or Claude `stream-json` newline-delimited frames through its protocol machine.

mod acp;
mod connection;
mod events;
mod settings;
#[cfg(test)]
mod tests;

pub use crate::acp::Acp;
pub use acp::Waiting;
pub use acp::{
    AcpStartError, AttachTransport, LaunchOutcome, Launched, OpenConnection, Opened, ProbeAgent, ProbeResult, Probing,
};
pub use connection::{
    AcpConnection, AnswerPermission, Authenticate, Cancel, ClaudeLaunchMode, Close, ConnectionConfig, Initialize,
    Launch, LoadSession, MintingClaudeSession, NewSession, Plan, Prompt, Sending, SetSessionConfigOption, Starting,
};
pub use events::{AcpEvent, AcpEvents, DisconnectReason};
pub use settings::{AcpSettings, AgentProfile, AgentProtocol, NamedProfile};
