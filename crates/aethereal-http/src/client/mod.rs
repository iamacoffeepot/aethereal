//! A client: one connection `Tcp` dialed for it, over TCP or to a Unix socket, or `Tls` opened for it, on which it
//! writes one request at a time and reads each response as it arrives, checking every limit before a response goes further (ADR-0035). A
//! response is answered whole, or streamed to its asker as it arrives, paced by the asker's credit; and a connection
//! that switches protocols is handed to its asker as raw bytes. The root, [`Http`], dials the connection for whoever
//! asks, and stands the client up beneath it.
//!
//! A request over TLS may be sent with a secret the host's store lends for it, named by a [`SecretAuth`], and its
//! response is then scrubbed of that secret ([`auth`], ADR-0067).

mod auth;
mod message;
pub mod parse;
mod root;
mod settings;
#[cfg(test)]
mod tests;
mod write;

pub use auth::SecretAuth;
pub use message::{
    Failure, Fetch, Fetched, Finished, Follow, Limit, Outgoing, PROTOCOL_NAME_BYTES, ProtocolName, Received, Receiving,
    Reply, ReplyHead, Switch, Unwritable,
};
pub use root::{
    Connect, Connected, HOST_NAME_BYTES, HostName, Http, HttpConnecting, Peer, Reaching, ReachingTls, ReachingUnix,
    Unreached,
};
pub use settings::{ClientLimits, HttpSettings};

use crate::Method;
use crate::http1::body::{Body, Decoded, Progress};
use aethereal_actor::{
    Answered, Beginning, Bytes, Ended, Enough, Fault, Held, Later, Level, More, Number, Open, Part, Serving, Speaks,
    StreamKey, Streams, Taken, Turn, Unsent, actor,
};
use aethereal_data::{Bound, Plain};
use aethereal_secrets::{SecretError, SecretScope};
use aethereal_tcp::{HungUp, Read, Reading, Shut, Transport, Write, Wrote};
use auth::{Inject, Injected, Lending, Redacting, Redaction, Scrub, Scrubbed, Unscrubbed};
use core::mem;
use parse::{Framing, Head, Parsed};
use std::num::NonZeroU32;
use write::Lines;

/// What a client is made from: the connection `Tcp` or `Tls` made for it, what it writes as each request's `Host`, the
/// scope it sends secrets in, and its limits.
#[derive(Debug, Bound)]
#[kind(name = "aether.http.client_config")]
pub struct ClientConfig {
    pub transport: Transport,
    /// Its host and port, as `Host` writes them.
    pub host: HostName,
    /// The scope a secret its requests are sent with is borrowed in: `https:<host>`, with the port when it is not 443,
    /// named from the server dialed over TLS (ADR-0067, §5). None on a connection not over TLS, which sends no secret.
    pub tls_scope: Option<SecretScope>,
    pub limits: ClientLimits,
}

/// What a client keeps for a request it writes to its connection: nothing, since it has one out at a time.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.http.requesting")]
pub struct Requesting;

/// Who waits on the response to the request out, and what its body is scrubbed of.
#[derive(Bound)]
enum Asker {
    /// A fetch, answered once the response's body is whole.
    Fetching { held: Held<Fetched>, redaction: Redaction },
    /// The stream `key`, sent the response as it comes, which asked to switch protocols when it `switches`.
    Following { key: StreamKey, switches: bool, redaction: Redaction },
}

/// Who takes a response's body, and what it is scrubbed of.
#[derive(Bound)]
enum Taker {
    /// A fetch: the response's head, and its body as far as it has come, answered once it is whole.
    Gathering { held: Held<Fetched>, head: ReplyHead, body: Vec<u8>, redaction: Redaction },
    /// The stream `key`, sent each part of the body as it comes.
    Following { key: StreamKey, redaction: Redaction },
}

/// Where a client is in its connection's requests.
#[derive(Bound)]
enum Phase {
    /// No request is out: the connection waits for the next.
    Idle,
    /// A request sent with a secret has its head built by a job, which borrows the secret from the host's store: it is
    /// written once the job answers, its body `body` after it, and then its response is read as `Head` reads it.
    Injecting { asker: Asker, head_only: bool, body: Bytes },
    /// A request is written, and its response's head is read: the response answers a `HEAD` when `head_only`.
    Head { asker: Asker, head_only: bool },
    /// A response's head is read, and its body is, as `body` says: the connection closes once it ends when it
    /// `closes`.
    Body { taker: Taker, body: Body, closes: bool },
    /// A fetch's response is whole, and its body is scrubbed by a job of the secret its request was sent with: the
    /// fetch is answered once the job answers, and the connection closes then when it `closes`.
    Scrubbing { held: Held<Fetched>, head: ReplyHead, closes: bool },
    /// A part of a streamed body is scrubbed by a job of the secret its request was sent with: it is sent to the stream
    /// `key` once the job answers, and the body read on from where `body` says, or ended when `progress` is done. The
    /// connection is not read meanwhile, so the parts go in order and the asker's credit still paces the server.
    ScrubbingPart { key: StreamKey, redaction: Redaction, body: Body, closes: bool, progress: Progress },
    /// The connection switched protocols: its bytes go to the stream `key` as they come, and HTTP is no longer read.
    Switched { key: StreamKey },
}

impl Phase {
    /// Whether it streams a body whose parts are scrubbed of a secret before they are sent on.
    const fn scrubs_parts(&self) -> bool {
        matches!(self, Self::Body { taker: Taker::Following { redaction: Redaction::Secret { .. }, .. }, .. })
    }
}

/// Whether the connection's read stream still runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
enum Line {
    /// It does.
    Open,
    /// It has ended, the connection hung up as `HungUp` says: what the buffer holds is all that will come.
    Ended(HungUp),
}

/// What a client's reading waits on, once it has read all it can.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stalled {
    /// More bytes from the connection.
    Bytes,
    /// More credit from the stream it sends the response to.
    Credit,
    /// A job's answer: a head built with a secret, or a body scrubbed of one.
    Job,
    /// Nothing: the client has closed.
    Closed,
}

/// What a client's reading does once it has read one thing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Step {
    /// It reads on: the phase it went to may take more of the buffer.
    Again,
    /// It stops, waiting on what `Stalled` says.
    Stop(Stalled),
}

/// What became of a request the client was asked to write.
enum Written {
    /// It is asked of the connection.
    Asked,
    /// Its head is being built with a secret by a job, its body `body` to follow it, and its response is to be
    /// scrubbed of the secret as `redaction` says.
    Lending { body: Bytes, redaction: Redaction },
    /// It was not sent, for this reason.
    Unsent(Failure),
}

/// A client on one connection `Tcp` dialed or `Tls` opened for it, beneath the root, keyed by the root's count (ADR-0035): asked a
/// [`Fetch`], it writes the request and answers with the response whole; opened a [`Receiving`] stream, it writes the
/// request and streams the response as it arrives, or hands over the connection once it switches protocols. It takes
/// one request at a time, keeps its connection between them, and closes when the connection does, when a response
/// breaks HTTP's rules or a limit, when the connection closes after a response, or when sent [`Shut`].
#[derive(Bound)]
#[kind(name = "aether.http.client")]
pub struct Client {
    transport: Transport,
    host: HostName,
    tls_scope: Option<SecretScope>,
    limits: ClientLimits,
    reading: Streams<Reading, ()>,
    /// The stream it reads its connection through, opened as it begins.
    reader: Number,
    /// What has been read and not yet parsed.
    buffer: Vec<u8>,
    /// The chunks taken whose credit is not yet granted back: granted once only more bytes would take the client
    /// further, so a stream whose asker has no credit holds the connection back.
    withheld: u32,
    line: Line,
    serving: Serving<Receiving>,
    phase: Phase,
}

#[actor(key = u64, parent = Http)]
impl Client {
    /// Opens its connection's stream: it reads from the first, so a connection that hangs up while idle is noticed.
    fn begin(config: ClientConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        let window = NonZeroU32::new(config.limits.window).unwrap_or(NonZeroU32::MIN);
        let mut reading = Streams::new(window);
        let reader = reading.open(turn, config.transport.reading, Read, ())?;

        Ok(Self {
            transport: config.transport,
            host: config.host,
            tls_scope: config.tls_scope,
            limits: config.limits,
            reading,
            reader,
            buffer: Vec::new(),
            withheld: 0,
            line: Line::Open,
            serving: Serving::new(),
            phase: Phase::Idle,
        })
    }

    #[request]
    fn fetch(
        &mut self,
        Fetch { request, auth }: Fetch,
        turn: &mut Turn<'_, Self>,
    ) -> Result<aethereal_actor::Reply<Fetched>, Fault> {
        let head_only = request.method == Method::Head;
        let written = self.request(turn, request, &Switch::Stay, auth)?;
        let reply = match written {
            Written::Asked => {
                let (held, later) = turn.hold();
                let asker = Asker::Fetching { held, redaction: Redaction::Nothing };
                self.phase = Phase::Head { asker, head_only };
                aethereal_actor::Reply::Later(later)
            }
            Written::Lending { body, redaction } => {
                let (held, later) = turn.hold();
                let asker = Asker::Fetching { held, redaction };
                self.phase = Phase::Injecting { asker, head_only, body };
                aethereal_actor::Reply::Later(later)
            }
            Written::Unsent(failure) => aethereal_actor::Reply::Now(Fetched::Failed(failure)),
        };

        Ok(reply)
    }

    #[request]
    fn open(
        &mut self,
        open: Open<Receiving>,
        turn: &mut Turn<'_, Self, Speaks<(Part<Receiving>,)>>,
    ) -> Result<Later<Finished>, Fault> {
        let (key, Follow { request, switch, auth }, later) = self.serving.open(turn, open);
        let head_only = request.method == Method::Head;
        let switches = matches!(switch, Switch::To { .. });
        let written = turn.unguarded(|turn| self.request(turn, request, &switch, auth))?;
        match written {
            Written::Asked => {
                let asker = Asker::Following { key, switches, redaction: Redaction::Nothing };
                self.phase = Phase::Head { asker, head_only };
            }
            Written::Lending { body, redaction } => {
                let asker = Asker::Following { key, switches, redaction };
                self.phase = Phase::Injecting { asker, head_only, body };
            }
            Written::Unsent(failure) => turn.unguarded(|turn| self.finish(turn, key, &Finished::Failed(failure)))?,
        }

        Ok(later)
    }

    #[tell]
    fn more(&mut self, more: More, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Some(_) = self.serving.more(turn, &more) else {
            return Ok(());
        };

        self.advance(turn)
    }

    /// Its asker stops the stream: the connection is left mid-response, or switched, so it closes.
    #[tell]
    fn enough(&mut self, enough: Enough, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Some(stopped) = self.serving.stop(turn, &enough) else {
            return Ok(());
        };
        stopped.finish(turn, &Finished::Closed(HungUp::Shut))?;
        turn.close();

        Ok(())
    }

    /// The asker of a stream it serves has ended: when the stream was still open, the connection is left
    /// mid-response, or switched, so it closes.
    #[ended]
    fn ended(&mut self, ended: Ended, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let left = self.serving.ended(&ended);
        if left.is_empty() {
            return Ok(());
        }
        turn.close();

        Ok(())
    }

    #[tell]
    fn shut(&mut self, _: Shut, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.fail(turn, Failure::HungUp(HungUp::Shut))
    }

    #[tell]
    fn part(&mut self, part: Part<Reading>, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Some(Taken { value, .. }) = self.reading.part_held(turn, part) else {
            return Ok(());
        };
        self.withheld += 1;
        self.buffer.extend_from_slice(turn.read(&value.bytes));

        self.advance(turn)
    }

    /// The connection's stream has ended: what the buffer holds is read on as far as it goes, and then the client
    /// closes.
    #[answer]
    fn hung_up(
        &mut self,
        (answered, number): (Answered<HungUp>, Number),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        self.reading.answered(turn, &answered, number)?;
        let how = match answered {
            Answered::Yes(how) => how,
            Answered::No(_) => HungUp::Reset,
        };
        self.line = Line::Ended(how);

        self.advance(turn)
    }

    /// A request the connection would not take is answered so, and the client takes the next: nothing of it was
    /// written. A request sent waits on its response, and one the connection hung up on on the read stream's end.
    #[answer]
    fn wrote(
        &mut self,
        (answered, Requesting): (Answered<Wrote>, Requesting),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let is_full = answered == Answered::Yes(Wrote::Full);
        if !is_full {
            return Ok(());
        }
        match mem::replace(&mut self.phase, Phase::Idle) {
            Phase::Head { asker, .. } => self.answer_failed(turn, asker, Failure::Full)?,
            other => self.phase = other,
        }

        Ok(())
    }

    /// The head of a request sent with a secret is built, and is written with its body; or the store did not lend
    /// the secret, and nothing was sent. A head built for a request no longer out, as one whose client was shut while
    /// it was built, is dropped unwritten.
    #[answer]
    fn injected(
        &mut self,
        (answered, Lending): (Answered<Injected>, Lending),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Phase::Injecting { asker, head_only, body } = mem::replace(&mut self.phase, Phase::Idle) else {
            return Ok(());
        };
        let head = match answered {
            Answered::Yes(Injected::Head(head)) => head,
            Answered::Yes(Injected::Refused(why)) => {
                self.answer_failed(turn, asker, Failure::Auth(why))?;
                return self.advance(turn);
            }
            // A job that faulted, or whose host lost it, failed as far as its asker can tell, as the store's storage.
            Answered::No(_) => {
                self.answer_failed(turn, asker, Failure::Auth(SecretError::Io))?;
                return self.advance(turn);
            }
        };
        self.ask_write(turn, head, body)?;
        self.phase = Phase::Head { asker, head_only };

        self.advance(turn)
    }

    /// A response's body, or a part of one, is scrubbed of the secret its request was sent with, and goes on to its
    /// asker; or the store did not scrub it, and it goes nowhere: a fetch is answered so, and a stream fails, closing
    /// the client, as its response is left unread.
    #[answer]
    fn scrubbed(
        &mut self,
        (answered, Redacting): (Answered<Scrubbed>, Redacting),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let scrubbed = match answered {
            Answered::Yes(Scrubbed::Body(body)) => Ok(body),
            Answered::Yes(Scrubbed::Refused(why)) => Err(Failure::Auth(why)),
            // The job faults only when the engine has no room for the body it scrubbed.
            Answered::No(_) => Err(Failure::NoRoom),
        };
        match mem::replace(&mut self.phase, Phase::Idle) {
            Phase::Scrubbing { held, head, closes } => {
                let ReplyHead { status, headers } = head;
                let fetched = match scrubbed {
                    Ok(body) => Fetched::Whole(Reply { status, headers, body }),
                    Err(failure) => Fetched::Failed(failure),
                };
                turn.answer(held, &fetched)?;
                if closes {
                    turn.close();
                    return Ok(());
                }
                self.advance(turn)
            }
            Phase::ScrubbingPart { key, redaction, body, closes, progress } => {
                self.phase = Phase::Body { taker: Taker::Following { key, redaction }, body, closes };
                let bytes = match scrubbed {
                    Ok(bytes) => bytes,
                    Err(failure) => return self.fail(turn, failure),
                };
                self.send(turn, key, Received::Bytes(bytes))?;
                if progress == Progress::More {
                    return self.advance(turn);
                }
                let step = self.done(turn)?;
                if step == Step::Stop(Stalled::Closed) {
                    return Ok(());
                }
                self.advance(turn)
            }
            other => {
                self.phase = other;
                Ok(())
            }
        }
    }
}

impl Client {
    /// Writes `request` to the connection, switching as `switch` says, when no other request is out: as it is, or,
    /// with `auth`, with the secret it names, its head built by a job.
    fn request(
        &self,
        turn: &mut Turn<'_, Self>,
        request: Outgoing,
        switch: &Switch,
        auth: Option<SecretAuth>,
    ) -> Result<Written, Fault> {
        let Some(auth) = auth else {
            return self.write(turn, request, switch);
        };

        self.lend(turn, request, switch, auth)
    }

    /// Writes `request` to the connection, switching as `switch` says, when no other request is out: its head built
    /// in a buffer the turn hands out and put, and its body after it as a part of its own (ADR-0042).
    fn write(&self, turn: &mut Turn<'_, Self>, request: Outgoing, switch: &Switch) -> Result<Written, Fault> {
        let is_idle = matches!(self.phase, Phase::Idle);
        if !is_idle {
            return Ok(Written::Unsent(Failure::Busy));
        }
        let lines = Lines::from(&request);
        let body_length = turn.read(&request.body).len();
        let (doing, pool) = turn.split();
        let mut head = pool.buffer(write::room(lines, &self.host, switch));
        if let Err(why) = write::head(lines, body_length, &self.host, switch, &mut head) {
            return Ok(Written::Unsent(Failure::Unwritable(why)));
        }
        let Ok(head) = doing.put(head) else {
            return Ok(Written::Unsent(Failure::NoRoom));
        };
        self.ask_write(turn, head, request.body)?;

        Ok(Written::Asked)
    }

    /// Starts `request` on its way to the connection, sent with the secret `auth` names, switching as `switch` says,
    /// when no other request is out and the connection is over TLS: all of its head but the secret's header is
    /// written and checked here, so a request that would not write fails before the store is asked, and a job builds
    /// the rest with the secret the store lends in the scope of the server dialed (ADR-0067, §5).
    fn lend(
        &self,
        turn: &mut Turn<'_, Self>,
        request: Outgoing,
        switch: &Switch,
        auth: SecretAuth,
    ) -> Result<Written, Fault> {
        let is_idle = matches!(self.phase, Phase::Idle);
        if !is_idle {
            return Ok(Written::Unsent(Failure::Busy));
        }
        let Some(scope) = self.tls_scope.clone() else {
            return Ok(Written::Unsent(Failure::Insecure));
        };
        if let Err(why) = auth.check(&request.headers) {
            return Ok(Written::Unsent(Failure::Unwritable(why)));
        }
        let lines = Lines::from(&request);
        let body_length = turn.read(&request.body).len();
        let (doing, pool) = turn.split();
        let mut written = pool.buffer(write::room(lines, &self.host, switch));
        if let Err(why) = write::lines(lines, body_length, &self.host, switch, &mut written) {
            return Ok(Written::Unsent(Failure::Unwritable(why)));
        }
        let Ok(lines) = doing.put(written) else {
            return Ok(Written::Unsent(Failure::NoRoom));
        };
        let redaction = Redaction::Secret { secret: auth.secret().clone(), scope: scope.clone() };
        turn.run(&Inject { auth, scope, lines }, &Lending)?;

        Ok(Written::Lending { body: request.body, redaction })
    }

    /// Asks the connection to write a request's `head`, then its `body` as a part of its own, when it has one.
    fn ask_write(&self, turn: &mut Turn<'_, Self>, head: Bytes, body: Bytes) -> Result<(), Fault> {
        let has_body = !turn.read(&body).is_empty();
        let parts = if has_body {
            vec![head, body]
        } else {
            vec![head]
        };
        turn.to(self.transport.writing).ask(&Write { parts }, &Requesting)?;

        Ok(())
    }

    /// Answers `asker` that its request came to nothing, for `failure`.
    fn answer_failed(&mut self, turn: &mut Turn<'_, Self>, asker: Asker, failure: Failure) -> Result<(), Fault> {
        match asker {
            Asker::Fetching { held, .. } => turn.answer(held, &Fetched::Failed(failure))?,
            Asker::Following { key, .. } => self.finish(turn, key, &Finished::Failed(failure))?,
        }

        Ok(())
    }

    /// Reads on as far as the buffer goes, then grants the connection the credit withheld when only more of its bytes
    /// would take the client further, or, when the connection has ended and nothing more will come, ends what is
    /// out.
    fn advance(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let stalled = self.read(turn)?;
        match (stalled, self.line) {
            (Stalled::Closed | Stalled::Credit | Stalled::Job, _) => Ok(()),
            (Stalled::Bytes, Line::Ended(how)) => self.conclude(turn, how),
            (Stalled::Bytes, Line::Open) => {
                if let Some(withheld) = NonZeroU32::new(self.withheld) {
                    self.reading.grant(turn, self.reader, withheld)?;
                }
                self.withheld = 0;
                Ok(())
            }
        }
    }

    /// Reads what the buffer holds as far as it goes: a response's head, then its body, or after a switch, the
    /// connection's bytes. It says what it then waits on.
    fn read(&mut self, turn: &mut Turn<'_, Self>) -> Result<Stalled, Fault> {
        loop {
            let step = match self.phase {
                Phase::Idle => self.unasked(turn),
                // Nothing is read while a job runs: what the connection sends waits in the buffer.
                Phase::Injecting { .. } | Phase::Scrubbing { .. } | Phase::ScrubbingPart { .. } => {
                    Step::Stop(Stalled::Job)
                }
                Phase::Head { .. } => self.read_head(turn)?,
                Phase::Body { taker: Taker::Gathering { .. }, .. } => self.gather(turn)?,
                Phase::Body { taker: Taker::Following { key, .. }, .. } => self.follow(turn, key)?,
                Phase::Switched { key } => self.relay(turn, key)?,
            };
            if let Step::Stop(stalled) = step {
                return Ok(stalled);
            }
        }
    }

    /// Between requests, bytes no request asked for: the server is not speaking HTTP to this client, which closes.
    fn unasked(&self, turn: &mut Turn<'_, Self>) -> Step {
        if self.buffer.is_empty() {
            return Step::Stop(Stalled::Bytes);
        }
        turn.log(Level::Warn, "the server sent bytes no request asked for, and the client closes");
        turn.close();

        Step::Stop(Stalled::Closed)
    }

    /// Parses the response's head at the front of the buffer, and goes on to its body or the switch it makes. An
    /// informational head is passed over, as the final one follows it.
    fn read_head(&mut self, turn: &mut Turn<'_, Self>) -> Result<Step, Fault> {
        let Phase::Head { ref asker, head_only } = self.phase else {
            return Ok(Step::Again);
        };
        let (head, consumed) = match parse::head(&self.buffer, self.limits.most_head_bytes, head_only) {
            Parsed::More => return Ok(Step::Stop(Stalled::Bytes)),
            Parsed::Failed(failure) => {
                self.fail(turn, failure)?;
                return Ok(Step::Stop(Stalled::Closed));
            }
            Parsed::Head { head, consumed } => (head, consumed),
        };
        let is_informational = (100..200).contains(&head.status) && head.status != 101;
        if is_informational {
            self.buffer.drain(..consumed);
            return Ok(Step::Again);
        }
        let waits = match *asker {
            Asker::Following { key, .. } => !self.serving.has_credit(key),
            Asker::Fetching { .. } => false,
        };
        if waits {
            // The head is a part, and waits for credit, unparsed: it parses the same once credit comes.
            return Ok(Step::Stop(Stalled::Credit));
        }
        self.buffer.drain(..consumed);
        let Phase::Head { asker, .. } = mem::replace(&mut self.phase, Phase::Idle) else {
            return Ok(Step::Again);
        };

        self.headed(turn, asker, head)
    }

    /// Goes on from the response's `head`, which `asker` waits on: to its body, or to the switch it makes. A switch a
    /// request did not ask for, and a body past the client's limit by its length, end the client.
    fn headed(&mut self, turn: &mut Turn<'_, Self>, asker: Asker, parsed: Head) -> Result<Step, Fault> {
        let Head { status, headers, framing, closes } = parsed;
        let switched = status == 101;
        let is_success = (200..300).contains(&status);
        let takes_over = switched || (is_success && framing == Framing::Close);
        let reply = ReplyHead { status, headers };
        let body = framing.body();
        match asker {
            Asker::Following { key, switches: true, .. } if takes_over => {
                self.phase = Phase::Switched { key };
                let writing = self.transport.writing;
                self.send(turn, key, Received::Switched { head: reply, writing })?;
                Ok(Step::Again)
            }
            asker if switched => {
                // A server switches only when asked (RFC 9110 §15.2.2).
                self.phase = Phase::Head { asker, head_only: false };
                self.fail(turn, Failure::Malformed)?;
                Ok(Step::Stop(Stalled::Closed))
            }
            Asker::Fetching { held, redaction } => {
                let redaction = redaction.of_body(&reply.headers);
                let most = u64::from(self.limits.most_body_bytes);
                let is_past = matches!(framing, Framing::Length(length) if length > most);
                let gathered = match framing {
                    Framing::Length(length) if !is_past => Vec::from(turn.buffer(usize::try_from(length).unwrap_or(0))),
                    _ => Vec::new(),
                };
                let taker = Taker::Gathering { held, head: reply, body: gathered, redaction };
                self.phase = Phase::Body { taker, body, closes };
                if is_past {
                    self.fail(turn, Failure::TooLarge(Limit::Body))?;
                    return Ok(Step::Stop(Stalled::Closed));
                }
                Ok(Step::Again)
            }
            Asker::Following { key, redaction, .. } => {
                let redaction = redaction.of_body(&reply.headers);
                self.phase = Phase::Body { taker: Taker::Following { key, redaction }, body, closes };
                self.send(turn, key, Received::Head(reply))?;
                Ok(Step::Again)
            }
        }
    }

    /// Reads on the body of a response a fetch waits on, and answers the fetch once it is whole: a body past the
    /// client's limit ends it.
    fn gather(&mut self, turn: &mut Turn<'_, Self>) -> Result<Step, Fault> {
        let most_line = self.limits.most_head_bytes;
        let most_body = usize::try_from(self.limits.most_body_bytes).unwrap_or(usize::MAX);
        let Phase::Body { taker: Taker::Gathering { body: ref mut gathered, .. }, ref mut body, .. } = self.phase
        else {
            return Ok(Step::Again);
        };
        let decoded = body.decode(&self.buffer, gathered, most_line);
        let is_past = gathered.len() > most_body;
        let progress = match decoded {
            Ok(Decoded { consumed, progress }) => {
                self.buffer.drain(..consumed);
                progress
            }
            Err(broken) => {
                self.fail(turn, Failure::from(broken))?;
                return Ok(Step::Stop(Stalled::Closed));
            }
        };
        if is_past {
            self.fail(turn, Failure::TooLarge(Limit::Body))?;
            return Ok(Step::Stop(Stalled::Closed));
        }
        match progress {
            Progress::More => Ok(Step::Stop(Stalled::Bytes)),
            Progress::Done => self.done(turn),
        }
    }

    /// Reads on the body of a response the stream `key` waits on, and sends what came of it as one part, while the
    /// stream has credit: the body is never held whole.
    fn follow(&mut self, turn: &mut Turn<'_, Self>, key: StreamKey) -> Result<Step, Fault> {
        let has_bytes = !self.buffer.is_empty();
        let is_held = has_bytes && !self.serving.has_credit(key);
        if is_held {
            return Ok(Step::Stop(Stalled::Credit));
        }
        let most_line = self.limits.most_head_bytes;
        // The body is decoded into a buffer the pool hands out, which goes back to it, emptied, as it is dropped
        // whenever it is not put: before the turn is used whole again.
        let (doing, pool) = turn.split();
        let mut out = pool.buffer(self.buffer.len());
        let Phase::Body { ref mut body, .. } = self.phase else {
            return Ok(Step::Again);
        };
        let progress = match body.decode(&self.buffer, &mut out, most_line) {
            Ok(Decoded { consumed, progress }) => {
                self.buffer.drain(..consumed);
                progress
            }
            Err(broken) => {
                drop(out);
                self.fail(turn, Failure::from(broken))?;
                return Ok(Step::Stop(Stalled::Closed));
            }
        };
        if out.is_empty() {
            drop(out);
        } else if self.phase.scrubs_parts() {
            let part = Vec::from(out);
            return self.scrub_part(turn, part, progress);
        } else {
            let Ok(bytes) = doing.put(out) else {
                self.fail(turn, Failure::NoRoom)?;
                return Ok(Step::Stop(Stalled::Closed));
            };
            self.send(turn, key, Received::Bytes(bytes))?;
        }
        match progress {
            Progress::More => Ok(Step::Stop(Stalled::Bytes)),
            Progress::Done => self.done(turn),
        }
    }

    /// Has a job scrub `part`, the body of a stream decoded, of the secret its request was sent with, and waits on it,
    /// remembering `progress`, how far the body has come.
    fn scrub_part(&mut self, turn: &mut Turn<'_, Self>, part: Vec<u8>, progress: Progress) -> Result<Step, Fault> {
        let Phase::Body {
            taker: Taker::Following { key, redaction: Redaction::Secret { secret, scope } },
            body,
            closes,
        } = mem::replace(&mut self.phase, Phase::Idle)
        else {
            return Ok(Step::Again);
        };
        let scrub = Scrub { secret: secret.clone(), scope: scope.clone(), body: give(turn, Unscrubbed(part))? };
        turn.run(&scrub, &Redacting)?;
        let redaction = Redaction::Secret { secret, scope };
        self.phase = Phase::ScrubbingPart { key, redaction, body, closes, progress };

        Ok(Step::Stop(Stalled::Job))
    }

    /// Sends the stream `key` what the buffer holds of a connection that switched, as one part, while the stream has
    /// credit.
    fn relay(&mut self, turn: &mut Turn<'_, Self>, key: StreamKey) -> Result<Step, Fault> {
        if self.buffer.is_empty() {
            return Ok(Step::Stop(Stalled::Bytes));
        }
        if !self.serving.has_credit(key) {
            return Ok(Step::Stop(Stalled::Credit));
        }
        let (doing, pool) = turn.split();
        let mut raw = pool.buffer(self.buffer.len());
        raw.extend_from_slice(&self.buffer);
        self.buffer.clear();
        let Ok(bytes) = doing.put(raw) else {
            self.fail(turn, Failure::NoRoom)?;
            return Ok(Step::Stop(Stalled::Closed));
        };
        self.send(turn, key, Received::Bytes(bytes))?;

        Ok(Step::Again)
    }

    /// The response's body has ended: its asker is answered, and the client takes the next request, or closes when
    /// the connection closes once the response is read.
    fn done(&mut self, turn: &mut Turn<'_, Self>) -> Result<Step, Fault> {
        let Phase::Body { taker, closes, .. } = mem::replace(&mut self.phase, Phase::Idle) else {
            return Ok(Step::Again);
        };

        self.answer_whole(turn, taker, &Finished::Whole, closes)
    }

    /// The connection has ended, and the buffer gives nothing more: a body that runs until the connection closes is
    /// whole, and anything else out has failed. Either way the client closes.
    fn conclude(&mut self, turn: &mut Turn<'_, Self>, how: HungUp) -> Result<(), Fault> {
        let runs_to_close = matches!(self.phase, Phase::Body { body: Body::Close, .. });
        let ends_body = runs_to_close && how == HungUp::Peer;
        if !ends_body {
            return self.fail(turn, Failure::HungUp(how));
        }
        let Phase::Body { taker, .. } = mem::replace(&mut self.phase, Phase::Idle) else {
            turn.close();
            return Ok(());
        };
        self.answer_whole(turn, taker, &Finished::Closed(how), true)?;

        Ok(())
    }

    /// Answers `taker` with the body it took, which has ended: a fetch with the response whole, and a stream with
    /// `finished`; then the client takes the next request, or closes when it `closes`. A fetch's body to be scrubbed
    /// is scrubbed first by a job, and the fetch answered, and the client closed, once the job answers.
    fn answer_whole(
        &mut self,
        turn: &mut Turn<'_, Self>,
        taker: Taker,
        finished: &Finished,
        closes: bool,
    ) -> Result<Step, Fault> {
        match taker {
            Taker::Gathering { held, head, body, redaction: Redaction::Secret { secret, scope } }
                if !body.is_empty() =>
            {
                let scrub = Scrub { secret, scope, body: give(turn, Unscrubbed(body))? };
                turn.run(&scrub, &Redacting)?;
                self.phase = Phase::Scrubbing { held, head, closes };
                return Ok(Step::Stop(Stalled::Job));
            }
            Taker::Gathering { held, head, body, .. } => {
                let ReplyHead { status, headers } = head;
                let fetched = turn
                    .put(body)
                    .map_or(Fetched::Failed(Failure::NoRoom), |body| Fetched::Whole(Reply { status, headers, body }));
                turn.answer(held, &fetched)?;
            }
            Taker::Following { key, .. } => self.finish(turn, key, finished)?,
        }
        if closes {
            turn.close();
            return Ok(Step::Stop(Stalled::Closed));
        }

        Ok(Step::Again)
    }

    /// Answers whoever waits on the response with `failure`, and closes: the connection is left mid-response, so no
    /// later request could be read on it. A stream of a switched connection that hung up has not failed: it is
    /// closed.
    fn fail(&mut self, turn: &mut Turn<'_, Self>, failure: Failure) -> Result<(), Fault> {
        match mem::replace(&mut self.phase, Phase::Idle) {
            Phase::Idle => {}
            Phase::Injecting { asker, .. } | Phase::Head { asker, .. } => self.answer_failed(turn, asker, failure)?,
            Phase::Body { taker: Taker::Gathering { held, .. }, .. } | Phase::Scrubbing { held, .. } => {
                turn.answer(held, &Fetched::Failed(failure))?;
            }
            Phase::Body { taker: Taker::Following { key, .. }, .. } | Phase::ScrubbingPart { key, .. } => {
                self.finish(turn, key, &Finished::Failed(failure))?;
            }
            Phase::Switched { key } => {
                let finished = match failure {
                    Failure::HungUp(how) => Finished::Closed(how),
                    other => Finished::Failed(other),
                };
                self.finish(turn, key, &finished)?;
            }
        }
        turn.close();

        Ok(())
    }

    /// Sends the stream `key` `part`, which its credit allows.
    fn send(&mut self, turn: &mut Turn<'_, Self>, key: StreamKey, part: Received) -> Result<(), Fault> {
        let Some(stream) = self.serving.get_mut(key) else {
            return Ok(());
        };
        match stream.send(turn, part) {
            Ok(()) => Ok(()),
            Err(Unsent::Unwritable(error)) => Err(error.into()),
            Err(Unsent::NoCredit(_)) => {
                turn.log(Level::Error, "a part was sent past its stream's credit, and was dropped");
                Ok(())
            }
        }
    }

    /// Ends the stream `key` with `finished`, when it is still served.
    fn finish(&mut self, turn: &mut Turn<'_, Self>, key: StreamKey, finished: &Finished) -> Result<(), Fault> {
        if let Some(stream) = self.serving.take(key) {
            stream.finish(turn, finished)?;
        }

        Ok(())
    }
}

/// Gives up `value`, a resource the client made, to go with the job it runs next (ADR-0010).
fn give<R: aethereal_actor::Resource>(
    turn: &mut Turn<'_, Client>,
    value: R,
) -> Result<aethereal_actor::Given<R>, Fault> {
    let kept = turn.keep(value)?;

    turn.give(kept)
}
