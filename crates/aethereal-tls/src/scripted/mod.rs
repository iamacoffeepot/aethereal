//! A connector whose sessions speak a scripted record format in the clear, and a wire that stands in for a dialed TCP
//! connection: for the tests of crates that run TLS connections, which play the server's side with [`Record`]s and
//! carry its bytes over a [`Wire`] in memory, with no cryptography and no socket (ADR-0066): one server on one wire is a
//! [`Served`]. A root made with
//! [`TlsConfig::carried`](crate::TlsConfig::carried) asks the test's [`Carrying`] to dial in place of `Tcp`, and is
//! answered with a wire's [`aethereal_tcp::Transport`].
//!
//! A record is a type byte, a big-endian `u16` length, and that many bytes. A session sends its hello as it is made;
//! answers each [`Record::ServerStep`] with a [`Record::ClientStep`]; finishes its handshake on
//! [`Record::ServerDone`], sending [`Record::Finished`]; and fails on [`Record::Reject`], or on any record out of
//! place, sending a [`Record::Alert`]. Once open, application data travels in [`Record::Data`], its bytes scrambled so
//! a test sees that each crossed the session; [`Record::CloseNotify`] ends the peer's side; and a
//! [`Record::KeyUpdate`] is answered with a [`Record::KeyUpdated`], as a message after the handshake that needs a
//! reply is.

mod served;
mod wire;

pub use served::{PEER, Served};
pub use wire::{Deliver, Hang, Wire, WireConfig, WireWriting};

pub use crate::tls::Carrying;

use crate::{PlaintextRead, TlsConnector, TlsFailure, TlsSession, TlsStream};

/// The most bytes of plaintext a session seals into one record, as TLS's own records hold at most 16 KiB.
pub const RECORD_BYTES: usize = 16 * 1024;

/// What application data's bytes are scrambled with on the wire: so a test that reads plaintext where ciphertext
/// should be fails.
const SCRAMBLE: u8 = 0x5a;

/// The bytes of a record's type and length.
const HEADER_BYTES: usize = 3;

/// One record of the scripted format.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Record {
    /// The client's hello: the host it dials, and the protocols it offers.
    Hello { host: String, alpn: Vec<String> },
    /// A step of the server's handshake, which the client answers with a [`Record::ClientStep`].
    ServerStep,
    /// The client's answer to a [`Record::ServerStep`].
    ClientStep,
    /// The server's end of the handshake, picking `alpn`: empty to pick none.
    ServerDone { alpn: String },
    /// The client's end of the handshake.
    Finished,
    /// The server refuses the handshake, as `why` says.
    Reject(TlsFailure),
    /// The client's alert, as its session failed `why`.
    Alert(TlsFailure),
    /// Application data, in the clear here: scrambled on the wire.
    Data(Vec<u8>),
    /// The end of the sender's side.
    CloseNotify,
    /// A message after the handshake that needs a reply.
    KeyUpdate,
    /// The client's reply to a [`Record::KeyUpdate`].
    KeyUpdated,
}

/// The bytes of records that did not read as whole records.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Torn;

impl Record {
    /// Its bytes on the wire.
    #[must_use]
    pub fn encode(&self) -> Vec<u8> {
        let (kind, payload) = match self {
            Self::Hello { host, alpn } => (1, format!("{host}\0{}", alpn.join(",")).into_bytes()),
            Self::ServerStep => (2, Vec::new()),
            Self::ClientStep => (3, Vec::new()),
            Self::ServerDone { alpn } => (4, alpn.clone().into_bytes()),
            Self::Finished => (5, Vec::new()),
            Self::Reject(why) => (6, vec![failure_byte(*why)]),
            Self::Alert(why) => (7, vec![failure_byte(*why)]),
            Self::Data(bytes) => (8, bytes.iter().map(|byte| byte ^ SCRAMBLE).collect()),
            Self::CloseNotify => (9, Vec::new()),
            Self::KeyUpdate => (10, Vec::new()),
            Self::KeyUpdated => (11, Vec::new()),
        };
        let length = u16::try_from(payload.len()).unwrap_or(u16::MAX).to_be_bytes();
        let mut bytes = vec![kind, length[0], length[1]];
        bytes.extend_from_slice(&payload);

        bytes
    }

    /// The bytes of `records`, one after another.
    #[must_use]
    pub fn encode_all(records: &[Self]) -> Vec<u8> {
        records.iter().flat_map(Self::encode).collect()
    }

    /// `bytes` as application data, in records as large as a session seals.
    #[must_use]
    pub fn data(bytes: &[u8]) -> Vec<Self> {
        bytes.chunks(RECORD_BYTES).map(|chunk| Self::Data(chunk.to_vec())).collect()
    }

    /// Every record `bytes` hold, all of them whole.
    ///
    /// # Errors
    ///
    /// [`Torn`] when they end inside a record, or hold one of no known type.
    pub fn decode_all(mut bytes: &[u8]) -> Result<Vec<Self>, Torn> {
        let mut records = Vec::new();
        while !bytes.is_empty() {
            let Some((record, length)) = Self::decode(bytes) else {
                return Err(Torn);
            };
            records.push(record.ok_or(Torn)?);
            bytes = &bytes[length..];
        }

        Ok(records)
    }

    /// The record at the front of `bytes` and how many bytes it takes: none while it is not whole, and an unknown
    /// record as `None` inside.
    fn decode(bytes: &[u8]) -> Option<(Option<Self>, usize)> {
        let [kind, high, low] = *bytes.first_chunk::<HEADER_BYTES>()?;
        let length = usize::from(u16::from_be_bytes([high, low]));
        let payload = bytes.get(HEADER_BYTES..HEADER_BYTES + length)?;
        let text = || String::from_utf8_lossy(payload).into_owned();
        let failure = || payload.first().copied().map(failure_of);
        let record = match kind {
            1 => {
                let text = text();
                let (host, alpn) = text.split_once('\0').unwrap_or((&text, ""));
                let alpn = alpn.split(',').filter(|name| !name.is_empty()).map(String::from).collect();
                Some(Self::Hello { host: String::from(host), alpn })
            }
            2 => Some(Self::ServerStep),
            3 => Some(Self::ClientStep),
            4 => Some(Self::ServerDone { alpn: text() }),
            5 => Some(Self::Finished),
            6 => failure().map(Self::Reject),
            7 => failure().map(Self::Alert),
            8 => Some(Self::Data(payload.iter().map(|byte| byte ^ SCRAMBLE).collect())),
            9 => Some(Self::CloseNotify),
            10 => Some(Self::KeyUpdate),
            11 => Some(Self::KeyUpdated),
            _ => None,
        };

        Some((record, HEADER_BYTES + length))
    }
}

/// The byte a failure is written as.
const fn failure_byte(failure: TlsFailure) -> u8 {
    match failure {
        TlsFailure::InvalidName => 0,
        TlsFailure::CertificateRejected => 1,
        TlsFailure::ProtocolError => 2,
        TlsFailure::UnexpectedEof => 3,
        TlsFailure::TimedOut => 4,
        TlsFailure::TooLarge => 5,
        TlsFailure::Unavailable => 6,
    }
}

/// The failure the byte `byte` is written for: one of no failure's reads as a broken protocol.
const fn failure_of(byte: u8) -> TlsFailure {
    match byte {
        0 => TlsFailure::InvalidName,
        1 => TlsFailure::CertificateRejected,
        3 => TlsFailure::UnexpectedEof,
        4 => TlsFailure::TimedOut,
        5 => TlsFailure::TooLarge,
        6 => TlsFailure::Unavailable,
        _ => TlsFailure::ProtocolError,
    }
}

/// A connector whose sessions speak the scripted format: each makes its hello as it is made, or is refused as the
/// connector was built to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScriptedConnector {
    refusal: Refusal,
}

/// Whether a connector makes sessions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Refusal {
    /// It makes one for any host with a name.
    Never,
    /// It refuses every one, as this says.
    Always(TlsFailure),
}

impl ScriptedConnector {
    /// A connector that makes a session for any host with a name.
    #[must_use]
    pub const fn new() -> Self {
        Self { refusal: Refusal::Never }
    }

    /// A connector that refuses every session, `why`.
    #[must_use]
    pub const fn refusing(why: TlsFailure) -> Self {
        Self { refusal: Refusal::Always(why) }
    }
}

impl Default for ScriptedConnector {
    fn default() -> Self {
        Self::new()
    }
}

impl TlsConnector for ScriptedConnector {
    fn connect(&self, host: &str, alpn: &[&str]) -> Result<TlsSession, TlsFailure> {
        if let Refusal::Always(why) = self.refusal {
            return Err(why);
        }
        if host.is_empty() {
            return Err(TlsFailure::InvalidName);
        }
        let offered: Vec<String> = alpn.iter().map(|&name| String::from(name)).collect();
        let hello = Record::Hello { host: String::from(host), alpn: offered.clone() }.encode();

        Ok(TlsSession::new(ScriptedStream {
            stage: Stage::Handshaking,
            offered,
            alpn: Vec::new(),
            inbox: Vec::new(),
            outbox: hello,
            plaintext: Vec::new(),
            peer: Side::Open,
            own: Side::Open,
        }))
    }
}

/// Where a scripted session stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stage {
    Handshaking,
    Open,
    Failed(TlsFailure),
}

/// Whether one side of a session still sends.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Side {
    Open,
    Closed,
}

/// A scripted session's state.
struct ScriptedStream {
    stage: Stage,
    offered: Vec<String>,
    /// The protocol the server picked: empty for none.
    alpn: Vec<u8>,
    /// Bytes fed that do not yet make a whole record.
    inbox: Vec<u8>,
    outbox: Vec<u8>,
    plaintext: Vec<u8>,
    peer: Side,
    own: Side,
}

impl ScriptedStream {
    /// Fails the session `why`, its alert left to drain.
    fn fail(&mut self, why: TlsFailure) -> TlsFailure {
        self.stage = Stage::Failed(why);
        self.outbox.extend(Record::Alert(why).encode());

        why
    }

    /// Takes `record` from the peer.
    fn take(&mut self, record: Record) -> Result<(), TlsFailure> {
        match (self.stage, record) {
            (Stage::Handshaking, Record::ServerStep) => self.outbox.extend(Record::ClientStep.encode()),
            (Stage::Handshaking, Record::ServerDone { alpn }) => {
                let is_offered = alpn.is_empty() || self.offered.contains(&alpn);
                if !is_offered {
                    return Err(TlsFailure::ProtocolError);
                }
                self.alpn = alpn.into_bytes();
                self.stage = Stage::Open;
                self.outbox.extend(Record::Finished.encode());
            }
            (Stage::Handshaking, Record::Reject(why)) => return Err(why),
            (Stage::Open, Record::Data(bytes)) if self.peer == Side::Open => self.plaintext.extend(bytes),
            (Stage::Open, Record::CloseNotify) => self.peer = Side::Closed,
            (Stage::Open, Record::KeyUpdate) => self.outbox.extend(Record::KeyUpdated.encode()),
            _ => return Err(TlsFailure::ProtocolError),
        }

        Ok(())
    }

    /// The failure it has met, if any.
    const fn failed(&self) -> Result<(), TlsFailure> {
        match self.stage {
            Stage::Failed(why) => Err(why),
            Stage::Handshaking | Stage::Open => Ok(()),
        }
    }
}

impl TlsStream for ScriptedStream {
    fn feed_ciphertext(&mut self, bytes: &[u8]) -> Result<(), TlsFailure> {
        self.failed()?;
        self.inbox.extend_from_slice(bytes);
        while let Some((record, length)) = Record::decode(&self.inbox) {
            self.inbox.drain(..length);
            let taken = record.ok_or(TlsFailure::ProtocolError).and_then(|record| self.take(record));
            if let Err(why) = taken {
                return Err(self.fail(why));
            }
        }

        Ok(())
    }

    fn drain_ciphertext(&mut self, out: &mut Vec<u8>) -> Result<(), TlsFailure> {
        out.append(&mut self.outbox);

        Ok(())
    }

    fn read_plaintext(&mut self, out: &mut Vec<u8>, limit: usize) -> Result<PlaintextRead, TlsFailure> {
        self.failed()?;
        if !self.plaintext.is_empty() {
            let count = self.plaintext.len().min(limit);
            out.extend(self.plaintext.drain(..count));
            return Ok(PlaintextRead::Bytes(count));
        }
        if self.peer == Side::Closed {
            return Ok(PlaintextRead::Eof);
        }

        Ok(PlaintextRead::WouldBlock)
    }

    /// Seals one record of at most [`RECORD_BYTES`] at a time, so a long write is taken in several calls.
    fn write_plaintext(&mut self, bytes: &[u8]) -> Result<usize, TlsFailure> {
        self.failed()?;
        let is_open = self.stage == Stage::Open && self.own == Side::Open;
        if !is_open {
            return Err(TlsFailure::ProtocolError);
        }
        let count = bytes.len().min(RECORD_BYTES);
        self.outbox.extend(Record::Data(bytes[..count].to_vec()).encode());

        Ok(count)
    }

    fn send_close_notify(&mut self) {
        if self.own == Side::Open {
            self.outbox.extend(Record::CloseNotify.encode());
            self.own = Side::Closed;
        }
    }

    fn is_handshaking(&self) -> bool {
        self.stage == Stage::Handshaking
    }

    fn alpn_protocol(&self) -> Option<&[u8]> {
        if self.alpn.is_empty() {
            return None;
        }

        Some(&self.alpn)
    }
}
