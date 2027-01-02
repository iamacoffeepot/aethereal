//! A reader of what the HTTP client and the TLS capability stream (ADR-0017, ADR-0035): an actor, as only one holds
//! [`Streams`], which keeps what it hears and takes its parts at the pace the test sets. What the tests of HTTP over TCP
//! and over TLS share.
#![allow(dead_code, reason = "each integration test binary uses a subset of what a follower does")]

use aethereal_actor::{ActorRef, Answered, Fault, Number, Part, ProtocolRef, Streams, Turn, actor};
use aethereal_chassis_headless::Headless;
use aethereal_data::{Bound, Plain};
use aethereal_http::{Client, Finished, Follow, Received, Receiving};
use aethereal_substrate::{Bootstrap, Bootstrapping, Unbuilt};
use aethereal_tcp::{HungUp, Read, Reading, Writing};
use aethereal_tls::TlsDialed;
use std::num::NonZeroU32;

/// How many parts a follower's stream is kept ahead of it: the head and one part of the body.
pub const WINDOW: u32 = 2;

/// What a follower is told to do.
#[derive(Bound)]
#[kind(name = "aether.test.follower.order")]
#[allow(
    clippy::large_enum_variant,
    reason = "a test's order is mail, sent a few times a test, and holds the request it streams \
              inline as mail carries it"
)]
pub enum Order {
    /// Open a stream of `follow` on `client`, taking its parts at `pace`.
    Follow { client: ActorRef<Client>, follow: Follow, pace: Pace },
    /// Grant the credit held back, and take every later part as it comes.
    Release,
    /// Read what `connection` reads, taking each frame as it comes.
    Read { connection: ActorRef<TlsDialed> },
}

/// How a follower takes the parts of the stream it reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
pub enum Pace {
    /// It holds back the credit of each part it takes: a reader that has fallen behind.
    Holding,
    /// It grants the credit of each part as it takes it.
    Taking,
}

/// A part a follower took.
#[derive(Debug, Bound)]
pub enum Heard {
    /// A response's head, of this status.
    Head(u16),
    /// A response's head, of this status, and the connection switched, written through `writing`.
    Switched { status: u16, writing: ProtocolRef<Writing> },
    /// Bytes of a body, or of a connection.
    Bytes(Vec<u8>),
}

/// What a follower's begin is given: nothing.
#[derive(Plain)]
#[kind(name = "aether.test.follower.unset")]
pub struct Unset;

/// A root that reads the streams the test has it open, and keeps what they carry: a stream is opened and its parts
/// taken only by [`Streams`], which only an actor holds.
#[derive(Bound)]
#[kind(name = "aether.test.follower")]
pub struct Follower {
    receiving: Streams<Receiving, ()>,
    reading: Streams<Reading, ()>,
    pace: Pace,
    /// The stream of each part whose credit it holds back.
    pub held: Vec<Number>,
    pub heard: Vec<Heard>,
    /// How each response it streamed ended.
    pub finished: Vec<Finished>,
    /// How each connection it read ended.
    pub ended: Vec<HungUp>,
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
            Order::Follow { client, follow, pace } => {
                self.pace = pace;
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
            Received::Head(head) => Heard::Head(head.status),
            Received::Switched { head, writing } => Heard::Switched { status: head.status, writing },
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
    pub fn bytes(&self) -> Vec<u8> {
        let parts = self.heard.iter().filter_map(|heard| match heard {
            Heard::Bytes(bytes) => Some(bytes.as_slice()),
            Heard::Head(_) | Heard::Switched { .. } => None,
        });

        parts.flatten().copied().collect()
    }
}
