//! An isolated copy-on-write RAM vault over either an empty base or a parent [`Vault`] frozen at a fixed [`Seq`]
//! watermark (ADR-0077).
//!
//! Reads resolve child RAM writes first and fall back read-only to the parent snapshot without ever exposing parent
//! entries appended past `watermark`. Child stages and appends stay strictly in RAM starting at `watermark + 1`, so
//! concurrent sandboxed environments never touch the parent vault or collide with one another.

use crate::{
    Decision, Entry, EntryPage, ErasedRef, Found, Kept, KindSchema, Seq, StagedArtifact, StagedEvent, Stored,
    StoredStat, Unkept, Vault, VaultAppending, VaultDescribing, VaultFetching, VaultFetchingMany, VaultFuture,
    VaultKeeping, VaultOpening, VaultPaging, VaultReadingStats, VaultStating, VaultStatingMany, VaultStats,
    VaultTracing,
};
use aethereal_data::{Digest, KindId, frame_bytes};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::vec::Vec;

/// Base ledger an [`OverlayVault`] reads beneath its private RAM write overlay (ADR-0077).
pub enum OverlayBase {
    /// Fresh empty in-memory ledger starting at `Seq::ZERO`.
    Empty,
    /// Read-only snapshot of `parent` frozen at `watermark`; child appends land at `watermark + 1, ...` in RAM.
    Snapshot {
        /// Immutable read-only parent vault backing entries `1..=watermark` and existing artifacts/schemas.
        parent: Arc<dyn Vault>,
        /// Inclusive sequence-number ceiling visible from `parent`.
        watermark: Seq,
    },
}

/// An artifact staged or appended into the private RAM overlay, with its recording timestamp.
struct OverlayShelved {
    stored: Stored,
    recorded_at_millis: u64,
}

impl OverlayShelved {
    /// Metadata view of this artifact without copying its framed bytes.
    fn stat(&self) -> StoredStat {
        StoredStat {
            kind_key: self.stored.kind_key,
            kind_id: self.stored.kind_id,
            framed_bytes: u64::try_from(self.stored.framed.len()).unwrap_or(u64::MAX),
            recorded_at_millis: self.recorded_at_millis,
        }
    }
}

/// Private RAM writes accumulated by one [`OverlayVault`] past its base watermark.
#[derive(Default)]
struct OverlayHoldings {
    entries: Vec<Entry>,
    artifacts: BTreeMap<Digest, OverlayShelved>,
    citations: BTreeMap<Digest, Vec<ErasedRef>>,
    schemas: BTreeMap<KindId, KindSchema>,
}

impl OverlayHoldings {
    /// Current head of the overlay ledger given its base `watermark`.
    fn head(&self, watermark: Seq) -> Seq {
        Seq::new(watermark.value().saturating_add(self.entries.len() as u64))
    }

    /// Reads an artifact held in the private RAM overlay.
    fn stored(&self, digest: Digest) -> Found<Stored> {
        self.artifacts.get(&digest).map_or(Found::Missing, |shelved| Found::Found(shelved.stored.clone()))
    }

    /// Reads metadata for an artifact held in the private RAM overlay.
    fn stat(&self, digest: Digest) -> Found<StoredStat> {
        self.artifacts.get(&digest).map_or(Found::Missing, |shelved| Found::Found(shelved.stat()))
    }

    /// Inserts an artifact and its schema into the private RAM overlay if absent; returns whether it was new here.
    fn keep(&mut self, schema: KindSchema, payload: &[u8], recorded_at_millis: u64) -> Kept {
        let framed = frame_bytes(schema.kind_key, schema.kind_id, payload);
        let digest = Digest::of(&framed);
        let fresh = !self.artifacts.contains_key(&digest);
        let stored = Stored { kind_key: schema.kind_key, kind_id: schema.kind_id, framed };
        self.artifacts.entry(digest).or_insert(OverlayShelved { stored, recorded_at_millis });
        self.schemas.entry(schema.kind_id).or_insert(schema);

        Kept { digest, fresh }
    }
}

/// A copy-on-write in-memory [`Vault`] layered over [`OverlayBase`] (ADR-0077).
///
/// Its lock is its own, as a [`Vault`] is reached through `&self` from concurrent reader and writer jobs.
pub struct OverlayVault {
    base: OverlayBase,
    overlay: Mutex<OverlayHoldings>,
}

impl OverlayVault {
    /// Creates an [`OverlayVault`] over `base`.
    #[must_use]
    pub fn new(base: OverlayBase) -> Self {
        Self { base, overlay: Mutex::new(OverlayHoldings::default()) }
    }

    /// Creates an empty in-memory [`OverlayVault`] starting at `Seq::ZERO`.
    #[must_use]
    pub fn empty() -> Self {
        Self::new(OverlayBase::Empty)
    }

    /// Creates a snapshot-backed [`OverlayVault`] reading `parent` up to `watermark` and keeping all writes in RAM.
    #[must_use]
    pub fn snapshot(parent: Arc<dyn Vault>, watermark: Seq) -> Self {
        Self::new(OverlayBase::Snapshot { parent, watermark })
    }

    /// Inclusive parent sequence watermark (`Seq::ZERO` for [`OverlayBase::Empty`]).
    #[must_use]
    pub const fn watermark(&self) -> Seq {
        match &self.base {
            OverlayBase::Empty => Seq::ZERO,
            OverlayBase::Snapshot { watermark, .. } => *watermark,
        }
    }

    /// Current head of the overlay ledger.
    #[must_use]
    pub fn head(&self) -> Seq {
        self.locked().head(self.watermark())
    }

    /// Locks the private RAM overlay, recovering cleanly if a prior holder panicked.
    fn locked(&self) -> MutexGuard<'_, OverlayHoldings> {
        self.overlay.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Checks whether any event cites a cause outside `1..=expect_head`.
fn uncaused(events: &[StagedEvent], expect_head: Seq) -> Option<Decision> {
    events.iter().find_map(|event| match event.cause() {
        crate::Cause::Entry(seq) if seq == Seq::ZERO || seq > expect_head => Some(Decision::InvalidCause { seq }),
        crate::Cause::Entry(_) | crate::Cause::Seed => None,
    })
}

/// Commits validated schemas, artifacts, and events into `kept` at `expect_head` once all references are verified.
fn commit_into_overlay(
    kept: &mut OverlayHoldings,
    watermark: Seq,
    expect_head: Seq,
    recorded_at_millis: u64,
    events: Vec<StagedEvent>,
    artifacts: Vec<StagedArtifact>,
    schemas: Vec<KindSchema>,
) -> Decision {
    let actual = kept.head(watermark);
    if actual != expect_head {
        return Decision::HeadMoved { actual };
    }
    if let Some(refused) = uncaused(&events, expect_head) {
        return refused;
    }

    for schema in schemas {
        kept.schemas.entry(schema.kind_id).or_insert(schema);
    }
    for artifact in &artifacts {
        let reference: ErasedRef = artifact.reference();
        if kept.artifacts.contains_key(&reference.digest()) {
            continue;
        }
        let framed = artifact.framed();
        let stored = Stored { kind_key: reference.kind_key(), kind_id: reference.kind_id(), framed };
        kept.artifacts.insert(reference.digest(), OverlayShelved { stored, recorded_at_millis });
        if !artifact.citations().is_empty() {
            kept.citations.insert(reference.digest(), artifact.citations().to_vec());
        }
    }

    let first = Seq::new(expect_head.value().saturating_add(1));
    for (offset, event) in events.into_iter().enumerate() {
        let seq = Seq::new(expect_head.value().saturating_add(1).saturating_add(offset as u64));
        kept.entries.push(event.into_entry(seq, recorded_at_millis));
    }
    let head = kept.head(watermark);

    Decision::Committed { first, head }
}

impl Vault for OverlayVault {
    fn open(&self) -> VaultOpening<'_> {
        VaultFuture::ready(Ok(self.head()))
    }

    fn stage(&self, schema: KindSchema, payload: Vec<u8>, recorded_at_millis: u64) -> VaultKeeping<'_> {
        let framed = frame_bytes(schema.kind_key, schema.kind_id, &payload);
        let digest = Digest::of(&framed);
        {
            let kept = self.locked();
            if kept.artifacts.contains_key(&digest) {
                return VaultFuture::ready(Ok(Kept { digest, fresh: false }));
            }
        }

        match &self.base {
            OverlayBase::Empty => {
                let kept = self.locked().keep(schema, &payload, recorded_at_millis);

                VaultFuture::ready(Ok(kept))
            }
            OverlayBase::Snapshot { parent, .. } => {
                let parent = Arc::clone(parent);
                VaultFuture::pending(async move {
                    if matches!(parent.stat_artifact(digest).await?, Found::Found(_)) {
                        self.locked().schemas.entry(schema.kind_id).or_insert(schema);
                        return Ok(Kept { digest, fresh: false });
                    }
                    let kept = self.locked().keep(schema, &payload, recorded_at_millis);

                    Ok(kept)
                })
            }
        }
    }

    fn append(
        &self,
        expect_head: Seq,
        recorded_at_millis: u64,
        events: Vec<StagedEvent>,
        artifacts: Vec<StagedArtifact>,
        schemas: Vec<KindSchema>,
    ) -> VaultAppending<'_> {
        let watermark = self.watermark();
        let staged: BTreeMap<Digest, KindId> =
            artifacts.iter().map(|artifact| (artifact.reference().digest(), artifact.reference().kind_id())).collect();
        let mut parent_checks: Vec<ErasedRef> = Vec::new();
        {
            let mut kept = self.locked();
            let actual = kept.head(watermark);
            if actual != expect_head {
                return VaultFuture::ready(Ok(Decision::HeadMoved { actual }));
            }

            let cited = events
                .iter()
                .flat_map(StagedEvent::citations)
                .chain(artifacts.iter().flat_map(StagedArtifact::citations));
            for &target in cited {
                let held = kept
                    .artifacts
                    .get(&target.digest())
                    .map(|shelved| shelved.stored.kind_id)
                    .or_else(|| staged.get(&target.digest()).copied());
                match held {
                    Some(actual_kind) if actual_kind != target.kind_id() => {
                        return VaultFuture::ready(Ok(Decision::KindMismatch { target, actual: actual_kind }));
                    }
                    Some(_) => {}
                    None => match &self.base {
                        OverlayBase::Empty => {
                            return VaultFuture::ready(Ok(Decision::DanglingRef { target }));
                        }
                        OverlayBase::Snapshot { .. } => {
                            parent_checks.push(target);
                        }
                    },
                }
            }

            if parent_checks.is_empty() {
                let decision = commit_into_overlay(
                    &mut kept,
                    watermark,
                    expect_head,
                    recorded_at_millis,
                    events,
                    artifacts,
                    schemas,
                );
                return VaultFuture::ready(Ok(decision));
            }
        }

        let OverlayBase::Snapshot { parent, .. } = &self.base else {
            return VaultFuture::ready(Err(Unkept));
        };
        let parent = Arc::clone(parent);
        VaultFuture::pending(async move {
            let digests: Vec<Digest> = parent_checks.iter().map(ErasedRef::digest).collect();
            let stats = parent.stat_artifacts(digests).await?;
            for (target, found) in parent_checks.into_iter().zip(stats) {
                match found {
                    Found::Missing => return Ok(Decision::DanglingRef { target }),
                    Found::Found(stat) if stat.kind_id != target.kind_id() => {
                        return Ok(Decision::KindMismatch { target, actual: stat.kind_id });
                    }
                    Found::Found(_) => {}
                }
            }

            let mut kept = self.locked();
            let decision =
                commit_into_overlay(&mut kept, watermark, expect_head, recorded_at_millis, events, artifacts, schemas);
            Ok(decision)
        })
    }

    fn read_entries(&self, since: Seq, limit: u32) -> VaultPaging<'_> {
        let watermark = self.watermark();
        if since >= watermark || matches!(self.base, OverlayBase::Empty) {
            let kept = self.locked();
            let offset = since.value().saturating_sub(watermark.value());
            let start = usize::try_from(offset).unwrap_or(usize::MAX).min(kept.entries.len());
            let entries = kept.entries[start..].iter().take(limit as usize).cloned().collect();
            let head = kept.head(watermark);
            drop(kept);

            return VaultFuture::ready(Ok(EntryPage { entries, head }));
        }

        let OverlayBase::Snapshot { parent, watermark } = &self.base else {
            return VaultFuture::ready(Err(Unkept));
        };
        let parent = Arc::clone(parent);
        let watermark = *watermark;
        VaultFuture::pending(async move {
            let max_parent = watermark.value().saturating_sub(since.value()).min(u64::from(limit));
            let parent_limit = u32::try_from(max_parent).unwrap_or(limit);
            let mut entries = Vec::new();
            if parent_limit > 0 {
                let page = parent.read_entries(since, parent_limit).await?;
                for entry in page.entries {
                    if entry.seq <= watermark {
                        entries.push(entry);
                    }
                }
            }

            let kept = self.locked();
            let remaining = (limit as usize).saturating_sub(entries.len());
            if remaining > 0 {
                entries.extend(kept.entries.iter().take(remaining).cloned());
            }
            let head = kept.head(watermark);
            drop(kept);

            Ok(EntryPage { entries, head })
        })
    }

    fn read_artifact(&self, digest: Digest) -> VaultFetching<'_> {
        let local = self.locked().stored(digest);
        if matches!(local, Found::Found(_)) || matches!(self.base, OverlayBase::Empty) {
            return VaultFuture::ready(Ok(local));
        }

        let OverlayBase::Snapshot { parent, .. } = &self.base else {
            return VaultFuture::ready(Ok(Found::Missing));
        };
        let parent = Arc::clone(parent);
        VaultFuture::pending(async move { parent.read_artifact(digest).await })
    }

    fn read_artifacts(&self, digests: Vec<Digest>) -> VaultFetchingMany<'_> {
        let mut results: Vec<Found<Stored>> = Vec::with_capacity(digests.len());
        let mut missing_indices: Vec<(usize, Digest)> = Vec::new();
        {
            let kept = self.locked();
            for (index, digest) in digests.into_iter().enumerate() {
                let found = kept.stored(digest);
                if matches!(found, Found::Missing) {
                    missing_indices.push((index, digest));
                }
                results.push(found);
            }
        }

        if missing_indices.is_empty() || matches!(self.base, OverlayBase::Empty) {
            return VaultFuture::ready(Ok(results));
        }

        let OverlayBase::Snapshot { parent, .. } = &self.base else {
            return VaultFuture::ready(Ok(results));
        };
        let parent = Arc::clone(parent);
        VaultFuture::pending(async move {
            let parent_digests: Vec<Digest> = missing_indices.iter().map(|(_, digest)| *digest).collect();
            let fetched = parent.read_artifacts(parent_digests).await?;
            for ((index, _), item) in missing_indices.into_iter().zip(fetched) {
                if let Some(slot) = results.get_mut(index) {
                    *slot = item;
                }
            }

            Ok(results)
        })
    }

    fn stat_artifact(&self, digest: Digest) -> VaultStating<'_> {
        let local = self.locked().stat(digest);
        if matches!(local, Found::Found(_)) || matches!(self.base, OverlayBase::Empty) {
            return VaultFuture::ready(Ok(local));
        }

        let OverlayBase::Snapshot { parent, .. } = &self.base else {
            return VaultFuture::ready(Ok(Found::Missing));
        };
        let parent = Arc::clone(parent);
        VaultFuture::pending(async move { parent.stat_artifact(digest).await })
    }

    fn stat_artifacts(&self, digests: Vec<Digest>) -> VaultStatingMany<'_> {
        let mut results: Vec<Found<StoredStat>> = Vec::with_capacity(digests.len());
        let mut missing_indices: Vec<(usize, Digest)> = Vec::new();
        {
            let kept = self.locked();
            for (index, digest) in digests.into_iter().enumerate() {
                let found = kept.stat(digest);
                if matches!(found, Found::Missing) {
                    missing_indices.push((index, digest));
                }
                results.push(found);
            }
        }

        if missing_indices.is_empty() || matches!(self.base, OverlayBase::Empty) {
            return VaultFuture::ready(Ok(results));
        }

        let OverlayBase::Snapshot { parent, .. } = &self.base else {
            return VaultFuture::ready(Ok(results));
        };
        let parent = Arc::clone(parent);
        VaultFuture::pending(async move {
            let parent_digests: Vec<Digest> = missing_indices.iter().map(|(_, digest)| *digest).collect();
            let fetched = parent.stat_artifacts(parent_digests).await?;
            for ((index, _), item) in missing_indices.into_iter().zip(fetched) {
                if let Some(slot) = results.get_mut(index) {
                    *slot = item;
                }
            }

            Ok(results)
        })
    }

    fn read_artifact_citations(&self, digest: Digest) -> VaultTracing<'_> {
        {
            let kept = self.locked();
            if kept.artifacts.contains_key(&digest) {
                let cited = kept.citations.get(&digest).cloned().unwrap_or_default();
                return VaultFuture::ready(Ok(Found::Found(cited)));
            }
        }

        match &self.base {
            OverlayBase::Empty => VaultFuture::ready(Ok(Found::Missing)),
            OverlayBase::Snapshot { parent, .. } => {
                let parent = Arc::clone(parent);
                VaultFuture::pending(async move { parent.read_artifact_citations(digest).await })
            }
        }
    }

    fn read_schema(&self, kind_id: KindId) -> VaultDescribing<'_> {
        let local = self.locked().schemas.get(&kind_id).cloned().map_or(Found::Missing, Found::Found);
        if matches!(local, Found::Found(_)) || matches!(self.base, OverlayBase::Empty) {
            return VaultFuture::ready(Ok(local));
        }

        let OverlayBase::Snapshot { parent, .. } = &self.base else {
            return VaultFuture::ready(Ok(Found::Missing));
        };
        let parent = Arc::clone(parent);
        VaultFuture::pending(async move { parent.read_schema(kind_id).await })
    }

    fn read_stats(&self) -> VaultReadingStats<'_> {
        let watermark = self.watermark();
        let kept = self.locked();
        let head_seq = kept.head(watermark).value();
        let overlay_entries = u64::try_from(kept.entries.len()).unwrap_or(u64::MAX);
        let overlay_artifacts = u64::try_from(kept.artifacts.len()).unwrap_or(u64::MAX);
        let overlay_bytes: u64 = kept
            .artifacts
            .values()
            .map(|shelved| u64::try_from(shelved.stored.framed.len()).unwrap_or(u64::MAX))
            .fold(0, u64::saturating_add);
        let overlay_schemas = u32::try_from(kept.schemas.len()).unwrap_or(u32::MAX);
        drop(kept);

        VaultFuture::ready(Ok(VaultStats {
            entry_count: watermark.value().saturating_add(overlay_entries),
            head_seq,
            head_count: 0,
            schema_count: overlay_schemas,
            artifact_count: overlay_artifacts,
            artifact_bytes: overlay_bytes,
            inline_artifact_bytes: overlay_bytes,
            database_bytes: 0,
            blob_dir_bytes: 0,
            blob_dir_file_count: 0,
            artifact_kinds: Vec::new(),
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::actor::memory::Memory;
    use crate::samples::{Count, Report};
    use crate::{Batch, Blob, Cause, Ref};
    use aethereal_data::to_bytes;
    use alloc::vec;
    use core::future::Future;
    use core::pin::Pin;
    use core::task::{Context, Poll, Waker};

    fn resolve<T: Unpin>(mut future: VaultFuture<'_, T>) -> T {
        let waker = Waker::noop();
        let mut cx = Context::from_waker(waker);
        match Pin::new(&mut future).poll(&mut cx) {
            Poll::Ready(value) => value,
            Poll::Pending => panic!("in-memory overlay vault future must complete synchronously"),
        }
    }

    fn append_batch(vault: &dyn Vault, expect_head: Seq, batch: Batch) -> Decision {
        let (artifacts, events, schemas) = batch.into_parts();
        resolve(vault.append(expect_head, 1_000, events, artifacts, schemas)).expect("append succeeds")
    }

    #[test]
    fn snapshot_overlay_reads_parent_up_to_watermark_and_ignores_post_watermark_writes() {
        // Catches snapshot isolation leaks where parent appends after `watermark` appear in child `read_entries`
        // or advance the child's visible `head`.
        let parent = Arc::new(Memory::default());

        let mut b1 = Batch::new();
        let blob1 = b1.stage(&Blob(b"v1".to_vec())).expect("stage blob1");
        b1.event(&Count { value: 1 }, Cause::Seed).expect("event 1");
        let b1_res = append_batch(parent.as_ref(), Seq::ZERO, b1);
        assert_eq!(b1_res, Decision::Committed { first: Seq::new(1), head: Seq::new(1) });

        let mut b2 = Batch::new();
        b2.event(&Count { value: 2 }, Cause::Entry(Seq::new(1))).expect("event 2");
        let b2_res = append_batch(parent.as_ref(), Seq::new(1), b2);
        assert_eq!(b2_res, Decision::Committed { first: Seq::new(2), head: Seq::new(2) });

        let overlay = OverlayVault::snapshot(Arc::clone(&parent) as Arc<dyn Vault>, Seq::new(2));

        // Append a third entry directly to parent AFTER capturing watermark = 2.
        let mut b3 = Batch::new();
        b3.event(&Count { value: 3 }, Cause::Entry(Seq::new(2))).expect("event 3");
        let b3_res = append_batch(parent.as_ref(), Seq::new(2), b3);
        assert_eq!(b3_res, Decision::Committed { first: Seq::new(3), head: Seq::new(3) });

        assert_eq!(resolve(overlay.open()), Ok(Seq::new(2)));
        let page = resolve(overlay.read_entries(Seq::ZERO, 10)).expect("read entries");
        assert_eq!(page.head, Seq::new(2));
        assert_eq!(page.entries.len(), 2);
        assert_eq!(page.entries[0].seq, Seq::new(1));
        assert_eq!(page.entries[1].seq, Seq::new(2));

        // Parent artifact and schema are readable through the overlay.
        assert!(matches!(resolve(overlay.read_artifact(blob1.digest())), Ok(Found::Found(_))));
        assert!(matches!(resolve(overlay.read_schema(KindId::of::<Blob>())), Ok(Found::Found(_))));
    }

    #[test]
    fn child_appends_land_at_watermark_plus_one_without_mutating_parent() {
        // Catches broken sequence numbering past watermark, parent mutation on child writes, or failure to cite
        // parent artifacts and parent causes across the overlay boundary.
        let parent = Arc::new(Memory::default());
        let mut seed = Batch::new();
        let parent_blob = seed.stage(&Blob(b"shared".to_vec())).expect("stage parent blob");
        seed.event(&Count { value: 10 }, Cause::Seed).expect("parent event");
        assert_eq!(
            append_batch(parent.as_ref(), Seq::ZERO, seed),
            Decision::Committed { first: Seq::new(1), head: Seq::new(1) }
        );

        let overlay = OverlayVault::snapshot(Arc::clone(&parent) as Arc<dyn Vault>, Seq::new(1));

        let mut child_batch = Batch::new();
        let linked = child_batch.stage(&Report { blob: parent_blob, notes: Vec::new() }).expect("stage linked");
        child_batch.event(&Count { value: 20 }, Cause::Entry(Seq::new(1))).expect("child event 1");
        child_batch.event(&Count { value: 30 }, Cause::Entry(Seq::new(1))).expect("child event 2");
        assert_eq!(
            append_batch(&overlay, Seq::new(1), child_batch),
            Decision::Committed { first: Seq::new(2), head: Seq::new(3) }
        );

        // Parent stays strictly at head 1 and does not hold the child's `Linked` artifact.
        assert_eq!(resolve(parent.open()), Ok(Seq::new(1)));
        assert_eq!(resolve(parent.read_artifact(linked.digest())), Ok(Found::Missing));

        // Overlay spans parent (seq 1) + child (seq 2, 3) cleanly in one page and preserves citations.
        let page = resolve(overlay.read_entries(Seq::ZERO, 10)).expect("spanning page");
        assert_eq!(page.head, Seq::new(3));
        assert_eq!(
            page.entries.iter().map(|entry| entry.seq).collect::<Vec<_>>(),
            vec![Seq::new(1), Seq::new(2), Seq::new(3),]
        );
        assert_eq!(
            resolve(overlay.read_artifact_citations(linked.digest())),
            Ok(Found::Found(vec![parent_blob.erase()]))
        );

        // Staging an artifact already in parent reports `fresh: false`.
        let payload = to_bytes(&Blob(b"shared".to_vec())).expect("encode blob");
        let kept = resolve(overlay.stage(KindSchema::of::<Blob>(), payload, 2_000)).expect("stage existing");
        assert_eq!(kept, Kept { digest: parent_blob.digest(), fresh: false });
    }

    #[test]
    fn concurrent_overlays_over_the_same_parent_are_completely_isolated() {
        // Catches cross-talk between two independent child `OverlayVault` instances sharing one parent `Vault`.
        let parent = Arc::new(Memory::default());
        let mut seed = Batch::new();
        seed.event(&Count { value: 1 }, Cause::Seed).expect("seed");
        assert_eq!(
            append_batch(parent.as_ref(), Seq::ZERO, seed),
            Decision::Committed { first: Seq::new(1), head: Seq::new(1) }
        );

        let left = OverlayVault::snapshot(Arc::clone(&parent) as Arc<dyn Vault>, Seq::new(1));
        let right = OverlayVault::snapshot(Arc::clone(&parent) as Arc<dyn Vault>, Seq::new(1));

        let mut left_batch = Batch::new();
        let left_blob: Ref<Blob> = left_batch.stage(&Blob(b"left-only".to_vec())).expect("left blob");
        left_batch.event(&Count { value: 100 }, Cause::Entry(Seq::new(1))).expect("left event");
        assert_eq!(
            append_batch(&left, Seq::new(1), left_batch),
            Decision::Committed { first: Seq::new(2), head: Seq::new(2) }
        );

        let mut right_batch = Batch::new();
        let right_blob: Ref<Blob> = right_batch.stage(&Blob(b"right-only".to_vec())).expect("right blob");
        right_batch.event(&Count { value: 200 }, Cause::Entry(Seq::new(1))).expect("right event");
        assert_eq!(
            append_batch(&right, Seq::new(1), right_batch),
            Decision::Committed { first: Seq::new(2), head: Seq::new(2) }
        );

        assert_eq!(resolve(left.read_artifact(right_blob.digest())), Ok(Found::Missing));
        assert_eq!(resolve(right.read_artifact(left_blob.digest())), Ok(Found::Missing));
        assert_eq!(resolve(parent.open()), Ok(Seq::new(1)));
    }

    #[test]
    fn empty_overlay_rejects_dangling_refs_and_head_mismatch() {
        // Catches missing validation in `OverlayBase::Empty` mode.
        let empty = OverlayVault::empty();
        assert_eq!(resolve(empty.open()), Ok(Seq::ZERO));

        let missing: Ref<Blob> = Ref::from_digest(Digest::of(b"never-staged"));
        let mut bad_ref = Batch::new();
        bad_ref.stage(&Report { blob: missing, notes: Vec::new() }).expect("stage linked");
        assert_eq!(append_batch(&empty, Seq::ZERO, bad_ref), Decision::DanglingRef { target: missing.erase() });

        let mut stale = Batch::new();
        stale.event(&Count { value: 1 }, Cause::Seed).expect("event");
        assert_eq!(append_batch(&empty, Seq::new(5), stale), Decision::HeadMoved { actual: Seq::ZERO });
    }
}
