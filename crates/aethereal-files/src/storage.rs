//! The host's storage, which the file capability's reads, stats, writes, and listings are done through: a service
//! the host serves its jobs (ADR-0032, ADR-0034, ADR-0039, ADR-0054).

use crate::FileEntry;
use aethereal_actor::{Spares, WallTime};
use aethereal_data::{FilePath, Plain};
use std::future::Future;
use std::ops::Range;
use std::pin::Pin;

/// A namespace of files: a name the engine fixes, never a place (ADR-0032). Where each one's files are is the
/// host's, set by its settings, and an actor never learns it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Plain)]
pub enum Namespace {
    /// The files the program ships with: read, never written.
    Assets,
    /// What the program saves: read and written (ADR-0039).
    Save,
    /// The guest modules the program runs: read, never written, and listed, so they can be found (ADR-0054).
    Code,
    /// What the program caches: read, written, and listed by [`ListEntries`](crate::ListEntries), as `Save` is, but
    /// kept apart from it, so a cache may be evicted, or its directory cleared, without touching a save (ADR-0032).
    Cache,
}

impl Namespace {
    /// Whether its files are written: `Save`'s and `Cache`'s are, and `Assets`' and `Code`'s never.
    #[must_use]
    pub const fn is_written(self) -> bool {
        match self {
            Self::Assets | Self::Code => false,
            Self::Save | Self::Cache => true,
        }
    }

    /// Whether its files are listed by [`ListFiles`](crate::ListFiles): `Code`'s are, so the program's modules can be
    /// found; `Assets`', `Save`'s, and `Cache`'s are not. `Save`'s and `Cache`'s, as namespaces written, are listed by
    /// [`ListEntries`](crate::ListEntries) instead.
    #[must_use]
    pub const fn is_listed(self) -> bool {
        match self {
            Self::Code => true,
            Self::Assets | Self::Save | Self::Cache => false,
        }
    }

    /// Of `paths`, files found in it, the ones its listing holds, sorted and each once: in `Code`, its modules, the
    /// files directly in it whose names end in `.wasm`; in a namespace that is not listed, none. Every host lists
    /// through it, so a namespace lists the same files on each.
    #[must_use]
    pub fn listing(self, paths: impl IntoIterator<Item = FilePath>) -> Vec<FilePath> {
        let mut listed: Vec<FilePath> = paths.into_iter().filter(|path| self.lists(path)).collect();
        listed.sort();
        listed.dedup();

        listed
    }

    /// Whether its listing holds the file at `path`.
    fn lists(self, path: &FilePath) -> bool {
        match self {
            Self::Code => {
                let is_direct = !path.as_str().contains('/');
                // A path is lower case, so its extension is spelled one way.
                let is_module = matches!(path.as_str().rsplit_once('.'), Some((_, "wasm")));

                is_direct && is_module
            }
            Self::Assets | Self::Save | Self::Cache => false,
        }
    }
}

/// Why a file was not read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unread {
    /// No file is at that path.
    Missing,
    /// The host has nowhere to read it from.
    Unavailable,
    /// The host could not read it.
    Failed,
}

/// Why a namespace was not listed, or the files written in it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unlisted {
    /// The namespace is not listed, as `Assets` is not; or, for its entries, it is not written.
    NotListed,
    /// The namespace has nothing to list from: no directory natively, and no manifest in a browser; or, for its
    /// entries, no directory, or none at the prefix asked.
    Missing,
    /// The host has nowhere to list it from.
    Unavailable,
    /// The host could not list it.
    Failed,
}

/// Why a file was not written.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unwritten {
    /// The namespace is not written, as `Assets` is not.
    ReadOnly,
    /// The host has nowhere to write it.
    Unavailable,
    /// The host could not write it.
    Failed,
}

/// Why a file was not removed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unremoved {
    /// No file is at that path.
    Missing,
    /// The namespace is not written, as `Assets` is not.
    ReadOnly,
    /// The host has nowhere to remove it from.
    Unavailable,
    /// The host could not remove it.
    Failed,
}

/// What a read of a file comes to: the file's bytes, or why it was not read, and the buffers it was lent to read into
/// that it did not read into (ADR-0042).
#[derive(Debug)]
pub struct Read {
    /// The file's bytes, in a buffer it was lent when one fit them, or why it was not read.
    pub bytes: Result<Vec<u8>, Unread>,
    /// The buffers it was lent that it did not read into, for the job to give back.
    pub lent: Spares,
}

/// A read of a file, as its storage does it.
pub type Reading<'a> = Pin<Box<dyn Future<Output = Read> + 'a>>;

/// The bytes of a file a ranged read asks for: `bytes` of them from `offset` on, of which it reads those the file holds
/// (ADR-0032).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ByteRange {
    /// Where in the file the range begins.
    pub offset: u64,
    /// The most bytes it holds.
    pub bytes: u64,
}

impl ByteRange {
    /// The bytes of a file of `total_bytes` it reads: from its offset to its end, each cut back to the file's end. One
    /// that begins at or past the end reads none, so every storage reads a range the same way.
    #[must_use]
    pub fn within(self, total_bytes: u64) -> Range<u64> {
        let start = self.offset.min(total_bytes);
        let end = self.offset.saturating_add(self.bytes).min(total_bytes);

        start..end
    }

    /// What it reads of `file`, a whole file a storage holds in memory: the bytes of it [`Self::within`] names, copied,
    /// and how many the whole file holds.
    #[must_use]
    pub fn part_of(self, file: &[u8]) -> Part {
        let total_bytes = u64::try_from(file.len()).unwrap_or(u64::MAX);
        let within = self.within(total_bytes);
        // Each end is at most the file's length, so it is an index into it.
        let (start, end) = (usize::try_from(within.start).unwrap_or(0), usize::try_from(within.end).unwrap_or(0));

        Part { bytes: file[start..end].to_vec(), total_bytes }
    }

    /// Whether it asks more than `most_bytes`, which a storage refuses before reading, as it refuses a whole file
    /// larger than the engine's budget for blobs, whatever the file holds of it.
    #[must_use]
    pub fn is_over(self, most_bytes: usize) -> bool {
        self.bytes > u64::try_from(most_bytes).unwrap_or(u64::MAX)
    }
}

/// What a ranged read of a file read: the bytes of its range the file holds, and how many the whole file holds.
#[derive(Debug, PartialEq, Eq)]
pub struct Part {
    /// The bytes read, none when the range begins at or past the file's end.
    pub bytes: Vec<u8>,
    /// How many bytes the whole file holds.
    pub total_bytes: u64,
}

/// What a ranged read of a file comes to: what it read, or why it was not read, and the buffers it was lent to read
/// into that it did not read into (ADR-0042).
#[derive(Debug)]
pub struct ReadPart {
    /// What it read, in a buffer it was lent when one fit it, or why it was not read.
    pub part: Result<Part, Unread>,
    /// The buffers it was lent that it did not read into, for the job to give back.
    pub lent: Spares,
}

/// A ranged read of a file, as its storage does it.
pub type ReadingPart<'a> = Pin<Box<dyn Future<Output = ReadPart> + 'a>>;

/// What a storage found of a file without reading it: how many bytes it holds, and when it last changed (ADR-0032).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Stat {
    /// How many bytes the whole file holds.
    pub bytes: u64,
    /// When the file last changed, on the wall clock: none when the host does not say, as a server that sends no
    /// `Last-Modified` does not.
    pub modified: Option<WallTime>,
}

/// A stat of a file, as its storage does it: what it found, or why it found no file.
pub type Stating<'a> = Pin<Box<dyn Future<Output = Result<Stat, Unread>> + 'a>>;

/// A listing of a namespace, as its storage does it: the paths of the files its listing holds, or why it was not
/// listed.
pub type Listing<'a> = Pin<Box<dyn Future<Output = Result<Vec<FilePath>, Unlisted>> + 'a>>;

/// A listing of the files written in a namespace beneath a prefix, as its storage does it: each file's entry, sorted
/// by path, or why they were not listed.
pub type ListingEntries<'a> = Pin<Box<dyn Future<Output = Result<Vec<FileEntry>, Unlisted>> + 'a>>;

/// A write of a file, as its storage does it: done, or why it was not written.
pub type Writing<'a> = Pin<Box<dyn Future<Output = Result<(), Unwritten>> + 'a>>;

/// A removal of a file, as its storage does it: done, or why it was not removed.
pub type Removing<'a> = Pin<Box<dyn Future<Output = Result<(), Unremoved>> + 'a>>;

/// The host's storage, which the file capability's reads, ranged reads, stats, writes, removals, and listings are done
/// through
/// (ADR-0032, ADR-0039, ADR-0054): a directory for each namespace natively, and fetches relative to the page and the
/// origin private file system in a browser. A host serves it into the services its runners hand every job (ADR-0034),
/// and a host that serves none leaves every read, stat, write, removal, and listing unavailable.
///
/// A read, a stat, a write, a removal, or a listing never blocks the thread that polls it: a host whose work blocks does it on
/// threads of its own, and wakes each once it is done.
///
/// It need promise no order between two changes of one file, writes, removals, or staged writes: [`Files`](crate::Files)
/// asks it one change of a file at a time, the next once the one before is answered, and holds a file's other changes
/// while a staged write of it is open (ADR-0032, ADR-0039).
pub trait Storage: Send + Sync {
    /// Reads the whole file at `path` in `namespace` into a buffer taken from `lent`, the buffers its job was lent,
    /// with [`Spares::take`] once it knows the file's size, so the file lands in one of them when it fits by the rule
    /// a job's own buffers are handed out by, and in a new one otherwise; and answers with what is left of `lent`
    /// (ADR-0042).
    fn read<'a>(&'a self, namespace: Namespace, path: &'a FilePath, lent: Spares) -> Reading<'a>;

    /// Reads the bytes of `range` the file at `path` in `namespace` holds ([`ByteRange::within`]), and learns how many
    /// the whole file holds, into a buffer taken from `lent` for as many bytes as it reads, as [`Self::read`] does. A
    /// range that begins at or past the file's end reads no bytes and is no failure. A range asking more bytes than the
    /// engine's budget for blobs is refused [`Unread::Failed`] before anything is read ([`ByteRange::is_over`]), so a
    /// file of any size is read in parts that each fit.
    fn read_range<'a>(
        &'a self,
        namespace: Namespace,
        path: &'a FilePath,
        range: ByteRange,
        lent: Spares,
    ) -> ReadingPart<'a>;

    /// Finds how many bytes the file at `path` in `namespace` holds, and when it last changed, without reading it, so a
    /// file of any size is stated. A path with no file at it, or a directory, is [`Unread::Missing`], as a read of it
    /// is, and anything else there that is not a regular file, such as a pipe, is [`Unread::Failed`].
    fn stat<'a>(&'a self, namespace: Namespace, path: &'a FilePath) -> Stating<'a>;

    /// Writes `bytes` as the whole file at `path` in `namespace`, making the directories its path names. A reader
    /// never sees half of it: it sees the file as it was before, or all of `bytes`. A namespace that is not written
    /// is refused [`Unwritten::ReadOnly`].
    fn write<'a>(&'a self, namespace: Namespace, path: &'a FilePath, bytes: Vec<u8>) -> Writing<'a>;

    /// Appends `bytes` after what the file at `path` in `namespace` holds, making it, and the directories its path
    /// names, when it is missing, and syncs it before it answers. It is not all or nothing: a crash can leave part of
    /// `bytes` at the file's end. Two appends to one file asked at once may land in either order. A namespace that is
    /// not written is refused [`Unwritten::ReadOnly`].
    fn append<'a>(&'a self, namespace: Namespace, path: &'a FilePath, bytes: Vec<u8>) -> Writing<'a>;

    /// Removes the file at `path` in `namespace`, so a read of it is [`Unread::Missing`] from then on. A path with no
    /// file at it, or a directory, is [`Unremoved::Missing`], and a namespace that is not written is refused
    /// [`Unremoved::ReadOnly`]. The directories its path names are left as they are.
    fn remove<'a>(&'a self, namespace: Namespace, path: &'a FilePath) -> Removing<'a>;

    /// Opens a staged write of the file at `path` in `namespace`, as `number`, a number [`Files`](crate::Files)
    /// gives no other staged write while this one is open, making the directories its path names (ADR-0039). What its
    /// parts write lands nowhere a reader sees until it is committed: natively, in a sibling of the file; in a
    /// browser, in an origin private file system's writable stream, which keeps what it is written beside the file. A
    /// namespace that is not written is refused [`Unwritten::ReadOnly`].
    fn open_staged<'a>(&'a self, number: u64, namespace: Namespace, path: &'a FilePath) -> Writing<'a>;

    /// Writes `bytes` after what the staged write `number` holds. One that fails leaves the staged write as it stands,
    /// to be discarded. [`Files`](crate::Files) asks it one part of a staged write at a time, the next once the one
    /// before is answered. A staged write that is not open fails.
    fn write_staged(&self, number: u64, bytes: Vec<u8>) -> Writing<'_>;

    /// Lands what the staged write `number` holds as the whole file it was opened for, which a reader sees as it was
    /// or as all of it, and ends the staged write. One that fails ends it too, and leaves the file as it was. A staged
    /// write that is not open fails.
    fn commit_staged(&self, number: u64) -> Writing<'_>;

    /// Ends the staged write `number` and lets go of what it holds, the file it was opened for left as it was. A
    /// staged write that is not open, as one already ended, is discarded already.
    fn discard_staged(&self, number: u64) -> Writing<'_>;

    /// Lists the files of `namespace` its listing holds ([`Namespace::listing`]): natively, of the files directly in
    /// its directory; in a browser, of the paths its [`Manifest`](crate::Manifest) names. A namespace that is not
    /// listed is refused [`Unlisted::NotListed`].
    fn list(&self, namespace: Namespace) -> Listing<'_>;

    /// Lists every regular file in `namespace`, a namespace that is written, beneath the directory `prefix` names, or
    /// beneath its root with none, however deep, each with its path from the namespace's root, its size, and when it was
    /// last written, in [`FileEntry::in_order`]. It walks by [`FileEntry::path_of`], so a hidden name, as a write's or a
    /// staged write's sibling is, and a name no path spells are left out, a hidden directory or one no path spells is not
    /// walked, and neither fails the listing. A file removed while it is walked is left out. A namespace that is not
    /// written is refused [`Unlisted::NotListed`]; one with no directory, or a prefix naming no directory, nothing or a
    /// file, is [`Unlisted::Missing`].
    fn list_entries<'a>(&'a self, namespace: Namespace, prefix: Option<&'a FilePath>) -> ListingEntries<'a>;
}
