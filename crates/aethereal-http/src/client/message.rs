//! What a client is asked, and what it answers with (ADR-0035): a request whole, or a response streamed as it
//! arrives, and a connection switched to another protocol.

use super::write::{self, Lines};
use crate::http1::body::Broken;
use crate::{Header, HeaderName, Method, SecretAuth};
use aethereal_actor::{Bytes, ProtocolRef, Stream};
use aethereal_data::{Bound, BoundedStr, Plain, Str};
use aethereal_secrets::SecretError;
use aethereal_tcp::{HungUp, Writing};

/// A request a client writes: its method, its target, its headers, and its body. The client writes `Host`,
/// `Content-Length`, `Connection`, and `Upgrade` itself, and refuses a request that names one of them.
#[derive(Debug, Clone, PartialEq, Eq, Bound)]
#[kind(name = "aether.http.outgoing")]
pub struct Outgoing {
    pub method: Method,
    /// The target's path: `/`, and what follows it up to the query.
    pub path: Str,
    /// What follows the target's `?`: empty for a target with no query, and then no `?` is written.
    pub query: Str,
    /// In the order written.
    pub headers: Vec<Header>,
    /// Put by the asker: an empty blob for a request with no body.
    pub body: Bytes,
}

impl Outgoing {
    /// Whether a client writes it, sent with `auth` when it names a secret: its target and headers, and the header the
    /// secret is written in, checked as the client checks them before it sends anything. An asker that checks first
    /// learns a request would not write before it dials a server for it.
    ///
    /// # Errors
    ///
    /// Why it would not write: its target, or one of its headers, or the secret's.
    pub fn writable(&self, auth: Option<&SecretAuth>) -> Result<(), Unwritable> {
        write::check(Lines::from(self), &Switch::Stay)?;
        let Some(auth) = auth else {
            return Ok(());
        };

        auth.check(&self.headers)
    }
}

/// Asked of a client: write `request`, and answer with its response once its body is whole.
///
/// With `auth`, the request also carries the secret it names, in the header it says, over TLS alone (ADR-0067, §5):
/// the client borrows the secret from the host's store for this request, in the scope of the server it dialed, and
/// scrubs it from the response's body before answering, when the body is not compressed.
#[derive(Debug, Bound)]
#[kind(name = "aether.http.fetch")]
pub struct Fetch {
    pub request: Outgoing,
    /// The secret the request is sent with: none sends it as it is.
    pub auth: Option<SecretAuth>,
}

impl Fetch {
    /// A fetch of `request`, as it is.
    #[must_use]
    pub const fn new(request: Outgoing) -> Self {
        Self { request, auth: None }
    }

    /// A fetch of `request`, sent with the secret `auth` names.
    #[must_use]
    pub const fn authenticated(request: Outgoing, auth: SecretAuth) -> Self {
        Self { request, auth: Some(auth) }
    }
}

/// What a fetch came to.
#[derive(Debug, Bound)]
#[kind(name = "aether.http.fetched")]
pub enum Fetched {
    /// The response, its body whole.
    Whole(Reply),
    /// Why there is none.
    Failed(Failure),
}

/// A response a client read whole.
#[derive(Debug, Clone, PartialEq, Eq, Bound)]
#[kind(name = "aether.http.reply")]
pub struct Reply {
    /// Its status code, whichever it is: a client reads every status a server writes.
    pub status: u16,
    /// In the order sent, duplicates kept, each name lowercased.
    pub headers: Vec<Header>,
    /// Put by the client that read it: empty for a response with no body.
    pub body: Bytes,
}

/// A response's head, the first part of a response a client streams.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.http.reply_head")]
pub struct ReplyHead {
    pub status: u16,
    /// In the order sent, duplicates kept, each name lowercased.
    pub headers: Vec<Header>,
}

/// A client's stream of one response as it arrives (ADR-0017): opened with [`Follow`], its first part the response's
/// head and every later part its body's bytes, or, once the connection has switched protocols, the connection's own
/// bytes; ended with how it finished. The asker's credit paces it: the client reads its connection only while the
/// asker has credit, so a reader that falls behind holds the server back, and no body is ever held whole.
pub struct Receiving;

impl Stream for Receiving {
    type Open = Follow;
    type Part = Received;
    type Done = Finished;
}

/// What a client is asked to stream: the response to `request`, as `switch` says.
///
/// With `auth`, the request also carries the secret it names, as a [`Fetch`]'s does, and each part of the response's
/// body is scrubbed of it before it is sent on, when the body is not compressed. Each part is scrubbed alone, so a
/// secret split across two parts is not caught; nor is anything after a switch, which is the connection's own bytes.
#[derive(Debug, Bound)]
#[kind(name = "aether.http.follow")]
pub struct Follow {
    pub request: Outgoing,
    pub switch: Switch,
    /// The secret the request is sent with: none sends it as it is.
    pub auth: Option<SecretAuth>,
}

impl Follow {
    /// A stream of the response to `request`, as `switch` says, sent as it is.
    #[must_use]
    pub const fn new(request: Outgoing, switch: Switch) -> Self {
        Self { request, switch, auth: None }
    }

    /// A stream of the response to `request`, as `switch` says, sent with the secret `auth` names.
    #[must_use]
    pub const fn authenticated(request: Outgoing, switch: Switch, auth: SecretAuth) -> Self {
        Self { request, switch, auth: Some(auth) }
    }
}

/// Whether a request asks to switch its connection to another protocol (RFC 9110 §7.8).
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.http.switch")]
pub enum Switch {
    /// It does not: the response's body is streamed, and the client takes another request once it ends.
    Stay,
    /// It asks to switch to `protocol`, a token, written as `Connection: Upgrade` and `Upgrade: <protocol>`. A `101`, or
    /// a `2xx` whose body runs until the connection closes, as a server that takes over the connection answers, hands
    /// the asker the connection: its bytes come as parts, those that arrived with the head first, and it is written
    /// through the reference in [`Received::Switched`]. Any other response is streamed as with [`Switch::Stay`].
    To { protocol: ProtocolName },
}

/// The most bytes of the name of a protocol a request asks to switch to: a token such as `websocket`, `h2c`, or `tcp`,
/// the registered ones under 20 bytes (ADR-0062).
pub const PROTOCOL_NAME_BYTES: usize = 64;

/// The name of a protocol a request asks to switch to: a `Str` of at most [`PROTOCOL_NAME_BYTES`], inline up to 30
/// (ADR-0062).
pub type ProtocolName = BoundedStr<PROTOCOL_NAME_BYTES>;

/// One part of a streamed response.
#[derive(Debug, Bound)]
#[kind(name = "aether.http.received")]
pub enum Received {
    /// The response's head: every later part is its body's.
    Head(ReplyHead),
    /// The response's head, and the connection switched: every later part is the connection's own bytes, and
    /// `writing` writes to it and shuts it. HTTP is no longer read on it.
    Switched { head: ReplyHead, writing: ProtocolRef<Writing> },
    /// Bytes of the body, or of the connection once switched, in the order they came.
    Bytes(Bytes),
}

/// How a streamed response finished.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.http.finished")]
pub enum Finished {
    /// Its body ended where its framing said: the client takes another request.
    Whole,
    /// It ended with the connection, which hung up as `HungUp` says: the connection had switched, or the body was one
    /// that runs until the connection closes, or the asker stopped the stream. The client has closed.
    Closed(HungUp),
    /// Why it ended early.
    Failed(Failure),
}

/// Why a client answered no response.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.http.failure")]
pub enum Failure {
    /// A request is already out on the client: it takes one at a time.
    Busy,
    /// The request would not write, and nothing was sent.
    Unwritable(Unwritable),
    /// The connection holds too many bytes unsent to take the request, and nothing was sent.
    Full,
    /// The response does not parse, or breaks HTTP's rules. The client has closed.
    Malformed,
    /// The response is past a limit of the client's settings. The client has closed.
    TooLarge(Limit),
    /// The connection hung up before the response was whole, as `HungUp` says. The client has closed.
    HungUp(HungUp),
    /// The engine had no room to hold what the client wrote, and nothing was sent; or what it read, and the client has
    /// closed (ADR-0014).
    NoRoom,
    /// The request was to be sent with a secret, and the connection is not over TLS, so nothing was sent and the store
    /// was not asked: a secret never goes out in the clear (ADR-0067, §5).
    Insecure,
    /// The host's store did not lend the secret the request was to be sent with, as this says, and nothing was sent;
    /// or did not scrub it from the response's body, which then goes no further: a fetch is answered so, and a stream
    /// fails, and the client closes, as the rest of its response is left unread (ADR-0067).
    Auth(SecretError),
}

/// A body that breaks its framing does not parse, and a line of it past the most bytes of a head is too large.
impl From<Broken> for Failure {
    fn from(broken: Broken) -> Self {
        match broken {
            Broken::Malformed => Self::Malformed,
            Broken::LineTooLarge => Self::TooLarge(Limit::Head),
        }
    }
}

/// Why a request would not write.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.http.unwritable")]
pub enum Unwritable {
    /// The path does not start with `/`, or the path or query holds a byte a target cannot.
    Target,
    /// The header `name` is one the client writes itself, its name is not a token, or its value holds a control byte.
    Header { name: HeaderName },
    /// The protocol to switch to is not a token.
    Protocol,
}

/// Which of a client's limits a response went past.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.http.limit")]
pub enum Limit {
    /// Its head, or a line of its chunked body, is past `most_reply_head_bytes`.
    Head,
    /// Its body, read whole, is past `most_reply_body_bytes`.
    Body,
}
