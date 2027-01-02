//! What an actor that serves a mount speaks, and how it is registered with the file capability (ADR-0032).

use crate::{
    Assets, Cache, Code, EntriesListed, FileRead, FileRemoved, FileStat, FileWritten, FilesListed, ListEntries,
    ListFiles, Mount, MountCapabilities, MountInfo, RangeRead, ReadFile, ReadRange, RemoveFile, Save, StatFile,
    StatUsage, UsageStat, WriteFile,
};
use aethereal_actor::{Bytes, ProtocolRef, protocol};
use aethereal_data::{Bound, FilePath, Json, Kind, KindKey, KindName, Plain, SchemaNodes, Str};

/// What an actor that serves a kind of mount speaks: [`Files`](crate::Files) asks it each request of a mount of a kind
/// it is registered for, as `Files` was asked it, and it answers with what became of the file (ADR-0032). A staged
/// write, which `Files` keeps, it is asked by number instead (ADR-0039).
///
/// `Files` checks what the mount allows and asks one change of a file at a time, so the actor does neither. A change it
/// never answers holds back the changes of its file asked after it.
#[protocol(
    ReadFile(answers = FileRead),
    ReadRange(answers = RangeRead),
    StatFile(answers = FileStat),
    WriteFile(answers = FileWritten),
    RemoveFile(answers = FileRemoved),
    ListFiles(answers = FilesListed),
    ListEntries(answers = EntriesListed),
    StatUsage(answers = UsageStat),
    MountOpenStaged(answers = FileWritten),
    MountWriteStaged(answers = FileWritten),
    MountCommitStaged(answers = FileWritten),
    MountDiscardStaged(answers = FileWritten)
)]
pub struct FileMount;

/// Open the staged write `number` of the file at `path` in `mount`: asked of a mount's actor alone, by
/// [`Files`](crate::Files) for whoever asked it an [`OpenStaged`](crate::OpenStaged). `Files` never gives a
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

    /// Serve the four mounts every host has, [`Assets`], [`Save`], [`Code`], and [`Cache`], through `handler`, each
    /// allowing what [`MountCapabilities::of`] says: what a host gives the capability as it begins it
    /// ([`FilesConfig::new`](crate::FilesConfig::new)).
    #[must_use]
    pub fn built_in(handler: ProtocolRef<FileMount>) -> Vec<Self> {
        vec![
            Self::of::<Assets>(MountCapabilities::READ_ONLY, handler),
            Self::of::<Save>(MountCapabilities::WRITTEN, handler),
            Self::of::<Code>(MountCapabilities::LISTED, handler),
            Self::of::<Cache>(MountCapabilities::WRITTEN, handler),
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

/// Each kind of mount registered, in the order of their names.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.files.mounts_listed")]
pub struct MountsListed {
    /// The kinds.
    pub mounts: Vec<MountInfo>,
}

/// Name the mount of the kind `kind` whose target `params` states as JSON: asked of [`Files`](crate::Files), and
/// answered a [`MountResolved`]. It is for an asker that knows the kind only by name, as an agent does; one that has the
/// kind's type makes its mount with [`Mount::of`].
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.files.resolve_mount")]
pub struct ResolveMount {
    /// The kind's name, as [`MountInfo::name`] gives it.
    pub kind: KindName,
    /// The target, a value of [`MountInfo::schema`]: `{}` or `null` for a kind with no fields.
    pub params: Json,
}

/// What became of a [`ResolveMount`].
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.files.mount_resolved")]
pub enum MountResolved {
    /// The mount, and what it allows.
    Resolved {
        /// The mount.
        mount: Mount,
        /// What its kind allows.
        capabilities: MountCapabilities,
    },
    /// No kind of that name is registered.
    UnknownMount {
        /// The name asked for.
        kind: KindName,
        /// Each kind registered, in the order of their names.
        available: Vec<KindName>,
    },
    /// The target is no value of the kind's schema, and why.
    InvalidParams(Str),
}
