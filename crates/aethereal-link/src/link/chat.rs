//! The chat a trusted engine's link carries (ADR-0057: The console is the chat): what the hub shows the engine, handed
//! to each actor of the engine that [`Listen`]s, and what its owner does, told to the root as the sessions' [`Chat`]
//! and written up as its frame.
//!
//! ```text
//! Down::Sessions / Show / Ask / Declined ──> kept (the list, the asks that wait)
//!     ──> ShowSessions, each row's time on this engine's clock / ShowEvents / ShowAsk / ShowDeclined ──> each listener
//! a listener's Chat ──> Up::Say / Ran / Answer / Interrupt / Open / Close / New / Archive / Hibernate / Wake
//!     ──> the hub
//! ```
//!
//! An untrusted engine is shown nothing, so its listeners hear nothing, and an engine's console shows no chat until
//! the hub has shown it the sessions.

use super::Link;
use crate::frames::{self, Written};
use crate::{ListenTickets, TicketAction, TicketActionWire, TicketEvent, TicketEventWire, TicketsListening, Up};
use aethereal_actor::{Ended, Fault, Level, Speaks, Time, Turn};
use aethereal_data::Plain;
use aethereal_sessions::{Chat, SessionRow, ShowAsk, ShowDeclined, ShowEvents, ShowSessions};

/// What a listener is shown: the kinds of the sessions' `Showing`, which the hub's `Engine` is told.
pub type Listening = (ShowSessions, ShowEvents, ShowAsk, ShowDeclined);

/// Asks the link to show this actor the chat its hub shows the engine: the list and the asks that wait as they stand,
/// and from then each change and each event of a tab the engine has open. The sender must handle each kind of
/// [`Listening`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.link.listen")]
pub struct Listen;

/// Tells `Link` to grant or revoke `session`'s access to this trusted engine on the hub (ADR-0057).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.link.session_grant")]
pub enum SessionGrant {
    Grant { session: u32 },
    Revoke { session: u32 },
}

/// What the hub has shown the engine of the chat.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
pub(super) enum Shown {
    /// Nothing: the hub has not shown the sessions, as it never does to an untrusted engine.
    Nothing,
    /// The sessions as the hub last listed them, each row's time on this engine's clock, and the asks it showed that
    /// wait still.
    Sessions { list: Vec<SessionRow>, asks: Vec<ShowAsk> },
}

impl Shown {
    /// The list the hub sent: every ask of a session that no longer waits on any is let go, as an ask answered at
    /// another engine is shown here only by its session's count.
    fn listed(&mut self, listed: &[SessionRow]) {
        let waiting = |ask: &&ShowAsk| listed.iter().any(|row| row.session == ask.session && row.asking > 0);
        let asks = match self {
            Self::Nothing => Vec::new(),
            Self::Sessions { asks, .. } => asks.iter().filter(waiting).cloned().collect(),
        };
        *self = Self::Sessions { list: listed.to_vec(), asks };
    }

    /// An ask the hub showed: kept until its session waits on none.
    fn asked(&mut self, ask: ShowAsk) {
        if let Self::Sessions { asks, .. } = self {
            asks.push(ask);
        }
    }
}

impl Link {
    /// The sessions the hub listed as it stood at `sent`, its time, each row's time read on this engine's clock, kept
    /// and shown to each listener.
    pub(super) fn sessions(
        &mut self,
        turn: &mut Turn<'_, Self>,
        list: Vec<SessionRow>,
        sent: Time,
    ) -> Result<(), Fault> {
        let now = turn.now();
        let list: Vec<SessionRow> =
            list.into_iter().map(|row| SessionRow { grew: row.grew.rebased(sent, now), ..row }).collect();
        self.shown.listed(&list);
        let shown = ShowSessions { list };
        for listener in self.listeners.references() {
            turn.to(*listener).send(&shown)?;
        }

        Ok(())
    }

    /// A chat frame of this engine's that the hub could not do, shown to each listener: it is not kept, as it is about
    /// a frame already sent.
    pub(super) fn declined(&self, turn: &mut Turn<'_, Self>, declined: &ShowDeclined) -> Result<(), Fault> {
        for listener in self.listeners.references() {
            turn.to(*listener).send(declined)?;
        }

        Ok(())
    }

    /// Events of a tab the engine has open, shown to each listener.
    pub(super) fn events(&self, turn: &mut Turn<'_, Self>, shown: &ShowEvents) -> Result<(), Fault> {
        for listener in self.listeners.references() {
            turn.to(*listener).send(shown)?;
        }

        Ok(())
    }

    /// An ask that waits on the owner, kept and shown to each listener.
    pub(super) fn ask(&mut self, turn: &mut Turn<'_, Self>, ask: ShowAsk) -> Result<(), Fault> {
        for listener in self.listeners.references() {
            turn.to(*listener).send(&ask)?;
        }
        self.shown.asked(ask);

        Ok(())
    }

    /// Adds the sender, and shows it the list and the asks that wait as they stand: nothing, when it listens already or
    /// the hub has shown nothing.
    pub(super) fn handle_listen(
        &mut self,
        _: Listen,
        turn: &mut Turn<'_, Self, Speaks<Listening>>,
    ) -> Result<(), Fault> {
        let listener = *turn.from();
        let added = self.listeners.subscribe(turn, listener);
        let Shown::Sessions { list, asks } = &self.shown else {
            return Ok(());
        };
        if !added {
            return Ok(());
        }
        turn.to(listener).send(&ShowSessions { list: list.clone() })?;
        for ask in asks {
            turn.to(listener).send(ask)?;
        }

        Ok(())
    }

    /// What the engine's owner did, written up as its frame when the link is open: the hub takes it only from a trusted
    /// engine. A frame too large for the link is not written, and logged.
    pub(super) fn handle_chat(&mut self, chat: Chat, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let written = frames::written(&Up::from(chat), self.config.most_bytes)?;
        let Written::Fits(bytes) = written else {
            turn.log(Level::Warn, "a chat frame is too large for the link, and was not written");
            return Ok(());
        };

        self.write(turn, bytes)
    }

    /// Grants or revokes a session's access to this engine, written up as its frame when the link is open: the hub
    /// takes it only from a trusted engine.
    pub(super) fn handle_session_grant(&mut self, grant: SessionGrant, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let frame = match grant {
            SessionGrant::Grant { session } => Up::Grant { session },
            SessionGrant::Revoke { session } => Up::Revoke { session },
        };
        let written = frames::written(&frame, self.config.most_bytes)?;
        let Written::Fits(bytes) = written else {
            turn.log(Level::Warn, "a grant frame is too large for the link, and was not written");
            return Ok(());
        };

        self.write(turn, bytes)
    }

    /// A listener has ended, and is let go.
    #[allow(
        clippy::needless_pass_by_value,
        clippy::unnecessary_wraps,
        reason = "a handler's body, it takes and answers what its handler does"
    )]
    /// Forwards a hub [`TicketEventWire`] to all subscribed note listeners, caching the latest listing.
    pub(super) fn handle_ticket_event(
        &mut self,
        turn: &mut Turn<'_, Self>,
        wire: TicketEventWire,
    ) -> Result<(), Fault> {
        if let TicketEventWire::Listed { tickets } = &wire {
            self.shown_tickets = Some(tickets.clone());
        }
        let Some(event) = wire.into_actor(turn) else {
            turn.log(Level::Warn, "engine had no blob room for an incoming note image");
            return Ok(());
        };
        for listener in self.ticket_listeners.references() {
            turn.to(*listener).send(&event)?;
        }

        Ok(())
    }

    /// Subscribes an engine actor to visual note updates, replaying the latest cached list if heard.
    pub(super) fn handle_listen_tickets(
        &mut self,
        _: ListenTickets,
        turn: &mut Turn<'_, Self, Speaks<TicketsListening>>,
    ) -> Result<(), Fault> {
        let listener = *turn.from();
        let added = self.ticket_listeners.subscribe(turn, listener);
        if added && let Some(tickets) = &self.shown_tickets {
            turn.to(listener).send(&TicketEvent::Listed { tickets: tickets.clone() })?;
        }

        Ok(())
    }

    /// Writes a visual note action from an engine actor up to the hub.
    pub(super) fn handle_ticket_action(
        &mut self,
        action: TicketAction,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let wire = TicketActionWire::of(action, turn);
        let up = Up::Ticket(Box::new(wire));
        match frames::written(&up, self.config.most_bytes)? {
            Written::Fits(bytes) => self.write(turn, bytes),
            Written::TooLarge => {
                turn.log(Level::Warn, "a note frame past the link's size limit was not written");
                let declined = TicketEvent::Declined {
                    reason: String::from("the note screenshot is larger than the link frame limit"),
                };
                for listener in self.ticket_listeners.references() {
                    turn.to(*listener).send(&declined)?;
                }
                Ok(())
            }
        }
    }

    pub(super) fn handle_ended(&mut self, ended: &Ended) {
        self.listeners.ended(ended);
        self.ticket_listeners.ended(ended);
    }
}
