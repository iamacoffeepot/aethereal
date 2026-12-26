//! `Node`: what an entry of a tree is (ADR-0068).

use crate::{BranchLink, LinkTarget, SymlinkTarget, Tree};
use aethereal_bloomery_journal::{Blob, Ref};
use aethereal_data::Plain;

/// What one entry of a [`Tree`] is: a file, an executable file, a symbolic link, a directory, or a read-only
/// cross-branch Merkle link (ADR-0068).
///
/// Files cite their bytes as a [`Blob`], so the same bytes are stored once across every tree and branch, a directory
/// cites its own `Tree`, and a [`BranchLink`] cites its pinned [`LinkTarget`], so the journal checks each reference as
/// the node is appended. The executable bit is the one mode kept; owners, times, and other permission bits are not.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.tree.node")]
pub enum Node {
    /// A regular file.
    File(Ref<Blob>),
    /// A regular file that may be run.
    Executable(Ref<Blob>),
    /// A symbolic link, its target held inline.
    Symlink(SymlinkTarget),
    /// A directory.
    Directory(Ref<Tree>),
    /// A read-only cross-branch Merkle link mounted at this path.
    Link(BranchLink),
}

impl Node {
    /// The tree of a local directory: none for any other node, including [`Node::Link`].
    #[must_use]
    pub const fn directory(&self) -> Option<Ref<Tree>> {
        match self {
            Self::Directory(tree) => Some(*tree),
            Self::File(_) | Self::Executable(_) | Self::Symlink(_) | Self::Link(_) => None,
        }
    }

    /// The contents of a local file or executable: none for any other node, including [`Node::Link`].
    #[must_use]
    pub const fn blob(&self) -> Option<Ref<Blob>> {
        match self {
            Self::File(blob) | Self::Executable(blob) => Some(*blob),
            Self::Symlink(_) | Self::Directory(_) | Self::Link(_) => None,
        }
    }

    /// The cross-branch link when this entry is [`Node::Link`]: none for any other node.
    #[must_use]
    pub const fn link(&self) -> Option<&BranchLink> {
        match self {
            Self::Link(link) => Some(link),
            Self::File(_) | Self::Executable(_) | Self::Symlink(_) | Self::Directory(_) => None,
        }
    }

    /// The tree readable through this entry: a local directory or a tree-targeted [`Node::Link`].
    #[must_use]
    pub const fn readable_tree(&self) -> Option<Ref<Tree>> {
        match self {
            Self::Directory(tree) | Self::Link(BranchLink { target: LinkTarget::Tree(tree), .. }) => Some(*tree),
            Self::File(_)
            | Self::Executable(_)
            | Self::Symlink(_)
            | Self::Link(BranchLink { target: LinkTarget::Blob(_), .. }) => None,
        }
    }

    /// The file blob readable through this entry: a local file/executable or a blob-targeted [`Node::Link`].
    #[must_use]
    pub const fn readable_blob(&self) -> Option<Ref<Blob>> {
        match self {
            Self::File(blob)
            | Self::Executable(blob)
            | Self::Link(BranchLink { target: LinkTarget::Blob(blob), .. }) => Some(*blob),
            Self::Symlink(_) | Self::Directory(_) | Self::Link(BranchLink { target: LinkTarget::Tree(_), .. }) => None,
        }
    }
}
