//! `GitMode`: the four modes of a tree entry the Git edge carries (ADR-0068).

use crate::Node;

/// The mode of a Git tree entry that maps to a [`Node`]: one per kind of node (ADR-0068).
///
/// Git's other modes, the `160000` gitlink of a submodule among them, have no node and are refused at the edge.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GitMode {
    /// `100644`: a regular file, [`Node::File`].
    File,
    /// `100755`: an executable file, [`Node::Executable`].
    Executable,
    /// `120000`: a symbolic link, its target the blob's bytes, [`Node::Symlink`].
    Symlink,
    /// `040000`: a directory, [`Node::Directory`].
    Directory,
}

impl GitMode {
    /// The mode `text` as `git ls-tree` prints it: none for a mode the edge does not carry.
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "100644" => Some(Self::File),
            "100755" => Some(Self::Executable),
            "120000" => Some(Self::Symlink),
            "040000" => Some(Self::Directory),
            _ => None,
        }
    }

    /// The mode of `node`.
    #[must_use]
    pub const fn of(node: &Node) -> Self {
        match node {
            Node::File(_) => Self::File,
            Node::Executable(_) => Self::Executable,
            Node::Symlink(_) => Self::Symlink,
            Node::Directory(_) => Self::Directory,
        }
    }

    /// The mode's octal text, as Git's plumbing reads and prints it.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::File => "100644",
            Self::Executable => "100755",
            Self::Symlink => "120000",
            Self::Directory => "040000",
        }
    }

    /// The type of the object an entry of this mode names: a `tree` for a directory, a `blob` for anything else.
    #[must_use]
    pub const fn object_type(self) -> &'static str {
        match self {
            Self::Directory => "tree",
            Self::File | Self::Executable | Self::Symlink => "blob",
        }
    }
}
