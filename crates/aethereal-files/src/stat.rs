//! What an actor asks the file capability of a file it does not read, and what it is answered (ADR-0032).

use crate::{Mount, Unread};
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
