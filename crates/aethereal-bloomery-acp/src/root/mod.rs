//! The peer driver's root, [`AcpSessions`]: it follows the journal for the sessions an external agent drives, runs
//! each through a worker of its own, minting each its scope of tools, and is the first layer of the stack its tools
//! are served on, which lets each request in as the scope of the session whose bearer it bears (ADR-0070).

mod layer;

use crate::lane::{Commit, Landed, Lane};
use crate::mail::{
    AcpStreamEvent, AcpStreamEvents, McpListening, Register, Registered, RunEnded, RunPrompt, StopSession,
    SubscribeStream, Unscoped, Unspawned, Untracked,
};
use crate::tracker::{Folded, Tracker};
use crate::worker::{AcpSession, WorkerConfig};
use crate::{AcpSessionsSettings, Token};
use aethereal_acp::Acp;
use aethereal_actor::{ActorRef, Answered, Ended, Fault, Held, Level, ProtocolRef, Reply, Spawn, Turn, actor, path};
use aethereal_bloomery_journal::{
    Advanced, Append, Appended, Batch, Cause, EntriesRead, Entry, GetHead, HeadIs, Journal, Listen, ReadEntries, Seq,
};
use aethereal_bloomery_llm::{SessionFaulted, SessionId};
use aethereal_bloomery_program::unpack;
use aethereal_data::{Bound, FixedStr, Plain, Str, text, to_bytes};
use aethereal_http::stack::{FromStack, Inbound, Inward, Outbound, Outward};
use aethereal_mcp::Mcp;
use aethereal_tools::{Caller, ToolScope};
use core::mem;
use std::collections::BTreeMap;

/// The most entries the root asks for in one read of the log.
const PAGE_ENTRIES: u32 = 256;

/// What the root keeps for its ask of the log's head as it begins: nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.acp.booting")]
pub struct Booting;

/// What the root keeps for a page of the log it asked for: nothing, as it asks one at a time.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.acp.paging")]
pub struct Paging;

/// What an actor of the peer driver keeps for an append: nothing, as its lane has one out at a time.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.acp.appending")]
pub struct Appending;

/// How far the root has followed the log.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
enum Following {
    /// It has asked the log's head, which every entry up to is history.
    Booting,
    /// It reads the history up to `startup`: what it folds there is not acted on, but faulted once read if it was
    /// left running.
    CatchingUp { startup: Seq },
    /// Every entry it folds is acted on.
    Live,
}

/// Whether a page of the log is out.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
enum Page {
    Idle,
    Asked,
}

/// Where the sessions' tools are served.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
enum Port {
    /// Their stack has not yet said.
    Waiting,
    /// On the loopback, on this port.
    Bound(u16),
    /// Nowhere, as `detail` says.
    Unavailable(Str),
}

/// A session's bearer, once its worker has registered one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
enum Bearer {
    None,
    Held(Token),
}

/// A session's worker, beneath the root: the scope its tools are offered in, which a request bearing its bearer is let
/// in as.
#[derive(Debug, Clone, PartialEq, Eq, Bound)]
struct Worker {
    session: SessionId,
    actor: ActorRef<AcpSession>,
    scope: ToolScope,
    bearer: Bearer,
}

/// A registration held until the stack listens.
#[derive(Bound)]
struct Waiting {
    key: u64,
    held: Held<Registered>,
}

/// A subscriber of one session's stream.
#[derive(Debug, Clone, PartialEq, Eq, Bound)]
struct Subscriber {
    session: SessionId,
    listener: ProtocolRef<AcpStreamEvents>,
}

/// The peer driver of Bloomery sessions an external agent drives over the Agent Client Protocol (ADR-0069, ADR-0070).
///
/// It follows the journal from its first entry, folding every session whose `SessionOpened` names an `Acp` driver:
/// the history up to the head it found as it began only rebuilds each session's state, so a prompt that ended is never
/// run again, and a prompt the history leaves running, which the engine stopped as it ran, is faulted. Every later
/// entry is acted on: a prompt its session takes is run by the session's worker, an [`AcpSession`] beneath the root,
/// which it spawns for the session as its first prompt comes and keeps across its turns, handing it a scope of tools
/// it mints for it, [`ToolScope::of`]; the end of a run a session's tool call requested is handed to that worker; and
/// a cancelled session's worker is stopped, which closes its agent's connection and revokes its bearer, and `Mcp`
/// drops the tools of its scope as it ends. A session a provider program drives is `SessionReactor`'s, and taken no
/// notice of.
///
/// It is also the first layer of the stack the tools are served on, [`AcpStack`](crate::AcpStack): it lets in a
/// request bearing one of its sessions' bearers from no page or this machine's, as [`Caller::Scoped`] in that
/// session's scope, so `Mcp` shows and calls that session's tools alone. And it tells each subscriber of a session's
/// stream what the session's agent says as it runs, outside the journal.
#[derive(Bound)]
#[kind(name = "bloomery.acp.sessions")]
pub struct AcpSessions {
    settings: AcpSessionsSettings,
    tracker: Tracker,
    following: Following,
    cursor: Seq,
    head: Seq,
    page: Page,
    lane: Lane,
    port: Port,
    workers: BTreeMap<u64, Worker>,
    waiting: Vec<Waiting>,
    subscribers: Vec<Subscriber>,
    next: u64,
}

#[actor(depends(Journal, Acp, Mcp), spawns(AcpSession))]
impl AcpSessions {
    fn begin(settings: AcpSessionsSettings, turn: &mut aethereal_actor::Beginning<'_, Self>) -> Result<Self, Fault> {
        turn.to(path::<Journal>(())).send(&Listen)?;
        turn.to(path::<Journal>(())).ask(&GetHead, &Booting)?;

        Ok(Self {
            settings,
            tracker: Tracker::default(),
            following: Following::Booting,
            cursor: Seq::ZERO,
            head: Seq::ZERO,
            page: Page::Idle,
            lane: Lane::default(),
            port: Port::Waiting,
            workers: BTreeMap::new(),
            waiting: Vec::new(),
            subscribers: Vec::new(),
            next: 0,
        })
    }

    /// The log's head as the root began: every entry up to it is history.
    #[answer]
    fn head_is(
        &mut self,
        (answered, Booting): (Answered<HeadIs>, Booting),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Answered::Yes(HeadIs { head }) = answered else {
            turn.log(Level::Error, format_args!("the journal did not answer its head: {answered:?}"));
            return Ok(());
        };
        self.following = Following::CatchingUp { startup: head };
        self.head = self.head.max(head);
        self.lane.advanced(head);

        self.follow(turn)
    }

    /// The log moved on.
    #[tell]
    fn advanced(&mut self, Advanced { head }: Advanced, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.head = self.head.max(head);
        self.lane.advanced(head);

        self.follow(turn)
    }

    /// A page of the log: each entry folded, and acted on past the history.
    #[answer]
    fn paged(
        &mut self,
        (answered, Paging): (Answered<EntriesRead>, Paging),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        self.page = Page::Idle;
        let Answered::Yes(EntriesRead::Read { entries, head }) = answered else {
            turn.log(Level::Error, "the journal did not read its log for the peer driver");
            return Ok(());
        };
        self.head = self.head.max(head);
        let Ok(entries) = unpack::<Vec<Entry>>(turn.read(&entries)) else {
            turn.log(Level::Error, "a page of the log does not read");
            return Ok(());
        };
        for entry in entries {
            let folded = self.tracker.fold(&entry);
            self.cursor = entry.seq;
            if self.following == Following::Live {
                self.act(folded, turn)?;
            }
            self.caught_up(turn)?;
        }

        self.follow(turn)
    }

    /// The stack listens, or does not: each registration held is answered.
    #[tell]
    fn mcp_listening(&mut self, listening: McpListening, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.port = match listening {
            McpListening::Bound { port } => Port::Bound(port),
            McpListening::Refused { detail } => Port::Unavailable(detail),
        };
        for Waiting { key, held } in mem::take(&mut self.waiting) {
            let registered = self.registered(key);
            turn.answer(held, &registered)?;
        }

        Ok(())
    }

    /// A worker's session takes `token` as its bearer, answered with the stack's address once it listens.
    #[request]
    fn register(&mut self, register: Register, turn: &mut Turn<'_, Self>) -> Result<Reply<Registered>, Fault> {
        let Some(worker) = self.workers.get_mut(&register.key) else {
            return Ok(Reply::Now(Registered::Unavailable { detail: text!("the session has ended") }));
        };
        worker.bearer = Bearer::Held(register.token);
        if self.port != Port::Waiting {
            return Ok(Reply::Now(self.registered(register.key)));
        }
        let (held, later) = turn.hold();
        self.waiting.push(Waiting { key: register.key, held });

        Ok(Reply::Later(later))
    }

    /// Tells `listener` what the session's agent says from now on.
    #[tell]
    fn subscribe_stream(&mut self, subscribe: SubscribeStream, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        turn.watch(subscribe.listener);
        self.subscribers.push(Subscriber { session: subscribe.session, listener: subscribe.listener });

        Ok(())
    }

    /// What a session's agent said, from its worker: told to each of the session's subscribers.
    #[tell]
    fn stream(&mut self, event: AcpStreamEvent, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        for subscriber in self.subscribers.iter().filter(|subscriber| subscriber.session == event.session) {
            turn.to(subscriber.listener).send(&event)?;
        }

        Ok(())
    }

    /// A worker ended, which revokes its session's bearer; or a subscriber did, which is forgotten.
    #[ended]
    fn ended(&mut self, ended: Ended) -> Result<(), Fault> {
        let id = ended.actor().id();
        self.workers.retain(|_, worker| worker.actor.id() != id);
        self.subscribers.retain(|subscriber| subscriber.listener.id() != id);

        Ok(())
    }

    /// The root's append was answered.
    #[answer]
    fn appended(
        &mut self,
        (answered, Appending): (Answered<Appended>, Appending),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let appended = match answered {
            Answered::Yes(appended) => appended,
            Answered::No(unanswered) => {
                turn.log(Level::Error, format_args!("the journal did not answer an append: {unanswered:?}"));
                Appended::Failed
            }
        };
        if let Landed::Refused { appended, .. } = self.lane.landed(appended) {
            turn.log(Level::Error, format_args!("the journal refused the peer driver's fault: {appended:?}"));
        }

        self.pump(turn)
    }

    /// Lets in a request from no page or this machine's that bears a session's bearer, as that session's scope.
    #[request]
    fn inbound(&mut self, inbound: Inbound<()>, _: &mut Turn<'_, Self, FromStack>) -> Result<Inward<Caller>, Fault> {
        Ok(self.admit(&inbound))
    }

    /// Nothing to do on the way out: the head passes on unchanged.
    #[request]
    fn outbound(&mut self, outbound: Outbound, _: &mut Turn<'_, Self, FromStack>) -> Result<Outward, Fault> {
        Ok(Outward::Pass(outbound.response))
    }
}

impl AcpSessions {
    /// Asks for the next page of the log when none is out and the log is ahead.
    fn follow(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let is_started = self.following != Following::Booting;
        let is_behind = self.cursor < self.head;
        if is_started && is_behind && self.page == Page::Idle {
            turn.to(path::<Journal>(())).ask(&ReadEntries { since: self.cursor, limit: PAGE_ENTRIES }, &Paging)?;
            self.page = Page::Asked;
        }

        self.caught_up(turn)
    }

    /// Once the history is read, faults each prompt it leaves running, which the engine stopped as it ran: its agent's
    /// turn, and what the agent did in it beyond what the journal recorded, are gone.
    fn caught_up(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Following::CatchingUp { startup } = self.following else {
            return Ok(());
        };
        if self.cursor < startup {
            return Ok(());
        }
        self.following = Following::Live;
        let interrupted: Vec<(SessionId, Seq)> =
            self.tracker.running().map(|(session, trigger)| (session.clone(), trigger)).collect();
        for (session, trigger) in interrupted {
            let faulted =
                SessionFaulted { session, detail: text!("the engine stopped while the agent ran the prompt") };
            let mut batch = Batch::new();
            batch.event(&faulted, Cause::Entry(trigger))?;
            self.lane.push(to_bytes(&batch)?, Commit::Recorded);
        }

        self.pump(turn)
    }

    /// Sends the lane's next append, when one waits and none is out.
    fn pump(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Some((expect_head, batch)) = self.lane.next() else {
            return Ok(());
        };
        let Ok(batch) = turn.put(batch) else {
            turn.log(Level::Error, "the engine had no room for the peer driver's append");
            return Ok(());
        };
        turn.to(path::<Journal>(())).ask(&Append { expect_head, batch }, &Appending)?;

        Ok(())
    }

    /// Does what a live entry folded as `folded` asks.
    fn act(&mut self, folded: Folded, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        match folded {
            Folded::Nothing => Ok(()),
            Folded::Prompted { session, trigger, prompted } => {
                let worker = self.worker(&session, turn)?;
                turn.to(worker).send(&RunPrompt { trigger, prompted })?;
                Ok(())
            }
            Folded::Cancelled { session } => {
                let found = self.workers.iter_mut().find(|(_, worker)| worker.session == session);
                if let Some((_, worker)) = found {
                    worker.bearer = Bearer::None;
                    turn.to(worker.actor).send(&StopSession)?;
                }
                Ok(())
            }
            Folded::RunEnded { session, request, outcome } => {
                let found = self.workers.values().find(|worker| worker.session == session);
                if let Some(worker) = found {
                    turn.to(worker.actor).send(&RunEnded { request, outcome })?;
                }
                Ok(())
            }
        }
    }

    /// The worker of `session`, spawned for it when it has none.
    fn worker(&mut self, session: &SessionId, turn: &mut Turn<'_, Self>) -> Result<ActorRef<AcpSession>, Fault> {
        if let Some(worker) = self.workers.values().find(|worker| worker.session == *session) {
            return Ok(worker.actor);
        }
        let Some(tracked) = self.tracker.session(session) else {
            return Err(Fault::new(&Untracked { session: session.clone() })?);
        };
        let key = self.next;
        self.next += 1;
        let Ok(name) = FixedStr::try_from_str(&text!("session-{key}")) else {
            return Err(Fault::new(&Unscoped { key })?);
        };
        let scope = ToolScope::of(turn, name);
        let config = WorkerConfig {
            key,
            root: turn.me(),
            scope,
            opened: tracked.opened().clone(),
            slots: tracked.slots().clone(),
            settings: self.settings.clone(),
        };
        let actor = match turn.spawn::<AcpSession>(&key, config) {
            Ok(actor) => actor,
            Err(refused) => return Err(Fault::new(&Unspawned { detail: text!("{refused:?}") })?),
        };
        turn.watch(actor);
        self.workers.insert(key, Worker { session: session.clone(), actor, scope, bearer: Bearer::None });

        Ok(actor)
    }

    /// What the registration of the worker `key` comes to, now the stack has said where it listens.
    fn registered(&self, key: u64) -> Registered {
        if !self.workers.contains_key(&key) {
            return Registered::Unavailable { detail: text!("the session has ended") };
        }
        match &self.port {
            Port::Bound(port) => Registered::Ready { url: text!("http://127.0.0.1:{port}/mcp") },
            Port::Unavailable(detail) => Registered::Unavailable { detail: detail.clone() },
            Port::Waiting => Registered::Unavailable { detail: text!("the sessions' MCP stack does not listen yet") },
        }
    }
}
