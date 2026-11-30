//! A guest of a module of its own: the echo built a third time, with its `echo_peer` cfg and its `echo_v2` cfg, makes
//! the peer alone, and the echo's other builds make no peer. A test runs a peer beside the echo's guests, so a publish
//! of the echo's builds has a module outside its group, with a guest running, built with the echo's kinds in their
//! second version's layouts (ADR-0054).

use crate::{MoverConfig, Ping, Shut};
use aethereal_actor::{Fault, Portability, Turn, Upgrade, Upgrades, actor};
use aethereal_data::Bound;

/// An actor that takes pings, and closes when it is shut: a kind of the echo's crate it is built with that the echo's
/// second build of the dropper no longer handles.
#[derive(Bound, Portability)]
#[kind(name = "aether.guest.peer")]
pub struct Peer {
    pings: u64,
}

#[actor]
impl Peer {
    fn begin(_: MoverConfig) -> Result<Self, Fault> {
        Ok(Self { pings: 0 })
    }

    #[tell]
    fn ping(&mut self, _: Ping) -> Result<(), Fault> {
        self.pings += 1;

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
