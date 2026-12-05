//! A request sent with a secret the host's store lends for it, over TLS alone, and its response scrubbed of that secret
//! (ADR-0067, §5).
//!
//! The client checks all it can of an authenticated request in its turn, then runs an [`Inject`] job on `Io`, which
//! borrows the secret from the host's [`SecretStore`] in the scope of the server dialed and builds the request's head
//! with it, in a buffer wiped if it is dropped, put as a blob the client then writes: the job answers with the blob's
//! reference alone, so the secret crosses no mail and the client never holds its bytes. A response's body, or each part
//! of a streamed one, is scrubbed of the secret by a [`Scrub`] job before it goes further, when it is not compressed.

use super::write::{self, END, SEPARATORS_BYTES};
use crate::{Header, HeaderName, Unwritable, base64};
use aethereal_actor::{Bytes, Fault, Given, Job, Resource, Runner, Running};
use aethereal_data::{Bound, Plain, Str, bounded, text};
use aethereal_secrets::{SecretError, SecretName, SecretScope, SecretStore};
use core::mem;
use zeroize::Zeroizing;

/// The header `Basic` credentials are written in (RFC 7617).
const AUTHORIZATION: &str = "authorization";

/// What comes before `Basic` credentials in their header's value.
const BASIC: &str = "Basic ";

/// What comes before a bearer token in its header's value (RFC 6750).
const BEARER: &str = "Bearer ";

/// The secret a request is sent with, by its name in the host's store, and how it is written (ADR-0067, §5). It names
/// the secret and never holds it: the client borrows its bytes from the store for the one request, in the scope of the
/// server it dialed over TLS, so a secret goes only where its policy lets it.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.http.secret_auth")]
pub enum SecretAuth {
    /// The header `header`, its value `prefix` then the secret's bytes: `x-api-key: <secret>` with no prefix, and
    /// `authorization: Bearer <secret>` with `Bearer `. The header is a token the client does not write itself, and
    /// the prefix and the secret hold only visible bytes, spaces, and tabs.
    Header { secret: SecretName, header: HeaderName, prefix: Str },
    /// `authorization: Basic <credentials>`, the credentials `username:<secret>` in Base64 (RFC 7617). The username
    /// holds no `:` and no control byte, nor does the secret.
    Basic { username: Str, secret: SecretName },
}

impl SecretAuth {
    /// The secret `secret` as a bearer token: `authorization: Bearer <secret>` (RFC 6750).
    #[must_use]
    pub fn bearer(secret: SecretName) -> Self {
        Self::Header { secret, header: bounded!("authorization"), prefix: text!("{BEARER}") }
    }

    /// The secret `secret` as the whole value of the header `header`, as `x-api-key: <secret>`.
    #[must_use]
    pub const fn header(secret: SecretName, header: HeaderName) -> Self {
        Self::Header { secret, header, prefix: Str::empty() }
    }

    /// The secret `secret` as the password of `username` in `Basic` credentials (RFC 7617).
    #[must_use]
    pub const fn basic(username: Str, secret: SecretName) -> Self {
        Self::Basic { username, secret }
    }

    /// The secret's name.
    #[must_use]
    pub const fn secret(&self) -> &SecretName {
        match self {
            Self::Header { secret, .. } | Self::Basic { secret, .. } => secret,
        }
    }

    /// The name of the header it is written in.
    #[must_use]
    pub fn header_name(&self) -> &str {
        match self {
            Self::Header { header, .. } => header.as_str(),
            Self::Basic { .. } => AUTHORIZATION,
        }
    }

    /// The header it is written in, named.
    fn header_named(&self) -> HeaderName {
        match self {
            Self::Header { header, .. } => header.clone(),
            Self::Basic { .. } => bounded!("authorization"),
        }
    }

    /// Whether it writes to a request with `headers`: its header is one an asker may write, and the request names it
    /// in no case already, so the server reads one value for it; and what it writes beside the secret is clean.
    ///
    /// # Errors
    ///
    /// [`Unwritable::Header`], naming its header, when it does not.
    pub(super) fn check(&self, headers: &[Header]) -> Result<(), Unwritable> {
        let name = self.header_name();
        let is_clean = match self {
            Self::Header { header, prefix, .. } => write::is_own_name(header) && write::is_value(prefix.as_bytes()),
            Self::Basic { username, .. } => is_username(username),
        };
        let is_shadowed = headers.iter().any(|header| header.name.eq_ignore_ascii_case(name));
        if !is_clean || is_shadowed {
            return Err(Unwritable::Header { name: self.header_named() });
        }

        Ok(())
    }

    /// Whether the secret `secret` may be written as it says: in a header's value, only visible bytes, spaces, and
    /// tabs, so a secret writes no header of its own; as a password, no control byte (RFC 7617).
    fn fits(&self, secret: &[u8]) -> bool {
        match self {
            Self::Header { .. } => write::is_value(secret),
            Self::Basic { .. } => !secret.iter().any(u8::is_ascii_control),
        }
    }

    /// Writes the head `lines` begin, its header carrying `secret` and the blank line that ends it, into `head`,
    /// which is given room for all of it first, so it never moves and leaves no copy of the secret behind.
    fn write(&self, lines: &[u8], secret: &[u8], head: &mut Zeroizing<Vec<u8>>) {
        match self {
            Self::Header { header, prefix, .. } => {
                let line = header.len() + SEPARATORS_BYTES + prefix.len() + secret.len();
                head.reserve_exact(lines.len() + line + END.len());
                head.extend_from_slice(lines);
                head.extend_from_slice(header.as_bytes());
                head.extend_from_slice(b": ");
                head.extend_from_slice(prefix.as_bytes());
                head.extend_from_slice(secret);
            }
            Self::Basic { username, .. } => {
                let mut credentials = Zeroizing::new(Vec::with_capacity(username.len() + 1 + secret.len()));
                credentials.extend_from_slice(username.as_bytes());
                credentials.push(b':');
                credentials.extend_from_slice(secret);
                let mut encoded = Zeroizing::new(String::with_capacity(base64::encoded_len(credentials.len())));
                base64::encode(&credentials, &mut encoded);
                let line = AUTHORIZATION.len() + SEPARATORS_BYTES + BASIC.len() + encoded.len();
                head.reserve_exact(lines.len() + line + END.len());
                head.extend_from_slice(lines);
                head.extend_from_slice(AUTHORIZATION.as_bytes());
                head.extend_from_slice(b": ");
                head.extend_from_slice(BASIC.as_bytes());
                head.extend_from_slice(encoded.as_bytes());
            }
        }
        head.extend_from_slice(b"\r\n");
        head.extend_from_slice(END);
    }
}

/// Whether `username` may stand in `Basic` credentials: no `:`, which would end it, and no control byte (RFC 7617).
fn is_username(username: &str) -> bool {
    username.bytes().all(|byte| byte != b':' && !byte.is_ascii_control())
}

/// Whether a response whose head has `headers` has a body in a content coding other than `identity`, as a compressed
/// one is: its bytes do not hold the secret as it was sent, and scrubbing them would only corrupt them.
fn is_encoded(headers: &[Header]) -> bool {
    headers
        .iter()
        .filter(|header| header.name.eq_ignore_ascii_case("content-encoding"))
        .flat_map(|header| header.value.split(','))
        .map(str::trim)
        .any(|coding| !coding.is_empty() && !coding.eq_ignore_ascii_case("identity"))
}

/// What a response's body is scrubbed of before it goes further.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
pub(super) enum Redaction {
    /// Nothing: its request was sent with no secret, or its body is compressed.
    Nothing,
    /// The secret `secret` its request was sent with, in `scope`.
    Secret { secret: SecretName, scope: SecretScope },
}

impl Redaction {
    /// What the body of a response whose head has `headers` is scrubbed of: nothing when it is compressed.
    pub(super) fn of_body(self, headers: &[Header]) -> Self {
        if is_encoded(headers) {
            return Self::Nothing;
        }

        self
    }
}

/// A response's body, or a part of one, on its way to be scrubbed: a resource, so it reaches the job that scrubs it
/// without being put as a blob any actor could be handed (ADR-0010).
pub struct Unscrubbed(pub Vec<u8>);

impl Resource for Unscrubbed {}

/// Builds the head of a request sent with a secret: the head's `lines`, written and checked by the client, then the
/// header `auth` writes with the secret the host's store lends in `scope`, then the blank line.
#[derive(Debug, Bound)]
#[kind(name = "aether.http.inject")]
pub struct Inject {
    pub auth: SecretAuth,
    pub scope: SecretScope,
    pub lines: Bytes,
}

/// What an [`Inject`] came to.
#[derive(Debug, Bound)]
#[kind(name = "aether.http.injected")]
pub enum Injected {
    /// The head, put as a blob, to write as it is.
    Head(Bytes),
    /// The store did not lend the secret, or its bytes would not write, as this says.
    Refused(SecretError),
}

/// Scrubs `body` of the secret `secret`, as the host's store does in `scope`.
#[derive(Debug, Bound)]
#[kind(name = "aether.http.scrub")]
pub struct Scrub {
    pub secret: SecretName,
    pub scope: SecretScope,
    pub body: Given<Unscrubbed>,
}

/// What a [`Scrub`] came to.
#[derive(Debug, Bound)]
#[kind(name = "aether.http.scrubbed")]
pub enum Scrubbed {
    /// The body scrubbed, put as a blob.
    Body(Bytes),
    /// The store did not scrub it, as this says.
    Refused(SecretError),
}

/// What a client keeps for an [`Inject`] it runs: nothing, as it has one request out at a time.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.http.lending")]
pub struct Lending;

/// What a client keeps for a [`Scrub`] it runs: nothing, as it scrubs one body or part at a time.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.http.redacting")]
pub struct Redacting;

impl Job for Inject {
    const RUNNER: Runner = Runner::Io;
    type Done = Injected;

    async fn run(self, job: &mut Running) -> Result<Injected, Fault> {
        let Some(store) = job.service::<dyn SecretStore>() else {
            return Ok(Injected::Refused(SecretError::Unavailable));
        };
        let lines = job.read(&self.lines);
        let mut head = Zeroizing::new(Vec::new());
        // Unset unless the store lends the secret, and it fits.
        let mut fits = false;
        #[allow(clippy::disallowed_methods, reason = "audited outbound HTTPS header injection boundary (ADR-0067)")]
        let lent = store.use_secret(self.auth.secret(), &self.scope, &mut |secret| {
            fits = self.auth.fits(secret);
            if fits {
                self.auth.write(lines, secret, &mut head);
            }
        });
        if let Err(why) = lent {
            return Ok(Injected::Refused(why));
        }
        if !fits {
            return Ok(Injected::Refused(SecretError::Invalid));
        }

        // Moved, not copied, into the blob the client writes.
        Ok(Injected::Head(job.put(mem::take(&mut *head))))
    }
}

impl Job for Scrub {
    const RUNNER: Runner = Runner::Io;
    type Done = Scrubbed;

    async fn run(self, job: &mut Running) -> Result<Scrubbed, Fault> {
        let Unscrubbed(mut body) = job.take(self.body)?;
        let Some(store) = job.service::<dyn SecretStore>() else {
            return Ok(Scrubbed::Refused(SecretError::Unavailable));
        };
        if let Err(why) = store.scrub_secret(&self.secret, &self.scope, &mut body) {
            return Ok(Scrubbed::Refused(why));
        }

        Ok(Scrubbed::Body(job.put(body)))
    }
}

#[cfg(test)]
mod tests {
    use super::{SecretAuth, is_encoded};
    use crate::Header;
    use aethereal_data::{bounded, text};
    use aethereal_secrets::SecretName;
    use zeroize::Zeroizing;

    /// The head `auth` writes after `GET / HTTP/1.1\r\n` with the secret `secret`.
    fn written(auth: &SecretAuth, secret: &[u8]) -> Vec<u8> {
        let mut head = Zeroizing::new(Vec::new());
        auth.write(b"GET / HTTP/1.1\r\n", secret, &mut head);
        assert_eq!(head.len(), head.capacity(), "the head was given room for itself alone, and never moved");

        head.to_vec()
    }

    #[test]
    fn a_secret_is_written_whole_in_its_header_and_basic_credentials_in_base64() {
        // Catches a prefix or `: ` left out, a head not ended by its blank line, credentials joined without their `:`
        // or written unencoded, and a head that outgrew the room it was given, leaving a copy of the secret behind.
        let Ok(secret) = SecretName::new("api/key") else {
            panic!("the name conforms");
        };
        let bearer = SecretAuth::bearer(secret.clone());
        let header = SecretAuth::header(secret.clone(), bounded!("x-api-key"));
        let basic = SecretAuth::basic(text!("aladdin"), secret);

        assert_eq!(written(&bearer, b"sk-0123"), b"GET / HTTP/1.1\r\nauthorization: Bearer sk-0123\r\n\r\n");
        assert_eq!(written(&header, b"sk-0123"), b"GET / HTTP/1.1\r\nx-api-key: sk-0123\r\n\r\n");
        // The vector is RFC 7617's.
        let expected = b"GET / HTTP/1.1\r\nauthorization: Basic YWxhZGRpbjpvcGVuc2VzYW1l\r\n\r\n";
        assert_eq!(written(&basic, b"opensesame"), expected);
    }

    #[test]
    fn a_body_is_encoded_by_any_coding_but_identity() {
        // Catches a body whose coding is `identity`, in any case or among others that are, taken as compressed, so it
        // goes unscrubbed; and a compressed one taken as not, so scrubbing corrupts it.
        let coded = |value: &str| [Header::new(bounded!("content-encoding"), text!("{value}"))];

        assert!(is_encoded(&coded("gzip")));
        assert!(is_encoded(&coded("identity, br")));
        assert!(!is_encoded(&coded("Identity")));
        assert!(!is_encoded(&coded("identity, ")));
        assert!(!is_encoded(&[Header::new(bounded!("content-type"), text!("gzip"))]));
    }
}
