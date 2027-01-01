//! The one seam through which the engine runs guests' code, whatever runtime its host has (ADR-0001, ADR-0015).

#[cfg(feature = "std")]
use crate::Actor;
use crate::ActorsWriter;
use crate::decoded::{Decoded, Refs};
use crate::{
    Above, Actors, ActorsReader, Asked, Beginning, BlobId, BlobType, Declared, DeclaredRef, Fault, Instances, Keeping,
    Refused, Resource, Runs, SeatNumber, Seated, Table,
};
use aethereal_data::{ActorId, ActorPath, Budget, Decode, KindName, Plain, Reader, Str};
#[cfg(feature = "std")]
use aethereal_data::{Encode, EncodeError, Writer};
use alloc::boxed::Box;
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::any::Any;
use core::error::Error;
use core::fmt;

/// A guest module compiled by a [`Guests`] host, ready to be committed under a blob's id without compiling again
/// (ADR-0015, ADR-0018).
///
/// Its inner value is the host's own, opaque outside the guest-runtime seam (ADR-0001). It is a [`Resource`] so a
/// compute job can compile a module off the step thread and hand it back to the actor that asked for it, which then
/// commits it into the host in its turn.
pub struct CompiledCode(Prepared);

/// Whether a host compiled the module ahead of committing it.
enum Prepared {
    /// Compiled by the host's [`Guests::compile`].
    Compiled(Box<dyn Any + Send + Sync>),
    /// The host does no work ahead of [`Guests::commit`], which falls back to [`Guests::load`].
    Deferred,
}

impl CompiledCode {
    /// Wraps a host's compiled module value.
    #[must_use]
    pub fn new<T: Any + Send + Sync>(value: T) -> Self {
        Self(Prepared::Compiled(Box::new(value)))
    }

    /// A marker for a host that does no work ahead of [`Guests::commit`].
    #[must_use]
    pub const fn deferred() -> Self {
        Self(Prepared::Deferred)
    }

    /// Unwraps the host's compiled module value when it is of type `T`.
    ///
    /// # Errors
    ///
    /// Returns `self` unchanged when it is deferred or holds another type.
    pub fn downcast<T: Any + Send + Sync>(self) -> Result<T, Self> {
        match self.0 {
            Prepared::Compiled(inner) => {
                inner.downcast::<T>().map(|value| *value).map_err(|inner| Self(Prepared::Compiled(inner)))
            }
            Prepared::Deferred => Err(Self(Prepared::Deferred)),
        }
    }
}

impl Resource for CompiledCode {}

/// The guests' code an engine runs: the blobs that are code, and how a child of one begins (ADR-0015).
///
/// The engine holds one, set as it is made, and each part's [`Instances`]
/// carries it, so a turn that spawns from a blob reaches it through what it
/// is lent. Nothing outside an implementation names a runtime's types.
pub trait Guests: Send + Sync {
    /// Compiles `bytes` as guest code without taking it in under any blob id: pure compute work, safe to run on a
    /// background job thread while steps continue (ADR-0015, ADR-0018).
    ///
    /// The default returns [`CompiledCode::deferred`], so a host whose [`Self::load`] does no heavy compilation needs
    /// no separate compile step and [`Self::commit`] falls back to [`Self::load`].
    ///
    /// # Errors
    ///
    /// Why it is not fit.
    /// Minimum WebAssembly call stack limit (in bytes) that step worker threads running this runtime's guests need,
    /// or `0` when the default OS stack suffices (ADR-0015).
    fn min_wasm_stack_bytes(&self) -> usize {
        0
    }

    fn compile(&self, _bytes: &[u8]) -> Result<CompiledCode, Unfit> {
        Ok(CompiledCode::deferred())
    }

    /// Takes in the blob `code`, whose bytes are `bytes`, using `compiled` produced by [`Self::compile`], without
    /// compiling again (ADR-0015, ADR-0018).
    ///
    /// The default delegates to [`Self::load`].
    ///
    /// # Errors
    ///
    /// Why it is not fit.
    fn commit(&self, code: BlobId, bytes: &[u8], _compiled: CompiledCode) -> Result<(), Unfit> {
        self.load(code, bytes)
    }

    /// Takes in the blob `code`, whose bytes are `bytes`, as code its actors can be made from: refused when it is
    /// not fit to run, and then nothing is made from it.
    ///
    /// # Errors
    ///
    /// Why it is not fit.
    fn load(&self, code: BlobId, bytes: &[u8]) -> Result<(), Unfit>;

    /// Lets go of the blob `code`, which the engine no longer holds. Nothing when it is not code.
    fn unload(&self, code: BlobId);

    /// The actor type the blob `code` makes that declares itself as `declared` does: nothing when the blob is not
    /// code, or makes no such type.
    fn made(&self, code: BlobId, declared: &'static Declared) -> Option<Arc<BlobType>>;

    /// The actor type the blob `code` makes of the kind `kind`: what a child spawned by its kind's name is begun as, from
    /// the kind's head, which the parent's code does not name (ADR-0059). Nothing when the blob is not code, or makes
    /// no type of that kind.
    fn named(&self, code: BlobId, kind: &KindName) -> Option<Arc<BlobType>>;

    /// The kinds of the actor types the blob `code` makes, each once, sorted: what a library publishes the blob as the
    /// head of (ADR-0054). None when the blob is not code, as for a host that runs no guests.
    fn kinds(&self, _code: BlobId) -> Vec<KindName> {
        Vec::new()
    }

    /// What each actor type the blob `code` makes declares, in the order its section lists them: what a publish's group
    /// of blobs is made of (ADR-0054). None when the blob is not code, as for a host that runs no guests.
    fn types(&self, _code: BlobId) -> Option<Arc<[DeclaredRef]>> {
        None
    }

    /// Begins `birth`'s child, of the type `made`, from its config's bytes `config`, in its part's instance of the
    /// blob `code` pins, which `made` is of, and answers with the child as the engine runs it: the child keeps a
    /// clone of `code` while it runs (ADR-0009).
    ///
    /// # Errors
    ///
    /// [`Refused::Began`] when its `begin` failed, and [`Refused::Waiting`] when the instance it would begin in is
    /// waiting on a call out of its own (ADR-0015).
    fn begin(
        &self,
        #[cfg(feature = "std")] code: &crate::Bytes,
        made: &Arc<BlobType>,
        config: &[u8],
        birth: Birth<'_>,
    ) -> Result<Box<dyn Runs>, Refused>;

    /// Begins `birth`'s child on a locked code blob (excluded from head-upgrade sweeps), defaulting to
    /// [`Self::begin`].
    ///
    /// # Errors
    ///
    /// As [`Self::begin`].
    fn begin_locked(
        &self,
        #[cfg(feature = "std")] code: &crate::Bytes,
        made: &Arc<BlobType>,
        config: &[u8],
        birth: Birth<'_>,
    ) -> Result<Box<dyn Runs>, Refused> {
        self.begin(
            #[cfg(feature = "std")]
            code,
            made,
            config,
            birth,
        )
    }

    /// Begins `birth`'s child, of the native type `declared`, which the code that spawns it does not hold, from its
    /// config's bytes `config`: for a guest, whose host begins it from the types its program keeps by name
    /// (ADR-0009, ADR-0015). Code that holds every type it spawns, as a native program does, never asks, and is
    /// refused.
    ///
    /// # Errors
    ///
    /// As [`Self::begin`], and [`Refused::NotMade`] when the program keeps no such type.
    fn begin_linked(&self, _: &'static Declared, _: &[u8], _: Birth<'_>) -> Result<Box<dyn Runs>, Refused> {
        Err(Refused::NotMade)
    }
}

/// The guests of an engine that runs none: it takes in no code, so nothing is made from a blob.
pub struct NoGuests;

impl Guests for NoGuests {
    fn compile(&self, _: &[u8]) -> Result<CompiledCode, Unfit> {
        Err(Unfit::NoRuntime)
    }

    fn load(&self, _: BlobId, _: &[u8]) -> Result<(), Unfit> {
        Err(Unfit::NoRuntime)
    }

    fn unload(&self, _: BlobId) {}

    fn made(&self, _: BlobId, _: &'static Declared) -> Option<Arc<BlobType>> {
        None
    }

    fn named(&self, _: BlobId, _: &KindName) -> Option<Arc<BlobType>> {
        None
    }

    fn begin(
        &self,
        #[cfg(feature = "std")] _: &crate::Bytes,
        _: &Arc<BlobType>,
        _: &[u8],
        _: Birth<'_>,
    ) -> Result<Box<dyn Runs>, Refused> {
        Err(Refused::NotMade)
    }
}

/// What a child begun from a blob is lent as it begins, in the turn that spawns it or as a root between steps: who
/// it is, where it stands and what is above it, the table, what the turn has asked for so far, its part's
/// instances, the pins on the blobs its config refers to, each at where its reference begins, for code that
/// takes pins of its own as it reads them (ADR-0014), where what it keeps is kept, and the tickets of the resources
/// its config holds (ADR-0010), and where the proof of a reference it reads to a child its spawner's call stood up is
/// deferred to (ADR-0054).
pub struct Birth<'a> {
    pub me: Seated,
    pub path: &'a ActorPath,
    pub above: &'a Above,
    pub table: &'a dyn Table,
    pub asked: &'a mut Asked,
    pub instances: &'a mut Instances,
    #[cfg(feature = "std")]
    pub refers: &'a [crate::Pinning],
    pub keeping: &'a mut Keeping,
    pub carried: &'a [u64],
    pub defers: &'a mut dyn Defers,
}

/// Where the proof of a reference a child reads as it begins is deferred to, when the child is begun apart from a call
/// into a guest, for a turn of that call, and the reference is to an actor its host gave a seat in the call: the host
/// learns that actor's type only from the call's records, once it is done, and proves the read then, held by the child,
/// failing the turn when the type does not keep the reference's protocol (ADR-0054).
pub trait Defers {
    /// Whether its host gave the seat `seat` in the call.
    fn gave(&self, seat: SeatNumber) -> bool;

    /// Defers the proof of a reference to the second actor of `held`, held by the first, for the protocol whose
    /// relyings `written` holds, one after another as [`Relying::to_bytes`](crate::Relying::to_bytes) writes them.
    fn defer(&mut self, held: (ActorId, ActorId), written: &[u8]);
}

/// What a child its spawner's host knows the stood-up children of defers to: nothing. A native turn's, and a root's
/// between steps, are each read where the child reads them (ADR-0054).
pub struct NoDefers;

impl Defers for NoDefers {
    fn gave(&self, _: SeatNumber) -> bool {
        false
    }

    fn defer(&mut self, _: (ActorId, ActorId), _: &[u8]) {}
}

/// The native actor types a program keeps by name, which a guest spawns by naming its kind, and its host begins
/// (ADR-0009). Nothing else reads them: a native turn begins every native type it spawns itself.
#[derive(Default)]
pub struct Links {
    linked: Vec<Link>,
}

/// One native type a program keeps: what it declares, and what begins one from its config's bytes.
#[derive(Clone, Copy)]
pub struct Link {
    pub declared: &'static Declared,
    pub begin: BeginLinked,
}

/// Begins a child of one native type as a [`Birth`] says, from its config's bytes.
pub type BeginLinked = fn(&[u8], Birth<'_>) -> Result<Box<dyn Runs>, Refused>;

impl Links {
    /// These, and the type `A`.
    #[must_use]
    pub fn with<A: Actor>(mut self) -> Self {
        self.linked.push(Link { declared: Declared::of::<A>(), begin: begin_linked::<A> });

        self
    }

    /// The type of the kind `kind`: nothing when the program keeps none of it.
    #[must_use]
    pub fn get(&self, kind: &KindName) -> Option<Link> {
        self.linked.iter().find(|link| link.declared.name() == kind).copied()
    }
}

/// Begins `birth`'s child, of type `A`, from its config's bytes `config`.
fn begin_linked<A: Actor>(config: &[u8], birth: Birth<'_>) -> Result<Box<dyn Runs>, Refused> {
    let mut budget = Budget::new(birth.instances.read_limit());
    // The config holds the pins its birth refers to, each at where its reference begins in it.
    let pins = crate::PinSource::lying(config, birth.refers);
    // Each protocol reference the config holds is proven as the child reads it, and held by the child (ADR-0054).
    let mut noted = Vec::new();
    let mut reader = Reader::<Actors>::new(config, &mut budget, ActorsReader::of(&pins, Refs::Noted(&mut noted)));
    let config = A::Config::decode(&mut reader).map_err(|error| Refused::Began(Fault::from(error)))?;
    let Birth { me, path, above, table, asked, instances, keeping, defers, .. } = birth;
    // A reference to a sibling the spawning guest's call stood up before it is proven by that guest's host once the
    // call is done, whose records name the sibling's type: neither the table nor the turn the child is lent holds it.
    noted.retain(|decoded| !deferred(decoded, me, table, &mut *defers));
    asked.prove(me, table, keeping.held_mut(), &noted).map_err(|error| Refused::Began(Fault::from(error)))?;
    let mut beginning = Beginning::beneath(me, path, above, table, asked, instances, keeping.keeps());
    let actor = A::begin(config, &mut beginning);

    Ok(Box::new(actor.map_err(Refused::Began)?))
}

/// Defers to `defers` the proof of `decoded`, a reference `me` read as it began, held by `me`, when it is to an actor the
/// table does not hold, in a seat the deferring host gave in its call: answers whether it did (ADR-0054).
fn deferred(decoded: &Decoded, me: Seated, table: &dyn Table, defers: &mut dyn Defers) -> bool {
    let on = decoded.on;
    let gave = defers.gave(on.seat);
    let unheld = table.declared(on.id).is_none();
    let unseen = gave && unheld;
    if unseen {
        let written: Vec<u8> = decoded.proving.relying().iter().flat_map(|relying| relying.to_bytes()).collect();
        defers.defer((me.id, on.id), &written);
    }

    unseen
}

/// A config for a child begun in other code, as it crosses to that code at [`Actors`]: its bytes, the pins on the
/// blobs it refers to, each at where its reference begins, kept until the child's code has taken its own (ADR-0014),
/// and the tickets of the resources it holds (ADR-0010).
#[cfg(feature = "std")]
pub struct Config {
    pub bytes: Vec<u8>,
    pub held: Vec<crate::Pinning>,
    pub carried: Vec<u64>,
}

/// `config`, a config for a child begun in other code, as it crosses to that code.
///
/// # Errors
///
/// When it does not encode.
#[cfg(feature = "std")]
pub fn config_bytes<C: Encode<Actors>>(config: &C) -> Result<Config, EncodeError> {
    let mut held = Vec::new();
    let mut carried = Vec::new();
    let mut out = Writer::<Actors>::new(ActorsWriter::carrying(&mut held, &mut carried));
    config.encode(&mut out)?;
    let bytes = out.into_bytes();

    Ok(Config { bytes, held, carried })
}

/// Why a blob was not taken in as code.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.actor.unfit")]
pub enum Unfit {
    /// The engine runs no guests.
    NoRuntime,
    /// The runtime could not compile it.
    Uncompiled(Str),
    /// It has no section that declares what it makes, or one that does not read back.
    Undeclared,
    /// Its section states the type of this name with a state of another layout than the one its id is made from
    /// (ADR-0006, ADR-0054).
    Misstated(KindName),
    /// It lacks the export of this name.
    Unexported(Str),
    /// It imports what the host does not give.
    Unlinked(Str),
    /// It was built against another guest ABI than its host's, so each would misread the other's records: `guest` is
    /// the hash its [`ABI_SECTION`](crate::ABI_SECTION) holds, none when it has no such section or one that holds no
    /// hash, and `host` its host's [`GUEST_ABI_HASH`](crate::GUEST_ABI_HASH) (ADR-0015).
    AbiMismatch { guest: Option<u64>, host: u64 },
}

impl fmt::Display for Unfit {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoRuntime => f.write_str("the engine runs no guests"),
            Self::Uncompiled(why) => write!(f, "the module does not compile: {why}"),
            Self::Undeclared => f.write_str("the module has no section 'aethereal.declared' that reads back"),
            Self::Misstated(name) => {
                write!(f, "the module states {} with a state of another layout than its id's", name.as_str())
            }
            Self::Unexported(name) => write!(f, "the module lacks the export '{name}'"),
            Self::Unlinked(why) => write!(f, "the module imports what the host does not give: {why}"),
            Self::AbiMismatch { guest: Some(guest), host } => write!(
                f,
                "the module was built against guest ABI 0x{guest:016x}, and its host runs 0x{host:016x}: rebuild the \
                 guest against the current aethereal-actor"
            ),
            Self::AbiMismatch { guest: None, host } => write!(
                f,
                "the module holds no guest ABI hash in a section 'aethereal.abi', and its host runs 0x{host:016x}: \
                 rebuild the guest against the current aethereal-actor"
            ),
        }
    }
}

impl Error for Unfit {}
