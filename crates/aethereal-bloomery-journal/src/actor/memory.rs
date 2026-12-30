//! A vault that keeps everything in memory, as the native one keeps it on disk: the seam tests serve their jobs, in
//! this crate and in those that run the journal (the `memory` feature).

use crate::Cause;
use crate::{
    Decision, Entry, EntryPage, ErasedRef, Found, Kept, KindSchema, Seq, StagedArtifact, StagedEvent, Stored, Unkept,
    Vault, VaultAppending, VaultDescribing, VaultFetching, VaultFetchingMany, VaultFuture, VaultKeeping, VaultOpening,
    VaultPaging, VaultTracing,
};
use aethereal_data::{Digest, KindId, frame_bytes};
use std::collections::BTreeMap;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::vec::Vec;

/// What a [`Memory`] keeps: the log, each artifact by its digest, what each artifact that cites any cites, in order, by
/// its digest, and each schema by its kind's id.
#[derive(Default)]
struct Holdings {
    entries: Vec<Entry>,
    artifacts: BTreeMap<Digest, Stored>,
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
    /// behind the vault, leaves one.
    #[must_use]
    pub fn rotted(digest: Digest, stored: Stored) -> Self {
        Self { kept: Mutex::new(Holdings { artifacts: BTreeMap::from([(digest, stored)]), ..Holdings::default() }) }
    }
}

impl Holdings {
    /// Keeps `artifact`'s framed bytes under its digest, which it computes, and its schema unless it has it: answers
    /// whether it did not hold it before.
    fn keep(&mut self, schema: KindSchema, payload: &[u8]) -> Kept {
        let framed = frame_bytes(schema.kind_key, schema.kind_id, payload);
        let digest = Digest::of(&framed);
        let fresh = !self.artifacts.contains_key(&digest);
        self.artifacts.entry(digest).or_insert(Stored { kind_key: schema.kind_key, kind_id: schema.kind_id, framed });
        self.schemas.entry(schema.kind_id).or_insert(schema);

        Kept { digest, fresh }
    }

    /// What `events` and `artifacts` cite that is not kept, here or among `artifacts`, as the kind it is cited as.
    fn unheld(&self, events: &[StagedEvent], artifacts: &[StagedArtifact]) -> Option<Decision> {
        let staged: BTreeMap<Digest, KindId> =
            artifacts.iter().map(|artifact| (artifact.reference().digest(), artifact.reference().kind_id())).collect();
        let cited =
            events.iter().flat_map(StagedEvent::citations).chain(artifacts.iter().flat_map(StagedArtifact::citations));
        for &target in cited {
            let held = self.artifacts.get(&target.digest()).map(|stored| stored.kind_id);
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

    fn stage(&self, schema: KindSchema, payload: Vec<u8>, _: u64) -> VaultKeeping<'_> {
        let kept = self.kept().keep(schema, &payload);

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
            kept.artifacts.insert(reference.digest(), stored);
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
        let found = self.kept().artifacts.get(&digest).cloned().map_or(Found::Missing, Found::Found);

        VaultFuture::ready(Ok(found))
    }

    fn read_artifacts(&self, digests: Vec<Digest>) -> VaultFetchingMany<'_> {
        let kept = self.kept();
        let found = digests
            .into_iter()
            .map(|digest| kept.artifacts.get(&digest).cloned().map_or(Found::Missing, Found::Found))
            .collect();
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

    fn read_artifact_citations(&self, _: Digest) -> VaultTracing<'_> {
        VaultFuture::ready(Err(Unkept))
    }

    fn read_schema(&self, _: KindId) -> VaultDescribing<'_> {
        VaultFuture::ready(Err(Unkept))
    }
}
