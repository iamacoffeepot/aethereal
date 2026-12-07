//! What a connection tells its listener as its agent runs (ADR-0070).

use crate::protocol::{PermissionRequest, SessionUpdate};
use aethereal_actor::protocol;
use aethereal_data::{Plain, Str};
use aethereal_process::ExitStatus;
use aethereal_tcp::HungUp;

/// One thing a connection tells its listener.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.acp.event")]
pub enum AcpEvent {
    /// The agent told an update of a session.
    Update(SessionUpdate),
    /// The agent asks for a permission: the listener answers it with
    /// [`AnswerPermission`](crate::AnswerPermission), or cancels the turn.
    PermissionRequested(PermissionRequest),
    /// A line the agent wrote to its stderr, as it ran.
    StderrLine(Str),
    /// The connection has ended, as `reason` says: every request waiting was answered `Disconnected`, and nothing
    /// more is told.
    Disconnected { reason: DisconnectReason },
}

/// Why a connection ended.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.acp.disconnect_reason")]
pub enum DisconnectReason {
    /// It was asked to [`Close`](crate::Close).
    Closed,
    /// Its agent's program exited, as `status` says, and its output has ended.
    Exited { status: ExitStatus },
    /// The byte stream it reads ended, as `how` says, under a connection attached to a transport or whose program
    /// had not yet been told exited.
    HungUp { how: HungUp },
}

/// What a connection's listener takes: each [`AcpEvent`] (ADR-0070). It is named in
/// [`OpenConnection`](crate::OpenConnection) by a reference to it of this protocol.
#[protocol(AcpEvent)]
pub struct AcpEvents;
