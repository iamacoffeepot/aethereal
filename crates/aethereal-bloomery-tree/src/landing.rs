//! Building a journal [`Batch`] from a history held in a [`MemoryStore`] (ADR-0068): every tree its commits hold, each
//! after its subtrees, every commit after its parents, and the head move to the tip, alongside the blobs the trees
//! cite, which are staged ahead of it.

use crate::{
    BlobRead, Commit, CommitRead, LinkTarget, MemoryError, MemoryStore, Node, Tree, TreeRead, commit_range,
    commits_past,
};
use aethereal_bloomery_journal::{Batch, Blob, Cause, Head, Ref, Symbol};
use aethereal_data::EncodeError;
use alloc::collections::BTreeSet;
use alloc::vec::Vec;
use core::fmt;

/// One blob cited by a landed history, paired with its raw bytes to stage ahead of the batch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LandedBlob {
    /// Content-addressed reference of the blob.
    pub reference: Ref<Blob>,
    /// Raw file bytes to stage in the journal.
    pub bytes: Vec<u8>,
}

/// The trees and commits staged into a batch, alongside the blobs to stage ahead of it and the tip tree.
#[derive(Debug, Clone)]
pub struct LandedHistory {
    /// Each blob the staged trees cite, once, with its bytes.
    pub blobs: Vec<LandedBlob>,
    /// The tip commit's tree.
    pub tree: Ref<Tree>,
}

/// What a history landing stages in the journal: the blobs to stage ahead of the batch, then the batch citing them.
#[derive(Debug, Clone)]
pub struct Landing {
    /// Each blob the trees cite, once, with its bytes.
    pub blobs: Vec<LandedBlob>,
    /// The trees, the commits, and the head move.
    pub batch: Batch,
}

/// Why a store's history could not be written as a batch.
#[derive(Debug)]
pub enum LandingError {
    /// The store does not hold what the history cites.
    Store(MemoryError),
    /// A tree, commit, or head move does not encode.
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

/// Stages every tree (bottom-up) and commit (after its parents) reachable from `tip` in `store` into `batch`,
/// returning each cited blob once alongside the tip commit's tree.
///
/// For [`Node::Link`] entries, any pinned target also present in `store` is staged ahead of the referring tree; a
/// target absent from `store` is assumed to exist already in the journal (validated atomically on append).
///
/// # Errors
///
/// [`LandingError::Store`] when `store` misses a cited local artifact, or [`LandingError::Encode`] when staging fails.
pub fn land_tree_and_commits(
    store: &MemoryStore,
    tip: Ref<Commit>,
    batch: &mut Batch,
) -> Result<LandedHistory, LandingError> {
    let blobs = land_commits(store, commit_range(store, None, tip)?, batch)?;
    let tree = store.read_commit(tip)?.tree;

    Ok(LandedHistory { blobs, tree })
}

/// Stages each of `commits` in turn after every tree it holds, each after its subtrees and once, and answers each blob
/// those cite, once.
fn land_commits(
    store: &MemoryStore,
    commits: Vec<Ref<Commit>>,
    batch: &mut Batch,
) -> Result<Vec<LandedBlob>, LandingError> {
    enum Visit {
        Enter(Ref<Tree>),
        Leave(Tree),
    }

    let mut trees = BTreeSet::new();
    let mut cited = BTreeSet::new();
    let mut blobs = Vec::new();
    for reference in commits {
        let commit = store.read_commit(reference)?;
        let mut stack = Vec::from([Visit::Enter(commit.tree)]);
        while let Some(visit) = stack.pop() {
            match visit {
                Visit::Enter(reference) => {
                    if trees.insert(reference) {
                        let tree = store.read_tree(reference)?;
                        let mut subtrees = Vec::new();
                        for node in tree.entries.values() {
                            match node {
                                Node::File(blob_ref) | Node::Executable(blob_ref) => {
                                    if cited.insert(*blob_ref) {
                                        blobs.push(LandedBlob {
                                            reference: *blob_ref,
                                            bytes: store.read_blob(*blob_ref)?.0,
                                        });
                                    }
                                }
                                Node::Directory(sub) => subtrees.push(*sub),
                                Node::Link(link) => match link.target {
                                    LinkTarget::Blob(blob_ref) => {
                                        if let Ok(blob) = store.read_blob(blob_ref) {
                                            if cited.insert(blob_ref) {
                                                blobs.push(LandedBlob { reference: blob_ref, bytes: blob.0 });
                                            }
                                        }
                                    }
                                    LinkTarget::Tree(sub) => {
                                        if store.read_tree(sub).is_ok() {
                                            subtrees.push(sub);
                                        }
                                    }
                                },
                                Node::Symlink(_) => {}
                            }
                        }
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

    Ok(blobs)
}

/// The commits the histories of `tips` cite that `store` does not hold.
fn absent(store: &MemoryStore, tips: &[Ref<Commit>]) -> BTreeSet<Ref<Commit>> {
    let mut met = BTreeSet::new();
    let mut absent = BTreeSet::new();
    let mut stack = tips.to_vec();
    while let Some(reference) = stack.pop() {
        if !met.insert(reference) {
            continue;
        }
        match store.read_commit(reference) {
            Ok(commit) => stack.extend(commit.parents),
            Err(_) => {
                absent.insert(reference);
            }
        }
    }

    absent
}

/// The landing of `tip`'s history, and of those of `beside`, moving the head `head` to `tip` as `cause` caused.
///
/// A commit the histories cite that `store` does not hold is taken to be in the journal already, with all behind it: the
/// journal checks that as it appends the batch.
///
/// # Errors
///
/// [`LandingError::Store`] when `store` misses a tree or blob cited, or [`LandingError::Encode`] when encoding fails.
pub fn land(
    store: &MemoryStore,
    tip: Ref<Commit>,
    beside: &[Ref<Commit>],
    head: Symbol,
    cause: Cause,
) -> Result<Landing, LandingError> {
    let tips = [&[tip], beside].concat();
    let commits = commits_past(store, absent(store, &tips), &tips)?;

    let mut batch = Batch::new();
    let blobs = land_commits(store, commits, &mut batch)?;
    batch.event(&Head::<Commit>::new(head).move_to(tip).into_event(), cause)?;

    Ok(Landing { blobs, batch })
}
