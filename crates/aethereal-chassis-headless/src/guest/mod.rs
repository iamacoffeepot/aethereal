//! The native guest host: guests' code run with wasmtime (ADR-0015).
//!
//! A blob's code is compiled once. Each part runs it in an instance of its
//! own, which the first actor of the blob to run in the part loads into the
//! part's [`Instances`] and every other actor of it there reuses, so nothing is
//! shared between workers and nothing is locked. A batch's items are written
//! straight into the guest's inbox, and what its turns asked for is read where
//! the guest wrote it. What a turn asks of the engine to spawn a child, and the
//! child's seat, the guest asks in a call out, answered from what the batch was
//! lent. A child seated in another part than its parent's is taken out of the
//! parent's instance, and into its own part's on its first batch (ADR-0015).
//! A child of other code, a native type or another blob's, the host begins in a
//! call out, apart from the turn that spawns it, and the turn takes in what its
//! `begin` asked for when it is handed back. An instance is lent out of its
//! part's instances for each call into it, so a chain of `begin`s that comes
//! back to it is refused.

mod actor;
mod answering;
mod calls_out;
mod instance;
mod replay;
#[cfg(test)]
mod tests;

use actor::{Guest, Lives, Ran};
use answering::{Answering, Given};
use calls_out::{Lending, calls_out};
use instance::Instance;
use replay::count;

use crate::wasm::{DiskCache, GUEST_MAX_WASM_STACK_BYTES, compile, guest_engine};
use aethereal_actor::records::{Born, Parent, TurnEnds};
use aethereal_actor::section::{self, Made};
use aethereal_actor::{
    ABI_SECTION, Above, Birth, BlobId, BlobType, Bytes, CompiledCode, Declared, DeclaredRef, GUEST_ABI_HASH,
    GUEST_EXPORTS, Guests, Holds, Hosted, Instances, Level, Reads, Refused, Runs, Unfit, guest_abi_hash,
};
use aethereal_data::Digest;
use aethereal_data::{Budget, KindId, KindName, SchemaNode, SchemaNodes, Str, to_bytes};
use std::collections::HashMap;
use std::mem;
use std::path::PathBuf;
use std::sync::{Arc, OnceLock, PoisonError, RwLock, Weak};
use wasmtime::{InstancePre, ProfilingStrategy};

/// What runs guests' code with wasmtime: one compiler, for every blob, and the blobs it has compiled, by their ids,
/// as the engine's [`Guests`] (ADR-0015).
///
/// Made [`with_cache_dir`](Self::with_cache_dir), it keeps each code it compiled in that directory and loads it from
/// there before it compiles it, so the next process maps the guests it bundles rather than compiling them again; made
/// by [`Default`], it touches no directory.
pub struct Runtime {
    engine: wasmtime::Engine,
    codes: Arc<Codes>,
    /// Each code compiled, by its bytes' hash, so the same code put again, into this engine or another, is compiled
    /// once. Locked, as one runtime may serve several engines, each of which puts code between its own steps.
    compiled: RwLock<Compiles>,
    /// The directory code is kept compiled in across runtimes and launches, when it was given one: fixed as the
    /// runtime is made.
    disk: Option<DiskCache>,
}

impl Default for Runtime {
    fn default() -> Self {
        Self::made(ProfilingStrategy::None, DiskCache::from_env())
    }
}

/// The code a runtime has compiled and still holds, by its bytes' hash, and how many codes it has compiled.
#[derive(Default)]
struct Compiles {
    by_hash: HashMap<Digest, Compiled>,
    /// How many codes the runtime has compiled: the key the next takes. A part's instances hold only code of the
    /// runtime that serves its engine, so a key no other code of the runtime took is one no other code in them takes.
    count: u64,
}

/// The blobs a runtime has taken in as code, by their ids: each code reaches the rest, as a child of another blob's
/// its actor spawns is begun from them in a call out. Locked, as every worker reads it while it runs its parts, apart
/// from the mail each handles, and the engine adds and lets go of code between steps.
type Codes = RwLock<HashMap<BlobId, Code>>;

/// Code as it is compiled, shared by every blob of the same bytes.
#[derive(Clone)]
struct Compiled {
    key: u64,
    module: InstancePre<Lending>,
    made: Arc<[DeclaredRef]>,
    /// Lazily encoded `section::Made` bytes per type for `aethereal_named_len`: `OnceLock` because `Compiled` is
    /// shared across worker threads via `Arc` and each entry initializes at most once.
    encoded_made: Arc<[OnceLock<Box<[u8]>>]>,
    /// Lazily encoded `section::of` bytes per type for `Answering::begin`: `OnceLock` because `Compiled` is shared
    /// across worker threads via `Arc` and each entry initializes at most once.
    section_of: Arc<[OnceLock<Box<[u8]>>]>,
}

/// A module compiled off-thread by [`Runtime::compile_bytes`], awaiting [`Runtime::commit_compiled`] under a blob id.
enum PreCompiled {
    /// Already compiled and cached under this hash; reuses its reference-counted declarations.
    Cached { hash: Digest, module: InstancePre<Lending>, made: Arc<[DeclaredRef]> },
    /// Freshly compiled; its declarations are built if committed under a hash not yet cached.
    Fresh { hash: Digest, module: InstancePre<Lending>, made: Vec<Made> },
}

/// A blob of guest code, compiled, and what each actor type it makes declares: what every part makes its instance
/// of the blob from. Cloning it shares the compiled code.
#[derive(Clone)]
struct Code {
    /// Each type it makes, of its blob, as the engine names it in a spawn, in the order the section lists them: freed
    /// once the blob and its actors unload.
    types: Arc<[Arc<BlobType>]>,
    /// Every code the runtime that took it in holds, without keeping them.
    codes: Weak<Codes>,
    /// What its instances are kept under in a part's [`Instances`]: a number no other code its runtime compiled has.
    key: u64,
    /// The module, with the calls out it imports linked in.
    module: InstancePre<Lending>,
    made: Arc<[DeclaredRef]>,
    /// Lazily encoded `section::Made` bytes per type shared from [`Compiled`].
    encoded_made: Arc<[OnceLock<Box<[u8]>>]>,
    /// Lazily encoded `section::of` bytes per type shared from [`Compiled`].
    section_of: Arc<[OnceLock<Box<[u8]>>]>,
}

/// Code an actor runs on, and the pin on its blob that keeps the blob while the actor runs (ADR-0009): a clone of
/// the one the engine handed as the actor began, or of its spawner's, as its blob is the same.
#[derive(Clone)]
struct Running {
    code: Code,
    /// Held for as long as the actor runs on the code, and read for which blob it is, to tell whether the actor is
    /// behind its kind's head (ADR-0054).
    pin: Bytes,
}

/// The top bit of a seat given to a guest's child, set when the seat is in another part than its parent's.
const ELSEWHERE_BIT: u64 = 1 << 63;

/// The handle a guest answers for an actor it did not take in, and writes for a child of a turn that failed, which it
/// dropped as the engine drops it.
const NO_HANDLE: u32 = u32::MAX;

impl Runtime {
    /// A host whose guests' compiled code is named to a profiler through a perf map: a spike's measure.
    ///
    /// # Panics
    ///
    /// Panics when the runtime cannot be made so.
    #[must_use]
    pub fn profiled() -> Self {
        Self::made(ProfilingStrategy::PerfMap, None)
    }

    /// A runtime as [`Default`] makes it, which also keeps each code it compiles in `dir`, the directory the host's
    /// other executors keep theirs in, and loads it from there before it compiles it. Nothing the cache fails to read
    /// or write fails a code, and the directory is made as the first code is written to it.
    ///
    /// # Panics
    ///
    /// Panics when the runtime's engine cannot be made.
    #[must_use]
    pub fn with_cache_dir(dir: PathBuf) -> Self {
        Self::made(ProfilingStrategy::None, Some(DiskCache::new(dir)))
    }

    /// A runtime on a guest engine that names its code to `profiler`, keeping what it compiles in `disk` when given one.
    fn made(profiler: ProfilingStrategy, disk: Option<DiskCache>) -> Self {
        let engine = match guest_engine(profiler) {
            Ok(engine) => engine,
            Err(error) => panic!("the actor guest runtime's engine starts: {error:#}"),
        };

        Self { engine, codes: Arc::default(), compiled: RwLock::default(), disk }
    }

    /// The engine it compiles with, and the directory it keeps what it compiles in, when it was given one: what a test
    /// compiles beside it with, to read where a code came from.
    #[cfg(test)]
    fn compiler(&self) -> (&wasmtime::Engine, Option<&DiskCache>) {
        (&self.engine, self.disk.as_ref())
    }

    /// Compiles `bytes` as guest code without taking it in under any blob id, reusing cached compiled code for the same
    /// bytes when held: refused when it is not fit to run. Holds no lock while compiling and leaks no declarations.
    fn compile_bytes(&self, bytes: &[u8]) -> Result<PreCompiled, Unfit> {
        let hash = Digest::of(bytes);
        let known = self.compiled.read().ok().and_then(|compiled| compiled.by_hash.get(&hash).cloned());
        if let Some(Compiled { module, made, .. }) = known {
            return Ok(PreCompiled::Cached { hash, module, made });
        }
        let (module, made) = self.compile_module(bytes)?;

        Ok(PreCompiled::Fresh { hash, module, made })
    }

    /// Commits `precompiled` under the blob `blob`, reusing any identical hash committed since compilation started.
    fn commit_compiled(&self, blob: BlobId, precompiled: PreCompiled) -> Code {
        let (hash, module, made) = match precompiled {
            PreCompiled::Cached { hash, module, made } => (hash, module, Ok(made)),
            PreCompiled::Fresh { hash, module, made } => (hash, module, Err(made)),
        };
        // Nothing done under the lock panics, so one poisoned holds what it held.
        let mut compiles = self.compiled.write().unwrap_or_else(PoisonError::into_inner);
        let Compiled { key, module, made, encoded_made, section_of } =
            compiles.by_hash.get(&hash).cloned().unwrap_or_else(|| {
                let made = made.unwrap_or_else(|fresh| fresh.iter().map(Made::to_declared).collect());
                compiles.keep(hash, module, made)
            });
        drop(compiles);

        let types = made.iter().map(|declared| Arc::new(BlobType { blob, declared: declared.clone() })).collect();

        Code { types, codes: Arc::downgrade(&self.codes), key, module, made, encoded_made, section_of }
    }

    /// Compiles `bytes` as guest code, and reads what it makes: refused when it is not fit to run.
    fn compile_module(&self, bytes: &[u8]) -> Result<(InstancePre<Lending>, Vec<Made>), Unfit> {
        let (module, _) = compile(&self.engine, self.disk.as_ref(), bytes)
            .map_err(|error| Unfit::Uncompiled(Str::from_args(format_args!("{error}"))))?;
        // Read from the module's own bytes, whether they were compiled now or loaded from the disk cache, and before
        // anything else it says, which a module of another ABI may say otherwise.
        let guest = guest_abi_hash(custom_section(bytes, ABI_SECTION));
        if guest != Some(GUEST_ABI_HASH) {
            return Err(Unfit::AbiMismatch { guest, host: GUEST_ABI_HASH });
        }
        let section = custom_section(bytes, section::NAME).ok_or(Unfit::Undeclared)?;
        let mut budget = Budget::new(1 << 20);
        let made = section::read(section, &mut budget)?;
        for &export in GUEST_EXPORTS {
            let has = module.get_export(export).is_some();
            if !has {
                return Err(Unfit::Unexported(Str::from_static(export)));
            }
        }
        let module = calls_out(&self.engine)
            .and_then(|linker| linker.instantiate_pre(&module))
            .map_err(|error| Unfit::Unlinked(Str::from_args(format_args!("{error}"))))?;

        Ok((module, made))
    }
}

impl Compiles {
    /// Keeps `module`, the code of the bytes whose hash is `hash`, which makes `made`, under a key no code compiled
    /// before took.
    fn keep(&mut self, hash: Digest, module: InstancePre<Lending>, made: Arc<[DeclaredRef]>) -> Compiled {
        let count = made.len();
        let encoded_made: Arc<[OnceLock<Box<[u8]>>]> = (0..count).map(|_| OnceLock::new()).collect();
        let section_of: Arc<[OnceLock<Box<[u8]>>]> = (0..count).map(|_| OnceLock::new()).collect();
        let compiled = Compiled { key: self.count, module, made, encoded_made, section_of };
        self.count += 1;
        self.by_hash.insert(hash, compiled.clone());

        compiled
    }
}

impl Code {
    /// The type it makes of the kind `kind`.
    fn of_kind(&self, kind: &KindName) -> Option<Arc<BlobType>> {
        self.types.iter().find(|made| made.declared.name() == kind).cloned()
    }

    /// The type it makes of the kind `kind` and its lazily cached `section::of` bytes.
    fn of_kind_with_section(&self, kind: &KindName) -> Option<(Arc<BlobType>, &[u8])> {
        let index = self.types.iter().position(|made| made.declared.name() == kind)?;
        let declared_bytes = self.section_of[index].get_or_init(|| section::of(&self.made[index]).into_boxed_slice());

        Some((Arc::clone(&self.types[index]), declared_bytes))
    }

    /// Lazily cached encoded `section::Made` bytes for `kind` in this compiled module.
    fn encoded_made_of_kind(&self, kind: &KindName) -> Option<&[u8]> {
        let index = self.types.iter().position(|made| made.declared.name() == kind)?;
        let encoded = self.encoded_made[index]
            .get_or_init(|| to_bytes(&section::to_made(&self.made[index])).unwrap_or_default().into_boxed_slice());

        (!encoded.is_empty()).then_some(encoded)
    }

    /// Which of the types it makes is the one of id `kind`, and what it declares.
    fn made_of(&self, kind: KindId) -> Option<(u32, DeclaredRef)> {
        let of = self.made.iter().position(|declared| declared.id() == kind)?;

        Some((u32::try_from(of).ok()?, self.made[of].clone()))
    }

    /// Its instance in the part whose `instances` are lent: loaded there by the first of its actors to want it.
    fn instance<'i>(&self, instances: &'i mut Instances) -> &'i mut Instance {
        let read_limit = instances.read_limit();

        instances.get_or_load(self.key, |number| Instance::load(self, read_limit, number))
    }
}

impl Guests for Runtime {
    fn min_wasm_stack_bytes(&self) -> usize {
        GUEST_MAX_WASM_STACK_BYTES
    }

    fn compile(&self, bytes: &[u8]) -> Result<CompiledCode, Unfit> {
        self.compile_bytes(bytes).map(CompiledCode::new)
    }

    fn commit(&self, code: BlobId, bytes: &[u8], compiled: CompiledCode) -> Result<(), Unfit> {
        let precompiled = match compiled.downcast::<PreCompiled>() {
            Ok(precompiled) => precompiled,
            Err(_) => self.compile_bytes(bytes)?,
        };
        let committed = self.commit_compiled(code, precompiled);
        if let Ok(mut codes) = self.codes.write() {
            codes.insert(code, committed);
        }

        Ok(())
    }

    fn load(&self, code: BlobId, bytes: &[u8]) -> Result<(), Unfit> {
        let compiled = Guests::compile(self, bytes)?;

        Guests::commit(self, code, bytes, compiled)
    }

    /// Lets go of the blob's code, and of its bytes' compiled code once no blob of those bytes is left: code put again
    /// and again as it is changed would otherwise keep every compiled version for as long as the runtime runs.
    fn unload(&self, code: BlobId) {
        let Ok(mut codes) = self.codes.write() else {
            return;
        };
        let Some(gone) = codes.remove(&code) else {
            return;
        };
        let is_held = codes.values().any(|held| held.key == gone.key);
        drop(codes);
        // The same bytes put while this lets go of them may be compiled again, under a key of their own: their actors
        // then run in instances of their own, which nothing shares.
        if !is_held && let Ok(mut compiled) = self.compiled.write() {
            compiled.by_hash.retain(|_, compiled| compiled.key != gone.key);
        }
    }

    fn made(&self, code: BlobId, declared: &'static Declared) -> Option<Arc<BlobType>> {
        let codes = self.codes.read().ok()?;

        codes.get(&code)?.types.iter().find(|made| *made.declared == *declared).cloned()
    }

    fn named(&self, code: BlobId, kind: &KindName) -> Option<Arc<BlobType>> {
        let codes = self.codes.read().ok()?;

        codes.get(&code)?.of_kind(kind)
    }

    fn types(&self, code: BlobId) -> Option<Arc<[DeclaredRef]>> {
        let codes = self.codes.read().ok()?;

        codes.get(&code).map(|code| Arc::clone(&code.made))
    }

    fn kinds(&self, code: BlobId) -> Vec<KindName> {
        let Ok(codes) = self.codes.read() else {
            return Vec::new();
        };
        let Some(code) = codes.get(&code) else {
            return Vec::new();
        };
        let mut kinds: Vec<KindName> = code.types.iter().map(|made| made.declared.name().clone()).collect();
        kinds.sort();
        kinds.dedup();

        kinds
    }

    /// Begins the child in its part's instance of the blob: its `begin` runs there, handed where it stands and its
    /// config, and what it asked for is read back as a root's or a child's `begin` is (ADR-0015). Refused while that
    /// instance is lent to a call into it that is under way.
    fn begin(
        &self,
        pin: &Bytes,
        made: &Arc<BlobType>,
        config: &[u8],
        birth: Birth<'_>,
    ) -> Result<Box<dyn Runs>, Refused> {
        let (blob, declared) = (pin.id(), made.declared.clone());
        let code = self.codes.read().ok().and_then(|codes| codes.get(&blob).cloned()).ok_or(Refused::NotMade)?;
        let running = Running { code, pin: pin.clone() };
        let code = &running.code;
        let (of, _) = code.made_of(declared.id()).ok_or(Refused::NotMade)?;
        let Birth { me, path, above, table, asked, instances, refers, keeping, defers, .. } = birth;
        let parent = match above {
            Above::Chassis => Parent::Chassis,
            Above::Actor(above, _) | Above::Elsewhere(above) => {
                Parent::Beneath { id: above.id.bits(), seat: above.seat.number() }
            }
        };
        let born = to_bytes(&Born { path: path.clone(), parent }).map_err(|_| Refused::NotMade)?;
        let handed: Vec<u8> = count(born.len()).to_le_bytes().into_iter().chain(born).chain(config.to_vec()).collect();

        let read_limit = instances.read_limit();
        let mut held = instances.lend(code.key, |number| Instance::load(code, read_limit, number))?;
        let most_kept_bytes = asked.most_kept_bytes();
        // A reference the child's `begin` reads to a sibling its spawner's turn stood up before it is proven against
        // that turn's children, as a native read is.
        let (seats, puts, gifts, stood) = asked.lent_to_child();
        let holds = Holds { keeping: &mut *keeping, gifts };
        let reads = Reads { table, made: &(), seats, puts, holds, most_kept_bytes };
        // What the config refers to is offered to the call, as the child takes references of its own to it.
        let offered = refers.iter().map(|(_, pin)| pin.clone()).collect();
        let mut given = Given { offered, ..Given::default() };
        let mut holdings = mem::take(&mut held.holdings);
        // A `begin` runs no batch, so no sender's type is asked of it.
        let lent = (&holdings, &[][..], stood);
        let mut answering = Answering::of(reads, instances, &running, &mut given, lent, defers, me);
        let began = held.begin(of, me, &handed, &mut answering);
        let began = began.and_then(|began| held.take_pins(&began.1, &mut holdings, &mut given).map(|()| began));
        let began = began.and_then(|began| held.take_holders(&began.1, &[me]).map(|()| began));
        held.holdings = holdings;
        // A child seated in another part than the one it began in is taken out, to be taken into its own part's
        // instance on its first batch, as a child its guest spawned is. A blocking child is taken out wherever it sits,
        // into an instance of its own, apart from every part's (ADR-0072).
        let is_in_part = asked.seats_mut().is_own(me.seat);
        let is_here = is_in_part && !declared.is_blocking();
        let mut hosted = Hosted::beginning(me, path, above, table, asked, &declared, keeping);
        let replayed = began.and_then(|(handle, wrote)| {
            let Instance { number, store, memory, actors, holdings, .. } = &mut *held;
            let data = memory.data(&*store);
            let ends = TurnEnds::default();
            let living = (*number, actors);
            let replayed = replay::replay(data, &running, &wrote, 0, ends, &mut given, holdings, living, &mut hosted)?;
            Ok((handle, replayed))
        });
        given.give_back(|seat| hosted.give_back(seat));
        let (handle, (began, _)) = match replayed {
            Ok(replayed) => replayed,
            Err(broke) => {
                // A `begin` that broke ends every actor in the instance, as a turn that broke does (ADR-0015).
                if let Some(detail) = held.last_trap.take() {
                    hosted.log(me, Level::Error, &detail);
                }
                hosted.broken(broke, held.actors.iter().copied());
                instances.drop_instance::<Instance>(code.key);
                return Err(Refused::Began(broke.fault()));
            }
        };
        if let Err(fault) = began {
            instances.put_back(code.key, held);
            return Err(Refused::Began(fault));
        }
        let lives = if is_here {
            held.actors.push(me);
            Lives::In { handle, instance: held.number }
        } else {
            match held.take_out(handle) {
                Ok(lives) => lives,
                Err(broke) => {
                    // A call that broke taking the actor out ends every other actor in the instance, as a `begin`
                    // that broke does.
                    if let Some(detail) = held.last_trap.take() {
                        hosted.log(me, Level::Error, &detail);
                    }
                    hosted.broken(broke, held.actors.iter().copied());
                    instances.drop_instance::<Instance>(code.key);
                    return Err(Refused::Began(broke.fault()));
                }
            }
        };
        instances.put_back(code.key, held);

        let given = Given::default();

        Ok(Box::new(Guest { running, me, lives, declared, ran: Ran::Nothing, given }))
    }
}

/// The names of the top-level fields of `new`, an actor's state schema in the code it moves onto, that `old`, its
/// schema in the code it ran, lacks: the fields the new code was handed absent and worked out, as the move logs them
/// (ADR-0054). None when either is not a struct's, whose fields have no names.
fn absent(old: &SchemaNodes, new: &SchemaNodes) -> Vec<String> {
    let (SchemaNode::Struct { fields: was, .. }, SchemaNode::Struct { fields: now, .. }) = (old.root(), new.root())
    else {
        return Vec::new();
    };

    now.iter()
        .filter(|field| was.iter().all(|had| had.name != field.name))
        .map(|field| String::from(&*field.name))
        .collect()
}

/// What the first custom section named `name` of the module `bytes` holds, when it has one.
fn custom_section<'b>(bytes: &'b [u8], name: &str) -> Option<&'b [u8]> {
    for payload in wasmparser::Parser::new(0).parse_all(bytes) {
        if let Ok(wasmparser::Payload::CustomSection(custom)) = payload
            && custom.name() == name
        {
            return Some(custom.data());
        }
    }

    None
}
