//! Stateless screen subviews (ADR-0056: Subviews): modular slices of one screen's markup split across submodules,
//! reading `&S` directly with zero prop cloning, zero extra state fields, full `Turn` access on events, and
//! compile-time `KeyPath` composition for `name:` nodes.

use super::Controls;
use crate::input::{Event, Raised};
use crate::tree::{KeyPath, Node, Segment};
use aethereal_actor::{Fault, Turn};
use core::fmt::Debug;
use core::hash::Hash;

/// A named node within a [`Subview`], resolving to its full [`KeyPath`] once given the prefix of the subview's mount
/// point in its enclosing screen or parent subview.
pub trait SubviewNode: Copy + Eq + Hash + Debug {
    /// Its key path beneath `prefix`, the full segment path of the subview's mounted root node.
    #[must_use]
    fn path_under(self, prefix: &[Segment]) -> KeyPath;
}

/// A stateless slice of the screen `S`'s markup, written in [`subview!`](crate::subview!) in its own module and
/// mounted in `S`'s [`view!`](crate::view!) or in another subview of `S`.
pub trait Subview<S: Controls> {
    /// One variant for each event of the subview's markup, as a screen's.
    type Event: Event;

    /// The named nodes and nested subviews declared inside this subview's markup.
    type Node: SubviewNode;

    /// Builds the subview's subtree at `segment` within the node at `prefix`, reading `screen` directly with no
    /// intermediate props. Each event of the subtree is wrapped by `wrap` into the enclosing view's event type `E`.
    fn build<E: Event>(
        screen: &S,
        segment: Segment,
        prefix: &[Segment],
        wrap: impl Fn(Self::Event) -> E + Copy,
    ) -> Node;

    /// Handles an event raised by this subview directly on `screen` with full `turn` access.
    ///
    /// # Errors
    ///
    /// A fault when a send of the event's method was not written.
    fn on(screen: &mut S, turn: &mut Turn<'_, S>, raised: Raised<Self::Event>) -> Result<(), Fault>;
}
