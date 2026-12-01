//! Placing stored guest modules in a launch's `Code`, where the engine it runs reads them (ADR-0040, ADR-0054).

use crate::{Binary, StoreHash};
use aethereal_data::{FilePath, Plain};

/// Copy each of `modules` into the `Code` of the launch numbered `launch`, at the path each names: asked of
/// [`Store`](crate::Store) by the actor that asked for that launch, and answered [`Placed`]. Each entry is held for as
/// long as the asker lives, as a [`Hold`](crate::Hold) is, and the hold counts as its use. A file already at a path is
/// replaced whole: the copy is written beside it and renamed over it, so the engine reads the old module or the new,
/// never part of one.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.store.place")]
pub struct Place {
    /// The launch whose `Code` the modules go in: the number its [`Launched::Ready`](crate::Launched::Ready) gave.
    pub launch: u64,
    /// The modules, each a stored binary and the path it is placed at.
    pub modules: Vec<Module>,
}

/// One module to place: a stored binary, and its path in `Code`. A path is a [`FilePath`], so it never climbs out of
/// `Code` and is never absolute.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.store.module")]
pub struct Module {
    /// The stored binary, by a name or its hash.
    pub binary: Binary,
    /// Where in `Code` it is placed.
    pub path: FilePath,
}

/// One module placed: its path in `Code`, and the hash of the entry copied there.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.store.placed_module")]
pub struct PlacedModule {
    /// Where in `Code` it is.
    pub path: FilePath,
    /// The entry whose bytes it holds.
    pub hash: StoreHash,
}

/// What became of a [`Place`].
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.store.placed")]
pub enum Placed {
    /// Every module is in place, in the order asked.
    Ready {
        /// Each module's path and the hash of what is there.
        modules: Vec<PlacedModule>,
    },
    /// The store holds no entry for these, so nothing was placed.
    NotStored {
        /// Each binary asked that the store does not hold.
        modules: Vec<Binary>,
    },
    /// The asker has no live launch of that number, so nothing was placed.
    NotLaunched,
    /// The host could not place every module: each path holds its old file or its new one.
    Failed,
}
