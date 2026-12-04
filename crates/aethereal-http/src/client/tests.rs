//! The client over TLS, on a bare engine: the outside plays `Tcp` for `Tls`, carrying each connection over a wire whose
//! server the test plays with scripted records (ADR-0036, ADR-0067).

use crate::{
    Client, Connect, Connected, Failure, Fetch, Fetched, Finished, Follow, Http, HttpSettings, Method, Outgoing, Peer,
    Received, Receiving, Switch, Unreached,
};
use aethereal_actor::{
    Actor, ActorRef, Answered, Beginning, Declared, Fault, Number, Part, ProtocolRef, Root, Services, Streamed,
    Streams, Table, Taken, Turn, actor,
};
use aethereal_data::{ActorPath, Bound, PathSegment, Plain, bounded, text};
use aethereal_substrate::harness::{Asked, Bench, Harness, Requested, Steps, Unheard};
use aethereal_substrate::{Engine, Inline, Jobs};
use aethereal_tcp::{Connect as TcpConnect, SocketAddress, Tcp, TcpConfig};
use aethereal_tls::scripted::{Carrying, Deliver, Record, ScriptedConnector, Wire, WireConfig};
use aethereal_tls::{Carried, Tls, TlsConfig, TlsConnector, TlsFailure, TlsSettings};
use core::num::{NonZeroU32, NonZeroUsize};
use std::sync::Arc;

/// What a test's follower is made from: the client it asks, and the request it follows.
#[derive(Bound)]
#[kind(name = "aether.test.http.follower_config")]
struct FollowerConfig {
    client: ProtocolRef<Streamed<Receiving>>,
    request: Outgoing,
}

/// Where a test's follower's stream stands.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
enum Followed {
    Following,
    Ended(Finished),
}

/// A test's follower: streams one response into its state.
#[derive(Bound)]
#[kind(name = "aether.test.http.follower")]
struct Follower {
    streams: Streams<Receiving, ()>,
    status: u16,
    body: Vec<u8>,
    followed: Followed,
}

#[actor(key = u64)]
impl Follower {
    fn begin(config: FollowerConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        let mut streams = Streams::new(NonZeroU32::MIN);
        let follow = Follow { request: config.request, switch: Switch::Stay };
        streams.open(turn, config.client, follow, ())?;

        Ok(Self { streams, status: 0, body: Vec::new(), followed: Followed::Following })
    }

    #[tell]
    fn part(&mut self, part: Part<Receiving>, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Some(Taken { value, .. }) = self.streams.part(turn, part)? else {
            return Ok(());
        };
        match value {
            Received::Head(head) => self.status = head.status,
            Received::Bytes(bytes) => self.body.extend_from_slice(turn.read(&bytes)),
            Received::Switched { .. } => {}
        }

        Ok(())
    }

    #[answer]
    fn finished(
        &mut self,
        (answered, number): (Answered<Finished>, Number),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        self.streams.answered(turn, &answered, number)?;
        let finished = match answered {
            Answered::Yes(finished) => finished,
            Answered::No(_) => Finished::Failed(Failure::Malformed),
        };
        self.followed = Followed::Ended(finished);

        Ok(())
    }
}

/// Where each test's wire reached.
const PEER: SocketAddress = SocketAddress::V4 { octets: [192, 0, 2, 7], port: 443 };

/// A bare engine running `Tcp` and the HTTP root, and `Tls` when the test runs it, its connections carried by the
/// outside, its sessions made by a scripted connector.
struct Rig {
    harness: Harness<Bench>,
    http: ActorRef<Http>,
    /// How many bytes written to each wire the test has read.
    read: usize,
}

/// Whether a rig runs `Tls`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Runs {
    Tls,
    NoTls,
}

impl Rig {
    fn new(runs: Runs) -> Result<Self, Unheard> {
        let services = Services::none().with::<dyn TlsConnector>(Arc::new(ScriptedConnector::new()));
        let jobs: Arc<dyn Jobs> = Arc::new(Inline::new(Arc::new(services)));
        let tcp = TcpConfig {
            interface: bounded!("127.0.0.1"),
            most_listeners: 1,
            most_connections: 1,
            most_unsent_bytes: 1 << 20,
        };
        let setup = Engine::new(NonZeroUsize::MIN, 1 << 20, 0, 1 << 26, 0)
            .with_jobs(jobs)
            .add_root::<Tcp>(&(), tcp)
            .and_then(|setup| setup.add_root::<Http>(&(), HttpSettings::default()));
        let Ok(setup) = setup else {
            panic!("the roots are made");
        };
        let mut harness = Harness::bare(setup.ready())?;
        if runs == Runs::Tls {
            harness.add_root::<Tls>(&(), TlsConfig::carried(TlsSettings::default(), harness.protocol::<Carrying>()))?;
        }
        let http = harness.root::<Http>();

        Ok(Self { harness, http, read: 0 })
    }

    /// Asks the root to connect to `example.test` at `port` over TLS, and answers the dial `Tls` asks with a wire.
    fn dial(&mut self, port: u16) -> Result<(Asked<Connected>, ActorRef<Wire>), Unheard> {
        let asked =
            self.harness.ask(self.http, &Connect { peer: Peer::Tls { host: bounded!("example.test"), port } })?;
        let dial: Requested<TcpConnect> = self.harness.asked()?;
        assert_eq!((dial.request.host.as_str(), dial.request.port), ("example.test", port), "`Tls` dials the server");
        self.harness.add_root::<Wire>(&0, WireConfig)?;
        let wire = keyed(&mut self.harness, 0);
        self.harness.reply(dial, &Carried { transport: Wire::transport(wire), peer: PEER })?;
        self.harness.settle();

        Ok((asked, wire))
    }

    /// Connects to `example.test` at `port` over TLS, its server finishing the handshake picking HTTP/1.1: the client,
    /// and its wire.
    fn client(&mut self, port: u16) -> Result<(ActorRef<Client>, ActorRef<Wire>), Unheard> {
        let (asked, wire) = self.dial(port)?;
        self.deliver(wire, &[Record::ServerDone { alpn: String::from("http/1.1") }])?;
        let Answered::Yes(Connected::Open { client }) = self.harness.answer(asked)? else {
            panic!("the client stood up");
        };
        let _handshake = self.written(wire)?;

        Ok((client, wire))
    }

    /// The records written to `wire` since last read, settled first.
    fn written(&mut self, wire: ActorRef<Wire>) -> Result<Vec<Record>, Unheard> {
        self.harness.settle();
        let written = self.harness.state(wire)?.written().to_vec();
        let records =
            Record::decode_all(&written[self.read..]).unwrap_or_else(|_| panic!("whole records were written"));
        self.read = written.len();

        Ok(records)
    }

    /// The plaintext written to `wire` since last read: what its records of data carry.
    fn sent(&mut self, wire: ActorRef<Wire>) -> Result<String, Unheard> {
        let sent: Vec<u8> = self
            .written(wire)?
            .into_iter()
            .flat_map(|record| match record {
                Record::Data(bytes) => bytes,
                _ => Vec::new(),
            })
            .collect();

        Ok(String::from_utf8_lossy(&sent).into_owned())
    }

    /// Delivers `records` over `wire` as one chunk, and settles.
    fn deliver(&mut self, wire: ActorRef<Wire>, records: &[Record]) -> Result<(), Unheard> {
        let bytes = self.harness.put(Record::encode_all(records))?;
        self.harness.tell(wire, &Deliver { bytes })?;
        self.harness.settle();

        Ok(())
    }

    /// Delivers the server's `text` over `wire` as application data.
    fn reply(&mut self, wire: ActorRef<Wire>, text: &str) -> Result<(), Unheard> {
        self.deliver(wire, &[Record::Data(text.as_bytes().to_vec())])
    }

    /// A `GET` of `path`, with no body.
    fn get(&mut self, path: &str) -> Result<Outgoing, Unheard> {
        let body = self.harness.put(Vec::new())?;

        Ok(Outgoing { method: Method::Get, path: text!("{path}"), query: text!(""), headers: Vec::new(), body })
    }
}

/// The root of type `T` keyed `key`, which stands.
fn keyed<T: Actor<Key = u64> + Root>(harness: &mut Harness<Bench>, key: u64) -> ActorRef<T> {
    let path = ActorPath::from_root(&PathSegment::new(T::NAME, &key));
    let Some(seated) = Steps::engine(harness.host()).table().found(&path, Declared::of::<T>().id()) else {
        panic!("the root {} keyed {key} stands", T::NAME);
    };

    ActorRef::found(seated)
}

#[test]
fn a_fetch_over_tls_names_its_host_without_the_default_port() -> Result<(), Unheard> {
    // Catches a request written in the clear, and a `Host` that names port 443, which a server whose virtual hosts are
    // named without it does not match, or one that leaves out a port that is not the default.
    for (port, host) in [(443, "example.test"), (8443, "example.test:8443")] {
        let mut rig = Rig::new(Runs::Tls)?;
        let (client, wire) = rig.client(port)?;
        let request = rig.get("/v1/models")?;

        let fetched = rig.harness.ask(client, &Fetch { request })?;

        let sent = rig.sent(wire)?;
        assert!(sent.starts_with(&format!("GET /v1/models HTTP/1.1\r\nhost: {host}\r\n")), "{sent}");
        rig.reply(wire, "HTTP/1.1 200 OK\r\ncontent-length: 2\r\n\r\nhi")?;
        let Answered::Yes(Fetched::Whole(reply)) = rig.harness.answer(fetched)? else {
            panic!("the fetch was answered whole");
        };
        assert_eq!((reply.status, rig.harness.read(&reply.body)), (200, Some(&b"hi"[..])));
    }

    Ok(())
}

#[test]
fn a_response_over_tls_streams_as_it_arrives_and_the_connection_is_kept_for_the_next() -> Result<(), Unheard> {
    // Catches a body over TLS held until it is whole, and a connection over TLS closed after one response, so each
    // request pays a handshake.
    let mut rig = Rig::new(Runs::Tls)?;
    let (client, wire) = rig.client(443)?;
    let request = rig.get("/stream")?;
    rig.harness.add_root::<Follower>(&0, FollowerConfig { client: client.protocol(), request })?;
    let follower = keyed::<Follower>(&mut rig.harness, 0);
    assert!(rig.sent(wire)?.starts_with("GET /stream HTTP/1.1\r\n"));

    rig.reply(wire, "HTTP/1.1 200 OK\r\ntransfer-encoding: chunked\r\n\r\n5\r\nhello\r\n")?;
    let state = rig.harness.state(follower)?;
    assert_eq!((state.status, &state.body[..], &state.followed), (200, &b"hello"[..], &Followed::Following));
    rig.reply(wire, "6\r\n world\r\n0\r\n\r\n")?;
    let state = rig.harness.state(follower)?;
    assert_eq!((&state.body[..], &state.followed), (&b"hello world"[..], &Followed::Ended(Finished::Whole)));

    let request = rig.get("/again")?;
    let fetched = rig.harness.ask(client, &Fetch { request })?;
    assert!(rig.sent(wire)?.starts_with("GET /again HTTP/1.1\r\n"), "the second request goes on the same connection");
    rig.reply(wire, "HTTP/1.1 204 No Content\r\n\r\n")?;
    let Answered::Yes(Fetched::Whole(reply)) = rig.harness.answer(fetched)? else {
        panic!("the second fetch was answered whole");
    };
    assert_eq!(reply.status, 204);
    assert_eq!(rig.harness.rest(), Vec::new(), "nothing else was dialed");

    Ok(())
}

#[test]
fn a_failed_handshake_is_answered_with_why() -> Result<(), Unheard> {
    // Catches a refused certificate answered as a refused connection, which a caller would retry as a network fault.
    let mut rig = Rig::new(Runs::Tls)?;
    let (asked, wire) = rig.dial(443)?;

    rig.deliver(wire, &[Record::Reject(TlsFailure::CertificateRejected)])?;

    let rejected = Connected::Unreached(Unreached::Tls(TlsFailure::CertificateRejected));
    assert_eq!(rig.harness.answer(asked)?, Answered::Yes(rejected));

    Ok(())
}

#[test]
fn a_connect_over_tls_in_a_program_without_tls_is_answered_unavailable() -> Result<(), Unheard> {
    // Catches a root that needs `Tls` to stand, so a browser's program, or one without TLS, could not run it; and a
    // connect over TLS that falls back to the clear, or waits for good.
    let mut rig = Rig::new(Runs::NoTls)?;

    let asked =
        rig.harness.ask(rig.http, &Connect { peer: Peer::Tls { host: bounded!("example.test"), port: 443 } })?;

    assert_eq!(rig.harness.answer(asked)?, Answered::Yes(Connected::Unavailable));
    rig.harness.settle();
    assert_eq!(rig.harness.rest(), Vec::new(), "nothing was dialed");

    Ok(())
}
