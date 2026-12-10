//! Host-local view snapshot storage and `Runner::Io` jobs (ADR-0034, ADR-0065).
//!
//! Snapshots are disposable local acceleration caches keyed by `(ViewRef, Seq)` and verified against the journal's
//! entry fingerprint at `at_seq` before restoring. A host that serves no [`ViewSnapshotStore`] simply answers
//! `NoStore`, causing view runners to skip snapshot I/O and fold from `Seq::ZERO`.

use crate::ViewRef;
use aethereal_actor::{Bytes, Fault, Job, Runner, Running};
use aethereal_bloomery_journal::{Entry, Seq};
use aethereal_data::{Bound, Digest, Str, to_bytes};
use alloc::boxed::Box;
use alloc::vec::Vec;
use core::future::Future;
use core::pin::Pin;

/// A materialized snapshot of a view at a specific journal position (ADR-0065).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredViewSnapshot {
    /// The journal position the view had folded through when this snapshot was captured.
    pub at_seq: Seq,
    /// Fingerprint of the journal entry at `at_seq`, verified against the journal before restoring.
    pub entry_digest: Digest,
    /// Opaque bytes produced by `View::snapshot`.
    pub bytes: Vec<u8>,
}

/// Future returned by [`ViewSnapshotStore::load`].
pub type SnapshotLoading<'a> = Pin<Box<dyn Future<Output = Result<Option<StoredViewSnapshot>, Str>> + Send + 'a>>;

/// Future returned by [`ViewSnapshotStore::save`].
pub type SnapshotSaving<'a> = Pin<Box<dyn Future<Output = Result<(), Str>> + Send + 'a>>;

/// Host-local persistence for materialized view snapshots (ADR-0034, ADR-0065).
///
/// Served into the host's job services when snapshot caching is configured. Missing, unreadable, or stale snapshots
/// never fault a view: the runner falls back cleanly to replaying from `Seq::ZERO`.
pub trait ViewSnapshotStore: Send + Sync + 'static {
    /// Loads the latest stored snapshot for `view` at or before `at_most_seq` whose payload is at most `most_bytes`.
    fn load(&self, view: ViewRef, at_most_seq: Seq, most_bytes: u64) -> SnapshotLoading<'_>;

    /// Persists `snapshot` for `view`, replacing older snapshots for the same `view` when appropriate to keep
    /// storage bounded.
    fn save(&self, view: ViewRef, snapshot: StoredViewSnapshot) -> SnapshotSaving<'_>;
}

/// Deterministic content fingerprint of a journal entry, stored alongside a snapshot and checked before restoring so
/// a snapshot from a different or truncated journal can never be applied.
#[must_use]
pub fn entry_fingerprint(entry: &Entry) -> Option<Digest> {
    to_bytes(entry).ok().map(|bytes| Digest::of(&bytes))
}

/// Loads the latest stored snapshot for `view` at or before `at_most_seq` on `Runner::Io`.
#[derive(Bound)]
#[kind(name = "bloomery.reactor.load_view_snapshot")]
pub struct LoadViewSnapshot {
    /// The exact view code and name.
    pub view: ViewRef,
    /// Upper bound on the snapshot's `at_seq`.
    pub at_most_seq: Seq,
    /// Maximum snapshot payload bytes accepted.
    pub most_bytes: u64,
    /// Maximum UTF-8 bytes kept in a failure detail.
    pub most_fault_detail_bytes: u32,
}

/// Outcome of [`LoadViewSnapshot`].
#[derive(Bound)]
#[kind(name = "bloomery.reactor.view_snapshot_loaded")]
pub enum ViewSnapshotLoaded {
    /// A snapshot at or before `at_most_seq` was loaded.
    Found {
        /// Journal position the snapshot represents.
        at_seq: Seq,
        /// Fingerprint of the journal entry at `at_seq`.
        entry_digest: Digest,
        /// Opaque snapshot bytes.
        bytes: Bytes,
    },
    /// The store had no usable snapshot for this view at or before `at_most_seq`.
    NotFound,
    /// The host serves no [`ViewSnapshotStore`].
    NoStore,
    /// Reading from the snapshot store failed.
    Failed {
        /// Bounded UTF-8 detail.
        detail: Bytes,
    },
}

/// Persists a captured snapshot for `view` on `Runner::Io`.
#[derive(Bound)]
#[kind(name = "bloomery.reactor.save_view_snapshot")]
pub struct SaveViewSnapshot {
    /// The exact view code and name.
    pub view: ViewRef,
    /// Journal position the snapshot represents.
    pub at_seq: Seq,
    /// Fingerprint of the journal entry at `at_seq`.
    pub entry_digest: Digest,
    /// Opaque snapshot bytes.
    pub bytes: Bytes,
    /// Maximum UTF-8 bytes kept in a failure detail.
    pub most_fault_detail_bytes: u32,
}

/// Outcome of [`SaveViewSnapshot`].
#[derive(Bound)]
#[kind(name = "bloomery.reactor.view_snapshot_saved")]
pub enum ViewSnapshotSaved {
    /// The snapshot was persisted.
    Saved,
    /// The host serves no [`ViewSnapshotStore`].
    NoStore,
    /// Persisting the snapshot failed.
    Failed {
        /// Bounded UTF-8 detail.
        detail: Bytes,
    },
}

impl Job for LoadViewSnapshot {
    const RUNNER: Runner = Runner::Io;
    type Done = ViewSnapshotLoaded;

    async fn run(self, job: &mut Running) -> Result<ViewSnapshotLoaded, Fault> {
        let Some(store) = job.service::<dyn ViewSnapshotStore>() else {
            return Ok(ViewSnapshotLoaded::NoStore);
        };
        let loaded = match store.load(self.view, self.at_most_seq, self.most_bytes).await {
            Ok(Some(StoredViewSnapshot { at_seq, entry_digest, bytes })) => {
                ViewSnapshotLoaded::Found { at_seq, entry_digest, bytes: job.put(bytes) }
            }
            Ok(None) => ViewSnapshotLoaded::NotFound,
            Err(detail) => ViewSnapshotLoaded::Failed { detail: job.put(cut(&detail, self.most_fault_detail_bytes)) },
        };

        Ok(loaded)
    }
}

impl Job for SaveViewSnapshot {
    const RUNNER: Runner = Runner::Io;
    type Done = ViewSnapshotSaved;

    async fn run(self, job: &mut Running) -> Result<ViewSnapshotSaved, Fault> {
        let Some(store) = job.service::<dyn ViewSnapshotStore>() else {
            return Ok(ViewSnapshotSaved::NoStore);
        };
        let snapshot = StoredViewSnapshot {
            at_seq: self.at_seq,
            entry_digest: self.entry_digest,
            bytes: job.read(&self.bytes).to_vec(),
        };
        let saved = match store.save(self.view, snapshot).await {
            Ok(()) => ViewSnapshotSaved::Saved,
            Err(detail) => ViewSnapshotSaved::Failed { detail: job.put(cut(&detail, self.most_fault_detail_bytes)) },
        };

        Ok(saved)
    }
}

/// `detail`'s UTF-8 bytes, cut to `most` bytes on a character's boundary, so no detail is longer than its bound.
fn cut(detail: &str, most: u32) -> Vec<u8> {
    let most = usize::try_from(most).unwrap_or(usize::MAX);

    detail.as_bytes()[..detail.floor_char_boundary(most)].to_vec()
}
