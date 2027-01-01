//! The server of a connection the engine dials, as a test plays it: what it delivers over a [`Wire`], and what the
//! client wrote it since it last read.
//!
//! Nothing here steps the engine but the wait for a dial: how far it must settle for what was delivered to have its
//! effect, across jobs run inline or blocking turns pumped, is the test's to say.

use super::{Deliver, Record, Wire, WireConfig};
use crate::Carried;
use aethereal_actor::{ActorRef, Declared, Table};
use aethereal_data::{ActorPath, Kind, PathSegment};
use aethereal_substrate::harness::{Harness, Requested, Steps, Unheard};
use aethereal_tcp::{Connect, SocketAddress};

/// Where each wire reached, as the client is told.
pub const PEER: SocketAddress = SocketAddress::V4 { octets: [192, 0, 2, 7], port: 443 };

/// The server at the far end of one wire.
pub struct Served {
    /// The wire its connection is carried over.
    pub wire: ActorRef<Wire>,
    /// How many of the bytes written to the wire it has read.
    read: usize,
}

impl Served {
    /// Answers the next dial `Tls` asks of the outside with a new wire keyed `key`, and answers with the server at its
    /// far end and the dial it was. The client hears of the wire once the engine is stepped.
    ///
    /// # Errors
    ///
    /// When nothing is dialed before the engine's budget is spent, or a wire keyed `key` already stands.
    ///
    /// # Panics
    ///
    /// Never: the wire made is found.
    pub fn accept<H: Steps>(harness: &mut Harness<H>, key: u64) -> Result<(Self, Connect), Unheard> {
        let asked: Requested<Connect> = harness.asked()?;
        let dial =
            Connect { host: asked.request.host.clone(), port: asked.request.port, framing: asked.request.framing };
        harness.add_root::<Wire>(&key, WireConfig)?;
        let path = ActorPath::from_root(&PathSegment::new(Wire::NAME, &key));
        let Some(seated) = Steps::engine(harness.host()).table().found(&path, Declared::of::<Wire>().key()) else {
            panic!("the wire keyed {key} stands");
        };
        let wire = ActorRef::found(seated);
        harness.reply(asked, &Carried { transport: Wire::transport(wire), peer: PEER })?;

        Ok((Self { wire, read: 0 }, dial))
    }

    /// Delivers the end of the server's handshake, picking HTTP/1.1.
    ///
    /// # Errors
    ///
    /// When the wire has ended.
    pub fn shake<H: Steps>(&self, harness: &mut Harness<H>) -> Result<(), Unheard> {
        self.deliver(harness, &[Record::ServerDone { alpn: String::from("http/1.1") }])
    }

    /// Delivers `records` as one chunk.
    ///
    /// # Errors
    ///
    /// When the wire has ended.
    pub fn deliver<H: Steps>(&self, harness: &mut Harness<H>, records: &[Record]) -> Result<(), Unheard> {
        let bytes = harness.put(Record::encode_all(records))?;

        harness.tell(self.wire, &Deliver { bytes })
    }

    /// The records the client wrote since last read.
    ///
    /// # Errors
    ///
    /// When the wire has ended.
    ///
    /// # Panics
    ///
    /// When the client wrote part of a record, or what is none.
    pub fn records<H: Steps>(&mut self, harness: &mut Harness<H>) -> Result<Vec<Record>, Unheard> {
        let written = harness.state(self.wire)?.written();
        let Ok(records) = Record::decode_all(&written[self.read..]) else {
            panic!("the client writes whole records");
        };
        self.read = written.len();

        Ok(records)
    }

    /// The application data the client wrote since last read.
    ///
    /// # Errors
    ///
    /// When the wire has ended.
    ///
    /// # Panics
    ///
    /// When the client wrote part of a record, or what is none.
    pub fn plaintext<H: Steps>(&mut self, harness: &mut Harness<H>) -> Result<Vec<u8>, Unheard> {
        let data = self.records(harness)?.into_iter().map(|record| match record {
            Record::Data(bytes) => bytes,
            _ => Vec::new(),
        });

        Ok(data.flatten().collect())
    }
}
