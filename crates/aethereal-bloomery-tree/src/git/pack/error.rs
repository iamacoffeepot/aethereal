//! Why a pack could not be read or written, and why one could not be imported into or exported from a store
//! (ADR-0068).

use crate::git::{GitObjectError, GitOid, ObjectKind};
use crate::{Commit, Name, PathError, Tree};
use aethereal_bloomery_journal::{Ref, Symbol};
use alloc::boxed::Box;
use core::error::Error;
use core::fmt;

/// Why a delta's instructions could not be applied to its base.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeltaError {
    /// The delta ends inside a size or an instruction.
    Truncated,
    /// A size is too large for a `usize`.
    SizeOverflow,
    /// The delta was made against a base of another size.
    BaseSize {
        /// The bytes the delta declares its base holds.
        declared_bytes: usize,
        /// The bytes the base holds.
        actual_bytes: usize,
    },
    /// The delta would build an object larger than the bytes allowed.
    TargetTooLarge {
        /// The bytes the delta declares it builds.
        target_bytes: usize,
        /// The most bytes allowed.
        max_bytes: usize,
    },
    /// A copy reaches past the end of the base.
    CopyOutOfBounds {
        /// Where the copy starts in the base.
        start: usize,
        /// The bytes it copies.
        size_bytes: usize,
    },
    /// An instruction byte is zero, which Git reserves.
    ZeroInstruction,
    /// The instructions build an object of other than the declared size.
    TargetSize {
        /// The bytes the delta declares it builds.
        declared_bytes: usize,
    },
}

impl fmt::Display for DeltaError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Truncated => f.write_str("the delta ends inside an instruction"),
            Self::SizeOverflow => f.write_str("a delta's size overflows"),
            Self::BaseSize { declared_bytes, actual_bytes } => {
                write!(f, "the delta expects a base of {declared_bytes} bytes but it holds {actual_bytes}")
            }
            Self::TargetTooLarge { target_bytes, max_bytes } => {
                write!(f, "the delta builds {target_bytes} bytes, more than the {max_bytes} allowed")
            }
            Self::CopyOutOfBounds { start, size_bytes } => {
                write!(f, "a copy of {size_bytes} bytes from {start} reaches past the base")
            }
            Self::ZeroInstruction => f.write_str("a delta holds the reserved instruction 0"),
            Self::TargetSize { declared_bytes } => {
                write!(f, "the delta's instructions do not build the {declared_bytes} bytes it declares")
            }
        }
    }
}

impl Error for DeltaError {}

/// Why bytes are not a pack this edge reads, or objects not one it writes (ADR-0068).
///
/// An `offset` is where in the pack the entry at fault starts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PackFormatError {
    /// The pack is shorter than its 12-byte header and 20-byte checksum.
    TooShort {
        /// The bytes of the pack.
        length_bytes: usize,
    },
    /// The pack does not start with `PACK`.
    BadMagic,
    /// The pack's version is not 2.
    UnsupportedVersion {
        /// The version it declares.
        version: u32,
    },
    /// The trailing checksum is not the SHA-1 digest of the bytes before it.
    ChecksumMismatch,
    /// The pack holds more objects than allowed.
    TooManyObjects {
        /// The objects it holds.
        count: usize,
        /// The most allowed.
        max_objects: usize,
    },
    /// An entry ends past the end of the pack's entries, or the entries run out before the count.
    Truncated {
        /// Where the entry starts.
        offset: usize,
    },
    /// An entry's type code is not one Git writes.
    UnknownType {
        /// Where the entry starts.
        offset: usize,
        /// The code.
        type_code: u8,
    },
    /// An entry's size, or a delta's offset back, is too large for its integer.
    SizeOverflow {
        /// Where the entry starts.
        offset: usize,
    },
    /// An entry is larger than one object is allowed to be.
    ObjectTooLarge {
        /// Where the entry starts.
        offset: usize,
        /// The bytes it declares.
        size_bytes: usize,
        /// The most allowed.
        max_object_bytes: usize,
    },
    /// The objects of the pack, inflated and resolved, would take more bytes than allowed.
    TotalTooLarge {
        /// Where the entry that would pass the bound starts.
        offset: usize,
        /// The most allowed.
        max_total_bytes: usize,
    },
    /// An entry's zlib stream is corrupt.
    Inflate {
        /// Where the entry starts.
        offset: usize,
    },
    /// An entry's zlib stream inflates to other than the size its header declares.
    InflatedSize {
        /// Where the entry starts.
        offset: usize,
        /// The bytes it declares.
        declared_bytes: usize,
    },
    /// Bytes follow the last entry before the checksum.
    TrailingBytes {
        /// Where they start.
        offset: usize,
    },
    /// An `OFS_DELTA`'s offset back is zero, reaches before the pack, or lands where no entry starts.
    BadDeltaOffset {
        /// Where the entry starts.
        offset: usize,
    },
    /// A delta's instructions could not be applied to its base.
    Delta {
        /// Where the entry starts.
        offset: usize,
        /// Why.
        error: DeltaError,
    },
    /// A delta is built on a chain of more deltas than allowed.
    DeltaTooDeep {
        /// Where the entry starts.
        offset: usize,
        /// The most deltas a chain may hold.
        max_delta_depth: u32,
    },
    /// A delta's base is not in the pack, or deltas are each other's bases.
    UnresolvedDelta {
        /// Where the entry starts.
        offset: usize,
    },
}

impl fmt::Display for PackFormatError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TooShort { length_bytes } => write!(f, "a pack of {length_bytes} bytes is too short"),
            Self::BadMagic => f.write_str("the bytes do not start with PACK"),
            Self::UnsupportedVersion { version } => write!(f, "pack version {version} is not 2"),
            Self::ChecksumMismatch => f.write_str("the pack's checksum does not match its bytes"),
            Self::TooManyObjects { count, max_objects } => {
                write!(f, "a pack of {count} objects holds more than the {max_objects} allowed")
            }
            Self::Truncated { offset } => write!(f, "the entry at {offset} is cut short"),
            Self::UnknownType { offset, type_code } => {
                write!(f, "the entry at {offset} has the unknown type {type_code}")
            }
            Self::SizeOverflow { offset } => write!(f, "a size of the entry at {offset} overflows"),
            Self::ObjectTooLarge { offset, size_bytes, max_object_bytes } => {
                write!(f, "the entry at {offset} of {size_bytes} bytes is larger than the {max_object_bytes} allowed")
            }
            Self::TotalTooLarge { offset, max_total_bytes } => {
                write!(f, "the entry at {offset} takes the pack past the {max_total_bytes} bytes allowed")
            }
            Self::Inflate { offset } => write!(f, "the entry at {offset} is not a valid zlib stream"),
            Self::InflatedSize { offset, declared_bytes } => {
                write!(f, "the entry at {offset} does not inflate to the {declared_bytes} bytes it declares")
            }
            Self::TrailingBytes { offset } => write!(f, "bytes at {offset} follow the last entry"),
            Self::BadDeltaOffset { offset } => write!(f, "the delta at {offset} names no entry before it"),
            Self::Delta { offset, error } => write!(f, "the delta at {offset} cannot be applied: {error}"),
            Self::DeltaTooDeep { offset, max_delta_depth } => {
                write!(f, "the delta at {offset} is deeper than the {max_delta_depth} deltas allowed")
            }
            Self::UnresolvedDelta { offset } => write!(f, "the delta at {offset} has no base in the pack"),
        }
    }
}

impl Error for PackFormatError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Delta { error, .. } => Some(error),
            _ => None,
        }
    }
}

/// Why a pack could not be imported into a store, or a store's trees and commits exported as one: its store's error
/// `E`, or what the pack or the history holds (ADR-0068).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PackError<E> {
    /// The store could not read or write.
    Store(E),
    /// The objects could not be written as a pack.
    Format(PackFormatError),
    /// An object the walk reached is not in the pack.
    Missing {
        /// The object's name.
        oid: GitOid,
    },
    /// An object the walk reached is not of the kind its citation says.
    KindMismatch {
        /// The object's name.
        oid: GitOid,
        /// The kind it is cited as.
        expected: ObjectKind,
        /// The kind it is.
        actual: ObjectKind,
    },
    /// An object's body is not a tree or commit this edge reads.
    Object {
        /// The object's name.
        oid: GitOid,
        /// Why.
        error: GitObjectError,
    },
    /// A symlink's target is not UTF-8.
    NonUtf8Symlink {
        /// The name of the blob holding the target.
        oid: GitOid,
    },
    /// A symlink's target is not a [`SymlinkTarget`](crate::SymlinkTarget).
    InvalidSymlink {
        /// The name of the blob holding the target.
        oid: GitOid,
        /// The rule it breaks.
        error: PathError,
    },
    /// A Bloomery tree could not be written as a Git tree.
    Tree {
        /// The tree.
        tree: Ref<Tree>,
        /// Why.
        error: GitObjectError,
    },
    /// A tree or history the walk reached cites itself, which content addressing rules out unless a store names
    /// something other than by the digest of its bytes.
    Cyclic,
    /// An export was given a base commit without the Git name of its export, or a Git name without a base.
    BaseMismatch,
    /// A commit of the export names a parent that is neither the base nor in the range, which Git has no name for.
    Unexported {
        /// The parent.
        commit: Ref<Commit>,
    },
    /// A Bloomery tree holds a cross-branch link while exporting under [`GitLinkPolicy::Refuse`](crate::git::pack::GitLinkPolicy::Refuse).
    BranchLink {
        /// The tree holding the link.
        tree: Ref<Tree>,
        /// The entry name of the link.
        name: Name,
        /// The upstream head the link mounts from.
        head: Box<Symbol>,
    },
}

impl<E> From<PackFormatError> for PackError<E> {
    fn from(error: PackFormatError) -> Self {
        Self::Format(error)
    }
}

impl<E: fmt::Display> fmt::Display for PackError<E> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Store(error) => write!(f, "the store failed: {error}"),
            Self::Format(error) => write!(f, "the pack could not be written: {error}"),
            Self::Missing { oid } => write!(f, "the pack holds no object {oid}"),
            Self::KindMismatch { oid, expected, actual } => write!(f, "{oid} is a {actual}, not a {expected}"),
            Self::Object { oid, error } => write!(f, "{oid} cannot be read: {error}"),
            Self::NonUtf8Symlink { oid } => write!(f, "the symlink target {oid} is not UTF-8"),
            Self::InvalidSymlink { oid, error } => write!(f, "the symlink target {oid} is refused: {error}"),
            Self::Tree { tree, error } => write!(f, "the tree {} cannot be written for Git: {error}", tree.digest()),
            Self::Cyclic => f.write_str("a tree or history cites itself"),
            Self::BaseMismatch => f.write_str("an export's base and its Git name must be given together"),
            Self::Unexported { commit } => {
                write!(f, "the parent {} is neither the base nor exported", commit.digest())
            }
            Self::BranchLink { tree, name, head } => {
                write!(f, "the tree {} holds cross-branch link `{name}` from `{head}`", tree.digest())
            }
        }
    }
}

impl<E: Error + 'static> Error for PackError<E> {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Store(error) => Some(error),
            Self::Format(error) => Some(error),
            Self::Object { error, .. } | Self::Tree { error, .. } => Some(error),
            Self::InvalidSymlink { error, .. } => Some(error),
            _ => None,
        }
    }
}
