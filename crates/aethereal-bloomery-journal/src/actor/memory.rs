//! A vault that keeps everything in memory, as the native one keeps it on disk: the seam tests serve their jobs, in
//! this crate and in those that run the journal (the `memory` feature).

use crate::{
    ArtifactKindStats, Blob, Cause, Decision, Entry, EntryPage, ErasedRef, Found, HeadMoved, Kept, KindSchema, Seq,
    StagedArtifact, StagedEvent, Stored, StoredStat, Symbol, Unkept, Vault, VaultAppending, VaultDescribing,
    VaultFetching, VaultFetchingMany, VaultFuture, VaultKeeping, VaultOpening, VaultPaging, VaultReadingStats,
    VaultStating, VaultStatingMany, VaultStats, VaultTracing,
};
use aethereal_data::{Budget, Digest, Kind, KindId, KindKey, Str, frame_bytes, from_bytes};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::vec::Vec;

/// An artifact a [`Memory`] keeps, with when it first did.
struct Shelved {
    stored: Stored,
    recorded_at_millis: u64,
}

impl Shelved {
    /// What a stat of it answers.
    fn stat(&self) -> StoredStat {
        StoredStat {
            kind_key: self.stored.kind_key,
            kind_id: self.stored.kind_id,
            framed_bytes: u64::try_from(self.stored.framed.len()).unwrap_or(u64::MAX),
            recorded_at_millis: self.recorded_at_millis,
        }
    }
}

/// What a [`Memory`] keeps: the log, each artifact by its digest, what each artifact that cites any cites, in order, by
/// its digest, and each schema by its kind's id.
#[derive(Default)]
struct Holdings {
    entries: Vec<Entry>,
    artifacts: BTreeMap<Digest, Shelved>,
    citations: BTreeMap<Digest, Vec<ErasedRef>>,
    schemas: BTreeMap<KindId, KindSchema>,
}

/// A vault in memory. Its lock is its own, as a vault is reached through `&self` from the threads that run jobs; what
/// it holds is read back through the journal.
#[derive(Default)]
pub struct Memory {
    kept: Mutex<Holdings>,
}

impl Memory {
    /// What it keeps, whatever a thread that panicked holding it left.
    fn kept(&self) -> MutexGuard<'_, Holdings> {
        self.kept.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// A vault whose log already holds `entries`, as one a journal wrote before it last stopped.
    #[must_use]
    pub fn holding(entries: Vec<Entry>) -> Self {
        Self { kept: Mutex::new(Holdings { entries, ..Holdings::default() }) }
    }

    /// A vault that holds `stored` under `digest`, whatever its bytes are: as a disk that rotted, or a file changed
    /// behind the vault, leaves one. It says it kept it at the Unix epoch.
    #[must_use]
    pub fn rotted(digest: Digest, stored: Stored) -> Self {
        let stored = Shelved { stored, recorded_at_millis: 0 };

        Self { kept: Mutex::new(Holdings { artifacts: BTreeMap::from([(digest, stored)]), ..Holdings::default() }) }
    }
}

impl Holdings {
    /// Keeps `artifact`'s framed bytes under its digest, which it computes, and its schema unless it has it: answers
    /// whether it did not hold it before.
    fn keep(&mut self, schema: KindSchema, payload: &[u8], recorded_at_millis: u64) -> Kept {
        let framed = frame_bytes(schema.kind_key, schema.kind_id, payload);
        let digest = Digest::of(&framed);
        let fresh = !self.artifacts.contains_key(&digest);
        let stored = Stored { kind_key: schema.kind_key, kind_id: schema.kind_id, framed };
        self.artifacts.entry(digest).or_insert(Shelved { stored, recorded_at_millis });
        self.schemas.entry(schema.kind_id).or_insert(schema);

        Kept { digest, fresh }
    }

    /// The artifact `digest` names, as it is kept.
    fn stored(&self, digest: Digest) -> Found<Stored> {
        self.artifacts.get(&digest).map_or(Found::Missing, |shelved| Found::Found(shelved.stored.clone()))
    }

    /// What is recorded of the artifact `digest` names.
    fn stat(&self, digest: Digest) -> Found<StoredStat> {
        self.artifacts.get(&digest).map_or(Found::Missing, |shelved| Found::Found(shelved.stat()))
    }

    /// What `events` and `artifacts` cite that is not kept, here or among `artifacts`, as the kind it is cited as.
    fn unheld(&self, events: &[StagedEvent], artifacts: &[StagedArtifact]) -> Option<Decision> {
        let staged: BTreeMap<Digest, KindId> =
            artifacts.iter().map(|artifact| (artifact.reference().digest(), artifact.reference().kind_id())).collect();
        let cited =
            events.iter().flat_map(StagedEvent::citations).chain(artifacts.iter().flat_map(StagedArtifact::citations));
        for &target in cited {
            let held = self.artifacts.get(&target.digest()).map(|shelved| shelved.stored.kind_id);
            let Some(actual) = held.or_else(|| staged.get(&target.digest()).copied()) else {
                return Some(Decision::DanglingRef { target });
            };
            if actual != target.kind_id() {
                return Some(Decision::KindMismatch { target, actual });
            }
        }

        None
    }
}

/// An event whose cause is not an entry from 1 to `head`.
fn uncaused(events: &[StagedEvent], head: Seq) -> Option<Decision> {
    events.iter().find_map(|event| match event.cause() {
        Cause::Entry(seq) if seq == Seq::ZERO || seq > head => Some(Decision::InvalidCause { seq }),
        Cause::Entry(_) | Cause::Seed => None,
    })
}

impl Vault for Memory {
    fn open(&self) -> VaultOpening<'_> {
        let head = Seq::new(self.kept().entries.len() as u64);

        VaultFuture::ready(Ok(head))
    }

    fn stage(&self, schema: KindSchema, payload: Vec<u8>, recorded_at_millis: u64) -> VaultKeeping<'_> {
        let kept = self.kept().keep(schema, &payload, recorded_at_millis);

        VaultFuture::ready(Ok(kept))
    }

    fn append(
        &self,
        expect_head: Seq,
        recorded_at_millis: u64,
        events: Vec<StagedEvent>,
        artifacts: Vec<StagedArtifact>,
        schemas: Vec<KindSchema>,
    ) -> VaultAppending<'_> {
        let mut kept = self.kept();
        let actual = Seq::new(kept.entries.len() as u64);
        let refused = if actual == expect_head {
            kept.unheld(&events, &artifacts).or_else(|| uncaused(&events, expect_head))
        } else {
            Some(Decision::HeadMoved { actual })
        };
        if let Some(refused) = refused {
            return VaultFuture::ready(Ok(refused));
        }

        for schema in schemas {
            kept.schemas.entry(schema.kind_id).or_insert(schema);
        }
        for artifact in &artifacts {
            let reference: ErasedRef = artifact.reference();

            // One kept before, by a staging or an append, is named by the same bytes, so cites the same: kept as it was.
            if kept.artifacts.contains_key(&reference.digest()) {
                continue;
            }

            let framed = artifact.framed();
            let stored = Stored { kind_key: reference.kind_key(), kind_id: reference.kind_id(), framed };
            kept.artifacts.insert(reference.digest(), Shelved { stored, recorded_at_millis });
            if !artifact.citations().is_empty() {
                kept.citations.insert(reference.digest(), artifact.citations().to_vec());
            }
        }
        let first = Seq::new(expect_head.value() + 1);
        for (offset, event) in events.into_iter().enumerate() {
            let seq = Seq::new(expect_head.value() + 1 + offset as u64);
            kept.entries.push(event.into_entry(seq, recorded_at_millis));
        }
        let head = Seq::new(kept.entries.len() as u64);
        drop(kept);

        VaultFuture::ready(Ok(Decision::Committed { first, head }))
    }

    fn read_entries(&self, since: Seq, limit: u32) -> VaultPaging<'_> {
        let kept = self.kept();
        let start = usize::try_from(since.value()).unwrap_or(usize::MAX).min(kept.entries.len());
        let entries = kept.entries[start..].iter().take(limit as usize).cloned().collect();
        let head = Seq::new(kept.entries.len() as u64);
        drop(kept);

        VaultFuture::ready(Ok(EntryPage { entries, head }))
    }

    fn read_artifact(&self, digest: Digest) -> VaultFetching<'_> {
        let found = self.kept().stored(digest);

        VaultFuture::ready(Ok(found))
    }

    fn read_artifacts(&self, digests: Vec<Digest>) -> VaultFetchingMany<'_> {
        let kept = self.kept();
        let found = digests.into_iter().map(|digest| kept.stored(digest)).collect();
        drop(kept);

        VaultFuture::ready(Ok(found))
    }

    fn stat_artifact(&self, digest: Digest) -> VaultStating<'_> {
        let found = self.kept().stat(digest);

        VaultFuture::ready(Ok(found))
    }

    fn stat_artifacts(&self, digests: Vec<Digest>) -> VaultStatingMany<'_> {
        let kept = self.kept();
        let found = digests.into_iter().map(|digest| kept.stat(digest)).collect();
        drop(kept);

        VaultFuture::ready(Ok(found))
    }

    fn read_artifact_citations(&self, digest: Digest) -> VaultTracing<'_> {
        let kept = self.kept();
        let found = if kept.artifacts.contains_key(&digest) {
            Found::Found(kept.citations.get(&digest).cloned().unwrap_or_default())
        } else {
            Found::Missing
        };
        drop(kept);

        VaultFuture::ready(Ok(found))
    }

    fn read_schema(&self, kind_id: KindId) -> VaultDescribing<'_> {
        let found = self.kept().schemas.get(&kind_id).cloned().map_or(Found::Missing, Found::Found);

        VaultFuture::ready(Ok(found))
    }

    fn read_stats(&self) -> VaultReadingStats<'_> {
        let kept = self.kept();
        let entry_count = u64::try_from(kept.entries.len()).unwrap_or(u64::MAX);
        let head_seq = kept.entries.last().map_or(0, |entry| entry.seq.value());
        let schema_count = u32::try_from(kept.schemas.len()).unwrap_or(u32::MAX);

        let mut heads: BTreeSet<(Symbol, KindKey)> = BTreeSet::new();
        let mut entry_owners: BTreeMap<Digest, Str> = BTreeMap::new();
        for entry in &kept.entries {
            if entry.kind_key == HeadMoved::KEY {
                let mut budget = Budget::new(entry.payload.len().saturating_mul(16).max(64));
                if let Ok(moved) = from_bytes::<HeadMoved>(&entry.payload, &mut budget) {
                    heads.insert((moved.symbol, moved.to.kind_key()));
                }
            }
            if !entry.citations.is_empty() {
                if let Some(schema) = kept.schemas.get(&entry.kind_id) {
                    let owner = Str::copy_str(schema.name.as_str());
                    for cited in &entry.citations {
                        entry_owners
                            .entry(cited.digest())
                            .and_modify(|existing| {
                                if owner.as_str() < existing.as_str() {
                                    *existing = owner.clone();
                                }
                            })
                            .or_insert_with(|| owner.clone());
                    }
                }
            }
        }

        let mut artifact_owners: BTreeMap<Digest, Str> = BTreeMap::new();
        for (parent_digest, cited_list) in &kept.citations {
            if let Some(parent) = kept.artifacts.get(parent_digest) {
                if let Some(schema) = kept.schemas.get(&parent.stored.kind_id) {
                    let owner = Str::copy_str(schema.name.as_str());
                    for cited in cited_list {
                        artifact_owners
                            .entry(cited.digest())
                            .and_modify(|existing| {
                                if owner.as_str() < existing.as_str() {
                                    *existing = owner.clone();
                                }
                            })
                            .or_insert_with(|| owner.clone());
                    }
                }
            }
        }

        let mut artifact_count: u64 = 0;
        let mut artifact_bytes: u64 = 0;
        let mut by_kind: BTreeMap<Str, (u64, u64)> = BTreeMap::new();
        for (digest, Shelved { stored, .. }) in &kept.artifacts {
            let size = u64::try_from(stored.framed.len()).unwrap_or(u64::MAX);
            artifact_count = artifact_count.saturating_add(1);
            artifact_bytes = artifact_bytes.saturating_add(size);
            let raw_name =
                kept.schemas.get(&stored.kind_id).map_or_else(Str::empty, |schema| Str::copy_str(schema.name.as_str()));
            let effective_kind = if raw_name.as_str() == Blob::NAME.as_str() {
                artifact_owners.get(digest).or_else(|| entry_owners.get(digest)).cloned().unwrap_or(raw_name)
            } else {
                raw_name
            };
            let bucket = by_kind.entry(effective_kind).or_insert((0, 0));
            bucket.0 = bucket.0.saturating_add(1);
            bucket.1 = bucket.1.saturating_add(size);
        }

        let mut artifact_kinds: Vec<ArtifactKindStats> = by_kind
            .into_iter()
            .map(|(kind_name, (count, bytes))| ArtifactKindStats { kind_name, count, bytes })
            .collect();
        artifact_kinds
            .sort_by(|a, b| b.bytes.cmp(&a.bytes).then_with(|| a.kind_name.as_str().cmp(b.kind_name.as_str())));

        let stats = VaultStats {
            entry_count,
            head_seq,
            head_count: u32::try_from(heads.len()).unwrap_or(u32::MAX),
            schema_count,
            artifact_count,
            artifact_bytes,
            inline_artifact_bytes: artifact_bytes,
            database_bytes: 0,
            blob_dir_bytes: 0,
            blob_dir_file_count: 0,
            artifact_kinds,
        };
        drop(kept);

        VaultFuture::ready(Ok(stats))
    }
}

/// A vault whose host cannot reach its storage: everything asked of it fails.
pub struct Broken;

impl Vault for Broken {
    fn open(&self) -> VaultOpening<'_> {
        VaultFuture::ready(Err(Unkept))
    }

    fn stage(&self, _: KindSchema, _: Vec<u8>, _: u64) -> VaultKeeping<'_> {
        VaultFuture::ready(Err(Unkept))
    }

    fn append(
        &self,
        _: Seq,
        _: u64,
        _: Vec<StagedEvent>,
        _: Vec<StagedArtifact>,
        _: Vec<KindSchema>,
    ) -> VaultAppending<'_> {
        VaultFuture::ready(Err(Unkept))
    }

    fn read_entries(&self, _: Seq, _: u32) -> VaultPaging<'_> {
        VaultFuture::ready(Err(Unkept))
    }

    fn read_artifact(&self, _: Digest) -> VaultFetching<'_> {
        VaultFuture::ready(Err(Unkept))
    }

    fn read_artifacts(&self, _: Vec<Digest>) -> VaultFetchingMany<'_> {
        VaultFuture::ready(Err(Unkept))
    }

    fn stat_artifact(&self, _: Digest) -> VaultStating<'_> {
        VaultFuture::ready(Err(Unkept))
    }

    fn stat_artifacts(&self, _: Vec<Digest>) -> VaultStatingMany<'_> {
        VaultFuture::ready(Err(Unkept))
    }

    fn read_artifact_citations(&self, _: Digest) -> VaultTracing<'_> {
        VaultFuture::ready(Err(Unkept))
    }

    fn read_schema(&self, _: KindId) -> VaultDescribing<'_> {
        VaultFuture::ready(Err(Unkept))
    }
}
