//! What an actor asks the file capability, and what it is answered (ADR-0032).

use crate::{ByteRange, Namespace};
use aethereal_actor::Bytes;
use aethereal_data::{Bound, FilePath, Plain};

/// Read the whole file at `path` in `namespace`: asked of [`Files`](crate::Files), and answered a [`FileRead`].
#[derive(Debug, PartialEq, Eq, Plain)]
#[kind(name = "aether.files.read_file")]
pub struct ReadFile {
    /// The namespace the file is in.
    #[flag(position)]
    pub namespace: Namespace,
    /// Where it is in the namespace.
    #[flag(position)]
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

/// Read `bytes` of the file at `path` in `namespace` from `offset` on: asked of [`Files`](crate::Files), and answered a
/// [`RangeRead`]. A file larger than the engine's budget for blobs, which a [`ReadFile`] cannot read, is read so in
/// parts that each fit it, one after another, the answer to each saying how many bytes the whole file holds.
#[derive(Debug, PartialEq, Eq, Plain)]
#[kind(name = "aether.files.read_range")]
pub struct ReadRange {
    /// The namespace the file is in.
    #[flag(position)]
    pub namespace: Namespace,
    /// Where it is in the namespace.
    #[flag(position)]
    pub path: FilePath,
    /// Where in the file the range begins.
    #[flag]
    pub offset: u64,
    /// The most bytes of the file it reads: those of the file from `offset` on, cut back to its end.
    #[flag]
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
