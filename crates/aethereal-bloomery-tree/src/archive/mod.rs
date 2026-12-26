//! Pure-Bloomery compressed directory tree snapshots (`TreeArchive`): pack a directory tree into a single
//! self-contained compressed file, unpack it within an explicit byte ceiling, import it bottom-up into a Bloomery store
//! as content-addressed [`Tree`] and [`Blob`] artifacts, or export a [`Tree`] back to a snapshot.

#[cfg(feature = "archive-fs")]
mod fs;
#[cfg(test)]
mod tests;

#[cfg(feature = "archive-fs")]
pub use fs::{default_workspace_filter, materialize_archive, snapshot_directory};

use crate::{
    BlobRead, BlobWrite, BranchLink, LinkTarget, Name, Node, PathError, SymlinkTarget, Tree, TreePath, TreeRead,
    TreeWrite,
};
use aethereal_bloomery_journal::{Blob, Ref};
use aethereal_data::{Budget, DecodeError, EncodeError, Plain, Str, from_bytes, text, to_bytes};
use alloc::collections::BTreeMap;
use alloc::collections::btree_map::Entry;
use alloc::vec::Vec;
use core::error::Error;
use core::fmt;
use miniz_oxide::deflate::compress_to_vec_zlib;
use miniz_oxide::inflate::{TINFLStatus, decompress_to_vec_zlib_with_limit};

/// Eight-byte magic and format version prefix for packed [`TreeArchive`] files.
const MAGIC: &[u8; 8] = b"MTRARCH\x01";

/// Default upper bound on uncompressed archive bytes when unpacking (256 MiB).
pub const DEFAULT_MAX_ARCHIVE_BYTES: usize = 256 << 20;

/// Zlib compression level used by [`pack_archive`].
const COMPRESSION_LEVEL: u8 = 6;

/// How [`export_archive_with_links`] handles [`Node::Link`] entries when building a [`TreeArchive`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ArchiveLinks {
    /// Slim mode (default): preserve [`Node::Link`] metadata without duplicating linked blobs.
    #[default]
    PreserveLinks,
    /// Self-contained mode: materialize each linked tree or blob as regular files inside the archive.
    MaterializeLinks,
}

/// One leaf entry in a [`TreeArchive`]: a regular file, an executable file, a relative symbolic link, or a preserved
/// cross-branch Merkle link.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.tree.archive_entry")]
pub enum ArchiveEntry {
    /// Regular file bytes.
    File(Vec<u8>),
    /// Executable file bytes.
    Executable(Vec<u8>),
    /// Relative symbolic link target.
    Symlink(SymlinkTarget),
    /// Preserved cross-branch Merkle link metadata (slim archive mode).
    Link(BranchLink),
}

/// A flat, self-contained directory tree snapshot keyed by validated [`TreePath`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TreeArchive {
    /// Every file, executable, and symbolic link in the tree, ordered by [`TreePath`].
    pub entries: BTreeMap<TreePath, ArchiveEntry>,
}

impl TreeArchive {
    /// An empty archive with no entries.
    #[must_use]
    pub const fn new() -> Self {
        Self { entries: BTreeMap::new() }
    }

    /// How many leaf entries this archive holds.
    #[must_use]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Whether this archive holds no entries.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

/// Wire representation of [`TreeArchive`] using ADR-0002 byte-ordered [`Str`] keys.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.tree.wire_archive")]
struct WireArchive {
    entries: BTreeMap<Str, ArchiveEntry>,
}

/// Why packing, unpacking, importing, exporting, or materializing a [`TreeArchive`] failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ArchiveError {
    /// The input did not start with the expected magic and version header.
    BadMagic,
    /// Uncompressed bytes exceeded `max_bytes`.
    TooLarge { max_bytes: usize },
    /// Zlib decompression failed.
    Decompress,
    /// ADR-0002 encoding failed.
    Encode(EncodeError),
    /// ADR-0002 decoding failed.
    Decode(DecodeError),
    /// A path in the archive is not a valid [`TreePath`].
    InvalidPath(PathError),
    /// One entry's path names a file where another entry uses that path as a directory prefix.
    PathConflict(TreePath),
    /// Underlying tree/blob store operation failed.
    Store(Str),
    /// Host filesystem operation failed.
    #[cfg(feature = "archive-fs")]
    Io(Str),
}

impl fmt::Display for ArchiveError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::BadMagic => f.write_str("archive header magic or version is unrecognized"),
            Self::TooLarge { max_bytes } => write!(f, "uncompressed archive exceeds limit of {max_bytes} bytes"),
            Self::Decompress => f.write_str("archive zlib stream is corrupt"),
            Self::Encode(error) => write!(f, "archive encode failed: {error}"),
            Self::Decode(error) => write!(f, "archive decode failed: {error}"),
            Self::InvalidPath(error) => write!(f, "archive path is invalid: {error}"),
            Self::PathConflict(path) => write!(f, "archive path conflicts with file/directory entry: {path}"),
            Self::Store(detail) => write!(f, "archive store operation failed: {detail}"),
            #[cfg(feature = "archive-fs")]
            Self::Io(detail) => write!(f, "archive filesystem operation failed: {detail}"),
        }
    }
}

impl Error for ArchiveError {}

/// Packs `archive` into a deterministic, zlib-compressed byte buffer prefixed with its magic header.
///
/// # Errors
///
/// [`ArchiveError::PathConflict`] when a path is both a file and a directory prefix, or [`ArchiveError::Encode`]
/// when serialization fails.
pub fn pack_archive(archive: &TreeArchive) -> Result<Vec<u8>, ArchiveError> {
    validate_no_conflicts(archive)?;
    let wire = WireArchive {
        entries: archive.entries.iter().map(|(path, entry)| (Str::copy_str(path.as_str()), entry.clone())).collect(),
    };
    let encoded = to_bytes(&wire).map_err(ArchiveError::Encode)?;
    let compressed = compress_to_vec_zlib(&encoded, COMPRESSION_LEVEL);
    let mut out = Vec::with_capacity(MAGIC.len() + compressed.len());
    out.extend_from_slice(MAGIC);
    out.extend_from_slice(&compressed);

    Ok(out)
}

/// Unpacks a [`TreeArchive`] from `bytes`, refusing any payload whose uncompressed size exceeds
/// `max_uncompressed_bytes`.
///
/// # Errors
///
/// [`ArchiveError::BadMagic`], [`ArchiveError::TooLarge`], [`ArchiveError::Decompress`], [`ArchiveError::Decode`],
/// [`ArchiveError::InvalidPath`], or [`ArchiveError::PathConflict`].
pub fn unpack_archive(bytes: &[u8], max_uncompressed_bytes: usize) -> Result<TreeArchive, ArchiveError> {
    let Some(payload) = bytes.strip_prefix(MAGIC) else {
        return Err(ArchiveError::BadMagic);
    };
    let inflated = decompress_to_vec_zlib_with_limit(payload, max_uncompressed_bytes).map_err(|error| {
        if error.status == TINFLStatus::HasMoreOutput {
            ArchiveError::TooLarge { max_bytes: max_uncompressed_bytes }
        } else {
            ArchiveError::Decompress
        }
    })?;
    let mut budget = Budget::new(inflated.len().saturating_mul(4).max(65_536));
    let wire: WireArchive = from_bytes(&inflated, &mut budget).map_err(ArchiveError::Decode)?;
    let mut entries = BTreeMap::new();
    for (raw_path, entry) in wire.entries {
        let path = TreePath::from_text(raw_path).map_err(ArchiveError::InvalidPath)?;
        entries.insert(path, entry);
    }
    let archive = TreeArchive { entries };
    validate_no_conflicts(&archive)?;

    Ok(archive)
}

/// Imports every entry of `archive` bottom-up into `store`, returning the root [`Tree`] reference.
///
/// Each file and directory is written once in a single bottom-up pass.
///
/// # Errors
///
/// [`ArchiveError::PathConflict`] when paths collide as file vs directory, or [`ArchiveError::Store`] when `store`
/// returns an error.
pub fn import_archive<S, E>(archive: &TreeArchive, store: &mut S) -> Result<Ref<Tree>, ArchiveError>
where
    S: BlobWrite<Error = E> + TreeWrite<Error = E>,
    E: fmt::Display,
{
    enum TrieNode<'archive> {
        Leaf(&'archive ArchiveEntry),
        Directory(BTreeMap<Name, Self>),
    }

    fn insert_entry<'archive>(
        dir: &mut BTreeMap<Name, TrieNode<'archive>>,
        full_path: &TreePath,
        segments: &[Name],
        entry: &'archive ArchiveEntry,
    ) -> Result<(), ArchiveError> {
        let Some((head, tail)) = segments.split_first() else {
            return Err(ArchiveError::PathConflict(full_path.clone()));
        };
        if tail.is_empty() {
            if dir.contains_key(head) {
                return Err(ArchiveError::PathConflict(full_path.clone()));
            }
            dir.insert(head.clone(), TrieNode::Leaf(entry));
            return Ok(());
        }
        match dir.entry(head.clone()) {
            Entry::Vacant(slot) => {
                let mut child = BTreeMap::new();
                insert_entry(&mut child, full_path, tail, entry)?;
                slot.insert(TrieNode::Directory(child));
                Ok(())
            }
            Entry::Occupied(mut slot) => match slot.get_mut() {
                TrieNode::Directory(child) => insert_entry(child, full_path, tail, entry),
                TrieNode::Leaf(_) => Err(ArchiveError::PathConflict(full_path.clone())),
            },
        }
    }

    fn flush_dir<S, E>(dir: &BTreeMap<Name, TrieNode<'_>>, store: &mut S) -> Result<Ref<Tree>, ArchiveError>
    where
        S: BlobWrite<Error = E> + TreeWrite<Error = E>,
        E: fmt::Display,
    {
        let mut entries = BTreeMap::new();
        for (name, node) in dir {
            let tree_node = match node {
                TrieNode::Leaf(ArchiveEntry::File(bytes)) => {
                    let blob = store
                        .write_blob(&Blob(bytes.clone()))
                        .map_err(|error| ArchiveError::Store(text!("{error}")))?;
                    Node::File(blob)
                }
                TrieNode::Leaf(ArchiveEntry::Executable(bytes)) => {
                    let blob = store
                        .write_blob(&Blob(bytes.clone()))
                        .map_err(|error| ArchiveError::Store(text!("{error}")))?;
                    Node::Executable(blob)
                }
                TrieNode::Leaf(ArchiveEntry::Symlink(target)) => Node::Symlink(target.clone()),
                TrieNode::Leaf(ArchiveEntry::Link(link)) => Node::Link(link.clone()),
                TrieNode::Directory(child) => Node::Directory(flush_dir(child, store)?),
            };
            entries.insert(name.clone(), tree_node);
        }

        store.write_tree(&Tree::new(entries)).map_err(|error| ArchiveError::Store(text!("{error}")))
    }

    let mut root = BTreeMap::new();
    for (path, entry) in &archive.entries {
        let segments: Vec<Name> = path.names().collect();
        insert_entry(&mut root, path, &segments, entry)?;
    }

    flush_dir(&root, store)
}

/// Exports the tree rooted at `root` in `store` into a flat [`TreeArchive`] using the default slim link policy
/// ([`ArchiveLinks::PreserveLinks`]).
///
/// # Errors
///
/// [`ArchiveError::Store`] when `store` misses a cited tree or blob, or [`ArchiveError::InvalidPath`] if joining a
/// nested path exceeds [`TreePath`]'s length limit.
pub fn export_archive<S, E>(store: &S, root: Ref<Tree>) -> Result<TreeArchive, ArchiveError>
where
    S: BlobRead<Error = E> + TreeRead<Error = E>,
    E: fmt::Display,
{
    export_archive_with_links(store, root, ArchiveLinks::PreserveLinks)
}

/// Exports the tree rooted at `root` in `store` into a flat [`TreeArchive`], handling [`Node::Link`] entries
/// according to `links` (slim link preservation vs. self-contained blob materialization).
///
/// # Errors
///
/// [`ArchiveError::Store`] when `store` misses a cited tree or blob, or [`ArchiveError::InvalidPath`] if joining a
/// nested path exceeds [`TreePath`]'s length limit.
pub fn export_archive_with_links<S, E>(
    store: &S,
    root: Ref<Tree>,
    links: ArchiveLinks,
) -> Result<TreeArchive, ArchiveError>
where
    S: BlobRead<Error = E> + TreeRead<Error = E>,
    E: fmt::Display,
{
    fn walk<S, E>(
        store: &S,
        tree_ref: Ref<Tree>,
        prefix: Option<&TreePath>,
        links: ArchiveLinks,
        entries: &mut BTreeMap<TreePath, ArchiveEntry>,
    ) -> Result<(), ArchiveError>
    where
        S: BlobRead<Error = E> + TreeRead<Error = E>,
        E: fmt::Display,
    {
        let tree = store.read_tree(tree_ref).map_err(|error| ArchiveError::Store(text!("{error}")))?;
        for (name, node) in &tree.entries {
            let path = match prefix {
                None => TreePath::from_name(name.clone()),
                Some(base) => base.join(name).map_err(ArchiveError::InvalidPath)?,
            };
            match node {
                Node::File(blob) => {
                    let data = store.read_blob(*blob).map_err(|error| ArchiveError::Store(text!("{error}")))?;
                    entries.insert(path, ArchiveEntry::File(data.0));
                }
                Node::Executable(blob) => {
                    let data = store.read_blob(*blob).map_err(|error| ArchiveError::Store(text!("{error}")))?;
                    entries.insert(path, ArchiveEntry::Executable(data.0));
                }
                Node::Symlink(target) => {
                    entries.insert(path, ArchiveEntry::Symlink(target.clone()));
                }
                Node::Directory(child) => {
                    walk(store, *child, Some(&path), links, entries)?;
                }
                Node::Link(link) => match links {
                    ArchiveLinks::PreserveLinks => {
                        entries.insert(path, ArchiveEntry::Link(link.clone()));
                    }
                    ArchiveLinks::MaterializeLinks => match link.target {
                        LinkTarget::Tree(child) => {
                            walk(store, child, Some(&path), links, entries)?;
                        }
                        LinkTarget::Blob(blob) => {
                            let data = store.read_blob(blob).map_err(|error| ArchiveError::Store(text!("{error}")))?;
                            entries.insert(path, ArchiveEntry::File(data.0));
                        }
                    },
                },
            }
        }
        Ok(())
    }

    let mut entries = BTreeMap::new();
    walk(store, root, None, links, &mut entries)?;

    Ok(TreeArchive { entries })
}

/// Checks that no path in `archive` is both a leaf entry and a directory prefix of another entry.
fn validate_no_conflicts(archive: &TreeArchive) -> Result<(), ArchiveError> {
    let mut previous: Option<&TreePath> = None;
    for path in archive.entries.keys() {
        if let Some(prev) = previous
            && path.starts_with(prev)
        {
            return Err(ArchiveError::PathConflict(path.clone()));
        }
        previous = Some(path);
    }

    Ok(())
}
