//! What an actor that serves a mount speaks, and how it is registered with the file capability (ADR-0032).

use crate::{
    Assets, ByteRange, Cache, Code, EntriesListed, FileRead, FileRemoved, FileStat, FileWritten, FilesListed, Mount,
    MountCapabilities, MountInfo, Namespace, RangeRead, Save, Writes,
};
use aethereal_actor::{Bytes, ProtocolRef, protocol};
use aethereal_data::{Bound, FilePath, Kind, KindKey, KindName, Plain, SchemaNodes};

/// What an actor that serves a kind of mount speaks: [`Files`](crate::Files) asks it each request of a mount of a kind
/// it is registered for, and it answers with what became of the file (ADR-0032).
///
/// `Files` checks what the mount allows and asks one change of a file at a time, so the actor does neither. A change it
/// never answers holds back the changes of its file asked after it.
#[protocol(
    MountRead(answers = FileRead),
    MountReadRange(answers = RangeRead),
    MountStat(answers = FileStat),
    MountWrite(answers = FileWritten),
    MountRemove(answers = FileRemoved),
    MountList(answers = FilesListed),
    MountListEntries(answers = EntriesListed),
    MountOpenStaged(answers = FileWritten),
    MountWriteStaged(answers = FileWritten),
    MountCommitStaged(answers = FileWritten),
    MountDiscardStaged(answers = FileWritten)
)]
pub struct FileMount;

/// Read the whole file at `path` in `mount`: asked of [`Files`](crate::Files), as a [`ReadFile`](crate::ReadFile) is.
#[derive(Debug, PartialEq, Eq, Plain)]
#[kind(name = "aether.files.mount_read")]
pub struct MountRead {
    /// The mount the file is in.
    pub mount: Mount,
    /// Where it is in the mount.
    pub path: FilePath,
}

/// Read the bytes of `range` of the file at `path` in `mount`: asked of [`Files`](crate::Files), as a
/// [`ReadRange`](crate::ReadRange) is.
#[derive(Debug, PartialEq, Eq, Plain)]
#[kind(name = "aether.files.mount_read_range")]
pub struct MountReadRange {
    /// The mount the file is in.
    pub mount: Mount,
    /// Where it is in the mount.
    pub path: FilePath,
    /// The bytes of the file to read, cut back to its end ([`ByteRange::within`]).
    pub range: ByteRange,
}

/// Say what the file at `path` in `mount` is, without reading it: asked of [`Files`](crate::Files), as a
/// [`StatFile`](crate::StatFile) is.
#[derive(Debug, PartialEq, Eq, Plain)]
#[kind(name = "aether.files.mount_stat")]
pub struct MountStat {
    /// The mount the file is in.
    pub mount: Mount,
    /// Where it is in the mount.
    pub path: FilePath,
}

/// Write `bytes` to the file at `path` in `mount`, as `how` says: asked of [`Files`](crate::Files), as a
/// [`WriteFile`](crate::WriteFile) is.
#[derive(Debug, PartialEq, Eq, Bound)]
#[kind(name = "aether.files.mount_write")]
pub struct MountWrite {
    /// The mount the file is in.
    pub mount: Mount,
    /// Where it is in the mount.
    pub path: FilePath,
    /// What is written, in a blob (ADR-0042).
    pub bytes: Bytes,
    /// How the write lands.
    pub how: Writes,
}

/// Remove the file at `path` in `mount`: asked of [`Files`](crate::Files), as a [`RemoveFile`](crate::RemoveFile) is.
#[derive(Debug, PartialEq, Eq, Plain)]
#[kind(name = "aether.files.mount_remove")]
pub struct MountRemove {
    /// The mount the file is in.
    pub mount: Mount,
    /// Where it is in the mount.
    pub path: FilePath,
}

/// List the paths of the files of `mount`: asked of [`Files`](crate::Files), as a [`ListFiles`](crate::ListFiles) is.
/// What serves a namespace's mount lists what the namespace's listing holds ([`Namespace::listing`]).
///
/// [`Namespace::listing`]: crate::Namespace::listing
#[derive(Debug, PartialEq, Eq, Plain)]
#[kind(name = "aether.files.mount_list")]
pub struct MountList {
    /// The mount to list.
    pub mount: Mount,
}

/// List every file of `mount` beneath `prefix`, or all of them with none, however deep: asked of
/// [`Files`](crate::Files), as a [`ListEntries`](crate::ListEntries) is.
#[derive(Debug, PartialEq, Eq, Plain)]
#[kind(name = "aether.files.mount_list_entries")]
pub struct MountListEntries {
    /// The mount to list.
    pub mount: Mount,
    /// The directory of the mount to list beneath: none for the whole mount.
    pub prefix: Option<FilePath>,
}

/// Open the staged write `number` of the file at `path` in `mount`: asked of a mount's actor alone, by
/// [`Files`](crate::Files) for whoever asked it an [`OpenStagedMount`](crate::OpenStagedMount). `Files` never gives a
/// number twice.
#[derive(Debug, PartialEq, Eq, Plain)]
#[kind(name = "aether.files.mount_open_staged")]
pub struct MountOpenStaged {
    /// What names the staged write from here on.
    pub number: u64,
    /// The mount the file is in.
    pub mount: Mount,
    /// Where it is in the mount.
    pub path: FilePath,
}

/// Write `bytes` after the parts the staged write `number` holds, where no reader sees them.
#[derive(Debug, PartialEq, Eq, Bound)]
#[kind(name = "aether.files.mount_write_staged")]
pub struct MountWriteStaged {
    /// The staged write.
    pub number: u64,
    /// What is written, in a blob.
    pub bytes: Bytes,
}

/// Land the parts the staged write `number` holds as the whole file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.files.mount_commit_staged")]
pub struct MountCommitStaged {
    /// The staged write.
    pub number: u64,
}

/// Let go of the parts the staged write `number` holds, the file left as it was.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.files.mount_discard_staged")]
pub struct MountDiscardStaged {
    /// The staged write.
    pub number: u64,
}

/// Serve every mount of the kind `kind` through `handler`: asked of [`Files`](crate::Files), and answered a
/// [`MountRegistered`]. `Files` watches `handler`, and stops serving the kind once it ends.
#[derive(Debug, Bound)]
#[kind(name = "aether.files.register_mount")]
pub struct RegisterMount {
    /// The key of the kind, which a [`Mount`] of it carries.
    pub kind: KindKey,
    /// The kind's name.
    pub name: KindName,
    /// The schema of a target of the kind.
    pub schema: SchemaNodes,
    /// What its mounts allow.
    pub capabilities: MountCapabilities,
    /// The actor each request of its mounts is asked of.
    pub handler: ProtocolRef<FileMount>,
}

impl RegisterMount {
    /// Serve every mount of the kind `T` through `handler`, allowing `capabilities`.
    #[must_use]
    pub fn of<T: Kind>(capabilities: MountCapabilities, handler: ProtocolRef<FileMount>) -> Self {
        let MountInfo { kind, name, schema, capabilities } = MountInfo::of::<T>(capabilities);

        Self { kind, name, schema, capabilities, handler }
    }

    /// Serve the mount of every namespace through `handler`, each allowing what its namespace does: what a host gives
    /// the capability as it begins it ([`FilesConfig::mounting`](crate::FilesConfig::mounting)).
    #[must_use]
    pub fn namespaces(handler: ProtocolRef<FileMount>) -> Vec<Self> {
        vec![
            Self::of::<Assets>(MountCapabilities::of(Namespace::Assets), handler),
            Self::of::<Save>(MountCapabilities::of(Namespace::Save), handler),
            Self::of::<Code>(MountCapabilities::of(Namespace::Code), handler),
            Self::of::<Cache>(MountCapabilities::of(Namespace::Cache), handler),
        ]
    }
}

/// What became of a [`RegisterMount`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.files.mount_registered")]
pub enum MountRegistered {
    /// The kind's mounts are served through the handler.
    Registered,
    /// The kind is served already, and is served as it was.
    AlreadyRegistered,
}

/// Stop serving the mounts of the kind `kind`, which `handler` serves: asked of [`Files`](crate::Files), and answered a
/// [`MountUnregistered`]. What was asked of the handler is still answered by it, a staged write open runs on to its end,
/// and each change waiting behind another of its file is answered `Unavailable`.
#[derive(Debug, Bound)]
#[kind(name = "aether.files.unregister_mount")]
pub struct UnregisterMount {
    /// The key of the kind.
    pub kind: KindKey,
    /// The actor it was registered with.
    pub handler: ProtocolRef<FileMount>,
}

/// What became of an [`UnregisterMount`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.files.mount_unregistered")]
pub enum MountUnregistered {
    /// The kind's mounts are no longer served.
    Unregistered,
    /// No handler is registered for the kind.
    NotRegistered,
    /// Another handler serves the kind, and serves it still.
    NotOwner,
}

/// Say which kinds of mount are registered: asked of [`Files`](crate::Files), and answered a [`MountsListed`].
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.files.list_mounts")]
pub struct ListMounts;

/// Each kind of mount registered, in the order of their names. A namespace a [`Storage`](crate::Storage) serves is not
/// among them.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.files.mounts_listed")]
pub struct MountsListed {
    /// The kinds.
    pub mounts: Vec<MountInfo>,
}
