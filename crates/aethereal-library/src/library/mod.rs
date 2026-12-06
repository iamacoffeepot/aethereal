//! The library root: the engine's one publisher, the head of every kind it has published, and where it stands as the
//! program starts (ADR-0054).

mod defaults;
mod publish;
mod start;
#[cfg(test)]
mod tests;

use crate::{BytesPublished, Defaulted, Defaults, ModulesPublished, PublishBytes, PublishModules};
use aethereal_actor::{
    Answered, Beginning, Bytes, CodeCompiled, CompiledCode, Fault, Given, Handle, Held, JobId, Publisher, Refused,
    Reply, Turn, actor, path,
};
use aethereal_data::{Bound, FilePath, KindName, Plain};
use aethereal_files::{FileRead, Files, FilesListed, ListFiles, Namespace};
use std::collections::{BTreeMap, BTreeSet};

/// What the library is made from: the engine's one publisher, which its chassis hands it as it bootstraps (ADR-0054).
#[derive(Bound)]
#[kind(name = "aether.library.config")]
pub struct LibraryConfig {
    pub publisher: Given<Publisher>,
}

/// The program's code: a singleton root that holds the engine's one publisher and says which blob each kind's head is
/// (ADR-0054). A program lists it after `Files`, with nothing to set. It has no children.
///
/// As it begins it lists `Code`, reads every module there, compiles them off the step thread, and publishes them as one
/// group: the head of every kind each makes. Two modules that make one kind, a module the guests' host refuses, and a
/// listing or a read that fails each stop the program as it starts, logged naming the modules, as a refused tool offer
/// does: the code a program runs is fixed where it is built, so each is a program built wrong. Once `Code` is published
/// it is open: it takes [`Defaults`], for the kinds that have no head, and publishes modules of `Code` again, as one
/// group, for a [`PublishModules`], or modules sent as blobs, for a [`PublishBytes`], compiling every module off the
/// step thread before committing and publishing.
#[derive(Bound)]
#[kind(name = "aether.library")]
pub struct Library {
    publisher: Handle<Publisher>,
    /// Each kind it has published code for: every kind with a head, as it holds the engine's one publisher.
    heads: BTreeSet<KindName>,
    stage: Stage,
    /// Defaults currently compiling, and those queued behind them in arrival order, once `Code` is published.
    defaulting: Defaulting,
    /// The publishes asked of it while it is open, each by the number it gave it.
    publishing: BTreeMap<u64, Publishing>,
    /// The number of the next read or compile batch it asks for.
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
    /// The in-flight compile jobs, each by its module's place in `modules`.
    jobs: BTreeMap<u32, JobId>,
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
    /// No defaults are currently compiling.
    Idle,
    /// One defaults request is compiling, with any asked meanwhile queued behind it in arrival order.
    Compiling { active: CompilingDefaults, queued: Vec<Deferred> },
}

/// A defaults request whose modules are compiling off the step thread.
#[derive(Bound)]
struct CompilingDefaults {
    number: u64,
    held: Held<Defaulted>,
    modules: Vec<Bytes>,
    /// The in-flight compile jobs, each by its module's place in `modules`.
    jobs: BTreeMap<u32, JobId>,
    /// The compiled modules received so far, each by its module's place in `modules`.
    compiled: BTreeMap<u32, Handle<CompiledCode>>,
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
    Compiling { modules: Vec<Bytes>, jobs: BTreeMap<u32, JobId>, compiled: BTreeMap<u32, Handle<CompiledCode>> },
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

/// What the library keeps for a compile job: what it compiles the module for.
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
}

/// The library is a root, listed by the program.
#[actor(depends(Files))]
impl Library {
    fn begin(config: LibraryConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        let publisher = turn.take(config.publisher)?;
        turn.to(path::<Files>(())).ask(&ListFiles { namespace: Namespace::Code }, &Listing)?;

        Ok(Self {
            publisher,
            heads: BTreeSet::new(),
            stage: Stage::Listing(Vec::new()),
            defaulting: Defaulting::Idle,
            publishing: BTreeMap::new(),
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

    /// A module compiled off the step thread, for what it was compiled for.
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
        kinds: impl IntoIterator<Item = KindName>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<u64, Refused> {
        let publish = turn.publish(&self.publisher, group)?;
        self.heads.extend(kinds);

        Ok(publish)
    }

    /// Whether code has been published for `kind`.
    fn has_head(&self, kind: &KindName) -> bool {
        self.heads.contains(kind)
    }

    /// Discards every compiled module handle in `compiled`, removing each from this actor's keeping.
    fn discard_all(compiled: BTreeMap<u32, Handle<CompiledCode>>, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        for handle in compiled.into_values() {
            turn.discard_code(handle)?;
        }

        Ok(())
    }

    /// Cancels every remaining compile job in `jobs` and discards every compiled module already received in `compiled`.
    fn cancel_and_discard(
        jobs: BTreeMap<u32, JobId>,
        compiled: BTreeMap<u32, Handle<CompiledCode>>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        for job in jobs.into_values() {
            turn.cancel(job);
        }

        Self::discard_all(compiled, turn)
    }
}
