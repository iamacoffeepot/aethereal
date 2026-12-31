//! Pinning an entry, so it is never pruned (ADR-0039).

use crate::Binary;
use aethereal_data::Plain;

/// Keep the entry `binary` names from being pruned: asked of [`Store`](crate::Store), and answered [`Pinned`]. Pinning
/// an entry already pinned changes nothing. A name pins the entry it points at now, which stays pinned when the name
/// moves on.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.store.pin")]
pub struct Pin {
    /// The entry, by a name pointing at it or its hash.
    #[flag(position)]
    pub binary: Binary,
}

/// Clear the pin of the entry `binary` names: asked of [`Store`](crate::Store), and answered [`Pinned`]. Its names and
/// holds still keep it.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.store.unpin")]
pub struct Unpin {
    /// The entry, by a name pointing at it or its hash.
    #[flag(position)]
    pub binary: Binary,
}

/// What became of a [`Pin`] or an [`Unpin`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.store.pinned")]
pub enum Pinned {
    /// The entry is pinned, or no longer, as asked.
    Done,
    /// The store holds no entry by that name or hash.
    NotStored,
}
