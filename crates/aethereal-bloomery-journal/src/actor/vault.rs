//! The host's vault, where the journal's entries, artifacts, and schemas are kept: a service the host serves its jobs
//! (ADR-0034, ADR-0063).

use crate::{Batch, Entry, ErasedRef, KindSchema, Seq, StagedArtifact, StagedEvent};
use aethereal_actor::SendServiceFuture;
use aethereal_data::{Digest, KindId, KindKey, Plain, Str};
use alloc::collections::BTreeMap;
use alloc::vec::Vec;
use core::fmt;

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

/// What the vault recorded of an artifact as it kept it, without its bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StoredStat {
    /// The key of its kind, as the vault recorded it.
    pub kind_key: KindKey,
    /// The id of its kind, as the vault recorded it.
    pub kind_id: KindId,
    /// How many framed bytes it holds, its kind's key and id among them.
    pub framed_bytes: u64,
    /// When the vault first kept it, in milliseconds after the Unix epoch.
    pub recorded_at_millis: u64,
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

/// The future a [`Vault`] method returns: already ready inline with no heap allocation when the vault answered
/// synchronously (such as an in-memory vault or an immediate refusal), or a boxed `Send` future when disk or worker
/// I/O completes off the polling thread.
pub type VaultFuture<'a, T> = SendServiceFuture<'a, T>;

/// An opening of the vault, as it does it: the log's head once it is open.
pub type VaultOpening<'a> = VaultFuture<'a, Result<Seq, Unkept>>;
/// The keeping of one artifact, as the vault does it.
pub type VaultKeeping<'a> = VaultFuture<'a, Result<Kept, Unkept>>;
/// An append, as the vault does it.
pub type VaultAppending<'a> = VaultFuture<'a, Result<Decision, Unkept>>;
/// A read of the log, as the vault does it.
pub type VaultPaging<'a> = VaultFuture<'a, Result<EntryPage, Unkept>>;
/// A read of one artifact, as the vault does it.
pub type VaultFetching<'a> = VaultFuture<'a, Result<Found<Stored>, Unkept>>;
/// A batched read of multiple artifacts, as the vault does it.
pub type VaultFetchingMany<'a> = VaultFuture<'a, Result<Vec<Found<Stored>>, Unkept>>;
/// A read of what the vault recorded of one artifact, as the vault does it.
pub type VaultStating<'a> = VaultFuture<'a, Result<Found<StoredStat>, Unkept>>;
/// A batched read of what the vault recorded of multiple artifacts, as the vault does it.
pub type VaultStatingMany<'a> = VaultFuture<'a, Result<Vec<Found<StoredStat>>, Unkept>>;
/// A read of what one artifact cites, as the vault does it.
pub type VaultTracing<'a> = VaultFuture<'a, Result<Found<Vec<ErasedRef>>, Unkept>>;
/// One artifact kind's aggregate footprint inside the journal vault.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.journal.artifact_kind_stats")]
pub struct ArtifactKindStats {
    /// Recorded kind name (or the citing owner kind's name for raw [`Blob`](crate::Blob) artifacts).
    pub kind_name: Str,
    /// Number of stored artifacts attributed to this kind.
    pub count: u64,
    /// Total framed bytes across artifacts attributed to this kind.
    pub bytes: u64,
}

/// Read-only storage and content summary reported by a [`Vault`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.journal.vault_stats")]
pub struct VaultStats {
    /// Total number of entries recorded in the journal log.
    pub entry_count: u64,
    /// Latest committed sequence number (`0` when empty).
    pub head_seq: u64,
    /// Distinct mutable heads (`(symbol, target kind_key)`) observed across `HeadMoved` entries.
    pub head_count: u32,
    /// Number of recorded kind schemas.
    pub schema_count: u32,
    /// Total number of content-addressed artifacts stored.
    pub artifact_count: u64,
    /// Total framed bytes across all stored artifacts.
    pub artifact_bytes: u64,
    /// Framed bytes stored inline inside the database (or in-memory store).
    pub inline_artifact_bytes: u64,
    /// On-disk size of `journal.sqlite`, WAL, SHM, and lock files in bytes (`0` for in-memory vaults).
    pub database_bytes: u64,
    /// On-disk size of out-of-line files under `blobs/` in bytes (`0` for in-memory vaults).
    pub blob_dir_bytes: u64,
    /// On-disk file count under `blobs/` (`0` for in-memory vaults).
    pub blob_dir_file_count: u64,
    /// Per-kind artifact counts and total bytes, sorted descending by bytes.
    pub artifact_kinds: Vec<ArtifactKindStats>,
}

/// A read of one kind's schema, as the vault does it.
pub type VaultDescribing<'a> = VaultFuture<'a, Result<Found<KindSchema>, Unkept>>;
/// A read of the vault's storage and content statistics.
pub type VaultReadingStats<'a> = VaultFuture<'a, Result<VaultStats, Unkept>>;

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
        VaultFuture::pending(async move {
            let mut items = Vec::with_capacity(digests.len());
            for digest in digests {
                items.push(self.read_artifact(digest).await?);
            }

            Ok(items)
        })
    }

    /// Reads what it recorded of the artifact `digest` names as it kept it, without reading the artifact's bytes.
    fn stat_artifact(&self, digest: Digest) -> VaultStating<'_>;

    /// Reads what it recorded of every artifact in `digests`, in order, without reading any artifact's bytes.
    fn stat_artifacts(&self, digests: Vec<Digest>) -> VaultStatingMany<'_>;

    /// Reads what the artifact `digest` names cites, in the order its bytes hold the references: none for a leaf or one
    /// [`stage`](Self::stage) kept, and missing when it keeps no artifact of that digest.
    fn read_artifact_citations(&self, digest: Digest) -> VaultTracing<'_>;

    /// Reads the schema of the kind `kind_id`.
    fn read_schema(&self, kind_id: KindId) -> VaultDescribing<'_>;

    /// Reads aggregate storage and content statistics for this vault.
    fn read_stats(&self) -> VaultReadingStats<'_> {
        VaultFuture::ready(Err(Unkept))
    }
}

/// Why a vault does not keep every artifact of a batch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unstaged {
    /// The batch holds no schema of the kind an artifact is written as.
    Undescribed(ErasedRef),
    /// The vault could not keep an artifact.
    Unkept(ErasedRef),
    /// The vault keeps an artifact by another digest than the batch names it by, so nothing that cites it finds it.
    Misnamed {
        /// The reference the batch names it by.
        reference: ErasedRef,
        /// The digest the vault keeps it by.
        kept: Digest,
    },
}

impl fmt::Display for Unstaged {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Undescribed(reference) => write!(f, "the batch does not describe the kind of {}", reference.digest()),
            Self::Unkept(reference) => write!(f, "the vault could not keep {}", reference.digest()),
            Self::Misnamed { reference, kept } => {
                write!(f, "the vault keeps {} by another digest, {kept}", reference.digest())
            }
        }
    }
}

/// Keeps every artifact of `batch` in `vault`, in the order staged, so each after those it cites; the batch's events
/// are not appended. Every one is kept once this answers `Ok`: a reference into the batch may then be told.
///
/// # Errors
///
/// The first artifact the vault does not keep, and why. Those before it stay kept, which nothing cites.
pub async fn stage_batch(vault: &dyn Vault, batch: Batch, recorded_at_millis: u64) -> Result<(), Unstaged> {
    let (artifacts, _, schemas) = batch.into_parts();
    let schemas: BTreeMap<KindId, KindSchema> = schemas.into_iter().map(|schema| (schema.kind_id, schema)).collect();
    for artifact in artifacts {
        let reference = artifact.reference();
        let schema = schemas.get(&reference.kind_id()).ok_or(Unstaged::Undescribed(reference))?;
        let staged = vault.stage(schema.clone(), artifact.payload().to_vec(), recorded_at_millis).await;
        let kept = staged.map_err(|Unkept| Unstaged::Unkept(reference))?;
        if kept.digest != reference.digest() {
            return Err(Unstaged::Misnamed { reference, kept: kept.digest });
        }
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Blob;
    use crate::actor::memory::{Broken, Memory};
    use alloc::vec;
    use core::future::Future;
    use core::pin::Pin;
    use core::task::{Context, Poll, Waker};

    fn poll_once<T: Unpin>(future: &mut VaultFuture<'_, T>) -> Poll<T> {
        let waker = Waker::noop();
        let mut cx = Context::from_waker(waker);
        Pin::new(future).poll(&mut cx)
    }

    #[test]
    fn memory_and_broken_vault_operations_are_ready_without_boxing() {
        let memory = Memory::default();
        let schema = KindSchema::of::<Blob>();

        let mut open = memory.open();
        assert!(open.is_ready());
        assert_eq!(poll_once(&mut open), Poll::Ready(Ok(Seq::ZERO)));

        let mut stage = memory.stage(schema.clone(), b"hello".to_vec(), 0);
        assert!(stage.is_ready());
        let Poll::Ready(Ok(kept)) = poll_once(&mut stage) else {
            panic!("in-memory stage must complete on first poll");
        };

        let mut append = memory.append(Seq::ZERO, 1, Vec::new(), Vec::new(), vec![schema]);
        assert!(append.is_ready());
        assert!(matches!(poll_once(&mut append), Poll::Ready(Ok(Decision::Committed { .. }))));

        let mut entries = memory.read_entries(Seq::ZERO, 10);
        assert!(entries.is_ready());
        assert!(matches!(poll_once(&mut entries), Poll::Ready(Ok(_))));

        let mut artifact = memory.read_artifact(kept.digest);
        assert!(artifact.is_ready());
        assert!(matches!(poll_once(&mut artifact), Poll::Ready(Ok(Found::Found(_)))));

        let mut artifacts = memory.read_artifacts(vec![kept.digest, Digest::of(b"missing")]);
        assert!(artifacts.is_ready());
        let Poll::Ready(Ok(batch)) = poll_once(&mut artifacts) else {
            panic!("in-memory read_artifacts must complete on first poll");
        };
        assert!(matches!(batch.as_slice(), [Found::Found(_), Found::Missing]));

        let mut stat = memory.stat_artifact(kept.digest);
        assert!(stat.is_ready());
        assert!(matches!(poll_once(&mut stat), Poll::Ready(Ok(Found::Found(_)))));

        let mut stats = memory.stat_artifacts(vec![kept.digest, Digest::of(b"missing")]);
        assert!(stats.is_ready());
        let Poll::Ready(Ok(batch)) = poll_once(&mut stats) else {
            panic!("in-memory stat_artifacts must complete on first poll");
        };
        assert!(matches!(batch.as_slice(), [Found::Found(_), Found::Missing]));

        let mut citations = memory.read_artifact_citations(kept.digest);
        assert!(citations.is_ready());
        assert_eq!(poll_once(&mut citations), Poll::Ready(Ok(Found::Found(Vec::new()))));

        let mut described = memory.read_schema(KindId::of::<Blob>());
        assert!(described.is_ready());
        assert!(matches!(poll_once(&mut described), Poll::Ready(Ok(Found::Found(_)))));

        let mut broken_open = Broken.open();
        assert!(broken_open.is_ready());
        assert_eq!(poll_once(&mut broken_open), Poll::Ready(Err(Unkept)));

        let mut broken_batch = Broken.read_artifacts(vec![kept.digest]);
        assert!(broken_batch.is_ready());
        assert_eq!(poll_once(&mut broken_batch), Poll::Ready(Err(Unkept)));
    }
}
