//! Why a tree operation failed (ADR-0068).

use crate::TreePath;
use core::error::Error;
use core::fmt;

/// Why a tree operation failed: its store's error `E`, or a path the tree does not hold as asked (ADR-0068).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TreeError<E> {
    /// The store could not read or write a tree.
    Store(E),
    /// Nothing is at the path.
    NotFound {
        /// The path, as far as the tree holds it, plus the first segment it does not.
        path: TreePath,
    },
    /// An entry the path walks through, or a directory asked for, is not a directory.
    NotADirectory {
        /// The path of the entry.
        path: TreePath,
    },
    /// Something is already at the path a move would put an entry at.
    Exists {
        /// The path.
        path: TreePath,
    },
    /// A move would put an entry at its own path or beneath itself.
    MoveIntoItself {
        /// The path of the entry.
        from: TreePath,
        /// Where it would go.
        to: TreePath,
    },
    /// A path the operation reached is longer than the 1024 bytes a path holds.
    PathTooLong {
        /// The bytes of the path.
        length: usize,
    },
}

impl<E: fmt::Display> fmt::Display for TreeError<E> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Store(error) => write!(f, "the store failed: {error}"),
            Self::NotFound { path } => write!(f, "nothing is at {path}"),
            Self::NotADirectory { path } => write!(f, "{path} is not a directory"),
            Self::Exists { path } => write!(f, "something is already at {path}"),
            Self::MoveIntoItself { from, to } => write!(f, "{from} cannot be moved to {to}, at or beneath itself"),
            Self::PathTooLong { length } => write!(f, "a path of {length} bytes is longer than 1024"),
        }
    }
}

impl<E: Error + 'static> Error for TreeError<E> {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Store(error) => Some(error),
            _ => None,
        }
    }
}
