//! MCP's Streamable HTTP on the wire, with no actor in it (ADR-0037): the JSON-RPC 2.0 envelope a request's body
//! holds, the standard error codes, the replies a server answers with, and a router for a server that negotiates its
//! revision, for a program that serves MCP's clients its own tools beside `Mcp`.
//!
//! [`Mcp`](crate::Mcp) reads its requests' envelopes and writes its errors here too, and holds to its one revision,
//! `2026-07-28`, and its headers on top. [`route_negotiated`] instead answers the handshake of every revision in
//! [`VERSIONS`], and reads no header: a client of an earlier revision connects to it, and the program whose stack
//! serves it checks the request's `Origin` before it reads the body, with
//! [`origin`](aethereal_http::stack::origin), and decides each call itself.

mod envelope;
mod negotiated;
mod reply;
#[cfg(test)]
mod tests;

pub use envelope::{Envelope, INVALID_PARAMS, INVALID_REQUEST, Id, METHOD_NOT_FOUND, PARSE_ERROR};
pub use negotiated::{LATEST, ServerInfo, VERSIONS, WireRouted, WireTool, route_negotiated};
pub use reply::{Content, WireReply, error, tool_content, tool_result};
