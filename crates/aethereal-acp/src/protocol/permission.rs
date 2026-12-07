//! What the agent asks of the client before a tool call runs, `session/request_permission`, and what the client
//! answers (ADR-0070).

use aethereal_data::{Json, Plain, Str};

/// The id of a JSON-RPC request: an integer or a string, as its sender wrote it, and written back as it was.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.acp.rpc_id")]
pub enum RpcId {
    Number(i64),
    Text(Str),
}

/// One choice the agent offers for a permission.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.acp.permission_option")]
pub struct PermissionOption {
    /// What the answer names it by.
    pub option_id: Str,
    pub name: Str,
    /// What it does, as ACP names it: `allow_once`, `allow_always`, `reject_once`, or `reject_always`.
    pub kind: Option<Str>,
}

/// A permission the agent asks for: the request it is, by its id, the session and the tool call it is for, and the
/// choices it offers.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.acp.permission_request")]
pub struct PermissionRequest {
    pub request_id: RpcId,
    pub session_id: Str,
    pub tool_call_id: Option<Str>,
    /// The programmatic identifier of the tool being invoked, when reported on this request.
    pub name: Option<Str>,
    pub title: Option<Str>,
    pub raw_input: Option<Json>,
    pub options: Vec<PermissionOption>,
}

/// What the client answers a permission with.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.acp.permission_decision")]
pub enum PermissionDecision {
    /// The choice `option_id`.
    Selected { option_id: Str },
    /// None: the turn is being cancelled.
    Cancelled,
}
