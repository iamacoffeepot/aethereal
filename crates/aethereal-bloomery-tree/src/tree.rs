//! `Tree`: one directory, as an artifact (ADR-0068).

use crate::{Name, Node};
use aethereal_data::Plain;
use alloc::collections::BTreeMap;

/// One directory: a canonical map from each entry's [`Name`] to its [`Node`] (ADR-0068).
///
/// Entries are written in the order of their names' bytes, so a directory's content has one encoding and one digest:
/// two trees with the same entries are one artifact, and a subtree left unchanged keeps its reference.
#[derive(Debug, Clone, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.tree")]
pub struct Tree {
    /// The entries, by name.
    pub entries: BTreeMap<Name, Node>,
}

impl Tree {
    /// The directory with no entries: a valid artifact, with a fixed digest.
    #[must_use]
    pub const fn empty() -> Self {
        Self { entries: BTreeMap::new() }
    }

    /// The directory of `entries`.
    #[must_use]
    pub const fn new(entries: BTreeMap<Name, Node>) -> Self {
        Self { entries }
    }

    /// The entry named `name`.
    #[must_use]
    pub fn get(&self, name: &str) -> Option<&Node> {
        self.entries.get(name)
    }

    /// How many entries the directory holds.
    #[must_use]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Whether the directory holds no entry.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}
