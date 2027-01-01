//! A pipe: the engine's ends of a program's stdin and stdout, or of its stderr alone, read as a stream paced by its
//! reader's credit and written with what it is asked, each call made in the handler that makes it possible, and
//! waiting for an end through the host's launcher when a call would wait (ADR-0040). It speaks what a connection
//! speaks (ADR-0033), so its holder reads and writes it as it would one.

use crate::jobs::{Ready, ReadyWait as Wait};
use crate::{Exits, Processes, ReadEnd, WriteEnd};
use aethereal_actor::{
    Answer, Answered, Beginning, Bytes, Ended, Enough, ErasedActorRef, Fault, Given, Handle, Held, Later, More, Open,
    Part, ProtocolRef, Receives, Reply, Serving, Speaks, StreamKey, Turn, Unsent, actor,
};
use aethereal_data::{Bound, KeyName, Plain, TypedKey};
use aethereal_tcp::{Backlog, Finish, Frame, HungUp, Interest, Read, Readied, Reading, Shut, Write, Wrote};
use std::io::{ErrorKind, IoSlice};
use std::mem;

/// The most bytes a pipe reads from the program in one call, and sends its reader as one part: whatever arrived, as
/// a connection reads an HTTP peer. The program's output is bytes whose framing, if any, is its reader's to parse.
const CHUNK: usize = 64 * 1024;

/// The most bytes a pipe holds unsent to the program's stdin before a write is answered `Full`: 1 MiB, as a connection
/// holds by default (ADR-0033). One that holds nothing takes a write of any size, as a connection does.
const MOST_UNSENT_BYTES: u64 = 1 << 20;

/// Which of a program's pipes a [`Pipe`] serves.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.process.channel")]
pub enum Channel {
    /// Its stdin and its stdout, as many of them as its start connected.
    Stdio,
    /// Its stderr, read only.
    Stderr,
}

/// What a pipe is keyed by beneath the root: the number of its program's process, and which of its pipes it serves.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.process.pipe_key")]
pub struct PipeKey {
    pub process: u64,
    pub channel: Channel,
}

/// A pipe's key is written as its process's number, a dot, and its channel: `3.stdio`, `3.stderr` (ADR-0008).
impl TypedKey for PipeKey {
    fn to_name(&self) -> KeyName {
        let channel = match self.channel {
            Channel::Stdio => "stdio",
            Channel::Stderr => "stderr",
        };
        let name = format!("{}.{channel}", self.process);

        // A number, a dot, and a lowercase word always spell a key's name.
        KeyName::parse(&name).unwrap_or(KeyName::new("0.stdio"))
    }

    fn from_name(name: &KeyName) -> Option<Self> {
        let (process, channel) = name.as_str().split_once('.')?;
        let channel = match channel {
            "stdio" => Channel::Stdio,
            "stderr" => Channel::Stderr,
            _ => return None,
        };
        let process = u64::from_name(&KeyName::parse(process)?)?;

        Some(Self { process, channel })
    }
}

/// What a pipe is made from: the launcher's end of the program's stdin and of the output it reads, each when its start
/// connected it, and the actor the program was started for.
#[derive(Bound)]
#[kind(name = "aether.process.pipe_config")]
pub struct PipeConfig {
    pub stdin: Option<Given<WriteEnd>>,
    pub output: Option<Given<ReadEnd>>,
    pub starter: ProtocolRef<Exits>,
}

/// Where a pipe's reading stands. Its writing goes on whichever case it is in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Bound)]
enum ReadHalf {
    /// The program's start connected no output to it: a stream opened ends at once, `Peer`, and the pipe writes on.
    Unconnected,
    /// No one reads it yet: the pipe does not read the program's output.
    Waiting,
    /// `reader` reads it, through the stream `stream` names.
    Reading { stream: StreamKey, reader: ErasedActorRef },
}

/// Where a pipe's writing stands. Its reading goes on whichever case it is in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
enum WriteHalf {
    /// The program's start connected no stdin to it: a write is answered `Finished`.
    Unconnected,
    /// It takes writes.
    Open,
    /// It was asked to finish with writes unsent: it writes them, then closes the program's stdin. A write is answered
    /// `Finished`.
    Finishing,
    /// The program's stdin is closed, so the program reads to its end. A write is answered `Finished`.
    Finished,
    /// The program's stdin failed a write, as once the program has closed it: what was unsent was answered `HungUp`, as
    /// is every later write, and the stdin is closed.
    Failed,
}

/// Bytes waiting to be written, and the request they answer once all are.
#[derive(Bound)]
struct Pending {
    parts: Vec<Bytes>,
    /// How many bytes the parts hold together.
    length: u64,
    held: Held<Wrote>,
}

/// How a gathered write of one pending write stopped.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Gathered {
    /// Every byte was handed to the pipe.
    Whole,
    /// The pipe would wait.
    Blocked,
}

/// What a read of the program's output came to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Filled {
    /// This many bytes arrived.
    Bytes(usize),
    /// Nothing has arrived: the pipe would wait.
    Blocked,
    /// The program, and every program it started, closed it.
    Closed,
}

/// The engine's ends of a program's pipes, beneath the root, keyed by the number of its process and the pipes it
/// serves (ADR-0040). One serves a program's stdin and stdout, as many as its start connected: the stdout read through
/// a [`Reading`] stream, the stdin written with [`Write`], closed with [`Finish`] once what was written is, so the
/// program reads to its end while its stdout is read on. Another, read only, streams its stderr, when its start
/// connected it. [`Shut`] hangs a pipe up whole.
///
/// It ends apart from the program's process: once its reader has read the output to its end, its reader stops, it is
/// shut, or the program's starter ends; and one with no output once its stdin is closed. So what the program wrote
/// before it exited is read whole, however late its reader is.
#[derive(Bound)]
#[kind(name = "aether.process.pipe")]
pub struct Pipe {
    /// The program's stdin, when its start connected it.
    stdin: Option<Handle<WriteEnd>>,
    /// What it reads of the program, when its start connected it.
    output: Option<Handle<ReadEnd>>,
    starter: ProtocolRef<Exits>,
    /// What it read and has not yet sent its reader: kept from read to read, so a read that would wait costs nothing.
    read: Vec<u8>,
    reading: Serving<Reading>,
    read_half: ReadHalf,
    unsent: Vec<Pending>,
    /// How many bytes of the first unsent write are written.
    written: u64,
    /// The bytes it last told the engine it holds unsent, so it tells again only when they change (ADR-0053).
    told_unsent: u64,
    write_half: WriteHalf,
    readable: Wait,
    writable: Wait,
}

#[actor(key = PipeKey, parent = Processes)]
impl Pipe {
    fn begin(config: PipeConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        turn.watch(config.starter);
        let stdin = config.stdin.map(|given| turn.take(given)).transpose()?;
        let output = config.output.map(|given| turn.take(given)).transpose()?;
        let read_half = match output {
            Some(_) => ReadHalf::Waiting,
            None => ReadHalf::Unconnected,
        };
        let write_half = match stdin {
            Some(_) => WriteHalf::Open,
            None => WriteHalf::Unconnected,
        };

        Ok(Self {
            stdin,
            output,
            starter: config.starter,
            read: Vec::new(),
            reading: Serving::new(),
            read_half,
            unsent: Vec::new(),
            written: 0,
            told_unsent: 0,
            write_half,
            readable: Wait::Not,
            writable: Wait::Not,
        })
    }

    /// Opens the stream `open` asks for: the pipe's reader; or a second, finished at once as `Busy`; or one of a pipe
    /// with no output, finished at once as `Peer`, as it has nothing to read. The reader's credit follows the request,
    /// and its `More` is what reads.
    #[request]
    fn open(
        &mut self,
        open: Open<Reading>,
        turn: &mut Turn<'_, Self, Speaks<(Part<Reading>,)>>,
    ) -> Result<Later<HungUp>, Fault> {
        let (stream, Read, later) = self.reading.open(turn, open);
        let refused = match self.read_half {
            ReadHalf::Waiting => {
                self.read_half = ReadHalf::Reading { stream, reader: turn.sender() };
                return Ok(later);
            }
            ReadHalf::Reading { .. } => HungUp::Busy,
            ReadHalf::Unconnected => HungUp::Peer,
        };
        if let Some(refused_stream) = self.reading.take(stream) {
            refused_stream.finish(turn, &refused)?;
        }

        Ok(later)
    }

    /// Adds the credit `more` grants to the reader's stream, and reads with it.
    #[tell]
    fn more(&mut self, more: More, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.reading.more(turn, &more);

        self.read_output(turn)
    }

    /// The reader stops reading: the pipe hangs up.
    #[tell]
    fn enough(&mut self, enough: Enough, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Some(stopped) = self.reading.stop(turn, &enough) else {
            return Ok(());
        };
        self.read_half = ReadHalf::Waiting;
        stopped.finish(turn, &HungUp::Shut)?;

        self.hang_up(turn, HungUp::Shut)
    }

    /// The program's starter has ended, so no one wants its pipe, and it hangs up; or its reader has, and no one is
    /// left to read, so it hangs up too.
    #[ended]
    fn ended(&mut self, ended: Ended, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if ended.actor().id() == self.starter.id() {
            return self.hang_up(turn, HungUp::Shut);
        }
        drop(self.reading.ended(&ended));
        if !self.read_half.is_read_by(ended.actor()) {
            return Ok(());
        }
        self.read_half = ReadHalf::Waiting;

        self.hang_up(turn, HungUp::Shut)
    }

    /// Takes `write` to send, and writes what the program's stdin takes of it now; or answers `Full` when bytes held
    /// unsent leave no room for it, `Finished` once it was asked to finish or when its start connected no stdin, and
    /// `HungUp` once the stdin failed a write.
    #[request]
    fn write(&mut self, write: Write, turn: &mut Turn<'_, Self>) -> Result<Reply<Wrote>, Fault> {
        match self.write_half {
            WriteHalf::Open => {}
            WriteHalf::Unconnected | WriteHalf::Finishing | WriteHalf::Finished => {
                return Ok(Reply::Now(Wrote::Finished));
            }
            WriteHalf::Failed => return Ok(Reply::Now(Wrote::HungUp)),
        }
        let length: u64 = write.parts.iter().map(|part| turn.read(part).len() as u64).sum();
        let backlog = Backlog { bytes: self.waiting(), most_bytes: MOST_UNSENT_BYTES };
        if !backlog.takes(length) {
            return Ok(Reply::Now(Wrote::Full));
        }
        let (held, later) = turn.hold();
        self.unsent.push(Pending { parts: write.parts, length, held });
        self.send(turn)?;

        Ok(Reply::Later(later))
    }

    /// Ends the program's stdin, once what was written is: the program reads to its end, and its stdout is read on. A
    /// second ask, or one after a write failed, changes nothing.
    #[tell]
    fn finish(&mut self, _: Finish, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if self.write_half != WriteHalf::Open {
            return Ok(());
        }
        self.write_half = WriteHalf::Finishing;

        self.send(turn)
    }

    /// Asked to hang up: it does, closing both its ends.
    #[tell]
    fn shut(&mut self, _: Shut, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.hang_up(turn, HungUp::Shut)
    }

    /// What a wait for an end came to: it is ready for `interest`, or may be, so the calls that waited on it are made
    /// again; or the host has nothing to wait in, and the end can never be waited on, so the pipe hangs up.
    #[answer]
    fn readied(
        &mut self,
        (readied, interest): (Answered<Readied>, Interest),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        match interest {
            Interest::Readable => self.readable = Wait::Not,
            Interest::Writable => self.writable = Wait::Not,
        }
        if readied != Answered::Yes(Readied::Ready) {
            return self.hang_up(turn, HungUp::Reset);
        }

        match interest {
            Interest::Readable => self.read_output(turn),
            Interest::Writable => self.send(turn),
        }
    }
}

impl Pipe {
    /// The bytes of its writes the program's stdin has not taken yet.
    fn waiting(&self) -> u64 {
        self.unsent.iter().map(|unsent| unsent.length).sum::<u64>() - self.written
    }

    /// Writes what it can of what is unsent, answering each write once all its bytes are handed to the pipe: those sent
    /// before the stdin failed are answered `Sent` all the same, and a failure fails the write half alone. What the
    /// stdin would not take waits for it to be writable. Once all is written, a pipe finishing closes the stdin. What
    /// it then holds unsent, it tells the engine when that has changed (ADR-0053).
    fn send(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let mut sent = Vec::new();
        let written = self.write_unsent(turn, &mut sent);
        for held in sent {
            turn.answer(held, &Wrote::Sent)?;
        }
        if written.is_err() {
            return self.fail_writing(turn);
        }
        self.tell_unsent(turn);

        if !self.unsent.is_empty() {
            return self.wait(turn, Interest::Writable);
        }
        if self.write_half == WriteHalf::Finishing {
            self.close_stdin(turn)?;
            self.write_half = WriteHalf::Finished;
            return self.end_if_done(turn);
        }

        Ok(())
    }

    /// Writes unsent bytes until the stdin would wait, each write's parts with gathered writes, noting in `sent` each
    /// write whose bytes all went. The end and the parts' bytes are both shared borrows of the turn, so they are held
    /// together (ADR-0042).
    fn write_unsent(&mut self, turn: &Turn<'_, Self>, sent: &mut Vec<Held<Wrote>>) -> Result<(), HungUp> {
        let Some(stdin) = &self.stdin else {
            return Err(HungUp::Reset);
        };
        let Ok(stdin) = turn.resource(stdin) else {
            return Err(HungUp::Reset);
        };
        while let Some(first) = self.unsent.first() {
            let pieces = first.parts.iter().map(|part| turn.read(part));
            if write_gathered(stdin, pieces, &mut self.written)? == Gathered::Blocked {
                return Ok(());
            }
            sent.push(self.unsent.remove(0).held);
            self.written = 0;
        }

        Ok(())
    }

    /// Its stdin failed a write: it answers every write unsent `HungUp`, closes the stdin, and takes no more writes, but
    /// reads on, so what the program wrote before it stopped reading still arrives.
    fn fail_writing(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.write_half = WriteHalf::Failed;
        for unsent in self.unsent.drain(..) {
            turn.answer(unsent.held, &Wrote::HungUp)?;
        }
        self.written = 0;
        self.tell_unsent(turn);
        self.close_stdin(turn)?;

        self.end_if_done(turn)
    }

    /// Stops its wait for the stdin to be writable, then closes it, so the poller never waits on an end closed.
    fn close_stdin(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if let Wait::On(job) = self.writable {
            turn.cancel(job);
        }
        self.writable = Wait::Not;
        if let Some(stdin) = &mut self.stdin {
            turn.open(stdin)?.close();
        }

        Ok(())
    }

    /// A pipe with no output to read has nothing left once its stdin is closed: it ends.
    fn end_if_done(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if self.read_half == ReadHalf::Unconnected {
            return self.hang_up(turn, HungUp::Peer);
        }

        Ok(())
    }

    /// Tells the engine the bytes it holds unsent, when they have changed since it last told it (ADR-0053).
    fn tell_unsent(&mut self, turn: &mut Turn<'_, Self>) {
        let waiting = self.waiting();
        if waiting != self.told_unsent {
            turn.holds_unsent(waiting, MOST_UNSENT_BYTES);
            self.told_unsent = waiting;
        }
    }

    /// Reads the program's output and sends its reader what arrives, one part per read, as its credit allows. A read
    /// that would wait waits for the output to be readable; one stopped for want of credit waits for the reader's
    /// `More`; and one that reads the output's end hangs the pipe up, `Peer`: the program closes its output as it
    /// exits.
    fn read_output(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let ReadHalf::Reading { stream: key, .. } = self.read_half else {
            return Ok(());
        };
        loop {
            let has_credit = self.reading.get_mut(key).is_some_and(|stream| stream.credit() > 0);
            if !has_credit {
                return Ok(());
            }
            let bytes = match self.fill(turn) {
                Ok(Filled::Bytes(bytes)) => bytes,
                Ok(Filled::Blocked) => return self.wait(turn, Interest::Readable),
                Ok(Filled::Closed) => return self.hang_up(turn, HungUp::Peer),
                Err(why) => return self.hang_up(turn, why),
            };
            let cut = self.cut(turn, bytes);
            let Ok(part) = turn.put(cut) else {
                return self.hang_up(turn, HungUp::NoRoom);
            };
            let Some(stream) = self.reading.get_mut(key) else {
                return Ok(());
            };
            if let Err(Unsent::Unwritable(error)) = stream.send(turn, Frame { bytes: part }) {
                return Err(error.into());
            }
        }
    }

    /// Reads once what the output holds into its buffer, which it keeps from read to read.
    fn fill(&mut self, turn: &mut Turn<'_, Self>) -> Result<Filled, HungUp> {
        let Some(output) = &self.output else {
            return Ok(Filled::Closed);
        };
        let Ok(output) = turn.resource(output) else {
            return Err(HungUp::Reset);
        };
        self.read.resize(CHUNK, 0);
        loop {
            match output.read(&mut self.read) {
                Ok(0) => return Ok(Filled::Closed),
                Ok(bytes) => return Ok(Filled::Bytes(bytes)),
                Err(error) if error.kind() == ErrorKind::WouldBlock => return Ok(Filled::Blocked),
                Err(error) if error.kind() == ErrorKind::Interrupted => {}
                Err(_) => return Err(HungUp::Reset),
            }
        }
    }

    /// The first `bytes` of its buffer, as a buffer to put: the buffer itself when they fill at least half of it, by
    /// the rule a kept buffer is handed out by (ADR-0042), so a large read is put where it was read; else a copy, in a
    /// buffer the turn hands out.
    fn cut(&mut self, turn: &mut Turn<'_, Self>, bytes: usize) -> Vec<u8> {
        if bytes.saturating_mul(2) >= self.read.len() {
            self.read.truncate(bytes);
            return mem::replace(&mut self.read, Vec::from(turn.buffer(CHUNK)));
        }
        let mut part = turn.buffer(bytes);
        part.extend_from_slice(&self.read[..bytes]);

        Vec::from(part)
    }

    /// Runs a [`Ready`] for `interest`, unless one is in flight already, or the end it would wait on is closed.
    fn wait<A: Receives<Answer<Readied, Interest>>>(
        &mut self,
        turn: &mut Turn<'_, A>,
        interest: Interest,
    ) -> Result<(), Fault> {
        let waits = match interest {
            Interest::Readable => self.readable,
            Interest::Writable => self.writable,
        };
        if let Wait::On(_) = waits {
            return Ok(());
        }
        let token = match (interest, &self.output, &self.stdin) {
            (Interest::Readable, Some(output), _) => Some(turn.resource(output)?.token()),
            (Interest::Writable, _, Some(stdin)) => turn.resource(stdin)?.token(),
            _ => None,
        };
        let Some(token) = token else {
            return Ok(());
        };
        let job = turn.run(&Ready { token, interest }, &interest)?;
        match interest {
            Interest::Readable => self.readable = Wait::On(job),
            Interest::Writable => self.writable = Wait::On(job),
        }

        Ok(())
    }

    /// Ends the reader's stream with `why`, answers every write not sent, stops its waits, and closes the pipe, whose
    /// ends the engine drops after its closing turn (ADR-0010), so the program reads its stdin to its end and a write
    /// to its output fails.
    fn hang_up(&mut self, turn: &mut Turn<'_, Self>, why: HungUp) -> Result<(), Fault> {
        if let ReadHalf::Reading { stream, .. } = self.read_half
            && let Some(stream) = self.reading.take(stream)
        {
            stream.finish(turn, &why)?;
        }
        if self.read_half != ReadHalf::Unconnected {
            self.read_half = ReadHalf::Waiting;
        }
        for unsent in self.unsent.drain(..) {
            turn.answer(unsent.held, &Wrote::HungUp)?;
        }
        for wait in [self.readable, self.writable] {
            if let Wait::On(job) = wait {
                turn.cancel(job);
            }
        }
        self.readable = Wait::Not;
        self.writable = Wait::Not;
        turn.close();

        Ok(())
    }
}

impl ReadHalf {
    /// Whether `actor` is its reader.
    fn is_read_by(self, actor: ErasedActorRef) -> bool {
        match self {
            Self::Reading { reader, .. } => reader == actor,
            Self::Unconnected | Self::Waiting => false,
        }
    }
}

/// Writes `pieces`, from `written` bytes into them on, to `stdin` with gathered writes until every byte is handed to
/// it or it would wait, counting in `written` what it takes, so a write the pipe takes in part goes on from there,
/// across pieces, when it is writable again.
fn write_gathered<'p>(
    stdin: &WriteEnd,
    pieces: impl IntoIterator<Item = &'p [u8]>,
    written: &mut u64,
) -> Result<Gathered, HungUp> {
    let mut slices: Vec<IoSlice<'_>> = pieces.into_iter().map(IoSlice::new).collect();
    let mut left = &mut slices[..];
    IoSlice::advance_slices(&mut left, usize::try_from(*written).unwrap_or(usize::MAX));
    while !left.is_empty() {
        match stdin.write(left) {
            Ok(0) => return Err(HungUp::Reset),
            Ok(count) => {
                *written += count as u64;
                IoSlice::advance_slices(&mut left, count);
            }
            Err(error) if error.kind() == ErrorKind::WouldBlock => return Ok(Gathered::Blocked),
            Err(error) if error.kind() == ErrorKind::Interrupted => {}
            Err(_) => return Err(HungUp::Reset),
        }
    }

    Ok(Gathered::Whole)
}
