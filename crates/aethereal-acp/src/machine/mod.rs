//! The machine: ACP over JSON-RPC 2.0 with no I/O (ADR-0070). It is told each frame the agent sent, as text, and
//! answers with what the frame meant; each request the client makes is written as a frame into its outbox, which
//! whoever holds the transport takes and sends. It correlates each response to the request it answers, answers the
//! agent's requests the client offers nothing for, and keeps the agent's permission requests until they are answered.

mod decode;
mod encode;
#[cfg(test)]
mod tests;

use crate::protocol::{
    AuthenticateParams, Authenticated, CancelParams, ConfigOptionSet, InitializeParams, Initialized, LoadSessionParams,
    NewSessionParams, PermissionDecision, PermissionRequest, PromptParams, Prompted, RpcId, SessionOpened,
    SessionUpdate, SetSessionConfigOptionParams,
};
use aethereal_data::{Budget, JsonObject, JsonView, Key, Plain, Str, read_json, text};
use core::{fmt, mem};
use std::collections::BTreeMap;

/// The protocol version the machine asks for, the latest it speaks.
pub const PROTOCOL_VERSION: u16 = 1;

/// Every protocol version the machine speaks: an agent that chooses another in `initialize` is refused.
pub const SUPPORTED_VERSIONS: [u16; 2] = [1, 2];

/// JSON-RPC's code for a method the receiver does not have.
const METHOD_NOT_FOUND: i32 = -32601;

/// JSON-RPC's code for params that do not read.
const INVALID_PARAMS: i32 = -32602;

/// The id of a request the client made: its count among the machine's requests, as written in its frame.
#[derive(Debug, Clone, Copy, Plain, Key)]
pub struct RequestId(u64);

impl RequestId {
    /// Builds a request id from its monotonic sequence count.
    #[must_use]
    pub const fn from_raw(id: u64) -> Self {
        Self(id)
    }

    /// The id's count.
    #[must_use]
    pub const fn get(self) -> u64 {
        self.0
    }
}

/// A request of the client's that the agent has not answered: what it asked, so its result is read as that.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
enum Pending {
    Initialize,
    Authenticate,
    NewSession,
    /// A load of the session `session_id`, whose result does not name it.
    LoadSession {
        session_id: Str,
    },
    SetConfigOption,
    Prompt,
}

/// What a request of the client's came to, as the request it was.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Answer {
    Initialize(Initialized),
    Authenticate(Authenticated),
    NewSession(SessionOpened),
    LoadSession(SessionOpened),
    SetConfigOption(ConfigOptionSet),
    Prompt(Prompted),
}

/// What a frame from the agent meant.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MachineEvent {
    /// The agent answered the client's request `id`.
    Answered { id: RequestId, answer: Answer },
    /// The agent told an update of a session.
    Update(SessionUpdate),
    /// The agent asks for a permission, which the client answers with [`AcpMachine::answer_permission`].
    PermissionRequested(PermissionRequest),
}

/// Why a frame from the agent meant nothing, or a call made of the machine could not be made. None ends the machine:
/// the frame is passed over, and the next is read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProtocolError {
    /// The frame is not one JSON-RPC 2.0 message, or a message the client takes does not read as ACP's, as `detail`
    /// says.
    Malformed { detail: Str },
    /// A response to no request of the client's still waiting, its id as it was written.
    UnknownResponse { id: Str },
    /// An answer to a permission request the agent did not make, or one answered already.
    UnknownPermission,
}

impl fmt::Display for ProtocolError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Malformed { detail } => write!(formatter, "a malformed message: {detail}"),
            Self::UnknownResponse { id } => write!(formatter, "a response to no request waiting, id {id}"),
            Self::UnknownPermission => formatter.write_str("an answer to no permission request waiting"),
        }
    }
}

/// A malformed message, as `detail` says.
const fn malformed(detail: Str) -> ProtocolError {
    ProtocolError::Malformed { detail }
}

/// The client's side of one ACP connection, with no I/O (ADR-0070).
///
/// Each request it is asked to make is written as one frame, a JSON-RPC 2.0 message with no newline, into its outbox,
/// and answered with its [`RequestId`]; [`take_frames`](Self::take_frames) empties the outbox, in order, for whoever
/// sends them. Each frame the agent sent is handed to [`receive_frame`](Self::receive_frame), which answers with the
/// events it meant: a response correlated to its request and read as that request's result, an update of a session,
/// or a permission request, which waits for [`answer_permission`](Self::answer_permission). A request of the agent's
/// the client offers nothing for is answered as JSON-RPC's method not found, and a notification it does not know is
/// passed over.
#[derive(Debug, Default, Plain)]
pub struct AcpMachine {
    next: u64,
    pending: BTreeMap<RequestId, Pending>,
    permissions: Vec<Asked>,
    outbox: Vec<Str>,
}

/// A permission request of the agent's not yet answered, and the session it is of.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
struct Asked {
    id: RpcId,
    session_id: Str,
}

impl AcpMachine {
    /// A machine with nothing asked.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Asks `initialize`.
    pub fn initialize(&mut self, params: &InitializeParams) -> RequestId {
        self.request(Pending::Initialize, "initialize", |object| encode::initialize(object, params))
    }

    /// Asks `authenticate`.
    pub fn authenticate(&mut self, params: &AuthenticateParams) -> RequestId {
        self.request(Pending::Authenticate, "authenticate", |object| {
            object.text("methodId", &params.method_id);
        })
    }

    /// Asks `session/new`.
    pub fn new_session(&mut self, params: &NewSessionParams) -> RequestId {
        self.request(Pending::NewSession, "session/new", |object| encode::new_session(object, params))
    }

    /// Asks `session/load`.
    pub fn load_session(&mut self, params: &LoadSessionParams) -> RequestId {
        let pending = Pending::LoadSession { session_id: params.session_id.clone() };

        self.request(pending, "session/load", |object| encode::load_session(object, params))
    }

    /// Asks `session/set_config_option`.
    pub fn set_session_config_option(&mut self, params: &SetSessionConfigOptionParams) -> RequestId {
        self.request(Pending::SetConfigOption, "session/set_config_option", |object| {
            encode::set_session_config_option(object, params);
        })
    }

    /// Asks `session/prompt`.
    pub fn prompt(&mut self, params: &PromptParams) -> RequestId {
        self.request(Pending::Prompt, "session/prompt", |object| encode::prompt(object, params))
    }

    /// Tells `session/cancel`, and answers every permission request of the session still waiting as cancelled, as ACP
    /// asks of a client that cancels.
    pub fn cancel(&mut self, params: &CancelParams) {
        let frame = encode::notification("session/cancel", |object| {
            object.text("sessionId", &params.session_id);
        });
        self.outbox.push(frame);
        let (cancelled, kept) =
            self.permissions.drain(..).partition::<Vec<_>, _>(|asked| asked.session_id == params.session_id);
        self.permissions = kept;
        for asked in cancelled {
            self.outbox.push(encode::permission_answer(&asked.id, &PermissionDecision::Cancelled));
        }
    }

    /// Answers the agent's permission request `id` with `decision`.
    ///
    /// # Errors
    ///
    /// [`ProtocolError::UnknownPermission`] when no request of that id waits: none was made, or it was answered.
    pub fn answer_permission(&mut self, id: &RpcId, decision: &PermissionDecision) -> Result<(), ProtocolError> {
        let Some(at) = self.permissions.iter().position(|asked| asked.id == *id) else {
            return Err(ProtocolError::UnknownPermission);
        };
        self.permissions.remove(at);
        self.outbox.push(encode::permission_answer(id, decision));

        Ok(())
    }

    /// Every frame written and not yet taken, in the order written, each one JSON-RPC message with no newline.
    pub fn take_frames(&mut self) -> Vec<Str> {
        mem::take(&mut self.outbox)
    }

    /// The connection has ended: every request still waiting is answered by no one, and is answered with each id
    /// here, in order, as the requests were made; every permission request waiting is forgotten.
    pub fn disconnect(&mut self) -> Vec<RequestId> {
        self.permissions.clear();
        self.outbox.clear();

        mem::take(&mut self.pending).into_keys().collect()
    }

    /// How many of the client's requests wait on the agent.
    #[must_use]
    pub fn pending(&self) -> usize {
        self.pending.len()
    }

    /// What the frame `frame` from the agent meant.
    ///
    /// # Errors
    ///
    /// Why it meant nothing: it is not one JSON-RPC 2.0 message, it answers no request waiting, or a message the
    /// client takes does not read as ACP's. A request of the agent's whose params do not read is answered so, as well.
    pub fn receive_frame(&mut self, frame: &str) -> Result<Vec<MachineEvent>, ProtocolError> {
        let tree = read_json(frame, &mut Budget::for_json(frame)).map_err(|_| malformed(text!("not JSON")))?;
        let message = JsonView::root(&tree);
        if message.members().is_none() {
            return Err(malformed(text!("not an object")));
        }
        let is_v2 = message.field("jsonrpc").and_then(|value| value.text()) == Some("2.0");
        if !is_v2 {
            return Err(malformed(text!("not JSON-RPC 2.0")));
        }
        let method = message.field("method").and_then(|value| value.text());
        let id = message.field("id");

        match (method, id) {
            (Some(method), Some(id)) => self.requested(method, id, message.field("params")),
            (Some(method), None) => notified(method, message.field("params")),
            (None, Some(id)) => self.responded(id, message),
            (None, None) => Err(malformed(text!("neither a request, a notification, nor a response"))),
        }
    }

    /// Writes the request `method` into the outbox, its params written by `params`, waiting as `pending`.
    fn request(&mut self, pending: Pending, method: &str, params: impl FnOnce(&mut JsonObject<'_>)) -> RequestId {
        let id = RequestId(self.next);
        self.next += 1;
        self.outbox.push(encode::request(id, method, params));
        self.pending.insert(id, pending);

        id
    }

    /// The agent's request `method`, of id `id`: a permission request is kept and handed on; any other is answered
    /// method not found, as the client offers the agent nothing else.
    fn requested(
        &mut self,
        method: &str,
        id: JsonView<'_, '_>,
        params: Option<JsonView<'_, '_>>,
    ) -> Result<Vec<MachineEvent>, ProtocolError> {
        let Some(id) = decode::rpc_id(id) else {
            return Err(malformed(text!("a request's id is neither an integer nor a string")));
        };
        if method != "session/request_permission" {
            self.outbox.push(encode::error(&id, METHOD_NOT_FOUND, "Method not found"));
            return Ok(Vec::new());
        }
        let request = match params.map(|params| decode::permission(id.clone(), params)) {
            Some(Ok(request)) => request,
            Some(Err(why)) => {
                self.outbox.push(encode::error(&id, INVALID_PARAMS, "Invalid params"));
                return Err(why);
            }
            None => {
                self.outbox.push(encode::error(&id, INVALID_PARAMS, "Invalid params"));
                return Err(malformed(text!("a permission request has no params")));
            }
        };
        self.permissions.push(Asked { id: request.request_id.clone(), session_id: request.session_id.clone() });

        Ok(vec![MachineEvent::PermissionRequested(request)])
    }

    /// The agent's response of id `id`: the result or the error of the request it answers.
    fn responded(
        &mut self,
        id: JsonView<'_, '_>,
        message: JsonView<'_, '_>,
    ) -> Result<Vec<MachineEvent>, ProtocolError> {
        let unknown = || ProtocolError::UnknownResponse { id: Str::copy_str(id.json().as_str()) };
        let Some(request) = decode::request_id(id) else {
            return Err(unknown());
        };
        let Some(pending) = self.pending.remove(&request) else {
            return Err(unknown());
        };
        let answer = decode::answer(&pending, message);

        Ok(vec![MachineEvent::Answered { id: request, answer }])
    }
}

/// The agent's notification `method`: an update of a session is handed on, and any other passed over, as ACP lets an
/// agent add notifications a client need not know.
fn notified(method: &str, params: Option<JsonView<'_, '_>>) -> Result<Vec<MachineEvent>, ProtocolError> {
    if method != "session/update" {
        return Ok(Vec::new());
    }
    let Some(params) = params else {
        return Err(malformed(text!("an update has no params")));
    };

    Ok(vec![MachineEvent::Update(decode::update(params)?)])
}
