//! Relay carrying visual tickets between an attached Paint & Tickets guest screen (`PaintTickets`) and the engine's [`Link`],
//! mirroring [`ChatRelay`](super::ChatRelay).

use aethereal_actor::{ActorRef, Beginning, Ended, Fault, ProtocolRef, Speaks, Turn, actor, path, protocol};
use aethereal_data::{Bound, Plain};
use aethereal_link::{Link, ListenTickets, TicketAction, TicketEvent, TicketRow};
use aethereal_substrate::{Bootstrap, Bootstrapping, Host, Unbuilt};

/// What a tickets relay accepts from the attached Paint & Tickets screen.
pub type TicketsRelaying = (TicketAction,);

/// What a Paint & Tickets screen must handle to receive updates from [`TicketsRelay`].
#[protocol(TicketsRelays, TicketEvent)]
pub struct TicketsSink;

/// Sent by a Paint & Tickets screen to [`TicketsRelay`] to attach as the engine's visual tickets UI.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.overlay.subscribe_tickets")]
pub struct SubscribeTickets;

/// Sent by [`TicketsRelay`] to the attached Paint & Tickets screen to hand back its [`TicketsRelaying`] reference.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.overlay.tickets_relays")]
pub struct TicketsRelays;

/// Configuration for [`TicketsRelay`]: nothing.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.overlay.tickets_relay_config")]
pub struct TicketsRelayConfig;

#[derive(Debug, Bound)]
#[kind(name = "aether.overlay.tickets_relay_attachment")]
enum Attachment {
    Waiting,
    Attached(ProtocolRef<TicketsSink>),
}

#[derive(Debug, Plain)]
#[kind(name = "aether.overlay.tickets_relay_cache")]
enum CachedTickets {
    Unheard,
    Listed(Vec<TicketRow>),
}

/// Root actor bridging visual tickets between the attached Paint & Tickets screen (native or WASM guest) and [`Link`].
#[derive(Debug, Bound)]
#[kind(name = "aether.overlay.tickets_relay")]
pub struct TicketsRelay {
    attachment: Attachment,
    tickets: CachedTickets,
}

impl<H: Host> Bootstrap<H> for TicketsRelay {
    const SECTION: &'static str = "tickets_relay";
    type Settings = ();
    type Needs = ();
    type Provides = ();

    async fn bootstrap((): (), (): (), cx: &mut Bootstrapping<'_, H, Self>) -> Result<(), Unbuilt> {
        cx.begin(&(), TicketsRelayConfig)?;

        Ok(())
    }
}

#[actor(depends(Link))]
impl TicketsRelay {
    fn begin(_: TicketsRelayConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        turn.to(path::<Link>(())).send(&ListenTickets)?;

        Ok(Self { attachment: Attachment::Waiting, tickets: CachedTickets::Unheard })
    }

    #[tell]
    fn subscribe(&mut self, _: SubscribeTickets, turn: &mut Turn<'_, Self, Speaks<TicketsSink>>) -> Result<(), Fault> {
        if matches!(self.attachment, Attachment::Attached(_)) {
            return Ok(());
        }
        let sink = *turn.from();
        self.attachment = Attachment::Attached(sink);
        turn.watch(sink);
        turn.to(sink).send(&TicketsRelays)?;
        if let CachedTickets::Listed(tickets) = &self.tickets {
            turn.to(sink).send(&TicketEvent::Listed { tickets: tickets.clone() })?;
        }

        Ok(())
    }

    #[ended]
    #[allow(clippy::unnecessary_wraps, reason = "handler returns Result<(), Fault>")]
    fn sink_ended(&mut self, ended: Ended) -> Result<(), Fault> {
        if let Attachment::Attached(sink) = self.attachment
            && sink.id() == ended.actor().id()
        {
            self.attachment = Attachment::Waiting;
        }

        Ok(())
    }

    #[tell]
    fn ticket_event(&mut self, event: TicketEvent, turn: &mut Turn<'_, Self, ActorRef<Link>>) -> Result<(), Fault> {
        if let TicketEvent::Listed { tickets } = &event {
            self.tickets = CachedTickets::Listed(tickets.clone());
        }
        if let Attachment::Attached(sink) = self.attachment {
            turn.to(sink).send(&event)?;
        }

        Ok(())
    }

    #[tell]
    fn ticket_action(&mut self, action: TicketAction, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if let Attachment::Attached(sink) = self.attachment
            && sink.id() == turn.from().id()
        {
            turn.to(path::<Link>(())).send(&action)?;
        }

        Ok(())
    }
}
