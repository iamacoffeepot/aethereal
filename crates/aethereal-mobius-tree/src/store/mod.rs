//! Where the operations read and write trees and commits (ADR-0068).
//!
//! The operations of this crate are pure: they read and write through these traits, so a host actor over the journal,
//! a tool, and a program guest each hand in their own store. [`MemoryStore`] keeps both in memory.

mod memory;

pub use memory::{MemoryError, MemoryStore};

use crate::{Commit, Tree};
use aethereal_mobius_journal::Ref;

/// Reads trees by reference.
pub trait TreeRead {
    /// Why a read or write failed: a tree that is not there, or a store that could not be reached.
    type Error;

    /// The tree `tree` names.
    fn read_tree(&self, tree: Ref<Tree>) -> Result<Tree, Self::Error>;
}

/// Writes trees, naming each by its reference.
pub trait TreeWrite: TreeRead {
    /// Keeps `tree`, and returns the reference to it: the same reference for the same entries, however often written.
    fn write_tree(&mut self, tree: &Tree) -> Result<Ref<Tree>, Self::Error>;
}

/// Reads commits by reference.
pub trait CommitRead {
    /// Why a read failed: a commit that is not there, or a store that could not be reached.
    type Error;

    /// The commit `commit` names.
    fn read_commit(&self, commit: Ref<Commit>) -> Result<Commit, Self::Error>;
}
