//! The program's code: the effect a sampled program asks to publish guest modules it keeps in the journal as one group,
//! the head of every kind each makes, as any actor of the engine may ask its `Library` root (ADR-0054; ADR-0064, §7).
//!
//! The program asks with a [`PublishModulesRequest`], through [`LibraryEnv::publish_modules`], naming each module by
//! its reference to a [`Blob`] the journal keeps, and is answered a [`PublishOutcome`]: the group published, and what
//! each module makes, or why nothing was. A publish moves the heads of kinds other modules made before, as a publish of
//! modules of `Code` does, and a module that is not taken in as code refuses the whole group.
//!
//! The contract is plain data a module built for WebAssembly writes and reads, over the journal's vocabulary alone,
//! with nothing of the library. What serves it is the host's: behind the `library` feature, `LibraryEffects`, which
//! reads each blob from the journal and asks `Library` on the engine's own side.

#[cfg(feature = "library")]
mod handler;

#[cfg(feature = "library")]
pub use handler::{LibraryEffects, LibraryEffectsConfig, LibraryPublishing, LibraryReading};

use aethereal_bloomery_journal::{Blob, Ref};
use aethereal_bloomery_program::{Effect, EffectError, Env, ListsEffect, Sampled};
use aethereal_data::{ActorPath, KindId, KindName, Plain, Str};
use alloc::vec::Vec;
use core::future::Future;

/// Publish `modules`, each a guest module the journal keeps as a [`Blob`], as one group, the head of every kind each
/// makes: answered with a [`PublishOutcome`] (ADR-0054; ADR-0064, §7).
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.effects.library.publish")]
pub struct PublishModulesRequest {
    pub modules: Vec<Ref<Blob>>,
}

/// A module of a published group: its place in the request's modules, and each kind it makes, sorted, whose head it
/// now is.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.effects.library.published_module")]
pub struct PublishedModule {
    pub module: u32,
    pub kinds: Vec<KindName>,
}

/// A live actor outside a group that kept it from being published: its path, and each kind, sorted, it relies on a
/// guest the group moves for that the group drops. A publish that takes in its module too, built against the group's
/// kinds, is the remedy, or, for a native actor, its end (ADR-0054).
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.effects.library.publish_holder")]
pub struct PublishHolder {
    pub path: ActorPath,
    pub kinds: Vec<KindId>,
}

/// What a publish came to. Unless it is `Published`, nothing was; each `module` is a place in the request's modules.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.effects.library.outcome")]
pub enum PublishOutcome {
    /// The group published under `publish`, the number the engine gives it, and what each module makes, in the order
    /// asked.
    Published { publish: u64, made: Vec<PublishedModule> },
    /// The journal keeps no blob the module's reference names: no artifact of its digest, or one of another kind.
    BlobMissing { module: u32 },
    /// The bytes the journal keeps for the module are not the blob it names, or do not read as one.
    BlobCorrupt { module: u32 },
    /// The guests' host refused the module: it is no module this engine runs (ADR-0015).
    Unfit { module: u32 },
    /// The module makes no actor type, so no kind's head is its.
    MakesNothing { module: u32 },
    /// Two of the modules make the kind of this name, so neither can be chosen as its head.
    Twice { kind: KindName },
    /// Live actors outside the group rely on guests it moves for kinds it drops (ADR-0054).
    Dependents { holders: Vec<PublishHolder> },
    /// The engine refused the publish, for a reason the library's log gives.
    Refused,
    /// No module was named.
    Nothing,
    /// The library is still publishing `Code` as the program starts, or stopped it as it started.
    Unopened,
    /// The host could not serve the publish, and says why: the journal or the library did not answer, or a blob did
    /// not fit in the engine's.
    Failed(Str),
}

impl Effect for PublishModulesRequest {
    type Request = Self;
    type Reply = PublishOutcome;
}

/// How a sampled program declaring [`PublishModulesRequest`] publishes guest modules: the effect, through its
/// environment.
pub trait LibraryEnv<I> {
    /// Asks the host to publish the modules `request` names as one group, and answers with what it came to. The run
    /// is held suspended, and no thread, until the host answers.
    fn publish_modules(
        &mut self,
        request: &PublishModulesRequest,
    ) -> impl Future<Output = Result<PublishOutcome, EffectError>>;
}

impl<E: ListsEffect<PublishModulesRequest, I>, I> LibraryEnv<I> for Env<Sampled<E>> {
    fn publish_modules(
        &mut self,
        request: &PublishModulesRequest,
    ) -> impl Future<Output = Result<PublishOutcome, EffectError>> {
        self.effect::<PublishModulesRequest, I>(request)
    }
}
