//! The engine's end of the link: the root that dials its hub once, hands the hub the whole set of the engine's tools
//! after each change, asks the engine's tools for each call the hub sends, and ends its program when the link ends
//! (ADR-0038, ADR-0040, ADR-0053). An optional link started with no token links to no hub, and ends nothing.

mod chat;
mod settings;
#[cfg(test)]
mod tests;

pub use chat::{Listen, Listening, SessionGrant};
pub use settings::{LinkConfig, LinkSettings, LinkStart, NoToken, Unlinkable};

use chat::Shown;

use crate::frames::{self, Written};
use crate::limits;
use crate::{Down, ListenTickets, Outcome, REVISION, Refusal, TicketAction, TicketRow, TicketsListening, Up};
use aethereal_actor::{
    ActorRef, Answered, Beginning, Bytes, Due, Ended, Fault, Level, Number, Part, Speaks, Streams, Subscribers, Taken,
    Turn, Unanswered, actor, path,
};
use aethereal_data::{Bound, Plain, text, to_bytes};
use aethereal_sessions::{Chat, ShowAsk, ShowDeclined, ShowEvents};
use aethereal_substrate::{Bootstrap, Bootstrapping, Host, Unbuilt};
use aethereal_tcp::{Connect, Connected, Dialed, Framing, HungUp, Read, Reading, Shut, Tcp, Write, Writing, Wrote};
use aethereal_tools::{CallTool, Called, Sheets, Subscribe, Tools};
use std::collections::BTreeMap;
use std::num::NonZeroU32;

/// What the root keeps for its dial: nothing, as it has one out at a time.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.link.connecting")]
pub struct Connecting;

/// What the root keeps for a write: the stream of the connection it was written to, so the answer of a write once the
/// link has ended is passed over, and the write's sequence number so a write refused `Full` is queued in order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.link.sending")]
pub struct Sending {
    reader: Number,
    write: u64,
}

/// What the root keeps for a call it asked of the engine's tools: which it was.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.link.calling")]
pub struct Calling {
    number: u64,
}

/// Where the root is in reaching its hub.
#[derive(Debug, Bound)]
enum Line {
    /// Linked to no hub, as an optional link started with no token is for good: it dialed nothing, and writes nothing.
    Dormant,
    /// Its one dial is out, to the hub `config` names, whose `Hello` it writes once connected.
    Dialing { config: LinkConfig },
    /// Connected: the connection, and the number of the stream it is read through.
    Open { connection: ActorRef<Dialed>, reader: Number },
    /// The dial came to nothing, or the connection ended: the root has asked its program to stop, and writes nothing.
    Ended,
}

impl Line {
    /// Whether the connection open is the one read through the stream `number`.
    fn is_read_by(&self, number: Number) -> bool {
        match self {
            Self::Open { reader, .. } => *reader == number,
            Self::Dormant | Self::Dialing { .. } | Self::Ended => false,
        }
    }
}

/// What the root has heard of the engine's tools.
#[derive(Debug, Plain)]
enum Set {
    /// `Tools` has not yet sent the set: none is written, so the hub converts no call.
    Unheard,
    /// The set `Tools` last sent.
    Heard(Sheets),
}

/// The frames of its connection the root is sent ahead of reading them.
const READING_WINDOW: NonZeroU32 = NonZeroU32::MIN.saturating_add(3);

/// The most frames kept waiting behind a full connection before giving up on a hub that stays full (ADR-0033).
const MOST_QUEUED_WRITES: usize = 64;

/// The engine's end of the link (ADR-0038, ADR-0040, ADR-0053). It holds no tools: it [`Subscribe`]s to the engine's
/// [`Tools`], listed before it, as it begins. It dials its hub once, as it begins, writes [`Up::Hello`] with the token
/// its hub minted and then [`Up::Sheets`], the set `Tools` last sent with `Tools`'s revision, and writes the whole set
/// again each time `Tools` sends it another. Each [`Down::Call`] is asked of `Tools` as a [`CallTool`] of the call's
/// revision, which `Tools` refuses when its tools have changed since, within the time the call has left, from when its
/// frame is read, and its answer written back as [`Up::Called`]: a call not answered by then is written back refused
/// (ADR-0041). A tool's offer never waits on the hub.
///
/// An optional link started with no token ([`LinkStart::Dormant`]) is a standalone application's, which runs whole
/// with no hub: it dials nothing, subscribes to nothing, drops what it would write, and never ends its program, which
/// runs until it stops by its own means. An optional link given a token is any engine's link.
///
/// No engine outlives its link: when the dial comes to nothing, the connection ends, a frame from the hub does not
/// read, or the hub refuses the engine, the root asks its program to stop (`turn.quit`, ADR-0020). Its token is spent,
/// and a hub that restarted holds none of its own to take, so it could never link again.
///
/// Mail it cannot read never fails it (ADR-0017): a tool's answer past the engine's `read_limit` is written back
/// refused. It will not start where a frame could be such mail, which would be dropped unread, and a program sets
/// `read_limit` above what its tools answer, so that each is served.
///
/// A trusted engine's link carries chat too (ADR-0057): the sessions, events, and asks the hub shows the engine are
/// handed to each actor that [`Listen`]s, the dev overlay's chat relay among them, and the sessions' [`Chat`] an actor
/// tells it is written up as its frame.
#[derive(Bound)]
#[kind(name = "aether.link")]
pub struct Link {
    /// The most bytes of a frame, each way.
    most_bytes: u32,
    set: Set,
    line: Line,
    reading: Streams<Reading, ()>,
    /// Each call of the open connection asked of `Tools`, by the root's own number, with the hub's number for it.
    calls: BTreeMap<u64, u64>,
    next: u64,
    /// Writes asked of the open connection and not yet answered, kept so one refused `Full` can be retried.
    in_flight: BTreeMap<u64, Bytes>,
    /// Frames waiting to be written once an in-flight write finishes, ordered by their original write number.
    queued: BTreeMap<u64, Bytes>,
    next_write: u64,
    /// What the hub has shown the engine of the chat, handed to a listener as it comes.
    shown: Shown,
    /// The actors shown the chat.
    listeners: Subscribers<Listening>,
    /// Latest hub tickets list cached for late note listeners.
    shown_tickets: Option<Vec<TicketRow>>,
    /// The actors listening for visual note updates.
    ticket_listeners: Subscribers<TicketsListening>,
}

/// It stands up on every host, and refuses to where a frame it would read could not be read, or where its settings
/// hold no token and the link is not optional, or a token of the wrong length.
impl<H: Host> Bootstrap<H> for Link {
    const SECTION: &'static str = "link";
    type Settings = LinkSettings;
    type Needs = ();
    type Provides = ();

    async fn bootstrap(settings: LinkSettings, (): (), cx: &mut Bootstrapping<'_, H, Self>) -> Result<(), Unbuilt> {
        limits::check("link", cx.read_limit(), cx.blob_bytes(), settings.most_bytes)?;
        let start = settings.start().map_err(|why| Unbuilt::Failed(Box::new(why)))?;

        cx.begin(&(), start)?;

        Ok(())
    }
}

#[actor(depends(Tools, Tcp))]
impl Link {
    /// Subscribes to the engine's tools, and dials its hub: or, linked to no hub, does neither.
    fn begin(start: LinkStart, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        let (most_bytes, line) = match start {
            LinkStart::Dormant { most_bytes } => (most_bytes, Line::Dormant),
            LinkStart::Dial(config) => {
                turn.to(path::<Tools>(())).send(&Subscribe)?;
                turn.to(path::<Tcp>(())).ask(&connect(&config), &Connecting)?;
                (config.most_bytes, Line::Dialing { config })
            }
        };

        Ok(Self {
            most_bytes,
            set: Set::Unheard,
            line,
            reading: Streams::new(READING_WINDOW),
            calls: BTreeMap::new(),
            next: 0,
            in_flight: BTreeMap::new(),
            queued: BTreeMap::new(),
            next_write: 0,
            shown: Shown::Nothing,
            listeners: Subscribers::new(),
            shown_tickets: None,
            ticket_listeners: Subscribers::new(),
        })
    }

    /// The engine's tools as `Tools` now holds them: kept, and written to the hub when connected.
    #[tell]
    fn sheets(&mut self, sheets: Sheets, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.set = Set::Heard(sheets);

        self.write_sheets(turn)
    }

    /// Connected, it reads the connection and writes `Hello`, with its token, and the set; otherwise the link has
    /// ended. Only a dial out is answered.
    #[answer]
    fn connected(
        &mut self,
        (answered, Connecting): (Answered<Connected>, Connecting),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Line::Dialing { config } = &self.line else {
            return Ok(());
        };
        let hello = Up::Hello {
            revision: REVISION,
            name: config.name.clone(),
            token: config.token,
            build: config.build.clone(),
        };
        let Answered::Yes(Connected::Open { connection, .. }) = answered else {
            turn.log(Level::Warn, format_args!("the hub was not reached: {answered:?}"));
            self.end_link(turn);
            return Ok(());
        };
        let reader = self.reading.open(turn, connection.protocol(), Read, ())?;
        self.line = Line::Open { connection, reader };
        self.write(turn, to_bytes(&hello)?)?;

        self.write_sheets(turn)
    }

    /// A frame from the hub: a call, asked of the engine's tools; the chat it shows a trusted engine, handed to each
    /// listener; or a refusal, which ends the link, as a frame that does not read does.
    #[tell]
    fn part(&mut self, part: Part<Reading>, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Some(Taken { number, value, .. }) = self.reading.part(turn, part)? else {
            return Ok(());
        };
        if !self.line.is_read_by(number) {
            return Ok(());
        }
        let down = match frames::read::<Down>(turn.read(&value.bytes), self.most_bytes) {
            Ok(down) => down,
            Err(why) => {
                turn.log(Level::Warn, format_args!("a frame from the hub did not read: {why:?}"));
                return self.hang_up(turn);
            }
        };
        match down {
            Down::Refused(Refusal::Revision { revision }) => {
                turn.log(Level::Warn, format_args!("the hub speaks revision {revision}, and this engine {REVISION}"));
                self.hang_up(turn)
            }
            Down::Refused(Refusal::Token) => {
                turn.log(Level::Warn, "the hub refused this engine's token: it holds no such token");
                self.hang_up(turn)
            }
            Down::Call { call, revision, tool, input, within, caller } => {
                let Ok(input) = turn.put(input) else {
                    let unheld = Called::Refused(text!("the engine had no room to hold the input"));
                    return self.answer(turn, call, unheld);
                };
                let due = within.due(turn.now());
                self.call(turn, call, due, &CallTool { tool, revision, input, caller })
            }
            Down::Sessions { list, now } => self.sessions(turn, list, now),
            Down::Show { session, events } => self.events(turn, &ShowEvents { session, events }),
            Down::Ask { ask, session, what } => self.ask(turn, ShowAsk { ask, session, what }),
            Down::Declined { chat, why } => self.declined(turn, &ShowDeclined { chat, why }),
            Down::Ticket(event) => self.handle_ticket_event(turn, *event),
        }
    }

    /// The connection's stream has ended: when it is the open connection's, the link has ended.
    #[answer]
    fn hung_up(
        &mut self,
        (answered, number): (Answered<HungUp>, Number),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        self.reading.answered(turn, &answered, number)?;
        if !self.line.is_read_by(number) {
            return Ok(());
        }
        turn.log(Level::Info, format_args!("the hub's connection ended: {answered:?}"));
        self.end_link(turn);

        Ok(())
    }

    /// A write answered `Sent` drains the next queued frame, if any; `Wrote::Full` is backpressure, keeping the frame
    /// to write again once an in-flight write finishes unless nothing is in flight or the queue is full. Any other
    /// write failure ends the link.
    #[answer]
    fn wrote(
        &mut self,
        (answered, sending): (Answered<Wrote>, Sending),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let is_current = self.line.is_read_by(sending.reader);
        if !is_current {
            return Ok(());
        }
        let frame = self.in_flight.remove(&sending.write);
        match answered {
            Answered::Yes(Wrote::Sent) => {
                if let Some((write, next)) = self.queued.pop_first() {
                    return self.send_frame(turn, write, next);
                }
                Ok(())
            }
            Answered::Yes(Wrote::Full) => {
                let Some(frame) = frame else {
                    turn.log(Level::Info, "a frame to the hub was refused full after it was already forgotten");
                    return self.hang_up(turn);
                };
                let stalled = self.in_flight.is_empty() || self.queued.len() >= MOST_QUEUED_WRITES;
                if stalled {
                    turn.log(Level::Info, "a frame to the hub was not sent: the connection stayed full");
                    return self.hang_up(turn);
                }
                self.queued.insert(sending.write, frame);
                Ok(())
            }
            other => {
                turn.log(Level::Info, format_args!("a frame to the hub was not sent: {other:?}"));
                self.hang_up(turn)
            }
        }
    }

    /// What `Tools` answered, written to the hub: one that comes once the link has ended is dropped.
    #[answer]
    fn called(
        &mut self,
        (answered, Calling { number }): (Answered<Called>, Calling),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(call) = self.calls.remove(&number) else {
            return Ok(());
        };
        let called = match answered {
            Answered::Yes(called) => called,
            Answered::No(Unanswered::Expired) => Called::Refused(text!("the tool did not answer in time")),
            Answered::No(why) => Called::Refused(text!("the tool did not answer: {why:?}")),
        };

        self.answer(turn, call, called)
    }

    /// Adds the sender, and shows it the list and the asks that wait as they stand: nothing, when it listens already or
    /// the hub has shown nothing.
    #[tell]
    fn listen(&mut self, listen: Listen, turn: &mut Turn<'_, Self, Speaks<Listening>>) -> Result<(), Fault> {
        self.handle_listen(listen, turn)
    }

    /// What the engine's owner did, written up as its frame when the link is open: the hub takes it only from a trusted
    /// engine. A frame too large for the link is not written, and logged.
    #[tell]
    fn chat(&mut self, chat: Chat, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.handle_chat(chat, turn)
    }

    /// Grants or revokes a session's access to this engine, written up when the link is open: the hub takes it only
    /// from a trusted engine.
    #[tell]
    fn session_grant(&mut self, grant: SessionGrant, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.handle_session_grant(grant, turn)
    }

    /// Subscribes an engine actor to visual note updates, replaying the latest cached list if heard.
    #[tell]
    fn listen_tickets(
        &mut self,
        listen: ListenTickets,
        turn: &mut Turn<'_, Self, Speaks<TicketsListening>>,
    ) -> Result<(), Fault> {
        self.handle_listen_tickets(listen, turn)
    }

    /// Writes a visual note action from an engine actor up to the hub.
    #[tell]
    fn ticket_action(&mut self, action: TicketAction, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.handle_ticket_action(action, turn)
    }

    /// A listener has ended, and is let go.
    #[ended]
    fn ended(&mut self, ended: Ended) -> Result<(), Fault> {
        self.handle_ended(&ended);
        Ok(())
    }
}

impl Link {
    /// The hub's call `call`, asked of `Tools` due as `due` says, so a tool that never answers is refused at the time
    /// the hub stops waiting (ADR-0041). `Tools` refuses a call of a set it has changed since, in the turn it looks the
    /// tool up, and a tool it does not hold.
    fn call(&mut self, turn: &mut Turn<'_, Self>, call: u64, due: Due, asked: &CallTool) -> Result<(), Fault> {
        let number = self.next;
        self.next += 1;
        turn.to(path::<Tools>(())).within(due).ask(asked, &Calling { number })?;
        self.calls.insert(number, call);

        Ok(())
    }

    /// Writes what the call `call` came to, its output read into the frame, or a refusal in its place when it would not
    /// fit in one.
    fn answer(&mut self, turn: &mut Turn<'_, Self>, call: u64, called: Called) -> Result<(), Fault> {
        let called = Outcome::of(called, turn);
        let written = frames::written(&Up::Called { call, called }, self.most_bytes)?;
        let bytes = match written {
            Written::Fits(bytes) => bytes,
            Written::TooLarge => {
                let refused = Outcome::Refused(text!("the tool's answer is too large for the link"));
                to_bytes(&Up::Called { call, called: refused })?
            }
        };

        self.write(turn, bytes)
    }

    /// Writes the set `Tools` last sent, when it has sent one and the root is connected. A set too large for a frame
    /// is not written, and the hub keeps the set before it, whose calls are then refused as changed.
    fn write_sheets(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Set::Heard(Sheets { revision, tools }) = &self.set else {
            return Ok(());
        };
        let up = Up::Sheets { revision: *revision, tools: tools.clone() };
        let written = frames::written(&up, self.most_bytes)?;
        let Written::Fits(bytes) = written else {
            turn.log(Level::Error, "the engine's tools do not fit in a frame, and were not written");
            return Ok(());
        };

        self.write(turn, bytes)
    }

    /// Writes the frame `bytes`, put as a blob, to the open connection: with none open, nothing is written. Before the
    /// dial is answered, the connection is written the whole set once it opens; after the link has ended, nothing is. A
    /// frame the engine has no room to hold ends the link, as a write not sent does.
    fn write(&mut self, turn: &mut Turn<'_, Self>, bytes: Vec<u8>) -> Result<(), Fault> {
        let Line::Open { .. } = self.line else {
            return Ok(());
        };
        let Ok(frame) = turn.put(bytes) else {
            turn.log(Level::Warn, "the engine had no room to hold a frame to the hub, and the link ends");
            self.end_link(turn);
            return Ok(());
        };
        let write = self.next_write;
        self.next_write += 1;
        if !self.queued.is_empty() {
            if self.queued.len() >= MOST_QUEUED_WRITES {
                turn.log(Level::Warn, "the hub stayed full, and the link ends");
                return self.hang_up(turn);
            }
            self.queued.insert(write, frame);
            return Ok(());
        }

        self.send_frame(turn, write, frame)
    }

    /// Sends `frame` as write `write` over the open connection, keeping a pin on it until `Dialed` answers.
    fn send_frame(&mut self, turn: &mut Turn<'_, Self>, write: u64, frame: Bytes) -> Result<(), Fault> {
        let Line::Open { connection, reader } = self.line else {
            return Ok(());
        };
        let parts = vec![frame.clone()];
        self.in_flight.insert(write, frame);
        turn.to(connection.protocol::<Writing>())
            .within(Due::Never)
            .ask(&Write { parts }, &Sending { reader, write })?;

        Ok(())
    }

    /// Shuts the open connection, and ends the link.
    fn hang_up(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if let Line::Open { connection, .. } = self.line {
            turn.to(connection).send(&Shut)?;
        }
        self.end_link(turn);

        Ok(())
    }

    /// Ends the link: asks the program to stop, and forgets the calls of the connection, whose answers are then
    /// dropped.
    fn end_link(&mut self, turn: &mut Turn<'_, Self>) {
        turn.quit();
        self.line = Line::Ended;
        self.calls.clear();
        self.in_flight.clear();
        self.queued.clear();
    }
}

/// What dials the hub `config` names.
fn connect(config: &LinkConfig) -> Connect {
    Connect {
        host: config.hub.clone(),
        port: config.port,
        framing: Framing::LengthPrefixed { most_bytes: config.most_bytes },
    }
}
