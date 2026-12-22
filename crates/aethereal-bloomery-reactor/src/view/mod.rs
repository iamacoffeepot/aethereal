//! `View`: a shared, long-lived projection an author implements, and `ViewEnv`, what its fold reads through (ADR-0065,
//! §3).

mod run;

pub use run::ViewRun;

use crate::exchange::{Ask, Shared, read_batch_through, read_through};
use crate::wire::ViewFoldResume;
use crate::{SchemaLookup, SubscriptionSet, ViewName};
use aethereal_bloomery_journal::{Entry, ErasedRef, Journaled, Ref};
use aethereal_bloomery_program::{FaultError, FetchedBatch, ReadBatch, ReadError};
use aethereal_data::{Bare, Decode, Encode, Kind, KindId, SchemaNodes, text};
use alloc::collections::BTreeMap;
use alloc::rc::Rc;
use alloc::vec::Vec;
use core::cell::RefCell;
use core::future::Future;

/// A projection of the journal: state folded from the entries of the kinds it subscribes to, read by queries
/// (ADR-0065).
///
/// One instance serves every reader, folding each entry once, so it keeps what answers its queries and nothing more:
/// indexes, counts, and references, never an artifact's body, which it reads again when it needs it. It begins as its
/// [`Default`]. A fold that fails leaves the view's state no longer the fold of its entries, so its host stops it and
/// records a [`ViewFault`](crate::ViewFault).
///
/// A view that subscribes to items folds through [`dispatch_fold`](crate::dispatch_fold), which hands each entry,
/// decoded, to its [`OnFold`](crate::OnFold) handler of each item the entry matches; this one subscribes to nothing,
/// and counts what it is handed.
///
/// ```rust
/// use aethereal_data::Plain;
/// use aethereal_bloomery_journal::Entry;
/// use aethereal_bloomery_program::FaultError;
/// use aethereal_bloomery_reactor::{View, ViewEnv, ViewName};
///
/// #[derive(Plain)]
/// #[kind(name = "example.view.count")]
/// struct Count;
///
/// #[derive(Plain)]
/// #[kind(name = "example.view.counted")]
/// struct Counted(u64);
///
/// #[derive(Default)]
/// struct Entries(u64);
///
/// impl View for Entries {
///     const NAME: ViewName = ViewName::new("entries");
///
///     type Subscribes = ();
///     type Query = Count;
///     type Answer = Counted;
///
///     async fn fold(&mut self, _: &Entry, _: &mut ViewEnv) -> Result<(), FaultError> {
///         self.0 += 1;
///         Ok(())
///     }
///
///     fn query(&self, _: &Count) -> Result<Counted, FaultError> {
///         Ok(Counted(self.0))
///     }
/// }
/// ```
pub trait View: Default {
    /// Its name within its bundle.
    const NAME: ViewName;
    /// What it projects, for a reader of its bundle's manifest.
    const DOC: &'static str = "";

    /// The event kinds and produced artifact kinds it folds as a plain Rust tuple — e.g.
    /// `(Event<Bump>, Artifact<Doubled>)`. Its host hands it no other entries.
    type Subscribes: SubscriptionSet;
    /// What it is asked.
    type Query: Kind + Decode<Bare> + Encode<Bare>;
    /// What it answers.
    type Answer: Kind + Encode<Bare> + Decode<Bare>;

    /// Folds `entry`, one of the kinds it subscribes to, into its state, reading cited artifacts through `env`: in most
    /// views, by handing it to [`dispatch_fold`](crate::dispatch_fold).
    fn fold(&mut self, entry: &Entry, env: &mut ViewEnv) -> impl Future<Output = Result<(), FaultError>>;

    /// Answers `query` from its state as folded so far.
    fn query(&self, query: &Self::Query) -> Result<Self::Answer, FaultError>;

    /// Its state as bytes, for a host to restore a view of the same code from without folding again: none when it
    /// keeps no snapshots.
    fn snapshot(&self) -> Option<Vec<u8>> {
        None
    }

    /// Takes the state `bytes`, which its [`snapshot`](View::snapshot) wrote, in place of its own.
    fn restore(&mut self, _bytes: &[u8]) -> Result<(), FaultError> {
        Err(FaultError::new(text!("snapshots are not implemented for this view")))
    }
}

/// A view's fold's environment: the way its reads reach its host (ADR-0065).
///
/// A read is a round trip: its future yields a [`ViewFoldStep::Read`](crate::ViewFoldStep::Read) out of the fold, and
/// is answered when the fold is resumed. Reading takes the environment mutably, so a fold has at most one read out at a
/// time.
/// What a view fold's round trip asks its host for.
pub enum ViewAsk {
    /// These artifacts, read in one round.
    Read(Vec<ErasedRef>),
    /// The stored schema of a prior-layout `KindId`.
    ReadSchema(KindId),
}

pub struct ViewEnv {
    exchange: Shared<ViewAsk, ViewFoldResume>,
    schemas: Rc<RefCell<BTreeMap<KindId, SchemaNodes>>>,
}

impl ViewEnv {
    /// An environment whose reads go out through `exchange`, caching fetched schemas in `schemas`.
    pub(crate) const fn new(
        exchange: Shared<ViewAsk, ViewFoldResume>,
        schemas: Rc<RefCell<BTreeMap<KindId, SchemaNodes>>>,
    ) -> Self {
        Self { exchange, schemas }
    }

    /// Reads the stored schema of `kind_id` from the journal, caching it for the lifetime of this view instance.
    pub async fn read_schema(&mut self, kind_id: KindId) -> Option<SchemaNodes> {
        if let Some(cached) = self.schemas.borrow().get(&kind_id) {
            return Some(cached.clone());
        }
        let resumed = Ask::new(&self.exchange, ViewAsk::ReadSchema(kind_id)).await;
        let ViewFoldResume::Schema(Some(schema)) = resumed else {
            return None;
        };
        self.schemas.borrow_mut().insert(kind_id, schema.clone());
        Some(schema)
    }

    /// Reads the artifact `reference` names.
    pub fn read<'env, K: Kind + Decode<Journaled> + 'env>(
        &'env mut self,
        reference: Ref<K>,
    ) -> impl Future<Output = Result<K, ReadError>> + use<'env, K> {
        let read = self.read_all(&[reference]);

        async move { read.await.into_iter().next().unwrap_or(Err(ReadError::Unanswered)) }
    }

    /// Reads every artifact in `batch` (possibly of different kinds) in one round trip.
    ///
    /// An empty batch returns immediately without a round trip.
    pub fn read_batch(&mut self, batch: ReadBatch) -> impl Future<Output = FetchedBatch> + use<'_> {
        read_batch_through(&self.exchange, batch, ViewAsk::Read, |resume| match resume {
            ViewFoldResume::Artifacts(artifacts) => Some(artifacts),
            ViewFoldResume::Schema(_) => None,
        })
    }

    /// Reads the artifacts `refs` name, in one round trip, and answers with each in their order.
    pub fn read_all<'env, K: Kind + Decode<Journaled> + 'env>(
        &'env mut self,
        refs: &[Ref<K>],
    ) -> impl Future<Output = Vec<Result<K, ReadError>>> + use<'env, K> {
        read_through(&self.exchange, refs, ViewAsk::Read, |resume| match resume {
            ViewFoldResume::Artifacts(artifacts) => Some(artifacts),
            ViewFoldResume::Schema(_) => None,
        })
    }
}

impl SchemaLookup for ViewEnv {
    async fn read_schema(&mut self, kind_id: KindId) -> Option<SchemaNodes> {
        Self::read_schema(self, kind_id).await
    }
}
