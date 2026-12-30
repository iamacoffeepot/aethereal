#![allow(dead_code, unused_imports, reason = "reuses TLS loopback test fixture for Bloomery HTTPS effects")]
//! The TLS capability on the native host (ADR-0066), and a program's HTTPS effect over it (ADR-0064, ADR-0067):
//! `rustls` over `aws-lc-rs` dialing a loopback server of the test's own, a `rustls` server over a certificate authority
//! made for the run, which the client trusts beside the platform's roots. The server runs on the test's thread, its
//! socket's calls returning at once, pumped as the harness steps the host: nothing leaves the machine.
#![allow(
    clippy::disallowed_methods,
    reason = "a test lays out the roots its client trusts, outside the engine, and reads the bundle it runs"
)]

use aethereal_actor::{ActorRef, Answered, Fault, Number, Part, Streams, Turn, actor};
use aethereal_bloomery_effects::https::{HttpsAuthError, HttpsEffects, HttpsError, HttpsOutcome};
use aethereal_bloomery_journal::{
    Append, Appended, ArtifactRead, Batch, Blob, Cause, EntriesRead, ErasedRef, GetHead, HeadIs, Journal,
    JournalSettings, ReadArtifact, ReadEntries, Seq,
};
use aethereal_bloomery_program::{Call, Called, Driver, DriverSettings, ProgramRef};
use aethereal_chassis_headless::waiting::{self, BUDGET};
use aethereal_chassis_headless::{ExternalSecretSettings, Headless, SecretsBootSettings, TlsBootSettings};
use aethereal_data::{Bound, Budget, Plain, Str, bounded, from_bytes, text, to_bytes};
use aethereal_guest_program::{HttpsProbe, Probe, Probed};
use aethereal_http::{
    Client, Connect, Connected, Failure, Fetch, Fetched, Finished, Follow, Http, HttpSettings, Method, Outgoing, Peer,
    Received, Receiving, Reply, SecretAuth, Switch, Unreached,
};
use aethereal_secrets::{SecretError, SecretName, Secrets};
use aethereal_substrate::harness::{Harness, Unheard};
use aethereal_substrate::{Bootstrap, Bootstrapping, EngineSettings, Host, Unbuilt};
use aethereal_tcp::{Finish, Framing, HungUp, Read, Reading, Tcp, Write, Writing, Wrote};
use aethereal_tls::{Connect as TlsConnect, Connected as TlsConnected, Tls, TlsDialed, TlsFailure, TlsSettings};
use rcgen::{
    BasicConstraints, CertificateParams, CertifiedIssuer, DnType, ExtendedKeyUsagePurpose, IsCa, KeyPair,
    KeyUsagePurpose, date_time_ymd,
};
use rustls::crypto::{SupportedKxGroup, aws_lc_rs};
use rustls::pki_types::{PrivateKeyDer, PrivatePkcs8KeyDer};
use rustls::version::TLS13;
use rustls::{AlertDescription, Error as TlsError, NamedGroup, ProtocolVersion, ServerConfig, ServerConnection};
use std::io::{ErrorKind, Read as _, Write as _};
use std::net::{TcpListener, TcpStream};
use std::num::NonZeroU32;
use std::path::PathBuf;
use std::sync::Arc;
use std::{env, fs, process};

/// How many parts a follower's stream is kept ahead of it: the head and one part of the body.
const WINDOW: u32 = 2;

/// The most bytes of plaintext the server seals at once while it streams a body, so what it holds unsent stays small.
const SEAL_BYTES: usize = 16 * 1024;

/// A certificate authority made for one test, whose servers' certificates it signs.
struct Authority {
    issuer: CertifiedIssuer<'static, KeyPair>,
}

/// Whether a server's certificate is within its dates.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Dates {
    /// It is valid now, as a fresh certificate is.
    Current,
    /// It lapsed long ago.
    Lapsed,
}

impl Authority {
    /// An authority named `name`.
    fn new(name: &str) -> Self {
        let mut params = CertificateParams::default();
        params.distinguished_name.push(DnType::CommonName, name);
        params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
        params.key_usages = vec![KeyUsagePurpose::KeyCertSign, KeyUsagePurpose::DigitalSignature];
        let key = KeyPair::generate().expect("the test makes its authority's key");
        let issuer = CertifiedIssuer::self_signed(params, key).expect("the test signs its authority's certificate");

        Self { issuer }
    }

    /// A server's configuration, its certificate for `name`, of `dates`, signed by this authority: TLS 1.3 alone,
    /// over the same provider as the client's, picking HTTP/1.1 when a client offers it.
    fn serving(&self, name: &str, dates: Dates) -> Arc<ServerConfig> {
        let mut params = CertificateParams::new(vec![String::from(name)]).expect("the server's name is a DNS name");
        params.distinguished_name.push(DnType::CommonName, name);
        params.extended_key_usages = vec![ExtendedKeyUsagePurpose::ServerAuth];
        if dates == Dates::Lapsed {
            params.not_before = date_time_ymd(2000, 1, 1);
            params.not_after = date_time_ymd(2001, 1, 1);
        }
        let key = KeyPair::generate().expect("the test makes its server's key");
        let certificate = params.signed_by(&key, &self.issuer).expect("the authority signs the server's certificate");
        let key = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(key.serialize_der()));
        let mut config = ServerConfig::builder_with_provider(Arc::new(aws_lc_rs::default_provider()))
            .with_protocol_versions(&[&TLS13])
            .expect("the provider speaks TLS 1.3")
            .with_no_client_auth()
            .with_single_cert(vec![certificate.der().clone()], key)
            .expect("the server's key fits its certificate");
        config.alpn_protocols = vec![b"http/1.1".to_vec()];

        Arc::new(config)
    }
}

/// A directory for a test's file of roots, named for the test, removed when dropped.
struct Roots(PathBuf);

impl Roots {
    /// The file of `authority`'s root, for the test named `test`.
    fn of(test: &str, authority: &Authority) -> Self {
        let dir = env::temp_dir().join(format!("aethereal-tls-{}-{test}", process::id()));
        let _ = fs::remove_dir_all(&dir);
        assert!(fs::create_dir_all(&dir).is_ok(), "the test makes its directory");
        assert!(fs::write(dir.join("roots.pem"), authority.issuer.pem()).is_ok(), "the test writes its roots");

        Self(dir)
    }

    /// The path of the file, as the settings name it.
    fn path(&self) -> String {
        self.0.join("roots.pem").display().to_string()
    }

    /// A file beside the roots holding `secret`, its owner's alone, as a host keeps a secret it loads from outside:
    /// its path, as the settings name it.
    fn secret(&self, name: &str, secret: &[u8]) -> String {
        let path = self.0.join(name);
        assert!(fs::write(&path, secret).is_ok(), "the test writes its secret");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let private = fs::set_permissions(&path, fs::Permissions::from_mode(0o600));
            assert!(private.is_ok(), "the test keeps its secret its own");
        }

        path.display().to_string()
    }
}

impl Drop for Roots {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// What a follower is told to do.
#[derive(Bound)]
#[kind(name = "aether.test.tls.order")]
#[allow(
    clippy::large_enum_variant,
    reason = "a test's order is mail, sent a few times a test, and holds the request it streams \
              inline as mail carries it"
)]
enum Order {
    /// Open a stream of `follow` on `client`, holding back the credit of each part it takes: a reader that has fallen
    /// behind.
    Follow { client: ActorRef<Client>, follow: Follow },
    /// Grant the credit held back, and take every later part as it comes.
    Release,
    /// Read what `connection` reads, taking each frame as it comes.
    Read { connection: ActorRef<TlsDialed> },
}

/// How a follower takes the parts of the stream it reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
enum Pace {
    /// It holds back the credit of each part it takes.
    Holding,
    /// It grants the credit of each part as it takes it.
    Taking,
}

/// A part a follower took.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
enum Heard {
    /// A response's head, of this status.
    Head(u16),
    /// Bytes of a body, or a frame of a connection.
    Bytes(Vec<u8>),
}

/// What a follower's begin is given: nothing.
#[derive(Plain)]
#[kind(name = "aether.test.tls.unset")]
struct Unset;

/// A root that reads the streams the test has it open, and keeps what they carry: a stream is opened and its parts
/// taken only by [`Streams`], which only an actor holds.
#[derive(Bound)]
#[kind(name = "aether.test.tls.follower")]
struct Follower {
    receiving: Streams<Receiving, ()>,
    reading: Streams<Reading, ()>,
    pace: Pace,
    /// The stream of each part whose credit it holds back.
    held: Vec<Number>,
    heard: Vec<Heard>,
    /// How each response it streamed ended.
    finished: Vec<Finished>,
    /// How each connection it read ended.
    ended: Vec<HungUp>,
}

#[actor]
impl Follower {
    fn begin(_: Unset) -> Result<Self, Fault> {
        let Some(window) = NonZeroU32::new(WINDOW) else {
            return Err(Fault::new(&Unset)?);
        };

        Ok(Self {
            receiving: Streams::new(window),
            reading: Streams::new(window),
            pace: Pace::Taking,
            held: Vec::new(),
            heard: Vec::new(),
            finished: Vec::new(),
            ended: Vec::new(),
        })
    }

    #[tell]
    fn order(&mut self, order: Order, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        match order {
            Order::Follow { client, follow } => {
                self.pace = Pace::Holding;
                self.receiving.open(turn, client.protocol(), follow, ())?;
            }
            Order::Release => {
                self.pace = Pace::Taking;
                for number in self.held.drain(..) {
                    self.receiving.grant(turn, number, NonZeroU32::MIN)?;
                }
            }
            Order::Read { connection } => {
                self.reading.open(turn, connection.protocol(), Read, ())?;
            }
        }

        Ok(())
    }

    #[tell]
    fn receiving(&mut self, part: Part<Receiving>, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let taken = match self.pace {
            Pace::Holding => self.receiving.part_held(turn, part),
            Pace::Taking => self.receiving.part(turn, part)?,
        };
        let Some(taken) = taken else {
            return Ok(());
        };
        if self.pace == Pace::Holding {
            self.held.push(taken.number);
        }
        let heard = match taken.value {
            Received::Head(head) | Received::Switched { head, .. } => Heard::Head(head.status),
            Received::Bytes(bytes) => Heard::Bytes(turn.read(&bytes).to_vec()),
        };
        self.heard.push(heard);

        Ok(())
    }

    #[tell]
    fn reading(&mut self, part: Part<Reading>, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Some(taken) = self.reading.part(turn, part)? else {
            return Ok(());
        };
        self.heard.push(Heard::Bytes(turn.read(&taken.value.bytes).to_vec()));

        Ok(())
    }

    #[answer]
    fn finished(
        &mut self,
        (answered, number): (Answered<Finished>, Number),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        self.receiving.answered(turn, &answered, number)?;
        if let Answered::Yes(finished) = answered {
            self.finished.push(finished);
        }

        Ok(())
    }

    #[answer]
    fn hung_up(
        &mut self,
        (answered, number): (Answered<HungUp>, Number),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        self.reading.answered(turn, &answered, number)?;
        if let Answered::Yes(how) = answered {
            self.ended.push(how);
        }

        Ok(())
    }
}

impl Bootstrap<Headless> for Follower {
    const SECTION: &'static str = "follower";
    type Settings = ();
    type Needs = ();
    type Provides = ();

    async fn bootstrap((): (), (): (), cx: &mut Bootstrapping<'_, Headless, Self>) -> Result<(), Unbuilt> {
        cx.begin(&(), Unset)?;

        Ok(())
    }
}

impl Follower {
    /// Every byte it has heard, of bodies and connections, in order.
    fn bytes(&self) -> Vec<u8> {
        let parts = self.heard.iter().filter_map(|heard| match heard {
            Heard::Bytes(bytes) => Some(bytes.as_slice()),
            Heard::Head(_) => None,
        });

        parts.flatten().copied().collect()
    }
}

/// Where the server's session stands, as it has read the client.
#[derive(Debug)]
enum Peering {
    /// It talks.
    Talking,
    /// The client sent `close_notify`: it reads nothing more, and its TCP connection may still be open.
    Notified,
    /// The client sent `close_notify`, then ended its TCP connection's write half.
    Ended,
    /// The client's TCP connection ended without `close_notify`.
    Cut,
    /// The session failed, as `rustls` says: an alert the client sent, or one it broke a rule with.
    Failed(TlsError),
}

/// Whether what the server last sealed went out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Written {
    /// It wrote what it held.
    Took,
    /// The socket would wait: the kernel holds all it will.
    Blocked,
}

/// The test's server: a `rustls` server session over one accepted loopback connection, whose calls return at once,
/// pumped by the test between the host's steps.
struct Server {
    socket: TcpStream,
    session: ServerConnection,
    /// The plaintext the client has sent and the test has not taken.
    plain: Vec<u8>,
    peering: Peering,
}

impl Server {
    /// The server of `config` on the connection `listener` accepts, the harness stepping the host until the client has
    /// dialed.
    fn accept(harness: &mut Harness<Headless>, listener: &TcpListener, config: Arc<ServerConfig>) -> Self {
        assert!(listener.set_nonblocking(true).is_ok(), "the listener's accepts return at once");
        let mut accepted = None;
        waiting::until(BUDGET, || {
            harness.step();
            accepted = listener.accept().ok();

            accepted.is_some()
        });
        let Some((socket, _)) = accepted else {
            panic!("the listener accepts the client's dial");
        };
        assert!(socket.set_nonblocking(true).is_ok(), "the server's calls return at once");
        let Ok(session) = ServerConnection::new(config) else {
            panic!("the server's session is made");
        };

        Self { socket, session, plain: Vec::new(), peering: Peering::Talking }
    }

    /// Writes what the session holds to send, and answers whether it all went.
    fn flush(&mut self) -> Written {
        while self.session.wants_write() {
            match self.session.write_tls(&mut self.socket) {
                Ok(_) => {}
                Err(error) if error.kind() == ErrorKind::WouldBlock => return Written::Blocked,
                // The client has gone: what is left goes nowhere.
                Err(_) => return Written::Took,
            }
        }

        Written::Took
    }

    /// Reads what the client has sent, opens it, and writes what the session answers.
    fn pump(&mut self) {
        self.flush();
        match self.peering {
            Peering::Talking => self.read(),
            Peering::Notified => {
                // `rustls` reads nothing past `close_notify`, so the TCP connection's end is read from the socket.
                let mut byte = [0];
                if matches!(self.socket.read(&mut byte), Ok(0)) {
                    self.peering = Peering::Ended;
                }
            }
            Peering::Ended | Peering::Cut | Peering::Failed(_) => {}
        }
        self.flush();
    }

    /// Reads and opens what the client has sent, while the session talks.
    fn read(&mut self) {
        loop {
            match self.session.read_tls(&mut self.socket) {
                Ok(0) => break,
                Ok(_) => {}
                Err(error) if error.kind() == ErrorKind::WouldBlock => break,
                Err(error) => panic!("the server reads: {error}"),
            }
            if let Err(error) = self.session.process_new_packets() {
                self.peering = Peering::Failed(error);
                return;
            }
        }
        match self.session.reader().read_to_end(&mut self.plain) {
            Ok(_) => self.peering = Peering::Notified,
            Err(error) if error.kind() == ErrorKind::WouldBlock => {}
            Err(error) if error.kind() == ErrorKind::UnexpectedEof => self.peering = Peering::Cut,
            Err(error) => panic!("the server reads its plaintext: {error}"),
        }
    }

    /// Seals `bytes` to send, and sends them.
    fn send(&mut self, bytes: &[u8]) {
        assert!(self.session.writer().write_all(bytes).is_ok(), "the server seals what it sends");
        self.flush();
    }

    /// Seals what is left of `payload` from `sent` on, a slice at a time while the socket takes it, counting in `sent`
    /// what it sealed; and answers whether the socket would wait.
    fn feed(&mut self, payload: &[u8], sent: &mut usize) -> Written {
        while *sent < payload.len() {
            if self.flush() == Written::Blocked {
                return Written::Blocked;
            }
            let end = payload.len().min(*sent + SEAL_BYTES);
            assert!(self.session.writer().write_all(&payload[*sent..end]).is_ok(), "the server seals the body");
            *sent = end;
        }

        self.flush()
    }

    /// Sends `close_notify`.
    fn notify(&mut self) {
        self.session.send_close_notify();
        self.flush();
    }

    /// The head of the next request the client sent, taken: none when it has not all come.
    fn take_head(&mut self) -> Option<String> {
        let end = self.plain.windows(4).position(|window| window == b"\r\n\r\n")? + 4;
        let head = self.plain.drain(..end).collect::<Vec<u8>>();

        Some(String::from_utf8_lossy(&head).into_owned())
    }
}

/// Steps the host and pumps the server until `done` holds of them, or the wait is spent; and answers whether it did.
fn run(
    harness: &mut Harness<Headless>,
    server: &mut Server,
    mut done: impl FnMut(&mut Harness<Headless>, &mut Server) -> bool,
) -> bool {
    let mut is_done = false;
    waiting::until(BUDGET, || {
        harness.step();
        server.pump();
        is_done = done(harness, server);

        is_done
    });

    is_done
}

/// The head of the next request the client sends the server, the host stepped and the server pumped until it has
/// all come.
fn request_head(harness: &mut Harness<Headless>, server: &mut Server) -> String {
    let mut head = None;
    run(harness, server, |_, server| {
        head = server.take_head();

        head.is_some()
    });
    let Some(head) = head else {
        panic!("the request's head came: {:?}", String::from_utf8_lossy(&server.plain));
    };

    head
}

/// A listener on a loopback port the host picks, and its port.
fn listening() -> (TcpListener, u16) {
    let Ok(listener) = TcpListener::bind(("127.0.0.1", 0)) else {
        panic!("the test binds a loopback port");
    };
    let Ok(address) = listener.local_addr() else {
        panic!("a bound listener has an address");
    };

    (listener, address.port())
}

/// A host running `Tcp`, `Tls` trusting `roots` beside the platform's within `limits`, `Http` of `http`, and a
/// follower.
fn host(roots: &Roots, limits: TlsSettings, http: HttpSettings) -> Result<Harness<Headless>, Unheard> {
    let tls = TlsBootSettings { limits, extra_roots: Some(roots.path()) };
    let program = Headless::program()
        .with_engine(engine(&http))
        .root::<Tcp>()
        .root_with::<Tls>(tls)
        .root_with::<Http>(http)
        .root::<Follower>();

    Harness::of(program)
}

/// An engine whose reads hold the head of a response to a client of `http`.
fn engine(http: &HttpSettings) -> EngineSettings {
    EngineSettings { read_limit: http.most_read_bytes().try_into().unwrap_or(u32::MAX), ..EngineSettings::default() }
}

/// A request of `method` to `path`, with no header, and `body`.
fn outgoing(harness: &mut Harness<Headless>, method: Method, path: &str, body: &[u8]) -> Result<Outgoing, Unheard> {
    let body = harness.put(body.to_vec())?;

    Ok(Outgoing { method, path: Str::copy_str(path), query: Str::empty(), headers: Vec::new(), body })
}

/// An HTTPS client to `localhost` on `port`, and the test's server it reached over `config`, the handshake done.
fn https(
    harness: &mut Harness<Headless>,
    listener: &TcpListener,
    port: u16,
    config: Arc<ServerConfig>,
) -> Result<(ActorRef<Client>, Server), Unheard> {
    let http = harness.root::<Http>();
    let connecting = harness.ask(http, &Connect { peer: Peer::Tls { host: bounded!("localhost"), port } })?;
    let mut server = Server::accept(harness, listener, config);
    assert!(run(harness, &mut server, |_, server| !server.session.is_handshaking()), "the handshake finishes");
    let Answered::Yes(Connected::Open { client }) = harness.answer(connecting)? else {
        panic!("the client connects over TLS");
    };

    Ok((client, server))
}

/// What `client` answers a `GET` of `path` with, the server answering `response` once it has read the request's head;
/// and that head.
fn fetch(
    harness: &mut Harness<Headless>,
    server: &mut Server,
    client: ActorRef<Client>,
    path: &str,
    response: &[u8],
) -> Result<(String, Answered<Fetched>), Unheard> {
    let request = outgoing(harness, Method::Get, path, b"")?;
    let fetching = harness.ask(client, &Fetch::new(request))?;
    let head = request_head(harness, server);
    server.send(response);

    Ok((head, harness.answer(fetching)?))
}

use aethereal_chassis_bloomery::host::{NativeDriver, NativeJournal};

const LOOPBACK_SECRET: &[u8] = b"sk-loopback-0123456789";

/// The secret `text` names.
fn named(text: &str) -> SecretName {
    let Ok(name) = SecretName::new(text) else {
        panic!("the name conforms");
    };

    name
}

/// A secret loaded from the file at `file` as `name`, allowed in `scope` alone.
fn external(name: &str, file: String, scope: String) -> ExternalSecretSettings {
    ExternalSecretSettings {
        name: String::from(name),
        file: Some(file),
        credential: None,
        allowed_scopes: vec![scope],
        description: String::new(),
    }
}

/// The bundle of programs the build script built, as its `.wasm` bytes.
fn bundle_wasm() -> Vec<u8> {
    let Ok(wasm) = fs::read(env!("AETHEREAL_GUEST_PROGRAM")) else {
        panic!("the build script built the bundle");
    };

    wasm
}

/// Appends `batch` at the head as it is, which commits.
fn commit(harness: &mut Harness<Headless>, batch: &Batch) -> Result<(), Unheard> {
    let journal = harness.root::<Journal>();
    let asked = harness.ask(journal, &GetHead)?;
    let Answered::Yes(HeadIs { head: expect_head }) = harness.answer(asked)? else {
        panic!("the journal answers its head");
    };
    let batch = harness.put(to_bytes(batch)?)?;
    let asked = harness.ask(journal, &Append { expect_head, batch })?;
    let Answered::Yes(appended) = harness.answer(asked)? else {
        panic!("the journal answers every append");
    };
    assert!(matches!(appended, Appended::Committed { .. }), "the batch commits, not {appended:?}");

    Ok(())
}

/// The plain bytes of every entry of the log, as the journal reads them back.
fn log_bytes(harness: &mut Harness<Headless>) -> Result<Vec<u8>, Unheard> {
    let journal = harness.root::<Journal>();
    let asked = harness.ask(journal, &ReadEntries { since: Seq::ZERO, limit: 64 })?;
    let Answered::Yes(EntriesRead::Read { entries, .. }) = harness.answer(asked)? else {
        panic!("the journal reads its log");
    };

    Ok(harness.read(&entries).map(<[u8]>::to_vec).unwrap_or_default())
}

/// The plain bytes of the artifact `reference` names, as the journal keeps it on disk.
fn artifact_bytes(harness: &mut Harness<Headless>, reference: ErasedRef) -> Result<Vec<u8>, Unheard> {
    let journal = harness.root::<Journal>();
    let asked = harness.ask(journal, &ReadArtifact { digest: reference.digest() })?;
    let Answered::Yes(ArtifactRead::Found { payload, .. }) = harness.answer(asked)? else {
        panic!("the journal keeps the artifact");
    };

    Ok(harness.read(&payload).map(<[u8]>::to_vec).unwrap_or_default())
}

/// Whether `haystack` holds `needle` anywhere.
fn holds(haystack: &[u8], needle: &[u8]) -> bool {
    haystack.windows(needle.len()).any(|window| window == needle)
}

#[test]
fn a_wasm_program_fetches_over_https_with_a_secret_it_never_sees_and_none_out_of_its_scope() -> Result<(), Unheard> {
    // Catches the whole path of a program's HTTPS effect broken anywhere between a real module and a real TLS 1.3
    // server: a request the module asks that the driver does not relay, or the handler does not dial over TLS; a
    // secret the host's store lends that never reaches the header; a server's echo of the secret handed back to the
    // module unscrubbed, and so committed to the journal; a second effect of the same run that never resumes it; and a
    // secret scoped to another host sent to this one, or the refused request half written.
    let authority = Authority::new("Aethereal Test Authority");
    let roots = Roots::of("program", &authority);
    let (listener, port) = listening();
    let local = roots.secret("local.key", LOOPBACK_SECRET);
    let elsewhere = roots.secret("anthropic.key", b"sk-ant-elsewhere-0123");
    let secrets = SecretsBootSettings {
        external: vec![
            external("local/api-key", local, format!("https:localhost:{port}")),
            external("anthropic/api-key", elsewhere, String::from("https:api.anthropic.com")),
        ],
        ..SecretsBootSettings::default()
    };
    let journal = JournalSettings {
        root: roots.0.join("journal").display().to_string(),
        most_artifact_bytes: 1 << 24,
        most_batch_events: 64,
        most_read_entries: 64,
        ..JournalSettings::default()
    };
    let driver = DriverSettings { most_concurrent_runs: 2, memory_limit_bytes: 16 << 20, ..DriverSettings::default() };
    let http = HttpSettings::default();
    let tls = TlsBootSettings { limits: TlsSettings::default(), extra_roots: Some(roots.path()) };
    let program = Headless::program()
        .with_engine(engine(&http))
        .root::<Tcp>()
        .root_with::<Tls>(tls)
        .root_with::<Http>(http)
        .root_with::<Secrets>(secrets)
        .root_by::<NativeJournal>(journal)
        .root_by::<NativeDriver>(driver)
        .root::<HttpsEffects>();
    let mut harness = Harness::of(program)?;
    let probe = Probe { port, secrets: vec![text!("local/api-key"), text!("anthropic/api-key")] };
    let mut batch = Batch::new();
    let bundle = batch.stage(&Blob(bundle_wasm()))?;
    let input = batch.stage(&probe)?;
    batch.event(&probe, Cause::Seed)?;
    commit(&mut harness, &batch)?;

    let driver = harness.root::<Driver>();
    let program = ProgramRef::of::<HttpsProbe>(bundle);
    let called = harness.ask(driver, &Call { program, input: input.erase(), cause: Cause::Seed })?;
    let mut lent = Server::accept(&mut harness, &listener, authority.serving("localhost", Dates::Current));
    assert!(run(&mut harness, &mut lent, |_, server| !server.session.is_handshaking()), "the handshake finishes");
    assert_eq!(lent.session.protocol_version(), Some(ProtocolVersion::TLSv1_3));
    let head = request_head(&mut harness, &mut lent);
    assert!(head.starts_with(&format!("GET /v1/messages HTTP/1.1\r\nhost: localhost:{port}\r\n")), "{head}");
    assert!(head.ends_with("\r\nauthorization: Bearer sk-loopback-0123456789\r\n\r\n"), "{head}");
    let echoed = b"{\"error\":\"invalid x-api-key: sk-loopback-0123456789\"}";
    let mut response = format!("HTTP/1.1 401 Unauthorized\r\nContent-Length: {}\r\n\r\n", echoed.len()).into_bytes();
    response.extend_from_slice(echoed);
    lent.send(&response);

    let mut refused = Server::accept(&mut harness, &listener, authority.serving("localhost", Dates::Current));
    assert!(run(&mut harness, &mut refused, |_, server| !server.session.is_handshaking()), "the handshake finishes");
    let Answered::Yes(Called::Transition { result, .. }) = harness.answer(called)? else {
        panic!("the run finishes");
    };
    let hung_up = run(&mut harness, &mut refused, |_, server| !matches!(server.peering, Peering::Talking));
    assert!(hung_up, "the refused request's connection is hung up");
    assert!(refused.plain.is_empty(), "nothing of the refused request was sent");

    let artifact = artifact_bytes(&mut harness, result)?;
    let Ok(Probed { outcomes }) = from_bytes::<Probed>(&artifact, &mut Budget::new(1 << 16)) else {
        panic!("the result reads");
    };
    let [HttpsOutcome::Ok(reply), denied] = outcomes.as_slice() else {
        panic!("the first fetch is answered, and there are two: {outcomes:?}");
    };
    assert_eq!(reply.status, 401);
    assert_eq!(reply.body, b"{\"error\":\"invalid x-api-key: [REDACTED]\"}");
    assert_eq!(denied, &HttpsOutcome::Err(HttpsError::Auth(HttpsAuthError::ScopeDenied)));
    let log = log_bytes(&mut harness)?;
    assert!(holds(&artifact, b"[REDACTED]"), "the journal keeps the scrubbed body");
    assert!(!holds(&artifact, LOOPBACK_SECRET), "the journal's artifact holds no secret");
    assert!(!holds(&log, LOOPBACK_SECRET), "the journal's log holds no secret");

    Ok(())
}
