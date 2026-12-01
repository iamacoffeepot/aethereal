//! A guest of a module of its own: the echo built a third time, with its `echo_peer` cfg, makes the peer alone, and the
//! echo's other builds make no peer. A test runs peers beside the echo's guests, so a publish of the echo's builds has
//! guests of a kind outside its group, which rely on the guests the group moves as any actor may (ADR-0054).

use crate::{Deliver, Delivered, Ping, Probe, Probes, RelyingOn, Report, Shut};
use aethereal_actor::{Answered, Fault, Portability, ProtocolRef, Turn, Upgrade, Upgrades, actor};
use aethereal_data::{ActorPath, Bound, Plain};

/// A word to a peer to prove the actor at its path, by a cast to the tuple `(Ping,)`.
#[derive(Plain)]
#[kind(name = "aether.guest.rely")]
pub struct Rely;

/// A word to a peer to ask the actor at its path a probe, proving it for pings and for probes, and keeping the reference
/// proven for pings in the ask's context while the answer is out.
#[derive(Plain)]
#[kind(name = "aether.guest.inquire")]
pub struct Inquire;

/// What a peer keeps while a probe it asked is out: the actor it asked, proven for pings.
#[derive(Bound)]
#[kind(name = "aether.guest.inquiring")]
pub struct Inquiring {
    pings: ProtocolRef<(Ping,)>,
}

/// An actor, one under each key, that relies on the actor at its path for pings, by a cast on each word to rely or to
/// inquire, or by reading the reference in each word it is asked to deliver, and closes when it is shut: what it
/// proved it holds until it ends, or until it moves onto new code, which holds only what its state and the contexts of
/// its asks hold (ADR-0054).
#[derive(Bound, Portability)]
#[kind(name = "aether.guest.peer")]
pub struct Peer {
    at: ActorPath,
}

#[actor(key = u64)]
impl Peer {
    fn begin(relying: RelyingOn) -> Result<Self, Fault> {
        Ok(Self { at: relying.at })
    }

    #[tell]
    fn rely(&mut self, _: Rely, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Some(found) = turn.resolve(&self.at) else {
            return Ok(());
        };
        let _: Option<ProtocolRef<(Ping,)>> = turn.cast(found);

        Ok(())
    }

    #[request]
    fn deliver(&mut self, _: Deliver) -> Result<Delivered, Fault> {
        Ok(Delivered)
    }

    #[tell]
    fn inquire(&mut self, _: Inquire, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Some(found) = turn.resolve(&self.at) else {
            return Ok(());
        };
        let proven = (turn.cast(found), turn.cast::<Probes>(found));
        let (Some(pings), Some(probes)) = proven else {
            return Ok(());
        };
        turn.to(probes).ask(&Probe, &Inquiring { pings })?;

        Ok(())
    }

    #[answer]
    fn report(&mut self, _: (Answered<Report>, Inquiring)) -> Result<(), Fault> {
        Ok(())
    }

    #[tell]
    fn shut(&mut self, _: Shut, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        turn.close();

        Ok(())
    }
}

impl Upgrades for Peer {
    fn upgrade(&self) -> Upgrade {
        Upgrade::Now
    }
}
