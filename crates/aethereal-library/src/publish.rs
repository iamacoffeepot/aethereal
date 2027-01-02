//! What an actor asks the library to publish while the program runs, and what it is answered (ADR-0054).

use aethereal_actor::{Bytes, ProtocolRef, protocol};
use aethereal_data::{ActorPath, Bound, FilePath, KindId, KindName, Plain, Str};

/// Publish the modules at `paths` in `Code` as one group, the head of every kind each makes, moving the heads of kinds
/// other modules made before: asked of [`Library`](crate::Library), and answered a [`ModulesPublished`]. A module that
/// is not read, or not taken in as code, refuses the whole group.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.library.publish_modules")]
pub struct PublishModules {
    /// Where each module is in `Code`.
    pub paths: Vec<FilePath>,
}

/// What became of a [`PublishModules`]. Unless it is `Published`, nothing was.
#[derive(Debug, Bound)]
#[kind(name = "aether.library.modules_published")]
pub enum ModulesPublished {
    /// The modules, as blobs in the order named, published as one group under `publish`, the number the engine gives
    /// it: the head of every kind each makes. `made` holds what each makes, in the same order, a `Vec<Made>` written
    /// as its bytes, in a blob: a module makes more kinds than one piece of mail holds (ADR-0042). The heads move as
    /// the step's effects are folded.
    Published { publish: u64, modules: Vec<Bytes>, made: Bytes },
    /// The module at `path` was not read, or not taken in as code, for `why`.
    Unloaded { path: FilePath, why: Unloaded },
    /// Two of the modules make the kind of this name, so neither can be chosen as its head.
    Twice { kind: KindName },
    /// Live actors outside the group rely on guests it moves for kinds it drops (ADR-0054). `holders` names each, a
    /// `Vec<Holder>` written as its bytes, in a blob, as there can be more than one piece of mail holds.
    Dependents { holders: Bytes },
    /// The engine or a registered [`PublishHook`] refused the publish, or a blob of this answer, for a reason the
    /// library's log gives.
    Refused,
    /// No module was named.
    Nothing,
    /// The library is still publishing `Code` as the program starts, or stopped it as it started.
    Unopened,
}

/// Publish `modules`, guest modules as blobs, as one group, the head of every kind each makes, moving the heads of kinds
/// other modules made before, as [`PublishModules`] does for modules of `Code`: asked of [`Library`](crate::Library),
/// and answered a [`BytesPublished`]. A module that is not taken in as code refuses the whole group. What sends them
/// holds them already, read from wherever it keeps them, so nothing is read from `Code`.
#[derive(Debug, Bound)]
#[kind(name = "aether.library.publish_bytes")]
pub struct PublishBytes {
    pub modules: Vec<Bytes>,
}

/// What became of a [`PublishBytes`]. Unless it is `Published`, nothing was.
#[derive(Debug, Bound)]
#[kind(name = "aether.library.bytes_published")]
pub enum BytesPublished {
    /// The modules published as one group under `publish`, the number the engine gives it: the head of every kind each
    /// makes. `made` holds what each makes, in the order sent, a `Vec<MadeModule>` written as its bytes, in a blob, as
    /// for [`ModulesPublished::Published`]. The heads move as the step's effects are folded.
    Published { publish: u64, made: Bytes },
    /// The module at this place in the list was refused by the guests' host. Why is in the library's log.
    Unfit { module: u32 },
    /// The module at this place in the list makes no actor type, so no kind's head is its.
    MakesNothing { module: u32 },
    /// Two of the modules make the kind of this name, so neither can be chosen as its head.
    Twice { kind: KindName },
    /// Live actors outside the group rely on guests it moves for kinds it drops (ADR-0054): a `Vec<Holder>` written as
    /// its bytes, in a blob, as for [`ModulesPublished::Dependents`].
    Dependents { holders: Bytes },
    /// The engine or a registered [`PublishHook`] refused the publish, or a blob of this answer, for a reason the
    /// library's log gives.
    Refused,
    /// No module was sent.
    Nothing,
    /// The library is still publishing `Code` as the program starts, or stopped it as it started.
    Unopened,
}

/// Compiles `module`, a guest module as a blob, off the step thread and commits it into the guests' host under its
/// blob id without publishing or moving any live head: asked of [`Library`](crate::Library), and answered a
/// [`BytesStaged`]. Callers may then spawn pinned instances of any kind the module makes via
/// `Origin::Locked(&module)` without affecting live actors.
#[derive(Debug, Bound)]
#[kind(name = "aether.library.stage_bytes")]
pub struct StageBytes {
    pub module: Bytes,
}

/// Reads the currently published `.wasm` module blob backing `kind`'s head from [`Library`](crate::Library): answered
/// a [`HeadBytes`] (ADR-0054, ADR-0077).
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.library.read_head_bytes")]
pub struct ReadHeadBytes {
    pub kind: KindName,
}

/// What became of a [`ReadHeadBytes`] ask.
#[derive(Debug, Bound)]
#[kind(name = "aether.library.head_bytes")]
pub enum HeadBytes {
    /// Current published module blob exporting the requested kind.
    Found { module: Bytes },
    /// No module has been published for the requested kind yet.
    NotFound,
}

/// What became of a [`StageBytes`] ask. No live head was moved in any case.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.library.bytes_staged")]
pub enum BytesStaged {
    /// Compiled and committed under the blob's id; `kinds` lists every actor kind the module makes, sorted.
    Staged { kinds: Vec<KindName> },
    /// The guests' host refused the module. Why is in the library's log.
    Unfit,
    /// The module makes no actor type.
    MakesNothing,
    /// The library is still publishing `Code` as the program starts, or stopped it as it started.
    Unopened,
}

/// A module of a group published from its bytes: its place in the list sent, and each kind it makes, sorted, whose head
/// it is.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.library.made_module")]
pub struct MadeModule {
    pub module: u32,
    pub kinds: Vec<KindName>,
}

/// A module of a published group: its path in `Code`, and each kind it makes, sorted, whose head it is.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.library.made")]
pub struct Made {
    pub path: FilePath,
    pub kinds: Vec<KindName>,
}

/// An actor outside a group that kept it from being published: its path, and each kind, sorted, it relies on a guest
/// the group moves for that the group drops. A publish that takes in its module too, built against the group's kinds,
/// is the remedy, or, for a native actor, its end (ADR-0054).
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.library.holder")]
pub struct Holder {
    pub path: ActorPath,
    pub kinds: Vec<KindId>,
}

/// Why a module was not published.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.library.unloaded")]
pub enum Unloaded {
    /// No file is at that path in `Code`.
    Missing,
    /// The host has nowhere to read `Code` from.
    Unavailable,
    /// The host could not read it, or `Files` did not answer.
    Unread,
    /// The guests' host refused it: it is no module this engine runs (ADR-0015). Why is in the library's log.
    Unfit,
    /// It makes no actor type, so no kind's head is its.
    MakesNothing,
}

/// Barrier request sent by [`Library`](crate::Library) to its registered [`PublishHook`] after committing a publish
/// group so a supervisor (such as `Daemons`) can start published singleton daemons and wait for them to fold into the
/// engine table before [`Library`](crate::Library) answers the publish caller.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.library.sync_publish")]
pub struct SyncPublish {
    /// Monotonic engine publish number of this group (or the latest publish number on late-hook catch-up).
    pub number: u64,
    /// Sorted, deduplicated actor kinds published in this group (or every currently published kind on catch-up).
    pub kinds: Vec<KindName>,
}

/// Answer from a [`PublishHook`] to [`SyncPublish`].
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.library.publish_synced")]
pub enum PublishSynced {
    /// Every singleton daemon in this publish is live and folded into the engine table.
    Ready,
    /// At least one daemon failed validation or startup; [`Library`](crate::Library) must refuse the publish caller.
    Failed { kind: KindName, why: Str },
}

/// Narrow publish-barrier protocol implemented by a supervisor root and registered with [`Library`](crate::Library)
/// via [`RegisterPublishHook`].
#[protocol(SyncPublish(answers = PublishSynced))]
pub struct PublishHook;

/// Registers `hook` as [`Library`](crate::Library)'s publish barrier.
///
/// [`Library`](crate::Library) watches `hook` and clears it automatically if the hook actor ends. If code has already
/// been published when `RegisterPublishHook` arrives, [`Library`](crate::Library) immediately sends a catch-up
/// [`SyncPublish`] carrying the latest publish number and every currently published kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Bound)]
#[kind(name = "aether.library.register_publish_hook")]
pub struct RegisterPublishHook {
    pub hook: ProtocolRef<PublishHook>,
}
