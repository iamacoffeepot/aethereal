//! The host's vault, where the journal's entries, artifacts, and schemas are kept: a service the host serves its jobs
//! (ADR-0034, ADR-0063).

use crate::{Entry, ErasedRef, KindSchema, Seq, StagedArtifact, StagedEvent};
use aethereal_data::{Digest, KindId, KindKey};
use alloc::boxed::Box;
use alloc::vec::Vec;
use core::future::Future;
use core::pin::Pin;

/// The host could not do what was asked of the vault: its storage failed, or is not there.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Unkept;

/// An artifact the vault keeps.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Kept {
    /// The digest of its framed bytes, which names it.
    pub digest: Digest,
    /// Whether the vault did not keep it before.
    pub fresh: bool,
}

/// What an append came to, once the vault has decided it: committed whole, or refused whole, with nothing kept.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Decision {
    /// Every entry and artifact is kept: the entries at `first` to `head`, the log's new head.
    Committed {
        /// The position of the first entry appended.
        first: Seq,
        /// The log's head once they are.
        head: Seq,
    },
    /// The log's head is not the one the append expected.
    HeadMoved {
        /// The log's head.
        actual: Seq,
    },
    /// An entry or artifact cites an artifact neither the vault nor the append holds.
    DanglingRef {
        /// The reference cited.
        target: ErasedRef,
    },
    /// An entry or artifact cites an artifact the vault holds as another kind.
    KindMismatch {
        /// The reference cited.
        target: ErasedRef,
        /// The kind the vault holds the artifact as.
        actual: KindId,
    },
    /// An entry names as its cause an entry not already in the log: before the first, or past the head expected.
    InvalidCause {
        /// The position named.
        seq: Seq,
    },
}

/// An artifact, as the vault keeps it: what it recorded of its kind, and its framed bytes, unchecked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Stored {
    /// The key of its kind, as the vault recorded it.
    pub kind_key: KindKey,
    /// The id of its kind, as the vault recorded it.
    pub kind_id: KindId,
    /// Its framed bytes, as the vault holds them: the journal checks them against their digest and kind.
    pub framed: Vec<u8>,
}

/// What a lookup in the vault found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Found<T> {
    /// What it holds.
    Found(T),
    /// It holds none.
    Missing,
}

/// A page of the log, as the vault read it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EntryPage {
    /// The entries read, in order.
    pub entries: Vec<Entry>,
    /// The log's head as they were read.
    pub head: Seq,
}

/// An opening of the vault, as it does it: the log's head once it is open.
pub type VaultOpening<'a> = Pin<Box<dyn Future<Output = Result<Seq, Unkept>> + Send + 'a>>;
/// The keeping of one artifact, as the vault does it.
pub type VaultKeeping<'a> = Pin<Box<dyn Future<Output = Result<Kept, Unkept>> + Send + 'a>>;
/// An append, as the vault does it.
pub type VaultAppending<'a> = Pin<Box<dyn Future<Output = Result<Decision, Unkept>> + Send + 'a>>;
/// A read of the log, as the vault does it.
pub type VaultPaging<'a> = Pin<Box<dyn Future<Output = Result<EntryPage, Unkept>> + Send + 'a>>;
/// A read of one artifact, as the vault does it.
pub type VaultFetching<'a> = Pin<Box<dyn Future<Output = Result<Found<Stored>, Unkept>> + Send + 'a>>;
/// A batched read of multiple artifacts, as the vault does it.
pub type VaultFetchingMany<'a> = Pin<Box<dyn Future<Output = Result<Vec<Found<Stored>>, Unkept>> + Send + 'a>>;
/// A read of what one artifact cites, as the vault does it.
pub type VaultTracing<'a> = Pin<Box<dyn Future<Output = Result<Found<Vec<ErasedRef>>, Unkept>> + Send + 'a>>;
/// A read of one kind's schema, as the vault does it.
pub type VaultDescribing<'a> = Pin<Box<dyn Future<Output = Result<Found<KindSchema>, Unkept>> + Send + 'a>>;

/// The host's vault, where the journal keeps its log of entries, its artifacts and what each cites, and the schema of every kind either is
/// written as (ADR-0063): a database beside a directory of artifacts natively. A host serves it into the services its
/// runners hand every job (ADR-0034); one that serves none bootstraps no journal.
///
/// Nothing it does blocks the thread that polls it: a host whose disk blocks works on threads of its own, and wakes
/// what it was asked once it is done. The journal asks it one append at a time, and reads and stagings beside it, so
/// what it reads sees each append whole or not at all.
pub trait Vault: Send + Sync + 'static {
    /// Opens the vault, answering the log's head: `Seq::ZERO` for a log never written.
    fn open(&self) -> VaultOpening<'_>;

    /// Keeps the artifact of the kind `schema` describes whose plain bytes are `payload`, and the schema unless it has
    /// it: framed as its kind's id and then its payload, and named by the digest of those framed bytes, which it
    /// computes itself. One already kept is kept as it was, and answered not fresh.
    fn stage(&self, schema: KindSchema, payload: Vec<u8>, recorded_at_millis: u64) -> VaultKeeping<'_>;

    /// Appends `events` as entries after `expect_head`, recorded at `recorded_at_millis`, with `artifacts` and the
    /// `schemas` either is written as, in one transaction: refused whole, nothing kept, when the log's head is not
    /// `expect_head`, when an entry or artifact cites one neither kept nor in `artifacts` or kept as another kind, or
    /// when an entry's cause is not an entry from 1 to `expect_head`; checked in that order. Each artifact is kept as
    /// [`stage`](Self::stage) keeps it, with its citations in the order it holds them: an artifact already kept, by a
    /// staging or an append before, is kept as it was, citations and all, as its digest names the same bytes and so the
    /// same citations.
    fn append(
        &self,
        expect_head: Seq,
        recorded_at_millis: u64,
        events: Vec<StagedEvent>,
        artifacts: Vec<StagedArtifact>,
        schemas: Vec<KindSchema>,
    ) -> VaultAppending<'_>;

    /// Reads at most `limit` entries after `since`, in order, with the log's head.
    fn read_entries(&self, since: Seq, limit: u32) -> VaultPaging<'_>;

    /// Reads the artifact `digest` names, as it holds it.
    fn read_artifact(&self, digest: Digest) -> VaultFetching<'_>;

    /// Reads every artifact in `digests`, in order. Defaults to reading each digest individually when a vault does not
    /// batch them in one transaction.
    fn read_artifacts(&self, digests: Vec<Digest>) -> VaultFetchingMany<'_> {
        Box::pin(async move {
            let mut items = Vec::with_capacity(digests.len());
            for digest in digests {
                items.push(self.read_artifact(digest).await?);
            }

            Ok(items)
        })
    }

    /// Reads what the artifact `digest` names cites, in the order its bytes hold the references: none for a leaf or one
    /// [`stage`](Self::stage) kept, and missing when it keeps no artifact of that digest.
    fn read_artifact_citations(&self, digest: Digest) -> VaultTracing<'_>;

    /// Reads the schema of the kind `kind_id`.
    fn read_schema(&self, kind_id: KindId) -> VaultDescribing<'_>;
}
