//! What an actor asks the file capability to write, and what it is answered (ADR-0039).

use crate::Mount;
use aethereal_actor::Bytes;
use aethereal_data::{Bound, FilePath, Plain};

/// Write `bytes` to the file at `path` in `mount`, as `how` says: asked of [`Files`](crate::Files), and answered a
/// [`FileWritten`].
#[derive(Debug, PartialEq, Eq, Bound)]
#[kind(name = "aether.files.write_file")]
pub struct WriteFile {
    /// The mount the file is in.
    pub mount: Mount,
    /// Where it is in the mount.
    pub path: FilePath,
    /// What is written, in a blob (ADR-0042).
    pub bytes: Bytes,
    /// How the write lands.
    pub how: Writes,
}

/// How a write lands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.files.writes")]
pub enum Writes {
    /// As the whole file: a reader sees it as it was, or all of it.
    Whole,
    /// After what the file holds, made when missing, and synced before it is answered.
    ///
    /// An append is not all or nothing: a crash can leave a cut-off tail, so whoever appends frames what it writes
    /// and reads back only whole frames. Appends to one file land in the order they were asked, as every write of one
    /// file does.
    Append,
}

/// What became of a [`WriteFile`]: written, or why not. Each host answers in it the same way.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.files.file_written")]
pub enum FileWritten {
    /// The file is written as asked: whole, or appended to.
    Written,
    /// The mount is not written, as `Assets` is not. Answered in the turn that asks, with nothing asked of the mount.
    ReadOnly,
    /// The host has nowhere to write it.
    Unavailable,
    /// The host could not write it.
    Failed,
}

/// Why a file was not written.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unwritten {
    /// The mount is not written, as `Assets` is not.
    ReadOnly,
    /// The mount has nowhere to write it.
    Unavailable,
    /// The mount could not write it.
    Failed,
}

impl From<Unwritten> for FileWritten {
    fn from(unwritten: Unwritten) -> Self {
        match unwritten {
            Unwritten::ReadOnly => Self::ReadOnly,
            Unwritten::Unavailable => Self::Unavailable,
            Unwritten::Failed => Self::Failed,
        }
    }
}
