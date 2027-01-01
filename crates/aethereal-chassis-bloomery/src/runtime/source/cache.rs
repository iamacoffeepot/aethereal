//! `Cache`: the commits and trees a source tool has read from the journal, as the store the tree crate's operations
//! run over, and the trees a merge wrote, to stage.

use aethereal_bloomery_journal::{Batch, Blob, Ref};
use aethereal_bloomery_tree::{BlobRead, BlobWrite, Commit, CommitRead, MemoryError, Tree, TreeRead, TreeWrite};
use aethereal_data::Plain;
use std::collections::BTreeMap;
use std::collections::btree_map::Entry;

/// The commits and trees read, by reference, each asked of the journal once, the trees an operation over them wrote
/// that the journal does not hold, and how many reads are unanswered.
#[derive(Debug, Clone, Default, PartialEq, Eq, Plain)]
pub struct Cache {
    commits: BTreeMap<Ref<Commit>, Commit>,
    trees: BTreeMap<Ref<Tree>, Tree>,
    blobs: BTreeMap<Ref<Blob>, Blob>,
    /// Each tree written, in the order written: a directory after every directory beneath it.
    written: Vec<Tree>,
    /// Each blob written during a merge resolution, to stage before the trees citing it.
    written_blobs: Vec<Blob>,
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

    /// Whether it holds the blob `blob`.
    #[must_use]
    pub fn has_blob(&self, blob: Ref<Blob>) -> bool {
        self.blobs.contains_key(&blob)
    }

    /// The blob `blob`, when read.
    #[must_use]
    pub fn blob(&self, blob: Ref<Blob>) -> Option<&Blob> {
        self.blobs.get(&blob)
    }

    /// The commit `commit`, when read.
    #[must_use]
    pub fn commit(&self, commit: Ref<Commit>) -> Option<&Commit> {
        self.commits.get(&commit)
    }

    /// The parents it does not hold of the commits of `walk`, each once: the next generation to read of their history.
    #[must_use]
    pub fn unread_parents(&self, walk: &[Ref<Commit>]) -> Vec<Ref<Commit>> {
        let mut parents: Vec<Ref<Commit>> = walk
            .iter()
            .filter_map(|commit| self.commit(*commit))
            .flat_map(|commit| commit.parents.iter().copied())
            .filter(|parent| !self.has_commit(*parent))
            .collect();
        parents.sort_unstable();
        parents.dedup();

        parents
    }

    /// Keeps the commit read as `commit`.
    pub fn keep_commit(&mut self, reference: Ref<Commit>, commit: Commit) {
        self.commits.insert(reference, commit);
    }

    /// Keeps the tree read as `tree`.
    pub fn keep_tree(&mut self, reference: Ref<Tree>, tree: Tree) {
        self.trees.insert(reference, tree);
    }

    /// Keeps the blob read as `blob`.
    pub fn keep_blob(&mut self, reference: Ref<Blob>, blob: Blob) {
        self.blobs.insert(reference, blob);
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

    /// The blobs written, to stage before any tree that cites them.
    #[must_use]
    pub fn written_blobs(&self) -> &[Blob] {
        &self.written_blobs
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

impl BlobRead for Cache {
    type Error = MemoryError;

    fn read_blob(&self, blob: Ref<Blob>) -> Result<Blob, MemoryError> {
        self.blobs.get(&blob).cloned().ok_or_else(|| MemoryError::Missing { digest: blob.digest() })
    }
}

impl BlobWrite for Cache {
    fn write_blob(&mut self, blob: &Blob) -> Result<Ref<Blob>, MemoryError> {
        let reference = Batch::new().stage(blob).map_err(MemoryError::Encode)?;
        if let Entry::Vacant(vacant) = self.blobs.entry(reference) {
            vacant.insert(blob.clone());
            self.written_blobs.push(blob.clone());
        }

        Ok(reference)
    }
}
