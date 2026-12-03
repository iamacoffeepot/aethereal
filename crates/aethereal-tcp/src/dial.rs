//! The jobs that dial out, over TCP or to a Unix socket: made by the TCP capability's root alone (ADR-0033).

use crate::{Dialer, HostName, Socket, SocketAddress, SocketPath, Undialed};
use aethereal_actor::{Fault, Given, Job, Runner, Running};
use aethereal_data::{Bound, Plain};
#[cfg(unix)]
use std::path::Path;

/// Connects to `port` on `host` through the host's dialer, and answers with the socket it made (ADR-0018:
/// `Running::hand`). It is private to this crate, so no actor but the root dials, and the root's limit on connections
/// holds.
#[derive(Plain)]
#[kind(name = "aether.tcp.dial")]
pub struct Dial {
    host: HostName,
    port: u16,
}

impl Dial {
    pub const fn new(host: HostName, port: u16) -> Self {
        Self { host, port }
    }
}

/// What a dial came to.
#[derive(Bound)]
#[kind(name = "aether.tcp.reached")]
pub enum Reached {
    /// Connected: the socket, on its way to the root, and the address it reached.
    Open { socket: Given<Socket>, peer: SocketAddress },
    /// The name found no address.
    Unresolved,
    /// Every address refused, or none answered in time.
    Refused,
    /// The host serves no dialer.
    Unavailable,
}

/// It waits on the host's dialer, which dials on threads of its own and wakes it.
impl Job for Dial {
    type Done = Reached;
    const RUNNER: Runner = Runner::Io;

    async fn run(self, job: &mut Running) -> Result<Reached, Fault> {
        let Some(dialer) = job.service::<dyn Dialer>() else {
            return Ok(Reached::Unavailable);
        };
        let connected = dialer.dial(&self.host, self.port).await;
        let reached = match connected {
            Ok(stream) => {
                let Ok(peer) = stream.peer_addr() else {
                    return Ok(Reached::Refused);
                };
                Reached::Open { socket: job.hand(Socket::Tcp(stream)), peer: SocketAddress::from(peer) }
            }
            Err(Undialed::Unresolved) => Reached::Unresolved,
            Err(Undialed::Refused) => Reached::Refused,
        };

        Ok(reached)
    }
}

/// Connects to the Unix socket at `path`, which the root has checked, through the host's dialer, and answers with the
/// socket it made. It is private to this crate, as [`Dial`] is, so the root's limit on connections holds for these too.
#[derive(Plain)]
#[kind(name = "aether.tcp.dial_unix")]
pub struct DialUnix {
    path: SocketPath,
}

impl DialUnix {
    pub const fn new(path: SocketPath) -> Self {
        Self { path }
    }
}

/// What a dial to a Unix socket came to.
#[derive(Bound)]
#[kind(name = "aether.tcp.reached_unix")]
pub enum ReachedUnix {
    /// Connected: the socket, on its way to the root.
    Open { socket: Given<Socket> },
    /// No socket is at the path.
    Missing,
    /// Nothing listens on the socket, or the host refused the connect.
    Refused,
    /// The host serves no dialer, or has no Unix sockets.
    Unavailable,
}

/// It waits on the host's dialer, as [`Dial`] does: a connect to a listener whose backlog is full waits for room.
impl Job for DialUnix {
    type Done = ReachedUnix;
    const RUNNER: Runner = Runner::Io;

    #[cfg(unix)]
    async fn run(self, job: &mut Running) -> Result<ReachedUnix, Fault> {
        let Some(dialer) = job.service::<dyn Dialer>() else {
            return Ok(ReachedUnix::Unavailable);
        };
        let connected = dialer.dial_unix(Path::new(self.path.as_str())).await;
        let reached = match connected {
            Ok(stream) => ReachedUnix::Open { socket: job.hand(Socket::Unix(stream)) },
            Err(Undialed::Unresolved) => ReachedUnix::Missing,
            Err(Undialed::Refused) => ReachedUnix::Refused,
        };

        Ok(reached)
    }

    /// A host with no Unix sockets has none to dial.
    #[cfg(not(unix))]
    async fn run(self, _: &mut Running) -> Result<ReachedUnix, Fault> {
        Ok(ReachedUnix::Unavailable)
    }
}
