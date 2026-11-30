//! A guest of a module of its own: the echo built a third time, with its `echo_peer` cfg, makes the peer alone, and the
//! echo's other builds make no peer. A test runs peers beside the echo's guests, so a publish of the echo's builds has
//! guests of a kind outside its group, which rely on the guests the group moves as any actor may (ADR-0054).

use crate::{Deliver, Delivered, Ping, RelyingOn, Shut};
use aethereal_actor::{Fault, Portability, ProtocolRef, Turn, Upgrade, Upgrades, actor};
use aethereal_data::{ActorPath, Bound, Plain};

/// A word to a peer to prove the actor at its path, by a cast to the tuple `(Ping,)`.
#[derive(Plain)]
#[kind(name = "aether.guest.rely")]
pub struct Rely;

/// An actor, one under each key, that relies on the actor at its path for pings, by a cast on each word to rely or by
/// reading the reference in each word it is asked to deliver, and closes when it is shut: what it proved it holds until
/// it ends.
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
