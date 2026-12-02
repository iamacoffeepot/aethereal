//! Hub root bridging trusted [`Engines`] to [`Tickets`], mirroring `ChatToSessions`.

use super::Tickets;
use aethereal_actor::{ActorRef, Beginning, Fault, Level, Turn, actor, path};
use aethereal_data::Plain;
use aethereal_link::{Engines, HearTrusted, TicketTo, TrustedEngine};
use aethereal_substrate::{Bootstrap, Bootstrapping, Host, Unbuilt};

/// Tells each trusted engine linked to the hub where to forward its ticket traffic.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.hub.tickets_to_hub")]
pub struct TicketsToHub;

impl<H: Host> Bootstrap<H> for TicketsToHub {
    const SECTION: &'static str = "tickets_to_hub";
    type Settings = ();
    type Needs = ();
    type Provides = ();

    async fn bootstrap((): (), (): (), cx: &mut Bootstrapping<'_, H, Self>) -> Result<(), Unbuilt> {
        cx.begin(&(), Self)?;

        Ok(())
    }
}

#[actor(depends(Engines, Tickets))]
impl TicketsToHub {
    fn begin(root: Self, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        turn.to(path::<Engines>(())).send(&HearTrusted)?;

        Ok(root)
    }

    #[tell]
    fn trusted_engine(
        &mut self,
        trusted: TrustedEngine,
        turn: &mut Turn<'_, Self, ActorRef<Engines>>,
    ) -> Result<(), Fault> {
        let Some(tickets) = turn.found(&path::<Tickets>(())) else {
            turn.log(Level::Warn, "a trusted engine's tickets go nowhere: Tickets is gone");
            return Ok(());
        };
        turn.to(trusted.engine).send(&TicketTo { to: tickets.protocol() })?;

        Ok(())
    }
}
