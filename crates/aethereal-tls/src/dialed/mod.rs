//! A TLS connection: a client session over one dialed TCP connection, which it alone reads (ADR-0066). It runs its
//! handshake off the step, a job at a time, and once open seals and opens each record in its own turn, serving the
//! plaintext it reads as a [`Reading`] stream and taking writes as [`Writing`], exactly as a dialed TCP connection
//! does, so its holder cannot tell the two apart but by what they carry.
//!
//! What it is asked to write waits as plaintext: it seals a piece at a time, the next once the TCP connection has
//! written the one before, so however large a write is, no more than a piece is held sealed beside it, and the TCP
//! connection, holding nothing else, takes every piece.
//!
//! Its reader's credit paces it: it feeds its session the next chunk of ciphertext only when the session has no
//! plaintext left and its reader has credit, and grants `Tcp` credit only when it needs more ciphertext, so a reader
//! that falls behind holds the TCP window shut. Its halves end apart, as a TCP connection's do: finished, it sends
//! `close_notify` and finishes the TCP connection's write half, and reads on; its peer's `close_notify` ends its
//! reader's stream `Peer`, and it writes on until it is finished. A TCP connection that ends without `close_notify`
//! ends its reader's stream `Reset`, so a response cut short is never read as whole.

mod handshake;

pub use handshake::{Opened, Stepped, TlsHandshakeStep, TlsOpen};

use crate::{AlpnProtocol, HandshakeFailed, HandshakeReady, PlaintextRead, Tls, TlsFailure, TlsSession, TlsSettings};
use aethereal_actor::{
    ActorRef, Answered, Beginning, Bytes, Ended, Enough, ErasedActorRef, Fault, Handle, Held, JobId, Later, More,
    Number, Open, Part, Reply, Serving, Sleep, Slept, Speaks, StreamKey, Streams, Taken, Turn, Unsent, actor,
};
use aethereal_data::{Bound, Plain};
use aethereal_tcp::{
    Backlog, Finish, Frame, Framed, Framing, HostName, HungUp, Read, Reading, Shut, Transport, Write, Wrote,
};
use core::num::NonZeroU32;
use core::time::Duration;
use core::{iter, mem};

/// The most bytes of plaintext a connection reads from its session in one call.
const PLAINTEXT_READ_BYTES: usize = 64 * 1024;

/// The most bytes of plaintext a connection seals in one turn, and so holds sealed until its TCP connection writes
/// them: sixteen whole records, whose sealing takes under a millisecond.
const SEAL_BYTES: usize = 256 * 1024;

/// What a connection is made from: its key beneath the root, the TCP connection it runs over, the host whose
/// certificate it checks, the application protocols it offers, how it frames the plaintext it reads, and its limits.
#[derive(Bound)]
#[kind(name = "aether.tls.dialed_config")]
pub struct TlsDialedConfig {
    pub key: u64,
    pub transport: Transport,
    pub host: HostName,
    pub alpn: Vec<AlpnProtocol>,
    pub framing: Framing,
    pub settings: TlsSettings,
}

/// What a connection keeps for the sleep its handshake must finish within.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.tls.deadline")]
pub struct Deadline;

/// What a connection keeps for the job making its session.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.tls.opening")]
pub struct Opening;

/// What a connection keeps for a step of its handshake.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.tls.stepping")]
pub struct Stepping;

/// What a connection keeps for ciphertext it asked its TCP connection to write.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.tls.ciphertext")]
pub struct Ciphertext {
    /// The bytes of its holder's writes sealed in it: none when it is all the session's own, as a handshake's message,
    /// an alert, `close_notify`, or a reply to a message after the handshake is.
    plaintext_bytes: u64,
}

/// Where a connection's session stands.
#[derive(Bound)]
enum Phase {
    /// The session is being made, off the step: ciphertext that arrives waits.
    Opening { deadline: JobId },
    /// A step of the handshake runs, the session with it: ciphertext that arrives waits.
    Stepping { deadline: JobId },
    /// The handshake waits for the peer's next ciphertext, the session at home.
    Handshaking { session: Handle<TlsSession>, deadline: JobId },
    /// The handshake has succeeded: records are sealed and opened in turn.
    Open { session: Handle<TlsSession> },
    /// The connection has closed.
    Closed,
}

/// Whether the TCP connection's read stream still runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
enum Line {
    /// It does.
    Open,
    /// It has ended, as `HungUp` says: the ciphertext waiting is all that will come.
    Ended(HungUp),
}

/// Where the connection's reading stands, for its holder.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Bound)]
enum ReadHalf {
    /// No one reads it yet.
    Waiting,
    /// `reader` reads it, through the stream `stream` names.
    Reading { stream: StreamKey, reader: ErasedActorRef },
    /// The peer sent `close_notify`: `reader`'s stream ended `Peer`. Only the reader ending still hangs up.
    Ended { reader: ErasedActorRef },
}

/// Where the connection's writing stands, for its holder.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
enum WriteHalf {
    /// It takes writes.
    Open,
    /// It was asked to finish with writes unsent: it writes them, then sends `close_notify`. A write is answered
    /// `Finished`.
    Finishing,
    /// It sent `close_notify` and finished its TCP connection's write half: a write is answered `Finished`.
    Finished,
}

/// A holder's write waiting to be sent, and the request it answers once the TCP connection has written all of it.
#[derive(Bound)]
struct Pending {
    /// What the framing writes before the parts: under `LengthPrefixed`, their length.
    prefix: Vec<u8>,
    parts: Vec<Bytes>,
    /// How many bytes the prefix and the parts hold together: never none.
    length: u64,
    held: Held<Wrote>,
}

impl Pending {
    /// Its prefix and the bytes of each of its parts, in the order they are sealed.
    fn pieces<'p, A>(&'p self, turn: &'p Turn<'_, A>) -> impl Iterator<Item = &'p [u8]> {
        let parts = self.parts.iter().map(|part| turn.read(part));

        iter::once(&self.prefix[..]).chain(parts)
    }
}

/// A TLS connection beneath the root, keyed by the root's count: read through a [`Reading`] stream, written with
/// [`Write`], finished with [`Finish`], hung up with [`Shut`], as a dialed TCP connection is (ADR-0066). The root
/// hands it out only once its handshake has succeeded.
#[derive(Bound)]
#[kind(name = "aether.tls.dialed")]
pub struct TlsDialed {
    key: u64,
    /// The TCP connection it runs over.
    transport: Transport,
    framing: Framing,
    most_unsent_bytes: u64,
    most_handshake_bytes: u64,
    /// The TCP connection's read stream, of ciphertext.
    wire: Streams<Reading, ()>,
    wire_stream: Number,
    /// The chunks of ciphertext taken whose credit is not yet granted back: granted once only more ciphertext would
    /// take the connection further.
    withheld: u32,
    /// Chunks of ciphertext taken and not yet fed the session, in order.
    inbound: Vec<Vec<u8>>,
    line: Line,
    /// The bytes of ciphertext the peer has sent before the handshake ended.
    handshake_bytes: u64,
    phase: Phase,
    /// Plaintext read from the session and not yet framed.
    plain: Vec<u8>,
    serving: Serving<Reading>,
    read_half: ReadHalf,
    write_half: WriteHalf,
    /// The holder's writes the TCP connection has not written whole, in order.
    unsent: Vec<Pending>,
    /// How many bytes of the first unsent write the TCP connection has written.
    written: u64,
    /// The bytes it last told the engine it holds unsent, so it tells again only when they change (ADR-0053).
    told_unsent: u64,
    /// The writes of ciphertext the TCP connection has not answered: once open, one at a time.
    wire_writes: u32,
}

#[actor(key = u64, parent = Tls)]
impl TlsDialed {
    /// Opens the TCP connection's stream, so it is its only reader from the first, starts the handshake's deadline,
    /// and has its session made off the step.
    fn begin(config: TlsDialedConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        let TlsDialedConfig { key, transport, host, alpn, framing, settings } = config;
        let window = NonZeroU32::new(settings.window).unwrap_or(NonZeroU32::MIN);
        let mut wire = Streams::new(window);
        let wire_stream = wire.open(turn, transport.reading, Read, ())?;
        let until = turn.now() + Duration::from_millis(u64::from(settings.handshake_within_millis));
        let deadline = turn.run(&Sleep { until }, &Deadline)?;
        turn.run(&TlsOpen { host, alpn }, &Opening)?;

        Ok(Self {
            key,
            transport,
            framing,
            // A length-prefixed connection holds at least one frame of the most bytes its framing allows.
            most_unsent_bytes: u64::from(settings.most_unsent_bytes).max(framing.min_unsent_bytes()),
            most_handshake_bytes: u64::from(settings.most_handshake_bytes),
            wire,
            wire_stream,
            withheld: 0,
            inbound: Vec::new(),
            line: Line::Open,
            handshake_bytes: 0,
            phase: Phase::Opening { deadline },
            plain: Vec::new(),
            serving: Serving::new(),
            read_half: ReadHalf::Waiting,
            write_half: WriteHalf::Open,
            unsent: Vec::new(),
            written: 0,
            told_unsent: 0,
            wire_writes: 0,
        })
    }

    /// The session is made: its hello is sent, and its handshake goes on with what the peer has sent so far.
    #[answer]
    fn opened(
        &mut self,
        (answered, Opening): (Answered<Opened>, Opening),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Phase::Opening { deadline } = self.phase else {
            return Ok(());
        };
        match answered {
            Answered::Yes(Opened::Ready { session, hello }) => {
                let session = turn.take(session)?;
                self.write_wire(turn, hello, 0)?;
                self.phase = Phase::Handshaking { session, deadline };
                self.step(turn)
            }
            Answered::Yes(Opened::Failed(why)) => self.fail_handshake(turn, why),
            // The job that makes it faulted: the connector broke, and no session will be made.
            Answered::No(_) => self.fail_handshake(turn, TlsFailure::ProtocolError),
        }
    }

    /// A step of the handshake has run: what it left to send is sent, and the handshake goes on, succeeds, or fails.
    #[answer]
    fn stepped(
        &mut self,
        (answered, Stepping): (Answered<Stepped>, Stepping),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Phase::Stepping { deadline } = self.phase else {
            return Ok(());
        };
        match answered {
            Answered::Yes(Stepped::Handshaking { session, outbound }) => {
                let session = turn.take(session)?;
                self.write_wire(turn, outbound, 0)?;
                self.phase = Phase::Handshaking { session, deadline };
                self.step(turn)
            }
            Answered::Yes(Stepped::Ready { session, outbound, alpn }) => {
                let session = turn.take(session)?;
                self.write_wire(turn, outbound, 0)?;
                turn.cancel(deadline);
                self.phase = Phase::Open { session };
                turn.to(turn.parent()).send(&HandshakeReady { key: self.key, alpn })?;
                self.pump(turn)
            }
            Answered::Yes(Stepped::Failed { outbound, why }) => {
                self.write_wire(turn, outbound, 0)?;
                self.fail_handshake(turn, why)
            }
            Answered::No(_) => self.fail_handshake(turn, TlsFailure::ProtocolError),
        }
    }

    /// The handshake's time is up, unless it has ended. A host whose timer cannot wait answers the sleep `No`, and
    /// the handshake is then given as long as it takes.
    #[answer]
    fn deadline(
        &mut self,
        (answered, Deadline): (Answered<Slept>, Deadline),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let is_handshaking =
            matches!(self.phase, Phase::Opening { .. } | Phase::Stepping { .. } | Phase::Handshaking { .. });
        let has_come = matches!(answered, Answered::Yes(Slept));
        if is_handshaking && has_come {
            return self.fail_handshake(turn, TlsFailure::TimedOut);
        }

        Ok(())
    }

    /// A chunk of ciphertext from the TCP connection, taken without granting its credit back: it is granted once the
    /// connection needs more.
    #[tell]
    fn part(&mut self, part: Part<Reading>, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Some(Taken { value, .. }) = self.wire.part_held(turn, part) else {
            return Ok(());
        };
        self.withheld += 1;
        let ciphertext = turn.read(&value.bytes).to_vec();
        match self.phase {
            Phase::Closed => Ok(()),
            Phase::Open { .. } => {
                self.inbound.push(ciphertext);
                self.pump(turn)
            }
            Phase::Opening { .. } | Phase::Stepping { .. } | Phase::Handshaking { .. } => {
                self.handshake_bytes += ciphertext.len() as u64;
                self.inbound.push(ciphertext);
                if self.handshake_bytes > self.most_handshake_bytes {
                    return self.fail_handshake(turn, TlsFailure::TooLarge);
                }
                self.step(turn)
            }
        }
    }

    /// The TCP connection's stream has ended: the ciphertext waiting is read on as far as it goes.
    #[answer]
    fn wire_ended(
        &mut self,
        (answered, number): (Answered<HungUp>, Number),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        self.wire.answered(turn, &answered, number)?;
        let how = match answered {
            Answered::Yes(how) => how,
            Answered::No(_) => HungUp::Reset,
        };
        self.line = Line::Ended(how);
        match self.phase {
            Phase::Handshaking { .. } => self.step(turn),
            Phase::Open { .. } => self.pump(turn),
            Phase::Opening { .. } | Phase::Stepping { .. } | Phase::Closed => Ok(()),
        }
    }

    /// Opens the stream `open` asks for: the connection's reader; or a second, finished at once as `Busy`; or one
    /// opened once the peer has sent `close_notify`, finished at once as `Peer`.
    #[request]
    fn open(
        &mut self,
        open: Open<Reading>,
        turn: &mut Turn<'_, Self, Speaks<(Part<Reading>,)>>,
    ) -> Result<Later<HungUp>, Fault> {
        let (stream, Read, later) = self.serving.open(turn, open);
        let refused = match self.read_half {
            ReadHalf::Waiting => {
                self.read_half = ReadHalf::Reading { stream, reader: turn.sender() };
                return Ok(later);
            }
            ReadHalf::Reading { .. } => HungUp::Busy,
            ReadHalf::Ended { .. } => HungUp::Peer,
        };
        if let Some(second) = self.serving.take(stream) {
            second.finish(turn, &refused)?;
        }

        Ok(later)
    }

    /// Adds the credit `more` grants to the reader's stream, and reads with it.
    #[tell]
    fn more(&mut self, more: More, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.serving.more(turn, &more);

        self.pump(turn)
    }

    /// The reader stops reading: the connection hangs up.
    #[tell]
    fn enough(&mut self, enough: Enough, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Some(stopped) = self.serving.stop(turn, &enough) else {
            return Ok(());
        };
        self.read_half = ReadHalf::Waiting;
        stopped.finish(turn, &HungUp::Shut)?;

        self.hang_up(turn, HungUp::Shut)
    }

    /// An actor watched has ended: when it was the reader, no one is left to read or to finish writing, and the
    /// connection hangs up.
    #[ended]
    fn ended(&mut self, ended: Ended, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        drop(self.serving.ended(&ended));
        if !self.read_half.is_read_by(ended.actor()) {
            return Ok(());
        }
        self.read_half = ReadHalf::Waiting;

        self.hang_up(turn, HungUp::Shut)
    }

    /// Takes `write` to seal and send, a piece at a time, answering once the TCP connection has written all of it; or
    /// answers `Full` when bytes held unsent leave no room for it, `Finished` once it was asked to finish, and
    /// `HungUp` when its session is not open. A write of nothing is sent as it comes.
    #[request]
    fn write(&mut self, write: Write, turn: &mut Turn<'_, Self>) -> Result<Reply<Wrote>, Fault> {
        let Phase::Open { .. } = self.phase else {
            return Ok(Reply::Now(Wrote::HungUp));
        };
        if self.write_half != WriteHalf::Open {
            return Ok(Reply::Now(Wrote::Finished));
        }
        let parts_length: usize = write.parts.iter().map(|part| turn.read(part).len()).sum();
        let prefix = self.framing.prefix(parts_length);
        let length = (prefix.len() + parts_length) as u64;
        if length == 0 {
            return Ok(Reply::Now(Wrote::Sent));
        }
        let backlog = Backlog { bytes: self.waiting(), most_bytes: self.most_unsent_bytes };
        if !backlog.takes(length) {
            return Ok(Reply::Now(Wrote::Full));
        }
        let (held, later) = turn.hold();
        self.unsent.push(Pending { prefix, parts: write.parts, length, held });
        self.write_on(turn)?;
        self.tell_unsent(turn);

        Ok(Reply::Later(later))
    }

    /// Asked to finish writing: `close_notify` follows every write taken before it, and the TCP connection's write half
    /// is finished after it, while the connection reads on until its peer's `close_notify`. A second ask changes
    /// nothing.
    #[tell]
    fn finish(&mut self, _: Finish, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Phase::Open { .. } = self.phase else {
            return Ok(());
        };
        if self.write_half != WriteHalf::Open {
            return Ok(());
        }
        self.write_half = WriteHalf::Finishing;
        self.write_on(turn)?;

        self.close_when_done(turn);

        Ok(())
    }

    /// Asked to hang up: it does, and so does its TCP connection.
    #[tell]
    fn shut(&mut self, _: Shut, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.hang_up(turn, HungUp::Shut)
    }

    /// Ciphertext is written: each of its holder's writes it ended is answered `Sent`, and the next is sealed. Or the
    /// TCP connection would not take it: a TLS stream with a record missing cannot go on, so the connection hangs up.
    #[answer]
    fn wrote(
        &mut self,
        (answered, ciphertext): (Answered<Wrote>, Ciphertext),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        self.wire_writes -= 1;
        let Phase::Open { .. } = self.phase else {
            return Ok(());
        };
        if answered != Answered::Yes(Wrote::Sent) {
            return self.hang_up(turn, HungUp::Reset);
        }

        self.sent(turn, ciphertext.plaintext_bytes)?;
        self.write_on(turn)?;
        self.tell_unsent(turn);

        self.close_when_done(turn);

        Ok(())
    }
}

impl TlsDialed {
    /// Moves the handshake on: the ciphertext waiting goes to a step, off the step, with the session; or, with none
    /// waiting, the TCP connection is granted credit for more; or, with none to come, the handshake has failed.
    fn step(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Phase::Handshaking { .. } = self.phase else {
            return Ok(());
        };
        if self.inbound.is_empty() {
            return match self.line {
                Line::Open => self.grant(turn),
                Line::Ended(_) => self.fail_handshake(turn, TlsFailure::UnexpectedEof),
            };
        }
        let ciphertext: Vec<u8> = self.inbound.drain(..).flatten().collect();
        let Ok(ciphertext) = turn.put(ciphertext) else {
            return self.fail_handshake(turn, TlsFailure::TooLarge);
        };
        let Phase::Handshaking { session, deadline } = mem::replace(&mut self.phase, Phase::Closed) else {
            return Ok(());
        };
        let session = turn.give(session)?;
        turn.run(&TlsHandshakeStep { session, ciphertext }, &Stepping)?;
        self.phase = Phase::Stepping { deadline };

        self.grant(turn)
    }

    /// Reads, frames, and sends its reader as many frames as its credit allows: from the plaintext the session holds,
    /// and when it holds none, from the next chunk of ciphertext; and when none is waiting, grants the TCP connection
    /// the credit withheld, or, when none will come, ends the read half.
    fn pump(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        loop {
            let ReadHalf::Reading { stream: key, .. } = self.read_half else {
                return Ok(());
            };
            if !self.serving.has_credit(key) {
                return Ok(());
            }
            match self.framing.frame(&self.plain) {
                Framed::Frame { skip, bytes } => {
                    self.send_frame(turn, key, skip, bytes)?;
                    continue;
                }
                Framed::TooLarge => return self.hang_up(turn, HungUp::TooLarge),
                Framed::More => {}
            }
            let room = self.framing.most().saturating_sub(self.plain.len()).min(PLAINTEXT_READ_BYTES);
            let Phase::Open { session } = &mut self.phase else {
                return Ok(());
            };
            match turn.open(session)?.read_plaintext(&mut self.plain, room) {
                Ok(PlaintextRead::Bytes(count)) if count > 0 => continue,
                Ok(PlaintextRead::Bytes(_) | PlaintextRead::WouldBlock) => {}
                Ok(PlaintextRead::Eof) => return self.peer_closed(turn),
                Err(_) => return self.fail_open(turn),
            }
            if self.inbound.is_empty() {
                return match self.line {
                    Line::Open => self.grant(turn),
                    Line::Ended(how) => self.wire_closed(turn, how),
                };
            }
            let ciphertext = self.inbound.remove(0);
            let Phase::Open { session } = &mut self.phase else {
                return Ok(());
            };
            // A message after the handshake, as a key update, may leave a reply to send.
            let fed = turn.open(session)?.feed_ciphertext(&ciphertext);
            if fed.is_err() {
                return self.fail_open(turn);
            }
            self.write_on(turn)?;
        }
    }

    /// Cuts the frame at the front of the plaintext, `bytes` long after `skip` bytes, and sends it to the reader's
    /// stream `key`, which has credit.
    fn send_frame(
        &mut self,
        turn: &mut Turn<'_, Self>,
        key: StreamKey,
        skip: usize,
        bytes: usize,
    ) -> Result<(), Fault> {
        let end = skip + bytes;
        let mut frame = turn.buffer(bytes);
        frame.extend_from_slice(&self.plain[skip..end]);
        let frame = Vec::from(frame);
        self.plain.drain(..end);
        let Ok(frame) = turn.put(frame) else {
            return self.hang_up(turn, HungUp::NoRoom);
        };
        let Some(stream) = self.serving.get_mut(key) else {
            return Ok(());
        };
        if let Err(Unsent::Unwritable(error)) = stream.send(turn, Frame { bytes: frame }) {
            return Err(error.into());
        }

        Ok(())
    }

    /// The peer sent `close_notify`: the reader's stream ends `Peer`, and the read half with it, what was read past
    /// the last whole frame dropped. The connection writes on until it is finished, and closes then.
    fn peer_closed(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let ReadHalf::Reading { stream, reader } = self.read_half else {
            return Ok(());
        };
        if let Some(streaming) = self.serving.take(stream) {
            streaming.finish(turn, &HungUp::Peer)?;
        }
        self.read_half = ReadHalf::Ended { reader };
        self.plain = Vec::new();
        self.inbound.clear();

        self.close_when_done(turn);

        Ok(())
    }

    /// The TCP connection's stream has ended, `how`, and every byte it read is opened: one the peer finished without
    /// `close_notify` was cut short, which its reader is told as `Reset`, never as the peer's end.
    fn wire_closed(&mut self, turn: &mut Turn<'_, Self>, how: HungUp) -> Result<(), Fault> {
        let why = match how {
            HungUp::Peer => HungUp::Reset,
            other => other,
        };

        self.hang_up(turn, why)
    }

    /// The open session failed: the alert it left is sent, and the connection hangs up, its reader told `Reset`.
    fn fail_open(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.write_alert(turn)?;

        self.hang_up(turn, HungUp::Reset)
    }

    /// The handshake failed, as `why` says: the alert a session at home has left is sent, the root is told, and the
    /// connection hangs up.
    fn fail_handshake(&mut self, turn: &mut Turn<'_, Self>, why: TlsFailure) -> Result<(), Fault> {
        self.write_alert(turn)?;
        turn.to(turn.parent()).send(&HandshakeFailed { key: self.key, reason: why })?;

        self.hang_up(turn, HungUp::Reset)
    }

    /// Asks the TCP connection to write `ciphertext`, which seals `plaintext_bytes` of its holder's writes, unless it is
    /// empty.
    fn write_wire(&mut self, turn: &mut Turn<'_, Self>, ciphertext: Bytes, plaintext_bytes: u64) -> Result<(), Fault> {
        if turn.read(&ciphertext).is_empty() {
            return Ok(());
        }
        turn.to(self.transport.writing).ask(&Write { parts: vec![ciphertext] }, &Ciphertext { plaintext_bytes })?;
        self.wire_writes += 1;

        Ok(())
    }

    /// Sends the alert a failed session at home has left, as the connection is about to hang up.
    fn write_alert(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let (Phase::Handshaking { session, .. } | Phase::Open { session }) = &mut self.phase else {
            return Ok(());
        };
        let mut alert = Vec::new();
        if turn.open(session)?.drain_ciphertext(&mut alert).is_err() {
            return Ok(());
        }
        let Ok(alert) = turn.put(alert) else {
            return Ok(());
        };

        self.write_wire(turn, alert, 0)
    }

    /// Writes on, once the TCP connection has written all it was asked: what the open session has left to send, as a
    /// reply to a key update, then the next of its holder's writes, sealed; and with the last of them, when it was
    /// asked to finish, `close_notify`, after which the TCP connection's write half is finished.
    fn write_on(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let is_open = matches!(self.phase, Phase::Open { .. });
        let writes = self.write_half != WriteHalf::Finished;
        let is_written = self.wire_writes == 0;
        if !(is_open && writes && is_written) {
            return Ok(());
        }

        let plaintext = self.next_plaintext(turn);
        let plaintext_bytes = plaintext.len() as u64;
        let is_last = plaintext_bytes == self.waiting();
        let ends = is_last && self.write_half == WriteHalf::Finishing;
        let Some(ciphertext) = self.seal(turn, &plaintext, ends)? else {
            return self.hang_up(turn, HungUp::Reset);
        };
        if !ciphertext.is_empty() {
            let Ok(ciphertext) = turn.put(ciphertext) else {
                return self.hang_up(turn, HungUp::NoRoom);
            };
            self.write_wire(turn, ciphertext, plaintext_bytes)?;
        }
        if ends {
            self.write_half = WriteHalf::Finished;
            turn.to(self.transport.writing).send(&Finish)?;
        }

        Ok(())
    }

    /// The bytes of its holder's writes the TCP connection has not written yet.
    fn waiting(&self) -> u64 {
        self.unsent.iter().map(|unsent| unsent.length).sum::<u64>() - self.written
    }

    /// The bytes of its holder's writes that come next, at most [`SEAL_BYTES`] of them, with no write out.
    fn next_plaintext(&self, turn: &Turn<'_, Self>) -> Vec<u8> {
        let most = usize::try_from(self.waiting()).unwrap_or(usize::MAX).min(SEAL_BYTES);
        let mut plaintext = Vec::with_capacity(most);
        let mut written = usize::try_from(self.written).unwrap_or(usize::MAX);
        for piece in self.unsent.iter().flat_map(|unsent| unsent.pieces(turn)) {
            if plaintext.len() == most {
                break;
            }
            let start = piece.len().min(written);
            written -= start;
            let end = piece.len().min(start + most - plaintext.len());
            plaintext.extend_from_slice(&piece[start..end]);
        }

        plaintext
    }

    /// The TCP connection has written `bytes` more of its holder's writes: each now written whole is answered `Sent`.
    fn sent(&mut self, turn: &mut Turn<'_, Self>, bytes: u64) -> Result<(), Fault> {
        self.written += bytes;
        while let Some(first) = self.unsent.first() {
            if first.length > self.written {
                break;
            }
            self.written -= first.length;
            turn.answer(self.unsent.remove(0).held, &Wrote::Sent)?;
        }

        Ok(())
    }

    /// Tells the engine the bytes it holds unsent, when they have changed since it last told it (ADR-0053).
    fn tell_unsent(&mut self, turn: &mut Turn<'_, Self>) {
        let waiting = self.waiting();
        if waiting != self.told_unsent {
            turn.holds_unsent(waiting, self.most_unsent_bytes);
            self.told_unsent = waiting;
        }
    }

    /// Seals `plaintext` into records with the open session, then `close_notify` when it `ends` what is written, and
    /// answers the ciphertext they make, behind what the session had left to send: none when the session failed.
    fn seal(&mut self, turn: &mut Turn<'_, Self>, plaintext: &[u8], ends: bool) -> Result<Option<Vec<u8>>, Fault> {
        let Phase::Open { session } = &mut self.phase else {
            return Ok(None);
        };
        let session = turn.open(session)?;
        let mut ciphertext = Vec::new();
        let mut left = plaintext;
        while !left.is_empty() {
            let Ok(taken) = session.write_plaintext(left) else {
                return Ok(None);
            };
            if session.drain_ciphertext(&mut ciphertext).is_err() {
                return Ok(None);
            }
            // A session that takes nothing, with nothing left to drain, would never take the rest.
            if taken == 0 {
                return Ok(None);
            }
            left = &left[taken..];
        }
        if ends {
            session.send_close_notify();
        }
        if session.drain_ciphertext(&mut ciphertext).is_err() {
            return Ok(None);
        }

        Ok(Some(ciphertext))
    }

    /// Grants the TCP connection the credit withheld, while its stream runs.
    fn grant(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if let Some(withheld) = NonZeroU32::new(self.withheld)
            && self.line == Line::Open
        {
            self.wire.grant(turn, self.wire_stream, withheld)?;
        }
        self.withheld = 0;

        Ok(())
    }

    /// Closes once both halves have ended, and every write is answered: the TCP connection, finished and its reader
    /// gone, hangs up then.
    fn close_when_done(&mut self, turn: &mut Turn<'_, Self>) {
        let is_read = matches!(self.read_half, ReadHalf::Ended { .. });
        let is_written = self.write_half == WriteHalf::Finished && self.unsent.is_empty();
        if is_read && is_written {
            self.phase = Phase::Closed;
            turn.close();
        }
    }

    /// Ends the reader's stream with `why`, answers every write not written `HungUp`, stops the handshake's deadline,
    /// shuts the TCP connection, and closes.
    fn hang_up(&mut self, turn: &mut Turn<'_, Self>, why: HungUp) -> Result<(), Fault> {
        if let ReadHalf::Reading { stream, .. } = self.read_half
            && let Some(stream) = self.serving.take(stream)
        {
            stream.finish(turn, &why)?;
        }
        self.read_half = ReadHalf::Waiting;
        for unsent in self.unsent.drain(..) {
            turn.answer(unsent.held, &Wrote::HungUp)?;
        }
        self.written = 0;
        match mem::replace(&mut self.phase, Phase::Closed) {
            Phase::Opening { deadline } | Phase::Stepping { deadline } | Phase::Handshaking { deadline, .. } => {
                turn.cancel(deadline);
            }
            Phase::Open { .. } | Phase::Closed => {}
        }
        turn.to(self.transport.writing).send(&Shut)?;
        turn.close();

        Ok(())
    }
}

impl TlsDialed {
    /// The connection `connection` refers to, as what reads and writes it: a holder speaks to it as to a dialed TCP
    /// connection.
    #[must_use]
    pub fn transport(connection: ActorRef<Self>) -> Transport {
        Transport::new(connection.protocol(), connection.protocol())
    }
}

impl ReadHalf {
    /// Whether `actor` is its reader, whether or not its stream has ended.
    fn is_read_by(self, actor: ErasedActorRef) -> bool {
        match self {
            Self::Reading { reader, .. } | Self::Ended { reader } => reader == actor,
            Self::Waiting => false,
        }
    }
}
