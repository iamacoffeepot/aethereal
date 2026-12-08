//! `Node`: what an entry of a tree is (ADR-0068).

use crate::{SymlinkTarget, Tree};
use aethereal_bloomery_journal::{Blob, Ref};
use aethereal_data::Plain;

/// What one entry of a [`Tree`] is: a file, an executable file, a symbolic link, or a directory (ADR-0068).
///
/// Files cite their bytes as a [`Blob`], so the same bytes are stored once across every tree and branch, and a
/// directory cites its own `Tree`, so the journal checks each reference as the node is appended. The executable bit is
/// the one mode kept; owners, times, and other permission bits are not.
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
}

impl Node {
    /// The tree of a directory: none for any other node.
    #[must_use]
    pub const fn directory(&self) -> Option<Ref<Tree>> {
        match self {
            Self::Directory(tree) => Some(*tree),
            Self::File(_) | Self::Executable(_) | Self::Symlink(_) => None,
        }
    }

    /// The contents of a file or an executable: none for any other node.
    #[must_use]
    pub const fn blob(&self) -> Option<Ref<Blob>> {
        match self {
            Self::File(blob) | Self::Executable(blob) => Some(*blob),
            Self::Symlink(_) | Self::Directory(_) => None,
        }
    }
}
