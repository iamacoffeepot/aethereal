//! What an actor asks to write a file in parts, and what it is answered (ADR-0039).

use crate::{Mount, Namespace, Staged};
use aethereal_actor::{ActorRef, Bytes};
use aethereal_data::{Bound, FilePath, Plain};

/// Open a staged write of the file at `path` in `namespace`: asked of [`Files`](crate::Files), and answered a
/// [`StagedOpened`]. Its parts are written to the [`Staged`] it is answered, and land as the whole file once it is
/// committed.
#[derive(Debug, PartialEq, Eq, Plain)]
#[kind(name = "aether.files.open_staged")]
pub struct OpenStaged {
    /// The namespace the file is in.
    pub namespace: Namespace,
    /// Where it is in the namespace.
    pub path: FilePath,
}

/// Open a staged write of the file at `path` in `mount`: asked of [`Files`](crate::Files), as an [`OpenStaged`] is, and
/// answered a [`StagedOpened`].
#[derive(Debug, PartialEq, Eq, Plain)]
#[kind(name = "aether.files.open_staged_mount")]
pub struct OpenStagedMount {
    /// The mount the file is in.
    pub mount: Mount,
    /// Where it is in the mount.
    pub path: FilePath,
}

/// What became of an [`OpenStaged`] or an [`OpenStagedMount`]: a staged write open, or why not. Each host answers in it
/// the same way.
#[derive(Debug, PartialEq, Eq, Bound)]
#[kind(name = "aether.files.staged_opened")]
pub enum StagedOpened {
    /// The staged write is open: its parts are written to `staged`, and holding it is what lets an actor write,
    /// commit, or discard it.
    Opened {
        /// The staged write.
        staged: ActorRef<Staged>,
    },
    /// The namespace or the mount is not written, as `Assets` is not. Answered with nothing run.
    ReadOnly,
    /// The host has nowhere to write it.
    Unavailable,
    /// The host could not open it.
    Failed,
}

/// Write `bytes` after the parts written before them: asked of a [`Staged`], and answered a
/// [`FileWritten`](crate::FileWritten), `Written` once they are in the staged write. Each part is a blob within the
/// engine's budget for blobs (ADR-0042), so a file larger than the budget is written in parts that each fit it.
#[derive(Debug, PartialEq, Eq, Bound)]
#[kind(name = "aether.files.write_part")]
pub struct WritePart {
    /// What is written, in a blob.
    pub bytes: Bytes,
}

/// Land the parts written as the whole file, once each asked before is written: asked of a [`Staged`], and answered a
/// [`FileWritten`](crate::FileWritten). The staged write then ends.
#[derive(Debug, Default, PartialEq, Eq, Plain)]
#[kind(name = "aether.files.commit_staged")]
pub struct CommitStaged;

/// Let go of the parts written, the file left as it was: sent to a [`Staged`], asking for nothing, so an actor may
/// send it as it closes. Each part and commit asked but not yet run is answered `Failed`, and the staged write then
/// ends. Once a commit has begun, it changes nothing.
#[derive(Debug, Default, PartialEq, Eq, Plain)]
#[kind(name = "aether.files.discard_staged")]
pub struct DiscardStaged;
