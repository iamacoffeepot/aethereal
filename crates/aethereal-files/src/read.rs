//! What an actor asks the file capability, and what it is answered (ADR-0032).

use crate::Mount;
use aethereal_actor::Bytes;
use aethereal_data::{Bound, FilePath, Plain};
use std::ops::Range;

/// Read the whole file at `path` in `mount`: asked of [`Files`](crate::Files), and answered a [`FileRead`].
#[derive(Debug, PartialEq, Eq, Plain)]
#[kind(name = "aether.files.read_file")]
pub struct ReadFile {
    /// The mount the file is in.
    pub mount: Mount,
    /// Where it is in the mount.
    pub path: FilePath,
}

/// What became of a [`ReadFile`]: the file, or why it was not read. Each host answers in it the same way.
#[derive(Bound)]
#[kind(name = "aether.files.file_read")]
pub enum FileRead {
    /// The whole file, as a blob (ADR-0014).
    Read {
        /// The file's bytes.
        bytes: Bytes,
    },
    /// No file is at that path.
    Missing,
    /// The host has nowhere to read it from.
    Unavailable,
    /// The host could not read it, or it was larger than the engine's budget for blobs.
    Failed,
}

/// Read `bytes` of the file at `path` in `mount` from `offset` on: asked of [`Files`](crate::Files), and answered a
/// [`RangeRead`]. A file larger than the engine's budget for blobs, which a [`ReadFile`] cannot read, is read so in
/// parts that each fit it, one after another, the answer to each saying how many bytes the whole file holds.
#[derive(Debug, PartialEq, Eq, Plain)]
#[kind(name = "aether.files.read_range")]
pub struct ReadRange {
    /// The mount the file is in.
    pub mount: Mount,
    /// Where it is in the mount.
    pub path: FilePath,
    /// Where in the file the range begins.
    pub offset: u64,
    /// The most bytes of the file it reads: those of the file from `offset` on, cut back to its end.
    pub bytes: u64,
}

impl ReadRange {
    /// The bytes of the file it asks for.
    #[must_use]
    pub const fn range(&self) -> ByteRange {
        ByteRange { offset: self.offset, bytes: self.bytes }
    }
}

/// What became of a [`ReadRange`]: the bytes it read, or why it was not read. Each host answers in it the same way.
#[derive(Bound)]
#[kind(name = "aether.files.range_read")]
pub enum RangeRead {
    /// The bytes of the range the file holds, as a blob (ADR-0014): none when the range begins at or past its end.
    Read {
        /// The bytes read.
        bytes: Bytes,
        /// How many bytes the whole file holds, so the asker knows where its next part begins and when it is done.
        total_bytes: u64,
    },
    /// No file is at that path.
    Missing,
    /// The host has nowhere to read it from.
    Unavailable,
    /// The host could not read it, or the range asked more bytes than the engine's budget for blobs.
    Failed,
}

/// The bytes of a file a ranged read asks for: `bytes` of them from `offset` on, of which it reads those the file holds
/// (ADR-0032).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
pub struct ByteRange {
    /// Where in the file the range begins.
    pub offset: u64,
    /// The most bytes it holds.
    pub bytes: u64,
}

impl ByteRange {
    /// The bytes of a file of `total_bytes` it reads: from its offset to its end, each cut back to the file's end. One
    /// that begins at or past the end reads none, so every mount reads a range the same way.
    #[must_use]
    pub fn within(self, total_bytes: u64) -> Range<u64> {
        let start = self.offset.min(total_bytes);
        let end = self.offset.saturating_add(self.bytes).min(total_bytes);

        start..end
    }

    /// What it reads of `file`, a whole file a mount holds in memory: the bytes of it [`Self::within`] names, copied,
    /// and how many the whole file holds.
    #[must_use]
    pub fn part_of(self, file: &[u8]) -> Part {
        let total_bytes = u64::try_from(file.len()).unwrap_or(u64::MAX);
        let within = self.within(total_bytes);
        // Each end is at most the file's length, so it is an index into it.
        let (start, end) = (usize::try_from(within.start).unwrap_or(0), usize::try_from(within.end).unwrap_or(0));

        Part { bytes: file[start..end].to_vec(), total_bytes }
    }

    /// Whether it asks more than `most_bytes`, which a mount refuses before reading, as it refuses a whole file larger
    /// than the engine's budget for blobs, whatever the file holds of it.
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

/// Why a file was not read, or not stated.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unread {
    /// No file is at that path.
    Missing,
    /// The mount has nowhere to read it from.
    Unavailable,
    /// The mount could not read it.
    Failed,
}

impl From<Unread> for FileRead {
    fn from(unread: Unread) -> Self {
        match unread {
            Unread::Missing => Self::Missing,
            Unread::Unavailable => Self::Unavailable,
            Unread::Failed => Self::Failed,
        }
    }
}

impl From<Unread> for RangeRead {
    fn from(unread: Unread) -> Self {
        match unread {
            Unread::Missing => Self::Missing,
            Unread::Unavailable => Self::Unavailable,
            Unread::Failed => Self::Failed,
        }
    }
}
