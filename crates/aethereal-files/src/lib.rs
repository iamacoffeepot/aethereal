//! The file capability (ADR-0032, ADR-0039, ADR-0054): one root, [`Files`], that reads, states, writes, removes, and
//! lists files for every other actor, in mounts, by path.
//!
//! An actor asks it with a [`ReadFile`] and is answered a [`FileRead`] once the read is done, with a [`ReadRange`] and
//! is answered a [`RangeRead`], with a [`StatFile`] and is answered a [`FileStat`], with a [`WriteFile`] and is
//! answered a [`FileWritten`], with a [`RemoveFile`] and is answered a [`FileRemoved`], with a [`ListFiles`] and is
//! answered a [`FilesListed`], with a [`ListEntries`] and is answered an [`EntriesListed`], a [`FileEntry`] for each
//! file written beneath a prefix, or with a [`StatUsage`] and is answered a [`UsageStat`] with the file count and total
//! bytes beneath a prefix. A file written in parts is opened with an [`OpenStaged`], answered a [`Staged`]
//! beneath the root, which is asked each [`WritePart`] and a [`CommitStaged`], or sent a [`DiscardStaged`].
//!
//! Each names a set of files by a [`Mount`], a kind and a target of it. An actor that speaks [`FileMount`] serves a
//! kind of mount once it is registered with a [`RegisterMount`], and `Files` asks it what is asked of those mounts; a
//! mount no actor is registered for is unavailable. An actor that knows a kind of mount only by name, as an agent does,
//! finds the kinds with a [`ListMounts`] and names a mount of one with a [`ResolveMount`]. Every host serves four, [`Assets`], [`Save`], [`Code`], and
//! [`Cache`], from an actor in its own crate, which reads directories natively, and fetches relative to the page and
//! the origin private file system in a browser. It bootstraps the root with them in its config ([`FilesConfig::new`]),
//! so they are served from the root's first turn on. [`MemoryMount`] serves any kind of mount from memory, on every
//! host.

mod files;
mod list;
mod manifest;
mod memory;
mod mount;
mod protocol;
mod read;
mod remove;
mod staged;
mod staging;
mod stat;
#[cfg(feature = "tools")]
mod tool;
mod write;

pub use files::{Files, FilesConfig};
pub use list::{EntriesListed, FileEntry, FilesListed, ListEntries, ListFiles, Unlisted};
pub use manifest::Manifest;
pub use memory::{MemoryFile, MemoryMount, MemoryMountConfig};
pub use mount::{Assets, Cache, Code, MOUNT_PARAMS_BYTES, Mount, MountCapabilities, MountDecodeError, MountInfo, Save};
pub use protocol::{
    FileMount, ListMounts, MountCommitStaged, MountDiscardStaged, MountOpenStaged, MountRegistered, MountResolved,
    MountUnregistered, MountWriteStaged, MountsListed, RegisterMount, ResolveMount, UnregisterMount,
};
pub use read::{ByteRange, FileRead, Part, RangeRead, ReadFile, ReadRange, Unread};
pub use remove::{FileRemoved, RemoveFile, Unremoved};
pub use staged::Staged;
pub use staging::{CommitStaged, DiscardStaged, OpenStaged, StagedOpened, WritePart};
pub use stat::{FileStat, StatFile, StatUsage, UsageStat};
#[cfg(feature = "tools")]
pub use tool::{
    FileContents, FileEncoding, FileWrittenOutput, HostReader, ListMountsTool, ListMountsToolConfig, MountInput,
    MountListOutput, MountListing, ReadFileInput, ReadTool, ReadToolConfig, WriteContent, WriteFileInput, WriteTool,
    WriteToolConfig,
};
pub use write::{FileWritten, Unwritten, WriteFile, Writes};
