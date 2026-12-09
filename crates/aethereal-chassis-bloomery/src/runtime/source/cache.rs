//! `Cache`: the commits and trees a source tool has read from the journal, as the store the tree crate's operations
//! run over, and the trees a merge wrote, to stage.

use aethereal_bloomery_journal::{Batch, Ref};
use aethereal_bloomery_tree::{Commit, CommitRead, MemoryError, Tree, TreeRead, TreeWrite};
use aethereal_data::Plain;
use std::collections::BTreeMap;
use std::collections::btree_map::Entry;

/// The commits and trees read, by reference, each asked of the journal once, the trees an operation over them wrote
/// that the journal does not hold, and how many reads are unanswered.
#[derive(Debug, Clone, Default, PartialEq, Eq, Plain)]
pub struct Cache {
    commits: BTreeMap<Ref<Commit>, Commit>,
    trees: BTreeMap<Ref<Tree>, Tree>,
    /// Each tree written, in the order written: a directory after every directory beneath it.
    written: Vec<Tree>,
    /// How many reads are unanswered.
    waiting: u32,
}

impl Cache {
    /// Whether it holds the commit `commit`.
    #[must_use]
    pub fn has_commit(&self, commit: Ref<Commit>) -> bool {
        self.commits.contains_key(&commit)
    }

    /// Whether it holds the tree `tree`.
    #[must_use]
    pub fn has_tree(&self, tree: Ref<Tree>) -> bool {
        self.trees.contains_key(&tree)
    }

    /// The commit `commit`, when read.
    #[must_use]
    pub fn commit(&self, commit: Ref<Commit>) -> Option<&Commit> {
        self.commits.get(&commit)
    }

    /// Keeps the commit read as `commit`.
    pub fn keep_commit(&mut self, reference: Ref<Commit>, commit: Commit) {
        self.commits.insert(reference, commit);
    }

    /// Keeps the tree read as `tree`.
    pub fn keep_tree(&mut self, reference: Ref<Tree>, tree: Tree) {
        self.trees.insert(reference, tree);
    }

    /// Counts a read asked.
    pub const fn asked(&mut self) {
        self.waiting += 1;
    }

    /// Counts a read answered, and answers whether every read is.
    pub const fn answered(&mut self) -> bool {
        self.waiting = self.waiting.saturating_sub(1);
        self.waiting == 0
    }

    /// Whether every read asked is answered.
    #[must_use]
    pub const fn is_settled(&self) -> bool {
        self.waiting == 0
    }

    /// The trees written, each after the trees it cites.
    #[must_use]
    pub fn written(&self) -> &[Tree] {
        &self.written
    }
}

impl CommitRead for Cache {
    type Error = MemoryError;

    fn read_commit(&self, commit: Ref<Commit>) -> Result<Commit, MemoryError> {
        self.commits.get(&commit).cloned().ok_or_else(|| MemoryError::Missing { digest: commit.digest() })
    }
}

impl TreeRead for Cache {
    type Error = MemoryError;

    fn read_tree(&self, tree: Ref<Tree>) -> Result<Tree, MemoryError> {
        self.trees.get(&tree).cloned().ok_or_else(|| MemoryError::Missing { digest: tree.digest() })
    }
}

impl TreeWrite for Cache {
    fn write_tree(&mut self, tree: &Tree) -> Result<Ref<Tree>, MemoryError> {
        // The journal names a tree only as a batch stages it: one of its own, let go.
        let reference = Batch::new().stage(tree).map_err(MemoryError::Encode)?;
        if let Entry::Vacant(vacant) = self.trees.entry(reference) {
            vacant.insert(tree.clone());
            self.written.push(tree.clone());
        }

        Ok(reference)
    }
}
