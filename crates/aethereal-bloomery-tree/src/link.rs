//! Cross-branch Merkle links: [`BranchLink`] and [`LinkTarget`] (ADR-0068).

use crate::{Node, Tree, TreeError, TreePath};
use aethereal_bloomery_journal::{Blob, Ref, Symbol};
use aethereal_data::Plain;

/// The most cross-branch links one walk follows, each mounted beneath the one before it.
///
/// Every reference is a digest of what it names, so a sound store holds no cycle of links; the bound ends a walk of a
/// store that answers with one, and of links nested without end.
pub const MOST_NESTED_LINKS: usize = 16;

/// How many cross-branch links a walk has followed to where it stands.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct LinksFollowed(usize);

impl LinksFollowed {
    /// The count once the walk enters `node`, at `path`: one more for a link, and the same for anything else.
    ///
    /// # Errors
    ///
    /// [`TreeError::TooManyLinks`] when `node` is a link past the most a walk follows.
    pub fn entering<E>(self, node: &Node, path: &TreePath) -> Result<Self, TreeError<E>> {
        if node.link().is_none() {
            return Ok(self);
        }
        if self.0 == MOST_NESTED_LINKS {
            return Err(TreeError::TooManyLinks { path: path.clone() });
        }

        Ok(Self(self.0 + 1))
    }
}

/// What a [`BranchLink`] pins: a whole branch root or subdirectory ([`Tree`]), or a single leaf file ([`Blob`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Plain)]
#[kind(name = "bloomery.tree.link_target")]
pub enum LinkTarget {
    /// Whole branch root or any subdirectory on that branch.
    Tree(Ref<Tree>),
    /// Single file on that branch.
    Blob(Ref<Blob>),
}

impl LinkTarget {
    /// The pinned tree reference, when this target mounts a directory or branch root.
    #[must_use]
    pub const fn tree(self) -> Option<Ref<Tree>> {
        match self {
            Self::Tree(tree) => Some(tree),
            Self::Blob(_) => None,
        }
    }

    /// The pinned blob reference, when this target mounts a single file.
    #[must_use]
    pub const fn blob(self) -> Option<Ref<Blob>> {
        match self {
            Self::Blob(blob) => Some(blob),
            Self::Tree(_) => None,
        }
    }
}

/// A read-only cross-branch Merkle link mounted inside a [`Tree`] (ADR-0068).
///
/// The pinned `target` is cited whenever the enclosing `Tree` is staged in a journal `Batch`, so `Journal::Append`
/// atomically validates that a link can never dangle.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Plain)]
#[kind(name = "bloomery.tree.branch_link")]
pub struct BranchLink {
    /// Pinned Merkle node currently visible at this path (atomically validated by Journal `Cite`).
    pub target: LinkTarget,
    /// Validated Journal head symbol (e.g. `Symbol::new("project/character-atelier")`).
    pub head: Symbol,
    /// Optional subpath inside `head`'s root tree (`None` mounts the entire branch root).
    pub source_path: Option<TreePath>,
    /// `true` = auto-advance `target` when `(head, source_path)`'s Merkle hash changes;
    /// `false` = stay pinned and surface a 1-click `[Update]` status.
    pub follow: bool,
}

impl BranchLink {
    /// Returns a copy of this link pinned to `target`, preserving `head`, `source_path`, and `follow`.
    #[must_use]
    pub fn with_target(&self, target: LinkTarget) -> Self {
        Self { target, head: self.head, source_path: self.source_path.clone(), follow: self.follow }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::samples::{blob, name, path};
    use crate::{MemoryStore, TreeWrite};
    use aethereal_bloomery_journal::memory::Memory;
    use aethereal_bloomery_journal::{Batch, Blob, Decision, ErasedRef, Seq, StagedArtifact, Vault};
    use alloc::collections::BTreeMap;
    use alloc::vec;
    use alloc::vec::Vec;
    use core::pin::Pin;
    use core::task::{Context, Poll, Waker};

    fn poll_ready<T>(mut future: Pin<&mut (impl Future<Output = T> + ?Sized)>) -> T {
        let waker = Waker::noop();
        let mut context = Context::from_waker(waker);
        match future.as_mut().poll(&mut context) {
            Poll::Ready(value) => value,
            Poll::Pending => panic!("memory vault future is immediately ready"),
        }
    }

    #[test]
    fn batch_staging_collects_citations_from_tree_and_blob_links() {
        // Catches a BranchLink or LinkTarget encoding that skips Cite offers, which would let Journal accept dangling
        // cross-branch link targets.
        let mut batch = Batch::new();
        let linked_blob = batch.stage(&Blob(vec![7, 8, 9])).expect("blob stages");
        let linked_tree = batch.stage(&Tree::empty()).expect("empty tree stages");
        let head = Symbol::new("project/character-atelier");
        let entries = BTreeMap::from([
            (
                name("zephyr"),
                Node::Link(BranchLink {
                    target: LinkTarget::Tree(linked_tree),
                    head,
                    source_path: Some(path("exports/zephyr")),
                    follow: true,
                }),
            ),
            (
                name("zephyr.sculpt"),
                Node::Link(BranchLink {
                    target: LinkTarget::Blob(linked_blob),
                    head,
                    source_path: Some(path("exports/zephyr.sculpt")),
                    follow: false,
                }),
            ),
        ]);
        let _root = batch.stage(&Tree::new(entries)).expect("root tree stages");

        let cited: Vec<&[ErasedRef]> = batch.artifacts().iter().map(StagedArtifact::citations).collect();
        assert_eq!(cited.len(), 3);
        assert_eq!(cited[2], &[linked_tree.erase(), linked_blob.erase()]);
    }

    #[test]
    fn journal_append_refuses_dangling_branch_link_targets() {
        // Catches a Journal append that fails to validate LinkTarget::Tree or LinkTarget::Blob citations atomically.
        let vault = Memory::default();
        let head = Symbol::new("project/character-atelier");

        let mut store = MemoryStore::new();
        let dangling_tree = store.write_tree(&Tree::empty()).expect("compute ref");
        let mut tree_batch = Batch::new();
        let tree_link = BranchLink { target: LinkTarget::Tree(dangling_tree), head, source_path: None, follow: true };
        tree_batch.stage(&Tree::new(BTreeMap::from([(name("pack"), Node::Link(tree_link))]))).expect("stage tree");

        let (artifacts, events, schemas) = tree_batch.into_parts();
        let mut future = vault.append(Seq::ZERO, 1, events, artifacts, schemas);
        let decided = poll_ready(Pin::new(&mut future)).expect("vault append completes");
        assert_eq!(decided, Decision::DanglingRef { target: dangling_tree.erase() });

        let dangling_blob = blob(b"missing upstream file");
        let mut blob_batch = Batch::new();
        let blob_link = BranchLink {
            target: LinkTarget::Blob(dangling_blob),
            head,
            source_path: Some(path("exports/zephyr.sculpt")),
            follow: false,
        };
        blob_batch
            .stage(&Tree::new(BTreeMap::from([(name("zephyr.sculpt"), Node::Link(blob_link))])))
            .expect("stage blob link");

        let (artifacts, events, schemas) = blob_batch.into_parts();
        let mut future = vault.append(Seq::ZERO, 2, events, artifacts, schemas);
        let decided = poll_ready(Pin::new(&mut future)).expect("vault append completes");
        assert_eq!(decided, Decision::DanglingRef { target: dangling_blob.erase() });
    }
}
