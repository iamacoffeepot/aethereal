//! What an actor asks the file capability of a file or directory it does not read, and what it is answered (ADR-0032).

use crate::{Mount, Unlisted, Unread};
use aethereal_actor::WallTime;
use aethereal_data::{FilePath, Plain};

/// Say whether a file is at `path` in `mount`, how many bytes it holds, and when it last changed, without reading
/// it: asked of [`Files`](crate::Files), and answered a [`FileStat`]. A file larger than the engine's budget for blobs,
/// which a [`ReadFile`](crate::ReadFile) cannot read, is stated as any other.
#[derive(Debug, PartialEq, Eq, Plain)]
#[kind(name = "aether.files.stat_file")]
pub struct StatFile {
    /// The mount the file is in.
    pub mount: Mount,
    /// Where it is in the mount.
    pub path: FilePath,
}

/// What became of a [`StatFile`]: what the file is, or why none was found. Each host answers in it the same way.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.files.file_stat")]
pub enum FileStat {
    /// A file is there.
    Found {
        /// How many bytes the whole file holds.
        bytes: u64,
        /// When it last changed, on the wall clock: natively and for a save in a browser always; for an asset or a
        /// module in a browser, when the server says, in a `Last-Modified` it can be read from.
        modified: Option<WallTime>,
    },
    /// No file is at that path, or a directory is, as a read of it is missing.
    Missing,
    /// The host has nowhere to find it.
    Unavailable,
    /// The host could not find what it is, or what is there is neither a file nor a directory, as a pipe is.
    Failed,
}

impl From<Unread> for FileStat {
    fn from(unread: Unread) -> Self {
        match unread {
            Unread::Missing => Self::Missing,
            Unread::Unavailable => Self::Unavailable,
            Unread::Failed => Self::Failed,
        }
    }
}

/// Say how many files and how many bytes are beneath `prefix` in `mount`, or in the whole mount when it names none,
/// however deep, in one fixed-size answer: asked of [`Files`](crate::Files), and answered a [`UsageStat`] (ADR-0032).
///
/// Unlike [`ListEntries`](crate::ListEntries), it returns only totals, so it never allocates an entry list or runs past
/// the engine's `read_limit`, and it counts every regular file stored beneath the prefix, including hidden names and
/// raw cache files that a listing skips.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.files.stat_usage")]
pub struct StatUsage {
    /// The mount to measure: one whose entries are listed, as `Save` and `Cache` are.
    pub mount: Mount,
    /// The directory of the mount to measure beneath: none for the whole mount.
    pub prefix: Option<FilePath>,
}

/// What became of a [`StatUsage`]: the count of files and total bytes beneath its prefix, or why usage was not
/// measured. Each host answers in it the same way.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.files.usage_stat")]
pub enum UsageStat {
    /// The files beneath the prefix, however deep: zero of each in an empty directory.
    Found {
        /// How many files are beneath the prefix.
        files: u64,
        /// How many bytes those files hold in total.
        bytes: u64,
    },
    /// The mount's entries are not listed, as those of `Assets` and `Code` are not. Answered in the turn that asks,
    /// with nothing asked of the mount.
    NotListed,
    /// The mount has no directory yet, or the prefix names none: nothing is there, or a file is.
    Missing,
    /// The host has nowhere to measure it from.
    Unavailable,
    /// The host could not measure it.
    Failed,
}

impl From<Unlisted> for UsageStat {
    fn from(unlisted: Unlisted) -> Self {
        match unlisted {
            Unlisted::NotListed => Self::NotListed,
            Unlisted::Missing => Self::Missing,
            Unlisted::Unavailable => Self::Unavailable,
            Unlisted::Failed => Self::Failed,
        }
    }
}
