//! The client over TLS, on a bare engine: the outside plays `Tcp` for `Tls`, carrying each connection over a wire whose
//! server the test plays with scripted records (ADR-0036, ADR-0066).

use crate::{
    Client, Connect, Connected, Failure, Fetch, Fetched, Finished, Follow, Header, Http, HttpSettings, Method,
    Outgoing, Peer, Received, Receiving, SecretAuth, Switch, Unreached, Unwritable, base64,
};
use aethereal_actor::{
    Actor, ActorRef, Answered, Beginning, Declared, Fault, Number, Part, ProtocolRef, Root, Services, Streamed,
    Streams, Table, Taken, Turn, actor,
};
use aethereal_data::{ActorPath, Bound, PathSegment, Plain, Str, bounded, text};
use aethereal_secrets::{
    MemorySecretStore, SecretError, SecretInput, SecretName, SecretPolicy, SecretRetention, SecretScope, SecretStore,
};
use aethereal_substrate::harness::{Asked, Bench, Harness, Requested, Steps, Unheard};
use aethereal_substrate::{Engine, Inline, Jobs};
use aethereal_tcp::{Connect as TcpConnect, SocketAddress, Tcp, TcpConfig};
use aethereal_tls::scripted::{Carrying, Deliver, Record, ScriptedConnector, Wire, WireConfig};
use aethereal_tls::{Carried, Tls, TlsConfig, TlsConnector, TlsFailure, TlsSettings};
use core::num::{NonZeroU32, NonZeroUsize};
use std::sync::Arc;

/// What a test's follower is made from: the client it asks, the request it follows, and the secret it is sent with.
#[derive(Bound)]
#[kind(name = "aether.test.http.follower_config")]
struct FollowerConfig {
    client: ProtocolRef<Streamed<Receiving>>,
    request: Outgoing,
    auth: Option<SecretAuth>,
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
    /// How many parts of the body it took.
    parts: u32,
    followed: Followed,
}

#[actor(key = u64)]
impl Follower {
    fn begin(config: FollowerConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        let mut streams = Streams::new(NonZeroU32::MIN);
        let follow = Follow { request: config.request, switch: Switch::Stay, auth: config.auth };
        streams.open(turn, config.client, follow, ())?;

        Ok(Self { streams, status: 0, body: Vec::new(), parts: 0, followed: Followed::Following })
    }

    #[tell]
    fn part(&mut self, part: Part<Receiving>, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Some(Taken { value, .. }) = self.streams.part(turn, part)? else {
            return Ok(());
        };
        match value {
            Received::Head(head) => self.status = head.status,
            Received::Bytes(bytes) => {
                self.parts += 1;
                self.body.extend_from_slice(turn.read(&bytes));
            }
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
pub const PEER: SocketAddress = SocketAddress::V4 { octets: [192, 0, 2, 7], port: 443 };

/// A bare engine running `Tcp` and the HTTP root, and `Tls` when the test runs it, its connections carried by the
/// outside, its sessions made by a scripted connector.
pub struct Rig {
    pub harness: Harness<Bench>,
    http: ActorRef<Http>,
    /// How many bytes written to each wire the test has read.
    read: usize,
}

/// Whether a rig runs `Tls`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Runs {
    Tls,
    NoTls,
}

impl Rig {
    /// A rig whose host serves no store of secrets.
    fn new(runs: Runs) -> Result<Self, Unheard> {
        Self::of(runs, Services::none())
    }

    /// A rig running `Tls`, whose host serves `store` as its store of secrets.
    fn with_store(store: MemorySecretStore) -> Result<Self, Unheard> {
        let store: Arc<dyn SecretStore> = Arc::new(store);

        Self::of(Runs::Tls, Services::none().with::<dyn SecretStore>(store))
    }

    /// A rig whose host serves `services`, and a scripted TLS connector.
    pub fn of(runs: Runs, services: Services) -> Result<Self, Unheard> {
        let services = services.with::<dyn TlsConnector>(Arc::new(ScriptedConnector::new()));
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

    /// Settles the engine across a job: a job run inline finishes as it is handed out, at the end of a step, and its
    /// answer is brought in at the next, which `settle` does not run, as nothing waits in any stream between them
    /// (`Engine::is_idle`). Each job the client runs is answered before it runs another, so settling once more brings
    /// its answer in and runs all that follows from it, up to the next job.
    pub fn settle_jobs(&mut self) {
        self.harness.settle();
        self.harness.settle();
    }

    /// The records written to `wire` since last read, settled first, across a job.
    fn written(&mut self, wire: ActorRef<Wire>) -> Result<Vec<Record>, Unheard> {
        self.settle_jobs();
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

    /// Delivers `records` over `wire` as one chunk, and settles, across a job.
    fn deliver(&mut self, wire: ActorRef<Wire>, records: &[Record]) -> Result<(), Unheard> {
        let bytes = self.harness.put(Record::encode_all(records))?;
        self.harness.tell(wire, &Deliver { bytes })?;
        self.settle_jobs();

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
pub fn keyed<T: Actor<Key = u64> + Root>(harness: &mut Harness<Bench>, key: u64) -> ActorRef<T> {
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

        let fetched = rig.harness.ask(client, &Fetch::new(request))?;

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
    rig.harness.add_root::<Follower>(&0, FollowerConfig { client: client.protocol(), request, auth: None })?;
    let follower = keyed::<Follower>(&mut rig.harness, 0);
    assert!(rig.sent(wire)?.starts_with("GET /stream HTTP/1.1\r\n"));

    rig.reply(wire, "HTTP/1.1 200 OK\r\ntransfer-encoding: chunked\r\n\r\n5\r\nhello\r\n")?;
    let state = rig.harness.state(follower)?;
    assert_eq!((state.status, &state.body[..], &state.followed), (200, &b"hello"[..], &Followed::Following));
    rig.reply(wire, "6\r\n world\r\n0\r\n\r\n")?;
    let state = rig.harness.state(follower)?;
    assert_eq!((&state.body[..], &state.followed), (&b"hello world"[..], &Followed::Ended(Finished::Whole)));

    let request = rig.get("/again")?;
    let fetched = rig.harness.ask(client, &Fetch::new(request))?;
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

/// The secret the tests send: long enough to be scrubbed, and holding bytes a URL encodes, so its raw, Base64, and
/// percent-encoded forms all differ.
pub const SECRET: &[u8] = b"sk-ant/test+key=42";

/// The secret `text` names.
fn named(text: &str) -> SecretName {
    let Ok(name) = SecretName::new(text) else {
        panic!("the name conforms");
    };

    name
}

/// The name the tests' store keeps their secret under.
fn api_key() -> SecretName {
    named("anthropic/api-key")
}

/// The scope `text` names.
fn scope(text: &str) -> SecretScope {
    let Ok(scope) = SecretScope::new(text) else {
        panic!("the scope conforms");
    };

    scope
}

/// A store keeping `secret` as [`api_key`], allowed in `scopes`.
pub fn store(secret: &[u8], scopes: &[&str]) -> MemorySecretStore {
    let store = MemorySecretStore::new();
    let Ok(input) = SecretInput::new(secret.to_vec()) else {
        panic!("a secret has bytes");
    };
    let policy =
        SecretPolicy { allowed_scopes: scopes.iter().map(|text| scope(text)).collect(), description: Str::empty() };
    let kept = store.put(api_key(), input, policy, SecretRetention::Ephemeral);
    assert!(kept.is_ok(), "the store keeps the secret");

    store
}

/// What `secret` reads as in standard Base64, padded.
fn in_base64(secret: &[u8]) -> String {
    let mut encoded = String::new();
    base64::encode(secret, &mut encoded);

    encoded
}

impl Rig {
    /// Fetches `request` on `client`, sent with `auth`, and answers what the fetch came to, the server answering
    /// nothing: for a fetch refused before anything is sent.
    fn refused(&mut self, client: ActorRef<Client>, request: Outgoing, auth: SecretAuth) -> Result<Fetched, Unheard> {
        let fetched = self.harness.ask(client, &Fetch::authenticated(request, auth))?;
        let Answered::Yes(fetched) = self.harness.answer(fetched)? else {
            panic!("the fetch was answered");
        };

        Ok(fetched)
    }
}

#[test]
fn a_secret_is_sent_in_the_header_it_names_over_tls_in_the_scope_of_the_server_dialed() -> Result<(), Unheard> {
    // Catches a secret written without its prefix or in another header, a head left unended or ended twice so the
    // server reads a body that is not there, a scope that names the default port or leaves out another, so a policy
    // naming the server as `https:<host>` never matches, and a response to an authenticated request not read.
    let auths = [
        (SecretAuth::header(api_key(), bounded!("x-api-key")), "x-api-key: sk-ant/test+key=42\r\n"),
        (SecretAuth::bearer(api_key()), "authorization: Bearer sk-ant/test+key=42\r\n"),
    ];
    for (port, scoped) in [(443, "https:example.test"), (8443, "https:example.test:8443")] {
        for (auth, line) in &auths {
            let mut rig = Rig::with_store(store(SECRET, &[scoped]))?;
            let (client, wire) = rig.client(port)?;
            let request = rig.get("/v1/messages")?;

            let fetched = rig.harness.ask(client, &Fetch::authenticated(request, auth.clone()))?;

            let sent = rig.sent(wire)?;
            assert!(sent.starts_with("GET /v1/messages HTTP/1.1\r\nhost: example.test"), "{sent}");
            assert!(sent.ends_with(&format!("\r\n{line}\r\n")), "{sent}");
            assert_eq!(sent.matches("\r\n\r\n").count(), 1, "one head ends once: {sent}");
            rig.reply(wire, "HTTP/1.1 200 OK\r\ncontent-length: 2\r\n\r\nok")?;
            let Answered::Yes(Fetched::Whole(reply)) = rig.harness.answer(fetched)? else {
                panic!("the fetch was answered whole");
            };
            assert_eq!((reply.status, rig.harness.read(&reply.body)), (200, Some(&b"ok"[..])));
        }
    }

    Ok(())
}

#[test]
fn a_secret_is_sent_as_basic_credentials_in_base64() -> Result<(), Unheard> {
    // Catches credentials written without the username or its `:`, or with the secret unencoded.
    let mut rig = Rig::with_store(store(SECRET, &["https:example.test"]))?;
    let (client, wire) = rig.client(443)?;
    let request = rig.get("/v2/")?;

    let _fetched =
        rig.harness.ask(client, &Fetch::authenticated(request, SecretAuth::basic(text!("bot"), api_key())))?;

    let sent = rig.sent(wire)?;
    let line = format!("\r\nauthorization: Basic {}\r\n\r\n", in_base64(b"bot:sk-ant/test+key=42"));
    assert!(sent.ends_with(&line), "{sent}");

    Ok(())
}

#[test]
fn a_secret_the_store_does_not_lend_sends_nothing_and_says_why() -> Result<(), Unheard> {
    // Catches a request sent without its secret when the store refuses it, so the server sees an anonymous request;
    // a secret lent toward a host or port its policy does not name; and a refusal that leaves the client busy.
    let scoped = || store(SECRET, &["https:example.test"]);
    let cases = [
        (Some(scoped()), 443, SecretAuth::bearer(named("other")), SecretError::NotFound),
        (
            Some(store(SECRET, &["https:api.anthropic.com"])),
            443,
            SecretAuth::bearer(api_key()),
            SecretError::ScopeDenied,
        ),
        (Some(scoped()), 8443, SecretAuth::bearer(api_key()), SecretError::ScopeDenied),
        (
            Some(store(b"sk-ant/smuggled\r\nhost: elsewhere", &["https:example.test"])),
            443,
            SecretAuth::bearer(api_key()),
            SecretError::Invalid,
        ),
        (None, 443, SecretAuth::bearer(api_key()), SecretError::Unavailable),
    ];
    for (store, port, auth, why) in cases {
        let mut rig = match store {
            Some(store) => Rig::with_store(store)?,
            None => Rig::new(Runs::Tls)?,
        };
        let (client, wire) = rig.client(port)?;
        let request = rig.get("/v1/messages")?;

        let fetched = rig.refused(client, request, auth)?;

        assert!(matches!(fetched, Fetched::Failed(Failure::Auth(failed)) if failed == why), "{why:?}: {fetched:?}");
        assert_eq!(rig.sent(wire)?, "", "nothing was sent");
        let request = rig.get("/again")?;
        let _again = rig.harness.ask(client, &Fetch::new(request))?;
        assert!(rig.sent(wire)?.starts_with("GET /again HTTP/1.1\r\n"), "the client takes the next request");
    }

    Ok(())
}

#[test]
fn a_request_whose_secret_would_write_what_it_did_not_mean_is_refused_before_the_store_is_asked() -> Result<(), Unheard>
{
    // Catches a second header of the secret's name the server could read in place of it, in a case the client does not
    // check; a secret written in a header the client frames the request with; a prefix or username that writes a
    // header of its own or ends the credentials early; and any of these checked only after the store lends the
    // secret: the rig serves no store, so a check made late fails as unavailable instead.
    let shadowed = [Header::new(bounded!("AUTHORIZATION"), text!("Bearer mine"))];
    let cases = [
        (&shadowed[..], SecretAuth::bearer(api_key()), bounded!("authorization")),
        (&[], SecretAuth::header(api_key(), bounded!("Content-Length")), bounded!("Content-Length")),
        (&[], SecretAuth::header(api_key(), bounded!("x api key")), bounded!("x api key")),
        (
            &[],
            SecretAuth::Header {
                secret: api_key(),
                header: bounded!("authorization"),
                prefix: text!("x\r\nhost: y\r\n"),
            },
            bounded!("authorization"),
        ),
        (&[], SecretAuth::basic(text!("bot:admin"), api_key()), bounded!("authorization")),
    ];
    for (headers, auth, name) in cases {
        let mut rig = Rig::new(Runs::Tls)?;
        let (client, wire) = rig.client(443)?;
        let mut request = rig.get("/v1/messages")?;
        request.headers = headers.to_vec();

        let fetched = rig.refused(client, request, auth)?;

        let why = Unwritable::Header { name };
        assert!(matches!(&fetched, Fetched::Failed(Failure::Unwritable(failed)) if *failed == why), "{fetched:?}");
        assert_eq!(rig.sent(wire)?, "", "nothing was sent");
    }

    Ok(())
}

#[test]
fn a_secret_echoed_in_a_response_is_scrubbed_in_every_form_and_a_compressed_body_is_left_whole() -> Result<(), Unheard>
{
    // Catches a response to an authenticated request answered unscrubbed, so a server that echoes the key in an error
    // hands it to the asker; a form of it, Base64 or percent-encoded, left in; a compressed body scrubbed, which
    // corrupts it and catches nothing; and a client left waiting on the scrub, so the next request is refused busy.
    let mut rig = Rig::with_store(store(SECRET, &["https:example.test"]))?;
    let (client, wire) = rig.client(443)?;
    let echoed =
        format!("bad key {} b64={} url={}", "sk-ant/test+key=42", in_base64(SECRET), "sk-ant%2Ftest%2Bkey%3D42");
    let gzipped = "\u{1f}\u{8b}sk-ant/test+key=42";
    let responses = [
        (
            format!("HTTP/1.1 401 Unauthorized\r\ncontent-length: {}\r\n\r\n{echoed}", echoed.len()),
            "bad key [REDACTED] b64=[REDACTED] url=[REDACTED]",
        ),
        (
            format!("HTTP/1.1 200 OK\r\ncontent-encoding: gzip\r\ncontent-length: {}\r\n\r\n{gzipped}", gzipped.len()),
            gzipped,
        ),
    ];
    for (response, body) in responses {
        let request = rig.get("/v1/messages")?;
        let fetched = rig.harness.ask(client, &Fetch::authenticated(request, SecretAuth::bearer(api_key())))?;
        let _head = rig.sent(wire)?;

        rig.reply(wire, &response)?;

        let Answered::Yes(Fetched::Whole(reply)) = rig.harness.answer(fetched)? else {
            panic!("the fetch was answered whole");
        };
        assert_eq!(rig.harness.read(&reply.body), Some(body.as_bytes()));
    }

    Ok(())
}

#[test]
fn a_streamed_response_to_an_authenticated_request_is_scrubbed_part_by_part_in_order() -> Result<(), Unheard> {
    // Catches a stream's request sent without its secret, a part sent on before it is scrubbed, parts reordered or
    // lost while one is scrubbed, and a stream whose end is lost when its last part is scrubbed.
    let mut rig = Rig::with_store(store(SECRET, &["https:example.test"]))?;
    let (client, wire) = rig.client(443)?;
    let request = rig.get("/v1/messages")?;
    let auth = Some(SecretAuth::bearer(api_key()));
    rig.harness.add_root::<Follower>(&0, FollowerConfig { client: client.protocol(), request, auth })?;
    let follower = keyed::<Follower>(&mut rig.harness, 0);
    let sent = rig.sent(wire)?;
    assert!(sent.ends_with("\r\nauthorization: Bearer sk-ant/test+key=42\r\n\r\n"), "{sent}");

    rig.reply(wire, "HTTP/1.1 200 OK\r\ntransfer-encoding: chunked\r\n\r\n19\r\ndata: sk-ant/test+key=42\n\r\n")?;
    let state = rig.harness.state(follower)?;
    assert_eq!(
        (state.status, &state.body[..], &state.followed),
        (200, &b"data: [REDACTED]\n"[..], &Followed::Following)
    );
    rig.reply(wire, "6\r\ndone\n\n\r\n0\r\n\r\n")?;

    let state = rig.harness.state(follower)?;
    assert_eq!(
        (&state.body[..], &state.followed),
        (&b"data: [REDACTED]\ndone\n\n"[..], &Followed::Ended(Finished::Whole))
    );
    assert_eq!(state.parts, 2);

    Ok(())
}
