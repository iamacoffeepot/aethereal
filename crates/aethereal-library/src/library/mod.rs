//! The library root: the engine's one publisher, the head of every kind it has published, and where it stands as the
//! program starts (ADR-0054).

mod compiler;
mod defaults;
mod hook;
mod publish;
mod stage;
mod start;
#[cfg(test)]
mod tests;

pub use compiler::{CodeCompiled, CodeCompiler, CompileCode};

use crate::{
    BytesPublished, BytesStaged, Defaulted, Defaults, HeadBytes, ModulesPublished, PublishBytes, PublishHook,
    PublishModules, PublishSynced, ReadHeadBytes, RegisterPublishHook, StageBytes,
};
use aethereal_actor::{
    ActorRef, Answered, Beginning, Bytes, CompiledCode, Ended, Fault, Given, Handle, Held, ProtocolRef, Publisher,
    Refused, Reply, Spawn, Turn, actor, path,
};
use aethereal_data::{Bound, FilePath, KindName, Plain};
use aethereal_files::{FileRead, Files, FilesListed, ListFiles, Mount};
use std::collections::BTreeMap;

/// The compilers of one batch, by the place of the module each compiles.
type Compilers = BTreeMap<u32, ActorRef<CodeCompiler>>;

/// What the library is made from: the engine's one publisher, which its chassis hands it as it bootstraps (ADR-0054).
#[derive(Bound)]
#[kind(name = "aether.library.config")]
pub struct LibraryConfig {
    pub publisher: Given<Publisher>,
}

/// The program's code: a singleton root that holds the engine's one publisher and says which blob each kind's head is
/// (ADR-0054). A program lists it after `Files`, with nothing to set. It has no children.
///
/// As it begins it lists `Code`, reads every module there, compiles them apart from the steps, each on a
/// [`CodeCompiler`] of its own, and publishes them as one group: the head of every kind each makes. Two modules that make one kind, a module the guests' host refuses, and a
/// listing or a read that fails each stop the program as it starts, logged naming the modules, as a refused tool offer
/// does: the code a program runs is fixed where it is built, so each is a program built wrong. Once `Code` is published
/// it is open: it takes [`Defaults`], for the kinds that have no head, and publishes modules of `Code` again, as one
/// group, for a [`PublishModules`], or modules sent as blobs, for a [`PublishBytes`], compiling every module apart from
/// the steps before committing and publishing.
#[derive(Bound)]
#[kind(name = "aether.library")]
pub struct Library {
    publisher: Handle<Publisher>,
    /// Each kind it has published code for: every kind with a head, as it holds the engine's one publisher.
    heads: BTreeMap<KindName, Bytes>,
    /// Latest engine publish number issued by [`Self::publish`], or `0` before any group has been published.
    last_publish: u64,
    /// Registered publish-barrier hook, watched so its ending clears it automatically.
    hook: Option<ProtocolRef<PublishHook>>,
    /// In-flight publish replies held until the registered [`PublishHook`] answers [`PublishSynced`].
    syncing: BTreeMap<u64, PendingSync>,
    stage: Stage,
    /// Defaults currently compiling or syncing, and those queued behind them in arrival order, once `Code` is published.
    defaulting: Defaulting,
    /// The publishes asked of it while it is open, each by the number it gave it.
    publishing: BTreeMap<u64, Publishing>,
    /// Unpromoted module compiles asked via [`StageBytes`], each by the number it gave it.
    staging: BTreeMap<u64, Staging>,
    /// The number of the next read, compile, or hook-sync batch it asks for, or of the next compiler it stands up.
    next: u64,
}

/// Where the library stands as the program starts.
#[derive(Bound)]
enum Stage {
    /// Listing `Code`: the defaults asked meanwhile, in the order asked.
    Listing(Vec<Deferred>),
    /// Reading the modules `Code` lists.
    Reading(Reading),
    /// Compiling the modules read from `Code` off the step thread before committing and publishing them.
    Compiling(CompilingStart),
    /// Waiting on the registered [`PublishHook`] to confirm the initial `Code` publish.
    Syncing { deferred: Vec<Deferred> },
    /// `Code` is published: defaults are taken, and modules published, as they are asked.
    Open,
    /// `Code` could not be published, and the program stops.
    Stopped,
}

/// The modules of `Code` as the library reads them as the program starts.
#[derive(Bound)]
struct Reading {
    /// The modules read so far.
    read: Vec<Module>,
    /// How many are still being read.
    left: u32,
    /// The defaults asked meanwhile, in the order asked.
    deferred: Vec<Deferred>,
}

/// The modules of `Code` as the library compiles them off the step thread as the program starts.
#[derive(Bound)]
struct CompilingStart {
    /// The modules read from `Code`, sorted by path.
    modules: Vec<Module>,
    /// The compilers still compiling, each by its module's place in `modules`.
    compilers: Compilers,
    /// The compiled modules received so far, each by its module's place in `modules`.
    compiled: BTreeMap<u32, Handle<CompiledCode>>,
    /// The defaults asked meanwhile, in the order asked.
    deferred: Vec<Deferred>,
}

/// A module of `Code`, read.
#[derive(Bound)]
struct Module {
    path: FilePath,
    blob: Bytes,
}

/// Where the library stands on [`Defaults`] once `Code` is published.
#[derive(Bound)]
enum Defaulting {
    /// No defaults are currently compiling or syncing.
    Idle,
    /// One defaults request is compiling, with any asked meanwhile queued behind it in arrival order.
    Compiling { active: CompilingDefaults, queued: Vec<Deferred> },
    /// One defaults request published and is waiting on [`PublishHook`], with later defaults queued behind it.
    Syncing { queued: Vec<Deferred> },
}

/// Caller or startup phase waiting on the registered [`PublishHook`] to answer [`PublishSynced`].
#[derive(Bound)]
enum PendingSync {
    /// Initial `Code` mount publish during startup (`Stage::Syncing`).
    Start,
    /// A [`Defaults`] request holding its reply until daemons confirm ready.
    Defaults { held: Held<Defaulted>, published: u32, kept: u32 },
    /// A [`PublishModules`] request holding its success reply until daemons confirm ready.
    Modules { held: Held<ModulesPublished>, publish: u64, modules: Vec<Bytes>, made: Bytes },
    /// A [`PublishBytes`] request holding its success reply until daemons confirm ready.
    Bytes { held: Held<BytesPublished>, publish: u64, made: Bytes },
    /// Catch-up sync sent when a [`PublishHook`] registered after code had already been published.
    CatchUp,
}

/// Correlation context for an in-flight [`SyncPublish`](crate::SyncPublish) ask to the registered [`PublishHook`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.library.sync_context")]
pub struct SyncContext {
    serial: u64,
}

/// A defaults request whose modules are compiling off the step thread.
#[derive(Bound)]
struct CompilingDefaults {
    number: u64,
    held: Held<Defaulted>,
    modules: Vec<Bytes>,
    /// The compilers still compiling, each by its module's place in `modules`.
    compilers: Compilers,
    /// The compiled modules received so far, each by its module's place in `modules`.
    compiled: BTreeMap<u32, Handle<CompiledCode>>,
}

/// An unpromoted module compile asked via [`StageBytes`]: held while compiled off the step thread.
#[derive(Bound)]
struct Staging {
    held: Held<BytesStaged>,
    module: Bytes,
}

/// A publish asked while the library is open: held while its modules are read, for modules of `Code`, then compiled.
#[derive(Bound)]
struct Publishing {
    answering: Answering,
    phase: PublishPhase,
}

/// What a publish asked while open was asked as, and so how it is answered.
#[derive(Bound)]
enum Answering {
    /// A [`PublishModules`]: the modules at `paths` in `Code`, each read before any is compiled.
    Paths { held: Held<ModulesPublished>, paths: Vec<FilePath> },
    /// A [`PublishBytes`]: the modules sent, compiled at once.
    Bytes { held: Held<BytesPublished> },
}

/// Where a publish asked while open stands: reading its modules from `Files`, then compiling them off the step thread.
#[derive(Bound)]
enum PublishPhase {
    /// Reading the modules at the paths of a [`PublishModules`]: the ones read so far, each by its place in them.
    Reading(BTreeMap<u32, Bytes>),
    /// Compiling every module of `modules` off the step thread before committing and publishing the group.
    Compiling { modules: Vec<Bytes>, compilers: Compilers, compiled: BTreeMap<u32, Handle<CompiledCode>> },
}

/// Defaults asked before `Code` was published, or while earlier defaults are compiling: held, and taken in order.
#[derive(Bound)]
struct Deferred {
    held: Held<Defaulted>,
    modules: Vec<Bytes>,
}

/// What the library keeps for its listing of `Code` as it begins.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.library.listing")]
pub struct Listing;

/// What the library keeps for a read of a module of `Code`: what it reads it for.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.library.reading_module")]
pub enum ReadingModule {
    /// To publish as the program starts: the module's path.
    Starting { path: FilePath },
    /// To publish while it is open, for the publish asked under `number`: the module at `place` in its paths.
    Publishing { number: u64, place: u32 },
}

/// What the library keeps for an ask of a compiler: what it compiles the module for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.library.compiling_module")]
pub enum CompilingModule {
    /// To publish as the program starts: the module at `place` in the sorted modules read from `Code`.
    Starting { place: u32 },
    /// To publish as defaults under `number`: the module at `place` in its modules.
    Defaulting { number: u64, place: u32 },
    /// To publish while open, for the publish asked under `number`: the module at `place` in its paths, or in the
    /// modules sent.
    Publishing { number: u64, place: u32 },
    /// To stage without publishing, for the [`StageBytes`] asked under `number`.
    Staging { number: u64 },
}

/// The library is a root, listed by the program.
#[actor(depends(Files), spawns(CodeCompiler))]
impl Library {
    fn begin(config: LibraryConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        let publisher = turn.take(config.publisher)?;
        turn.to(path::<Files>(())).ask(&ListFiles { mount: Mount::code() }, &Listing)?;

        Ok(Self {
            publisher,
            heads: BTreeMap::new(),
            last_publish: 0,
            hook: None,
            syncing: BTreeMap::new(),
            stage: Stage::Listing(Vec::new()),
            defaulting: Defaulting::Idle,
            publishing: BTreeMap::new(),
            staging: BTreeMap::new(),
            next: 0,
        })
    }

    /// `Code` listed: each module read, or `Code` published at once when it holds none.
    #[answer]
    fn files_listed(
        &mut self,
        answered: (Answered<FilesListed>, Listing),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        self.handle_files_listed(answered, turn)
    }

    /// A module of `Code` read, for what it was read for.
    #[answer]
    fn file_read(
        &mut self,
        (answered, reading): (Answered<FileRead>, ReadingModule),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        match reading {
            ReadingModule::Starting { path } => self.read_as_starting(path, answered, turn),
            ReadingModule::Publishing { number, place } => self.read_to_publish(number, place, answered, turn),
        }
    }

    /// A module compiled apart from the steps, for what it was compiled for.
    #[answer]
    fn code_compiled(
        &mut self,
        (answered, compiling): (Answered<CodeCompiled>, CompilingModule),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        match compiling {
            CompilingModule::Starting { place } => self.compiled_as_starting(place, answered, turn),
            CompilingModule::Defaulting { number, place } => self.compiled_for_defaults(number, place, answered, turn),
            CompilingModule::Publishing { number, place } => self.compiled_to_publish(number, place, answered, turn),
            CompilingModule::Staging { number } => self.compiled_to_stage(number, answered, turn),
        }
    }

    /// Taken once `Code` is published, in arrival order; held until then while it starts, so `Code` comes first; and
    /// answered that it stopped once it has.
    #[request]
    fn defaults(&mut self, defaults: Defaults, turn: &mut Turn<'_, Self>) -> Result<Reply<Defaulted>, Fault> {
        self.handle_defaults(defaults, turn)
    }

    /// Reads and compiles the modules, once `Code` is published: answered once each is compiled and published, or one
    /// is refused.
    #[request]
    fn publish_modules(
        &mut self,
        publish_modules: PublishModules,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Reply<ModulesPublished>, Fault> {
        self.handle_publish_modules(publish_modules, turn)
    }

    /// Compiles the modules sent, once `Code` is published: answered once each is compiled and published, or one is
    /// refused.
    #[request]
    fn publish_bytes(
        &mut self,
        publish_bytes: PublishBytes,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Reply<BytesPublished>, Fault> {
        self.handle_publish_bytes(publish_bytes, turn)
    }

    /// Compiles a guest module off the step thread and commits it under its blob id without publishing any head.
    #[request]
    fn stage_bytes(&mut self, stage_bytes: StageBytes, turn: &mut Turn<'_, Self>) -> Result<Reply<BytesStaged>, Fault> {
        self.handle_stage_bytes(stage_bytes, turn)
    }

    /// Returns the raw module [`Bytes`] currently backing `kind`'s published head, if any.
    #[request]
    fn read_head_bytes(&mut self, ReadHeadBytes { kind }: ReadHeadBytes) -> Result<HeadBytes, Fault> {
        Ok(match self.heads.get(&kind) {
            Some(module) => HeadBytes::Found { module: module.clone() },
            None => HeadBytes::NotFound,
        })
    }

    /// Registers a [`PublishHook`] barrier that confirms each publish group before callers receive `Published`/`Taken`.
    #[tell]
    fn register_publish_hook(&mut self, request: RegisterPublishHook, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.handle_register_publish_hook(request, turn)
    }

    /// Resolves a publish waiting on the registered [`PublishHook`].
    #[answer]
    fn publish_synced(
        &mut self,
        (answered, context): (Answered<PublishSynced>, SyncContext),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        self.handle_publish_synced(context.serial, answered, turn)
    }

    /// Clears the registered [`PublishHook`] when that actor ends.
    #[ended]
    fn ended(&mut self, ended: Ended) -> Result<(), Fault> {
        self.handle_ended(&ended);

        Ok(())
    }
}

impl Library {
    /// Allocates the next batch number for a publish or defaults compile.
    fn next_number(&mut self) -> u64 {
        let number = self.next;
        self.next += 1;

        number
    }

    /// Publishes `group` as one group, the head of every kind of `kinds`, the kinds its modules make, and answers with
    /// the number the engine gives the publish.
    ///
    /// # Errors
    ///
    /// Why the engine refused it, as `turn.publish` says.
    fn publish(
        &mut self,
        group: &[Bytes],
        kinds: impl IntoIterator<Item = (KindName, Bytes)>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(u64, Vec<KindName>), Refused> {
        let publish = turn.publish(&self.publisher, group)?;
        let mut published = Vec::new();
        for (kind, blob) in kinds {
            published.push(kind.clone());
            self.heads.insert(kind, blob);
        }
        published.sort();
        published.dedup();
        self.last_publish = publish;

        Ok((publish, published))
    }

    /// Whether code has been published for `kind`.
    fn has_head(&self, kind: &KindName) -> bool {
        self.heads.contains_key(kind)
    }

    /// Discards every compiled module handle in `compiled`, removing each from this actor's keeping.
    fn discard_all(compiled: BTreeMap<u32, Handle<CompiledCode>>, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        for handle in compiled.into_values() {
            turn.discard_code(handle)?;
        }

        Ok(())
    }

    /// Stands up a compiler for each of `modules`, each asked to compile its module for what `compiling` says of its
    /// place among them, and answers with each by its place. A compiler refused its seat stops those stood up before
    /// it, and is answered with its place and why, for its batch to be refused as one whose module did not compile.
    ///
    /// # Errors
    ///
    /// Why an ask could not be written.
    fn compile_all<'m>(
        &mut self,
        modules: impl IntoIterator<Item = &'m Bytes>,
        compiling: impl Fn(u32) -> CompilingModule,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Result<Compilers, (u32, Refused)>, Fault> {
        let mut compilers = BTreeMap::new();
        for (place, code) in (0..).zip(modules) {
            let key = self.next_number();
            let compiler = match turn.spawn::<CodeCompiler>(&key, CodeCompiler) {
                Ok(compiler) => compiler,
                Err(refused) => {
                    Self::stop_compilers(compilers, turn)?;
                    return Ok(Err((place, refused)));
                }
            };
            turn.to(compiler).ask(&CompileCode { code: code.clone() }, &compiling(place))?;
            compilers.insert(place, compiler);
        }

        Ok(Ok(compilers))
    }

    /// Asks each of `compilers` to stop, as its batch will not be committed: one not yet begun compiles nothing, and
    /// one under way hands nothing back.
    ///
    /// # Errors
    ///
    /// Why an ask could not be written.
    fn stop_compilers(compilers: Compilers, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        for compiler in compilers.into_values() {
            turn.interrupt(compiler)?;
        }

        Ok(())
    }

    /// Stops every compiler still compiling in `compilers` and discards every compiled module already received in
    /// `compiled`.
    fn cancel_and_discard(
        compilers: Compilers,
        compiled: BTreeMap<u32, Handle<CompiledCode>>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        Self::stop_compilers(compilers, turn)?;

        Self::discard_all(compiled, turn)
    }
}
