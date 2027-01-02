//! Remote Streamable HTTP/WebSocket ACP transport parity built directly on [`crate::AcpMachine`] (ADR-0070,
//! ADR-0070).
//!
//! Reuses the exact sans-I/O JSON-RPC 2.0 state machine as `stdio` while speaking Streamable HTTP (`POST` JSON-RPC +
//! `text/event-stream` SSE / `application/x-ndjson` / `application/json` responses) through `aethereal-http`'s
//! [`Http`](aethereal_http::Http) client, lending optional bearer credentials strictly by secret name over TLS via
//! [`SecretAuth`] so raw secrets never enter logs or actor mail.

pub mod loopback;
pub mod stream;
#[cfg(test)]
mod tests;

pub use loopback::{
    LoopbackBound, LoopbackRemoteAcp, LoopbackRemoteAcpStack, LoopbackRemoteConfig, LoopbackRemoteSnapshot,
    QueryLoopbackRemote,
};
pub use stream::{RemoteStreamFramer, ResponseFraming};

use crate::protocol::{AgentProfileName, ClientCapabilities};
use crate::stdio::AcpEvents;
use aethereal_actor::ProtocolRef;
use aethereal_data::url::{Url, UrlRefused};
use aethereal_data::{Bound, Plain, Str, text};
use aethereal_http::{HostName, Peer, SecretAuth};
use aethereal_secrets::SecretName;
use core::error::Error;
use core::fmt;

/// Transport scheme parsed from a remote ACP endpoint URL.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.acp.remote_scheme")]
pub enum RemoteScheme {
    /// Cleartext HTTP/1.1 (permitted for loopback testing; refuses `auth_secret`).
    Http,
    /// HTTP/1.1 over TLS (supports `SecretAuth::bearer` via `aethereal-secrets`).
    Https,
    /// Cleartext WebSocket endpoint (`ws://`, mapped to HTTP upgrade / Streamable HTTP host).
    Ws,
    /// TLS WebSocket endpoint (`wss://`, supports `SecretAuth::bearer`).
    Wss,
}

impl RemoteScheme {
    /// Whether this scheme runs over TLS and may send host secrets via [`SecretAuth`].
    #[must_use]
    pub const fn is_tls(self) -> bool {
        matches!(self, Self::Https | Self::Wss)
    }

    /// The scheme a URL names `name`, in any case.
    fn named(name: &str) -> Option<Self> {
        let named = [("http", Self::Http), ("https", Self::Https), ("ws", Self::Ws), ("wss", Self::Wss)];

        named.into_iter().find(|(spelled, _)| spelled.eq_ignore_ascii_case(name)).map(|(_, scheme)| scheme)
    }

    /// Default TCP port for this scheme.
    #[must_use]
    pub const fn default_port(self) -> u16 {
        if self.is_tls() {
            443
        } else {
            80
        }
    }
}

/// Validated remote ACP endpoint parsed from a URL and optional secret name (never storing raw secret bytes).
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.acp.remote_endpoint")]
pub struct RemoteEndpoint {
    pub scheme: RemoteScheme,
    pub host: HostName,
    pub port: u16,
    pub path: Str,
    pub query: Str,
    /// Secret name resolved by the host `SecretStore` for `Authorization: Bearer` over TLS (never a raw secret).
    pub auth_secret: Option<SecretName>,
}

/// Why a remote ACP endpoint URL or auth configuration was refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RemoteEndpointError {
    /// Endpoint did not begin with `http://`, `https://`, `ws://`, or `wss://`.
    UnsupportedScheme,
    /// It is no URL of a server, or one that carries a credential, which goes by name in `auth_secret` instead.
    Url(UrlRefused),
    /// `auth_secret` was not a valid `SecretName`.
    InvalidSecretName(Str),
    /// `auth_secret` was supplied with a non-TLS endpoint (`http://` or `ws://`), refusing cleartext credential send.
    InsecureAuth,
}

impl fmt::Display for RemoteEndpointError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnsupportedScheme => write!(f, "remote ACP endpoint must use http://, https://, ws://, or wss://"),
            Self::Url(UrlRefused::Credential) => {
                write!(f, "remote ACP endpoint {}: name a secret as its auth_secret instead", UrlRefused::Credential)
            }
            Self::Url(refused) => write!(f, "remote ACP endpoint {refused}"),
            Self::InvalidSecretName(why) => write!(f, "invalid remote ACP auth secret name: {}", why.as_str()),
            Self::InsecureAuth => {
                write!(f, "remote ACP auth_secret requires an https:// or wss:// endpoint (refusing cleartext secret)")
            }
        }
    }
}

impl Error for RemoteEndpointError {}

impl RemoteEndpoint {
    /// Parses `url` and optional `auth_secret` name into a validated [`RemoteEndpoint`].
    pub fn parse(url: &str, auth_secret: Option<&str>) -> Result<Self, RemoteEndpointError> {
        let parsed = Url::parse(url.trim()).map_err(RemoteEndpointError::Url)?;
        let scheme = RemoteScheme::named(parsed.scheme).ok_or(RemoteEndpointError::UnsupportedScheme)?;
        let host = HostName::try_from_str(parsed.host).map_err(|_| RemoteEndpointError::Url(UrlRefused::Host))?;
        let port = parsed.port.unwrap_or_else(|| scheme.default_port());
        let path = if parsed.path.is_empty() {
            Str::from_static("/")
        } else {
            Str::copy_str(parsed.path)
        };
        let query = Str::copy_str(parsed.query.unwrap_or_default());

        let parsed_secret = match auth_secret.map(str::trim).filter(|s| !s.is_empty()) {
            None => None,
            Some(name) => {
                if !scheme.is_tls() {
                    return Err(RemoteEndpointError::InsecureAuth);
                }
                let secret = SecretName::new(name)
                    .map_err(|error| RemoteEndpointError::InvalidSecretName(text!("{error:?}")))?;
                Some(secret)
            }
        };

        Ok(Self { scheme, host, port, path, query, auth_secret: parsed_secret })
    }

    /// Converts this endpoint into an `aethereal-http` [`Peer`].
    #[must_use]
    pub fn peer(&self) -> Peer {
        if self.scheme.is_tls() {
            Peer::Tls { host: self.host.clone(), port: self.port }
        } else {
            Peer::Tcp { host: self.host.clone(), port: self.port }
        }
    }

    /// Builds optional bearer [`SecretAuth`] for `aethereal-http` requests (never materializing raw secret bytes).
    #[must_use]
    pub fn secret_auth(&self) -> Option<SecretAuth> {
        self.auth_secret.clone().map(SecretAuth::bearer)
    }
}

/// Trusted remote ACP worker profile registered in [`crate::AcpSettings`].
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.acp.remote_agent_profile")]
pub struct RemoteAgentProfile {
    /// Remote Streamable HTTP/WebSocket endpoint URL.
    pub endpoint: Str,
    /// Optional secret name resolved by the host secret store for Bearer authentication over TLS.
    pub auth_secret: Option<Str>,
    /// Client capabilities advertised on `initialize`.
    pub client_capabilities: ClientCapabilities,
}

/// A remote profile under the name a caller asks for it by.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.acp.named_remote_profile")]
pub struct NamedRemoteProfile {
    pub name: AgentProfileName,
    pub profile: RemoteAgentProfile,
}

/// Request asking [`crate::Acp`] to open a remote Streamable HTTP/WebSocket ACP connection directly.
#[derive(Debug, Bound)]
#[kind(name = "aether.acp.open_remote_connection")]
pub struct OpenRemoteConnection {
    /// Endpoint URL (`http://`, `https://`, `ws://`, or `wss://`).
    pub endpoint: Str,
    /// Optional secret name resolved by the host secret store for Bearer authentication over TLS.
    pub auth_secret: Option<Str>,
    /// Listener receiving [`crate::AcpEvent`]s identically to stdio connections.
    pub listener: ProtocolRef<AcpEvents>,
}

/// Which HTTP channel inside a remote [`crate::AcpConnection`] a stream or connect belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.acp.remote_channel")]
pub enum RemoteChannel {
    /// Primary request/response stream (`initialize`, `session/new`, `session/prompt`, etc.).
    Primary,
    /// Sidecar POST channel used for out-of-band `session/cancel` or permission answers while a prompt SSE stream is
    /// still open.
    Sidecar,
}

/// Ask context for `Http::Connect` inside [`crate::AcpConnection`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.acp.connecting_remote")]
pub struct ConnectingRemote {
    pub channel: RemoteChannel,
}
