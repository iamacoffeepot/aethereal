//! `Reactor`: a stateless policy an author implements, run once for each entry matching its declared subscriptions
//! (ADR-0065, §4).

mod env;
mod run;

pub use env::{Queries, QueryError, ReactorEnv, Requests};
pub use run::ReactorRun;

use crate::{ConfigSpec, EmissionSet, ReactorName, SubscriptionSet, ViewSet};
use aethereal_bloomery_journal::Entry;
use aethereal_bloomery_program::FaultError;
use core::future::Future;

/// A policy over the journal: run on each committed entry matching its [`Subscribes`](Reactor::Subscribes), it reads
/// artifacts, queries the views in [`Reads`](Reactor::Reads), reads its pre-fetched [`Config`](Reactor::Config), and
/// emits what [`Emits`](Reactor::Emits) declares, as one batch its host commits with the entry it reacted to
/// (ADR-0065).
///
/// It is stateless: each reaction is made with [`Default`], in an instance of its own, so what it knows of the past it
/// asks of a view. Every view it [`Reads`](Reactor::Reads) has folded through the entry before it runs, so what it
/// queries is the state as of that entry. A reaction that returns a [`FaultError`] emits nothing, and its host records
/// a [`ReactorFault`](crate::ReactorFault).
///
/// Its [`react`](Reactor::react) is [`dispatch_reaction`](crate::dispatch_reaction), which hands each entry, decoded,
/// to its [`OnReaction`](crate::OnReaction) handler of each item it subscribes to that the entry matches; a reactor
/// missing a handler for an item it subscribes to fails to build.
///
/// ```rust
/// use aethereal_data::{Migrate, Plain};
/// use aethereal_bloomery_journal::Entry;
/// use aethereal_bloomery_program::FaultError;
/// use aethereal_bloomery_reactor::{Event, OnReaction, Reactor, ReactorEnv, ReactorName, dispatch_reaction};
///
/// #[derive(Plain, Migrate)]
/// #[kind(name = "example.reactor.ping")]
/// struct Ping(u32);
///
/// #[derive(Plain)]
/// #[kind(name = "example.reactor.pong")]
/// struct Pong(u32);
///
/// #[derive(Default)]
/// struct Answer;
///
/// impl Reactor for Answer {
///     const NAME: ReactorName = ReactorName::new("answer");
///
///     type Subscribes = (Event<Ping>,);
///     type Reads = ();
///     type Emits = (Event<Pong>,);
///     type Config = ();
///
///     async fn react(&self, entry: &Entry, env: &mut ReactorEnv<Self::Reads, Self::Emits>) -> Result<(), FaultError> {
///         dispatch_reaction(self, entry, env).await
///     }
/// }
///
/// impl OnReaction<Event<Ping>> for Answer {
///     async fn on(
///         &self,
///         _: &Entry,
///         Ping(value): Ping,
///         env: &mut ReactorEnv<Self::Reads, Self::Emits>,
///     ) -> Result<(), FaultError> {
///         Ok(env.emit(&Pong(value))?)
///     }
/// }
/// ```
pub trait Reactor: Default {
    /// Its name within its bundle.
    const NAME: ReactorName;
    /// What it does, for a reader of its bundle's manifest.
    const DOC: &'static str = "";

    /// The event kinds and produced artifact kinds it reacts to as a plain Rust tuple — e.g.
    /// `(Event<Ping>, Artifact<Doubled>)`. Its host runs it on no other entries.
    type Subscribes: SubscriptionSet;
    /// The views it may query as a plain Rust tuple — e.g. `(Ledger,)`. Each has folded through the entry before the
    /// reaction runs, and querying any other view fails to build (and is refused by the host as `UndeclaredView`).
    type Reads: ViewSet;
    /// The domain events, program requests, or head moves it may emit as a plain Rust tuple — e.g.
    /// `(Event<Pong>, Request<Compile>, MovesHead<Index>)`. Emitting anything else fails to build (and is refused by
    /// the host as `UndeclaredEmission`).
    type Emits: EmissionSet;
    /// Static deployment configuration artifact bound on [`ReactorRef::config`](crate::ReactorRef::config), or `()`
    /// for none.
    type Config: ConfigSpec;

    /// Reacts to `entry`, reading, querying, staging, and emitting through `env`: in most reactors, by handing it to
    /// [`dispatch_reaction`](crate::dispatch_reaction).
    fn react(
        &self,
        entry: &Entry,
        env: &mut ReactorEnv<Self::Reads, Self::Emits, Self::Config>,
    ) -> impl Future<Output = Result<(), FaultError>>;
}
