//! What a screen is told of every turn of its actor, the library's and the actor's own alike, so that its view is built
//! again after one and not otherwise (ADR-0056: A screen rebuilds in `Prepare`).

#[cfg(test)]
mod tests;

use super::Screen;
use aethereal_actor::{Actor, Prepare, Role, Watches};
use aethereal_data::KindId;

/// An actor that keeps a [`Screen`], as [`screen!`](crate::screen!) writes it for the screen's type and field.
pub trait HoldsScreen: Actor {
    /// The screen it keeps.
    fn screen_mut(&mut self) -> &mut Screen;
}

/// Tells a screen of each turn of its actor but its `Prepare`, whichever library's handler takes it:
/// [`handles!`](crate::handles!) lists the screen's handlers under it.
pub struct Turned;

impl<A: HoldsScreen> Watches<A> for Turned {
    #[inline]
    fn before(actor: &mut A, role: Role) {
        if role != Role::Kind(KindId::of::<Prepare>()) {
            actor.screen_mut().turned();
        }
    }
}
