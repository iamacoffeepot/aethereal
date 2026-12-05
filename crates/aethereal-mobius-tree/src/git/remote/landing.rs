//! The batch a fetch appends (ADR-0068, §5): every tree its commits hold, each after its subtrees, every commit after
//! its parents, and the head's move to the tip, with the blobs the trees cite, which are staged ahead of it.

use crate::{BlobRead, Commit, CommitRead, MemoryError, MemoryStore, Node, Tree, TreeRead, commit_range};
use aethereal_data::EncodeError;
use aethereal_mobius_journal::{Batch, Blob, Cause, Head, Ref, Symbol};
use alloc::collections::BTreeSet;
use alloc::vec::Vec;
use core::fmt;

/// What a fetch lands in the journal: the blobs to stage, then the batch citing them.
pub(super) struct Landing {
    /// Each blob the trees cite, once, with its bytes.
    pub blobs: Vec<(Ref<Blob>, Vec<u8>)>,
    /// The trees, the commits, and the head's move.
    pub batch: Batch,
    /// The tip's tree.
    pub tree: Ref<Tree>,
}

/// Why the store's history could not be written as a batch.
#[derive(Debug)]
pub(super) enum LandingError {
    /// The store does not hold what the history cites.
    Store(MemoryError),
    /// A tree, commit, or the head's move does not encode.
    Encode(EncodeError),
}

impl From<MemoryError> for LandingError {
    fn from(error: MemoryError) -> Self {
        Self::Store(error)
    }
}

impl From<EncodeError> for LandingError {
    fn from(error: EncodeError) -> Self {
        Self::Encode(error)
    }
}

impl fmt::Display for LandingError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Store(error) => write!(f, "the imported history does not read: {error}"),
            Self::Encode(error) => write!(f, "the imported history does not encode: {error}"),
        }
    }
}

/// The landing of `tip`'s history, all of which `store` holds, moving the head `head` to it as `cause` caused.
pub(super) fn land(store: &MemoryStore, tip: Ref<Commit>, head: Symbol, cause: Cause) -> Result<Landing, LandingError> {
    /// A step of the walk of one commit's tree.
    enum Visit {
        /// Reads a tree and walks what it holds, unless it has been met.
        Enter(Ref<Tree>),
        /// Stages a tree, every subtree of it staged.
        Leave(Tree),
    }

    let mut batch = Batch::new();
    let mut trees = BTreeSet::new();
    let mut cited = BTreeSet::new();
    let mut blobs = Vec::new();
    for reference in commit_range(store, None, tip)? {
        let commit = store.read_commit(reference)?;
        let mut stack = Vec::from([Visit::Enter(commit.tree)]);
        while let Some(visit) = stack.pop() {
            match visit {
                Visit::Enter(reference) => {
                    if trees.insert(reference) {
                        let tree = store.read_tree(reference)?;
                        for blob in tree.entries.values().filter_map(Node::blob) {
                            if cited.insert(blob) {
                                blobs.push((blob, store.read_blob(blob)?.0));
                            }
                        }
                        #[allow(
                            clippy::needless_collect,
                            reason = "read before the tree moves into the step beneath them"
                        )]
                        let subtrees: Vec<Ref<Tree>> = tree.entries.values().filter_map(Node::directory).collect();
                        stack.push(Visit::Leave(tree));
                        stack.extend(subtrees.into_iter().map(Visit::Enter));
                    }
                }
                Visit::Leave(tree) => {
                    batch.stage(&tree)?;
                }
            }
        }
        batch.stage(&commit)?;
    }

    let tree = store.read_commit(tip)?.tree;
    batch.event(&Head::<Commit>::new(head).move_to(tip).into_event(), cause)?;
    Ok(Landing { blobs, batch, tree })
}
