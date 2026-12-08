//! The peer session driver (ADR-0069, ADR-0070): runs each Möbius session whose driver is an external agent over the
//! Agent Client Protocol, and serves the session's tools back to that agent through the shared MCP root, `Mcp`, so a
//! tool the agent calls is requested, run, and settled in the journal exactly as an API session's is.
//!
//! [`AcpSessions`] follows the journal: every `SessionOpened` with an ACP driver is tracked, every `UserPrompted` for
//! one is sent to its agent by an [`AcpSession`] worker, and every `SessionCancelled` ends its worker and its agent.
//! Each worker offers its session's tools to `Mcp` in a scope of their own, which the root mints, and answers each call
//! of them as a tool's worker does. [`AcpStack`] is the port they are served on: one loopback HTTP stack whose first
//! layer, the root, lets a `POST /mcp` in only from a loopback origin and with the bearer of a session whose agent
//! runs, as that session's scope, and whose last is `Mcp`'s routes.

#![forbid(unsafe_code)]

mod lane;
mod locks;
mod mail;
mod permission;
mod root;
mod settings;
mod stack;
mod token;
mod tracker;
mod worker;

pub use mail::{AcpStreamEvent, AcpStreamEvents, StreamEvent, SubscribeStream};
pub use permission::{PermissionPolicy, Refusal, SERVER_NAME, Verdict};
pub use root::AcpSessions;
pub use settings::AcpSessionsSettings;
pub use stack::{AcpStack, defaults};
pub use token::Token;
pub use worker::{AcpSession, WorkerConfig};
