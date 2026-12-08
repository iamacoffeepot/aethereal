//! The TLS capability's root (ADR-0066): it dials TCP for each actor that asks, and stands a [`TlsDialed`] up beneath
//! it on the connection, answering the asker once its handshake has succeeded.

use crate::{AlpnProtocol, TlsDialed, TlsDialedConfig, TlsFailure, TlsSettings, TlsUnreached};
use aethereal_actor::{ActorRef, Answered, Ended, Fault, Held, ProtocolRef, Reply, Spawn, Turn, actor, path, protocol};
use aethereal_data::{Bound, Plain};
use aethereal_tcp::{
    Connect as TcpConnect, Connected as TcpConnected, Framing, HostName, Shut, SocketAddress, Tcp, Transport,
};
use std::collections::BTreeMap;

/// What an actor asks the root to connect to: a host, a name or an address written out, which the server's
/// certificate must name; a port; the application protocols it offers, in order of preference, none to offer none;
/// and how the connection frames the plaintext it reads.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.tls.connect")]
pub struct Connect {
    pub host: HostName,
    pub port: u16,
    pub alpn: Vec<AlpnProtocol>,
    pub framing: Framing,
}

/// What a connect came to.
#[derive(Debug, PartialEq, Eq, Bound)]
#[kind(name = "aether.tls.connected")]
pub enum Connected {
    /// Connected, and the handshake has succeeded: the connection beneath the root, read and written as a dialed TCP
    /// connection is; the address it reached; and the application protocol the server picked, none when it picked
    /// none.
    Open { connection: ActorRef<TlsDialed>, peer: SocketAddress, alpn: Option<AlpnProtocol> },
    /// No open connection was reached, as this says.
    Unreached(TlsUnreached),
    /// The root holds its most connections.
    Full,
    /// The host serves no TLS connector.
    Unavailable,
}

/// What an actor that reaches the root without depending on it asks it through, having found it at its path: an HTTP
/// client's root, which runs where no `Tls` is too.
#[protocol(Connect(answers = Connected))]
pub struct TlsConnecting;

/// What a test's carrier of the root's connections is asked: to dial as `Tcp` does, answered with a wire in its place
/// (`TlsConfig::carried`).
#[protocol(TcpConnect(answers = Carried))]
pub struct Carrying;

/// Who dials the TCP connection each TLS connection runs over. Both are in every build, so the root's config is one kind
/// with `scripted` and without (ADR-0006); only `scripted` makes a config of a test's carrier.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Bound)]
#[cfg_attr(
    not(feature = "scripted"),
    allow(dead_code, reason = "only `scripted`'s `TlsConfig::carried` names a test's carrier")
)]
enum Carrier {
    /// The program's `Tcp`, at its typed path.
    Tcp,
    /// A test's carrier, which dials over a wire in memory.
    Through(ProtocolRef<Carrying>),
}

/// What the root is made from: its settings. A program's root carries its connections over the program's `Tcp`.
#[derive(Debug, Bound)]
#[kind(name = "aether.tls.config")]
pub struct TlsConfig {
    settings: TlsSettings,
    carrier: Carrier,
}

impl TlsConfig {
    /// The root of `settings`, its connections carried over the program's `Tcp`.
    #[must_use]
    pub const fn new(settings: TlsSettings) -> Self {
        Self { settings, carrier: Carrier::Tcp }
    }

    /// The root of `settings`, its connections carried by the test's `carrier`, which dials over wires in memory
    /// rather than `Tcp`.
    #[cfg(feature = "scripted")]
    #[must_use]
    pub const fn carried(settings: TlsSettings, carrier: ProtocolRef<Carrying>) -> Self {
        Self { settings, carrier: Carrier::Through(carrier) }
    }
}

/// What a test's carrier answers a dial with, in place of `Tcp`: the wire it dialed over, as what reads and writes it,
/// and the address it says it reached. Only a root made with `TlsConfig::carried`, under the `scripted` feature, asks
/// for one; a program's root never does, though it keeps a handler for one, as an actor's handlers are not chosen by
/// feature.
#[derive(Debug, Bound)]
#[kind(name = "aether.tls.carried")]
pub struct Carried {
    pub transport: Transport,
    pub peer: SocketAddress,
}

/// What the root keeps for a connect it asked its carrier to dial: which connect it was asked for.
#[derive(Debug, PartialEq, Eq, Plain)]
#[kind(name = "aether.tls.dialing")]
pub struct Dialing {
    number: u64,
}

/// A connection's handshake has succeeded, and the server picked `alpn`: told by the connection keyed `key`.
#[derive(Debug, PartialEq, Eq, Plain)]
#[kind(name = "aether.tls.handshake_ready")]
pub struct HandshakeReady {
    pub key: u64,
    pub alpn: Option<AlpnProtocol>,
}

/// A connection's handshake has failed, as `reason` says, and the connection has closed: told by the connection keyed
/// `key`.
#[derive(Debug, PartialEq, Eq, Plain)]
#[kind(name = "aether.tls.handshake_failed")]
pub struct HandshakeFailed {
    pub key: u64,
    pub reason: TlsFailure,
}

/// A connect the root holds until its carrier answers it: what the connection is made with, and the actor that asked.
#[derive(Bound)]
struct Waiting {
    held: Held<Connected>,
    host: HostName,
    alpn: Vec<AlpnProtocol>,
    framing: Framing,
    asker: u64,
}

/// A connect the root holds until its connection's handshake ends: the connection, the address it reached, and the
/// actor that asked.
#[derive(Bound)]
struct Handshaking {
    held: Held<Connected>,
    child: ActorRef<TlsDialed>,
    peer: SocketAddress,
    asker: u64,
}

/// An open connection the root stood up, and the actor that asked for it.
#[derive(Bound)]
struct Standing {
    child: ActorRef<TlsDialed>,
    asker: u64,
}

/// The TLS capability: connects over TLS for every other actor (ADR-0066). An actor asks it to [`Connect`] at its
/// typed path, `path::<Tls>(())`, and is answered with a connection once its handshake has succeeded.
///
/// It watches each actor that asks, and when one ends, shuts every connection it opened for it, handshaking or open.
#[derive(Bound)]
#[kind(name = "aether.tls")]
pub struct Tls {
    settings: TlsSettings,
    carrier: Carrier,
    dialing: BTreeMap<u64, Waiting>,
    handshaking: BTreeMap<u64, Handshaking>,
    open: BTreeMap<u64, Standing>,
    /// The actors watched for having asked.
    askers: Vec<u64>,
    next: u64,
}

#[actor(depends(Tcp), spawns(TlsDialed))]
impl Tls {
    fn begin(config: TlsConfig) -> Result<Self, Fault> {
        Ok(Self {
            settings: config.settings,
            carrier: config.carrier,
            dialing: BTreeMap::new(),
            handshaking: BTreeMap::new(),
            open: BTreeMap::new(),
            askers: Vec::new(),
            next: 0,
        })
    }

    #[request]
    fn connect(&mut self, connect: Connect, turn: &mut Turn<'_, Self>) -> Result<Reply<Connected>, Fault> {
        if self.is_full() {
            return Ok(Reply::Now(Connected::Full));
        }
        let offered: Result<Vec<AlpnProtocol>, _> = connect.alpn.into_iter().map(AlpnProtocol::checked).collect();
        let Ok(alpn) = offered else {
            // A protocol that came in mail unchecked is one no handshake can offer.
            return Ok(Reply::Now(Connected::Unreached(TlsUnreached::Handshake(TlsFailure::ProtocolError))));
        };
        let (held, later) = turn.hold();
        let asker = self.watch_asker(turn);
        let number = self.next;
        self.next += 1;
        let framing = Framing::Chunks { most_bytes: self.settings.chunk_bytes };
        let dial = TcpConnect { host: connect.host.clone(), port: connect.port, framing };
        match self.carrier {
            Carrier::Tcp => {
                turn.to(path::<Tcp>(())).ask(&dial, &Dialing { number })?;
            }
            Carrier::Through(carrier) => {
                turn.to(carrier).ask(&dial, &Dialing { number })?;
            }
        }
        self.dialing.insert(number, Waiting { held, host: connect.host, alpn, framing: connect.framing, asker });

        Ok(Reply::Later(later))
    }

    #[answer]
    fn dialed(
        &mut self,
        (answered, dialing): (Answered<TcpConnected>, Dialing),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let carried = match answered {
            Answered::Yes(TcpConnected::Open { connection, peer }) => Ok((Transport::of_dialed(connection), peer)),
            Answered::Yes(TcpConnected::Unresolved) => Err(TlsUnreached::Unresolved),
            Answered::Yes(TcpConnected::Refused) => Err(TlsUnreached::Refused),
            Answered::Yes(TcpConnected::Full) => Err(TlsUnreached::TcpFull),
            Answered::Yes(TcpConnected::Unavailable) | Answered::No(_) => Err(TlsUnreached::TcpUnavailable),
        };

        self.reached(turn, dialing.number, carried)
    }

    /// A test's carrier has dialed over a wire.
    #[answer]
    fn carried(
        &mut self,
        (answered, dialing): (Answered<Carried>, Dialing),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let carried = match answered {
            Answered::Yes(Carried { transport, peer }) => Ok((transport, peer)),
            Answered::No(_) => Err(TlsUnreached::TcpUnavailable),
        };

        self.reached(turn, dialing.number, carried)
    }

    /// A connection's handshake has succeeded: its asker is answered with it.
    #[tell]
    fn handshake_ready(&mut self, ready: HandshakeReady, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Some(handshaking) = self.ended_handshake(turn, ready.key) else {
            return Ok(());
        };
        let Handshaking { held, child, peer, asker } = handshaking;
        turn.answer(held, &Connected::Open { connection: child, peer, alpn: ready.alpn })?;
        self.open.insert(ready.key, Standing { child, asker });

        Ok(())
    }

    /// A connection's handshake has failed: its asker is answered why.
    #[tell]
    fn handshake_failed(&mut self, failed: HandshakeFailed, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Some(handshaking) = self.ended_handshake(turn, failed.key) else {
            return Ok(());
        };
        let connected = match failed.reason {
            TlsFailure::Unavailable => Connected::Unavailable,
            reason => Connected::Unreached(TlsUnreached::Handshake(reason)),
        };
        turn.answer(handshaking.held, &connected)?;

        Ok(())
    }

    /// A connection or an asker has ended. A connection that ended handshaking without saying how answers its asker as
    /// a broken handshake; an asker's connections are shut, whether handshaking or open.
    #[ended]
    fn ended(&mut self, ended: Ended, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let gone = ended.actor().id().bits();
        let unsaid: Vec<u64> = self
            .handshaking
            .iter()
            .filter(|(_, handshaking)| handshaking.child.id().bits() == gone)
            .map(|(&key, _)| key)
            .collect();
        for key in unsaid {
            if let Some(handshaking) = self.handshaking.remove(&key) {
                let broken = Connected::Unreached(TlsUnreached::Handshake(TlsFailure::ProtocolError));
                turn.answer(handshaking.held, &broken)?;
            }
        }
        self.open.retain(|_, standing| standing.child.id().bits() != gone);
        if !self.askers.contains(&gone) {
            return Ok(());
        }
        self.askers.retain(|&asker| asker != gone);
        let handshaking = self.handshaking.values().map(|handshaking| (handshaking.child, handshaking.asker));
        let standing = self.open.values().map(|standing| (standing.child, standing.asker));
        let theirs: Vec<ActorRef<TlsDialed>> =
            handshaking.chain(standing).filter(|&(_, asker)| asker == gone).map(|(child, _)| child).collect();
        for child in theirs {
            turn.to(child).send(&Shut)?;
        }

        Ok(())
    }
}

impl Tls {
    /// Whether the root holds its most connections: those dialing, those handshaking, and those open.
    fn is_full(&self) -> bool {
        let held = self.dialing.len() + self.handshaking.len() + self.open.len();

        held >= usize::try_from(self.settings.most_connections).unwrap_or(usize::MAX)
    }

    /// What dialing the connect keyed `number` came to: the TCP connection and the address it reached, or why there
    /// is none.
    fn reached(
        &mut self,
        turn: &mut Turn<'_, Self>,
        number: u64,
        carried: Result<(Transport, SocketAddress), TlsUnreached>,
    ) -> Result<(), Fault> {
        let Some(waiting) = self.dialing.remove(&number) else {
            return Ok(());
        };
        match carried {
            Ok((transport, peer)) => self.handshake(turn, number, waiting, transport, peer),
            Err(unreached) => Ok(turn.answer(waiting.held, &Connected::Unreached(unreached))?),
        }
    }

    /// Stands a connection up, keyed `number`, on the TCP connection its carrier dialed for `waiting`, to run its
    /// handshake: unless its asker has ended in the meantime, when the TCP connection is shut.
    fn handshake(
        &mut self,
        turn: &mut Turn<'_, Self>,
        number: u64,
        waiting: Waiting,
        transport: Transport,
        peer: SocketAddress,
    ) -> Result<(), Fault> {
        let Waiting { held, host, alpn, framing, asker } = waiting;
        if !self.askers.contains(&asker) {
            turn.to(transport.writing).send(&Shut)?;
            return Ok(());
        }
        let config = TlsDialedConfig { key: number, transport, host, alpn, framing, settings: self.settings };
        let Ok(child) = turn.spawn::<TlsDialed>(&number, config) else {
            turn.to(transport.writing).send(&Shut)?;
            turn.answer(held, &Connected::Full)?;
            return Ok(());
        };
        turn.watch(child);
        self.handshaking.insert(number, Handshaking { held, child, peer, asker });

        Ok(())
    }

    /// The handshake keyed `key`, which has ended, as told by its own connection: none when there is no such handshake,
    /// or another actor told it.
    fn ended_handshake(&mut self, turn: &Turn<'_, Self>, key: u64) -> Option<Handshaking> {
        let sender = turn.sender().id();
        let child = self.handshaking.get(&key)?.child.id();
        if child != sender {
            return None;
        }

        self.handshaking.remove(&key)
    }

    /// Watches the sender of the mail handled, once, and answers who it is.
    fn watch_asker(&mut self, turn: &mut Turn<'_, Self>) -> u64 {
        let asker = turn.sender();
        let id = asker.id().bits();
        if !self.askers.contains(&id) {
            turn.watch(asker);
            self.askers.push(id);
        }

        id
    }
}
