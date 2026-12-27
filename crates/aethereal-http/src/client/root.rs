//! The HTTP capability's root (ADR-0035): the client side. It dials a server for each actor that asks, over TCP, TLS,
//! or a Unix socket, and stands a [`Client`] up beneath it on the connection.

use crate::http1::fit::{BlobBytesTooLow, ReadLimitTooLow};
use crate::{Client, ClientConfig, HttpSettings};
use aethereal_actor::{ActorRef, Answered, Ended, Fault, Held, ProtocolRef, Spawn, Turn, actor, path, protocol};
use aethereal_data::{ActorPath, Bound, Kind, PathSegment, Plain, bounded, text};
use aethereal_secrets::SecretScope;
use aethereal_substrate::{Bootstrap, Bootstrapping, Host, Unbuilt};
use aethereal_tcp::{
    self as tcp, ConnectUnix, ConnectedUnix, Framing, Shut, SocketPath, Tcp, Transport, Unaddressable,
};
/// A host's name, as `Tcp` dials it, and the `Host` a client writes for it, which adds its port to fit the same bytes.
pub use aethereal_tcp::{HOST_NAME_BYTES, HostName};
use aethereal_tls::{self as tls, AlpnProtocol, Tls, TlsConnecting, TlsDialed, TlsFailure, TlsUnreached};
use std::collections::BTreeMap;

/// What an actor asks the root to connect to: a server over TCP, over TLS, or on a Unix socket, which a [`Client`]
/// beneath the root then writes requests to.
#[derive(Debug, Plain)]
#[kind(name = "aether.http.connect")]
pub struct Connect {
    pub peer: Peer,
}

/// Where a server is.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.http.peer")]
pub enum Peer {
    /// On `host`, a name or an address written out, at `port`.
    Tcp { host: HostName, port: u16 },
    /// On `host` at `port`, over TLS: `host` is the name the server's certificate must name. HTTP/1.1 is offered as
    /// the application protocol (ADR-0066).
    Tls { host: HostName, port: u16 },
    /// On the Unix socket at `path`, on this machine.
    Unix { path: SocketPath },
}

/// What a connect came to.
#[derive(Debug, PartialEq, Eq, Bound)]
#[kind(name = "aether.http.connected")]
pub enum Connected {
    /// Connected: the client beneath the root, which writes each request it is asked on the one connection.
    Open { client: ActorRef<Client> },
    /// The connection failed, for the reason `Tcp` or `Tls` gave.
    Unreached(Unreached),
    /// The root holds its most clients, or the engine would hold no more actors.
    Full,
    /// The program has no `Tcp`; or, for a server over TLS, no `Tls`, or its host serves no TLS connector.
    Unavailable,
}

/// Why a client's connection failed: the reason `Tcp` or `Tls` gave.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.http.unreached")]
pub enum Unreached {
    /// The name found no address, or is not one a request's `Host` can write.
    Unresolved,
    /// The socket's path can name no socket.
    Unaddressable(Unaddressable),
    /// No socket is at the path.
    Missing,
    /// Every address refused, none answered in time, or nothing listens on the socket.
    Refused,
    /// `Tcp` or `Tls` holds its most connections.
    Full,
    /// The host serves no dialer, or has no Unix sockets.
    Unavailable,
    /// The connection was made, and its TLS handshake failed, as this says.
    Tls(TlsFailure),
}

/// What an actor that reaches [`Http`] without statically depending on it asks it through, having found it at its
/// path (mirroring `TlsConnecting`): e.g. `AcpConnection` opening a remote ACP endpoint in programs with `Http`.
#[protocol(Connect(answers = Connected))]
pub struct HttpConnecting;

/// What the root keeps for a connect over TCP it asked of `Tcp`: which connect it was asked for.
#[derive(Debug, PartialEq, Eq, Plain)]
#[kind(name = "aether.http.reaching")]
pub struct Reaching {
    number: u64,
}

/// What the root keeps for a connect to a Unix socket it asked of `Tcp`: which connect it was asked for.
#[derive(Debug, PartialEq, Eq, Plain)]
#[kind(name = "aether.http.reaching_unix")]
pub struct ReachingUnix {
    number: u64,
}

/// What the root keeps for a connect over TLS it asked of `Tls`: which connect it was asked for.
#[derive(Debug, PartialEq, Eq, Plain)]
#[kind(name = "aether.http.reaching_tls")]
pub struct ReachingTls {
    number: u64,
}

/// What the root asks to reach a server: a dial of `Tcp`, over TCP or to a Unix socket, or a connect of `Tls`, found
/// at its path.
enum Dial {
    Tcp(tcp::Connect),
    Unix(ConnectUnix),
    Tls { tls: ProtocolRef<TlsConnecting>, connect: tls::Connect },
}

/// The port a server over TLS is at when its `Host` names none (RFC 9110 §4.2.2).
const HTTPS_PORT: u16 = 443;

/// A client the root stood up, and the actor that asked for it.
#[derive(Bound)]
struct Opened {
    client: ActorRef<Client>,
    asker: u64,
}

/// A connect the root holds until `Tcp` answers it, the `Host` its client writes, the scope its client sends secrets
/// in, and the actor that asked it.
#[derive(Bound)]
struct Connecting {
    held: Held<Connected>,
    host: HostName,
    tls_scope: Option<SecretScope>,
    asker: u64,
}

/// The HTTP capability: asks HTTP/1.1 of other servers, over `Tcp` or `Tls`, for every other actor (ADR-0035,
/// ADR-0066). An actor asks it to [`Connect`] to a server at its typed path, `path::<Http>(())`, and is answered with
/// the client that asks it. A program serves a port with a [stack](mod@crate::stack) of its own, which needs no root.
///
/// It reaches `Tls` by finding it at its path as each connect over TLS is asked, not by depending on it: a program
/// without TLS, as a browser's, runs the root all the same, and such a connect is answered `Unavailable`.
///
/// It watches each actor that asks, and when one ends, shuts every client it stood up for it.
#[derive(Bound)]
#[kind(name = "aether.http")]
pub struct Http {
    settings: HttpSettings,
    /// Each client standing, by its key.
    clients: BTreeMap<u64, Opened>,
    connecting: BTreeMap<u64, Connecting>,
    /// The actors watched for having asked.
    askers: Vec<u64>,
    next: u64,
}

/// It stands up on every host, and refuses to where a response's head it would read could not be: the asker it was sent
/// to would never be handed it, and the engine would answer it `Unreadable` (ADR-0017), so a response within the
/// client's limits would never reach its asker; and where the engine's blobs could not hold a response's body read
/// whole, which is a blob, beside a chunk its connection reads (ADR-0042).
impl<H: Host> Bootstrap<H> for Http {
    const SECTION: &'static str = "http";
    type Settings = HttpSettings;
    type Needs = ();
    type Provides = ();

    async fn bootstrap(settings: HttpSettings, (): (), cx: &mut Bootstrapping<'_, H, Self>) -> Result<(), Unbuilt> {
        let read_limit = cx.read_limit();
        let needed = settings.most_read_bytes();
        if read_limit < needed {
            return Err(Unbuilt::Failed(Box::new(ReadLimitTooLow { read_limit, needed })));
        }
        let blob_bytes = cx.blob_bytes();
        let needed = settings.most_blob_bytes();
        if blob_bytes < needed {
            return Err(Unbuilt::Failed(Box::new(BlobBytesTooLow { blob_bytes, needed })));
        }

        cx.begin(&(), settings)?;

        Ok(())
    }
}

#[actor(depends(Tcp), spawns(Client))]
impl Http {
    fn begin(settings: HttpSettings) -> Result<Self, Fault> {
        Ok(Self { settings, clients: BTreeMap::new(), connecting: BTreeMap::new(), askers: Vec::new(), next: 0 })
    }

    #[request]
    fn connect(
        &mut self,
        connect: Connect,
        turn: &mut Turn<'_, Self>,
    ) -> Result<aethereal_actor::Reply<Connected>, Fault> {
        let open = self.clients.len() + self.connecting.len();
        let is_full = open >= usize::try_from(self.settings.most_clients).unwrap_or(usize::MAX);
        if is_full {
            return Ok(aethereal_actor::Reply::Now(Connected::Full));
        }
        let framing = Framing::Chunks { most_bytes: self.settings.chunk_bytes };
        let number = self.next;
        let host = match &connect.peer {
            Peer::Tcp { host, port } => host_of(host, Some(*port)),
            // The default port is left out of `Host`, as a server whose virtual hosts are named without it expects.
            Peer::Tls { host, port } => host_of(host, (*port != HTTPS_PORT).then_some(*port)),
            // A Unix socket names no host, and a server on one reads none: this machine's name stands for it.
            Peer::Unix { .. } => Ok(bounded!("localhost")),
        };
        let Ok(host) = host else {
            return Ok(aethereal_actor::Reply::Now(Connected::Unreached(Unreached::Unresolved)));
        };
        // A secret is sent only over TLS, and only to the server dialed: its scope is named from that server alone.
        let tls_scope = match &connect.peer {
            Peer::Tls { .. } => scope_of(&host).map(Some),
            Peer::Tcp { .. } | Peer::Unix { .. } => Ok(None),
        };
        let Ok(tls_scope) = tls_scope else {
            return Ok(aethereal_actor::Reply::Now(Connected::Unreached(Unreached::Unresolved)));
        };
        let dial = match connect.peer {
            Peer::Tcp { host, port } => Dial::Tcp(tcp::Connect { host, port, framing }),
            Peer::Unix { path: socket } => Dial::Unix(ConnectUnix { path: socket, framing }),
            Peer::Tls { host, port } => {
                let Some(tls) = find_tls(turn) else {
                    return Ok(aethereal_actor::Reply::Now(Connected::Unavailable));
                };
                let alpn = vec![AlpnProtocol::HTTP_1_1];
                Dial::Tls { tls, connect: tls::Connect { host, port, alpn, framing } }
            }
        };
        let (held, later) = turn.hold();
        let asker = self.watch_asker(turn);
        self.next += 1;
        match dial {
            Dial::Tcp(dial) => {
                turn.to(path::<Tcp>(())).ask(&dial, &Reaching { number })?;
            }
            Dial::Unix(dial) => {
                turn.to(path::<Tcp>(())).ask(&dial, &ReachingUnix { number })?;
            }
            Dial::Tls { tls, connect } => {
                turn.to(tls).ask(&connect, &ReachingTls { number })?;
            }
        }
        self.connecting.insert(number, Connecting { held, host, tls_scope, asker });

        Ok(aethereal_actor::Reply::Later(later))
    }

    #[answer]
    fn connected(
        &mut self,
        (answered, reaching): (Answered<tcp::Connected>, Reaching),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(connecting) = self.connecting.remove(&reaching.number) else {
            return Ok(());
        };
        let connected = match answered {
            Answered::Yes(tcp::Connected::Open { connection, .. }) => {
                self.stand_client(turn, reaching.number, Transport::of_dialed(connection), &connecting)?
            }
            Answered::Yes(tcp::Connected::Unresolved) => Connected::Unreached(Unreached::Unresolved),
            Answered::Yes(tcp::Connected::Refused) => Connected::Unreached(Unreached::Refused),
            Answered::Yes(tcp::Connected::Full) => Connected::Unreached(Unreached::Full),
            Answered::Yes(tcp::Connected::Unavailable) => Connected::Unreached(Unreached::Unavailable),
            Answered::No(_) => Connected::Unavailable,
        };
        turn.answer(connecting.held, &connected)?;

        Ok(())
    }

    #[answer]
    fn connected_unix(
        &mut self,
        (answered, reaching): (Answered<ConnectedUnix>, ReachingUnix),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(connecting) = self.connecting.remove(&reaching.number) else {
            return Ok(());
        };
        let connected = match answered {
            Answered::Yes(ConnectedUnix::Open { connection }) => {
                self.stand_client(turn, reaching.number, Transport::of_dialed(connection), &connecting)?
            }
            Answered::Yes(ConnectedUnix::Unaddressable(why)) => Connected::Unreached(Unreached::Unaddressable(why)),
            Answered::Yes(ConnectedUnix::Missing) => Connected::Unreached(Unreached::Missing),
            Answered::Yes(ConnectedUnix::Refused) => Connected::Unreached(Unreached::Refused),
            Answered::Yes(ConnectedUnix::Full) => Connected::Unreached(Unreached::Full),
            Answered::Yes(ConnectedUnix::Unavailable) => Connected::Unreached(Unreached::Unavailable),
            Answered::No(_) => Connected::Unavailable,
        };
        turn.answer(connecting.held, &connected)?;

        Ok(())
    }

    #[answer]
    fn connected_tls(
        &mut self,
        (answered, reaching): (Answered<tls::Connected>, ReachingTls),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(connecting) = self.connecting.remove(&reaching.number) else {
            return Ok(());
        };
        let connected = match answered {
            Answered::Yes(tls::Connected::Open { connection, .. }) => {
                let transport = TlsDialed::transport(connection);
                self.stand_client(turn, reaching.number, transport, &connecting)?
            }
            Answered::Yes(tls::Connected::Unreached(unreached)) => Connected::Unreached(Unreached::from(unreached)),
            Answered::Yes(tls::Connected::Full) => Connected::Unreached(Unreached::Full),
            Answered::Yes(tls::Connected::Unavailable) | Answered::No(_) => Connected::Unavailable,
        };
        turn.answer(connecting.held, &connected)?;

        Ok(())
    }

    #[ended]
    fn ended(&mut self, ended: Ended, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let gone = ended.actor().id().bits();
        self.clients.retain(|_, opened| opened.client.id().bits() != gone);
        let was_asker = self.askers.contains(&gone);
        if !was_asker {
            return Ok(());
        }
        self.askers.retain(|&asker| asker != gone);
        for opened in self.clients.values().filter(|opened| opened.asker == gone) {
            turn.to(opened.client).send(&Shut)?;
        }

        Ok(())
    }
}

impl Http {
    /// Stands a client up, keyed `number`, on the connection `Tcp` or `Tls` made for what `connecting` holds: for its
    /// asker, writing its host as each request's `Host`, and sending secrets in its scope; or shuts the connection and
    /// says why not. Its held connect is answered by the caller, with what this answers.
    fn stand_client(
        &mut self,
        turn: &mut Turn<'_, Self>,
        number: u64,
        transport: Transport,
        connecting: &Connecting,
    ) -> Result<Connected, Fault> {
        let asker = connecting.asker;
        let is_asked = self.askers.contains(&asker);
        if !is_asked {
            // Its asker has ended: no one is left to ask the client anything.
            turn.to(transport.writing).send(&Shut)?;
            return Ok(Connected::Full);
        }
        let config = ClientConfig {
            transport,
            host: connecting.host.clone(),
            tls_scope: connecting.tls_scope.clone(),
            limits: self.settings.client_limits(),
        };
        let Ok(client) = turn.spawn::<Client>(&number, config) else {
            turn.to(transport.writing).send(&Shut)?;
            return Ok(Connected::Full);
        };
        turn.watch(client);
        self.clients.insert(number, Opened { client, asker });

        Ok(Connected::Open { client })
    }

    /// Watches the sender of the mail handled, once, and answers who it is.
    fn watch_asker(&mut self, turn: &mut Turn<'_, Self>) -> u64 {
        let asker = turn.sender();
        let id = asker.id().bits();
        let is_watched = self.askers.contains(&id);
        if !is_watched {
            turn.watch(asker);
            self.askers.push(id);
        }

        id
    }
}

/// The scope a client over TLS sends secrets in, named from the `Host` it writes for the server it dialed: `https:`,
/// then the host, an IPv6 address in brackets, and its port when it is not the default (ADR-0067, §1). A host's name
/// is matched in any case, so it is lowercased, and a policy names it so.
fn scope_of(host: &HostName) -> Result<SecretScope, Unreached> {
    SecretScope::new(&format!("https:{}", host.clone().to_ascii_lowercase())).map_err(|_| Unreached::Unresolved)
}

/// `Tls`, when the program runs it: found at its path, as the root does not depend on it.
fn find_tls(turn: &mut Turn<'_, Http>) -> Option<ProtocolRef<TlsConnecting>> {
    let found = turn.resolve(&ActorPath::from_root(&PathSegment::new(Tls::NAME, &())))?;

    turn.cast::<TlsConnecting>(found)
}

/// Why `Tls` reached no open connection, as a client's connect is answered.
impl From<TlsUnreached> for Unreached {
    fn from(unreached: TlsUnreached) -> Self {
        match unreached {
            TlsUnreached::Unresolved => Self::Unresolved,
            TlsUnreached::Refused => Self::Refused,
            TlsUnreached::TcpFull => Self::Full,
            TlsUnreached::TcpUnavailable => Self::Unavailable,
            TlsUnreached::Handshake(why) => Self::Tls(why),
        }
    }
}

/// What a client writes as `Host` for a server on `host` at `port` (RFC 9110 §7.2): an IPv6 address in brackets, and
/// the port after a colon, unless there is none to write, as for the scheme's default. A host that is not all visible
/// bytes would write a header of its own, and is refused, as is one whose `Host` is past [`HOST_NAME_BYTES`].
fn host_of(host: &str, port: Option<u16>) -> Result<HostName, Unreached> {
    let is_visible = !host.is_empty() && host.bytes().all(|byte| byte.is_ascii_graphic());
    if !is_visible {
        return Err(Unreached::Unresolved);
    }
    let is_bare_v6 = host.contains(':') && !host.starts_with('[');
    let (open, close) = if is_bare_v6 {
        ("[", "]")
    } else {
        ("", "")
    };
    let written = port.map_or_else(|| text!("{open}{host}{close}"), |port| text!("{open}{host}{close}:{port}"));

    HostName::new(written).map_err(|_| Unreached::Unresolved)
}

#[cfg(test)]
mod tests {
    use super::{HOST_NAME_BYTES, HTTPS_PORT, Unreached, host_of, scope_of};

    #[test]
    fn a_host_is_written_with_its_port_and_one_whose_host_would_not_fit_is_unresolved() {
        // Catches an IPv6 address written without its brackets, and a `Host` past the most it holds cut short, so a
        // request names a host other than the one dialed.
        assert_eq!(host_of("::1", Some(80)).map(|host| host.to_string()), Ok(String::from("[::1]:80")));
        assert_eq!(host_of("here", Some(8080)).map(|host| host.to_string()), Ok(String::from("here:8080")));
        assert_eq!(host_of("::1", None).map(|host| host.to_string()), Ok(String::from("[::1]")));
        let fits = "a".repeat(HOST_NAME_BYTES - ":80".len());
        assert_eq!(host_of(&fits, Some(80)).map(|host| host.len()), Ok(HOST_NAME_BYTES));
        assert_eq!(host_of(&fits, Some(800)), Err(Unreached::Unresolved));
    }

    #[test]
    fn a_secrets_scope_names_the_server_dialed_in_one_form() {
        // Catches a scope that names the default port, so a policy naming `https:<host>` never matches; one that
        // leaves out another port, so a secret for one service goes to another on the same host; an IPv6 address
        // without its brackets, whose port could not be told from it; and a name in another case matched as another.
        let scoped = |host: &str, port: u16| {
            let port = (port != HTTPS_PORT).then_some(port);
            host_of(host, port).and_then(|host| scope_of(&host)).map(|scope| scope.to_string())
        };

        assert_eq!(scoped("API.Anthropic.com", 443), Ok(String::from("https:api.anthropic.com")));
        assert_eq!(scoped("api.anthropic.com", 8443), Ok(String::from("https:api.anthropic.com:8443")));
        assert_eq!(scoped("::1", 443), Ok(String::from("https:[::1]")));
        assert_eq!(scoped("::1", 8443), Ok(String::from("https:[::1]:8443")));
    }
}
