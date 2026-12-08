//! Outbound HTTPS: the effect a sampled program asks to fetch from a server over TLS, sent with a secret its host lends
//! by name, which the program never sees (ADR-0064, §7; ADR-0067, §5).
//!
//! The program asks with an [`HttpsRequest`], through [`HttpsEnv::https_fetch`], and is answered an [`HttpsOutcome`]:
//! the response whole, or why there is none. A request names a secret only by its name in the host's store, and how it
//! is written, as an [`HttpsAuth`]: the host's handler borrows its bytes for the one request, over TLS alone, in the
//! scope of the server dialed, and scrubs it from the response's body before the program reads it.
//!
//! The contract is plain data a module built for WebAssembly writes and reads. What serves it is the host's: behind the
//! `https` feature, `HttpsEffects`, which serves it over the HTTP capability's client.

#[cfg(feature = "https")]
mod handler;

#[cfg(feature = "https")]
pub use handler::{HttpsDialing, HttpsEffects, HttpsEffectsConfig, HttpsFetching};

use aethereal_bloomery_program::{Effect, EffectError, Env, ListsEffect, Sampled};
use aethereal_data::{Plain, Str, text};
use alloc::vec::Vec;
use core::error::Error;
use core::fmt;
use core::future::Future;

/// The port a server over TLS is at by default (RFC 9110 §4.2.2).
pub const HTTPS_PORT: u16 = 443;

/// A request's method (RFC 9110 §9): those a host's client writes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.effects.https.method")]
pub enum HttpsMethod {
    Get,
    Head,
    Post,
    Put,
    Delete,
    Patch,
    Options,
}

/// One header of a request or a response.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.effects.https.header")]
pub struct HttpsHeader {
    /// Its name: a token, lowercased in a response.
    pub name: Str,
    /// Its value.
    pub value: Str,
}

impl HttpsHeader {
    /// The header `name: value`.
    #[must_use]
    pub const fn new(name: Str, value: Str) -> Self {
        Self { name, value }
    }
}

/// The secret a request is sent with, by its name in the host's store, and how it is written: never its bytes, which
/// the host lends for the one request, in the scope of the server dialed over TLS (ADR-0067, §5).
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.effects.https.auth")]
pub enum HttpsAuth {
    /// The header `header`, its value `prefix` then the secret: `x-api-key: <secret>` with no prefix, and
    /// `authorization: Bearer <secret>` with `Bearer `.
    Header {
        /// The secret's name in the host's store.
        secret: Str,
        /// The header it is written in.
        header: Str,
        /// What comes before it in the header's value.
        prefix: Str,
    },
    /// `authorization: Basic <credentials>`, the credentials `username:<secret>` in Base64 (RFC 7617).
    Basic {
        /// The username, which holds no `:`.
        username: Str,
        /// The secret's name in the host's store: the password.
        secret: Str,
    },
}

impl HttpsAuth {
    /// The secret named `secret` as a bearer token: `authorization: Bearer <secret>` (RFC 6750).
    #[must_use]
    pub fn bearer(secret: Str) -> Self {
        Self::Header { secret, header: text!("authorization"), prefix: text!("Bearer ") }
    }

    /// The secret named `secret` as the whole value of the header `header`, as `x-api-key: <secret>`.
    #[must_use]
    pub const fn header(secret: Str, header: Str) -> Self {
        Self::Header { secret, header, prefix: Str::empty() }
    }

    /// The secret named `secret` as the password of `username` in `Basic` credentials (RFC 7617).
    #[must_use]
    pub const fn basic(username: Str, secret: Str) -> Self {
        Self::Basic { username, secret }
    }
}

/// A request a sampled program asks its host to fetch over TLS, answered with an [`HttpsOutcome`] (ADR-0064, §7).
///
/// The host dials `host` at `port` over TLS alone, checks the server's certificate names `host`, writes the request,
/// and reads its response whole within its own limits. The host writes `Host`, `Content-Length`, and `Connection`
/// itself, and refuses a request that names one of them.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.effects.https.request")]
pub struct HttpsRequest {
    /// The server's name, which its certificate must name, or an address written out.
    pub host: Str,
    /// The server's port: [`HTTPS_PORT`] unless it says otherwise.
    pub port: u16,
    pub method: HttpsMethod,
    /// The target's path: `/`, and what follows it up to the query.
    pub path: Str,
    /// What follows the target's `?`: empty for a target with no query.
    pub query: Str,
    /// In the order written.
    pub headers: Vec<HttpsHeader>,
    /// Empty for a request with no body.
    pub body: Vec<u8>,
    /// The secret it is sent with: none sends it as it is.
    pub auth: Option<HttpsAuth>,
}

impl HttpsRequest {
    /// A request of `method` for `path` on `host` at [`HTTPS_PORT`], with no query, header, body, or secret.
    #[must_use]
    pub const fn new(method: HttpsMethod, host: Str, path: Str) -> Self {
        Self {
            host,
            port: HTTPS_PORT,
            method,
            path,
            query: Str::empty(),
            headers: Vec::new(),
            body: Vec::new(),
            auth: None,
        }
    }

    /// The same request, to the server at `port`.
    #[must_use]
    pub fn at_port(self, port: u16) -> Self {
        Self { port, ..self }
    }

    /// The same request, its target's query `query`.
    #[must_use]
    pub fn with_query(self, query: Str) -> Self {
        Self { query, ..self }
    }

    /// The same request, with the header `header` after those it has.
    #[must_use]
    pub fn with_header(mut self, header: HttpsHeader) -> Self {
        self.headers.push(header);
        self
    }

    /// The same request, its body `body`.
    #[must_use]
    pub fn with_body(self, body: Vec<u8>) -> Self {
        Self { body, ..self }
    }

    /// The same request, sent with the secret `auth` names.
    #[must_use]
    pub fn with_auth(self, auth: HttpsAuth) -> Self {
        Self { auth: Some(auth), ..self }
    }
}

/// A response the host read whole.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.effects.https.reply")]
pub struct HttpsReply {
    /// Its status code, whichever it is.
    pub status: u16,
    /// In the order sent, duplicates kept, each name lowercased.
    pub headers: Vec<HttpsHeader>,
    /// Its body, scrubbed of the secret the request was sent with when it is not compressed.
    pub body: Vec<u8>,
}

/// Why the host's store did not lend the secret a request was to be sent with, or did not scrub it from the response:
/// nothing was sent, or nothing of the response is handed back (ADR-0067).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.effects.https.auth_error")]
pub enum HttpsAuthError {
    /// The host serves no store, or its store holds no key to open secrets with.
    Unavailable,
    /// No secret has that name.
    NotFound,
    /// The secret's policy does not allow the server dialed.
    ScopeDenied,
    /// The secret's bytes would not write as the request says.
    Invalid,
    /// The store's storage failed.
    Io,
}

/// Why a request was answered with no response. Each says what failed, and never holds a secret's bytes.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.effects.https.error")]
pub enum HttpsError {
    /// The request would not write, and nothing was sent: its host, a header, its target, or the name of its secret.
    InvalidRequest {
        /// What of it.
        detail: Str,
    },
    /// The server was not reached: its name found no address, nothing answered, its TLS handshake failed, or the host
    /// serves no outbound TLS.
    Unreached {
        /// Why.
        detail: Str,
    },
    /// The secret the request was to be sent with was not lent, or not scrubbed from the response.
    Auth(HttpsAuthError),
    /// The server was reached, and no response came whole: it hung up, broke HTTP's rules, or went past a limit.
    Failed {
        /// Why.
        detail: Str,
    },
}

impl fmt::Display for HttpsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidRequest { detail } => write!(f, "the request would not write: {detail}"),
            Self::Unreached { detail } => write!(f, "the server was not reached: {detail}"),
            Self::Auth(error) => write!(f, "the request's secret was not lent: {error:?}"),
            Self::Failed { detail } => write!(f, "no response came whole: {detail}"),
        }
    }
}

impl Error for HttpsError {}

/// What an [`HttpsRequest`] came to: the response whole, or why there is none.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.effects.https.outcome")]
pub enum HttpsOutcome {
    /// The response, whichever its status.
    Ok(HttpsReply),
    /// Why there is none.
    Err(HttpsError),
}

impl HttpsOutcome {
    /// The response, or why there is none, as a `Result`.
    ///
    /// # Errors
    ///
    /// The [`HttpsError`] it holds, when it holds no response.
    pub fn into_result(self) -> Result<HttpsReply, HttpsError> {
        match self {
            Self::Ok(reply) => Ok(reply),
            Self::Err(error) => Err(error),
        }
    }
}

impl Effect for HttpsRequest {
    type Request = Self;
    type Reply = HttpsOutcome;
}

/// How a sampled program declaring [`HttpsRequest`] asks for one: the effect, through its environment.
pub trait HttpsEnv<I> {
    /// Asks the host to fetch `request` over TLS, and answers with what it came to. The run is held suspended, and no
    /// thread, until the host answers.
    fn https_fetch(&mut self, request: &HttpsRequest) -> impl Future<Output = Result<HttpsOutcome, EffectError>>;
}

impl<E: ListsEffect<HttpsRequest, I>, I> HttpsEnv<I> for Env<Sampled<E>> {
    fn https_fetch(&mut self, request: &HttpsRequest) -> impl Future<Output = Result<HttpsOutcome, EffectError>> {
        self.effect::<HttpsRequest, I>(request)
    }
}
