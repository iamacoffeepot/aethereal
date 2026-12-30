//! The file capability (ADR-0032, ADR-0039, ADR-0054): one root, [`Files`], that reads, states, writes, removes, and
//! lists files for every other actor, in named namespaces, by path.
//!
//! An actor asks it with a [`ReadFile`] and is answered a [`FileRead`] once the read is done, with a [`ReadRange`] and
//! is answered a [`RangeRead`], with a [`StatFile`] and is answered a [`FileStat`], with a [`WriteFile`] and is
//! answered a [`FileWritten`], with a [`RemoveFile`] and is answered a [`FileRemoved`], with a [`ListFiles`] and is
//! answered a [`FilesListed`], or with a [`ListEntries`] and is answered an [`EntriesListed`], a [`FileEntry`] for each
//! file written beneath a prefix. A file written in parts is opened with an [`OpenStaged`], answered a [`Staged`]
//! beneath the root, which is asked each [`WritePart`] and a [`CommitStaged`], or sent a [`DiscardStaged`].
//!
//! A set of files is named by a [`Mount`], a kind and a target of it, of which each namespace is one. An actor that
//! speaks [`FileMount`] serves a kind of mount once it is registered with a [`RegisterMount`], and `Files` asks it what
//! is asked of those mounts. Each host's crate has one that serves every namespace, from a directory for each natively,
//! and from fetches relative to the page and the origin private file system in a browser, and bootstraps the root with
//! it in its config ([`FilesConfig::mounting`]), so a namespace is served from the root's first turn on.
//!
//! A namespace no actor is registered for is read and written by a job only this crate can make, through the
//! [`Storage`] a host may serve its jobs (ADR-0034), which no host does: it stays for the fakes in tests, until they
//! are mounts.

mod backing;
mod erase;
mod files;
mod inspect;
mod list;
mod load;
mod load_range;
mod manifest;
mod mount;
mod protocol;
mod read;
mod remove;
mod save;
mod scan;
mod scan_entries;
mod stage;
mod staged;
mod staging;
mod stat;
mod storage;
#[cfg(feature = "tools")]
mod tool;
mod write;

pub use files::{Files, FilesConfig};
pub use list::{EntriesListed, FileEntry, FilesListed, ListEntries, ListFiles};
pub use manifest::Manifest;
pub use mount::{Assets, Cache, Code, Mount, MountCapabilities, MountDecodeError, MountInfo, Save};
pub use protocol::{
    FileMount, ListMounts, MountCommitStaged, MountDiscardStaged, MountList, MountListEntries, MountOpenStaged,
    MountRead, MountReadRange, MountRegistered, MountRemove, MountStat, MountUnregistered, MountWrite,
    MountWriteStaged, MountsListed, RegisterMount, UnregisterMount,
};
pub use read::{FileRead, RangeRead, ReadFile, ReadRange};
pub use remove::{FileRemoved, RemoveFile};
pub use staged::Staged;
pub use staging::{CommitStaged, DiscardStaged, OpenStaged, OpenStagedMount, StagedOpened, WritePart};
pub use stat::{FileStat, StatFile};
pub use storage::{
    ByteRange, Listing, ListingEntries, Namespace, Part, Read, ReadPart, Reading, ReadingPart, Removing, Stat, Stating,
    Storage, Unlisted, Unread, Unremoved, Unwritten, Writing,
};
#[cfg(feature = "tools")]
pub use tool::{Calling, FileContents, ReadTool, ReadToolConfig, TextFile, WriteTool, WriteToolConfig};
pub use write::{FileWritten, WriteFile, Writes};
