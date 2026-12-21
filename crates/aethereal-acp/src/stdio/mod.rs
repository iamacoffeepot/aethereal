//! The ACP capability over a byte stream (ADR-0070): the root, [`Acp`], that starts an agent a trusted profile names as
//! a program beneath `Processes` (ADR-0040), or attaches to a stream it is handed, and an [`AcpConnection`] beneath it
//! for each agent, which pumps ACP's newline-delimited frames through the machine.

mod acp;
mod connection;
mod events;
mod settings;

pub use acp::{
    Acp, AcpStartError, AttachTransport, LaunchOutcome, Launched, ListProfiles, OpenConnection, Opened, ProbeAgent,
    ProbeResult, Probing, ProfileList,
};
pub use connection::{
    AcpConnection, AnswerPermission, Authenticate, Cancel, Close, ConnectionConfig, Initialize, Launch, LoadSession,
    NewSession, Plan, Prompt, Sending, SetSessionConfigOption, Starting,
};
pub use events::{AcpEvent, AcpEvents, DisconnectReason};
pub use settings::{AcpSettings, AgentProfile, NamedProfile};
