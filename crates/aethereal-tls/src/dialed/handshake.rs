//! The jobs a connection runs its handshake in, off the step on a compute runner: a certificate's chain is checked,
//! and a key agreed, in them (ADR-0011, ADR-0066).

use crate::{AlpnProtocol, TlsConnector, TlsFailure, TlsSession};
use aethereal_actor::{Bytes, Fault, Given, Job, Runner, Running};
use aethereal_data::Bound;
use aethereal_tcp::HostName;

/// Makes a client session for `host`, offering `alpn`, through the host's connector, and answers with it and the
/// client's hello to send.
#[derive(Bound)]
#[kind(name = "aether.tls.open")]
pub struct TlsOpen {
    pub host: HostName,
    pub alpn: Vec<AlpnProtocol>,
}

/// What making a session came to.
#[derive(Bound)]
#[kind(name = "aether.tls.opened")]
pub enum Opened {
    /// The session, on its way home, and the hello it sends first.
    Ready { session: Given<TlsSession>, hello: Bytes },
    /// Why there is none.
    Failed(TlsFailure),
}

/// A connector may check a name against its trust store as it makes a session, so it runs off the step.
impl Job for TlsOpen {
    const RUNNER: Runner = Runner::Compute;
    type Done = Opened;

    async fn run(self, job: &mut Running) -> Result<Opened, Fault> {
        let Some(connector) = job.service::<dyn TlsConnector>() else {
            return Ok(Opened::Failed(TlsFailure::Unavailable));
        };
        let alpn: Vec<&str> = self.alpn.iter().map(AlpnProtocol::as_str).collect();
        let mut session = match connector.connect(&self.host, &alpn) {
            Ok(session) => session,
            Err(why) => return Ok(Opened::Failed(why)),
        };
        let mut hello = Vec::new();
        if let Err(why) = session.drain_ciphertext(&mut hello) {
            return Ok(Opened::Failed(why));
        }

        Ok(Opened::Ready { hello: job.put(hello), session: job.hand(session) })
    }
}

/// Feeds `session` the handshake's `ciphertext` the peer sent, and answers with the session, what it has to send back,
/// and where its handshake stands.
#[derive(Bound)]
#[kind(name = "aether.tls.handshake_step")]
pub struct TlsHandshakeStep {
    pub session: Given<TlsSession>,
    pub ciphertext: Bytes,
}

/// Where a handshake stands after a step, and the ciphertext the step left to send, `outbound`: empty when none.
#[derive(Bound)]
#[kind(name = "aether.tls.stepped")]
pub enum Stepped {
    /// It waits for more of the peer's ciphertext.
    Handshaking { session: Given<TlsSession>, outbound: Bytes },
    /// It has succeeded, and the server picked `alpn`, none when it picked none. Any application data that came with
    /// the handshake's end is in the session, to read.
    Ready { session: Given<TlsSession>, outbound: Bytes, alpn: Option<AlpnProtocol> },
    /// It has failed, as `why` says: `outbound` holds the alert to send, and the session is dropped.
    Failed { outbound: Bytes, why: TlsFailure },
}

/// Checking a server's certificate chain, and agreeing a key, take milliseconds and may wait on the platform's trust
/// store: never on the step.
impl Job for TlsHandshakeStep {
    const RUNNER: Runner = Runner::Compute;
    type Done = Stepped;

    async fn run(self, job: &mut Running) -> Result<Stepped, Fault> {
        let mut session = job.take(self.session)?;
        let fed = session.feed_ciphertext(job.read(&self.ciphertext));
        let mut out = Vec::new();
        let drained = session.drain_ciphertext(&mut out);
        let stepped = match fed.and(drained) {
            Err(why) => Stepped::Failed { outbound: job.put(out), why },
            Ok(()) if session.is_handshaking() => {
                Stepped::Handshaking { outbound: job.put(out), session: job.hand(session) }
            }
            Ok(()) => {
                // A protocol the server picked that no name could be is one the client never offered.
                let alpn = session.alpn_protocol().map(AlpnProtocol::from_bytes).transpose();
                match alpn {
                    Ok(alpn) => Stepped::Ready { outbound: job.put(out), alpn, session: job.hand(session) },
                    Err(_) => Stepped::Failed { outbound: job.put(out), why: TlsFailure::ProtocolError },
                }
            }
        };

        Ok(stepped)
    }
}
