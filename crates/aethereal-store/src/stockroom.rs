//! The host's stockroom, where the store's bytes and records are kept: a service the host serves its jobs (ADR-0034,
//! ADR-0039).

use crate::{DropName, PlacedModule, StoreHash};
use std::future::Future;
use std::pin::Pin;

/// A file copied into the stockroom.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Copied {
    /// The hash of its bytes, which names its entry.
    pub hash: StoreHash,
    /// How many bytes it holds.
    pub bytes: u64,
}

/// Why a file was not copied in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Uncopied {
    /// Nothing is at the path.
    Missing,
    /// What is at the path is not a regular file.
    NotAFile,
    /// The file holds more bytes than it may.
    TooLarge,
    /// The host could not read it or write its copy.
    Failed,
}

/// The record of one entry, as the store wrote it: the stockroom keeps its bytes beside the entry's and never reads
/// them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecordFile {
    /// The entry it records.
    pub hash: StoreHash,
    /// What the store wrote.
    pub bytes: Vec<u8>,
}

/// The names file, as the stockroom found it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NamesFile {
    /// None was ever written.
    Absent,
    /// What the store last wrote.
    Read(Vec<u8>),
}

/// Everything the stockroom keeps but the bytes of its entries, as it is found when the store begins.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Shelf {
    /// The record of each entry whose bytes are kept beside it, in no order.
    pub records: Vec<RecordFile>,
    /// The names file.
    pub names: NamesFile,
}

/// The host could not do what was asked of the stockroom.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Unkept;

/// A copy into the stockroom, as it does it.
pub type Copying<'a> = Pin<Box<dyn Future<Output = Result<Copied, Uncopied>> + 'a>>;
/// A count of what the stockroom keeps, as it does it.
pub type Recounting<'a> = Pin<Box<dyn Future<Output = Result<Shelf, Unkept>> + 'a>>;
/// A write or a removal in the stockroom, as it does it.
pub type Keeping<'a> = Pin<Box<dyn Future<Output = Result<(), Unkept>> + 'a>>;
/// A launch copy or a launch's `Code`, as the stockroom makes it: its absolute path once made.
pub type Launching<'a> = Pin<Box<dyn Future<Output = Result<String, Unkept>> + 'a>>;

/// The host's stockroom, where the store keeps each entry's bytes, its record, and the names file (ADR-0039), the
/// launch copies it hands out to run, and each launch's `Code` (ADR-0040): a directory natively. A host serves it into
/// the services its runners hand every job (ADR-0034); a browser serves none, and bootstraps no store.
///
/// Nothing it does blocks the thread that polls it: a host whose disk blocks works on threads of its own, and wakes
/// what it was asked once it is done. The store asks one thing of it at a time, so what it is asked is done in order.
pub trait Stockroom: Send + Sync {
    /// Copies the file at `path` in, hashing it as it copies: only a regular file of at most `most_bytes`. A copy of
    /// bytes already kept is let go, and the entry kept.
    fn copy(&self, path: String, most_bytes: u64) -> Copying<'_>;

    /// Copies the file named `file` in the drop box of the session numbered `session` in, as [`copy`](Self::copy)
    /// does, never following a link: what is at that name is copied only when it is itself a regular file
    /// (ADR-0057). A file a session writes in its box is the session's to name, so nothing it names reaches another
    /// file of the host's.
    fn copy_dropped(&self, session: u32, file: DropName, most_bytes: u64) -> Copying<'_>;

    /// Makes the drop box of the session numbered `session`, when it is not there yet, and answers its absolute path,
    /// which the session's container is given as [`DROP_BOX`](crate::DROP_BOX).
    fn drop_box(&self, session: u32) -> Launching<'_>;

    /// Reads every record and the names file. On the way it removes what a check-in or a write cut short left: an
    /// entry without its record, a record without its entry, and a copy or a write never finished; and every launch
    /// copy and every launch's `Code`, as nothing the store began before runs from one.
    fn count(&self) -> Recounting<'_>;

    /// Writes each of `records` and then the names file, each whole: each is written beside itself and renamed over
    /// what it replaces, so a crash leaves the old or the new.
    fn write(&self, records: Vec<RecordFile>, names: Vec<u8>) -> Keeping<'_>;

    /// Removes the entries `hashes` name, their bytes and their records. One already gone is not missed.
    fn prune(&self, hashes: Vec<StoreHash>) -> Keeping<'_>;

    /// Copies the entry `hash` to the launch copy named `copy`, marked executable where the host marks files so, and
    /// answers its absolute path. `copy` is one plain file name, which the store makes unique among the launch copies
    /// it has not removed; a file already of that name, which a removal missed, is replaced.
    fn launch(&self, hash: StoreHash, copy: String) -> Launching<'_>;

    /// Makes the `Code` of the launch numbered `launch`, empty, replacing whatever a removal missed there, and answers
    /// its absolute path.
    fn open_code(&self, launch: u64) -> Launching<'_>;

    /// Copies each of `modules`' entries to its path in the `Code` of the launch numbered `launch`, checking that its
    /// bytes still hash to it, and making the directories its path names. Each is written beside its path and renamed
    /// over it once whole, so a reader finds the old file or the new. A path is a `FilePath`, so none climbs out of
    /// that `Code`.
    fn place(&self, launch: u64, modules: Vec<PlacedModule>) -> Keeping<'_>;

    /// Removes the launch copies `copies` name, and the `Code` of each launch `codes` numbers, with all it holds. One
    /// already gone, or never made, is not missed.
    fn unlaunch(&self, copies: Vec<String>, codes: Vec<u64>) -> Keeping<'_>;
}
