//! `MemoryStore`: trees and commits kept in memory.

use super::{CommitRead, TreeRead, TreeWrite};
use crate::{Commit, Tree};
use aethereal_data::{Digest, Encode, EncodeError, Kind};
use aethereal_mobius_journal::{Batch, Journaled, Ref};
use alloc::collections::BTreeMap;
use core::error::Error;
use core::fmt;

/// Trees and commits kept in memory, each named by the reference the journal would give it (ADR-0068).
///
/// It is for callers that build or read trees apart from a journal, and for tests: what it holds is staged into a
/// [`Batch`] to be appended.
#[derive(Debug, Clone, Default)]
pub struct MemoryStore {
    trees: BTreeMap<Ref<Tree>, Tree>,
    commits: BTreeMap<Ref<Commit>, Commit>,
}

impl MemoryStore {
    /// A store that holds nothing.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Keeps `commit`, and returns the reference to it.
    pub fn write_commit(&mut self, commit: &Commit) -> Result<Ref<Commit>, MemoryError> {
        let reference = reference_of(commit)?;
        self.commits.entry(reference).or_insert_with(|| commit.clone());
        Ok(reference)
    }
}

/// The reference the journal gives `value`.
///
/// The journal makes a reference only as a batch stages a value, so one is staged into a batch of its own and the
/// batch let go.
fn reference_of<K: Kind + Encode<Journaled>>(value: &K) -> Result<Ref<K>, MemoryError> {
    Batch::new().stage(value).map_err(MemoryError::Encode)
}

impl TreeRead for MemoryStore {
    type Error = MemoryError;

    fn read_tree(&self, tree: Ref<Tree>) -> Result<Tree, MemoryError> {
        self.trees.get(&tree).cloned().ok_or_else(|| MemoryError::Missing { digest: tree.digest() })
    }
}

impl TreeWrite for MemoryStore {
    fn write_tree(&mut self, tree: &Tree) -> Result<Ref<Tree>, MemoryError> {
        let reference = reference_of(tree)?;
        self.trees.entry(reference).or_insert_with(|| tree.clone());
        Ok(reference)
    }
}

impl CommitRead for MemoryStore {
    type Error = MemoryError;

    fn read_commit(&self, commit: Ref<Commit>) -> Result<Commit, MemoryError> {
        self.commits.get(&commit).cloned().ok_or_else(|| MemoryError::Missing { digest: commit.digest() })
    }
}

/// Why a [`MemoryStore`] could not read or write.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MemoryError {
    /// The store holds nothing by this digest.
    Missing {
        /// The digest asked for.
        digest: Digest,
    },
    /// The value could not be written as plain bytes.
    Encode(EncodeError),
}

impl fmt::Display for MemoryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Missing { digest } => write!(f, "the store holds no artifact {digest}"),
            Self::Encode(error) => write!(f, "the artifact could not be written: {error}"),
        }
    }
}

impl Error for MemoryError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Missing { .. } => None,
            Self::Encode(error) => Some(error),
        }
    }
}
