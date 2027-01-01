//! A TLS server of a test's own (ADR-0066): a `rustls` session over a loopback connection, its certificate signed by an
//! authority made for the run, whose root the test's client trusts beside the platform's. The server runs on the test's
//! thread, its socket's calls returning at once, pumped as the harness steps the host: nothing leaves the machine.
#![allow(clippy::disallowed_methods, reason = "a test lays out the roots its client trusts, outside the engine")]
#![allow(clippy::missing_panics_doc, reason = "a test's server fails its test wherever it cannot go on")]

use crate::scratch::Scratch;
use crate::waiting::{self, BUDGET};
use crate::{ExternalSecretSettings, Headless};
use aethereal_substrate::harness::Harness;
use rcgen::{
    BasicConstraints, CertificateParams, CertifiedIssuer, DnType, ExtendedKeyUsagePurpose, IsCa, KeyPair,
    KeyUsagePurpose, date_time_ymd,
};
use rustls::crypto::aws_lc_rs;
use rustls::pki_types::{PrivateKeyDer, PrivatePkcs8KeyDer};
use rustls::version::TLS13;
use rustls::{Error as TlsError, ServerConfig, ServerConnection};
use std::fs;
use std::io::{ErrorKind, Read as _, Write as _};
use std::net::{TcpListener, TcpStream};
use std::sync::Arc;

pub use rustls::ProtocolVersion;

/// The most bytes of plaintext the server seals at once while it streams a body, so what it holds unsent stays small.
const SEAL_BYTES: usize = 16 * 1024;

/// A certificate authority made for one test, whose servers' certificates it signs.
pub struct Authority {
    issuer: CertifiedIssuer<'static, KeyPair>,
}

/// Whether a server's certificate is within its dates.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dates {
    /// It is valid now, as a fresh certificate is.
    Current,
    /// It lapsed long ago.
    Lapsed,
}

impl Authority {
    /// An authority named `name`.
    pub fn new(name: &str) -> Self {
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
    pub fn serving(&self, name: &str, dates: Dates) -> Arc<ServerConfig> {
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

/// A directory for a test's files, holding its authority's root, named for the test and removed when dropped.
pub struct Roots(Scratch);

impl Roots {
    /// The file of `authority`'s root, for the test named `test`.
    #[must_use]
    pub fn of(test: &str, authority: &Authority) -> Self {
        let dir = Scratch::new(test);
        assert!(fs::write(dir.path("roots.pem"), authority.issuer.pem()).is_ok(), "the test writes its roots");

        Self(dir)
    }

    /// The path of the file, as the settings name it.
    #[must_use]
    pub fn path(&self) -> String {
        self.0.named("roots.pem")
    }

    /// Where `name` is beside the roots, as a setting names it.
    #[must_use]
    pub fn beside(&self, name: &str) -> String {
        self.0.named(name)
    }

    /// The secret `secret`, loaded as `name` and allowed in `scope` alone from a file beside the roots that is its
    /// owner's alone, as a host keeps a secret it loads from outside.
    #[must_use]
    pub fn external(&self, name: &str, secret: &[u8], scope: String) -> ExternalSecretSettings {
        let path = self.0.path(&name.replace('/', "-"));
        assert!(fs::write(&path, secret).is_ok(), "the test writes its secret");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let private = fs::set_permissions(&path, fs::Permissions::from_mode(0o600));
            assert!(private.is_ok(), "the test keeps its secret its own");
        }

        ExternalSecretSettings {
            name: String::from(name),
            file: Some(path.display().to_string()),
            credential: None,
            allowed_scopes: vec![scope],
            description: String::new(),
        }
    }
}

/// Where the server's session stands, as it has read the client.
#[derive(Debug)]
pub enum Peering {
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
pub enum Written {
    /// It wrote what it held.
    Took,
    /// The socket would wait: the kernel holds all it will.
    Blocked,
}

/// The test's server: a `rustls` server session over one accepted loopback connection, whose calls return at once,
/// pumped by the test between the host's steps.
pub struct Server {
    socket: TcpStream,
    /// The server's session.
    pub session: ServerConnection,
    /// The plaintext the client has sent and the test has not taken.
    pub plain: Vec<u8>,
    /// Where the session stands.
    pub peering: Peering,
}

impl Server {
    /// The server of `config` on the connection `listener` accepts, the harness stepping the host until the client has
    /// dialed.
    pub fn accept(harness: &mut Harness<Headless>, listener: &TcpListener, config: Arc<ServerConfig>) -> Self {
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

    /// The server of `config` on the connection `listener` accepts, as [`Server::accept`] makes it, its handshake done.
    pub fn shaken(harness: &mut Harness<Headless>, listener: &TcpListener, config: Arc<ServerConfig>) -> Self {
        let mut server = Self::accept(harness, listener, config);
        let is_shaken = run(harness, &mut server, |_, server| !server.session.is_handshaking());
        assert!(is_shaken, "the handshake finishes: {:?}", server.peering);

        server
    }

    /// Writes what the session holds to send, and answers whether it all went.
    pub fn flush(&mut self) -> Written {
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
    pub fn pump(&mut self) {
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
            // `rustls` reads no more while it holds plaintext no one has taken.
            self.take_plain();
        }
        self.take_plain();
    }

    /// Takes the plaintext the session has opened, and notes how the client ended it, if it has.
    fn take_plain(&mut self) {
        match self.session.reader().read_to_end(&mut self.plain) {
            Ok(_) => self.peering = Peering::Notified,
            Err(error) if error.kind() == ErrorKind::WouldBlock => {}
            Err(error) if error.kind() == ErrorKind::UnexpectedEof => self.peering = Peering::Cut,
            Err(error) => panic!("the server reads its plaintext: {error}"),
        }
    }

    /// Seals `bytes` to send, and sends them.
    pub fn send(&mut self, bytes: &[u8]) {
        assert!(self.session.writer().write_all(bytes).is_ok(), "the server seals what it sends");
        self.flush();
    }

    /// Seals what is left of `payload` from `sent` on, a slice at a time while the socket takes it, counting in `sent`
    /// what it sealed; and answers whether the socket would wait.
    pub fn feed(&mut self, payload: &[u8], sent: &mut usize) -> Written {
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
    pub fn notify(&mut self) {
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
pub fn run(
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
pub fn request_head(harness: &mut Harness<Headless>, server: &mut Server) -> String {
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
pub fn listening() -> (TcpListener, u16) {
    let Ok(listener) = TcpListener::bind(("127.0.0.1", 0)) else {
        panic!("the test binds a loopback port");
    };
    let Ok(address) = listener.local_addr() else {
        panic!("a bound listener has an address");
    };

    (listener, address.port())
}
