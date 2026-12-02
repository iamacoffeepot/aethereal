//! What an actor asks the file capability to remove, and what it is answered (ADR-0032).

use crate::Namespace;
use aethereal_data::{FilePath, Plain};

/// Remove the file at `path` in `namespace`: asked of [`Files`](crate::Files), and answered a [`FileRemoved`]. It
/// lands in its place among the file's writes, in the order they were asked (ADR-0039).
#[derive(Debug, PartialEq, Eq, Plain)]
#[kind(name = "aether.files.remove_file")]
pub struct RemoveFile {
    /// The namespace the file is in.
    pub namespace: Namespace,
    /// Where it is in the namespace.
    pub path: FilePath,
}

/// What became of a [`RemoveFile`]: removed, or why not. Each host answers in it the same way.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.files.file_removed")]
pub enum FileRemoved {
    /// The file is removed: a read of it is missing from then on.
    Removed,
    /// No file is at that path, so nothing was removed.
    Missing,
    /// The namespace is not written, as `Assets` is not. Answered in the turn that asks, with no job run.
    ReadOnly,
    /// The host has nowhere to remove it from.
    Unavailable,
    /// The host could not remove it.
    Failed,
}
