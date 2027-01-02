//! What an actor type declares: what it is configured by, what it handles and answers, what it reaches by typed path,
//! and what it spawns (ADR-0013, ADR-0059).
//!
//! An author writes the declaration as types: one [`Handles`] impl for each
//! kind an actor handles, the handled kinds as a tuple on the
//! [`Actor`](crate::Actor), the types it reaches by typed path as its
//! `Depends`, and the types it spawns as its `Spawns`. Each send is checked at its call against what it is sent
//! through, and a watch builds only for an actor whose type handles endings.
//! The engine reads the same declaration as the plain data here, made from
//! those types when the program is built.

mod depends;
mod handles;
mod list;
mod lists;
mod protocols;
mod spawns;
mod state;
#[cfg(test)]
mod tests;

pub use depends::{Depends, DependsOn, DependsOnProtocol, Last, LastProtocol, ProtocolRootsHold, RootIs, RootsHold};
pub use handles::{
    Both, Handled, HandledList, Handles, Others, Reached, Received, Receives, Takes, Untaken, Watched, Watches,
};
pub use list::{ByName, Down, Each, Many, Narrow, One, Pick, Through, TypeList, Whole};
pub use lists::{At, Lists};
pub use protocols::{AnsweredAlike, CarriedBy, Carries, Conforms, Covers, HandledBy, Kinds, Listed, Protocol};
pub use spawns::Spawns;
pub use state::StateSchema;

use crate::{Actor, TurnMode};
use crate::{AnsweredWith, Placement, Proving, Relying, Spawner, TypeSegment};
use aethereal_data::{ActorKey, ActorPath, Keyed, KindId, KindKey, KindName};
use alloc::boxed::Box;
use alloc::sync::{Arc, Weak};
use core::hint;
use core::marker::PhantomData;
use core::ops::Deref;
use core::slice;

/// A reference to an actor type's declaration: borrowed for the program's life for a native type, or reference-counted
/// for a guest type so its metadata is freed once its blob and actors unload (ADR-0013, ADR-0015).
#[derive(Debug)]
pub struct DeclaredRef(DeclaredRepr);

/// Backing representation of [`DeclaredRef`].
#[derive(Debug)]
enum DeclaredRepr {
    /// A native actor type compiled into the program: zero allocation and zero atomic operations on clone.
    Static(&'static Declared),
    /// A guest actor type parsed from a blob's section: freed when the last holder drops it.
    Shared(SharedDeclared),
}

/// Wrapper keeping [`Arc<Declared>`] drop glue out of line so monomorphized callers never inline `Declared` teardown.
#[derive(Debug)]
struct SharedDeclared(Arc<Declared>);

impl Drop for SharedDeclared {
    #[inline(never)]
    fn drop(&mut self) {}
}

#[cold]
#[inline(never)]
fn clone_shared(shared: &SharedDeclared) -> DeclaredRef {
    DeclaredRef(DeclaredRepr::Shared(SharedDeclared(Arc::clone(&shared.0))))
}

impl Clone for DeclaredRef {
    #[inline]
    fn clone(&self) -> Self {
        match &self.0 {
            DeclaredRepr::Static(declared) => Self(DeclaredRepr::Static(declared)),
            DeclaredRepr::Shared(shared) => clone_shared(shared),
        }
    }
}

impl DeclaredRef {
    /// Wraps a compile-time static declaration without allocating.
    #[must_use]
    pub const fn from_static(declared: &'static Declared) -> Self {
        Self(DeclaredRepr::Static(declared))
    }

    /// Wraps a runtime declaration in a reference-counted handle.
    #[must_use]
    pub fn shared(declared: Declared) -> Self {
        Self(DeclaredRepr::Shared(SharedDeclared(Arc::new(declared))))
    }

    /// Borrows the underlying declaration.
    #[must_use]
    pub fn as_declared(&self) -> &Declared {
        match &self.0 {
            DeclaredRepr::Static(declared) => declared,
            DeclaredRepr::Shared(shared) => &shared.0,
        }
    }

    /// Returns a weak handle when this declaration is reference-counted (a guest type), or `None` when static.
    #[must_use]
    pub fn downgrade(&self) -> Option<Weak<Declared>> {
        match &self.0 {
            DeclaredRepr::Static(_) => None,
            DeclaredRepr::Shared(shared) => Some(Arc::downgrade(&shared.0)),
        }
    }
}

impl Deref for DeclaredRef {
    type Target = Declared;

    fn deref(&self) -> &Self::Target {
        self.as_declared()
    }
}

impl AsRef<Declared> for DeclaredRef {
    fn as_ref(&self) -> &Declared {
        self.as_declared()
    }
}

impl From<&'static Declared> for DeclaredRef {
    fn from(declared: &'static Declared) -> Self {
        Self::from_static(declared)
    }
}

impl From<Arc<Declared>> for DeclaredRef {
    fn from(declared: Arc<Declared>) -> Self {
        Self(DeclaredRepr::Shared(SharedDeclared(declared)))
    }
}

impl PartialEq for DeclaredRef {
    fn eq(&self, other: &Self) -> bool {
        self.as_declared() == other.as_declared()
    }
}

impl Eq for DeclaredRef {}

/// Slice storage backing a declaration field: static for native actors, owned boxed slice for guest sections.
#[derive(Debug)]
enum Slice<T: 'static> {
    Static(&'static [T]),
    Owned(Box<[T]>),
}

impl<T: 'static> Slice<T> {
    fn as_slice(&self) -> &[T] {
        match self {
            Self::Static(slice) => slice,
            Self::Owned(slice) => slice,
        }
    }
}

impl<T: PartialEq + 'static> PartialEq for Slice<T> {
    fn eq(&self, other: &Self) -> bool {
        self.as_slice() == other.as_slice()
    }
}

impl<T: Eq + 'static> Eq for Slice<T> {}

/// Typed-path dependency storage: static references for native actors, owned segments for guest sections.
#[derive(Debug)]
enum DependsStorage {
    Static(&'static [&'static TypeSegment]),
    Owned(Box<[TypeSegment]>),
}

impl DependsStorage {
    fn iter(&self) -> DependsIter<'_> {
        match self {
            Self::Static(segments) => DependsIter(DependsIterInner::Static(segments.iter())),
            Self::Owned(segments) => DependsIter(DependsIterInner::Owned(segments.iter())),
        }
    }
}

impl PartialEq for DependsStorage {
    fn eq(&self, other: &Self) -> bool {
        self.iter().eq(other.iter())
    }
}

impl Eq for DependsStorage {}

/// Iterator over the last [`TypeSegment`] of each typed path a [`Declared`] type depends on.
#[derive(Debug, Clone)]
pub struct DependsIter<'a>(DependsIterInner<'a>);

#[derive(Debug, Clone)]
enum DependsIterInner<'a> {
    Static(slice::Iter<'a, &'static TypeSegment>),
    Owned(slice::Iter<'a, TypeSegment>),
}

impl<'a> Iterator for DependsIter<'a> {
    type Item = &'a TypeSegment;

    fn next(&mut self) -> Option<Self::Item> {
        match &mut self.0 {
            DependsIterInner::Static(iter) => iter.next().copied(),
            DependsIterInner::Owned(iter) => iter.next(),
        }
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        match &self.0 {
            DependsIterInner::Static(iter) => iter.size_hint(),
            DependsIterInner::Owned(iter) => iter.size_hint(),
        }
    }
}

impl DoubleEndedIterator for DependsIter<'_> {
    fn next_back(&mut self) -> Option<Self::Item> {
        match &mut self.0 {
            DependsIterInner::Static(iter) => iter.next_back().copied(),
            DependsIterInner::Owned(iter) => iter.next_back(),
        }
    }
}

impl ExactSizeIterator for DependsIter<'_> {
    fn len(&self) -> usize {
        match &self.0 {
            DependsIterInner::Static(iter) => iter.len(),
            DependsIterInner::Owned(iter) => iter.len(),
        }
    }
}

/// Spawned-protocol storage: static slices for native actors, owned slices for guest sections.
#[derive(Debug)]
enum SpawnedProtocolsStorage {
    Static(&'static [&'static [Relying]]),
    Owned(Box<[Box<[Relying]>]>),
}

impl SpawnedProtocolsStorage {
    fn iter(&self) -> SpawnedProtocolsIter<'_> {
        match self {
            Self::Static(protocols) => SpawnedProtocolsIter(SpawnedProtocolsIterInner::Static(protocols.iter())),
            Self::Owned(protocols) => SpawnedProtocolsIter(SpawnedProtocolsIterInner::Owned(protocols.iter())),
        }
    }
}

impl PartialEq for SpawnedProtocolsStorage {
    fn eq(&self, other: &Self) -> bool {
        self.iter().eq(other.iter())
    }
}

impl Eq for SpawnedProtocolsStorage {}

/// Iterator over the protocol reliances of each named protocol a [`Declared`] type spawns dynamically (ADR-0059).
#[derive(Debug, Clone)]
pub struct SpawnedProtocolsIter<'a>(SpawnedProtocolsIterInner<'a>);

#[derive(Debug, Clone)]
enum SpawnedProtocolsIterInner<'a> {
    Static(slice::Iter<'a, &'static [Relying]>),
    Owned(slice::Iter<'a, Box<[Relying]>>),
}

impl<'a> Iterator for SpawnedProtocolsIter<'a> {
    type Item = &'a [Relying];

    fn next(&mut self) -> Option<Self::Item> {
        match &mut self.0 {
            SpawnedProtocolsIterInner::Static(iter) => iter.next().copied(),
            SpawnedProtocolsIterInner::Owned(iter) => iter.next().map(Box::as_ref),
        }
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        match &self.0 {
            SpawnedProtocolsIterInner::Static(iter) => iter.size_hint(),
            SpawnedProtocolsIterInner::Owned(iter) => iter.size_hint(),
        }
    }
}

impl DoubleEndedIterator for SpawnedProtocolsIter<'_> {
    fn next_back(&mut self) -> Option<Self::Item> {
        match &mut self.0 {
            SpawnedProtocolsIterInner::Static(iter) => iter.next_back().copied(),
            SpawnedProtocolsIterInner::Owned(iter) => iter.next_back().map(Box::as_ref),
        }
    }
}

impl ExactSizeIterator for SpawnedProtocolsIter<'_> {
    fn len(&self) -> usize {
        match &self.0 {
            SpawnedProtocolsIterInner::Static(iter) => iter.len(),
            SpawnedProtocolsIterInner::Owned(iter) => iter.len(),
        }
    }
}

/// What an actor type declares, as the engine reads it: its name, its state's schema, the kind it is configured by,
/// what it reaches by typed path, what it spawns, and what it handles and answers (ADR-0013, ADR-0054, ADR-0059).
/// Why a singleton typed-path dependency was not satisfied at spawn time (ADR-0022).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unreached {
    /// No live actor matching the dependency's [`KindKey`] stands at the path.
    Missing,
    /// A live actor matching the dependency's [`KindKey`] stands at the path, but its declaration does not keep every
    /// [`Relying`] frozen on the dependency.
    Incompatible,
}

#[derive(Debug)]
pub struct Declared {
    name: KindName,
    /// The type's id, made from its name and layout when the program is built: what the engine knows its own state by.
    id: KindId,
    /// The type's key: name-based for named non-generic actors, id-based for generic actors: what typed paths resolve
    /// it by (ADR-0006, ADR-0022).
    key: KindKey,
    /// The schema of an actor's state, its names included, of the layout `id` is made from: what its state is read by
    /// when it moves onto new code (ADR-0054).
    state: StateSchema,
    /// The kind an actor of it is configured by: what a spawn by name checks the config it is handed against
    /// (ADR-0059).
    config: KindId,
    /// The schema of the kind an actor of it is configured by, its names included: what a dynamic raw-bytes spawn
    /// validates config bytes against or decodes JSON config by (ADR-0059, ADR-0075).
    config_schema: StateSchema,
    /// Whether it has one actor or many, each under its own key.
    keyed: Keyed,
    /// Who may spawn an actor of it, as its parent says (ADR-0022).
    spawner: Spawner,
    /// The last segment of the typed path to each type it depends on: what it reaches by typed path (ADR-0059).
    depends: DependsStorage,
    /// The kind of each type it spawns: what a guest's host checks each spawn its turn makes against (ADR-0059).
    spawns: Slice<KindId>,
    /// Each named protocol it spawns dynamically by kind name: what a guest's host checks dynamic spawns against
    /// (ADR-0059).
    spawns_protocols: SpawnedProtocolsStorage,
    /// Each thing it handles.
    handlers: Slice<Handler>,
    /// Which kinds a reference to it may be cast to, and whether an actor of it runs code that may move.
    takes: Casts,
    /// Where an actor of it runs its turns: inside the steps, or apart from them, with the most each may take
    /// (ADR-0072).
    running: Running,
    /// Whether this actor type opts into replaceable mode (`#[actor(parent = P, replaceable)]`) (ADR-0076).
    replaceable: bool,
}

/// Where a type's actors run their turns (ADR-0072).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Running {
    /// Inside the steps, which time each turn: a sync actor.
    InSteps,
    /// Apart from the steps, one turn at a time, each ended past `deadline_nanos` when the type sets one: a blocking
    /// actor.
    Apart { deadline_nanos: Option<u64> },
}

/// Which kinds a type answers a cast for (ADR-0016), and whether an actor of it runs code that may move onto other
/// code (ADR-0054): one field, as every proof reads both, and reads them here in one load.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Casts {
    /// Those it lists, as the program's own code declares them, which never moves.
    Listed,
    /// Those it lists, as a guest's section declares them: an actor of it may move onto other code, so a proof of one
    /// relies on it for what it proves (ADR-0054).
    ListedByGuest,
    /// Every kind: the outside, whose code takes whatever it is handed (ADR-0036). A guest's section has no way to say
    /// it, so no guest does.
    Every,
}

/// What a proof finds of a type in the field every proof reads (ADR-0016, ADR-0054).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Listing {
    /// The program's own code, which never moves: whether the type keeps every kind the proof asks of it, with its
    /// answer, which is all the proof reads.
    Fixed(bool),
    /// A guest's code, which may move: what a proof reads next is whether its holder proved it before.
    Moves,
}

impl Declared {
    /// The declaration of the type named `name`, of id `id`, whose state is of the schema `state`, configured by the
    /// kind `config`, keyed as `keyed`, that `spawner` may spawn, which depends on the types whose typed paths end in
    /// `depends`, spawns the types of the kinds `spawns`, and handles `handlers`.
    #[must_use]
    #[allow(clippy::too_many_arguments, reason = "each is one part of what a type declares, as the engine reads it")]
    pub const fn new(
        name: KindName,
        id: KindId,
        key: KindKey,
        state: StateSchema,
        config: KindId,
        config_schema: StateSchema,
        keyed: Keyed,
        spawner: Spawner,
        depends: &'static [&'static TypeSegment],
        spawns: &'static [KindId],
        handlers: &'static [Handler],
    ) -> Self {
        Self::build(name, id, key, state, config, config_schema, keyed, spawner, depends, spawns, &[], handlers)
    }

    /// Internal compile-time constructor including spawned protocol reliances.
    #[allow(clippy::too_many_arguments, reason = "each is one part of what a type declares, as the engine reads it")]
    const fn build(
        name: KindName,
        id: KindId,
        key: KindKey,
        state: StateSchema,
        config: KindId,
        config_schema: StateSchema,
        keyed: Keyed,
        spawner: Spawner,
        depends: &'static [&'static TypeSegment],
        spawns: &'static [KindId],
        spawns_protocols: &'static [&'static [Relying]],
        handlers: &'static [Handler],
    ) -> Self {
        let (takes, running) = (Casts::Listed, Running::InSteps);

        Self {
            name,
            id,
            key,
            state,
            config,
            config_schema,
            keyed,
            spawner,
            depends: DependsStorage::Static(depends),
            spawns: Slice::Static(spawns),
            spawns_protocols: SpawnedProtocolsStorage::Static(spawns_protocols),
            handlers: Slice::Static(handlers),
            takes,
            running,
            replaceable: false,
        }
    }

    /// Builds a guest type's declaration from owned section data so it can be freed when its blob unloads (ADR-0015).
    #[must_use]
    #[allow(clippy::too_many_arguments, reason = "each is one part of what a type declares, as the engine reads it")]
    pub fn from_guest(
        name: KindName,
        id: KindId,
        key: KindKey,
        state: StateSchema,
        config: KindId,
        config_schema: StateSchema,
        keyed: Keyed,
        spawner: Spawner,
        depends: Box<[TypeSegment]>,
        spawns: Box<[KindId]>,
        handlers: Box<[Handler]>,
    ) -> Self {
        Self {
            name,
            id,
            key,
            state,
            config,
            config_schema,
            keyed,
            spawner,
            depends: DependsStorage::Owned(depends),
            spawns: Slice::Owned(spawns),
            spawns_protocols: SpawnedProtocolsStorage::Owned(Box::new([])),
            handlers: Slice::Owned(handlers),
            takes: Casts::ListedByGuest,
            running: Running::InSteps,
            replaceable: false,
        }
    }

    /// The same guest declaration, with the named protocols it declares spawning dynamically (ADR-0059).
    #[must_use]
    pub fn spawns_under_owned(mut self, protocols: Box<[Box<[Relying]>]>) -> Self {
        self.spawns_protocols = SpawnedProtocolsStorage::Owned(protocols);

        self
    }

    /// The same declaration, with whether it opts into replaceable mode (ADR-0076).
    #[must_use]
    pub const fn replaceable(mut self, replaceable: bool) -> Self {
        self.replaceable = replaceable;

        self
    }

    /// Whether this actor type opts into replaceable mode (`#[actor(parent = P, replaceable)]`) (ADR-0076).
    #[must_use]
    pub const fn is_replaceable(&self) -> bool {
        self.replaceable
    }

    /// The same declaration, run as `blocking` says: apart from the steps, each turn ended past `deadline_nanos` when
    /// it is set, or inside them, which time every turn and set no deadline of their own (ADR-0072).
    #[must_use]
    pub const fn running(mut self, blocking: bool, deadline_nanos: Option<u64>) -> Self {
        self.running = if blocking {
            Running::Apart { deadline_nanos }
        } else {
            Running::InSteps
        };

        self
    }

    /// Whether an actor of it is blocking: its turns run apart from the steps, one at a time, on a snapshot of the step
    /// each item was handed in, and fold into the step each lands in (ADR-0072).
    #[must_use]
    pub const fn is_blocking(&self) -> bool {
        matches!(self.running, Running::Apart { .. })
    }

    /// The most nanoseconds one turn of an actor of it may run before the engine asks it to stop and ends it: none for
    /// a type that sets no deadline, and for a sync type (ADR-0072).
    #[must_use]
    pub const fn deadline_nanos(&self) -> Option<u64> {
        match self.running {
            Running::Apart { deadline_nanos } => deadline_nanos,
            Running::InSteps => None,
        }
    }

    /// The same declaration, as a guest's section declares it: an actor of it runs code that may move (ADR-0015,
    /// ADR-0054).
    #[cfg(test)]
    #[must_use]
    pub(crate) fn by_guest(self) -> Self {
        Self { takes: Casts::ListedByGuest, ..self }
    }

    /// The declaration of the root type named `name`, of id `id`, whose state is of the schema `state`, configured by
    /// the kind `config`, that handles nothing and depends on nothing, and that every kind may be cast to: for the
    /// engine's outside (ADR-0036).
    #[must_use]
    pub const fn taking_every_kind(
        name: KindName,
        id: KindId,
        key: KindKey,
        state: StateSchema,
        config: KindId,
    ) -> Self {
        let (keyed, spawner, takes, running) = (Keyed::Singleton, Spawner::Nobody, Casts::Every, Running::InSteps);

        Self {
            name,
            id,
            key,
            state,
            config,
            config_schema: StateSchema::Built(&<() as aethereal_data::Schema>::SHAPE),
            keyed,
            spawner,
            depends: DependsStorage::Static(&[]),
            spawns: Slice::Static(&[]),
            spawns_protocols: SpawnedProtocolsStorage::Static(&[]),
            handlers: Slice::Static(&[]),
            takes,
            running,
            replaceable: false,
        }
    }

    /// The declaration of the actor type `A`, made when the program is built.
    #[must_use]
    pub const fn of<A: Actor>() -> &'static Self {
        Of::<A>::DECLARED
    }

    /// A static [`DeclaredRef`] to the declaration of the actor type `A`, made when the program is built.
    #[must_use]
    pub const fn of_ref<A: Actor>() -> &'static DeclaredRef {
        Of::<A>::REF
    }

    /// The type's name: the kind of every actor of it, in its path.
    #[must_use]
    pub const fn name(&self) -> &KindName {
        &self.name
    }

    /// The type's id: the kind of every actor of it, as the engine knows its own state.
    #[must_use]
    pub const fn id(&self) -> KindId {
        self.id
    }

    /// The type's key: name-based for named non-generic actors, id-based for generic actors (ADR-0006, ADR-0022).
    #[must_use]
    pub const fn key(&self) -> KindKey {
        self.key
    }

    /// The schema of an actor's state, its names included: what its state is read by when it moves onto new code
    /// (ADR-0054).
    #[must_use]
    pub const fn state(&self) -> &StateSchema {
        &self.state
    }

    /// The kind an actor of it is configured by: what a spawn by name checks the config it is handed against
    /// (ADR-0059).
    #[must_use]
    pub const fn config(&self) -> KindId {
        self.config
    }

    /// The schema of the kind an actor of it is configured by, its names included: what a dynamic raw-bytes spawn
    /// validates config bytes against or decodes JSON config by (ADR-0059, ADR-0075).
    #[must_use]
    pub const fn config_schema(&self) -> &StateSchema {
        &self.config_schema
    }

    /// Whether it has one actor or many, each under its own key.
    #[must_use]
    pub const fn keyed(&self) -> Keyed {
        self.keyed
    }

    /// Who may spawn an actor of it.
    #[must_use]
    pub const fn spawner(&self) -> Spawner {
        self.spawner
    }

    /// Whether an actor of the type of id `by` may spawn an actor of it, as its parent says (ADR-0022).
    #[must_use]
    pub fn admits(&self, by: KindId) -> bool {
        match self.spawner {
            Spawner::Nobody => false,
            Spawner::Anyone => true,
            Spawner::Own => by == self.id,
            Spawner::Type(id) => by == id,
        }
    }

    /// The last segment of the typed path to each type it depends on: what it reaches by typed path (ADR-0059).
    #[must_use]
    pub fn depends(&self) -> DependsIter<'_> {
        self.depends.iter()
    }

    /// The static dependency segments of a compile-time declaration: for section serialization in `const`.
    ///
    /// # Panics
    ///
    /// Panics if called on a runtime guest declaration rather than a compile-time static declaration.
    #[must_use]
    pub const fn built_depends(&self) -> &'static [&'static TypeSegment] {
        match &self.depends {
            DependsStorage::Static(depends) => depends,
            DependsStorage::Owned(_) => panic!("a section is written from compile-time static declarations"),
        }
    }

    /// The kind of each type it spawns (ADR-0059).
    #[must_use]
    pub fn spawns(&self) -> &[KindId] {
        self.spawns.as_slice()
    }

    /// The static spawns list of a compile-time declaration: for section serialization in `const`.
    ///
    /// # Panics
    ///
    /// Panics if called on a runtime guest declaration rather than a compile-time static declaration.
    #[must_use]
    pub const fn built_spawns(&self) -> &'static [KindId] {
        match &self.spawns {
            Slice::Static(spawns) => spawns,
            Slice::Owned(_) => panic!("a section is written from compile-time static declarations"),
        }
    }

    /// Each named protocol it spawns dynamically by kind name (ADR-0059).
    #[must_use]
    pub fn spawns_protocols(&self) -> SpawnedProtocolsIter<'_> {
        self.spawns_protocols.iter()
    }

    /// The static spawned-protocols list of a compile-time declaration: for section serialization in `const`.
    ///
    /// # Panics
    ///
    /// Panics if called on a runtime guest declaration rather than a compile-time static declaration.
    #[must_use]
    pub const fn built_spawns_protocols(&self) -> &'static [&'static [Relying]] {
        match &self.spawns_protocols {
            SpawnedProtocolsStorage::Static(protocols) => protocols,
            SpawnedProtocolsStorage::Owned(_) => panic!("a section is written from compile-time static declarations"),
        }
    }

    /// Whether it lists the type of kind `kind` among what it spawns: what a guest's host checks a spawn its turn
    /// makes by, as a native spawn is checked where it is built (ADR-0059).
    #[must_use]
    pub fn spawns_kind(&self, kind: KindId) -> bool {
        self.spawns().contains(&kind)
    }

    /// Whether `target` satisfies any non-empty named protocol listed in this type's `spawns(...)` (ADR-0059).
    #[must_use]
    pub fn spawns_protocol(&self, target: &Self) -> bool {
        self.spawns_protocols()
            .any(|protocol| !protocol.is_empty() && protocol.iter().all(|relying| relying.kept_by(target)))
    }

    /// Whether this type declares spawning `target`, either by concrete actor kind or by a spawned protocol it
    /// conforms to (ADR-0059).
    #[must_use]
    pub fn spawns_target(&self, target: &Self) -> bool {
        self.spawns_kind(target.id()) || self.spawns_protocol(target)
    }

    /// Whether the actor at `path`, whose root is the first of its segments, stands beneath a root of a type it
    /// depends on: what a typed path it reaches must (ADR-0059).
    #[must_use]
    pub fn depends_beneath(&self, path: &ActorPath) -> bool {
        let root = path.root();

        self.depends.iter().any(|segment| &segment.root().name == root.kind())
    }

    /// Each thing it handles.
    #[must_use]
    pub fn handlers(&self) -> &[Handler] {
        self.handlers.as_slice()
    }

    /// The static handlers list of a compile-time declaration: for section serialization in `const`.
    ///
    /// # Panics
    ///
    /// Panics if called on a runtime guest declaration rather than a compile-time static declaration.
    #[must_use]
    pub const fn built_handlers(&self) -> &'static [Handler] {
        match &self.handlers {
            Slice::Static(handlers) => handlers,
            Slice::Owned(_) => panic!("a section is written from compile-time static declarations"),
        }
    }

    /// Whether the type lists `kind` among the kinds it handles, or takes every kind. A fallback does not count.
    #[must_use]
    pub fn lists(&self, kind: KindId) -> bool {
        self.takes == Casts::Every || self.handles(Role::Kind(kind))
    }

    /// Whether the type lists every one of `kinds`: the kinds of a protocol it takes (ADR-0016).
    #[must_use]
    pub fn lists_all(&self, kinds: &[KindId]) -> bool {
        kinds.iter().all(|kind| self.lists(*kind))
    }

    /// What a proof of the protocol `proving` reads finds of the type, from the one field every proof reads first:
    /// whether it keeps every kind of it, each as [`Self::keeps`] reads it, of the program's own code, which is all such
    /// a proof reads; or that it is a guest's, whose proof reads on (ADR-0016, ADR-0054). Inlined, so a protocol's kinds
    /// fold as constants.
    #[allow(clippy::inline_always, reason = "read by every cast, where the protocol's kinds are constants to fold")]
    #[inline(always)]
    #[must_use]
    pub fn listing(&self, proving: &Proving) -> Listing {
        match self.takes {
            Casts::Listed => Listing::Fixed(proving.relying().iter().all(|relying| self.keeps_listed(*relying))),
            Casts::ListedByGuest => Listing::Moves,
            // Only the outside takes every kind, and few proofs are of it: so the program's own types are tested first.
            Casts::Every => {
                hint::cold_path();
                Listing::Fixed(true)
            }
        }
    }

    /// Whether the type keeps `relying`: it takes every kind, or it lists the kind and answers it with the kind the
    /// reliance allows, when it allows one. A told kind may be answered with anything, as no one who tells it waits for
    /// the answer. The one question a cast, a guard proving a sender, a spawn by name, and a move ask (ADR-0054,
    /// ADR-0059).
    #[allow(clippy::inline_always, reason = "read by every cast, where the protocol's kinds are constants to fold")]
    #[inline(always)]
    #[must_use]
    pub fn keeps(&self, relying: Relying) -> bool {
        self.takes == Casts::Every || self.keeps_listed(relying)
    }

    /// Whether the type keeps every reliance in `relying`, each as [`Self::keeps`] reads it (ADR-0022, ADR-0054).
    #[must_use]
    pub fn keeps_all(&self, relying: &[Relying]) -> bool {
        self.takes == Casts::Every || relying.iter().all(|entry| self.keeps_listed(*entry))
    }

    /// Whether the type lists the kind of `relying`, and answers it as `relying` allows, as [`Self::keeps`] reads it.
    #[allow(clippy::inline_always, reason = "read by every cast, where the protocol's kinds are constants to fold")]
    #[inline(always)]
    fn keeps_listed(&self, relying: Relying) -> bool {
        self.answers_with(relying.kind).is_some_and(|answer| relying.answer.is_nothing() || answer == relying.answer)
    }

    /// What its handler that lists `kind` answers it with, one kind or nothing: none when no handler lists the kind,
    /// as when only a fallback or a stage's handler takes it. What a cast reads, and what a move compares for a request
    /// still on its way to a guest (ADR-0016, ADR-0054).
    #[allow(clippy::inline_always, reason = "read by every cast, where the protocol's kinds are constants to fold")]
    #[inline(always)]
    #[must_use]
    pub fn answers_with(&self, kind: KindId) -> Option<AnsweredWith> {
        self.handlers().iter().find_map(|handler| match handler {
            Handler::Kind { kind: listed, answer, .. } if *listed == kind => Some(*answer),
            _ => None,
        })
    }

    /// The kind name of `kind` when this type lists a mail, answer, or stage handler for it.
    #[must_use]
    pub fn kind_name(&self, kind: KindId) -> Option<&str> {
        self.handlers().iter().find_map(|handler| match handler {
            Handler::Kind { kind: listed, name, .. }
            | Handler::Answer { kind: listed, name, .. }
            | Handler::Stage { kind: listed, name }
                if *listed == kind =>
            {
                Some(name.as_str())
            }
            _ => None,
        })
    }

    /// Whether an actor of the type runs a guest's code, which may move onto other code (ADR-0054).
    #[must_use]
    pub const fn moves(&self) -> bool {
        matches!(self.takes, Casts::ListedByGuest)
    }

    /// Whether the program's own code declares the type, built into it: not a guest's section, which the host stamps
    /// as the guest's whatever type it names, nor the outside (ADR-0015, ADR-0036). A guest's section may name a
    /// native type's name and state, and so its id (ADR-0006), but never this.
    #[must_use]
    pub const fn is_native(&self) -> bool {
        matches!(self.takes, Casts::Listed)
    }

    /// Whether the type takes mail of `kind`: it lists the kind, or it falls back.
    #[must_use]
    pub fn takes(&self, kind: KindId) -> bool {
        self.lists(kind) || self.handles(Role::Others)
    }

    /// Whether mail of `kind` is handed to one of its handlers: the one that lists the kind, the one for the stage of
    /// that kind, or its fallback, as a turn hands it (ADR-0013, ADR-0020).
    #[must_use]
    pub fn handles_mail_of(&self, kind: KindId) -> bool {
        self.takes(kind) || self.stages(kind)
    }

    /// Whether the type handles the ending of an actor it watches.
    #[must_use]
    pub fn handles_endings(&self) -> bool {
        self.handles(Role::Ended)
    }

    /// Whether the type handles what became of a request it asks that is answered with a kind `answer` names
    /// (ADR-0017).
    #[must_use]
    pub fn handles_answer(&self, answer: KindId) -> bool {
        self.handles(Role::Answer(answer))
    }

    /// The kind of the context its handler of what became of a request answered with `answer` is handed: none when it
    /// has no such handler (ADR-0017, ADR-0054). A type handles each kind of answer with one kind of context.
    #[must_use]
    pub fn context_of(&self, answer: KindId) -> Option<KindId> {
        self.handlers().iter().find_map(|handler| match handler {
            Handler::Answer { kind, context, .. } if *kind == answer => Some(*context),
            _ => None,
        })
    }

    /// Whether the type handles the stage of `stage`, as [`On`](crate::On) it: what it may subscribe to (ADR-0020).
    #[must_use]
    pub fn stages(&self, stage: KindId) -> bool {
        self.handles(Role::Stage(stage))
    }

    /// The first stage of the program's lifecycle that the type handles, and so may subscribe to, that `runs` does
    /// not hold, when there is one: what an actor of it is refused for where it is made (ADR-0020).
    pub fn unstaged(&self, runs: impl Fn(KindId) -> bool) -> Option<KindId> {
        self.handlers().iter().find_map(|handler| match handler {
            Handler::Stage { kind: stage, .. } if !runs(*stage) => Some(*stage),
            _ => None,
        })
    }

    /// The first typed path of singletons the type depends on whose place `check` refuses, handed its path, its
    /// [`KindKey`], and its frozen protocol reliances: what an actor of it is refused for where it is made
    /// (ADR-0022, ADR-0059). A path with a key is a place actors fill and empty as the program runs, and is not checked.
    pub fn missing(
        &self,
        check: impl Fn(&ActorPath, KindKey, &[Relying], bool) -> Result<(), Unreached>,
    ) -> Option<(&TypeSegment, Unreached)> {
        self.depends.iter().find_map(|segment| {
            let path = segment.singletons()?;

            check(&path, segment.key, segment.relying(), segment.replaceable).err().map(|why| (segment, why))
        })
    }

    /// Whether one of the type's handlers is for `role`.
    fn handles(&self, role: Role) -> bool {
        self.handlers().iter().any(|handler| handler.role() == role)
    }
}

impl PartialEq for Declared {
    /// Whether the two declare the same: all but the names in their states' schemas, which a spawn does not read, as
    /// each id holds its state's layout (ADR-0006), and whether a guest's section or the program declared it, which is
    /// where it was read, not what it declares.
    fn eq(&self, other: &Self) -> bool {
        let Self {
            name,
            id,
            key,
            state: _,
            config,
            config_schema: _,
            keyed,
            spawner,
            depends,
            spawns,
            spawns_protocols,
            handlers,
            takes,
            running,
            replaceable,
        } = self;
        let takes_every = *takes == Casts::Every;
        let other_takes_every = other.takes == Casts::Every;

        *name == other.name
            && *id == other.id
            && *key == other.key
            && *config == other.config
            && *keyed == other.keyed
            && *spawner == other.spawner
            && *depends == other.depends
            && *spawns == other.spawns
            && *spawns_protocols == other.spawns_protocols
            && *handlers == other.handlers
            && takes_every == other_takes_every
            && *running == other.running
            && *replaceable == other.replaceable
    }
}

impl Eq for Declared {}

/// The declaration of `A`, as a constant.
struct Of<A>(PhantomData<A>);

impl<A: Actor> Of<A> {
    const DECLARED: &'static Declared = &Declared::build(
        A::NAME,
        KindId::of::<A>(),
        A::KEY,
        StateSchema::of::<A>(),
        KindId::of::<A::Config>(),
        StateSchema::of::<A::Config>(),
        <A::Key as ActorKey>::KEYED,
        <A::Parent as Placement>::SPAWNER,
        <A::Depends as Depends>::CHAINS,
        <A::Spawns as Spawns>::KINDS,
        <A::Spawns as Spawns>::PROTOCOLS,
        <A::Handles as HandledList<A>>::HANDLERS,
    )
    .running(<A::Mode as TurnMode>::BLOCKING, A::DEADLINE_NANOS)
    .replaceable(A::REPLACEABLE)
    .checked();

    const REF: &'static DeclaredRef = &DeclaredRef::from_static(Self::DECLARED);
}

impl Declared {
    /// It, when what it declares holds together: it depends on no two types of one root, as a typed path beneath it
    /// could be found at either (ADR-0059), it handles each kind of answer with one kind of context (ADR-0017), and
    /// each kind with one handler, as mail is handed to a handler by its kind's id alone: two types of one name and
    /// layout are one kind (ADR-0006).
    ///
    /// # Panics
    ///
    /// Panics, as the type's declaration is made when the program is built, stopping the build, when it does not.
    const fn checked(self) -> Self {
        let handlers = self.built_handlers();
        let depends = self.built_depends();
        let mut answers_once = true;
        let mut handles_once = true;
        let mut index = 0;
        while index < handlers.len() {
            answers_once = answers_once && !answered_after(handlers, index);
            handles_once = handles_once && !handled_after(handlers, index);
            index += 1;
        }
        let mut roots_once = true;
        let mut index = 0;
        while index < depends.len() {
            roots_once = roots_once && !rooted_after(depends, index);
            index += 1;
        }
        assert!(handles_once, "false declaration: a type handles one kind with two handlers");
        assert!(answers_once, "false declaration: a type handles one kind of answer with two kinds of context");
        assert!(roots_once, "false declaration: a type depends on two types of one root");

        self
    }
}

/// Whether the type whose path ends in the segment at `index` of `depends` is of the root of a later one's: two
/// entries a typed path beneath that root could be found at.
const fn rooted_after(depends: &[&TypeSegment], index: usize) -> bool {
    let root = depends[index].const_root().key;
    let mut later = index + 1;
    while later < depends.len() {
        if depends[later].const_root().key.same(root) {
            return true;
        }
        later += 1;
    }

    false
}

/// Whether the handler at `index` of `handlers` is of an answer a later one handles too: the same answer with two
/// kinds of context, which an actor may not handle (ADR-0017).
const fn answered_after(handlers: &[Handler], index: usize) -> bool {
    let Handler::Answer { kind, .. } = &handlers[index] else {
        return false;
    };
    let kind = *kind;
    let mut later = index + 1;
    while later < handlers.len() {
        if let Handler::Answer { kind: other, .. } = &handlers[later]
            && other.same(kind)
        {
            return true;
        }
        later += 1;
    }

    false
}

/// Whether the handler at `index` of `handlers` is of a kind a later one handles too: two types of one name and layout,
/// whose mail the engine could hand to only one of them.
const fn handled_after(handlers: &[Handler], index: usize) -> bool {
    let Handler::Kind { kind, .. } = &handlers[index] else {
        return false;
    };
    let kind = *kind;
    let mut later = index + 1;
    while later < handlers.len() {
        if let Handler::Kind { kind: other, .. } = &handlers[later]
            && other.same(kind)
        {
            return true;
        }
        later += 1;
    }

    false
}

/// A handler an actor type has: what it handles, with what the engine reads of it beside that (ADR-0013, ADR-0054,
/// ADR-0059).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Handler {
    /// Mail of `kind`, which it answers with `answer`, one kind or nothing, as its handler returns it: what a cast to a
    /// named protocol reads, as the actor's answer to the kind (ADR-0016, ADR-0059). Held beside the kind, so a cast
    /// that finds the handler reads its answer with no load of its own.
    Kind { kind: KindId, name: KindName, answer: AnsweredWith },
    /// The ending of an actor it watches.
    Ended,
    /// Mail of any kind it does not list: its fallback.
    Others,
    /// What became of a request it asked whose answer is of `kind`, handed with the context of the kind `context`
    /// that the request kept: what a move compares between the old and the new code of a guest that still waits on
    /// such a request (ADR-0017, ADR-0054).
    Answer { kind: KindId, name: KindName, context: KindId },
    /// The stage of the program's lifecycle of this kind, which it may subscribe to (ADR-0020).
    Stage { kind: KindId, name: KindName },
}

impl Handler {
    /// Copies a compile-time static handler entry inside a `const` context.
    ///
    /// # Panics
    ///
    /// Panics if called on a runtime-owned handler carrying a parsed [`KindName`].
    #[must_use]
    pub const fn copy_static(&self) -> Self {
        match self {
            Self::Kind { kind, name, answer } => Self::Kind { kind: *kind, name: name.copy_static(), answer: *answer },
            Self::Ended => Self::Ended,
            Self::Others => Self::Others,
            Self::Answer { kind, name, context } => {
                Self::Answer { kind: *kind, name: name.copy_static(), context: *context }
            }
            Self::Stage { kind, name } => Self::Stage { kind: *kind, name: name.copy_static() },
        }
    }

    /// What it handles.
    #[must_use]
    pub const fn role(&self) -> Role {
        match self {
            Self::Kind { kind, .. } => Role::Kind(*kind),
            Self::Ended => Role::Ended,
            Self::Others => Role::Others,
            Self::Answer { kind, .. } => Role::Answer(*kind),
            Self::Stage { kind: stage, .. } => Role::Stage(*stage),
        }
    }
}

/// One thing an actor type handles (ADR-0013).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    /// Mail of this kind.
    Kind(KindId),
    /// The ending of an actor it watches.
    Ended,
    /// Mail of any kind it does not list: its fallback.
    Others,
    /// What became of a request it asked whose answer is of this kind (ADR-0017).
    Answer(KindId),
    /// The stage of the program's lifecycle of this kind, which it may subscribe to (ADR-0020).
    Stage(KindId),
}
