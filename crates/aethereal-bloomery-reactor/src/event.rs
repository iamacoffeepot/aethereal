//! A view's and a reactor's identity, the deployment that names the active ones, and the journal events the host
//! records of each reaction and fault (ADR-0065, §2).
//!
//! What is deployed is a [`ReactorSet`] artifact a `Head<ReactorSet>` points at, so adding, upgrading, or removing a
//! view or a reactor is a `HeadMoved`, with its history and rollback in the log. Each reaction the host commits ends
//! with a [`ReactorAdvanced`] in the same batch as its intents; a reaction or a fold that fails is a [`ReactorFault`]
//! or a [`ViewFault`]. None of the three is a reactor's to emit.

use crate::{Reactor, ReactorName, ViewName};
use aethereal_bloomery_journal::{Blob, ErasedRef, Ref, Seq};
use aethereal_data::{Key, Kind, Migrate, Plain, Str};
use alloc::collections::BTreeMap;

/// One view inside a compiled bundle, by content: the bundle's `.wasm` bytes as a blob, and the view's name in it
/// (ADR-0065).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Plain)]
#[kind(name = "bloomery.reactor.view_ref")]
pub struct ViewRef {
    /// The bundle's `.wasm` bytes.
    pub bundle: Ref<Blob>,
    /// The view's name in its bundle.
    pub name: ViewName,
}

/// A set of view references, or a map keyed by them, is written in the order of their bundle, then their name.
impl Key for ViewRef {}

/// One reactor inside a compiled bundle, by content: the bundle's `.wasm` bytes as a blob, the reactor's name in it,
/// and an optional static deployment configuration artifact pre-fetched once at deploy time (ADR-0065).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Plain)]
#[kind(name = "bloomery.reactor.reactor_ref")]
pub struct ReactorRef {
    /// The bundle's `.wasm` bytes.
    pub bundle: Ref<Blob>,
    /// The reactor's name in its bundle.
    pub name: ReactorName,
    /// Optional static deployment configuration artifact bound to this reactor deployment.
    pub config: Option<ErasedRef>,
}

impl ReactorRef {
    /// The reactor `R` inside `bundle`, with no static config bound.
    #[must_use]
    pub const fn of<R: Reactor>(bundle: Ref<Blob>) -> Self {
        Self { bundle, name: R::NAME, config: None }
    }

    /// This reactor reference with `config` bound as its static deployment configuration artifact.
    #[must_use]
    pub const fn with_config<K: Kind>(self, config: Ref<K>) -> Self {
        Self { config: Some(config.erase()), ..self }
    }
}

/// A set of reactor references, or a map keyed by them, is written in the order of their bundle, name, then config.
impl Key for ReactorRef {}

/// The active deployment: each view and each reactor that runs, by the name it is deployed under (ADR-0065).
///
/// A `Head<ReactorSet>` points at the one in force, so a deployment changes with a `HeadMoved`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.reactor.set")]
pub struct ReactorSet {
    /// The views, by the name each is deployed under.
    pub views: BTreeMap<ViewName, ViewRef>,
    /// The reactors, by the name each is deployed under.
    pub reactors: BTreeMap<ReactorName, ReactorRef>,
    /// Explicit per-reactor loop re-entry budgets overriding the host's default `most_loop_iterations`.
    /// Required by [`validate_reactor_set`](crate::validate_reactor_set) for any cycle in the static topology.
    pub loop_budgets: BTreeMap<ReactorName, u32>,
}

/// `reactor` finished reacting to the entry at `through`: committed in the same batch as what it emitted, so a reaction
/// is recorded once with its intents or not at all (ADR-0065).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.reactor.advanced")]
pub struct ReactorAdvanced {
    /// The reactor.
    pub reactor: ReactorName,
    /// The position of the entry it reacted to.
    pub through: Seq,
}

/// `reactor` failed to react to the entry at `entry` (ADR-0065).
#[derive(Debug, Clone, PartialEq, Eq, Plain, Migrate)]
#[kind(name = "bloomery.reactor.fault")]
pub struct ReactorFault {
    /// The reactor.
    pub reactor: ReactorName,
    /// The position of the entry it failed on.
    pub entry: Seq,
    /// Why it failed.
    pub reason: ReactorFaultReason,
    /// What failed, for a reader: cut to the host's bound on a character's boundary.
    pub detail: Str,
}

/// Why a reaction failed (ADR-0065).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.reactor.fault_reason")]
pub enum ReactorFaultReason {
    /// The bundle's blob is not in the journal.
    BundleMissing,
    /// The bundle is not a reactor module: it does not compile, imports something, lacks an export, or its
    /// `bloomery.reactors` section does not read.
    BundleInvalid,
    /// The bundle declares no reactor of the name.
    UnknownReactor,
    /// The reactor queried a view it does not declare it reads.
    UndeclaredView,
    /// The reactor emitted an event, program request, or head move not declared in its manifest.
    UndeclaredEmission,
    /// The reactor declares a static config artifact that was not bound on its `ReactorRef` or is missing from the
    /// journal.
    ConfigMissing,
    /// The static config artifact bound on `ReactorRef` does not match the reactor's declared config kind (or a config
    /// was bound for a reactor that declares none).
    ConfigInvalid,
    /// A view it reads is not deployed, or faulted.
    ViewUnavailable,
    /// The reactor staged an artifact no event it emitted reaches.
    OrphanStaged,
    /// The reactor emitted more events than a reaction may.
    IntentLimit,
    /// The entry's chain of causes is deeper than a reaction may follow.
    LoopLimit,
    /// The reactor ran out of its fuel.
    OutOfFuel,
    /// The reactor asked for more memory than it may have.
    OutOfMemory,
    /// The reactor trapped.
    Trapped,
    /// The reactor said it failed, or its output broke a rule a reaction is held to.
    Failed,
}

/// `view` failed to fold the entry at `entry` (ADR-0065).
#[derive(Debug, Clone, PartialEq, Eq, Plain, Migrate)]
#[kind(name = "bloomery.reactor.view_fault")]
pub struct ViewFault {
    /// The view.
    pub view: ViewName,
    /// The position of the entry it failed on.
    pub entry: Seq,
    /// Why it failed.
    pub reason: ViewFaultReason,
    /// What failed, for a reader: cut to the host's bound on a character's boundary.
    pub detail: Str,
}

/// Why a view's fold failed (ADR-0065).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.reactor.view_fault_reason")]
pub enum ViewFaultReason {
    /// The bundle's blob is not in the journal.
    BundleMissing,
    /// The bundle is not a view module: it does not compile, imports something, lacks an export, or its
    /// `bloomery.views` section does not read.
    BundleInvalid,
    /// The bundle declares no view of the name.
    UnknownView,
    /// The view ran out of its fuel.
    OutOfFuel,
    /// The view asked for more memory than it may have.
    OutOfMemory,
    /// The view trapped.
    Trapped,
    /// The view said it failed.
    Failed,
}
