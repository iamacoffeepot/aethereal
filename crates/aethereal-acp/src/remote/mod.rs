//! Remote Streamable HTTP/WebSocket ACP transport parity built directly on [`crate::AcpMachine`] (ADR-0070,
//! Bloomery ADR-0006 Phase 4).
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
    /// Host portion was empty or invalid for HTTP `Host`.
    InvalidHost,
    /// Explicit `:port` suffix was not a valid `u16`.
    InvalidPort,
    /// `auth_secret` was not a valid `SecretName`.
    InvalidSecretName(Str),
    /// `auth_secret` was supplied with a non-TLS endpoint (`http://` or `ws://`), refusing cleartext credential send.
    InsecureAuth,
}

impl fmt::Display for RemoteEndpointError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnsupportedScheme => write!(f, "remote ACP endpoint must use http://, https://, ws://, or wss://"),
            Self::InvalidHost => write!(f, "remote ACP endpoint host is missing or invalid"),
            Self::InvalidPort => write!(f, "remote ACP endpoint port is not a valid u16"),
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
        let trimmed = url.trim();
        let (scheme, rest) = if let Some(rest) = trimmed.strip_prefix("https://") {
            (RemoteScheme::Https, rest)
        } else if let Some(rest) = trimmed.strip_prefix("http://") {
            (RemoteScheme::Http, rest)
        } else if let Some(rest) = trimmed.strip_prefix("wss://") {
            (RemoteScheme::Wss, rest)
        } else if let Some(rest) = trimmed.strip_prefix("ws://") {
            (RemoteScheme::Ws, rest)
        } else {
            return Err(RemoteEndpointError::UnsupportedScheme);
        };

        let (authority, path_and_query) = rest.find('/').map_or((rest, "/"), |idx| (&rest[..idx], &rest[idx..]));
        if authority.is_empty() {
            return Err(RemoteEndpointError::InvalidHost);
        }

        let (host_raw, port) = if let Some(bracketed) = authority.strip_prefix('[') {
            let Some(close) = bracketed.find(']') else {
                return Err(RemoteEndpointError::InvalidHost);
            };
            let host_slice = &bracketed[..close];
            let after = &bracketed[close + 1..];
            let port = if let Some(port_raw) = after.strip_prefix(':') {
                port_raw.parse::<u16>().map_err(|_| RemoteEndpointError::InvalidPort)?
            } else if after.is_empty() {
                scheme.default_port()
            } else {
                return Err(RemoteEndpointError::InvalidHost);
            };
            (host_slice, port)
        } else if let Some((host_slice, port_raw)) = authority.rsplit_once(':') {
            let port = port_raw.parse::<u16>().map_err(|_| RemoteEndpointError::InvalidPort)?;
            (host_slice, port)
        } else {
            (authority, scheme.default_port())
        };

        if host_raw.is_empty() || host_raw.bytes().any(|b| b.is_ascii_whitespace() || b.is_ascii_control()) {
            return Err(RemoteEndpointError::InvalidHost);
        }
        let host = HostName::try_from_str(host_raw).map_err(|_| RemoteEndpointError::InvalidHost)?;

        let (path_raw, query_raw) = match path_and_query.split_once('?') {
            Some((p, q)) => (p, q),
            None => (path_and_query, ""),
        };
        let path = if path_raw.is_empty() {
            Str::from_static("/")
        } else {
            Str::copy_str(path_raw)
        };
        let query = Str::copy_str(query_raw);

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

    /// Redacted human-readable display string for logs and Desk Node Inspector (shows secret *name* only, never value).
    #[must_use]
    pub fn redacted_label(&self) -> Str {
        let scheme_str = match self.scheme {
            RemoteScheme::Http => "http",
            RemoteScheme::Https => "https",
            RemoteScheme::Ws => "ws",
            RemoteScheme::Wss => "wss",
        };
        self.auth_secret.as_ref().map_or_else(
            || text!("{scheme_str}://{}:{}{}", self.host.as_str(), self.port, self.path.as_str()),
            |secret| {
                text!(
                    "{scheme_str}://{}:{}{} (secret: {})",
                    self.host.as_str(),
                    self.port,
                    self.path.as_str(),
                    secret.as_str()
                )
            },
        )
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
