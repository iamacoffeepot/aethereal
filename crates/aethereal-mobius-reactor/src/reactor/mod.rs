//! `Reactor`: a stateless policy an author implements, run once for each entry of the kinds it subscribes to
//! (ADR-0065, §4).

mod env;
mod run;

pub use env::{QueryError, ReactorEnv};
pub use run::ReactorRun;

use crate::{ReactorName, ViewName};
use aethereal_data::KindKey;
use aethereal_mobius_journal::Entry;
use aethereal_mobius_program::FaultError;
use core::future::Future;

/// A policy over the journal: run on each committed entry of a kind it subscribes to, it reads artifacts, queries the
/// views it declares, and emits what follows from the entry, as one batch its host commits with the entry it reacted
/// to (ADR-0065).
///
/// It is stateless: each reaction is made with [`Default`], in an instance of its own, so what it knows of the past it
/// asks of a view. Every view it [`READS`](Reactor::READS) has folded through the entry before it runs, so what it
/// queries is the state as of that entry. A reaction that returns a [`FaultError`] emits nothing, and its host records
/// a [`ReactorFault`](crate::ReactorFault).
///
/// ```rust
/// use aethereal_data::{Kind, KindKey, Plain};
/// use aethereal_mobius_journal::Entry;
/// use aethereal_mobius_program::FaultError;
/// use aethereal_mobius_reactor::{Reactor, ReactorEnv, ReactorName, ViewName};
///
/// #[derive(Plain)]
/// #[kind(name = "example.reactor.ping")]
/// struct Ping;
///
/// #[derive(Plain)]
/// #[kind(name = "example.reactor.pong")]
/// struct Pong;
///
/// #[derive(Default)]
/// struct Answer;
///
/// impl Reactor for Answer {
///     const NAME: ReactorName = ReactorName::new("answer");
///     const SUBSCRIBES: &'static [KindKey] = &[Ping::KEY];
///     const READS: &'static [ViewName] = &[];
///
///     async fn react(&self, _: &Entry, env: &mut ReactorEnv) -> Result<(), FaultError> {
///         Ok(env.emit(&Pong)?)
///     }
/// }
/// ```
pub trait Reactor: Default {
    /// Its name within its bundle.
    const NAME: ReactorName;
    /// What it does, for a reader of its bundle's manifest.
    const DOC: &'static str = "";
    /// The kinds of the events it reacts to: its host runs it on no other.
    const SUBSCRIBES: &'static [KindKey];
    /// The views it queries: each has folded through the entry before it runs, and its host fails a reaction that
    /// asks any other.
    const READS: &'static [ViewName];

    /// Reacts to `entry`, reading, querying, staging, and emitting through `env`.
    fn react(&self, entry: &Entry, env: &mut ReactorEnv) -> impl Future<Output = Result<(), FaultError>>;
}
