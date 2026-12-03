//! Placing stored guest modules in a launch's `Code`, where the engine it runs reads them (ADR-0040, ADR-0054).

use aethereal_data::Digest;

use crate::Binary;
use aethereal_data::{FilePath, Plain};

/// The file name of `hash` placed in a launch's `Code`: its 64 lowercase hexadecimal digits followed by `.wasm`.
#[must_use]
pub fn module_file(hash: Digest) -> String {
    format!("{hash}.wasm")
}

/// Copy each of `modules` into the `Code` of the launch numbered `launch`, each as `<hash>.wasm`: asked of
/// [`Store`](crate::Store) by the actor that asked for that launch, and answered [`Placed`]. Each file is named for
/// the hash of its bytes, so a build is written once and never replaced in place, and the paths answered name what the
/// engine's own `publish` reads. Each entry is kept from pruning while its copy is in flight, not held once placed.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.store.place")]
pub struct Place {
    /// The launch whose `Code` the modules go in: the number its [`Launched::Ready`](crate::Launched::Ready) gave.
    pub launch: u64,
    /// The stored binaries, each by a name or its 64-digit hash.
    pub modules: Vec<Binary>,
}

/// What became of a [`Place`].
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.store.placed")]
pub enum Placed {
    /// Every module is in place, as `<hash>.wasm` in `Code`, in the order asked.
    Ready {
        /// Each module's path in `Code`, which `publish` takes.
        paths: Vec<FilePath>,
    },
    /// The store holds no entry for these, so nothing was placed.
    NotStored {
        /// Each binary asked that the store does not hold.
        modules: Vec<Binary>,
    },
    /// The asker has no live launch of that number, so nothing was placed.
    NotLaunched,
    /// The host could not place every module.
    Failed,
}
