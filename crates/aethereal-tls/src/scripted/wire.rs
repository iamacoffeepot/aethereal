//! A wire: an actor that stands in for a dialed TCP connection, serving the bytes a test delivers it as its read stream
//! and keeping every byte it is asked to write, for the test to read from its state.

use aethereal_actor::{
    ActorRef, Bytes, Ended, Enough, Fault, Later, More, Open, Part, Reply, Serving, Speaks, StreamKey, Turn, Unsent,
    actor,
};
use aethereal_data::{Bound, Plain};
use aethereal_tcp::{Finish, Frame, HungUp, Read, Reading, Shut, Transport, Write, Wrote};

/// What a wire is made from: nothing.
#[derive(Debug, Plain)]
#[kind(name = "aether.tls.scripted.wire_config")]
pub struct WireConfig;

/// Told a wire: send its reader `bytes` as one frame, once its credit allows.
#[derive(Debug, Bound)]
#[kind(name = "aether.tls.scripted.deliver")]
pub struct Deliver {
    pub bytes: Bytes,
}

/// Told a wire: end its read stream `how`, once every frame delivered before is sent.
#[derive(Debug, Plain)]
#[kind(name = "aether.tls.scripted.hang")]
pub struct Hang {
    pub how: HungUp,
}

/// Where a wire's writing stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
pub enum WireWriting {
    /// It takes writes.
    Open,
    /// It was asked to finish.
    Finished,
    /// It was asked to hang up.
    Shut,
}

/// Where a wire's read stream stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Bound)]
enum Reader {
    /// No one reads it yet.
    Waiting,
    /// The stream `stream` reads it.
    Reading { stream: StreamKey },
    /// Its stream has ended.
    Ended,
}

/// Whether a wire's read stream ends once what was delivered is sent.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
enum End {
    Open,
    After(HungUp),
}

/// A wire, a root keyed by the test's count: read through a [`Reading`] stream, written with [`Write`], finished
/// with [`Finish`] and hung up with [`Shut`], as a dialed TCP connection is, carrying what a test delivers and keeping
/// what it is written.
#[derive(Bound)]
#[kind(name = "aether.tls.scripted.wire")]
pub struct Wire {
    serving: Serving<Reading>,
    reader: Reader,
    delivered: Vec<Bytes>,
    end: End,
    written: Vec<u8>,
    writing: WireWriting,
}

#[actor(key = u64)]
impl Wire {
    fn begin(_: WireConfig) -> Result<Self, Fault> {
        Ok(Self {
            serving: Serving::new(),
            reader: Reader::Waiting,
            delivered: Vec::new(),
            end: End::Open,
            written: Vec::new(),
            writing: WireWriting::Open,
        })
    }

    #[request]
    fn open(
        &mut self,
        open: Open<Reading>,
        turn: &mut Turn<'_, Self, Speaks<(Part<Reading>,)>>,
    ) -> Result<Later<HungUp>, Fault> {
        let (stream, Read, later) = self.serving.open(turn, open);
        if self.reader == Reader::Waiting {
            self.reader = Reader::Reading { stream };
            return Ok(later);
        }
        if let Some(second) = self.serving.take(stream) {
            second.finish(turn, &HungUp::Busy)?;
        }

        Ok(later)
    }

    #[tell]
    fn more(&mut self, more: More, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.serving.more(turn, &more);

        self.send(turn)
    }

    #[tell]
    fn enough(&mut self, enough: Enough, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if let Some(stopped) = self.serving.stop(turn, &enough) {
            stopped.finish(turn, &HungUp::Shut)?;
            self.reader = Reader::Ended;
        }

        Ok(())
    }

    #[ended]
    fn ended(&mut self, ended: Ended) -> Result<(), Fault> {
        drop(self.serving.ended(&ended));

        Ok(())
    }

    #[tell]
    fn deliver(&mut self, deliver: Deliver, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.delivered.push(deliver.bytes);

        self.send(turn)
    }

    #[tell]
    fn hang(&mut self, hang: Hang, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.end = End::After(hang.how);

        self.send(turn)
    }

    #[request]
    fn write(&mut self, write: Write, turn: &mut Turn<'_, Self>) -> Result<Reply<Wrote>, Fault> {
        match self.writing {
            WireWriting::Open => {}
            WireWriting::Finished => return Ok(Reply::Now(Wrote::Finished)),
            WireWriting::Shut => return Ok(Reply::Now(Wrote::HungUp)),
        }
        for part in &write.parts {
            self.written.extend_from_slice(turn.read(part));
        }

        Ok(Reply::Now(Wrote::Sent))
    }

    #[tell]
    fn finish(&mut self, _: Finish) -> Result<(), Fault> {
        if self.writing == WireWriting::Open {
            self.writing = WireWriting::Finished;
        }

        Ok(())
    }

    #[tell]
    fn shut(&mut self, _: Shut, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.writing = WireWriting::Shut;
        self.delivered.clear();
        self.end = End::After(HungUp::Shut);

        self.send(turn)
    }
}

impl Wire {
    /// The wire `wire` refers to, as what reads and writes it: it serves the read stream and takes the writes a
    /// dialed connection does, so whatever reads and writes one reads and writes it.
    #[must_use]
    pub fn transport(wire: ActorRef<Self>) -> Transport {
        Transport::new(wire.protocol(), wire.protocol())
    }

    /// Every byte it was asked to write, in order.
    #[must_use]
    pub fn written(&self) -> &[u8] {
        &self.written
    }

    /// Where its writing stands.
    #[must_use]
    pub const fn writing(&self) -> WireWriting {
        self.writing
    }

    /// How many frames delivered wait for its reader's credit.
    #[must_use]
    pub const fn waiting(&self) -> usize {
        self.delivered.len()
    }

    /// Sends its reader what was delivered, as its credit allows, and ends the stream once all is sent, when told to.
    fn send(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Reader::Reading { stream } = self.reader else {
            return Ok(());
        };
        while !self.delivered.is_empty() && self.serving.has_credit(stream) {
            let bytes = self.delivered.remove(0);
            let Some(streaming) = self.serving.get_mut(stream) else {
                return Ok(());
            };
            if let Err(Unsent::Unwritable(error)) = streaming.send(turn, Frame { bytes }) {
                return Err(error.into());
            }
        }
        if let (true, End::After(how)) = (self.delivered.is_empty(), self.end) {
            if let Some(streaming) = self.serving.take(stream) {
                streaming.finish(turn, &how)?;
            }
            self.reader = Reader::Ended;
        }

        Ok(())
    }
}
