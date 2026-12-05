//! A TLS connection: a client session over one dialed TCP connection, which it alone reads (ADR-0066). It runs its
//! handshake off the step, a job at a time, and once open seals and opens each record in its own turn, serving the
//! plaintext it reads as a [`Reading`] stream and taking writes as [`Writing`], exactly as a dialed TCP connection
//! does, so its holder cannot tell the two apart but by what they carry.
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
use aethereal_tcp::{Finish, Frame, Framed, Framing, HostName, HungUp, Read, Reading, Shut, Transport, Write, Wrote};
use core::mem;
use core::num::NonZeroU32;
use core::time::Duration;
use std::collections::BTreeMap;

/// The most bytes of plaintext a connection reads from its session in one call.
const PLAINTEXT_READ_BYTES: usize = 64 * 1024;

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
pub enum Ciphertext {
    /// Its holder's write, sealed: which write.
    Sealed { number: u64 },
    /// The session's own: a handshake's message, an alert, `close_notify`, or a reply to a message after the
    /// handshake.
    Own,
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
    /// It sent `close_notify` and finished its TCP connection's write half: a write is answered `Finished`.
    Finished,
}

/// A holder's write sealed and asked of the TCP connection, and the bytes of plaintext it counts unsent until then.
#[derive(Bound)]
struct Sealed {
    held: Held<Wrote>,
    bytes: u64,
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
    sealed: BTreeMap<u64, Sealed>,
    /// The bytes of the holder's writes sealed and not yet written.
    unsent_bytes: u64,
    next_write: u64,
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
            // A length-prefixed connection always takes at least one frame of the most bytes its framing allows.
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
            sealed: BTreeMap::new(),
            unsent_bytes: 0,
            next_write: 0,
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
                self.write_wire(turn, hello)?;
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
                self.write_wire(turn, outbound)?;
                self.phase = Phase::Handshaking { session, deadline };
                self.step(turn)
            }
            Answered::Yes(Stepped::Ready { session, outbound, alpn }) => {
                let session = turn.take(session)?;
                self.write_wire(turn, outbound)?;
                turn.cancel(deadline);
                self.phase = Phase::Open { session };
                turn.to(turn.parent()).send(&HandshakeReady { key: self.key, alpn })?;
                self.pump(turn)
            }
            Answered::Yes(Stepped::Failed { outbound, why }) => {
                self.write_wire(turn, outbound)?;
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

    /// Seals `write` into records and asks the TCP connection to write them, answering once it has; or answers `Full`
    /// when it would put the connection past what it holds unsent, `Finished` once it was asked to finish, and
    /// `HungUp` when its session is not open.
    #[request]
    fn write(&mut self, write: Write, turn: &mut Turn<'_, Self>) -> Result<Reply<Wrote>, Fault> {
        let Phase::Open { .. } = self.phase else {
            return Ok(Reply::Now(Wrote::HungUp));
        };
        if self.write_half == WriteHalf::Finished {
            return Ok(Reply::Now(Wrote::Finished));
        }
        let parts_length: usize = write.parts.iter().map(|part| turn.read(part).len()).sum();
        let mut plaintext = self.framing.prefix(parts_length);
        let length = (plaintext.len() + parts_length) as u64;
        if self.unsent_bytes + length > self.most_unsent_bytes {
            return Ok(Reply::Now(Wrote::Full));
        }
        for part in &write.parts {
            plaintext.extend_from_slice(turn.read(part));
        }
        let Some(ciphertext) = self.seal(turn, &plaintext)? else {
            self.hang_up(turn, HungUp::Reset)?;
            return Ok(Reply::Now(Wrote::HungUp));
        };
        let Ok(ciphertext) = turn.put(ciphertext) else {
            self.hang_up(turn, HungUp::NoRoom)?;
            return Ok(Reply::Now(Wrote::HungUp));
        };
        let number = self.next_write;
        self.next_write += 1;
        turn.to(self.transport.writing).ask(&Write { parts: vec![ciphertext] }, &Ciphertext::Sealed { number })?;
        let (held, later) = turn.hold();
        self.sealed.insert(number, Sealed { held, bytes: length });
        self.unsent_bytes += length;

        Ok(Reply::Later(later))
    }

    /// Asked to finish writing: `close_notify` follows every write sealed before it, and the TCP connection's write
    /// half is finished after it, while the connection reads on until its peer's `close_notify`. A second ask changes
    /// nothing.
    #[tell]
    fn finish(&mut self, _: Finish, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Phase::Open { session } = &mut self.phase else {
            return Ok(());
        };
        if self.write_half == WriteHalf::Finished {
            return Ok(());
        }
        self.write_half = WriteHalf::Finished;
        turn.open(session)?.send_close_notify();
        if !self.flush(turn)? {
            return self.hang_up(turn, HungUp::NoRoom);
        }
        turn.to(self.transport.writing).send(&Finish)?;

        self.close_when_done(turn);

        Ok(())
    }

    /// Asked to hang up: it does, and so does its TCP connection.
    #[tell]
    fn shut(&mut self, _: Shut, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.hang_up(turn, HungUp::Shut)
    }

    /// Ciphertext is written, or the TCP connection would not take it: a TLS stream with a record missing cannot go on,
    /// so the connection then hangs up. A holder's write is answered as its ciphertext was.
    #[answer]
    fn wrote(
        &mut self,
        (answered, ciphertext): (Answered<Wrote>, Ciphertext),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let is_sent = answered == Answered::Yes(Wrote::Sent);
        let Ciphertext::Sealed { number } = ciphertext else {
            let is_open = matches!(self.phase, Phase::Open { .. });
            if is_sent || !is_open {
                return Ok(());
            }
            return self.hang_up(turn, HungUp::Reset);
        };
        let Some(Sealed { held, bytes }) = self.sealed.remove(&number) else {
            return Ok(());
        };
        self.unsent_bytes -= bytes;
        if !is_sent {
            turn.answer(held, &Wrote::HungUp)?;
            return self.hang_up(turn, HungUp::Reset);
        }
        turn.answer(held, &Wrote::Sent)?;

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
            if !self.flush(turn)? {
                return self.hang_up(turn, HungUp::NoRoom);
            }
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
        self.flush(turn)?;

        self.hang_up(turn, HungUp::Reset)
    }

    /// The handshake failed, as `why` says: the alert a session at home has left is sent, the root is told, and the
    /// connection hangs up.
    fn fail_handshake(&mut self, turn: &mut Turn<'_, Self>, why: TlsFailure) -> Result<(), Fault> {
        if let Phase::Handshaking { session, .. } = &mut self.phase {
            let mut alert = Vec::new();
            let drained = turn.open(session)?.drain_ciphertext(&mut alert);
            let has_alert = drained.is_ok() && !alert.is_empty();
            if has_alert && let Ok(alert) = turn.put(alert) {
                turn.to(self.transport.writing).ask(&Write { parts: vec![alert] }, &Ciphertext::Own)?;
            }
        }
        turn.to(turn.parent()).send(&HandshakeFailed { key: self.key, reason: why })?;

        self.hang_up(turn, HungUp::Reset)
    }

    /// Asks the TCP connection to write `ciphertext`, a step's or the session's own, unless it is empty.
    fn write_wire(&mut self, turn: &mut Turn<'_, Self>, ciphertext: Bytes) -> Result<(), Fault> {
        if turn.read(&ciphertext).is_empty() {
            return Ok(());
        }
        turn.to(self.transport.writing).ask(&Write { parts: vec![ciphertext] }, &Ciphertext::Own)?;

        Ok(())
    }

    /// Sends the TCP connection the ciphertext the open session has left to send, and answers whether the engine had
    /// room for it.
    fn flush(&mut self, turn: &mut Turn<'_, Self>) -> Result<bool, Fault> {
        let Phase::Open { session } = &mut self.phase else {
            return Ok(true);
        };
        let mut out = Vec::new();
        if turn.open(session)?.drain_ciphertext(&mut out).is_err() || out.is_empty() {
            return Ok(true);
        }
        let Ok(out) = turn.put(out) else {
            return Ok(false);
        };
        turn.to(self.transport.writing).ask(&Write { parts: vec![out] }, &Ciphertext::Own)?;

        Ok(true)
    }

    /// Seals `plaintext` into records with the open session, and answers the ciphertext they make: none when the
    /// session failed.
    fn seal(&mut self, turn: &mut Turn<'_, Self>, plaintext: &[u8]) -> Result<Option<Vec<u8>>, Fault> {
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

    /// Closes once both halves have ended, and every write sealed is answered: the TCP connection, finished and its
    /// reader gone, hangs up then.
    fn close_when_done(&mut self, turn: &mut Turn<'_, Self>) {
        let is_read = matches!(self.read_half, ReadHalf::Ended { .. });
        let is_written = self.write_half == WriteHalf::Finished && self.sealed.is_empty();
        if is_read && is_written {
            self.phase = Phase::Closed;
            turn.close();
        }
    }

    /// Ends the reader's stream with `why`, answers every write sealed and not written `HungUp`, stops the handshake's
    /// deadline, shuts the TCP connection, and closes.
    fn hang_up(&mut self, turn: &mut Turn<'_, Self>, why: HungUp) -> Result<(), Fault> {
        if let ReadHalf::Reading { stream, .. } = self.read_half
            && let Some(stream) = self.serving.take(stream)
        {
            stream.finish(turn, &why)?;
        }
        self.read_half = ReadHalf::Waiting;
        for (_, sealed) in mem::take(&mut self.sealed) {
            turn.answer(sealed.held, &Wrote::HungUp)?;
        }
        self.unsent_bytes = 0;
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
