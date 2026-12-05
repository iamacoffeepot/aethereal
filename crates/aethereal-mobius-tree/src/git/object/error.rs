//! Why Git object bytes could not be read or written (ADR-0068).

use crate::git::GitOidError;
use crate::{Name, NameError};
use aethereal_data::Str;
use core::error::Error;
use core::fmt;

/// Why bytes are not a Git object this edge reads, or entries are not a tree it writes (ADR-0068).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GitObjectError {
    /// A framed object has no NUL after its header, or no space between its kind and length.
    MalformedFrame,
    /// A framed object's kind word is not `blob`, `tree`, `commit`, or `tag`.
    UnknownKind,
    /// A framed object's length is not a canonical decimal number: empty, padded with a zero, signed, or overflowing.
    MalformedLength,
    /// A framed object's body is not the length its header declares.
    LengthMismatch {
        /// The bytes the header declares.
        declared_bytes: usize,
        /// The bytes of the body.
        actual_bytes: usize,
    },
    /// A tree ends inside an entry: before its mode's space, its name's NUL, or the 20 bytes of its object name.
    TruncatedTree,
    /// A tree entry's name is not UTF-8.
    NonUtf8Name,
    /// A tree entry is a gitlink (`160000`), a submodule's commit, which names an object no tree can cite.
    Submodule {
        /// The entry's name, as Git holds it.
        name: Str,
    },
    /// A tree entry's mode is not one of the four Git writes for a file, executable, symlink, or directory.
    UnknownMode {
        /// The entry's name, as Git holds it.
        name: Str,
    },
    /// A tree entry's name is not a [`Name`].
    InvalidName {
        /// The entry's name, as Git holds it.
        name: Str,
        /// The rule it breaks.
        error: NameError,
    },
    /// Two entries of a tree have one name.
    DuplicateName {
        /// The name.
        name: Name,
    },
    /// A tree's entries are not in Git's tree order.
    UnsortedEntry {
        /// The first entry out of order.
        name: Name,
    },
    /// A commit's headers or message are not UTF-8.
    NonUtf8Commit,
    /// A commit's header is not `<key> <value>`, a continuation line follows no header, or no blank line ends the
    /// headers.
    MalformedHeader,
    /// A commit lacks a header it must have.
    MissingHeader {
        /// The header's key.
        header: &'static str,
    },
    /// A commit's header is not where Git puts it: `tree` first, then each `parent`, `author`, and `committer`, each
    /// once.
    MisplacedHeader {
        /// The header's key.
        header: &'static str,
    },
    /// A commit names an object with something other than 40 lowercase hexadecimal digits.
    InvalidOid(GitOidError),
    /// A signature is not `<name> <<email>> <seconds> <+|-><HHMM>`.
    InvalidSignature,
}

impl fmt::Display for GitObjectError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MalformedFrame => f.write_str("a framed object has no `<kind> <length>\\0` header"),
            Self::UnknownKind => f.write_str("a framed object's kind is not blob, tree, commit, or tag"),
            Self::MalformedLength => f.write_str("a framed object's length is not a canonical decimal number"),
            Self::LengthMismatch { declared_bytes, actual_bytes } => {
                write!(f, "a framed object declares {declared_bytes} bytes but holds {actual_bytes}")
            }
            Self::TruncatedTree => f.write_str("a tree ends inside an entry"),
            Self::NonUtf8Name => f.write_str("a tree entry's name is not UTF-8"),
            Self::Submodule { name } => write!(f, "the tree entry {name:?} is a submodule, which is refused"),
            Self::UnknownMode { name } => write!(f, "the tree entry {name:?} has a mode that is not read"),
            Self::InvalidName { name, error } => write!(f, "the tree entry {name:?} is not a name: {error}"),
            Self::DuplicateName { name } => write!(f, "a tree holds {name:?} twice"),
            Self::UnsortedEntry { name } => write!(f, "the tree entry {name:?} is out of Git's tree order"),
            Self::NonUtf8Commit => f.write_str("a commit is not UTF-8"),
            Self::MalformedHeader => f.write_str("a commit's headers are malformed"),
            Self::MissingHeader { header } => write!(f, "a commit has no `{header}` header"),
            Self::MisplacedHeader { header } => write!(f, "a commit's `{header}` header is out of place"),
            Self::InvalidOid(error) => write!(f, "a commit names an object badly: {error}"),
            Self::InvalidSignature => f.write_str("a commit's signature is malformed"),
        }
    }
}

impl Error for GitObjectError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::InvalidName { error, .. } => Some(error),
            Self::InvalidOid(error) => Some(error),
            _ => None,
        }
    }
}
