//! The remote on a bare engine beside `Http`, `Tls`, and the journal over a vault in memory, its connections carried
//! over wires whose Smart HTTP server the test plays: it reads each request the client writes and delivers the answer,
//! as the HTTP client's own tests play a server (ADR-0036, ADR-0066). No `git` runs, and nothing touches a socket.

mod fetch;
mod push;

use super::{GitRemote, GitRemoteConfig, RemoteTarget};
use crate::git::GitOid;
use crate::git::wire::{MAX_DATA_BYTES, PktLine, Service, read_pkt_line, write_flush, write_pkt_line};
use aethereal_actor::{Actor, ActorRef, Answered, Declared, Root, Services, Table};
use aethereal_bloomery_journal::framing::BYTES_PER_WRITTEN;
use aethereal_bloomery_journal::memory::Memory;
use aethereal_bloomery_journal::{
    Append, Appended, ArtifactRead, Batch, EntriesRead, Entry, Journal, JournalConfig, ReadArtifact, ReadEntries, Ref,
    Seq, Vault,
};
use aethereal_data::{ActorPath, Budget, Kind, KindId, PathSegment, Plain, Str, bounded, from_bytes, to_bytes};
use aethereal_http::{HeaderName, Http, HttpSettings, Peer, SecretAuth};
use aethereal_secrets::{
    MemorySecretStore, SecretInput, SecretName, SecretPolicy, SecretRetention, SecretScope, SecretStore,
};
use aethereal_substrate::harness::{Asked, Bench, Harness, Jobbed, Requested, Steps, Unheard};
use aethereal_substrate::{Engine, Inline, Jobs};
use aethereal_tcp::{Connect as TcpConnect, SocketAddress, Tcp, TcpConfig};
use aethereal_tls::scripted::{Carrying, Deliver, RECORD_BYTES, Record, ScriptedConnector, Wire, WireConfig};
use aethereal_tls::{Carried, Tls, TlsConfig, TlsConnector, TlsSettings};
use core::num::NonZeroUsize;
use std::string::String;
use std::sync::Arc;
use std::vec::Vec;
use std::{format, vec};

/// The server the tests' remote is on.
const HOST: &str = "example.test";
/// The repository's path on it.
const REPO: &str = "/owner/repo.git";
/// The secret every request is sent with, as a bearer token.
const SECRET: &[u8] = b"ghp_test-token+42";
/// The name the host's store keeps [`SECRET`] under.
const SECRET_NAME: &str = "git/token";
/// Where each wire reached.
const PEER: SocketAddress = SocketAddress::V4 { octets: [192, 0, 2, 7], port: 443 };

/// The remote the tests fetch from and push to: `example.test` over TLS, sent with [`SECRET`].
fn target() -> RemoteTarget {
    let Ok(secret) = SecretName::new(SECRET_NAME) else {
        panic!("the secret's name conforms");
    };
    let auth = SecretAuth::Header {
        secret,
        header: HeaderName::from_static("authorization"),
        prefix: Str::from_static("Bearer "),
    };

    RemoteTarget {
        peer: Peer::Tls { host: bounded!("example.test"), port: 443 },
        repo_path: Str::from_static(REPO),
        auth: Some(auth),
    }
}

/// The Git name `text` spells.
fn oid(text: &str) -> GitOid {
    let Ok(oid) = GitOid::parse_hex(text) else {
        panic!("{text} is an object name");
    };
    oid
}

/// A bare engine running `Tcp`, `Http`, `Tls`, the journal, and the remote, whose host serves a store keeping
/// [`SECRET`] for `example.test`, a vault in memory, and a scripted TLS connector, recording its jobs.
struct Rig {
    harness: Harness<Bench>,
    remote: ActorRef<GitRemote>,
    /// The key of the next wire the outside carries a connection over.
    wires: u64,
}

impl Rig {
    /// A rig whose remote is made from `config`.
    fn new(config: GitRemoteConfig) -> Result<Self, Unheard> {
        let secrets: Arc<dyn SecretStore> = Arc::new(store());
        let vault: Arc<dyn Vault> = Arc::new(Memory::default());
        let connector: Arc<dyn TlsConnector> = Arc::new(ScriptedConnector::new());
        let services = Services::none()
            .with::<dyn SecretStore>(secrets)
            .with::<dyn Vault>(vault)
            .with::<dyn TlsConnector>(connector);
        let jobs: Arc<dyn Jobs> = Arc::new(Inline::new(Arc::new(services)));
        let tcp = TcpConfig {
            interface: bounded!("127.0.0.1"),
            most_listeners: 1,
            most_connections: 4,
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
        harness.add_root::<Tls>(&(), TlsConfig::carried(TlsSettings::default(), harness.protocol::<Carrying>()))?;
        let journal = JournalConfig { most_artifact_bytes: 1 << 16, most_batch_events: 64, most_read_entries: 256 };
        harness.add_root::<Journal>(&(), journal)?;
        harness.add_root::<GitRemote>(&(), config)?;
        Steps::engine(harness.host()).record_jobs();
        let mut rig = Self { remote: harness.root::<GitRemote>(), harness, wires: 0 };
        rig.settle();

        Ok(rig)
    }

    /// Settles the engine until no step hands out a job or blocking turn: so each job and blocking turn run inline,
    /// and all that follows from their answers, has run.
    fn settle(&mut self) {
        loop {
            self.harness.settle_blocking();
            if !self.jobs_started() {
                return;
            }
        }
    }

    /// Whether a step since last asked handed out a job.
    fn jobs_started(&mut self) -> bool {
        Steps::engine(self.harness.host())
            .take_jobbed()
            .into_iter()
            .any(|jobbed| matches!(jobbed, Jobbed::Started { .. }))
    }

    /// Steps until `reached` holds of the rig, failing once the engine settles without it.
    fn step_until(&mut self, what: &str, reached: impl Fn(&mut Self) -> bool) {
        while !reached(self) {
            if !self.harness.pump_one_blocking() {
                self.harness.step();
            }
            let is_idle = Steps::engine(self.harness.host()).is_idle();
            let has_blocking = !Steps::engine(self.harness.host()).blocking_in_flight().is_empty();
            let has_jobs = self.jobs_started();
            let is_reached = reached(self);
            assert!(is_reached || has_jobs || has_blocking || !is_idle, "the engine settled before {what}");
        }
    }

    /// Answers the dial `Tls` asks of the outside with a wire of its own, finishes the handshake picking HTTP/1.1,
    /// and answers with the server the test plays on it.
    fn accept(&mut self) -> Result<Server, Unheard> {
        self.settle();
        let dial: Requested<TcpConnect> = self.harness.asked()?;
        assert_eq!((dial.request.host.as_str(), dial.request.port), (HOST, 443), "the remote's server is dialed");
        let key = self.wires;
        self.wires += 1;
        self.harness.add_root::<Wire>(&key, WireConfig)?;
        let wire = keyed::<Wire>(&mut self.harness, key);
        self.harness.reply(dial, &Carried { transport: Wire::transport(wire), peer: PEER })?;
        self.settle();
        let mut server = Server { wire, read: 0 };
        server.deliver(self, &[Record::ServerDone { alpn: String::from("http/1.1") }])?;

        Ok(server)
    }

    /// Every entry of the journal's log.
    fn log(&mut self) -> Result<Vec<Entry>, Unheard> {
        let journal = self.harness.root::<Journal>();
        let asked = self.harness.ask(journal, &ReadEntries { since: Seq::ZERO, limit: 256 })?;
        let Answered::Yes(EntriesRead::Read { entries, .. }) = self.harness.answer(asked)? else {
            panic!("the journal reads its log");
        };
        let bytes = self.harness.read(&entries).map(<[u8]>::to_vec).unwrap_or_default();

        Ok(from_bytes::<Vec<Entry>>(&bytes, &mut Budget::new(1 << 22))?)
    }

    /// The position of the log's last entry.
    fn head(&mut self) -> Result<Seq, Unheard> {
        Ok(self.log()?.last().map_or(Seq::ZERO, |entry| entry.seq))
    }

    /// Asks the journal to append `batch` after its head, without waiting for its answer.
    fn append(&mut self, batch: &Batch) -> Result<Asked<Appended>, Unheard> {
        let expect_head = self.head()?;
        let batch = self.harness.put(to_bytes(batch)?)?;
        let journal = self.harness.root::<Journal>();

        self.harness.ask(journal, &Append { expect_head, batch })
    }

    /// Appends `batch` after the journal's head, and answers with the head after it.
    fn commit(&mut self, batch: &Batch) -> Result<Seq, Unheard> {
        let asked = self.append(batch)?;
        let Answered::Yes(Appended::Committed { head, .. }) = self.harness.answer(asked)? else {
            panic!("the batch commits");
        };

        Ok(head)
    }

    /// The artifact `reference` names, as the journal keeps it.
    fn artifact<K: Kind + Plain>(&mut self, reference: Ref<K>) -> Result<K, Unheard> {
        let journal = self.harness.root::<Journal>();
        let asked = self.harness.ask(journal, &ReadArtifact { digest: reference.digest() })?;
        let Answered::Yes(ArtifactRead::Found { kind_key, kind_id, payload }) = self.harness.answer(asked)? else {
            panic!("the journal keeps {:?}", reference.digest());
        };
        assert_eq!((kind_key, kind_id), (K::KEY, KindId::of::<K>()), "the artifact is kept as its kind");
        let bytes = self.harness.read(&payload).map(<[u8]>::to_vec).unwrap_or_default();

        Ok(from_bytes::<K>(&bytes, &mut Budget::new(bytes.len().saturating_mul(BYTES_PER_WRITTEN)))?)
    }
}

/// The root of type `T` keyed `key`, which stands.
fn keyed<T: Actor<Key = u64> + Root>(harness: &mut Harness<Bench>, key: u64) -> ActorRef<T> {
    let path = ActorPath::from_root(&PathSegment::new(T::NAME, &key));
    let Some(seated) = Steps::engine(harness.host()).table().found(&path, Declared::of::<T>().key()) else {
        panic!("the root {} keyed {key} stands", T::NAME);
    };

    ActorRef::found(seated)
}

/// A store keeping [`SECRET`] as [`SECRET_NAME`], allowed for `example.test` over TLS alone.
fn store() -> MemorySecretStore {
    let store = MemorySecretStore::new();
    let (Ok(name), Ok(input), Ok(scope)) =
        (SecretName::new(SECRET_NAME), SecretInput::new(SECRET.to_vec()), SecretScope::new("https:example.test"))
    else {
        panic!("the secret conforms");
    };
    let policy = SecretPolicy { allowed_scopes: vec![scope], description: Str::empty() };
    assert!(store.put(name, input, policy, SecretRetention::Ephemeral).is_ok(), "the store keeps the secret");

    store
}

/// One request the client wrote, as the server reads it.
#[derive(Debug)]
struct Request {
    /// Its request line: method, target, and version.
    line: String,
    /// Each header, its name lowercased.
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

impl Request {
    /// The value of the header `name`: none when it was not sent.
    fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(header, _)| header == name).map(|(_, value)| value.as_str())
    }
}

/// The Smart HTTP server the test plays on one wire.
struct Server {
    wire: ActorRef<Wire>,
    /// How many bytes written to the wire the server has read.
    read: usize,
}

impl Server {
    /// Delivers `records` over the wire, and settles.
    fn deliver(&mut self, rig: &mut Rig, records: &[Record]) -> Result<(), Unheard> {
        self.send(rig, records)?;
        rig.settle();

        Ok(())
    }

    /// Delivers `records` over the wire, without stepping.
    fn send(&mut self, rig: &mut Rig, records: &[Record]) -> Result<(), Unheard> {
        let bytes = rig.harness.put(Record::encode_all(records))?;
        rig.harness.tell(self.wire, &Deliver { bytes })?;

        Ok(())
    }

    /// The application data written to the wire since last read, the engine settled first.
    fn written(&mut self, rig: &mut Rig) -> Result<Vec<u8>, Unheard> {
        rig.settle();
        let written = rig.harness.state(self.wire)?.written().to_vec();
        let Ok(records) = Record::decode_all(&written[self.read..]) else {
            panic!("whole records were written");
        };
        self.read = written.len();

        Ok(records
            .into_iter()
            .flat_map(|record| match record {
                Record::Data(bytes) => bytes,
                _ => Vec::new(),
            })
            .collect())
    }

    /// The request the client wrote since last read, whole.
    fn request(&mut self, rig: &mut Rig) -> Result<Request, Unheard> {
        let written = self.written(rig)?;
        let Some(end) = written.windows(4).position(|window| window == b"\r\n\r\n") else {
            panic!("a whole head was written: {:?}", String::from_utf8_lossy(&written));
        };
        let head = String::from_utf8_lossy(&written[..end]).into_owned();
        let mut lines = head.split("\r\n");
        let line = lines.next().map(String::from).unwrap_or_default();
        let headers: Vec<(String, String)> = lines
            .filter_map(|header| header.split_once(':'))
            .map(|(name, value)| (name.to_ascii_lowercase(), String::from(value.trim())))
            .collect();
        let body = written[end + 4..].to_vec();
        let request = Request { line, headers, body };
        let length = request.header("content-length").map_or(0, |length| length.parse().unwrap_or(usize::MAX));
        assert_eq!(request.body.len(), length, "the whole body was written");

        Ok(request)
    }

    /// Whether the client wrote nothing since last read.
    fn is_quiet(&mut self, rig: &mut Rig) -> Result<bool, Unheard> {
        Ok(self.written(rig)?.is_empty())
    }

    /// The records of a `200` of `content_type` carrying `body`.
    fn ok(content_type: &str, body: &[u8]) -> Vec<Record> {
        let head = format!("HTTP/1.1 200 OK\r\ncontent-type: {content_type}\r\ncontent-length: {}\r\n\r\n", body.len());
        let response = [head.as_bytes(), body].concat();

        response.chunks(RECORD_BYTES).map(|chunk| Record::Data(chunk.to_vec())).collect()
    }

    /// Answers with a `200` of `content_type` carrying `body`, and settles.
    fn respond(&mut self, rig: &mut Rig, content_type: &str, body: &[u8]) -> Result<(), Unheard> {
        self.deliver(rig, &Self::ok(content_type, body))
    }
}

/// The ref advertisement of `service` for `refs`, the first line carrying `capabilities`: an empty repository's
/// placeholder when there are none.
fn advertisement(service: Service, refs: &[(GitOid, &str)], capabilities: &str) -> Vec<u8> {
    let mut out = Vec::new();
    let line = |out: &mut Vec<u8>, text: &[u8]| assert_eq!(write_pkt_line(out, text), Ok(()));
    line(&mut out, format!("# service={}\n", service.as_str()).as_bytes());
    write_flush(&mut out);
    let placeholder = [(GitOid::ZERO, "capabilities^{}")];
    let advertised = if refs.is_empty() {
        &placeholder[..]
    } else {
        refs
    };
    for (index, (oid, name)) in advertised.iter().enumerate() {
        let carried = if index == 0 {
            format!("\0{capabilities}")
        } else {
            String::new()
        };
        line(&mut out, format!("{oid} {name}{carried}\n").as_bytes());
    }
    write_flush(&mut out);

    out
}

/// `payload` multiplexed on band 1 of `side-band-64k`, in packets as large as a pkt-line holds, then a flush.
fn side_band(payload: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    for chunk in payload.chunks(MAX_DATA_BYTES - 1) {
        assert_eq!(write_pkt_line(&mut out, &[&[1], chunk].concat()), Ok(()));
    }
    write_flush(&mut out);

    out
}

/// The data of each pkt-line of `bytes` up to the first flush, and the bytes after it.
fn pkt_lines(mut bytes: &[u8]) -> (Vec<Vec<u8>>, &[u8]) {
    let mut lines = Vec::new();
    loop {
        let Ok((line, rest)) = read_pkt_line(bytes) else {
            panic!("the bytes are pkt-lines");
        };
        bytes = rest;
        match line {
            PktLine::Data(data) => lines.push(data.to_vec()),
            PktLine::Flush => return (lines, bytes),
            PktLine::Delim | PktLine::ResponseEnd => panic!("version 0 sends no {line:?}"),
        }
    }
}
