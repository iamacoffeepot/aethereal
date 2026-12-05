//! A program's HTTPS request read as the client's, every field checked before anything is dialed, and what the client
//! answers read back as the program's outcome, naming what failed and never a secret's bytes.

use crate::https::{HttpsAuth, HttpsAuthError, HttpsError, HttpsHeader, HttpsMethod, HttpsReply, HttpsRequest};
use aethereal_actor::{Answered, Bytes, Unanswered};
use aethereal_data::{Str, text};
use aethereal_http::{
    Connected, Failure, Header, HeaderName, HostName, Method, Outgoing, Peer, Reply, SecretAuth, Unwritable,
};
use aethereal_secrets::{SecretError, SecretName};

/// A request whose fields each read as the client's: all but its body, which the turn puts.
pub(super) struct Checked {
    peer: Peer,
    method: Method,
    path: Str,
    query: Str,
    headers: Vec<Header>,
    auth: Option<SecretAuth>,
}

/// A request ready to fetch: the server to dial over TLS, the request, and the secret it is sent with.
pub(super) struct Prepared {
    pub peer: Peer,
    pub request: Outgoing,
    pub auth: Option<SecretAuth>,
}

/// `request`'s fields read as the client's: its server over TLS, which is all a program's request is ever dialed over,
/// its headers, and its secret by its name in the host's store.
///
/// # Errors
///
/// [`HttpsError::InvalidRequest`] naming the first field that does not read.
pub(super) fn request(request: &HttpsRequest) -> Result<Checked, HttpsError> {
    let Ok(host) = HostName::new(request.host.clone()) else {
        return Err(invalid(&text!("the host {:?} is too long", request.host)));
    };
    let headers = request.headers.iter().map(header).collect::<Result<Vec<_>, _>>()?;
    let auth = request.auth.as_ref().map(auth).transpose()?;

    Ok(Checked {
        peer: Peer::Tls { host, port: request.port },
        method: method(request.method),
        path: request.path.clone(),
        query: request.query.clone(),
        headers,
        auth,
    })
}

impl Checked {
    /// The request ready to fetch, its body `body`.
    ///
    /// # Errors
    ///
    /// [`HttpsError::InvalidRequest`] when the client would not write it: its target, or one of its headers, or the
    /// secret's.
    pub(super) fn prepare(self, body: Bytes) -> Result<Prepared, HttpsError> {
        let Self { peer, method, path, query, headers, auth } = self;
        let request = Outgoing { method, path, query, headers, body };
        if let Err(why) = request.writable(auth.as_ref()) {
            return Err(invalid(&unwritable(&why)));
        }

        Ok(Prepared { peer, request, auth })
    }
}

/// `header` read as the client's.
fn header(header: &HttpsHeader) -> Result<Header, HttpsError> {
    let Ok(name) = HeaderName::new(header.name.clone()) else {
        return Err(invalid(&text!("the header name {:?} is too long", header.name)));
    };

    Ok(Header::new(name, header.value.clone()))
}

/// `auth` read as the client's: the secret by its name, and the header it is written in.
fn auth(auth: &HttpsAuth) -> Result<SecretAuth, HttpsError> {
    match auth {
        HttpsAuth::Header { secret, header, prefix } => {
            let Ok(header) = HeaderName::new(header.clone()) else {
                return Err(invalid(&text!("the secret's header name {header:?} is too long")));
            };
            Ok(SecretAuth::Header { secret: secret_name(secret)?, header, prefix: prefix.clone() })
        }
        HttpsAuth::Basic { username, secret } => Ok(SecretAuth::basic(username.clone(), secret_name(secret)?)),
    }
}

/// The secret named `name` in the host's store.
fn secret_name(name: &str) -> Result<SecretName, HttpsError> {
    SecretName::new(name).map_err(|_| invalid(&text!("the secret name {name:?} does not conform")))
}

/// `method` as the client writes it.
const fn method(method: HttpsMethod) -> Method {
    match method {
        HttpsMethod::Get => Method::Get,
        HttpsMethod::Head => Method::Head,
        HttpsMethod::Post => Method::Post,
        HttpsMethod::Put => Method::Put,
        HttpsMethod::Delete => Method::Delete,
        HttpsMethod::Patch => Method::Patch,
        HttpsMethod::Options => Method::Options,
    }
}

/// A request that would not write, as `detail` says.
fn invalid(detail: &Str) -> HttpsError {
    HttpsError::InvalidRequest { detail: detail.clone() }
}

/// What of a request the client would not write.
fn unwritable(why: &Unwritable) -> Str {
    match why {
        Unwritable::Target => text!("the target's path or query holds a byte a target cannot"),
        Unwritable::Header { name } => text!("the header {name:?} is one the host writes, not a token, or unclean"),
        Unwritable::Protocol => text!("the protocol to switch to is not a token"),
    }
}

/// The response `reply`, its body `body`, as the program reads it.
pub(super) fn reply(reply: Reply, body: Vec<u8>) -> HttpsReply {
    let headers = reply
        .headers
        .into_iter()
        .map(|header| HttpsHeader::new(Str::copy_str(header.name.as_str()), header.value))
        .collect();

    HttpsReply { status: reply.status, headers, body }
}

/// Why `Http` connected no client, as `answered` says: it did not open one.
pub(super) fn unreached(answered: &Answered<Connected>) -> HttpsError {
    let detail = match answered {
        Answered::Yes(Connected::Unreached(why)) => text!("{why:?}"),
        Answered::Yes(Connected::Full) => text!("the HTTP capability holds its most clients"),
        Answered::Yes(Connected::Unavailable) => text!("the host serves no outbound TLS"),
        Answered::Yes(Connected::Open { .. }) => text!("the client opened"),
        Answered::No(why) => text!("the HTTP capability did not answer: {why:?}"),
    };

    HttpsError::Unreached { detail }
}

/// Why a fetch was answered with no response, as `failure` says.
pub(super) fn failure(failure: Failure) -> HttpsError {
    match failure {
        Failure::Unwritable(why) => invalid(&unwritable(&why)),
        Failure::Auth(why) => HttpsError::Auth(auth_error(why)),
        Failure::Busy
        | Failure::Full
        | Failure::Malformed
        | Failure::TooLarge(_)
        | Failure::HungUp(_)
        | Failure::NoRoom
        | Failure::Insecure => HttpsError::Failed { detail: text!("{failure:?}") },
    }
}

/// Why a fetch's client answered nothing: it ended, or let it go.
pub(super) fn unanswered(why: Unanswered) -> HttpsError {
    HttpsError::Failed { detail: text!("the client did not answer: {why:?}") }
}

/// Why the host's store did not lend or scrub a secret, as the program reads it.
const fn auth_error(error: SecretError) -> HttpsAuthError {
    match error {
        SecretError::NotFound => HttpsAuthError::NotFound,
        SecretError::ScopeDenied => HttpsAuthError::ScopeDenied,
        SecretError::Invalid | SecretError::ReadOnly => HttpsAuthError::Invalid,
        SecretError::Io => HttpsAuthError::Io,
        SecretError::Unavailable | SecretError::Locked => HttpsAuthError::Unavailable,
    }
}
