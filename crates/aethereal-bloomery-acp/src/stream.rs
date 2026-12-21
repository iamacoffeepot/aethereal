//! What a UI subscribes to (ADR-0069 §6, ADR-0070): what a session's agent says as it runs, told outside the journal
//! to each actor that asks the peer driver's root, a guest's as a native one's.

use crate::Refusal;
use aethereal_acp::protocol::{AuthMethod, SessionUpdate};
use aethereal_actor::{ProtocolRef, protocol};
use aethereal_bloomery_llm::{AgentProfileName, ExternalSessionId, ModeId, ModelId, SessionId};
use aethereal_data::{Bound, Plain, Str};

/// Tell `listener` what the session `session`'s agent says as it runs, outside the journal: asked of the root, which
/// watches the listener and forgets it once it ends. The session need not be opened yet: a subscriber that chooses its
/// session's id itself subscribes before it asks for the session, and hears its agent from its first word.
#[derive(Debug, Clone, PartialEq, Eq, Bound)]
#[kind(name = "bloomery.acp.subscribe_stream")]
pub struct SubscribeStream {
    pub session: SessionId,
    pub listener: ProtocolRef<AcpStreamEvents>,
}

/// Stop telling `listener` about `session`'s live agent stream.
#[derive(Debug, Clone, PartialEq, Eq, Bound)]
#[kind(name = "bloomery.acp.unsubscribe_stream")]
pub struct UnsubscribeStream {
    pub session: SessionId,
    pub listener: ProtocolRef<AcpStreamEvents>,
}

/// Models reported by an ACP provider when opening or loading a session.
#[derive(Debug, Clone, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.acp.reported_models")]
pub enum ReportedModels {
    #[default]
    Unspecified,
    Known {
        current: ModelId,
        available: Vec<ModelId>,
    },
}

/// Modes reported by an ACP provider when opening or loading a session.
#[derive(Debug, Clone, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.acp.reported_modes")]
pub enum ReportedModes {
    #[default]
    Unspecified,
    Known {
        current: ModeId,
        available: Vec<ModeId>,
    },
}

/// One thing a session's agent said as it ran, told to its subscribers and never journaled (ADR-0069 §6).
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.acp.stream_event")]
pub struct AcpStreamEvent {
    pub session: SessionId,
    pub event: StreamEvent,
}

/// What a session's agent said or how its provider connection transitioned.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.acp.stream")]
pub enum StreamEvent {
    /// An update of its turn: a chunk of its message or its thought, a tool call, its plan.
    Update(SessionUpdate),
    /// A line of its stderr.
    StderrLine(Str),
    /// The ACP session connected and reported its external session ID, models, and modes.
    SessionConnected {
        profile: AgentProfileName,
        external_session_id: ExternalSessionId,
        models: ReportedModels,
        modes: ReportedModes,
    },
    /// The idle ACP subprocess was stopped to reclaim memory; the durable session remains idle and resumes on demand.
    SessionHibernated,
    /// The provider was reachable, but `session/load` reported that `external_session_id` is no longer available.
    SessionDetached { external_session_id: ExternalSessionId, detail: Str },
    /// The configured ACP profile was missing or its CLI failed to start/initialize.
    ProviderUnavailable { profile: AgentProfileName, detail: Str },
    /// It refused a session until it is logged in, through one of `methods`: a UI offers a sign-in.
    AuthRequired { methods: Vec<AuthMethod>, detail: Str },
    /// It asked permission to run the call `tool_call_id` of `tool` and was refused, as `refusal` says: the call does
    /// not run, and a UI says why. `tool` is the call's programmatic name, or its title when the agent gave none.
    PermissionDenied { tool_call_id: Option<Str>, tool: Str, refusal: Refusal },
}

/// What a subscriber of a session's stream takes: each [`AcpStreamEvent`].
#[protocol(AcpStreamEvent)]
pub struct AcpStreamEvents;
